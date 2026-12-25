//! Picture layers: the frame taken apart, for the compositor (`in=depth`, `fac=mask:Hero`) and for files. Fast mode
//! draws them, for `pt` frames too: same camera and pixel filter, no bounces.
//!
//! - `picture`: linear, before the compositor, exposure and the view transform; with `transparent=true` its alpha too,
//!   and the colour is mixed with black by it.
//! - `depth`: metres along the view axis (a panorama: distance), 1e10 where nothing is; `normal`: world space. One
//!   sample at the pixel's centre.
//! - `color`: the surface's own colour without light; `glow`: the light it gives off; `sky`: world, fog and lamps seen
//!   directly. Edges, motion blur and depth of field as in the picture.
//! - `light`: what is left, so that `picture = max(color, 0.02) x light + glow + sky`.
//! - `shadow`: the picture over the same picture whose lamps cast no shadows (1 = none).
//! - `object`, `material`: which of them a pixel shows, and how much of it ([`Cover`]). `mask:NAME`: one object with its
//!   children, `mat:NAME`: one material, 0 to 1. Smooth edges, no motion blur or depth of field.
use super::*;
use jolteon_gpu::upload::GpuMaterial;
use jolteon_gpu::LinearFrame;
use jolteon_ir::material::{LOBE_ALPHA_BLEND, LOBE_ALPHA_MASK, LOBE_GRAPH_GLASS, LOBE_TRANSMISSION, LOBE_UNLIT, LOBE_VERTEX_COLOR};
use rayon::prelude::*;
use std::sync::Arc;

/// The layers of [`Session::set_layers`] besides `mask:NAME` and `mat:NAME`, in the order files have them.
pub const LAYERS: [&str; 10] = ["picture", "depth", "normal", "color", "glow", "sky", "light", "shadow", "object", "material"];

/// Things one pixel can show at most in a [`Cover`]; the least visible ones are dropped.
pub const RANKS: usize = 6;

/// Colours darker than this count as this much in the `light` layer.
const DARK: f32 = 0.02;

/// What every pixel shows, most of it first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cover {
    pub names: Vec<String>,
    /// (Place in `names` + 1, share of the pixel in 1/65535); 0 = nothing more.
    pub px: Vec<[[u16; 2]; RANKS]>,
}

impl Cover {
    /// How much of every pixel shows one of the things `on` picks.
    ///
    /// ```
    /// let c = kiln_render::Cover { names: vec!["Chair".into(), "Floor".into()], px: vec![[[2, 49151], [1, 16384], [0; 2], [0; 2], [0; 2], [0; 2]]] };
    /// assert!((c.share(|n| n == "Chair")[0] - 0.25).abs() < 1e-4);
    /// ```
    pub fn share(&self, on: impl Fn(&str) -> bool) -> Vec<f32> {
        let on: Vec<bool> = std::iter::once(false).chain(self.names.iter().map(|n| on(n))).collect();
        self.px.iter().map(|p| p.iter().filter(|r| on[r[0] as usize]).map(|r| f32::from(r[1]) / 65535.0).sum::<f32>().min(1.0)).collect()
    }
}

/// The pixels of a layer, top row first: scene-linear RGBA (or x, y, z), one value, or what is seen.
#[derive(Clone, Debug, PartialEq)]
pub enum LayerPx {
    Color(Arc<Vec<[f32; 4]>>),
    Value(Arc<Vec<f32>>),
    Cover(Arc<Cover>),
}

/// One layer of the last frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    pub px: LayerPx,
}

impl LayerPx {
    /// For the compositor: a value is in r, g and b.
    pub(super) fn rgba(&self) -> Arc<Vec<[f32; 4]>> {
        match self {
            LayerPx::Color(p) => p.clone(),
            LayerPx::Value(p) => Arc::new(p.iter().map(|v| [*v, *v, *v, 1.0]).collect()),
            LayerPx::Cover(_) => Default::default(),
        }
    }

    /// Two eyes in one picture.
    pub(super) fn beside(&self, b: &LayerPx, size: [usize; 2], to: [usize; 2]) -> LayerPx {
        match (self, b) {
            (LayerPx::Color(a), LayerPx::Color(b)) => LayerPx::Color(side_by_side(a, b, size, to).into()),
            (LayerPx::Value(a), LayerPx::Value(b)) => LayerPx::Value(side_by_side(a, b, size, to).into()),
            (LayerPx::Cover(a), LayerPx::Cover(b)) => {
                LayerPx::Cover(Cover { names: a.names.clone(), px: side_by_side(&a.px, &b.px, size, to) }.into())
            }
            _ => self.clone(),
        }
    }
}

/// What a frame looked like before the compositor.
#[derive(Default)]
pub(super) struct Tap {
    pub rgba: Vec<[f32; 4]>,
    ids: Vec<u32>,
}

pub(super) type Tapped = Rc<RefCell<Tap>>;

/// Another look of a material on the GPU: its place in the scene, and what it is.
pub(super) type Look = fn(usize, &GpuMaterial) -> GpuMaterial;

#[derive(Default)]
pub(super) struct Layers {
    want: Vec<String>,
    pub done: Vec<Layer>,
    pub tap: Option<Tapped>,
    /// A layer is being drawn: no compositor, no layers of its own.
    pub making: bool,
    /// Numbers are being drawn, not a picture: no filter over the pixels.
    pub exact: bool,
    /// What names things or measures them sees real glass around a liquid, not the films of `fast`.
    pub glass: bool,
    /// Colour, glow and sky, for the light.
    pub parts: Option<[Arc<Vec<[f32; 4]>>; 3]>,
}

/// Keep what a realtime frame looks like.
pub(super) fn keep(t: &Tapped, f: &LinearFrame<'_>) {
    let mut t = t.borrow_mut();
    t.rgba.clear();
    t.rgba.extend_from_slice(f.rgba);
    t.ids.clear();
    t.ids.extend_from_slice(f.ids);
}

/// Standard deviation of the pixel filter, in pixels (EEVEE's, `filter_size` 1.5).
const SIGMA: f32 = 0.284 * 1.5;

fn halton(mut k: u32, base: u32) -> f32 {
    let (mut f, mut r) = (1.0, 0.0);
    while k > 0 {
        f /= base as f32;
        r += f * (k % base) as f32;
        k /= base;
    }
    r
}

/// Place `k` (from 1) in a pixel, from its centre: as dense as the pixel filter weighs.
fn place(k: u32) -> [f32; 2] {
    let r = SIGMA * (-2.0 * (1.0 - halton(k, 2)).ln()).sqrt();
    let (s, c) = (std::f32::consts::TAU * halton(k, 3)).sin_cos();
    [r * c, r * s]
}

const GRAPH: u32 = 0x8000_0000;

fn flags(m: &GpuMaterial) -> u32 {
    m.tex_ids_b[3].to_bits()
}

/// The surface colour of a material as its light.
fn flat(_: usize, m: &GpuMaterial) -> GpuMaterial {
    let mut m = *m;
    let mut bits = flags(&m);
    if m.det8[3].to_bits() != 0 {
        // a toon surface has its colour in the emission
        let e = m.emit_coat_fuzz_r;
        m.base_color_metal = [e[0], e[1], e[2], 0.0];
        m.tex_ids_a[0] = m.tex_ids_b[0].to_bits() as i32;
        m.det8[3] = 0.0;
        bits &= !LOBE_VERTEX_COLOR;
    }
    if m.trans_col_w[3] > 0.3 {
        bits |= LOBE_GRAPH_GLASS; // it still gives way to another thing in the same place, as in the picture (k188)
    }
    m.trans_col_w[3] = 0.0;
    m.tex_ids_b[3] = f32::from_bits((bits | LOBE_UNLIT) & !LOBE_TRANSMISSION);
    m
}

/// One colour all over, whatever the material paints.
fn plain(m: &GpuMaterial, rgb: [f32; 3]) -> GpuMaterial {
    let mut m = flat(0, m);
    m.base_color_metal = [rgb[0], rgb[1], rgb[2], 0.0];
    m.shader_range[1] = 0;
    m.tex_ids_b[3] = f32::from_bits(flags(&m) & !LOBE_VERTEX_COLOR);
    m
}

/// Nothing: what is behind and before the surfaces stays.
fn none(_: usize, m: &GpuMaterial) -> GpuMaterial {
    plain(m, [0.0; 3])
}

/// What a material gives off as its colour. Light that a shader graph paints stays in the `light` layer.
fn glow(_: usize, m: &GpuMaterial) -> GpuMaterial {
    if m.det8[3].to_bits() != 0 {
        return plain(m, [0.0; 3]);
    }
    let e = m.emit_coat_fuzz_r;
    let mut g = plain(m, [e[0], e[1], e[2]]);
    g.tex_ids_a[0] = m.tex_ids_b[0].to_bits() as i32;
    g
}

/// A material's place in the scene as a colour, much brighter than any fog before it: [`number`] reads it back. One with
/// holes in its texture or graph keeps them, and has no number.
fn numbered(k: usize, m: &GpuMaterial) -> GpuMaterial {
    let holes = flags(m) & (LOBE_ALPHA_MASK | LOBE_ALPHA_BLEND) != 0;
    if holes && (m.tex_ids_a[0] >= 0 || m.shader_range[1] & GRAPH != 0) {
        return flat(k, m);
    }
    let mut n = plain(m, code(k));
    n.tex_ids_a[0] = -1;
    n
}

fn code(k: usize) -> [f32; 3] {
    [(k % 64) as f32 / 64.0 * 1e4, (k / 64) as f32 / 64.0 * 1e4, 1e4]
}

/// Which of `any` materials has this colour: the nearest, or the one without a number.
fn number(px: [f32; 4], any: &[u32], bare: &[bool]) -> u32 {
    if px[2] < 50.0 {
        return any.iter().copied().find(|m| bare.get(*m as usize) == Some(&true)).unwrap_or(any[0]);
    }
    let off = |m: &u32| {
        let c = code(*m as usize);
        (px[0] / px[2] - c[0] / c[2]).abs() + (px[1] / px[2] - c[1] / c[2]).abs()
    };
    any.iter().copied().min_by(|a, b| off(a).total_cmp(&off(b))).unwrap_or(any[0])
}

fn minus(a: &[[f32; 4]], b: &[[f32; 4]]) -> Arc<Vec<[f32; 4]>> {
    let one = |(a, b): (&[f32; 4], &[f32; 4])| [0, 1, 2, 3].map(|k| if k == 3 { 1.0 } else { (a[k] - b[k]).max(0.0) });
    Arc::new(a.par_iter().zip(b).map(one).collect())
}

/// The objects and materials every pixel shows at `n` places: numbers from 1, 0 = none.
struct Seen {
    n: usize,
    objects: Vec<u16>,
    materials: Vec<u16>,
}

impl Seen {
    /// Counted per pixel; `to`: number -> number in the cover.
    fn cover(&self, of: &[u16], to: impl Fn(u16) -> u16 + Sync, names: Vec<String>) -> Cover {
        let one = |p: &[u16]| {
            let mut all: Vec<[u16; 2]> = Vec::with_capacity(8);
            for v in p.iter().map(|v| to(*v)).filter(|v| *v > 0) {
                match all.iter_mut().find(|a| a[0] == v) {
                    Some(a) => a[1] += 1,
                    None => all.push([v, 1]),
                }
            }
            all.sort_by_key(|a| std::cmp::Reverse(a[1]));
            let mut out = [[0; 2]; RANKS];
            out.iter_mut().zip(&all).for_each(|(o, a)| *o = [a[0], (u32::from(a[1]) * 65535 / self.n as u32) as u16]);
            out
        };
        Cover { names, px: of.par_chunks_exact(self.n).map(one).collect() }
    }

    /// How much of a pixel shows the numbers with `on`.
    fn share(&self, of: &[u16], on: &[bool]) -> Vec<f32> {
        of.par_chunks_exact(self.n).map(|p| p.iter().filter(|v| on[**v as usize]).count() as f32 / self.n as f32).collect()
    }
}

/// The scene's objects by number.
#[derive(Default)]
pub(crate) struct Named {
    pub names: Vec<String>,
    pub parent: Vec<Option<usize>>,
    /// Objects of the renderer's scene, and which of `names` they are.
    pub of: Vec<(usize, usize)>,
}

impl Named {
    /// `k`, its parent, and so on up.
    fn up(&self, k: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(k), |k| self.parent[*k]).take(self.names.len())
    }

    /// By number from 1: is it the object `name` or below it? `None`: no such object.
    fn under(&self, name: &str) -> Option<Vec<bool>> {
        let root = self.names.iter().position(|n| n == name)?;
        Some(std::iter::once(false).chain((0..self.names.len()).map(|k| self.up(k).any(|p| p == root))).collect())
    }
}

impl Session {
    /// Layers to make with every picture, read with [`Session::layers`]: [`LAYERS`], `mask:NAME` (an object with its
    /// children) and `mat:NAME`. What the scene's `comp` lines use is made without asking.
    ///
    /// ```no_run
    /// let mut s = kiln_render::Session::new()?;
    /// # let scene = kiln_ir::Scene::new("demo"); let mut assets = kiln_render::Assets::new(".");
    /// s.load(&scene, &mut assets)?;
    /// s.set_layers(&["depth", "mask:Hero"])?;
    /// s.render(&kiln_render::RenderRequest::fast(640, 360))?;
    /// assert_eq!(s.layers()[1].name, "mask:Hero");
    /// # Ok::<(), kiln_render::RenderError>(())
    /// ```
    pub fn set_layers<S: AsRef<str>>(&mut self, names: &[S]) -> Result<()> {
        let mut want: Vec<String> = vec![];
        for n in names.iter().map(AsRef::as_ref) {
            if !LAYERS.contains(&n) && !kiln_comp::ir::is_layer(n) {
                return Err(input_err(format!("no layer '{n}': {}, mask:OBJECT or mat:MATERIAL", LAYERS.join(", "))));
            }
            if !want.iter().any(|w| w == n) {
                want.push(n.into());
            }
        }
        self.lay.tap = want.iter().any(|n| n == "picture" || n == "light").then(Default::default);
        self.lay.want = want;
        Ok(())
    }

    /// The layers of the last picture, in the order of [`Session::set_layers`], then those its `comp` lines use.
    pub fn layers(&self) -> &[Layer] {
        &self.lay.done
    }

    /// The layers that are asked for or used by the `comp` lines; none when the picture itself is the only one.
    pub(super) fn wanted_layers(&self, i: usize) -> Vec<String> {
        let mut want = self.lay.want.clone();
        if let Some(g) = self.shots[i].as_ref().and_then(|s| s.source.comp()) {
            want.extend(g.layers().into_iter().filter(|n| !self.lay.want.contains(n)));
        }
        if want.iter().all(|n| n == "picture") {
            want.clear();
        }
        want
    }

    /// Before the picture: draw its layers.
    pub(super) fn make_layers(&mut self, req: &RenderRequest) -> Result<()> {
        if self.lay.making {
            return Ok(());
        }
        self.lay.done.clear();
        self.lay.parts = None;
        let i = self.active_index()?;
        let want = self.wanted_layers(i);
        if want.is_empty() || req.audit {
            return Ok(());
        }
        let t = Instant::now();
        let before = self.pending_update_ms;
        let (tap, eye, on) = (self.lay.tap.replace(Default::default()), self.camera_override, self.passes_on);
        self.lay.making = true;
        let made = self.draw_layers(i, req, &want);
        (self.lay.making, self.lay.exact) = (false, false);
        (self.lay.tap, self.camera_override, self.passes_on) = (tap, eye, on);
        let back = self.wear(i, None);
        self.reset_history();
        self.lay.done = made?;
        back?;
        self.pending_update_ms = before + ms(t);
        Ok(())
    }

    /// After the picture: itself, and what it shows without colour.
    pub(super) fn end_layers(&mut self, w: u32, h: u32) {
        let Some(t) = self.lay.tap.as_ref().filter(|_| !self.lay.making) else { return };
        let px = Arc::new(std::mem::take(&mut t.borrow_mut().rgba));
        if px.len() != w as usize * h as usize {
            return;
        }
        let light = self.lay.parts.take().map(|[c, g, s]| {
            let one = |k: usize| {
                let [p, c, g, s] = [px[k], c[k], g[k], s[k]];
                [0, 1, 2, 3].map(|j| if j == 3 { 1.0 } else { ((p[j] - g[j] - s[j]) / c[j].max(DARK)).max(0.0) })
            };
            Arc::new((0..px.len()).into_par_iter().map(one).collect::<Vec<_>>())
        });
        for (at, n) in self.lay.want.iter().enumerate() {
            let px = match n.as_str() {
                "picture" => Some(px.clone()),
                "light" => light.clone(),
                _ => None,
            };
            if let Some(px) = px {
                self.lay.done.insert(at.min(self.lay.done.len()), Layer { name: n.clone(), px: LayerPx::Color(px) });
            }
        }
    }

    /// Give every material another look on the GPU, or its own again; the scene keeps its own.
    fn wear(&mut self, i: usize, look: Option<Look>) -> Result<()> {
        let sh = self.shots[i].as_mut().ok_or_else(|| input_err("no shot loaded"))?;
        sh.look = look;
        sh.resident.write_materials(&sh.materials()).map_err(gpu_err)?;
        sh.resident.commit(&self.ctx).map_err(gpu_err)?;
        Ok(())
    }

    /// Let no lamp cast shadows, or give each its own way back.
    fn bare_lamps(&mut self, i: usize, own: Option<Vec<bool>>) -> Result<Vec<bool>> {
        let sh = self.shots[i].as_mut().ok_or_else(|| input_err("no shot loaded"))?;
        let was = sh.scene.lights.iter().map(|l| l.no_shadow).collect();
        for (k, l) in sh.scene.lights.iter_mut().enumerate() {
            l.no_shadow = own.as_ref().is_none_or(|o| o[k]);
        }
        sh.resident.write_lights(&pack_lights(&sh.scene).0).map_err(gpu_err)?;
        sh.resident.commit(&self.ctx).map_err(gpu_err)?;
        Ok(was)
    }

    /// One picture as it is before the compositor.
    fn tapped(&mut self, req: &RenderRequest) -> Result<Vec<[f32; 4]>> {
        self.reset_history();
        self.render_one(req)?;
        let t = self.lay.tap.as_ref().ok_or_else(|| gpu_err("layers"))?;
        let px = std::mem::take(&mut t.borrow_mut().rgba);
        Ok(px)
    }

    fn worn(&mut self, i: usize, look: Look, req: &RenderRequest) -> Result<Vec<[f32; 4]>> {
        self.wear(i, Some(look))?;
        self.tapped(req)
    }

    fn draw_layers(&mut self, i: usize, req: &RenderRequest, want: &[String]) -> Result<Vec<Layer>> {
        let mut req = *req;
        req.mode = Mode::Fast;
        req.spp = if req.spp <= 1 { 1 } else { req.spp.clamp(8, 32) };
        let one = RenderRequest { spp: 1, ..req };
        let has = |k: &str| want.iter().any(|w| w == k);
        let mut out: Vec<(&str, LayerPx)> = vec![];
        if has("depth") || has("normal") {
            (self.passes_on, self.lay.glass) = (true, true);
            let drawn = self.tapped(&one);
            (self.passes_on, self.lay.glass) = (false, false);
            drawn?;
            let p = self.passes.take().ok_or_else(|| gpu_err("layers: no depth came back"))?;
            out.push(("depth", LayerPx::Value(p.depth.iter().map(|d| d[0]).collect::<Vec<_>>().into())));
            out.push(("normal", LayerPx::Color(p.normal.into())));
        }
        if has("shadow") {
            let lit = self.tapped(&req)?;
            let own = self.bare_lamps(i, None)?;
            let open = self.tapped(&req);
            self.bare_lamps(i, Some(own))?;
            let open = open?;
            let part = |a: f32, b: f32| if b > 1e-5 { (a / b).clamp(0.0, 1.0) } else { 1.0 };
            // on white: the shadow on a catcher is in the alpha of a transparent picture
            let on = |p: &[f32; 4], k: usize| p[k] + 1.0 - p[3];
            let one = |(a, b): (&[f32; 4], &[f32; 4])| [0, 1, 2, 3].map(|k| if k == 3 { 1.0 } else { part(on(a, k), on(b, k)) });
            out.push(("shadow", LayerPx::Color(Arc::new(lit.par_iter().zip(&open).map(one).collect()))));
        }
        if has("color") || has("glow") || has("sky") || has("light") {
            // the world behind the edges is in all three pictures
            let sky = self.worn(i, none, &req)?;
            let light = has("light");
            if has("color") || light {
                out.push(("color", LayerPx::Color(minus(&self.worn(i, flat, &req)?, &sky))));
            }
            if has("glow") || light {
                out.push(("glow", LayerPx::Color(minus(&self.worn(i, glow, &req)?, &sky))));
            }
            out.push(("sky", LayerPx::Color(sky.into())));
            let part = |k: &str| match out.iter().find(|l| l.0 == k) {
                Some((_, LayerPx::Color(p))) => Some(p.clone()),
                _ => None,
            };
            if let (true, Some(c), Some(g), Some(s)) = (light, part("color"), part("glow"), part("sky")) {
                self.lay.parts = Some([c, g, s]);
            }
        }
        let of = |n: &str| n == "object" || n == "material" || n.contains(':');
        let mut named = vec![];
        if want.iter().any(|n| of(n)) {
            self.lay.glass = true;
            let cover = self.draw_cover(i, &one, if req.spp <= 1 { 4 } else { 16 }, want);
            self.lay.glass = false;
            named = cover?;
        }
        let mut all = vec![];
        for n in want {
            if of(n) {
                all.extend(named.iter().filter(|l| l.name == *n || (n == "object" && l.name == "group")).cloned());
            } else if let Some((_, px)) = out.iter().find(|l| l.0 == n) {
                all.push(Layer { name: n.clone(), px: px.clone() });
            }
        }
        Ok(all)
    }

    /// `object` (and `group`: by the topmost parent), `material`, `mask:NAME` and `mat:NAME`: one look at the scene per
    /// place in the pixel, with every material's number as its colour.
    fn draw_cover(&mut self, i: usize, req: &RenderRequest, n: u32, want: &[String]) -> Result<Vec<Layer>> {
        let sh = self.shots[i].as_ref().ok_or_else(|| input_err("no shot loaded"))?;
        let named = sh.source.named(&sh.scene);
        let names: Vec<String> = sh.scene.materials.iter().map(|m| m.name.clone()).collect();
        if named.names.len().max(names.len()) >= usize::from(u16::MAX) {
            return Err(input_err("more than 65534 objects or materials: no masks"));
        }
        let mats = want.iter().any(|n| n == "material" || n.starts_with("mat:"));
        // number in the picture -> object, and the materials it has
        let last = sh.scene.objects.iter().map(|o| o.id as usize).max().unwrap_or(0);
        let mut object = vec![0u16; last + 1];
        for (o, k) in &named.of {
            object[sh.scene.objects[*o].id as usize] = *k as u16 + 1;
        }
        let mut has: Vec<Vec<u32>> = vec![vec![]; last + 1];
        for o in &sh.scene.objects {
            let of = &sh.scene.meshes[o.mesh_idx].tri_materials;
            let mut v = o.material_override.map_or_else(|| of.clone(), |m| vec![m]);
            v.sort_unstable();
            v.dedup();
            v.retain(|m| (*m as usize) < names.len());
            has[o.id as usize] = v;
        }
        let many = mats && has.iter().any(|h| h.len() > 1);
        let bare: Vec<bool> = if many {
            self.lay.exact = true;
            let own = pack_materials(&sh.scene).0;
            self.wear(i, Some(numbered))?;
            own.iter().enumerate().map(|(k, m)| numbered(k, m).base_color_metal[2] != 1e4).collect()
        } else {
            vec![]
        };
        let sh = self.shots[i].as_ref().ok_or_else(|| input_err("no shot loaded"))?;
        let cam = self.camera_override.unwrap_or(sh.scene.camera);
        let (w, h, n) = (req.width as usize, req.height as usize, n as usize);
        let mut seen = Seen { n, objects: vec![0; w * h * n], materials: vec![0; if mats { w * h * n } else { 0 }] };
        for k in 0..n {
            let [dx, dy] = place(k as u32 + 1);
            let mut c = cam;
            c.shift_x += dx / w as f32;
            c.shift_y -= dy / h as f32;
            self.camera_override = Some(c);
            let px = self.tapped(req)?;
            let t = self.lay.tap.as_ref().ok_or_else(|| gpu_err("layers"))?.borrow();
            if t.ids.len() != w * h || px.len() != w * h {
                return Err(gpu_err("the renderer gave no object numbers"));
            }
            seen.objects.par_chunks_exact_mut(n).zip(&t.ids).for_each(|(s, id)| s[k] = object.get(*id as usize).copied().unwrap_or(0));
            seen.materials.par_chunks_exact_mut(n).zip(&t.ids).zip(&px).for_each(|((s, id), px)| {
                s[k] = match has.get(*id as usize).map_or(&[][..], |v| &v[..]) {
                    [] => 0,
                    [m] => *m as u16 + 1,
                    any => number(*px, any, &bare) as u16 + 1,
                }
            });
        }
        let mut out = vec![];
        let mut add = |n: &str, px: LayerPx| out.push(Layer { name: n.into(), px });
        for w in want {
            if w == "object" {
                add(w, LayerPx::Cover(seen.cover(&seen.objects, |v| v, named.names.clone()).into()));
                let tops: Vec<u16> = std::iter::once(0).chain((0..named.names.len()).map(|k| named.up(k).last().unwrap_or(k) as u16 + 1)).collect();
                let top = |v: u16| tops[v as usize];
                add("group", LayerPx::Cover(seen.cover(&seen.objects, top, named.names.clone()).into()));
            } else if w == "material" {
                add(w, LayerPx::Cover(seen.cover(&seen.materials, |v| v, names.clone()).into()));
            } else if let Some(o) = w.strip_prefix("mask:") {
                let on = named.under(o).ok_or_else(|| input_err(format!("layer {w}: the scene has no object '{o}'")))?;
                add(w, LayerPx::Value(seen.share(&seen.objects, &on).into()));
            } else if let Some(m) = w.strip_prefix("mat:") {
                let on: Vec<bool> = std::iter::once(false).chain(names.iter().map(|n| n == m)).collect();
                if !on.contains(&true) {
                    return Err(input_err(format!("layer {w}: the scene shows no material '{m}'")));
                }
                add(w, LayerPx::Value(seen.share(&seen.materials, &on).into()));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_material_is_known_through_fog() {
        let bare = vec![false; 5000];
        for k in (0..4990).step_by(7) {
            let c = code(k);
            let seen = [c[0] * 0.03 + 0.5, c[1] * 0.03 + 0.6, c[2] * 0.03 + 0.7, 1.0];
            let any: Vec<u32> = (k as u32..k as u32 + 9).rev().collect();
            assert_eq!(number(seen, &any, &bare), k as u32);
        }
        // a dark pixel of a material with holes: the one that has no number
        assert_eq!(number([0.2, 0.1, 0.0, 1.0], &[3, 4, 5], &[false, false, false, false, true, false]), 4);
    }

    #[test]
    fn a_cover_has_the_most_first_and_groups_add_up() {
        let s = Seen { n: 4, objects: vec![1, 2, 2, 0, 3, 3, 3, 3], materials: vec![] };
        let names: Vec<String> = ["A", "B", "C"].map(String::from).to_vec();
        let c = s.cover(&s.objects, |v| v, names.clone());
        assert_eq!((c.px[0][0], c.px[0][1], c.px[0][2]), ([2, 32767], [1, 16383], [0, 0]));
        assert_eq!(c.px[1][0], [3, 65535]);
        // B belongs to A
        let n = Named { names: names.clone(), parent: vec![None, Some(0), None], of: vec![] };
        assert_eq!(n.under("A"), Some(vec![false, true, true, false]));
        assert_eq!((n.under("Z"), n.up(1).last()), (None, Some(0)));
        assert_eq!(s.share(&s.objects, &n.under("A").unwrap()), [0.75, 0.0]);
    }

    #[test]
    fn places_fill_the_filter() {
        let p: Vec<[f32; 2]> = (1..=16).map(place).collect();
        let mean = |k: usize| p.iter().map(|p| p[k]).sum::<f32>() / 16.0;
        assert!(mean(0).abs() < 0.12 && mean(1).abs() < 0.12, "{} {}", mean(0), mean(1));
        assert!(p.iter().flatten().all(|v| v.abs() < 1.5));
    }
}

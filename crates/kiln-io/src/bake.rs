//! Materials as plain pictures, for a game file ([`crate::game`]): what Kiln's nodes work out anew at every point of a
//! surface is worked out here once and stored.
//!
//! A material that is the same everywhere becomes numbers. One that only knows its UVs and repeats becomes one tile for
//! all meshes. The rest is drawn on a layout of its own: one set of pictures for all such materials of a mesh, on which
//! things of one colour take a few texels. No picture is sharper than its surface needs, or than what is on it.
use crate::game::{Left, Mats, Paint, Part};
use crate::glb::Assets;
use crate::paint::{blend, byte, cover, decode, frame, linear, nearest, own_layout, weights, Img, GUTTER};
use crate::shade::{fill, lay, Shade, Under};
use crate::tex2d::srgb8;
use kiln_geo::lod;
use kiln_ir::math::{self, Mat4};
use kiln_ir::*;
use kiln_mat::{At, Program};
use rayon::prelude::*;
use std::array::from_fn;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

pub(crate) type V3 = [f32; 3];
pub(crate) type Uv = [f32; 2];
type M34 = [[f32; 4]; 3];

/// Places a material is tried at, and those of one thing.
const TRIES: usize = 3000;
const FEW: usize = 200;
/// Bytes of a picture from which on it is worth a look whether a JPEG of ours says the same in far fewer.
const PHOTO: usize = 100_000;
/// Of a number from 0 to 1, what nobody sees.
const SAME: f32 = 1.6 / 255.0;
/// Texels across a patch of one colour.
const PATCH: f32 = 5.0;

/// Quality of a JPEG. Light shows its blocks in a normal map first. A page on the web has to load the file before anything
/// happens, so it gets one step less: still what people hardly tell from the picture as it was.
fn good(slot: TexSlot, web: bool) -> u8 {
    let normal = matches!(slot, TexSlot::Normal | TexSlot::ClearcoatNormal);
    88 + if normal { 4 } else { 0 } + if web { 0 } else { 4 }
}

fn add(a: V3, b: V3) -> V3 {
    from_fn(|k| a[k] + b[k])
}
fn sub(a: V3, b: V3) -> V3 {
    from_fn(|k| a[k] - b[k])
}
fn mul(a: V3, x: f32) -> V3 {
    a.map(|v| v * x)
}
pub(crate) fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}
fn unit(a: V3) -> V3 {
    let l = len(a);
    if l > 1e-20 { mul(a, 1.0 / l) } else { [0.0, 0.0, 1.0] }
}
fn point(m: &M34, p: V3) -> V3 {
    from_fn(|i| dot([m[i][0], m[i][1], m[i][2]], p) + m[i][3])
}
fn turn(m: &M34, p: V3) -> V3 {
    from_fn(|i| dot([m[i][0], m[i][1], m[i][2]], p))
}
/// Numbers spread evenly over a square, by their place in the row.
pub(crate) fn even(k: usize) -> Uv {
    [0.754_877_666, 0.569_840_291].map(|a: f64| (0.5 + k as f64 * a).fract() as f32)
}

/// Where a thing stands, for materials that ask.
pub(crate) struct Whose {
    /// From its own axes into the mesh of its node, and into the world.
    pub into: Mat4,
    pub world: Mat4,
    /// Its scale in the world, its bounds in its own axes.
    pub size: [f64; 3],
    pub lo: [f64; 3],
    pub hi: [f64; 3],
    pub rnd: f32,
}

/// The mesh of a node.
pub(crate) struct Job<'a> {
    pub name: &'a str,
    pub parts: &'a mut Vec<Part>,
    /// Texels a metre of it gets, and how many it needs to look sharp.
    pub dense: f64,
    pub sharp: f64,
    /// The shade or the light on it, and for every part its number there: with `one` it goes into the pictures of the mesh.
    pub under: Option<(Under<'a>, Vec<Option<usize>>)>,
}

pub(crate) struct Want {
    /// Widest picture.
    pub tex: usize,
    /// All opaque materials of a mesh as one.
    pub one: bool,
    /// For a browser: it reads a JPEG in several goes, which is smaller.
    pub web: bool,
    /// Light that is painted on.
    pub bake: Option<Paint>,
    pub seconds: f32,
    pub frame: f32,
}

/// [`Whose`] as it is needed: points and normals of the mesh.
pub(crate) struct Own {
    back: M34,
    world: M34,
    /// Normals: into the world, into its own axes, and from the world back into the mesh.
    out: M34,
    own: M34,
    home: M34,
    size: V3,
    lo: V3,
    per: V3,
    rnd: f32,
    place: V3,
}

impl Own {
    pub fn new(w: &Whose) -> Own {
        let back = math::mat4_affine_inverse(&w.into).unwrap_or(math::IDENTITY);
        let all = math::mat4_mul(&w.world, &back);
        let not = math::mat4_affine_inverse(&all).unwrap_or(math::IDENTITY);
        let f = |m: &Mat4| -> M34 { from_fn(|i| from_fn(|j| m[i][j] as f32)) };
        let across = |m: &Mat4, by: [f64; 3]| -> M34 { from_fn(|i| from_fn(|j| if j < 3 { (m[j][i] * by[i]) as f32 } else { 0.0 })) };
        Own {
            back: f(&back),
            world: f(&all),
            out: across(&not, [1.0; 3]),
            own: across(&w.into, w.size.map(|s| 1.0 / s.max(1e-9))),
            home: across(&all, [1.0; 3]),
            size: w.size.map(|x| x as f32),
            lo: w.lo.map(|x| x as f32),
            per: from_fn(|k| (1.0 / (w.hi[k] - w.lo[k]).max(1e-9)) as f32),
            rnd: w.rnd,
            place: from_fn(|k| w.world[k][3] as f32),
        }
    }
}

// ---------------------------------------------------------------- pictures

static LIGHT: LazyLock<[f32; 256]> = LazyLock::new(|| from_fn(|i| linear(i as f32 / 255.0)));

/// A picture and ever smaller copies of it.
struct Pic {
    sizes: Vec<Img>,
    srgb: bool,
}

impl Pic {
    fn new(img: Img, srgb: bool) -> Pic {
        let mut sizes = vec![img];
        while let Some(l) = sizes.last().filter(|l| l.w > 1 || l.h > 1) {
            let next = less(l, (l.w / 2).max(1), (l.h / 2).max(1), srgb);
            sizes.push(next);
        }
        Pic { sizes, srgb }
    }

    /// The light at a place, v down.
    fn at(&self, uv: Uv, size: usize, near: bool, wrap: Wrap) -> [f32; 4] {
        let l = &self.sizes[size.min(self.sizes.len() - 1)];
        let (w, h) = (l.w as i64, l.h as i64);
        let on = |i: i64, n: i64| match wrap {
            Wrap::Repeat => i.rem_euclid(n),
            Wrap::Clamp => i.clamp(0, n - 1),
            Wrap::Mirror => {
                let k = i.rem_euclid(2 * n);
                k.min(2 * n - 1 - k)
            }
        };
        let get = |i: i64, j: i64| {
            let p = l.px[(on(j, h) * w + on(i, w)) as usize];
            let c = |k: usize| if self.srgb { LIGHT[p[k] as usize] } else { f32::from(p[k]) / 255.0 };
            [c(0), c(1), c(2), f32::from(p[3]) / 255.0]
        };
        let (x, y) = (f64::from(uv[0]) * w as f64, f64::from(uv[1]) * h as f64);
        if near {
            return get(x.floor() as i64, y.floor() as i64);
        }
        let (x, y) = (x - 0.5, y - 0.5);
        let (i, j) = (x.floor() as i64, y.floor() as i64);
        let (s, t) = ((x - x.floor()) as f32, (y - y.floor()) as f32);
        let (a, b, c, d) = (get(i, j), get(i + 1, j), get(i, j + 1), get(i + 1, j + 1));
        from_fn(|k| (a[k] * (1.0 - s) + b[k] * s) * (1.0 - t) + (c[k] * (1.0 - s) + d[k] * s) * t)
    }
}

/// A smaller copy: every texel is the mean of those under it, colours as light and as much as they cover.
fn less(i: &Img, w: usize, h: usize, srgb: bool) -> Img {
    // texels under number `k` of `to`, and how much of each
    let under = |k: usize, of: usize, to: usize| {
        let (a, b) = ((k * of) as f64 / to as f64, ((k + 1) * of) as f64 / to as f64);
        (a as usize..(b.ceil() as usize).min(of)).map(move |x| (x, (b.min(x as f64 + 1.0) - a.max(x as f64)) as f32))
    };
    let one = |y: usize| {
        let rows: Vec<(usize, f32)> = under(y, i.h, h).collect();
        (0..w).map(move |x| {
            let (mut s, mut over, mut all, mut n) = ([0f32; 3], [0f32; 3], 0f32, 0f32);
            for (j, wy) in &rows {
                for (k, wx) in under(x, i.w, w) {
                    let (p, g) = (i.px[j * i.w + k], wx * wy);
                    let a = f32::from(p[3]) / 255.0 * g;
                    for c in 0..3 {
                        let v = if srgb { LIGHT[p[c] as usize] } else { f32::from(p[c]) / 255.0 };
                        s[c] += v * g;
                        over[c] += v * a;
                    }
                    all += a;
                    n += g;
                }
            }
            let c: V3 = if srgb && all > 0.0 { over.map(|v| v / all) } else { s.map(|v| v / n) };
            let c = c.map(|v| if srgb { srgb8(v) } else { byte(v) });
            [c[0], c[1], c[2], byte(all / n)]
        })
    };
    Img { w, h, px: (0..h).into_par_iter().flat_map_iter(one).collect() }
}

/// Cut out at `cut`, `now` shows as much of itself as `was`. By the mean alone strings of a net get thicker, and thin ones go.
fn as_full(was: &Img, now: &mut Img, cut: f32) {
    let part = drawn(was, true).filter(|a| *a >= cut).count() as f64 / (4 * was.px.len()) as f64;
    full(now, part, cut, true);
}

/// The alpha at four places of every texel, mixed with those beside it as when it is drawn. With `round` the picture repeats.
fn drawn(i: &Img, round: bool) -> impl Iterator<Item = f32> + '_ {
    let on = move |x: usize, n: usize| if round { x % n } else { x.min(n - 1) };
    let at = move |x: usize, y: usize| f32::from(i.px[on(y, i.h) * i.w + on(x, i.w)][3]) / 255.0;
    let less = move |x: usize, n: usize| if round { x + n - 1 } else { x.saturating_sub(1) };
    (0..4 * i.px.len()).map(move |k| {
        let (x, y) = (k / 4 % i.w, k / 4 / i.w);
        let (x2, y2) = (if k & 1 == 0 { x + 1 } else { less(x, i.w) }, if k & 2 == 0 { y + 1 } else { less(y, i.h) });
        (at(x, y) * 9.0 + (at(x2, y) + at(x, y2)) * 3.0 + at(x2, y2)) / 16.0
    })
}

/// Cut out at `cut`, `now` shows this part of itself.
pub(crate) fn full(now: &mut Img, part: f64, cut: f32, round: bool) {
    let mut all: Vec<f32> = drawn(now, round).collect();
    let n = (part * all.len() as f64).round() as usize;
    if n == 0 || n == all.len() {
        return;
    }
    let last = *all.select_nth_unstable_by(n - 1, |a, b| b.total_cmp(a)).1;
    for p in &mut now.px {
        p[3] = byte(f32::from(p[3]) / 255.0 * cut / last.max(0.01));
    }
}

/// Every picture that was read, by file and whether it is a colour.
#[derive(Default)]
pub(crate) struct Pics(HashMap<(String, bool), Arc<Pic>>);

impl Pics {
    fn get(&mut self, assets: &mut Assets, r: &AssetRef, srgb: bool) -> Result<Arc<Pic>, String> {
        let key = (r.to_string(), srgb);
        if let Some(p) = self.0.get(&key) {
            return Ok(p.clone());
        }
        // one that was just made is no file yet
        let b = match assets.made.get(&r.file) {
            Some(b) => b.clone(),
            None => crate::mask::bytes(assets, r)?,
        };
        let p = Arc::new(Pic::new(decode(&b).map_err(|e| format!("{r}: {e}"))?, srgb));
        self.0.insert(key, p.clone());
        Ok(p)
    }
}

/// The file of a picture, and how such a file ends; `good` is the quality of a JPEG, `web` as in [`Want`].
fn file(i: &Img, good: u8, web: bool) -> Result<(&'static str, Vec<u8>), String> {
    let mut out = vec![];
    let (w, h) = (i.w as u32, i.h as u32);
    if i.px.iter().any(|p| p[3] < 255) {
        let e = image::codecs::png::PngEncoder::new(&mut out);
        image::ImageEncoder::write_image(e, i.px.as_flattened(), w, h, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())?;
        return Ok(("png", out));
    }
    let rgb: Vec<u8> = i.px.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    // a few flat colours are smaller and cleaner as PNG
    let mut colors = HashSet::new();
    let small = i.w.max(i.h) <= 64 || i.px.iter().all(|p| colors.len() <= 256 && (colors.contains(p) || colors.insert(*p)));
    if small {
        let e = image::codecs::png::PngEncoder::new(&mut out);
        image::ImageEncoder::write_image(e, &rgb, w, h, image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())?;
        return Ok(("png", out));
    }
    // the colours as sharp as the light, and tables made for this picture: they cost time once and nothing else
    let mut e = jpeg_encoder::Encoder::new(&mut out, good);
    e.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
    e.set_optimized_huffman_tables(true);
    e.set_progressive(web);
    e.encode(&rgb, i.w as u16, i.h as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| e.to_string())?;
    Ok(("jpg", out))
}

/// Keeps a picture for the file that is being made, by a name of its own.
/// A colour picture that is `gain` times as bright, as a file of its own.
pub(crate) fn keep_picture(assets: &mut Assets, had: &mut Pics, src: &AssetRef, gain: f32, name: &str, want: &Want) -> Result<AssetRef, String> {
    let pic = had.get(assets, src, true)?;
    let i = &pic.sizes[0];
    let px = i.px.iter().map(|c| [0, 1, 2, 3].map(|k| if k == 3 { c[3] } else { srgb8(LIGHT[c[k] as usize] * gain) })).collect();
    Ok(keep(assets, name, file(&Img { w: i.w, h: i.h, px }, good(TexSlot::Base, want.web), want.web)?))
}

fn keep(assets: &mut Assets, name: &str, f: (&str, Vec<u8>)) -> AssetRef {
    let word: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).collect();
    let mut file = format!("{word}.{}", f.0);
    let mut k = 2;
    while assets.made.contains_key(&file) {
        file = format!("{word}_{k}.{}", f.0);
        k += 1;
    }
    assets.made.insert(file.clone(), f.1);
    AssetRef { file, frag: String::new() }
}

// ---------------------------------------------------------------- one point

/// A triangle of the mesh as it was.
pub(crate) struct Face<'a> {
    own: &'a Own,
    p: [V3; 3],
    world: [V3; 3],
    n: [V3; 3],
    uv: [[Uv; 3]; 2],
    color: [[f32; 4]; 3],
}

/// A place on it.
pub(crate) struct Spot<'a> {
    face: &'a Face<'a>,
    at: At,
    uv: [Uv; 2],
    color: [f32; 4],
}

fn bend(uv: &[Uv; 3], w: V3) -> Uv {
    from_fn(|k| uv[0][k] * w[0] + uv[1][k] * w[1] + uv[2][k] * w[2])
}

fn flat(uv: &[Uv; 3]) -> f32 {
    ((uv[1][0] - uv[0][0]) * (uv[2][1] - uv[0][1]) - (uv[2][0] - uv[0][0]) * (uv[1][1] - uv[0][1])).abs()
}

impl<'a> Face<'a> {
    pub fn new(d: &PrimData, t: [u32; 3], own: &'a Own) -> Face<'a> {
        let t = t.map(|i| i as usize);
        let p = t.map(|i| d.positions[i]);
        Face {
            own,
            p,
            world: p.map(|p| point(&own.world, p)),
            n: t.map(|i| d.normals[i]),
            uv: [t.map(|i| d.uv0.get(i).copied().unwrap_or_default()), t.map(|i| d.uv1.get(i).copied().unwrap_or_default())],
            color: t.map(|i| d.colors.get(i).copied().unwrap_or([1.0; 4])),
        }
    }

    /// The way it looks, in the world, on the side of its normals.
    pub fn up(&self) -> Option<V3> {
        let n = cross(sub(self.world[1], self.world[0]), sub(self.world[2], self.world[0]));
        (len(n) > 0.0).then(|| crate::leaves::along(unit(n), turn(&self.own.out, self.n[0])))
    }

    pub fn spot(&'a self, w: V3) -> Spot<'a> {
        let o = self.own;
        let (p, n) = (blend(&self.p, w), unit(blend(&self.n, w)));
        let q = point(&o.back, p);
        let uv = [bend(&self.uv[0], w), bend(&self.uv[1], w)];
        let normal = unit(turn(&o.out, n));
        let (tan, bitan) = if flat(&self.uv[0]) < 1e-14 { ([0.0; 3], [0.0; 3]) } else { frame(&self.world, &self.uv[0], normal) };
        Spot {
            face: self,
            uv,
            color: from_fn(|k| self.color[0][k] * w[0] + self.color[1][k] * w[1] + self.color[2][k] * w[2]),
            at: At {
                pos: point(&o.world, p),
                obj: from_fn(|k| q[k] * o.size[k]),
                gen: from_fn(|k| (q[k] - o.lo[k]) * o.per[k]),
                normal,
                own_normal: unit(turn(&o.own, n)),
                uv: [uv[0][0], 1.0 - uv[0][1]],
                place: o.place,
                rnd: o.rnd,
                tan,
                bitan,
                ..At::default()
            },
        }
    }
}

impl Spot<'_> {
    /// Where it is in the world.
    pub fn pos(&self) -> V3 {
        self.at.pos
    }
}

/// A place that is nothing but its UVs: on a level square, a metre wide, that has them.
fn only(uv: Uv) -> Spot<'static> {
    Spot {
        face: &LEVEL,
        uv: [uv; 2],
        color: [1.0; 4],
        at: At {
            pos: [31.7, -12.3, 5.1],
            obj: [0.37, 2.9, -1.3],
            gen: [0.21, 0.83, 0.55],
            normal: [0.0, 0.0, 1.0],
            own_normal: [0.0, 0.0, 1.0],
            uv: [uv[0], 1.0 - uv[1]],
            place: [30.0, -11.0, 4.0],
            rnd: 0.618,
            tan: [1.0, 0.0, 0.0],
            bitan: [0.0, 1.0, 0.0],
            ..At::default()
        },
    }
}

/// What is seen at a place; the normal is in the world.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Seen {
    pub base: [f32; 4],
    pub metal: f32,
    pub rough: f32,
    pub ao: f32,
    emit: V3,
    pub n: V3,
    /// Height of the bump, metres.
    h: f32,
}

impl Seen {
    pub fn mean(of: &[Seen]) -> Seen {
        let k = 1.0 / of.len().max(1) as f32;
        Seen::blend(of.iter().map(|s| (s, k)))
    }

    pub fn blend<'a>(of: impl Iterator<Item = (&'a Seen, f32)>) -> Seen {
        let mut s = Seen::default();
        for (x, k) in of {
            (0..4).for_each(|i| s.base[i] += x.base[i] * k);
            (s.metal, s.rough, s.ao, s.h) = (s.metal + x.metal * k, s.rough + x.rough * k, s.ao + x.ao * k, s.h + x.h * k);
            (s.emit, s.n) = (add(s.emit, mul(x.emit, k)), add(s.n, mul(x.n, k)));
        }
        s.n = unit(s.n);
        s
    }

    /// Everything but the normal and the height, as steps an eye may just see.
    fn steps(&self, peak: f32) -> [f32; 10] {
        let s = |x: f32| x.clamp(0.0, 1.0).powf(1.0 / 2.2);
        let e = self.emit.map(|e| s(e / peak.max(1e-6)));
        [s(self.base[0]), s(self.base[1]), s(self.base[2]), self.base[3], self.metal, self.rough, self.ao, e[0], e[1], e[2]]
    }
}

/// Which copy of each picture is read.
#[derive(Clone, Default)]
pub(crate) struct Sizes {
    own: Vec<usize>,
    prog: Vec<usize>,
}

/// A material that can be asked.
pub(crate) struct Eval {
    pub m: Material,
    prog: Option<Program>,
    pics: Vec<Arc<Pic>>,
    own: Vec<(Tex, Arc<Pic>)>,
}

/// Where a picture of the material is read.
fn place(t: &Tex, uv: Uv) -> Uv {
    t.xf.map_or(uv, |x| x.at(uv))
}

impl Eval {
    pub fn new(m: &Material, want: &Want, assets: &mut Assets, had: &mut Pics) -> Result<Eval, String> {
        let mut prog = None;
        if let Some(g) = &m.graph {
            let mut p = kiln_mat::whole(g, m).map_err(|e| format!("material {}: {}", m.name, e.msg))?;
            p.clock(want.seconds, want.frame);
            prog = Some(p);
        }
        let mut pics = vec![];
        for i in prog.iter().flat_map(|p| &p.images) {
            pics.push(had.get(assets, &AssetRef::parse(&i.file), i.srgb)?);
        }
        // what the graph sets and never reads is not needed
        let (sets, reads) = prog.as_ref().map_or((0, 0), |p| (p.channels, p.words.get(7).copied().unwrap_or(0)));
        let mut own = vec![];
        for t in &m.tex {
            let need = match t.slot {
                TexSlot::Base => sets & 1 == 0 || reads & 9 != 0 || (m.alpha != AlphaMode::Opaque && sets >> 7 & 1 == 0),
                TexSlot::Mr => sets & 6 != 6 || reads & 6 != 0,
                TexSlot::Normal => sets & 8 == 0,
                TexSlot::Emit => sets >> 5 & 1 == 0 || reads & 16 != 0,
                TexSlot::Ao => true,
                _ => false,
            };
            if need {
                own.push((t.clone(), had.get(assets, &t.src, matches!(t.slot, TexSlot::Base | TexSlot::Emit))?));
            }
        }
        Ok(Eval { m: m.clone(), prog, pics, own })
    }

    fn bumps(&self) -> bool {
        self.prog.as_ref().is_some_and(|p| p.channels >> 4 & 1 != 0)
    }

    /// The material's own values, and what the graph asks about.
    fn bare(&self, s: &Spot, z: &Sizes) -> (Seen, At) {
        let m = &self.m;
        let get = |slot: TexSlot| {
            let k = self.own.iter().position(|x| x.0.slot == slot)?;
            let (t, p) = &self.own[k];
            let near = t.filter == Filter::Nearest;
            let size = if near { 0 } else { z.own.get(k).copied().unwrap_or(0) };
            Some((p.at(place(t, s.uv[(t.uv as usize).min(1)]), size, near, t.wrap), t))
        };
        let full = |slot: TexSlot| get(slot).map_or([1.0; 4], |x| x.0);
        let (b, mr, e) = (full(TexSlot::Base), full(TexSlot::Mr), full(TexSlot::Emit));
        let c = if m.vertex_color { s.color } else { [1.0; 4] };
        let base = from_fn(|k| m.base[k] * b[k] * c[k]);
        let emit: V3 = from_fn(|k| m.emit[k] * e[k]);
        let mut n = s.at.normal;
        if let Some((v, t)) = get(TexSlot::Normal) {
            let uv = s.face.uv[(t.uv as usize).min(1)].map(|u| place(t, u));
            if flat(&uv) > 1e-14 {
                let (x, y) = frame(&s.face.world, &uv, n);
                let v = [0, 1, 2].map(|k| v[k] * 2.0 - 1.0);
                n = unit(add(add(mul(x, v[0] * m.normal_scale), mul(y, v[1] * m.normal_scale)), mul(n, v[2].max(0.05))));
            }
        }
        let o = Seen {
            base,
            metal: m.metal * mr[2],
            rough: m.rough * mr[1],
            ao: 1.0 + m.ao * (full(TexSlot::Ao)[0] - 1.0),
            emit: mul(emit, m.emit_strength),
            n,
            h: 0.0,
        };
        (o, At { base, metal: o.metal, rough: o.rough, emit, ..s.at })
    }

    /// Is there anything at this place of a triangle, or did a picture cut it out? Only for a material without a graph.
    pub fn there(&self, d: &PrimData, t: &[u32; 3], w: V3) -> bool {
        let m = &self.m;
        if m.alpha != AlphaMode::Mask {
            return true;
        }
        let mix = |of: &dyn Fn(usize) -> f32| (0..3).map(|k| of(t[k] as usize) * w[k]).sum::<f32>();
        let mut a = m.base[3];
        if m.vertex_color {
            a *= mix(&|i| d.colors.get(i).map_or(1.0, |c| c[3]));
        }
        if let Some((x, p)) = self.own.iter().find(|x| x.0.slot == TexSlot::Base) {
            let of = if x.uv == 0 { &d.uv0 } else { &d.uv1 };
            let uv = [0, 1].map(|k| mix(&|i| of.get(i).map_or(0.0, |u| u[k])));
            a *= p.at(place(x, uv), 0, x.filter == Filter::Nearest, x.wrap)[3];
        }
        a >= m.cutoff
    }

    /// What is seen at a place, and all the graph sets there by number.
    fn all(&self, s: &Spot, z: &Sizes) -> (Seen, [Option<[f32; 4]>; 17]) {
        let (mut o, at) = self.bare(s, z);
        let mut c = [None; 17];
        if let Some(p) = &self.prog {
            let look = |i: usize, uv: Uv, near: bool| {
                let size = if near { 0 } else { z.prog.get(i).copied().unwrap_or(0) };
                self.pics[i].at([uv[0], 1.0 - uv[1]], size, near, Wrap::Repeat)
            };
            c = p.surface(&at, &look);
            if let Some(v) = c[0] {
                o.base[..3].copy_from_slice(&v[..3]);
            }
            o.metal = c[1].map_or(o.metal, |v| v[0]);
            o.rough = c[2].map_or(o.rough, |v| v[0]);
            o.base[3] = c[7].map_or(o.base[3], |v| v[0]);
            if let Some(v) = c[3].map(|v| [v[0], v[1], v[2]]).filter(|v| len(*v) > 1e-6) {
                o.n = unit(v);
            }
            if let Some(v) = c[5] {
                o.emit = [v[0], v[1], v[2]];
            }
            // in the one program, or in its own where they do not fit into one
            o.h = c[4].map_or_else(|| if p.has_bump() { p.bump(&at, &look) } else { 0.0 }, |v| v[0]);
        }
        o.base = o.base.map(|v| v.clamp(0.0, 1.0));
        (o.metal, o.rough, o.ao) = (o.metal.clamp(0.0, 1.0), o.rough.clamp(0.015, 1.0), o.ao.clamp(0.0, 1.0));
        o.emit = o.emit.map(|v| v.max(0.0));
        (o, c)
    }

    pub fn at(&self, s: &Spot, z: &Sizes) -> Seen {
        self.all(s, z).0
    }

    /// The copies to read where two places are as far apart as those of each pair.
    pub fn sizes(&self, pairs: &[[Spot; 2]]) -> Sizes {
        let px = |p: &Pic, a: Uv, b: Uv| ((a[0] - b[0]) * p.sizes[0].w as f32).hypot((a[1] - b[1]) * p.sizes[0].h as f32);
        let fit = |v: &mut Vec<f32>| {
            v.sort_by(f32::total_cmp);
            (v.get(v.len() * 3 / 4).copied().unwrap_or(0.0).max(1.0).log2() + 0.25) as usize
        };
        let own = self.own.iter().map(|(t, p)| {
            let k = (t.uv as usize).min(1);
            fit(&mut pairs.iter().map(|[a, b]| px(p, place(t, a.uv[k]), place(t, b.uv[k]))).collect())
        });
        let own = own.collect();
        let mut far: Vec<Vec<f32>> = vec![vec![]; self.pics.len()];
        if let Some(p) = self.prog.as_ref().filter(|_| !far.is_empty()) {
            let none = Sizes::default();
            let asked = |s: &Spot| {
                let list = Mutex::new(vec![]);
                let look = |i: usize, uv: Uv, near: bool| {
                    list.lock().unwrap_or_else(|e| e.into_inner()).push((i, uv));
                    self.pics[i].at([uv[0], 1.0 - uv[1]], 0, near, Wrap::Repeat)
                };
                let at = self.bare(s, &none).1;
                p.surface(&at, &look);
                if p.has_bump() {
                    p.bump(&at, &look);
                }
                list.into_inner().unwrap_or_else(|e| e.into_inner())
            };
            for [a, b] in pairs {
                for ((i, a), (_, b)) in asked(a).into_iter().zip(asked(b)) {
                    far[i].push(px(&self.pics[i], a, b));
                }
            }
        }
        Sizes { own, prog: far.iter_mut().map(fit).collect() }
    }

    /// How fast the pictures of the graph go by where the UVs move by 1.
    fn repeats(&self) -> Vec<f32> {
        let Some(p) = &self.prog else { return vec![] };
        let asked = |uv: Uv| {
            let list = Mutex::new(vec![]);
            let look = |_: usize, uv: Uv, _: bool| {
                list.lock().unwrap_or_else(|e| e.into_inner()).push(uv);
                [0.5; 4]
            };
            let at = self.bare(&only(uv), &Sizes::default()).1;
            p.surface(&at, &look);
            if p.has_bump() {
                p.bump(&at, &look);
            }
            list.into_inner().unwrap_or_else(|e| e.into_inner())
        };
        let (a, b) = (asked([0.31, 0.47]), asked([0.41, 0.47]));
        a.iter().zip(&b).map(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]) * 10.0).collect()
    }
}

static LEVEL: LazyLock<Face<'static>> = LazyLock::new(|| {
    static HERE: LazyLock<Own> = LazyLock::new(|| {
        let i = math::IDENTITY;
        Own::new(&Whose { into: i, world: i, size: [1.0; 3], lo: [0.0; 3], hi: [1.0; 3], rnd: 0.618 })
    });
    let p = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let uv = [[0.0, 0.0], [1.0, 0.0], [0.0, -1.0]];
    Face { own: &HERE, p, world: p, n: [[0.0, 0.0, 1.0]; 3], uv: [uv; 2], color: [[1.0; 4]; 3] }
});

// ---------------------------------------------------------------- what a material does

/// What it does on the surfaces that have it.
enum Kind {
    /// The same everywhere.
    Same(Seen),
    /// Repeats when the UVs go on by so much, and knows nothing else.
    Tile(f32),
    Wide,
}

pub(crate) fn area(d: &PrimData, t: &[u32; 3]) -> f32 {
    let p = t.map(|i| d.positions[i as usize]);
    len(cross(sub(p[1], p[0]), sub(p[2], p[0]))) * 0.5
}

/// `n` places spread evenly over triangles: which one, and where in it.
fn spread(areas: &[f32], n: usize) -> Vec<(usize, V3)> {
    let all: f64 = areas.iter().map(|a| f64::from(*a)).sum();
    if all <= 0.0 || all.is_nan() {
        return vec![];
    }
    let (mut out, mut sum, mut t) = (Vec::with_capacity(n), f64::from(areas[0]), 0);
    for k in 0..n {
        let to = (k as f64 + 0.5) / n as f64 * all;
        while sum < to && t + 1 < areas.len() {
            t += 1;
            sum += f64::from(areas[t]);
        }
        let [mut u, mut v] = even(k);
        if u + v > 1.0 {
            (u, v) = (1.0 - u, 1.0 - v);
        }
        out.push((t, [1.0 - u - v, u, v]));
    }
    out
}

/// A place a little beside another one on the same face, `by` metres in the world.
fn beside(f: &Face, w: V3, by: f32) -> V3 {
    let e: [f32; 3] = from_fn(|k| len(sub(f.world[(k + 1) % 3], f.world[k])));
    let k = (0..3).fold(0, |m, k| if e[k] > e[m] { k } else { m });
    let s = by / e[k].max(1e-9);
    let mut w = w;
    (w[k], w[(k + 1) % 3]) = (w[k] - s, w[(k + 1) % 3] + s);
    w
}

/// Whether the same is seen at all of these places, and then what.
fn same(e: &Eval, at: &[(Face, V3)]) -> Option<Seen> {
    let none = Sizes::default();
    let seen: Vec<(Seen, bool)> = (at.par_iter())
        .map(|(f, w)| {
            let s = f.spot(*w);
            let a = e.at(&s, &none);
            let mut level = dot(a.n, s.at.normal) > 0.999_95;
            if level && e.bumps() {
                let b = f.spot(beside(f, *w, 0.0004));
                let by = len(sub(b.at.pos, s.at.pos)).max(1e-9);
                level = (e.at(&b, &none).h - a.h).abs() < 0.004 * by;
            }
            (a, level)
        })
        .collect();
    if seen.iter().any(|s| !s.1) {
        return None;
    }
    let seen: Vec<Seen> = seen.into_iter().map(|s| s.0).collect();
    let peak = seen.iter().flat_map(|s| s.emit).fold(0.0, f32::max);
    let (mut lo, mut hi) = ([f32::MAX; 10], [f32::MIN; 10]);
    for s in &seen {
        for (k, v) in s.steps(peak).into_iter().enumerate() {
            (lo[k], hi[k]) = (lo[k].min(v), hi[k].max(v));
        }
    }
    (0..10).all(|k| hi[k] - lo[k] <= SAME).then(|| Seen::mean(&seen))
}

/// The step in the UVs after which the material begins anew, if it knows nothing but them.
fn period(e: &Eval, at: &[(Face, V3)]) -> Option<f32> {
    let none = Sizes::default();
    let peak = at.par_iter().map(|(f, w)| e.at(&f.spot(*w), &none).emit.into_iter().fold(0.0, f32::max)).reduce(|| 0.0, f32::max);
    // as seen along the UVs
    let along = |s: &Spot, o: &Seen| [dot(o.n, s.at.tan), dot(o.n, s.at.bitan), dot(o.n, s.at.normal)];
    let alike = |a: &Seen, b: &Seen, na: V3, nb: V3| {
        let (x, y) = (a.steps(peak), b.steps(peak));
        (0..10).all(|k| (x[k] - y[k]).abs() < 0.004) && len(sub(na, nb)) < 0.01 && (a.h - b.h).abs() < 1e-5
    };
    let one = |(f, w): &(Face, V3)| {
        let (s, t) = (f.spot(*w), only(bend(&f.uv[0], *w)));
        if s.at.tan == [0.0; 3] {
            return false;
        }
        let (a, b) = (e.at(&s, &none), e.at(&t, &none));
        alike(&a, &b, along(&s, &a), along(&t, &b))
    };
    if at.is_empty() || !at.par_iter().all(one) {
        return None;
    }
    let mut steps: Vec<f32> = [16.0, 12.0, 10.0, 8.0, 6.0, 5.0, 4.0, 3.0, 2.0, 1.0].map(|k: f32| 1.0 / k).to_vec();
    steps.extend([2.0, 3.0, 4.0]);
    for s in e.repeats().into_iter().filter(|s| *s > 1e-3) {
        steps.extend([1.0, 2.0, 3.0, 4.0].map(|k| k / s));
    }
    steps.retain(|p| (0.002..=64.0).contains(p));
    steps.sort_by(f32::total_cmp);
    steps.dedup_by(|a, b| (*a - *b).abs() < 1e-5 * *b);
    let again = |p: f32| {
        (0..FEW).into_par_iter().all(|k| {
            let uv = even(k).map(|x| x * 3.0 - 1.0);
            let see = |uv: Uv| {
                let s = only(uv);
                let o = e.at(&s, &none);
                (o, along(&s, &o))
            };
            let (a, na) = see(uv);
            // far steps too: what changes slowly looks the same after a short one
            let by = p * [1.0, 5.0, 17.0, 33.0][k % 4];
            [[uv[0] + by, uv[1]], [uv[0], uv[1] + by]].into_iter().all(|q| {
                let (b, nb) = see(q);
                alike(&a, &b, na, nb)
            })
        })
    };
    steps.into_iter().find(|p| again(*p))
}

/// Channels that stay one number each, and where a material keeps them.
#[allow(clippy::type_complexity)]
const MORE: [(usize, fn(&mut Material) -> &mut f32); 7] = [
    (8, |m| &mut m.clearcoat),
    (9, |m| &mut m.clearcoat_rough),
    (10, |m| &mut m.transmission),
    (11, |m| &mut m.ior),
    (12, |m| &mut m.specular),
    (14, |m| &mut m.aniso),
    (15, |m| &mut m.aniso_rot),
];

/// `m` without its graph and pictures, with the means of what the graph sets beside colour, gloss, light and normal.
fn stripped(e: &Eval, at: &[(Face, V3)], left: &mut Left) -> Material {
    let mut m = Material { graph: None, vertex_color: false, normal_scale: 1.0, ..e.m.clone() };
    m.tex.clear();
    let sets = e.prog.as_ref().map_or(0, |p| p.channels) & 0xff00;
    if sets == 0 || at.is_empty() {
        return m;
    }
    let none = Sizes::default();
    let all: Vec<[Option<[f32; 4]>; 17]> = at.par_iter().map(|(f, w)| e.all(&f.spot(*w), &none).1).collect();
    let mean = |c: usize, k: usize| all.iter().filter_map(|a| a[c]).map(|v| v[k]).sum::<f32>() / all.len() as f32;
    for (c, of) in MORE.iter().filter(|x| sets >> x.0 & 1 != 0) {
        let v = mean(*c, 0);
        if all.iter().filter_map(|a| a[*c]).any(|x| (x[0] - v).abs() > 0.1) {
            left.add("changes of coat, glass or shine over a surface (the mean stays)");
        }
        *of(&mut m) = v;
    }
    if sets >> 13 & 1 != 0 {
        m.specular_color = from_fn(|k| mean(13, k).max(0.0));
    }
    (m.clearcoat, m.clearcoat_rough) = (m.clearcoat.clamp(0.0, 1.0), m.clearcoat_rough.clamp(0.0, 1.0));
    (m.transmission, m.ior, m.specular) = (m.transmission.clamp(0.0, 1.0), m.ior.clamp(1.0, 4.0), m.specular.max(0.0));
    m
}

/// `m` with these numbers.
fn numbers(m: &mut Material, s: &Seen) {
    (m.base, m.metal, m.rough) = (s.base, s.metal, s.rough);
    let peak = s.emit.into_iter().fold(0.0, f32::max);
    (m.emit, m.emit_strength) = if peak > 1e-5 { (s.emit.map(|e| e / peak), peak) } else { ([0.0; 3], 1.0) };
}

// ---------------------------------------------------------------- a sheet of pictures

pub(crate) struct Texel {
    pub s: Seen,
    /// The normal along the UVs.
    pub n: V3,
}

/// The pictures of one material while they are drawn.
pub(crate) struct Sheet {
    n: usize,
    pub base: Vec<[u8; 4]>,
    gloss: Vec<[u8; 4]>,
    normal: Vec<[u8; 4]>,
    emit: Vec<V3>,
    pub on: Vec<bool>,
    /// Texels between two pieces; a tile has none and no end.
    free: usize,
}

impl Sheet {
    /// `corner` gives what is at the upper left corner of a texel, `texel` gets its four corners in the order of [`CORNERS`]. The
    /// lower and right edges of the sheet are corners too.
    pub fn draw<C: Send>(n: usize, free: usize, corner: impl Fn(usize, usize) -> C + Sync, texel: impl Fn(usize, usize, [&C; 4]) -> Option<Texel> + Sync) -> Sheet {
        let size = n * n;
        let mut s = Sheet { n, base: vec![[0; 4]; size], gloss: vec![[0; 4]; size], normal: vec![[0; 4]; size], emit: vec![[0.0; 3]; size], on: vec![false; size], free };
        // so many rows at once: the corners between two bands are drawn twice
        let band = 16 * n;
        let bands = s.base.par_chunks_mut(band).zip(s.gloss.par_chunks_mut(band)).zip(s.normal.par_chunks_mut(band)).zip(s.emit.par_chunks_mut(band)).zip(s.on.par_chunks_mut(band));
        bands.enumerate().with_max_len(1).for_each(|(b, ((((base, gloss), normal), emit), on))| {
            let line = |y: usize| -> Vec<C> { (0..=n).map(|x| corner(x, y)).collect() };
            let mut above = line(b * 16);
            for (k, base) in base.chunks_mut(n).enumerate() {
                let (y, at) = (b * 16 + k, k * n);
                let below = line(y + 1);
                for x in 0..n {
                    let Some(t) = texel(x, y, [&above[x], &above[x + 1], &below[x], &below[x + 1]]) else { continue };
                    let c = t.s.base;
                    base[x] = [srgb8(c[0]), srgb8(c[1]), srgb8(c[2]), byte(c[3])];
                    gloss[at + x] = [byte(t.s.ao), byte(t.s.rough), byte(t.s.metal), 255];
                    normal[at + x] = [byte(t.n[0] * 0.5 + 0.5), byte(t.n[1] * 0.5 + 0.5), byte(t.n[2] * 0.5 + 0.5), 255];
                    (emit[at + x], on[at + x]) = (t.s.emit, true);
                }
                above = below;
            }
        });
        s
    }

    /// Colours run a little over the edges of the pieces, the rest gets the mean, so views from afar blend in nothing strange.
    pub fn grow(&mut self) {
        let n = self.n;
        let mut on = std::mem::take(&mut self.on);
        let mut edge: Vec<u32> = (0..(n * n) as u32).filter(|i| on[*i as usize]).collect();
        self.on = on.clone();
        if edge.len() == n * n || edge.is_empty() {
            return;
        }
        let mean = |v: &[[u8; 4]]| {
            let mut s = [0u64; 4];
            edge.iter().for_each(|i| (0..4).for_each(|k| s[k] += u64::from(v[*i as usize][k])));
            s.map(|x| (x / edge.len() as u64) as u8)
        };
        let all = [mean(&self.base), mean(&self.gloss), mean(&self.normal)];
        let light = edge.iter().fold([0.0; 3], |s, i| add(s, mul(self.emit[*i as usize], 1.0 / edge.len() as f32)));
        for _ in 0..2 * GUTTER {
            let mut next = vec![];
            for i in edge {
                let (x, y) = (i as usize % n, i as usize / n);
                for j in [y * n + (x + 1) % n, y * n + (x + n - 1) % n, (y + 1) % n * n + x, (y + n - 1) % n * n + x] {
                    if !std::mem::replace(&mut on[j], true) {
                        let i = i as usize;
                        (self.base[j], self.gloss[j], self.normal[j], self.emit[j]) = (self.base[i], self.gloss[i], self.normal[i], self.emit[i]);
                        next.push(j as u32);
                    }
                }
            }
            edge = next;
        }
        for j in (0..n * n).filter(|j| !on[*j]) {
            (self.base[j], self.gloss[j], self.normal[j], self.emit[j]) = (all[0], all[1], all[2], light);
        }
    }

    /// Least and most of every number where the surface is.
    fn range(&self, v: &[[u8; 4]]) -> [[u8; 2]; 4] {
        let mut r = [[255u8, 0]; 4];
        for (p, _) in v.iter().zip(&self.on).filter(|x| *x.1) {
            (0..4).for_each(|k| r[k] = [r[k][0].min(p[k]), r[k][1].max(p[k])]);
        }
        r
    }

    /// As a file, no larger than what is on it needs.
    fn put(&self, px: Vec<[u8; 4]>, slot: TexSlot, name: &str, web: bool, assets: &mut Assets) -> Result<AssetRef, String> {
        let mut i = Img { w: self.n, h: self.n, px };
        let mut free = self.free;
        let mut on = std::borrow::Cow::Borrowed(&self.on);
        while i.w > 16 && free > 1 && plain(&i, &on) {
            let w = i.w;
            let whole = |k: usize| [0, 1, w, w + 1].iter().all(|j| on[k / (w / 2) * 2 * w + k % (w / 2) * 2 + j]);
            on = std::borrow::Cow::Owned((0..w / 2 * (i.h / 2)).map(whole).collect());
            i = less(&i, i.w / 2, i.h / 2, matches!(slot, TexSlot::Base | TexSlot::Emit));
            free /= 2;
        }
        Ok(keep(assets, name, file(&i, good(slot, web), web)?))
    }

    /// Gives `m` these pictures, and numbers where a picture would say the same everywhere.
    pub fn dress(mut self, m: &mut Material, name: &str, web: bool, assets: &mut Assets) -> Result<(), String> {
        let tex = |slot: TexSlot, src: AssetRef| Tex { slot, src, uv: 0, xf: None, wrap: Wrap::Repeat, filter: Filter::Linear };
        let level = |r: &[u8; 2]| r[1].saturating_sub(r[0]) <= 1;
        let mid = |r: &[u8; 2]| (f32::from(r[0]) + f32::from(r[1])) / 510.0;
        // colour
        let r = self.range(&self.base);
        m.base = [1.0; 4];
        if level(&r[3]) {
            m.base[3] = mid(&r[3]);
            self.base.iter_mut().for_each(|p| p[3] = 255);
        }
        if r.iter().all(level) {
            (0..3).for_each(|k| m.base[k] = linear(mid(&r[k])));
        } else {
            let px = std::mem::take(&mut self.base);
            m.tex.push(tex(TexSlot::Base, self.put(px, TexSlot::Base, &format!("{name}_color"), web, assets)?));
        }
        // red: how much light reaches it, green: roughness, blue: metal
        let r = self.range(&self.gloss);
        for (k, v) in [(1, &mut m.rough), (2, &mut m.metal)] {
            *v = 1.0;
            if level(&r[k]) {
                *v = mid(&r[k]);
                self.gloss.iter_mut().for_each(|p| p[k] = 255);
            }
        }
        m.ao = 1.0;
        if !r[..3].iter().all(level) {
            let px = std::mem::take(&mut self.gloss);
            let src = self.put(px, TexSlot::Mr, &format!("{name}_gloss"), web, assets)?;
            if !level(&r[1]) || !level(&r[2]) {
                m.tex.push(tex(TexSlot::Mr, src.clone()));
            }
            if !level(&r[0]) {
                m.tex.push(tex(TexSlot::Ao, src));
            }
        }
        let r = self.range(&self.normal);
        if r[0][0] < 126 || r[0][1] > 129 || r[1][0] < 126 || r[1][1] > 129 {
            let px = std::mem::take(&mut self.normal);
            m.tex.push(tex(TexSlot::Normal, self.put(px, TexSlot::Normal, &format!("{name}_normal"), web, assets)?));
        }
        let peak = self.emit.iter().zip(&self.on).filter(|x| *x.1).flat_map(|x| *x.0).fold(0.0, f32::max);
        (m.emit, m.emit_strength) = ([0.0; 3], 1.0);
        if peak > 1e-4 {
            let px: Vec<[u8; 4]> = self.emit.iter().map(|e| e.map(|v| srgb8(v / peak))).map(|c| [c[0], c[1], c[2], 255]).collect();
            let r = self.range(&px);
            (m.emit, m.emit_strength) = ([1.0; 3], peak);
            if r.iter().all(level) {
                m.emit = from_fn(|k| linear(mid(&r[k])));
            } else {
                m.tex.push(tex(TexSlot::Emit, self.put(px, TexSlot::Emit, &format!("{name}_light"), web, assets)?));
            }
        }
        m.tex.sort_by_key(|t| t.slot);
        Ok(())
    }
}

/// Would half as many texels show the same? Only where no two neighbours on the surface differ much: an edge that runs between two
/// texels gets soft too.
fn plain(i: &Img, on: &[bool]) -> bool {
    let far = |a: usize, b: usize| on[b] && (0..4).any(|k| i.px[a][k].abs_diff(i.px[b][k]) > 5);
    let row = |y: usize| {
        let (mut all, mut off) = (0, 0);
        for x in 0..i.w {
            let a = y * i.w + x;
            if on[a] {
                all += 1;
                off += usize::from((x + 1 < i.w && far(a, a + 1)) || (y + 1 < i.h && far(a, a + i.w)));
            }
        }
        (all, off)
    };
    let (all, off) = (0..i.h).into_par_iter().map(row).reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    off * 2000 <= all
}

/// The normal with the slope of the bump in it. Four places round a texel, in the order of [`FOUR`] and [`CORNERS`], and what is there.
fn tilted(n: V3, at: [V3; 4], h: [f32; 4]) -> V3 {
    let (ex, ey) = (sub(add(at[1], at[3]), add(at[0], at[2])), sub(add(at[2], at[3]), add(at[0], at[1])));
    let (hx, hy) = (h[1] + h[3] - h[0] - h[2], h[2] + h[3] - h[0] - h[1]);
    let (a, b, c) = (dot(ex, ex), dot(ex, ey), dot(ey, ey));
    let det = a * c - b * b;
    if det.is_nan() || det <= a * c * 1e-6 {
        return n;
    }
    let g = add(mul(ex, (hx * c - hy * b) / det), mul(ey, (hy * a - hx * b) / det));
    unit(sub(n, sub(g, mul(n, dot(n, g)))))
}

/// Four places in a texel.
const FOUR: [Uv; 4] = [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75], [0.75, 0.75]];
const CORNERS: [Uv; 4] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];

/// One set of pictures that repeats, `step` of the UVs wide, on a surface that shows so much of them on a metre.
fn tile(e: &Eval, step: f32, n: usize, per: f32) -> Sheet {
    let uv = |x: f32, y: f32| [x / n as f32 * step, y / n as f32 * step];
    let pairs: Vec<[Spot; 2]> = (0..64).map(|k| even(k).map(|x| x * n as f32)).map(|p| [only(uv(p[0], p[1])), only(uv(p[0] + 0.5, p[1]))]).collect();
    let z = e.sizes(&pairs);
    let wide = step / n as f32 / per.max(1e-9);
    Sheet::draw(n, usize::MAX, |_, _| (), |x, y, _| {
        let four = FOUR.map(|q| e.at(&only(uv(x as f32 + q[0], y as f32 + q[1])), &z));
        let s = Seen::mean(&four);
        let n = if e.bumps() { tilted(s.n, FOUR.map(|q| [q[0] * wide, -q[1] * wide, 0.0]), four.map(|f| f.h)) } else { s.n };
        Some(Texel { s, n: unit([n[0], n[1], n[2].max(0.02)]) })
    })
}

// ---------------------------------------------------------------- all of it

/// May this one be drawn together with others?
pub(crate) fn joins(m: &Material) -> bool {
    m.alpha == AlphaMode::Opaque && m.transmission < 0.01 && m.translucency == 0.0 && !m.unlit
}

/// What two materials must share to have their pictures on one sheet.
fn like(m: &Material, one: bool) -> String {
    if one && joins(m) {
        return "one".into();
    }
    let r = |x: f32| (x * 20.0).round() as i32;
    format!(
        "{:?} {:?} {} {} {:?} {:?} {:?}",
        m.alpha, m.cutoff, m.cull, m.unlit,
        [m.transmission, m.clearcoat, m.clearcoat_rough, m.ior, m.specular, m.aniso, m.aniso_rot, m.translucency].map(r),
        m.specular_color.map(r),
        m.id
    )
}

/// The UVs that say where "along" is on this material, which brushed metal needs, and bumps that only the clear coat has.
/// With a normal map a game works it out itself.
fn along(m: &Material) -> Option<u32> {
    let uv = |slot: TexSlot| m.tex.iter().find(|t| t.slot == slot).map(|t| t.uv);
    if uv(TexSlot::Normal).is_some() {
        return None;
    }
    uv(TexSlot::ClearcoatNormal).or(brushed(m).then_some(0))
}

pub(crate) fn brushed(m: &Material) -> bool {
    m.aniso != 0.0 || m.aniso_rot != 0.0 || m.tex.iter().any(|t| t.slot == TexSlot::Aniso)
}

/// Gives directions to the parts that need them, and takes them from the others.
pub(crate) fn directions(parts: &mut [Part], mats: &Mats) {
    for p in parts {
        let d = &mut p.d;
        let Some(uv) = along(&mats.list[p.mat]) else {
            d.tangents.clear();
            continue;
        };
        if d.tangents.is_empty() {
            tangents(d, uv);
        }
        // where no UVs say it: round the thing, as Blender does
        for (t, n) in d.tangents.iter_mut().zip(&d.normals).filter(|t| t.0[3] == 0.0) {
            let round = cross([0.0, 0.0, 1.0], *n);
            let [x, y, z] = unit(if dot(round, round) > 1e-6 { round } else { sub([1.0, 0.0, 0.0], mul(*n, n[0])) });
            *t = [x, y, z, 1.0];
        }
    }
}

/// The way of u at every corner. A corner where the picture meets its mirror image becomes two; one without a way has 0.
fn tangents(d: &mut PrimData, uv: u32) {
    let uvs = if uv == 0 { &d.uv0 } else { &d.uv1 };
    let n = d.positions.len();
    // sums over the triangles that see the picture as it is, and over those that see it mirrored
    let mut sums = vec![[[0f32; 3]; 2]; n];
    let mut mirrored = vec![];
    for t in d.indices.as_chunks::<3>().0 {
        let p = t.map(|i| d.positions[i as usize]);
        let u = t.map(|i| uvs.get(i as usize).copied().unwrap_or_default());
        let a = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        let size = dot(a, a).sqrt();
        if flat(&u) < 1e-12 || size < 1e-18 {
            mirrored.push(false);
            continue;
        }
        let up = t.iter().fold([0.0; 3], |s, i| add(s, d.normals[*i as usize]));
        let up = unit(if dot(a, up) < 0.0 { mul(a, -1.0) } else { a });
        let (x, y) = frame(&p, &u, up);
        mirrored.push(dot(cross(up, x), y) < 0.0);
        for i in t {
            let s = &mut sums[*i as usize][usize::from(mirrored[mirrored.len() - 1])];
            *s = add(*s, mul(x, size));
        }
    }
    let mut of: Vec<u32> = (0..n as u32).collect();
    let mut twin: HashMap<u32, u32> = HashMap::new();
    for (t, _) in d.indices.as_chunks_mut::<3>().0.iter_mut().zip(mirrored).filter(|x| x.1) {
        for i in t {
            let v = *i;
            if sums[v as usize][0] != [0.0; 3] {
                *i = *twin.entry(v).or_insert_with(|| {
                    of.push(v);
                    of.len() as u32 - 1
                });
            }
        }
    }
    lod::pick(d, &of);
    let one = |(k, v): (usize, &u32)| {
        let [a, b] = sums[*v as usize];
        let (x, way) = if k < n && a != [0.0; 3] { (a, 1.0) } else { (b, -1.0) };
        if x == [0.0; 3] {
            return [0.0; 4];
        }
        let (x, n) = (unit(x), d.normals[k]);
        let x = sub(x, mul(n, dot(n, x)));
        if dot(x, x) < 1e-6 {
            return [0.0; 4];
        }
        let [x, y, z] = unit(x);
        [x, y, z, way]
    };
    d.tangents = of.iter().enumerate().map(one).collect();
}

/// Corners that are the same in everything become one.
fn weld(d: &mut PrimData) {
    let n = d.positions.len();
    let mut ids: HashMap<[u32; 15], u32> = HashMap::with_capacity(n);
    let mut first: Vec<u32> = vec![];
    let new: Vec<u32> = (0..n)
        .map(|i| {
            let mut key = [0u32; 15];
            let (u, v) = (d.uv0.get(i).copied().unwrap_or_default(), d.uv1.get(i).copied().unwrap_or_default());
            let c = d.colors.get(i).copied().unwrap_or_default();
            for (k, x) in key.iter_mut().zip(d.positions[i].iter().chain(&d.normals[i]).chain(&u).chain(&v).chain(&c)) {
                *k = x.to_bits();
            }
            let way = d.tangents.get(i).into_iter().flatten();
            key[14] = way.fold(lod::held(d, i), |h, x| (h ^ x.to_bits()).wrapping_mul(0x0100_0193));
            *ids.entry(key).or_insert_with(|| {
                first.push(i as u32);
                first.len() as u32 - 1
            })
        })
        .collect();
    if first.len() == n {
        return;
    }
    lod::pick(d, &first);
    d.indices.iter_mut().for_each(|i| *i = new[*i as usize]);
}

/// The size of a picture that needs `n` texels: not always the next larger one.
pub(crate) fn round(n: f64, max: usize) -> usize {
    ((n * 0.75) as usize).max(1).next_power_of_two().clamp(16.min(max), max)
}

/// Gives every material with nodes plain pictures or numbers; says what it made.
pub(crate) fn bake(jobs: &mut [Job], mats: &mut Mats, whose: &[Whose], want: &Want, assets: &mut Assets, left: &mut Left) -> Result<Vec<String>, String> {
    let mut says = vec![];
    let owns: Vec<Own> = whose.iter().map(Own::new).collect();
    let mut uses: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
    for (j, job) in jobs.iter().enumerate() {
        for (k, p) in job.parts.iter().enumerate() {
            uses.entry(p.mat).or_default().push((j, k));
        }
    }
    let mut had = Pics::default();
    let mut evals: HashMap<usize, (Eval, Material)> = HashMap::new();
    for (i, of) in &uses {
        let m = mats.list[*i].clone();
        // a mesh with one material has nothing to join
        let lit = |j: &usize| matches!(jobs[*j].under, Some((Under::Light(_), _)));
        let more = of.iter().any(|(j, _)| lit(j) || jobs[*j].parts.iter().filter(|p| joins(&mats.list[p.mat])).count() > 1);
        let one = want.one && joins(&m);
        if m.graph.is_none() && !(one && more) {
            continue;
        }
        let e = Eval::new(&m, want, assets, &mut had)?;
        // places on every mesh that has it
        let mut areas = vec![];
        let mut first = vec![];
        for (j, k) in of {
            let d = &jobs[*j].parts[*k].d;
            first.push(areas.len());
            areas.extend(d.indices.as_chunks::<3>().0.iter().map(|t| area(d, t)));
        }
        let places = |n: usize| -> Vec<(Face, V3)> {
            let to = |(t, w): (usize, V3)| {
                let u = first.partition_point(|f| *f <= t) - 1;
                let p = &jobs[of[u].0].parts[of[u].1];
                let t = t - first[u];
                (Face::new(&p.d, p.d.indices.as_chunks::<3>().0[t], &owns[p.from[t] as usize]), w)
            };
            spread(&areas, n).into_iter().map(to).collect()
        };
        let mut new = stripped(&e, &places(FEW), left);
        if one && more {
            evals.insert(*i, (e, new));
            continue;
        }
        let at = places(TRIES);
        let kind = match same(&e, &at) {
            Some(s) => Kind::Same(s),
            None => period(&e, &places(FEW)).map_or(Kind::Wide, Kind::Tile),
        };
        drop(at);
        match kind {
            Kind::Same(s) => numbers(&mut new, &s),
            Kind::Tile(step) => {
                let (mut on, mut all, mut dense) = (0.0f64, 0.0f64, 0.0f64);
                for (j, k) in of {
                    let d = &jobs[*j].parts[*k].d;
                    for t in d.indices.as_chunks::<3>().0 {
                        on += f64::from(flat(&t.map(|i| d.uv0[i as usize]))) * 0.5;
                        all += f64::from(area(d, t));
                    }
                    dense = dense.max(jobs[*j].dense);
                }
                let per = (on / all.max(1e-12)).sqrt();
                let n = round(f64::from(step) / per.max(1e-9) * dense, want.tex);
                tile(&e, step, n, per as f32).dress(&mut new, &m.name, want.web, assets)?;
                for (j, k) in of {
                    let d = &mut jobs[*j].parts[*k].d;
                    d.uv0.iter_mut().for_each(|u| *u = u.map(|x| x / step));
                }
                says.push(format!("{} as a tile of {n} px", m.name));
            }
            Kind::Wide => {
                evals.insert(*i, (e, new));
                continue;
            }
        }
        for (j, k) in of {
            let d = &mut jobs[*j].parts[*k].d;
            if new.tex.is_empty() {
                d.uv0.clear();
            }
            d.uv1.clear();
            d.colors.clear();
            weld(d);
        }
        mats.list[*i] = new;
    }
    let light = jobs.iter().any(|j| matches!(j.under, Some((Under::Light(_), _))));
    for job in jobs.iter_mut() {
        let mut sheets: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        // what gets no light keeps its material as it is, if it has only that one
        let alone = light && job.under.is_none() && job.parts.iter().filter(|p| joins(&mats.list[p.mat])).count() < 2;
        for (k, p) in job.parts.iter().enumerate().filter(|p| !alone || mats.list[p.1.mat].graph.is_some()) {
            if let Some((_, m)) = evals.get(&p.mat) {
                sheets.entry(like(&Material { id: Id(0), ..m.clone() }, want.one)).or_default().push(k);
            }
        }
        if sheets.is_empty() {
            continue;
        }
        let mut parts: Vec<Option<Part>> = std::mem::take(job.parts).into_iter().map(Some).collect();
        for of in sheets.into_values() {
            let list: Vec<Part> = of.iter().filter_map(|k| parts[*k].take()).collect();
            let under = job.under.as_ref().map(|(s, on)| (*s, of.iter().map(|k| on[*k]).collect::<Vec<_>>()));
            let under = under.filter(|s| s.1.iter().all(Option::is_some));
            if under.is_some() {
                mats.shaded.insert(mats.list.len());
            }
            let (part, line) = sheet(job.name, [job.dense, job.sharp], list, under, &evals, &owns, want, mats, assets)?;
            parts.push(Some(part));
            says.push(line);
        }
        *job.parts = parts.into_iter().flatten().collect();
    }
    if let Some(line) = smaller(jobs, mats, want, assets)? {
        says.push(line);
    }
    Ok(says)
}

/// Draws the materials of some parts of a mesh on one layout and makes one part of them.
#[allow(clippy::too_many_arguments)]
fn sheet(name: &str, [dense, sharp]: [f64; 2], list: Vec<Part>, under: Option<(Under, Vec<Option<usize>>)>, evals: &HashMap<usize, (Eval, Material)>, owns: &[Own], want: &Want, mats: &mut Mats, assets: &mut Assets) -> Result<(Part, String), String> {
    // all triangles in one list, each with its material and thing
    let mut old = PrimData { mode: 4, ..Default::default() };
    let (mut of, mut from): (Vec<usize>, Vec<u32>) = (vec![], vec![]);
    for p in &list {
        let first = old.positions.len() as u32;
        let n = p.d.positions.len();
        old.positions.extend(&p.d.positions);
        old.normals.extend(&p.d.normals);
        fn all<T: Copy>(to: &mut Vec<T>, v: &[T], n: usize, none: T) {
            if v.len() == n { to.extend(v) } else { to.extend(std::iter::repeat_n(none, n)) }
        }
        all(&mut old.uv0, &p.d.uv0, n, [0.0; 2]);
        all(&mut old.uv1, &p.d.uv1, n, [0.0; 2]);
        all(&mut old.colors, &p.d.colors, n, [1.0; 4]);
        all(&mut old.tangents, &p.d.tangents, n, [0.0; 4]);
        old.joints.extend(&p.d.joints);
        old.weights.extend(&p.d.weights);
        old.targets.resize_with(p.d.targets.len(), Default::default);
        for (a, b) in old.targets.iter_mut().zip(&p.d.targets) {
            a.positions.extend(&b.positions);
            a.normals.extend(&b.normals);
        }
        old.indices.extend(p.d.indices.iter().map(|i| i + first));
        of.extend(std::iter::repeat_n(p.mat, p.from.len()));
        from.extend(&p.from);
    }
    let tris = old.indices.as_chunks::<3>().0.to_vec();
    let areas: Vec<f32> = tris.iter().map(|t| area(&old, t)).collect();
    let face = |t: usize| Face::new(&old, tris[t], &owns[from[t] as usize]);
    // where every triangle has its shade or its light
    let under = under.map(|(s, on)| (s, on.iter().flatten().flat_map(|k| &s.uv()[*k]).map(|u| u.0).collect::<Vec<_>>()));
    let light = matches!(under, Some((Under::Light(_), _)));
    let with = |t: usize, w: V3, mut s: Seen| -> Seen {
        let Some((under, uv)) = &under else { return s };
        let at = bend(&uv[t], w);
        match under {
            Under::Shade(shade) => s.ao *= shade.at(at),
            Under::Light(light) => {
                let [r, g, b] = light.on(at, [s.base[0], s.base[1], s.base[2]], s.emit);
                s = Seen { base: [r, g, b, 1.0], rough: 1.0, ao: 1.0, ..Seen::default() };
            }
        }
        s
    };
    // a thing of one colour takes a patch, and things of the same colour the same one
    let mut groups: BTreeMap<(usize, u32), Vec<u32>> = BTreeMap::new();
    for t in 0..tris.len() {
        groups.entry((of[t], from[t])).or_default().push(t as u32);
    }
    let groups: Vec<((usize, u32), Vec<u32>)> = groups.into_iter().collect();
    let one: Vec<Option<Seen>> = (groups.par_iter())
        .map(|((m, _), of)| {
            let a: Vec<f32> = of.iter().map(|t| areas[*t as usize]).collect();
            let at: Vec<(Face, V3)> = spread(&a, FEW).into_iter().map(|(t, w)| (face(of[t] as usize), w)).collect();
            if at.is_empty() { Some(Seen::default()) } else { same(&evals[m].0, &at) }
        })
        .collect();
    let mut patches: Vec<Seen> = vec![];
    let mut known: HashMap<[i32; 10], u32> = HashMap::new();
    let mut patch = vec![u32::MAX; tris.len()];
    for ((_, of), s) in groups.iter().zip(&one) {
        let Some(s) = s.as_ref().filter(|_| under.is_none()) else { continue };
        let key = s.steps(1.0).map(|x| (x * 255.0).round() as i32);
        let k = *known.entry(key).or_insert_with(|| {
            patches.push(*s);
            patches.len() as u32 - 1
        });
        of.iter().for_each(|t| patch[*t as usize] = k);
    }
    let wide: Vec<u32> = (0..tris.len() as u32).filter(|t| patch[*t as usize] == u32::MAX).collect();
    // the layout
    // things of one colour with shade or light on them need no more texels than that has
    let mut less = vec![1.0f32; tris.len()];
    if let Some((s, _)) = &under {
        let by = (s.dense() / dense).min(1.0) as f32;
        groups.iter().zip(&one).filter(|x| x.1.is_some()).flat_map(|x| &x.0.1).for_each(|t| less[*t as usize] = by);
    }
    let whole: f64 = wide.iter().map(|t| f64::from(areas[*t as usize] * less[*t as usize].powi(2))).sum();
    let own = (patches.is_empty() && list.len() == 1 && under.is_none()).then(|| own_layout(&old, &areas)).flatten().filter(|f| *f > 0.35);
    let spots = patches.len() as f64 * f64::from(PATCH + 1.0 + GUTTER as f32).powi(2);
    let need = (whole / f64::from(own.unwrap_or(0.65)) * dense * dense + spots * 1.4).sqrt();
    let n = round(need, want.tex);
    let got = dense * n as f64 / need;
    // UVs of every corner of the wide triangles, and of every patch
    let mut free = GUTTER;
    let (uv, mid): (Vec<[Uv; 3]>, Vec<Uv>) = if own.is_some() {
        let lo: Uv = from_fn(|k| (old.uv0.iter().map(|u| u[k]).fold(f32::MAX, f32::min) + 1e-3).floor());
        (tris.iter().map(|t| t.map(|i| from_fn(|k| old.uv0[i as usize][k] - lo[k]))).collect(), vec![])
    } else {
        let mut lay = PrimData { mode: 4, positions: old.positions.clone(), ..Default::default() };
        lay.indices = wide.iter().flat_map(|t| tris[*t as usize]).collect();
        let mut small: HashMap<(u32, u32), u32> = HashMap::new();
        for (i, t) in wide.iter().enumerate().filter(|x| less[*x.1 as usize] < 1.0) {
            for v in &mut lay.indices[i * 3..i * 3 + 3] {
                *v = *small.entry((*v, from[*t as usize])).or_insert_with(|| {
                    lay.positions.push(mul(old.positions[*v as usize], less[*t as usize]));
                    lay.positions.len() as u32 - 1
                });
            }
        }
        let side = PATCH / got as f32;
        for k in 0..patches.len() {
            let at = [(k % 64) as f32, (k / 64 % 64) as f32, (k / 4096) as f32];
            let i = lay.positions.len() as u32;
            lay.positions.extend([[0.0, 0.0], [side, 0.0], [side, side], [0.0, side]].map(|q| [at[0] + q[0], at[1] + q[1], at[2]]));
            lay.indices.extend([i, i + 1, i + 2, i, i + 2, i + 3]);
        }
        // a little denser than fits, so that it fills the square; where the room between many pieces takes it all, less of that
        let lay = loop {
            let (lay, _, k) = kiln_geo::uv::dense(&lay, [1.0; 3], got as f32 * 1.3, free, n);
            if free == 0 || f64::from(k) > got * 0.5 {
                break lay;
            }
            free /= 2;
        };
        let uv: Vec<[Uv; 3]> = lay.indices.as_chunks::<3>().0.iter().map(|t| t.map(|i| lay.uv0[i as usize])).collect();
        let mid = uv[wide.len()..].as_chunks::<2>().0.iter().map(|q| from_fn(|k| (q[0][0][k] + q[0][2][k]) * 0.5)).collect();
        (uv, mid)
    };
    let mut map = vec![u32::MAX; n * n];
    if under.is_some() {
        fill(uv.iter(), n, &mut map);
    } else {
        for (i, u) in uv.iter().enumerate() {
            cover(u, n, |x, y| map[(y % n) * n + x % n] = i as u32);
        }
    }
    // how closely each material looks at its pictures here
    let mut sizes: HashMap<usize, Sizes> = HashMap::new();
    for m in list.iter().map(|p| p.mat) {
        let on: Vec<u32> = wide.iter().copied().filter(|t| of[*t as usize] == m).collect();
        let a: Vec<f32> = on.iter().map(|t| areas[*t as usize]).collect();
        let at: Vec<(Face, V3)> = spread(&a, 48).into_iter().map(|(t, w)| (face(on[t] as usize), w)).collect();
        let pairs: Vec<[Spot; 2]> = at.iter().map(|(f, w)| [f.spot(*w), f.spot(beside(f, *w, 0.5 / got as f32))]).collect();
        sizes.insert(m, evals[&m].0.sizes(&pairs));
    }
    // pieces that are smaller than a texel, all of them: one colour, the mean
    let mean = map.iter().all(|i| *i == u32::MAX).then(|| {
        let at = spread(&areas, FEW).into_iter().map(|(t, w)| with(t, w, evals[&of[t]].0.at(&face(t).spot(w), &sizes[&of[t]])));
        Seen::mean(&at.collect::<Vec<_>>())
    });
    // the corners of the texels: one look at each does for all that meet there
    let corner = |x: usize, y: usize| -> Option<(usize, V3, Seen)> {
        let near = [(x, y), (x.wrapping_sub(1), y), (x, y.wrapping_sub(1)), (x.wrapping_sub(1), y.wrapping_sub(1))];
        let i = near.into_iter().filter(|p| p.0 < n && p.1 < n).map(|p| map[p.1 * n + p.0]).find(|i| (*i as usize) < wide.len())? as usize;
        let t = wide[i] as usize;
        let f = face(t);
        let spot = f.spot(weights(&uv[i], [x as f32 / n as f32, y as f32 / n as f32]));
        Some((t, spot.at.pos, evals[&of[t]].0.at(&spot, &sizes[&of[t]])))
    };
    let mut s = Sheet::draw(n, free + 1, corner, |x, y, corners| {
        let i = map[y * n + x];
        if i == u32::MAX {
            return mean.map(|s| Texel { s, n: [0.0, 0.0, 1.0] });
        }
        let Some(t) = wide.get(i as usize) else {
            return Some(Texel { s: patches[(i as usize - wide.len()) / 2], n: [0.0, 0.0, 1.0] });
        };
        let t = *t as usize;
        let (f, u) = (face(t), &uv[i as usize]);
        let (e, z) = (&evals[&of[t]].0, &sizes[&of[t]]);
        let to = |q: Uv| weights(u, [(x as f32 + q[0]) / n as f32, (y as f32 + q[1]) / n as f32]);
        let mid = e.at(&f.spot(to([0.5; 2])), z);
        // a corner of another piece of the mesh, or of another material, is none of this one
        let at = CORNERS.map(|q| blend(&f.world, to(q)));
        let off = 0.3 * len(sub(at[3], at[0])).min(len(sub(at[2], at[1])));
        let four: [Seen; 4] = from_fn(|k| match corners[k] {
            Some((o, p, s)) if *o == t || ((of[*o], from[*o]) == (of[t], from[t]) && len(sub(*p, at[k])) <= off) => *s,
            _ => e.at(&f.spot(to(CORNERS[k])), z),
        });
        let s = with(t, nearest(u, [x, y].map(|x| (x as f32 + 0.5) / n as f32)), Seen::blend(four.iter().map(|s| (s, 0.125)).chain([(&mid, 0.5)])));
        if light {
            return Some(Texel { s, n: [0.0, 0.0, 1.0] });
        }
        let v = if e.bumps() { tilted(s.n, at, four.map(|f| f.h)) } else { s.n };
        let v = unit(turn(&f.own.home, v));
        let up = unit(blend(&f.n, to([0.5; 2])));
        let (a, b) = frame(&f.p, u, up);
        Some(Texel { s, n: unit([dot(v, a), dot(v, b), dot(v, up).max(0.02)]) })
    });
    s.grow();
    // the material: what cannot be drawn is the mean, by area
    let mut by: BTreeMap<usize, f64> = BTreeMap::new();
    for (t, m) in of.iter().enumerate() {
        *by.entry(*m).or_default() += f64::from(areas[t]);
    }
    let mut most: Vec<(usize, f64)> = by.into_iter().collect();
    most.sort_by(|a, b| b.1.total_cmp(&a.1));
    let all: f64 = most.iter().map(|m| m.1).sum::<f64>().max(1e-12);
    let mut m = evals[&most[0].0].1.clone();
    for (_, of) in MORE {
        let v: f64 = most.iter().map(|(i, a)| f64::from(*of(&mut evals[i].1.clone())) * a / all).sum();
        *of(&mut m) = v as f32;
    }
    m.cull = most.iter().all(|(i, _)| evals[i].1.cull);
    let names: Vec<&str> = most.iter().map(|(i, _)| evals[i].1.name.as_str()).collect();
    m.name = if names.len() > 1 { name.to_string() } else { names[0].to_string() };
    if light {
        m = Material { cull: m.cull, unlit: true, ..Material::new(Id(0), &m.name) };
    }
    s.dress(&mut m, &if names.len() > 1 { name.to_string() } else { format!("{name}_{}", names[0]) }, want.web, assets)?;
    let flat = m.tex.is_empty();
    // the mesh on its new layout
    let (mut uv0, mut indices, mut src) = (vec![], vec![], vec![]);
    let mut had: HashMap<(u32, [u32; 2]), u32> = HashMap::new();
    let mut spot = vec![u32::MAX; tris.len()];
    wide.iter().enumerate().for_each(|(i, t)| spot[*t as usize] = i as u32);
    for (t, c) in tris.iter().enumerate() {
        for k in 0..3 {
            let u = if flat { [0.0; 2] } else if spot[t] == u32::MAX { mid[patch[t] as usize] } else { uv[spot[t] as usize][k] };
            let i = *had.entry((c[k], u.map(f32::to_bits))).or_insert_with(|| {
                src.push(c[k]);
                if !flat {
                    uv0.push(u);
                }
                src.len() as u32 - 1
            });
            indices.push(i);
        }
    }
    let mut to = PrimData { uv0: vec![], uv1: vec![], colors: vec![], ..old };
    lod::pick(&mut to, &src);
    (to.uv0, to.indices) = (uv0, indices);
    weld(&mut to);
    let what = if names.len() > 4 { format!("{} materials", names.len()) } else { names.join(", ") };
    let line = if wide.is_empty() {
        format!("{name} {n} px for the colours of {what}")
    } else {
        let few = if got < 0.6 * sharp { format!(" where {sharp:.0} would look sharp from near: a larger tex=, or image() that repeats") } else { String::new() };
        format!("{name} {n} px, {got:.0} texels a metre{few} ({what})")
    };
    mats.list.push(m);
    mats.sets.push(vec![0]);
    Ok((Part { mat: mats.list.len() - 1, d: to, from }, line))
}

/// The mean colour and glow of parts of one thing each, whose points are in the world.
pub(crate) fn means(parts: &[Part], mats: &Mats, whose: &[Whose], want: &Want, assets: &mut Assets) -> Result<Vec<[V3; 2]>, String> {
    let (mut had, mut evals) = (Pics::default(), HashMap::new());
    for p in parts {
        if let std::collections::hash_map::Entry::Vacant(e) = evals.entry(p.mat) {
            e.insert(Eval::new(&mats.list[p.mat], want, assets, &mut had)?);
        }
    }
    let one = |p: &Part| {
        let w = &whose[p.from[0] as usize];
        let own = Own::new(&Whose { into: w.world, ..*w });
        let tris = p.d.indices.as_chunks::<3>().0;
        let areas: Vec<f32> = tris.iter().map(|t| area(&p.d, t)).collect();
        let at = spread(&areas, FEW).into_iter().map(|(t, w)| evals[&p.mat].at(&Face::new(&p.d, tris[t], &own).spot(w), &Sizes::default()));
        let s = Seen::mean(&at.collect::<Vec<_>>());
        [[s.base[0], s.base[1], s.base[2]], s.emit]
    };
    Ok(parts.par_iter().map(one).collect())
}

/// How much of a cut out picture is there on the triangles of `p`.
pub(crate) fn covers(m: &Material, p: &PrimData, who: &Whose, want: &Want, assets: &mut Assets) -> Result<f32, String> {
    let e = Eval::new(m, want, assets, &mut Pics::default())?;
    let own = Own::new(who);
    let tris = p.indices.as_chunks::<3>().0;
    let areas: Vec<f32> = tris.iter().map(|t| area(p, t)).collect();
    let at = spread(&areas, FEW);
    let there = |(t, w): &(usize, V3)| e.at(&Face::new(p, tris[*t], &own).spot(*w), &Sizes::default()).base[3] >= m.cutoff;
    Ok(at.iter().filter(|x| there(x)).count() as f32 / at.len().max(1) as f32)
}

/// Gives the parts the shade that lies on them, number `on` there: the picture, and the UVs that say where. What the material
/// keeps out by itself, in the joints of a wall, is in it too, as a file has only one such picture.
pub(crate) fn shaded(mut shade: Shade, parts: Vec<(&mut Part, usize)>, others: &HashSet<usize>, name: &str, want: &Want, mats: &mut Mats, assets: &mut Assets) -> Result<String, String> {
    let mut had = Pics::default();
    let n = shade.n;
    let mut new: HashMap<(usize, u32), usize> = HashMap::new();
    let mut more = false;
    for (p, k) in parts {
        let m = &mats.list[p.mat];
        if let Some(t) = m.tex.iter().find(|t| t.slot == TexSlot::Ao) {
            let pic = had.get(assets, &t.src, false)?;
            more = true;
            let uvs = if t.uv == 0 { &p.d.uv0 } else { &p.d.uv1 };
            for ((u, _), c) in shade.uv[k].iter().zip(p.d.indices.as_chunks::<3>().0) {
                let from = c.map(|i| place(t, uvs.get(i as usize).copied().unwrap_or_default()));
                let wide = |u: &[Uv; 3], w: usize, h: usize| flat(u) * (w * h) as f32;
                let size = (wide(&from, pic.sizes[0].w, pic.sizes[0].h) / wide(u, n, n).max(1e-9)).max(1.0).log2() * 0.5 + 0.25;
                cover(u, n, |x, y| {
                    let w = weights(u, [(x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32]);
                    let own = 1.0 + m.ao * (pic.at(bend(&from, w), size as usize, false, t.wrap)[0] - 1.0);
                    let to = &mut shade.px[y % n * n + x % n];
                    *to = byte(f32::from(*to) / 255.0 * own);
                });
            }
        }
        let set = lay(&mut p.d, &shade.uv[k]);
        let i = p.mat;
        // a material of its own for each layout it is read on
        let taken = others.contains(&i) || new.contains_key(&(i, 1 - set));
        p.mat = *new.entry((i, set)).or_insert_with(|| {
            if !taken {
                return i;
            }
            mats.list.push(mats.list[i].clone());
            mats.sets.push(mats.sets[i].clone());
            mats.list.len() - 1
        });
    }
    if more {
        shade.grow();
    }
    let px = shade.px.iter().map(|v| [*v, *v, *v, 255]).collect();
    let src = keep(assets, &format!("{name}_shade"), file(&Img { w: n, h: n, px }, good(TexSlot::Ao, want.web), want.web)?);
    for ((_, set), i) in new {
        let m = &mut mats.list[i];
        m.tex.retain(|t| t.slot != TexSlot::Ao);
        m.tex.push(Tex { slot: TexSlot::Ao, src: src.clone(), uv: set, xf: None, wrap: Wrap::Repeat, filter: Filter::Linear });
        m.tex.sort_by_key(|t| t.slot);
        m.ao = 1.0;
    }
    Ok(format!("{n} px, {:.0} texels a metre", shade.dense))
}

/// Pictures that are sharper than any surface shows them get smaller, and WebP becomes JPEG, as does a photo kept as PNG.
/// Libraries keep their JPEGs at a quality for printing: those are written again where that takes a third off.
fn smaller(jobs: &[Job], mats: &mut Mats, want: &Want, assets: &mut Assets) -> Result<Option<String>, String> {
    // texels across, by picture, where it is cut out, and the quality it needs
    let mut need: BTreeMap<String, (AssetRef, bool, f64, Option<f32>, u8)> = BTreeMap::new();
    for job in jobs {
        for p in job.parts.iter() {
            let m = &mats.list[p.mat];
            for t in &m.tex {
                if assets.made.contains_key(&t.src.file) {
                    continue;
                }
                let uv = if t.uv == 0 { &p.d.uv0 } else { &p.d.uv1 };
                let (mut on, mut all) = (0.0f64, 0.0f64);
                for c in p.d.indices.as_chunks::<3>().0 {
                    on += f64::from(flat(&c.map(|i| uv.get(i as usize).copied().unwrap_or_default()))) * 0.5;
                    all += f64::from(area(&p.d, c));
                }
                let scale = t.xf.map_or(1.0, |x| f64::from((x.scale[0] * x.scale[1]).abs()).sqrt());
                let cut = (t.slot == TexSlot::Base && m.alpha == AlphaMode::Mask).then(|| m.cutoff / m.base[3].max(0.01));
                // an edge that is cut out is no sharper than two texels
                let dense = job.dense * if cut.is_some() { 2.0 } else { 1.0 };
                let n = dense / ((on / all.max(1e-12)).sqrt() * scale).max(1e-9);
                let srgb = !matches!(t.slot, TexSlot::Mr | TexSlot::Normal | TexSlot::Ao | TexSlot::ClearcoatNormal | TexSlot::Height);
                let e = need.entry(t.src.to_string()).or_insert((t.src.clone(), srgb, 0.0, None, 0));
                e.2 = e.2.max(n);
                e.3 = e.3.or(cut);
                e.4 = e.4.max(good(t.slot, want.web));
            }
        }
    }
    let mut read = vec![];
    for (key, (src, srgb, n, cut, good)) in need {
        read.push((key, crate::mask::bytes(assets, &src)?, srgb, n, cut, good, src));
    }
    type New = (String, (&'static str, Vec<u8>), usize, usize, AssetRef);
    let made: Result<Vec<Option<New>>, String> = (read.into_par_iter())
        .map(|(key, b, srgb, n, cut, good, src)| {
            let webp = crate::webp::is_webp(&b);
            let size = |b: &[u8]| image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?.into_dimensions().ok();
            let to = round(n, want.tex);
            let is = size(&b);
            let fits = is.filter(|_| !webp).is_some_and(|(w, h)| (w.max(h) as usize) < to * 2 && w.max(h) as usize <= want.tex);
            // two bits a texel are few: nothing to win there
            let fat = b.starts_with(b"\xff\xd8") && is.is_some_and(|(w, h)| b.len() as u64 * 4 > u64::from(w) * u64::from(h));
            let png = b.starts_with(b"\x89PNG");
            if fits && !(b.len() > PHOTO && (png || fat)) {
                return Ok(None);
            }
            let mut i = decode(&b).map_err(|e| format!("{key}: {e}"))?;
            let was = i.w.max(i.h);
            if was >= to * 2 || was > want.tex {
                // both sides a power of two: Unreal keeps no smaller copies of any other
                let side = |x: usize| match round(x as f64 * to as f64 / was as f64, to) {
                    n if n > x => x.next_power_of_two() / if x.is_power_of_two() { 1 } else { 2 },
                    n => n,
                };
                let mut l = less(&i, side(i.w), side(i.h), srgb);
                if let Some(c) = cut {
                    as_full(&i, &mut l, c);
                }
                i = l;
            }
            let f = file(&i, good, want.web)?;
            let light = if png { b.len() / 2 } else { b.len() * 2 / 3 };
            Ok((!fits || f.1.len() < light).then_some((key, f, was, i.w.max(i.h), src)))
        })
        .collect();
    let mut new: HashMap<String, AssetRef> = HashMap::new();
    let (mut n, mut was, mut now, mut photos) = (0, 0, 0, 0);
    for (key, f, a, b, src) in made?.into_iter().flatten() {
        let word = if src.frag.is_empty() { src.file.rsplit(['/', '\\']).next().unwrap_or("picture") } else { &src.frag };
        let word = word.rsplit_once('.').map_or(word, |w| w.0);
        new.insert(key, keep(assets, word.trim_start_matches("img:"), f));
        if a > b {
            (n, was, now) = (n + 1, was.max(a), now.max(b));
        } else {
            photos += 1;
        }
    }
    for m in &mut mats.list {
        for t in &mut m.tex {
            if let Some(r) = new.get(&t.src.to_string()) {
                t.src = r.clone();
            }
        }
    }
    let less = (n > 0).then(|| format!("{n} made smaller ({was} px to {now})"));
    let light = (photos > 0).then(|| format!("{photos} as lighter JPEG"));
    let says: Vec<String> = less.into_iter().chain(light).collect();
    Ok((!says.is_empty()).then(|| says.join(", ")))
}

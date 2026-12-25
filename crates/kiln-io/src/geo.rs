//! What kiln-geo needs from files: meshes, height pictures, and where the camera goes.
use crate::glb::Assets;
use kiln_geo::displace::{Eye, Grey, Height};
use kiln_ir::math::{
    euler_to_quat, mat4_affine_inverse, mat4_mul, mat4_point, trs_to_mat4, Mat4, IDENTITY,
};
use kiln_ir::{Id, MatGraph, MeshData, MeshSrc, ObjKind, Object, Proj, Prop, Scene, SensorFit, Track};

/// Camera places looked at in a shot.
const LOOKS: i32 = 48;

/// [`kiln_geo::Source`] over a project's files.
pub struct Src<'a> {
    pub(crate) assets: &'a mut Assets,
    tracks: Option<Vec<Track>>,
}

impl Src<'_> {
    /// Files relative to the assets' folder.
    pub fn new(assets: &mut Assets) -> Src<'_> {
        Src {
            assets,
            tracks: None,
        }
    }

    pub(crate) fn tracks(&mut self, s: &Scene) -> &[Track] {
        self.tracks.get_or_insert_with(|| {
            let mut t = vec![];
            for c in &s.clips {
                t.extend(crate::load::clip_tracks(s, c, self.assets).map_or(vec![], |x| x.0));
            }
            // shots and camera moves are not keys yet here; they come last, so they win
            if s.has_moves() || s.has_shots() {
                t.extend(crate::moves::of_scene(s, self.assets).unwrap_or_default());
            }
            t
        })
    }
}

impl kiln_geo::Source for Src<'_> {
    fn store(&self) -> Option<std::path::PathBuf> {
        Some(self.assets.base.join(".kiln-cache").join("relief"))
    }

    fn mesh(&mut self, m: &kiln_ir::Mesh) -> Option<MeshData> {
        match &m.src {
            MeshSrc::Ref(r) => crate::load::mesh_data(self.assets, r).ok(),
            MeshSrc::Prim(p) => Some(crate::prim::build(p)),
            MeshSrc::Inline(d) => Some((**d).clone()),
        }
    }

    fn height(&mut self, _: &Scene, src: &str) -> Result<(Box<Height>, u64), String> {
        let bytes = std::fs::read(self.assets.path(src)).map_err(|e| format!("{src}: {e}"))?;
        let g = grey(&bytes).map_err(|e| format!("{src}: {e}"))?;
        let stamp = bytes.chunks(8).fold(bytes.len() as u64, |h, c| {
            let mut w = [0; 8];
            w[..c.len()].copy_from_slice(c);
            (h ^ u64::from_le_bytes(w))
                .wrapping_mul(0x100_0000_01b3)
                .rotate_left(23)
        });
        // mesh UVs count v from the top, as glTF; the textures on it do the same
        let at = move |p: &kiln_geo::displace::Point| g.at([p.uv[0], 1.0 - p.uv[1]]);
        Ok((Box::new(at), stamp))
    }

    fn bump(&mut self, s: &Scene, on: Id, d: &MeshData) -> Result<(Box<Height>, u64), String> {
        self.graphs(s, on, d, "bump")
    }

    fn relief(&mut self, s: &Scene, on: Id, d: &MeshData) -> Result<(Box<Height>, u64), String> {
        self.graphs(s, on, d, "relief")
    }

    fn picture(&mut self, file: &str) -> Result<std::sync::Arc<Grey>, String> {
        let b = std::fs::read(self.assets.path(file)).map_err(|e| format!("{file}: {e}"))?;
        grey(&b).map(Into::into).map_err(|e| format!("{file}: {e}"))
    }

    fn file(&mut self, name: &str) -> Result<Vec<u8>, String> {
        let p = match name.strip_prefix("font:") {
            Some(f) => kiln_geo::kiln_curves::text::find_font((!f.is_empty()).then_some(f), &self.assets.path("."))?,
            None => self.assets.path(name),
        };
        std::fs::read(&p).map_err(|e| format!("{name}: {e}"))
    }

    fn boxes(&mut self, s: &Scene) -> Vec<(Id, [[f32; 3]; 2])> {
        let b = crate::bounds::bounds_list(s, self.assets, &s.world_matrices());
        b.into_iter().map(|(k, b)| (k, b.map(|p| p.map(|x| x as f32)))).collect()
    }

    fn moves(&mut self, s: &Scene) -> std::collections::HashSet<Id> {
        self.tracks(s).iter().map(|t| t.target).collect()
    }

    fn eyes(&mut self, s: &Scene, on: Id) -> Vec<Eye> {
        let all = self.cameras(s);
        let tracks = self.tracks(s);
        let rest = world(s, &[], on, 0.0);
        let mut o: Vec<Eye> = vec![];
        for (f, at, c, lens) in all {
            // the camera as the object sees it, put back at the object's place at rest
            let back = mat4_affine_inverse(&world(s, tracks, on, f)).unwrap_or(IDENTITY);
            let m = mat4_mul(&rest, &mat4_mul(&back, &at));
            let e = Eye {
                pos: [m[0][3] as f32, m[1][3] as f32, m[2][3] as f32],
                px: pixels(s, c, lens),
                look: kiln_geo::geom::norm([-m[0][2] as f32, -m[1][2] as f32, -m[2][2] as f32]),
                wide: wide(s, c, lens),
            };
            if o.last() != Some(&e) {
                o.push(e);
            }
        }
        o
    }
}

impl Src<'_> {
    /// The active camera over the whole timeline: frame, place in the world, and its lens in mm.
    pub(crate) fn cameras<'s>(&mut self, s: &'s Scene) -> Vec<(f32, Mat4, &'s kiln_ir::Camera, f32)> {
        let tracks = self.tracks(s);
        let (a, b) = (s.timeline.start, s.timeline.end.max(s.timeline.start));
        let step = ((b - a) / LOOKS).max(1);
        let mut o = vec![];
        for f in (a..=b).step_by(step as usize) {
            let Some(cam) = s.active_camera(f) else {
                continue;
            };
            let Some(ObjKind::Camera(c)) = s.object(cam).map(|o| &o.kind) else {
                continue;
            };
            let zoom = tracks
                .iter()
                .rfind(|t| t.target == cam && t.prop == Prop::Lens);
            let lens = zoom.map_or(c.lens, |t| crate::extras::sample(t, f as f32)[0]);
            o.push((f as f32, world(s, tracks, cam, f as f32), c, lens));
        }
        o
    }
}

impl Src<'_> {
    /// The height that a channel of the graphs of object `on` gives, `d` being its mesh; 0 where a material sets none.
    fn graphs(&mut self, s: &Scene, on: Id, d: &MeshData, channel: &str) -> Result<(Box<Height>, u64), String> {
        let o = s.object(on).ok_or("no such object")?;
        let mats = s.obj_mats(o);
        let mut slots = vec![];
        let mut stamp = 7;
        let mut mix = |x: u64| {
            stamp = (stamp ^ x).wrapping_mul(0x100_0000_01b3).rotate_left(23);
        };
        for slot in 0..d.prims.len() {
            let m = mats.get(slot).and_then(|m| s.material(*m));
            let Some((m, g)) = m.and_then(|m| Some((m, m.graph.as_ref()?))) else {
                slots.push(None);
                continue;
            };
            // compiled alone, as a bump: that is the program a point can ask for one number
            let alone = MatGraph { outs: g.out(channel).map(|a| ("bump".to_string(), a.clone())).into_iter().collect(), ..(**g).clone() };
            let p = kiln_mat::compile(&alone, m).map_err(|e| format!("material {}: {e:?}", m.name))?;
            if !p.has_bump() {
                slots.push(None);
                continue;
            }
            if p.bump_moves() {
                return Err(format!("disp=bump: the {channel} of {} changes over time; without disp= it shades that way", m.name));
            }
            let mut pics = vec![];
            for i in &p.images {
                let b = std::fs::read(self.assets.path(&i.file));
                let b = b.map_err(|e| format!("{}: {e}", i.file))?;
                let p = Pic::new(&b, i.srgb).map_err(|e| format!("{}: {e}", i.file))?;
                b.iter().for_each(|x| mix(u64::from(*x)));
                pics.push(p);
            }
            p.words.iter().for_each(|w| mix(u64::from(*w)));
            let line = kiln_mat::At::of(m);
            if p.words[7] != 0 {
                // it reads numbers of the line
                let own = [line.metal, line.rough, line.alpha].into_iter().chain(line.base).chain(line.emit);
                own.for_each(|x| mix(u64::from(x.to_bits())));
            }
            slots.push(Some((p, pics, line)));
        }
        if slots.iter().all(Option::is_none) {
            return Err(
                "disp=bump: its material sets no bump (mat Rock { bump = noise(obj, 3)*0.05 })"
                    .into(),
            );
        }
        o.name.bytes().for_each(|b| mix(u64::from(b)));
        let own = world(s, &[], on, 0.0);
        let back = mat4_affine_inverse(&own).unwrap_or(IDENTITY);
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in d.prims.iter().flat_map(|p| &p.positions) {
            lo = [0, 1, 2].map(|k| lo[k].min(p[k]));
            hi = [0, 1, 2].map(|k| hi[k].max(p[k]));
        }
        let rnd = kiln_mat::object_random(&o.name);
        // `obj` is in metres, as the renderers have it
        let size = [0, 1, 2].map(|k| (0..3).map(|i| own[i][k] * own[i][k]).sum::<f64>().sqrt().max(1e-18) as f32);
        let height = move |q: &kiln_geo::displace::Point| {
            let Some(Some((p, pics, line))) = slots.get(q.slot) else {
                return 0.0;
            };
            let n = q.normal.map(f64::from);
            let n = [0, 1, 2].map(|k| (0..3).map(|i| back[i][k] * n[i]).sum::<f64>() as f32);
            let l = n.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-20);
            let to = |p: [f64; 3]| mat4_point(&own, p).map(|x| x as f32);
            let mine = [0, 1, 2].map(|k| q.normal[k] / size[k]);
            let len = mine.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-20);
            let at = kiln_mat::At {
                pos: to(q.pos.map(f64::from)),
                obj: [0, 1, 2].map(|k| q.pos[k] * size[k]),
                gen: [0, 1, 2].map(|k| (q.pos[k] - lo[k]) / (hi[k] - lo[k]).max(1e-9)),
                normal: n.map(|x| x / l),
                own_normal: mine.map(|x| x / len),
                uv: [q.uv[0], 1.0 - q.uv[1]],
                place: to([0.0; 3]),
                rnd,
                ..*line
            };
            p.bump(&at, &|i, uv, near| pics[i].at(uv, near))
        };
        Ok((Box::new(height), stamp))
    }
}

/// The half angle from the middle of the picture to its corners, with some room; 0 = it sees all around.
fn wide(s: &Scene, c: &kiln_ir::Camera, lens: f32) -> f32 {
    if c.pano.is_some() || c.ray.is_some() || c.proj == Proj::Ortho {
        return 0.0;
    }
    let [w, h] = s.render.res.map(|x| x as f32);
    // pixels are square: the picture in units of its focal length
    let one = pixels(s, c, lens) * 100.0 / (s.render.pct as f32).max(1.0);
    ((w.hypot(h) * 0.5 / one.max(1e-6)).atan() * 1.15 + c.shift[0].hypot(c.shift[1]) * w.max(h) / one.max(1e-6)).min(3.2)
}

/// Pixels per metre at one metre; orthographic: minus pixels per metre. Where a wide lens stretches the picture, its
/// middle counts.
pub(crate) fn pixels(s: &Scene, c: &kiln_ir::Camera, lens: f32) -> f32 {
    use kiln_ir::camera::Pano;
    let [w, h] = s.render.res.map(|x| x as f32 * s.render.pct as f32 / 100.0);
    let (px, sensor) = match c.fit {
        SensorFit::Vertical => (h, c.sensor_height),
        SensorFit::Horizontal => (w, c.sensor),
        SensorFit::Auto => (w.max(h), c.sensor),
    };
    let turn = |a: f32| w.max(h) / a.abs().max(1e-3);
    match (&c.ray, &c.pano) {
        // rays of its own: nobody knows, so it may look closely
        (Some(_), _) => return w.max(h) * 2.0,
        (_, Some(Pano::Equirect { lon, .. } | Pano::Cylinder { lon, .. })) => {
            return w / (lon[1] - lon[0]).abs().max(1e-3)
        }
        (_, Some(Pano::Equidistant { fov } | Pano::Poly { fov, .. })) => return turn(*fov),
        (_, Some(Pano::Equisolid { lens, .. })) => return px * lens / sensor.max(1e-6),
        (_, Some(Pano::Mirror)) => return turn(4.0),
        (_, Some(Pano::Face)) => return turn(std::f32::consts::FRAC_PI_2),
        _ => {}
    }
    match c.proj {
        Proj::Ortho => -px / c.ortho_scale.max(1e-6),
        _ => px * lens / sensor.max(1e-6),
    }
}

/// World matrix of an object at `frame`, by its keys and parents.
pub(crate) fn world(s: &Scene, tracks: &[Track], id: Id, frame: f32) -> Mat4 {
    placed(id, frame, s.timeline.fps, |i| s.object(i), |i, each| tracks.iter().filter(|t| t.target == i).for_each(each))
}

/// [`world`] where `object` finds an object and `of` goes through the tracks of one: for many objects.
pub(crate) fn placed<'a>(id: Id, frame: f32, fps: f32, object: impl Fn(Id) -> Option<&'a Object>, of: impl Fn(Id, &mut dyn FnMut(&Track))) -> Mat4 {
    let mut m = IDENTITY;
    let mut next = Some(id);
    for _ in 0..64 {
        let Some(o) = next.and_then(&object) else {
            break;
        };
        let mut pos = o.xf.pos.map(f64::from);
        let mut rot = euler_to_quat(o.xf.rot.map(f64::from));
        let mut scale = o.xf.scale.map(f64::from);
        of(o.id, &mut |t| {
            if let Some(q) = crate::extras::turn_at(t, frame) {
                rot = q;
                return;
            }
            let all = crate::extras::sample_at(t, frame, fps);
            let v = |n: usize| f64::from(all.get(n).copied().unwrap_or(0.0));
            match t.prop {
                Prop::Pos => pos = [0, 1, 2].map(v),
                Prop::Scale => scale = [0, 1, 2].map(v),
                Prop::Rot => rot = euler_to_quat([0, 1, 2].map(v)),
                Prop::Quat => {
                    let q = [0, 1, 2, 3].map(v);
                    let l = q.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
                    rot = q.map(|x| x / l);
                }
                _ => {}
            }
        });
        m = mat4_mul(&trs_to_mat4(pos, rot, scale), &m);
        next = o.parent;
    }
    m
}

/// A PNG (8 or 16 bit) or WebP picture as grey, its numbers as stored.
///
/// ```
/// let mut png = vec![];
/// {
///     let mut e = png::Encoder::new(&mut png, 2, 1);
///     e.set_color(png::ColorType::Grayscale);
///     e.set_depth(png::BitDepth::Sixteen);
///     e.write_header().unwrap().write_image_data(&[0, 0, 255, 255]).unwrap();
/// }
/// assert_eq!(kiln_io::geo::grey(&png).unwrap().px, [0.0, 1.0]);
/// ```
pub fn grey(bytes: &[u8]) -> Result<Grey, String> {
    let lum = |c: &[f32]| match c.len() {
        1 | 2 => c[0],
        _ => 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2],
    };
    let (w, h, n, v) = channels(bytes)?;
    let px = v.chunks_exact(n).map(lum).collect();
    Ok(Grey { w, h, px })
}

/// Width, height, channels per pixel, and the values (0 to 1) as the file has them.
fn channels(bytes: &[u8]) -> Result<(usize, usize, usize, Vec<f32>), String> {
    if bytes.starts_with(b"RIFF") {
        let (w, h, px) = crate::webp::decode(bytes)?;
        let px = px.iter().map(|x| f32::from(*x) / 255.0).collect();
        return Ok((w as usize, h as usize, 4, px));
    }
    if !bytes.starts_with(b"\x89PNG") {
        return Err("a height picture must be PNG (8 or 16 bit) or WebP".into());
    }
    let mut d = png::Decoder::new(std::io::Cursor::new(bytes));
    d.set_transformations(png::Transformations::EXPAND);
    let mut r = d.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; r.output_buffer_size().ok_or("too large")?];
    let i = r.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let n = i.color_type.samples();
    let v: Vec<f32> = if i.bit_depth == png::BitDepth::Sixteen {
        let c = buf.as_chunks::<2>().0.iter();
        c.map(|b| f32::from(u16::from_be_bytes(*b)) / 65535.0)
            .collect()
    } else {
        buf.iter().map(|b| f32::from(*b) / 255.0).collect()
    };
    Ok((i.width as usize, i.height as usize, n, v))
}

/// A picture as a material reads it: linear light, repeating, V up.
struct Pic {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
}

impl Pic {
    fn new(bytes: &[u8], srgb: bool) -> Result<Pic, String> {
        let (w, h, n, v) = channels(bytes)?;
        if v.len() < n || n == 0 {
            return Err("an empty picture".into());
        }
        let light = |x: f32| match x {
            _ if !srgb => x,
            x if x <= 0.04045 => x / 12.92,
            x => ((x + 0.055) / 1.055).powf(2.4),
        };
        let px = v.chunks_exact(n).map(|c| match c {
            [g] => [light(*g), light(*g), light(*g), 1.0],
            [g, a] => [light(*g), light(*g), light(*g), *a],
            [r, g, b] => [light(*r), light(*g), light(*b), 1.0],
            c => [light(c[0]), light(c[1]), light(c[2]), c[3]],
        });
        Ok(Pic {
            w,
            h,
            px: px.collect(),
        })
    }

    fn at(&self, uv: [f32; 2], near: bool) -> [f32; 4] {
        let (w, h) = (self.w as i64, self.h as i64);
        let (x, y) = (
            f64::from(uv[0]) * w as f64,
            (1.0 - f64::from(uv[1])) * h as f64,
        );
        let p = |i: i64, j: i64| self.px[(j.rem_euclid(h) * w + i.rem_euclid(w)) as usize];
        if near {
            return p(x.floor() as i64, y.floor() as i64);
        }
        let (x, y) = (x - 0.5, y - 0.5);
        let (i, j) = (x.floor() as i64, y.floor() as i64);
        let (u, v) = ((x - x.floor()) as f32, (y - y.floor()) as f32);
        let (a, b, c, d) = (p(i, j), p(i + 1, j), p(i, j + 1), p(i + 1, j + 1));
        [0, 1, 2, 3].map(|k| {
            let (t, l) = (a[k] + (b[k] - a[k]) * u, c[k] + (d[k] - c[k]) * u);
            t + (l - t) * v
        })
    }
}

/// `s` with its graphs, `subsurf=` and `disp=` evaluated and its `paint` lines painted (pictures in `tex/paint/`).
pub fn lowered(s: &Scene, assets: &mut Assets) -> (Scene, Vec<kiln_geo::Stat>) {
    let (mut out, mut st) = kiln_geo::lower(s, &mut Src::new(assets));
    st.extend(crate::paint::lower(&mut out, assets));
    (out, st)
}

fn own_disp(s: &Scene) -> impl Fn(&kiln_ir::Object) -> bool {
    let own: std::collections::HashSet<String> = s.objects.iter().filter(|o| o.disp.is_some()).map(|o| o.name.clone()).collect();
    move |o| own.contains(&o.name)
}

/// `low`, which is `s` lowered, with the relief that its materials' height pictures give near the camera. For what draws:
/// it can add two million triangles.
pub fn raised(s: &Scene, low: &mut Scene, assets: &mut Assets) -> Vec<kiln_geo::relief::Raised> {
    kiln_geo::relief::raise(low, &mut Src::new(assets), &own_disp(s))
}

/// What [`raised`] would do, without doing it.
pub fn relief_plan(s: &Scene, low: &Scene, assets: &mut Assets) -> Vec<kiln_geo::relief::Raised> {
    kiln_geo::relief::plan(low, &mut Src::new(assets), &own_disp(s))
}

/// What detail levels saved.
pub use kiln_geo::lod::Report as Levels;

/// Detail levels for a scene that is lowered and baked ([`kiln_geo::lod::scene`]); particle shapes keep theirs.
pub(crate) fn leveled(
    s: &mut std::borrow::Cow<Scene>,
    clouds: &[crate::cloud::Cloud],
    assets: &mut Assets,
    (px, from): (f32, usize),
) -> Option<Levels> {
    let mut o = s.as_ref().clone();
    for c in &mut o.objects {
        if clouds.iter().any(|k| k.protos.contains(&c.id)) {
            c.visible = false;
        }
    }
    let r = kiln_geo::lod::scene(&mut o, &mut Src::new(assets), px, from)?;
    for (a, b) in o.objects.iter_mut().zip(&s.objects) {
        a.visible = b.visible;
    }
    *s = std::borrow::Cow::Owned(o);
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Between keys written as `quat` a thing turns as the renderer draws it: evenly, and the short way.
    #[test]
    fn quat_keys_turn_evenly_and_the_short_way() {
        let t = "kiln 1\nscene s\ntimeline fps=24 frames=0..24\nobj A\nclip T\ntrack T A.quat linear 0:0,0,0,1 24:0,-0.9961947,0,-0.0871557\n";
        let s = kiln_lang::parse(t).unwrap();
        let id = s.find(kiln_ir::Kind::Object, "A").unwrap();
        for f in [6.0f32, 12.0, 24.0] {
            let m = super::world(&s, &s.clips[0].tracks, id, f);
            let a = (170.0 * f64::from(f) / 24.0).to_radians();
            assert!((m[0][0] - a.cos()).abs() < 1e-4 && (m[0][2] - a.sin()).abs() < 1e-4, "{f}: {m:?}");
        }
    }

    /// Smooth keys: slow at first, as it is drawn.
    #[test]
    fn a_smooth_key_moves_a_thing_as_it_is_drawn() {
        let mut s = Scene::new("s");
        s.objects.push(kiln_ir::Object::new(Id(1), "Jug"));
        let t = Track { target: Id(1), prop: Prop::Pos, interp: kiln_ir::Interp::Cubic, times: vec![0.0, 10.0], values: [[0.0; 9], [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]].concat() };
        let x = |f: f32| world(&s, std::slice::from_ref(&t), Id(1), f)[0][3];
        assert!((x(2.5) - 0.15625).abs() < 1e-6 && x(5.0) == 0.5, "{}", x(2.5));
    }

    fn seen(cam: &str) -> Vec<Eye> {
        let t = format!("render res=1000x500\nmesh c cube\nobj a mesh=c\n{cam}\n");
        let s = kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}"));
        let a = s.objects.iter().find(|o| o.name == "a").expect("a").id;
        kiln_geo::Source::eyes(&mut Src::new(&mut Assets::new(".")), &s, a)
    }

    #[test]
    fn every_camera_says_how_close_it_looks() {
        let px = |cam: &str| seen(cam)[0].px;
        assert!((px("cam C pos=0,-5,0 rot=90,0,0 lens=36 sensor=36") - 1000.0).abs() < 1.0);
        let round = px("cam C pos=0,-5,0 pano=equirect");
        assert!(
            (round - 1000.0 / std::f32::consts::TAU).abs() < 1.0,
            "{round}"
        );
        assert!(
            (px("cam C pos=0,-5,0 pano=fisheye fov=180") - 1000.0 / std::f32::consts::PI).abs()
                < 1.0
        );
    }
}

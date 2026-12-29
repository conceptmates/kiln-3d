//! `render far=`: what is farther than that is drawn once, as a flat picture that stands in front of the camera and is the
//! same in every frame of a shot. The old trick of the painted backdrop, with a picture of the scene itself.
//!
//! - The scene is cut at the depth `cut`. Near things are drawn in every frame. The picture stands at twice the depth
//!   ([`Sheet::at`]): then what is nearest in it and what is endlessly far are wrong by the same, half of what a picture at
//!   the cut would be.
//! - Only the camera sees the picture. Light, shadows and mirrors still meet the real far things.
//! - The fog between the camera and the picture is there in every frame, so the picture must hold only the fog behind it
//!   ([`paint`]).
use crate::{glb::Assets, load};
use kiln_ir::math::{mat3_to_euler, mat4_point, Mat4};
use kiln_ir::{AssetRef, Camera, Filter, Id, Material, Mesh, MeshData, MeshInst, MeshSrc, ObjKind, Object, PrimData, Proj, Prop, Scene, SensorFit, Tex, TexSlot, Track, Wrap};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

type D3 = [f64; 3];

/// Pixels a far thing may slide over the shot, though a real one would not.
pub const SLIDE: f64 = 2.0;
/// `far=auto` never cuts nearer than this, metres.
const LEAST: f64 = 5.0;
/// The picture starts this much before the cut, so that no gap opens at the seam.
const LAP: f64 = 0.97;
/// Pixels of the picture for one of the film: it is looked at through a filter.
const FINE: f64 = 1.6;
/// Longest side of the picture.
const MOST: f64 = 6144.0;

fn dot(a: D3, b: D3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: D3, b: D3) -> D3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(a: D3) -> D3 {
    let n = dot(a, a).sqrt().max(1e-12);
    a.map(|x| x / n)
}

fn sub(a: D3, b: D3) -> D3 {
    std::array::from_fn(|i| a[i] - b[i])
}

/// Where the picture stands and what it must show.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    /// Things deeper than this are in the picture, metres along [`Sheet::fwd`].
    pub cut: f64,
    /// Where the picture is taken from: the middle of the camera's way.
    pub eye: D3,
    pub right: D3,
    pub up: D3,
    pub fwd: D3,
    /// Half its width and height, for one metre of depth.
    pub half: [f64; 2],
    pub res: [u32; 2],
    /// Pixels the far things slide over the shot, and in the frame in which they slide most.
    pub over: f64,
    pub step: f64,
    /// The cut at which they slide [`SLIDE`] pixels over the shot, metres.
    pub need: f64,
    /// The frame it is taken in.
    pub frame: i32,
    /// From where to where the camera sees, metres: what it leaves out is not in the picture either.
    pub clip: [f32; 2],
    /// The camera along the way: a few frames and where it is in them.
    pub way: Vec<(i32, D3)>,
    /// The fog before the picture is in it, none is drawn there.
    pub fog_in: bool,
}

impl Sheet {
    /// How far away the picture stands, metres.
    pub fn at(&self) -> f64 {
        2.0 * self.cut
    }

    /// Is the point `d` metres from the eye in the picture?
    pub fn shows(&self, d: D3) -> bool {
        let z = dot(d, self.fwd);
        z > 0.0 && (dot(d, self.right) / z).abs() < self.half[0] && (dot(d, self.up) / z).abs() < self.half[1]
    }

    /// The same view from another place, in another frame.
    pub fn from(&self, (frame, eye): (i32, D3)) -> Sheet {
        Sheet { frame, eye, ..self.clone() }
    }

    fn depth(&self, p: D3) -> f64 {
        dot(sub(p, self.eye), self.fwd)
    }
}

/// The triangles of a mesh; `None` for what is no mesh (a scan of points has only a box).
fn data(assets: &mut Assets, m: &Mesh) -> Option<MeshData> {
    match &m.src {
        MeshSrc::Prim(p) => Some(crate::prim::build(p)),
        MeshSrc::Inline(d) => Some((**d).clone()),
        MeshSrc::Ref(r) => match load::splats(assets, r) {
            Ok(None) => load::mesh_data(assets, r).ok(),
            _ => None,
        },
    }
}

/// The boxes of meshes, in their own axes.
#[derive(Default)]
struct Boxes(HashMap<Id, Option<[[f32; 3]; 2]>>);

impl Boxes {
    fn of(&mut self, s: &Scene, o: &Object, assets: &mut Assets) -> Option<[[f32; 3]; 2]> {
        let ObjKind::Mesh(mi) = &o.kind else { return None };
        *self.0.entry(mi.mesh).or_insert_with(|| {
            let m = s.mesh(mi.mesh)?;
            if let MeshSrc::Ref(r) = &m.src {
                return load::mesh_bounds(assets, r).ok().flatten();
            }
            let d = data(assets, m)?;
            let all = d.prims.iter().flat_map(|p| &p.positions);
            let b = all.fold([[f32::MAX; 3], [f32::MIN; 3]], |[lo, hi], p| [std::array::from_fn(|i| lo[i].min(p[i])), std::array::from_fn(|i| hi[i].max(p[i]))]);
            (b[0][0] <= b[1][0]).then_some(b)
        })
    }
}

/// What the scene does while the shot runs: its keys, and what moves.
pub struct Moves {
    pub(crate) tracks: Vec<Track>,
    moving: HashSet<Id>,
    /// Lamps that change.
    pub lamps: Vec<String>,
    /// What is no object changes too: a material, the world.
    pub looks: bool,
    /// Nothing but cameras moves or changes.
    calm: bool,
}

impl Moves {
    pub fn new(s: &Scene, assets: &mut Assets) -> Moves {
        let tracks = crate::pano::tracks(s, assets);
        let alive = |t: &Track| {
            let n = t.values.len() / t.times.len().max(1);
            n > 0 && t.values.chunks(n).any(|v| v.iter().zip(&t.values).any(|(a, b)| (a - b).abs() > 1e-6))
        };
        let keyed: HashSet<Id> = tracks.iter().filter(|t| alive(t)).map(|t| t.target).collect();
        let looks = keyed.iter().any(|id| s.object(*id).is_none());
        let own = |o: &Object| {
            let kept = matches!(&o.kind, ObjKind::Mesh(m) if m.skin.is_none()) || !matches!(o.kind, ObjKind::Mesh(_));
            keyed.contains(&o.id) || !kept || o.phys.is_some() || !o.moves.is_empty() || !o.rig.is_empty() || !o.cons.is_empty() || o.armature.is_some() || o.parent_bone.is_some()
        };
        let by: HashMap<Id, &Object> = s.objects.iter().map(|o| (o.id, o)).collect();
        let moves = |o: &Object| {
            let mut at = Some(o);
            for _ in 0..64 {
                let Some(o) = at else { return false };
                if own(o) {
                    return true;
                }
                at = o.parent.and_then(|p| by.get(&p).copied());
            }
            false
        };
        let moving: HashSet<Id> = s.objects.iter().filter(|o| moves(o)).map(|o| o.id).collect();
        let lamps = s.objects.iter().filter(|o| matches!(o.kind, ObjKind::Light(_)) && moving.contains(&o.id)).map(|o| o.name.clone()).collect();
        let camera = |i: &Id| s.object(*i).is_some_and(|o| matches!(o.kind, ObjKind::Camera(_)));
        let calm = keyed.iter().chain(&moving).all(camera);
        Moves { tracks, moving, lamps, looks, calm }
    }

    /// This object is drawn in every frame.
    pub fn live(&self, id: Id) -> bool {
        self.moving.contains(&id)
    }

    /// The first key of `of` for `prop`, at `frame`.
    fn at(&self, s: &Scene, of: Id, prop: Prop, frame: i32) -> Option<Vec<f32>> {
        let t = self.tracks.iter().rev().find(|t| t.target == of && t.prop == prop && !t.times.is_empty())?;
        Some(crate::extras::sample_at(t, frame as f32, s.timeline.fps))
    }
}

/// The camera in one frame.
pub(crate) struct View {
    at: D3,
    /// To the right, up and ahead.
    pub axes: [D3; 3],
    /// Its corners, for one metre ahead.
    pub corners: [[f64; 2]; 4],
    /// Pixels for one metre to the side, one metre ahead.
    px: f64,
}

pub(crate) fn view(s: &Scene, m: &Moves, w: &Mat4, k: &Camera, id: Id, frame: i32, res: [u32; 2]) -> Result<View, String> {
    if k.proj != Proj::Persp || k.stereo.is_some() {
        return Err("it needs a plain camera with a lens".into());
    }
    let lens = m.at(s, id, Prop::Lens, frame).map_or(k.lens, |v| v[0]);
    let shift = m.at(s, id, Prop::Shift, frame).map_or(k.shift, |v| [v[0], v[1]]);
    let [rw, rh] = res.map(f64::from);
    let long = rw.max(rh);
    let (sensor, side) = match k.fit {
        SensorFit::Vertical => (k.sensor_height, rh),
        SensorFit::Horizontal => (k.sensor, rw),
        SensorFit::Auto => (k.sensor, long),
    };
    let px = f64::from(lens / sensor) * side;
    let col = |i: usize| unit([w[0][i], w[1][i], w[2][i]]);
    let mid = shift.map(|x| f64::from(x) * side);
    let corners = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]].map(|[x, y]: [f64; 2]| [(x * rw / 2.0 + mid[0]) / px, (y * rh / 2.0 + mid[1]) / px]);
    Ok(View { at: [w[0][3], w[1][3], w[2][3]], axes: [col(0), col(1), col(2).map(|x| -x)], corners, px })
}

/// Work out the picture for the shot `frames`, drawn at `res`. `far` as written: metres, or 0 for the nearest that is right.
pub fn plan(s: &Scene, m: &Moves, frames: &[i32], res: [u32; 2], far: f32, assets: &mut Assets) -> Result<Sheet, String> {
    let sample = |t: &Track, f: f32| crate::extras::sample_at(t, f, s.timeline.fps);
    let hier = kiln_phys::setup::Hier::new(s, &m.tracks, &sample);
    let first = *frames.first().ok_or("no frames")?;
    let cam = s.active_camera(first).ok_or("no camera")?;
    let Some(ObjKind::Camera(k)) = s.object(cam).map(|o| &o.kind) else { return Err("no camera".into()) };
    let mut views = vec![];
    for f in frames {
        if s.active_camera(*f) != Some(cam) {
            return Err(format!("at f{f} another camera takes over: it works for one shot, render every shot with its own frames="));
        }
        views.push(view(s, m, &hier.world(cam, f64::from(*f), &|_| None), k, cam, *f, res)?);
    }
    let sum = |i: usize| unit(views.iter().fold([0.0; 3], |a, v| std::array::from_fn(|k| a[k] + v.axes[i][k])));
    let fwd = sum(2);
    let right = unit(cross(fwd, sum(1)));
    let up = cross(right, fwd);
    let side = |f: fn(f64, f64) -> f64, from: f64, i: usize| views.iter().map(|v| v.at[i]).fold(from, f);
    let eye: D3 = std::array::from_fn(|i| 0.5 * (side(f64::min, f64::MAX, i) + side(f64::max, f64::MIN, i)));
    // the rays through the corners, and how far to the side they go for a metre ahead
    let mut rays = vec![];
    for (v, f) in views.iter().zip(frames) {
        for c in v.corners {
            let d: D3 = std::array::from_fn(|i| v.axes[2][i] + c[0] * v.axes[0][i] + c[1] * v.axes[1][i]);
            let z = dot(d, fwd);
            if z < 0.3 * dot(d, d).sqrt() {
                return Err(format!("at f{f} the camera has turned too far for one flat picture: render the shot in parts"));
            }
            rays.push((v.at, d.map(|x| x / z)));
        }
    }
    let wide = rays.iter().map(|(_, d)| dot(*d, right).hypot(dot(*d, up))).fold(0.0, f64::max);
    let px = views.iter().map(|v| v.px).fold(0.0, f64::max);
    // pixels that a way of the camera moves a thing one metre ahead
    let slide = |a: D3, b: D3| {
        let d = sub(a, b);
        px * (dot(d, right).hypot(dot(d, up)) + wide * dot(d, fwd).abs())
    };
    let over = 2.0 * views.iter().map(|v| slide(v.at, eye)).fold(0.0, f64::max);
    let step = views.windows(2).zip(frames.windows(2)).filter(|(_, f)| f[1] == f[0] + 1).map(|(v, _)| slide(v[0].at, v[1].at)).fold(0.0, f64::max);
    let need = over / (2.0 * SLIDE);
    let frame = frames[frames.len() / 2];
    let mut f = Sheet { cut: f64::from(far), eye, right, up, fwd, half: [0.0; 2], res: [0; 2], over, step, need, frame, clip: k.clip, way: vec![], fog_in: false };
    // a shot of one frame has its picture taken right there
    if views.len() > 1 {
        let places: &[usize] = if m.calm { &[0, 3] } else { &[0, 1, 2, 3] };
        f.way = places.iter().map(|i| i * (views.len() - 1) / 3).map(|i| (frames[i], views[i].at)).collect();
    }
    if far <= 0.0 {
        f.cut = (need * 1.02).max(LEAST);
        let mut boxes = Boxes::default();
        // what moves is drawn in every frame, so it has to be in front of the picture
        for o in s.objects.iter().filter(|o| o.visible && m.moving.contains(&o.id)) {
            let Some(b) = boxes.of(s, o, assets) else { continue };
            for t in [first, frame, frames[frames.len() - 1]] {
                f.cut = f.cut.max(0.55 * span(&f, &hier.world(o.id, f64::from(t), &|_| None), &b)[1]);
            }
        }
    }
    (f.over, f.step) = (over / f.at(), step / f.at());
    for (at, d) in rays {
        let t = f.at() - f.depth(at);
        let q: D3 = std::array::from_fn(|i| at[i] - eye[i] + d[i] * t);
        f.half = [f.half[0].max(dot(q, right).abs() / f.at()), f.half[1].max(dot(q, up).abs() / f.at())];
    }
    f.half = f.half.map(|x| x * 1.01);
    let fine = (FINE * px).min(MOST / (2.0 * f.half[0].max(f.half[1])));
    f.res = f.half.map(|x| ((x * fine).round() as u32).max(8) * 2);
    Ok(f)
}

/// The nearest and the farthest depth of a box.
fn span(f: &Sheet, w: &Mat4, [lo, hi]: &[[f32; 3]; 2]) -> [f64; 2] {
    let mut r = [f64::MAX, f64::MIN];
    for i in 0..8 {
        let p = std::array::from_fn(|k| f64::from(if i >> k & 1 == 0 { lo[k] } else { hi[k] }));
        let d = f.depth(mat4_point(w, p));
        r = [r[0].min(d), r[1].max(d)];
    }
    r
}

/// The scene with every mesh in front of the cut or behind it.
#[derive(Clone, Debug)]
pub struct Cut {
    scene: Scene,
    /// Only the film shows these, only the picture shows those.
    near: Vec<Id>,
    far: Vec<Id>,
    /// Things that move behind the picture, so nobody sees them.
    pub lost: Vec<String>,
    /// Things in the picture.
    pub count: usize,
}

/// Cut `s` (its graphs evaluated) at the depth of `f`.
pub fn cut(s: &Scene, m: &Moves, f: &Sheet, assets: &mut Assets) -> Cut {
    let sample = |t: &Track, f: f32| crate::extras::sample_at(t, f, s.timeline.fps);
    let hier = kiln_phys::setup::Hier::new(s, &m.tracks, &sample);
    let mut boxes = Boxes::default();
    let mut c = Cut { scene: s.clone(), near: vec![], far: vec![], lost: vec![], count: 0 };
    for (i, o) in s.objects.iter().enumerate() {
        let ObjKind::Mesh(mi) = &o.kind else { continue };
        if !o.visible || !o.camera {
            continue;
        }
        let w = hier.world(o.id, f64::from(f.frame), &|_| None);
        let depth = boxes.of(s, o, assets).map(|b| span(f, &w, &b));
        if m.moving.contains(&o.id) {
            c.near.push(o.id);
            if depth.is_some_and(|d| d[1] > f.at()) {
                c.lost.push(o.name.clone());
            }
            continue;
        }
        // no box, no place: a scan of points, for one. Both show it
        let Some([lo, hi]) = depth else { continue };
        if hi <= f.cut || (hi - lo < 0.15 * f.cut && lo + hi < 2.0 * f.cut) {
            c.near.push(o.id);
        } else if lo >= f.cut || hi - lo < 0.15 * f.cut {
            c.far.push(o.id);
            c.count += 1;
        } else if let Some([a, b, z]) = parts(s, o, mi, &w, f, assets) {
            let mut add = |what: &str, p: Option<(MeshData, Vec<Id>)>| {
                let (data, mats) = p?;
                let mesh = c.scene.alloc_id();
                c.scene.meshes.push(Mesh { id: mesh, name: format!("{} {what}", o.name), src: MeshSrc::Inline(Box::new(data)), mats, targets: vec![], extras: s.mesh(mi.mesh).map(|m| m.extras.clone()).unwrap_or_default() });
                Some(mesh)
            };
            let [a, b, z] = [add("near", a), add("seam", b), add("far", z)];
            let mut like = |mesh: Id, what: &str| {
                let mut n = Object { id: Id(0), name: format!("{} {what}", o.name), mats: vec![], src: None, ..o.clone() };
                n.kind = ObjKind::Mesh(MeshInst { mesh, ..mi.clone() });
                c.scene.add_object(n)
            };
            // both show the seam
            b.map(|b| like(b, "seam"));
            if let Some(z) = z.map(|z| like(z, "far")) {
                c.far.push(z);
                c.count += 1;
            }
            match a {
                Some(a) => {
                    let near = &mut c.scene.objects[i];
                    near.kind = ObjKind::Mesh(MeshInst { mesh: a, ..mi.clone() });
                    near.mats.clear();
                    c.near.push(o.id);
                }
                // it stays for what hangs on it
                None => c.scene.objects[i].visible = false,
            }
        }
    }
    c
}

/// The parts of a mesh before the seam, in it and behind it; `None`: it cannot be cut.
#[allow(clippy::type_complexity)]
fn parts(s: &Scene, o: &Object, mi: &MeshInst, w: &Mat4, f: &Sheet, assets: &mut Assets) -> Option<[Option<(MeshData, Vec<Id>)>; 3]> {
    let mesh = s.mesh(mi.mesh)?;
    let volume = |m: &Id| s.materials.iter().any(|x| x.id == *m && x.volume.is_some());
    if mi.outline.is_some() || !mi.morph.is_empty() || !o.strands.is_empty() || o.disp.is_some() || o.subsurf.is_some() || o.holdout || o.shadow_catcher {
        return None;
    }
    let data = data(assets, mesh)?;
    let mats: Vec<Id> = (0..data.prims.len()).map(|i| o.mats.get(i).or(mesh.mats.get(i)).copied()).collect::<Option<_>>()?;
    if mats.iter().any(volume) || data.prims.iter().any(|p| p.mode != 4 || !p.targets.is_empty() || !p.joints.is_empty()) {
        return None;
    }
    let (seam, cut) = (LAP * f.cut, f.cut);
    let one = |keep: &(dyn Fn(PrimData, &dyn Fn([f32; 3]) -> f64) -> PrimData + Sync)| {
        let depth = |p: [f32; 3]| f.depth(mat4_point(w, p.map(f64::from)));
        let all: Vec<(PrimData, Id)> = data.prims.iter().zip(&mats).map(|(p, m)| (keep(p.clone(), &depth), *m)).filter(|p| !p.0.indices.is_empty()).collect();
        let (prims, mats): (Vec<_>, Vec<_>) = all.into_iter().unzip();
        (!prims.is_empty()).then_some((MeshData { prims }, mats))
    };
    Some([
        one(&|p, d| half(&p, &|x| seam - d(x))),
        one(&|p, d| half(&half(&p, &|x| d(x) - seam), &|x| cut - d(x))),
        one(&|p, d| half(&p, &|x| d(x) - cut)),
    ])
}

/// The part of a mesh where `side` is not negative; triangles across are cut.
fn half(p: &PrimData, side: &dyn Fn([f32; 3]) -> f64) -> PrimData {
    let d: Vec<f64> = p.positions.iter().map(|x| side(*x)).collect();
    // every corner of the result: between which two, and how far on
    let (mut from, mut ids) = (Vec::<(u32, u32, f32)>::new(), HashMap::<(u32, u32), u32>::new());
    let mut corner = |a: u32, b: u32| {
        let (a, b) = (a.min(b), a.max(b));
        *ids.entry((a, b)).or_insert_with(|| {
            let (x, y) = (d[a as usize], d[b as usize]);
            from.push((a, b, if a == b { 0.0 } else { (x / (x - y)) as f32 }));
            from.len() as u32 - 1
        })
    };
    let mut indices = vec![];
    let every: Vec<u32> = if p.indices.is_empty() { (0..p.positions.len() as u32).collect() } else { p.indices.clone() };
    for t in every.as_chunks::<3>().0 {
        let inside = |i: u32| d[i as usize] >= 0.0;
        let mut ring = vec![];
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            if inside(a) {
                ring.push(corner(a, a));
            }
            if inside(a) != inside(b) {
                ring.push(corner(a, b));
            }
        }
        for i in 2..ring.len() {
            indices.extend([ring[0], ring[i - 1], ring[i]]);
        }
    }
    fn mix<const N: usize>(v: &[[f32; N]], from: &[(u32, u32, f32)]) -> Vec<[f32; N]> {
        if v.is_empty() {
            return vec![];
        }
        from.iter().map(|&(a, b, t)| std::array::from_fn(|i| v[a as usize][i] + (v[b as usize][i] - v[a as usize][i]) * t)).collect()
    }
    let len = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
    PrimData {
        positions: mix(&p.positions, &from),
        normals: mix(&p.normals, &from).into_iter().map(|v| v.map(|x| x / len(v))).collect(),
        tangents: mix(&p.tangents, &from).into_iter().map(|[x, y, z, w]| [x, y, z, if w < 0.0 { -1.0 } else { 1.0 }]).collect(),
        uv0: mix(&p.uv0, &from),
        uv1: mix(&p.uv1, &from),
        uv_extra: p.uv_extra.iter().map(|v| mix(v, &from)).collect(),
        colors: mix(&p.colors, &from),
        pivot: mix(&p.pivot, &from),
        sway: if p.sway.is_empty() { vec![] } else { from.iter().map(|x| p.sway[x.0 as usize]).collect() },
        indices,
        faces: vec![],
        ..PrimData::default()
    }
}

/// What stands in the place of the picture.
#[derive(Clone, Copy, Debug)]
pub enum Fill<'a> {
    /// Nothing: the far things themselves.
    Open,
    /// One brightness, to measure the fog in front of it.
    Flat(f32),
    /// The picture (a file from the scene's folder), times this.
    Picture(&'a str, f32),
}

const EYE: &str = "far view";

impl Cut {
    /// The scene as the film shows it, with the picture.
    pub fn film(&self, f: &Sheet, file: &str, times: f32) -> Scene {
        let mut s = self.scene.clone();
        hide(&mut s, &self.far);
        sheet(&mut s, f, Fill::Picture(file, times));
        s.render.far = None;
        s
    }

    /// The scene seen from the middle of the way, without the near things: through the camera, not for the light.
    pub fn view(&self, f: &Sheet, fill: Fill) -> Scene {
        let mut s = self.scene.clone();
        hide(&mut s, &self.near);
        // smoke, liquid and a sea go on: what of it hangs before the picture in this frame must not leave its trace there
        s.objects.iter_mut().filter(|o| o.phys.as_ref().is_some_and(|p| p.smoke.is_some() || p.liquid.is_some() || p.water.is_some())).for_each(|o| o.visible = false);
        if !matches!(fill, Fill::Open) {
            hide(&mut s, &self.far);
            sheet(&mut s, f, fill);
        }
        let mut o = Object::new(Id(0), EYE);
        // the longer side is the sensor
        let sensor = 36.0;
        let lens = (sensor / (2.0 * f.half[0].max(f.half[1]))) as f32;
        o.kind = ObjKind::Camera(Camera { lens, sensor: sensor as f32, fit: SensorFit::Auto, clip: f.clip, clip_set: f.clip != Camera::default().clip, ..Default::default() });
        o.xf.pos = f.eye.map(|x| x as f32);
        let m = std::array::from_fn(|i| [f.right[i], f.up[i], -f.fwd[i]]);
        o.xf.rot = mat3_to_euler(&m).map(|x| x as f32);
        s.add_object(o);
        s.look_through(EYE);
        let r = &mut s.render;
        (r.far, r.shutter, r.shutter_set, r.bloom) = (None, 0.0, true, None);
        r.comp.clear();
        s
    }
}

fn hide(s: &mut Scene, ids: &[Id]) {
    let ids: HashSet<&Id> = ids.iter().collect();
    s.objects.iter_mut().filter(|o| ids.contains(&o.id)).for_each(|o| o.camera = false);
}

fn sheet(s: &mut Scene, f: &Sheet, fill: Fill) {
    let (mat, mesh) = (s.alloc_id(), s.alloc_id());
    let mut m = Material::new(mat, EYE);
    (m.unlit, m.rough, m.specular) = (true, 1.0, 0.0);
    let k = match fill {
        Fill::Flat(k) => k,
        Fill::Picture(file, k) => {
            m.extras.insert("kiln_full".into(), true.into());
            if f.fog_in {
                m.extras.insert("kiln_fog_in".into(), true.into());
            }
            m.tex.push(Tex { slot: TexSlot::Base, src: AssetRef::parse(file), uv: 0, xf: None, wrap: Wrap::Clamp, filter: Filter::Linear });
            k
        }
        Fill::Open => return,
    };
    m.base = [k, k, k, 1.0];
    let mut p = PrimData::default();
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        p.positions.push(std::array::from_fn(|i| ((f.fwd[i] + x * f.half[0] * f.right[i] + y * f.half[1] * f.up[i]) * f.at()) as f32));
        p.normals.push(f.fwd.map(|x| -x as f32));
        p.uv0.push([(0.5 + 0.5 * x) as f32, (0.5 - 0.5 * y) as f32]);
    }
    p.indices = vec![0, 1, 2, 0, 2, 3];
    s.materials.push(m);
    s.meshes.push(Mesh { id: mesh, name: EYE.into(), src: MeshSrc::Inline(Box::new(MeshData { prims: vec![p] })), mats: vec![mat], targets: vec![], extras: Default::default() });
    let mut o = Object::new(Id(0), "far picture");
    o.kind = ObjKind::Mesh(MeshInst { mesh, skin: None, morph: vec![], outline: None });
    o.xf.pos = f.eye.map(|x| x as f32);
    o.shadow = false;
    s.add_object(o);
    for o in &mut s.objects {
        if let ObjKind::Camera(c) = &mut o.kind {
            c.clip[1] = c.clip[1].max(3.0 * f.at() as f32);
        }
    }
}

/// A picture that holds light.
pub struct Light<'a> {
    pub w: usize,
    pub h: usize,
    pub px: &'a [[f32; 4]],
}

impl Light<'_> {
    /// At `x`, `y` (0 to 1), smoothly.
    fn at(&self, x: f32, y: f32) -> [f32; 3] {
        let (x, y) = ((x * self.w as f32 - 0.5).clamp(0.0, self.w as f32 - 1.0), (y * self.h as f32 - 0.5).clamp(0.0, self.h as f32 - 1.0));
        let (i, j) = (x as usize, y as usize);
        let p = |i: usize, j: usize| self.px[j.min(self.h - 1) * self.w + i.min(self.w - 1)];
        let (a, b, c, d) = (p(i, j), p(i + 1, j), p(i, j + 1), p(i + 1, j + 1));
        let (u, v) = (x.fract(), y.fract());
        std::array::from_fn(|k| (a[k] * (1.0 - u) + b[k] * u) * (1.0 - v) + (c[k] * (1.0 - u) + d[k] * u) * v)
    }
}

/// The picture for the sheet from what the camera saw, and what its colours are to be multiplied by. `fog`: the same view of a
/// black and of a white sheet. What the fog lets through times the picture, and what it adds, is then what the camera saw.
///
/// ```
/// use kiln_io::far::{paint, Light};
/// let flat = |v: f32| vec![[v, v, v, 1.0]; 64];
/// let (seen, black, white) = (flat(0.5), flat(0.3), flat(0.7));
/// let l = |px| Light { w: 8, h: 8, px };
/// // the fog adds 0.3 and lets 0.4 through: 0.5 is there where the picture is (0.5 - 0.3) / 0.4
/// let (rgb, times) = paint(&l(&seen), Some((&l(&black), &l(&white))));
/// let c = (rgb[0] as f32 / 255.0 + 0.055) / 1.055;
/// assert!((c.powf(2.4) * times - 0.5).abs() < 0.01, "{} {times}", rgb[0]);
/// ```
pub fn paint(seen: &Light, fog: Option<(&Light, &Light)>) -> (Vec<u8>, f32) {
    let (w, h) = (seen.w, seen.h);
    let clear = |i: usize| {
        let p = seen.px[i];
        let Some((black, white)) = fog else { return [p[0], p[1], p[2]] };
        let (x, y) = (((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32);
        let (b, t) = (black.at(x, y), white.at(x, y));
        // where nothing comes through it does not matter
        std::array::from_fn(|k| (p[k] - b[k]).max(0.0) / (t[k] - b[k]).max(0.02))
    };
    let px: Vec<[f32; 3]> = (0..w * h).into_par_iter().map(clear).collect();
    let mut most: Vec<f32> = px.iter().step_by(7).map(|p| p[0].max(p[1]).max(p[2])).collect();
    let k = (most.len() - 1) * 9995 / 10000;
    // brighter spots (the sun) are cut off: with them all the rest would have too few steps
    let times = most.select_nth_unstable_by(k, f32::total_cmp).1.clamp(0.05, 16.0);
    let mut out = vec![0u8; w * h * 3];
    out.par_chunks_mut(3).zip(&px).enumerate().for_each(|(i, (o, p))| {
        for k in 0..3 {
            let x = (p[k] / times).clamp(0.0, 1.0);
            let x = 255.0 * if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
            // a little noise, so that a clear sky has no steps
            let mut n = (i * 3 + k) as u32;
            n = (n ^ (n >> 15)).wrapping_mul(0x2c1b_3c6d);
            n = (n ^ (n >> 12)).wrapping_mul(0x297a_2d39);
            o[k] = (x + ((n ^ (n >> 15)) >> 8) as f32 / (1u32 << 24) as f32).min(255.0) as u8;
        }
    });
    (out, times)
}

/// How much two looks at the same evenly lit sheet through the fog differ where they differ most, as a part of what is
/// seen there; `usual` is how bright the picture is. Noise is left out: the looks are compared in pieces, not in pixels.
pub fn apart(a: &Light, b: &Light, usual: f32) -> f32 {
    let (nx, ny) = (a.w.div_ceil(PIECE), a.h.div_ceil(PIECE));
    let mean = |l: &Light, x: usize, y: usize| {
        let (mut sum, mut n) = (0.0, 0.0);
        for j in y * PIECE..((y + 1) * PIECE).min(l.h) {
            for i in x * PIECE..((x + 1) * PIECE).min(l.w) {
                sum += luma(l.px[j * l.w + i]);
                n += 1.0;
            }
        }
        sum / n
    };
    let mut most = 0.0_f32;
    for y in 0..ny {
        for x in 0..nx {
            let (p, q) = (mean(a, x, y), mean(b, x, y));
            most = most.max((p - q).abs() / (0.5 * (p + q) + 0.25 * usual).max(1e-6));
        }
    }
    most
}

const PIECE: usize = 16;

fn luma(p: [f32; 4]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

/// How bright the picture is on the whole.
pub fn usual(l: &Light) -> f32 {
    l.px.iter().map(|p| luma(*p)).sum::<f32>() / l.px.len().max(1) as f32
}

/// What of the air between the camera and the picture cannot be in the picture.
pub fn alive(s: &Scene) -> Option<&'static str> {
    if s.objects.iter().any(|o| o.visible && o.phys.as_ref().is_some_and(|p| p.smoke.is_some())) {
        return Some("smoke");
    }
    s.world.sky.as_ref().and_then(|k| k.clouds.as_ref()).map(|_| "a layer of clouds")
}

/// Is there air that takes light on the way?
pub fn foggy(s: &Scene) -> bool {
    s.world.fog.as_ref().is_some_and(|f| f.density > 0.0) || s.materials.iter().any(|m| m.volume.is_some())
}

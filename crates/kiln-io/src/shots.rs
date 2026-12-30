//! Finds where the camera of a `cam … shot=` line stands ([`kiln_ir::shot`]): the subject's real points give the size and
//! the place in the picture, rays give what blocks the view and what the camera would stand in.
use crate::stage::{cut_of, Stage};
use crate::{glb::Assets, load, rig, Error};
use kiln_ir::{math, shot::*, Camera, Id, MeshData, MeshSrc, ObjKind, Proj, Prop, Scene, SensorFit, Track};
use kiln_phys::{rays::Solid, setup::Hier};
use std::cell::{OnceCell, RefCell};
use std::collections::{hash_map::Entry, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

pub(crate) type V = [f64; 3];
pub(crate) fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
pub(crate) fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
pub(crate) fn mul(a: V, k: f64) -> V {
    a.map(|v| v * k)
}
pub(crate) fn dot(a: V, b: V) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub(crate) fn len(a: V) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: V, or: V) -> V {
    let l = len(a);
    if l > 1e-9 { mul(a, 1.0 / l) } else { or }
}

/// A camera's place for a shot, and how good it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Solved {
    pub cam: Id,
    pub pos: V,
    pub quat: math::Quat,
    /// Metres along the view to the front of what is shown.
    pub focus: f64,
    /// Width of the view for an orthographic camera.
    pub ortho: Option<f64>,
    /// The part of the picture's width and height the shown part of the subject takes.
    pub fill: [f64; 2],
    /// Its left, right, bottom and top edge in the picture, -1..1.
    pub edges: [f64; 4],
    /// The part of it that nothing hides.
    pub visible: f64,
    /// What hides most of the rest.
    pub blocker: Option<Id>,
    /// Degrees the camera went from the side and the height that were asked for.
    pub moved: [f64; 2],
    /// `side=` and `angle=` that ask for this view.
    pub asks: [f64; 2],
    /// Smaller is better.
    pub cost: f64,
    /// Its f-stop and focus, when they are left to Kiln.
    pub lens: Option<crate::focus::Work>,
    /// Its near plane, for a thing nearer than the camera's own.
    pub near: Option<f64>,
    /// Its far plane, for a thing beyond the camera's own.
    pub far: Option<f64>,
    /// It has a shot: `pos` and `quat` are where it goes, not where it is.
    pub goes: bool,
    /// The frame it was composed for.
    pub frame: i32,
}

/// A mesh: its points (more on the faces after its own), its triangles, and what answers rays, made when the first one asks.
#[derive(Clone)]
struct Shape {
    on: Rc<Vec<[f32; 3]>>,
    own: usize,
    tris: Rc<Vec<[u32; 3]>>,
    solid: Rc<OnceCell<Option<Solid>>>,
    /// Places spread over its faces, made when the first one asks.
    picks: Rc<OnceCell<Vec<Pick>>>,
}

impl Shape {
    fn new(d: &MeshData) -> Shape {
        let (p, t) = kiln_phys::setup::soup(d);
        Shape { on: Rc::new(over(&p, &t)), own: p.len(), tris: Rc::new(t), solid: Default::default(), picks: Default::default() }
    }
    /// The same mesh bent: the places on its faces stay where they are on them.
    fn bent(&self, d: &MeshData) -> Shape {
        let new = Shape::new(d);
        let same = new.own == self.own && new.tris.len() == self.tris.len();
        Shape { picks: if same { self.picks.clone() } else { Default::default() }, ..new }
    }
    fn picks(&self) -> &[Pick] {
        self.picks.get_or_init(|| picks(&self.on[..self.own], &self.tris))
    }
    fn solid(&self) -> Option<&Solid> {
        self.solid.get_or_init(|| Solid::new(&self.on[..self.own], (*self.tris).clone())).as_ref()
    }
}

#[derive(Clone)]
pub(crate) struct Body {
    pub id: Id,
    /// Its place in the list of objects, and its mesh.
    ix: usize,
    mesh: Id,
    /// The mesh as it is written, for one that bends.
    bends: Option<Rc<MeshData>>,
    shape: Shape,
    at: Option<math::Mat4>,
    back: math::Mat4,
    pub lo: V,
    pub hi: V,
    clear: bool,
    /// The camera does not see it, or not its back.
    veiled: bool,
    cull: bool,
    flip: bool,
    /// It is drawn at this frame.
    pub on: bool,
}

/// The meshes of a scene at one frame, as they are drawn: hidden or not, bent by their bones and shape keys.
#[derive(Clone)]
pub struct World<'a> {
    pub(crate) s: &'a Scene,
    tracks: &'a [Track],
    pub(crate) frame: f64,
    pub(crate) bodies: Vec<Body>,
    points: HashMap<Id, Vec<V>>,
    pub(crate) at: HashMap<Id, math::Mat4>,
    /// Inverse binds of the skins.
    binds: Rc<HashMap<Id, Vec<math::Mat4>>>,
    rigs: Rc<RefCell<rig::RigCache>>,
    dir: PathBuf,
    /// What hangs on what, the last track of each property, and which bodies a line can meet: made once, or once a frame.
    up: Rc<HashMap<Id, Id>>,
    kids: Rc<HashMap<Id, Vec<Id>>>,
    last: Rc<HashMap<(Id, Prop), usize>>,
    boxes: Rc<Boxes>,
    /// Shots tried without writing them into the scene.
    tried: Option<(Id, Shot)>,
}

/// The boxes of the bodies, sorted into halves.
#[derive(Clone, Default)]
struct Boxes {
    /// Its box, and its bodies (`from..to` of `order`) for a leaf, else its second child; the first one follows it.
    nodes: Vec<Node>,
    order: Vec<usize>,
}

type Node = ([V; 2], Result<[usize; 2], usize>);

impl Boxes {
    fn new(bodies: &[Body]) -> Boxes {
        let order: Vec<usize> = (0..bodies.len()).filter(|i| bodies[*i].on && !bodies[*i].clear && bodies[*i].lo[0] <= bodies[*i].hi[0]).collect();
        let mut b = Boxes { nodes: vec![], order };
        if !b.order.is_empty() {
            b.split(bodies, 0, b.order.len());
        }
        b
    }
    fn split(&mut self, bodies: &[Body], from: usize, to: usize) {
        let part = &mut self.order[from..to];
        let all = part.iter().fold([[f64::MAX; 3], [f64::MIN; 3]], |a, i| {
            [std::array::from_fn(|k| a[0][k].min(bodies[*i].lo[k])), std::array::from_fn(|k| a[1][k].max(bodies[*i].hi[k]))]
        });
        let at = self.nodes.len();
        self.nodes.push((all, Ok([from, to])));
        if to - from <= 4 {
            return;
        }
        let mid = |i: usize, k: usize| bodies[i].lo[k] + bodies[i].hi[k];
        let wide = |k: usize| part.iter().fold([f64::MAX, f64::MIN], |a, i| [a[0].min(mid(*i, k)), a[1].max(mid(*i, k))]);
        let size = [0, 1, 2].map(|k| { let w = wide(k); w[1] - w[0] });
        let k = (0..3).max_by(|a, b| size[*a].total_cmp(&size[*b])).unwrap_or(0);
        let half = part.len() / 2;
        part.select_nth_unstable_by(half, |a, b| mid(*a, k).total_cmp(&mid(*b, k)).then(a.cmp(b)));
        self.split(bodies, from, from + half);
        self.nodes[at].1 = Err(self.nodes.len());
        self.split(bodies, from + half, to);
    }
}

/// Where the line from `a` along `d` goes into a box before `most`; `None`: not at all.
fn enters(a: V, d: V, lo: V, hi: V, most: f64) -> Option<f64> {
    let (mut t0, mut t1) = (0.0f64, most);
    for k in 0..3 {
        if d[k].abs() < 1e-12 {
            if a[k] < lo[k] - 1e-6 || a[k] > hi[k] + 1e-6 {
                return None;
            }
            continue;
        }
        let (u, v) = ((lo[k] - 1e-6 - a[k]) / d[k], (hi[k] + 1e-6 - a[k]) / d[k]);
        (t0, t1) = (t0.max(u.min(v)), t1.min(u.max(v)));
    }
    (t0 <= t1).then_some(t0)
}

/// Points of each mesh that are looked at.
const POINTS: usize = 1500;
/// The points of a mesh, with more on its faces when it has few: a box is not only its corners.
fn over(p: &[[f32; 3]], t: &[[u32; 3]]) -> Vec<[f32; 3]> {
    let mut out = p.to_vec();
    let each = 400usize.saturating_sub(p.len()).div_ceil(t.len().max(1));
    for (i, t) in t.iter().enumerate() {
        let [a, b, c] = t.map(|i| p[i as usize]);
        for k in 0..each {
            // evenly spread (golden ratios), other places in each face
            let n = (i * each + k) as f32;
            let (mut u, mut v) = ((n * 0.754_877_7).fract(), (n * 0.569_840_3).fract());
            if u + v > 1.0 {
                (u, v) = (1.0 - u, 1.0 - v);
            }
            out.push(std::array::from_fn(|j| a[j] + u * (b[j] - a[j]) + v * (c[j] - a[j])));
        }
    }
    out
}

/// Places on the faces of a mesh, and how many are laid out to take them from.
const PICKS: usize = 512;
const LAID: usize = 8 * PICKS;
/// A place on a face of a mesh.
struct Pick {
    /// The face, its corners in the order of where they are, and how much of each.
    of: [u32; 3],
    at: [f64; 3],
    /// How much of the surface it stands for, per area of its face.
    part: f64,
}

/// A place in a box as one number, near ones mostly near each other (Z-order).
fn cell(p: V, lo: V, size: f64) -> u64 {
    (0..3).fold(0, |c, k| {
        let mut x = ((p[k] - lo[k]) / size * 1_048_575.0).clamp(0.0, 1_048_575.0) as u64;
        x = (x | x << 32) & 0x1f_0000_0000_ffff;
        x = (x | x << 16) & 0x1f_0000_ff00_00ff;
        x = (x | x << 8) & 0x100f_00f0_0f00_f00f;
        x = (x | x << 4) & 0x10c3_0c30_c30c_30c3;
        x = (x | x << 2) & 0x1249_2492_4924_9249;
        c | x << k
    })
}

/// [`PICKS`] places on the faces, each for the same area, in an order that goes through space: every n-th is spread evenly, too.
/// Always the same ones, however the corners and faces are numbered.
fn picks(p: &[[f32; 3]], t: &[[u32; 3]]) -> Vec<Pick> {
    let at = |i: u32| p[i as usize].map(f64::from);
    let order = |a: &u32, b: &u32| (0..3).map(|k| p[*a as usize][k].total_cmp(&p[*b as usize][k])).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal);
    let (lo, hi) = t.iter().flatten().fold(([f64::MAX; 3], [f64::MIN; 3]), |(lo, hi), i| {
        let q = at(*i);
        (std::array::from_fn(|k| lo[k].min(q[k])), std::array::from_fn(|k| hi[k].max(q[k])))
    });
    let size = (0..3).map(|k| hi[k] - lo[k]).fold(1e-12, f64::max);
    let mut faces: Vec<(u64, [u32; 3], f64)> = t
        .iter()
        .filter_map(|t| {
            let mut t = *t;
            t.sort_unstable_by(order);
            let area = area(t.map(at));
            let mid = mul(t.map(at).into_iter().fold([0.0; 3], add), 1.0 / 3.0);
            (area > 0.0 && area.is_finite()).then(|| (cell(mid, lo, size), t, area))
        })
        .collect();
    faces.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| (0..3).map(|k| order(&a.1[k], &b.1[k])).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal)));
    let each = faces.iter().map(|f| f.2).sum::<f64>() / LAID as f64;
    let (mut i, mut done) = (0, 0.0);
    let mut out = Vec::with_capacity(LAID);
    for k in 0..if faces.is_empty() { 0 } else { LAID } {
        while i + 1 < faces.len() && done + faces[i].2 < (k as f64 + 0.5) * each {
            done += faces[i].2;
            i += 1;
        }
        // evenly spread (golden ratios)
        let n = k as f64 + 0.5;
        let (mut u, mut v) = ((n * 0.754_877_666_246_692_7).fract(), (n * 0.569_840_290_998_053_2).fract());
        if u + v > 1.0 {
            (u, v) = (1.0 - u, 1.0 - v);
        }
        let new = Pick { of: faces[i].1, at: [1.0 - u - v, u, v], part: (LAID / PICKS) as f64 * each / faces[i].2 };
        out.push((cell(new.on(new.of.map(at)), lo, size), new));
    }
    out.sort_by_key(|p| p.0);
    out.into_iter().skip(LAID / PICKS / 2).step_by(LAID / PICKS).map(|p| p.1).collect()
}

fn area([a, b, c]: [V; 3]) -> f64 {
    0.5 * len(cross(sub(b, a), sub(c, a)))
}

impl Pick {
    fn on(&self, c: [V; 3]) -> V {
        std::array::from_fn(|k| (0..3).map(|i| self.at[i] * c[i][k]).sum())
    }
}

/// A place on the surface of a thing.
pub(crate) struct Spot {
    pub p: V,
    /// The area it stands for, m².
    pub area: f64,
    /// Its mesh, as a place in the list of bodies.
    of: usize,
    /// How far along the longest side of a thin one, m.
    along: Option<f64>,
}

/// About `n` of these spots with the area each stands for, spread as evenly as they are; a thin one among others has at least
/// three along its length.
pub(crate) fn evenly(spots: &[Spot], n: usize) -> Vec<(V, f64)> {
    if spots.len() <= n {
        return spots.iter().map(|s| (s.p, s.area)).collect();
    }
    let all: f64 = spots.iter().map(|s| s.area).sum();
    let (mut out, mut rest) = (vec![], vec![]);
    let mut thin = 0;
    for own in spots.chunk_by(|a, b| a.of == b.of) {
        let area: f64 = own.iter().map(|s| s.area).sum();
        if own[0].along.is_none() || own.len() < 3 || n as f64 * area >= 3.0 * all || thin == 16 {
            rest.extend(own);
            continue;
        }
        thin += 1;
        let mut own: Vec<&Spot> = own.iter().collect();
        own.sort_by(|a, b| a.along.unwrap_or(0.0).total_cmp(&b.along.unwrap_or(0.0)));
        nth(&own, 3, area, &mut out);
    }
    nth(&rest, n, rest.iter().map(|s| s.area).sum(), &mut out);
    out
}

/// `n` of them, each for the same part of `area`.
fn nth(of: &[&Spot], n: usize, area: f64, out: &mut Vec<(V, f64)>) {
    let each = area / n as f64;
    let (mut done, mut k) = (0.0, 0);
    for s in of {
        done += s.area;
        while k < n && done > (k as f64 + 0.5) * each {
            out.push((s.p, each));
            k += 1;
        }
    }
}

/// Rays per candidate.
const RAYS: usize = 48;

impl<'a> World<'a> {
    /// `s` and `tracks`: a scene as it is drawn ([`Stage`]) with its animation.
    pub fn new(s: &'a Scene, tracks: &'a [Track], frame: f64, assets: &mut Assets) -> Result<World<'a>, Error> {
        let mut made: HashMap<Id, (Shape, Rc<MeshData>)> = HashMap::new();
        let mut binds = HashMap::new();
        for k in &s.skins {
            // a skin that cannot be read is reported by the export
            binds.extend(load::skin_ibm(s, k, assets).ok().map(|b| (k.id, b)));
        }
        let (mut up, mut kids, mut last) = (HashMap::new(), HashMap::<Id, Vec<Id>>::new(), HashMap::new());
        for (o, p) in s.objects.iter().filter_map(|o| Some((o.id, o.parent?))) {
            up.insert(o, p);
            kids.entry(p).or_default().push(o);
        }
        for (i, t) in tracks.iter().enumerate().filter(|t| !t.1.times.is_empty()) {
            last.insert((t.target, t.prop), i);
        }
        let meshes: HashMap<Id, &kiln_ir::Mesh> = s.meshes.iter().map(|m| (m.id, m)).collect();
        let mut bodies = vec![];
        for (ix, o) in s.objects.iter().enumerate() {
            let ObjKind::Mesh(mi) = &o.kind else { continue };
            let Some(mesh) = meshes.get(&mi.mesh) else { continue };
            let keyed = |p: Prop| last.contains_key(&(o.id, p));
            if o.backdrop() || !o.visible && !keyed(Prop::Vis) {
                continue;
            }
            if let Entry::Vacant(e) = made.entry(mi.mesh) {
                let d = match &mesh.src {
                    MeshSrc::Ref(r) => load::mesh_data(assets, r)?,
                    MeshSrc::Prim(p) => crate::prim::build(p),
                    MeshSrc::Inline(d) => (**d).clone(),
                };
                e.insert((Shape::new(&d), Rc::new(d)));
            }
            let Some((shape, data)) = made.get(&mi.mesh).filter(|m| !m.0.tris.is_empty()) else { continue };
            let bends = o.armature.is_some() || mi.skin.is_some() || mi.morph.iter().any(|w| *w != 0.0) || keyed(Prop::Morph);
            let mat = o.mats.first().copied().or(mesh.mats.first().copied()).and_then(|m| s.material(m));
            bodies.push(Body {
                id: o.id,
                ix,
                mesh: mi.mesh,
                bends: bends.then(|| data.clone()),
                shape: shape.clone(),
                at: None,
                back: math::IDENTITY,
                lo: [f64::MAX; 3],
                hi: [f64::MIN; 3],
                clear: mat.is_some_and(|m| m.transmission > 0.5 || m.base[3] < 0.5),
                veiled: !o.camera,
                cull: mat.is_some_and(|m| m.cull),
                flip: false,
                on: false,
            });
        }
        let mut w = World {
            s, tracks, frame, bodies, points: HashMap::new(), at: HashMap::new(), binds: Rc::new(binds), rigs: Default::default(),
            dir: assets.base.clone(), up: Rc::new(up), kids: Rc::new(kids), last: Rc::new(last), boxes: Default::default(), tried: None,
        };
        w.pose(frame);
        Ok(w)
    }

    /// The value of a keyed property at this frame.
    fn key(&self, id: Id, p: Prop) -> Option<Vec<f32>> {
        let t = &self.tracks[*self.last.get(&(id, p))?];
        Some(crate::extras::sample_at(t, self.frame as f32, self.s.timeline.fps))
    }

    /// Everything as it is at `frame`.
    pub fn pose(&mut self, frame: f64) {
        self.frame = frame;
        let fps = self.s.timeline.fps;
        let sample = |t: &Track, f: f32| crate::extras::sample_at(t, f, fps);
        let all = |s: &Scene| -> HashMap<Id, math::Mat4> {
            let h = Hier::new(s, self.tracks, &sample);
            s.objects.iter().map(|o| (o.id, h.world(o.id, frame, &|_| None))).collect()
        };
        let mut at = all(self.s);
        let posed = rig::has_rig(self.s).then(|| {
            let any: HashSet<Id> = self.tracks.iter().map(|t| t.target).collect();
            let keyed = |id| any.contains(&id);
            let now = rig::Moving { worlds: at.clone(), morph: &|id| self.key(id, Prop::Morph), keyed: &keyed };
            rig::lowered(self.s, &self.dir, &now, frame as f32, &mut self.rigs.borrow_mut()).0
        });
        if let Some(p) = &posed {
            at = all(p);
        }
        self.at = at;
        let mut bodies = std::mem::take(&mut self.bodies);
        let mut moved = self.boxes.nodes.is_empty();
        for b in &mut bodies {
            let o = &self.s.objects[b.ix];
            let on = o.shown(self.key(b.id, Prop::Vis).map(|v| v[0]));
            let Some(mut m) = self.at.get(&b.id).copied().filter(|_| on) else {
                moved |= b.on;
                self.points.remove(&b.id);
                (b.on, b.at, b.lo, b.hi) = (false, None, [f64::MAX; 3], [f64::MIN; 3]);
                continue;
            };
            if let Some(d) = &b.bends {
                let low = posed.as_ref().and_then(|p| match &p.objects[b.ix].kind {
                    ObjKind::Mesh(mi) if mi.mesh != b.mesh => p.mesh(mi.mesh),
                    _ => None,
                });
                if let Some(MeshSrc::Inline(d)) = low.map(|m| &m.src) {
                    b.shape = b.shape.bent(d);
                } else {
                    let ObjKind::Mesh(mi) = &o.kind else { continue };
                    let mut d = rig::morphed(d, &self.key(b.id, Prop::Morph).unwrap_or_else(|| mi.morph.clone()));
                    if self.skin(&mut d, mi.skin) {
                        m = math::IDENTITY;
                    }
                    b.shape = b.shape.bent(&d);
                }
            } else if b.on && b.at == Some(m) {
                continue;
            }
            let p = &*b.shape.on;
            let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
            let step = p.len().div_ceil(POINTS).max(1);
            let mut keep = Vec::with_capacity(p.len() / step + 1);
            for (i, q) in p.iter().enumerate() {
                let q = math::mat4_point(&m, q.map(f64::from));
                for k in 0..3 {
                    lo[k] = lo[k].min(q[k]);
                    hi[k] = hi[k].max(q[k]);
                }
                if i % step == 0 {
                    keep.push(q);
                }
            }
            // flattened to nothing: it hides nothing
            match math::mat4_affine_inverse(&m) {
                Some(back) => (b.back, b.lo, b.hi) = (back, lo, hi),
                None => (b.lo, b.hi) = ([f64::MAX; 3], [f64::MIN; 3]),
            }
            let col = |k: usize| [m[0][k], m[1][k], m[2][k]];
            (b.on, b.at, b.flip) = (true, Some(m), dot(cross(col(0), col(1)), col(2)) < 0.0);
            self.points.insert(b.id, keep);
            moved = true;
        }
        if moved {
            self.boxes = Rc::new(Boxes::new(&bodies));
        }
        self.bodies = bodies;
    }

    /// A mesh bent by the joints of its skin, in the world; false without one.
    fn skin(&self, d: &mut MeshData, skin: Option<Id>) -> bool {
        let Some(k) = skin.and_then(|k| self.s.skins.iter().find(|x| x.id == k)) else { return false };
        let Some(binds) = self.binds.get(&k.id) else { return false };
        let m: Vec<math::Mat4> = k.joints.iter().zip(binds).map(|(j, b)| math::mat4_mul(self.at.get(j).unwrap_or(&math::IDENTITY), b)).collect();
        if d.prims.iter().all(|p| p.joints.is_empty()) {
            return false;
        }
        for p in &mut d.prims {
            for (i, v) in p.positions.iter_mut().enumerate() {
                let (Some(j), Some(w)) = (p.joints.get(i), p.weights.get(i)) else { continue };
                let from = v.map(f64::from);
                let mut to = [0.0; 3];
                for (j, w) in j.iter().zip(w).filter(|x| *x.1 != 0.0) {
                    let q = m.get(*j as usize).map_or(from, |m| math::mat4_point(m, from));
                    to = add(to, mul(q, f64::from(*w)));
                }
                *v = to.map(|x| x as f32);
            }
        }
        true
    }

    /// This world with another shot for the camera `cam`.
    pub(crate) fn with(&self, cam: Id, shot: Shot) -> World<'a> {
        World { tried: Some((cam, shot)), ..self.clone() }
    }

    pub(crate) fn under(&self, id: Id, top: Id) -> bool {
        let (mut at, mut n) = (Some(id), 0);
        while let Some(i) = at.filter(|_| n < 64) {
            if i == top {
                return true;
            }
            (at, n) = (self.up.get(&i).copied(), n + 1);
        }
        false
    }

    /// A place in the world as `pos=` and `rot=` of the camera `id`.
    pub(crate) fn words(&self, id: Id, pos: V, quat: math::Quat) -> String {
        let (p, q) = inside(self.above(id).and_then(|p| self.at.get(&p)), pos, quat);
        let list = |v: V| v.map(crate::views::n).join(",");
        format!("pos={} rot={}", list(p), list(math::quat_to_euler(q).map(f64::to_degrees)))
    }

    pub(crate) fn above(&self, id: Id) -> Option<Id> {
        self.up.get(&id).copied()
    }

    /// `of` and everything that hangs on it, parents first.
    pub(crate) fn family(&self, of: &[Id]) -> Vec<Id> {
        let (mut out, mut had) = (vec![], HashSet::new());
        let mut next: Vec<Id> = of.iter().rev().copied().collect();
        while let Some(i) = next.pop() {
            if had.insert(i) {
                out.push(i);
                next.extend(self.kids.get(&i).into_iter().flatten().rev());
            }
        }
        out
    }

    /// Whether it belongs to `of`, for many questions.
    pub(crate) fn of(&self, of: &[Id]) -> impl Fn(Id) -> bool + use<> {
        let all: HashSet<Id> = self.family(of).into_iter().collect();
        move |i| all.contains(&i)
    }

    /// What the line from `a` to `b` meets first, as a part of the way, leaving out the bodies `skip` names.
    pub(crate) fn hit(&self, a: V, b: V, skip: &dyn Fn(Id) -> bool) -> Option<(f64, Id)> {
        self.meets(a, b, skip, false)
    }

    /// What a camera at `a` sees on the line to `b`: [`World::hit`] without what is not in its picture.
    pub(crate) fn sees(&self, a: V, b: V, skip: &dyn Fn(Id) -> bool) -> Option<(f64, Id)> {
        self.meets(a, b, skip, true)
    }

    fn meets(&self, a: V, b: V, skip: &dyn Fn(Id) -> bool, seen: bool) -> Option<(f64, Id)> {
        let d = sub(b, a);
        let mut best: Option<(f64, usize)> = None;
        let mut next = if self.boxes.nodes.is_empty() { vec![] } else { vec![0] };
        while let Some(n) = next.pop() {
            let ([lo, hi], kind) = &self.boxes.nodes[n];
            let most = best.map_or(1.0, |b| b.0);
            if enters(a, d, *lo, *hi, most).is_none() {
                continue;
            }
            let [from, to] = match kind {
                Ok(r) => *r,
                Err(second) => {
                    // the nearer half first
                    let at = |n: usize| { let b = &self.boxes.nodes[n].0; enters(a, d, b[0], b[1], most).unwrap_or(f64::MAX) };
                    next.extend(if at(n + 1) <= at(*second) { [*second, n + 1] } else { [n + 1, *second] });
                    continue;
                }
            };
            for &i in &self.boxes.order[from..to] {
                let o = &self.bodies[i];
                if enters(a, d, o.lo, o.hi, best.map_or(1.0, |b| b.0)).is_none() || (seen && o.veiled) || skip(o.id) {
                    continue;
                }
                let Some(solid) = o.shape.solid() else { continue };
                let (a, b) = (math::mat4_point(&o.back, a), math::mat4_point(&o.back, b));
                if let Some(t) = if seen && o.cull { solid.front(a, b, o.flip) } else { solid.hit(a, b) } {
                    if best.is_none_or(|b| (t, i) < b) {
                        best = Some((t, i));
                    }
                }
            }
        }
        best.map(|(t, i)| (t, self.bodies[i].id))
    }

    pub(crate) fn points_of(&self, id: Id) -> &[V] {
        self.points.get(&id).map_or(&[], Vec::as_slice)
    }

    /// Places all over the surface of these meshes, evenly by area, of each one what is above its height.
    pub(crate) fn surface(&self, of: &[(Vec<Id>, f64)]) -> Vec<Spot> {
        let mut from: HashMap<Id, f64> = HashMap::new();
        for (i, cut) in of.iter().flat_map(|(ids, cut)| ids.iter().map(move |i| (*i, *cut))) {
            from.entry(i).and_modify(|c| *c = c.min(cut)).or_insert(cut);
        }
        let own = || self.bodies.iter().enumerate().filter(|b| b.1.on && b.1.lo[0] <= b.1.hi[0]).filter_map(|(n, b)| Some((n, b, *from.get(&b.id)?)));
        // of very many things fewer places each
        let step = own().count().div_ceil(32).next_power_of_two().min(PICKS / 8);
        let mut out = vec![];
        for (of, b, cut) in own() {
            let Some(m) = &b.at else { continue };
            let start = out.len();
            for q in b.shape.picks().iter().skip(step / 2).step_by(step) {
                let c = q.of.map(|i| math::mat4_point(m, b.shape.on[i as usize].map(f64::from)));
                out.push(Spot { p: q.on(c), area: q.part * step as f64 * area(c), of, along: None });
            }
            // its size along its own axes
            let axes = [0, 1, 2].map(|k| unit([m[0][k], m[1][k], m[2][k]], [0.0; 3]));
            let size = axes.map(|x| {
                let r = out[start..].iter().fold([f64::MAX, f64::MIN], |r, s: &Spot| [r[0].min(dot(s.p, x)), r[1].max(dot(s.p, x))]);
                r[1] - r[0]
            });
            let long = (0..3).max_by(|a, b| size[*a].total_cmp(&size[*b])).unwrap_or(0);
            if (0..3).all(|k| k == long || 4.0 * size[k] < size[long]) {
                out[start..].iter_mut().for_each(|s| s.along = Some(dot(s.p, axes[long])));
            }
            if cut > f64::MIN {
                let mut n = 0;
                out.retain(|s| { n += 1; n <= start || s.p[2] >= cut });
            }
        }
        out
    }

    /// Whether it is as tall as a figure that stands.
    pub(crate) fn stands(&self, id: Id) -> bool {
        tall(bounds(&self.cloud(id)))
    }

    /// Everything but the ground and what the rest stands in.
    pub(crate) fn content(&self) -> Vec<Id> {
        let on: Vec<(&Body, V)> = self.bodies.iter().filter(|b| b.on && b.lo[0] <= b.hi[0]).map(|b| (b, mul(add(b.lo, b.hi), 0.5))).collect();
        // a box with more than half of the others in it holds the one in the middle, on each axis
        let mid: V = std::array::from_fn(|k| {
            let mut v: Vec<f64> = on.iter().map(|m| m.1[k]).collect();
            let half = v.len() / 2;
            if v.is_empty() { 0.0 } else { *v.select_nth_unstable_by(half, f64::total_cmp).1 }
        });
        let place = |b: &Body| {
            let s = sub(b.hi, b.lo);
            let has = |m: &V| (0..3).all(|k| (b.lo[k]..=b.hi[k]).contains(&m[k]));
            let around = || on.iter().filter(|(o, m)| o.id != b.id && has(m)).count();
            s[2] < 0.02 * s[0].max(s[1]) || (has(&mid) && 2 * around() > on.len())
        };
        let some: Vec<Id> = on.iter().filter(|b| !place(b.0)).map(|b| b.0.id).collect();
        if some.is_empty() { on.iter().map(|b| b.0.id).collect() } else { some }
    }

    /// The points of `ids`, or of very many about `most` and the outermost ones: enough to frame them.
    fn framed(&self, ids: &[Id], most: usize) -> Vec<V> {
        let all = || ids.iter().flat_map(|i| self.points_of(*i));
        let count: usize = ids.iter().map(|i| self.points_of(*i).len()).sum();
        let mut keep: Vec<V> = all().step_by(count.div_ceil(most).max(1)).copied().collect();
        if count <= most {
            return keep;
        }
        let boxes: Vec<(Id, V, V)> = {
            let ids: HashSet<Id> = ids.iter().copied().collect();
            let mine = self.bodies.iter().filter(|b| b.on && ids.contains(&b.id));
            mine.map(|b| (b.id, mul(add(b.lo, b.hi), 0.5), mul(sub(b.hi, b.lo), 0.5))).collect()
        };
        for i in 0..26 {
            let k = if i < 13 { i } else { i + 1 };
            let d = [f64::from(k / 9) - 1.0, f64::from(k / 3 % 3) - 1.0, f64::from(k % 3) - 1.0];
            // the few whose boxes reach farthest that way
            let mut far: Vec<(f64, Id)> = boxes.iter().map(|(i, m, h)| (dot(*m, d) + dot(*h, d.map(f64::abs)), *i)).collect();
            let n = far.len().min(8);
            far.select_nth_unstable_by(n - 1, |a, b| b.0.total_cmp(&a.0));
            let points = far[..n].iter().flat_map(|b| self.points_of(b.1));
            keep.extend(points.copied().max_by(|a, b| dot(*a, d).total_cmp(&dot(*b, d))));
        }
        keep
    }

    /// All points of `id` and what hangs on it.
    pub(crate) fn cloud(&self, id: Id) -> Vec<V> {
        self.family(&[id]).into_iter().flat_map(|i| self.points_of(i)).copied().collect()
    }
}

/// Half the view's width and height, one metre away (perspective).
pub(crate) fn halves(c: &Camera, res: [u32; 2]) -> [f64; 2] {
    let (w, h) = (f64::from(res[0].max(1)), f64::from(res[1].max(1)));
    let wide = match c.fit {
        SensorFit::Auto => w >= h,
        SensorFit::Horizontal => true,
        SensorFit::Vertical => false,
    };
    let half = |s: f32| 0.5 * f64::from(s) / f64::from(c.lens.max(0.1));
    match (wide, c.fit) {
        (true, _) => [half(c.sensor), half(c.sensor) * h / w],
        (_, SensorFit::Vertical) => [half(c.sensor_height) * w / h, half(c.sensor_height)],
        _ => [half(c.sensor) * w / h, half(c.sensor)],
    }
}

/// The part of the subjects that is shown, and how it should lie in the picture.
pub(crate) struct Want {
    pub points: Vec<V>,
    /// The meshes they are of, and from which height on, for each subject.
    pub parts: Vec<(Vec<Id>, f64)>,
    /// Part of the width or height it takes, whichever is met first.
    fill: [f64; 2],
    /// Top of it below the top of the picture (part of the height); `None`: it is centred.
    head: Option<f64>,
    front: V,
    middle: V,
    /// Degrees beside the line between the two, over a shoulder.
    aside: f64,
    /// What does not hide it: the subjects and what hangs on them.
    own: Rc<HashSet<Id>>,
}

fn tall((lo, hi): (V, V)) -> bool {
    hi[2] - lo[2] > 1.4 * (hi[0] - lo[0]).max(hi[1] - lo[1])
}

pub(crate) fn bounds(p: &[V]) -> (V, V) {
    p.iter().fold(([f64::MAX; 3], [f64::MIN; 3]), |(lo, hi), p| {
        (std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k])))
    })
}

/// Some meshes and their points.
type Cloud = (Vec<Id>, Vec<V>);

pub(crate) fn want(w: &World<'_>, shot: &Shot) -> Option<Want> {
    let whole = shot.recipe.and_then(Recipe::whole);
    let (own, clouds): (Vec<Id>, Vec<Cloud>) = if shot.of.is_empty() {
        let all = w.content();
        let points = w.framed(&all, 4000);
        (all.clone(), vec![(all, points)])
    } else {
        (shot.of.clone(), shot.of.iter().map(|i| { let f = w.family(&[*i]); let c = w.framed(&f, 20_000); (f, c) }).filter(|c| !c.1.is_empty()).collect())
    };
    let (names, clouds): (Vec<Vec<Id>>, Vec<Vec<V>>) = clouds.into_iter().unzip();
    if clouds.iter().all(Vec::is_empty) {
        return None;
    }
    let mut points = vec![];
    let mut parts = vec![];
    let mut stands = true;
    for (c, ids) in clouds.iter().zip(names) {
        let (lo, hi) = bounds(c);
        let tall = whole.is_none() && tall((lo, hi));
        stands &= tall;
        let cut = if tall { hi[2] - shot.size.figure()[0] * (hi[2] - lo[2]) } else { f64::MIN };
        parts.push((ids, cut));
        let kept = points.len();
        points.extend(c.iter().filter(|p| p[2] >= cut).copied());
        // the cut goes through a body whose own points may lie far apart
        if tall && points.len() > kept {
            let (a, b) = bounds(&points[kept..]);
            let m = mul(add(a, b), 0.5);
            points.push([m[0], m[1], cut]);
        }
    }
    let faces: Vec<V> = shot
        .of
        .iter()
        .filter_map(|i| w.at.get(i))
        .map(|m| unit([-m[0][1], -m[1][1], 0.0], [0.0, -1.0, 0.0]))
        .collect();
    let mut front = unit(faces.iter().fold([0.0; 3], |a, b| add(a, *b)), faces.first().copied().unwrap_or([0.0, -1.0, 0.0]));
    let (lo, hi) = bounds(&points);
    if let [a, b, ..] = clouds.as_slice() {
        // two of them: seen from the side their line shows most of
        let mid = |c: &[V]| { let (l, h) = bounds(c); mul(add(l, h), 0.5) };
        let line = sub(mid(b), mid(a));
        if line[0].hypot(line[1]) > 0.05 * len(sub(hi, lo)) {
            let flat = unit([-line[1], line[0], 0.0], front);
            front = if dot(flat, front) < 0.0 { mul(flat, -1.0) } else { flat };
        } else if let Some(f) = faces.first() {
            // one on top of the other, a house and its roof: as the first one looks
            front = *f;
        }
    }
    let one = clouds.len() == 1;
    let [_, tall] = shot.size.figure();
    let fill = if stands && one {
        // so near that the shoulders may leave the picture
        [if shot.size == Size::ExtremeCloseup { 2.0 } else { 0.9 }, tall]
    } else if stands {
        [0.86, tall]
    } else if shot.of.is_empty() {
        [0.92; 2]
    } else {
        [whole.unwrap_or(shot.size.thing()); 2]
    };
    let head = (stands && tall < 0.95 && shot.size as usize >= Size::Full as usize).then_some((1.0 - tall) * 0.6);
    Some(Want { points, parts, fill, head, front, middle: mul(add(lo, hi), 0.5), aside: 14.0, own: Rc::new(w.family(&own).into_iter().collect()) })
}

/// The view axes of a camera that looks along `f`: right, up.
fn axes(f: V, front: V) -> (V, V) {
    // straight down: the subject's front is at the bottom of the picture
    let r = if f[2].abs() > 0.999 { cross(f, mul(front, -1.0)) } else { cross(f, [0.0, 0.0, 1.0]) };
    let r = unit(r, [1.0, 0.0, 0.0]);
    (r, unit(cross(r, f), [0.0, 0.0, 1.0]))
}

/// Over a shoulder `side=` picks the shoulder, unless it is a number of its own: then it is the degrees beside the line.
fn auto_aside(side: f32) -> bool {
    side.abs() == Shot::default().side || side % 45.0 == 0.0
}

fn solve_one(w: &World<'_>, cam: Id, c: &Camera, shot: &Shot, want: &Want, res: [u32; 2], turn: [f64; 2]) -> Solved {
    let over = shot.over.map(|o| (o, w.cloud(o))).filter(|o| !o.1.is_empty());
    let base = over.as_ref().map_or(want.front, |(_, p)| {
        let (lo, hi) = bounds(p);
        let d = sub(mul(add(lo, hi), 0.5), want.middle);
        unit([d[0], d[1], 0.0], want.front)
    });
    // over a shoulder: a little beside the line between the two
    let side = if over.is_some() { want.aside.copysign(f64::from(shot.side)) } else { f64::from(shot.side) };
    let (az, el) = ((side + turn[0]).to_radians(), (f64::from(shot.angle) + turn[1]).clamp(-80.0, 89.95).to_radians());
    let flat = [base[0] * az.cos() - base[1] * az.sin(), base[0] * az.sin() + base[1] * az.cos(), 0.0];
    let back = [flat[0] * el.cos(), flat[1] * el.cos(), el.sin()];
    let f = mul(back, -1.0);
    let (r0, u0) = axes(f, want.front);
    let lean = f64::from(shot.dutch).to_radians();
    let r = add(mul(r0, lean.cos()), mul(u0, lean.sin()));
    let u = add(mul(u0, lean.cos()), mul(r0, -lean.sin()));

    let flat_view = c.proj == Proj::Ortho;
    let half = halves(c, res);
    let q: Vec<V> = want.points.iter().map(|p| { let d = sub(*p, want.middle); [dot(d, r), dot(d, u), dot(d, f)] }).collect();
    let deep = q.iter().map(|p| -p[2]).fold(0.0, f64::max);
    let size = q.iter().flat_map(|p| [p[0].abs(), p[1].abs()]).fold(1e-3, f64::max);
    // room to look into: the further it looks along the picture, the further it stands on the other side
    let third = match shot.place {
        Place::Left => -1.0 / 3.0,
        Place::Right => 1.0 / 3.0,
        Place::Center => 0.0,
        Place::Auto if over.is_some() => -dot(base, r).signum() * 0.12,
        Place::Auto if shot.of.len() > 1 => 0.0,
        Place::Auto => -dot(want.front, r).clamp(-0.7, 0.7) / 0.7 / 3.0,
    };
    // the camera slides in its own plane and along its view until the points lie as they should
    let (mut x, mut y, mut dist) = (0.0, 0.0, deep + 2.0 * size / half[1].min(half[0]));
    let mut scale = 2.0 * size; // half the width of an orthographic view
    let measure = |x: f64, y: f64, dist: f64, scale: f64| {
        q.iter().fold([f64::MAX, f64::MIN, f64::MAX, f64::MIN], |e, p| {
            let z = if flat_view { scale } else { (p[2] + dist).max(1e-4) };
            let (hx, hy) = if flat_view { (1.0, half[1] / half[0]) } else { (half[0], half[1]) };
            let (px, py) = ((p[0] - x) / (z * hx), (p[1] - y) / (z * hy));
            [e[0].min(px), e[1].max(px), e[2].min(py), e[3].max(py)]
        })
    };
    let mut e = [0.0; 4];
    for _ in 0..40 {
        e = measure(x, y, dist, scale);
        let grow = ((e[1] - e[0]) / 2.0 / want.fill[0]).max((e[3] - e[2]) / 2.0 / want.fill[1]);
        let wide = 0.5 * (e[1] - e[0]);
        let room = (0.96 - wide).max(0.0);
        let tx = third.clamp(-room, room);
        let ty = want.head.map_or(0.5 * (e[2] + e[3]), |h| e[3] - (1.0 - 2.0 * h));
        let z = if flat_view { scale } else { dist };
        x += (0.5 * (e[0] + e[1]) - tx) * z * if flat_view { 1.0 } else { half[0] };
        y += (ty) * z * if flat_view { half[1] / half[0] } else { half[1] };
        if flat_view {
            scale *= grow.clamp(0.25, 4.0);
        } else {
            let near = deep + f64::from(c.clip[0]).min(0.3 * size).max(0.02 * size);
            dist = (deep + (dist - deep) * grow.clamp(0.25, 4.0)).max(near);
        }
    }
    if let (Some((_, p)), false) = (&over, flat_view) {
        // behind the one in front, however large the other one gets
        let far = p.iter().map(|p| dot(sub(*p, want.middle), back)).fold(0.0, f64::max);
        let need = far + 0.35 * size.max(0.2);
        if dist < need {
            (x, y) = (x * need / dist, y * need / dist);
            dist = need;
            for _ in 0..3 {
                e = measure(x, y, dist, scale);
                x += (0.5 * (e[0] + e[1]) - third) * dist * half[0];
                y += (0.5 * (e[2] + e[3]) - 0.15) * dist * half[1];
            }
            e = measure(x, y, dist, scale);
        }
    }
    if flat_view {
        dist = deep + 4.0 * size + f64::from(c.clip[0]);
    }
    let pos = add(want.middle, add(add(mul(r, x), mul(u, y)), mul(back, dist)));

    // who hides it
    let step = (q.len() / RAYS).max(1);
    let (mut seen, mut all, mut by) = (0usize, 0usize, HashMap::<Id, usize>::new());
    let own = |i: Id| want.own.contains(&i);
    for (p, l) in want.points.iter().zip(&q).step_by(step) {
        all += 1;
        let from = if flat_view { sub(*p, mul(f, l[2] + dist)) } else { pos };
        match w.sees(from, add(from, mul(sub(*p, from), 0.998)), &own) {
            Some((_, id)) => *by.entry(id).or_default() += 1,
            None => seen += 1,
        }
    }
    let visible = seen as f64 / all.max(1) as f64;
    let blocker = by.into_iter().max_by_key(|(id, n)| (*n, std::cmp::Reverse(*id))).map(|b| b.0);
    // room around the camera
    let near = (0.04 * dist).clamp(1.5 * f64::from(c.clip[0]), 0.3f64.max(1.5 * f64::from(c.clip[0])));
    let mut tight = 0;
    for k in 0..26 {
        let k = if k < 13 { k } else { k + 1 };
        let d = unit([f64::from(k / 9) - 1.0, f64::from(k / 3 % 3) - 1.0, f64::from(k % 3) - 1.0], [0.0, 0.0, 1.0]);
        tight += usize::from(w.hit(pos, add(pos, mul(d, near)), &|_| false).is_some());
    }
    let hidden = if over.is_some() { (1.0 - visible - 0.25).max(0.0) } else { 1.0 - visible };
    let cost = turn[0].abs() / 90.0 + turn[1].abs() / 45.0 + 4.0 * hidden + if tight > 0 { 3.0 } else { 0.0 };
    let m = [[r[0], u[0], back[0]], [r[1], u[1], back[1]], [r[2], u[2], back[2]]];
    let front = q.iter().map(|p| p[2]).fold(f64::MAX, f64::min) + dist;
    let deepest = q.iter().map(|p| p[2]).fold(f64::MIN, f64::max) + dist;
    Solved {
        cam,
        pos,
        quat: math::mat3_to_quat(&m),
        focus: (front + 0.25 * (dist - front)).max(1e-3),
        ortho: flat_view.then_some(2.0 * scale),
        fill: [0.5 * (e[1] - e[0]), 0.5 * (e[3] - e[2])],
        edges: e,
        visible,
        blocker,
        moved: turn,
        asks: {
            let side = (side + turn[0] + 540.0).rem_euclid(360.0) - 180.0;
            // over a shoulder a round number is the name of a side
            [if over.is_some() && auto_aside(side as f32) { side + 0.5f64.copysign(side) } else { side }, el.to_degrees()]
        },
        cost,
        lens: None,
        near: (!flat_view && front < 2.0 * f64::from(c.clip[0])).then_some((0.2 * front).max(1e-4)),
        // clip= as it was given stays
        far: (c.clip == Camera::default().clip && deepest > 0.5 * f64::from(c.clip[1])).then_some(2.0 * deepest),
        goes: true,
        frame: w.frame as i32,
    }
}

/// Through the eyes of the first subject, at the second or straight ahead.
fn through(w: &World<'_>, cam: Id, shot: &Shot) -> Option<Solved> {
    let (a, b) = (*shot.of.first()?, shot.of.get(1).copied());
    let cloud = w.cloud(a);
    if cloud.is_empty() {
        return None;
    }
    let (lo, hi) = bounds(&cloud);
    let at = w.at.get(&a)?;
    let ahead = unit([-at[0][1], -at[1][1], 0.0], [0.0, -1.0, 0.0]);
    let eyes: Vec<V> = crate::focus::eyes(w, a).into_iter().map(|e| e.1).collect();
    let mut p = if eyes.is_empty() {
        [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]), hi[2] - 0.08 * (hi[2] - lo[2])]
    } else {
        mul(eyes.iter().fold([0.0; 3], |s, e| add(s, *e)), 1.0 / eyes.len() as f64)
    };
    let to = b.map(|b| {
        let e = crate::focus::eyes(w, b);
        let (lo, hi) = bounds(&w.cloud(b));
        e.first().map_or(mul(add(lo, hi), 0.5), |e| e.1)
    });
    let f = to.map_or(ahead, |t| unit(sub(t, p), ahead));
    let az = f[1].atan2(f[0]) + f64::from(shot.side).to_radians();
    let el = f[2].clamp(-1.0, 1.0).asin() - f64::from(shot.angle).to_radians();
    let f = [az.cos() * el.cos(), az.sin() * el.cos(), el.sin()];
    // out of its own head
    let size = hi[2] - lo[2];
    let front = cloud.iter().map(|q| sub(*q, p)).filter(|d| len(sub(*d, mul(f, dot(*d, f)))) < 0.1 * size).map(|d| dot(d, f)).fold(0.0, f64::max);
    p = add(p, mul(f, front + 0.02 * size));
    let (r, u) = axes(f, ahead);
    let back = mul(f, -1.0);
    let m = [[r[0], u[0], back[0]], [r[1], u[1], back[1]], [r[2], u[2], back[2]]];
    let seen = to.map(|t| w.sees(p, add(p, mul(sub(t, p), 0.98)), &|i| w.under(i, a) || b.is_some_and(|b| w.under(i, b))));
    let blocker = seen.flatten().map(|h| h.1);
    let visible = if blocker.is_some() { 0.0 } else { 1.0 };
    Some(Solved {
        cam, pos: p, quat: math::mat3_to_quat(&m), focus: to.map_or(5.0, |t| dot(sub(t, p), f)), ortho: None,
        fill: [0.0; 2], edges: [0.0; 4], visible, blocker, moved: [0.0; 2], asks: [0.0; 2], cost: 0.0, lens: None, near: Some(0.02), far: None, goes: true,
        frame: w.frame as i32,
    })
}

/// Places for the camera `cam`, the best first; at most `n`, each clearly another view.
pub fn places(w: &World<'_>, cam: Id, n: usize) -> Vec<Solved> {
    let Some(ObjKind::Camera(c)) = w.s.object(cam).map(|o| &o.kind) else { return vec![] };
    let tried = w.tried.as_ref().filter(|t| t.0 == cam).map(|t| &t.1);
    let Some(shot) = tried.or(c.shot.as_ref()) else { return vec![] };
    if shot.recipe == Some(Recipe::Pov) {
        return through(w, cam, shot).into_iter().collect();
    }
    let Some(mut want) = want(w, shot) else { return vec![] };
    if let Some(p) = shot.over.map(|o| w.cloud(o)).filter(|p| !p.is_empty()) {
        // the one in front takes about a quarter of the width, from the edge
        let half = halves(c, w.s.render.res)[0];
        let far = |aside: f64| {
            let v = solve_one(w, cam, c, shot, &Want { aside, points: want.points.clone(), parts: vec![], own: want.own.clone(), ..want }, w.s.render.res, [0.0; 2]);
            let m = math::quat_to_mat3(v.quat);
            let to = |k: usize, d: V| m[0][k] * d[0] + m[1][k] * d[1] + m[2][k] * d[2];
            let xs = p.iter().map(|p| sub(*p, v.pos)).filter(|d| to(2, *d) < -1e-3).map(|d| to(0, d) / (-to(2, d) * half));
            // its side toward the middle; the camera stands to the right of it when it is on the left
            let (lo, hi) = xs.fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)));
            let inner = if lo + hi < 0.0 { -hi } else { lo };
            (inner - 0.45).abs()
        };
        want.aside = if !auto_aside(shot.side) { f64::from(shot.side.abs()) } else { (1..=20).map(|k| 2.0 * f64::from(k)).min_by(|a, b| far(*a).total_cmp(&far(*b))).unwrap_or(want.aside) };
    }
    let mut turns = vec![];
    for a in [0.0, 12.0, -12.0, 25.0, -25.0, 40.0, -40.0, 60.0, -60.0, 85.0, -85.0, 115.0, -115.0, 150.0, -150.0, 180.0] {
        for e in [0.0, 10.0, -10.0, 22.0, 38.0, 55.0] {
            turns.push([a, e]);
        }
    }
    let base = |t: &[f64; 2]| t[0].abs() / 90.0 + t[1].abs() / 45.0;
    turns.sort_by(|a, b| base(a).total_cmp(&base(b)));
    let mut out: Vec<Solved> = vec![];
    for t in turns {
        // nothing further away can be better than the best so far
        if n == 1 && out.iter().any(|s| s.cost <= base(&t)) {
            break;
        }
        out.push(solve_one(w, cam, c, shot, &want, w.s.render.res, t));
    }
    out.sort_by(|a, b| a.cost.total_cmp(&b.cost));
    let mut keep: Vec<Solved> = vec![];
    for s in out {
        if keep.len() < n && keep.iter().all(|k| (k.moved[0] - s.moved[0]).abs() + (k.moved[1] - s.moved[1]).abs() > 14.0) {
            keep.push(s);
        }
    }
    keep
}

/// Frames looked at to find where a thing that grows or appears is all there.
const LOOKS: i32 = 32;

/// The frame a camera is composed for: `when=`, else the first one of its cut; for a thing that grows in or is hidden at first
/// the first one that shows it at its full size.
pub(crate) fn frame_of(w: &mut World<'_>, cam: Id, c: &Camera) -> i32 {
    let [a, b] = cut_of(w.s, cam);
    if let Some(f) = c.shot.as_ref().and_then(|s| s.at) {
        return f;
    }
    let of: Vec<Id> = match (&c.shot, c.sharp, c.dof.as_ref().and_then(|d| d.focus_obj)) {
        (Some(s), ..) => s.of.clone(),
        (_, Some(Sharp::On(o)), _) | (_, _, Some(o)) => vec![o],
        _ => vec![],
    };
    let grows = |t: &Track| matches!(t.prop, Prop::Scale | Prop::Vis) && of.iter().any(|o| w.under(t.target, *o) || w.under(*o, t.target));
    if b <= a || !w.tracks.iter().any(grows) {
        return a;
    }
    let step = ((b - a) / LOOKS).max(1);
    let mut sizes = vec![];
    for f in (a..=b).step_by(step as usize) {
        w.pose(f64::from(f));
        let p: Vec<V> = of.iter().flat_map(|o| w.cloud(*o)).collect();
        let (lo, hi) = bounds(&p);
        sizes.push((f, if p.is_empty() { 0.0 } else { len(sub(hi, lo)) }));
    }
    let most = sizes.iter().map(|s| s.1).fold(0.0, f64::max);
    sizes.iter().find(|s| s.1 >= 0.98 * most).map_or(a, |s| s.0)
}

/// Why a shot finds nothing to film.
fn nothing(w: &World<'_>, shot: &Shot) -> String {
    let name = |i: Id| w.s.object(i).map_or("?".to_string(), |o| o.name.clone());
    let Some(id) = shot.of.iter().copied().find(|i| w.cloud(*i).is_empty()) else { return "the scene has no mesh to film".into() };
    let mesh = |o: &kiln_ir::Object| matches!(o.kind, ObjKind::Mesh(_)) && w.under(o.id, id);
    if w.s.objects.iter().any(mesh) {
        format!("{} is hidden at f{}: nothing to film", name(id), w.frame)
    } else {
        format!("{} has no mesh to film; shot= needs of= a visible thing", name(id))
    }
}

/// [`solve_on`] for a scene as it is written.
pub fn solve(s: &Scene, assets: &mut Assets) -> Result<Vec<Solved>, Error> {
    Ok(solve_on(&Stage::new(s, assets)?, None, assets)?.0)
}

/// Cameras with nothing to film, and why.
pub type Bad = Vec<(Id, String)>;

/// The best place for every camera with a shot (or only for `cam`), each at the frame it is composed for; and those with nothing
/// to film.
pub fn solve_on(stage: &Stage, cam: Option<Id>, assets: &mut Assets) -> Result<(Vec<Solved>, Bad), Error> {
    let s = &stage.s;
    let (mut out, mut bad) = (vec![], vec![]);
    let mut w: Option<World<'_>> = None;
    for o in s.objects.iter().filter(|o| cam.is_none_or(|c| c == o.id)) {
        let ObjKind::Camera(c) = &o.kind else { continue };
        if c.shot.is_none() && c.blur.is_none() && c.sharp.is_none() {
            continue;
        }
        let w = match &mut w {
            Some(w) => w,
            None => w.insert(World::new(s, &stage.tracks, f64::from(s.timeline.start), assets)?),
        };
        let f = f64::from(frame_of(w, o.id, c));
        if w.frame != f {
            w.pose(f);
        }
        let empty = |shot: &Shot| if shot.of.is_empty() { w.points.is_empty() } else { shot.of.iter().any(|i| w.cloud(*i).is_empty()) };
        if let Some(shot) = c.shot.as_ref().filter(|s| empty(s)) {
            bad.push((o.id, nothing(w, shot)));
            continue;
        }
        let found = if c.shot.is_some() { places(w, o.id, 1).pop() } else { stays(w, o.id) };
        out.extend(found.map(|v| {
            let of = match &c.shot {
                Some(s) if s.recipe == Some(Recipe::Pov) => s.of.iter().skip(1).copied().collect(),
                Some(s) => s.of.clone(),
                None => crate::views::about(w, o.id, c),
            };
            Solved { lens: crate::focus::work(w, c, &of, v.pos, v.quat), ..v }
        }));
    }
    Ok((out, bad))
}

/// Up to `n` places for the shot of `cam`, the best first; an error that says why when there is nothing to film.
pub fn places_of(s: &Scene, cam: Id, n: usize, assets: &mut Assets) -> Result<Vec<Solved>, Error> {
    let stage = Stage::new(s, assets)?;
    if let Some((_, why)) = solve_on(&stage, Some(cam), assets)?.1.pop() {
        return Err(Error::Shot(why));
    }
    let Some(ObjKind::Camera(c)) = stage.s.object(cam).map(|o| &o.kind) else { return Ok(vec![]) };
    let mut w = World::new(&stage.s, &stage.tracks, f64::from(stage.s.timeline.start), assets)?;
    let f = frame_of(&mut w, cam, c);
    w.pose(f64::from(f));
    Ok(places(&w, cam, n))
}

/// A camera without a shot, where it is.
fn stays(w: &World<'_>, cam: Id) -> Option<Solved> {
    let (pos, quat, _) = math::mat4_decompose(w.at.get(&cam)?);
    Some(Solved {
        cam, pos, quat, focus: 1.0, ortho: None, fill: [0.0; 2], edges: [0.0; 4], visible: 1.0, blocker: None,
        moved: [0.0; 2], asks: [0.0; 2], cost: 0.0, lens: None, near: None, far: None, goes: false, frame: w.frame as i32,
    })
}

/// Where `v` stands in the axes of what carries its camera (moved by `tracks`): what `pos=` and `rot=` say.
pub fn local(s: &Scene, v: &Solved, tracks: &[Track]) -> (V, math::Quat) {
    let sample = |t: &Track, f: f32| crate::extras::sample_at(t, f, s.timeline.fps);
    let up = s.object(v.cam).and_then(|o| o.parent).map(|p| Hier::new(s, tracks, &sample).world(p, f64::from(v.frame), &|_| None));
    inside(up.as_ref(), v.pos, v.quat)
}

fn inside(up: Option<&math::Mat4>, pos: V, quat: math::Quat) -> (V, math::Quat) {
    let Some(back) = up.and_then(math::mat4_affine_inverse) else { return (pos, quat) };
    let (p, q, _) = math::mat4_decompose(&math::mat4_mul(&back, &math::trs_to_mat4(pos, quat, [1.0; 3])));
    (p, q)
}

/// Put the cameras where [`solve`] found (`tracks`: what carries them); they have no shot any more, and no keys of their own for
/// place and turn.
pub fn place(s: &mut Scene, all: &[Solved], tracks: &[Track]) {
    let at: HashMap<Id, (V, math::Quat)> = all.iter().map(|v| (v.cam, local(s, v, tracks))).collect();
    for v in all {
        let (p, q) = at[&v.cam];
        let Some(o) = s.objects.iter_mut().find(|o| o.id == v.cam) else { continue };
        if let ObjKind::Camera(c) = &mut o.kind {
            crate::focus::set(c, v.lens);
            clip(c, v);
        }
        if !v.goes {
            continue;
        }
        o.xf.pos = p.map(|v| v as f32);
        o.xf.rot = math::quat_to_euler(q).map(|v| v as f32);
        if let ObjKind::Camera(c) = &mut o.kind {
            c.ortho_scale = v.ortho.map_or(c.ortho_scale, |w| w as f32);
        }
        let own = |t: &Track| t.target == v.cam && matches!(t.prop, Prop::Pos | Prop::Rot | Prop::Quat);
        s.clips.iter_mut().for_each(|c| c.tracks.retain(|t| !own(t)));
    }
    for o in &mut s.objects {
        if let ObjKind::Camera(c) = &mut o.kind {
            c.shot = None;
            crate::focus::set(c, None);
        }
    }
}

/// The near and far plane a shot needs.
pub(crate) fn clip(c: &mut Camera, v: &Solved) {
    c.clip[0] = v.near.map_or(c.clip[0], |n| (n as f32).min(c.clip[0]));
    c.clip[1] = v.far.map_or(c.clip[1], |n| (n as f32).max(c.clip[1]));
}

/// Cameras, and the point each is to keep sharp, in the axes of an object.
pub(crate) type Focused = Vec<(Id, Id, V)>;

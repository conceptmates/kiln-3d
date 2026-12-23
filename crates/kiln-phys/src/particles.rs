//! Particle systems: emission, forces, rules and collisions, stepped over columns of `f32` by all CPU threads.
//!
//! * One step is one pure function of the step before: blocks of [`W`] particles are independent (flocks read a copy
//!   of the positions), so the number of threads never changes a bit of the result.
//! * Motion uses the exact solution for constant acceleration and linear drag over a step, and particles are born,
//!   hit and die at their exact time inside it.
//! * Everything random comes from [`rand`] of (seed, particle id, channel).
use crate::cache::Hash;
use crate::cloud::{
    pack_dir, pack_lay, pack_look, pack_rgb, pick, pose, unpack_dir, Body, FrameOut, Look, Sink,
    TOPPLE,
};
use crate::lamps::{Gather, Lamps};
use crate::rigid::Rigid;
use crate::setup::{mat_of, soup, vec as v3, Hier, Setup, V3};
use crate::{Host, PhysError};
use kiln_ir::expr::{Assign, Program};
use kiln_ir::math::{self, Mat4};
use kiln_ir::noise::{curl_n, rand, Lanes};
use kiln_ir::particles::*;
use kiln_ir::{Id, ObjKind, Scene};
use parry::query::Ray;
use rapier3d_f64::parry;
use rapier3d_f64::prelude::{Pose, SharedShape, TriMeshFlags};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Particles per block.
pub const W: usize = 64;
/// Particles per thread task.
const TASK: usize = W * 32;
/// Below this many particles one thread is faster than waking the others.
const FEW: usize = 2 * TASK;
/// Clearance kept from a surface, m.
const SKIN: f64 = 2e-4;
/// Contacts handled in one step.
const HITS: usize = 4;

/// Columns of [`Soa`].
pub mod col {
    pub const POS: usize = 0;
    pub const VEL: usize = 3;
    /// Seconds since birth (negative = born later in this step).
    pub const AGE: usize = 6;
    pub const LIFE: usize = 7;
    /// rad/s and rad.
    pub const SPIN: usize = 8;
    pub const TURN: usize = 9;
    pub const DRAG: usize = 10;
    pub const BIRTH: usize = 11;
    /// Stuck: the point in the body's frame.
    pub const HELD: usize = 14;
    /// Looks a driver may set (it owns them; without a driver they are not read).
    pub const SIZE: usize = 17;
    pub const COLOR: usize = 18;
    pub const GLOW: usize = 21;
    pub const OPACITY: usize = 22;
    /// Free for a driver.
    pub const USER: usize = 23;
    /// Copies in contact: seconds since they touched, the surface's normal ([`crate::cloud::pack_dir`]) in the world
    /// and in the body's frame.
    pub const LAY: usize = 27;
    pub const UP: usize = 28;
    pub const UPL: usize = 29;
    pub const N: usize = 30;
}
use col::*;

/// What a particle plugin has to know, said with every mistake in one.
const CODE_HINT: &str = "code=<plugin>[.<op>] args={..}; its arrays of f32, value c of particle i at c*cap+i: 0-2 pos, 3-5 vel, 6 age, 7 life (0 = gone), 8 spin, 9 turn, 10 size, 11-13 color, 14 glow, 15 opacity, 16-19 yours, 20 id";

/// Flags: low 2 bits = state, the rest = body index.
const FREE: u32 = 0;
const STUCK: u32 = 1;
const REST: u32 = 2;
const DEAD: u32 = 3;

/// Living particles of one system, in birth order, one array per quantity.
#[derive(Clone, Debug)]
pub struct Soa {
    pub id: Vec<u32>,
    pub flag: Vec<u32>,
    pub f: [Vec<f32>; col::N],
}

impl Default for Soa {
    fn default() -> Self {
        Soa {
            id: vec![],
            flag: vec![],
            f: std::array::from_fn(|_| vec![]),
        }
    }
}

struct Slab<'a> {
    id: &'a [u32],
    flag: &'a mut [u32],
    f: [&'a mut [f32]; col::N],
}

impl Soa {
    pub fn len(&self) -> usize {
        self.id.len()
    }
    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }
    fn slabs(&mut self) -> Vec<Slab<'_>> {
        let n = self.id.len();
        let mut fs: Vec<_> = self.f.iter_mut().map(|c| c.chunks_mut(TASK)).collect();
        let mut fl = self.flag.chunks_mut(TASK);
        (0..n.div_ceil(TASK))
            .map(|k| Slab {
                id: &self.id[k * TASK..n.min((k + 1) * TASK)],
                flag: fl.next().unwrap_or_default(),
                f: std::array::from_fn(|c| fs[c].next().unwrap_or_default()),
            })
            .collect()
    }
    /// Drop the dead, keep the order.
    fn compact(&mut self) {
        if !self.flag.contains(&DEAD) {
            return;
        }
        let flag = &self.flag;
        let keep = |v: &mut Vec<f32>| {
            let mut i = 0;
            v.retain(|_| {
                i += 1;
                flag[i - 1] != DEAD
            });
        };
        if self.flag.len() > FEW {
            self.f.par_iter_mut().for_each(keep);
        } else {
            self.f.iter_mut().for_each(keep);
        }
        let mut i = 0;
        self.id.retain(|_| {
            i += 1;
            flag[i - 1] != DEAD
        });
        self.flag.retain(|f| *f != DEAD);
    }
    pub(crate) fn push(&mut self, id: u32, r: &[f32; col::N]) {
        self.id.push(id);
        self.flag.push(FREE);
        self.f.iter_mut().zip(r).for_each(|(c, v)| c.push(*v));
    }
}

/// What a system did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ParticleReport {
    pub name: String,
    pub born: usize,
    pub alive: usize,
    pub peak: usize,
    /// Lights that carry its glow onto the scene.
    #[serde(default)]
    pub lights: usize,
    /// Births skipped because `max` was reached.
    pub dropped: usize,
    pub hits: usize,
    /// Rule results that were not finite numbers (ignored).
    pub bad: usize,
    /// Mean speed at the last frame, m/s.
    pub speed: f64,
}

/// Something that happened to a particle inside a step, for sub-emitters.
#[derive(Clone, Copy, Debug)]
struct Event {
    /// Seconds from the start of the step.
    t: f32,
    pos: [f32; 3],
    vel: [f32; 3],
    normal: [f32; 3],
}

/// What one task of a step produced.
#[derive(Default)]
struct Done {
    events: [Vec<Event>; 3],
    hits: usize,
    bad: usize,
}
const DIED: usize = 0;
const HIT: usize = 1;
const EACH: usize = 2;

/// Surface or vertices particles are born on, object space.
struct Faces {
    of: Id,
    pts: Vec<V3>,
    tris: Vec<[u32; 3]>,
    /// Running area.
    cdf: Vec<f64>,
    solid: Option<(SharedShape, V3, V3)>,
}

pub struct System {
    pub id: Id,
    pub name: String,
    pub p: Particles,
    state: Program,
    looks: Program,
    /// `pos = ...` needs a second run at the end of the step.
    places: bool,
    parent: Option<usize>,
    /// Which events its children need: died, hit, each.
    wants: [bool; 3],
    /// (rate, phase channel) of the children that emit from every particle.
    each: Vec<(usize, Span)>,
    faces: Option<Faces>,
    curves: Vec<Vec<V3>>,
    /// `inst` with contact: the source objects as contact sees them.
    bodies: Vec<Body>,
}

/// Everything the systems need, ready to run.
pub struct Prepared {
    pub systems: Vec<System>,
    /// Parents before children.
    order: Vec<usize>,
    /// Steps per frame.
    pub steps: usize,
    /// Motion of the scene as far as particles read it, for the key.
    follow: Vec<Id>,
}

/// Points of a smooth curve through `p` (Catmull-Rom, 16 per span).
fn curve(p: &[[f32; 3]]) -> Vec<V3> {
    let q: Vec<V3> = p.iter().map(|v| v3(v.map(|x| x as f64))).collect();
    let mut out = vec![];
    for i in 0..q.len().saturating_sub(1) {
        let (a, b, c, d) = (
            q[i.saturating_sub(1)],
            q[i],
            q[i + 1],
            q[(i + 2).min(q.len() - 1)],
        );
        for k in 0..16 {
            let t = k as f64 / 16.0;
            let (t2, t3) = (t * t, t * t * t);
            out.push(
                (b * 2.0
                    + (c - a) * t
                    + (a * 2.0 - b * 5.0 + c * 4.0 - d) * t2
                    + (b * 3.0 - a - c * 3.0 + d) * t3)
                    * 0.5,
            );
        }
    }
    out.extend(q.last());
    out
}

/// Read the systems out of the scene.
pub fn prepare(
    s: &Scene,
    host: &mut Host,
    hosts: &dyn Fn(Id) -> bool,
) -> Result<Prepared, PhysError> {
    let mut systems: Vec<System> = vec![];
    let mut follow = vec![];
    for o in &s.objects {
        let Some(p) = o.phys.as_ref().and_then(|p| p.particles.as_ref()) else {
            continue;
        };
        let err = |m: String, h: &str| PhysError::new(format!("particles '{}': {m}", o.name), h);
        let (state, looks) = p
            .programs()
            .map_err(|(i, e)| err(format!("rule {}: {e}", i + 1), "fix the rule line"))?;
        let faces = match &p.from {
            Source::Mesh(i) | Source::Volume(i) | Source::Group(i, _) => {
                let q = s
                    .object(*i)
                    .ok_or_else(|| err("its source is gone".into(), "from=mesh:Obj"))?;
                let (Some(m), Some(mi)) = (
                    match &q.kind {
                        ObjKind::Mesh(mi) => s.mesh(mi.mesh),
                        _ => None,
                    },
                    match &q.kind {
                        ObjKind::Mesh(mi) => Some(mi),
                        _ => None,
                    },
                ) else {
                    return Err(err(
                        format!("'{}' has no mesh", q.name),
                        "from=mesh: names an obj with mesh=",
                    ));
                };
                let d = (host.mesh)(m).map_err(|e| err(e, "check the mesh reference"))?;
                let (pts, tris) = soup(&d);
                let mut pts: Vec<V3> = pts.iter().map(|v| v3(v.map(|x| x as f64))).collect();
                let mut f = Faces {
                    of: *i,
                    pts: vec![],
                    tris,
                    cdf: vec![],
                    solid: None,
                };
                if let Source::Group(_, g) = &p.from {
                    let mut keep = vec![];
                    let mut at = 0;
                    for pr in d.prims.iter().filter(|p| p.mode == 4) {
                        let w = crate::mesh::group(s, m, mi, pr, g).ok_or_else(|| {
                            err(
                                format!("'{}' has no vertex group '{g}'", q.name),
                                "groups are the mesh's skin joints; or from=mesh:",
                            )
                        })?;
                        keep.extend(
                            w.iter()
                                .enumerate()
                                .filter(|w| w.1[0] > 0.5)
                                .map(|w| pts[at + w.0]),
                        );
                        at += pr.positions.len();
                    }
                    (pts, f.tris) = (keep, vec![]);
                }
                if matches!(p.from, Source::Volume(_)) {
                    let (w, t, closed) = crate::setup::weld(&pts, &f.tris);
                    let shape =
                        SharedShape::trimesh_with_flags(w.clone(), t, TriMeshFlags::ORIENTED).ok();
                    let (Some(shape), true) = (shape, closed) else {
                        return Err(err(
                            format!("the mesh of '{}' is not closed", q.name),
                            "from=mesh: emits from its faces instead",
                        ));
                    };
                    let lo = w.iter().fold(V3::splat(f64::MAX), |a, b| a.min(*b));
                    let hi = w.iter().fold(V3::splat(f64::MIN), |a, b| a.max(*b));
                    f.solid = Some((shape, lo, hi));
                }
                let mut sum = 0.0;
                f.cdf = f
                    .tris
                    .iter()
                    .map(|t| {
                        let q = t.map(|i| pts[i as usize]);
                        sum += (q[1] - q[0]).cross(q[2] - q[0]).length();
                        sum
                    })
                    .collect();
                if pts.is_empty() || (f.tris.is_empty() && !matches!(p.from, Source::Group(..))) {
                    return Err(err(
                        format!("'{}' has nothing to emit from", q.name),
                        "use a mesh with faces",
                    ));
                }
                f.pts = pts;
                Some(f)
            }
            _ => None,
        };
        for i in &p.inst {
            if hosts(*i) {
                return Err(err(
                    "inst= names a particle system".into(),
                    "inst= takes objects with a mesh",
                ));
            }
        }
        follow.push(o.id);
        follow.extend(faces.as_ref().map(|f| f.of));
        follow.extend(p.forces.iter().filter_map(|f| f.to));
        let places = state
            .outs
            .iter()
            .any(|x| x.target == 0 && x.assign == Assign::Set);
        systems.push(System {
            id: o.id,
            name: o.name.clone(),
            state,
            looks,
            places,
            parent: None,
            wants: [false; 3],
            each: vec![],
            faces,
            curves: p.forces.iter().map(|f| curve(&f.along)).collect(),
            bodies: vec![],
            p: (**p).clone(),
        });
    }
    let at: HashMap<Id, usize> = systems.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
    for i in 0..systems.len() {
        let Some(&q) = systems[i].p.from.parent().and_then(|p| at.get(&p)) else {
            continue;
        };
        systems[i].parent = Some(q);
        let rate = systems[i].p.rate;
        match systems[i].p.from {
            Source::Death(_) => systems[q].wants[DIED] = true,
            Source::Hit(_) => systems[q].wants[HIT] = true,
            Source::Each(_) => systems[q].each.push((i, rate)),
            _ => {}
        }
    }
    let mut order = vec![];
    while order.len() < systems.len() {
        let n = order.len();
        for (i, s) in systems.iter().enumerate() {
            if !order.contains(&i) && s.parent.is_none_or(|p| order.contains(&p)) {
                order.push(i);
            }
        }
        if order.len() == n {
            return Err(PhysError::new(
                "particle systems are born from each other in a circle",
                "one of them needs rate= or burst=",
            ));
        }
    }
    follow.sort();
    follow.dedup();
    Ok(Prepared {
        steps: systems
            .iter()
            .map(|s| s.p.steps as usize)
            .max()
            .unwrap_or(1),
        systems,
        order,
        follow,
    })
}

impl Prepared {
    /// Feed everything that decides the result to the key (simulated bodies are in the physics key).
    pub fn digest(&self, set: &Setup, h: &Hier, k: &mut Hash) {
        k.u64(self.systems.len() as u64);
        for s in &self.systems {
            k.text(&s.name);
            k.text(&serde_json::to_string(&s.p).unwrap_or_default());
            if let Some(f) = &s.faces {
                f.pts.iter().for_each(|p| k.f64s(&p.to_array()));
                f.tris.iter().flatten().for_each(|i| k.u64(*i as u64));
            }
        }
        let n = set.frames() * self.steps;
        for i in &self.follow {
            let moves = h.moves(*i, &|_| false);
            for f in 0..if moves { n } else { 1 } {
                let t = f as f64 / self.steps as f64;
                k.f64s(h.world(*i, set.start as f64 + t, &|_| None).as_flattened());
            }
        }
    }
}

/// A body during one step.
struct Wall<'a> {
    a: Pose,
    b: Pose,
    lo: V3,
    hi: V3,
    moves: bool,
    shapes: &'a [(Pose, SharedShape)],
    bounce: f64,
    friction: f64,
}

struct Touch {
    s: f64,
    n: V3,
    /// Contact point and its velocity.
    at: V3,
    v: V3,
    body: usize,
    local: V3,
}

/// First body met on the way from `p` to `q` during `from..1` of the step.
fn cast(walls: &[Wall], p: V3, q: V3, from: f64, h: f64) -> Option<Touch> {
    let (lo, hi) = (p.min(q), p.max(q));
    let mut best: Option<Touch> = None;
    for (i, w) in walls.iter().enumerate() {
        if lo.x > w.hi.x
            || lo.y > w.hi.y
            || lo.z > w.hi.z
            || hi.x < w.lo.x
            || hi.y < w.lo.y
            || hi.z < w.lo.z
        {
            continue;
        }
        let a = if w.moves && from > 0.0 {
            w.a.lerp(&w.b, from)
        } else {
            w.a
        };
        let (o, e) = (a.inverse_transform_point(p), w.b.inverse_transform_point(q));
        for (at, s) in w.shapes {
            let (o2, e2) = (at.inverse_transform_point(o), at.inverse_transform_point(e));
            let ray = Ray::new(o2, e2 - o2);
            let far = best.as_ref().map_or(1.0, |b| b.s);
            let Some(r) = s.cast_local_ray_and_get_normal(&ray, far, false) else {
                continue;
            };
            if r.normal.dot(ray.dir) >= 0.0 {
                continue; // on its way out
            }
            let t = r.time_of_impact;
            let k = from + (1.0 - from) * t;
            let pose = if w.moves { a.lerp(&w.b, t) } else { w.b };
            let local = o + (e - o) * t;
            let n = pose.rotation * (at.rotation * r.normal);
            let v = if w.moves {
                (w.b.transform_point(local) - w.a.transform_point(local)) / h
            } else {
                V3::ZERO
            };
            best = Some(Touch {
                s: t,
                n: n.normalize_or(V3::Z),
                at: pose.transform_point(local),
                v,
                body: i,
                local,
            });
            debug_assert!(k <= 1.0 + 1e-9);
        }
    }
    best
}

/// Weights of the exact step: velocity gained and way made per unit of `a + k (air - v)`.
#[inline(always)]
fn weights(k: f32, dt: f32) -> (f32, f32) {
    let z = (k * dt) as f64;
    let t = dt as f64;
    let (a, b) = if z < 1e-2 {
        (1.0 - z / 2.0 + z * z / 6.0, 0.5 - z / 6.0 + z * z / 24.0)
    } else {
        let a = -(-z).exp_m1() / z;
        (a, (1.0 - a) / z)
    };
    ((a * t) as f32, (b * t * t) as f32)
}

/// A driver steps particles with its own code (a plugin). It gets whole columns, once per step, before Kiln's own
/// forces, and may change any of them, mark particles dead (`life` = 0) and ask for births. [`crate::arrays`] is the same
/// data as one flat block, for code outside this process's memory.
pub trait Driver {
    fn step(
        &mut self,
        c: &DriveCx,
        soa: &mut Soa,
        births: &mut Vec<[f32; col::N]>,
    ) -> Result<usize, String>;
}

/// What code learns once, before the first step.
#[derive(Clone, Copy, Debug)]
pub struct DriveInfo {
    pub seed: u32,
    pub fps: f64,
    /// Length of a step, s.
    pub dt: f64,
    /// Most particles the system may hold.
    pub max: u32,
}

/// Finds the code a system names, for scenes in a folder. Returns it with a text that changes when its results might.
pub type Loader =
    fn(&std::path::Path, &Code, &DriveInfo) -> Result<(Box<dyn Driver>, String), String>;

static LOADER: std::sync::OnceLock<Loader> = std::sync::OnceLock::new();

/// Register what `code=` means (kiln-plugin does). The first call wins.
pub fn set_loader(l: Loader) {
    let _ = LOADER.set(l);
}

/// What a driver may read.
pub struct DriveCx<'a> {
    /// Seconds from the first frame, at the start of the step, and the step's length.
    pub time: f64,
    pub dt: f64,
    pub frame: f64,
    pub seed: u32,
    /// World matrix of a named object.
    pub object: &'a dyn Fn(&str) -> Option<Mat4>,
    /// Distance and direction to the nearest body, up to a reach.
    pub nearest: &'a (dyn Fn([f32; 3], f32) -> Option<(f32, [f32; 3])> + Sync),
}

struct StepCx<'a> {
    sys: &'a System,
    walls: &'a [Wall<'a>],
    h: f32,
    /// Seconds and frame at the start of the step.
    t: f64,
    fps: f64,
    g: [f32; 3],
    wind: [f32; 3],
    gust: Option<(f64, u32)>,
    /// Centre of each force.
    at: Vec<[f32; 3]>,
    flock: Option<Grid>,
    can_rest: bool,
}

/// Particles sorted by cell, for flocks.
struct Grid {
    cell: f32,
    start: HashMap<[i32; 3], (u32, u32)>,
    ix: Vec<u32>,
    pos: [Vec<f32>; 3],
    vel: [Vec<f32>; 3],
}

impl Grid {
    fn new(s: &Soa, cell: f32) -> Grid {
        let cell = cell.max(1e-3);
        let key = |i: usize| {
            std::array::from_fn::<i32, 3, _>(|a| (s.f[POS + a][i] / cell).floor() as i32)
        };
        let mut ix: Vec<([i32; 3], u32)> = (0..s.len()).map(|i| (key(i), i as u32)).collect();
        ix.par_sort_unstable();
        let mut start = HashMap::new();
        for (n, (k, _)) in ix.iter().enumerate() {
            let e = start.entry(*k).or_insert((n as u32, n as u32));
            e.1 = n as u32 + 1;
        }
        Grid {
            cell,
            start,
            ix: ix.into_iter().map(|x| x.1).collect(),
            pos: std::array::from_fn(|a| s.f[POS + a].clone()),
            vel: std::array::from_fn(|a| s.f[VEL + a].clone()),
        }
    }
    /// Boids steering of particle `me`: at most 8 neighbours per cell are read, so a dense clump stays cheap.
    fn steer(&self, me: usize, f: &Force) -> [f32; 3] {
        let p = std::array::from_fn::<f32, 3, _>(|a| self.pos[a][me]);
        let v = std::array::from_fn::<f32, 3, _>(|a| self.vel[a][me]);
        let c = p.map(|x| (x / self.cell).floor() as i32);
        let (mut n, mut mid, mut head, mut away) = (0.0f32, [0.0f32; 3], [0.0f32; 3], [0.0f32; 3]);
        for k in 0..27 {
            let q = [c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1];
            let Some(&(a, b)) = self.start.get(&q) else {
                continue;
            };
            // a full cell is sampled evenly, each sample standing for its share
            let all = &self.ix[a as usize..b as usize];
            let by = all.len().div_ceil(8).max(1);
            let share = all.len() as f32 / all.len().div_ceil(by).max(1) as f32;
            for &j in all.iter().step_by(by) {
                let j = j as usize;
                let d: [f32; 3] = std::array::from_fn(|a| self.pos[a][j] - p[a]);
                let l = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
                if j == me || l > f.radius * f.radius {
                    continue;
                }
                n += share;
                let l = l.sqrt().max(1e-4 * f.radius);
                // those within half the radius push, each on its own, so a crowd cannot collapse
                let push = share * (1.0 - 2.0 * l / f.radius).max(0.0) / l;
                for a in 0..3 {
                    mid[a] += d[a] * share;
                    head[a] += (self.vel[a][j] - v[a]) * share;
                    away[a] -= d[a] * push;
                }
            }
        }
        if n == 0.0 {
            return [0.0; 3];
        }
        let r = f.radius.max(1e-3);
        std::array::from_fn(|a| {
            f.strength
                * ((f.flock[0] * head[a] * 2.0 + f.flock[1] * mid[a] / r * 4.0) / n
                    + f.flock[2] * away[a] * 4.0)
        })
    }
}

/// Nearest place on a polyline and its direction.
fn on_curve(c: &[V3], p: V3) -> (V3, V3) {
    let mut best = (f64::MAX, c.first().copied().unwrap_or(V3::ZERO), V3::Z);
    for w in c.windows(2) {
        let d = w[1] - w[0];
        let t = ((p - w[0]).dot(d) / d.dot(d).max(1e-18)).clamp(0.0, 1.0);
        let q = w[0] + d * t;
        let l = (p - q).length_squared();
        if l < best.0 {
            best = (l, q, d);
        }
    }
    (best.1, best.2.normalize_or(V3::Z))
}

const NV: usize = RULE_VARS.len();

/// Rule variables of a block (see [`RULE_VARS`]).
#[allow(clippy::too_many_arguments)]
fn vars(
    p: &Particles,
    id: &[u32; W],
    b: &[[f32; W]; col::N],
    age: &[f32; W],
    time: f32,
    fps: f32,
    looks: &Looks,
    v: &mut [Lanes<W>; NV],
) {
    let speed = |l: usize| {
        (b[VEL][l] * b[VEL][l] + b[VEL + 1][l] * b[VEL + 1][l] + b[VEL + 2][l] * b[VEL + 2][l])
            .sqrt()
    };
    for l in 0..W {
        v[0][0][l] = (age[l] / b[LIFE][l].max(1e-6)).clamp(0.0, 1.0);
        v[1][0][l] = age[l];
        v[2][0][l] = id[l] as f32;
        v[3][0][l] = rand(p.seed, id[l], 0);
        v[6][0][l] = speed(l);
    }
    v[4][0] = [time; W];
    v[5][0] = [time * fps; W];
    v[7] = [b[BIRTH], b[BIRTH + 1], b[BIRTH + 2]];
    v[8] = [b[POS], b[POS + 1], b[POS + 2]];
    v[9] = [b[VEL], b[VEL + 1], b[VEL + 2]];
    v[10][0] = b[SPIN];
    v[11][0] = b[LIFE];
    v[12][0] = looks.size;
    v[13] = looks.color;
    v[14][0] = looks.glow;
    v[15][0] = looks.opacity;
    v[16][0] = looks.cell;
}

/// Looks of a block.
struct Looks {
    size: [f32; W],
    color: Lanes<W>,
    glow: [f32; W],
    opacity: [f32; W],
    cell: [f32; W],
}

fn lerp(s: Span, t: f32) -> f32 {
    s[0] + (s[1] - s[0]) * t
}

/// Looks at birth.
fn born_looks(p: &Particles, id: &[u32; W], age: &[f32; W]) -> Looks {
    let mut o = Looks {
        size: [p.size[0]; W],
        color: [[1.0; W]; 3],
        glow: [p.glow[0]; W],
        opacity: [p.opacity[0]; W],
        cell: [0.0; W],
    };
    let draw = |s: Span, ch: u32, v: &mut [f32; W]| {
        if s[0] != s[1] {
            (0..W).for_each(|l| v[l] = lerp(s, rand(p.seed, id[l], ch)));
        }
    };
    draw(p.size, 10, &mut o.size);
    draw(p.glow, 11, &mut o.glow);
    draw(p.opacity, 12, &mut o.opacity);
    if !p.color.is_empty() {
        for (l, id) in id.iter().enumerate() {
            let n = p.color.len();
            let k = ((rand(p.seed, *id, 13) * n as f32) as usize).min(n - 1);
            (0..3).for_each(|a| o.color[a][l] = p.color[k][a]);
        }
    }
    if let Some([_, _, fps]) = p.flip {
        if fps > 0.0 {
            (0..W).for_each(|l| o.cell[l] = age[l] * fps);
        }
    }
    o
}

impl StepCx<'_> {
    /// Advance one task's particles.
    fn run(&self, first: usize, s: &mut Slab) -> Done {
        let mut out = Done::default();
        let n = s.id.len();
        let p = &self.sys.p;
        let mut regs = self.sys.state.regs::<W>();
        let mut vs = Box::new([[[0.0f32; W]; 3]; NV]);
        for at in (0..n).step_by(W) {
            let m = (n - at).min(W);
            let mut id = [0u32; W];
            id[..m].copy_from_slice(&s.id[at..at + m]);
            let mut b = [[0.0f32; W]; col::N];
            for (c, d) in b.iter_mut().zip(&s.f) {
                c[..m].copy_from_slice(&d[at..at + m]);
            }
            // each particle's own part of the step
            let (mut dt, mut age0) = ([0.0f32; W], [0.0f32; W]);
            for l in 0..m {
                age0[l] = b[AGE][l].max(0.0);
                dt[l] = ((b[AGE][l] + self.h).min(b[LIFE][l]) - age0[l]).max(0.0);
            }
            let x0: Lanes<W> = [b[POS], b[POS + 1], b[POS + 2]];
            let mut acc: Lanes<W> = self.g.map(|g| [g * p.gravity; W]);
            let mut set_vel: Option<Lanes<W>> = None;
            self.forces(first + at, m, &b, &mut acc);
            let time = self.t as f32;
            if !self.sys.state.outs.is_empty() {
                let looks = born_looks(p, &id, &age0);
                vars(p, &id, &b, &age0, time, self.fps as f32, &looks, &mut vs);
                self.sys.state.run(&vs[..], &mut regs);
                for (k, o) in self.sys.state.outs.iter().enumerate() {
                    let mut v = self.sys.state.out(&regs, k);
                    let old: Lanes<W> = match (o.target, o.assign) {
                        (1, Assign::Set) => set_vel.unwrap_or([b[VEL], b[VEL + 1], b[VEL + 2]]),
                        (2, Assign::Set) => [b[SPIN]; 3],
                        (3, _) => [b[LIFE]; 3],
                        _ => [[0.0; W]; 3],
                    };
                    for l in 0..m {
                        if !(v[0][l].is_finite() && v[1][l].is_finite() && v[2][l].is_finite()) {
                            out.bad += 1;
                            (0..3).for_each(|a| v[a][l] = old[a][l]);
                            if o.target == 3 {
                                v[0][l] = if o.assign == Assign::Set {
                                    old[0][l]
                                } else {
                                    (o.assign == Assign::Mul) as u8 as f32
                                };
                            }
                        }
                    }
                    match (o.target, o.assign) {
                        (0, Assign::Add) => (0..3)
                            .for_each(|a| (0..m).for_each(|l| b[POS + a][l] += v[a][l] * dt[l])),
                        (1, Assign::Set) => set_vel = Some(v),
                        (1, _) => match &mut set_vel {
                            Some(s) => (0..3).for_each(|a| (0..m).for_each(|l| s[a][l] += v[a][l])),
                            None => (0..3).for_each(|a| (0..m).for_each(|l| acc[a][l] += v[a][l])),
                        },
                        (2, Assign::Add) => (0..m).for_each(|l| b[SPIN][l] += v[0][l] * dt[l]),
                        (2, _) => b[SPIN] = v[0],
                        (3, Assign::Set) => b[LIFE] = v[0],
                        (3, Assign::Add) => (0..m).for_each(|l| b[LIFE][l] += v[0][l] * dt[l]),
                        (3, Assign::Mul) => (0..m).for_each(|l| b[LIFE][l] *= v[0][l]),
                        _ => {}
                    }
                }
                for l in 0..m {
                    dt[l] = ((b[AGE][l] + self.h).min(b[LIFE][l]) - age0[l]).max(0.0);
                }
            }
            self.integrate(m, &mut b, &dt, &acc, set_vel.as_ref());
            if self.sys.places {
                let end = std::array::from_fn(|l| age0[l] + dt[l]);
                let looks = born_looks(p, &id, &end);
                vars(
                    p,
                    &id,
                    &b,
                    &end,
                    time + self.h,
                    self.fps as f32,
                    &looks,
                    &mut vs,
                );
                self.sys.state.run(&vs[..], &mut regs);
                for (k, _) in self
                    .sys
                    .state
                    .outs
                    .iter()
                    .enumerate()
                    .filter(|o| o.1.target == 0 && o.1.assign == Assign::Set)
                {
                    let v = self.sys.state.out(&regs, k);
                    for l in 0..m {
                        if (0..3).all(|a| v[a][l].is_finite()) {
                            for a in 0..3 {
                                if dt[l] > 0.0 && age0[l] > 0.0 {
                                    b[VEL + a][l] = (v[a][l] - x0[a][l]) / dt[l];
                                }
                                b[POS + a][l] = v[a][l];
                            }
                        } else {
                            out.bad += 1;
                        }
                    }
                }
            }
            for l in 0..m {
                self.finish(
                    first + at + l,
                    l,
                    id[l],
                    &mut b,
                    &x0,
                    age0[l],
                    dt[l],
                    &acc,
                    set_vel.is_some(),
                    &mut s.flag[at + l],
                    &mut out,
                );
            }
            for (c, d) in b.iter().zip(&mut s.f) {
                d[at..at + m].copy_from_slice(&c[..m]);
            }
        }
        out
    }

    fn integrate(
        &self,
        m: usize,
        b: &mut [[f32; W]; col::N],
        dt: &[f32; W],
        acc: &Lanes<W>,
        set: Option<&Lanes<W>>,
    ) {
        let p = &self.sys.p;
        if let Some(v) = set {
            for a in 0..3 {
                for l in 0..W {
                    b[VEL + a][l] = v[a][l];
                    b[POS + a][l] += v[a][l] * dt[l];
                }
            }
        } else {
            let (mut c1, mut c2) = ([0.0f32; W], [0.0f32; W]);
            let mut last = (f32::NAN, f32::NAN, (0.0, 0.0));
            for l in 0..m {
                if last.0 != b[DRAG][l] || last.1 != dt[l] {
                    last = (b[DRAG][l], dt[l], weights(b[DRAG][l], dt[l]));
                }
                (c1[l], c2[l]) = last.2;
            }
            for a in 0..3 {
                let air = self.wind[a] * p.wind;
                for l in 0..W {
                    let v = b[VEL + a][l];
                    let f = acc[a][l] + b[DRAG][l] * (air - v);
                    b[POS + a][l] += v * dt[l] + f * c2[l];
                    b[VEL + a][l] = v + f * c1[l];
                }
            }
        }
        if p.max_speed > 0.0 {
            let [x, y, z] = &mut b[VEL..VEL + 3] else {
                unreachable!()
            };
            for ((x, y), z) in x.iter_mut().zip(y).zip(z).take(m) {
                let s = (*x * *x + *y * *y + *z * *z).sqrt();
                if s > p.max_speed {
                    [x, y, z].into_iter().for_each(|v| *v *= p.max_speed / s);
                }
            }
        }
        for l in 0..W {
            b[TURN][l] += b[SPIN][l] * dt[l];
        }
    }

    /// Add the `force` lines (and gusts) to `acc`.
    fn forces(&self, first: usize, m: usize, b: &[[f32; W]; col::N], acc: &mut Lanes<W>) {
        let x: Lanes<W> = [b[POS], b[POS + 1], b[POS + 2]];
        let t = self.t as f32;
        for (k, f) in self.sys.p.forces.iter().enumerate() {
            let at = self.at[k];
            let ax = v3(f.axis.map(|v| v as f64)).normalize_or(V3::Z);
            match f.kind {
                ForceKind::Turbulence => {
                    let (i, s) = (1.0 / f.scale, f.speed * t);
                    let q = [
                        x[0].map(|v| v * i),
                        x[1].map(|v| v * i),
                        x[2].map(|v| v * i + s),
                    ];
                    let mut c = [[0.0; W]; 3];
                    curl_n(&q, &mut c);
                    for a in 0..3 {
                        for l in 0..W {
                            acc[a][l] += c[a][l] * f.strength;
                        }
                    }
                }
                ForceKind::Flock => {
                    let Some(g) = &self.flock else { continue };
                    for l in 0..m {
                        let mut s = g.steer(first + l, f);
                        // keep to the cruising speed
                        let v = [b[VEL][l], b[VEL + 1][l], b[VEL + 2][l]];
                        let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                        if n > 1e-4 {
                            (0..3).for_each(|a| s[a] += v[a] / n * (f.speed - n) * 2.0);
                        }
                        (0..3).for_each(|a| acc[a][l] += s[a]);
                    }
                }
                _ => {
                    for l in 0..m {
                        let p = V3::new(x[0][l] as f64, x[1][l] as f64, x[2][l] as f64);
                        let v =
                            V3::new(b[VEL][l] as f64, b[VEL + 1][l] as f64, b[VEL + 2][l] as f64);
                        let c = v3(at.map(|v| v as f64));
                        let (s, r) = (f.strength as f64, f.radius as f64);
                        let add = match f.kind {
                            ForceKind::Vortex => {
                                let d = p - c;
                                let d = d - ax * d.dot(ax);
                                let n = d.length();
                                let k = if r > 0.0 {
                                    (-(n / r) * (n / r)).exp()
                                } else {
                                    1.0
                                };
                                ax.cross(d.normalize_or(V3::ZERO)) * (s * k)
                            }
                            ForceKind::Attract => {
                                let c = if f.along.is_empty() {
                                    c
                                } else {
                                    on_curve(&self.sys.curves[k], p).0
                                };
                                let d = c - p;
                                let n = d.length();
                                // full strength outside 5 cm, falling to zero in the centre
                                let k = if r > 0.0 { (1.0 - n / r).max(0.0) } else { 1.0 }
                                    * (n / 0.05).min(1.0);
                                d.normalize_or(V3::ZERO) * (s * k)
                            }
                            ForceKind::Orbit => {
                                let d = p - c;
                                let up = d.dot(ax);
                                let q = d - ax * up;
                                let n = q.length();
                                let o = q.normalize_or(ax.any_orthonormal_vector());
                                let want = ax.cross(o) * f.speed as f64
                                    - o * ((n - r) * 2.0)
                                    - ax * (up * 2.0);
                                // what holds it on the circle, and what steers it there
                                (want - v) * s
                                    - o * (f.speed as f64 * f.speed as f64
                                        / n.max(r * 0.25).max(1e-3))
                            }
                            _ => {
                                let (q, d) = on_curve(&self.sys.curves[k], p);
                                (d * f.speed as f64 + (q - p) * 2.0 - v) * s
                            }
                        };
                        let add = add.to_array();
                        (0..3).for_each(|a| acc[a][l] += add[a] as f32);
                    }
                }
            }
        }
        if let Some((k, seed)) = self.gust {
            let w = v3(self.wind.map(|v| v as f64));
            for l in 0..m {
                let p = V3::new(x[0][l] as f64, x[1][l] as f64, x[2][l] as f64);
                let g = crate::cloth::gust(p - w * self.t, self.t, seed)
                    * (k * self.sys.p.wind as f64 * b[DRAG][l] as f64);
                let g = g.to_array();
                (0..3).for_each(|a| acc[a][l] += g[a] as f32);
            }
        }
    }

    /// Collisions, events, age and death of one particle.
    #[allow(clippy::too_many_arguments)]
    fn finish(
        &self,
        _k: usize,
        l: usize,
        id: u32,
        b: &mut [[f32; W]; col::N],
        x0: &Lanes<W>,
        age0: f32,
        dt: f32,
        acc: &Lanes<W>,
        driven: bool,
        flag: &mut u32,
        out: &mut Done,
    ) {
        let p = &self.sys.p;
        let f3 = |b: &[[f32; W]; col::N], c: usize| {
            V3::new(b[c][l] as f64, b[c + 1][l] as f64, b[c + 2][l] as f64)
        };
        let put = |b: &mut [[f32; W]; col::N], c: usize, v: V3| {
            let v = v.to_array();
            (0..3).for_each(|a| b[c + a][l] = v[a] as f32);
        };
        let start = V3::new(x0[0][l] as f64, x0[1][l] as f64, x0[2][l] as f64);
        let lag = (age0 - b[AGE][l]) as f64; // born this long after the step began
        match *flag & 3 {
            STUCK => {
                let w = &self.walls[(*flag >> 2) as usize];
                let q = f3(b, HELD);
                let mut at = w.b.transform_point(q);
                if !self.sys.bodies.is_empty() {
                    let n = v3(unpack_dir(b[UPL][l] as u32).map(|x| x as f64));
                    let n = (w.b.rotation * n).to_array().map(|x| x as f32);
                    b[UP][l] = pack_dir(n) as f32;
                    b[LAY][l] = (b[LAY][l] + self.h).min(TOPPLE);
                    b[TURN][l] -= b[SPIN][l] * dt;
                    at += v3(n.map(|x| x as f64)) * self.height(id, l, b, n) as f64;
                }
                put(b, POS, at);
                put(b, VEL, (at - w.a.transform_point(q)) / self.h as f64);
                b[SPIN][l] = 0.0;
            }
            REST => {
                put(b, POS, start);
                put(b, VEL, V3::ZERO);
                b[TURN][l] -= b[SPIN][l] * dt;
                b[SPIN][l] = 0.0;
            }
            _ if p.hit != OnHit::None && !self.walls.is_empty() && dt > 0.0 => {
                let hits = out.hits;
                self.collide(l, b, start, lag, dt, acc, driven, flag, out);
                if !self.sys.bodies.is_empty() && *flag != DEAD {
                    self.stand(l, id, b, lag, dt, acc, hits != out.hits, flag, out);
                }
            }
            _ => {}
        }
        // born for others while alive in this step
        let end = age0 + dt;
        for (child, rate) in &self.sys.each {
            let ph = rand(p.seed, id, 100 + *child as u32);
            let r = lerp(*rate, rand(p.seed, id, 200 + *child as u32));
            let (a, z) = (
                (r * age0 + ph).floor() as i64,
                (r * end + ph).floor() as i64,
            );
            let q = f3(b, POS);
            for k in a + 1..=z {
                let t = (k as f32 - ph) / r - age0;
                let u = (t / dt.max(1e-9)).clamp(0.0, 1.0) as f64;
                let at = start + (q - start) * u;
                out.events[EACH].push(Event {
                    t: lag as f32 + t,
                    pos: at.to_array().map(|x| x as f32),
                    vel: f3(b, VEL).to_array().map(|x| x as f32),
                    normal: [*child as f32, 0.0, 1.0],
                });
            }
        }
        b[AGE][l] += self.h;
        if b[AGE][l] >= b[LIFE][l] {
            *flag = DEAD;
            if self.sys.wants[DIED] {
                out.events[DIED].push(Event {
                    t: (lag + dt as f64) as f32,
                    pos: f3(b, POS).to_array().map(|x| x as f32),
                    vel: f3(b, VEL).to_array().map(|x| x as f32),
                    normal: [0.0, 0.0, 1.0],
                });
            }
        }
    }

    /// Height of a copy's origin over the surface with normal `n` it touches.
    fn height(&self, id: u32, l: usize, b: &[[f32; W]; col::N], n: [f32; 3]) -> f32 {
        let i = pick(&self.sys.p, id, self.sys.bodies.len());
        let body = &self.sys.bodies[i];
        let vel = [b[VEL][l], b[VEL + 1][l], b[VEL + 2][l]];
        let lay = Some((n, b[LAY][l] / TOPPLE));
        body.height(&pose(&self.sys.p, id, b[TURN][l], vel, Some(body), lay), n) * b[SIZE][l]
    }

    /// Contact of a copy's own shape, after its centre has moved: it stands on its lowest point and, once it no
    /// longer bounces, topples onto its flat side. `met` = the centre itself met something in this step.
    #[allow(clippy::too_many_arguments)]
    fn stand(
        &self,
        l: usize,
        id: u32,
        b: &mut [[f32; W]; col::N],
        lag: f64,
        dt: f32,
        acc: &Lanes<W>,
        met: bool,
        flag: &mut u32,
        out: &mut Done,
    ) {
        let p = &self.sys.p;
        let h = self.h as f64;
        let get = |b: &[[f32; W]; col::N], c: usize| {
            V3::new(b[c][l] as f64, b[c + 1][l] as f64, b[c + 2][l] as f64)
        };
        let x = get(b, POS);
        if *flag & 3 == STUCK {
            let n = unpack_dir(b[UP][l] as u32);
            let y = x + v3(n.map(|v| v as f64)) * self.height(id, l, b, n) as f64;
            let y = y.to_array();
            (0..3).for_each(|a| b[POS + a][l] = y[a] as f32);
            return;
        }
        let i = pick(p, id, self.sys.bodies.len());
        let far = (self.sys.bodies[i].radius * b[SIZE][l]) as f64 + 1e-3;
        let up = near(self.walls, x, far, true);
        let up = up.map(|(d, n, k)| (d, n, k, n.to_array().map(|v| v as f32)));
        let on = up.filter(|(d, _, _, n)| *d <= self.height(id, l, b, *n) as f64 + 1e-3);
        let Some((d, n, k, nf)) = on else {
            // in the air it turns freely again, unless that would swing a corner into the surface
            let was = b[LAY][l];
            b[LAY][l] = (was - self.h).max(0.0);
            if up.is_some_and(|(d, _, _, n)| self.height(id, l, b, n) as f64 > d) {
                b[LAY][l] = was;
            }
            return;
        };
        let r = self.height(id, l, b, nf) as f64;
        let foot = x - n * d;
        let mut x = x + n * (r - d).max(0.0);
        let w = &self.walls[k];
        let q = w.b.inverse_transform_point(x - n * r);
        let wv = (w.b.transform_point(q) - w.a.transform_point(q)) / h;
        let v = get(b, VEL);
        let rel = v - wv;
        let vn = rel.dot(n);
        let g = V3::new(acc[0][l] as f64, acc[1][l] as f64, acc[2][l] as f64);
        let lies = -vn <= 2.0 * (g.dot(n).abs() * h).max(1e-3);
        let mut to = v;
        if vn < 0.0 {
            if !met && (!lies || matches!(p.hit, OnHit::Stick | OnHit::Die)) {
                out.hits += 1;
                if self.sys.wants[HIT] {
                    out.events[HIT].push(Event {
                        t: (lag + dt as f64) as f32,
                        pos: (x - n * r).to_array().map(|x| x as f32),
                        vel: v.to_array().map(|x| x as f32),
                        normal: nf,
                    });
                }
            }
            match p.hit {
                OnHit::Die => b[LIFE][l] = b[AGE][l].max(0.0).min(b[LIFE][l]),
                OnHit::Stick => {
                    *flag = STUCK | ((k as u32) << 2);
                    let c = w.b.inverse_transform_point(foot + n * SKIN).to_array();
                    (0..3).for_each(|a| b[HELD + a][l] = c[a] as f32);
                    let own = (w.b.rotation.inverse() * n).to_array();
                    b[UPL][l] = pack_dir(own.map(|x| x as f32)) as f32;
                    to = wv;
                }
                _ => {
                    let e = if p.hit == OnHit::Slide || lies {
                        0.0
                    } else {
                        (p.bounce as f64).max(w.bounce)
                    };
                    let mu = (p.friction as f64 * w.friction).sqrt();
                    let side = rel - n * vn;
                    let s = side.length();
                    let keep = (1.0 - mu * (1.0 + e) * -vn / s.max(1e-12)).max(0.0);
                    to = wv + side * keep - n * (vn * e);
                    if lies && s * keep < 5e-3 && self.can_rest && !w.moves && b[LAY][l] >= TOPPLE {
                        *flag = REST;
                        to = V3::ZERO;
                    }
                }
            }
        }
        b[UP][l] = pack_dir(nf) as f32;
        if lies && *flag & 3 != STUCK {
            // friction with the surface ends the spin
            b[TURN][l] -= b[SPIN][l] * dt;
            b[LAY][l] = (b[LAY][l] + self.h).min(TOPPLE);
            // it sinks as it topples
            x += n * (self.height(id, l, b, nf) as f64 - r);
        }
        let (x, v) = (x.to_array(), to.to_array());
        for a in 0..3 {
            b[POS + a][l] = x[a] as f32;
            b[VEL + a][l] = v[a] as f32;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn collide(
        &self,
        l: usize,
        b: &mut [[f32; W]; col::N],
        start: V3,
        lag: f64,
        dt: f32,
        acc: &Lanes<W>,
        driven: bool,
        flag: &mut u32,
        out: &mut Done,
    ) {
        let p = &self.sys.p;
        let h = self.h as f64;
        let end = V3::new(b[POS][l] as f64, b[POS + 1][l] as f64, b[POS + 2][l] as f64);
        let Some(mut c) = cast(self.walls, start, end, lag / h, h) else {
            return;
        };
        let v1 = V3::new(b[VEL][l] as f64, b[VEL + 1][l] as f64, b[VEL + 2][l] as f64);
        // the push during the step, drag included, as one constant acceleration that gives the step's end velocity
        let dt = dt as f64;
        let mean = (end - start) / dt;
        let (mut a, v0) = if driven {
            (V3::ZERO, v1)
        } else {
            ((v1 - mean) * 2.0 / dt, mean * 2.0 - v1)
        };
        let g = V3::new(acc[0][l] as f64, acc[1][l] as f64, acc[2][l] as f64);
        let (mut x, mut v, mut left, mut from) = (start, v0, dt, lag / h);
        for k in 0..HITS {
            let th = c.s * left;
            let hit = v + a * th;
            let mut rel = hit - c.v;
            let vn = rel.dot(c.n).min(0.0);
            let w = &self.walls[c.body];
            // slower than what gravity gives it back in two steps: it lies on the surface
            let lies = -vn <= 2.0 * (g.dot(c.n).abs() * h).max(1e-3);
            x = c.at + c.n * SKIN;
            if !lies || matches!(p.hit, OnHit::Stick | OnHit::Die) {
                out.hits += 1;
                if self.sys.wants[HIT] {
                    out.events[HIT].push(Event {
                        t: (from * h + th) as f32,
                        pos: x.to_array().map(|x| x as f32),
                        vel: hit.to_array().map(|x| x as f32),
                        normal: c.n.to_array().map(|x| x as f32),
                    });
                }
            }
            match p.hit {
                OnHit::Die => {
                    b[LIFE][l] = b[AGE][l].max(0.0).min(b[LIFE][l]);
                    v = hit;
                    break;
                }
                OnHit::Stick => {
                    *flag = STUCK | ((c.body as u32) << 2);
                    let up = |n: V3| pack_dir(n.to_array().map(|x| x as f32)) as f32;
                    (b[UP][l], b[UPL][l]) = (up(c.n), up(w.b.rotation.inverse() * c.n));
                    let q = c.local + (w.b.rotation.inverse() * c.n) * SKIN;
                    let q = q.to_array();
                    (0..3).for_each(|a| b[HELD + a][l] = q[a] as f32);
                    x = w.b.transform_point(V3::new(q[0], q[1], q[2]));
                    v = c.v;
                    break;
                }
                _ => {}
            }
            let e = if p.hit == OnHit::Slide || lies {
                0.0
            } else {
                (p.bounce as f64).max(w.bounce)
            };
            let mu = (p.friction as f64 * w.friction).sqrt();
            rel -= c.n * rel.dot(c.n);
            let s = rel.length();
            // friction of the impact
            rel *= (1.0 - mu * (1.0 + e) * -vn / s.max(1e-12)).max(0.0);
            left -= th;
            from = (from + th / h).min(1.0);
            if e == 0.0 {
                // stays on the surface for the rest of the step: the push along it, less friction
                let press = (-a.dot(c.n)).max(0.0);
                a += c.n * press;
                let s = rel.length();
                let along = a.length();
                if s > 1e-9 {
                    let slow = (mu * press * left).min(s + along * left);
                    rel -= rel * (slow / s).min(1.0);
                } else if along <= mu * press {
                    a = V3::ZERO;
                } else {
                    a *= 1.0 - mu * press / along;
                }
                if self.can_rest
                    && !w.moves
                    && self.sys.bodies.is_empty()
                    && rel.length() < 5e-3
                    && a.length() <= mu * press + 1e-9
                {
                    *flag = REST;
                    v = V3::ZERO;
                    break;
                }
            }
            v = c.v + rel + c.n * (-vn * e);
            let to = x + v * left + a * (0.5 * left * left);
            if left <= 1e-9 {
                break;
            }
            match cast(self.walls, x, to, from, h) {
                Some(n) if k + 1 < HITS => c = n,
                Some(_) => {
                    v = c.v;
                    break; // wedged: wait here
                }
                None => {
                    x = to;
                    v += a * left;
                    break;
                }
            }
        }
        let (x, v) = (x.to_array(), v.to_array());
        for a in 0..3 {
            b[POS + a][l] = x[a] as f32;
            b[VEL + a][l] = v[a] as f32;
        }
    }
}

/// Where and how fast something is born, world space.
#[derive(Clone, Copy)]
struct Birth {
    /// Seconds after the start of the step.
    t: f64,
    pos: V3,
    /// Speed it inherits.
    base: V3,
    /// Axes `vel` is written in (z = the surface's normal for hits).
    axes: Option<V3>,
    out: V3,
}

/// Particles of all systems and their emitters.
struct Run {
    soa: Vec<Soa>,
    /// Births so far: id of the next particle, fraction owed.
    next: Vec<u32>,
    owed: Vec<f64>,
    rep: Vec<ParticleReport>,
}

/// Direction `d` turned by up to `half` radians.
fn cone(d: V3, half: f64, u: f64, w: f64) -> V3 {
    if half <= 0.0 || d == V3::ZERO {
        return d;
    }
    let len = d.length();
    let z = d / len;
    let x = z.any_orthonormal_vector();
    let y = z.cross(x);
    let c = 1.0 - u * (1.0 - half.min(std::f64::consts::PI).cos());
    let s = (1.0 - c * c).max(0.0).sqrt();
    let a = w * std::f64::consts::TAU;
    (z * c + x * (s * a.cos()) + y * (s * a.sin())) * len
}

/// A random direction.
fn ball(u: f64, w: f64) -> V3 {
    let z = 1.0 - 2.0 * u;
    let r = (1.0 - z * z).max(0.0).sqrt();
    let a = w * std::f64::consts::TAU;
    V3::new(r * a.cos(), r * a.sin(), z)
}

fn mat_point(m: &Mat4, p: V3) -> V3 {
    v3(math::mat4_point(m, p.to_array()))
}

fn mat_dir(m: &Mat4, p: V3) -> V3 {
    let p = p.to_array();
    v3(std::array::from_fn(|i| {
        (0..3).map(|j| m[i][j] * p[j]).sum()
    }))
}

impl System {
    fn r(&self, id: u32, ch: u32) -> f64 {
        rand(self.p.seed, id, ch) as f64
    }

    /// Emitter point `id`: place and outward direction in the source's space.
    fn place(&self, id: u32) -> (V3, V3) {
        let r = |c: u32| self.r(id, 20 + c);
        let a = self.p.area.map(|v| v as f64);
        let any = || ball(r(6), r(7));
        match &self.p.from {
            Source::Line => (V3::new((r(0) - 0.5) * a[0], 0.0, 0.0), any()),
            Source::Box => {
                let p = V3::new(
                    (r(0) - 0.5) * a[0],
                    (r(1) - 0.5) * a[1],
                    (r(2) - 0.5) * a[2],
                );
                (p, p.normalize_or(V3::Z))
            }
            Source::Sphere => {
                let d = ball(r(0), r(1));
                (d * (a[0] * r(2).cbrt()), d)
            }
            Source::Disc => {
                let (s, c) = (r(0) * std::f64::consts::TAU).sin_cos();
                let d = V3::new(c, s, 0.0);
                (d * (a[0] * r(1).sqrt()), d)
            }
            Source::Mesh(_) | Source::Volume(_) | Source::Group(..) => {
                let Some(f) = &self.faces else {
                    return (V3::ZERO, V3::Z);
                };
                if let Some((s, lo, hi)) = &f.solid {
                    for k in 0..64 {
                        let q = |c: u32| self.r(id, 1000 + 3 * k + c);
                        let p = *lo + (*hi - *lo) * V3::new(q(0), q(1), q(2));
                        if s.contains_local_point(p) {
                            return (p, any());
                        }
                    }
                }
                if f.tris.is_empty() {
                    let k = ((r(0) * f.pts.len() as f64) as usize).min(f.pts.len() - 1);
                    return (f.pts[k], any());
                }
                let x = r(0) * f.cdf.last().copied().unwrap_or(0.0);
                let k = f.cdf.partition_point(|c| *c <= x).min(f.tris.len() - 1);
                let q = f.tris[k].map(|i| f.pts[i as usize]);
                let (s, t) = (r(1).sqrt(), r(2));
                let p = q[0] * (1.0 - s) + q[1] * (s * (1.0 - t)) + q[2] * (s * t);
                (p, (q[1] - q[0]).cross(q[2] - q[0]).normalize_or(V3::Z))
            }
            _ => (V3::ZERO, any()),
        }
    }

    /// The particle's columns. `m` = the host object's matrix.
    fn birth(&self, id: u32, b: &Birth, m: &Mat4) -> [f32; col::N] {
        let p = &self.p;
        let vel = v3(p.vel.map(|v| v as f64));
        let mut dir = match b.axes {
            Some(z) => {
                let x = if z.x.abs() < 0.9 { V3::X } else { V3::Y };
                let y = z.cross(x).normalize_or(V3::Y);
                y.cross(z) * vel.x + y * vel.y + z * vel.z
            }
            None => {
                // the object's axes without its scale
                let l = vel.length();
                mat_dir(m, vel).normalize_or(V3::ZERO) * l
            }
        };
        dir = cone(dir, p.spread as f64, self.r(id, 1), self.r(id, 2));
        let v = dir + b.out * lerp(p.speed, rand(p.seed, id, 3)) as f64 + b.base * p.inherit as f64;
        let mut o = [0.0f32; col::N];
        let (x, v) = (b.pos.to_array(), v.to_array());
        for a in 0..3 {
            o[POS + a] = x[a] as f32;
            o[BIRTH + a] = x[a] as f32;
            o[VEL + a] = v[a] as f32;
            o[COLOR + a] = 1.0;
        }
        if !p.color.is_empty() {
            let k = ((rand(p.seed, id, 13) * p.color.len() as f32) as usize).min(p.color.len() - 1);
            o[COLOR..COLOR + 3].copy_from_slice(&p.color[k]);
        }
        o[AGE] = -b.t as f32;
        o[LIFE] = lerp(p.life, rand(p.seed, id, 4));
        o[SPIN] = lerp(p.spin, rand(p.seed, id, 5));
        o[DRAG] = lerp(p.drag, rand(p.seed, id, 6));
        o[SIZE] = lerp(p.size, rand(p.seed, id, 10));
        o[GLOW] = lerp(p.glow, rand(p.seed, id, 11));
        o[OPACITY] = lerp(p.opacity, rand(p.seed, id, 12));
        o
    }
}

/// Run every system over the whole range, writing each frame to its sink. Returns one report per system.
#[allow(clippy::too_many_arguments)]
pub fn simulate(
    set: &Setup,
    pre: &Prepared,
    rigid: &Rigid,
    h: &Hier,
    names: &dyn Fn(&str) -> Option<Id>,
    drivers: &mut [Option<Box<dyn Driver>>],
    sinks: &mut [Sink],
    lamps: &mut [Gather],
) -> Result<Vec<ParticleReport>, PhysError> {
    let ns = pre.steps.max(1);
    let nf = set.frames();
    let step = 1.0 / (set.fps * ns as f64);
    let scale: HashMap<Id, (usize, [[f64; 3]; 3])> = set
        .bodies
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, (i, b.scale)))
        .collect();
    let sub = set.world.substeps.max(1) as f64;
    // world matrix `t` frames after the start; before it, everything stands still
    let world = |id: Id, t: f64| -> Mat4 {
        let t = t.max(0.0);
        h.world(id, set.start as f64 + t, &|i| {
            scale
                .get(&i)
                .map(|(b, s)| mat_of(&rigid.pose(*b, t * sub), s))
        })
    };
    let boxes: Vec<(V3, V3)> = rigid
        .shapes
        .iter()
        .map(|s| {
            s.iter().fold(
                (V3::splat(f64::MAX), V3::splat(f64::MIN)),
                |(lo, hi), (at, s)| {
                    let b = s.compute_aabb(at);
                    (lo.min(b.mins), hi.max(b.maxs))
                },
            )
        })
        .collect();
    let walls_at = |t: f64| -> Vec<Wall<'_>> {
        set.bodies
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let (a, z) = (
                    rigid.pose(i, t.max(0.0) * sub),
                    rigid.pose(i, (t + 1.0 / ns as f64).max(0.0) * sub),
                );
                let (mut lo, mut hi) = (V3::splat(f64::MAX), V3::splat(f64::MIN));
                for k in 0..8 {
                    let c = |m: usize, l: f64, h: f64| if k >> m & 1 == 1 { h } else { l };
                    let q = V3::new(
                        c(0, boxes[i].0.x, boxes[i].1.x),
                        c(1, boxes[i].0.y, boxes[i].1.y),
                        c(2, boxes[i].0.z, boxes[i].1.z),
                    );
                    for p in [a, z] {
                        let q = p.transform_point(q);
                        (lo, hi) = (lo.min(q), hi.max(q));
                    }
                }
                let moves = a.translation != z.translation || a.rotation != z.rotation;
                Wall {
                    a,
                    b: z,
                    lo: lo - V3::splat(1e-3),
                    hi: hi + V3::splat(1e-3),
                    moves,
                    shapes: &rigid.shapes[i],
                    bounce: b.body.bounce as f64,
                    friction: b.body.friction as f64,
                }
            })
            .collect()
    };
    let n = pre.systems.len();
    let mut run = Run {
        soa: (0..n).map(|_| Soa::default()).collect(),
        next: vec![0; n],
        owed: vec![0.0; n],
        rep: pre
            .systems
            .iter()
            .map(|s| ParticleReport {
                name: s.name.clone(),
                ..Default::default()
            })
            .collect(),
    };
    let collides =
        pre.systems.iter().any(|s| s.p.hit != OnHit::None) || drivers.iter().any(Option::is_some);
    let warm = pre
        .systems
        .iter()
        .map(|s| (s.p.warm as f64 / step).ceil() as i64)
        .max()
        .unwrap_or(0);
    // nothing born earlier than all lifetimes in a row can matter at the first frame
    let lives: f64 = pre.systems.iter().map(|s| s.p.life[1] as f64).sum();
    let warm = if drivers.iter().any(Option::is_some) {
        warm
    } else {
        warm.min(((lives + 1.0) / step).ceil() as i64)
    };
    let total = (nf as i64 - 1) * ns as i64;
    let w = set.world.wind;
    let speed = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt();
    // step -1 of the range only places what is born at the very start
    let since = -(warm as f64) * step;
    for k in -warm - 1..total {
        let first = k == -warm - 1;
        let k0 = if first { k + 1 } else { k };
        // frames and seconds from the first frame, at the start of the step
        let ft = k0 as f64 / ns as f64;
        let (t, dt) = (ft / set.fps, if first { 0.0 } else { step });
        let walls = if collides && !first {
            walls_at(ft)
        } else {
            vec![]
        };
        let mut events: Vec<[Vec<Event>; 3]> = (0..n).map(|_| Default::default()).collect();
        for &i in &pre.order {
            let sys = &pre.systems[i];
            let p = &sys.p;
            let own = -(p.warm as f64).min(-since);
            if t + dt < own - 1e-9 {
                continue;
            }
            let births = born(
                sys, pre, set, &mut run, i, &events, &world, ft, t, dt, step, first, since,
            );
            let m = world(sys.id, ft);
            let room = (p.max as usize).saturating_sub(run.soa[i].len());
            run.rep[i].dropped += births.len().saturating_sub(room);
            let births = &births[..births.len().min(room)];
            let id0 = run.next[i];
            let rows: Vec<[f32; col::N]> = births
                .par_iter()
                .enumerate()
                .with_min_len(FEW)
                .map(|(j, b)| sys.birth(id0 + j as u32, b, &m))
                .collect();
            rows.iter()
                .enumerate()
                .for_each(|(j, r)| run.soa[i].push(id0 + j as u32, r));
            run.next[i] += rows.len() as u32;
            run.rep[i].born += rows.len();
            if let Some(d) = &mut drivers[i] {
                let near = |x: [f32; 3], reach: f32| nearest(&walls, x, reach);
                let cx = DriveCx {
                    time: t,
                    dt,
                    frame: set.start as f64 + ft,
                    seed: p.seed,
                    object: &|name| names(name).map(|i| world(i, ft)),
                    nearest: &near,
                };
                let mut more = vec![];
                run.rep[i].bad += d.step(&cx, &mut run.soa[i], &mut more).map_err(|e| {
                    PhysError::new(
                        format!(
                            "particles '{}': code={}: {e}",
                            sys.name,
                            p.code.as_ref().map_or("", |c| &c.op)
                        ),
                        CODE_HINT,
                    )
                })?;
                let room = (p.max as usize).saturating_sub(run.soa[i].len());
                run.rep[i].dropped += more.len().saturating_sub(room);
                for r in more.iter().take(room) {
                    run.soa[i].push(run.next[i], r);
                    run.next[i] += 1;
                    run.rep[i].born += 1;
                }
            }
            if first {
                continue;
            }
            let flock = p
                .forces
                .iter()
                .find(|f| f.kind == ForceKind::Flock)
                .map(|f| Grid::new(&run.soa[i], f.radius));
            let cx = StepCx {
                sys,
                walls: &walls,
                h: dt as f32,
                t,
                fps: set.fps,
                g: set.world.gravity,
                wind: w,
                gust: (set.world.gust > 0.0 && speed > 0.0 && p.wind != 0.0 && p.drag[1] > 0.0)
                    .then_some(((speed * set.world.gust) as f64, set.world.seed)),
                at: p
                    .forces
                    .iter()
                    .map(|f| match f.to {
                        Some(o) => {
                            let m = world(o, ft + 0.5 / ns as f64);
                            std::array::from_fn(|a| m[a][3] as f32 + f.at[a])
                        }
                        None => f.at,
                    })
                    .collect(),
                flock,
                can_rest: p.forces.is_empty() && sys.state.outs.is_empty() && drivers[i].is_none(),
            };
            let few = run.soa[i].len() <= FEW;
            let slabs = run.soa[i].slabs();
            let go = |(j, mut s): (usize, Slab)| cx.run(j * TASK, &mut s);
            let done: Vec<Done> = if few {
                slabs.into_iter().enumerate().map(go).collect()
            } else {
                slabs.into_par_iter().enumerate().map(go).collect()
            };
            for d in done {
                run.rep[i].hits += d.hits;
                run.rep[i].bad += d.bad;
                for (all, e) in events[i].iter_mut().zip(d.events) {
                    all.extend(e);
                }
            }
            run.soa[i].compact();
            run.rep[i].peak = run.rep[i].peak.max(run.soa[i].len());
        }
        // `k0` steps done after this one: a whole frame?
        let at = if first { k0 } else { k + 1 };
        if at >= 0 && at % ns as i64 == 0 {
            let f = (at / ns as i64) as usize;
            let time = f as f64 / set.fps;
            for (i, s) in pre.systems.iter().enumerate() {
                let (o, bad) = looks(
                    s,
                    &run.soa[i],
                    time as f32,
                    set.fps as f32,
                    drivers[i].is_some(),
                );
                run.rep[i].bad += bad;
                run.rep[i].peak = run.rep[i].peak.max(run.soa[i].len());
                lamps[i].frame(&s.p, &o);
                sinks[i].frame(&o).map_err(|m| {
                    PhysError::new(
                        format!(
                            "particles '{}', frame {}: {m}",
                            s.name,
                            set.start + f as i32
                        ),
                        "lower rate=, life= or max=, or limit `physics frames=a..b`",
                    )
                })?;
            }
        }
    }
    for (r, s) in run.rep.iter_mut().zip(&run.soa) {
        r.alive = s.len();
        let sum: f64 = (0..s.len())
            .map(|i| {
                (0..3)
                    .map(|a| (s.f[VEL + a][i] as f64).powi(2))
                    .sum::<f64>()
                    .sqrt()
            })
            .sum();
        r.speed = sum / s.len().max(1) as f64;
    }
    Ok(run.rep)
}

/// Distance to the nearest body, direction from it (out of its surface) and which one it is, at the start or the end of
/// the step.
fn near(walls: &[Wall], p: V3, reach: f64, end: bool) -> Option<(f64, V3, usize)> {
    let mut best: Option<(f64, V3, usize)> = None;
    for (i, w) in walls.iter().enumerate() {
        let far = best.map_or(reach, |b| b.0.max(0.0));
        if (w.lo - p).max(p - w.hi).max(V3::ZERO).length() > far {
            continue;
        }
        let pose = if end { w.b } else { w.a };
        let o = pose.inverse_transform_point(p);
        for (at, s) in w.shapes {
            let q = at.inverse_transform_point(o);
            let r = s.project_local_point(q, false);
            let d = q - r.point;
            let l = if r.is_inside { -d.length() } else { d.length() };
            if l <= far && best.is_none_or(|b| l < b.0) {
                let n = pose.rotation * (at.rotation * d.normalize_or(V3::Z));
                best = Some((l, if r.is_inside { -n } else { n }, i));
            }
        }
    }
    best
}

/// [`near`] for drivers.
fn nearest(walls: &[Wall], x: [f32; 3], reach: f32) -> Option<(f32, [f32; 3])> {
    near(walls, v3(x.map(|v| v as f64)), reach as f64, false)
        .map(|(l, n, _)| (l as f32, n.to_array().map(|x| x as f32)))
}

/// Births of system `i` during the step.
#[allow(clippy::too_many_arguments)]
fn born(
    sys: &System,
    pre: &Prepared,
    set: &Setup,
    run: &mut Run,
    i: usize,
    events: &[[Vec<Event>; 3]],
    world: &dyn Fn(Id, f64) -> Mat4,
    ft: f64,
    t: f64,
    dt: f64,
    step: f64,
    first: bool,
    since: f64,
) -> Vec<Birth> {
    let p = &sys.p;
    let id0 = run.next[i];
    let f3 = |v: [f32; 3]| v3(v.map(|x| x as f64));
    if let Some(q) = sys.parent {
        let mut out: Vec<Birth> = vec![];
        let mut each = |e: &Event, n: usize, axes: bool| {
            for _ in 0..n {
                let id = id0 + out.len() as u32;
                let (x, d) = sys.place(id);
                let x = if matches!(p.from, Source::Point) || p.area == [1.0; 3] {
                    V3::ZERO
                } else {
                    x
                };
                let pos = f3(e.pos) + x;
                out.push(Birth {
                    t: (e.t as f64).min(dt),
                    pos,
                    base: f3(e.vel),
                    axes: axes.then(|| f3(e.normal)),
                    out: d,
                });
            }
        };
        let count = |id: usize| lerp(p.count, rand(p.seed, id as u32, 90)).round() as usize;
        let ev = &events[q];
        match p.from {
            Source::Each(_) => ev[EACH]
                .iter()
                .filter(|e| e.normal[0] as usize == i)
                .for_each(|e| each(e, 1, false)),
            Source::Birth(_) => {
                // the parent's newborns have a negative age before their first step; they are stepped by now
                let s = &run.soa[q];
                let from = run.owed[i] as u32;
                let a = s.id.partition_point(|x| *x < from);
                for j in a..s.len() {
                    let col3 = |c: usize| std::array::from_fn(|a| s.f[c + a][j]);
                    let e = Event {
                        t: (dt as f32 - s.f[AGE][j]).max(0.0),
                        pos: col3(BIRTH),
                        vel: col3(VEL),
                        normal: [0.0; 3],
                    };
                    each(&e, count(s.id[j] as usize), false);
                }
                run.owed[i] = run.next[q] as f64;
            }
            _ => {
                let k = if matches!(p.from, Source::Death(_)) {
                    DIED
                } else {
                    HIT
                };
                let base = run.rep[i].born;
                for (j, e) in ev[k].iter().enumerate() {
                    each(e, count(base.wrapping_add(j)), k == HIT);
                }
            }
        }
        let _ = pre;
        return out;
    }
    // times of the births in this step, seconds after its start
    let mut times: Vec<f64> = vec![];
    let begin = -(p.warm as f64).min(-since);
    let sec = |f: i32| (f - set.start) as f64 / set.fps;
    let (a, z) = p.frames.map_or((begin, f64::MAX), |f| {
        (if f[0] <= set.start { begin } else { sec(f[0]) }, sec(f[1]))
    });
    for (j, (f, n)) in p.burst.iter().enumerate() {
        let at = if *f == i32::MIN {
            begin.max(a)
        } else {
            sec(*f)
        };
        // a burst on a frame is there in that frame
        if (at > t + 1e-9 || first) && at <= t + dt + 1e-9 && at >= t - 1e-9 {
            let n = lerp(*n, rand(p.seed, j as u32, 91)).round() as usize;
            times.extend(std::iter::repeat_n(
                (at - t).clamp(0.0, dt),
                n.min(p.max as usize),
            ));
        }
    }
    let (s0, s1) = (t.max(a), (t + dt).min(z));
    if s1 > s0 && p.rate[1] > 0.0 {
        // one draw per frame
        let r = lerp(p.rate, rand(p.seed, (ft + 1e6).floor() as u32, 92)) as f64;
        // a constant rate counts from the start, so rounding never adds up
        let (n0, n1) = if p.rate[0] == p.rate[1] {
            let c = |x: f64| ((x - a) * r + 1e-6).floor();
            (c(s0), c(s1))
        } else {
            let o = run.owed[i];
            run.owed[i] = (o + (s1 - s0) * r).fract();
            (0.0, (o + (s1 - s0) * r).floor())
        };
        let n = (n1 - n0) as usize;
        let n = n.min(p.max as usize);
        for j in 1..=n {
            let x = if p.rate[0] == p.rate[1] {
                a + (n0 + j as f64) / r - t
            } else {
                s0 - t + (s1 - s0) * j as f64 / (n1 + 1.0)
            };
            times.push(x.clamp(0.0, dt));
        }
    }
    if times.is_empty() {
        return vec![];
    }
    let src = sys.faces.as_ref().map_or(sys.id, |f| f.of);
    let (m0, m1) = (world(src, ft), world(src, ft + step * set.fps));
    let still = m0 == m1;
    let hosts = sys.faces.is_some();
    times
        .par_iter()
        .enumerate()
        .with_min_len(FEW)
        .map(|(j, x)| {
            let (q, d) = sys.place(id0 + j as u32);
            let p0 = mat_point(&m0, q);
            let (pos, base) = if still {
                (p0, V3::ZERO)
            } else {
                let p1 = mat_point(&m1, q);
                (p0 + (p1 - p0) * (x / step), (p1 - p0) / step)
            };
            let out = mat_dir(&m0, d).normalize_or(V3::Z);
            let off = if hosts { out * SKIN } else { V3::ZERO };
            Birth {
                t: *x,
                pos: pos + off,
                base,
                axes: None,
                out,
            }
        })
        .collect()
}

/// Columns drawn at a frame.
fn looks(sys: &System, s: &Soa, time: f32, fps: f32, driven: bool) -> (FrameOut, usize) {
    let p = &sys.p;
    let want = Look::of(p);
    let n = s.len();
    type Part = ([Vec<f32>; 2], [Vec<u32>; 2], usize);
    let parts: Vec<Part> = (0..n.div_ceil(TASK))
        .into_par_iter()
        .with_min_len(FEW / TASK)
        .map(|t| {
            let (a, z) = (t * TASK, n.min((t + 1) * TASK));
            let mut o: Part = Default::default();
            let mut regs = sys.looks.regs::<W>();
            let mut vs = Box::new([[[0.0f32; W]; 3]; NV]);
            for at in (a..z).step_by(W) {
                let m = (z - at).min(W);
                let mut id = [0u32; W];
                id[..m].copy_from_slice(&s.id[at..at + m]);
                let get = |c: usize| {
                    let mut v = [0.0f32; W];
                    v[..m].copy_from_slice(&s.f[c][at..at + m]);
                    v
                };
                let age = get(AGE).map(|v| v.max(0.0));
                let mut l = born_looks(p, &id, &age);
                if driven {
                    l.size = get(SIZE);
                    l.color = [get(COLOR), get(COLOR + 1), get(COLOR + 2)];
                    l.glow = get(GLOW);
                    l.opacity = get(OPACITY);
                }
                let life = get(LIFE);
                if let Some([c, r, 0.0]) = p.flip {
                    (0..W).for_each(|i| l.cell[i] = age[i] / life[i].max(1e-6) * c * r);
                }
                if p.fade != [0.0; 2] {
                    for i in 0..m {
                        let u = age[i] / life[i].max(1e-6);
                        let ramp = |x: f32, w: f32| {
                            if w > 0.0 {
                                (x / w).clamp(0.0, 1.0)
                            } else {
                                1.0
                            }
                        };
                        l.opacity[i] *= ramp(u, p.fade[0]) * ramp(1.0 - u, p.fade[1]);
                    }
                }
                if !sys.looks.outs.is_empty() {
                    let mut b = [[0.0f32; W]; col::N];
                    for c in [
                        POS,
                        POS + 1,
                        POS + 2,
                        VEL,
                        VEL + 1,
                        VEL + 2,
                        LIFE,
                        SPIN,
                        BIRTH,
                        BIRTH + 1,
                        BIRTH + 2,
                    ] {
                        b[c] = get(c);
                    }
                    vars(p, &id, &b, &age, time, fps, &l, &mut vs);
                    sys.looks.run(&vs[..], &mut regs);
                    for (k, q) in sys.looks.outs.iter().enumerate() {
                        let v = sys.looks.out(&regs, k);
                        let mut put = |dst: &mut [f32; W], v: &[f32; W]| {
                            for i in 0..m {
                                let x = match q.assign {
                                    Assign::Set => v[i],
                                    Assign::Add => dst[i] + v[i],
                                    Assign::Mul => dst[i] * v[i],
                                };
                                if x.is_finite() {
                                    dst[i] = x;
                                } else {
                                    o.2 += 1;
                                }
                            }
                        };
                        match q.target {
                            4 => put(&mut l.size, &v[0]),
                            5 => l.color.iter_mut().zip(&v).for_each(|(d, v)| put(d, v)),
                            6 => put(&mut l.glow, &v[0]),
                            7 => put(&mut l.opacity, &v[0]),
                            _ => put(&mut l.cell, &v[0]),
                        }
                    }
                }
                for i in 0..m {
                    o.0[0].push(l.size[i].clamp(0.0, 1e6));
                    o.1[0].push(pack_rgb([l.color[0][i], l.color[1][i], l.color[2][i]]));
                    o.1[1].push(pack_look(l.opacity[i], l.glow[i]));
                    if want.cell {
                        o.0[1].push(l.cell[i]);
                    }
                }
            }
            o
        })
        .collect();
    let mut f = FrameOut {
        id: s.id.clone(),
        pos: std::array::from_fn(|a| s.f[POS + a].clone()),
        vel: want
            .vel
            .then(|| std::array::from_fn(|a| s.f[VEL + a].clone())),
        turn: want.turn.then(|| s.f[TURN].clone()),
        lay: (want.lay && s.f[LAY].iter().any(|v| *v > 0.0)).then(|| {
            let both = s.f[LAY].iter().zip(&s.f[UP]);
            both.map(|(t, u)| pack_lay(*u as u32, t / TOPPLE)).collect()
        }),
        ..Default::default()
    };
    let mut bad = 0;
    for (a, b, n) in parts {
        let ([size, cell], [rgb, look]) = (a, b);
        f.size.extend(size);
        f.cell.extend(cell);
        f.rgb.extend(rgb);
        f.look.extend(look);
        bad += n;
    }
    (f, bad)
}

/// Part of the key: bump it when results change.
const VERSION: u64 = 5;

/// Simulate or read the bakes of all systems, and put an object for each into `out`.
pub(crate) fn lower(
    s: &Scene,
    host: &mut Host,
    set: &Setup,
    phys: &str,
    rigid: Option<Rigid>,
    out: &mut Scene,
    rep: &mut crate::Report,
) -> Result<(Vec<crate::cloud::Cloud>, f64), PhysError> {
    use crate::cloud::*;
    let is_sys = |i: Id| {
        s.object(i)
            .and_then(|o| o.phys.as_ref())
            .is_some_and(|p| p.particles.is_some())
    };
    let mut pre = prepare(s, host, &is_sys)?;
    let h = Hier::new(s, &host.tracks, host.sample);
    for y in pre.systems.iter_mut().filter(|y| Look::of(&y.p).lay) {
        for i in &y.p.inst {
            let Some(ObjKind::Mesh(mi)) = s.object(*i).map(|o| &o.kind) else {
                continue;
            };
            let Some(m) = s.meshes.iter().find(|m| m.id == mi.mesh) else {
                continue;
            };
            let d = (host.mesh)(m)
                .map_err(|e| PhysError::new(e, "check the mesh reference of inst="))?;
            let shape = shape_of(&h.world(*i, set.start as f64, &|_| None));
            let pts = d.prims.iter().flat_map(|p| p.positions.iter().copied());
            y.bodies.push(Body::new(pts, &shape));
        }
    }
    let mut k = Hash::default();
    k.u64(VERSION);
    k.text(phys);
    pre.digest(set, &h, &mut k);
    for b in pre.systems.iter().flat_map(|y| &y.bodies) {
        k.u64(b.points.len() as u64);
        b.points
            .iter()
            .flatten()
            .for_each(|v| k.u64(v.to_bits() as u64));
    }
    let mut drivers: Vec<Option<Box<dyn Driver>>> = vec![];
    for s in &pre.systems {
        drivers.push(match &s.p.code {
            None => None,
            Some(c) => {
                let bad = |e: String| {
                    PhysError::new(
                        format!("particles '{}': code={}: {e}", s.name, c.op),
                        CODE_HINT,
                    )
                };
                let load = LOADER
                    .get()
                    .ok_or(bad("this program has no plugins".into()))?;
                let info = DriveInfo {
                    seed: s.p.seed,
                    fps: set.fps,
                    dt: 1.0 / (set.fps * pre.steps.max(1) as f64),
                    max: s.p.max,
                };
                let (d, id) = load(&host.dir, c, &info).map_err(bad)?;
                k.text(&id);
                Some(d)
            }
        });
    }
    let key = k.hex();
    let path = |i: usize| {
        host.cache
            .as_ref()
            .map(|d| d.join(format!("{key}-{i}.prt")))
    };
    let n = pre.systems.len();
    let mut ms = 0.0;
    let open = |i: usize| -> Option<(Data, (ParticleReport, Lamps))> {
        let (d, r) = Data::open(&path(i)?)?;
        Some((d, serde_json::from_slice(&r).ok()?)).filter(|x| x.0.frames() == set.frames())
    };
    let hit: Option<Vec<_>> = if host.fresh {
        None
    } else {
        (0..n).map(open).collect()
    };
    let done = match hit {
        Some(d) => d,
        None => {
            let t = std::time::Instant::now();
            let rigid = rigid.unwrap_or_else(|| crate::rigid::simulate(set).0);
            let io = |e: std::io::Error| {
                PhysError::new(
                    format!("cannot write the particle bake: {e}"),
                    "check the folder's permissions and free space",
                )
            };
            // a bake that cannot be written still renders, from memory
            let mut sinks = vec![];
            for i in 0..n {
                sinks.push(
                    Sink::new(path(i).as_deref())
                        .or_else(|e| {
                            eprintln!("note: particle bake not cached: {e}");
                            Sink::new(None)
                        })
                        .map_err(io)?,
                );
            }
            let names = |n: &str| s.find(kiln_ir::Kind::Object, n);
            let mut lamps: Vec<Gather> = (0..n).map(|_| Gather::default()).collect();
            let reps = simulate(
                set,
                &pre,
                &rigid,
                &h,
                &names,
                &mut drivers,
                &mut sinks,
                &mut lamps,
            )?;
            let lamps = lamps
                .into_iter()
                .zip(&pre.systems)
                .map(|(g, s)| g.done(&s.p));
            let mut d = vec![];
            for (s, r) in sinks.into_iter().zip(reps.into_iter().zip(lamps)) {
                let js = serde_json::to_vec(&r).unwrap_or_default();
                // the report as the cache returns it (JSON may move the last bit of a float)
                let r = serde_json::from_slice(&js).unwrap_or(r);
                d.push((s.done(&js).map_err(io)?, r));
            }
            if let Some(d) = &host.cache {
                prune(d, &key);
            }
            ms = t.elapsed().as_secs_f64() * 1e3;
            d
        }
    };
    let mut clouds = vec![];
    for (sys, (data, (mut r, lamps))) in pre.systems.iter().zip(done) {
        r.lights = shine(s, sys, &lamps, set, out);
        if r.dropped > 0 {
            rep.notes.push(format!(
                "particles '{}': {} births skipped, {} alive is the most (max=)",
                r.name, r.dropped, sys.p.max
            ));
        }
        if r.bad > 0 {
            rep.notes.push(format!(
                "particles '{}': {} rule results were not finite numbers and were ignored",
                r.name, r.bad
            ));
        }
        let n = r.lights;
        let lit = n > 0;
        rep.particles.push(r);
        clouds.push(crate::cloud::Cloud {
            lit,
            lamps: (0..n).map(|k| format!("{}.light{k}", sys.name)).collect(),
            ..place(s, sys, data, set, &h, host.puff.as_deref(), out)
        });
    }
    Ok((clouds, ms))
}

/// Add the lights of a glowing system: `<name>.light0`, ... with baked place, power and colour.
fn shine(s: &Scene, sys: &System, l: &Lamps, set: &Setup, out: &mut Scene) -> usize {
    use kiln_ir::*;
    let n = l.frames.iter().map(Vec::len).max().unwrap_or(0);
    let shown = s.object(sys.id).is_none_or(|o| o.visible);
    if n == 0 || !shown {
        return 0;
    }
    let times: Vec<f32> = (0..l.frames.len())
        .map(|f| (set.start + f as i32) as f32)
        .collect();
    let mut tracks = vec![];
    for k in 0..n {
        let id = out.alloc_id();
        let mut o = Object::new(id, &format!("{}.light{k}", sys.name));
        let mut light = Light::new(LightKind::Point);
        light.radius = l.radius;
        let first = l.frames[0][k];
        light.power = first[3];
        light.color = [first[4], first[5], first[6]];
        o.xf.pos = [first[0], first[1], first[2]];
        o.kind = ObjKind::Light(light);
        out.objects.push(o);
        // a dark light keeps the colour it had
        let mut c = [1.0; 3];
        let hues: Vec<f32> = (l.frames.iter())
            .flat_map(|f| {
                if f[k][3] > 0.0 {
                    c = [f[k][4], f[k][5], f[k][6]];
                }
                c
            })
            .collect();
        let of = |a: std::ops::Range<usize>| {
            l.frames
                .iter()
                .flat_map(|f| f[k][a.clone()].to_vec())
                .collect()
        };
        for (prop, values) in [
            (Prop::Pos, of(0..3)),
            (Prop::Power, of(3..4)),
            (Prop::Color, hues),
        ] {
            tracks.push(Track {
                target: id,
                prop,
                interp: Interp::Linear,
                times: times.clone(),
                values,
            });
        }
    }
    crate::bake::add_tracks(out, tracks);
    n
}

/// Add the object (or, for `inst`, one object per source) that stands for a system.
fn place(
    s: &Scene,
    sys: &System,
    data: crate::cloud::Data,
    set: &Setup,
    h: &Hier,
    puff: Option<&str>,
    out: &mut Scene,
) -> crate::cloud::Cloud {
    use kiln_ir::*;
    let p = &sys.p;
    let o = s
        .object(sys.id)
        .cloned()
        .unwrap_or_else(|| Object::new(sys.id, &sys.name));
    let free = |out: &Scene, want: String, kind: Kind| {
        let mut n = want;
        while out.find(kind, &n).is_some() {
            n.push('_');
        }
        n
    };
    let add = |out: &mut Scene, name: String, kind: ObjKind, mats: Vec<Id>| -> Id {
        let id = out.alloc_id();
        let mut q = Object::new(id, &free(out, name, Kind::Object));
        q.kind = kind;
        q.mats = mats;
        (q.visible, q.shadow, q.camera) = (o.visible, o.shadow, o.camera);
        out.objects.push(q);
        id
    };
    let inst = |mesh: Id| {
        ObjKind::Mesh(MeshInst {
            mesh,
            skin: None,
            morph: vec![],
            outline: None,
        })
    };
    let (mut protos, mut shapes) = (vec![], vec![]);
    let puff = puff.filter(|_| crate::cloud::plain(p));
    let mut stands = sys.id;
    if p.draw == Draw::Inst {
        for (k, i) in p.inst.iter().enumerate() {
            let Some(src) = s.object(*i) else { continue };
            let ObjKind::Mesh(mi) = &src.kind else {
                continue;
            };
            shapes.push(crate::cloud::shape_of(&h.world(
                *i,
                set.start as f64,
                &|_| None,
            )));
            protos.push(add(
                out,
                format!("{}.{k}", sys.name),
                inst(mi.mesh),
                src.mats.clone(),
            ));
        }
        stands = protos.first().copied().unwrap_or(stands);
    } else {
        // the system's own copy of the material, blended
        let id = out.alloc_id();
        let mut m = match p.mat.and_then(|m| s.material(m)) {
            Some(m) => m.clone(),
            None => {
                let mut m = Material::new(id, "white");
                (m.base, m.rough, m.specular, m.metal) = ([1.0; 4], 1.0, 0.0, 0.0);
                m
            }
        };
        m.id = id;
        m.name = free(out, format!("{}.{}", sys.name, m.name), Kind::Material);
        m.cull = false;
        if let Some(f) = puff {
            m.tex.push(Tex {
                slot: TexSlot::Base,
                src: AssetRef::parse(f),
                uv: 0,
                xf: None,
                wrap: Wrap::default(),
                filter: Filter::default(),
            });
        }
        if !(p.draw == Draw::Card && m.alpha == AlphaMode::Mask) {
            m.alpha = AlphaMode::Blend;
        }
        out.materials.push(m);
        // a speck that every exporter accepts; renderers replace it
        let e = 1e-6;
        let prim = PrimData {
            positions: vec![[0.0; 3], [e, 0.0, 0.0], [0.0, e, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uv0: vec![[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        let mesh = out.alloc_id();
        let name = free(out, format!("{}.particles", sys.name), Kind::Mesh);
        out.meshes.push(Mesh {
            id: mesh,
            name,
            src: MeshSrc::Inline(Box::new(MeshData { prims: vec![prim] })),
            mats: vec![id],
            targets: vec![],
            extras: Extras::new(),
        });
        stands = add(out, format!("{}.particles", sys.name), inst(mesh), vec![]);
    }
    crate::cloud::Cloud {
        host: stands,
        name: sys.name.clone(),
        p: std::sync::Arc::new(p.clone()),
        protos,
        shapes,
        bodies: sys.bodies.clone(),
        lit: false,
        lamps: vec![],
        puff: puff.is_some(),
        start: set.start,
        fps: set.fps as f32,
        data: std::sync::Arc::new(data),
    }
}

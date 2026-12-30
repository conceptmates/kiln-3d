//! Scene -> simulation inputs: world-space shapes in body frames, sampled motion, settings.
use crate::cache::Hash;
use crate::mesh::ClothMesh;
use crate::{Host, PhysError};
use kiln_ir::math::{self, Mat4};
use kiln_ir::phys::*;
use kiln_ir::{Id, MeshData, MeshSrc, ObjKind, Prim, Prop, Scene, Track};
use rapier3d_f64::prelude::{Pose, Rotation, SharedShape, TriMeshFlags, Vector};
use std::collections::HashMap;

pub type V3 = Vector;

/// Collision geometry in the body's frame, before it becomes a parry shape (this is what gets hashed).
#[derive(Clone, Debug)]
pub enum Geo {
    Box {
        at: Pose,
        half: V3,
    },
    Sphere {
        at: V3,
        r: f64,
    },
    Capsule {
        a: V3,
        b: V3,
        r: f64,
    },
    /// Axis = local Z of `at`.
    Cylinder {
        at: Pose,
        half: f64,
        r: f64,
    },
    Hull {
        pts: Vec<V3>,
    },
    /// `parts`: cut into convex pieces (active bodies).
    Mesh {
        pts: Vec<V3>,
        tris: Vec<[u32; 3]>,
        closed: bool,
        parts: bool,
    },
}

pub struct BodySet {
    pub id: Id,
    pub name: String,
    pub body: Body,
    pub geo: Vec<Geo>,
    /// First simulated frame index (into the range) of an active body; the range length for the others.
    pub release: usize,
    /// World pose at the start frame.
    pub at: Pose,
    /// Kinematic poses per substep from the start frame (empty = stays at `at`). Active bodies: until release.
    pub path: Vec<Pose>,
    /// The part of the world matrix a rigid pose does not carry (scale), row-major.
    pub scale: [[f64; 3]; 3],
}

pub struct JointSet {
    pub joint: Joint,
    pub a: usize,
    /// `None` = the world.
    pub b: Option<usize>,
    /// World-space anchors at the start frame.
    pub at: V3,
    pub at2: V3,
}

/// What a pinned vertex follows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Follow {
    /// The cloth object.
    Own,
    Obj(Id),
}

pub struct ClothSet {
    pub id: Id,
    pub name: String,
    pub cloth: Cloth,
    pub mesh: ClothMesh,
    /// World positions of the simulated points at the start frame.
    pub x: Vec<V3>,
    pub pins: Vec<(u32, Follow)>,
    /// Frame index it is let go; until then it stays as it is.
    pub release: usize,
}

pub struct SoftSet {
    /// Its mesh, as a cloth without cloth's own values.
    pub base: ClothSet,
    pub body: Body,
    /// Frame index it is let go.
    pub release: usize,
}

/// Everything a simulation reads.
pub struct Setup {
    pub fps: f64,
    pub start: i32,
    pub end: i32,
    pub world: Physics,
    pub bodies: Vec<BodySet>,
    pub joints: Vec<JointSet>,
    pub cloths: Vec<ClothSet>,
    pub softs: Vec<SoftSet>,
    pub notes: Vec<String>,
    pub worn: Vec<crate::worn::WornSet>,
    pub figures: Vec<std::sync::Arc<crate::worn::Figure>>,
}

/// Cloth on a skeleton: it lies on the body that the bones move ([`crate::worn`]).
pub fn worn(o: &kiln_ir::Object) -> bool {
    o.armature.is_some() && o.phys.as_ref().is_some_and(|p| p.cloth.is_some())
}

pub fn vec(p: [f64; 3]) -> V3 {
    V3::new(p[0], p[1], p[2])
}

pub fn pose_of(t: [f64; 3], q: [f64; 4]) -> Pose {
    let r = Rotation::from_xyzw(q[0], q[1], q[2], q[3]).normalize();
    Pose::from_parts(vec(t), r)
}

/// `pose * scale` as a matrix.
pub fn mat_of(p: &Pose, l: &[[f64; 3]; 3]) -> Mat4 {
    let q = p.rotation;
    let r = math::quat_to_mat3([q.x, q.y, q.z, q.w]);
    let t = p.translation;
    let mut m = math::IDENTITY;
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = (0..3).map(|k| r[i][k] * l[k][j]).sum();
        }
        m[i][3] = [t.x, t.y, t.z][i];
    }
    m
}

/// A world matrix as a rigid pose and the rest of it (scale, shear).
pub fn split(m: &Mat4) -> (Pose, [[f64; 3]; 3]) {
    let (t, q, _) = math::mat4_decompose(m);
    let q = math::quat_normalize(q);
    let r = math::quat_to_mat3(q);
    let l =
        std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| r[k][i] * m[k][j]).sum()));
    (pose_of(t, q), l)
}

/// The scene's hierarchy with its animation, before physics.
pub struct Hier<'a> {
    s: &'a Scene,
    ix: HashMap<Id, usize>,
    tracks: HashMap<Id, Vec<&'a Track>>,
    sample: &'a dyn Fn(&Track, f32) -> Vec<f32>,
}

impl<'a> Hier<'a> {
    pub fn new(
        s: &'a Scene,
        tracks: &'a [Track],
        sample: &'a dyn Fn(&Track, f32) -> Vec<f32>,
    ) -> Hier<'a> {
        let mut m: HashMap<Id, Vec<&Track>> = HashMap::new();
        for t in tracks {
            if matches!(t.prop, Prop::Pos | Prop::Rot | Prop::Quat | Prop::Scale)
                && !t.times.is_empty()
            {
                m.entry(t.target).or_default().push(t);
            }
        }
        Hier {
            s,
            ix: s
                .objects
                .iter()
                .enumerate()
                .map(|(i, o)| (o.id, i))
                .collect(),
            tracks: m,
            sample,
        }
    }

    fn local(&self, id: Id, f: f64) -> Mat4 {
        let o = &self.s.objects[self.ix[&id]];
        let d = |v: &[f32]| [v[0] as f64, v[1] as f64, v[2] as f64];
        let (mut t, mut q, mut sc) = (
            d(&o.xf.pos),
            math::euler_to_quat(d(&o.xf.rot)),
            d(&o.xf.scale),
        );
        for tr in self.tracks.get(&id).into_iter().flatten() {
            let v = (self.sample)(tr, f as f32);
            match tr.prop {
                Prop::Pos => t = d(&v),
                Prop::Rot => q = math::euler_to_quat(d(&v)),
                Prop::Quat => {
                    q = math::quat_normalize([v[0] as f64, v[1] as f64, v[2] as f64, v[3] as f64])
                }
                _ => sc = d(&v),
            }
        }
        math::trs_to_mat4(t, q, sc)
    }

    /// World matrix at frame `f`; `over` replaces the world matrix of simulated bodies.
    pub fn world(&self, id: Id, f: f64, over: &dyn Fn(Id) -> Option<Mat4>) -> Mat4 {
        if let Some(m) = over(id) {
            return m;
        }
        let l = self.local(id, f);
        match self.s.objects[self.ix[&id]].parent {
            Some(p) if self.ix.contains_key(&p) => math::mat4_mul(&self.world(p, f, over), &l),
            _ => l,
        }
    }

    /// The object or an ancestor has motion tracks or is in `moving`.
    pub fn moves(&self, id: Id, moving: &dyn Fn(Id) -> bool) -> bool {
        let mut at = Some(id);
        while let Some(i) = at {
            if self.tracks.contains_key(&i) || moving(i) {
                return true;
            }
            at = self.ix.get(&i).and_then(|k| self.s.objects[*k].parent);
        }
        false
    }
}

impl Setup {
    pub fn frames(&self) -> usize {
        (self.end - self.start + 1).max(1) as usize
    }

    /// Active bodies with their index in `bodies`, in [`crate::Motion::bodies`] order.
    pub fn actives(&self) -> impl Iterator<Item = (usize, &BodySet)> {
        self.bodies
            .iter()
            .enumerate()
            .filter(|b| b.1.body.kind == BodyKind::Active)
    }

    /// Feed everything that decides the result to the key.
    pub fn digest(&self, h: &mut Hash) {
        let js = |h: &mut Hash, v: String| h.text(&v);
        h.f64s(&[self.fps, self.start as f64, self.end as f64]);
        js(h, serde_json::to_string(&self.world).unwrap_or_default());
        let pose = |h: &mut Hash, p: &Pose| {
            h.f64s(&p.translation.to_array());
            h.f64s(&p.rotation.to_array());
        };
        h.u64(self.bodies.len() as u64);
        for b in &self.bodies {
            h.text(&b.name);
            js(h, serde_json::to_string(&b.body).unwrap_or_default());
            pose(h, &b.at);
            h.u64(b.release as u64);
            h.u64(b.path.len() as u64);
            b.path.iter().for_each(|p| pose(h, p));
            h.u64(b.geo.len() as u64);
            for g in &b.geo {
                let pts = |h: &mut Hash, p: &[V3]| {
                    h.u64(p.len() as u64);
                    p.iter().for_each(|v| h.f64s(&v.to_array()));
                };
                match g {
                    Geo::Box { at, half } => {
                        h.u64(1);
                        pose(h, at);
                        h.f64s(&half.to_array());
                    }
                    Geo::Sphere { at, r } => {
                        h.u64(2);
                        h.f64s(&[at.x, at.y, at.z, *r]);
                    }
                    Geo::Capsule { a, b, r } => {
                        h.u64(3);
                        h.f64s(&[a.x, a.y, a.z, b.x, b.y, b.z, *r]);
                    }
                    Geo::Cylinder { at, half, r } => {
                        h.u64(4);
                        pose(h, at);
                        h.f64s(&[*half, *r]);
                    }
                    Geo::Hull { pts: p } => {
                        h.u64(5);
                        pts(h, p);
                    }
                    Geo::Mesh {
                        pts: p,
                        tris,
                        closed,
                        parts,
                    } => {
                        h.u64(6 + *closed as u64 + 2 * *parts as u64);
                        pts(h, p);
                        tris.iter().flatten().for_each(|i| h.u64(*i as u64));
                    }
                }
            }
        }
        h.u64(self.joints.len() as u64);
        for j in &self.joints {
            let mut k = j.joint.clone();
            k.to = None;
            js(h, serde_json::to_string(&k).unwrap_or_default());
            h.u64(j.a as u64);
            h.u64(j.b.map_or(u64::MAX, |b| b as u64));
            h.f64s(&j.at.to_array());
            h.f64s(&j.at2.to_array());
        }
        h.u64(self.cloths.len() as u64);
        // a scene without soft bodies keeps the key it had
        for s in &self.softs {
            h.text("soft");
            js(h, serde_json::to_string(&s.body).unwrap_or_default());
            h.u64(s.release as u64);
        }
        for c in self.cloths.iter().chain(self.softs.iter().map(|s| &s.base)) {
            h.u64(c.release as u64);
            h.text(&c.name);
            js(h, serde_json::to_string(&c.cloth).unwrap_or_default());
            h.u64(c.x.len() as u64);
            c.x.iter().for_each(|v| h.f64s(&v.to_array()));
            c.mesh.tris.iter().flatten().for_each(|i| h.u64(*i as u64));
            c.mesh.of.iter().for_each(|i| h.u64(*i as u64));
            for (i, f) in &c.pins {
                h.u64(*i as u64);
                h.u64(matches!(f, Follow::Obj(_)) as u64);
            }
            // the motion of the cloth object and of the objects its pins follow
            c.mesh
                .motion
                .iter()
                .for_each(|m| h.f64s(m.iter().flatten()));
        }
        // a scene without clothes keeps the key it had
        if self.worn.is_empty() {
            return;
        }
        h.text("worn");
        self.figures.iter().for_each(|f| f.digest(h));
        for w in &self.worn {
            h.text(&w.base.name);
            js(h, serde_json::to_string(&w.base.cloth).unwrap_or_default());
            h.u64(w.figure as u64);
            w.piece.digest(h);
            let motion = &w.base.mesh.motion;
            motion.iter().for_each(|m| h.f64s(m.iter().flatten()));
        }
    }
}

/// Mesh data of every object in the subtree of `id` that has no body or cloth of its own.
fn collect(s: &Scene, id: Id, root: bool, out: &mut Vec<Id>) {
    let Some(o) = s.object(id) else { return };
    if !root
        && o.phys
            .as_ref()
            .is_some_and(|p| p.body.is_some() || p.cloth.is_some())
    {
        return;
    }
    if matches!(o.kind, ObjKind::Mesh(_)) && (o.visible || root) {
        out.push(id);
    }
    for c in s.objects.iter().filter(|c| c.parent == Some(id)) {
        collect(s, c.id, false, out);
    }
}

/// Triangles of mesh data, all primitives together.
pub fn soup(d: &MeshData) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
    let (mut p, mut t) = (vec![], vec![]);
    for pr in d.prims.iter().filter(|p| p.mode == 4) {
        let b = p.len() as u32;
        p.extend(&pr.positions);
        if pr.indices.is_empty() {
            t.extend(
                (0..pr.positions.len() as u32 / 3)
                    .map(|i| [b + 3 * i, b + 3 * i + 1, b + 3 * i + 2]),
            );
        } else {
            t.extend(
                pr.indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|c| c.map(|i| b + i)),
            );
        }
    }
    (p, t)
}

/// Weld equal points (1 µm grid) and drop degenerate triangles; `closed` = every edge has two opposite faces and the
/// volume is positive.
pub fn weld(p: &[V3], t: &[[u32; 3]]) -> (Vec<V3>, Vec<[u32; 3]>, bool) {
    let mut ix: HashMap<[i64; 3], u32> = HashMap::new();
    let mut pts = vec![];
    let map: Vec<u32> = p
        .iter()
        .map(|v| {
            *ix.entry(v.to_array().map(|x| (x * 1e6).round() as i64))
                .or_insert_with(|| {
                    pts.push(*v);
                    pts.len() as u32 - 1
                })
        })
        .collect();
    let tris: Vec<[u32; 3]> = t
        .iter()
        .map(|t| t.map(|i| map[i as usize]))
        .filter(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0])
        .collect();
    let mut e: HashMap<(u32, u32), i32> = HashMap::new();
    let mut vol = 0.0;
    for t in &tris {
        for k in 0..3 {
            *e.entry((t[k], t[(k + 1) % 3])).or_default() += 1;
        }
        let q = t.map(|i| pts[i as usize]);
        vol += q[0].dot(q[1].cross(q[2]));
    }
    let closed = vol > 0.0
        && e.iter()
            .all(|(k, n)| *n == 1 && e.get(&(k.1, k.0)) == Some(&1));
    (pts, tris, closed)
}

fn is_diag(l: &[[f64; 3]; 3]) -> bool {
    let m = l.iter().flatten().fold(0f64, |a, b| a.max(b.abs()));
    (0..3).all(|i| (0..3).all(|j| i == j || l[i][j].abs() <= 1e-4 * m))
}

/// Exact shape of a primitive under `rel` (object -> body frame), if it has one.
fn prim_geo(p: &Prim, rel: &Mat4) -> Option<Geo> {
    let (at, l) = split(rel);
    if !is_diag(&l) {
        return None;
    }
    let s = [l[0][0].abs(), l[1][1].abs(), l[2][2].abs()];
    let same = |a: f64, b: f64| (a - b).abs() <= 1e-3 * a.max(b);
    match *p {
        Prim::Cube { size } => Some(Geo::Box {
            at,
            half: vec(s.map(|x| x * size as f64 / 2.0)),
        }),
        Prim::Sphere { r, .. } | Prim::Ico { r, .. } if same(s[0], s[1]) && same(s[1], s[2]) => {
            Some(Geo::Sphere {
                at: at.translation,
                r: r as f64 * s[0],
            })
        }
        Prim::Cylinder { r, depth, .. } if same(s[0], s[1]) => Some(Geo::Cylinder {
            at,
            half: depth as f64 / 2.0 * s[2],
            r: r as f64 * s[0],
        }),
        _ => None,
    }
}

/// Fit a simple shape round points.
fn fit(shape: BodyShape, p: &[V3]) -> Geo {
    let lo = p.iter().fold(V3::splat(f64::MAX), |a, b| a.min(*b));
    let hi = p.iter().fold(V3::splat(f64::MIN), |a, b| a.max(*b));
    let (c, h) = ((lo + hi) / 2.0, ((hi - lo) / 2.0).max(V3::splat(5e-4)));
    let ha = h.to_array();
    // reach from the centre line along axis `a`
    let round = |a: usize| {
        p.iter()
            .map(|v| {
                let mut d = (*v - c).to_array();
                d[a] = 0.0;
                vec(d).length()
            })
            .fold(0.0, f64::max)
    };
    let axis = |a: usize| [V3::X, V3::Y, V3::Z][a];
    let longest = (0..3).fold(2, |m, i| if ha[i] > ha[m] * 1.001 { i } else { m });
    match shape {
        BodyShape::Sphere => Geo::Sphere {
            at: c,
            r: p.iter().map(|v| (*v - c).length()).fold(0.0, f64::max),
        },
        BodyShape::Capsule => {
            let r = round(longest);
            let d = axis(longest) * (ha[longest] - r).max(0.0);
            Geo::Capsule {
                a: c - d,
                b: c + d,
                r,
            }
        }
        BodyShape::Cylinder => {
            // the axis that gives the smallest cylinder
            let vol = |a: usize| round(a).powi(2) * ha[a];
            let a = (0..3).fold(2, |m, i| if vol(i) < vol(m) * 0.999 { i } else { m });
            Geo::Cylinder {
                at: Pose::from_parts(c, Rotation::from_rotation_arc(V3::Z, axis(a))),
                half: ha[a],
                r: round(a),
            }
        }
        _ => Geo::Box {
            at: Pose::from_translation(c),
            half: h,
        },
    }
}

fn hull(p: Vec<V3>) -> Geo {
    if SharedShape::convex_hull(&p).is_some_and(|s| s.mass_properties(1.0).mass() > 1e-12) {
        Geo::Hull { pts: p }
    } else {
        fit(BodyShape::Box, &p) // flat or degenerate
    }
}

/// A mug, a bowl, a ring, a table: less than half of its hull is there. A hull would close what is open.
fn hollow(pts: &[V3], tris: &[[u32; 3]], hull: &[V3]) -> bool {
    let six = |t: &[u32; 3]| {
        let q = t.map(|i| pts[i as usize]);
        q[0].dot(q[1].cross(q[2]))
    };
    let own = tris.iter().map(six).sum::<f64>() / 6.0;
    SharedShape::convex_hull(hull).is_some_and(|s| own < 0.5 * s.mass_properties(1.0).mass())
}

impl Geo {
    /// The parry shape with its pose in the body frame.
    pub fn shape(&self) -> (Pose, SharedShape) {
        let id = Pose::identity();
        match self {
            Geo::Box { at, half } => (*at, SharedShape::cuboid(half.x, half.y, half.z)),
            Geo::Sphere { at, r } => (Pose::from_translation(*at), SharedShape::ball(*r)),
            Geo::Capsule { a, b, r } => (id, SharedShape::capsule(*a, *b, *r)),
            Geo::Cylinder { at, half, r } => (
                // parry cylinders stand along Y
                *at * Pose::from_rotation(Rotation::from_rotation_arc(V3::Y, V3::Z)),
                SharedShape::cylinder(*half, *r),
            ),
            Geo::Hull { pts } => (
                id,
                SharedShape::convex_hull(pts).unwrap_or_else(|| SharedShape::ball(1e-3)),
            ),
            Geo::Mesh {
                pts,
                tris,
                parts: true,
                ..
            } => (id, SharedShape::convex_decomposition(pts, tris)),
            Geo::Mesh {
                pts, tris, closed, ..
            } => {
                let f = if *closed {
                    TriMeshFlags::ORIENTED | TriMeshFlags::FIX_INTERNAL_EDGES
                } else {
                    TriMeshFlags::FIX_INTERNAL_EDGES_TWO_SIDED
                };
                let s = SharedShape::trimesh_with_flags(pts.clone(), tris.clone(), f)
                    .or_else(|_| SharedShape::trimesh(pts.clone(), tris.clone()))
                    .unwrap_or_else(|_| SharedShape::ball(1e-3));
                (id, s)
            }
        }
    }

    /// Name for reports.
    pub fn name(&self) -> &'static str {
        match self {
            Geo::Box { .. } => "box",
            Geo::Sphere { .. } => "sphere",
            Geo::Capsule { .. } => "capsule",
            Geo::Cylinder { .. } => "cylinder",
            Geo::Hull { .. } => "hull",
            Geo::Mesh { parts: true, .. } => "parts",
            Geo::Mesh { .. } => "mesh",
        }
    }
}

fn body_geo(
    s: &Scene,
    host: &mut Host,
    id: Id,
    b: &Body,
    inv: &Mat4,
    world: &dyn Fn(Id) -> Mat4,
) -> Result<Vec<Geo>, PhysError> {
    let mut ids = vec![];
    collect(s, id, true, &mut ids);
    let name = &s.object(id).map(|o| o.name.clone()).unwrap_or_default();
    let (mut geo, mut all) = (vec![], vec![]);
    for i in ids {
        let Some(ObjKind::Mesh(mi)) = s.object(i).map(|o| &o.kind) else {
            continue;
        };
        let Some(m) = s.mesh(mi.mesh) else { continue };
        let rel = math::mat4_mul(inv, &world(i));
        if b.shape == BodyShape::Auto {
            if let MeshSrc::Prim(p) = &m.src {
                if let Some(g) = prim_geo(p, &rel) {
                    geo.push(g);
                    continue;
                }
            }
        }
        let d = (host.mesh)(m).map_err(|e| {
            PhysError::new(format!("body '{name}': {e}"), "check the mesh reference")
        })?;
        let (p, t) = soup(&d);
        let p: Vec<V3> = p
            .iter()
            .map(|v| vec(math::mat4_point(&rel, v.map(|x| x as f64))))
            .collect();
        if p.is_empty() {
            continue;
        }
        let active = b.kind == BodyKind::Active;
        match b.shape {
            BodyShape::Hull => geo.push(hull(p)),
            BodyShape::Auto if active => {
                let (pts, tris, closed) = weld(&p, &t);
                geo.push(match hull(p) {
                    Geo::Hull { pts: h } if closed && hollow(&pts, &tris, &h) => Geo::Mesh {
                        pts,
                        tris,
                        closed,
                        parts: true,
                    },
                    g => g,
                });
            }
            BodyShape::Auto | BodyShape::Mesh => {
                let (pts, tris, closed) = weld(&p, &t);
                if tris.is_empty() {
                    continue;
                }
                geo.push(Geo::Mesh {
                    pts,
                    tris,
                    closed,
                    parts: active,
                });
            }
            _ => all.extend(p),
        }
    }
    if !all.is_empty() {
        geo.push(fit(b.shape, &all));
    }
    if geo.is_empty() {
        return Err(PhysError::new(
            format!("body '{name}' has no visible mesh, itself or below it"),
            "put the body line on an obj with mesh=, or on the parent of one",
        ));
    }
    Ok(geo)
}

/// Seconds a cloth has to settle before the film when `physics frames=` is not there.
pub const SETTLE: f32 = 1.5;

/// First and last simulated frame: `physics frames=`, or the film, and [`SETTLE`] before it when a cloth has to hang or
/// lie already: one with a pin, and any cloth of a single picture. In a film a cloth without a pin falls: that is the shot.
pub fn span(s: &Scene) -> [i32; 2] {
    let film = [s.timeline.start, s.timeline.end];
    let still = film[0] == film[1];
    // clothes come into the film as they hang ([`crate::worn`])
    let settles = |o: &kiln_ir::Object| {
        let c = o.phys.as_ref().and_then(|p| p.cloth.as_ref());
        !worn(o) && c.is_some_and(|c| still || !c.pin.is_empty())
    };
    match s.physics.as_ref().and_then(|p| p.frames) {
        Some(f) => f,
        None if s.objects.iter().any(settles) => {
            [film[0] - (SETTLE * s.timeline.fps).ceil() as i32, film[1]]
        }
        None => film,
    }
}

/// Which cloth settles before the film and which one falls in it, and how to get the other.
fn cloth_notes(s: &Scene, [start, end]: [i32; 2]) -> Vec<String> {
    let film = [s.timeline.start, s.timeline.end];
    if s.physics.as_ref().is_some_and(|p| p.frames.is_some()) {
        return vec![];
    }
    let still = film[0] == film[1];
    let cloths = s
        .objects
        .iter()
        .filter(|o| !worn(o))
        .filter_map(|o| Some((o, o.phys.as_ref()?.cloth.as_ref()?)));
    let (early, falls): (Vec<_>, Vec<_>) = cloths.partition(|(_, c)| still || !c.pin.is_empty());
    let names = |v: &[(&kiln_ir::Object, &kiln_ir::phys::Cloth)]| {
        let n: Vec<&str> = v.iter().map(|x| x.0.name.as_str()).collect();
        n.join(", ")
    };
    let mut out = vec![];
    if !early.is_empty() {
        out.push(format!(
            "cloth {}: settles from frame {start}, before the film (`physics frames={}..{end}`: starts with it)",
            names(&early),
            film[0]
        ));
    }
    if !falls.is_empty() {
        let before = film[0] - (SETTLE * s.timeline.fps).ceil() as i32;
        out.push(format!(
            "cloth {}: falls from frame {}, no pin (`physics frames={before}..{end}`: lies there already)",
            names(&falls),
            film[0]
        ));
    }
    out
}

/// Lowest and highest corner of the visible meshes of `id` and of what hangs on it.
fn reach(s: &Scene, host: &mut Host, id: Id, world: &dyn Fn(Id) -> Mat4) -> Option<[V3; 2]> {
    let mut ids = vec![];
    collect(s, id, true, &mut ids);
    let mut r: Option<[V3; 2]> = None;
    for i in ids {
        let Some(ObjKind::Mesh(mi)) = s.object(i).map(|o| &o.kind) else {
            continue;
        };
        // a mesh that cannot be read is told where it is needed
        let Some(d) = s.mesh(mi.mesh).and_then(|m| (host.mesh)(m).ok()) else {
            continue;
        };
        let w = world(i);
        for p in d.prims.iter().flat_map(|p| &p.positions) {
            let q = vec(math::mat4_point(&w, p.map(f64::from)));
            let [lo, hi] = r.unwrap_or([q, q]);
            r = Some([lo.min(q), hi.max(q)]);
        }
    }
    r
}

/// The largest flat thing under something that falls, when no body lies under it: what it was meant to land on.
fn ground(
    s: &Scene,
    host: &mut Host,
    h: &Hier,
    at0: &dyn Fn(Id) -> Mat4,
    down: f64,
) -> Option<(Id, String)> {
    let kind = |o: &kiln_ir::Object| Some(o.phys.as_ref()?.body.as_ref()?.kind);
    let falls = |o: &&kiln_ir::Object| {
        let loose = |p: &kiln_ir::phys::Phys| p.cloth.as_ref().is_some_and(|c| c.pin.is_empty());
        kind(o).is_some_and(|k| k.falls()) || !worn(o) && o.phys.as_deref().is_some_and(loose)
    };
    if down >= 0.0 {
        return None;
    }
    let mut fallers = vec![];
    for o in s.objects.iter().filter(falls) {
        fallers.extend(reach(s, host, o.id, at0).map(|r| (o, r)));
    }
    let under = |top: &[V3; 2], b: &[V3; 2]| {
        let c = (top[0] + top[1]) / 2.0;
        b[0].x <= c.x && c.x <= b[1].x && b[0].y <= c.y && c.y <= b[1].y && b[0].z < top[0].z
    };
    for o in &s.objects {
        if fallers.is_empty() {
            return None;
        }
        if kind(o).is_some_and(|k| !k.falls()) {
            if let Some(b) = reach(s, host, o.id, at0) {
                fallers.retain(|f| !under(&f.1, &b));
            }
        }
    }
    let mut best: Option<(f64, Id, String)> = None;
    for o in &s.objects {
        let plain = o.phys.is_none() && o.armature.is_none() && o.parent_bone.is_none();
        let still = plain && o.cons.is_empty() && o.rig.is_empty() && !h.moves(o.id, &|_| false);
        if !still || fallers.is_empty() || !o.visible || !matches!(o.kind, ObjKind::Mesh(_)) {
            continue;
        }
        let Some(b) = reach(s, host, o.id, at0) else {
            continue;
        };
        let e = b[1] - b[0];
        // flat, and not above the foot of what falls (which may stand in it by a little)
        let flat = e.z <= 0.1 * e.x.min(e.y);
        let on = |f: &&(&kiln_ir::Object, [V3; 2])| {
            under(&f.1, &b) && b[1].z <= f.1[0].z + 0.1 * (f.1[1].z - f.1[0].z)
        };
        let area = e.x * e.y;
        if flat && best.as_ref().is_none_or(|x| area > x.0) {
            if let Some((f, _)) = fallers.iter().find(on) {
                let note = format!(
                    "{0} holds {1} up: the largest flat thing below it, and no body is there (`body {0} passive` to set its friction)",
                    o.name, f.name
                );
                best = Some((area, o.id, note));
            }
        }
    }
    best.map(|(_, id, note)| (id, note))
}

/// Cloths without a pin that meet no body: nothing is below them, or a thing on their way lets them through.
fn loose(
    s: &Scene,
    host: &mut Host,
    at0: &dyn Fn(Id) -> Mat4,
    world: &Physics,
    floor: Option<Id>,
) -> Vec<String> {
    let blown = world.wind.iter().any(|w| *w != 0.0);
    let free = |o: &&kiln_ir::Object| {
        let c = o.phys.as_ref().and_then(|p| p.cloth.as_ref());
        !worn(o) && c.is_some_and(|c| c.pin.is_empty())
    };
    let mut out = vec![];
    if world.gravity[2] >= 0.0 {
        return out;
    }
    // held by a body: itself, or what it hangs on
    let solid = |o: &kiln_ir::Object| {
        let mut at = Some(o);
        for _ in 0..64 {
            let Some(o) = at else { return false };
            if Some(o.id) == floor || o.phys.as_ref().is_some_and(|p| p.body.is_some()) {
                return true;
            }
            at = o.parent.and_then(|p| s.object(p));
        }
        false
    };
    for o in s.objects.iter().filter(free) {
        let Some(top) = reach(s, host, o.id, at0) else {
            continue;
        };
        let c = (top[0] + top[1]) / 2.0;
        let (mut held, mut open) = (None::<f64>, None::<(f64, &str)>);
        for b in &s.objects {
            let mesh = matches!(b.kind, ObjKind::Mesh(_)) && b.visible && b.id != o.id;
            if !mesh || b.phys.as_ref().is_some_and(|p| p.cloth.is_some()) {
                continue;
            }
            let Some([lo, hi]) = reach(s, host, b.id, at0) else {
                continue;
            };
            let under = lo.x <= c.x && c.x <= hi.x && lo.y <= c.y && c.y <= hi.y && lo.z < top[0].z;
            if under && solid(b) {
                held = Some(held.map_or(hi.z, |z| z.max(hi.z)));
            } else if under && open.is_none_or(|x| hi.z > x.0) {
                open = Some((hi.z, &b.name));
            }
        }
        // above a floor only what stands clear on it and below the cloth: no room around both
        let foot = top[0].z + 0.1 * (top[1].z - top[0].z) + 1e-3;
        let meets = open.filter(|x| held.is_none_or(|z| x.0 > z + 0.02 && x.0 <= foot));
        match (meets, held) {
            (Some((_, n)), _) => out.push(format!(
                "! cloth {} falls through {n}, no body is there: `body {n} passive shape=mesh`",
                o.name
            )),
            (None, None) if !blown => {
                // on a sheet that lies flat every point is a top one
                let e = top[1] - top[0];
                let pin = if e.z > 0.1 * e.x.max(e.y) {
                    "top"
                } else {
                    "corners"
                };
                out.push(format!(
                    "! cloth {0} has no pin and no body below, it falls out of the picture: `cloth {0} pin={pin}`",
                    o.name
                ));
            }
            _ => {}
        }
    }
    out
}

/// Read everything the simulation needs out of the scene.
pub fn prepare(s: &Scene, host: &mut Host) -> Result<Setup, PhysError> {
    let world = s.physics.clone().unwrap_or_default();
    let [start, end] = span(s);
    // things without start= fall when the film begins, also when a cloth settles before it
    let begin = if world.frames.is_some() {
        start
    } else {
        s.timeline.start
    };
    let fps = (s.timeline.fps as f64).max(1e-3);
    let tracks = std::mem::take(&mut host.tracks);
    let sample = host.sample;
    let h = Hier::new(s, &tracks, sample);
    let none = |_: Id| None;
    let at0 = |id: Id| h.world(id, start as f64, &none);
    let mut set = Setup {
        fps,
        start,
        end: end.max(start),
        world,
        bodies: vec![],
        joints: vec![],
        cloths: vec![],
        softs: vec![],
        notes: vec![],
        worn: vec![],
        figures: host.figures.clone(),
    };
    let nf = set.frames();
    let ns = set.world.substeps.max(1) as usize;
    let mut out = Ok(());
    set.notes.extend(cloth_notes(s, [start, end]));
    let floor = ground(s, host, &h, &at0, f64::from(set.world.gravity[2]));
    set.notes.extend(loose(
        s,
        host,
        &at0,
        &set.world,
        floor.as_ref().map(|f| f.0),
    ));
    let own = floor.as_ref().map(|(_, note)| {
        set.notes.push(note.clone());
        kiln_ir::phys::Phys {
            body: Some(Body {
                kind: BodyKind::Passive,
                ..Default::default()
            }),
            ..Default::default()
        }
    });
    for o in &s.objects {
        let floor = own
            .as_ref()
            .filter(|_| floor.as_ref().is_some_and(|f| f.0 == o.id));
        let Some(p) = o.phys.as_deref().or(floor) else {
            continue;
        };
        if worn(o) && p.body.is_none() {
            continue;
        }
        if o.armature.is_some()
            || o.parent_bone.is_some()
            || !o.cons.is_empty()
            || !o.rig.is_empty()
        {
            out = Err(PhysError::new(
                format!(
                    "'{}' has physics and a rig (armature, bone or constraint)",
                    o.name
                ),
                "put physics on objects a rig does not move (cloth on an obj with armature= is worn: it goes with the body)",
            ));
            break;
        }
        let Some(b) = p.body.as_ref().filter(|b| b.kind != BodyKind::Soft) else {
            continue;
        };
        let m = at0(o.id);
        let (at, scale) = split(&m);
        if b.kind == BodyKind::Active && !is_diag(&scale) {
            out = Err(PhysError::new(
                format!("active body '{}' is sheared (a rotated child of a non-uniformly scaled parent)", o.name),
                "scale the object itself instead of its parent",
            ));
            break;
        }
        let rigid = mat_of(&at, &[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let inv = math::mat4_affine_inverse(&rigid).unwrap_or(math::IDENTITY);
        let geo = match body_geo(s, host, o.id, b, &inv, &at0) {
            Ok(g) => g,
            Err(e) => {
                out = Err(e);
                break;
            }
        };
        let moves = h.moves(o.id, &|_| false);
        let release = match b.kind {
            BodyKind::Active => (b.start.unwrap_or(begin) - start).clamp(0, nf as i32) as usize,
            _ => nf,
        };
        let mut path = vec![];
        if b.kind != BodyKind::Passive && moves {
            // one substep past the release, for the velocity there
            let n = if b.kind == BodyKind::Active {
                release
            } else {
                nf - 1
            };
            path = (0..=n * ns)
                .map(|k| split(&h.world(o.id, start as f64 + k as f64 / ns as f64, &none)).0)
                .collect();
        }
        if b.kind == BodyKind::Passive && moves {
            set.notes.push(format!(
                "passive body '{}' has motion tracks: it collides at its first pose (use animated)",
                o.name
            ));
        }
        set.bodies.push(BodySet {
            id: o.id,
            name: o.name.clone(),
            body: b.clone(),
            geo,
            release,
            at,
            path,
            scale,
        });
    }
    if out.is_ok() {
        let ix: HashMap<Id, usize> = set
            .bodies
            .iter()
            .enumerate()
            .map(|(i, b)| (b.id, i))
            .collect();
        for o in &s.objects {
            for j in o.phys.iter().flat_map(|p| &p.joints) {
                let Some(&a) = ix.get(&o.id) else { continue };
                let b = j.to.and_then(|t| ix.get(&t).copied());
                let f = |v: [f32; 3]| vec(v.map(|x| x as f64));
                let at = j.at.map_or(set.bodies[a].at.translation, f);
                let at2 = j
                    .at2
                    .map(f)
                    .unwrap_or(b.map_or(at, |b| set.bodies[b].at.translation));
                set.joints.push(JointSet {
                    joint: j.clone(),
                    a,
                    b,
                    at,
                    at2,
                });
            }
        }
        out = crate::mesh::prepare(s, host, &h, &mut set)
            .and_then(|()| crate::worn::prepare(s, host, &h, &mut set));
    }
    host.tracks = tracks;
    out.map(|()| set)
}

//! What the camera sees, measured once and shared by every rule: placed mesh objects with their share of the
//! frame (a small grid of primary rays over the most prominent objects), the subject, and how much light each
//! lamp and the world bring to the visible points (shadow rays included).
use kiln_ir::math::{self, Mat4};
use kiln_ir::*;
use kiln_oracle::bvh::{cross, dot, sub, V3};
use kiln_oracle::geo::{inverse, xdir, xform};
use kiln_oracle::{Aabb, Anim, CamView, Geo, Inst, MeshCache, RayOpts};
use std::collections::HashMap;
use std::f32::consts::PI;
use std::sync::Arc;

/// Primary ray grid.
const GRID: (usize, usize) = (28, 16);
/// Most objects traced: the largest on screen, plus the largest in the world (walls, ceilings, ground).
const TRACED: (usize, usize) = (400, 32);
/// Of those, how many may be heavy (over [`HEAVY`] triangles).
const MOST_HEAVY: usize = 48;
const HEAVY: usize = 5_000;
/// Meshes over this many triangles are boxes to the rays (a first check must not wait for a huge BVH).
const MAX_TRIS: usize = 400_000;

pub fn len(v: V3) -> f32 {
    dot(v, v).sqrt()
}
pub fn unit(v: V3) -> V3 {
    let l = len(v).max(1e-9);
    v.map(|x| x / l)
}
pub fn add(a: V3, b: V3, k: f32) -> V3 {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}
pub fn lum(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}
/// Position of a matrix.
pub fn at(m: &Mat4) -> V3 {
    [m[0][3] as f32, m[1][3] as f32, m[2][3] as f32]
}

/// A visible mesh object.
#[derive(Clone, Debug)]
pub struct Ob {
    /// Index in `Scene::objects`.
    pub i: usize,
    pub m: Mat4,
    /// World bounds (from the mesh's local box, so never too small).
    pub bb: Aabb,
    /// Screen rectangle, 0..1, clipped (`None` = out of view).
    pub rect: Option<[f32; 4]>,
    /// A sheet: under 3 % as thick as it is wide, however it is turned.
    pub flat: bool,
    /// Camera distance of the box centre, m.
    pub dist: f32,
    /// Share of the frame the camera sees it on (0..1).
    pub seen: f32,
    /// Mean distance of what the camera sees of it, m (`dist` when no ray met it).
    pub near: f32,
    /// It, or something above it, is keyed or simulated.
    pub moves: bool,
    pub mats: Arc<[usize]>,
    /// Index in `Scene::meshes`.
    pub mesh: usize,
    pub skinned: bool,
}

/// One lamp at the check frame.
#[derive(Clone, Debug)]
pub struct Lamp {
    pub i: usize,
    pub kind: LightKind,
    pub pos: V3,
    /// Direction the lamp points (sun, spot, area).
    pub fwd: V3,
    pub rgb: [f32; 3],
    /// Its power in the scene's units, for a keyed one the strongest of the film: what it is meant to give.
    pub power: f32,
    /// Of a sun of the real sky (`sky=true`): the power it has at this hour for each 1 that its line says; 1 for others.
    pub times: f32,
    /// Share of [`Lamp::power`] it has at the check frame.
    pub now: f32,
    /// Mean brightness a white surface gets from it over the visible points (1 = scene linear 1), at full `power`.
    pub level: f32,
    /// Unit direction from the subject to the lamp.
    pub dir: V3,
    /// Can its line be edited: no parent, no keys.
    pub free: bool,
}

/// The thing the picture is about.
#[derive(Clone, Debug)]
pub struct Subject {
    pub obs: Vec<usize>,
    pub bb: Aabb,
}

/// An HDRI, the picture a scene stands in or its real sky, as far as light rules need it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sky {
    /// Mean radiance without the sun.
    pub mean: f32,
    /// Unit direction to the brightest spot and the light it brings (as [`Lamp::level`]); `None` = no sun.
    pub sun: Option<(V3, f32)>,
}

pub struct View<'a> {
    pub s: &'a Scene,
    pub anim: &'a Anim,
    pub frame: i32,
    pub cam: Option<CamView>,
    pub idx: HashMap<Id, usize>,
    pub midx: HashMap<Id, usize>,
    /// World matrix per object of the scene.
    pub world: Vec<Mat4>,
    /// Object or an ancestor keyed / simulated, per object of the scene.
    pub moving: Vec<bool>,
    pub obs: Vec<Ob>,
    /// The traced objects as an oracle scene; `geo_ob[i]` = index into `obs`.
    pub geo: Geo,
    pub geo_ob: Vec<usize>,
    /// Triangles of each of them, those too heavy to trace too.
    pub tris: Vec<usize>,
    pub subject: Option<Subject>,
    pub lamps: Vec<Lamp>,
    /// Per object of the scene: share of the frame of all that hangs on it, itself too.
    pub carries: Vec<f32>,
    /// Mean brightness a white surface gets from the world over the visible points, what blocks the sky included
    /// (`None` = its picture is not readable).
    pub world_level: Option<f32>,
    /// Share of the sky the visible points look at (outdoors about 1, in a room near 0).
    pub open: f32,
    pub sky: Option<Sky>,
    /// Per visible point, the level of each lamp (same order as `lamps`) at its full power.
    pub points: Vec<Vec<f32>>,
}

/// Local matrix of object `i` at `frame`.
fn local(s: &Scene, anim: &Anim, i: usize, frame: f32) -> Mat4 {
    let o = &s.objects[i];
    let Some(ts) = anim.tracks.get(&o.id) else {
        return o.xf.matrix();
    };
    let f = |v: &[f32]| [v[0] as f64, v[1] as f64, v[2] as f64];
    let (mut t, mut q, mut sc) = (
        f(&o.xf.pos),
        math::euler_to_quat(f(&o.xf.rot)),
        f(&o.xf.scale),
    );
    for tr in ts {
        let v = kiln_io::extras::sample(tr, frame);
        match tr.prop {
            Prop::Pos if v.len() >= 3 => t = f(&v),
            Prop::Rot if v.len() >= 3 => q = math::euler_to_quat(f(&v)),
            Prop::Quat if v.len() >= 4 => {
                q = math::quat_normalize([v[0] as f64, v[1] as f64, v[2] as f64, v[3] as f64])
            }
            Prop::Scale if v.len() >= 3 => sc = f(&v),
            _ => {}
        }
    }
    math::trs_to_mat4(t, q, sc)
}

/// World matrix of one object at `frame`.
pub fn pose_at(s: &Scene, anim: &Anim, idx: &HashMap<Id, usize>, i: usize, frame: f32) -> Mat4 {
    let mut m = local(s, anim, i, frame);
    let mut k = i;
    for _ in 0..1000 {
        match s.objects[k].parent.and_then(|p| idx.get(&p)) {
            Some(&p) => k = p,
            None => break,
        }
        m = math::mat4_mul(&local(s, anim, k, frame), &m);
    }
    m
}

/// World matrices of all objects at `frame` by index (parents first or not).
pub fn pose(s: &Scene, anim: &Anim, idx: &HashMap<Id, usize>, frame: f32) -> Vec<Mat4> {
    let mut world: Vec<Option<Mat4>> = vec![None; s.objects.len()];
    let mut chain = vec![];
    for i in 0..s.objects.len() {
        let mut k = i;
        chain.clear();
        let mut base = None;
        while world[k].is_none() && chain.len() < 1000 {
            chain.push(k);
            match s.objects[k].parent.and_then(|p| idx.get(&p)) {
                Some(&p) => k = p,
                None => break,
            }
            base = world[k];
        }
        let mut m = base;
        for &c in chain.iter().rev() {
            let l = local(s, anim, c, frame);
            let w = match m {
                Some(p) => math::mat4_mul(&p, &l),
                None => l,
            };
            world[c] = Some(w);
            m = Some(w);
        }
    }
    world
        .into_iter()
        .map(|m| m.unwrap_or(math::IDENTITY))
        .collect()
}

/// Local bounds of a mesh without loading its triangles when the file states them.
fn local_bb(m: &Mesh, cache: &mut MeshCache, boxes: &mut HashMap<String, Aabb>) -> Aabb {
    let key = match &m.src {
        MeshSrc::Ref(r) => r.to_string(),
        MeshSrc::Prim(p) => format!("{p:?}"),
        MeshSrc::Inline(d) => {
            let mut b = Aabb::EMPTY;
            d.prims
                .iter()
                .flat_map(|p| &p.positions)
                .for_each(|p| b.grow(*p));
            return b;
        }
    };
    if let Some(b) = boxes.get(&key) {
        return *b;
    }
    let b = match &m.src {
        MeshSrc::Ref(r) => kiln_io::load::mesh_bounds(&mut cache.assets, r)
            .ok()
            .flatten()
            .map(|b| Aabb {
                min: b[0],
                max: b[1],
            })
            .unwrap_or(Aabb::EMPTY),
        _ => cache.get(m).map(|g| g.bb).unwrap_or(Aabb::EMPTY),
    };
    boxes.insert(key, b);
    b
}

/// Bounds of a transformed box (box centre and half sides through the matrix).
fn moved_box(bb: &Aabb, m: &Mat4) -> Aabb {
    let side = |r: usize, s: f64| {
        let row = &m[r];
        let c: f64 = (0..3)
            .map(|k| row[k] * (bb.min[k] as f64 + bb.max[k] as f64) * 0.5)
            .sum();
        let h: f64 = (0..3)
            .map(|k| row[k].abs() * (bb.max[k] as f64 - bb.min[k] as f64) * 0.5)
            .sum();
        (row[3] + c + s * h) as f32
    };
    Aabb {
        min: [0, 1, 2].map(|r| side(r, -1.0)),
        max: [0, 1, 2].map(|r| side(r, 1.0)),
    }
}

/// Screen rectangle of a world box, clipped to the frame.
fn rect(cam: &CamView, bb: &Aabb) -> Option<[f32; 4]> {
    let c = xform(&cam.inv, bb.center());
    let h = bb.size().map(|x| x * 0.5);
    let far = len(h);
    if -c[2] + far <= 1e-6 {
        return None;
    }
    if -c[2] - far <= 1e-6 {
        // it may cross the camera plane: the rays decide what is seen of it
        return Some([0.0, 0.0, 1.0, 1.0]);
    }
    let half = cam.half.map(|x| x as f32);
    let reach = |a: usize, d: f32| if cam.ortho { half[a] } else { half[a] * d };
    let inv = |r: usize, k: usize| cam.inv[r][k] as f32 * h[k];
    // out of the frame by its bounding sphere (sides lean by at most the diagonal of the half angles)
    let slack = 1.0 + if cam.ortho { 0.0 } else { half[0].max(half[1]) };
    if (0..2).any(|a| c[a].abs() - far * slack > reach(a, -c[2])) {
        return None;
    }
    let mut r = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for k in 0..8 {
        let sg = [0, 1, 2].map(|a| if k >> a & 1 == 1 { 1.0 } else { -1.0 });
        let p = [0, 1, 2].map(|a| c[a] + sg[0] * inv(a, 0) + sg[1] * inv(a, 1) + sg[2] * inv(a, 2));
        let d = -p[2];
        let (u, v) = (
            (p[0] / reach(0, d) + 1.0) * 0.5,
            (1.0 - p[1] / reach(1, d)) * 0.5,
        );
        r = [r[0].min(u), r[1].min(v), r[2].max(u), r[3].max(v)];
    }
    let c = [r[0].max(0.0), r[1].max(0.0), r[2].min(1.0), r[3].min(1.0)];
    (c[2] > c[0] && c[3] > c[1]).then_some(c)
}

/// Box as 12 triangles, for skinned and very heavy meshes.
fn box_geo(bb: &Aabb) -> kiln_oracle::MeshGeo {
    let mut d = kiln_io::prim::build(&Prim::Cube { size: 1.0 });
    let (c, s) = (bb.center(), bb.size());
    for p in &mut d.prims {
        for v in &mut p.positions {
            *v = [0, 1, 2].map(|k| c[k] + v[k] * s[k]);
        }
    }
    kiln_oracle::MeshGeo::from_data(&d)
}

impl<'a> View<'a> {
    pub fn build(
        s: &'a Scene,
        anim: &'a Anim,
        cache: &mut MeshCache,
        boxes: &mut HashMap<String, Aabb>,
        sky: Option<Sky>,
        frame: i32,
    ) -> View<'a> {
        let idx: HashMap<Id, usize> = s
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| (o.id, i))
            .collect();
        let midx: HashMap<Id, usize> = s
            .meshes
            .iter()
            .enumerate()
            .map(|(i, m)| (m.id, i))
            .collect();
        let matx: HashMap<Id, usize> = s
            .materials
            .iter()
            .enumerate()
            .map(|(i, m)| (m.id, i))
            .collect();
        let world = pose(s, anim, &idx, frame as f32);
        // the oracle camera reads world matrices by id: hand it only the ones it needs
        let cam = s.active_camera(frame).and_then(|id| {
            let mut w = HashMap::new();
            w.insert(id, world[*idx.get(&id)?]);
            if let Some(ObjKind::Camera(c)) = idx.get(&id).map(|&i| &s.objects[i].kind) {
                if let Some(f) = c.dof.as_ref().and_then(|d| d.focus_obj) {
                    w.insert(f, world[*idx.get(&f)?]);
                }
            }
            CamView::active(s, anim, &w, frame)
        });
        let mut moving: Vec<bool> = s
            .objects
            .iter()
            .map(|o| {
                let keyed = anim.tracks.get(&o.id).is_some_and(|t| {
                    t.iter().any(|t| {
                        matches!(t.prop, Prop::Pos | Prop::Rot | Prop::Quat | Prop::Scale)
                            && varies(t)
                    })
                });
                keyed || o.phys.is_some() || !o.cons.is_empty() || o.parent_bone.is_some()
            })
            .collect();
        // parents come first in canonical order; a second pass catches the rest
        for _ in 0..2 {
            for i in 0..s.objects.len() {
                if let Some(&p) = s.objects[i].parent.and_then(|p| idx.get(&p)) {
                    moving[i] |= moving[p];
                }
            }
        }
        let bbs: Vec<Aabb> = s.meshes.iter().map(|m| local_bb(m, cache, boxes)).collect();
        let mesh_mats: Vec<Arc<[usize]>> = s
            .meshes
            .iter()
            .map(|m| {
                m.mats
                    .iter()
                    .filter_map(|id| matx.get(id).copied())
                    .collect()
            })
            .collect();
        let cpos = cam.as_ref().map(|c| c.pos());
        let mut obs = vec![];
        for (i, o) in s.objects.iter().enumerate() {
            let ObjKind::Mesh(mi) = &o.kind else { continue };
            if !o.visible
                || anim
                    .value(o.id, Prop::Vis, frame as f32)
                    .is_some_and(|v| v < 0.5)
            {
                continue;
            }
            let Some(&me) = midx.get(&mi.mesh) else {
                continue;
            };
            if bbs[me].is_empty() {
                continue;
            }
            let skin = mi.skin.and_then(|k| s.skins.iter().find(|x| x.id == k));
            let bb = match skin {
                // the joints' box, grown by the size of a limb: no skinning here
                Some(sk) => {
                    let mut b = Aabb::EMPTY;
                    sk.joints
                        .iter()
                        .filter_map(|j| idx.get(j))
                        .for_each(|&j| b.grow(at(&world[j])));
                    let g = b.size().iter().fold(0f32, |a, x| a.max(*x)) * 0.08;
                    if b.is_empty() {
                        continue;
                    }
                    Aabb {
                        min: b.min.map(|x| x - g),
                        max: b.max.map(|x| x + g),
                    }
                }
                None => moved_box(&bbs[me], &world[i]),
            };
            let mut mats = mesh_mats[me].clone();
            if !o.mats.is_empty() {
                let mut own = mats.to_vec();
                for (k, id) in o.mats.iter().enumerate() {
                    if let Some(&x) = matx.get(id) {
                        if k < own.len() {
                            own[k] = x;
                        } else {
                            own.push(x);
                        }
                    }
                }
                mats = own.into();
            }
            // a body of fog: its surface is never drawn
            if !mats.is_empty() && mats.iter().all(|&m| s.materials[m].volume.is_some()) {
                continue;
            }
            obs.push(Ob {
                i,
                m: world[i],
                rect: cam.as_ref().filter(|_| o.camera).and_then(|c| rect(c, &bb)),
                near: 0.0,
                flat: {
                    let b = bbs[me].size();
                    let l = |k: usize| {
                        b[k] * (0..3)
                            .map(|r| (world[i][r][k] as f32).powi(2))
                            .sum::<f32>()
                            .sqrt()
                    };
                    let s = [l(0), l(1), l(2)];
                    let max = s.iter().fold(0f32, |a, x| a.max(*x));
                    s.iter().any(|x| *x < 0.03 * max)
                },
                dist: cpos.map(|c| len(sub(bb.center(), c))).unwrap_or(0.0),
                bb,
                seen: 0.0,
                moves: moving[i] || skin.is_some(),
                mats,
                mesh: me,
                skinned: skin.is_some(),
            });
        }
        let mut v = View {
            s,
            anim,
            frame,
            cam,
            idx,
            midx,
            world,
            moving,
            obs,
            geo: Geo::from_insts(frame, vec![]),
            geo_ob: vec![],
            tris: vec![],
            subject: None,
            lamps: vec![],
            carries: vec![0.0; s.objects.len()],
            world_level: None,
            open: 1.0,
            sky,
            points: vec![],
        };
        v.trace(cache);
        cache.settle(s);
        v
    }

    pub fn ob(&self, k: usize) -> &Object {
        &self.s.objects[self.obs[k].i]
    }

    /// Names of `ks`, most visible first.
    pub fn names(&self, ks: &[usize]) -> Vec<String> {
        let mut k = ks.to_vec();
        k.sort_by(|a, b| {
            self.obs[*b]
                .seen
                .total_cmp(&self.obs[*a].seen)
                .then(a.cmp(b))
        });
        k.iter().map(|i| self.ob(*i).name.clone()).collect()
    }

    /// Largest side of the object's world box.
    pub fn size(&self, k: usize) -> f32 {
        self.size_of(&self.obs[k])
    }

    pub fn size_of(&self, o: &Ob) -> f32 {
        o.bb.size().iter().fold(0.0, |a, x| a.max(*x))
    }

    /// Pixels per metre at distance `d`, for a 1920 px wide frame.
    pub fn px_per_m(&self, d: f32) -> f32 {
        match &self.cam {
            Some(c) if c.ortho => 960.0 / c.half[0] as f32,
            Some(c) => 960.0 / (c.half[0] as f32 * d.max(1e-4)),
            None => 0.0,
        }
    }

    /// Can `obj X pos=/rot=/scale=` fix this object (not keyed, not simulated, not made by a graph).
    pub fn editable(&self, k: usize) -> bool {
        let o = self.ob(k);
        !self.obs[k].moves && !o.tags.iter().any(|t| t == "geo") && !o.name.is_empty()
    }

    fn trace(&mut self, cache: &mut MeshCache) {
        // the traced set: most of the screen, most of the world
        let area = |o: &Ob| o.rect.map(|r| (r[2] - r[0]) * (r[3] - r[1])).unwrap_or(0.0);
        let mut by: Vec<usize> = (0..self.obs.len())
            .filter(|&k| self.obs[k].rect.is_some())
            .collect();
        by.sort_by(|a, b| {
            area(&self.obs[*b])
                .total_cmp(&area(&self.obs[*a]))
                .then(a.cmp(b))
        });
        by.truncate(TRACED.0);
        let vol = |o: &Ob| o.bb.size().iter().fold(0f32, |a, x| a.max(*x));
        let mut big: Vec<usize> = (0..self.obs.len()).collect();
        if big.len() > TRACED.1 {
            big.select_nth_unstable_by(TRACED.1, |a, b| {
                vol(&self.obs[*b])
                    .total_cmp(&vol(&self.obs[*a]))
                    .then(a.cmp(b))
            });
            big.truncate(TRACED.1);
        }
        by.extend(big);
        let mut had = std::collections::HashSet::new();
        by.retain(|k| had.insert(*k));
        let mut heavy = 0;
        let mut insts = vec![];
        for k in by {
            let o = &self.obs[k];
            let ob = &self.s.objects[o.i];
            let me = &self.s.meshes[o.mesh];
            // counted before it is built: a wood of six trees took half a gigabyte and seconds only to be boxes here
            let huge = cache.count(me).filter(|n| *n > MAX_TRIS && !o.skinned);
            let mesh = match huge {
                None if !o.skinned => cache.get(me).ok(),
                _ => None,
            };
            let tris = huge.unwrap_or_else(|| mesh.as_ref().map_or(0, |g| g.tris.len()));
            let mesh = mesh.filter(|g| g.tris.len() <= MAX_TRIS);
            let big = mesh.as_ref().is_some_and(|g| g.tris.len() > HEAVY);
            heavy += big as usize;
            if heavy > MOST_HEAVY && big {
                continue;
            }
            let boxed = mesh.is_none();
            let clear = o
                .mats
                .iter()
                .map(|&m| {
                    let m = &self.s.materials[m];
                    m.transmission >= 0.5 || (m.alpha == AlphaMode::Blend && m.base[3] < 0.5)
                })
                .collect();
            let m = if boxed { math::IDENTITY } else { o.m };
            let mesh = mesh.unwrap_or_else(|| Arc::new(box_geo(&o.bb)));
            let mut bb = Aabb::EMPTY;
            if boxed {
                bb = o.bb;
            } else {
                if mesh.verts.len() > 60_000 {
                    bb = o.bb;
                } else {
                    mesh.verts.iter().for_each(|v| bb.grow(xform(&m, *v)));
                }
                self.obs[k].bb = bb;
            }
            let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
            insts.push(Inst {
                id: ob.id,
                name: ob.name.clone(),
                inv: inverse(&m),
                m,
                mesh,
                bb,
                clear,
                flip: det < 0.0,
                unseen: !ob.camera,
            });
            self.geo_ob.push(k);
            self.tris.push(tris);
        }
        self.geo = Geo::from_insts(self.frame, insts);
        let hits = self.hits();
        let eye = self.cam.as_ref().map(|c| c.pos()).unwrap_or_default();
        for h in &hits {
            self.obs[h.0].seen += 1.0 / (GRID.0 * GRID.1) as f32;
            self.obs[h.0].near += len(sub(h.1, eye));
        }
        for o in &mut self.obs {
            let n = o.seen * (GRID.0 * GRID.1) as f32;
            o.near = if n > 0.5 { o.near / n } else { o.dist };
            // these stand in the way and hold things up, but their own surface is not in the picture
            let ob = &self.s.objects[o.i];
            if ob.holdout || ob.shadow_catcher {
                (o.seen, o.rect) = (0.0, None);
            }
        }
        for o in self.obs.iter().filter(|o| o.seen > 0.0) {
            let mut at = Some(o.i);
            for _ in 0..64 {
                let Some(i) = at else { break };
                self.carries[i] += o.seen;
                at = self.s.objects[i]
                    .parent
                    .and_then(|p| self.idx.get(&p))
                    .copied();
            }
        }
        self.subject = self.find_subject();
        self.light(&hits);
    }

    /// Visible points: object, position, normal facing the camera.
    pub(crate) fn hits(&self) -> Vec<(usize, V3, V3)> {
        let Some(cam) = &self.cam else { return vec![] };
        let cast = |u: f64, v: f64| {
            let (mut o, d) = cam.ray(u, v);
            // skip what the camera does not see and what the near clip cuts
            o = add(o, d, cam.clip[0]);
            for _ in 0..4 {
                let (i, t) = self.geo.ray(o, d, f32::MAX, RayOpts::default())?;
                let p = add(o, d, t);
                if self.ob(self.geo_ob[i]).camera {
                    return Some((self.geo_ob[i], p));
                }
                o = add(p, unit(d), 1e-3);
            }
            None
        };
        let mut out = vec![];
        for y in 0..GRID.1 {
            for x in 0..GRID.0 {
                let (u, v) = (
                    (x as f64 + 0.5) / GRID.0 as f64,
                    (y as f64 + 0.5) / GRID.1 as f64,
                );
                let Some((k, p)) = cast(u, v) else { continue };
                let e = 0.002;
                let n = match (cast(u + e, v), cast(u, v + e)) {
                    (Some((a, pa)), Some((b, pb))) if a == k && b == k => {
                        let n = unit(cross(sub(pa, p), sub(pb, p)));
                        if dot(n, sub(cam.pos(), p)) < 0.0 {
                            n.map(|x| -x)
                        } else {
                            n
                        }
                    }
                    _ => unit(sub(cam.pos(), p)),
                };
                out.push((k, p, n));
            }
        }
        out
    }

    /// Set pieces: what the camera stands in, sheets (floors, walls, backdrops), and things far larger than the rest.
    pub fn is_set(&self, k: usize) -> bool {
        let o = &self.obs[k];
        let s = o.bb.size();
        let max = s.iter().fold(0f32, |a, x| a.max(*x));
        let min = s.iter().fold(f32::MAX, |a, x| a.min(*x));
        let inside = self.cam.as_ref().is_some_and(|c| {
            let p = c.pos();
            (0..3).all(|a| p[a] >= o.bb.min[a] && p[a] <= o.bb.max[a])
        });
        let wide = o.rect.is_some_and(|r| r[2] - r[0] > 0.95);
        inside
            || ((o.flat || min < 0.03 * max) && (o.seen > 0.05 || wide))
            || (wide && min < 0.12 * max)
    }

    fn find_subject(&self) -> Option<Subject> {
        let mut c: Vec<usize> = (0..self.obs.len())
            .filter(|&k| self.obs[k].seen > 0.0 && !self.is_set(k))
            .collect();
        if c.is_empty() {
            return None;
        }
        // things in the middle of the frame count more
        let w = |k: usize| {
            let r = self.obs[k].rect.unwrap_or([0.0; 4]);
            let (x, y) = ((r[0] + r[2]) / 2.0 - 0.5, (r[1] + r[3]) / 2.0 - 0.5);
            self.obs[k].seen * (1.0 - (x * x + y * y).sqrt()).max(0.1)
        };
        let best = c.iter().map(|&k| w(k)).fold(0.0, f32::max);
        c.retain(|&k| w(k) >= best * 0.25);
        let mut bb = Aabb::EMPTY;
        c.iter().for_each(|&k| bb.union(&self.obs[k].bb));
        Some(Subject { obs: c, bb })
    }

    /// Where the light rules measure when no subject stands out: the middle of everything seen.
    pub fn centre(&self) -> Option<(V3, f32)> {
        let bb = match &self.subject {
            Some(s) => s.bb,
            None => {
                let mut b = Aabb::EMPTY;
                self.obs
                    .iter()
                    .filter(|o| o.seen > 0.0)
                    .for_each(|o| b.union(&o.bb));
                b
            }
        };
        (!bb.is_empty()).then(|| (bb.center(), len(bb.size()) / 2.0))
    }

    fn light(&mut self, hits: &[(usize, V3, V3)]) {
        let w = &self.s.world;
        self.world_level = match self.sky {
            Some(s) => Some(s.mean * w.strength),
            None if w.hdri.is_some() || w.pano.is_some() => None,
            None => Some(lum(w.color) * w.strength),
        };
        let c = self.centre().map(|c| c.0).unwrap_or([0.0; 3]);
        for (i, o) in self.s.objects.iter().enumerate() {
            let ObjKind::Light(l) = &o.kind else { continue };
            let at_frame = |f: f32| {
                let vis = self.anim.value(o.id, Prop::Vis, f).unwrap_or(1.0);
                match vis < 0.5 {
                    true => 0.0,
                    false => self.anim.value(o.id, Prop::Power, f).unwrap_or(l.power),
                }
            };
            let now = at_frame(self.frame as f32);
            // a lamp that flickers, fades or is off at this frame is judged by its strongest moment
            let keys = self.anim.tracks.get(&o.id).into_iter().flatten();
            let keys = keys
                .filter(|t| matches!(t.prop, Prop::Power | Prop::Vis))
                .flat_map(|t| &t.times);
            let (a, b) = (self.s.timeline.start as f32, self.s.timeline.end as f32);
            let power = keys.map(|f| at_frame(f.clamp(a, b))).fold(now, f32::max);
            let m = &self.world[i];
            let one = Light {
                power: 1.0,
                ..l.clone()
            };
            let sun = kiln_io::daylight::shines(self.s, &one, m);
            let times = sun.as_ref().map_or(1.0, |x| x.power);
            if !o.visible || power * times <= 0.0 {
                continue;
            }
            let fwd = unit(xdir(m, [0.0, 0.0, -1.0]));
            let pos = at(m);
            self.lamps.push(Lamp {
                i,
                kind: l.kind,
                pos,
                fwd,
                rgb: sun.as_ref().unwrap_or(l).rgb(),
                power: power * times,
                times,
                now: now / power,
                level: 0.0,
                dir: if l.kind == LightKind::Sun {
                    fwd.map(|x| -x)
                } else {
                    unit(sub(pos, c))
                },
                free: o.parent.is_none() && !self.moving[i],
            });
        }
        // the strongest lamps at the subject are traced; a night street has hundreds
        let rough = |l: &Lamp| match l.kind {
            LightKind::Sun => f32::MAX,
            _ => lum(l.rgb) * l.power / dot(sub(l.pos, c), sub(l.pos, c)).max(1e-4),
        };
        let mut order: Vec<usize> = (0..self.lamps.len()).collect();
        order.sort_by(|a, b| {
            rough(&self.lamps[*b])
                .total_cmp(&rough(&self.lamps[*a]))
                .then(a.cmp(b))
        });
        order.truncate(24);
        order.sort_unstable();
        self.lamps = order.into_iter().map(|k| self.lamps[k].clone()).collect();
        let step = (hits.len() / 64).max(1);
        let pts: Vec<&(usize, V3, V3)> = hits.iter().step_by(step).collect();
        let far = 1e5;
        for (_, p, n) in &pts {
            let row: Vec<f32> = self
                .lamps
                .iter()
                .map(|l| {
                    let e = self.level_at(l, *p, *n);
                    if e <= 1e-6 || !self.light_of(l).shadow {
                        return e;
                    }
                    let (d, t) = match l.kind {
                        LightKind::Sun => (l.dir, far),
                        _ => {
                            let v = sub(l.pos, *p);
                            (unit(v), len(v) * 0.98)
                        }
                    };
                    let o = add(add(*p, *n, 2e-3), d, 2e-3);
                    let ray = RayOpts {
                        opaque_only: true,
                        ..Default::default()
                    };
                    match self.geo.ray(o, d, t, ray) {
                        Some((i, _)) if self.ob(self.geo_ob[i]).shadow => 0.0,
                        _ => e,
                    }
                })
                .collect();
            self.points.push(row);
        }
        // how much open sky the visible points have: indoors almost none
        if !pts.is_empty() {
            const N: usize = 8;
            let mut open = 0usize;
            for (j, (_, p, n)) in pts.iter().enumerate() {
                let t = unit(if n[0].abs() < 0.9 {
                    cross(*n, [1.0, 0.0, 0.0])
                } else {
                    cross(*n, [0.0, 1.0, 0.0])
                });
                let b = cross(*n, t);
                for q in 0..N {
                    let (u, a) = (
                        (q as f32 + 0.5) / N as f32,
                        (q as f32 * 0.618 + j as f32 * 0.37).fract() * 2.0 * PI,
                    );
                    let (r, z) = (u.sqrt(), (1.0 - u).sqrt());
                    let d = add(add([0.0; 3], t, r * a.cos()), b, r * a.sin());
                    let d = add(d, *n, z);
                    let ray = RayOpts {
                        opaque_only: true,
                        ..Default::default()
                    };
                    open += self.geo.ray(add(*p, *n, 2e-3), d, far, ray).is_none() as usize;
                }
            }
            let share = open as f32 / (pts.len() * N) as f32;
            self.open = share;
            self.world_level = self.world_level.map(|w| w * share);
        }
        let n = self.points.len().max(1) as f32;
        for k in 0..self.lamps.len() {
            self.lamps[k].level = self.points.iter().map(|r| r[k]).sum::<f32>() / n;
        }
    }

    pub fn light_of(&self, l: &Lamp) -> &Light {
        match &self.s.objects[l.i].kind {
            ObjKind::Light(x) => x,
            _ => unreachable!("lamps are lights"),
        }
    }

    /// Brightness a white matte surface at `p` facing `n` gets from lamp `l`, without shadows (Blender's units: sun
    /// strength / pi, area P / (pi^2 d^2), point and spot a quarter of that).
    pub fn level_at(&self, l: &Lamp, p: V3, n: V3) -> f32 {
        let (li, power) = (self.light_of(l), l.power);
        if l.kind == LightKind::Sun {
            return lum(l.rgb) * power / LUX_PER_W_M2 / PI * dot(n, l.dir).max(0.0);
        }
        let v = sub(l.pos, p);
        let d = len(v).max(1e-3);
        let u = v.map(|x| x / d);
        let cos_l = -dot(l.fwd, u);
        let f = match l.kind {
            LightKind::Area => cos_l.max(0.0),
            LightKind::Spot if cos_l < (li.cone * 0.5).cos() => 0.0,
            _ => 0.25,
        };
        lum(l.rgb) * power * f / (PI * PI * d * d) * dot(n, u).max(0.0)
    }

    /// Share of the frame each material covers, and the objects that carry it.
    pub fn mat_use(&self) -> Vec<(f32, Vec<usize>)> {
        let mut v = vec![(0.0, vec![]); self.s.materials.len()];
        for (k, o) in self.obs.iter().enumerate() {
            for m in o.mats.iter() {
                v[*m].0 += o.seen / o.mats.len() as f32;
                if v[*m].1.last() != Some(&k) {
                    v[*m].1.push(k);
                }
            }
        }
        v
    }
}

/// Do the track's values change at all?
pub fn varies(t: &Track) -> bool {
    let w = t.width();
    let per = if t.interp == Interp::Cubic { 3 } else { 1 };
    if w == 0 || t.times.len() < 2 {
        return false;
    }
    let key = |i: usize| {
        let a = (i * per + per / 3) * w;
        &t.values[a..a + w]
    };
    (1..t.times.len()).any(|i| key(i).iter().zip(key(0)).any(|(a, b)| (a - b).abs() > 1e-4))
}

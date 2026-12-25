//! Soft bodies (`body X soft`): jelly, cushions, tyres. XPBD with small steps, one sweep per step.
//!
//! The mesh stands in a lattice of boxes that covers its inside; each box is five tetrahedra. A tetrahedron
//! resists change of shape and of volume (stable neo-Hookean: Smith et al. 2018, as two constraints after
//! Macklin and Müller 2021), so a body that was crushed flat finds back. Boxes the mesh fills in part weigh and
//! resist as much less. The mesh's points ride in the boxes: any closed mesh works, however fine.
//!
//! Contact is between the mesh's points and the rigid shapes, with friction, both ways: this runs inside the rigid
//! loop, and what a body presses into the lattice comes back to it as an impulse. Soft bodies do not touch
//! each other, cloth or themselves.
use crate::cloth::{surface, Col, Near};
use crate::setup::{Geo, Hier, Setup, V3};
use crate::{Host, PhysError, SoftReport};
use kiln_ir::math::{self, Mat4};
use kiln_ir::phys::{Body, BodyKind};
use kiln_ir::Scene;
use rapier3d_f64::prelude::{Pose, Rotation, SharedShape};
use std::collections::HashMap;

/// Boxes along the longest side with no `detail=`.
pub const CELLS: f64 = 10.0;
/// Stiffness with no `stiffness=`, Pa: a firm jelly.
pub const STIFF: f32 = 20_000.0;
/// Most boxes per body.
const MOST: usize = 40_000;
/// How little it gives way in volume (Poisson's ratio; 0.5 = not at all).
const POISSON: f64 = 0.49;
/// Gap kept to rigid surfaces, m.
const GAP: f64 = 5e-4;
/// Fastest push out of an overlap, m/s.
const PUSH: f64 = 0.5;
/// Seconds the inner friction holds a change back, per unit of the second number of `damping=`.
const HOLD: f64 = 0.2;

struct Tet {
    v: [u32; 4],
    /// Inverse of the rest edges, by rows.
    inv: [V3; 3],
    /// Compliance of shape and of volume, 1/J.
    c: [f64; 2],
    vol: f64,
}

/// One soft body.
struct Lump {
    x: Vec<V3>,
    p: Vec<V3>,
    v: Vec<V3>,
    /// Inverse mass.
    w: Vec<f64>,
    tets: Vec<Tet>,
    /// Edges of the tetrahedra and how much each resists a change of length, N s/m. The inner friction is as stiff as
    /// the body times a while, so a heavy load comes to rest on a light cushion too.
    links: Vec<(u32, u32, f64)>,
    /// The mesh's points: corners of their box and shares.
    skin: Vec<([u32; 8], [f64; 8])>,
    /// Per collider and point.
    near: Vec<Vec<Near>>,
    /// Where the corners were when contact last looked.
    seen: Vec<V3>,
    fric: f64,
    drag: f64,
    release: usize,
    rest: f64,
    com: V3,
}

/// What the soft bodies did to a rigid body during one rigid step.
#[derive(Clone, Copy)]
pub struct Push {
    pub impulse: V3,
    /// About the centre of mass.
    pub torque: V3,
    /// The body gave way and turned by this much within the step.
    pub shift: V3,
    pub turn: V3,
    /// Its centre of mass right now, world.
    com: V3,
}

/// A rigid body as the soft ones meet it during one rigid step.
#[derive(Clone, Copy)]
pub struct Meet {
    pub from: Pose,
    pub to: Pose,
    /// Inverse mass (0 = nothing moves it), centre of mass in the body, and inverse inertia, world (columns).
    pub w: f64,
    pub com: V3,
    pub inv: [V3; 3],
}

impl Meet {
    /// `p` after the body gave way: moved, and turned about its centre of mass.
    pub fn moved(&self, mut p: Pose, o: &Push) -> Pose {
        let com = p.transform_point(self.com) + o.shift;
        p.rotation = Rotation::from_scaled_axis(o.turn) * p.rotation;
        p.translation = com - p.rotation * self.com;
        p
    }
}

/// All soft bodies of a scene.
pub struct Softs {
    lumps: Vec<Lump>,
    cols: Vec<Col>,
    per: usize,
    dt: f64,
    g: V3,
    /// Per body and frame: the mesh's points in the world.
    pub frames: Vec<Vec<Vec<V3>>>,
    pub report: Vec<SoftReport>,
}

/// The boxes a mesh fills: corners (of `nodes`), share that is inside, and a checker colour.
struct Lattice {
    nodes: Vec<V3>,
    boxes: Vec<([u32; 8], f64, bool)>,
    skin: Vec<([u32; 8], [f64; 8])>,
    cell: V3,
}

/// Box size for a mesh of that extent.
fn cell_size(ext: V3, detail: Option<f32>) -> f64 {
    let long = ext.max_element().max(1e-6);
    detail
        .map_or(long / CELLS, f64::from)
        .clamp(long / 120.0, long)
}

/// Longest edge the mesh's triangles may have: it bends with the boxes, and what lies on it meets enough points not to
/// be pushed to one side (with 1.2 a ball dropped on the middle left at 0.4 m/s).
pub fn edge(ext: V3, detail: Option<f32>) -> f64 {
    cell_size(ext, detail) * 0.6
}

fn lattice(x: &[V3], tris: &[[u32; 3]], detail: Option<f32>) -> Result<Lattice, String> {
    let lo = x.iter().fold(V3::splat(f64::MAX), |a, b| a.min(*b));
    let hi = x.iter().fold(V3::splat(f64::MIN), |a, b| a.max(*b));
    let ext = hi - lo;
    let h = cell_size(ext, detail);
    let n: [usize; 3] = ext
        .to_array()
        .map(|e| ((e / h - 0.01).ceil() as usize).max(1));
    // boxes that fit the mesh exactly, so a cube's faces are the lattice's
    let e = ext.to_array();
    let c: [f64; 3] = std::array::from_fn(|k| (e[k] / n[k] as f64).max(h * 0.05));
    if n[0] * n[1] * n[2] > MOST * 20 {
        return Err("too fine".into());
    }
    // where columns of samples enter and leave the mesh
    const S: usize = 4;
    let at =
        |k: usize, i: usize| lo[k] + (i as f64 + 0.5 + 0.013 * (k as f64 + 1.0)) * c[k] / S as f64;
    let (nx, ny) = (n[0] * S, n[1] * S);
    let mut cross: Vec<Vec<f64>> = vec![vec![]; nx * ny];
    for t in tris {
        let q = t.map(|i| x[i as usize]);
        let span = |k: usize, n: usize| {
            let (a, b) = (
                q[0][k].min(q[1][k]).min(q[2][k]),
                q[0][k].max(q[1][k]).max(q[2][k]),
            );
            let f = |v: f64| ((v - lo[k]) / c[k] * S as f64 - 1.0).max(0.0) as usize;
            f(a)..(f(b) + 3).min(n)
        };
        let side = |a: V3, b: V3, u: f64, v: f64| (b.x - a.x) * (v - a.y) - (b.y - a.y) * (u - a.x);
        let area = side(q[0], q[1], q[2].x, q[2].y);
        if area.abs() < 1e-18 {
            continue;
        }
        for i in span(0, nx) {
            for j in span(1, ny) {
                let (u, v) = (at(0, i), at(1, j));
                let b = [side(q[1], q[2], u, v) / area, side(q[2], q[0], u, v) / area];
                let last = 1.0 - b[0] - b[1];
                if b[0] >= 0.0 && b[1] >= 0.0 && last >= 0.0 {
                    cross[i * ny + j].push(q[0].z * b[0] + q[1].z * b[1] + q[2].z * last);
                }
            }
        }
    }
    let mut fill: HashMap<[usize; 3], f64> = HashMap::new();
    for i in 0..nx {
        for j in 0..ny {
            let z = &mut cross[i * ny + j];
            z.sort_by(f64::total_cmp);
            for p in z.as_chunks::<2>().0 {
                for k in 0..n[2] * S {
                    if (p[0]..p[1]).contains(&at(2, k)) {
                        *fill.entry([i / S, j / S, k / S]).or_default() += 1.0 / (S * S * S) as f64;
                    }
                }
            }
        }
    }
    // every point of the mesh needs its box
    let of = |p: V3| -> [usize; 3] {
        std::array::from_fn(|k| (((p[k] - lo[k]) / c[k]) as usize).min(n[k] - 1))
    };
    for p in x {
        let f = fill.entry(of(*p)).or_default();
        *f = f.max(0.04);
    }
    if fill.len() > MOST {
        return Err(format!("{} boxes, at most {MOST}", fill.len()));
    }
    let mut keys: Vec<_> = fill.into_iter().collect();
    keys.sort_by_key(|k| k.0);
    let mut nodes = vec![];
    let mut ix: HashMap<[usize; 3], u32> = HashMap::new();
    let mut own: HashMap<[usize; 3], [u32; 8]> = HashMap::new();
    let mut boxes = vec![];
    for (k, f) in keys {
        let v: [u32; 8] = std::array::from_fn(|b| {
            let q = [k[0] + (b & 1), k[1] + (b >> 1 & 1), k[2] + (b >> 2)];
            *ix.entry(q).or_insert_with(|| {
                nodes
                    .push(lo + V3::new(q[0] as f64 * c[0], q[1] as f64 * c[1], q[2] as f64 * c[2]));
                nodes.len() as u32 - 1
            })
        });
        own.insert(k, v);
        boxes.push((v, f, (k[0] + k[1] + k[2]) % 2 == 1));
    }
    let skin = x
        .iter()
        .map(|p| {
            let k = of(*p);
            let t: [f64; 3] = std::array::from_fn(|a| (p[a] - lo[a]) / c[a] - k[a] as f64);
            let w = std::array::from_fn(|b| {
                (0..3)
                    .map(|a| if b >> a & 1 == 1 { t[a] } else { 1.0 - t[a] })
                    .product()
            });
            (own[&k], w)
        })
        .collect();
    Ok(Lattice {
        nodes,
        boxes,
        skin,
        cell: V3::from_array(c),
    })
}

impl Lump {
    fn new(
        x: &[V3],
        tris: &[[u32; 3]],
        b: &Body,
        release: usize,
    ) -> Result<(Lump, usize, V3), String> {
        let l = lattice(x, tris, b.detail)?;
        let e = f64::from(b.stiffness.unwrap_or(STIFF));
        let mu = e / (2.0 * (1.0 + POISSON));
        let la = e * POISSON / ((1.0 + POISSON) * (1.0 - 2.0 * POISSON));
        let size = l.cell.x * l.cell.y * l.cell.z;
        let full: f64 = l.boxes.iter().map(|b| b.1).sum::<f64>() * size;
        let dens = b.mass.map_or(f64::from(b.density), |m| f64::from(m) / full);
        let mut mass = vec![0.0; l.nodes.len()];
        let mut tets = vec![];
        let mut links: HashMap<(u32, u32), f64> = HashMap::new();
        // six edges in all directions feel a stretch as 2 mu does when each has this share
        let hold = 2.5 * mu * HOLD * f64::from(b.damping[1]);
        for (v, f, odd) in &l.boxes {
            const EVEN: [[usize; 4]; 5] = [
                [0, 3, 5, 6],
                [1, 0, 3, 5],
                [2, 0, 3, 6],
                [4, 0, 5, 6],
                [7, 3, 5, 6],
            ];
            for t in EVEN {
                // the other colour is the mirror image, so neighbours share their diagonals
                let mut t = t.map(|i| v[if *odd { i ^ 1 } else { i }]);
                let q = t.map(|i| l.nodes[i as usize]);
                let mut d = [q[1] - q[0], q[2] - q[0], q[3] - q[0]];
                let mut det = d[0].dot(d[1].cross(d[2]));
                if det < 0.0 {
                    t.swap(2, 3);
                    d.swap(1, 2);
                    det = -det;
                }
                let vol = det / 6.0;
                let inv = [
                    d[1].cross(d[2]) / det,
                    d[2].cross(d[0]) / det,
                    d[0].cross(d[1]) / det,
                ];
                t.iter()
                    .for_each(|i| mass[*i as usize] += dens * vol * f / 4.0);
                for (i, k) in [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)] {
                    let (a, b) = (t[i].min(t[k]), t[i].max(t[k]));
                    let l2 = (l.nodes[a as usize] - l.nodes[b as usize]).length_squared();
                    *links.entry((a, b)).or_default() += hold * vol * f / l2;
                }
                tets.push(Tet {
                    v: t,
                    inv,
                    c: [1.0 / (mu * vol * f), 1.0 / (la * vol * f)],
                    vol: vol * f,
                });
            }
        }
        let mut links: Vec<_> = links
            .into_iter()
            .map(|((a, b), c)| (a, b, c))
            .filter(|l| l.2 > 0.0)
            .collect();
        links.sort_by_key(|l| (l.0, l.1));
        let n = l.nodes.len();
        let total: f64 = mass.iter().sum();
        let com = l.nodes.iter().zip(&mass).map(|(x, m)| *x * *m).sum::<V3>() / total;
        let boxes = l.boxes.len();
        let lump = Lump {
            p: l.nodes.clone(),
            seen: l.nodes.clone(),
            x: l.nodes,
            v: vec![V3::ZERO; n],
            w: mass.iter().map(|m| 1.0 / m).collect(),
            rest: tets.iter().map(|t| t.vol).sum(),
            tets,
            links,
            skin: l.skin,
            near: vec![],
            fric: f64::from(b.friction),
            drag: f64::from(b.damping[0]),
            release,
            com,
        };
        Ok((lump, boxes, l.cell))
    }

    fn at(&self, i: usize, x: &[V3]) -> V3 {
        let (v, w) = &self.skin[i];
        (0..8).map(|k| x[v[k] as usize] * w[k]).sum()
    }

    fn volume(&self) -> f64 {
        let one = |t: &Tet| {
            let q = t.v.map(|i| self.x[i as usize]);
            let f = strain(&q, &t.inv);
            f[0].dot(f[1].cross(f[2])) * t.vol
        };
        self.tets.iter().map(one).sum()
    }

    /// The body pulls its boxes back.
    fn solve(&mut self, dt: f64) {
        for t in &self.tets {
            // shape first: the volume has the last word
            for volume in [false, true] {
                let Some((c, g, sum)) = pull(t, &self.x, &self.w, volume) else {
                    continue;
                };
                let l = -c / (sum + t.c[usize::from(volume)] / (dt * dt));
                for (v, g) in t.v.iter().zip(g) {
                    let i = *v as usize;
                    self.x[i] += g * (l * self.w[i]);
                }
            }
        }
    }

    /// Inner friction, on the speeds along each edge: nothing at rest, in free fall or in a steady turn.
    fn calm(&mut self, dt: f64) {
        for (a, b, c) in &self.links {
            let (a, b) = (*a as usize, *b as usize);
            let e = (self.x[b] - self.x[a]).normalize_or_zero();
            let rate = (self.v[b] - self.v[a]).dot(e);
            let j = e * (rate / (self.w[a] + self.w[b] + 1.0 / (c * dt)));
            self.v[a] += j * self.w[a];
            self.v[b] -= j * self.w[b];
        }
    }
}

/// How far a tetrahedron is from its shape or volume, which way each corner makes that more, and how easily.
fn pull(t: &Tet, x: &[V3], w: &[f64], volume: bool) -> Option<(f64, [V3; 4], f64)> {
    let f = strain(&t.v.map(|i| x[i as usize]), &t.inv);
    let (c, d) = if volume {
        let co = [f[1].cross(f[2]), f[2].cross(f[0]), f[0].cross(f[1])];
        // a little more than its volume, against the pull of the shape
        let full = 1.0 + (1.0 - 2.0 * POISSON) / (2.0 * POISSON);
        (f[0].dot(co[0]) - full, co)
    } else {
        let r = f.iter().map(|c| c.length_squared()).sum::<f64>().sqrt();
        if r < 1e-12 {
            return None;
        }
        (r, f.map(|c| c / r))
    };
    let g: [V3; 3] = std::array::from_fn(|i| {
        let m = t.inv[i];
        d[0] * m.x + d[1] * m.y + d[2] * m.z
    });
    let g = [-(g[0] + g[1] + g[2]), g[0], g[1], g[2]];
    let sum = (0..4)
        .map(|k| w[t.v[k] as usize] * g[k].length_squared())
        .sum();
    Some((c, g, sum))
}

/// How the rest shape was stretched and turned (columns).
fn strain(q: &[V3; 4], inv: &[V3; 3]) -> [V3; 3] {
    let d = [q[1] - q[0], q[2] - q[0], q[3] - q[0]];
    let col = |k: usize| d[0] * inv[0][k] + d[1] * inv[1][k] + d[2] * inv[2][k];
    [col(0), col(1), col(2)]
}

impl Softs {
    /// The scene's soft bodies at rest, or nothing.
    pub fn new(set: &Setup, shapes: &[Vec<(Pose, SharedShape)>]) -> Option<Softs> {
        if set.softs.is_empty() {
            return None;
        }
        let ns = set.world.substeps.max(1) as usize;
        let mut o = Softs {
            lumps: vec![],
            cols: vec![],
            per: 1,
            dt: 0.0,
            g: V3::from_array(set.world.gravity.map(f64::from)),
            frames: vec![],
            report: vec![],
        };
        for (b, sh) in shapes.iter().enumerate() {
            for (i, (at, s)) in sh.iter().enumerate() {
                let solid = !matches!(&set.bodies[b].geo[i], Geo::Mesh { closed: false, .. });
                let friction = f64::from(set.bodies[b].body.friction);
                o.cols.push(Col::new(
                    b,
                    *at,
                    s.clone(),
                    solid,
                    friction,
                    set.bodies[b].at,
                ));
            }
        }
        let far = Near {
            slack: 0.0,
            q: V3::ZERO,
            n: V3::Z,
            d: f64::MAX,
        };
        for s in &set.softs {
            let c = &s.base;
            let made = Lump::new(&c.x, &c.mesh.tris, &s.body, s.release);
            // prepare() has made it once already, so it can
            let Ok((mut l, boxes, cell)) = made else {
                continue;
            };
            l.near = vec![vec![far; l.skin.len()]; o.cols.len()];
            // A wave runs a quarter of a box in one step. A whole box is stable too, but each step then leaves so much
            // undone that what lies on the body never comes to rest: a ball circled in its dent for good.
            let e = f64::from(s.body.stiffness.unwrap_or(STIFF));
            let mass: f64 = l.w.iter().map(|w| 1.0 / w).sum();
            let wave = (3.8 * e * l.rest / mass).sqrt();
            let want = wave / (0.25 * cell.min_element() * set.fps);
            o.per = o.per.max((want.clamp(40.0, 1500.0) as usize).div_ceil(ns));
            o.report.push(SoftReport {
                name: c.name.clone(),
                points: l.skin.len(),
                boxes,
                mass,
                volume: [1.0; 2],
                ..Default::default()
            });
            o.frames.push(vec![c.x.clone()]);
            o.lumps.push(l);
        }
        o.dt = 1.0 / (set.fps * (ns * o.per) as f64);
        o.report
            .iter_mut()
            .for_each(|r| r.substeps = (o.per * ns) as u32);
        Some(o)
    }

    /// Let go of the bodies whose time has come.
    pub fn release(&mut self, set: &Setup, f: usize) {
        for (l, s) in self
            .lumps
            .iter_mut()
            .zip(&set.softs)
            .filter(|(l, _)| l.release == f)
        {
            let to = |v: [f32; 3]| V3::from_array(v.map(f64::from));
            let (v, spin) = (to(s.body.vel), to(s.body.spin));
            for i in 0..l.x.len() {
                l.v[i] = v + spin.cross(l.x[i] - l.com);
            }
        }
    }

    /// One rigid step, during which body `b` went `meet[b].from` → `to`. Returns what each body felt.
    pub fn step(&mut self, meet: &[Meet], f: usize) -> Vec<Push> {
        let mut out = vec![
            Push {
                impulse: V3::ZERO,
                torque: V3::ZERO,
                shift: V3::ZERO,
                turn: V3::ZERO,
                com: V3::ZERO,
            };
            meet.len()
        ];
        let (dt, per) = (self.dt, self.per);
        for sub in 0..per {
            let u = (sub + 1) as f64 / per as f64;
            for (o, m) in out.iter_mut().zip(meet) {
                // where it is at this moment: with the centre of the step's end, what holds a rolling body up would
                // stand behind it and drive it on
                o.com = m.moved(m.from.lerp(&m.to, u), o).transform_point(m.com);
            }
            for c in &mut self.cols {
                let m = &meet[c.body];
                c.prev = c.now;
                c.now = m.moved(m.from.lerp(&m.to, u), &out[c.body]) * c.at;
            }
            for (l, rep) in self
                .lumps
                .iter_mut()
                .zip(&mut self.report)
                .filter(|(l, _)| l.release <= f)
            {
                for i in 0..l.x.len() {
                    l.p[i] = l.x[i];
                    l.v[i] += self.g * dt;
                    l.x[i] += l.v[i] * dt;
                }
                l.solve(dt);
                contact(l, rep, &mut self.cols, meet, &mut out, dt);
                let keep = 1.0 / (1.0 + l.drag * dt);
                for i in 0..l.x.len() {
                    l.v[i] = (l.x[i] - l.p[i]) * (keep / dt);
                }
                l.calm(dt);
            }
            // a light body gives way within the step
            for (o, m) in out.iter_mut().zip(meet) {
                o.shift += o.impulse * (m.w * dt);
                let t = o.torque;
                o.turn += (m.inv[0] * t.x + m.inv[1] * t.y + m.inv[2] * t.z) * dt;
            }
        }
        out
    }

    /// Note the end of frame `f`.
    pub fn end(&mut self, f: usize, start: i32) {
        for ((l, r), fr) in self
            .lumps
            .iter()
            .zip(&mut self.report)
            .zip(&mut self.frames)
        {
            fr.push((0..l.skin.len()).map(|i| l.at(i, &l.x)).collect());
            let v = l.volume() / l.rest;
            r.volume = [r.volume[0].min(v), v];
            for (c, near) in self.cols.iter().zip(&l.near) {
                for (x, m) in fr.last().unwrap().iter().zip(near) {
                    // the side of an open surface it was on, as contact has it
                    let side = (m.d < 0.05).then_some(m.n);
                    r.depth = r
                        .depth
                        .max(-surface(c, c.now.inverse_transform_point(*x), side).0);
                }
            }
            r.speed =
                (l.v.iter().map(|v| v.length_squared()).sum::<f64>() / l.v.len() as f64).sqrt();
            if r.touched {
                r.contact.get_or_insert(start + f as i32);
            }
        }
    }
}

/// Keep the mesh's points out of the rigid shapes.
fn contact(
    l: &mut Lump,
    rep: &mut SoftReport,
    cols: &mut [Col],
    meet: &[Meet],
    out: &mut [Push],
    dt: f64,
) {
    // all that moved since, the pushes of the last look too
    let moved =
        l.x.iter()
            .zip(&l.seen)
            .map(|(a, b)| (*a - *b).length_squared());
    let fastest = moved.fold(0.0, f64::max).sqrt();
    l.seen.clone_from(&l.x);
    for (k, c) in cols.iter_mut().enumerate() {
        let turn = c.now.rotation.angle_between(c.prev.rotation);
        let mv = (c.now.translation - c.prev.translation).length() + turn * c.reach + fastest;
        for i in 0..l.skin.len() {
            let near = &mut l.near[k][i];
            near.slack -= mv;
            // look once before it can arrive: an open floor is as thin as nothing, and a point found behind it for the
            // first time would be taken for one that belongs there
            if near.slack > mv {
                continue;
            }
            let x = l.at(i, &l.x);
            let q = c.now.inverse_transform_point(x);
            let (d, n) = surface(
                c,
                q,
                (l.near[k][i].d < (4.0 * mv).max(0.05)).then_some(l.near[k][i].n),
            );
            l.near[k][i] = Near {
                slack: (d - GAP).max(0.0),
                q,
                n,
                d,
            };
            if d > GAP {
                continue;
            }
            let n = c.now.transform_vector(n);
            rep.touched = true;
            let (v, w) = l.skin[i];
            let own: f64 = (0..8).map(|k| w[k] * w[k] * l.w[v[k] as usize]).sum();
            let m = &meet[c.body];
            let com = out[c.body].com;
            let arm = (x - com).cross(n).length_squared() / (0.4 * c.reach * c.reach).max(1e-12);
            let sum = own + m.w * (1.0 + arm);
            let rel = x - l.at(i, &l.p) - c.slip(x);
            let depth = (GAP - d).min((-rel.dot(n)).max(0.0) + PUSH * dt);
            let slide = rel - n * rel.dot(n);
            let len = slide.length();
            let mut fix = n * depth;
            if len > 1e-15 {
                fix -= slide * ((l.fric * c.fric).sqrt() * depth / len).min(1.0);
            }
            let fix = fix / sum;
            for k in 0..8 {
                let j = v[k] as usize;
                l.x[j] += fix * (w[k] * l.w[j]);
            }
            if m.w > 0.0 {
                let j = fix / -dt;
                out[c.body].impulse += j;
                out[c.body].torque += (x - com).cross(j);
            }
        }
    }
}

/// The frames as positions of the render vertices in each object's own space, as cloth has them.
pub fn finish(
    set: &Setup,
    scene: &Scene,
    host: &Host,
    r: &crate::rigid::Rigid,
    frames: &[Vec<Vec<V3>>],
) -> Result<Vec<Vec<Vec<[f32; 3]>>>, PhysError> {
    let ns = set.world.substeps.max(1) as usize;
    let h = Hier::new(scene, &host.tracks, host.sample);
    let world = |id: kiln_ir::Id, f: usize| -> Mat4 {
        let over = |i: kiln_ir::Id| {
            let b = set
                .bodies
                .iter()
                .position(|b| b.id == i && b.body.kind == BodyKind::Active)?;
            Some(crate::setup::mat_of(
                &r.pose(b, (f * ns) as f64),
                &set.bodies[b].scale,
            ))
        };
        h.world(id, (set.start + f as i32) as f64, &over)
    };
    let one = |(s, fr): (&crate::setup::SoftSet, &Vec<Vec<V3>>)| {
        let c = &s.base;
        let mut o: Vec<Vec<[f32; 3]>> = vec![];
        for (f, x) in fr.iter().enumerate() {
            if f == 0 {
                // the mesh as written, not a round trip through the world
                o.push(
                    c.mesh
                        .data
                        .prims
                        .iter()
                        .flat_map(|p| p.positions.iter().copied())
                        .collect(),
                );
                continue;
            }
            let inv = math::mat4_affine_inverse(&world(c.id, f)).unwrap_or(math::IDENTITY);
            let own = |i: &u32| math::mat4_point(&inv, x[*i as usize].to_array()).map(|v| v as f32);
            o.push(c.mesh.of.iter().map(own).collect());
        }
        o
    };
    for (s, fr) in set.softs.iter().zip(frames) {
        if let Some(f) = fr.iter().position(|x| x.iter().any(|v| !v.is_finite())) {
            let m = format!(
                "soft body '{}' blew up at frame {}",
                s.base.name,
                set.start + f as i32
            );
            return Err(PhysError::new(
                m,
                "lower its stiffness=, or use a larger detail=",
            ));
        }
    }
    Ok(set.softs.iter().zip(frames).map(one).collect())
}

/// Can this mesh be a soft body?
pub fn check(x: &[V3], tris: &[[u32; 3]], b: &Body) -> Result<(), String> {
    Lump::new(x, tris, b, 0).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(r: f64) -> (Vec<V3>, Vec<[u32; 3]>) {
        let x = (0..8)
            .map(|b| V3::new((b & 1) as f64, (b >> 1 & 1) as f64, (b >> 2) as f64) * r)
            .collect();
        let t = vec![
            [0, 2, 1],
            [1, 2, 3],
            [4, 5, 6],
            [5, 7, 6],
            [0, 1, 4],
            [1, 5, 4],
            [2, 6, 3],
            [3, 6, 7],
            [0, 4, 2],
            [2, 4, 6],
            [1, 3, 5],
            [3, 7, 5],
        ];
        (x, t)
    }

    #[test]
    fn a_cube_is_full_and_rests_unstrained() {
        let (x, t) = cube(0.5);
        let b = Body {
            kind: BodyKind::Soft,
            detail: Some(0.125),
            density: 1000.0,
            ..Body::default()
        };
        let (mut l, boxes, _) = Lump::new(&x, &t, &b, 0).unwrap();
        assert_eq!(boxes, 64);
        assert!((l.rest - 0.125).abs() < 1e-9 && (l.volume() - l.rest).abs() < 1e-9);
        assert!((l.w.iter().map(|w| 1.0 / w).sum::<f64>() - 125.0).abs() < 1e-6);
        assert!((0..8).all(|i| (l.at(i, &l.x) - x[i]).length() < 1e-9));
        // at rest it stays (the two constraints pull against each other a little)
        let was = l.x.clone();
        (0..20).for_each(|_| l.solve(1e-3));
        let off =
            l.x.iter()
                .zip(&was)
                .map(|(a, b)| (*a - *b).length())
                .fold(0.0, f64::max);
        assert!(off < 2e-3, "{off}");
        assert!(
            (l.volume() / l.rest - 1.0).abs() < 0.01,
            "{}",
            l.volume() / l.rest
        );
    }

    #[test]
    fn flattened_it_finds_back() {
        let (x, t) = cube(0.2);
        let b = Body {
            kind: BodyKind::Soft,
            detail: Some(0.05),
            density: 1000.0,
            ..Body::default()
        };
        let mut l = Lump::new(&x, &t, &b, 0).unwrap().0;
        // squashed through itself
        l.x.iter_mut().for_each(|p| p.z *= -0.2);
        for _ in 0..4000 {
            l.p = l.x.clone();
            for i in 0..l.x.len() {
                l.x[i] += l.v[i] * 1e-3;
            }
            l.solve(1e-3);
            for i in 0..l.x.len() {
                l.v[i] = (l.x[i] - l.p[i]) * (0.995 / 1e-3);
            }
        }
        assert!(
            (l.volume() / l.rest - 1.0).abs() < 0.02,
            "{}",
            l.volume() / l.rest
        );
    }
}

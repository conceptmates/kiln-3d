//! Cloth: XPBD with small steps (one Gauss-Seidel sweep per step, many steps per frame; Macklin et al. 2019).
//!
//! * stretch: a distance constraint per edge, stiffness from the fabric's membrane stiffness (N/m);
//! * shear: the diagonals of quad cells, both of them, softer;
//! * bend: dihedral angles, energy `3 k |e|² / A (θ - θ₀)²` so the drape does not depend on the mesh size;
//! * colliders: vertices and triangle centres are kept `thickness` off every rigid body's surface, with friction;
//! * self-collision: vertices are kept `thickness` off the triangles, on the side they came from;
//! * wind: pressure drag per triangle relative to the moving air.
use crate::rigid::Rigid;
use crate::setup::{Follow, Hier, Setup, V3};
use crate::{ClothReport, Host, Motion, PhysError, Report};
use kiln_ir::math::{self, Mat4};
use kiln_ir::phys::BodyKind;
use kiln_ir::Scene;
use rapier3d_f64::prelude::{Pose, SharedShape};
use std::collections::HashMap;

/// Target stretch from the solver's own softness, as a share of the edge length (see [`auto_steps`]).
const STRAIN: f64 = 0.0025;
/// Fastest push out of an overlap, m/s.
const PUSH: f64 = 0.5;
/// Air density, kg/m³.
const AIR: f64 = 1.2;
/// Pressure drag of a plate.
const DRAG: f64 = 1.2;
/// Internal friction as a kinematic viscosity, m²/s.
const VISC: f64 = 1e-3;

/// Steps between two bending solves.
const BEND: usize = 2;

/// Distance constraint.
#[derive(Clone, Copy)]
struct Dist {
    a: u32,
    b: u32,
    len: f64,
    /// Compliance, m/N.
    c: f64,
}

/// Dihedral constraint on the edge `v[0] v[1]` with the opposite vertices `v[2]`, `v[3]`.
#[derive(Clone, Copy)]
struct Bend {
    v: [u32; 4],
    rest: f64,
    c: f64,
}

/// An edge and, per triangle on it, the opposite vertex and the area.
type EdgeTris = ((u32, u32), Vec<(u32, f64)>);

/// Dihedral angle and its gradients (Bridson et al. 2003).
fn dihedral(x: [V3; 4]) -> Option<(f64, [V3; 4])> {
    let e = x[1] - x[0];
    let l = e.length();
    let n1 = (x[2] - x[0]).cross(x[2] - x[1]);
    let n2 = (x[3] - x[1]).cross(x[3] - x[0]);
    let (a, b) = (n1.length_squared(), n2.length_squared());
    if l < 1e-12 || a < 1e-24 || b < 1e-24 {
        return None;
    }
    let (u, w) = (n1 / a, n2 / b);
    let th = (n1.cross(n2).dot(e) / l).atan2(n1.dot(n2));
    let g2 = u * -l;
    let g3 = w * -l;
    let g0 = u * -((x[2] - x[1]).dot(e) / l) - w * ((x[3] - x[1]).dot(e) / l);
    let g1 = u * ((x[2] - x[0]).dot(e) / l) + w * ((x[3] - x[0]).dot(e) / l);
    Some((th, [g0, g1, g2, g3]))
}

/// All cloths as one particle system, so that they also collide with each other.
#[derive(Default)]
struct Sys {
    x: Vec<V3>,
    p: Vec<V3>,
    v: Vec<V3>,
    /// Inverse mass (0 = pinned).
    w: Vec<f64>,
    thick: Vec<f64>,
    fric: Vec<f64>,
    damp: Vec<f64>,
    dist: Vec<Dist>,
    /// `dist[..stretch]` are edges, the rest shear diagonals.
    stretch: usize,
    bend: Vec<Bend>,
    tris: Vec<[u32; 3]>,
    selfc: Vec<bool>,
    /// Rest edge length, m, per vertex (shortest edge at it).
    edge: Vec<f64>,
    /// Acceleration by the air, updated once per rigid step.
    air: Vec<V3>,
}

/// Steps per frame that keep the stretch of a hanging sheet near [`STRAIN`]: with one sweep per step, the top edge of
/// `n` rows carries their weight at a stretch of `2 n g dt²`.
pub fn auto_steps(height: f64, cell: f64, g: f64, fps: f64) -> u32 {
    let dt = (STRAIN * cell * cell / (2.0 * g.max(1.0) * height.max(cell))).sqrt();
    ((1.0 / (fps * dt)).ceil() as u32).clamp(20, 600)
}

impl Sys {
    fn add(&mut self, set: &Setup, k: usize) {
        let c = &set.cloths[k];
        let v = c.cloth.values();
        let base = self.x.len() as u32;
        let n = c.x.len();
        let x = &c.x;
        let at = |i: u32| x[i as usize];
        let area = |t: &[u32; 3]| (at(t[1]) - at(t[0])).cross(at(t[2]) - at(t[0])).length() / 2.0;
        let mut mass = vec![0.0; n];
        for t in &c.mesh.tris {
            let m = area(t) * v.density as f64 / 3.0;
            t.iter().for_each(|i| mass[*i as usize] += m);
        }
        let mut w: Vec<f64> = mass.iter().map(|m| 1.0 / m.max(1e-9)).collect();
        c.pins.iter().for_each(|p| w[p.0 as usize] = 0.0);
        // edge -> its triangles' opposite vertices and areas, in first-seen order (deterministic)
        let mut ix: HashMap<(u32, u32), usize> = HashMap::new();
        let mut es: Vec<EdgeTris> = vec![];
        for t in &c.mesh.tris {
            for i in 0..3 {
                let (a, b, o) = (t[i], t[(i + 1) % 3], t[(i + 2) % 3]);
                let key = (a.min(b), a.max(b));
                let e = *ix.entry(key).or_insert_with(|| {
                    es.push((key, vec![]));
                    es.len() - 1
                });
                es[e].1.push((o, area(t)));
            }
        }
        let len = |a: u32, b: u32| (at(a) - at(b)).length();
        let mut edge = vec![f64::MAX; n];
        let (mut st, mut sh) = (vec![], vec![]);
        for ((a, b), o) in &es {
            let (a, b, l) = (*a, *b, len(*a, *b));
            let ar: f64 = o.iter().map(|x| x.1).sum();
            // a spring of stiffness k A / l² stores the membrane energy ½ k ε² A
            let comp = |k: f32, l: f64| l * l / (k.max(1e-6) as f64 * ar);
            // the diagonal of a quad cell: longest edge of both triangles, right angles opposite
            let diag = o.len() == 2
                && o.iter().all(|(o, _)| {
                    let (p, q) = (at(a) - at(*o), at(b) - at(*o));
                    p.dot(q).abs() < 0.2 * p.length() * q.length()
                });
            if diag {
                sh.push(Dist {
                    a: a + base,
                    b: b + base,
                    len: l,
                    c: comp(v.shear, l),
                });
                let (c, d) = (o[0].0, o[1].0);
                let l = len(c, d);
                sh.push(Dist {
                    a: c + base,
                    b: d + base,
                    len: l,
                    c: comp(v.shear, l),
                });
            } else {
                st.push(Dist {
                    a: a + base,
                    b: b + base,
                    len: l,
                    c: comp(v.stretch, l),
                });
                for i in [a, b] {
                    edge[i as usize] = edge[i as usize].min(l);
                }
            }
            if o.len() == 2 && v.bend > 0.0 {
                let q = [a, b, o[0].0, o[1].0];
                if let Some((rest, _)) = dihedral(q.map(at)) {
                    let k = 2.0 * 3.0 * v.bend as f64 * l * l / ar;
                    self.bend.push(Bend {
                        v: q.map(|i| i + base),
                        rest,
                        c: 1.0 / k,
                    });
                }
            }
        }
        let old = self.dist.split_off(self.stretch);
        self.dist.extend(st);
        self.stretch = self.dist.len();
        self.dist.extend(old);
        self.dist.extend(sh);
        self.tris
            .extend(c.mesh.tris.iter().map(|t| t.map(|i| i + base)));
        self.x.extend(x);
        self.p.extend(x);
        self.v.extend(vec![V3::ZERO; n]);
        self.air.extend(vec![V3::ZERO; n]);
        self.w.extend(w);
        self.thick.extend(vec![v.thickness as f64; n]);
        self.fric.extend(vec![v.friction as f64; n]);
        self.damp
            .extend(vec![c.cloth.damping.unwrap_or(0.1) as f64; n]);
        self.selfc.extend(vec![!c.cloth.no_self; n]);
        self.edge.extend(
            edge.iter()
                .map(|e| if *e == f64::MAX { c.mesh.cell } else { *e }),
        );
    }

    /// One sweep over the distance constraints; `lam` carries their multipliers between the sweeps of a step.
    fn solve_dist(&mut self, dt: f64, lam: &mut [f64], back: bool) {
        let n = self.dist.len();
        for k in 0..n {
            let k = if back { n - 1 - k } else { k };
            let d = &self.dist[k];
            let (a, b) = (d.a as usize, d.b as usize);
            let (wa, wb) = (self.w[a], self.w[b]);
            let e = self.x[a] - self.x[b];
            let l = e.length();
            if wa + wb == 0.0 || l < 1e-12 {
                continue;
            }
            let al = d.c / (dt * dt);
            let dl = (d.len - l - al * lam[k]) / (wa + wb + al);
            lam[k] += dl;
            let g = e * (dl / l);
            self.x[a] += g * wa;
            self.x[b] -= g * wb;
        }
    }

    /// Every [`BEND`] steps, with the impulse of all of them: bending is soft next to stretch, and the dihedral
    /// angles cost the most.
    fn solve_bend(&mut self, dt: f64) {
        let dt2 = dt * dt * BEND as f64;
        for b in &self.bend {
            let v = b.v.map(|i| i as usize);
            let w = v.map(|i| self.w[i]);
            let Some((th, g)) = dihedral(v.map(|i| self.x[i])) else {
                continue;
            };
            let mut c = th - b.rest;
            if c > std::f64::consts::PI {
                c -= std::f64::consts::TAU;
            } else if c < -std::f64::consts::PI {
                c += std::f64::consts::TAU;
            }
            let s: f64 = (0..4).map(|i| w[i] * g[i].length_squared()).sum();
            if s == 0.0 {
                continue;
            }
            let l = -c / (s + b.c / dt2);
            for i in 0..4 {
                self.x[v[i]] += g[i] * (l * w[i]);
            }
        }
    }

    /// Wind and still-air drag.
    fn wind(&mut self, set: &Setup, t: f64) {
        let p = &set.world;
        let wind = V3::new(p.wind[0] as f64, p.wind[1] as f64, p.wind[2] as f64);
        let speed = wind.length();
        self.air.iter_mut().for_each(|a| *a = V3::ZERO);
        for tr in &self.tris {
            let i = tr.map(|i| i as usize);
            let q = i.map(|i| self.x[i]);
            let n = (q[1] - q[0]).cross(q[2] - q[0]);
            let area = n.length() / 2.0;
            if area < 1e-14 {
                continue;
            }
            let n = n / (2.0 * area);
            let mut air = wind;
            if p.gust > 0.0 && speed > 0.0 {
                let c = (q[0] + q[1] + q[2]) / 3.0;
                air += gust(c - wind * t, t, p.seed) * (speed * p.gust as f64);
            }
            let r = air - (self.v[i[0]] + self.v[i[1]] + self.v[i[2]]) / 3.0;
            // pressure on the face the air meets
            let f = n * (0.5 * AIR * DRAG * area * r.length() * r.dot(n) / 3.0);
            for k in i {
                self.air[k] += f * self.w[k];
            }
        }
    }
}

/// Smooth noise: three octave-free components in about -1..1, metres and seconds in.
pub(crate) fn gust(p: V3, t: f64, seed: u32) -> V3 {
    let cell = |i: i64, j: i64, k: i64, l: i64, c: u64| {
        let mut h = seed as u64 ^ 0x9E3779B97F4A7C15 ^ c.wrapping_mul(0xD6E8FEB86659FD93);
        for v in [i, j, k, l] {
            h = (h ^ v as u64).wrapping_mul(0xBF58476D1CE4E5B9);
            h ^= h >> 29;
        }
        h = h.wrapping_mul(0x94D049BB133111EB);
        (h >> 40) as f64 / (1u64 << 23) as f64 - 1.0
    };
    // eddies of about 0.7 m that change in about 0.8 s
    let q = [p.x / 0.7, p.y / 0.7, p.z / 0.7, t / 0.8];
    let f = q.map(|v| v.floor());
    let s: [f64; 4] = std::array::from_fn(|i| {
        let u = q[i] - f[i];
        u * u * (3.0 - 2.0 * u)
    });
    let mut out = [0.0; 3];
    for (c, o) in out.iter_mut().enumerate() {
        for m in 0..16u32 {
            let b: [i64; 4] = std::array::from_fn(|i| (m >> i & 1) as i64);
            let w: f64 = (0..4)
                .map(|i| if b[i] == 1 { s[i] } else { 1.0 - s[i] })
                .product();
            let g: [i64; 4] = std::array::from_fn(|i| f[i] as i64 + b[i]);
            *o += w * cell(g[0], g[1], g[2], g[3], c as u64);
        }
    }
    V3::new(out[0], out[1], out[2])
}

/// Contact memory of one sample against one collider, in the collider's frame.
#[derive(Clone, Copy)]
pub(crate) struct Near {
    /// Path the sample may still travel before it has to be looked at again.
    pub slack: f64,
    pub q: V3,
    pub n: V3,
    pub d: f64,
}

/// One collision shape of a body.
pub(crate) struct Col {
    pub body: usize,
    pub at: Pose,
    shape: SharedShape,
    /// The shape has an inside.
    solid: bool,
    /// Largest distance of its surface from the body origin.
    pub reach: f64,
    near: Vec<Near>,
    pub fric: f64,
    pub now: Pose,
    pub prev: Pose,
    active: bool,
}

/// Signed distance and outward normal at `q` (shape frame).
pub(crate) fn surface(c: &Col, q: V3, old: Option<V3>) -> (f64, V3) {
    let p = c.shape.project_local_point(q, false);
    let e = q - p.point;
    let l = e.length();
    if l < 1e-12 {
        return (0.0, old.unwrap_or(V3::Z));
    }
    let n = e / l;
    if c.solid {
        return if p.is_inside { (-l, -n) } else { (l, n) };
    }
    // an open surface has two sides: stay on the one the sample was on
    match old {
        Some(o) if o.dot(n) < -0.2 => (-l, -n),
        _ => (l, n),
    }
}

impl Col {
    /// Shape `shape` of body `body` standing at `pose`; `at`: the shape in the body.
    pub fn new(
        body: usize,
        at: Pose,
        shape: SharedShape,
        solid: bool,
        fric: f64,
        pose: Pose,
    ) -> Col {
        let b = shape.compute_local_aabb();
        let now = pose * at;
        Col {
            body,
            at,
            solid,
            reach: at.translation.length() + b.mins.length().max(b.maxs.length()),
            shape,
            near: vec![],
            fric,
            now,
            prev: now,
            active: true,
        }
    }

    /// Displacement of the surface point under `x` during this step.
    pub fn slip(&self, x: V3) -> V3 {
        x - self
            .prev
            .transform_point(self.now.inverse_transform_point(x))
    }

    /// Signed distance and world normal at `x`, from the memory while it is good.
    fn query(&mut self, i: usize, x: V3) -> (f64, V3) {
        let q = self.now.inverse_transform_point(x);
        let m = self.near[i];
        let r = q - m.q;
        if m.d != f64::MAX && r.length_squared() < 9e-8 {
            // within 0.3 mm of the last look-up the surface is a plane
            return (m.d + m.n.dot(r), self.now.transform_vector(m.n));
        }
        let (d, n) = surface(self, q, (m.d < 0.05).then_some(m.n));
        self.near[i] = Near {
            slack: 0.0,
            q,
            n,
            d,
        };
        (d, self.now.transform_vector(n))
    }
}

/// A vertex near a triangle, and the side it is on.
#[derive(Clone, Copy)]
struct Pair {
    v: u32,
    t: u32,
    s: f64,
}

/// Barycentric coordinates of the point of triangle `t` closest to `p`; `true` when it is inside the triangle.
fn closest(p: V3, t: [V3; 3]) -> ([f64; 3], bool) {
    let (ab, ac, ap) = (t[1] - t[0], t[2] - t[0], p - t[0]);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return ([1.0, 0.0, 0.0], false);
    }
    let bp = p - t[1];
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return ([0.0, 1.0, 0.0], false);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return ([1.0 - v, v, 0.0], false);
    }
    let cp = p - t[2];
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return ([0.0, 0.0, 1.0], false);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return ([1.0 - w, 0.0, w], false);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return ([0.0, 1.0 - w, w], false);
    }
    let s = 1.0 / (va + vb + vc);
    ([va * s, vb * s, vc * s], true)
}

fn cell_of(p: V3, h: f64) -> [i32; 3] {
    p.to_array().map(|x| (x / h).floor() as i32)
}

/// Triangles by grid cell.
fn grid(s: &Sys, h: f64, r: f64) -> HashMap<[i32; 3], Vec<u32>> {
    let mut g: HashMap<[i32; 3], Vec<u32>> = HashMap::with_capacity(s.tris.len() * 2);
    for (k, t) in s.tris.iter().enumerate() {
        let q = t.map(|i| s.x[i as usize]);
        let lo = cell_of(q[0].min(q[1]).min(q[2]) - V3::splat(r), h);
        let hi = cell_of(q[0].max(q[1]).max(q[2]) + V3::splat(r), h);
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    g.entry([x, y, z]).or_default().push(k as u32);
                }
            }
        }
    }
    g
}

/// Vertices in a hashed grid: `items[start[h]..start[h + 1]]` are the vertices whose cell hashes to `h`.
struct Points {
    h: f64,
    mask: usize,
    start: Vec<u32>,
    items: Vec<(u32, [i32; 3])>,
}

fn slot(c: [i32; 3], mask: usize) -> usize {
    let h = (c[0] as u32).wrapping_mul(73856093)
        ^ (c[1] as u32).wrapping_mul(19349663)
        ^ (c[2] as u32).wrapping_mul(83492791);
    (h ^ (h >> 15)) as usize & mask
}

impl Points {
    fn new(s: &Sys, h: f64) -> Points {
        let mask = (s.x.len() * 2).next_power_of_two() - 1;
        let cells: Vec<[i32; 3]> = s.x.iter().map(|p| cell_of(*p, h)).collect();
        let mut start = vec![0u32; mask + 2];
        cells.iter().for_each(|c| start[slot(*c, mask) + 1] += 1);
        (0..=mask).for_each(|i| start[i + 1] += start[i]);
        let mut at = start.clone();
        let mut items = vec![(0, [0; 3]); cells.len()];
        for (i, c) in cells.iter().enumerate() {
            let k = slot(*c, mask);
            items[at[k] as usize] = (i as u32, *c);
            at[k] += 1;
        }
        Points {
            h,
            mask,
            start,
            items,
        }
    }
}

/// Vertex-triangle pairs within `r`, sorted; a pair that is already known keeps its side.
fn pairs(s: &Sys, h: f64, r: f64, old: &[Pair]) -> Vec<Pair> {
    let g = Points::new(s, h);
    let mut out: Vec<Pair> = Vec::with_capacity(old.len() + 64);
    for (t, tr) in s.tris.iter().enumerate() {
        if !s.selfc[tr[0] as usize] {
            continue;
        }
        let q = tr.map(|i| s.x[i as usize]);
        let (lo, hi) = (
            q[0].min(q[1]).min(q[2]) - V3::splat(r),
            q[0].max(q[1]).max(q[2]) + V3::splat(r),
        );
        let (a, b) = (cell_of(lo, g.h), cell_of(hi, g.h));
        for x in a[0]..=b[0] {
            for y in a[1]..=b[1] {
                for z in a[2]..=b[2] {
                    let k = slot([x, y, z], g.mask);
                    for (v, c) in &g.items[g.start[k] as usize..g.start[k + 1] as usize] {
                        let p = s.x[*v as usize];
                        if *c != [x, y, z]
                            || p.cmplt(lo).any()
                            || p.cmpgt(hi).any()
                            || tr.contains(v)
                            || !s.selfc[*v as usize]
                        {
                            continue;
                        }
                        let (b, _) = closest(p, q);
                        let e = p - (q[0] * b[0] + q[1] * b[1] + q[2] * b[2]);
                        if e.length_squared() <= r * r {
                            let n = (q[1] - q[0]).cross(q[2] - q[0]);
                            let sd = if n.dot(p - q[0]) >= 0.0 { 1.0 } else { -1.0 };
                            out.push(Pair {
                                v: *v,
                                t: t as u32,
                                s: sd,
                            });
                        }
                    }
                }
            }
        }
    }
    let key = |p: &Pair| (p.v as u64) << 32 | p.t as u64;
    out.sort_unstable_by_key(key);
    let mut k = 0;
    for p in &mut out {
        while k < old.len() && key(&old[k]) < key(p) {
            k += 1;
        }
        if k < old.len() && key(&old[k]) == key(p) {
            p.s = old[k].s;
        }
    }
    out
}

/// Move the corrections `d` (length) along `n` between a vertex and a triangle point, with friction.
fn hit(s: &mut Sys, v: usize, t: [usize; 3], b: [f64; 3], n: V3, depth: f64, dt: f64) {
    let wt: f64 = (0..3).map(|k| b[k] * b[k] * s.w[t[k]]).sum();
    let sum = s.w[v] + wt;
    if sum == 0.0 {
        return;
    }
    let mv = |s: &Sys, i: usize| s.x[i] - s.p[i];
    let rel = mv(s, v) - (mv(s, t[0]) * b[0] + mv(s, t[1]) * b[1] + mv(s, t[2]) * b[2]);
    let depth = depth.min((-rel.dot(n)).max(0.0) + PUSH * dt);
    let slide = rel - n * rel.dot(n);
    let l = slide.length();
    let mu = (s.fric[v] * s.fric[t[0]]).sqrt();
    let mut c = n * depth;
    if l > 1e-15 {
        c -= slide * (mu * depth / l).min(1.0);
    }
    let c = c / sum;
    let wv = s.w[v];
    s.x[v] += c * wv;
    for k in 0..3 {
        let w = s.w[t[k]];
        s.x[t[k]] -= c * (b[k] * w);
    }
}

fn collide_self(s: &mut Sys, ps: &mut [Pair], dt: f64) {
    for p in ps {
        let v = p.v as usize;
        let t = s.tris[p.t as usize].map(|i| i as usize);
        let q = t.map(|i| s.x[i]);
        let x = s.x[v];
        // a fold cannot be tighter than the mesh
        let h = s.thick[v].max(s.thick[t[0]]).min(0.5 * s.edge[v]);
        let n = (q[1] - q[0]).cross(q[2] - q[0]).normalize_or_zero();
        let sd = n.dot(x - q[0]);
        if sd * p.s > h {
            continue;
        }
        let (b, inside) = closest(x, q);
        if inside {
            hit(s, v, t, b, n * p.s, h - sd * p.s, dt);
        } else {
            // beside the triangle: it has no side to be on
            p.s = if sd >= 0.0 { 1.0 } else { -1.0 };
            let e = x - (q[0] * b[0] + q[1] * b[1] + q[2] * b[2]);
            let l = e.length();
            if l < h && l > 1e-9 {
                hit(s, v, t, b, e / l, h - l, dt);
            }
        }
    }
}

/// Push one sample (a vertex, or a triangle's centre) out of a collider.
fn touch(s: &mut Sys, c: &mut Col, i: usize, on: &[usize], dt: f64) {
    let f = 1.0 / on.len() as f64;
    let sum: f64 = on.iter().map(|k| s.w[*k] * f * f).sum();
    if sum == 0.0 {
        c.near[i].slack = f64::MAX;
        return;
    }
    let x = on.iter().map(|k| s.x[*k]).sum::<V3>() * f;
    let h = s.thick[on[0]];
    let (d, n) = c.query(i, x);
    if d > h {
        c.near[i].slack = d - h;
        return;
    }
    let p = on.iter().map(|k| s.p[*k]).sum::<V3>() * f;
    let rel = x - p - c.slip(x);
    let depth = (h - d).min((-rel.dot(n)).max(0.0) + PUSH * dt);
    let slide = rel - n * rel.dot(n);
    let l = slide.length();
    let mut mv = n * depth;
    if l > 1e-15 {
        mv -= slide * ((s.fric[on[0]] * c.fric).sqrt() * depth / l).min(1.0);
    }
    for k in on {
        let w = s.w[*k] * f / sum;
        s.x[*k] += mv * w;
    }
    c.near[i].slack = 0.0;
}

fn collide_bodies(s: &mut Sys, cols: &mut [Col], dt: f64) {
    let nv = s.x.len();
    let step: Vec<f64> = (0..nv).map(|i| (s.x[i] - s.p[i]).length()).collect();
    for c in cols.iter_mut().filter(|c| c.active) {
        // how far any point of the surface moved
        let turn = c.now.rotation.angle_between(c.prev.rotation);
        let mv = (c.now.translation - c.prev.translation).length() + turn * c.reach;
        #[allow(clippy::needless_range_loop)]
        for i in 0..nv {
            let k = &mut c.near[i].slack;
            *k -= step[i] + mv;
            if *k <= 0.0 {
                touch(s, c, i, &[i], dt);
            }
        }
        for t in 0..s.tris.len() {
            let tr = s.tris[t].map(|i| i as usize);
            let k = &mut c.near[nv + t].slack;
            *k -= step[tr[0]].max(step[tr[1]]).max(step[tr[2]]) + mv;
            if *k <= 0.0 {
                touch(s, c, nv + t, &tr, dt);
            }
        }
    }
}

/// Simulate every cloth against the finished rigid motion.
pub fn simulate(
    set: &Setup,
    scene: &Scene,
    host: &Host,
    r: Rigid,
) -> Result<(Motion, Report), PhysError> {
    let mut rep = r.report.clone();
    let mut out = Motion {
        bodies: r.frames(set),
        cloths: vec![vec![]; set.cloths.len()],
    };
    if set.cloths.is_empty() {
        return Ok((out, rep));
    }
    let ns = set.world.substeps.max(1) as usize;
    let nf = set.frames();
    let mut s = Sys::default();
    let mut base = vec![];
    let g = V3::new(
        set.world.gravity[0] as f64,
        set.world.gravity[1] as f64,
        set.world.gravity[2] as f64,
    );
    let mut steps = 1;
    for (k, c) in set.cloths.iter().enumerate() {
        base.push(s.x.len());
        s.add(set, k);
        let lo = c.x.iter().fold(V3::splat(f64::MAX), |a, b| a.min(*b));
        let hi = c.x.iter().fold(V3::splat(f64::MIN), |a, b| a.max(*b));
        let size = (hi - lo).length() * if c.pins.is_empty() { 0.35 } else { 0.7 };
        // the structural edges of a square grid are shorter than the mean edge
        let cell = s.edge[base[k]..].iter().sum::<f64>() / c.x.len() as f64;
        steps = steps.max(
            c.cloth
                .substeps
                .unwrap_or_else(|| auto_steps(size, cell, g.length(), set.fps)),
        );
    }
    base.push(s.x.len());
    // whole cloth steps per rigid step, so poses line up
    let per = (steps as usize).div_ceil(ns).next_multiple_of(BEND);
    let dt = 1.0 / (set.fps * (ns * per) as f64);
    let nv = s.x.len();
    let far = Near {
        slack: 0.0,
        q: V3::ZERO,
        n: V3::Z,
        d: f64::MAX,
    };
    let mut cols: Vec<Col> = vec![];
    for (b, shapes) in r.shapes.iter().enumerate() {
        for (i, (at, sh)) in shapes.iter().enumerate() {
            let solid = !matches!(
                &set.bodies[b].geo[i],
                crate::setup::Geo::Mesh { closed: false, .. }
            );
            let fric = set.bodies[b].body.friction as f64;
            let mut c = Col::new(b, *at, sh.clone(), solid, fric, r.pose(b, 0.0));
            c.near = vec![far; nv + s.tris.len()];
            cols.push(c);
        }
    }
    // pins and the cloth objects themselves follow the hierarchy, simulated parents included
    let h = Hier::new(scene, &host.tracks, host.sample);
    let world = |id: kiln_ir::Id, k: f64| -> Mat4 {
        let over = |i: kiln_ir::Id| {
            let b = set
                .bodies
                .iter()
                .position(|b| b.id == i && b.body.kind == BodyKind::Active)?;
            Some(crate::setup::mat_of(&r.pose(b, k), &set.bodies[b].scale))
        };
        h.world(id, set.start as f64 + k / ns as f64, &over)
    };
    let mut pins: Vec<(usize, usize, [f64; 3])> = vec![];
    let mut follow: Vec<(kiln_ir::Id, bool)> = vec![];
    let bodyish = |i: kiln_ir::Id| {
        set.bodies
            .iter()
            .any(|b| b.id == i && b.body.kind == BodyKind::Active)
    };
    for (k, c) in set.cloths.iter().enumerate() {
        for (i, f) in &c.pins {
            let id = match f {
                Follow::Own => c.id,
                Follow::Obj(o) => *o,
            };
            let slot = follow.iter().position(|x| x.0 == id).unwrap_or_else(|| {
                follow.push((id, h.moves(id, &bodyish)));
                follow.len() - 1
            });
            let inv = math::mat4_affine_inverse(&world(id, 0.0)).ok_or_else(|| {
                PhysError::new(
                    format!("cloth '{}': a pinned object has zero scale", c.name),
                    "scale > 0",
                )
            })?;
            pins.push((
                base[k] + *i as usize,
                slot,
                math::mat4_point(&inv, c.x[*i as usize].to_array()),
            ));
        }
    }
    let to_local = |k: usize, x: &[V3], at: f64| -> Vec<[f32; 3]> {
        let c = &set.cloths[k];
        let inv = math::mat4_affine_inverse(&world(c.id, at)).unwrap_or(math::IDENTITY);
        c.mesh
            .of
            .iter()
            .map(|i| math::mat4_point(&inv, x[*i as usize].to_array()).map(|v| v as f32))
            .collect()
    };
    for k in 0..set.cloths.len() {
        // frame 0 is the mesh as written, not a round trip through the world
        out.cloths[k].push(
            set.cloths[k]
                .mesh
                .data
                .prims
                .iter()
                .flat_map(|p| p.positions.iter().copied())
                .collect(),
        );
    }
    let thick = s.thick.iter().fold(0f64, |a, b| a.max(*b));
    let hgrid = (s.edge.iter().sum::<f64>() / nv as f64 * 1.5).max(4.0 * thick);
    // a wide margin makes the pair list last for many steps
    let margin = thick.max(0.35 * s.edge.iter().sum::<f64>() / nv as f64);
    let (mut ps, mut drift): (Vec<Pair>, f64) = (vec![], f64::MAX);
    let mut lam = vec![0.0; s.dist.len()];
    let any_self = s.selfc.iter().any(|x| *x);
    let mut depth = vec![0f64; set.cloths.len()];
    // a cloth that is not let go yet weighs nothing that could move
    let weight = s.w.clone();
    for (k, _) in set.cloths.iter().enumerate().filter(|c| c.1.release > 0) {
        s.w[base[k]..base[k + 1]].fill(0.0);
    }
    for f in 0..nf - 1 {
        for (k, c) in set.cloths.iter().enumerate() {
            if c.release > 0 && c.release == f {
                let r = base[k]..base[k + 1];
                s.w[r.clone()].copy_from_slice(&weight[r]);
            }
        }
        for k in 0..ns {
            let at = (f * ns + k) as f64;
            // colliders out of reach of the cloth for this rigid step are skipped
            let vmax =
                s.v.iter().fold(0f64, |a, v| a.max(v.length())) + g.length() * dt * per as f64;
            let grow = V3::splat(thick + 1.5 * vmax * dt * per as f64 + 0.01);
            let lo = s.x.iter().fold(V3::splat(f64::MAX), |a, b| a.min(*b)) - grow;
            let hi = s.x.iter().fold(V3::splat(f64::MIN), |a, b| a.max(*b)) + grow;
            for c in &mut cols {
                let next = r.pose(c.body, at + 1.0) * c.at;
                let (a, b) = (c.shape.compute_aabb(&c.now), c.shape.compute_aabb(&next));
                let was = c.active;
                c.active = a.mins.min(b.mins).cmple(hi).all() && a.maxs.max(b.maxs).cmpge(lo).all();
                if c.active && !was {
                    c.near.iter_mut().for_each(|n| *n = far);
                }
            }
            s.wind(set, (f * ns + k) as f64 / (set.fps * ns as f64));
            let moved: Vec<Option<(Mat4, Mat4)>> = follow
                .iter()
                .map(|(id, m)| m.then(|| (world(*id, at), world(*id, at + 1.0))))
                .collect();
            for sub in 0..per {
                let u = (sub + 1) as f64 / per as f64;
                for c in &mut cols {
                    c.prev = c.now;
                    c.now = r.pose(c.body, at + u) * c.at;
                }
                for i in 0..nv {
                    s.p[i] = s.x[i];
                    if s.w[i] > 0.0 {
                        let v = s.v[i] + (g + s.air[i]) * dt;
                        s.v[i] = v;
                        s.x[i] += v * dt;
                    }
                }
                for (i, slot, l) in &pins {
                    if let Some((a, b)) = &moved[*slot] {
                        let (a, b) = (math::mat4_point(a, *l), math::mat4_point(b, *l));
                        s.x[*i] = V3::from_array(a).lerp(V3::from_array(b), u);
                    }
                }
                lam.fill(0.0);
                s.solve_dist(dt, &mut lam, false);
                if sub % BEND == BEND - 1 {
                    s.solve_bend(dt);
                }
                s.solve_dist(dt, &mut lam, true);
                if any_self {
                    if drift > margin * 0.5 {
                        ps = pairs(&s, hgrid, thick + margin, &ps);
                        drift = 0.0;
                    }
                    collide_self(&mut s, &mut ps, dt);
                }
                collide_bodies(&mut s, &mut cols, dt);
                let mut mean = V3::ZERO;
                for i in 0..nv {
                    s.v[i] = (s.x[i] - s.p[i]) / dt;
                    mean += s.v[i];
                }
                mean /= nv as f64;
                let mut fastest = 0f64;
                for i in 0..nv {
                    fastest = fastest.max((s.v[i] - mean).length_squared());
                    let k = 1.0 / (1.0 + s.damp[i] * dt);
                    s.v[i] *= k;
                }
                // two points approach each other at most at twice the fastest speed relative to the mean
                drift += fastest.sqrt() * dt;
                for d in &s.dist[..s.stretch] {
                    let (a, b) = (d.a as usize, d.b as usize);
                    let (wa, wb) = (s.w[a], s.w[b]);
                    if wa + wb == 0.0 {
                        continue;
                    }
                    let j =
                        (s.v[b] - s.v[a]) * ((VISC * dt / (d.len * d.len)).min(0.25) / (wa + wb));
                    s.v[a] += j * wa;
                    s.v[b] -= j * wb;
                }
            }
        }
        let end = ((f + 1) * ns) as f64;
        for k in 0..set.cloths.len() {
            let x = &s.x[base[k]..base[k + 1]];
            if x.iter().any(|v| !v.is_finite()) {
                return Err(PhysError::new(
                    format!(
                        "cloth '{}' blew up at frame {}",
                        set.cloths[k].name,
                        set.start + f as i32 + 1
                    ),
                    "raise substeps= on the cloth line",
                ));
            }
            for c in cols.iter().filter(|c| c.active) {
                for (i, x) in x.iter().enumerate().filter(|(i, _)| s.w[base[k] + i] > 0.0) {
                    let m = &c.near[base[k] + i];
                    if m.d < thick {
                        let q = c.now.inverse_transform_point(*x);
                        let (d, _) = surface(c, q, Some(m.n));
                        depth[k] = depth[k].max(-d);
                    }
                }
            }
            out.cloths[k].push(to_local(k, x, end));
        }
    }
    for (k, c) in set.cloths.iter().enumerate() {
        let r = base[k]..base[k + 1];
        let (mut strain, mut tight) = ((0.0, 0f64, 0usize), ([0.0; 3], 0.0));
        for d in s.dist[..s.stretch]
            .iter()
            .filter(|d| r.contains(&(d.a as usize)))
        {
            let e = (s.x[d.a as usize] - s.x[d.b as usize]).length() / d.len - 1.0;
            if e > strain.1 {
                tight = (((s.x[d.a as usize] + s.x[d.b as usize]) / 2.0).to_array(), d.len);
            }
            strain = (strain.0 + e.max(0.0), strain.1.max(e), strain.2 + 1);
        }
        let touching = r
            .clone()
            .filter(|i| {
                cols.iter().any(|c| {
                    c.active
                        && c.near[*i].d < 2.0 * s.thick[*i]
                        && c.near[*i].slack <= 2.0 * s.thick[*i]
                })
            })
            .count();
        rep.cloths.push(ClothReport {
            name: c.name.clone(),
            verts: c.x.len(),
            tris: c.mesh.tris.len(),
            substeps: (per * ns) as u32,
            pinned: c.pins.len(),
            stretch: [strain.0 / strain.2.max(1) as f64, strain.1],
            tight,
            depth: depth[k],
            touching,
            crossings: crossings(&s, r.start as u32..r.end as u32, hgrid),
            speed: (s.v[r.clone()]
                .iter()
                .map(|v| v.length_squared())
                .sum::<f64>()
                / r.len() as f64)
                .sqrt(),
        });
    }
    Ok((out, rep))
}

/// Edges of the vertices `r` that pass through a triangle.
fn crossings(s: &Sys, r: std::ops::Range<u32>, h: f64) -> usize {
    let g = grid(s, h, 0.0);
    let mut n = 0;
    for d in s.dist[..s.stretch].iter().filter(|d| r.contains(&d.a)) {
        let (a, b) = (s.x[d.a as usize], s.x[d.b as usize]);
        let mut seen: Vec<u32> = [a, (a + b) / 2.0, b]
            .iter()
            .filter_map(|p| g.get(&cell_of(*p, h)))
            .flatten()
            .copied()
            .collect();
        seen.sort_unstable();
        seen.dedup();
        let cut = seen.iter().any(|t| {
            let t = s.tris[*t as usize];
            if t.contains(&d.a) || t.contains(&d.b) {
                return false;
            }
            let q = t.map(|i| s.x[i as usize]);
            let vol = |a: V3, b: V3, c: V3, d: V3| (b - a).cross(c - a).dot(d - a);
            let (u, v) = (vol(q[0], q[1], q[2], a), vol(q[0], q[1], q[2], b));
            let w = [0, 1, 2].map(|k| vol(a, b, q[k], q[(k + 1) % 3]));
            u * v < 0.0 && (w.iter().all(|x| *x > 0.0) || w.iter().all(|x| *x < 0.0))
        });
        n += cut as usize;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dihedral_gradient_matches_finite_differences() {
        let x = [
            V3::new(0.0, 0.0, 0.0),
            V3::new(1.0, 0.1, 0.0),
            V3::new(0.4, 1.0, 0.3),
            V3::new(0.6, -0.8, 0.5),
        ];
        let (_, g) = dihedral(x).unwrap();
        for i in 0..4 {
            for k in 0..3 {
                let h = 1e-6;
                let mut a = x;
                let mut b = x;
                a[i][k] += h;
                b[i][k] -= h;
                let d = (dihedral(a).unwrap().0 - dihedral(b).unwrap().0) / (2.0 * h);
                assert!(
                    (d - g[i][k]).abs() < 1e-6,
                    "v{i} axis {k}: {d} vs {}",
                    g[i][k]
                );
            }
        }
    }
}

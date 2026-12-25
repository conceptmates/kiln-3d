// SPDX-FileCopyrightText: 2011-2026 Blender Authors
// SPDX-License-Identifier: GPL-2.0-or-later
//
// Behaviour follows Blender 5.3.1: source/blender/nodes/geometry/nodes/ (extrude_mesh, scale_elements,
// curve primitives, trim, curve_to_points, instance transforms), nodes/shader (map_range, noise) and
// blenlib/intern/noise.cc (Perlin noise, fractal, distortion).
//! More nodes: values (map, mix, switch, compare, noise, align, nearest), faces (extrude, scale, subdivide,
//! delete, weld, shade), curves (spiral, star, rectangle, arc, Bezier, trim, fill) and moving instances.
use crate::eval::{normals_min_twist, tangents};
use crate::field::{as_b, as_f, as_i, as_v, Ctx, Field};
use crate::geom::*;
use crate::hash::{hash2, hash3, to_01};
use std::collections::HashMap;
use std::sync::Arc;

/// A function of value columns (`Field::Call`).
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Map Range: interpolation, clamp. Value, from min, from max, to min, to max, steps.
    Map(String, bool),
    /// a, b, factor.
    Mix,
    /// off, on, switch.
    Switch,
    /// a, b, epsilon.
    Compare(String),
    /// a, b.
    Bool(String),
    /// Colour (else grey). Vector, scale, detail, roughness, lacunarity, distortion.
    Noise(bool),
    /// Main axis, axis it may turn about. Rotation, factor, vector.
    Align(usize, Option<usize>),
    /// Distance (else position) to the nearest place of a surface. Position.
    Near(Arc<Near>, bool),
    /// Feature, metric, output (distance, colour, position). Vector, scale, detail, roughness, lacunarity,
    /// smoothness, exponent, randomness.
    Voronoi(u32, u32, u8),
    /// Output (hit, position, normal, distance, value). Start, direction, length.
    Ray(Arc<Sampled>, u8),
    /// The values of another geometry, by number; numbers past the end are held at it (else give 0). Index.
    Pick(Arc<Col>, bool),
    /// Number of the nearest point, or of the face that is nearest. Position.
    Nearest(Arc<Near>, bool),
    /// The value at the nearest place of a surface (else: there is one). Position.
    Surface(Arc<Sampled>, bool),
}

pub const MAP_MODE: &[&str] = &["linear", "stepped", "smooth", "smoother"];
pub const COMPARE_OPS: &[&str] = &["lt", "le", "gt", "ge", "eq", "ne"];
pub const BOOL_OPS: &[&str] = &["and", "or", "not", "nand", "nor", "xnor", "xor"];
pub const AXIS: &[&str] = &["x", "y", "z"];
pub const PIVOT: &[&str] = &["auto", "x", "y", "z"];
pub const DOMAIN: &[&str] = &["points", "faces", "instances"];
pub const NEAR_TO: &[&str] = &["faces", "points"];
pub const FEATURE: &[&str] = &["f1", "f2", "smooth", "edge"];
pub const METRIC: &[&str] = &["euclid", "manhattan", "chebychev", "minkowski"];
pub const ON: &[&str] = &["1", "0"];

/// `op` on its columns, each `n` long.
pub fn call(op: &Op, c: Vec<Col>, n: usize) -> Col {
    let mut it = c.into_iter();
    let mut next = || it.next().unwrap_or(Col::F(vec![0.0; n]));
    match op {
        Op::Voronoi(feature, metric, out) => {
            let at = as_v(next());
            let v = [0; 7].map(|_| as_f(next()));
            let one = |i: usize| {
                let [scale, detail, rough, lac, smooth, exp, random] = v.each_ref().map(|c| c[i]);
                let (feature, metric) = (*feature, *metric);
                kiln_mat::Voronoi {
                    feature,
                    metric,
                    scale,
                    detail,
                    rough,
                    lac,
                    smooth,
                    exp,
                    random,
                }
                .at(at[i])
            };
            match out {
                0 => Col::F((0..n).map(|i| one(i).0).collect()),
                1 => Col::V((0..n).map(|i| one(i).1).collect()),
                _ => Col::V((0..n).map(|i| one(i).2).collect()),
            }
        }
        Op::Ray(s, out) => {
            let (o, d, l) = (as_v(next()), as_v(next()), as_f(next()));
            let hit: Vec<_> = (0..n).map(|i| s.near.ray(o[i], norm(d[i]), l[i])).collect();
            let place =
                |h: &Option<(usize, f32)>, i: usize| h.map(|h| add(o[i], mul(norm(d[i]), h.1)));
            match out {
                0 => Col::B(hit.iter().map(Option::is_some).collect()),
                1 => Col::V(
                    hit.iter()
                        .enumerate()
                        .map(|(i, h)| place(h, i).unwrap_or([0.0; 3]))
                        .collect(),
                ),
                2 => Col::V(
                    hit.iter()
                        .map(|h| h.map_or([0.0; 3], |h| s.near.normal(h.0)))
                        .collect(),
                ),
                3 => Col::F(
                    hit.iter()
                        .zip(&l)
                        .map(|(h, l)| h.map_or(*l, |h| h.1))
                        .collect(),
                ),
                _ => s.values(
                    hit.iter()
                        .enumerate()
                        .map(|(i, h)| Some((h.as_ref()?.0, place(h, i)?))),
                ),
            }
        }
        Op::Pick(c, hold) => {
            let last = c.len() as i64 - 1;
            let at = as_i(next()).into_iter().map(|i| match i64::from(i) {
                i if (0..=last).contains(&i) => Some(i as usize),
                i if *hold && last >= 0 => Some(i.clamp(0, last) as usize),
                _ => None,
            });
            fn pick<T: Copy + Default>(v: &[T], at: impl Iterator<Item = Option<usize>>) -> Vec<T> {
                at.map(|i| i.map_or(T::default(), |i| v[i])).collect()
            }
            match &**c {
                Col::F(v) => Col::F(pick(v, at)),
                Col::I(v) => Col::I(pick(v, at)),
                Col::V(v) => Col::V(pick(v, at)),
                Col::B(v) => Col::B(pick(v, at)),
            }
        }
        Op::Nearest(s, face) => {
            let one = |p| {
                s.find(p).map_or(0, |(t, _)| if *face { s.tris[t].face } else { s.tris[t].v[0] } as i32)
            };
            Col::I(as_v(next()).into_iter().map(one).collect())
        }
        Op::Surface(s, value) => {
            let p = as_v(next());
            if *value {
                s.values(p.into_iter().map(|p| s.near.find(p)))
            } else {
                Col::B(vec![!s.near.tris.is_empty(); n])
            }
        }
        Op::Map(mode, clamp) => {
            let v = [0; 6].map(|_| as_f(next()));
            Col::F(
                (0..n)
                    .map(|i| map_range(mode, *clamp, v.each_ref().map(|c| c[i])))
                    .collect(),
            )
        }
        Op::Mix => {
            let (a, b, t) = (next(), next(), as_f(next()));
            let t = t.into_iter().map(|t| t.clamp(0.0, 1.0));
            if matches!(a, Col::V(_)) || matches!(b, Col::V(_)) {
                let ab = as_v(a).into_iter().zip(as_v(b));
                Col::V(ab.zip(t).map(|((a, b), t)| lerp3(a, b, t)).collect())
            } else {
                let ab = as_f(a).into_iter().zip(as_f(b));
                Col::F(ab.zip(t).map(|((a, b), t)| a + (b - a) * t).collect())
            }
        }
        Op::Switch => {
            let (a, b, s) = (next(), next(), as_b(next()));
            fn pick<T>(a: Vec<T>, b: Vec<T>, s: &[bool]) -> Vec<T> {
                let ab = a.into_iter().zip(b);
                ab.zip(s)
                    .map(|((a, b), s)| if *s { b } else { a })
                    .collect()
            }
            match (a, b) {
                (Col::V(a), b) => Col::V(pick(a, as_v(b), &s)),
                (a, Col::V(b)) => Col::V(pick(as_v(a), b, &s)),
                (Col::B(a), Col::B(b)) => Col::B(pick(a, b, &s)),
                (Col::I(a), Col::I(b)) => Col::I(pick(a, b, &s)),
                (a, b) => Col::F(pick(as_f(a), as_f(b), &s)),
            }
        }
        Op::Compare(op) => {
            let (a, b, e) = (as_f(next()), as_f(next()), as_f(next()));
            let yes = |i: usize| match op.as_str() {
                "lt" => a[i] < b[i],
                "le" => a[i] <= b[i],
                "gt" => a[i] > b[i],
                "ge" => a[i] >= b[i],
                "eq" => (a[i] - b[i]).abs() <= e[i],
                _ => (a[i] - b[i]).abs() > e[i],
            };
            Col::B((0..n).map(yes).collect())
        }
        Op::Bool(op) => {
            let (a, b) = (as_b(next()), as_b(next()));
            let yes = |i: usize| match op.as_str() {
                "and" => a[i] && b[i],
                "or" => a[i] || b[i],
                "not" => !a[i],
                "nand" => !(a[i] && b[i]),
                "nor" => !(a[i] || b[i]),
                "xnor" => a[i] == b[i],
                _ => a[i] != b[i],
            };
            Col::B((0..n).map(yes).collect())
        }
        Op::Noise(color) => {
            let p = as_v(next());
            let v = [0; 5].map(|_| as_f(next()));
            let at = |i: usize| {
                let [scale, detail, rough, lac, bend] = v.each_ref().map(|c| c[i]);
                let mut q = mul(p[i], scale);
                if bend != 0.0 {
                    let by = [0.0, 1.0, 2.0].map(|s| perlin(add(q, offset(s))) * bend);
                    q = add(q, by);
                }
                let f = |q: V3| fractal(q, detail.clamp(0.0, 15.0), rough.max(0.0), lac);
                let y = |s: f32| if *color { f(add(q, offset(s))) } else { 0.0 };
                [f(q), y(3.0), y(4.0)]
            };
            if *color {
                Col::V((0..n).map(at).collect())
            } else {
                Col::F((0..n).map(|i| at(i)[0]).collect())
            }
        }
        Op::Align(axis, pivot) => {
            let (r, t, v) = (as_v(next()), as_f(next()), as_v(next()));
            Col::V(
                (0..n)
                    .map(|i| align(r[i], t[i], v[i], *axis, *pivot))
                    .collect(),
            )
        }
        Op::Near(near, dist) => {
            let p = as_v(next());
            let hit = p.iter().map(|p| near.at(*p));
            if *dist {
                Col::F(hit.map(|h| h.1).collect())
            } else {
                Col::V(hit.map(|h| h.0).collect())
            }
        }
    }
}

fn lerp3(a: V3, b: V3, t: f32) -> V3 {
    add(a, mul(sub(b, a), t))
}

fn map_range(mode: &str, clamp: bool, [v, lo, hi, a, b, steps]: [f32; 6]) -> f32 {
    if hi == lo {
        return a;
    }
    let t = (v - lo) / (hi - lo);
    let (t, clamp) = match mode {
        "stepped" if steps > 0.0 => ((t * (steps + 1.0)).floor() / steps, clamp),
        "stepped" => (0.0, clamp),
        "smooth" | "smoother" => {
            let t = t.clamp(0.0, 1.0);
            if mode == "smooth" {
                (t * t * (3.0 - 2.0 * t), false)
            } else {
                (t * t * t * (t * (t * 6.0 - 15.0) + 10.0), false)
            }
        }
        _ => (t, clamp),
    };
    let r = a + t * (b - a);
    if clamp {
        r.clamp(a.min(b), a.max(b))
    } else {
        r
    }
}

// noise ------------------------------------------------------------------------------------------------

fn offset(seed: f32) -> V3 {
    [0.0f32, 1.0, 2.0].map(|k| 100.0 + to_01(hash2(seed.to_bits(), k.to_bits())) * 100.0)
}

/// Perlin noise in -1 to 1.
pub fn perlin(p: V3) -> f32 {
    // far out the numbers lose their fraction: the pattern repeats
    let p = p.map(|x| x % 100_000.0 + if x.abs() >= 1e6 { 0.5 } else { 0.0 });
    let c = p.map(f32::floor);
    let f = [0, 1, 2].map(|k| p[k] - c[k]);
    let u = f.map(|t| t * t * t * (t * (t * 6.0 - 15.0) + 10.0));
    let grad = |k: usize| {
        let d = [k & 1, k >> 1 & 1, k >> 2 & 1];
        let i = [0, 1, 2].map(|a| (c[a] as i32).wrapping_add(d[a] as i32) as u32);
        let [x, y, z] = [0, 1, 2].map(|a| f[a] - d[a] as f32);
        let h = hash3(i[0], i[1], i[2]) & 15;
        let a = if h < 8 { x } else { y };
        let b = if h < 4 {
            y
        } else if h == 12 || h == 14 {
            x
        } else {
            z
        };
        (if h & 1 == 0 { a } else { -a }) + (if h & 2 == 0 { b } else { -b })
    };
    let l = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
    let y = |k: usize| l(grad(k), grad(k + 1), u[0]);
    let z = |k: usize| l(y(k), y(k + 2), u[1]);
    l(z(0), z(4), u[2]) * 0.982
}

/// Fractal Perlin noise, 0 to 1.
fn fractal(p: V3, detail: f32, rough: f32, lac: f32) -> f32 {
    let (mut size, mut amp, mut max, mut sum) = (1.0, 1.0, 0.0, 0.0);
    for _ in 0..=detail as i32 {
        sum += perlin(mul(p, size)) * amp;
        max += amp;
        amp *= rough;
        size *= lac;
    }
    let one = |s: f32, m: f32| 0.5 * s / m + 0.5;
    let part = detail.fract();
    if part == 0.0 {
        return one(sum, max);
    }
    let more = sum + perlin(mul(p, size)) * amp;
    let (a, b) = (one(sum, max), one(more, max + amp));
    a + (b - a) * part
}

// rotation ---------------------------------------------------------------------------------------------

fn turn(v: V3, axis: V3, angle: f32) -> V3 {
    let (s, c) = angle.sin_cos();
    let along = mul(axis, dot(axis, v));
    let perp = sub(v, along);
    add(add(along, mul(perp, c)), mul(cross(axis, perp), s))
}

fn align(rot: V3, t: f32, to: V3, axis: usize, pivot: Option<usize>) -> V3 {
    let to = norm(to);
    let m = euler_m3(rot);
    if to == [0.0; 3] || pivot == Some(axis) {
        return rot;
    }
    let old = m[axis];
    let (about, angle) = match pivot {
        Some(p) => {
            let up = m[p];
            let flat = |v: V3| sub(v, mul(up, dot(v, up)));
            let (a, b) = (flat(old), flat(to));
            (up, dot(cross(a, b), up).atan2(dot(a, b)))
        }
        None => {
            let mut about = cross(old, to);
            for other in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
                if len(about) < 1e-7 {
                    about = cross(old, other);
                }
            }
            (norm(about), angle_normalized(old, to))
        }
    };
    m3_euler(&m.map(|c| turn(c, about, angle * t)))
}

// nearest ----------------------------------------------------------------------------------------------

/// A surface (or points) to be near to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Near {
    tris: Vec<Tri>,
    /// Box, then the two halves, or a range of `tris` with the last bit set.
    nodes: Vec<([V3; 2], usize, usize)>,
}

impl Near {
    pub fn new(g: &Geometry, faces: bool) -> Near {
        let mut tris = vec![];
        let dot3 = |(i, p): (usize, &V3)| Tri {
            p: [*p; 3],
            v: [i as u32; 3],
            face: i as u32,
        };
        if let Some(m) = &g.mesh {
            if faces {
                let of = m.corner_faces();
                tris.extend(m.corner_tris().into_iter().map(|t| {
                    let v = t.map(|c| m.corner_verts[c as usize]);
                    Tri {
                        p: v.map(|v| m.pos[v as usize]),
                        v,
                        face: of[t[0] as usize],
                    }
                }));
            } else {
                tris.extend(m.pos.iter().enumerate().map(dot3));
            }
        }
        if let (Some(p), false) = (&g.points, faces) {
            tris.extend(p.pos.iter().enumerate().map(dot3));
        }
        let mut n = Near {
            tris,
            nodes: vec![],
        };
        if !n.tris.is_empty() {
            n.build(0, n.tris.len());
        }
        n
    }

    fn build(&mut self, a: usize, b: usize) -> usize {
        let mut bx = [[f32::MAX; 3], [f32::MIN; 3]];
        for p in self.tris[a..b].iter().flat_map(|t| &t.p) {
            for k in 0..3 {
                bx[0][k] = bx[0][k].min(p[k]);
                bx[1][k] = bx[1][k].max(p[k]);
            }
        }
        let at = self.nodes.len();
        self.nodes.push((bx, a, b));
        if b - a > 4 {
            let d = sub(bx[1], bx[0]);
            let k = (0..3).max_by(|a, b| d[*a].total_cmp(&d[*b])).unwrap_or(0);
            let mid = (a + b) / 2;
            let c = |t: &Tri| t.p[0][k] + t.p[1][k] + t.p[2][k];
            self.tris[a..b].select_nth_unstable_by(mid - a, |x, y| c(x).total_cmp(&c(y)));
            let l = self.build(a, mid);
            let r = self.build(mid, b);
            self.nodes[at] = (bx, l, r | LEAF_NOT);
        }
        at
    }

    /// Nearest place and how far it is (zeros where there is nothing).
    pub fn at(&self, p: V3) -> (V3, f32) {
        self.find(p)
            .map_or(([0.0; 3], 0.0), |(_, q)| (q, len(sub(q, p))))
    }

    fn normal(&self, t: usize) -> V3 {
        let [a, b, c] = self.tris[t].p;
        norm(cross(sub(b, a), sub(c, a)))
    }

    /// The first triangle a ray meets, from either side, and how far away.
    fn ray(&self, o: V3, d: V3, reach: f32) -> Option<(usize, f32)> {
        if self.nodes.is_empty() || dot(d, d) == 0.0 {
            return None;
        }
        let enter = |b: &[V3; 2], best: f32| {
            let (mut lo, mut hi) = (0f32, best);
            for k in 0..3 {
                if d[k].abs() < 1e-20 {
                    if o[k] < b[0][k] || o[k] > b[1][k] {
                        return f32::INFINITY;
                    }
                    continue;
                }
                let (x, y) = ((b[0][k] - o[k]) / d[k], (b[1][k] - o[k]) / d[k]);
                // a hair wider: a flat box is a plane
                lo = lo.max(x.min(y) - x.abs().max(y.abs()) * 1e-6);
                hi = hi.min(x.max(y) + x.abs().max(y.abs()) * 1e-6);
            }
            if lo <= hi {
                lo
            } else {
                f32::INFINITY
            }
        };
        let mut best: Option<(usize, f32)> = None;
        let mut todo = vec![0];
        while let Some(i) = todo.pop() {
            let far = best.map_or(reach, |b| b.1);
            let (b, l, r) = &self.nodes[i];
            if enter(b, far) == f32::INFINITY {
                continue;
            }
            if r & LEAF_NOT != 0 {
                let (l, r) = (*l, r & !LEAF_NOT);
                if enter(&self.nodes[l].0, far) < enter(&self.nodes[r].0, far) {
                    todo.extend([r, l]);
                } else {
                    todo.extend([l, r]);
                }
                continue;
            }
            for (i, tri) in (*l..*r).zip(&self.tris[*l..*r]) {
                let [a, b, c] = tri.p.map(|p| sub(p, o).map(f64::from));
                // signed volumes: neighbours agree about their common edge, so no ray slips between them
                let e = d.map(f64::from);
                let x = |a: [f64; 3], b: [f64; 3]| {
                    [
                        a[1] * b[2] - a[2] * b[1],
                        a[2] * b[0] - a[0] * b[2],
                        a[0] * b[1] - a[1] * b[0],
                    ]
                };
                let t = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                let w = [t(e, x(b, c)), t(e, x(c, a)), t(e, x(a, b))];
                let sum = w[0] + w[1] + w[2];
                if sum == 0.0 || w.iter().any(|w| w * sum < 0.0) {
                    continue;
                }
                let at = (t(a, e) * w[0] + t(b, e) * w[1] + t(c, e) * w[2]) / sum;
                let at = at as f32;
                if at >= 0.0 && at <= best.map_or(reach, |b| b.1) {
                    best = Some((i, at));
                }
            }
        }
        best
    }

    /// The triangle (or point) with the nearest place, and that place.
    fn find(&self, p: V3) -> Option<(usize, V3)> {
        if self.nodes.is_empty() {
            return None;
        }
        let far = |b: &[V3; 2]| {
            let d = [0, 1, 2].map(|k| (b[0][k] - p[k]).max(p[k] - b[1][k]).max(0.0));
            dot(d, d)
        };
        let mut best = ((0, [0.0; 3]), f32::MAX);
        let mut todo = vec![0];
        while let Some(i) = todo.pop() {
            let (b, l, r) = &self.nodes[i];
            if far(b) >= best.1 {
                continue;
            }
            if r & LEAF_NOT != 0 {
                let (l, r) = (*l, r & !LEAF_NOT);
                if far(&self.nodes[l].0) < far(&self.nodes[r].0) {
                    todo.extend([r, l]);
                } else {
                    todo.extend([l, r]);
                }
                continue;
            }
            for i in *l..*r {
                let q = on_tri(p, &self.tris[i].p);
                let d = sub(q, p);
                // of two that touch there, the one that comes first in the mesh
                let first = dot(d, d) == best.1 && self.tris[i].face < self.tris[best.0 .0].face;
                if dot(d, d) < best.1 || first {
                    best = ((i, q), dot(d, d));
                }
            }
        }
        Some(best.0)
    }
}

/// Marks a node with two halves.
const LEAF_NOT: usize = 1 << 62;

/// A triangle, its vertices and its face; a point is one with three equal corners.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tri {
    p: [V3; 3],
    v: [u32; 3],
    face: u32,
}

/// A surface to look things up on, and a value at each of its vertices.
#[derive(Debug, PartialEq)]
pub struct Sampled {
    pub near: Near,
    pub value: Col,
}

impl Sampled {
    /// The value on a triangle at a place, between its corners; 0 for none.
    fn values(&self, at: impl Iterator<Item = Option<(usize, V3)>>) -> Col {
        let w = at.map(|h| {
            let (t, p) = h?;
            let t = &self.near.tris[t];
            Some((t.v.map(|v| v as usize), shares(p, &t.p)))
        });
        let sum = |v: &dyn Fn(usize) -> f32, h: Option<([usize; 3], [f32; 3])>| {
            h.map_or(0.0, |(i, w)| (0..3).map(|k| v(i[k]) * w[k]).sum::<f32>())
        };
        match &self.value {
            Col::F(v) => Col::F(w.map(|h| sum(&|i| v[i], h)).collect()),
            Col::I(v) => Col::I(w.map(|h| sum(&|i| v[i] as f32, h).round() as i32).collect()),
            Col::B(v) => Col::B(
                w.map(|h| sum(&|i| f32::from(u8::from(v[i])), h) >= 0.5)
                    .collect(),
            ),
            Col::V(v) => Col::V(w.map(|h| [0, 1, 2].map(|k| sum(&|i| v[i][k], h))).collect()),
        }
    }
}

/// How much each corner of a triangle has of a place on it.
fn shares(p: V3, [a, b, c]: &[V3; 3]) -> [f32; 3] {
    let n = cross(sub(*b, *a), sub(*c, *a));
    let l = dot(n, n);
    if l < 1e-30 {
        return [1.0, 0.0, 0.0];
    }
    let v = dot(cross(sub(*c, *a), sub(*a, p)), n) / l;
    let w = dot(cross(sub(*a, *b), sub(*a, p)), n) / l;
    [1.0 - v - w, v, w]
}

/// Nearest place on a triangle.
fn on_tri(p: V3, [a, b, c]: &[V3; 3]) -> V3 {
    let (ab, ac, ap) = (sub(*b, *a), sub(*c, *a), sub(p, *a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return *a;
    }
    let bp = sub(p, *b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return *b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return add(*a, mul(ab, d1 / (d1 - d3)));
    }
    let cp = sub(p, *c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return *c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return add(*a, mul(ac, d2 / (d2 - d6)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return add(*b, mul(sub(*c, *b), w));
    }
    let s = 1.0 / (va + vb + vc);
    add(*a, add(mul(ab, vb * s), mul(ac, vc * s)))
}

// domains ----------------------------------------------------------------------------------------------

/// What a field sees on the vertices, faces, points or instances.
pub struct Dom {
    pos: Vec<V3>,
    normal: Option<Vec<V3>>,
    attrs: Attrs,
}

impl Dom {
    pub fn eval(&self, f: &Field) -> Col {
        f.eval(&Ctx {
            n: self.pos.len(),
            pos: &self.pos,
            normal: self.normal.as_deref(),
            attrs: &self.attrs,
        })
    }
    pub fn sel(&self, f: &Field) -> Vec<bool> {
        as_b(self.eval(f))
    }
    pub fn verts(m: &Mesh) -> Dom {
        Dom {
            pos: m.pos.clone(),
            normal: Some(m.vert_normals()),
            attrs: vert_attrs(m),
        }
    }
    pub fn faces(m: &Mesh) -> Dom {
        let groups: Vec<&[u32]> = (0..m.faces()).map(|f| m.face(f)).collect();
        let mut attrs: Attrs = m
            .attrs
            .iter()
            .map(|(k, c)| (k.clone(), mean(c, &groups, true)))
            .collect();
        attrs.extend(m.face_attrs.clone());
        Dom {
            pos: mean3(&m.pos, &groups),
            normal: Some((0..m.faces()).map(|f| m.face_normal(f)).collect()),
            attrs,
        }
    }
    /// The corners of the faces: vertex and face values side by side, nothing blended.
    pub fn corners(m: &Mesh) -> Dom {
        let vn = m.vert_normals();
        let v: Vec<usize> = m.corner_verts.iter().map(|v| *v as usize).collect();
        let f: Vec<usize> = m.corner_faces().into_iter().map(|f| f as usize).collect();
        let on = |a: &Attrs, i: &[usize]| -> Attrs {
            a.iter().map(|(k, c)| (k.clone(), c.gather(i))).collect()
        };
        let mut attrs = on(&m.attrs, &v);
        attrs.extend(on(&m.face_attrs, &f));
        Dom {
            pos: v.iter().map(|v| m.pos[*v]).collect(),
            normal: Some(v.iter().map(|v| vn[*v]).collect()),
            attrs,
        }
    }
    pub fn points(p: &Points) -> Dom {
        Dom {
            pos: p.pos.clone(),
            normal: None,
            attrs: p.attrs.clone(),
        }
    }
    pub fn instances(i: &Instances) -> Dom {
        Dom {
            pos: i.xf.iter().map(|m| [m[3][0], m[3][1], m[3][2]]).collect(),
            normal: None,
            attrs: i.attrs.clone(),
        }
    }
}

/// The values on the vertices, those of the faces around each blended in.
pub fn vert_attrs(m: &Mesh) -> Attrs {
    let mut out = m.attrs.clone();
    if m.face_attrs.is_empty() {
        return out;
    }
    let mut around = vec![vec![]; m.pos.len()];
    for f in 0..m.faces() {
        for v in m.face(f) {
            around[*v as usize].push(f as u32);
        }
    }
    let groups: Vec<&[u32]> = around.iter().map(Vec::as_slice).collect();
    for (k, c) in &m.face_attrs {
        out.insert(k.clone(), mean(c, &groups, false));
    }
    out
}

fn mean3(v: &[V3], groups: &[&[u32]]) -> Vec<V3> {
    let one = |g: &&[u32]| {
        let s = g.iter().fold([0.0; 3], |s, i| add(s, v[*i as usize]));
        mul(s, 1.0 / g.len().max(1) as f32)
    };
    groups.iter().map(one).collect()
}

/// Mean of `c` over each group; yes/no values need `all` or any of the group.
fn mean(c: &Col, groups: &[&[u32]], all: bool) -> Col {
    let of = |v: &dyn Fn(usize) -> f32| -> Vec<f32> {
        let one =
            |g: &&[u32]| g.iter().map(|i| v(*i as usize)).sum::<f32>() / g.len().max(1) as f32;
        groups.iter().map(one).collect()
    };
    match c {
        Col::V(v) => Col::V(mean3(v, groups)),
        Col::F(v) => Col::F(of(&|i| v[i])),
        Col::I(v) => Col::I(
            of(&|i| v[i] as f32)
                .iter()
                .map(|x| x.round() as i32)
                .collect(),
        ),
        Col::B(v) => {
            let yes = |g: &&[u32]| {
                let mut b = g.iter().map(|i| v[*i as usize]);
                if all {
                    b.all(|x| x)
                } else {
                    b.any(|x| x)
                }
            };
            Col::B(groups.iter().map(yes).collect())
        }
    }
}

// faces ------------------------------------------------------------------------------------------------

/// `m` with the vertices `kv` and faces `kf` only (a kept face keeps its vertices).
fn pick(m: &Mesh, kv: &[bool], kf: &[bool]) -> Mesh {
    let vi: Vec<usize> = (0..kv.len()).filter(|i| kv[*i]).collect();
    let fi: Vec<usize> = (0..kf.len()).filter(|i| kf[*i]).collect();
    let mut new = vec![u32::MAX; kv.len()];
    for (k, i) in vi.iter().enumerate() {
        new[*i] = k as u32;
    }
    let on = |a: &Attrs, i: &[usize]| -> Attrs {
        a.iter().map(|(k, c)| (k.clone(), c.gather(i))).collect()
    };
    let mut out = Mesh {
        pos: vi.iter().map(|i| m.pos[*i]).collect(),
        attrs: on(&m.attrs, &vi),
        face_attrs: on(&m.face_attrs, &fi),
        smooth: m.smooth,
        ..Default::default()
    };
    for e in &m.edges {
        if e.iter().all(|v| kv[*v as usize]) {
            out.edges.push(e.map(|v| new[v as usize]));
        }
    }
    let mut cn = vec![];
    for f in fi {
        let vs: Vec<u32> = m.face(f).iter().map(|v| new[*v as usize]).collect();
        out.push_face(&vs);
        if let Some(c) = &m.corner_normals {
            cn.extend_from_slice(&c[m.face_off[f] as usize..m.face_off[f + 1] as usize]);
        }
    }
    out.corner_normals = m.corner_normals.is_some().then_some(cn);
    out
}

/// The part of `g` that `sel` picks (`want`), or the rest.
pub fn part(g: &Geometry, sel: &Field, domain: &str, want: bool) -> Geometry {
    let mut out = g.clone();
    out.object = None;
    if let Some(m) = &mut out.mesh {
        if domain == "points" {
            let kv: Vec<bool> = Dom::verts(m).sel(sel).iter().map(|s| *s == want).collect();
            let all = |f: usize| m.face(f).iter().all(|v| kv[*v as usize]);
            let kf: Vec<bool> = (0..m.faces()).map(all).collect();
            *m = pick(m, &kv, &kf);
        } else if domain == "faces" {
            let kf: Vec<bool> = Dom::faces(m).sel(sel).iter().map(|s| *s == want).collect();
            let mut kv = vec![false; m.pos.len()];
            for f in (0..m.faces()).filter(|f| kf[*f]) {
                m.face(f).iter().for_each(|v| kv[*v as usize] = true);
            }
            *m = pick(m, &kv, &kf);
        }
    }
    let on = |a: &Attrs, i: &[usize]| -> Attrs {
        a.iter().map(|(k, c)| (k.clone(), c.gather(i))).collect()
    };
    let keep = |d: Dom| -> Vec<usize> {
        let s = d.sel(sel);
        (0..s.len()).filter(|i| s[*i] == want).collect()
    };
    if domain == "points" {
        if let Some(p) = &mut out.points {
            let k = keep(Dom::points(p));
            *p = Points {
                pos: k.iter().map(|i| p.pos[*i]).collect(),
                radius: k.iter().map(|i| p.radius[*i]).collect(),
                attrs: on(&p.attrs, &k),
            };
        }
    }
    if domain == "instances" {
        if let Some(i) = &mut out.inst {
            let k = keep(Dom::instances(i));
            i.xf = k.iter().map(|k| i.xf[*k]).collect();
            i.refi = k.iter().map(|k| i.refi[*k]).collect();
            i.attrs = on(&i.attrs, &k);
        }
    }
    out
}

/// Extrude Mesh, faces mode. Marks the moved faces `top` and the walls `side`.
pub fn extrude(m: &Mesh, sel: &Field, by: &Field, scale: &Field, each: bool, node: &str) -> Mesh {
    let dom = Dom::faces(m);
    let s = dom.sel(sel);
    let (by, scale) = (as_v(dom.eval(by)), as_f(dom.eval(scale)));
    let up = |f: usize| mul(by[f], scale[f]);
    let picked: Vec<usize> = (0..m.faces()).filter(|f| s[*f]).collect();
    let mut faces: Vec<Vec<u32>> = (0..m.faces()).map(|f| m.face(f).to_vec()).collect();
    let mut pos = m.pos.clone();
    // where each new vertex comes from, and the face each wall belongs to
    let (mut from, mut walls): (Vec<usize>, Vec<(usize, [u32; 4])>) = (vec![], vec![]);
    if each {
        for &f in &picked {
            let vs = m.face(f);
            let (base, n) = (pos.len() as u32, vs.len());
            for v in vs {
                pos.push(add(m.pos[*v as usize], up(f)));
                from.push(*v as usize);
            }
            faces[f] = (0..n as u32).map(|k| base + k).collect();
            for k in 0..n {
                let j = (k + 1) % n;
                walls.push((f, [vs[k], vs[j], base + j as u32, base + k as u32]));
            }
        }
    } else {
        let mut off = vec![([0.0f32; 3], 0u32); m.pos.len()];
        let mut edges: HashMap<[u32; 2], u32> = HashMap::new();
        let key = |a: u32, b: u32| [a.min(b), a.max(b)];
        for &f in &picked {
            let vs = m.face(f);
            for (k, v) in vs.iter().enumerate() {
                let o = &mut off[*v as usize];
                *o = (add(o.0, up(f)), o.1 + 1);
                *edges.entry(key(*v, vs[(k + 1) % vs.len()])).or_default() += 1;
            }
        }
        // vertices of the rim stay below and get a copy; the others move
        let mut rim = vec![false; m.pos.len()];
        for (e, n) in &edges {
            if *n == 1 {
                e.iter().for_each(|v| rim[*v as usize] = true);
            }
        }
        // ... as does one an unpicked face holds
        for f in (0..m.faces()).filter(|f| !s[*f]) {
            m.face(f).iter().for_each(|v| rim[*v as usize] = true);
        }
        let mut new: Vec<u32> = (0..m.pos.len() as u32).collect();
        for (v, (o, n)) in off.iter().enumerate() {
            if *n == 0 {
                continue;
            }
            let p = add(m.pos[v], mul(*o, 1.0 / *n as f32));
            if rim[v] {
                new[v] = pos.len() as u32;
                pos.push(p);
                from.push(v);
            } else {
                pos[v] = p;
            }
        }
        for &f in &picked {
            let vs = m.face(f);
            for (k, &a) in vs.iter().enumerate() {
                let b = vs[(k + 1) % vs.len()];
                if edges[&key(a, b)] == 1 {
                    walls.push((f, [a, b, new[b as usize], new[a as usize]]));
                }
            }
            faces[f] = vs.iter().map(|v| new[*v as usize]).collect();
        }
    }
    let grow = |a: &Attrs, add: &[usize]| -> Attrs {
        let mut a = a.clone();
        a.values_mut().for_each(|c| {
            let more = c.gather(add);
            c.extend(&more);
        });
        a
    };
    let src: Vec<usize> = walls.iter().map(|w| w.0).collect();
    let mut out = Mesh {
        pos,
        attrs: grow(&m.attrs, &from),
        face_attrs: grow(&m.face_attrs, &src),
        edges: m.edges.clone(),
        smooth: m.smooth,
        ..Default::default()
    };
    faces.iter().for_each(|f| out.push_face(f));
    walls.iter().for_each(|w| out.push_face(&w.1));
    let n = faces.len();
    let is = |f: &dyn Fn(usize) -> bool| Col::B((0..n + walls.len()).map(f).collect());
    let top = is(&|f| f < n && s[f]);
    let side = is(&|f| f >= n);
    out.face_attrs.insert(format!("{node}.top"), top);
    out.face_attrs.insert(format!("{node}.side"), side);
    out
}

/// Scale Elements, faces: faces that touch are one piece.
pub fn scale_faces(m: &mut Mesh, sel: &Field, scale: &Field, center: &Field) {
    let dom = Dom::faces(m);
    let s = dom.sel(sel);
    let (scale, center) = (as_f(dom.eval(scale)), as_v(dom.eval(center)));
    let mut up: Vec<u32> = (0..m.pos.len() as u32).collect();
    fn root(up: &mut [u32], mut v: u32) -> u32 {
        while up[v as usize] != v {
            up[v as usize] = up[up[v as usize] as usize];
            v = up[v as usize];
        }
        v
    }
    let picked: Vec<usize> = (0..m.faces()).filter(|f| s[*f]).collect();
    for &f in &picked {
        let a = root(&mut up, m.face(f)[0]);
        for v in m.face(f) {
            let b = root(&mut up, *v);
            up[b as usize] = a;
        }
    }
    let mut piece: HashMap<u32, (V3, f32, f32)> = HashMap::new();
    let mut on = vec![false; m.pos.len()];
    for &f in &picked {
        let p = piece.entry(root(&mut up, m.face(f)[0])).or_default();
        *p = (add(p.0, center[f]), p.1 + scale[f], p.2 + 1.0);
        m.face(f).iter().for_each(|v| on[*v as usize] = true);
    }
    for v in (0..m.pos.len()).filter(|v| on[*v]) {
        let (c, k, n) = piece[&root(&mut up, v as u32)];
        let c = mul(c, 1.0 / n);
        m.pos[v] = add(c, mul(sub(m.pos[v], c), k / n));
    }
    m.corner_normals = None;
}

/// Subdivide Mesh: every face into quads, the shape as it was.
pub fn subdivide(m: &Mesh) -> Mesh {
    let mut mids: HashMap<[u32; 2], u32> = HashMap::new();
    let mut from: Vec<Vec<u32>> = vec![];
    let n = m.pos.len() as u32;
    let mut out = Mesh {
        smooth: m.smooth,
        ..Default::default()
    };
    let mut mid = |a: u32, b: u32, from: &mut Vec<Vec<u32>>| {
        *mids.entry([a.min(b), a.max(b)]).or_insert_with(|| {
            from.push(vec![a, b]);
            n + from.len() as u32 - 1
        })
    };
    let mut src = vec![];
    for f in 0..m.faces() {
        let vs = m.face(f);
        let e: Vec<u32> = (0..vs.len())
            .map(|k| mid(vs[k], vs[(k + 1) % vs.len()], &mut from))
            .collect();
        from.push(vs.to_vec());
        let c = n + from.len() as u32 - 1;
        for k in 0..vs.len() {
            out.push_face(&[vs[k], e[k], c, e[(k + vs.len() - 1) % vs.len()]]);
            src.push(f);
        }
    }
    for e in &m.edges {
        let c = mid(e[0], e[1], &mut from);
        out.edges.extend([[e[0], c], [c, e[1]]]);
    }
    let groups: Vec<&[u32]> = from.iter().map(Vec::as_slice).collect();
    out.pos = m.pos.clone();
    out.pos.extend(mean3(&m.pos, &groups));
    for (k, c) in &m.attrs {
        let mut c = c.clone();
        let more = mean(&c, &groups, true);
        c.extend(&more);
        out.attrs.insert(k.clone(), c);
    }
    for (k, c) in &m.face_attrs {
        out.face_attrs.insert(k.clone(), c.gather(&src));
    }
    out
}

/// Merge by Distance: `to[i]` is the vertex `i` becomes (itself or an earlier one).
fn merged(pos: &[V3], sel: &[bool], dist: f32) -> Vec<usize> {
    let cell = dist.max(1e-9);
    let at = |p: V3| p.map(|x| (x / cell).floor() as i64);
    let mut grid: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
    let mut to: Vec<usize> = (0..pos.len()).collect();
    for i in (0..pos.len()).filter(|i| sel[*i]) {
        let c = at(pos[i]);
        let mut found = None;
        for k in 0..27 {
            let d = [k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1];
            let near = grid.get(&[c[0] + d[0], c[1] + d[1], c[2] + d[2]]);
            let hit = near
                .into_iter()
                .flatten()
                .find(|j| len(sub(pos[**j], pos[i])) <= dist);
            found = match (found, hit) {
                (Some(a), Some(b)) => Some(usize::min(a, *b)),
                (a, b) => a.or(b.copied()),
            };
        }
        match found {
            Some(j) => to[i] = j,
            None => grid.entry(c).or_default().push(i),
        }
    }
    to
}

pub fn weld(g: &mut Geometry, sel: &Field, dist: f32) {
    g.object = None;
    if let Some(m) = &mut g.mesh {
        let to = merged(&m.pos, &Dom::verts(m).sel(sel), dist);
        let mut out = m.clone();
        out.corner_verts.clear();
        out.face_off.clear();
        out.corner_normals = None;
        let mut kept = vec![];
        let mut seen = std::collections::HashSet::new();
        for f in 0..m.faces() {
            let mut vs: Vec<u32> = m.face(f).iter().map(|v| to[*v as usize] as u32).collect();
            vs.dedup();
            if vs.len() > 1 && vs[0] == vs[vs.len() - 1] {
                vs.pop();
            }
            let mut key = vs.clone();
            key.sort_unstable();
            if vs.len() > 2 && seen.insert(key) {
                out.push_face(&vs);
                kept.push(f);
            }
        }
        out.face_attrs
            .values_mut()
            .for_each(|c| *c = c.gather(&kept));
        for e in &mut out.edges {
            *e = e.map(|v| to[v as usize] as u32);
        }
        out.edges.retain(|e| e[0] != e[1]);
        let kv: Vec<bool> = to.iter().enumerate().map(|(i, t)| i == *t).collect();
        *m = pick(&out, &kv, &vec![true; out.faces()]);
    }
    if let Some(p) = &mut g.points {
        let to = merged(&p.pos, &Dom::points(p).sel(sel), dist);
        let k: Vec<usize> = (0..to.len()).filter(|i| to[*i] == *i).collect();
        p.pos = k.iter().map(|i| p.pos[*i]).collect();
        p.radius = k.iter().map(|i| p.radius[*i]).collect();
        p.attrs.values_mut().for_each(|c| *c = c.gather(&k));
    }
}

/// Corner normals that are smooth where faces meet at less than `deg`; large faces count more, so a bevel leaves the
/// flat faces beside it flat.
pub fn by_angle(m: &Mesh, deg: f32) -> Vec<V3> {
    let lim = deg.to_radians().cos() - 1e-4;
    let corners = |f: usize| m.face_off[f] as usize..m.face_off[f + 1] as usize;
    let of: Vec<(V3, f32)> = (0..m.faces())
        .map(|f| {
            // Newell: twice the area along the normal
            let v: Vec<V3> = corners(f)
                .map(|c| m.pos[m.corner_verts[c] as usize])
                .collect();
            let n = (0..v.len()).fold([0.0; 3], |s, i| {
                add(s, cross(sub(v[i], v[0]), sub(v[(i + 1) % v.len()], v[0])))
            });
            (norm(n), len(n))
        })
        .collect();
    let mut at: Vec<Vec<u32>> = vec![vec![]; m.pos.len()];
    for f in 0..m.faces() {
        corners(f).for_each(|c| at[m.corner_verts[c] as usize].push(f as u32));
    }
    let mut out = vec![[0.0, 0.0, 1.0]; m.corner_verts.len()];
    for f in 0..m.faces() {
        let own = of[f].0;
        for c in corners(f) {
            let near = at[m.corner_verts[c] as usize]
                .iter()
                .map(|k| of[*k as usize]);
            let n = near.filter(|n| dot(n.0, own) >= lim);
            out[c] = norm(n.fold(mul(own, 1e-9), |s, n| add(s, mul(n.0, n.1))));
        }
    }
    out
}

/// Set Shade Smooth, by face; under 180 degrees folds that are sharper stay hard (Blender's Smooth by Angle).
pub fn shade(m: &mut Mesh, sel: &Field, smooth: &Field, deg: f32) {
    let all = deg >= 180.0;
    if let (true, Field::B(true), Field::B(on)) = (all, sel, smooth) {
        m.smooth = *on;
        m.corner_normals = None;
        return;
    }
    let dom = Dom::faces(m);
    let (s, on) = (dom.sel(sel), dom.sel(smooth));
    let mut cn = match m.corner_normals.take() {
        Some(c) => c,
        None => m.corner_normals_flat(),
    };
    let vn = if all {
        m.vert_normals()
    } else {
        by_angle(m, deg)
    };
    for f in (0..m.faces()).filter(|f| s[*f]) {
        let flat = m.face_normal(f);
        for c in m.face_off[f] as usize..m.face_off[f + 1] as usize {
            cn[c] = if on[f] {
                vn[if all { m.corner_verts[c] as usize } else { c }]
            } else {
                flat
            };
        }
    }
    m.corner_normals = Some(cn);
}

/// Flip Faces.
pub fn flip(m: &mut Mesh, sel: &Field) {
    let s = Dom::faces(m).sel(sel);
    for f in (0..m.faces()).filter(|f| s[*f]) {
        let r = m.face_off[f] as usize..m.face_off[f + 1] as usize;
        // the first corner stays first
        m.corner_verts[r.start + 1..r.end].reverse();
        if let Some(cn) = &mut m.corner_normals {
            cn[r.start + 1..r.end].reverse();
            cn[r].iter_mut().for_each(|n| *n = mul(*n, -1.0));
        }
    }
}

/// Icosphere: `level` 1 is the icosahedron.
pub fn ico(r: f32, level: i32) -> Mesh {
    let mut m = Mesh::default();
    let (h, w) = (0.447_215, 0.894_426f32);
    m.pos.push([0.0, 0.0, -1.0]);
    for (first, z) in [(-36.0, -h), (-72.0, h)] {
        for k in 0..5 {
            let a = (first - 72.0 * k as f32).to_radians();
            m.pos.push([a.cos() * w, a.sin() * w, z]);
        }
    }
    m.pos.push([0.0, 0.0, 1.0]);
    for t in [
        [0, 1, 2],
        [1, 0, 5],
        [0, 2, 3],
        [0, 3, 4],
        [0, 4, 5],
        [1, 5, 10],
        [2, 1, 6],
        [3, 2, 7],
        [4, 3, 8],
        [5, 4, 9],
        [1, 10, 6],
        [2, 6, 7],
        [3, 7, 8],
        [4, 8, 9],
        [5, 9, 10],
        [6, 10, 11],
        [7, 6, 11],
        [8, 7, 11],
        [9, 8, 11],
        [10, 9, 11],
    ] {
        m.push_face(&t);
    }
    for _ in 1..level.clamp(1, 8) {
        let mut mids: HashMap<[u32; 2], u32> = HashMap::new();
        let mut fine = Mesh {
            pos: m.pos.clone(),
            ..Default::default()
        };
        for f in 0..m.faces() {
            let v = m.face(f);
            let e = [0, 1, 2].map(|k| {
                let (a, b) = (v[k], v[(k + 1) % 3]);
                *mids.entry([a.min(b), a.max(b)]).or_insert_with(|| {
                    let p = add(m.pos[a as usize], m.pos[b as usize]);
                    fine.pos.push(norm(p));
                    fine.pos.len() as u32 - 1
                })
            });
            for t in [
                [v[0], e[0], e[2]],
                [e[0], v[1], e[1]],
                [e[2], e[1], v[2]],
                [e[0], e[1], e[2]],
            ] {
                fine.push_face(&t);
            }
        }
        m = fine;
    }
    m.pos.iter_mut().for_each(|p| *p = mul(*p, r));
    m
}

// curves -----------------------------------------------------------------------------------------------

/// `n` points of a curve.
pub fn curve(n: usize, cyclic: bool, at: impl Fn(usize) -> V3) -> Geometry {
    Geometry {
        curves: Some(Curves {
            curves: vec![Curve {
                pts: (0..n).map(at).collect(),
                cyclic,
            }],
        }),
        ..Default::default()
    }
}

/// Lengths along the curve at each point (and back at the first of a closed one).
fn lengths(c: &Curve) -> Vec<f32> {
    let n = c.pts.len();
    let mut out = vec![0.0];
    for k in 0..n.saturating_sub(usize::from(!c.cyclic)) {
        out.push(out[k] + len(sub(c.pts[(k + 1) % n], c.pts[k])));
    }
    out
}

/// The two points around length `t`, and how far between them.
fn between(l: &[f32], n: usize, t: f32) -> (usize, usize, f32) {
    let k = l.partition_point(|x| *x <= t).clamp(1, l.len().max(2) - 1);
    let d = l[k] - l[k - 1];
    let f = if d > 0.0 { (t - l[k - 1]) / d } else { 0.0 };
    (k - 1, k % n, f.clamp(0.0, 1.0))
}

/// Trim Curve by share of its length; a closed one is opened.
pub fn trim(c: &Curve, start: f32, end: f32) -> Curve {
    let n = c.pts.len();
    if n < 2 {
        return c.clone();
    }
    let l = lengths(c);
    let all = l[l.len() - 1];
    let (a, mut b) = (start.clamp(0.0, 1.0), end.clamp(0.0, 1.0));
    if a == 0.0 && b == 1.0 {
        return c.clone();
    }
    if b < a {
        b = if c.cyclic { b + 1.0 } else { a };
    }
    let (a, b) = (a * all, b * all);
    let at = |t: f32| {
        let (i, j, f) = between(&l, n, if t > all { t - all } else { t });
        lerp3(c.pts[i], c.pts[j], f)
    };
    let mut pts = vec![at(a)];
    for turn in 0..2 {
        for (k, p) in c.pts.iter().enumerate() {
            let t = l[k] + turn as f32 * all;
            if t > a + 1e-6 && t < b - 1e-6 && (turn == 0 || c.cyclic) {
                pts.push(*p);
            }
        }
    }
    pts.push(at(b));
    Curve { pts, cyclic: false }
}

/// Curve to Points: `count` on each curve, with the way they face.
pub fn to_points(cs: &Curves, count: usize, node: &str) -> Points {
    let mut p = Points::default();
    let (mut tan, mut nor, mut rot) = (vec![], vec![], vec![]);
    for c in cs.curves.iter().filter(|c| !c.pts.is_empty()) {
        let t = tangents(&c.pts, c.cyclic);
        let nr = normals_min_twist(&t, c.cyclic);
        let (l, n) = (lengths(c), c.pts.len());
        let steps = if c.cyclic { count } else { count - 1 }.max(1);
        for k in 0..count {
            let (i, j, f) = if n < 2 {
                (0, 0, 0.0)
            } else {
                between(&l, n, l[l.len() - 1] * k as f32 / steps as f32)
            };
            p.pos.push(lerp3(c.pts[i], c.pts[j], f));
            let z = norm(lerp3(t[i], t[j], f));
            let x = norm(lerp3(nr[i], nr[j], f));
            tan.push(z);
            nor.push(x);
            let y = norm(cross(z, x));
            rot.push(m3_euler(&[norm(cross(y, z)), y, z]));
        }
    }
    p.radius = vec![0.1; p.pos.len()];
    p.attrs.insert(format!("{node}.tangent"), Col::V(tan));
    p.attrs.insert(format!("{node}.normal"), Col::V(nor));
    p.attrs.insert(format!("{node}.rot"), Col::V(rot));
    p
}

/// Fill Curve: every closed curve becomes one flat face at z = 0, facing up.
pub fn fill(cs: &Curves) -> Result<Mesh, String> {
    let mut m = Mesh::default();
    let flat: Vec<Vec<V3>> = cs
        .curves
        .iter()
        .filter(|c| c.pts.len() > 2)
        .map(|c| c.pts.iter().map(|p| [p[0], p[1], 0.0]).collect())
        .collect();
    let inside = |p: V3, c: &[V3]| {
        (0..c.len()).fold(false, |on, i| {
            let (a, b) = (c[i], c[(i + 1) % c.len()]);
            let up = (a[1] > p[1]) != (b[1] > p[1]);
            on != (up && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0])
        })
    };
    for (i, c) in flat.iter().enumerate() {
        if (flat.iter().enumerate()).any(|(j, o)| i != j && inside(c[0], o)) {
            return Ok(with_holes(&flat));
        }
        let base = m.pos.len() as u32;
        let area: f32 = (0..c.len())
            .map(|i| cross(c[i], c[(i + 1) % c.len()])[2])
            .sum();
        let mut f: Vec<u32> = (0..c.len() as u32).map(|k| base + k).collect();
        if area < 0.0 {
            f.reverse();
        }
        m.pos.extend_from_slice(c);
        m.push_face(&f);
    }
    Ok(m)
}

/// Curves inside curves: every second one is a hole.
fn with_holes(rings: &[Vec<V3>]) -> Mesh {
    let flat = |c: &Vec<V3>| {
        c.iter()
            .map(|p| [f64::from(p[0]), f64::from(p[1])])
            .collect()
    };
    let rings: Vec<Vec<[f64; 2]>> = rings.iter().map(flat).collect();
    let mut m = Mesh {
        pos: rings
            .iter()
            .flatten()
            .map(|p| [p[0] as f32, p[1] as f32, 0.0])
            .collect(),
        ..Default::default()
    };
    for t in kiln_curves::flat::fill(&rings) {
        let t = t.map(|(i, p)| {
            i.unwrap_or_else(|| {
                // where two outlines cross
                m.pos.push([p[0] as f32, p[1] as f32, 0.0]);
                m.pos.len() - 1
            }) as u32
        });
        m.push_face(&t);
    }
    m
}

// instances and bounds -----------------------------------------------------------------------------------

/// Translate, Rotate and Scale Instances.
pub fn instances(
    g: &mut Geometry,
    kind: &str,
    sel: &Field,
    by: &Field,
    pivot: &Field,
    own: &Field,
) {
    let Some(i) = &mut g.inst else { return };
    let d = Dom::instances(i);
    let (s, by, own) = (d.sel(sel), as_v(d.eval(by)), d.sel(own));
    let pivot = as_v(d.eval(pivot));
    let loc = |p: V3| loc_rot_scale(p, &euler_m3([0.0; 3]), [1.0; 3]);
    for (k, m) in i.xf.iter_mut().enumerate().filter(|(k, _)| s[*k]) {
        let around = |x: M4, c: V3| mmul(&loc(c), &mmul(&x, &loc(mul(c, -1.0))));
        let zero = [0.0; 3];
        *m = match (kind, own[k]) {
            ("move_inst", true) => mmul(m, &loc(by[k])),
            ("move_inst", false) => mmul(&loc(by[k]), m),
            ("scale_inst", own) => {
                let x = loc_rot_scale(zero, &euler_m3(zero), by[k]);
                if own {
                    mmul(m, &around(x, pivot[k]))
                } else {
                    mmul(&around(x, pivot[k]), m)
                }
            }
            (_, false) => {
                let x = loc_rot_scale(zero, &euler_m3(by[k]), [1.0; 3]);
                mmul(&around(x, pivot[k]), m)
            }
            (_, true) => {
                // about the instance's own axes, without its scale
                let axes = [0, 1, 2].map(|c| norm([m[c][0], m[c][1], m[c][2]]));
                let r = loc_rot_scale(zero, &axes, [1.0; 3]);
                let e = loc_rot_scale(zero, &euler_m3(by[k]), [1.0; 3]);
                let x = mmul(&mmul(&r, &e), &crate::eval::inverse(&r));
                mmul(&around(x, xform(m, pivot[k])), m)
            }
        };
    }
}

/// Bounding Box: the box, its low and high corner. Instances get a box each.
pub fn bounds(g: &Geometry, of: &dyn Fn(&InstRef) -> Arc<Geometry>) -> (Geometry, [V3; 2]) {
    let own = Geometry {
        inst: None,
        ..g.clone()
    };
    let b = own.bounds(&|_| None);
    let mut out = Geometry::default();
    if let Some([lo, hi]) = b {
        let mut m = crate::prim::cuboid(sub(hi, lo), 2, 2, 2);
        let c = mul(add(lo, hi), 0.5);
        m.pos.iter_mut().for_each(|p| *p = add(*p, c));
        out.mesh = Some(m);
    }
    if let Some(i) = &g.inst {
        let mut i = i.clone();
        for r in &mut i.refs {
            *r = InstRef::Geo(Arc::new(bounds(&of(r), of).0));
        }
        out.inst = Some(i);
    }
    (out, b.unwrap_or_default())
}

/// Store Named Attribute: values where `sel` says, zeros (or what was there) elsewhere.
pub fn store(g: &mut Geometry, domain: &str, name: &str, val: &Field, sel: &Field) {
    g.object = None;
    let put = |d: Dom, a: &mut Attrs| {
        let (v, s) = (d.eval(val), d.sel(sel));
        let old = a.get(name).cloned();
        let old = old.filter(|o| std::mem::discriminant(o) == std::mem::discriminant(&v));
        let mut both = old.unwrap_or_else(|| v.zeros(v.len()));
        both.extend(&v);
        let n = s.len();
        let i: Vec<usize> = (0..n).map(|i| if s[i] { n + i } else { i }).collect();
        a.insert(name.into(), both.gather(&i));
    };
    match domain {
        "faces" => {
            if let Some(m) = &mut g.mesh {
                put(Dom::faces(m), &mut m.face_attrs);
            }
        }
        "instances" => {
            if let Some(i) = &mut g.inst {
                put(Dom::instances(i), &mut i.attrs);
            }
        }
        _ => {
            if let Some(m) = &mut g.mesh {
                put(Dom::verts(m), &mut m.attrs);
            }
            if let Some(p) = &mut g.points {
                put(Dom::points(p), &mut p.attrs);
            }
        }
    }
}

/// Points primitive: `n` points, their place a field of the index.
pub fn points(n: usize, pos: &Field, radius: f32) -> Points {
    let d = Dom {
        pos: vec![[0.0; 3]; n],
        normal: None,
        attrs: Attrs::new(),
    };
    Points {
        pos: as_v(d.eval(pos)),
        radius: vec![radius; n],
        attrs: Attrs::new(),
    }
}

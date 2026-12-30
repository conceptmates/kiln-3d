//! Small vector helpers and the nearest place on a triangle mesh.
use rayon::prelude::*;

pub type V = [f32; 3];

pub fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn mul(a: V, k: f32) -> V {
    a.map(|v| v * k)
}
/// `a + b k`
pub fn on(a: V, b: V, k: f32) -> V {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}
pub fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn len(a: V) -> f32 {
    dot(a, a).sqrt()
}
pub fn unit(a: V) -> V {
    let l = len(a);
    if l > 1e-20 { mul(a, 1.0 / l) } else { [0.0, 0.0, 1.0] }
}
pub fn mix(a: V, b: V, t: f32) -> V {
    on(a, sub(b, a), t)
}
/// What of `a` runs across the unit vector `n`.
pub fn across(a: V, n: V) -> V {
    on(a, n, -dot(a, n))
}
pub fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
/// `a` turned by `deg` about the unit axis `n`, right-handed.
pub fn turn(a: V, n: V, deg: f32) -> V {
    let (s, c) = deg.to_radians().sin_cos();
    add(add(mul(a, c), mul(cross(n, a), s)), mul(n, dot(n, a) * (1.0 - c)))
}
/// An even random number 0..1 from three whole ones.
pub fn rnd(a: u32, b: u32, c: u32) -> f32 {
    let mut n = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77) ^ c.wrapping_mul(0xC2B2_AE3D);
    n = (n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D);
    n = (n ^ (n >> 12)).wrapping_mul(0x297A_2D39);
    (n ^ (n >> 15)) as f32 / 4_294_967_296.0
}
/// A normally spread one.
pub fn normal(a: u32, b: u32, c: u32) -> f32 {
    let (u, v) = (rnd(a, b, c).max(1e-9), rnd(a, b, c ^ 0x5bd1));
    (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
}

/// Normals of the points of a mesh, each face with the weight of its area.
pub fn normals(v: &[V], f: &[[u32; 3]]) -> Vec<V> {
    let mut n = vec![[0.0; 3]; v.len()];
    for t in f {
        let [a, b, c] = t.map(|i| v[i as usize]);
        let d = cross(sub(b, a), sub(c, a));
        t.iter().for_each(|i| n[*i as usize] = add(n[*i as usize], d));
    }
    n.par_iter_mut().for_each(|n| *n = unit(*n));
    n
}

/// The part of a mesh made of the faces that `keep` takes: which points it has, and its faces.
pub fn part(f: &[[u32; 3]], n: usize, mut keep: impl FnMut(&[u32; 3]) -> bool) -> (Vec<u32>, Vec<[u32; 3]>) {
    let mut to = vec![u32::MAX; n];
    let (mut from, mut out) = (vec![], vec![]);
    for t in f {
        if keep(t) {
            out.push(t.map(|i| {
                if to[i as usize] == u32::MAX {
                    to[i as usize] = from.len() as u32;
                    from.push(i);
                }
                to[i as usize]
            }));
        }
    }
    (from, out)
}

/// A place on a surface.
#[derive(Clone, Copy, Debug)]
pub struct Near {
    pub p: V,
    /// Out of the surface, smooth over the faces.
    pub n: V,
    /// How far away, below 0 inside.
    pub d: f32,
    pub tri: u32,
    pub bary: V,
}

/// A mesh in a grid, for the nearest place on it.
pub struct Surface {
    pub v: Vec<V>,
    pub n: Vec<V>,
    pub f: Vec<[u32; 3]>,
    lo: V,
    size: f32,
    dim: [i32; 3],
    start: Vec<u32>,
    list: Vec<u32>,
}

impl Surface {
    /// `size`: of a cell, about twice an edge of the mesh.
    pub fn new(v: Vec<V>, f: Vec<[u32; 3]>, size: f32) -> Surface {
        let n = normals(&v, &f);
        let end = |g: fn(f32, f32) -> f32, s: f32| f.iter().flatten().fold([s; 3], |a, i| std::array::from_fn(|k| g(a[k], v[*i as usize][k])));
        let (lo, hi) = (end(f32::min, f32::MAX).map(|x| x - size * 0.5), end(f32::max, f32::MIN));
        let dim: [i32; 3] = std::array::from_fn(|k| ((hi[k] - lo[k]) / size) as i32 + 1);
        let mut s = Surface { v, n, f, lo, size, dim, start: vec![0; (dim[0] * dim[1] * dim[2]) as usize + 1], list: vec![] };
        let mut put: Vec<(u32, u32)> = vec![];
        for (i, t) in s.f.iter().enumerate() {
            let c = t.map(|i| s.cell(s.v[i as usize]));
            let (a, b): ([i32; 3], [i32; 3]) = (std::array::from_fn(|k| c[0][k].min(c[1][k]).min(c[2][k])), std::array::from_fn(|k| c[0][k].max(c[1][k]).max(c[2][k])));
            for z in a[2]..=b[2] {
                for y in a[1]..=b[1] {
                    for x in a[0]..=b[0] {
                        put.push((s.at([x, y, z]) as u32, i as u32));
                    }
                }
            }
        }
        put.sort_unstable();
        for (c, _) in &put {
            s.start[*c as usize + 1] += 1;
        }
        for i in 1..s.start.len() {
            s.start[i] += s.start[i - 1];
        }
        s.list = put.into_iter().map(|p| p.1).collect();
        s
    }
    fn cell(&self, p: V) -> [i32; 3] {
        std::array::from_fn(|k| (((p[k] - self.lo[k]) / self.size).floor() as i32).clamp(0, self.dim[k] - 1))
    }
    fn at(&self, c: [i32; 3]) -> usize {
        ((c[2] * self.dim[1] + c[1]) * self.dim[0] + c[0]) as usize
    }
    /// The nearest place no farther than `reach`.
    pub fn near(&self, p: V, reach: f32) -> Option<Near> {
        let a = std::array::from_fn::<i32, 3, _>(|k| ((p[k] - reach - self.lo[k]) / self.size).floor() as i32).map(|v| v.max(0));
        let b: [i32; 3] = std::array::from_fn(|k| (((p[k] + reach - self.lo[k]) / self.size).floor() as i32).min(self.dim[k] - 1));
        let mut best = (reach * reach, u32::MAX, [0.0; 3], [0.0; 3]);
        for z in a[2]..=b[2] {
            for y in a[1]..=b[1] {
                for x in a[0]..=b[0] {
                    let low: V = std::array::from_fn(|k| self.lo[k] + [x, y, z][k] as f32 * self.size);
                    let off: V = std::array::from_fn(|k| (low[k] - p[k]).max(0.0) + (p[k] - low[k] - self.size).max(0.0));
                    if dot(off, off) > best.0 {
                        continue;
                    }
                    let c = self.at([x, y, z]);
                    for &t in &self.list[self.start[c] as usize..self.start[c + 1] as usize] {
                        let [q0, q1, q2] = self.f[t as usize].map(|i| self.v[i as usize]);
                        let (q, w) = on_triangle(p, q0, q1, q2);
                        let d = sub(p, q);
                        let d = dot(d, d);
                        if d < best.0 || (d == best.0 && t < best.1) {
                            best = (d, t, q, w);
                        }
                    }
                }
            }
        }
        if best.1 == u32::MAX {
            return None;
        }
        let n = self.f[best.1 as usize].map(|i| self.n[i as usize]);
        let n = unit((0..3).fold([0.0; 3], |a, k| on(a, n[k], best.3[k])));
        let d = best.0.sqrt() * if dot(sub(p, best.2), n) < 0.0 { -1.0 } else { 1.0 };
        Some(Near { p: best.2, n, d, tri: best.1, bary: best.3 })
    }
}

/// The nearest place of a triangle and its weights there (Ericson, Real-Time Collision Detection, 5.1.5).
fn on_triangle(p: V, a: V, b: V, c: V) -> (V, V) {
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (on(a, ab, v), [1.0 - v, v, 0.0]);
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (on(a, ac, w), [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (on(b, sub(c, b), w), [0.0, 1.0 - w, w]);
    }
    let k = 1.0 / (va + vb + vc);
    let (v, w) = (vb * k, vc * k);
    (on(on(a, ab, v), ac, w), [1.0 - v - w, v, w])
}

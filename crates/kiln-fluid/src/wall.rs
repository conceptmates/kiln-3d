//! Walls for drops: triangles that stay where they are in their own space, while a [`Pose`] says where that is. A sheet
//! without thickness holds from both sides, because the way of a drop is looked at, not only where it ends.

pub type V3 = [f32; 3];
/// Own space to the world: turned and moved, not scaled.
pub type Pose = [[f32; 4]; 3];
/// Stands as it was made.
pub const STILL: Pose = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];

pub(crate) fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub(crate) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn scale(a: V3, f: f32) -> V3 {
    [a[0] * f, a[1] * f, a[2] * f]
}
pub(crate) fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub(crate) fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}
pub(crate) fn unit(a: V3) -> V3 {
    let l = len(a);
    if l > 1e-20 {
        scale(a, 1.0 / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}

pub(crate) fn apply(m: &Pose, p: V3) -> V3 {
    std::array::from_fn(|i| m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2] + m[i][3])
}

/// The way back of a pose.
pub(crate) fn inverse(m: &Pose) -> Pose {
    std::array::from_fn(|i| {
        let r = [m[0][i], m[1][i], m[2][i]];
        [r[0], r[1], r[2], -(r[0] * m[0][3] + r[1] * m[1][3] + r[2] * m[2][3])]
    })
}

/// A pose on the way from `a` to `b`, which are less than half a turn apart.
pub(crate) fn between(a: &Pose, b: &Pose, f: f32) -> Pose {
    let mix = |i: usize, j: usize| a[i][j] + f * (b[i][j] - a[i][j]);
    let col = |j: usize| [mix(0, j), mix(1, j), mix(2, j)];
    let x = unit(col(0));
    let y = col(1);
    let y = unit(sub(y, scale(x, dot(x, y))));
    let z = cross(x, y);
    std::array::from_fn(|i| [x[i], y[i], z[i], mix(i, 3)])
}

/// The place on a triangle that is closest to `p` (Ericson, Real-Time Collision Detection, 5.1.5).
fn on_triangle(p: V3, [a, b, c]: &[V3; 3]) -> V3 {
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
        return add(*a, scale(ab, d1 / (d1 - d3)));
    }
    let cp = sub(p, *c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return *c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return add(*a, scale(ac, d2 / (d2 - d6)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return add(*b, scale(sub(*c, *b), w));
    }
    let s = 1.0 / (va + vb + vc);
    add(*a, add(scale(ab, vb * s), scale(ac, vc * s)))
}

/// Where the way from `a` to `b` goes through a triangle, 0 to 1. A hair more than the triangle counts, so that no way
/// slips through between two of them.
fn through(a: V3, b: V3, [p, q, r]: &[V3; 3]) -> Option<f32> {
    let d = sub(b, a);
    let (e1, e2) = (sub(*q, *p), sub(*r, *p));
    let h = cross(d, e2);
    let det = dot(e1, h);
    if det.abs() < 1e-18 {
        return None;
    }
    let s = sub(a, *p);
    let u = dot(s, h) / det;
    let k = cross(s, e1);
    let v = dot(d, k) / det;
    let t = dot(e2, k) / det;
    const E: f32 = 1e-3;
    (u >= -E && v >= -E && u + v <= 1.0 + E && (0.0..=1.0).contains(&t)).then_some(t)
}

/// Up to three flat walls near a drop, in the world: which way they face, how far, whose they are, and whether the drop is
/// on the outer side of the triangle.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Touch {
    n: usize,
    all: [(V3, f32, u32, bool); 3],
}

impl Touch {
    pub(crate) fn planes(&self) -> impl Iterator<Item = &(V3, f32, u32, bool)> {
        self.all[..self.n].iter()
    }

    fn put(&mut self, n: V3, s: f32, k: u32, outer: bool) {
        // one that faces the same way is the same wall: the closer one stays
        if let Some(o) = self.all[..self.n].iter_mut().find(|o| dot(o.0, n) > 0.7) {
            if s < o.1 {
                *o = (n, s, k, outer);
            }
        } else if self.n < 3 {
            self.all[self.n] = (n, s, k, outer);
            self.n += 1;
        } else if let Some(o) = self.all.iter_mut().max_by(|a, b| a.1.total_cmp(&b.1)).filter(|o| s < o.1) {
            *o = (n, s, k, outer);
        }
    }
}

/// One solid thing: its triangles, sorted into cells so that a drop finds those near it.
pub struct Wall {
    tris: Vec<[V3; 3]>,
    lo: V3,
    hi: V3,
    n: [usize; 3],
    cell: f32,
    first: Vec<u32>,
    of: Vec<u32>,
}

/// Most cells of a wall: a large one gets coarser cells.
const MOST: usize = 4 << 20;

impl Wall {
    /// `reach` = how far from it a drop has to know of it. Only what lies in `room` (own space) counts.
    ///
    /// ```
    /// use kiln_fluid::wall::Wall;
    /// let floor = vec![[[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]]];
    /// let w = Wall::new(floor, 0.1, ([-1.0; 3], [1.0; 3]));
    /// // a way down through it ends 0.02 above it
    /// let p = w.hold([0.0, 0.0, 0.05], [0.01, 0.0, -0.03], 0.02).unwrap();
    /// assert!((p[2] - 0.02).abs() < 1e-5 && p[0] > 0.009);
    /// // and it holds from below as well
    /// assert!(w.hold([0.0, 0.0, -0.05], [0.0, 0.0, 0.03], 0.02).unwrap()[2] < 0.0);
    /// ```
    pub fn new(tris: Vec<[V3; 3]>, reach: f32, room: (V3, V3)) -> Wall {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in tris.iter().flatten() {
            for a in 0..3 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
        let lo: V3 = std::array::from_fn(|a| lo[a].max(room.0[a]) - reach);
        let hi: V3 = std::array::from_fn(|a| (hi[a].min(room.1[a]) + reach).max(lo[a]));
        let mut cell = 0.8 * reach;
        let count = |cell: f32| -> [usize; 3] { std::array::from_fn(|a| ((hi[a] - lo[a]) / cell) as usize + 1) };
        while count(cell).iter().map(|v| *v as f64).product::<f64>() > MOST as f64 {
            cell *= 1.3;
        }
        let n = count(cell);
        let far = reach + 0.867 * cell;
        let mut pairs: Vec<(u32, u32)> = vec![];
        for (k, t) in tris.iter().enumerate() {
            let r: [std::ops::Range<usize>; 3] = std::array::from_fn(|a| {
                let (x, y) = (t[0][a].min(t[1][a]).min(t[2][a]) - reach, t[0][a].max(t[1][a]).max(t[2][a]) + reach);
                (((x - lo[a]) / cell).max(0.0) as usize).min(n[a])..((((y - lo[a]) / cell).max(-1.0) + 1.0) as usize).min(n[a])
            });
            for z in r[2].clone() {
                for y in r[1].clone() {
                    for x in r[0].clone() {
                        let m = [x, y, z];
                        let p: V3 = std::array::from_fn(|a| lo[a] + (m[a] as f32 + 0.5) * cell);
                        let e = sub(p, on_triangle(p, t));
                        if dot(e, e) < far * far {
                            pairs.push((((z * n[1] + y) * n[0] + x) as u32, k as u32));
                        }
                    }
                }
            }
        }
        pairs.sort_unstable();
        let mut first = vec![0u32; n[0] * n[1] * n[2] + 1];
        pairs.iter().for_each(|p| first[p.0 as usize + 1] += 1);
        for i in 1..first.len() {
            first[i] += first[i - 1];
        }
        Wall { tris, lo, hi, n, cell, first, of: pairs.into_iter().map(|p| p.1).collect() }
    }

    fn near(&self, p: V3) -> &[u32] {
        let mut i = 0;
        for a in [2, 1, 0] {
            let x = (p[a] - self.lo[a]) / self.cell;
            if !(x >= 0.0 && (x as usize) < self.n[a]) {
                return &[];
            }
            i = i * self.n[a] + x as usize;
        }
        &self.of[self.first[i] as usize..self.first[i + 1] as usize]
    }

    /// Mark the cells of a grid (`lo`, edge `d`, `n` cells) whose middles lie inside it as it stands at `pose`. Where a line
    /// goes through an odd number of faces it is not closed, and nothing is inside.
    pub(crate) fn inside(&self, pose: &Pose, lo: V3, d: f32, n: [usize; 3], out: &mut [bool]) {
        let mut through: Vec<Vec<f32>> = vec![vec![]; n[0] * n[1]];
        // a little off the middles, or a line runs along an edge between two faces
        let mid = |i: usize, a: usize| lo[a] + (i as f32 + 0.5 + [0.0013, 0.0021][a]) * d;
        for t in &self.tris {
            let t = t.map(|p| apply(pose, p));
            let r = |a: usize| {
                let (x, y) = (t[0][a].min(t[1][a]).min(t[2][a]), t[0][a].max(t[1][a]).max(t[2][a]));
                (((x - lo[a]) / d - 1.0).max(0.0) as usize).min(n[a])..(((y - lo[a]) / d + 1.0).max(0.0) as usize).min(n[a])
            };
            let side = |a: V3, b: V3, p: [f32; 2]| (b[0] - a[0]) as f64 * (p[1] - a[1]) as f64 - (b[1] - a[1]) as f64 * (p[0] - a[0]) as f64;
            for y in r(1) {
                for x in r(0) {
                    let p = [mid(x, 0), mid(y, 1)];
                    let w = [side(t[1], t[2], p), side(t[2], t[0], p), side(t[0], t[1], p)];
                    if w.iter().all(|v| *v > 0.0) || w.iter().all(|v| *v < 0.0) {
                        let all = w[0] + w[1] + w[2];
                        through[y * n[0] + x].push((0..3).map(|k| w[k] / all * f64::from(t[k][2])).sum::<f64>() as f32);
                    }
                }
            }
        }
        for (c, z) in through.iter_mut().enumerate().filter(|(_, z)| z.len() % 2 == 0) {
            z.sort_by(f32::total_cmp);
            for pair in z.as_chunks::<2>().0 {
                for k in 0..n[2] {
                    let at = lo[2] + (k as f32 + 0.5) * d;
                    if at > pair[0] && at < pair[1] {
                        out[k * n[0] * n[1] + c] = true;
                    }
                }
            }
        }
    }

    /// The eight corners of the space it takes.
    pub(crate) fn corners(&self) -> impl Iterator<Item = V3> + '_ {
        (0..8).map(|i| std::array::from_fn(|a| if i >> a & 1 == 1 { self.hi[a] } else { self.lo[a] }))
    }

    /// The box in the world around [`Wall::corners`].
    pub(crate) fn space(&self, at: &Pose) -> (V3, V3) {
        self.corners().map(|c| apply(at, c)).fold(([f32::MAX; 3], [f32::MIN; 3]), |b, p| (std::array::from_fn(|a| b.0[a].min(p[a])), std::array::from_fn(|a| b.1[a].max(p[a]))))
    }

    /// The box around it in the world.
    pub(crate) fn bounds(&self, at: &Pose) -> (V3, V3) {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in self.tris.iter().flatten().map(|p| apply(at, *p)) {
            for a in 0..3 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
        (lo, hi)
    }

    /// Its closest place within `reach` of `p`, own space.
    pub(crate) fn closest(&self, p: V3, reach: f32) -> Option<V3> {
        let mut best = (reach * reach, None);
        for k in self.near(p) {
            let c = on_triangle(p, &self.tris[*k as usize]);
            let e = sub(p, c);
            if dot(e, e) < best.0 {
                best = (dot(e, e), Some(c));
            }
        }
        best.1
    }

    /// Where a drop of radius `r` ends that goes from `a` to `b`; `None` = nothing is in its way. Own space.
    pub fn hold(&self, a: V3, b: V3, r: f32) -> Option<V3> {
        let near = self.near(b);
        let near = if near.is_empty() { self.near(a) } else { near };
        if near.is_empty() {
            return None;
        }
        let (mut b, mut hit) = (b, false);
        for _ in 0..4 {
            let first = near.iter().filter_map(|k| Some((through(a, b, &self.tris[*k as usize])?, *k))).min_by(|x, y| x.0.total_cmp(&y.0));
            let Some((t, k)) = first else { break };
            // slide along the wall on the side it came from
            let [p, q, s] = self.tris[k as usize];
            let mut n = unit(cross(sub(q, p), sub(s, p)));
            if dot(n, sub(a, p)) < 0.0 {
                n = scale(n, -1.0);
            }
            let at = add(a, scale(sub(b, a), t));
            b = add(b, scale(n, (r - dot(sub(b, at), n)).max(0.0)));
            hit = true;
        }
        for _ in 0..2 {
            let mut worst: Option<(f32, V3)> = None;
            for k in near {
                let c = on_triangle(b, &self.tris[*k as usize]);
                let e = sub(b, c);
                let l = dot(e, e);
                if l < r * r && worst.is_none_or(|w| l < w.0) {
                    worst = Some((l, c));
                }
            }
            let Some((l, c)) = worst else { break };
            if l > 1e-16 {
                b = add(c, scale(sub(b, c), r / l.sqrt()));
            }
            hit = true;
        }
        // squeezed between two walls it must not end behind one of them
        if hit && near.iter().any(|k| through(a, b, &self.tris[*k as usize]).is_some()) {
            b = a;
        }
        hit.then_some(b)
    }

    pub(crate) fn is_near(&self, p: V3) -> bool {
        !self.near(p).is_empty()
    }

    /// A point `p` of a skin whose closest drop is `from`: within `reach` of a wall it goes onto it, `into` deep, fully
    /// up to half the reach and less and less beyond; behind it, it comes back. Own space.
    pub(crate) fn settle(&self, p: V3, from: V3, reach: f32, into: f32) -> V3 {
        // flat walls here: a place on each, and which way the drop is
        let mut flat: [(V3, V3); 3] = [([0.0; 3], [0.0; 3]); 3];
        let mut n = 0;
        let mut found: Vec<(f32, V3, V3)> = vec![];
        for k in self.near(p) {
            let t = &self.tris[*k as usize];
            let mut face = unit(cross(sub(t[1], t[0]), sub(t[2], t[0])));
            if dot(face, sub(from, t[0])) < 0.0 {
                face = scale(face, -1.0);
            }
            let c = on_triangle(p, t);
            let e = sub(p, c);
            let l = len(e);
            if through(from, p, t).is_some() {
                found.push((0.0, t[0], face));
            } else if l < reach && dot(e, face).abs() > 0.95 * l {
                found.push((l, c, face));
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, c, f) in found {
            if n < 3 && flat[..n].iter().all(|o| dot(o.1, f) < 0.7) {
                flat[n] = (c, f);
                n += 1;
            }
        }
        let mut p = p;
        for (c, f) in &flat[..n] {
            let s = dot(sub(p, *c), *f);
            let share = (2.0 - 2.0 * s / reach).clamp(0.0, 1.0);
            p = add(p, scale(*f, -(s + into) * share));
        }
        p
    }

    /// Put the flat walls within `reach` of `p` (own space) into `out`.
    pub(crate) fn touch(&self, p: V3, reach: f32, at: &Pose, whose: u32, out: &mut Touch) {
        for k in self.near(p) {
            let t = &self.tris[*k as usize];
            let c = on_triangle(p, t);
            let e = sub(p, c);
            let l = len(e);
            // only what it faces: the rest of the same flat wall, seen from the side, is not another wall
            let face = unit(cross(sub(t[1], t[0]), sub(t[2], t[0])));
            if l < reach && l > 1e-9 && dot(e, face).abs() > 0.95 * l {
                let n = scale(e, 1.0 / l);
                let n = std::array::from_fn(|i| at[i][0] * n[0] + at[i][1] * n[1] + at[i][2] * n[2]);
                out.put(n, l, whose, dot(e, face) > 0.0);
            }
        }
    }
}

//! Bounding boxes, a small binary BVH over boxes, ray and box queries, triangle tests.
//! f32 throughout (oracle precision is about 0.1 mm at metre scale).

/// 3-vector.
pub type V3 = [f32; 3];

/// `a - b`.
///
/// ```
/// assert_eq!(kiln_oracle::bvh::sub([3.0, 2.0, 1.0], [1.0, 1.0, 1.0]), [2.0, 1.0, 0.0]);
/// ```
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Dot product.
///
/// ```
/// assert_eq!(kiln_oracle::bvh::dot([1.0, 2.0, 3.0], [1.0, 1.0, 1.0]), 6.0);
/// ```
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Cross product.
///
/// ```
/// assert_eq!(kiln_oracle::bvh::cross([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]);
/// ```
pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Axis-aligned box. Empty when `min > max`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: V3,
    pub max: V3,
}

impl Default for Aabb {
    fn default() -> Self {
        Aabb::EMPTY
    }
}

impl Aabb {
    /// The empty box.
    pub const EMPTY: Aabb = Aabb {
        min: [f32::INFINITY; 3],
        max: [f32::NEG_INFINITY; 3],
    };

    /// Box of a set of points.
    ///
    /// ```
    /// let b = kiln_oracle::Aabb::of(&[[0.0, 1.0, 2.0], [1.0, 0.0, 3.0]]);
    /// assert_eq!((b.min, b.max), ([0.0, 0.0, 2.0], [1.0, 1.0, 3.0]));
    /// ```
    pub fn of(pts: &[V3]) -> Aabb {
        let mut b = Aabb::EMPTY;
        for p in pts {
            b.grow(*p);
        }
        b
    }

    /// Extend to contain `p`.
    ///
    /// ```
    /// let mut b = kiln_oracle::Aabb::EMPTY;
    /// b.grow([1.0, 2.0, 3.0]);
    /// assert_eq!(b.min, b.max);
    /// ```
    pub fn grow(&mut self, p: V3) {
        for (i, &v) in p.iter().enumerate() {
            self.min[i] = self.min[i].min(v);
            self.max[i] = self.max[i].max(v);
        }
    }

    /// Extend to contain `b`.
    ///
    /// ```
    /// let mut a = kiln_oracle::Aabb::of(&[[0.0; 3]]);
    /// a.union(&kiln_oracle::Aabb::of(&[[1.0; 3]]));
    /// assert_eq!(a.max, [1.0; 3]);
    /// ```
    pub fn union(&mut self, b: &Aabb) {
        if !b.is_empty() {
            self.grow(b.min);
            self.grow(b.max);
        }
    }

    /// No points.
    ///
    /// ```
    /// assert!(kiln_oracle::Aabb::EMPTY.is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.min[0] > self.max[0]
    }

    /// Size per axis (zero when empty).
    ///
    /// ```
    /// assert_eq!(kiln_oracle::Aabb::of(&[[0.0; 3], [1.0, 2.0, 3.0]]).size(), [1.0, 2.0, 3.0]);
    /// ```
    pub fn size(&self) -> V3 {
        if self.is_empty() {
            return [0.0; 3];
        }
        sub(self.max, self.min)
    }

    /// Centre.
    ///
    /// ```
    /// assert_eq!(kiln_oracle::Aabb::of(&[[0.0; 3], [2.0; 3]]).center(), [1.0; 3]);
    /// ```
    pub fn center(&self) -> V3 {
        [
            (self.min[0] + self.max[0]) * 0.5,
            (self.min[1] + self.max[1]) * 0.5,
            (self.min[2] + self.max[2]) * 0.5,
        ]
    }

    /// Do the boxes overlap by more than `eps` on every axis (negative `eps` = touching counts)?
    ///
    /// ```
    /// use kiln_oracle::Aabb;
    /// let a = Aabb { min: [0.0; 3], max: [1.0; 3] };
    /// let b = Aabb { min: [0.5; 3], max: [2.0; 3] };
    /// assert!(a.overlaps(&b, 0.0) && !a.overlaps(&b, 0.6));
    /// ```
    pub fn overlaps(&self, b: &Aabb, eps: f32) -> bool {
        (0..3).all(|i| self.min[i] + eps < b.max[i] && b.min[i] + eps < self.max[i])
    }

    /// Overlap extent per axis (negative = gap).
    ///
    /// ```
    /// use kiln_oracle::Aabb;
    /// let a = Aabb { min: [0.0; 3], max: [1.0; 3] };
    /// let b = Aabb { min: [0.5, 0.5, 2.0], max: [2.0; 3] };
    /// assert_eq!(a.overlap(&b), [0.5, 0.5, -1.0]);
    /// ```
    pub fn overlap(&self, b: &Aabb) -> V3 {
        let mut o = [0.0; 3];
        for (i, v) in o.iter_mut().enumerate() {
            *v = self.max[i].min(b.max[i]) - self.min[i].max(b.min[i]);
        }
        o
    }

    fn axis(&self) -> usize {
        let s = self.size();
        if s[0] >= s[1] && s[0] >= s[2] {
            0
        } else if s[1] >= s[2] {
            1
        } else {
            2
        }
    }

    /// Slab test: entry distance along `o + t d` (`inv = 1/d`) when the box is hit within `[0, tmax]`.
    ///
    /// ```
    /// let b = kiln_oracle::Aabb { min: [0.0, 0.0, 2.0], max: [1.0, 1.0, 3.0] };
    /// let inv = [f32::INFINITY, f32::INFINITY, 1.0];
    /// assert_eq!(b.ray([0.5, 0.5, 0.0], inv, 10.0), Some(2.0));
    /// assert_eq!(b.ray([0.5, 0.5, 0.0], inv, 1.0), None);
    /// ```
    pub fn ray(&self, o: V3, inv: V3, tmax: f32) -> Option<f32> {
        let (mut t0, mut t1) = (0.0f32, tmax);
        for i in 0..3 {
            let a = (self.min[i] - o[i]) * inv[i];
            let b = (self.max[i] - o[i]) * inv[i];
            if a.is_nan() || b.is_nan() {
                // ray parallel to the slab and on its boundary
                if o[i] < self.min[i] || o[i] > self.max[i] {
                    return None;
                }
                continue;
            }
            let (a, b) = if a <= b { (a, b) } else { (b, a) };
            t0 = t0.max(a);
            t1 = t1.min(b);
            if t0 > t1 {
                return None;
            }
        }
        Some(t0)
    }

    /// Box of the 8 transformed corners (row-major affine `m`).
    ///
    /// ```
    /// let mut m = kiln_ir::math::IDENTITY;
    /// m[0][3] = 1.0;
    /// let b = kiln_oracle::Aabb::of(&[[0.0; 3], [1.0; 3]]).transform(&m);
    /// assert_eq!(b.min, [1.0, 0.0, 0.0]);
    /// ```
    pub fn transform(&self, m: &kiln_ir::math::Mat4) -> Aabb {
        let mut out = Aabb::EMPTY;
        if self.is_empty() {
            return out;
        }
        for c in 0..8 {
            let p = [
                if c & 1 == 0 { self.min[0] } else { self.max[0] },
                if c & 2 == 0 { self.min[1] } else { self.max[1] },
                if c & 4 == 0 { self.min[2] } else { self.max[2] },
            ];
            out.grow(crate::geo::xform(m, p));
        }
        out
    }
}

#[derive(Clone, Copy, Debug)]
struct Node {
    bb: Aabb,
    /// Leaf: first item slot; inner: index of the right child (left child = next node).
    a: u32,
    /// Leaf item count (0 = inner node).
    n: u32,
}

/// An item while the tree is made: its centre goes with it, so that sorting reads memory in order.
#[derive(Clone, Copy)]
struct Item {
    c: V3,
    i: u32,
}

/// Items above which the two halves of a tree are made at the same time.
const APART: usize = 20_000;

/// Make the tree over `it`, whose first slot is `s`, and return its box: boxes are put together from below.
fn split(nodes: &mut Vec<Node>, boxes: &[Aabb], it: &mut [Item], s: usize, cores: usize) -> Aabb {
    let ni = nodes.len();
    let n = it.len();
    nodes.push(Node { bb: Aabb::EMPTY, a: s as u32, n: n as u32 });
    let mut cb = Aabb::EMPTY;
    if n > 4 {
        it.iter().for_each(|x| cb.grow(x.c));
    }
    if cb.size().iter().all(|&x| x <= 0.0) {
        let mut bb = Aabb::EMPTY;
        it.iter().for_each(|x| bb.union(&boxes[x.i as usize]));
        nodes[ni].bb = bb;
        return bb;
    }
    let (ax, mid) = (cb.axis(), n / 2);
    it.select_nth_unstable_by(mid, |x, y| x.c[ax].total_cmp(&y.c[ax]));
    let (l, r) = it.split_at_mut(mid);
    let (mut bb, right, ri);
    if cores > 1 && mid > APART {
        let mut far = Vec::with_capacity(r.len() / 2 + 1);
        (bb, right) = std::thread::scope(|t| {
            let h = t.spawn(|| split(&mut far, boxes, r, s + mid, cores / 2));
            let near = split(nodes, boxes, l, s, cores / 2);
            (near, h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
        });
        ri = nodes.len();
        nodes.extend(far.into_iter().map(|n| if n.n == 0 { Node { a: n.a + ri as u32, ..n } } else { n }));
    } else {
        bb = split(nodes, boxes, l, s, 1);
        ri = nodes.len();
        right = split(nodes, boxes, r, s + mid, 1);
    }
    bb.union(&right);
    nodes[ni] = Node { bb, a: ri as u32, n: 0 };
    bb
}

/// Binary BVH over item boxes (median split on the longest centroid axis, leaves of <= 4 items).
#[derive(Clone, Debug, Default)]
pub struct Bvh {
    nodes: Vec<Node>,
    items: Vec<u32>,
    /// Item bounds, by item index.
    boxes: Vec<Aabb>,
}

impl Bvh {
    /// Build over item bounds (item index = position in `bounds`).
    ///
    /// ```
    /// use kiln_oracle::{Aabb, Bvh};
    /// let boxes: Vec<Aabb> = (0..10).map(|i| Aabb { min: [i as f32, 0.0, 0.0], max: [i as f32 + 0.5, 1.0, 1.0] }).collect();
    /// let b = Bvh::build(&boxes);
    /// let mut hits = vec![];
    /// b.query(&Aabb { min: [3.2, 0.0, 0.0], max: [4.2, 1.0, 1.0] }, &mut |i| hits.push(i));
    /// hits.sort();
    /// assert_eq!(hits, vec![3, 4]);
    /// ```
    pub fn build(bounds: &[Aabb]) -> Bvh {
        let mut it: Vec<Item> = bounds.iter().enumerate().map(|(i, b)| Item { c: b.center(), i: i as u32 }).collect();
        let mut nodes = Vec::with_capacity(bounds.len() / 2 + 1);
        if !it.is_empty() {
            let cores = if it.len() > 2 * APART { std::thread::available_parallelism().map_or(1, |n| n.get()).min(8) } else { 1 };
            split(&mut nodes, bounds, &mut it, 0, cores);
        }
        Bvh { nodes, items: it.iter().map(|x| x.i).collect(), boxes: bounds.to_vec() }
    }

    /// Bounds of everything.
    ///
    /// ```
    /// assert!(kiln_oracle::Bvh::build(&[]).bounds().is_empty());
    /// ```
    pub fn bounds(&self) -> Aabb {
        self.nodes.first().map(|n| n.bb).unwrap_or(Aabb::EMPTY)
    }

    /// Visit every item whose box overlaps or touches `q` (see [`Bvh::build`]).
    pub fn query(&self, q: &Aabb, f: &mut dyn FnMut(usize)) {
        let near = |b: &Aabb| b.overlaps(q, -1e-6);
        if !self.nodes.first().is_some_and(|n| near(&n.bb)) {
            return;
        }
        // a tree of halves is at most 32 deep, and one child of each node on the way waits
        let mut wait = [0u32; 64];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let i = wait[top] as usize;
            let n = &self.nodes[i];
            if n.n > 0 {
                for &it in &self.items[n.a as usize..(n.a + n.n) as usize] {
                    if near(&self.boxes[it as usize]) {
                        f(it as usize);
                    }
                }
            } else {
                for c in [n.a, i as u32 + 1] {
                    if near(&self.nodes[c as usize].bb) {
                        wait[top] = c;
                        top += 1;
                    }
                }
            }
        }
    }

    /// Closest hit along `o + t d`, `t` in `(0, tmax)`. `hit(item, tmax)` tests one item and
    /// returns its distance.
    ///
    /// ```
    /// use kiln_oracle::{Aabb, Bvh};
    /// let boxes = vec![Aabb { min: [0.0, 0.0, 2.0], max: [1.0, 1.0, 3.0] }, Aabb { min: [0.0, 0.0, 5.0], max: [1.0, 1.0, 6.0] }];
    /// let b = Bvh::build(&boxes);
    /// let hit = b.ray([0.5, 0.5, 0.0], [0.0, 0.0, 1.0], 100.0, &mut |i, _| Some(boxes[i].min[2]));
    /// assert_eq!(hit, Some((0, 2.0)));
    /// ```
    pub fn ray(
        &self,
        o: V3,
        d: V3,
        tmax: f32,
        hit: &mut dyn FnMut(usize, f32) -> Option<f32>,
    ) -> Option<(usize, f32)> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = [1.0 / d[0], 1.0 / d[1], 1.0 / d[2]];
        let mut best: Option<(usize, f32)> = None;
        let mut tm = tmax;
        let mut stack = vec![0usize];
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i];
            if n.bb.ray(o, inv, tm).is_none() {
                continue;
            }
            if n.n > 0 {
                for &it in &self.items[n.a as usize..(n.a + n.n) as usize] {
                    if let Some(t) = hit(it as usize, tm) {
                        if t < tm {
                            tm = t;
                            best = Some((it as usize, t));
                        }
                    }
                }
            } else {
                let (l, r) = (i + 1, n.a as usize);
                let tl = self.nodes[l].bb.ray(o, inv, tm);
                let tr = self.nodes[r].bb.ray(o, inv, tm);
                match (tl, tr) {
                    (Some(a), Some(b)) if a <= b => {
                        stack.push(r);
                        stack.push(l);
                    }
                    (Some(_), Some(_)) => {
                        stack.push(l);
                        stack.push(r);
                    }
                    (Some(_), None) => stack.push(l),
                    (None, Some(_)) => stack.push(r),
                    _ => {}
                }
            }
        }
        best
    }
}

/// Two-sided Moller-Trumbore: distance along `o + t d` to triangle `t`, if `0 < t < tmax`.
///
/// ```
/// let t = [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0]];
/// assert_eq!(kiln_oracle::bvh::ray_tri([0.2, 0.2, 0.0], [0.0, 0.0, 1.0], &t, 10.0), Some(1.0));
/// ```
pub fn ray_tri(o: V3, d: V3, t: &[V3; 3], tmax: f32) -> Option<f32> {
    ray_tri_side(o, d, t, tmax).map(|(t, _)| t)
}

/// Like [`ray_tri`], also telling whether the front face (counter-clockwise winding) was hit.
///
/// ```
/// let t = [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0]]; // normal +Z
/// assert_eq!(kiln_oracle::bvh::ray_tri_side([0.2, 0.2, 2.0], [0.0, 0.0, -1.0], &t, 10.0), Some((1.0, true)));
/// assert_eq!(kiln_oracle::bvh::ray_tri_side([0.2, 0.2, 0.0], [0.0, 0.0, 1.0], &t, 10.0), Some((1.0, false)));
/// ```
pub fn ray_tri_side(o: V3, d: V3, t: &[V3; 3], tmax: f32) -> Option<(f32, bool)> {
    let e1 = sub(t[1], t[0]);
    let e2 = sub(t[2], t[0]);
    let p = cross(d, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-14 {
        return None;
    }
    let inv = 1.0 / det;
    let s = sub(o, t[0]);
    let u = dot(s, p) * inv;
    if !(-1e-6..=1.0 + 1e-6).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = dot(d, q) * inv;
    if v < -1e-6 || u + v > 1.0 + 1e-6 {
        return None;
    }
    let tt = dot(e2, q) * inv;
    (tt > 1e-7 && tt < tmax).then_some((tt, det > 0.0))
}

/// Does segment `a-b` pierce triangle `t` (unit normal `n`) with its ends more than `eps` on
/// opposite sides?
fn seg_tri(a: V3, b: V3, t: &[V3; 3], n: V3, eps: f32) -> bool {
    let da = dot(sub(a, t[0]), n);
    let db = dot(sub(b, t[0]), n);
    if !((da < -eps && db > eps) || (da > eps && db < -eps)) {
        return false;
    }
    let k = da / (da - db);
    let p = [
        a[0] + (b[0] - a[0]) * k,
        a[1] + (b[1] - a[1]) * k,
        a[2] + (b[2] - a[2]) * k,
    ];
    let mut sign = 0.0f32;
    for i in 0..3 {
        let c = dot(cross(sub(t[(i + 1) % 3], t[i]), sub(p, t[i])), n);
        if c.abs() < 1e-14 {
            continue;
        }
        if sign == 0.0 {
            sign = c.signum();
        } else if c.signum() != sign {
            return false;
        }
    }
    true
}

/// Do two triangles cross each other by more than `eps`? Touching and coplanar contact do not count.
///
/// ```
/// use kiln_oracle::bvh::tri_tri;
/// let a = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]];
/// let crossing = [[0.5, 0.5, -1.0], [0.5, 0.5, 1.0], [1.0, 0.2, 0.0]];
/// let touching = [[0.5, 0.5, 0.0], [0.5, 0.5, 1.0], [1.0, 0.2, 1.0]];
/// assert!(tri_tri(&a, &crossing, 1e-4));
/// assert!(!tri_tri(&a, &touching, 1e-4));
/// ```
pub fn tri_tri(a: &[V3; 3], b: &[V3; 3], eps: f32) -> bool {
    let normal = |t: &[V3; 3]| cross(sub(t[1], t[0]), sub(t[2], t[0]));
    // most pairs lie on one side of each other's plane: asked first, without a root
    let parted = |t: &[V3; 3], n: V3, o: &[V3; 3]| {
        let d = o.map(|p| dot(sub(p, t[0]), n));
        d.iter().any(|x| *x < 0.0) && d.iter().any(|x| *x > 0.0)
    };
    let (na, nb) = (normal(a), normal(b));
    let (by_b, by_a) = (parted(b, nb, a), parted(a, na, b));
    if !by_a && !by_b {
        return false;
    }
    let unit = |n: V3| {
        let l = dot(n, n).sqrt();
        (l > 1e-20).then(|| [n[0] / l, n[1] / l, n[2] / l])
    };
    let (Some(na), Some(nb)) = (unit(na), unit(nb)) else {
        return false;
    };
    by_b && (0..3).any(|i| seg_tri(a[i], a[(i + 1) % 3], b, nb, eps))
        || by_a && (0..3).any(|i| seg_tri(b[i], b[(i + 1) % 3], a, na, eps))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that look random and are the same each time.
    fn some(n: usize, size: f32) -> Vec<[V3; 3]> {
        let mut x = 7u32;
        let mut next = move || {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 8) as f32 / (1 << 24) as f32
        };
        (0..n)
            .map(|_| {
                let c = [next(), next(), next()];
                [0; 3].map(|_| [0, 1, 2].map(|k| c[k] + size * (next() - 0.5)))
            })
            .collect()
    }

    /// The tree finds what looking at every item finds, also when its halves were made side by side.
    #[test]
    fn the_tree_misses_nothing() {
        for (n, size) in [(1, 1.0), (4, 0.5), (5, 0.5), (700, 0.1), (60_000, 0.01)] {
            let t = some(n, size);
            let boxes: Vec<Aabb> = t.iter().map(|t| Aabb::of(t)).collect();
            let tree = Bvh::build(&boxes);
            assert!(boxes.iter().all(|b| b.min.iter().zip(&tree.bounds().min).all(|(a, b)| a >= b)));
            for q in some(20, 0.3).iter().map(|t| Aabb::of(t)) {
                let mut got = vec![];
                tree.query(&q, &mut |i| got.push(i));
                got.sort_unstable();
                let want: Vec<usize> = (0..n).filter(|i| boxes[*i].overlaps(&q, -1e-6)).collect();
                assert_eq!(got, want);
            }
        }
    }
}

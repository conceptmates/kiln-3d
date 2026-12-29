//! Sculpting by text and whole-shape bends: `push`, `inflate`, `smooth`, `crease`, `flatten` at a place, `bend`,
//! `twist`, `taper`, `lattice`, and `blob`, a skin over balls that melt together.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Brush {
    Push,
    Inflate,
    Smooth,
    Crease,
    Flatten,
}

#[derive(Clone, Debug)]
pub(crate) enum Warp {
    /// Degrees over the whole length along the axis.
    Bend(f64),
    Twist(f64),
    /// Size at the far end.
    Taper(f64),
    /// Points along x, y, z, and how far each is moved.
    Lattice([usize; 3], Vec<V3>),
}

/// A stroke is one touch along a line of points.
fn away(p: V3, path: &[V3]) -> (f64, V3) {
    let mut best = (f64::MAX, path[0]);
    let mut see = |c: V3| {
        let d = len(sub(p, c));
        if d < best.0 {
            best = (d, c);
        }
    };
    see(path[0]);
    for w in path.windows(2) {
        let e = sub(w[1], w[0]);
        let t = (dot(sub(p, w[0]), e) / dot(e, e).max(1e-300)).clamp(0.0, 1.0);
        see(add(w[0], mul(e, t)));
    }
    best
}

impl Body {
    /// Halves edges `want` asks for until it asks for none; triangles stay joined, what corners carry is mixed.
    pub(super) fn split(&mut self, want: &dyn Fn(V3, V3) -> bool, most: usize) -> bool {
        for _ in 0..24 {
            let mut mid: HashMap<(u32, u32), u32> = HashMap::new();
            for t in &self.ts {
                for k in 0..3 {
                    let (a, b) = (t.v[k], t.v[(k + 1) % 3]);
                    let e = (a.min(b), a.max(b));
                    let (p, q) = (self.vs[e.0 as usize], self.vs[e.1 as usize]);
                    if !mid.contains_key(&e) && want(p, q) {
                        mid.insert(e, 0);
                    }
                }
            }
            // the longest edge of a cut triangle is cut too: no slivers
            loop {
                let mut more = false;
                for t in &self.ts {
                    let e = [0, 1, 2].map(|k| {
                        let (a, b) = (t.v[k], t.v[(k + 1) % 3]);
                        (a.min(b), a.max(b))
                    });
                    if !e.iter().any(|e| mid.contains_key(e)) {
                        continue;
                    }
                    let l = e.map(|e| len(sub(self.vs[e.0 as usize], self.vs[e.1 as usize])));
                    let k = (0..3)
                        .max_by(|a, b| l[*a].total_cmp(&l[*b]).then(e[*a].cmp(&e[*b])))
                        .expect("three");
                    more |= mid.insert(e[k], 0).is_none();
                }
                if !more {
                    break;
                }
            }
            if mid.is_empty() {
                return true;
            }
            if self.ts.len() + mid.len() * 2 > most {
                return false;
            }
            let mut es: Vec<(u32, u32)> = mid.keys().copied().collect();
            es.sort_unstable();
            for e in es {
                let p = mul(add(self.vs[e.0 as usize], self.vs[e.1 as usize]), 0.5);
                mid.insert(e, self.vs.len() as u32);
                self.vs.push(p);
            }
            let old = std::mem::take(&mut self.ts);
            let mut poly = 0;
            for t in old {
                let m = [0, 1, 2].map(|k| {
                    let (a, b) = (t.v[k], t.v[(k + 1) % 3]);
                    mid.get(&(a.min(b), a.max(b))).copied()
                });
                let half = |a: usize| {
                    let mut w = [0.0; 3];
                    w[a] = 0.5;
                    w[(a + 1) % 3] = 0.5;
                    blend(&t.c, w)
                };
                let mut put = |x: [(u32, Corner); 3]| {
                    self.ts.push(Tri {
                        v: x.map(|x| x.0),
                        c: x.map(|x| x.1),
                        slot: t.slot,
                        poly,
                    });
                    poly += 1;
                };
                let c = |k: usize| (t.v[k % 3], t.c[k % 3]);
                let h = |k: usize| (m[k % 3].expect("cut"), half(k % 3));
                match m.iter().flatten().count() {
                    0 => put([c(0), c(1), c(2)]),
                    1 => {
                        let k = (0..3).find(|k| m[*k].is_some()).expect("one");
                        put([c(k), h(k), c(k + 2)]);
                        put([h(k), c(k + 1), c(k + 2)]);
                    }
                    2 => {
                        // the corner between the two cut edges, then the rest over its shorter diagonal
                        let k = (0..3)
                            .find(|k| m[*k].is_some() && m[(k + 1) % 3].is_some())
                            .expect("two");
                        put([h(k), c(k + 1), h(k + 1)]);
                        let at = |v: u32| self.vs[v as usize];
                        let d1 = len(sub(at(c(k).0), at(h(k + 1).0)));
                        let d2 = len(sub(at(h(k).0), at(c(k + 2).0)));
                        if d1 <= d2 {
                            put([c(k), h(k), h(k + 1)]);
                            put([c(k), h(k + 1), c(k + 2)]);
                        } else {
                            put([c(k), h(k), c(k + 2)]);
                            put([h(k), h(k + 1), c(k + 2)]);
                        }
                    }
                    _ => {
                        put([c(0), h(0), h(2)]);
                        put([h(0), c(1), h(1)]);
                        put([h(2), h(1), c(2)]);
                        put([h(0), h(1), h(2)]);
                    }
                }
            }
        }
        true
    }

    /// Area weighted normal of every vertex.
    fn normals(&self) -> Vec<V3> {
        let mut n = vec![[0.0; 3]; self.vs.len()];
        for t in &self.ts {
            let g = self.normal(t);
            for v in t.v {
                n[v as usize] = add(n[v as usize], g);
            }
        }
        n.into_iter().map(unit).collect()
    }

    /// Triangles that touch a moved vertex get new normals.
    pub(super) fn moved_normals(&mut self, moved: &[bool], deg: f64) {
        let which: Vec<u32> = (0..self.ts.len() as u32)
            .filter(|i| self.ts[*i as usize].v.iter().any(|v| moved[*v as usize]))
            .collect();
        self.smooth(&which, deg);
        // each triangle is its own face now
        for (i, t) in self.ts.iter_mut().enumerate() {
            t.poly = i as u32;
        }
    }
}

/// Most triangles a brush or a bend may refine a shape to.
pub(super) const MOST: usize = 2_000_000;

#[allow(clippy::too_many_arguments)]
pub(super) fn brush(
    a: &Body,
    kind: Brush,
    at: &[V3],
    r: f64,
    by: f64,
    dir: Option<V3>,
    key: u64,
) -> R<(Body, Option<&'static str>)> {
    let mut b = a.clone();
    b.key = key;
    if !b.vs.iter().any(|v| away(*v, at).0 < r) {
        // big flat faces have no vertex near: look at the faces
        let hit = b.ts.iter().any(|t| {
            let q = b.place(t);
            at.iter().any(|p| len(sub(*p, closest(*p, &q))) < r)
        });
        if !hit {
            return Ok((b, Some("nothing was touched: no surface within r of at")));
        }
    }
    let fine = r / 8.0;
    let near = |p: V3, q: V3| {
        let l = len(sub(q, p));
        if l <= fine {
            return false;
        }
        // the edge comes into reach somewhere
        let e = sub(q, p);
        at.iter().any(|c| {
            let t = (dot(sub(*c, p), e) / dot(e, e)).clamp(0.0, 1.0);
            len(sub(add(p, mul(e, t)), *c)) < r * 1.05
        }) || [p, q, mul(add(p, q), 0.5)]
            .iter()
            .any(|x| away(*x, at).0 < r * 1.05)
    };
    // a face can be hit in its middle with all edges far away: cut those first
    for _ in 0..24 {
        let far: Vec<[V3; 3]> =
            b.ts.iter()
                .map(|t| b.place(t))
                .filter(|q| {
                    let l = (0..3)
                        .map(|k| len(sub(q[k], q[(k + 1) % 3])))
                        .fold(0.0, f64::max);
                    l > r && at.iter().any(|p| len(sub(*p, closest(*p, q))) < r)
                })
                .collect();
        if far.is_empty() {
            break;
        }
        let bits = |p: V3| p.map(f64::to_bits);
        let es: std::collections::HashSet<_> = far
            .iter()
            .flat_map(|q| {
                (0..3).map(|k| {
                    let (x, y) = (bits(q[k]), bits(q[(k + 1) % 3]));
                    (x.min(y), x.max(y))
                })
            })
            .collect();
        // one round only: the next one looks again
        let round = std::cell::RefCell::new(es);
        b.split(
            &|p, q| {
                let (x, y) = (bits(p), bits(q));
                len(sub(p, q)) > r * 0.5 && round.borrow_mut().remove(&(x.min(y), x.max(y)))
            },
            MOST,
        );
    }
    let full = b.split(&near, MOST);
    let n = b.normals();
    // smooth fall-off, flat in the middle and at the rim
    let w: Vec<f64> =
        b.vs.iter()
            .map(|v| {
                let d = (away(*v, at).0 / r).min(1.0);
                (1.0 - d * d).powi(2)
            })
            .collect();
    let moved: Vec<bool> = w.iter().map(|w| *w > 0.0).collect();
    let sum = |f: &dyn Fn(usize) -> V3| {
        (0..w.len())
            .filter(|i| moved[*i])
            .fold(([0.0; 3], 0.0), |(s, k), i| {
                (add(s, mul(f(i), w[i])), k + w[i])
            })
    };
    let mean = unit(sum(&|i| n[i]).0);
    match kind {
        Brush::Push => {
            let d = dir.map_or(mean, unit);
            for (v, w) in b.vs.iter_mut().zip(&w) {
                *v = add(*v, mul(d, by * w));
            }
        }
        Brush::Inflate => {
            for i in 0..w.len() {
                b.vs[i] = add(b.vs[i], mul(n[i], by * w[i]));
            }
        }
        Brush::Flatten => {
            let (s, k) = sum(&|i| b.vs[i]);
            let c = mul(s, 1.0 / k.max(1e-300));
            let d = dir.map_or(mean, unit);
            for (v, w) in b.vs.iter_mut().zip(&w) {
                let up = dot(sub(*v, c), d);
                *v = sub(*v, mul(d, up * (w * 1.5).min(1.0) * by));
            }
        }
        Brush::Crease => {
            // a narrow groove, its sides drawn together
            for i in 0..w.len() {
                if !moved[i] {
                    continue;
                }
                let (d, c) = away(b.vs[i], at);
                let to = sub(c, b.vs[i]);
                let side = sub(to, mul(n[i], dot(to, n[i])));
                let k = (1.0 - d / r).max(0.0).powi(3);
                b.vs[i] = add(b.vs[i], mul(side, 0.35 * w[i]));
                b.vs[i] = sub(b.vs[i], mul(n[i], by * k));
            }
        }
        Brush::Smooth => {
            let mut nb: Vec<Vec<u32>> = vec![vec![]; b.vs.len()];
            for t in &b.ts {
                for k in 0..3 {
                    nb[t.v[k] as usize].push(t.v[(k + 1) % 3]);
                    nb[t.v[k] as usize].push(t.v[(k + 2) % 3]);
                }
            }
            // as many rounds as carry a bump of this size away
            for _ in 0..40 {
                let was = b.vs.clone();
                for i in (0..w.len()).filter(|i| moved[*i] && !nb[*i].is_empty()) {
                    let s = nb[i].iter().fold([0.0; 3], |s, j| add(s, was[*j as usize]));
                    let c = mul(s, 1.0 / nb[i].len() as f64);
                    b.vs[i] = add(was[i], mul(sub(c, was[i]), (by * w[i]).clamp(0.0, 1.0)));
                }
            }
        }
    }
    let deg = if kind == Brush::Crease { 50.0 } else { 75.0 };
    b.moved_normals(&moved, deg);
    Ok((
        b,
        (!full).then_some("the brush is small for this shape: 2 million triangles were not enough"),
    ))
}

pub(super) fn warp(a: &Body, w: &Warp, axis: usize, key: u64) -> R<Body> {
    let mut b = a.clone();
    b.key = key;
    let (lo, hi) = b.bounds();
    let d = sub(hi, lo);
    let long = d[axis];
    if long < 1e-9 && !matches!(w, Warp::Lattice(..)) {
        return no(
            "it is flat along this axis",
            "axis= along the length of the shape",
        );
    }
    // pieces short enough to follow the curve
    let step: V3 = match w {
        Warp::Bend(g) | Warp::Twist(g) => {
            let n = (g.abs() / 4.0).clamp(1.0, 256.0);
            let mut s = [f64::MAX; 3];
            s[axis] = long / n;
            if matches!(w, Warp::Twist(_)) {
                // a wide face turns into a saddle
                let side = d[(axis + 1) % 3].max(d[(axis + 2) % 3]);
                let n = (g.abs() / 20.0).clamp(1.0, 24.0);
                (1..3).for_each(|k| s[(axis + k) % 3] = side / n);
            }
            s
        }
        Warp::Taper(_) => {
            let mut s = [f64::MAX; 3];
            s[axis] = long / 8.0;
            s
        }
        Warp::Lattice(n, _) => [0, 1, 2].map(|k| {
            if n[k] < 2 || d[k] < 1e-9 {
                f64::MAX
            } else {
                d[k] / ((n[k] - 1) * 8) as f64
            }
        }),
    };
    let ok = b.split(
        &|p, q| (0..3).any(|k| (p[k] - q[k]).abs() > step[k] * 1.0001),
        MOST,
    );
    if !ok {
        return no("too many triangles", "bend it before adding fine detail");
    }
    let mid = mul(add(lo, hi), 0.5);
    // the two other axes, so that x bends up, y bends up and z leans to x
    let (u, v) = match axis {
        0 => (2, 1),
        1 => (2, 0),
        _ => (0, 1),
    };
    for p in &mut b.vs {
        let t = if long > 0.0 {
            (p[axis] - lo[axis]) / long
        } else {
            0.0
        };
        match w {
            Warp::Bend(g) => {
                // the middle line keeps its length and its middle stays
                let g = g.to_radians();
                if g.abs() < 1e-9 {
                    continue;
                }
                let r = long / g;
                let a = (t - 0.5) * g;
                let h = r - (p[u] - mid[u]);
                p[axis] = mid[axis] + h * a.sin();
                p[u] = mid[u] + r - h * a.cos();
            }
            Warp::Twist(g) => {
                let (s, c) = (g.to_radians() * t).sin_cos();
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let (x, y) = (p[u] - mid[u], p[v] - mid[v]);
                p[u] = mid[u] + x * c - y * s;
                p[v] = mid[v] + x * s + y * c;
            }
            Warp::Taper(k) => {
                let k = 1.0 + (k - 1.0) * t;
                p[u] = mid[u] + (p[u] - mid[u]) * k;
                p[v] = mid[v] + (p[v] - mid[v]) * k;
            }
            Warp::Lattice(n, by) => {
                // Bernstein weights: a point pulls smoothly on all of the shape
                let ws: [Vec<f64>; 3] = [0, 1, 2].map(|k| {
                    let t = if d[k] > 1e-9 {
                        ((p[k] - lo[k]) / d[k]).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let m = n[k] - 1;
                    let mut c = 1.0;
                    (0..=m)
                        .map(|i| {
                            let x = c * t.powi(i as i32) * (1.0 - t).powi((m - i) as i32);
                            c = c * (m - i) as f64 / (i + 1) as f64;
                            x
                        })
                        .collect()
                });
                let mut o = [0.0; 3];
                for (i, m) in by.iter().enumerate() {
                    let (x, y, z) = (i % n[0], i / n[0] % n[1], i / n[0] / n[1]);
                    o = add(o, mul(*m, ws[0][x] * ws[1][y] * ws[2][z]));
                }
                *p = add(*p, o);
            }
        }
    }
    // normals: hard edges stay hard, round parts stay round
    let deg = 40.0;
    let all = vec![true; b.vs.len()];
    b.moved_normals(&all, deg);
    if b.volume() < 0.0 && a.volume() > 0.0 {
        return no("the bend turns it inside out", "a smaller angle or offset");
    }
    Ok(b)
}

/// Most cells of a `blob` along one side.
const CELLS: usize = 400;

/// Places, normals and the corners of the triangles.
pub(crate) type Skin = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<u32>);

/// Balls that melt together where they come near: positions, radius of each, cell size. The surface is where the summed
/// fall-off of all balls passes a level, as in Blender's metaballs; a ball alone keeps its radius.
pub(crate) fn blob(at: &[V3], r: &[f64], cell: f64) -> R<Skin> {
    // fall-off (1 - d²/R²)³ reaches this level at the radius of the ball
    const REACH: f64 = 1.6;
    let level = (1.0 - 1.0 / (REACH * REACH)).powi(3);
    let mut lo = [f64::MAX; 3];
    let mut hi = [f64::MIN; 3];
    for (p, r) in at.iter().zip(r) {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k] - r * REACH);
            hi[k] = hi[k].max(p[k] + r * REACH);
        }
    }
    let n = [0, 1, 2].map(|k| ((hi[k] - lo[k]) / cell).ceil() as usize + 3);
    if n.iter().any(|n| *n > CELLS) {
        let big = (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f64::max);
        return no(
            format!("{} x {} x {} cells are too many", n[0], n[1], n[2]),
            format!("cell={:.3} or more", big / (CELLS - 4) as f64),
        );
    }
    let lo = sub(lo, [cell; 3]);
    let id = |x: usize, y: usize, z: usize| x + n[0] * (y + n[1] * z);
    let mut f = vec![0.0f32; n[0] * n[1] * n[2]];
    for (p, r) in at.iter().zip(r) {
        let reach = r * REACH;
        let from = [0, 1, 2].map(|k| ((p[k] - reach - lo[k]) / cell).floor().max(0.0) as usize);
        let to = [0, 1, 2].map(|k| (((p[k] + reach - lo[k]) / cell).ceil() as usize).min(n[k] - 1));
        for z in from[2]..=to[2] {
            for y in from[1]..=to[1] {
                for x in from[0]..=to[0] {
                    let q = add(lo, [x, y, z].map(|i| i as f64 * cell));
                    let d = sub(q, *p);
                    let t = 1.0 - dot(d, d) / (reach * reach);
                    if t > 0.0 {
                        f[id(x, y, z)] += (t * t * t) as f32;
                    }
                }
            }
        }
    }
    let field = |q: V3| {
        // value and slope of the sum, exact
        at.iter().zip(r).fold((-level, [0.0; 3]), |(s, g), (p, r)| {
            let k = 1.0 / (r * REACH).powi(2);
            let d = sub(q, *p);
            let t = 1.0 - dot(d, d) * k;
            if t <= 0.0 {
                return (s, g);
            }
            (s + t * t * t, add(g, mul(d, -6.0 * k * t * t)))
        })
    };
    // surface nets: a vertex per cell the surface passes, a quad per edge it crosses
    let lev = level as f32;
    let mut of: HashMap<usize, u32> = HashMap::new();
    let (mut vs, mut ns, mut tri) = (vec![], vec![], vec![]);
    for z in 0..n[2] - 1 {
        for y in 0..n[1] - 1 {
            for x in 0..n[0] - 1 {
                let v = [0, 1, 2, 3, 4, 5, 6, 7]
                    .map(|c| f[id(x + (c & 1), y + (c >> 1 & 1), z + (c >> 2))] - lev);
                let inside = v.iter().filter(|v| **v > 0.0).count();
                if inside == 0 || inside == 8 {
                    continue;
                }
                let (mut s, mut k) = ([0.0; 3], 0.0);
                for a in 0..8usize {
                    for ax in 0..3 {
                        let b = a | 1 << ax;
                        if a == b || (v[a] > 0.0) == (v[b] > 0.0) {
                            continue;
                        }
                        let t = (v[a] / (v[a] - v[b])) as f64;
                        let mut p = [(a & 1) as f64, (a >> 1 & 1) as f64, (a >> 2) as f64];
                        p[ax] += t;
                        s = add(s, p);
                        k += 1.0;
                    }
                }
                let s = mul(s, 1.0 / k);
                let mut p = add(lo, mul(add([x as f64, y as f64, z as f64], s), cell));
                // onto the true surface, never out of its cell
                for _ in 0..3 {
                    let (v, g) = field(p);
                    let gg = dot(g, g);
                    if gg < 1e-12 {
                        break;
                    }
                    let mut st = mul(g, -v / gg);
                    let l = len(st);
                    if l > cell * 0.5 {
                        st = mul(st, cell * 0.5 / l);
                    }
                    p = add(p, st);
                }
                of.insert(id(x, y, z), vs.len() as u32);
                ns.push(unit(mul(field(p).1, -1.0)).map(|x| x as f32));
                vs.push(p);
            }
        }
    }
    for z in 1..n[2] - 1 {
        for y in 1..n[1] - 1 {
            for x in 1..n[0] - 1 {
                let a = f[id(x, y, z)] - lev > 0.0;
                for ax in 0..3 {
                    let mut e = [x, y, z];
                    e[ax] += 1;
                    if a == (f[id(e[0], e[1], e[2])] - lev > 0.0) {
                        continue;
                    }
                    let (u, w) = ((ax + 1) % 3, (ax + 2) % 3);
                    let c = |i: usize, j: usize| {
                        let mut q = [x, y, z];
                        q[u] -= i;
                        q[w] -= j;
                        of[&id(q[0], q[1], q[2])]
                    };
                    let mut q = [c(1, 1), c(0, 1), c(0, 0), c(1, 0)];
                    if !a {
                        q.reverse();
                    }
                    let l = |i: usize, j: usize| len(sub(vs[q[i] as usize], vs[q[j] as usize]));
                    if l(0, 2) <= l(1, 3) {
                        tri.extend([q[0], q[1], q[2], q[0], q[2], q[3]]);
                    } else {
                        tri.extend([q[1], q[2], q[3], q[1], q[3], q[0]]);
                    }
                }
            }
        }
    }
    if tri.is_empty() {
        return no("the balls are smaller than a cell", "a smaller cell=");
    }
    Ok((
        vs.into_iter().map(|v| v.map(|x| x as f32)).collect(),
        ns,
        tri,
    ))
}

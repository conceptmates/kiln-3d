//! Detail levels, made by kiln itself: every object gets the coarsest version of its mesh whose
//! error stays under a part of a pixel from the nearest place the camera takes in the shot. It is
//! chosen once per shot, so nothing pops; copies with the same level share one mesh.
//!
//! A level comes from joining vertices, cheapest first. What a join costs is a distance in metres:
//! how far the surface moves (quadrics), or how far the texture slides, the shading turns or the
//! colour shifts on it, whichever is most. Vertices never move, so UVs, colours and normals stay
//! exact, seams and outlines hold. Crowds of small separate pieces (leaves, needles, hair) are
//! thinned out instead: a random part stays and grows to cover the same area.
use crate::displace::Eye;
use crate::geom::{add, cross, dot, len, mul, norm, sub, V3};
use kiln_ir::{Id, MeshData, MeshSrc, ObjKind, PrimData, Scene};
use rayon::prelude::*;
use std::collections::{BinaryHeap, HashMap};

/// Sum of squared distances to planes, by area.
#[derive(Clone, Copy, Default)]
struct Quad {
    /// xx xy xz yy yz zz, x y z, 1
    q: [f64; 10],
    w: f64,
}

impl Quad {
    fn plane(n: V3, p: V3, w: f64) -> Quad {
        let [a, b, c] = n.map(f64::from);
        let d = -(a * f64::from(p[0]) + b * f64::from(p[1]) + c * f64::from(p[2]));
        let q = [
            a * a,
            a * b,
            a * c,
            b * b,
            b * c,
            c * c,
            a * d,
            b * d,
            c * d,
            d * d,
        ];
        Quad {
            q: q.map(|x| x * w),
            w,
        }
    }
    fn plus(&mut self, o: &Quad) {
        for (a, b) in self.q.iter_mut().zip(o.q) {
            *a += b;
        }
        self.w += o.w;
    }
    /// Mean distance of `p` to the planes.
    fn dist(&self, p: V3) -> f32 {
        let [x, y, z] = p.map(f64::from);
        let q = &self.q;
        let v = q[0] * x * x
            + 2.0 * (q[1] * x * y + q[2] * x * z + q[4] * y * z)
            + q[3] * y * y
            + q[5] * z * z
            + 2.0 * (q[6] * x + q[7] * y + q[8] * z)
            + q[9];
        (v.max(0.0) / self.w.max(1e-30)).sqrt() as f32
    }
}

/// A possible join of place `p` into `q`.
#[derive(PartialEq)]
struct Join {
    cost: f32,
    p: u32,
    q: u32,
}
impl Eq for Join {}
impl PartialOrd for Join {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Join {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        // the cheapest first; places break ties so runs agree
        let a = (o.cost, o.p, o.q);
        let k = a.0.total_cmp(&self.cost);
        k.then(a.1.cmp(&self.p)).then(a.2.cmp(&self.q))
    }
}

/// What a join does: the vertex each vertex of `p` turns into, and its cost.
struct Plan {
    cost: f32,
    slide: f32,
    to: Vec<(u32, u32)>,
}

/// A mesh being simplified.
pub struct Work<'a> {
    src: &'a MeshData,
    /// first vertex of each primitive
    base: Vec<u32>,
    pos: Vec<V3>,
    normal: Vec<V3>,
    uv: Vec<[f32; 2]>,
    color: Vec<[f32; 4]>,
    prim_of: Vec<u16>,
    /// place of each vertex
    at: Vec<u32>,
    tris: Vec<[u32; 3]>,
    alive: Vec<bool>,
    /// triangles of each place
    fans: Vec<Vec<u32>>,
    place: Vec<V3>,
    quads: Vec<Quad>,
    slid: Vec<f32>,
    heap: BinaryHeap<Join>,
    /// separate piece each place belongs to
    piece: Vec<u32>,
    pieces: Vec<Piece>,
}

/// A separate piece: middle, radius, area and a random number of its own.
#[derive(Clone, Copy)]
struct Piece {
    mid: V3,
    r: f32,
    area: f32,
    luck: f32,
}

/// An empty box, and a box made to hold `p`.
const NOTHING: [V3; 2] = [[f32::MAX; 3], [f32::MIN; 3]];
fn reach(b: &mut [V3; 2], p: V3) {
    let [lo, hi] = *b;
    *b = [
        [0, 1, 2].map(|k| lo[k].min(p[k])),
        [0, 1, 2].map(|k| hi[k].max(p[k])),
    ];
}

fn root(p: &mut [u32], mut i: u32) -> u32 {
    while p[i as usize] != i {
        p[i as usize] = p[p[i as usize] as usize];
        i = p[i as usize];
    }
    i
}

/// Can this mesh have levels? (Triangles only, nothing that moves its vertices.)
pub fn fits(d: &MeshData) -> bool {
    !d.prims.is_empty()
        && d.prims
            .iter()
            .all(|p| p.mode == 4 && p.joints.is_empty() && p.targets.is_empty())
}

/// Triangles of a mesh.
pub fn count(d: &MeshData) -> usize {
    let n = |p: &PrimData| match p.indices.len() {
        0 => p.positions.len(),
        n => n,
    };
    d.prims.iter().map(|p| n(p) / 3).sum()
}

impl<'a> Work<'a> {
    pub fn new(src: &'a MeshData) -> Work<'a> {
        let n: usize = src.prims.iter().map(|p| p.positions.len()).sum();
        let mut w = Work {
            src,
            base: vec![],
            pos: Vec::with_capacity(n),
            normal: Vec::with_capacity(n),
            uv: Vec::with_capacity(n),
            color: Vec::with_capacity(n),
            prim_of: Vec::with_capacity(n),
            at: vec![],
            tris: vec![],
            alive: vec![],
            fans: vec![],
            place: vec![],
            quads: vec![],
            slid: vec![],
            heap: BinaryHeap::new(),
            piece: vec![],
            pieces: vec![],
        };
        for (i, p) in src.prims.iter().enumerate() {
            let b = w.pos.len() as u32;
            let k = p.positions.len();
            w.base.push(b);
            w.pos.extend(&p.positions);
            let pad = |v: &[V3]| {
                (0..k)
                    .map(|j| v.get(j).copied().unwrap_or_default())
                    .collect::<Vec<_>>()
            };
            w.normal.extend(pad(&p.normals));
            w.uv.extend((0..k).map(|j| p.uv0.get(j).copied().unwrap_or_default()));
            w.color
                .extend((0..k).map(|j| p.colors.get(j).copied().unwrap_or([1.0; 4])));
            w.prim_of.extend(std::iter::repeat_n(i as u16, k));
            let ix: Vec<u32> = if p.indices.is_empty() {
                (0..k as u32).collect()
            } else {
                p.indices.clone()
            };
            let t = ix.as_chunks::<3>().0.iter();
            w.tris.extend(
                t.map(|t| t.map(|v| v + b))
                    .filter(|t| t.iter().all(|v| ((*v - b) as usize) < k)),
            );
        }
        let (at, places) = crate::subsurf::weld_places(&w.pos);
        w.at = at;
        w.place = vec![[0.0; 3]; places];
        for (a, p) in w.at.iter().zip(&w.pos) {
            w.place[*a as usize] = *p;
        }
        w.same();
        let at = &w.at;
        w.tris.retain(|t| {
            let [a, b, c] = t.map(|v| at[v as usize]);
            a != b && b != c && c != a
        });
        w.alive = vec![true; w.tris.len()];
        w.fans = vec![vec![]; places];
        for (i, t) in w.tris.iter().enumerate() {
            for v in t {
                w.fans[w.at[*v as usize] as usize].push(i as u32);
            }
        }
        w.split();
        w.weigh();
        let first: Vec<Join> = (0..places as u32)
            .into_par_iter()
            .flat_map_iter(|p| {
                w.around(p)
                    .into_iter()
                    .map(move |(q, _)| (p, q))
                    .collect::<Vec<_>>()
            })
            .filter_map(|(p, q)| {
                let cost = w.plan(p, q)?.cost;
                Some(Join { cost, p, q })
            })
            .collect();
        w.heap = first.into();
        w
    }

    /// Vertices that agree in everything become one, so a flat face split in triangles is free.
    fn same(&mut self) {
        let mut seen: HashMap<[u32; 11], u32> = HashMap::with_capacity(self.pos.len());
        let mut to: Vec<u32> = Vec::with_capacity(self.pos.len());
        for v in 0..self.pos.len() {
            let n = self.normal[v].map(|x| (x * 1024.0).round().to_bits());
            let c = self.color[v].map(f32::to_bits);
            let u = self.uv[v].map(f32::to_bits);
            let p = &self.src.prims[self.prim_of[v] as usize];
            // more UV sets: leave the vertex alone
            let own = if p.uv1.is_empty() && p.uv_extra.is_empty() {
                0
            } else {
                v as u32 + 1
            };
            let k = [
                self.at[v],
                u32::from(self.prim_of[v]),
                n[0],
                n[1],
                n[2],
                u[0],
                u[1],
                c[0],
                c[1] ^ c[3].rotate_left(7),
                c[2],
                own,
            ];
            to.push(*seen.entry(k).or_insert(v as u32));
        }
        for t in &mut self.tris {
            *t = t.map(|v| to[v as usize]);
        }
    }

    fn split(&mut self) {
        let mut up: Vec<u32> = (0..self.place.len() as u32).collect();
        for t in &self.tris {
            let [a, b, c] = t.map(|v| self.at[v as usize]);
            let r = root(&mut up, a);
            for x in [b, c] {
                let y = root(&mut up, x);
                up[y as usize] = r;
            }
        }
        let mut ids: HashMap<u32, u32> = HashMap::new();
        let mut lo: Vec<[V3; 2]> = vec![];
        self.piece = vec![0; self.place.len()];
        for p in 0..self.place.len() {
            let r = root(&mut up, p as u32);
            let i = *ids.entry(r).or_insert_with(|| {
                lo.push(NOTHING);
                lo.len() as u32 - 1
            });
            self.piece[p] = i;
            reach(&mut lo[i as usize], self.place[p]);
        }
        self.pieces = lo
            .iter()
            .map(|[a, b]| {
                let mid = mul(add(*a, *b), 0.5);
                let h = crate::hash::hash3(mid[0].to_bits(), mid[1].to_bits(), mid[2].to_bits());
                Piece {
                    mid,
                    r: len(sub(*b, *a)) * 0.5,
                    area: 0.0,
                    luck: crate::hash::to_01(h),
                }
            })
            .collect();
    }

    fn face(&self, t: u32) -> V3 {
        let [a, b, c] = self.tris[t as usize].map(|v| self.pos[v as usize]);
        cross(sub(b, a), sub(c, a))
    }

    fn weigh(&mut self) {
        self.quads = vec![Quad::default(); self.place.len()];
        self.slid = vec![0.0; self.place.len()];
        for t in 0..self.tris.len() as u32 {
            let n = self.face(t);
            let area = len(n) * 0.5;
            let at = self.tris[t as usize].map(|v| self.at[v as usize]);
            self.pieces[self.piece[at[0] as usize] as usize].area += area;
            if area <= 0.0 {
                continue;
            }
            let q = Quad::plane(norm(n), self.place[at[0] as usize], f64::from(area));
            for p in at {
                self.quads[p as usize].plus(&q);
            }
        }
        // outlines hold: a plane that stands on each edge with one triangle
        for p in 0..self.place.len() as u32 {
            for (q, k) in self.around(p) {
                if k != 1 || q < p {
                    continue;
                }
                let Some(t) = self.shared(p, q).next() else {
                    continue;
                };
                let (a, b) = (self.place[p as usize], self.place[q as usize]);
                let e = sub(b, a);
                let l = len(e);
                let n = norm(cross(e, self.face(t)));
                let k = Quad::plane(n, a, f64::from(l * l) * 0.5);
                self.quads[p as usize].plus(&k);
                self.quads[q as usize].plus(&k);
            }
        }
    }

    /// Neighbours of a place and the triangles on the edge to each.
    fn around(&self, p: u32) -> Vec<(u32, u32)> {
        let mut o: Vec<(u32, u32)> = vec![];
        for t in &self.fans[p as usize] {
            for v in self.tris[*t as usize] {
                let q = self.at[v as usize];
                if q == p {
                    continue;
                }
                match o.iter_mut().find(|x| x.0 == q) {
                    Some(x) => x.1 += 1,
                    None => o.push((q, 1)),
                }
            }
        }
        o
    }

    fn shared(&self, p: u32, q: u32) -> impl Iterator<Item = u32> + '_ {
        let has = move |t: &u32| {
            self.tris[*t as usize]
                .iter()
                .any(|v| self.at[*v as usize] == q)
        };
        self.fans[p as usize].iter().copied().filter(has)
    }

    fn corner(&self, t: u32, p: u32) -> u32 {
        let t = self.tris[t as usize];
        t.into_iter()
            .find(|v| self.at[*v as usize] == p)
            .unwrap_or(t[0])
    }

    /// Can `p` go to `q`, and what does it cost?
    fn plan(&self, p: u32, q: u32) -> Option<Plan> {
        let near = self.around(p);
        let edge = near.iter().find(|x| x.0 == q)?.1;
        let rims = near.iter().filter(|x| x.1 == 1).count();
        // an outline shortens only along itself; three sheets on one edge stay
        if near.iter().any(|x| x.1 > 2) || rims > 2 || (rims > 0 && edge != 1) {
            return None;
        }
        // no fold: places next to both must be the tips of the shared triangles
        let other = self.around(q);
        let both = near
            .iter()
            .filter(|x| other.iter().any(|y| y.0 == x.0))
            .count();
        if both != edge as usize {
            return None;
        }
        let mut to: Vec<(u32, u32)> = Vec::with_capacity(4);
        for t in self.shared(p, q) {
            let (a, b) = (self.corner(t, p), self.corner(t, q));
            match to.iter().find(|x| x.0 == a) {
                Some(x) if x.1 != b => return None,
                Some(_) => {}
                None => to.push((a, b)),
            }
        }
        for t in &self.fans[p as usize] {
            let a = self.corner(*t, p);
            if to.iter().any(|x| x.0 == a) {
                continue;
            }
            // not on the edge: the vertex of q that looks most like it
            let like = |b: &u32| {
                let (a, b) = (a as usize, *b as usize);
                let u = (self.uv[a][0] - self.uv[b][0]).hypot(self.uv[a][1] - self.uv[b][1]);
                len(sub(self.normal[a], self.normal[b])) + 8.0 * u
            };
            let b = self.fans[q as usize]
                .iter()
                .map(|t| self.corner(*t, q))
                .filter(|b| self.prim_of[*b as usize] == self.prim_of[a as usize])
                .min_by(|x, y| like(x).total_cmp(&like(y)))?;
            to.push((a, b));
        }
        let (a, b) = (self.place[p as usize], self.place[q as usize]);
        let l = len(sub(b, a));
        // the best triangle for the old point of each vertex: error, how far outside
        let mut best: Vec<(f32, f32)> = vec![(0.0, f32::MAX); to.len()];
        let mut left = false;
        for t in &self.fans[p as usize] {
            let c = self.tris[*t as usize];
            if c.iter().any(|v| self.at[*v as usize] == q) {
                continue;
            }
            left = true;
            let k = c.iter().position(|v| self.at[*v as usize] == p)?;
            let i = to.iter().position(|x| x.0 == c[k])?;
            let old = self.face(*t);
            let (x, y) = (c[(k + 1) % 3] as usize, c[(k + 2) % 3] as usize);
            let (px, py) = (self.pos[x], self.pos[y]);
            let new = cross(sub(px, b), sub(py, b));
            let (lo, ln) = (len(old), len(new));
            if dot(old, new) < 0.25 * lo * ln || ln <= 1e-12 * lo {
                return None;
            }
            // no needles
            let long = dot(sub(px, b), sub(px, b)).max(dot(sub(py, b), sub(py, b)));
            let long = long.max(dot(sub(py, px), sub(py, px)));
            let was = dot(sub(px, a), sub(px, a)).max(dot(sub(py, a), sub(py, a)));
            if ln < 0.02 * long && ln / long < 0.5 * lo / was.max(dot(sub(py, px), sub(py, px))) {
                return None;
            }
            let n = mul(new, 1.0 / (ln * ln));
            let u = dot(cross(sub(px, a), sub(py, a)), n);
            let v = dot(cross(sub(py, a), sub(b, a)), n);
            let w = 1.0 - u - v;
            let out = -(u.min(v).min(w)).min(0.0);
            if out < best[i].1 {
                let f = [u, v, w].map(|x| x.max(0.0));
                let s = f[0] + f[1] + f[2];
                let fall = dot(sub(a, b), mul(new, 1.0 / ln)).abs();
                let c = [to[i].1 as usize, x, y];
                let slide = self.slide(to[i].0, c, f.map(|x| x / s), l, ln);
                best[i] = (slide.max(fall), out);
            }
        }
        if !left {
            return None;
        }
        let slide = best.iter().map(|x| x.0).fold(0.0, f32::max) + self.slid[p as usize];
        let mut k = self.quads[p as usize];
        k.plus(&self.quads[q as usize]);
        Some(Plan {
            // the worst place is about twice as far off as the mean
            cost: (2.0 * k.dist(b)).max(slide),
            slide,
            to,
        })
    }

    /// How far the picture on the surface moves at vertex `v`, now at `f` of triangle `c`, in metres.
    fn slide(&self, v: u32, c: [usize; 3], f: [f32; 3], l: f32, twice: f32) -> f32 {
        let v = v as usize;
        let mix =
            |g: &dyn Fn(usize) -> f32| -> f32 { c.iter().zip(f).map(|(i, w)| g(*i) * w).sum() };
        let mut o = 0.0f32;
        let prim = &self.src.prims[self.prim_of[v] as usize];
        if !prim.normals.is_empty() {
            let n = norm([0, 1, 2].map(|k| mix(&|i| self.normal[i][k])));
            o = o.max(len(sub(n, self.normal[v])) * l * 0.25);
        }
        if !prim.uv0.is_empty() {
            let d = [0, 1].map(|k| mix(&|i| self.uv[i][k]) - self.uv[v][k]);
            let [a, b, c] = c.map(|i| self.uv[i]);
            let flat = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
            let size = if flat > 1e-12 {
                (twice / flat).sqrt()
            } else {
                0.0
            };
            o = o.max(d[0].hypot(d[1]) * size.min(l * 1e4));
        }
        if !prim.colors.is_empty() {
            let d = [0, 1, 2, 3].map(|k| (mix(&|i| self.color[i][k]) - self.color[v][k]).abs());
            o = o.max(d.into_iter().fold(0.0, f32::max) * l);
        }
        o
    }

    /// Join until the next join would cost more than `err` metres.
    pub fn to(&mut self, err: f32) {
        while let Some(j) = self.heap.peek() {
            if j.cost > err {
                break;
            }
            let Some(Join { cost, p, q }) = self.heap.pop() else {
                break;
            };
            if self.fans[p as usize].is_empty() || self.fans[q as usize].is_empty() {
                continue;
            }
            let Some(plan) = self.plan(p, q) else {
                continue;
            };
            if plan.cost > cost * 1.0001 + 1e-12 {
                self.heap.push(Join {
                    cost: plan.cost,
                    p,
                    q,
                });
                continue;
            }
            let fan = std::mem::take(&mut self.fans[p as usize]);
            for t in fan {
                let c = self.tris[t as usize];
                if c.iter().any(|v| self.at[*v as usize] == q) {
                    self.alive[t as usize] = false;
                    for v in c {
                        let x = self.at[v as usize] as usize;
                        if x != p as usize {
                            self.fans[x].retain(|y| *y != t);
                        }
                    }
                } else {
                    self.tris[t as usize] = c.map(|v| {
                        if self.at[v as usize] == p {
                            plan.to.iter().find(|x| x.0 == v).map_or(v, |x| x.1)
                        } else {
                            v
                        }
                    });
                    self.fans[q as usize].push(t);
                }
            }
            let k = self.quads[p as usize];
            self.quads[q as usize].plus(&k);
            self.slid[q as usize] = self.slid[q as usize].max(plan.slide);
            for (n, _) in self.around(q) {
                for (p, q) in [(n, q), (q, n)] {
                    if let Some(x) = self.plan(p, q) {
                        self.heap.push(Join { cost: x.cost, p, q });
                    }
                }
            }
        }
    }

    /// The mesh as it is now, small separate pieces thinned out for an error of `err`.
    pub fn mesh(&self, err: f32) -> MeshData {
        // pieces under 3 pixels (err is half of one) in a crowd: keep a part, larger
        let full = err * 6.0;
        // a long thin piece counts by its area: a needle vanishes across long before it does along
        let size = |p: &Piece| (2.0 * p.r).min(2.0 * p.area.sqrt());
        let part = |p: &Piece| (size(p) / full).powi(2).max(1.0 / 256.0);
        let small = |p: &Piece| size(p) < full;
        let crowd = self.pieces.iter().filter(|p| small(p)).count() >= 64;
        // what stays covers what was there, size class by size class
        let mut now = vec![0.0f32; self.pieces.len()];
        for t in (0..self.tris.len()).filter(|t| self.alive[*t]) {
            let p = self.at[self.tris[t][0] as usize] as usize;
            now[self.piece[p] as usize] += len(self.face(t as u32)) * 0.5;
        }
        let mut sums: HashMap<i32, [f32; 2]> = HashMap::new();
        let class = |p: &Piece| (p.r.max(1e-9).log2() * 2.0).round() as i32;
        if crowd {
            for (p, now) in self.pieces.iter().zip(&now).filter(|p| small(p.0)) {
                let s = sums.entry(class(p)).or_default();
                s[0] += p.area;
                if p.luck < part(p) {
                    s[1] += now;
                }
            }
        }
        let grow: Vec<f32> = self
            .pieces
            .iter()
            .map(|p| {
                if !crowd || !small(p) {
                    return 1.0;
                }
                let s = sums[&class(p)];
                if p.luck >= part(p) || s[1] <= 0.0 {
                    return 0.0;
                }
                (s[0] / s[1]).sqrt()
            })
            .collect();
        let mut per: Vec<Vec<[u32; 3]>> = vec![vec![]; self.src.prims.len()];
        for (t, on) in self.tris.iter().zip(&self.alive) {
            let piece = self.piece[self.at[t[0] as usize] as usize];
            if *on && grow[piece as usize] > 0.0 {
                per[self.prim_of[t[0] as usize] as usize].push(*t);
            }
        }
        let prims = self.src.prims.iter().zip(per).zip(&self.base);
        let prims = prims.map(|((p, tris), base)| {
            let mut new: HashMap<u32, u32> = HashMap::with_capacity(tris.len());
            let mut keep: Vec<u32> = vec![];
            let mut indices = Vec::with_capacity(tris.len() * 3);
            for v in tris.iter().flatten() {
                indices.push(*new.entry(*v).or_insert_with(|| {
                    keep.push(*v);
                    keep.len() as u32 - 1
                }));
            }
            fn pick<T: Copy>(keep: &[u32], base: u32, v: &[T]) -> Vec<T> {
                if v.is_empty() {
                    return vec![];
                }
                keep.iter().map(|k| v[(k - base) as usize]).collect()
            }
            let positions = keep.iter().map(|k| {
                let i = self.piece[self.at[*k as usize] as usize] as usize;
                let (m, p) = (self.pieces[i].mid, self.pos[*k as usize]);
                if grow[i] == 1.0 {
                    p
                } else {
                    add(m, mul(sub(p, m), grow[i]))
                }
            });
            PrimData {
                positions: positions.collect(),
                normals: pick(&keep, *base, &p.normals),
                tangents: pick(&keep, *base, &p.tangents),
                uv0: pick(&keep, *base, &p.uv0),
                uv1: pick(&keep, *base, &p.uv1),
                uv_extra: p.uv_extra.iter().map(|u| pick(&keep, *base, u)).collect(),
                colors: pick(&keep, *base, &p.colors),
                pivot: pick(&keep, *base, &p.pivot),
                sway: pick(&keep, *base, &p.sway),
                indices,
                ..Default::default()
            }
        });
        MeshData {
            prims: prims.collect(),
        }
    }
}

/// Metres at a box's nearest point that make `px` pixels, from the nearest camera place.
pub fn allowed(eyes: &[Eye], lo: V3, hi: V3, px: f32) -> f32 {
    let one = |e: &Eye| {
        if e.px < 0.0 {
            return px / -e.px;
        }
        let d = [0, 1, 2].map(|k| (lo[k] - e.pos[k]).max(e.pos[k] - hi[k]).max(0.0));
        px * len(d) / e.px.max(1e-6)
    };
    eyes.iter().map(one).fold(f32::MAX, f32::min)
}

/// What [`scene`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Report {
    /// Triangles to draw before and after, every copy counted.
    pub before: usize,
    pub after: usize,
    /// Meshes made.
    pub made: usize,
    pub ms: f64,
}

/// Give each object of `s` (already lowered and baked) the level of its mesh that errs at most `px`
/// pixels in the shot, if it draws `from` triangles or more. `None`: nothing to gain, `s` is untouched.
pub fn scene(s: &mut Scene, load: &mut dyn crate::Source, px: f32, from: usize) -> Option<Report> {
    let t0 = std::time::Instant::now();
    let shown = |o: &kiln_ir::Object| match &o.kind {
        // strands root in the triangles: with a lighter mesh the coat would be another one
        ObjKind::Mesh(m) if m.skin.is_none() && m.morph.is_empty() && o.strands.is_empty() => Some(m.mesh),
        _ => None,
    };
    let mut users: HashMap<Id, usize> = HashMap::new();
    for m in s.objects.iter().filter(|o| o.visible).filter_map(shown) {
        *users.entry(m).or_default() += 1;
    }
    struct Src {
        data: MeshData,
        hash: u64,
        tris: usize,
        lo: V3,
        hi: V3,
        mats: Vec<Id>,
        name: String,
    }
    let mut src: HashMap<Id, Src> = HashMap::new();
    let mut r = Report::default();
    for m in s.meshes.iter().filter(|m| m.targets.is_empty()) {
        let Some(n) = users.get(&m.id) else {
            continue;
        };
        let Some(data) = load.mesh(m) else {
            continue;
        };
        let tris = count(&data);
        r.before += tris * n;
        if tris < 200 || !fits(&data) {
            continue;
        }
        let mut b = NOTHING;
        for p in data.prims.iter().flat_map(|p| &p.positions) {
            reach(&mut b, *p);
        }
        src.insert(
            m.id,
            Src {
                data,
                hash: 0,
                tris,
                lo: b[0],
                hi: b[1],
                mats: m.mats.clone(),
                name: m.name.clone(),
            },
        );
    }
    if r.before < from || src.is_empty() {
        return None;
    }
    let moves = load.moves(s);
    let up: HashMap<Id, Option<Id>> = s.objects.iter().map(|o| (o.id, o.parent)).collect();
    let mut eyes: HashMap<Option<Id>, Vec<Eye>> = HashMap::new();
    let world = crate::lower::worlds(s);
    // the level each object asks for: a power of two of metres in its own space
    let mut want: HashMap<(Id, i32), Vec<usize>> = HashMap::new();
    for (i, o) in s.objects.iter().enumerate().filter(|x| x.1.visible) {
        let Some((id, m)) = shown(o).and_then(|m| Some((m, src.get(&m)?))) else {
            continue;
        };
        let mut a = Some(o.id);
        while let Some(x) = a.filter(|x| !moves.contains(x)) {
            a = up.get(&x).copied().flatten();
        }
        let eyes = eyes
            .entry(a)
            .or_insert_with(|| load.eyes(s, a.unwrap_or(o.id)));
        let Some(w) = world.get(&o.id).filter(|_| !eyes.is_empty()) else {
            continue;
        };
        let mut b = NOTHING;
        for c in 0..8 {
            let p = [0, 1, 2].map(|k| if c >> k & 1 == 0 { m.lo[k] } else { m.hi[k] });
            reach(&mut b, crate::geom::xform(w, p));
        }
        let scale = (0..3)
            .map(|k| len([w[k][0], w[k][1], w[k][2]]))
            .fold(1e-9, f32::max);
        let err = allowed(eyes, b[0], b[1], px) / scale;
        // already sparse on screen: more than about 12 pixels per triangle
        let wide = len(sub(m.hi, m.lo)) / err.max(1e-12) * px;
        if err > 0.0 && wide * wide * 0.4 < 12.0 * m.tris as f32 {
            want.entry((id, err.log2().floor() as i32))
                .or_default()
                .push(i);
        }
    }
    let mut by: HashMap<Id, Vec<i32>> = HashMap::new();
    for (m, k) in want.keys() {
        by.entry(*m).or_default().push(*k);
    }
    let mut jobs: Vec<(Id, Vec<i32>)> = by.into_iter().collect();
    jobs.sort_unstable();
    for (id, k) in &mut jobs {
        k.sort_unstable();
        if let Some(m) = src.get_mut(id) {
            m.hash = crate::subsurf::hash(&m.data, 0x10d);
        }
    }
    type Level = (Id, i32, std::sync::Arc<MeshData>);
    let made: Vec<Level> = jobs
        .par_iter()
        .flat_map_iter(|(id, ks)| {
            let m = &src[id];
            let mut work: Option<Work> = None;
            let v: Vec<Level> = ks
                .iter()
                .map(|k| {
                    let mut key = m.hash;
                    crate::subsurf::bits(&mut key, *k as u64);
                    let make = || {
                        let e = (*k as f32).exp2();
                        let w = work.get_or_insert_with(|| Work::new(&m.data));
                        w.to(e);
                        (w.mesh(e), 0)
                    };
                    (*id, *k, crate::subsurf::kept(key, make).0)
                })
                .collect();
            v
        })
        .collect();
    let mut last: HashMap<Id, (Id, usize)> = HashMap::new();
    r.after = r.before;
    for (id, k, d) in made {
        let m = &src[&id];
        // finest first: a level that saves little uses the one before
        let (mut mesh, mut tris) = last.get(&id).copied().unwrap_or((id, m.tris));
        let n = count(&d);
        if n * 4 < tris * 3 {
            (mesh, tris) = (Id(s.next_id), n);
            s.next_id += 1;
            s.meshes.push(kiln_ir::Mesh {
                id: mesh,
                name: format!("{}.lod{k}", m.name),
                src: MeshSrc::Inline(Box::new(d.as_ref().clone())),
                mats: m.mats.clone(),
                targets: vec![],
                extras: Default::default(),
            });
            last.insert(id, (mesh, tris));
            r.made += 1;
        }
        for i in &want[&(id, k)] {
            r.after -= m.tris - tris;
            if let ObjKind::Mesh(mi) = &mut s.objects[*i].kind {
                mi.mesh = mesh;
            }
        }
    }
    r.ms = t0.elapsed().as_secs_f64() * 1000.0;
    (r.made > 0).then_some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wavy sheet of n by n quads, 1 m wide, with UVs and smooth normals.
    fn sheet(n: usize, high: f32) -> MeshData {
        let mut p = PrimData::default();
        for j in 0..=n {
            for i in 0..=n {
                let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
                let z = high * (u * 6.0).sin() * (v * 5.0).cos();
                p.positions.push([u, v, z]);
                let dx = high * 6.0 * (u * 6.0).cos() * (v * 5.0).cos();
                let dy = -high * 5.0 * (u * 6.0).sin() * (v * 5.0).sin();
                p.normals.push(norm([-dx, -dy, 1.0]));
                p.uv0.push([u, v]);
            }
        }
        let w = n as u32 + 1;
        for j in 0..n as u32 {
            for i in 0..n as u32 {
                let a = j * w + i;
                p.indices.extend([a, a + 1, a + w + 1, a, a + w + 1, a + w]);
            }
        }
        MeshData { prims: vec![p] }
    }
    fn at(d: &MeshData, err: f32) -> MeshData {
        let mut w = Work::new(d);
        w.to(err);
        w.mesh(err)
    }
    fn area(d: &MeshData) -> f32 {
        let one = |p: &PrimData| -> f32 {
            let t = p.indices.as_chunks::<3>().0.iter();
            t.map(|t| {
                let [a, b, c] = t.map(|i| p.positions[i as usize]);
                len(cross(sub(b, a), sub(c, a))) * 0.5
            })
            .sum()
        };
        d.prims.iter().map(one).sum()
    }

    #[test]
    fn a_flat_sheet_needs_two_triangles() {
        let d = at(&sheet(40, 0.0), 1e-4);
        assert_eq!(count(&d), 2);
        assert!((area(&d) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn stays_within_the_error() {
        let d = sheet(120, 0.05);
        let mut n = count(&d);
        for e in [0.0002, 0.001, 0.004] {
            let s = at(&d, e);
            assert!(count(&s) * 2 < n, "{e}: {} of {n}", count(&s));
            n = count(&s);
            // sample the result: height, and UVs that slide less than the error allows
            let p = &s.prims[0];
            let (mut worst, mut slid) = (0.0f32, 0.0f32);
            for t in p.indices.as_chunks::<3>().0 {
                for f in [[0.33, 0.33, 0.34], [0.5, 0.5, 0.0], [0.6, 0.2, 0.2]] {
                    let g = |k: &dyn Fn(usize) -> f32| -> f32 {
                        t.iter()
                            .zip(f)
                            .map(|(i, w): (_, f32)| k(*i as usize) * w)
                            .sum()
                    };
                    let q = [0, 1, 2].map(|k| g(&|i| p.positions[i][k]));
                    let z = 0.05 * (q[0] * 6.0).sin() * (q[1] * 5.0).cos();
                    worst = worst.max((q[2] - z).abs());
                    let u = [0, 1].map(|k| g(&|i| p.uv0[i][k]) - q[k]);
                    slid = slid.max(u[0].hypot(u[1]));
                }
            }
            assert!(worst < e * 3.0, "{e}: {worst} off with {n} triangles");
            assert!(slid < 1e-4, "{e}: uv {slid}");
            assert!((area(&s) / area(&d) - 1.0).abs() < 0.02);
        }
    }

    #[test]
    fn outlines_seams_and_materials_hold() {
        // two materials side by side on one sheet, the right one with UVs of its own
        let mut d = sheet(32, 0.02);
        let p = d.prims[0].clone();
        let right = |t: &[u32; 3]| t.iter().all(|i| p.positions[*i as usize][0] >= 0.5);
        let mut two = p.clone();
        for u in &mut two.uv0 {
            *u = [u[1] * 3.0, u[0]];
        }
        let tris = p.indices.as_chunks::<3>().0;
        two.indices = tris
            .iter()
            .filter(|t| right(t))
            .flatten()
            .copied()
            .collect();
        d.prims[0].indices = tris
            .iter()
            .filter(|t| !right(t))
            .flatten()
            .copied()
            .collect();
        d.prims.push(two);
        let s = at(&d, 0.002);
        assert!(count(&s) * 8 < count(&d), "{}", count(&s));
        // no gap opens: every edge with one triangle is on the sheet's outline
        let key = |p: [f32; 3]| p.map(|x| (x * 1e5).round() as i64);
        let mut e: HashMap<_, i32> = HashMap::new();
        for p in &s.prims {
            for t in p.indices.as_chunks::<3>().0 {
                for k in 0..3 {
                    let (a, b) = (
                        key(p.positions[t[k] as usize]),
                        key(p.positions[t[(k + 1) % 3] as usize]),
                    );
                    *e.entry((a.min(b), a.max(b))).or_default() += 1;
                }
            }
        }
        let rim = |a: [i64; 3], b: [i64; 3]| {
            (0..2).any(|k| a[k] == b[k] && (a[k] == 0 || a[k] == 100_000))
        };
        for ((a, b), n) in e {
            assert!(n == 2 || (n == 1 && rim(a, b)), "{n} at {a:?} {b:?}");
        }
    }

    #[test]
    fn crowds_thin_out_and_keep_their_cover() {
        // 4000 leaves of 1 cm
        let mut p = PrimData::default();
        for i in 0..4000u32 {
            let h = |k| crate::hash::to_01(crate::hash::hash2(i, k));
            let o = [h(1), h(2), h(3)];
            let n = p.positions.len() as u32;
            for q in [[0.0, 0.0], [0.01, 0.0], [0.01, 0.005], [0.0, 0.005]] {
                p.positions.push([o[0] + q[0], o[1] + q[1], o[2]]);
                p.normals.push([0.0, 0.0, 1.0]);
            }
            p.indices.extend([n, n + 1, n + 2, n, n + 2, n + 3]);
        }
        let d = MeshData { prims: vec![p] };
        assert_eq!(
            count(&at(&d, 0.0005)),
            8000,
            "leaves over 3 pixels all stay"
        );
        let mut last = 8000;
        for e in [0.004, 0.008, 0.016] {
            let s = at(&d, e);
            assert!(count(&s) * 2 < last, "{e}: {}", count(&s));
            last = count(&s);
            assert!((area(&s) / area(&d) - 1.0).abs() < 0.03, "{e}");
        }
    }

    #[test]
    fn far_boxes_allow_more() {
        let e = [Eye {
            px: 1000.0,
            ..Default::default()
        }];
        let f = |x: f32| allowed(&e, [x, -1.0, -1.0], [x + 2.0, 1.0, 1.0], 0.5);
        assert!((f(10.0) - 0.005).abs() < 1e-6 && (f(20.0) - 0.01).abs() < 1e-6);
        assert_eq!(allowed(&e, [-1.0; 3], [1.0; 3], 0.5), 0.0);
    }

    #[test]
    #[ignore = "timing"]
    fn speed() {
        for n in [100, 316, 1000] {
            let d = sheet(n, 0.05);
            let t = std::time::Instant::now();
            let mut w = Work::new(&d);
            let a = t.elapsed().as_secs_f64();
            w.to(0.001);
            let s = w.mesh(0.001);
            let t = t.elapsed().as_secs_f64();
            println!(
                "{} -> {} in {:.0} ms ({:.0} to start)",
                count(&d),
                count(&s),
                t * 1e3,
                a * 1e3
            );
        }
    }
}

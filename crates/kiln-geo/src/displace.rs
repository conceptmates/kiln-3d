//! Displacement: the `disp=` key of an object. A height moves the surface along its smooth
//! normal; the triangles are split first, as fine as the camera needs and no finer.
//!
//! Edges are split in half while they look longer than `dice` pixels from the nearest camera
//! place of the shot, so one mesh serves the whole shot and nothing pops. The choice is made per
//! edge, so neighbours always agree and no crack opens. Vertices that share a place share their
//! height too, whatever their UVs or normals.
use crate::geom::{add, cross, dot, len, mul, norm, sub, xform, M4, V3};
use kiln_ir::{MeshData, PrimData};
use crate::quick::Map;
use rayon::prelude::*;

/// A place the camera is at during the shot.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Eye {
    pub pos: V3,
    /// Pixels per metre at one metre (an orthographic camera: negative, pixels per metre).
    pub px: f32,
    /// Where it looks, and the half angle of the cone around its picture (0: it may look anywhere).
    pub look: V3,
    pub wide: f32,
}

impl Eye {
    /// Whether some of the ball at `c` may be in the picture.
    pub fn sees(&self, c: V3, r: f32) -> bool {
        let (d, l) = (sub(c, self.pos), len(sub(c, self.pos)));
        if self.wide <= 0.0 || self.px < 0.0 || l <= r {
            return true;
        }
        (dot(d, self.look) / l).clamp(-1.0, 1.0).acos() <= self.wide + (r / l).asin()
    }
}

/// What a height function may ask about a point.
#[derive(Clone, Copy, Debug)]
pub struct Point {
    /// In the object's own space.
    pub pos: V3,
    pub normal: V3,
    /// As the mesh has them: v counts from the top (glTF).
    pub uv: [f32; 2],
    /// Which primitive of the mesh, so which material.
    pub slot: usize,
}

/// Height in metres at a point.
pub type Height = dyn Fn(&Point) -> f32 + Sync;

/// How finely to split.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dice {
    /// Longest edge in pixels.
    pub px: f32,
    /// Triangles the result may have; edges get longer until it fits.
    pub max: usize,
    /// Relief so many metres deep for a surface whose normal picture has its slopes: the normals stay as they are, and
    /// places where it is under a pixel or that no camera sees get few triangles.
    pub relief: Option<f32>,
}

const NO: u32 = u32::MAX;
/// Fewer items than this are done by one core: on a busy machine the wait for another one costs more than the work.
const FEW: usize = 8192;
/// The same for heights, which take longer.
const FEW_HEIGHTS: usize = 1024;

struct Fine {
    /// place of each vertex
    at: Vec<u32>,
    pos: Vec<V3>,
    /// normal, UV sets, colour
    rows: Vec<f32>,
    stride: usize,
    tris: Vec<[u32; 3]>,
    /// no edge of it is too long: it stays as it is
    done: Vec<bool>,
    /// first triangle of each primitive, plus the end
    prim: Vec<usize>,
}

impl Fine {
    fn new(d: &MeshData) -> Fine {
        let mut f = Fine {
            at: vec![],
            pos: vec![],
            rows: vec![],
            stride: 3 + 4 + 4,
            tris: vec![],
            done: vec![],
            prim: vec![0],
        };
        let mut all = vec![];
        for p in &d.prims {
            let b = all.len() as u32;
            if p.mode == 4 {
                all.extend_from_slice(&p.positions);
                for i in 0..p.positions.len() {
                    f.rows.extend(p.normals.get(i).copied().unwrap_or([0.0; 3]));
                    f.rows.extend(p.uv0.get(i).copied().unwrap_or_default());
                    f.rows.extend(p.uv1.get(i).copied().unwrap_or_default());
                    f.rows.extend(p.colors.get(i).copied().unwrap_or([1.0; 4]));
                }
                let n = p.positions.len() as u32;
                if p.indices.is_empty() {
                    f.tris
                        .extend((0..n / 3).map(|t| [0, 1, 2].map(|k| b + t * 3 + k)));
                } else {
                    let t = p.indices.as_chunks::<3>().0.iter();
                    f.tris.extend(
                        t.filter(|t| t.iter().all(|i| *i < n))
                            .map(|t| t.map(|i| b + i)),
                    );
                }
            }
            f.prim.push(f.tris.len());
        }
        let (id, n) = crate::subsurf::weld_places(&all);
        f.pos = vec![[0.0; 3]; n];
        for (i, v) in id.iter().enumerate() {
            f.pos[*v as usize] = all[i];
        }
        f.at = id;
        f.done = vec![false; f.tris.len()];
        f.tris
            .iter()
            .for_each(|t| debug_assert!(t.iter().all(|i| (*i as usize) < all.len())));
        f
    }

    fn row(&self, v: u32) -> &[f32] {
        &self.rows[v as usize * self.stride..][..self.stride]
    }

    /// Split every edge `long` says is too long, once. False when there was none.
    fn split(&mut self, long: &(dyn Fn(V3, V3) -> bool + Sync)) -> bool {
        // edges by place
        let key = |f: &Fine, a: u32, b: u32| {
            let (a, b) = (f.at[a as usize], f.at[b as usize]);
            u64::from(a.min(b)) << 32 | u64::from(a.max(b))
        };
        // the edges of each triangle that are too long, one bit each, and all of them in order
        let ends = |k: u64| (self.pos[(k >> 32) as usize], self.pos[k as u32 as usize]);
        let bits: Vec<u8> = (&self.tris, &self.done)
            .into_par_iter()
            .with_min_len(FEW)
            .map(|(t, done)| {
                let is = |k: usize| {
                    let e = key(self, t[k], t[(k + 1) % 3]);
                    let (a, b) = ends(e);
                    (e >> 32) != u64::from(e as u32) && long(a, b)
                };
                if *done { 0 } else { (0..3).fold(0, |o, k| o | u8::from(is(k)) << k) }
            })
            .collect();
        let mut edges: Vec<u64> = (&self.tris, &bits)
            .into_par_iter()
            .with_min_len(FEW)
            .flat_map_iter(|(t, b)| (0..3).filter(move |k| b >> k & 1 != 0).map(|k| key(self, t[k], t[(k + 1) % 3])))
            .collect();
        if edges.len() < 4 * FEW {
            edges.sort_unstable();
        } else {
            edges.par_sort_unstable();
        }
        edges.dedup();
        if edges.is_empty() {
            return false;
        }
        let base = self.pos.len() as u32;
        let mid: Vec<V3> = edges
            .par_iter()
            .with_min_len(FEW)
            .map(|k| {
                mul(
                    add(self.pos[(k >> 32) as usize], self.pos[*k as u32 as usize]),
                    0.5,
                )
            })
            .collect();
        self.pos.extend(mid);
        // the split edges of each triangle
        let cut: Vec<[u32; 3]> = (&self.tris, &bits)
            .into_par_iter()
            .with_min_len(FEW)
            .map(|(t, b)| {
                [0, 1, 2].map(|k| match b >> k & 1 {
                    0 => NO,
                    _ => edges.binary_search(&key(self, t[k], t[(k + 1) % 3])).map_or(NO, |e| e as u32),
                })
            })
            .collect();
        // the vertices in the middle, one per pair of vertices, numbered in the order of the triangles. Nearly every edge
        // has one pair; those at a seam have more
        let old = self.at.len();
        let mut first = vec![(NO, NO, NO); edges.len()];
        let mut more: Map<(u32, u32), u32> = Map::default();
        let mut pairs: Vec<(u32, u32)> = Vec::with_capacity(edges.len());
        let mut cut = cut;
        for (t, m) in self.tris.iter().zip(&mut cut) {
            for k in 0..3 {
                let e = m[k];
                if e == NO {
                    continue;
                }
                let (a, b) = (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]));
                let mut new = || {
                    pairs.push((a, b));
                    self.at.push(base + e);
                    self.at.len() as u32 - 1
                };
                let f = &mut first[e as usize];
                m[k] = if f.2 == NO {
                    *f = (a, b, new());
                    f.2
                } else if (f.0, f.1) == (a, b) {
                    f.2
                } else {
                    *more.entry((a, b)).or_insert_with(new)
                };
            }
        }
        let stride = self.stride;
        self.rows.resize((old + pairs.len()) * stride, 0.0);
        let (from, to) = self.rows.split_at_mut(old * stride);
        to.par_chunks_mut(stride).zip(&pairs).with_min_len(FEW).for_each(|(r, (a, b))| {
            let (a, b) = (&from[*a as usize * stride..][..stride], &from[*b as usize * stride..][..stride]);
            r.iter_mut().zip(a.iter().zip(b)).for_each(|(r, (a, b))| *r = (a + b) * 0.5);
        });
        let part = |tris: &[[u32; 3]], cut: &[[u32; 3]]| {
            let (mut o, mut done) = (Vec::with_capacity(tris.len() * 2), Vec::with_capacity(tris.len() * 2));
            for (t, m) in tris.iter().zip(cut) {
                self.pieces(*t, *m, &mut o);
                done.resize(o.len(), *m == [NO; 3]);
            }
            (o, done)
        };
        const PART: usize = 1 << 14;
        let (mut o, mut done, mut prim) = (Vec::with_capacity(self.tris.len() * 2), vec![], vec![0]);
        for w in self.prim.windows(2) {
            let (t, m) = (&self.tris[w[0]..w[1]], &cut[w[0]..w[1]]);
            let all: Vec<_> = t.par_chunks(PART).zip(m.par_chunks(PART)).map(|(t, m)| part(t, m)).collect();
            for (a, b) in all {
                o.extend(a);
                done.extend(b);
            }
            prim.push(o.len());
        }
        self.done = done;
        (self.tris, self.prim) = (o, prim);
        true
    }

    /// Triangle `t` cut at the vertices `m` in the middle of its edges ([`NO`]: not there).
    fn pieces(&self, t: [u32; 3], m: [u32; 3], o: &mut Vec<[u32; 3]>) {
        let [a, b, c] = t;
        match m.map(|x| x != NO) {
            [false, false, false] => o.push(t),
            [true, true, true] => o.extend([
                [a, m[0], m[2]],
                [m[0], b, m[1]],
                [m[2], m[1], c],
                [m[0], m[1], m[2]],
            ]),
            _ => {
                // turn the triangle until its first edge is split and the last is not
                let mut r = 0;
                while m[r] == NO || m[(r + 2) % 3] != NO {
                    r += 1;
                }
                let v = [t[r], t[(r + 1) % 3], t[(r + 2) % 3]];
                let (x, y) = (m[r], m[(r + 1) % 3]);
                if y == NO {
                    o.extend([[v[0], x, v[2]], [x, v[1], v[2]]]);
                    return;
                }
                // the shorter diagonal of the part that is left
                let p = |i: u32| self.pos[self.at[i as usize] as usize];
                let d = |a, b| {
                    let e = sub(p(a), p(b));
                    dot(e, e)
                };
                o.push([x, v[1], y]);
                if d(v[0], y) < d(x, v[2]) {
                    o.extend([[v[0], x, y], [v[0], y, v[2]]]);
                } else {
                    o.extend([[v[0], x, v[2]], [x, y, v[2]]]);
                }
            }
        }
    }
}

/// Split and displace mesh data. `world` places the object (its size counts for the camera, and
/// heights are metres in the world). Skins and morph targets do not survive.
pub fn mesh(
    d: &MeshData,
    world: &M4,
    eyes: &[Eye],
    dice: Dice,
    height: &(dyn Fn(&Point) -> f32 + Sync),
) -> MeshData {
    // as one of the workers, not as somebody who waits for them at every step
    rayon::scope(|_| diced(d, world, eyes, dice, height))
}

fn diced(d: &MeshData, world: &M4, eyes: &[Eye], dice: Dice, height: &(dyn Fn(&Point) -> f32 + Sync)) -> MeshData {
    let mut px = dice.px.max(0.25);
    let start = Fine::new(d);
    if start.tris.is_empty() {
        return d.clone();
    }
    let size = {
        let (lo, hi) = start
            .pos
            .iter()
            .fold(([f32::MAX; 3], [f32::MIN; 3]), |(l, h), p| {
                let q = xform(world, *p);
                (
                    [0, 1, 2].map(|k| l[k].min(q[k])),
                    [0, 1, 2].map(|k| h[k].max(q[k])),
                )
            });
        len(sub(hi, lo))
    };
    let mut f = start;
    // about 400 edges across when no camera looks
    let far = [Eye {
        px: -400.0 / size.max(1e-9),
        ..Default::default()
    }];
    let eyes = if eyes.is_empty() { &far[..] } else { eyes };
    for _ in 0..12 {
        let long = |a: V3, b: V3| {
            let (a, b) = (xform(world, a), xform(world, b));
            let (l, e) = (len(sub(b, a)), sub(b, a));
            eyes.iter().any(|y| {
                if y.px < 0.0 {
                    return l * -y.px > px;
                }
                // nearest point of the edge
                let t = (dot(sub(y.pos, a), e) / (l * l).max(1e-20)).clamp(0.0, 1.0);
                let near = len(sub(y.pos, add(a, mul(e, t))));
                let l = l * y.px / near.max(l * 0.02).max(0.02);
                match dice.relief {
                    Some(h) if h * y.px < near => false,
                    Some(_) if l <= px * 4.0 => l > px && y.sees(mul(add(a, b), 0.5), len(e) * 0.5),
                    _ => l > px,
                }
            })
        };
        let mut passes = 0;
        while f.tris.len() <= dice.max && passes < 24 && f.split(&long) {
            passes += 1;
        }
        if f.tris.len() <= dice.max {
            break;
        }
        // too many: longer edges, from the start
        px *= (f.tris.len() as f32 / dice.max as f32).sqrt().max(1.3);
        f = Fine::new(d);
    }
    move_out(&f, d, world, height, dice.relief.is_some())
}

fn move_out(
    f: &Fine,
    d: &MeshData,
    world: &M4,
    height: &(dyn Fn(&Point) -> f32 + Sync),
    keep: bool,
) -> MeshData {
    // the way each place moves: the mean of the smooth normals that meet there
    let mut dir = vec![[0f32; 3]; f.pos.len()];
    let mut n = vec![0u32; f.pos.len()];
    for (v, p) in f.at.iter().enumerate() {
        let r = f.row(v as u32);
        dir[*p as usize] = add(dir[*p as usize], [r[0], r[1], r[2]]);
        n[*p as usize] += 1;
    }
    let dir: Vec<V3> = dir.into_par_iter().with_min_len(FEW).map(norm).collect();
    // metres of height in the object's own space, along each direction
    let own = |n: V3| {
        let w = crate::geom::xdir(world, n);
        1.0 / len(w).max(1e-12)
    };
    let mut slot = vec![0u32; f.at.len()];
    for (k, w) in f.prim.windows(2).enumerate() {
        for i in f.tris[w[0]..w[1]].iter().flatten() {
            slot[*i as usize] = k as u32;
        }
    }
    let hs: Vec<f32> = (0..f.at.len())
        .into_par_iter()
        .with_min_len(FEW_HEIGHTS)
        .map(|v| {
            let p = f.at[v] as usize;
            let r = f.row(v as u32);
            height(&Point {
                pos: f.pos[p],
                normal: dir[p],
                uv: [r[3], r[4]],
                slot: slot[v] as usize,
            })
        })
        .collect();
    let mut h = vec![0f32; f.pos.len()];
    for (v, p) in f.at.iter().enumerate() {
        h[*p as usize] += hs[v] / n[*p as usize] as f32;
    }
    let pos: Vec<V3> = (0..f.pos.len())
        .into_par_iter()
        .with_min_len(FEW)
        .map(|i| add(f.pos[i], mul(dir[i], h[i] * own(dir[i]))))
        .collect();
    // normals of the moved triangles, kept apart where the old normals were (hard edges)
    let (mut of, mut sum) = (vec![], vec![]);
    if !keep {
        let mut group: Map<(u32, [i32; 3]), u32> = Map::default();
        of = (0..f.at.len())
            .map(|v| {
                let r = f.row(v as u32);
                let q = norm([r[0], r[1], r[2]]).map(|x| (x * 200.0).round() as i32);
                let n = group.len() as u32;
                *group.entry((f.at[v], q)).or_insert(n)
            })
            .collect::<Vec<u32>>();
        sum = vec![[0f32; 3]; group.len()];
        for t in &f.tris {
            let [a, b, c] = t.map(|i| pos[f.at[i as usize] as usize]);
            let n = cross(sub(b, a), sub(c, a));
            for i in t {
                let s = &mut sum[of[*i as usize] as usize];
                *s = add(*s, n);
            }
        }
    }
    let prims = d.prims.par_iter().enumerate().map(|(k, src)| {
        if src.mode != 4 {
            return src.clone();
        }
        // the vertices in the order the triangles use them
        let (mut id, mut order, mut indices) = (vec![NO; f.at.len()], vec![], vec![]);
        for i in f.tris[f.prim[k]..f.prim[k + 1]].iter().flatten() {
            let j = &mut id[*i as usize];
            if *j == NO {
                *j = order.len() as u32;
                order.push(*i);
            }
            indices.push(*j);
        }
        let normal = |i: &u32| {
            let n = if keep { [0.0; 3] } else { sum[of[*i as usize] as usize] };
            let r = f.row(*i);
            if dot(n, n) > 0.0 { norm(n) } else { [r[0], r[1], r[2]] }
        };
        let all = order.par_iter().with_min_len(FEW);
        PrimData {
            positions: all.clone().map(|i| pos[f.at[*i as usize] as usize]).collect(),
            normals: all.clone().map(normal).collect(),
            uv0: if src.uv0.is_empty() { vec![] } else { all.clone().map(|i| [f.row(*i)[3], f.row(*i)[4]]).collect() },
            uv1: if src.uv1.is_empty() { vec![] } else { all.clone().map(|i| [f.row(*i)[5], f.row(*i)[6]]).collect() },
            colors: if src.colors.is_empty() { vec![] } else { all.map(|i| [0, 1, 2, 3].map(|k| f.row(*i)[7 + k])).collect() },
            indices,
            ..Default::default()
        }
    });
    MeshData {
        prims: prims.collect(),
    }
}

/// A grey picture as a height: bilinear, repeating, V up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Grey {
    pub w: usize,
    pub h: usize,
    /// 0 to 1, top row first.
    pub px: Vec<f32>,
}

impl Grey {
    /// ```
    /// let g = kiln_geo::displace::Grey { w: 2, h: 1, px: vec![0.0, 1.0] };
    /// assert_eq!((g.at([0.25, 0.5]), g.at([0.5, 0.5]), g.at([0.75, 0.5])), (0.0, 0.5, 1.0));
    /// ```
    pub fn at(&self, uv: [f32; 2]) -> f32 {
        if self.px.is_empty() {
            return 0.0;
        }
        let (w, h) = (self.w as i64, self.h as i64);
        let x = f64::from(uv[0]) * w as f64 - 0.5;
        let y = (1.0 - f64::from(uv[1])) * h as f64 - 0.5;
        let (i, j) = (x.floor() as i64, y.floor() as i64);
        let (u, v) = ((x - x.floor()) as f32, (y - y.floor()) as f32);
        let p = |i: i64, j: i64| self.px[(j.rem_euclid(h) * w + i.rem_euclid(w)) as usize];
        let a = p(i, j) + (p(i + 1, j) - p(i, j)) * u;
        let b = p(i, j + 1) + (p(i + 1, j + 1) - p(i, j + 1)) * u;
        a + (b - a) * v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    impl Fine {
        /// [`Fine::split`] as it was first written: every edge of every triangle each time, one after the other.
        fn split_plain(&mut self, long: &(dyn Fn(V3, V3) -> bool + Sync)) -> bool {
            // edges by place
            let key = |f: &Fine, a: u32, b: u32| {
                let (a, b) = (f.at[a as usize], f.at[b as usize]);
                u64::from(a.min(b)) << 32 | u64::from(a.max(b))
            };
            let mut edges: Vec<u64> = self
                .tris
                .par_iter()
                .flat_map_iter(|t| [0, 1, 2].map(|k| key(self, t[k], t[(k + 1) % 3])))
                .filter(|k| {
                    let (a, b) = ((k >> 32) as usize, *k as u32 as usize);
                    a != b && long(self.pos[a], self.pos[b])
                })
                .collect();
            edges.par_sort_unstable();
            edges.dedup();
            if edges.is_empty() {
                return false;
            }
            let base = self.pos.len() as u32;
            let mid: Vec<V3> = edges
                .par_iter()
                .map(|k| {
                    mul(
                        add(self.pos[(k >> 32) as usize], self.pos[*k as u32 as usize]),
                        0.5,
                    )
                })
                .collect();
            self.pos.extend(mid);
            // the vertices in the middle, one per pair of vertices
            let mut made: HashMap<(u32, u32), u32> = HashMap::with_capacity(edges.len() * 2);
            let mut o = Vec::with_capacity(self.tris.len() * 2);
            let mut prim = vec![0];
            for w in 0..self.prim.len() - 1 {
                for i in self.prim[w]..self.prim[w + 1] {
                    let t = self.tris[i];
                    let m = [0, 1, 2].map(|k| {
                        let (a, b) = (t[k], t[(k + 1) % 3]);
                        let Ok(e) = edges.binary_search(&key(self, a, b)) else {
                            return NO;
                        };
                        *made.entry((a.min(b), a.max(b))).or_insert_with(|| {
                            let (a, b) = (a as usize * self.stride, b as usize * self.stride);
                            for k in 0..self.stride {
                                self.rows.push((self.rows[a + k] + self.rows[b + k]) * 0.5);
                            }
                            self.at.push(base + e as u32);
                            self.at.len() as u32 - 1
                        })
                    });
                    let [a, b, c] = t;
                    match m.map(|x| x != NO) {
                        [false, false, false] => o.push(t),
                        [true, true, true] => o.extend([
                            [a, m[0], m[2]],
                            [m[0], b, m[1]],
                            [m[2], m[1], c],
                            [m[0], m[1], m[2]],
                        ]),
                        _ => {
                            // turn the triangle until its first edge is split and the last is not
                            let mut r = 0;
                            while m[r] == NO || m[(r + 2) % 3] != NO {
                                r += 1;
                            }
                            let v = [t[r], t[(r + 1) % 3], t[(r + 2) % 3]];
                            let (x, y) = (m[r], m[(r + 1) % 3]);
                            if y == NO {
                                o.extend([[v[0], x, v[2]], [x, v[1], v[2]]]);
                            } else {
                                // the shorter diagonal of the part that is left
                                let p = |i: u32| self.pos[self.at[i as usize] as usize];
                                let d = |a, b| {
                                    let e = sub(p(a), p(b));
                                    dot(e, e)
                                };
                                o.push([x, v[1], y]);
                                if d(v[0], y) < d(x, v[2]) {
                                    o.extend([[v[0], x, y], [v[0], y, v[2]]]);
                                } else {
                                    o.extend([[v[0], x, v[2]], [x, y, v[2]]]);
                                }
                            }
                        }
                    }
                }
                prim.push(o.len());
            }
            (self.tris, self.prim) = (o, prim);
            true
        }
    }

    /// Two walls of a box and a plane under them, cut into tiles that share places but not all vertices.
    fn walls() -> MeshData {
        let quad = |o: V3, u: V3, v: V3, n: usize, own: bool| {
            let mut p = PrimData::default();
            let way = norm(cross(u, v));
            for t in 0..n {
                let (a, b) = (t as f32 / n as f32, (t + 1) as f32 / n as f32);
                let base = p.positions.len() as u32;
                for (x, y) in [(a, 0.0), (b, 0.0), (b, 1.0), (a, 1.0)] {
                    p.positions.push(add(o, add(mul(u, x), mul(v, y))));
                    p.normals.push(way);
                    p.uv0.push(if own { [x - a, y] } else { [x, y] });
                    p.colors.push([x, y, 0.3, 1.0]);
                }
                p.indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
            }
            p
        };
        MeshData {
            prims: vec![
                quad([0.0; 3], [3.0, 0.0, 0.0], [0.0, 0.0, 1.7], 5, true),
                quad([0.0; 3], [0.0, 2.0, 0.0], [0.0, 0.0, 1.7], 3, false),
                PrimData { mode: 1, positions: vec![[0.0; 3]; 2], ..Default::default() },
                quad([-1.0, -1.0, 0.0], [5.0, 0.3, 0.0], [0.0, 4.0, 0.0], 1, false),
            ],
        }
    }

    #[test]
    fn the_quick_split_is_the_plain_one_to_the_last_bit() {
        let d = walls();
        for eye in [[0.4, -0.3, 0.8], [6.0, 5.0, 2.0]] {
            let long = |a: V3, b: V3| {
                let l = len(sub(a, b));
                l > 0.03 * len(sub(mul(add(a, b), 0.5), eye)).max(0.3)
            };
            let (mut a, mut b) = (Fine::new(&d), Fine::new(&d));
            let mut passes = 0;
            loop {
                let more = a.split(&long);
                assert_eq!(more, b.split_plain(&long));
                assert!(a.at == b.at && a.tris == b.tris && a.prim == b.prim, "pass {passes}");
                let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
                assert!(bits(&a.rows) == bits(&b.rows) && bits(a.pos.as_flattened()) == bits(b.pos.as_flattened()));
                if !more {
                    break;
                }
                passes += 1;
            }
            assert!(passes > 6 && a.tris.len() > 5000, "{passes} passes, {} triangles", a.tris.len());
        }
    }
}

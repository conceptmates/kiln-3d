//! One smooth closed skin around drops, with the volume the drops stand for. Every point asks where the drops around it
//! are on average and how far that is (Zhu and Bridson 2005), so a flat surface of drops is flat, a single drop is a ball
//! and a sheet one drop thick stays. Next to a wall the skin lies on it.

use crate::liquid::Cells;
use crate::wall::{add, apply, cross, dot, inverse, len, scale, sub, unit, Pose, Wall, V3};
use std::collections::HashMap;

/// A closed surface of quads, seen from outside against the clock.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skin {
    pub pos: Vec<V3>,
    pub normal: Vec<V3>,
    /// How each point moves, m/s ([`speeds`]); empty when nobody asked.
    pub vel: Vec<V3>,
    pub quads: Vec<[u32; 4]>,
}

/// Size of a cell, in gaps of the drops.
const CELL: f32 = 0.6;
/// Reach of a drop, in gaps.
const REACH: f32 = 2.0;
/// Nodes along a block, and blocks far from every drop are not kept.
const B: i32 = 8;
/// How far the skin sinks into a wall, m: without air between water and glass there is no silver film.
pub(crate) const INTO: f32 = 0.0001;

impl Skin {
    /// Put another surface beside this one.
    ///
    /// ```
    /// use kiln_fluid::surface::skin;
    /// let mut a = skin(&[[0.0; 3]], 0.01, &[], &[]);
    /// let one = a.volume();
    /// a.join(skin(&[[1.0, 0.0, 0.0]], 0.01, &[], &[]));
    /// assert!((a.volume() / one - 2.0).abs() < 0.01);
    /// ```
    pub fn join(&mut self, b: Skin) {
        let n = self.pos.len() as u32;
        self.pos.extend(b.pos);
        self.normal.extend(b.normal);
        self.vel.extend(b.vel);
        self.quads.extend(b.quads.iter().map(|q| q.map(|i| i + n)));
    }

    /// What it holds, m³.
    pub fn volume(&self) -> f32 {
        let o = self.pos.first().copied().unwrap_or_default();
        let p = |i: u32| sub(self.pos[i as usize], o);
        let six = |a: V3, b: V3, c: V3| dot(a, cross(b, c)) as f64;
        (self.quads.iter().map(|q| six(p(q[0]), p(q[1]), p(q[2])) + six(p(q[0]), p(q[2]), p(q[3]))).sum::<f64>() / 6.0) as f32
    }
}

/// Weight and weighted sum of the drops at every node, in blocks.
struct Field {
    lo: V3,
    cell: f32,
    of: HashMap<[i32; 3], u32>,
    at: Vec<[i32; 3]>,
    sum: Vec<[[f32; 4]; (B * B * B) as usize]>,
}

fn place(i: [i32; 3]) -> ([i32; 3], usize) {
    (i.map(|v| v.div_euclid(B)), ((i[2].rem_euclid(B) * B + i[1].rem_euclid(B)) * B + i[0].rem_euclid(B)) as usize)
}

impl Field {
    fn new(drops: &[V3], gap: f32) -> Field {
        let (cell, h) = (CELL * gap, REACH * gap);
        let lo = drops.iter().fold([f32::MAX; 3], |l, p| std::array::from_fn(|a| l[a].min(p[a])));
        let mut f = Field { lo, cell, of: HashMap::new(), at: vec![], sum: vec![] };
        for p in drops {
            // relative to the drop, so that small numbers keep their digits
            let q: V3 = std::array::from_fn(|a| (p[a] - lo[a]) / cell);
            let (a, b) = (q.map(|v| (v - h / cell).ceil() as i32), q.map(|v| (v + h / cell).floor() as i32));
            for z in a[2]..=b[2] {
                for y in a[1]..=b[1] {
                    for x in a[0]..=b[0] {
                        let e = [x as f32 - q[0], y as f32 - q[1], z as f32 - q[2]].map(|v| v * cell);
                        let u = 1.0 - dot(e, e) / (h * h);
                        if u > 0.0 {
                            let w = u * u * u;
                            let (b, i) = place([x, y, z]);
                            let k = *f.of.entry(b).or_insert_with(|| {
                                f.at.push(b);
                                f.sum.push([[0.0; 4]; (B * B * B) as usize]);
                                f.sum.len() as u32 - 1
                            });
                            let s = &mut f.sum[k as usize][i];
                            *s = [s[0] + w * e[0], s[1] + w * e[1], s[2] + w * e[2], s[3] + w];
                        }
                    }
                }
            }
        }
        f
    }

    /// Distance to where the drops are on average; far away more than any skin.
    fn far(&self, s: &[f32; 4]) -> f32 {
        if s[3] > 1e-6 {
            (len([s[0], s[1], s[2]]) / s[3]).min(4.0 * self.cell)
        } else {
            4.0 * self.cell
        }
    }

    fn node(&self, i: [i32; 3]) -> f32 {
        let (b, i) = place(i);
        self.of.get(&b).map_or(4.0 * self.cell, |k| self.far(&self.sum[*k as usize][i]))
    }

    /// The skin at distance `r` (surface nets, Gibson 1998).
    fn skin(&self, r: f32) -> Skin {
        let mut out = Skin::default();
        let mut own: HashMap<[i32; 3], u32> = HashMap::new();
        const N: usize = B as usize + 2;
        for b in &self.at {
            // the block and one node more on every side
            let base = b.map(|v| v * B - 1);
            let mut v = [0.0f32; N * N * N];
            for (i, v) in v.iter_mut().enumerate() {
                let i = [i % N, i / N % N, i / N / N].map(|v| v as i32);
                *v = self.node(std::array::from_fn(|a| base[a] + i[a])) - r;
            }
            let step = [1, N, N * N];
            for i in 0..N * N * N {
                let c = [i % N, i / N % N, i / N / N];
                if c.iter().any(|v| *v == 0 || *v > B as usize) {
                    continue;
                }
                for a in 0..3 {
                    let (x, y) = (v[i], v[i + step[a]]);
                    if (x < 0.0) == (y < 0.0) {
                        continue;
                    }
                    // four cells share this edge
                    let (p, q) = ((a + 1) % 3, (a + 2) % 3);
                    let n: [i32; 3] = std::array::from_fn(|k| base[k] + c[k] as i32);
                    let mut quad = [(1, 1), (0, 1), (0, 0), (1, 0)].map(|(s, t)| {
                        let mut m = n;
                        m[p] -= s;
                        m[q] -= t;
                        *own.entry(m).or_insert_with(|| {
                            out.pos.push(self.corner(m, r));
                            out.pos.len() as u32 - 1
                        })
                    });
                    if x > 0.0 {
                        quad.reverse();
                    }
                    out.quads.push(quad);
                }
            }
        }
        out
    }

    /// The skin's point in a cell: the middle of where it cuts the cell's edges.
    fn corner(&self, m: [i32; 3], r: f32) -> V3 {
        let v: [f32; 8] = std::array::from_fn(|k| self.node([m[0] + (k & 1) as i32, m[1] + (k >> 1 & 1) as i32, m[2] + (k >> 2) as i32]) - r);
        let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
        for k in 0..8usize {
            for a in 0..3 {
                let j = k | 1 << a;
                if j != k && (v[k] < 0.0) != (v[j] < 0.0) {
                    let mut p = [k & 1, k >> 1 & 1, k >> 2].map(|v| v as f32);
                    p[a] = v[k] / (v[k] - v[j]);
                    sum = add(sum, p);
                    n += 1.0;
                }
            }
        }
        std::array::from_fn(|a| self.lo[a] + (m[a] as f32 + sum[a] / n.max(1.0)) * self.cell)
    }
}

/// The skin of `drops`, `gap` apart at rest, between `walls` that stand at `poses`.
///
/// ```
/// let one = kiln_fluid::surface::skin(&[[0.0; 3]], 0.01, &[], &[]);
/// assert!((one.volume() / 1e-6 - 1.0).abs() < 0.05, "a drop is as large as its cube: {}", one.volume());
/// assert!(kiln_fluid::surface::skin(&[], 0.01, &[], &[]).quads.is_empty());
/// // and round
/// let far = one.pos.iter().map(|p| p[0].hypot(p[1]).hypot(p[2]));
/// assert!(far.clone().fold(0.0, f32::max) < 1.12 * far.fold(1.0, f32::min));
/// ```
pub fn skin(drops: &[V3], gap: f32, walls: &[Wall], poses: &[Pose]) -> Skin {
    if drops.is_empty() {
        return Skin::default();
    }
    let h = REACH * gap;
    let cells = Cells::new(drops, h);
    // each drop goes most of the way to the middle of its neighbours: what is left of their disorder does not show
    let calm: Vec<V3> = drops
        .iter()
        .map(|p| {
            let (mut sum, mut all) = ([0.0; 3], 0.0);
            cells.near(*p, |j| {
                let e = sub(drops[j], *p);
                let w = (1.0 - dot(e, e) / (h * h)).max(0.0).powi(3);
                sum = add(sum, scale(e, w));
                all += w;
            });
            add(*p, scale(sum, 0.85 / all))
        })
        .collect();
    let field = Field::new(&calm, gap);
    let round = Cells::new(&calm, h);
    let back: Vec<Pose> = poses.iter().map(inverse).collect();
    let want = drops.len() as f32 * gap.powi(3);
    let make = |r: f32| {
        let mut s = field.skin(r);
        smooth(&mut s);
        for p in &mut s.pos {
            *p = exact(*p, r, &calm, &round, h);
        }
        for p in &mut s.pos {
            *p = settle(*p, drops, &cells, gap, walls, poses, &back);
        }
        let v = s.volume();
        (s, v)
    };
    // the distance that gives the right volume
    let (mut a, mut b) = (0.3 * gap, 1.4 * gap);
    let mut best: Option<(f32, Skin)> = None;
    let mut r = 0.65 * gap;
    for _ in 0..8 {
        let (s, v) = make(r);
        let off = (v / want - 1.0).abs();
        if best.as_ref().is_none_or(|x| off < x.0) {
            best = Some((off, s));
        }
        if off < 0.005 {
            break;
        }
        if v > want {
            b = r;
        } else {
            a = r;
        }
        // the next guess from how a skin of this area grows, kept inside what is known
        let area = best.as_ref().map_or(1.0, |x| x.1.quads.len() as f32 * field.cell * field.cell);
        r = (r + (want - v) / area).clamp(a + 0.1 * (b - a), b - 0.1 * (b - a));
    }
    let mut s = best.map(|x| x.1).unwrap_or_default();
    s.normal = normals(&s);
    // cut each quad along its shorter diagonal
    for q in &mut s.quads {
        let d = |a: usize, b: usize| len(sub(s.pos[q[a] as usize], s.pos[q[b] as usize]));
        if d(1, 3) < d(0, 2) {
            q.rotate_left(1);
        }
    }
    s
}

/// How the points `at` of a skin move: as the drops around them, which move with `vel`.
///
/// ```
/// use kiln_fluid::surface::speeds;
/// let v = speeds(&[[0.0; 3], [0.5, 0.0, 0.0]], &[[0.005, 0.0, 0.0], [-0.005, 0.0, 0.0]], &[[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]], 0.01);
/// assert!(v[0] == [0.5, 0.0, -0.5] && v[1] == [0.0; 3]);
/// ```
pub fn speeds(at: &[V3], drops: &[V3], vel: &[V3], gap: f32) -> Vec<V3> {
    let h = REACH * gap;
    let cells = Cells::new(drops, h);
    let one = |p: &V3| {
        let (mut sum, mut all) = ([0.0; 3], 0.0f32);
        cells.near(*p, |j| {
            let e = sub(drops[j], *p);
            let w = (1.0 - dot(e, e) / (h * h)).max(0.0).powi(3);
            sum = add(sum, scale(vel[j], w));
            all += w;
        });
        scale(sum, 1.0 / all.max(1e-6))
    };
    at.iter().map(one).collect()
}

/// Points of a skin that lie on a wall go where the wall goes, or air would come between them while a shutter is open: the walls
/// stand at `poses`, and at `from` and `to` that are `secs` apart.
///
/// ```
/// use kiln_fluid::{surface::cling, wall::{Wall, STILL}};
/// let floor = || Wall::new(vec![[[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]]], 0.02, ([-1.0; 3], [1.0; 3]));
/// let up = |z: f32| vec![[STILL[0], STILL[1], [0.0, 0.0, 1.0, z]]];
/// let mut v = vec![[0.5, 0.0, 0.0]; 2];
/// cling(&[[0.0; 3], [0.0, 0.0, 0.3]], &mut v, 0.01, &[floor()], &up(0.0), [&up(-0.1), &up(0.1)], 0.1);
/// assert!((v[0][2] - 2.0).abs() < 1e-4 && v[0][0] == 0.0 && v[1] == [0.5, 0.0, 0.0]);
/// ```
pub fn cling(at: &[V3], vel: &mut [V3], gap: f32, walls: &[Wall], poses: &[Pose], [from, to]: [&[Pose]; 2], secs: f32) {
    let back: Vec<Pose> = poses.iter().map(inverse).collect();
    for (p, v) in at.iter().zip(vel) {
        for (k, w) in walls.iter().enumerate() {
            let q = apply(&back[k], *p);
            if !w.is_near(q) {
                continue;
            }
            let Some(c) = w.closest(q, 0.8 * gap) else { continue };
            let u = ((0.8 * gap - len(sub(c, q))) / (0.5 * gap)).clamp(0.0, 1.0);
            let goes = scale(sub(apply(&to[k], q), apply(&from[k], q)), 1.0 / secs);
            *v = add(*v, scale(sub(goes, *v), u));
        }
    }
}

/// The place at distance `r` from the middle of the drops around it, on the way to `p`: cells alone make a small drop a
/// cube.
fn exact(p: V3, r: f32, drops: &[V3], cells: &Cells, h: f32) -> V3 {
    let mut p = p;
    for _ in 0..2 {
        let (mut sum, mut all) = ([0.0; 3], 0.0);
        cells.near(p, |j| {
            let e = sub(p, drops[j]);
            let u = 1.0 - dot(e, e) / (h * h);
            if u > 0.0 {
                sum = add(sum, scale(e, u * u * u));
                all += u * u * u;
            }
        });
        let e = scale(sum, 1.0 / f32::max(all, 1e-6));
        let l = len(e);
        // one or two drops: all the way; among many the smooth surface stays as it is
        let few = (2.0 * (1.6 - all)).clamp(0.0, 1.0);
        if few == 0.0 || l < 0.2 * r {
            break;
        }
        p = add(p, scale(e, (few * (r - l) / l).clamp(-0.5, 0.5)));
    }
    p
}

/// Two rounds of smoothing that do not shrink (Taubin 1995).
fn smooth(s: &mut Skin) {
    let mut count = vec![0.0f32; s.pos.len()];
    s.quads.iter().flatten().for_each(|i| count[*i as usize] += 2.0);
    for f in [0.5, -0.53, 0.5, -0.53] {
        let mut sum = vec![[0.0f32; 3]; s.pos.len()];
        for q in &s.quads {
            for k in 0..4 {
                let i = q[k] as usize;
                let (a, b) = (s.pos[q[(k + 1) % 4] as usize], s.pos[q[(k + 3) % 4] as usize]);
                sum[i] = add(sum[i], add(sub(a, s.pos[i]), sub(b, s.pos[i])));
            }
        }
        for (i, p) in s.pos.iter_mut().enumerate() {
            *p = add(*p, scale(sum[i], f / count[i].max(1.0)));
        }
    }
}

/// Which way each point of a skin faces.
///
/// ```
/// let s = kiln_fluid::surface::skin(&[[0.0; 3]], 0.01, &[], &[]);
/// let out = s.pos.iter().zip(kiln_fluid::surface::normals(&s)).all(|(p, n)| p[0] * n[0] + p[1] * n[1] + p[2] * n[2] > 0.0);
/// assert!(out, "away from the drop");
/// ```
pub fn normals(s: &Skin) -> Vec<V3> {
    let mut n = vec![[0.0f32; 3]; s.pos.len()];
    for q in &s.quads {
        let p = q.map(|i| s.pos[i as usize]);
        let f = cross(sub(p[2], p[0]), sub(p[3], p[1]));
        q.iter().for_each(|i| n[*i as usize] = add(n[*i as usize], f));
    }
    n.into_iter().map(unit).collect()
}

/// A point of the skin near a wall lies on it, on the side where its drop is.
fn settle(p: V3, drops: &[V3], cells: &Cells, gap: f32, walls: &[Wall], poses: &[Pose], back: &[Pose]) -> V3 {
    let mut p = p;
    let mut near: Option<(f32, V3)> = None;
    for (k, w) in walls.iter().enumerate() {
        let q = apply(&back[k], p);
        if !w.is_near(q) {
            continue;
        }
        let drop = near.get_or_insert_with(|| {
            let mut best = (f32::MAX, p);
            cells.near(p, |j| {
                let e = sub(drops[j], p);
                if dot(e, e) < best.0 {
                    best = (dot(e, e), drops[j]);
                }
            });
            best
        });
        p = apply(&poses[k], w.settle(q, apply(&back[k], drop.1), 0.9 * gap, INTO));
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wall::STILL;

    fn closed(s: &Skin) {
        let mut e: HashMap<(u32, u32), i32> = HashMap::new();
        for q in &s.quads {
            for k in 0..4 {
                let (a, b) = (q[k], q[(k + 1) % 4]);
                *e.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
            }
        }
        assert!(e.values().all(|v| *v == 0), "{} open edges", e.values().filter(|v| **v != 0).count());
    }

    fn shake(i: usize, s: usize) -> f32 {
        ((i * 7919 + s * 104729) % 1000) as f32 / 1000.0 - 0.5
    }

    /// A block of drops in disorder: closed, the right volume, a flat top.
    #[test]
    fn a_block_is_closed_flat_and_as_large_as_its_drops() {
        let d = 0.004;
        let drops: Vec<V3> = (0..20 * 20 * 10)
            .map(|i| {
                let c = [i % 20, i / 20 % 20, i / 400];
                std::array::from_fn(|a| (c[a] as f32 + 0.5 + 0.5 * shake(i, a)) * d)
            })
            .collect();
        let s = skin(&drops, d, &[], &[]);
        closed(&s);
        let right = 4000.0 * d * d * d;
        assert!((s.volume() / right - 1.0).abs() < 0.01, "{} for {right}", s.volume());
        let top: Vec<f32> = s.pos.iter().filter(|p| p[2] > 0.034 && (0.02..0.06).contains(&p[0]) && (0.02..0.06).contains(&p[1])).map(|p| p[2]).collect();
        let mid = top.iter().sum::<f32>() / top.len() as f32;
        let rough = (top.iter().map(|z| (z - mid) * (z - mid)).sum::<f32>() / top.len() as f32).sqrt();
        println!("{} quads, top at {mid:.4} (0.040 right), uneven by {rough:.5} m", s.quads.len());
        assert!((mid - 0.04).abs() < 0.3 * d && rough < 0.06 * d, "top at {mid}, uneven by {rough}");
    }

    /// A sheet one drop thick stays one sheet.
    #[test]
    fn a_thin_sheet_stays() {
        let d = 0.004;
        let drops: Vec<V3> = (0..400).map(|i| [(i % 20) as f32 * d, (i / 20) as f32 * d, 0.1 * d * shake(i, 1)]).collect();
        let s = skin(&drops, d, &[], &[]);
        closed(&s);
        assert!((s.volume() / (400.0 * d * d * d) - 1.0).abs() < 0.05, "{}", s.volume());
        // no hole: above every place inside there is skin
        for i in 0..324 {
            let (x, y) = (((i % 18) as f32 + 1.2) * d, ((i / 18) as f32 + 1.3) * d);
            assert!(s.pos.iter().any(|p| (p[0] - x).hypot(p[1] - y) < d && p[2] > 0.0), "a hole at {x} {y}");
        }
    }

    /// On a thin wall the skin lies on the wall, a hair behind it and never farther.
    #[test]
    fn it_lies_on_a_wall() {
        let d = 0.004;
        let wall = vec![[[0.0, -1.0, -1.0], [0.0, 1.0, -1.0], [0.0, 1.0, 1.0]], [[0.0, -1.0, -1.0], [0.0, 1.0, 1.0], [0.0, -1.0, 1.0]]];
        let w = Wall::new(wall, 2.5 * d, ([-0.2; 3], [0.2; 3]));
        let drops: Vec<V3> = (0..1000).map(|i| [((i % 10) as f32 + 0.5) * d, (i / 10 % 10) as f32 * d, (i / 100) as f32 * d]).collect();
        let s = skin(&drops, d, &[w], &[STILL]);
        closed(&s);
        let low = s.pos.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
        assert!((low + INTO).abs() < 1e-5, "{low}");
        let flat = s.pos.iter().filter(|p| p[0] < 0.0 && (0.004..0.032).contains(&p[1]) && (0.004..0.032).contains(&p[2])).count();
        assert!(flat > 100, "only {flat} points lie on it");
    }
}

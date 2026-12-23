//! Liquid as drops that keep their distance ("position based fluids", Macklin and Müller 2013, in small steps): poured,
//! it fills what stands in its way, splashes and comes to rest. Walls are triangles, thin or thick, still or moving: a
//! drop's way is checked against them in the wall's own space, so a tilting jug takes its drops along.
//!
//! On one machine the same input gives the same drops, however many threads there are.

use crate::puddle::Lying;
use crate::wall::{add, apply, dot, len, scale, sub, Pose, Touch, Wall, V3};
use rayon::prelude::*;

/// Changes when the same input gives other drops: kept simulations are then made anew.
pub const VERSION: u32 = 4;

/// What flows, and where.
#[derive(Clone, Debug, PartialEq)]
pub struct Liquid {
    /// Distance of the drops at rest, m. Each stands for a cube of that size.
    pub gap: f32,
    /// How thick it is: kinematic viscosity, m²/s. Water 1e-6, oil 8e-5, honey 3.5e-3.
    pub thick: f32,
    /// m/s².
    pub gravity: V3,
    /// The box. What leaves it is gone.
    pub lo: V3,
    pub hi: V3,
}

/// A stream out of a round opening.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tap {
    pub pos: V3,
    pub speed: V3,
    pub radius: f32,
}

/// The liquid at one time.
pub struct Pool {
    pub what: Liquid,
    pub pos: Vec<V3>,
    pub vel: Vec<V3>,
    /// Drops that left the box.
    pub lost: usize,
    /// Drops were held back in this many frames: they wanted to go too far in one step, and there are no smaller ones.
    pub slowed: usize,
    walls: Vec<Wall>,
    poses: Vec<Pose>,
    /// The opening at the end of the last frame.
    last: Option<Tap>,
    /// Metres of stream still to come out before the next layer of drops, and layers so far.
    tap: (f32, u32),
    /// Share of space the drops of a full lattice fill, as [`Pool::crowd`] counts.
    full: f32,
    /// How far each drop has spread on the floor it lies on: 0 = a ball, 1 = a puddle.
    spread: Vec<f32>,
}

/// Fewest small steps in a frame; [`SOFT`] is meant for these.
const FEWEST: usize = 16;
/// Seconds until a drop at rest has spread.
const SPREAD: f32 = 0.3;
/// Slower than this is at rest, m/s.
const REST: f32 = 0.05;

/// Reach of a drop, in gaps.
const REACH: f32 = 2.0;
/// Rounds that push drops apart in one small step.
const ROUNDS: usize = 2;
/// Pull of a surface over the density of water, m³/s²: small drops find back to the rest instead of spraying about.
/// Half of what water has: with all of it a full glass never quite rests.
const PULL: f32 = 0.03 / 1000.0;
/// How gently a round puts right what is too close. Less trembles, more lets deep water sink together.
const SOFT: f32 = 0.25;
/// Share of the disorder that dies away in a second, 1/s: a real glass of water comes to rest as well.
const CALM: f32 = 10.0;
/// How fast the layer on a wall takes the wall's speed, 1/s: water does not glide off a table as if on ice.
const WET: f32 = 8.0;
/// Most small steps in a frame. A drop that still wants to go further in one than its size is held back.
const STEPS: usize = 200;
/// Least drops for one thread: less is not worth waking it.
const PIECE: usize = 512;

/// Weight of a drop at distance² `r2`, reach `h` (poly6; the integral over space is 1).
fn weight(r2: f32, h: f32) -> f32 {
    let q = (h * h - r2).max(0.0);
    315.0 / (64.0 * std::f32::consts::PI) * q * q * q / h.powi(9)
}

/// Share of a drop's reach that lies behind a flat wall at distance `s`, and how that changes with `s`.
fn behind(s: f32, h: f32) -> (f32, f32) {
    let u = (s / h).clamp(0.0, 1.0);
    let g = |u: f32| u - 4.0 / 3.0 * u.powi(3) + 6.0 / 5.0 * u.powi(5) - 4.0 / 7.0 * u.powi(7) + u.powi(9) / 9.0;
    let k = 315.0 / 256.0;
    (k * (g(1.0) - g(u)), -k * (1.0 - u * u).powi(4) / h)
}

/// Drops sorted into cells.
/// Rows of cells along x: where each begins, and which drops are in it from left to right. Empty cells take no room.
pub(crate) struct Cells {
    lo: V3,
    n: [usize; 3],
    cell: f32,
    first: Vec<u32>,
    of: Vec<(u32, u32)>,
}

impl Cells {
    pub(crate) fn new(pos: &[V3], cell: f32) -> Cells {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in pos {
            for a in 0..3 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
        if pos.is_empty() {
            (lo, hi) = ([0.0; 3], [0.0; 3]);
        }
        // few drops far apart: larger cells, or the table takes gigabytes
        let mut cell = cell;
        let count = |cell: f32| -> [usize; 3] { std::array::from_fn(|a| ((hi[a] - lo[a]) / cell) as usize + 1) };
        while count(cell)[1..].iter().map(|v| *v as f64).product::<f64>() > 16.0 * pos.len() as f64 + 65536.0 {
            cell *= 1.3;
        }
        let n = count(cell);
        let mut c = Cells { lo, n, cell, first: vec![0; n[1] * n[2] + 1], of: vec![] };
        let mut at: Vec<(u32, u32, u32)> = pos
            .par_iter()
            .with_min_len(PIECE)
            .enumerate()
            .map(|(k, p)| {
                let i = c.of(*p);
                ((i[2] * n[1] + i[1]) as u32, i[0] as u32, k as u32)
            })
            .collect();
        at.par_sort_unstable();
        at.iter().for_each(|i| c.first[i.0 as usize + 1] += 1);
        for i in 1..c.first.len() {
            c.first[i] += c.first[i - 1];
        }
        c.of = at.into_iter().map(|i| (i.1, i.2)).collect();
        c
    }

    fn of(&self, p: V3) -> [usize; 3] {
        std::array::from_fn(|a| (((p[a] - self.lo[a]) / self.cell).max(0.0) as usize).min(self.n[a] - 1))
    }

    /// Every drop in the cells around `p`.
    pub(crate) fn near(&self, p: V3, mut f: impl FnMut(usize)) {
        let i: [i64; 3] = std::array::from_fn(|a| ((p[a] - self.lo[a]) / self.cell).floor() as i64);
        let r = |a: usize| (i[a] - 1).max(0) as usize..(i[a] + 2).clamp(0, self.n[a] as i64) as usize;
        for z in r(2) {
            for y in r(1) {
                let row = z * self.n[1] + y;
                let row = &self.of[self.first[row] as usize..self.first[row + 1] as usize];
                let x = r(0);
                let from = row.partition_point(|j| (j.0 as usize) < x.start);
                row[from..].iter().take_while(|j| (j.0 as usize) < x.end).for_each(|j| f(j.1 as usize));
            }
        }
    }
}

impl Pool {
    /// An empty pool between `walls`, which stand at `poses`.
    ///
    /// ```
    /// use kiln_fluid::liquid::{Liquid, Pool, Tap};
    /// let what = Liquid { gap: 0.01, thick: 1e-6, gravity: [0.0, 0.0, -9.8], lo: [-1.0; 3], hi: [1.0; 3] };
    /// let mut p = Pool::new(what, vec![], vec![]);
    /// let tap = Tap { pos: [0.0; 3], speed: [0.0, 0.0, -1.0], radius: 0.02 };
    /// p.frame(0.1, &[], Some(&tap));
    /// // 0.1 s of a stream 4 cm wide at 1 m/s: 0.126 litres
    /// assert!((p.litres() - 0.126).abs() < 0.02, "{}", p.litres());
    /// ```
    pub fn new(what: Liquid, walls: Vec<Wall>, poses: Vec<Pose>) -> Pool {
        let h = REACH;
        let mut full = 0.0;
        for c in 0..125 {
            let p = [c % 5, c / 5 % 5, c / 25].map(|v| v as f32 - 2.0);
            full += weight(dot(p, p), h);
        }
        Pool { what, pos: vec![], vel: vec![], lost: 0, slowed: 0, walls, poses, last: None, tap: (f32::INFINITY, 0), full, spread: vec![] }
    }

    /// Volume of all drops, litres.
    pub fn litres(&self) -> f32 {
        self.pos.len() as f32 * self.what.gap.powi(3) * 1000.0
    }

    /// Fill what wall `i` holds as it stands, up to `share` of what fits in. Returns the litres that fit.
    pub fn fill(&mut self, i: usize, share: f32) -> f32 {
        let d = self.what.gap;
        let (lo, hi) = self.walls[i].bounds(&self.poses[i]);
        let lo: V3 = std::array::from_fn(|a| lo[a].max(self.what.lo[a]) - 1.5 * d);
        let n: [usize; 3] = std::array::from_fn(|a| ((hi[a].min(self.what.hi[a]) + 1.5 * d - lo[a]) / d).max(1.0) as usize + 1);
        let at = |c: usize| -> [usize; 3] { [c % n[0], c / n[0] % n[1], c / n[0] / n[1]] };
        let mid = |c: usize| -> V3 {
            let i = at(c);
            std::array::from_fn(|a| lo[a] + (i[a] as f32 + 0.5) * d)
        };
        let all = n[0] * n[1] * n[2];
        let back = crate::wall::inverse(&self.poses[i]);
        let mut solid = vec![false; all];
        // what goes all around the vessel is no thing in it: a room, the sky, a shelf
        let own = self.walls[i].bounds(&self.poses[i]);
        let hair = 0.02 * (0..3).map(|a| own.1[a] - own.0[a]).fold(0.0, f32::max);
        let around = |b: (V3, V3)| (0..3).all(|a| b.0[a] <= own.0[a] + hair && b.1[a] >= own.1[a] - hair);
        for (j, w) in self.walls.iter().enumerate().filter(|(j, w)| *j != i && !around(w.bounds(&self.poses[*j]))) {
            w.inside(&self.poses[j], lo, d, n, &mut solid);
        }
        // a wall between two middles is closer than half a cell to one of them
        let shut: Vec<bool> = (0..all).into_par_iter().map(|c| self.walls[i].closest(apply(&back, mid(c)), 0.501 * d).is_some()).collect();
        // how high the liquid of a cell must rise to get out: the lowest of all ways, each as high as its highest place
        let mut rise = vec![u32::MAX; all];
        let mut open: std::collections::BTreeSet<(u32, usize)> = Default::default();
        for c in 0..all {
            let i = at(c);
            if !shut[c] && (0..3).any(|a| i[a] == 0 || i[a] + 1 == n[a]) {
                rise[c] = i[2] as u32;
                open.insert((rise[c], c));
            }
        }
        let step = [1, n[0], n[0] * n[1]];
        while let Some((r, c)) = open.pop_first() {
            let i = at(c);
            for a in 0..3 {
                let both = [(i[a] > 0).then(|| c - step[a]), (i[a] + 1 < n[a]).then(|| c + step[a])];
                for q in both.into_iter().flatten().filter(|q| !shut[*q]) {
                    let up = r.max(at(q)[2] as u32);
                    if up < rise[q] {
                        open.remove(&(rise[q], q));
                        rise[q] = up;
                        open.insert((up, q));
                    }
                }
            }
        }
        // cells that hold it; a closed hollow (the inside of a thick wall) has no way out at all and holds none
        let mut hold: Vec<usize> = (0..all).filter(|c| !shut[*c] && !solid[*c] && rise[*c] != u32::MAX && rise[*c] > at(*c)[2] as u32).collect();
        // the layer next to the wall is part of what fits in
        let skin = (0..all).filter(|c| {
            let i = at(*c);
            shut[*c] && !solid[*c] && (0..3).any(|a| (i[a] > 0 && hold.binary_search(&(c - step[a])).is_ok()) || (i[a] + 1 < n[a] && hold.binary_search(&(c + step[a])).is_ok()))
        });
        let room = hold.len() as f32 + 0.3 * skin.count() as f32;
        let want = (room * share.clamp(0.0, 1.0)).round() as usize;
        hold.sort_by_key(|c| (at(*c)[2], *c));
        // more drops than cells stand in it for a moment: they come from the layer at the wall and find their place
        for k in 0..want {
            let c = hold.get(k).copied().unwrap_or_else(|| hold[(k * 7) % hold.len().max(1)]);
            let j = |s: u32| 0.1 * d * (noise(k as u32, s) - 0.5);
            let top = if k < hold.len() { 0.0 } else { 0.5 * d };
            self.pos.push(add(mid(c), [j(1), j(2), j(3) + top]));
            self.vel.push([0.0; 3]);
        }
        room * d.powi(3) * 1000.0
    }

    /// One frame of `dt` seconds, in which the walls move to `to`.
    pub fn frame(&mut self, dt: f32, to: &[Pose], tap: Option<&Tap>) {
        let d = self.what.gap;
        let fast = self.vel.iter().map(|v| dot(*v, *v)).fold(0.0, f32::max).sqrt();
        let moved = |w: &Wall, a: &Pose, b: &Pose| w.corners().map(|c| len(sub(apply(a, c), apply(b, c)))).fold(0.0, f32::max) / dt;
        // where drops can be in this frame: what moves elsewhere does not matter to them
        let far = 2.0 * d + (fast + len(self.what.gravity) * dt) * dt;
        let taps = [self.last, tap.copied()].into_iter().flatten().flat_map(|t| [t.pos, add(t.pos, scale(t.speed, dt))]);
        let (lo, hi) = self.pos.iter().copied().chain(taps).fold(([f32::MAX; 3], [f32::MIN; 3]), |b, p| {
            (std::array::from_fn(|a| b.0[a].min(p[a] - far)), std::array::from_fn(|a| b.1[a].max(p[a] + far)))
        });
        let comes_near = |w: &Wall, a: &Pose, b: &Pose| {
            const PARTS: usize = 8;
            let at = |k: usize| w.space(&crate::wall::between(a, b, k as f32 / PARTS as f32));
            (0..PARTS).map(|k| (at(k), at(k + 1))).any(|(p, q)| (0..3).all(|a| p.0[a].min(q.0[a]) <= hi[a] && p.1[a].max(q.1[a]) >= lo[a]))
        };
        let quick = |v: f32| v * dt > 11.0 * d; // slower things ask for no more than the fewest steps
        let speed = |w: &Wall, a: &Pose, b: &Pose| Some(moved(w, a, b)).filter(|v| quick(*v) && comes_near(w, a, b)).unwrap_or(0.0);
        let walls = self.walls.iter().zip(self.poses.iter().zip(to)).map(|(w, (a, b))| speed(w, a, b)).fold(0.0, f32::max);
        let most = (fast + len(self.what.gravity) * dt).max(walls).max(tap.map_or(0.0, |t| len(t.speed)));
        // a drop goes at most 0.7 of a gap in one small step
        let n = ((most * dt / (0.7 * d)).ceil() as usize).clamp(FEWEST, STEPS);
        // as soft in many short steps as in few long ones, or water at rest springs open when something gets fast
        let soft = SOFT / (d * d) * (n as f32 / FEWEST as f32).powi(2);
        let mut cut = false;
        let from = self.poses.clone();
        let before = std::mem::replace(&mut self.last, tap.copied());
        for k in 0..n {
            let f = (k + 1) as f32 / n as f32;
            // the opening moves as smoothly as the walls do
            let mix = |a: V3, b: V3| add(scale(a, 1.0 - f), scale(b, f));
            let tap = tap.map(|t| before.map_or(*t, |b| Tap { pos: mix(b.pos, t.pos), speed: mix(b.speed, t.speed), ..*t }));
            let now: Vec<Pose> = from.iter().zip(to).map(|(a, b)| crate::wall::between(a, b, f)).collect();
            cut |= self.step(dt / n as f32, soft, now, tap.as_ref());
        }
        // with fewer steps than there can be it was one drop that a splash threw
        self.slowed += usize::from(cut && n == STEPS);
        let still: Vec<bool> = from.iter().zip(to).map(|(a, b)| a == b).collect();
        self.rest(dt, &still);
    }

    /// The floor under a drop, when there is a level one close by: its wall, normal and distance.
    fn floor(&self, p: V3) -> Option<(u32, V3, f32)> {
        let up = scale(self.what.gravity, -1.0 / len(self.what.gravity).max(1e-9));
        let mut best: Option<(u32, V3, f32)> = None;
        for (k, w) in self.walls.iter().enumerate() {
            let mut t = Touch::default();
            w.touch(apply(&crate::wall::inverse(&self.poses[k]), p), 0.9 * self.what.gap, &self.poses[k], k as u32, &mut t);
            t.planes().filter(|t| dot(t.0, up) > 0.985).for_each(|t| {
                if best.is_none_or(|b| t.1 < b.2) {
                    best = Some((k as u32, t.0, t.1));
                }
            });
        }
        best
    }

    /// Drops that came to rest on a level floor begin to spread, and those that are stirred up again are balls.
    fn rest(&mut self, dt: f32, still: &[bool]) {
        let (n, d) = (self.pos.len(), self.what.gap);
        self.spread.resize(n, 0.0);
        let lies: Vec<bool> = (0..n)
            .into_par_iter()
            .with_min_len(PIECE)
            .map(|i| dot(self.vel[i], self.vel[i]) < REST * REST && self.floor(self.pos[i]).is_some_and(|f| still[f.0 as usize]))
            .collect();
        let cells = Cells::new(&self.pos, 1.5 * d);
        let near = |i: usize, f: &mut dyn FnMut(usize)| {
            cells.near(self.pos[i], |j| {
                let e = sub(self.pos[i], self.pos[j]);
                if j != i && self.spread[j] == 0.0 && dot(e, e) < 2.25 * d * d {
                    f(j);
                }
            });
        };
        // a patch spreads as a whole: water that still flows, or stands higher than one drop, keeps its surface
        let mut next = self.spread.clone();
        let mut seen = vec![false; n];
        for i in 0..n {
            if self.spread[i] > 0.0 {
                let mut over = 0;
                near(i, &mut |_| over += 1);
                next[i] = if lies[i] && over < 3 { (self.spread[i] + dt / SPREAD).min(1.0) } else { 0.0 };
            } else if !seen[i] {
                let (mut patch, mut k) = (vec![i], 0);
                seen[i] = true;
                while k < patch.len() {
                    let at = patch[k];
                    near(at, &mut |j| {
                        if !seen[j] {
                            seen[j] = true;
                            patch.push(j);
                        }
                    });
                    k += 1;
                }
                if patch.iter().all(|j| lies[*j]) {
                    patch.iter().for_each(|j| next[*j] = (dt / SPREAD).min(1.0));
                }
            }
        }
        self.spread = next;
    }

    /// The drops as they are to be seen: those that make one body, and those that lie about.
    pub fn parts(&self) -> (Vec<V3>, Vec<Lying>) {
        let (mut body, mut lying) = (vec![], vec![]);
        for (i, p) in self.pos.iter().enumerate() {
            let spread = self.spread.get(i).copied().unwrap_or(0.0);
            match self.floor(*p).filter(|_| spread > 0.0) {
                Some((wall, normal, off)) => lying.push(Lying { pos: *p, wall, normal, off, spread }),
                None => body.push(*p),
            }
        }
        (body, lying)
    }

    /// One small step; whether a drop was held back.
    fn step(&mut self, dt: f32, soft: f32, to: Vec<Pose>, tap: Option<&Tap>) -> bool {
        let Liquid { gap: d, thick, gravity, lo, hi } = self.what;
        let h = REACH * d;
        if let Some(t) = tap {
            self.pour(t, dt);
        }
        if self.pos.is_empty() {
            self.poses = to;
            return false;
        }
        let (old, new): (Vec<Pose>, Vec<Pose>) = (self.poses.iter().map(crate::wall::inverse).collect(), to.iter().map(crate::wall::inverse).collect());
        let walls = &self.walls;
        // nothing goes through a wall between `a`, where it stood, and `b`
        let hold = |a: V3, mut b: V3| -> V3 {
            for (k, w) in walls.iter().enumerate() {
                if let Some(q) = w.hold(apply(&old[k], a), apply(&new[k], b), 0.5 * d) {
                    b = apply(&to[k], q);
                }
            }
            b
        };
        let was = self.pos.clone();
        let far = 0.9 * d / dt;
        let cut = std::sync::atomic::AtomicBool::new(false);
        let mut pos: Vec<V3> = was
            .par_iter()
            .with_min_len(PIECE)
            .zip(&self.vel)
            .map(|(p, v)| {
                let mut v = add(*v, scale(gravity, dt));
                let l = len(v);
                if l > far {
                    cut.store(true, std::sync::atomic::Ordering::Relaxed);
                    v = scale(v, far / l);
                }
                hold(*p, add(*p, scale(v, dt)))
            })
            .collect();
        // who is near whom, with a little more reach than needed for what still moves
        let cells = Cells::new(&pos, 1.1 * h);
        let near: Vec<Vec<u32>> = pos
            .par_iter()
            .with_min_len(PIECE)
            .enumerate()
            .map(|(i, p)| {
                let mut v = Vec::with_capacity(48);
                cells.near(*p, |j| {
                    let e = sub(*p, pos[j]);
                    if j != i && dot(e, e) < 1.21 * h * h {
                        v.push(j as u32);
                    }
                });
                v
            })
            .collect();
        let vol = d * d * d;
        let steep = 45.0 / (std::f32::consts::PI * h.powi(6)) * vol;
        // each wall as seen from a drop: up to three flat ones
        let touches = |p: V3| -> Touch {
            let mut t = Touch::default();
            for (k, w) in walls.iter().enumerate() {
                w.touch(apply(&new[k], p), h, &to[k], k as u32, &mut t);
            }
            t
        };
        // they change little within a step: found once, their distance goes along
        let flat: Vec<Touch> = pos.par_iter().with_min_len(PIECE).map(|p| touches(*p)).collect();
        let base = pos.clone();
        let (flat, base) = (&flat, &base);
        let faces = |i: usize, p: V3| flat[i].planes().map(move |(n, s, ..)| (*n, (s + dot(*n, sub(p, base[i]))).max(0.0)));
        // every drop pushes its neighbours and itself off the wall, each as hard as `l` says
        let shift = |pos: &[V3], l: &[f32]| -> Vec<V3> {
            pos.par_iter()
                .with_min_len(PIECE)
                .zip(&near)
                .enumerate()
                .map(|(i, (p, near))| {
                    let mut go = [0.0f32; 3];
                    if l[i] != 0.0 {
                        faces(i, *p).for_each(|(n, s)| go = add(go, scale(n, l[i] * behind(s, h).1)));
                    }
                    for j in near {
                        let l = l[i] + l[*j as usize];
                        if l == 0.0 {
                            continue;
                        }
                        let e = sub(*p, pos[*j as usize]);
                        let r2 = dot(e, e);
                        if r2 < h * h {
                            let r = r2.sqrt().max(1e-9);
                            go = add(go, scale(e, -steep * (h - r) * (h - r) / r * l));
                        }
                    }
                    let l = len(go);
                    if l > 0.25 * d {
                        go = scale(go, 0.25 * d / l);
                    }
                    hold(was[i], add(*p, go))
                })
                .collect()
        };
        for _ in 0..ROUNDS {
            let push: Vec<f32> = pos
                .par_iter()
                .with_min_len(PIECE)
                .zip(&near)
                .enumerate()
                .map(|(i, (p, near))| {
                    let mut crowd = weight(0.0, h) * vol;
                    let (mut own, mut sum) = ([0.0f32; 3], 0.0f32);
                    for j in near {
                        let e = sub(*p, pos[*j as usize]);
                        let r2 = dot(e, e);
                        if r2 < h * h {
                            crowd += weight(r2, h) * vol;
                            let r = r2.sqrt().max(1e-9);
                            let g = scale(e, -steep * (h - r) * (h - r) / r);
                            own = add(own, g);
                            sum += dot(g, g);
                        }
                    }
                    for (n, s) in faces(i, *p) {
                        let (share, slope) = behind(s, h);
                        crowd += share;
                        own = add(own, scale(n, slope));
                    }
                    let over = crowd / self.full - 1.0;
                    // only too close is wrong: drops in the air owe each other nothing
                    -over.max(0.0) / (sum + dot(own, own) + soft)
                })
                .collect();
            pos = shift(&pos, &push);
        }
        let mut vel: Vec<V3> = pos.par_iter().with_min_len(PIECE).zip(&was).map(|(a, b)| scale(sub(*a, *b), 1.0 / dt)).collect();
        // drops drag each other along, and walls hold them: as strong as the liquid is thick. A little is always there,
        // or the surface would never come to rest
        let drag = (thick * dt / (0.1 * h * h)).max(1.0 - (-CALM * dt).exp());
        let rounds = (drag / 0.5).ceil().clamp(1.0, 8.0);
        let share = (drag / rounds).min(0.6);
        let wet = (1.0 - (-WET * dt).exp()) / rounds;
        let stick = (thick * dt / (0.1 * h * h) / rounds).min(0.6);
        let held: Vec<Vec<(f32, V3)>> = pos
            .par_iter()
            .with_min_len(PIECE)
            .enumerate()
            .map(|(i, p)| {
                let whose = flat[i].planes().map(|t| t.2 as usize);
                faces(i, *p)
                    .zip(whose)
                    .map(|((_, s), k)| {
                        let was = apply(&self.poses[k], apply(&new[k], *p));
                        (behind(s, h).0, scale(sub(*p, was), 1.0 / dt))
                    })
                    .collect()
            })
            .collect();
        // drops up to two gaps apart draw each other in
        // with drops of a millimetre a whole step of it would throw them past each other, into one lump
        let pull = (4.0 / 3.0 * PULL / (d * d) * dt).min(0.02 * d / dt);
        let drawn: Vec<V3> = pos
            .par_iter()
            .with_min_len(PIECE)
            .zip(&near)
            .map(|(p, near)| {
                let mut dv = [0.0; 3];
                for j in near {
                    let e = sub(pos[*j as usize], *p);
                    let r = len(e);
                    let u = r / d - 1.0;
                    if u > 0.0 && u < 1.0 {
                        dv = add(dv, scale(e, pull * 4.0 * u * (1.0 - u) / r));
                    }
                }
                dv
            })
            .collect();
        vel.iter_mut().zip(drawn).for_each(|(v, dv)| *v = add(*v, dv));
        for _ in 0..rounds as usize {
            vel = pos
                .par_iter()
                .with_min_len(PIECE)
                .enumerate()
                .map(|(i, p)| {
                    let mut dv = [0.0; 3];
                    for j in &near[i] {
                        let e = sub(*p, pos[*j as usize]);
                        let w = weight(dot(e, e), h) * vol;
                        dv = add(dv, scale(sub(vel[*j as usize], vel[i]), share * w));
                    }
                    for (w, v) in &held[i] {
                        dv = add(dv, scale(sub(*v, vel[i]), ((stick * 4.0 + wet * 3.0) * w).min(0.9)));
                    }
                    add(vel[i], dv)
                })
                .collect();
        }
        self.poses = to;
        let stays = |p: &V3| (0..3).all(|a| p[a] > lo[a] && p[a] < hi[a]);
        let before = pos.len();
        self.spread.resize(before, 0.0);
        let mut at = pos.iter().zip(&vel).map(|(p, v)| stays(p) && dot(*v, *v).is_finite());
        self.spread.retain(|_| at.next().unwrap_or(true));
        drop(at);
        (self.pos, self.vel) = pos.into_iter().zip(vel).filter(|(p, v)| stays(p) && dot(*v, *v).is_finite()).unzip();
        self.lost += before - self.pos.len();
        cut.into_inner()
    }

    /// The next `dt` seconds of a stream: flat layers of drops, one behind the other.
    fn pour(&mut self, t: &Tap, dt: f32) {
        let d = self.what.gap;
        let v = len(t.speed);
        if v < 1e-6 || t.radius <= 0.0 {
            return;
        }
        let f = scale(t.speed, 1.0 / v);
        let side = if f[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let a = crate::wall::unit(crate::wall::cross(f, side));
        let b = crate::wall::cross(f, a);
        let r = t.radius.max(0.5 * d);
        // a layer of drops spread evenly over the opening, like the seeds of a sunflower; all layers
        // alike and one gap apart, for drops that come out too close together burst in the air
        let area = std::f32::consts::PI * r * r;
        let n = (area / (d * d)).round().max(1.0);
        let mut layer: Vec<[f32; 2]> = (0..n as u32)
            .map(|k| {
                let (sin, cos) = (k as f32 * 2.399_963).sin_cos();
                let q = r * ((k as f32 + 0.5) / n).sqrt();
                [q * cos, q * sin]
            })
            .collect();
        let mid = layer.iter().fold([0.0f32; 2], |m, p| [m[0] + p[0] / n, m[1] + p[1] / n]);
        layer.iter_mut().for_each(|p| *p = [p[0] - mid[0], p[1] - mid[1]]);
        // so far apart that the stream has the volume of its opening
        let apart = n * d.powi(3) / area;
        if self.tap.0 == f32::INFINITY {
            // half a layer first: as many layers as come closest to what is asked for
            self.tap.0 = 0.5 * apart;
        }
        self.tap.0 -= v * dt;
        while self.tap.0 <= 0.0 {
            let k = self.tap.1;
            let ahead = -self.tap.0;
            for (i, p) in layer.iter().enumerate() {
                let j = |s: u32| 0.12 * d * (noise(k * 977 + i as u32, s) - 0.5);
                self.pos.push(std::array::from_fn(|c| t.pos[c] + f[c] * (ahead + j(3)) + a[c] * (p[0] + j(1)) + b[c] * (p[1] + j(2))));
                self.vel.push(t.speed);
            }
            self.tap.0 += apart;
            self.tap.1 += 1;
        }
    }

    /// The walls, as they were given.
    ///
    /// ```
    /// use kiln_fluid::liquid::{Liquid, Pool};
    /// let what = Liquid { gap: 0.01, thick: 1e-6, gravity: [0.0; 3], lo: [-1.0; 3], hi: [1.0; 3] };
    /// assert!(Pool::new(what, vec![], vec![]).walls().is_empty());
    /// ```
    pub fn walls(&self) -> &[Wall] {
        &self.walls
    }
}

/// 0 to 1, always the same for the same numbers.
fn noise(i: u32, s: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B1) ^ s.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    (x ^ x >> 15) as f32 / u32::MAX as f32
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::wall::STILL;

    /// A thin open cup, one sheet without thickness: a ring of `n` sides, radius `r`, height `h`, with a flat bottom.
    pub(crate) fn cup(r: f32, h: f32, n: usize) -> Vec<[V3; 3]> {
        let p = |i: usize, z: f32| -> V3 {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            [r * a.cos(), r * a.sin(), z]
        };
        (0..n)
            .flat_map(|i| {
                let (a, b, c, d) = (p(i, 0.0), p(i + 1, 0.0), p(i + 1, h), p(i, h));
                [[a, b, c], [a, c, d], [[0.0; 3], b, a]]
            })
            .collect()
    }

    fn pool(gap: f32, thick: f32, tris: Vec<[V3; 3]>) -> Pool {
        let what = Liquid { gap, thick, gravity: [0.0, 0.0, -9.81], lo: [-0.3, -0.3, -0.2], hi: [0.3, 0.3, 0.4] };
        let w = Wall::new(tris, 2.5 * gap, ([-0.3, -0.3, -0.2], [0.3, 0.3, 0.4]));
        Pool::new(what, vec![w], vec![STILL])
    }

    fn top(p: &Pool) -> f32 {
        // the mean height of the uppermost drops
        let mut z: Vec<f32> = p.pos.iter().map(|p| p[2]).collect();
        z.sort_by(f32::total_cmp);
        let n = z.len() / 10;
        z[z.len() - n..].iter().sum::<f32>() / n as f32
    }

    /// Poured into a thin cup from below its rim nothing gets through, it stands as high as its volume says, and it comes to rest.
    #[test]
    fn a_cup_fills_and_comes_to_rest() {
        let (r, d) = (0.035, 0.005);
        let mut p = pool(d, 1e-6, cup(r, 0.16, 32));
        let tap = Tap { pos: [0.005, 0.0, 0.13], speed: [0.0, 0.0, -0.5], radius: 0.011 };
        for _ in 0..30 {
            p.frame(1.0 / 30.0, &[STILL], Some(&tap));
        }
        let poured = p.litres();
        assert!((poured - 0.190).abs() < 0.006, "{poured}"); // 1 s x 0.5 m/s x the opening
        for _ in 0..60 {
            p.frame(1.0 / 30.0, &[STILL], None);
        }
        let inside = p.pos.iter().filter(|q| q[0].hypot(q[1]) < r && q[2] > 0.0 && q[2] < 0.16).count();
        let fast = (p.vel.iter().map(|v| dot(*v, *v)).sum::<f32>() / p.vel.len() as f32).sqrt();
        let high = poured * 1e-3 / (std::f32::consts::PI * r * r);
        println!("{} drops, {} inside, lost {}, mean speed {fast:.4} m/s, top {:.4} m, right is {high:.4}", p.pos.len(), inside, p.lost, top(&p));
        assert!(p.lost == 0 && inside == p.pos.len(), "{inside} of {} are in the cup, {} lost", p.pos.len(), p.lost);
        assert!(fast < 0.02, "still moves with {fast} m/s");
        assert!((top(&p) + 0.8 * d - high).abs() < 0.07 * high, "stands at {}, right is {high}", top(&p));
    }

    /// Ten centimetres of water carry their own weight: the pool is as large as its drops, top to bottom.
    #[test]
    fn deep_water_is_not_squeezed() {
        let (r, d) = (0.03, 0.005);
        let mut p = pool(d, 1e-6, cup(r, 0.14, 32));
        p.fill(0, 0.75);
        (0..40).for_each(|_| p.frame(1.0 / 30.0, &[STILL], None));
        let right = p.litres() * 1e-3 / (std::f32::consts::PI * r * r);
        let low = p.pos.iter().filter(|q| q[2] < 0.5 * right).count() as f32 / p.pos.len() as f32;
        let fast = (p.vel.iter().map(|v| dot(*v, *v)).sum::<f32>() / p.vel.len() as f32).sqrt();
        println!("{} drops: top {:.4} of {right:.4} m, {low:.3} in the lower half, {fast:.4} m/s", p.pos.len(), top(&p) + 0.8 * d);
        assert!((top(&p) + 0.8 * d) / right > 0.95 && (top(&p) + 0.8 * d) / right < 1.05, "{} for {right}", top(&p) + 0.8 * d);
        assert!(low < 0.54, "{low} of it is in the lower half");
        assert!(fast < 0.02, "{fast} m/s");
    }

    /// Drops of a millimetre and less stay a pool, and do not draw together into one lump.
    #[test]
    fn small_drops_do_not_collapse() {
        for (d, fps) in [(0.0012f32, 30.0f32), (0.0009, 24.0)] {
            let mut p = pool(d, 1e-6, cup(7.0 * d, 20.0 * d, 24));
            p.fill(0, 0.4);
            let high = top(&p);
            (0..24).for_each(|_| p.frame(1.0 / fps, &[STILL], None));
            let wide = p.pos.iter().map(|q| q[0].hypot(q[1])).fold(0.0, f32::max);
            assert!(wide > 5.5 * d && top(&p) > 0.7 * high, "{d}: {wide} m wide, {} m high after {high}", top(&p));
        }
    }

    /// Fine drops and few frames a second fall as fast as others.
    #[test]
    fn small_drops_fall_as_fast() {
        let mut p = pool(0.0013, 1e-6, vec![]);
        (p.what.lo, p.what.hi) = ([-2.0; 3], [2.0; 3]);
        p.pos = vec![[0.0, 0.0, 0.9]];
        p.vel = vec![[0.0; 3]];
        (0..10).for_each(|_| p.frame(1.0 / 24.0, &[STILL], None));
        assert!((0.9 - p.pos[0][2] - 0.5 * 9.81 * (10.0f32 / 24.0).powi(2)).abs() < 0.04 && p.slowed == 0, "fell {} m", 0.9 - p.pos[0][2]);
    }

    /// A fast stream of fine drops is as whole as a slow one.
    #[test]
    fn a_fast_stream_does_not_burst() {
        let mut p = pool(0.003, 1e-6, vec![]);
        (p.what.lo, p.what.hi) = ([-2.0; 3], [2.0; 3]);
        let tap = Tap { pos: [0.0, 0.0, 0.5], speed: [0.0, 0.0, -4.4], radius: 0.006 };
        (0..3).for_each(|_| p.frame(1.0 / 24.0, &[STILL], Some(&tap)));
        let out = p.pos.iter().filter(|q| q[0].hypot(q[1]) > 0.0075).count();
        assert!(p.pos.len() > 500 && out * 40 < p.pos.len(), "{out} of {} drops fly off", p.pos.len());
    }

    /// An opening that moves sideways leaves a slanted stream without gaps.
    #[test]
    fn a_moving_opening_leaves_no_gaps() {
        let mut p = pool(0.003, 1e-6, vec![]);
        (p.what.lo, p.what.hi) = ([-2.0; 3], [2.0; 3]);
        for f in 0..6 {
            let tap = Tap { pos: [0.02 * f as f32, 0.0, 0.5], speed: [0.0, 0.0, -0.5], radius: 0.004 };
            p.frame(1.0 / 24.0, &[STILL], Some(&tap));
        }
        let mut x: Vec<f32> = p.pos.iter().map(|q| q[0]).collect();
        x.sort_by(f32::total_cmp);
        let gap = x.windows(2).map(|w| w[1] - w[0]).fold(0.0, f32::max);
        // layers come 3 mm apart, and frames 20 mm
        assert!(gap < 0.008 && x[x.len() - 1] > 0.09, "a gap of {gap} m");
    }

    /// Water stands around what stands in the glass, not in it.
    #[test]
    fn a_solid_thing_in_the_glass_stays_dry() {
        let c = 0.012;
        let at = |i: usize| -> V3 { std::array::from_fn(|a| if i >> a & 1 == 1 { c } else { -c }) };
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let ice: Vec<[V3; 3]> = quads.iter().flat_map(|q| [[at(q[0]), at(q[1]), at(q[2])], [at(q[0]), at(q[2]), at(q[3])]]).map(|t| t.map(|p| add(p, [0.0, 0.0, 0.02]))).collect();
        let what = Liquid { gap: 0.004, thick: 1e-6, gravity: [0.0, 0.0, -9.81], lo: [-1.0; 3], hi: [1.0; 3] };
        let room = ([-1.0; 3], [1.0; 3]);
        let mut p = Pool::new(what, vec![Wall::new(cup(0.035, 0.08, 48), 0.01, room), Wall::new(ice, 0.01, room)], vec![STILL; 2]);
        p.fill(0, 0.6);
        let wet = p.pos.iter().filter(|q| q[0].abs() < 0.9 * c && q[1].abs() < 0.9 * c && (q[2] - 0.02).abs() < 0.9 * c).count();
        assert!(p.pos.len() > 500 && wet == 0, "{wet} drops in the ice");
    }

    /// The six sides of a box, facing outwards.
    pub(crate) fn block(lo: V3, hi: V3) -> Vec<[V3; 3]> {
        let at = |i: usize| -> V3 { std::array::from_fn(|a| if i >> a & 1 == 1 { hi[a] } else { lo[a] }) };
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        quads.iter().flat_map(|q| [[at(q[0]), at(q[1]), at(q[2])], [at(q[0]), at(q[2]), at(q[3])]]).collect()
    }

    /// Water at rest stays at rest when something begins to move fast, far away or close to the glass, and when a fast
    /// stream begins beside it.
    #[test]
    fn a_glass_at_rest_does_not_care_what_moves() {
        let what = Liquid { gap: 0.004, thick: 1e-6, gravity: [0.0, 0.0, -9.81], lo: [-0.75; 3], hi: [0.75; 3] };
        for (from, way, tap) in [(40.0f32, 15.0f32, false), (0.05, 15.0, false), (0.05, 4.0, false), (40.0, 0.0, true)] {
            let room = ([-100.0; 3], [100.0; 3]);
            let walls = vec![Wall::new(cup(0.035, 0.12, 48), 0.01, room), Wall::new(block([0.0, 0.0, 0.0], [0.05; 3]), 0.01, room)];
            let at = |f: i32| -> Pose { [[1.0, 0.0, 0.0, from], [0.0, 1.0, 0.0, way * f as f32 / 24.0 - 0.5], [0.0, 0.0, 1.0, 0.0]] };
            let mut p = Pool::new(what.clone(), walls, vec![STILL, at(0)]);
            p.fill(0, 0.6);
            (0..20).for_each(|_| p.frame(1.0 / 24.0, &[STILL, at(0)], None));
            let high = |p: &Pool| p.pos.iter().filter(|q| q[0].hypot(q[1]) < 0.2).map(|q| q[2]).fold(0.0, f32::max);
            let before = high(&p);
            let mut most = before;
            for f in 1..12 {
                let t = Tap { pos: [0.5, 0.0, 0.5], speed: [0.0, 0.0, -4.0], radius: 0.006 };
                p.frame(1.0 / 24.0, &[STILL, at(f)], Some(&t).filter(|_| tap));
                most = most.max(high(&p));
            }
            println!("{from} m away, {way} m/s, stream {tap}: {before:.4} -> {most:.4} m");
            assert!(most < before + 0.006, "from {before} up to {most} m: {from} m away, {way} m/s, stream {tap}");
        }
    }

    /// A glass in a room, under a sky or on a shelf holds what it holds alone.
    #[test]
    fn a_glass_in_a_room_can_be_filled() {
        let fits = |more: Option<Vec<[V3; 3]>>| {
            let what = Liquid { gap: 0.004, thick: 1e-6, gravity: [0.0, 0.0, -9.81], lo: [-0.75; 3], hi: [0.75; 3] };
            let room = ([-1.0; 3], [1.0; 3]);
            let mut walls = vec![Wall::new(cup(0.035, 0.12, 48), 0.01, room)];
            walls.extend(more.map(|t| Wall::new(t, 0.01, room)));
            let n = walls.len();
            Pool::new(what, walls, vec![STILL; n]).fill(0, 0.5)
        };
        let alone = fits(None);
        // a floor, a back and a ceiling
        let shelf: Vec<[V3; 3]> = block([-0.3, -0.3, 0.0], [0.3, 0.3, 0.4]).into_iter().filter(|t| t.iter().all(|p| p[2] == 0.0) || t.iter().all(|p| p[2] == 0.4) || t.iter().all(|p| p[1] == 0.3)).collect();
        for (name, t) in [("room", block([-1.5, -1.5, 0.0], [1.5; 3])), ("sky", block([-30.0; 3], [30.0; 3])), ("shelf", shelf)] {
            let got = fits(Some(t));
            assert!((got / alone - 1.0).abs() < 0.01, "{name}: {got} l, alone {alone} l");
        }
    }

    /// Half a layer more or less at most: a wide opening gives what was asked for.
    #[test]
    fn a_wide_opening_gives_no_more_than_asked() {
        for long in [0.55f32, 1.09, 1.4, 2.3] {
            let mut p = pool(0.006, 1e-6, vec![]);
            (p.what.lo, p.what.hi) = ([-2.0; 3], [2.0; 3]);
            let tap = Tap { pos: [0.0, 0.0, 1.0], speed: [0.0, 0.0, -long * 0.006 * 2.0], radius: 0.06 };
            (0..12).for_each(|_| p.frame(1.0 / 24.0, &[STILL], Some(&tap)));
            let layers = p.litres() * 1e-3 / (std::f32::consts::PI * 0.06f32.powi(2) * 0.006);
            assert!((layers - long).abs() < 0.52, "{layers} layers for {long}");
        }
    }

    /// Only drops that were really held back count, not a fast thing beside them.
    #[test]
    fn a_fast_thing_does_not_slow_the_drops() {
        let at = |x: f32| -> Pose { [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]] };
        let what = Liquid { gap: 0.004, thick: 1e-6, gravity: [0.0, 0.0, -9.81], lo: [-0.5; 3], hi: [0.5; 3] };
        let mut p = Pool::new(what, vec![Wall::new(block([0.1, 0.1, 0.0], [0.2; 3]), 0.01, ([-9.0; 3], [9.0; 3]))], vec![at(0.0)]);
        p.pos = vec![[0.0; 3]];
        p.vel = vec![[0.0; 3]];
        p.frame(1.0 / 24.0, &[at(5.0)], None);
        assert_eq!(p.slowed, 0);
        p.vel = vec![[90.0, 0.0, 0.0]];
        p.pos = vec![[-0.4, 0.0, 0.0]];
        p.what.hi = [9.0; 3];
        p.frame(1.0 / 24.0, &[at(5.0)], None);
        assert_eq!(p.slowed, 1);
        // one drop that a splash throws is nothing to tell anybody
        let mut p = pool(0.004, 1e-6, vec![]);
        p.pos = vec![[0.0; 3], [0.0004, 0.0, 0.0]];
        p.vel = vec![[0.0; 3]; 2];
        p.frame(1.0 / 24.0, &[STILL], None);
        assert_eq!(p.slowed, 0);
    }

    /// Two strays far from the rest do not make a drop look at the whole pool.
    #[test]
    fn strays_do_not_make_the_cells_larger() {
        let d = 0.0019f32;
        let mut pos: Vec<V3> = (0..30_000).map(|k| [k % 30, k / 30 % 30, k / 900].map(|v| v as f32 * d)).collect();
        let far = |pos: &[V3]| {
            let c = Cells::new(pos, 2.0 * d);
            let mut n = 0;
            c.near([15.0 * d; 3], |_| n += 1);
            (c, n)
        };
        let alone = far(&pos).1;
        pos.extend([[1.0, 1.0, 0.0], [-1.0, -1.0, 0.0]]);
        let (c, with) = far(&pos);
        assert!(with <= 2 * alone && c.first.len() < 1 << 20, "{with} instead of {alone}, {} cells", c.first.len());
    }

    /// Few drops far apart need no table of gigabytes, and find each other all the same.
    #[test]
    fn far_apart_drops_need_little_room() {
        let mut pos: Vec<V3> = (0..500).map(|k| std::array::from_fn(|a| 1.4 * noise(k, a as u32))).collect();
        pos.push(add(pos[7], [0.001, 0.0, 0.0]));
        let c = Cells::new(&pos, 0.0025);
        assert!(c.first.len() < 100_000, "{}", c.first.len());
        let mut near = vec![];
        c.near(pos[7], |j| near.push(j));
        assert!(near.contains(&7) && near.contains(&500));
    }

    /// Drops that fell on a table become puddles; what stands in a cup does not.
    #[test]
    fn a_spill_spreads_and_a_cup_does_not() {
        let c = |x: f32, y: f32| [0.2 * x, 0.2 * y, 0.0];
        let mut p = pool(0.004, 1e-6, vec![[c(-1.0, -1.0), c(1.0, -1.0), c(1.0, 1.0)], [c(-1.0, -1.0), c(1.0, 1.0), c(-1.0, 1.0)]]);
        (0..5).for_each(|k| p.pos.push([0.03 * k as f32, 0.0, 0.01]));
        p.vel = vec![[0.0; 3]; 5];
        p.frame(1.0 / 30.0, &[STILL], None);
        assert_eq!(p.parts().1.len(), 0, "still falling");
        (0..45).for_each(|_| p.frame(1.0 / 30.0, &[STILL], None));
        let (body, lying) = p.parts();
        assert!(body.is_empty() && lying.len() == 5 && lying.iter().all(|l| l.spread == 1.0), "{lying:?}");
        let mut p = pool(0.004, 1e-6, cup(0.03, 0.06, 32));
        p.fill(0, 0.5);
        (0..30).for_each(|_| p.frame(1.0 / 30.0, &[STILL], None));
        assert!(p.parts().1.is_empty());
    }

    /// Water that falls freely stays one stream.
    #[test]
    fn a_stream_does_not_burst() {
        for r in [0.0015, 0.0021, 0.003, 0.004, 0.005, 0.008] {
            let mut p = pool(0.0028, 1e-6, vec![]);
            let tap = Tap { pos: [0.0, 0.0, 0.15], speed: [0.0, 0.0, -0.9], radius: r };
            (0..5).for_each(|_| p.frame(1.0 / 30.0, &[STILL], Some(&tap)));
            let out = p.pos.iter().filter(|q| q[0].hypot(q[1]) > r + 0.0014).count();
            assert!(p.pos.len() > 40 && out * 40 < p.pos.len(), "a stream of {r} m: {out} of {} drops fly off", p.pos.len());
        }
    }

    /// What lies in a cup goes with it, and runs out when it tips over.
    #[test]
    fn a_tilted_cup_pours() {
        let d = 0.006;
        let mut p = pool(d, 1e-6, cup(0.04, 0.08, 24));
        let fits = p.fill(0, 0.7);
        let real = std::f32::consts::PI * 0.04f32.powi(2) * 0.08 * 1000.0;
        assert!((fits / real - 1.0).abs() < 0.1, "{fits} l fit in, right is {real}");
        let all = p.pos.len();
        let tip = |a: f32| -> Pose { [[a.cos(), 0.0, a.sin(), 0.0], [0.0, 1.0, 0.0, 0.0], [-a.sin(), 0.0, a.cos(), 0.1]] };
        p.poses = vec![tip(0.0)];
        p.pos.iter_mut().for_each(|q| q[2] += 0.1);
        let within = |p: &Pool| {
            let back = crate::wall::inverse(&p.poses[0]);
            p.pos.iter().map(|q| apply(&back, *q)).filter(|q| q[0].hypot(q[1]) < 0.04 && q[2] > 0.0 && q[2] < 0.08).count()
        };
        for k in 1..=20 {
            p.frame(1.0 / 30.0, &[tip(k as f32 / 20.0 * 0.5)], None);
        }
        assert!(within(&p) as f32 > 0.95 * all as f32, "{} of {all}: 29 degrees do not spill at 0.7", within(&p));
        for k in 1..=30 {
            p.frame(1.0 / 30.0, &[tip(0.5 + k as f32 / 30.0 * 1.6)], None);
        }
        for _ in 0..15 {
            p.frame(1.0 / 30.0, &[tip(2.1)], None);
        }
        assert!((within(&p) as f32) < 0.1 * all as f32, "{} of {all} are still in", within(&p));
    }

    /// One thread or many: the same drops, to the last bit.
    #[test]
    fn threads_change_nothing() {
        let run = |threads: usize| {
            let on = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            on.install(|| {
                let mut p = pool(0.004, 1e-6, cup(0.03, 0.08, 24));
                let tap = Tap { pos: [0.004, 0.0, 0.07], speed: [0.0, 0.0, -0.6], radius: 0.01 };
                (0..16).for_each(|_| p.frame(1.0 / 30.0, &[STILL], Some(&tap)));
                p.pos
            })
        };
        let one = run(1);
        assert!(one.len() > PIECE && one == run(5), "{} drops", one.len());
    }

    /// Honey falls behind: after the same time water has spread farther over a floor.
    #[test]
    fn honey_is_slower_than_water() {
        let floor = || vec![[[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0]], [[-1.0, -1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, 1.0, 0.0]]];
        let wide = |thick: f32| {
            let mut p = pool(0.008, thick, floor());
            for c in 0..8 * 8 * 8 {
                p.pos.push([c % 8, c / 8 % 8, c / 64].map(|v| (v as f32 + 0.5) * 0.008));
                p.vel.push([0.0; 3]);
            }
            (0..12).for_each(|_| p.frame(1.0 / 30.0, &[STILL], None));
            let n = p.pos.len() as f32;
            assert!(p.pos.iter().all(|q| q[2] > 0.0), "through the floor");
            (p.pos.iter().map(|q| (q[0] - 0.032).powi(2) + (q[1] - 0.032).powi(2)).sum::<f32>() / n).sqrt()
        };
        let (water, honey) = (wide(1e-6), wide(3.5e-3));
        println!("water {water:.3} m, honey {honey:.3} m");
        assert!(honey < 0.6 * water, "honey {honey}, water {water}");
    }
}

// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! The outlines of ours laid on those of the real picture: how far ours is to the side, too large or turned, which parts lie elsewhere than
//! the rest, and how many outlines meet. Only the direction of an outline counts, not what is light or dark, so other colours do no harm.
use crate::sheet::{Page, Rgb};
use kiln_io::seen::{lab, place, Shown};
use rayon::prelude::*;

type V2 = [f32; 2];

/// For each pixel the direction of the outline there, doubled so that light on dark is the same as dark on light; its length says how
/// much it stands out from what is around it, 0 to 1.
#[derive(Clone)]
struct Lines {
    w: usize,
    h: usize,
    v: Vec<V2>,
}

/// Mean over a square of 2 r + 1 pixels.
fn smooth(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let pass = |v: &[f32], w: usize, h: usize| -> Vec<f32> {
        // over the rows, and turned by a quarter
        let mut out = vec![0.0; w * h];
        for y in 0..h {
            let row = &v[y * w..(y + 1) * w];
            let mut sum: f32 = row[..r.min(w)].iter().sum();
            for x in 0..w {
                if x + r < w {
                    sum += row[x + r];
                }
                if x > r {
                    sum -= row[x - r - 1];
                }
                out[x * h + y] = sum / ((x + r).min(w - 1) - x.saturating_sub(r) + 1) as f32;
            }
        }
        out
    };
    pass(&pass(v, w, h), h, w)
}

impl Lines {
    fn of(s: &Shown) -> Lines {
        let (w, h) = (s.w, s.h);
        let l: Vec<f32> = s.px.par_iter().map(|c| lab(*c)[0]).collect();
        let l = smooth(&l, w, h, 1);
        let at = |x: usize, y: usize| l[y.min(h - 1) * w + x.min(w - 1)];
        let g: Vec<V2> = (0..w * h).map(|i| (i % w, i / w)).map(|(x, y)| [at(x + 1, y) - at(x.saturating_sub(1), y), at(x, y + 1) - at(x, y.saturating_sub(1))]).collect();
        let m: Vec<f32> = g.iter().map(|g| g[0].hypot(g[1])).collect();
        let around = smooth(&m, w, h, w / 32);
        let v = g.iter().zip(&m).zip(&around).map(|((g, m), a)| {
            let k = 1.0 / ((m + a + 1.5) * m.max(1e-6));
            [(g[0] * g[0] - g[1] * g[1]) * k, 2.0 * g[0] * g[1] * k]
        });
        Lines { w, h, v: v.collect() }
    }

    /// Half as large.
    fn half(&self) -> Lines {
        let (w, h) = (self.w / 2, self.h / 2);
        let v = (0..w * h).map(|i| (i % w * 2, i / w * 2)).map(|(x, y)| {
            let p = |x: usize, y: usize| self.v[y * self.w + x];
            let (a, b, c, d) = (p(x, y), p(x + 1, y), p(x, y + 1), p(x + 1, y + 1));
            [0, 1].map(|k| (a[k] + b[k] + c[k] + d[k]) / 4.0)
        });
        Lines { w, h, v: v.collect() }
    }

    /// A little wider lines, so that nearly there counts too.
    fn wider(&self) -> Lines {
        let [a, b] = [0, 1].map(|k| smooth(&self.v.iter().map(|v| v[k]).collect::<Vec<_>>(), self.w, self.h, 1));
        Lines { v: a.into_iter().zip(b).map(|(a, b)| [a, b]).collect(), ..*self }
    }

    fn at(&self, p: V2) -> V2 {
        let (x, y) = (p[0].round(), p[1].round());
        if x < 0.0 || y < 0.0 || x >= self.w as f32 || y >= self.h as f32 { [0.0; 2] } else { self.v[y as usize * self.w + x as usize] }
    }

    /// Seen through `m`: what lies at m(p) in this comes to p.
    fn through(&self, m: &Move) -> Lines {
        Lines { v: (0..self.w * self.h).map(|i| self.at(m.of([(i % self.w) as f32, (i / self.w) as f32], self.w, self.h))).collect(), ..*self }
    }
}

/// Where a place of the real picture is in ours: larger and turned about the middle, then moved, in parts of the width.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Move {
    /// cos and sin of the turn, times the size.
    a: f32,
    b: f32,
    by: V2,
}

impl Move {
    const NONE: Move = Move { a: 1.0, b: 0.0, by: [0.0; 2] };

    fn of(&self, p: V2, w: usize, h: usize) -> V2 {
        let c = [(w - 1) as f32 / 2.0, (h - 1) as f32 / 2.0];
        let [x, y] = [p[0] - c[0], p[1] - c[1]];
        [c[0] + self.a * x - self.b * y + self.by[0] * w as f32, c[1] + self.b * x + self.a * y + self.by[1] * w as f32]
    }

    /// The best one for these places (from the middle, in parts of the width) of the real picture and of ours, each with its weight.
    fn fit(v: &[(V2, V2, f32)]) -> Option<Move> {
        let n: f32 = v.iter().map(|v| v.2).sum();
        let mean = |f: fn(&(V2, V2, f32)) -> V2| [0, 1].map(|k| v.iter().map(|v| f(v)[k] * v.2).sum::<f32>() / n);
        let (p, q) = (mean(|v| v.0), mean(|v| v.1));
        let (mut dot, mut cross, mut all) = (0.0, 0.0, 0.0);
        for (a, b, k) in v {
            let (a, b) = ([a[0] - p[0], a[1] - p[1]], [b[0] - q[0], b[1] - q[1]]);
            dot += k * (a[0] * b[0] + a[1] * b[1]);
            cross += k * (a[0] * b[1] - a[1] * b[0]);
            all += k * (a[0] * a[0] + a[1] * a[1]);
        }
        let (a, b) = (dot / all, cross / all);
        (all / n > 1e-3).then(|| Move { a, b, by: [q[0] - a * p[0] + b * p[1], q[1] - b * p[0] - a * p[1]] })
    }

    fn miss(&self, p: V2, q: V2) -> V2 {
        [q[0] - (self.a * p[0] - self.b * p[1] + self.by[0]), q[1] - (self.b * p[0] + self.a * p[1] + self.by[1])]
    }
}

/// How ours lies on the real picture.
#[derive(Clone, Debug)]
pub struct Lie {
    /// Too far right and too low, in parts of the width; how many times too large; degrees it is turned to the right.
    pub by: V2,
    pub large: f32,
    pub turned: f32,
    /// Share of the outlines that meet: as it is, and when ours is moved like that.
    pub meet: [f32; 2],
    /// Fields that lie elsewhere even then, and how far.
    pub odd: Vec<(usize, V2)>,
}

/// Side of a piece and how far apart they are, parts of the width.
const PIECE: f32 = 0.13;
const EVERY: f32 = 0.075;
/// A piece this near (parts of the width) lies as the rest does.
const NEAR: f32 = 0.0125;

/// Where the pieces of the real picture are in ours, looked for up to `reach` around where `m` says: places from the middle in parts of
/// the width, and how sure that is.
fn pieces(real: &Lines, mine: &Lines, m: &Move, reach: f32) -> Vec<(V2, V2, f32)> {
    matched(real, mine, m, reach, false).into_iter().map(|p| p.0).collect()
}

/// [`pieces`]; with `edges` those too that show nothing but straight outlines side by side. They look the same all along themselves, so they
/// only say how far they lie to their side: the way across them in the real picture comes with them.
fn matched(real: &Lines, mine: &Lines, m: &Move, reach: f32, edges: bool) -> Vec<((V2, V2, f32), Option<V2>)> {
    let (w, h) = (real.w, real.h);
    let seen = mine.through(m);
    let side = (PIECE * w as f32) as usize;
    let step = (EVERY * w as f32) as usize;
    let r = (reach * w as f32) as isize;
    let places: Vec<(usize, usize)> = (0..=(h - side) / step).flat_map(|y| (0..=(w - side) / step).map(move |x| (x * step, y * step))).collect();
    let score = |x0: usize, y0: usize, dx: isize, dy: isize| {
        let (mut ab, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
        for y in y0..y0 + side {
            let b = y as isize + dy;
            if b < 0 || b >= h as isize {
                continue;
            }
            let (from, to) = ((x0 as isize).max(-dx) as usize, ((x0 + side) as isize).min(w as isize - dx).max(0) as usize);
            if from >= to {
                continue;
            }
            let p = &real.v[y * w + from..y * w + to];
            let k = (b as usize * w) as isize + from as isize + dx;
            let q = &seen.v[k as usize..k as usize + to - from];
            for (p, q) in p.iter().zip(q) {
                ab += p[0] * q[0] + p[1] * q[1];
                aa += p[0] * p[0] + p[1] * p[1];
                bb += q[0] * q[0] + q[1] * q[1];
            }
        }
        // most of it must be inside
        (ab, aa, bb)
    };
    let from = |p: V2| [(p[0] - (w - 1) as f32 / 2.0) / w as f32, (p[1] - (h - 1) as f32 / 2.0) / w as f32];
    // between the pixels
    let peak = |a: f32, b: f32, c: f32| { let d = a - 2.0 * b + c; if d < -1e-6 { ((a - c) / (2.0 * d)).clamp(-0.5, 0.5) } else { 0.0 } };
    // the same thing again elsewhere: a fence, bricks
    let gap = (w / 40) as isize;
    places
        .into_par_iter()
        .filter_map(|(x0, y0)| {
            let own = score_self(real, x0, y0, side);
            // nothing drawn there; one thing alone on a plain wall is enough
            if own < 0.012 * (side * side) as f32 {
                return None;
            }
            let like = |dx: isize, dy: isize| {
                let (ab, aa, bb) = score(x0, y0, dx, dy);
                if aa < 0.6 * own { 0.0 } else { ab / (aa * bb.max(0.3 * aa)).sqrt().max(1e-6) }
            };
            if let Some((p, c)) = edges.then(|| straight(real, x0, y0, side)).flatten() {
                // on the line across it alone, between the four places about each
                let at = |k: isize| {
                    let (x, y) = (k as f32 * c[0], k as f32 * c[1]);
                    let (l, t) = (x.floor(), y.floor());
                    let row = |dy: isize| like(l as isize, t as isize + dy) * (1.0 - x + l) + like(l as isize + 1, t as isize + dy) * (x - l);
                    row(0) * (1.0 - y + t) + row(1) * (y - t)
                };
                let all: Vec<f32> = (-r..=r).map(at).collect();
                let best = (0..all.len()).max_by(|a, b| all[*a].total_cmp(&all[*b]))?;
                let next = (0..all.len()).filter(|i| i.abs_diff(best) as isize > gap).map(|i| all[i]).fold(0.0, f32::max);
                // one straight line is easily like another
                if all[best] < 0.5 || next > 0.88 * all[best] {
                    return None;
                }
                let v = |i: usize| all.get(i).copied().unwrap_or(all[best] - 0.1);
                let k = best as f32 - r as f32 + peak(v(best.wrapping_sub(1)), all[best], v(best + 1));
                return Some(((from(p), from(m.of([p[0] + k * c[0], p[1] + k * c[1]], w, h)), all[best]), Some(c)));
            }
            let n = 2 * r + 1;
            let all: Vec<f32> = (0..n * n).map(|i| like(i % n - r, i / n - r)).collect();
            let best = (0..all.len()).max_by(|a, b| all[*a].total_cmp(&all[*b]))?;
            let (bx, by) = (best as isize % n, best as isize / n);
            let next = (0..all.len()).filter(|i| ((*i as isize % n - bx).abs() > gap) || ((*i as isize / n - by).abs() > gap)).map(|i| all[i]).fold(0.0, f32::max);
            if all[best] < 0.35 || next > 0.88 * all[best] {
                return None;
            }
            let v = |x: isize, y: isize| if x < 0 || y < 0 || x >= n || y >= n { all[best] - 0.1 } else { all[(y * n + x) as usize] };
            let d = [(bx - r) as f32 + peak(v(bx - 1, by), all[best], v(bx + 1, by)), (by - r) as f32 + peak(v(bx, by - 1), all[best], v(bx, by + 1))];
            let p = [x0 as f32 + (side - 1) as f32 / 2.0, y0 as f32 + (side - 1) as f32 / 2.0];
            let q = m.of([p[0] + d[0], p[1] + d[1]], w, h);
            Some(((from(p), from(q), all[best]), None))
        })
        .collect()
}

/// The middle of the outlines in a piece and the way across them, if all of them are straight and side by side: moved along them it looks as it did.
fn straight(l: &Lines, x0: usize, y0: usize, side: usize) -> Option<(V2, V2)> {
    let all: Vec<(V2, V2)> = (y0..y0 + side).flat_map(|y| (x0..x0 + side).map(move |x| (x, y))).map(|(x, y)| ([x as f32, y as f32], l.v[y * l.w + x])).collect();
    let sum = |f: &dyn Fn(&(V2, V2)) -> f32| all.iter().map(f).sum::<f32>();
    let turn = sum(&|p| p.1[1]).atan2(sum(&|p| p.1[0])) / 2.0;
    let c = [turn.cos(), turn.sin()];
    let step = 0.0125 * l.w as f32;
    let like = |s: f32| {
        let (mut ab, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
        for (p, v) in &all {
            let q = [p[0] - s * c[1], p[1] + s * c[0]];
            if q[0] < 0.0 || q[1] < 0.0 || q[0] > (l.w - 1) as f32 || q[1] > (l.h - 1) as f32 {
                continue;
            }
            let o = l.at(q);
            ab += v[0] * o[0] + v[1] * o[1];
            aa += v[0] * v[0] + v[1] * v[1];
            bb += o[0] * o[0] + o[1] * o[1];
        }
        ab / (aa * bb).sqrt().max(1e-6)
    };
    let own = sum(&|p| p.1[0] * p.1[0] + p.1[1] * p.1[1]);
    let mid = [0, 1].map(|k| sum(&|p| p.0[k] * (p.1[0] * p.1[0] + p.1[1] * p.1[1])) / own.max(1e-6));
    (like(step).min(like(-step)) > 0.88).then_some((mid, c))
}

fn score_self(l: &Lines, x0: usize, y0: usize, side: usize) -> f32 {
    (y0..y0 + side).flat_map(|y| &l.v[y * l.w + x0..y * l.w + x0 + side]).map(|p| p[0] * p[0] + p[1] * p[1]).sum()
}

/// The move that most pieces agree on, and how many do.
fn agreed(v: &[(V2, V2, f32)]) -> Option<(Move, usize)> {
    let near = |m: &Move, p: &(V2, V2, f32)| { let d = m.miss(p.0, p.1); d[0].hypot(d[1]) < NEAR };
    let mut best: Option<(Move, f32)> = None;
    for i in 0..v.len() {
        for j in i + 1..v.len() {
            let d = [v[i].0[0] - v[j].0[0], v[i].0[1] - v[j].0[1]];
            if d[0].hypot(d[1]) < 0.15 {
                continue;
            }
            let Some(m) = Move::fit(&[v[i], v[j]]) else { continue };
            // no camera error turns or shrinks it more than that
            if !(0.5..2.0).contains(&m.a) || m.b.abs() > 0.25 * m.a {
                continue;
            }
            let sum = v.iter().filter(|p| near(&m, p)).map(|p| p.2).sum::<f32>();
            if best.is_none_or(|b| sum > b.1) {
                best = Some((m, sum));
            }
        }
    }
    let mut m = best?.0;
    let mut n = 0;
    for _ in 0..3 {
        let good: Vec<_> = v.iter().filter(|p| near(&m, p)).copied().collect();
        n = good.len();
        m = Move::fit(&good).filter(|_| n >= 3)?;
    }
    Some((m, n))
}

/// Share of the real outlines that have one of ours beside them, along the same way.
fn meet(real: &Lines, mine: &Lines, m: &Move) -> f32 {
    let (w, h) = (real.w, real.h);
    let r = (w / 160).max(1) as isize;
    let strong = |v: &V2| v[0] * v[0] + v[1] * v[1] > 0.16;
    let (mut all, mut good) = (0, 0);
    for (i, v) in real.v.iter().enumerate().filter(|v| strong(v.1)) {
        let q = m.of([(i % w) as f32, (i / w) as f32], w, h);
        // what our picture does not show is no miss
        if q[0] < 0.0 || q[1] < 0.0 || q[0] > (w - 1) as f32 || q[1] > (h - 1) as f32 {
            continue;
        }
        all += 1;
        let hit = (-r..=r).any(|dy| (-r..=r).any(|dx| {
            let o = mine.at([q[0] + dx as f32, q[1] + dy as f32]);
            strong(&o) && o[0] * v[0] + o[1] * v[1] > 0.7 * (o[0].hypot(o[1]) * v[0].hypot(v[1]))
        }));
        good += usize::from(hit);
    }
    good as f32 / all.max(1) as f32
}

/// All of `a` at once on `b`, in these sizes and turns and at every place up to `reach` beside: the best place of each, and how well
/// it agrees there, the best first.
fn rough(a: &Lines, b: &Lines, sizes: &[f32], turns: &[f32], reach: f32) -> Vec<(f32, Move)> {
    let (w, h) = (a.w, a.h);
    let r = (w as f32 * reach) as isize;
    let tries: Vec<Move> = sizes.iter().flat_map(|s| turns.iter().map(move |t| Move { a: s * t.cos(), b: s * t.sin(), by: [0.0; 2] })).collect();
    let own: f32 = a.v.iter().map(|p| p[0] * p[0] + p[1] * p[1]).sum();
    let mut all: Vec<(f32, Move)> = tries
        .into_par_iter()
        .map(|m| {
            let seen = b.through(&m);
            let mut best = (0.0f32, m);
            for dy in -r * h as isize / w as isize..=r * h as isize / w as isize {
                for dx in -r..=r {
                    let (mut ab, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
                    for y in 0.max(-dy)..(h as isize).min(h as isize - dy) {
                        let (from, to) = (0.max(-dx), (w as isize).min(w as isize - dx));
                        let p = &a.v[(y * w as isize + from) as usize..(y * w as isize + to) as usize];
                        let q = &seen.v[((y + dy) * w as isize + from + dx) as usize..((y + dy) * w as isize + to + dx) as usize];
                        for (p, q) in p.iter().zip(q) {
                            ab += p[0] * q[0] + p[1] * q[1];
                            aa += p[0] * p[0] + p[1] * p[1];
                            bb += q[0] * q[0] + q[1] * q[1];
                        }
                    }
                    // a small common part agrees too easily
                    let s = ab / (aa * bb).sqrt().max(1e-6) * (aa / own).sqrt();
                    if s > best.0 {
                        // m(p + d), written as a move of its own
                        let d = [dx as f32 / w as f32, dy as f32 / w as f32];
                        best = (s, Move { by: [m.a * d[0] - m.b * d[1], m.b * d[0] + m.a * d[1]], ..m });
                    }
                }
            }
            best
        })
        .collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    all
}

/// The pieces of `a2` found in `b2`, both half as large as the pictures: up to 15% beside, larger or smaller and a little turned.
fn found(a2: &Lines, b2: &Lines) -> Option<Vec<(V2, V2, f32)>> {
    let all = rough(&a2.half().wider(), &b2.half().wider(), &[0.7, 0.8, 0.88, 0.94, 1.0, 1.06, 1.14, 1.25, 1.43], &[-0.06, 0.0, 0.06], 0.15);
    let first = pieces(&a2.wider(), &b2.wider(), &all.first()?.1, 0.09);
    let (m, _) = agreed(&first)?;
    Some(pieces(&a2.wider(), &b2.wider(), &m, 0.09))
}

/// The same from half to twice as large, turned more and up to 45% beside: a first guess at where the camera is may be that far off.
/// Seen that roughly many places look alike, so the pieces decide between the best few.
fn far(a2: &Lines, b2: &Lines) -> Option<Vec<(V2, V2, f32)>> {
    let [a8, b8] = [a2, b2].map(|l| l.half().half().wider());
    let sizes: Vec<f32> = (-6..=6).map(|i| 1.122f32.powi(i)).collect();
    let all = rough(&a8, &b8, &sizes, &[-0.16, -0.08, 0.0, 0.08, 0.16], 0.45);
    let mut few: Vec<Move> = vec![];
    for (_, m) in all {
        let near = |o: &Move| (m.a / o.a).ln().abs() < 0.2 && (m.b - o.b).abs() < 0.1 && (m.by[0] - o.by[0]).hypot(m.by[1] - o.by[1]) < 0.05;
        if few.len() < 4 && !few.iter().any(near) {
            few.push(m);
        }
    }
    let (a, b) = (a2.wider(), b2.wider());
    let best = few.iter().filter_map(|m| agreed(&pieces(&a, &b, m, 0.09))).max_by_key(|m| m.1)?.0;
    Some(pieces(&a, &b, &best, 0.09))
}

/// A piece of the real picture and the same thing in ours: places from the middle in parts of the width, y down.
#[derive(Clone, Debug)]
pub struct Same {
    pub real: V2,
    pub ours: V2,
    /// A straight outline looks the same all along itself: it is only known how far it lies this way. None: it is that very place.
    pub across: Option<V2>,
    /// How well the two agree, 0.35 to 1.
    pub sure: f32,
    /// Where the outlines of ours are in it: the strongest of each of its fields.
    pub on: Vec<V2>,
}

/// Where outlines of ours are in the real picture.
#[derive(Clone, Copy, Debug)]
pub struct Moved {
    /// How far ours is too far right and too low, parts of the width, and how many times too large.
    pub by: V2,
    pub large: f32,
    /// How well they agree as they lie, and there (1: all of them).
    pub sure: [f32; 2],
}

/// The outlines of one picture, to be held against those of others of its size.
#[derive(Clone)]
pub struct Outline {
    full: Lines,
    half: Lines,
    /// `half` a little wider, so that nearly there counts too.
    soft: Lines,
}

impl Outline {
    pub fn of(s: &Shown) -> Outline {
        let full = Lines::of(s);
        let half = full.half();
        Outline { soft: half.wider(), half, full }
    }

    /// Where its strong outlines are, every one of the picture half as large: places as in [`Same`].
    pub fn strong(&self) -> Vec<V2> {
        let l = &self.half;
        let from = |i: usize| [((i % l.w) as f32 - (l.w - 1) as f32 / 2.0) / l.w as f32, ((i / l.w) as f32 - (l.h - 1) as f32 / 2.0) / l.w as f32];
        l.v.iter().enumerate().filter(|(_, v)| v[0] * v[0] + v[1] * v[1] > 0.16).map(|(i, _)| from(i)).collect()
    }

    /// Where the outlines of `mine` at these places are in this real picture, up to 9% of the width beside and a quarter larger or
    /// smaller. None: nowhere, or in several places.
    pub fn part(&self, mine: &Outline, places: &[V2]) -> Option<Moved> {
        let (real, ours) = (&self.soft, &mine.soft);
        let (w, h) = (real.w as f32, real.h as f32);
        let step = places.len().div_ceil(600).max(1);
        let all: Vec<(V2, V2)> = places.iter().step_by(step).map(|p| [p[0] * w + (w - 1.0) / 2.0, p[1] * w + (h - 1.0) / 2.0]).map(|p| (p, ours.at(p))).collect();
        let n = all.len() as f32;
        let mid = [0, 1].map(|k| all.iter().map(|a| a.0[k]).sum::<f32>() / n);
        let score = |s: f32, d: V2| {
            let (mut ab, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
            for (p, v) in &all {
                let r = real.at([0, 1].map(|k| mid[k] + s * (p[k] - mid[k]) + d[k]));
                ab += v[0] * r[0] + v[1] * r[1];
                aa += v[0] * v[0] + v[1] * v[1];
                bb += r[0] * r[0] + r[1] * r[1];
            }
            ab / (aa * bb.max(0.3 * aa)).sqrt().max(1e-6)
        };
        let is = score(1.0, [0.0; 2]);
        // every second pixel first, in five sizes
        let r = (0.045 * w) as i32;
        let rough: Vec<(f32, f32, V2)> = [0.8, 0.9, 1.0, 1.11, 1.25f32]
            .into_iter()
            .flat_map(|s| (-r..=r).flat_map(move |y| (-r..=r).map(move |x| (s, [2.0 * x as f32, 2.0 * y as f32]))))
            .map(|(s, d)| (score(s, d), s, d))
            .collect();
        let far = |a: V2, b: V2| (a[0] - b[0]).hypot(a[1] - b[1]);
        let top = *rough.iter().max_by(|a, b| a.0.total_cmp(&b.0))?;
        let next = rough.iter().filter(|t| far(t.2, top.2) > 0.03 * w).map(|t| t.0).fold(0.0, f32::max);
        let mut best = top;
        for s in [-0.05, -0.025, 0.0, 0.025, 0.05f32].map(|k| top.1 * (1.0 + k)) {
            for d in (-2..=2).flat_map(|y| (-2..=2).map(move |x| [x as f32, y as f32])).map(|d| [top.2[0] + d[0], top.2[1] + d[1]]) {
                let t = score(s, d);
                if t > best.0 {
                    best = (t, s, d);
                }
            }
        }
        // the same thing again elsewhere: a fence, bricks; and what agrees by chance. Of 300 yards with one box moved, half of them hidden
        // by others, 110 are told right and 2 wrong; with 0.4 and 0.88 it is 152 and 15
        if best.0 < 0.5 || next > 0.75 * best.0 {
            return None;
        }
        Some(Moved { by: [-best.2[0] / w, -best.2[1] / w], large: 1.0 / best.1, sure: [is, best.0] })
    }

    /// Share of these outlines that have one of `mine` beside them.
    pub fn met(&self, mine: &Outline) -> f32 {
        meet(&self.full, &mine.full, &Move::NONE)
    }

    /// The pieces of this real picture that are found in `mine`, up to `reach` beside (parts of the width). None: as far as [`lay`] looks,
    /// and if few agree there, wherever they are.
    pub fn same(&self, mine: &Outline, reach: Option<f32>) -> Vec<Same> {
        let all = match reach {
            None => {
                let (a, b) = (&self.half, &mine.half);
                let near = found(a, b).and_then(|v| agreed(&v));
                let best = if near.is_some_and(|m| m.1 >= 12) { near } else { [near, far(a, b).and_then(|v| agreed(&v))].into_iter().flatten().max_by_key(|m| m.1) };
                matched(&self.soft, &mine.soft, &best.map_or(Move::NONE, |m| m.0), 0.09, true)
            }
            // small steps are seen in the picture as it is, and there they cost least
            Some(r) if r < 0.02 => matched(&self.full.wider(), &mine.full.wider(), &Move::NONE, r, true),
            Some(r) => matched(&self.soft, &mine.soft, &Move::NONE, r, true),
        };
        let one = |((real, ours, sure), across): ((V2, V2, f32), Option<V2>)| {
            let on = mine.full.strongest(ours);
            // of what else is near it nothing is said
            let own: Vec<V2> = on.iter().copied().filter(|p| across.is_none_or(|c| ((p[0] - ours[0]) * c[0] + (p[1] - ours[1]) * c[1]).abs() < 0.02)).collect();
            Same { real, ours, across, sure, on: if own.is_empty() { on } else { own } }
        };
        all.into_iter().map(one).collect()
    }

    /// How much more of these outlines meet `mine` as it lies than when it is pushed aside: 0 is chance.
    pub fn sense(&self, mine: &Outline) -> f32 {
        let at = |by: V2| meet(&self.half, &mine.half, &Move { by, ..Move::NONE });
        let aside = (0..8).map(|i| (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos()).map(|(y, x)| at([0.04 * x, 0.04 * y])).sum::<f32>() / 8.0;
        at([0.0; 2]) - aside
    }

    /// Without the outlines in these fields of the picture and right beside them; `wide` of the fields lie in a row.
    pub fn without(&self, fields: &[bool], wide: usize) -> Outline {
        let high = fields.len() / wide;
        let near = |x: usize, y: usize| (y.saturating_sub(1)..=(y + 1).min(high - 1)).any(|y| (x.saturating_sub(1)..=(x + 1).min(wide - 1)).any(|x| fields[y * wide + x]));
        let gone: Vec<bool> = (0..fields.len()).map(|i| near(i % wide, i / wide)).collect();
        let rest = |l: &Lines| {
            let one = |(i, v): (usize, &V2)| if gone[i / l.w * high / l.h * wide + i % l.w * wide / l.w] { [0.0; 2] } else { *v };
            Lines { v: l.v.iter().enumerate().map(one).collect(), ..*l }
        };
        let half = rest(&self.half);
        Outline { full: rest(&self.full), soft: half.wider(), half }
    }
}

impl Lines {
    /// The strongest outline of each of 5 x 5 fields of the piece about `at`, places as in [`Same`].
    fn strongest(&self, at: V2) -> Vec<V2> {
        const N: usize = 5;
        let (w, h) = (self.w as f32, self.h as f32);
        let from = [(at[0] - PIECE / 2.0) * w + (w - 1.0) / 2.0, (at[1] - PIECE / 2.0) * w + (h - 1.0) / 2.0];
        let side = PIECE * w / N as f32;
        let span = |a: f32, n: usize| a.round().clamp(0.0, n as f32) as usize..(a + side).round().clamp(0.0, n as f32) as usize;
        let one = |i: usize| {
            let (xs, ys) = (span(from[0] + (i % N) as f32 * side, self.w), span(from[1] + (i / N) as f32 * side, self.h));
            let strong = |&(x, y): &(usize, usize)| { let v = self.v[y * self.w + x]; v[0] * v[0] + v[1] * v[1] };
            let p = ys.flat_map(|y| xs.clone().map(move |x| (x, y))).max_by(|a, b| strong(a).total_cmp(&strong(b))).filter(|p| strong(p) > 0.16)?;
            Some([(p.0 as f32 - (w - 1.0) / 2.0) / w, (p.1 as f32 - (h - 1.0) / 2.0) / w])
        };
        (0..N * N).filter_map(one).collect()
    }
}

/// Lays ours on the real picture, both of one size. None: the two have too little in common to say.
pub fn lay(real: &Shown, mine: &Shown) -> Option<Lie> {
    let (a, b) = rayon::join(|| Lines::of(real), || Lines::of(mine));
    let all = found(&a.half(), &b.half())?;
    let (m, n) = agreed(&all)?;
    if n < 6 || n * 3 < all.len() {
        return None;
    }
    // the same way off in one field, more than the rest
    let mut odd = vec![];
    for f in 0..12 {
        let high = a.h as f32 / a.w as f32;
        let here: Vec<V2> = all
            .iter()
            .filter(|p| ((p.0[1] / high + 0.5) * 3.0).clamp(0.0, 2.0) as usize * 4 + ((p.0[0] + 0.5) * 4.0).clamp(0.0, 3.0) as usize == f)
            .map(|p| m.miss(p.0, p.1))
            .filter(|d| d[0].hypot(d[1]) > 2.0 * NEAR)
            .collect();
        let Some(d) = here.iter().max_by_key(|d| here.iter().filter(|e| (e[0] - d[0]).hypot(e[1] - d[1]) < NEAR).count()) else { continue };
        let same: Vec<&V2> = here.iter().filter(|e| (e[0] - d[0]).hypot(e[1] - d[1]) < NEAR).collect();
        if same.len() >= 2 {
            odd.push((f, [0, 1].map(|k| same.iter().map(|d| d[k]).sum::<f32>() / same.len() as f32)));
        }
    }
    let meet = [Move::NONE, m].map(|m| meet(&a, &b, &m));
    Some(Lie { by: m.by, large: m.a.hypot(m.b), turned: m.b.atan2(m.a).to_degrees(), meet, odd })
}

fn way(by: V2, high: f32, too: bool) -> String {
    let say = |x: f32, plus: &str, minus: &str, of: &str| (x.abs() >= 0.005).then(|| format!("{:.1}% of the {of} {}", x.abs() * 100.0, if x > 0.0 { plus } else { minus }));
    let (right, left, low, up) = if too { ("too far right", "too far left", "too low", "too high") } else { ("further right", "further left", "lower", "higher") };
    [say(by[0], right, left, "width"), say(by[1] / high, low, up, "height")].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

impl Lie {
    /// How ours lies, a word for each way it is off; `high`: height over width. None if no more outlines met without that.
    pub fn off(&self, high: f32) -> Vec<String> {
        let [now, then] = self.meet.map(|m| (m * 100.0).round());
        if then <= now {
            return vec![];
        }
        let mut off = vec![way(self.by, high, true)];
        off.retain(|t| !t.is_empty());
        if (self.large - 1.0).abs() >= 0.012 {
            let p = (self.large - 1.0) * 100.0;
            off.push(format!("{:.0}% too {}", p.abs().max(1.0), if p > 0.0 { "large" } else { "small" }));
        }
        if self.turned.abs() >= 0.3 {
            off.push(format!("turned {:.1} degrees to the {}", self.turned.abs(), if self.turned > 0.0 { "right" } else { "left" }));
        }
        off
    }

    /// Ours lies where it must, and that is seen on most of the outlines.
    pub fn met(&self, high: f32) -> bool {
        self.meet[0] > 0.8 && self.off(high).is_empty()
    }

    /// Does ours lie elsewhere than in `o`, so that it shows?
    pub fn other(&self, o: &Lie) -> bool {
        (self.by[0] - o.by[0]).hypot(self.by[1] - o.by[1]) > 0.012 || (self.large / o.large).ln().abs() > 0.025 || (self.turned - o.turned).abs() > 0.8
    }

    /// In words, with what brings it there. `half`: half the width of the real picture a metre ahead; `high`: height over width; `lens`:
    /// nothing else is said of its lens, so what is too large is told how to be smaller.
    pub fn text(&self, half: Option<f32>, high: f32, lens: bool) -> String {
        let mut t = format!("{:.0}% of the outlines meet", self.meet[0] * 100.0);
        let off = self.off(high);
        let mut fix = vec![];
        if !way(self.by, high, true).is_empty() {
            if let Some(half) = half {
                let turn = self.by.map(|x| (2.0 * x * half).atan().to_degrees());
                let one = |x: f32, plus: &str, minus: &str| (x.abs() >= 0.15).then(|| format!("{:.1} degrees {}", x.abs(), if x > 0.0 { plus } else { minus }));
                let v: Vec<String> = [one(turn[0], "right", "left"), one(turn[1], "down", "up")].into_iter().flatten().collect();
                if !v.is_empty() {
                    fix.push(format!("turn the camera {}", v.join(" and ")));
                }
            }
        }
        if lens && (self.large - 1.0).abs() >= 0.012 {
            fix.push(format!("lens times {:.2}, or stand {}", 1.0 / self.large, if self.large > 1.0 { "further back" } else { "nearer" }));
        }
        if self.turned.abs() >= 0.3 {
            fix.push(format!("roll the camera {:.1} degrees to the {}", self.turned.abs(), if self.turned > 0.0 { "right" } else { "left" }));
        }
        if off.is_empty() {
            t += if self.meet[0] > 0.8 { "; ours lies where it must" } else { "; ours as a whole lies where it must" };
        } else {
            let fix = if fix.is_empty() { String::new() } else { format!(": {}", fix.join("; ")) };
            t += &format!("; ours is {}{fix} (then {:.0}% meet)", off.join(", "), self.meet[1] * 100.0);
        }
        if !self.odd.is_empty() {
            let v: Vec<String> = self.odd.iter().take(4).map(|(f, d)| format!("{} {}", place(*f), way(*d, high, false))).collect();
            t += &format!("; what lies elsewhere than the rest: {}", v.join("; "));
        }
        t
    }
}

/// Both outlines on top of each other: the real ones cyan, ours red, white where they meet.
pub fn sheet(real: &Shown, mine: &Shown, w: usize, h: usize) -> Page {
    let [a, b] = [real, mine].map(|s| {
        let l = Lines::of(s);
        move |x: usize, y: usize| {
            // the strongest one there, so that a thin line stays one
            let (x0, y0) = (x * l.w / w, y * l.h / h);
            let (x1, y1) = (((x + 1) * l.w / w).clamp(x0 + 1, l.w), ((y + 1) * l.h / h).clamp(y0 + 1, l.h));
            let k = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| l.v[y * l.w + x]).map(|v| v[0].hypot(v[1])).fold(0.0, f32::max);
            ((k - 0.25) / 0.45).clamp(0.0, 1.0)
        }
    });
    let px = (0..w * h).map(|i| (a(i % w, i / w), b(i % w, i / w))).map(|(a, b)| -> Rgb { [20.0 + 235.0 * b, 20.0 + 235.0 * a, 24.0 + 231.0 * a].map(|x| x as u8) });
    Page { w, h, px: px.collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Things of many sizes at the same places every time, and before them somebody in the lower left who stands `moved` further.
    /// `at`: where a pixel of the picture looks.
    fn yard(at: impl Fn(f32, f32) -> [f32; 2] + Sync, light: f32, moved: Option<[f32; 2]>) -> Shown {
        let (w, h) = (480usize, 270usize);
        let mut x = 11u32;
        let mut r = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as f32 / 16_777_216.0
        };
        let mut things: Vec<[f32; 6]> =
            (0..90).map(|_| [r() * 620.0 - 70.0, r() * 360.0 - 45.0, 6.0 + 34.0 * r() * r(), 6.0 + 34.0 * r() * r(), 30.0 + 190.0 * r(), r() * 3.0]).collect();
        let [mx, my] = moved.unwrap_or_default();
        let body = [[70.0, 172.0, 13.0, 15.0, 215.0, 0.2], [70.0, 212.0, 22.0, 24.0, 35.0, 0.0], [42.0, 214.0, 5.0, 25.0, 200.0, 0.25], [98.0, 210.0, 5.0, 25.0, 130.0, -0.3], [70.0, 246.0, 17.0, 14.0, 170.0, 0.0]];
        things.extend(body.map(|b| [b[0] + mx, b[1] + my, b[2], b[3], b[4], b[5]]));
        let px = (0..w * h).into_par_iter().map(|i| {
            let p = at((i % w) as f32, (i / w) as f32);
            let mut v = 70.0;
            for t in &things {
                let (s, c) = t[5].sin_cos();
                let (dx, dy) = (p[0] - t[0], p[1] - t[1]);
                if (dx * c + dy * s).abs() < t[2] && (dy * c - dx * s).abs() < t[3] {
                    v = t[4];
                }
            }
            [(v * light) as u8; 3]
        });
        Shown { w, h, px: px.collect() }
    }

    #[test]
    fn a_camera_that_is_a_little_off_is_told_how_much() {
        let real = yard(|x, y| [x, y], 1.0, None);
        let same = lay(&real, &yard(|x, y| [x, y], 0.6, None)).unwrap();
        assert!(same.meet[0] > 0.97 && same.by[0].abs() < 0.002 && (same.large - 1.0).abs() < 0.005, "{same:?}");
        assert!(same.text(Some(0.5), 0.5625, true).contains("where it must"));
        for (by, large, turned) in [([0.06f32, -0.03f32], 1.0f32, 0.0f32), ([-0.02, 0.04], 1.12, 2.0), ([0.0, 0.0], 0.85, -3.0)] {
            // the middle of the real one comes to the middle of ours and `by`
            let (s, c) = turned.to_radians().sin_cos();
            let mine = yard(|x, y| {
                let (x, y) = (x - 239.5 - by[0] * 480.0, y - 134.5 - by[1] * 480.0);
                [239.5 + (c * x + s * y) / large, 134.5 + (c * y - s * x) / large]
            }, 0.8, None);
            let l = lay(&real, &mine).unwrap();
            assert!((l.by[0] - by[0]).abs() < 0.004 && (l.by[1] - by[1]).abs() < 0.004, "{by:?} {large} {turned}: {l:?}");
            assert!((l.large / large - 1.0).abs() < 0.012 && (l.turned - turned).abs() < 0.5 && l.meet[1] > l.meet[0] && l.meet[1] > 0.8, "{by:?} {large} {turned}: {l:?}");
        }
        let t = lay(&real, &yard(|x, y| [x - 29.0, y], 1.0, None)).unwrap().text(Some(0.5), 0.5625, true);
        // 29 of 480 pixels are 6.04 %
        assert!((t.contains("6.0% of the width too far right") || t.contains("6.1% of the width too far right")) && t.contains("degrees right"), "{t}");
    }

    #[test]
    fn a_thing_at_another_place_is_named_and_another_picture_says_nothing() {
        let real = yard(|x, y| [x, y], 1.0, None);
        let l = lay(&real, &yard(|x, y| [x, y], 1.0, Some([28.0, 0.0]))).unwrap();
        assert!(l.by[0].abs() < 0.004 && l.odd.iter().any(|(f, d)| [4, 8].contains(f) && (d[0] - 0.058).abs() < 0.012), "{l:?}");
        let t = l.text(None, 0.5625, false);
        assert!(t.contains("what lies elsewhere than the rest: ") && t.contains("far left 5.") && t.contains("% of the width further right"), "{t}");
        let other = yard(|x, y| [y * 1.7 + 300.0, x * 0.6 - 200.0], 1.0, None);
        assert!(lay(&real, &other).is_none_or(|l| l.meet[1] < 0.5));
    }
}

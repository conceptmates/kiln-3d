// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! The camera of ours brought to where the real one stood. Ours is drawn and the pieces of the real picture are looked for in it. The
//! scene says how far each of them is, so one camera can be worked out that sees them all at their real places. Then ours is drawn
//! anew, until nothing moves any more. What lies elsewhere even then is not the camera: it is told by the name of the thing.
use crate::eye::middle;
use crate::lay::{Outline, Same};
use crate::way::{mul, spin, turned, M3, V3};
use kiln_io::seen::Shown;
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

/// Where a camera stands, how it is turned (world axes from its right, up, back) and half the width of its picture a metre ahead.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cam {
    pub pos: V3,
    pub turn: M3,
    pub half: f64,
}

/// Into the axes of `m`.
fn into(m: &M3, v: V3) -> V3 {
    std::array::from_fn(|i| (0..3).map(|k| m[k][i] * v[k]).sum())
}

fn flip(m: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|k| m[k][i]))
}

fn plus(a: V3, b: V3, k: f64) -> V3 {
    [0, 1, 2].map(|i| a[i] + k * b[i])
}

/// The `v` that [`spin`] makes `m` of.
fn spun(m: &M3) -> V3 {
    let k = 2.0 / (1.0 + m[0][0] + m[1][1] + m[2][2]).max(1e-6);
    [m[2][1] - m[1][2], m[0][2] - m[2][0], m[1][0] - m[0][1]].map(|x| x * k)
}

impl Cam {
    /// From it through a place of its picture (from the middle, in parts of the width, y down), as long as it is a metre along the view.
    pub fn way(&self, p: [f64; 2]) -> V3 {
        turned(&self.turn, [2.0 * p[0] * self.half, -2.0 * p[1] * self.half, -1.0])
    }

    /// Where it sees what lies `way` from `o`, 1 / `near` times as far. None: behind it.
    pub fn sees(&self, o: V3, way: V3, near: f64) -> Option<[f64; 2]> {
        let c = into(&self.turn, plus(way, plus(self.pos, o, -1.0), -near));
        let k = 1.0 / (-2.0 * c[2] * self.half);
        (c[2] < -1e-6).then(|| [c[0] * k, -c[1] * k])
    }

    /// Turned by the first three of `q` and moved by the next three, `scale` metres each, along its own axes; its lens longer by the last.
    fn by(&self, q: &[f64; 7], scale: f64) -> Cam {
        let go = turned(&self.turn, [q[3], q[4], q[5]]);
        Cam { pos: plus(self.pos, go, scale), turn: mul(&self.turn, &spin([q[0], q[1], q[2]])), half: self.half * (-q[6]).exp() }
    }

    /// What [`Cam::by`] makes this one of `from`.
    fn since(&self, from: &Cam, scale: f64) -> [f64; 7] {
        let ([a, b, c], go) = (spun(&mul(&flip(&from.turn), &self.turn)), into(&from.turn, plus(self.pos, from.pos, -1.0)));
        [a, b, c, go[0] / scale, go[1] / scale, go[2] / scale, (from.half / self.half).ln()]
    }
}

/// What is at the end of a ray.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    /// How many times as long as the ray.
    pub far: f64,
    /// The thing, by a number of the stage's own. None: it hangs on the camera and goes with it.
    pub thing: Option<usize>,
}

/// A scene that can be drawn from any camera, and the real pictures of its moments, both of one size.
pub trait Stage {
    /// The camera it has in a frame.
    fn cam(&self, frame: i32) -> Cam;
    fn real(&mut self, frame: i32) -> Result<Shown, String>;
    fn draw(&mut self, frame: i32, cam: &Cam) -> Result<Shown, String>;
    /// What lies `ways` from `o`. None: the sky.
    fn hits(&mut self, frame: i32, o: V3, ways: &[V3]) -> Vec<Option<Hit>>;
    /// Does anything hang on the camera?
    fn carries(&self) -> bool {
        false
    }
}

/// How well ours lies on the real picture: the share of the real outlines that meet, and how far a piece usually is off (parts of the width).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fits {
    pub meet: f32,
    pub miss: f32,
}

/// A thing that lies elsewhere when the camera is right.
#[derive(Clone, Copy, Debug)]
pub struct Off {
    pub thing: usize,
    /// How far ours is too far right and too low, parts of the width, and how many times too large.
    pub by: [f64; 2],
    pub large: f64,
    /// What brings it there without going nearer or further, metres in the world.
    pub go: V3,
}

/// How far a camera may go from where it is taken to be: a usual turn (radians), way (parts of how far things are) and lens (logarithm).
#[derive(Clone, Copy)]
struct Free {
    turn: f64,
    way: f64,
    lens: f64,
}

/// A piece of the real picture: where it is there and in ours, and how near it is there (1 over metres, 0 the sky).
struct Piece {
    real: [f64; 2],
    ours: [f64; 2],
    /// A straight outline: only what lies this way counts.
    across: Option<[f64; 2]>,
    way: V3,
    near: f64,
    sure: f64,
}

impl Piece {
    /// How far off it is when it lies `d` beside its place.
    fn off(&self, d: [f64; 2]) -> f64 {
        self.across.map_or(long(d), |c| (c[0] * d[0] + c[1] * d[1]).abs())
    }
}

fn long(d: [f64; 2]) -> f64 {
    d[0].hypot(d[1])
}

fn usual(v: &[Piece]) -> f32 {
    middle(v.iter().map(|p| p.off([p.real[0] - p.ours[0], p.real[1] - p.ours[1]]) as f32).collect()).unwrap_or(1.0)
}

/// What the outlines at these places belong to: what is in front of the other, so the nearest of five rays about each, `d` apart.
fn front(stage: &mut dyn Stage, frame: i32, cam: &Cam, places: &[[f32; 2]], d: f64) -> Vec<Option<Hit>> {
    let about = |p: &[f32; 2]| [[0.0, 0.0], [d, 0.0], [-d, 0.0], [0.0, d], [0.0, -d]].map(|a| cam.way([f64::from(p[0]) + a[0], f64::from(p[1]) + a[1]]));
    let ways: Vec<V3> = places.iter().flat_map(about).collect();
    stage.hits(frame, cam.pos, &ways).chunks(5).map(|h| h.iter().flatten().min_by(|a, b| a.far.total_cmp(&b.far)).copied()).collect()
}

/// How far the things in these pieces are.
fn deep(stage: &mut dyn Stage, frame: i32, cam: &Cam, same: Vec<Same>, wide: usize) -> Vec<Piece> {
    let places: Vec<[f32; 2]> = same.iter().flat_map(|s| s.on.iter().copied()).collect();
    let mut hits = front(stage, frame, cam, &places, 1.5 / wide as f64).into_iter();
    let mut out = vec![];
    for s in same {
        let front: Vec<Option<Hit>> = hits.by_ref().take(s.on.len()).collect();
        let own = front.iter().flatten().filter(|h| h.thing.is_none()).count();
        // what goes with the camera says nothing of where that is
        if 2 * own >= front.len() {
            continue;
        }
        let near = front.iter().filter(|h| h.is_none_or(|h| h.thing.is_some())).map(|h| h.map_or(0.0, |h| 1.0 / h.far.max(1e-3) as f32));
        let Some(near) = middle(near.collect()) else { continue };
        let ours = s.ours.map(f64::from);
        out.push(Piece { real: s.real.map(f64::from), ours, across: s.across.map(|c| c.map(f64::from)), way: cam.way(ours), near: f64::from(near), sure: f64::from(s.sure) });
    }
    out
}

/// Both without what hangs on the camera: it stays where it is in the picture, wherever the camera goes.
fn world(stage: &mut dyn Stage, frame: i32, cam: &Cam, high: f64, both: [&Outline; 2]) -> [Outline; 2] {
    const WIDE: usize = 120;
    let rows = (WIDE as f64 * high).ceil() as usize;
    let ways: Vec<V3> = (0..WIDE * rows).map(|i| cam.way([((i % WIDE) as f64 + 0.5) / WIDE as f64 - 0.5, (((i / WIDE) as f64 + 0.5) / rows as f64 - 0.5) * high])).collect();
    let own: Vec<bool> = stage.hits(frame, cam.pos, &ways).iter().map(|h| h.is_some_and(|h| h.thing.is_none())).collect();
    both.map(|o| o.without(&own, WIDE))
}

/// `m` turned around, by elimination; None: there is none.
fn inverse(mut m: [[f64; 7]; 7]) -> Option<[[f64; 7]; 7]> {
    let mut out: [[f64; 7]; 7] = std::array::from_fn(|i| std::array::from_fn(|k| f64::from(u8::from(i == k))));
    for c in 0..7 {
        let p = (c..7).max_by(|a, b| m[*a][c].abs().total_cmp(&m[*b][c].abs()))?;
        if m[p][c].abs() < 1e-12 {
            return None;
        }
        m.swap(c, p);
        out.swap(c, p);
        let k = 1.0 / m[c][c];
        (m[c], out[c]) = (m[c].map(|x| x * k), out[c].map(|x| x * k));
        let (own, one) = (m[c], out[c]);
        for r in (0..7).filter(|r| *r != c) {
            let k = m[r][c];
            (0..7).for_each(|i| (m[r][i], out[r][i]) = (m[r][i] - k * own[i], out[r][i] - k * one[i]));
        }
    }
    Some(out)
}

/// The camera that sees all these pieces, looked at from `at`, where the real one has them, not further from there than need be; and what
/// it may be off (two of its usual errors): degrees, metres, share of the lens.
fn solve(v: &[Piece], at: &Cam, free: Free, scale: f64) -> Option<(Cam, [f64; 3])> {
    let hold: [f64; 7] = [free.turn, free.turn, free.turn, free.way, free.way, free.way, free.lens].map(|s| 1.0 / (s * s));
    let misses = |c: &Cam| -> Vec<Option<[f64; 2]>> { v.iter().map(|p| c.sees(at.pos, p.way, p.near).map(|q| [q[0] - p.real[0], q[1] - p.real[1]])).collect() };
    let mut cam = *at;
    let mut inv = [[0.0; 7]; 7];
    for _ in 0..40 {
        let now = misses(&cam);
        let s = (1.5 * f64::from(middle(now.iter().zip(v).filter_map(|(d, p)| Some(p.off((*d)?) as f32)).collect())?)).clamp(0.0005, 0.3);
        const STEP: f64 = 1e-5;
        let near: [Vec<Option<[f64; 2]>>; 7] = std::array::from_fn(|k| misses(&cam.by(&std::array::from_fn(|i| if i == k { STEP } else { 0.0 }), scale)));
        let gone = cam.since(at, scale);
        let mut h = [[0.0; 7]; 7];
        (0..7).for_each(|k| h[k][k] = hold[k]);
        let mut g: [f64; 7] = std::array::from_fn(|k| hold[k] * gone[k]);
        for (i, r) in now.iter().enumerate() {
            let Some(r) = r else { continue };
            // what goes its own way counts little; and all of them say less than so many would alone: they lie over each other and share what
            // they get wrong (measured: 2.5 times the error)
            let w = v[i].sure.powi(2) / (1.0 + (v[i].off(*r) / (2.0 * s)).powi(2)).powi(2) / (6.0 * s * s);
            for e in v[i].across.as_ref().map_or(&[[1.0, 0.0], [0.0, 1.0]][..], std::slice::from_ref) {
                let along = |q: [f64; 2]| e[0] * q[0] + e[1] * q[1];
                let j: [f64; 7] = std::array::from_fn(|k| near[k][i].map_or(0.0, |n| (along(n) - along(*r)) / STEP));
                for a in 0..7 {
                    g[a] += w * j[a] * along(*r);
                    (0..7).for_each(|b| h[a][b] += w * j[a] * j[b]);
                }
            }
        }
        inv = inverse(h)?;
        let q: [f64; 7] = std::array::from_fn(|a| -(0..7).map(|b| inv[a][b] * g[b]).sum::<f64>());
        // no more at once than what the numbers hold for
        let most = |r: std::ops::Range<usize>, m: f64| q[r].iter().map(|x| x * x).sum::<f64>().sqrt() / m;
        let k = 1.0 / most(0..3, 0.15).max(most(3..6, 0.3)).max(most(6..7, 0.2)).max(1.0);
        cam = cam.by(&q.map(|x| x * k), scale);
        if q.iter().all(|x| x.abs() < 1e-7) {
            break;
        }
    }
    let off = |r: std::ops::Range<usize>| 2.0 * r.map(|k| inv[k][k]).sum::<f64>().max(0.0).sqrt();
    Some((cam, [off(0..3).to_degrees(), off(3..6) * scale, off(6..7)]))
}

/// The best camera for one moment, and what it was worked out of.
struct Stood {
    cam: Cam,
    /// As it was at the start, and as it is.
    first: Fits,
    fits: Fits,
    sure: [f64; 3],
    real: Outline,
    ours: Outline,
    /// The clock stopped it, not a good fit.
    late: bool,
}

/// Brings the camera of `frame` there, from `start`. As good as `enough` needs nothing. None: the two pictures have too little in common.
fn stand(stage: &mut dyn Stage, frame: i32, start: &Cam, free: Free, far: bool, enough: Fits, until: Instant) -> Result<Option<Stood>, String> {
    let shown = stage.real(frame)?;
    let (wide, high, seen) = (shown.w, shown.h as f64 / shown.w as f64, Outline::of(&shown));
    let (mut cam, mut reach) = (*start, if far { None } else { Some(0.05) });
    let mut best: Option<Stood> = None;
    let mut first = None;
    let mut worse = 0;
    let mut last: Option<[f64; 7]> = None;
    // where it goes instead when a longer step was no better
    let mut plain: Option<(Cam, Option<f32>)> = None;
    for _ in 0..14 {
        let begin = Instant::now();
        let ours = Outline::of(&stage.draw(frame, &cam)?);
        let [real, ours] = if stage.carries() { world(stage, frame, &cam, high, [&seen, &ours]) } else { [seen.clone(), ours] };
        let mut same = real.same(&ours, reach);
        if same.len() < 8 && reach.is_some() && best.is_none() {
            same = real.same(&ours, None);
        }
        let v = deep(stage, frame, &cam, same, wide);
        // each place says two numbers of the camera, each straight outline one
        if v.iter().map(|p| if p.across.is_some() { 1 } else { 2 }).sum::<usize>() < 16 {
            break;
        }
        let fits = Fits { meet: real.met(&ours), miss: usual(&v) };
        let first = *first.get_or_insert(fits);
        let scale = middle(v.iter().filter(|p| p.near > 0.0).map(|p| (1.0 / p.near) as f32).collect()).map_or(1.0, f64::from);
        // a far start is not held by where it was
        let free = if far && reach.is_none() { Free { turn: 0.5, way: if free.lens < 1e-3 { 0.6 } else { 0.15 }, lens: 3.5 * free.lens } } else { free };
        let Some((next, sure)) = solve(&v, &cam, free, scale) else { break };
        let long = plain.take();
        if best.as_ref().is_none_or(|b| fits.meet > b.fits.meet + 0.004 || fits.meet > b.fits.meet - 0.004 && fits.miss < 0.9 * b.fits.miss) {
            best = Some(Stood { cam, first, fits, sure, ours, real, late: false });
            worse = 0;
        } else if let Some(p) = long.filter(|_| Instant::now() + begin.elapsed() < until) {
            (cam, reach) = p;
            continue;
        } else {
            worse += 1;
        }
        let goes = |next: &Cam| middle(v.iter().filter_map(|p| next.sees(cam.pos, p.way, p.near).map(|q| p.off([q[0] - p.ours[0], q[1] - p.ours[1]]) as f32)).collect()).unwrap_or(0.0);
        // steps that go on the same way, each a little shorter: the rest of them at once
        let step = next.since(&cam, scale);
        let dot = |a: &[f64; 7], b: &[f64; 7]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        let same = last.filter(|l| dot(l, &step) > 0.9 * (dot(l, l) * dot(&step, &step)).sqrt());
        let longer = same.map(|l| (dot(&step, &step) / dot(&l, &l)).sqrt()).filter(|r| (0.3..1.0).contains(r)).map(|r| cam.by(&step.map(|x| x * (1.0 / (1.0 - r)).min(3.0)), scale));
        last = (reach.is_some() && longer.is_none()).then_some(step);
        let (goes, plainly) = (goes(longer.as_ref().unwrap_or(&next)), goes(&next));
        let fine = fits == first && fits.miss <= enough.miss && fits.meet >= enough.meet;
        // the last look is at the picture in its own size
        let done = goes < 0.0003 && reach.is_some_and(|r| r < 0.02) || worse == if far { 2 } else { 1 } || fine;
        if done || Instant::now() + begin.elapsed() > until {
            if let Some(b) = best.as_mut() {
                b.late = !done;
            }
            break;
        }
        // a finer look only sees what is near
        let near = |goes: f32| Some(if goes > 0.02 { 0.05 } else if goes > 0.006 { 0.025 } else { 0.0125 });
        plain = longer.map(|_| (next, near(plainly.max(2.0 * fits.miss))));
        reach = near(goes.max(2.0 * fits.miss));
        cam = longer.unwrap_or(next);
    }
    Ok(best)
}

/// The things of ours that lie elsewhere or have another size in the real picture, the farthest off first: each by its own outlines.
fn elsewhere(stage: &mut dyn Stage, frame: i32, s: &Stood, wide: usize) -> Vec<Off> {
    let places = s.ours.strong();
    let hits = front(stage, frame, &s.cam, &places, 2.0 / wide as f64);
    let mut by: HashMap<usize, (Vec<[f32; 2]>, Vec<f32>)> = HashMap::new();
    for (p, h) in places.iter().zip(hits) {
        if let Some((thing, h)) = h.and_then(|h| Some((h.thing?, h))) {
            let own = by.entry(thing).or_default();
            own.0.push(*p);
            own.1.push(h.far as f32);
        }
    }
    let mut out: Vec<Off> = by
        .into_par_iter()
        .filter_map(|(thing, (places, far))| {
            // too little of it is seen to know it again
            let m = (places.len() >= 100).then(|| s.real.part(&s.ours, &places)).flatten()?;
            let (by, large) = (m.by.map(f64::from), f64::from(m.large));
            let shows = long(by) >= 0.01 || (large - 1.0).abs() >= 0.07;
            if !shows || m.sure[1] < m.sure[0] + 0.15 {
                return None;
            }
            let far = 2.0 * s.cam.half * f64::from(middle(far)?);
            Some(Off { thing, by, large, go: turned(&s.cam.turn, [-by[0] * far, by[1] * far, 0.0]) })
        })
        .collect();
    let how = |o: &Off| long(o.by) + 0.1 * (o.large - 1.0).abs();
    out.sort_by(|a, b| how(b).total_cmp(&how(a)));
    out
}

/// From the camera ours had to the right one: a turn in the world, metres, and how many times as wide its picture is.
#[derive(Clone, Copy)]
struct Fix {
    turn: V3,
    go: V3,
    wide: f64,
}

impl Fix {
    fn of(was: &Cam, is: &Cam) -> Fix {
        Fix { turn: spun(&mul(&is.turn, &flip(&was.turn))), go: plus(is.pos, was.pos, -1.0), wide: is.half / was.half }
    }

    fn on(&self, was: &Cam) -> Cam {
        Cam { pos: plus(was.pos, self.go, 1.0), turn: mul(&spin(self.turn), &was.turn), half: was.half * self.wide }
    }

    /// Straight between those that are known, and as the nearest one beyond them.
    fn at(all: &BTreeMap<i32, Fix>, frame: i32) -> Option<Fix> {
        let (a, b) = (all.range(..=frame).next_back(), all.range(frame..).next());
        let ((fa, a), (fb, b)) = (a.or(b)?, b.or(a)?);
        let t = if fa == fb { 0.0 } else { f64::from(frame - fa) / f64::from(fb - fa) };
        let mix = |a: V3, b: V3| [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t);
        Some(Fix { turn: mix(a.turn, b.turn), go: mix(a.go, b.go), wide: a.wide + (b.wide - a.wide) * t })
    }
}

/// What [`follow`] found.
pub struct Found {
    /// The camera in every frame.
    pub cams: Vec<(i32, Cam)>,
    /// At the first moment: as it was, and as it is.
    pub was: Fits,
    pub now: Fits,
    /// What it may be off there: degrees, metres, share of the lens.
    pub sure: [f64; 3],
    /// It stays where it stood: what is seen does not say it stood elsewhere.
    pub held: bool,
    /// The other moments: with only the first moment's correction or what lay between known ones, and as they are.
    pub others: Vec<(i32, Fits, Fits)>,
    /// Moments that showed too little in common.
    pub lost: Vec<i32>,
    pub off: Vec<Off>,
    /// The time was over before every moment was right.
    pub late: bool,
}

/// Why there is no camera when the clock stopped the search, not the pictures.
pub const OVER: &str = "the time was over before the two pictures lay on each other";

/// Most moments of a shot that are looked at.
const MOMENTS: usize = 100;

/// What lies this near, as a share of the width, is right: about a pixel.
const FINE: f32 = 0.0006;

/// Brings the camera of these frames to where the real one was: first at `key`, then at both ends, then between them where it is still off.
/// `hold`: its lens is known.
pub fn follow(stage: &mut dyn Stage, frames: std::ops::RangeInclusive<i32>, key: i32, hold: bool, until: Instant, say: &(dyn Fn(&str) + Sync)) -> Result<Found, String> {
    let (a, z) = (*frames.start(), *frames.end());
    let lens = if hold { 1e-6 } else { 0.2 };
    let start = stage.cam(key);
    let wide = stage.real(key)?.w;
    // what agreed only by chance leaves the pieces far beside each other or the camera anywhere, and moved a little its outlines meet as well
    let look = |stage: &mut dyn Stage, from: &Cam| stand(stage, key, from, Free { turn: 0.15, way: 0.12, lens }, true, Fits { meet: 1.0, miss: 0.0 }, until);
    let right = |s: &Stood| s.fits.miss < 0.015 && s.sure[0] < 30.0 && s.real.sense(&s.ours) > 0.1;
    let one = look(stage, &start)?;
    let was = one.as_ref().map(|s| s.first);
    let mut slow = one.as_ref().is_some_and(|s| s.late);
    let much = |a: &Fits, b: &Fits| a.meet > b.meet + 0.03 || a.meet > b.meet - 0.004 && a.miss < 0.6 * b.miss;
    let mut one = one.filter(right);
    if one.as_ref().is_none_or(|s| s.fits.meet < 0.8 && s.first.miss > 0.05) {
        // with twice as much in view what the real one shows is more likely in it
        let wider = if hold {
            let grid: Vec<[f32; 2]> = (0..9).map(|i| [(i % 3) as f32 * 0.25 - 0.25, (i / 3) as f32 * 0.14 - 0.14]).collect();
            let far = middle(front(stage, key, &start, &grid, 0.0).iter().flatten().map(|h| h.far as f32).collect()).unwrap_or(5.0);
            Cam { pos: plus(start.pos, start.way([0.0; 2]), -f64::from(far)), ..start }
        } else {
            Cam { half: 2.0 * start.half, ..start }
        };
        let two = look(stage, &wider)?;
        slow |= two.as_ref().is_some_and(|s| s.late);
        let two = two.filter(right).filter(|t| one.as_ref().is_none_or(|s| much(&t.fits, &s.fits)));
        one = two.map(|s| Stood { first: was.unwrap_or(s.first), ..s }).or(one);
    }
    let mut one = one.ok_or(if slow { OVER } else { "the two pictures have too little in common" })?;
    let mut held = false;
    // what is far away says little of where it stood: another place, or another way there, only if it is surely another
    let gone = |a: &Cam, b: &Cam| plus(a.pos, b.pos, -1.0).iter().map(|x| x * x).sum::<f64>().sqrt();
    if one.first.miss <= FINE && one.fits.meet < one.first.meet + 0.02 {
        // it stood right
        (one.cam, one.fits) = (start, one.first);
    } else if gone(&one.cam, &start) < one.sure[1] {
        let there = stand(stage, key, &Cam { pos: start.pos, ..one.cam }, Free { turn: 0.1, way: 1e-4, lens }, false, Fits { meet: 1.0, miss: 0.0 }, until)?;
        if let Some(s) = there.filter(right).filter(|s| !much(&one.fits, &s.fits)) {
            (one, held) = (Stood { cam: Cam { pos: start.pos, ..s.cam }, first: one.first, sure: one.sure, ..s }, true);
        }
    }
    let off = elsewhere(stage, key, &one, wide);
    let mut known = BTreeMap::from([(key, Fix::of(&start, &one.cam))]);
    // most pieces may lie far down the street and say nothing of a step to the side: the few that are near only show in the share that meets
    let enough = Fits { meet: one.fits.meet - 0.05, miss: (1.5 * one.fits.miss).clamp(FINE, 0.004) };
    let (mut others, mut lost, mut late) = (vec![], vec![], false);
    // it only turns, or goes and zooms as ours does, until a moment is seen where that cannot be: what is far away looks nearly the same
    // when the camera turns and when it steps aside, and so does a zoom and a step ahead
    let (mut goes, mut zooms, mut tries) = (false, false, 0);
    let free = |goes: bool, zooms: bool| Free { turn: 0.1, way: if goes { 0.05 } else { 1e-4 }, lens: if zooms { 0.1 } else { 1e-6 } };
    let good = |s: &Fits| s.meet >= enough.meet && s.miss <= enough.miss;
    // stretches with a known moment at one end at least; the first two only have their far end looked at
    let mut todo: Vec<(i32, i32, i32)> = [(a, key, a), (key, z, z)].into_iter().filter(|s| s.1 > s.0).collect();
    while let Some(i) = (0..todo.len()).max_by_key(|i| (todo[*i].2 == todo[*i].0 || todo[*i].2 == todo[*i].1, todo[*i].1 - todo[*i].0)) {
        let (from, to, at) = todo.swap_remove(i);
        if Instant::now() > until || others.len() + 2 > MOMENTS {
            late = true;
            break;
        }
        say(&format!("frame {at}"));
        let fix = Fix::at(&known, at).ok_or("no moment is known")?;
        let guess = fix.on(&stage.cam(at));
        let end = at == from || at == to;
        let halves = |from: i32, to: i32| (to - from >= 2).then_some((from, to, from.midpoint(to)));
        let mut got = stand(stage, at, &guess, free(goes, zooms), false, enough, until)?;
        if tries < 3 && !got.as_ref().is_some_and(|s| good(&s.fits)) {
            let was = (goes, zooms);
            for more in [(true, was.1), (was.0, !hold), (true, !hold)] {
                // both at once only when neither alone will do
                if more == was || more == (goes, zooms) || more == (true, true) && got.as_ref().is_some_and(|s| good(&s.fits)) {
                    continue;
                }
                let other = stand(stage, at, &guess, free(more.0, more.1), false, enough, until)?;
                let surely = |o: &Stood| (more.0 == was.0 || gone(&o.cam, &guess) > o.sure[1]) && (more.1 == was.1 || (o.cam.half / guess.half).ln().abs() > o.sure[2]);
                if other.as_ref().is_some_and(|o| surely(o) && got.as_ref().is_none_or(|s| much(&o.fits, &s.fits))) {
                    (got, goes, zooms, tries) = (other, more.0, more.1, 0);
                }
            }
        }
        // too much has changed since the moment that is known: one that is nearer to it first
        if end && to - from >= 6 && got.as_ref().is_none_or(|s| s.fits.meet < enough.meet - 0.1) {
            let mid = from.midpoint(to);
            todo.push(if at == to { (from, mid, mid) } else { (mid, to, mid) });
            lost.push(at);
            continue;
        }
        match got {
            None => lost.push(at),
            Some(mut s) => {
                if !goes {
                    s.cam.pos = guess.pos;
                }
                if !zooms {
                    s.cam.half = guess.half;
                }
                tries += usize::from(!good(&s.fits));
                // a closer look that brings no more of them together says it was right
                let right = s.cam == guess || s.first.miss <= enough.miss && s.fits.meet < s.first.meet + 0.02;
                others.push((at, s.first, if right { s.first } else { s.fits }));
                // a right one is held too, so that what is found later on one side of it does not move it
                known.insert(at, if right { fix } else { Fix::of(&stage.cam(at), &s.cam) });
                if end {
                    todo.extend(halves(from, to));
                    // from here a lost one may be found
                    let next = if at == to { lost.iter().filter(|l| **l > at).min() } else { lost.iter().filter(|l| **l < at).max() }.copied();
                    if let Some(l) = next {
                        lost.retain(|x| *x != l);
                        todo.push(if l > at { (at, l, l) } else { (l, at, l) });
                    }
                } else if !right {
                    todo.extend(halves(from, at).into_iter().chain(halves(at, to)));
                }
            }
        }
    }
    let cams = frames.filter_map(|f| Some((f, Fix::at(&known, f)?.on(&stage.cam(f))))).collect();
    Ok(Found { cams, was: one.first, now: one.fits, sure: one.sure, held, others, lost, off, late })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Boxes with patches of many greys on a ground of patches.
    struct Yard {
        /// Middle and half size.
        things: Vec<(V3, V3)>,
        /// This one stands elsewhere in the real yard.
        moved: Option<(usize, V3)>,
        real: fn(i32) -> Cam,
        ours: fn(i32) -> Cam,
        drawn: usize,
    }

    const W: usize = 960;
    const H: usize = 540;

    fn grey(p: V3, cell: f64, seed: u64, far: f64) -> f64 {
        let c = p.map(|x| (x / cell + 1e-6).floor() as i64 as u64);
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ c[0].wrapping_mul(0xbf58_476d_1ce4_e5b9) ^ c[1].wrapping_mul(0x94d0_49bb_1331_11eb) ^ c[2].wrapping_mul(0xd6e8_feb8_6659_fd93);
        x = (x ^ (x >> 31)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 29;
        // far away the patches run into each other
        let k = (1.0 - far / (cell * 150.0)).clamp(0.0, 1.0);
        110.0 + 150.0 * k * ((x % 1000) as f64 / 1000.0 - 0.5)
    }

    impl Yard {
        fn new(real: fn(i32) -> Cam, ours: fn(i32) -> Cam) -> Yard {
            let mut x = 77u32;
            let mut r = || {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                f64::from(x >> 8) / 16_777_216.0
            };
            let things = (0..16)
                .map(|i| {
                    let (y, h) = (3.0 + f64::from(i) * 0.8, 0.3 + 1.1 * r());
                    ([(r() - 0.5) * (y * 1.3 + 1.0), y, h], [0.25 + 0.3 * r(), 0.25 + 0.3 * r(), h])
                })
                .collect();
            Yard { things, moved: None, real, ours, drawn: 0 }
        }

        /// What a ray from `o` meets: how many times its length, and which thing; the ground is the one after the last.
        fn meets(&self, o: V3, way: V3, real: bool) -> Option<(f64, usize)> {
            let mut best = (way[2] < -1e-9).then(|| (-o[2] / way[2], self.things.len()));
            for (i, (c, s)) in self.things.iter().enumerate() {
                let c = self.moved.filter(|m| real && m.0 == i).map_or(*c, |m| plus(*c, m.1, 1.0));
                let (mut a, mut b) = (0.0f64, f64::MAX);
                for k in 0..3 {
                    let (p, q) = ((c[k] - s[k] - o[k]) / way[k], (c[k] + s[k] - o[k]) / way[k]);
                    (a, b) = (a.max(p.min(q)), b.min(p.max(q)));
                }
                if a < b && a > 1e-6 && best.is_none_or(|x| a < x.0) {
                    best = Some((a, i));
                }
            }
            best.filter(|b| b.0 < 200.0)
        }

        fn picture(&self, cam: &Cam, real: bool) -> Shown {
            let px = (0..W * H).into_par_iter().map(|i| {
                let p = [((i % W) as f64 - (W - 1) as f64 / 2.0) / W as f64, ((i / W) as f64 - (H - 1) as f64 / 2.0) / W as f64];
                let way = cam.way(p);
                let v = self.meets(cam.pos, way, real).map_or(200.0, |(far, i)| {
                    let mut at = plus(cam.pos, way, far);
                    if let Some(m) = self.moved.filter(|m| real && m.0 == i) {
                        at = plus(at, m.1, -1.0);
                    }
                    grey(at, if i == self.things.len() { 0.9 } else { 0.17 }, i as u64 + 1, far)
                });
                [if real { v } else { v * 0.7 + 20.0 } as u8; 3]
            });
            Shown { w: W, h: H, px: px.collect() }
        }
    }

    impl Stage for Yard {
        fn cam(&self, frame: i32) -> Cam {
            (self.ours)(frame)
        }
        fn real(&mut self, frame: i32) -> Result<Shown, String> {
            Ok(self.picture(&(self.real)(frame), true))
        }
        fn draw(&mut self, _: i32, cam: &Cam) -> Result<Shown, String> {
            self.drawn += 1;
            Ok(self.picture(cam, false))
        }
        fn hits(&mut self, _: i32, o: V3, ways: &[V3]) -> Vec<Option<Hit>> {
            ways.iter().map(|w| self.meets(o, *w, false).map(|(far, i)| Hit { far, thing: Some(i) })).collect()
        }
    }

    /// Level, looking along +y, then turned: right, up and clockwise in degrees.
    fn cam(pos: V3, turn: V3, lens: f64) -> Cam {
        let level: M3 = [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]];
        let [y, x, z] = turn.map(f64::to_radians);
        Cam { pos, turn: mul(&mul(&mul(&level, &spin([0.0, -y, 0.0])), &spin([x, 0.0, 0.0])), &spin([0.0, 0.0, -z])), half: 18.0 / lens }
    }

    fn apart(a: &Cam, b: &Cam) -> (f64, f64, f64) {
        let turn = spun(&mul(&flip(&a.turn), &b.turn));
        (turn.iter().map(|x| x * x).sum::<f64>().sqrt().to_degrees(), plus(a.pos, b.pos, -1.0).iter().map(|x| x * x).sum::<f64>().sqrt(), b.half / a.half - 1.0)
    }

    /// The most that a camera shows a thing of the yard beside its real place, parts of the width.
    fn beside(yard: &Yard, a: &Cam, b: &Cam) -> f64 {
        let see = |c: &Cam, p: V3| c.sees(c.pos, plus(p, c.pos, -1.0), 1.0).filter(|q| q[0].abs() < 0.5 && q[1].abs() < 0.28);
        yard.things.iter().filter_map(|t| { let (p, q) = (see(a, t.0)?, see(b, t.0)?); Some(long([p[0] - q[0], p[1] - q[1]])) }).fold(0.0, f64::max)
    }

    fn soon() -> Instant {
        // the tests ask how well it finds, not how fast: a slow or busy machine gets there too
        Instant::now() + Duration::from_secs(1800)
    }

    #[test]
    fn turns_ways_and_lenses_are_undone() {
        let from = cam([1.0, -2.0, 1.5], [10.0, -4.0, 2.0], 35.0);
        let q = [0.03, -0.05, 0.02, 0.1, -0.2, 0.05, 0.1];
        let back = from.by(&q, 6.0).since(&from, 6.0);
        assert!(back.iter().zip(q).all(|(a, b)| (a - b).abs() < 1e-9), "{back:?}");
        let to = from.by(&q, 6.0);
        let (deg, metres, lens) = apart(&Fix::of(&from, &to).on(&from), &to);
        assert!(deg < 1e-9 && metres < 1e-9 && lens.abs() < 1e-12);
        // what lies on a ray is seen where the ray was cast
        let p = from.sees(from.pos, from.way([0.2, -0.1]), 0.25).unwrap();
        assert!((p[0] - 0.2).abs() < 1e-12 && (p[1] + 0.1).abs() < 1e-12);
    }

    #[test]
    fn a_camera_that_stands_beside_turned_with_another_lens_comes_to_the_real_one() {
        let real = |_| cam([0.3, -1.0, 1.6], [2.0, -5.0, 0.5], 32.0);
        let ours = |_| cam([0.0, -1.35, 1.5], [0.0, -3.0, 0.0], 35.0);
        let mut yard = Yard::new(real, ours);
        let f = follow(&mut yard, 0..=0, 0, false, soon(), &|_| {}).unwrap();
        let (deg, metres, lens) = apart(&real(0), &f.cams[0].1);
        println!("was {:?}, now {:?}, off {deg:.3} degrees {metres:.3} m lens {:.2}%, said {:?}, {} pictures", f.was, f.now, lens * 100.0, f.sure, yard.drawn);
        assert!(f.was.miss > 0.05 && f.was.meet < 0.7 && f.now.meet > 0.97 && f.now.miss < 0.001, "{:?} {:?}", f.was, f.now);
        assert!(deg < 0.25 && metres < 0.06 && lens.abs() < 0.015, "{deg} degrees, {metres} m, lens {lens}");
        assert!(f.off.is_empty(), "{:?}", f.off);
        // a lens that is known stays
        let f = follow(&mut yard, 0..=0, 0, true, soon(), &|_| {}).unwrap();
        assert!((f.cams[0].1.half / ours(0).half - 1.0).abs() < 1e-3);
    }

    #[test]
    fn a_search_that_the_clock_stops_does_not_blame_the_pictures() {
        let real = |_| cam([0.3, -1.0, 1.6], [2.0, -5.0, 0.5], 32.0);
        let ours = |_| cam([0.0, -1.35, 1.5], [0.0, -3.0, 0.0], 35.0);
        let said = follow(&mut Yard::new(real, ours), 0..=0, 0, false, Instant::now(), &|_| {}).map(|_| ());
        assert_eq!(said, Err(OVER.to_string()));
    }

    #[test]
    fn a_thing_at_another_place_does_not_pull_the_camera_and_is_told() {
        let real = |_| cam([0.3, -1.0, 1.6], [2.0, -5.0, 0.0], 32.0);
        let ours = |_| cam([0.1, -1.2, 1.5], [0.5, -4.0, 0.0], 33.0);
        let mut yard = Yard::new(real, ours);
        // of the boxes that are not cut off, the one that shows most of itself
        let see = |x: i32, y: i32| yard.meets(ours(0).pos, ours(0).way([f64::from(x) / 100.0, f64::from(y) / 100.0]), false).map_or(99, |h| h.1);
        let edge: Vec<usize> = (-50..=50).flat_map(|x| [see(x, -28), see(x, 28)]).chain((-28..=28).flat_map(|y| [see(-50, y), see(50, y)])).collect();
        let shows = |i: usize| (-50..=50).flat_map(|x| (-28..=28).map(move |y| (x, y))).filter(|p| see(p.0, p.1) == i).count();
        let all: Vec<(usize, usize)> = (0..16).filter(|i| !edge.contains(i)).map(|i| (shows(i), i)).collect();
        let (most, one) = *all.iter().max().unwrap();
        let far = yard.things[one].0[1] + 1.2;
        println!("{all:?}: box {one}, {most} of 5757 places, {far:.1} m away");
        yard.moved = Some((one, [0.05 * far, 0.0, 0.0]));
        let f = follow(&mut yard, 0..=0, 0, false, soon(), &|_| {}).unwrap();
        let (deg, metres, _) = apart(&real(0), &f.cams[0].1);
        println!("{deg:.3} degrees {metres:.3} m, {:?}", f.off);
        assert!(deg < 0.4 && metres < 0.1, "{deg} degrees, {metres} m");
        assert!(f.off.len() == 1 && f.off[0].thing == one, "only the box that was moved: {:?}", f.off);
        let go = f.off[0].go;
        assert!((go[0] / far - 0.05).abs() < 0.01 && go[1].abs() < 0.02 * far && go[2].abs() < 0.01 * far, "{go:?}");
    }

    #[test]
    fn a_camera_that_goes_and_shakes_is_followed_and_one_that_stands_costs_five_pictures() {
        // 1.4 m to the right in 48 frames, looking back at the middle, with a hand that sways
        let real = |f: i32| {
            let t = f64::from(f) / 48.0;
            cam([-0.7 + 1.4 * t, -1.0, 1.6 + 0.03 * (t * 9.0).sin()], [6.0 - 12.0 * t + 0.5 * (t * 14.0).sin(), -5.0, 0.0], 32.0)
        };
        let ours = |_| cam([0.1, -1.2, 1.5], [0.5, -4.0, 0.0], 33.0);
        let mut yard = Yard::new(real, ours);
        let f = follow(&mut yard, 0..=48, 25, false, soon(), &|_| {}).unwrap();
        let worst = f.cams.iter().map(|(i, c)| beside(&yard, &real(*i), c)).fold(0.0, f64::max);
        println!("{} moments, {} pictures, worst {:.3}% of the width", f.others.len(), yard.drawn, worst * 100.0);
        assert!(!f.late && f.lost.is_empty() && f.cams.len() == 49 && worst < 0.008, "{worst}");
        let still = |_| cam([0.3, -1.0, 1.6], [2.0, -5.0, 0.0], 32.0);
        let mut yard = Yard::new(still, ours);
        let f = follow(&mut yard, 0..=48, 25, false, soon(), &|_| {}).unwrap();
        assert!(f.others.len() == 4 && f.cams.iter().all(|c| c.1 == f.cams[0].1), "{} moments", f.others.len());
    }

    #[test]
    fn a_zoom_is_no_step_ahead() {
        // from 32 to 45 mm while it pans a little; and 1.6 m ahead with the lens as it is
        let zoom = |f: i32| cam([0.3, -1.0, 1.6], [2.0 + f64::from(f) / 24.0, -5.0, 0.0], 32.0 + 13.0 * f64::from(f) / 48.0);
        let step = |f: i32| cam([0.3, -1.0 + 1.6 * f64::from(f) / 48.0, 1.6], [2.0, -5.0, 0.0], 32.0);
        let ours = |_| cam([0.1, -1.2, 1.5], [0.5, -4.0, 0.0], 33.0);
        for real in [zoom as fn(i32) -> Cam, step] {
            let mut yard = Yard::new(real, ours);
            let f = follow(&mut yard, 0..=48, 20, false, soon(), &|_| {}).unwrap();
            let worst = f.cams.iter().map(|(i, c)| beside(&yard, &real(*i), c)).fold(0.0, f64::max);
            let off = [0, 48].map(|i| apart(&real(i), &f.cams[i as usize].1));
            println!("{} moments, {} pictures, worst {:.3}% of the width, ends off (degrees, metres, lens) {off:.3?}", f.others.len(), yard.drawn, worst * 100.0);
            assert!(worst < 0.008 && off.iter().all(|o| o.0 < 0.5 && o.1 < 0.15 && o.2.abs() < 0.02), "{worst} {off:?}");
        }
    }
}

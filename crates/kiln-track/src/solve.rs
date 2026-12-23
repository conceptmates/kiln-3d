//! From followed points to cameras: is there depth at all, the first views, all frames, and the reasons to refuse.

use crate::ba::{self, Cam, Free, Lens, Obs, World};
use crate::klt::Track;
use crate::Error;
use nalgebra::{Matrix3, SMatrix, SVector, Vector2, Vector3};

/// Points a frame needs to be placed by.
const NEED: usize = 12;
/// Frames solved all together; in longer clips the ones between are placed one by one.
const TOGETHER: usize = 100;
/// Lenses tried first: focal length in parts of the longer side (20 to 95 mm).
const TRY: [f64; 6] = [0.55, 0.75, 1.0, 1.35, 1.85, 2.6];

/// A solved clip.
#[derive(Clone, Debug)]
pub struct Solved {
    /// One for each frame.
    pub cams: Vec<Cam>,
    /// Point and its track.
    pub pts: Vec<(Vector3<f64>, usize)>,
    pub lens: Lens,
    /// Error of the points: mean and median, pixels of the followed size.
    pub mean: f64,
    pub median: f64,
    /// The focal length may be off by this part.
    pub lens_off: f64,
    /// Median of the widest angle the points are seen under, degrees.
    pub angle: f64,
}

struct Job {
    w: f64,
    h: f64,
    frames: usize,
    tracks: Vec<Track>,
    cams: Vec<Option<Cam>>,
    pts: Vec<Option<Vector3<f64>>>,
    dead: Vec<bool>,
    lens: Lens,
    fixed: bool,
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// Small random numbers, the same every time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

impl Job {
    /// Place of track `t` in frame `f`, pixels from the middle.
    fn at(&self, t: usize, f: usize) -> Option<Vector2<f64>> {
        let p = self.tracks[t].get(f)?;
        (p[0].is_finite() && !self.dead[t]).then(|| Vector2::new(p[0] - self.w * 0.5, p[1] - self.h * 0.5))
    }

    fn shared(&self, a: usize, b: usize) -> Vec<(usize, Vector2<f64>, Vector2<f64>)> {
        (0..self.tracks.len()).filter_map(|t| Some((t, self.at(t, a)?, self.at(t, b)?))).collect()
    }

    /// Frames to solve first: a new one when the picture has moved on a little.
    fn keys(&self) -> Vec<usize> {
        let mut v = vec![0];
        for f in 1..self.frames {
            let last = v[v.len() - 1];
            let far = median(self.shared(last, f).iter().map(|(_, a, b)| (a - b).norm()).collect());
            if far > 0.02 * self.w.max(self.h) || f - last >= 10 || f + 1 == self.frames {
                v.push(f);
            }
        }
        while v.len() > 80 {
            let last = v[v.len() - 1];
            v = v.into_iter().step_by(2).collect();
            if v[v.len() - 1] != last {
                v.push(last);
            }
        }
        v
    }

    /// Median error of a camera that only turns from `a` to `b`: what is left is depth.
    fn depth(&self, a: usize, b: usize, lens: &Lens) -> (usize, f64) {
        let s = self.shared(a, b);
        let rays: Vec<_> = s.iter().map(|(_, p, q)| (lens.ray(*p).normalize(), *q)).collect();
        let mut c = Cam::still();
        (s.len(), ba::place(&mut c, lens, &rays, false))
    }

    fn world(&self, frames: &[usize]) -> (World, Vec<Obs>, Vec<usize>) {
        let (mut obs, mut ids, mut pts) = (vec![], vec![], vec![]);
        for t in 0..self.tracks.len() {
            let Some(x) = self.pts[t] else { continue };
            let seen: Vec<_> = frames.iter().enumerate().filter_map(|(c, f)| Some((c, self.at(t, *f)?))).collect();
            if seen.len() < 2 {
                continue;
            }
            obs.extend(seen.into_iter().map(|(cam, at)| Obs { cam, pt: pts.len(), at }));
            pts.push(x);
            ids.push(t);
        }
        let cams = frames.iter().map(|f| self.cams[*f].unwrap_or(Cam::still())).collect();
        (World { cams, pts, lens: self.lens }, obs, ids)
    }

    fn adjust(&mut self, frames: &[usize], free: Free) -> f64 {
        let (mut w, obs, ids) = self.world(frames);
        let c = ba::adjust(&mut w, &obs, Free { f: free.f && !self.fixed, ..free });
        for (f, c) in frames.iter().zip(&w.cams) {
            self.cams[*f] = Some(*c);
        }
        for (t, x) in ids.into_iter().zip(w.pts) {
            self.pts[t] = Some(x);
        }
        self.lens = w.lens;
        c
    }

    fn posed(&self) -> Vec<usize> {
        (0..self.frames).filter(|f| self.cams[*f].is_some()).collect()
    }

    /// Errors of all sightings in placed frames: track, frame, pixels.
    fn errors(&self) -> Vec<(usize, usize, f64)> {
        let mut v = vec![];
        for t in 0..self.tracks.len() {
            let Some(x) = self.pts[t] else { continue };
            let s = self.tracks[t].start;
            for f in s..s + self.tracks[t].at.len() {
                let (Some(c), Some(at)) = (self.cams[f], self.at(t, f)) else { continue };
                v.push((t, f, self.lens.show(c.r * x + c.t).map_or(1e3, |p| (p - at).norm())));
            }
        }
        v
    }

    /// New points from the placed frames `frames`.
    fn points(&mut self, frames: &[usize], again: bool) {
        for t in 0..self.tracks.len() {
            if self.dead[t] || (self.pts[t].is_some() && !again) {
                continue;
            }
            let rays: Vec<_> =
                frames.iter().filter_map(|f| Some((self.cams[*f]?, self.lens.ray(self.at(t, *f)?), *f))).collect();
            let r: Vec<_> = rays.iter().map(|r| (r.0, r.1)).collect();
            let Some((x, wide)) = (r.len() >= 2).then(|| ba::meet(&r)).flatten() else { continue };
            let off = rays.iter().map(|(c, _, f)| {
                let (p, at) = (self.lens.show(c.r * x + c.t), self.at(t, *f));
                p.zip(at).map_or(1e3, |(p, at)| (p - at).norm())
            });
            if wide > 0.012 && off.fold(0.0, f64::max) < 5.0 {
                self.pts[t] = Some(x);
            }
        }
    }

    /// Drop what does not fit; returns how much that was.
    fn prune(&mut self) -> usize {
        let e = self.errors();
        let limit = (4.0 * median(e.iter().map(|x| x.2).collect())).clamp(1.0, 6.0);
        let mut n = 0;
        let mut i = 0;
        while i < e.len() {
            let t = e[i].0;
            let j = i + e[i..].iter().take_while(|x| x.0 == t).count();
            let bad = e[i..j].iter().filter(|x| x.2 > limit).count();
            if bad * 3 > j - i {
                self.dead[t] = true;
                self.pts[t] = None;
                n += j - i;
            } else {
                for x in e[i..j].iter().filter(|x| x.2 > limit) {
                    let s = self.tracks[t].start;
                    self.tracks[t].at[x.1 - s] = [f64::NAN; 2];
                    n += 1;
                }
            }
            i = j;
        }
        n
    }

    /// Place frame `f` from the known points, starting at `from`.
    fn put(&mut self, f: usize, from: Cam) -> Result<(), Error> {
        let seen: Vec<_> = (0..self.tracks.len()).filter_map(|t| Some((self.pts[t]?, self.at(t, f)?))).collect();
        let mut c = from;
        ba::place(&mut c, &self.lens, &seen, true);
        let good = |(x, at): &&(Vector3<f64>, Vector2<f64>)| {
            self.lens.show(c.r * x + c.t).is_some_and(|p| (p - at).norm() < 0.006 * self.w.max(self.h))
        };
        let n = seen.iter().filter(good).count();
        if n < NEED || n * 3 < seen.len() {
            let why = format!("the camera is lost at frame {f}: only {n} of {} known points fit there", seen.len());
            return Err(Error::no(why, "a cut, strong blur, or most of the picture moves by itself? try a part: --frames a..b"));
        }
        self.cams[f] = Some(c);
        Ok(())
    }

    /// The clip with a camera that only turns: median error in pixels.
    fn turning(&self, keys: &[usize]) -> f64 {
        let mut best = f64::INFINITY;
        for k in if self.fixed { vec![self.lens.f] } else { [0.7, 1.4].map(|k| k * self.w.max(self.h)).to_vec() } {
            let mut j = Job { cams: vec![None; self.frames], pts: vec![None; self.tracks.len()], tracks: self.tracks.clone(), dead: self.dead.clone(), ..*self };
            j.lens = Lens { f: k, k: 0.0 };
            let mut last = Cam::still();
            for f in keys {
                let seen: Vec<_> = (0..j.tracks.len()).filter_map(|t| Some((j.pts[t]?, j.at(t, *f)?))).collect();
                if seen.len() >= 4 {
                    ba::place(&mut last, &j.lens, &seen, false);
                }
                j.cams[*f] = Some(last);
                for t in 0..j.tracks.len() {
                    if let (None, Some(at)) = (j.pts[t], j.at(t, *f)) {
                        j.pts[t] = Some(last.r.transpose() * j.lens.ray(at).normalize());
                    }
                }
            }
            j.adjust(keys, Free { moves: false, f: true, k: false, steps: 12 });
            j.adjust(keys, Free { moves: false, f: true, k: true, steps: 12 });
            best = best.min(median(j.errors().into_iter().map(|e| e.2).collect()));
        }
        best
    }

    /// Start from frames `a` and `b` with the views `mid` between them. Returns the error, or `None` when it makes no sense.
    fn start(&mut self, a: usize, b: usize, mid: &[usize], how: &Start) -> Option<f64> {
        let s = self.shared(a, b);
        self.cams[a] = Some(Cam::still());
        match how {
            Start::Two(e) => {
                let cam = two_views(e, &s, &self.lens)?;
                self.cams[b] = Some(cam);
                self.points(&[a, b], false);
            }
            Start::Flat => {
                for (t, p, _) in &s {
                    self.pts[*t] = Some(self.lens.ray(*p));
                }
                self.put(b, Cam::still()).ok()?;
            }
            Start::Swapped(old) => {
                // near and far change places: the other way to read a small move
                let near: Vec<_> = old.iter().filter_map(|(t, x)| Some((*t, 1.0 / x.z, self.at(*t, a)?))).collect();
                let mid = median(near.iter().map(|n| n.1).collect());
                for (t, n, at) in near {
                    self.pts[t] = Some(self.lens.ray(at) / (2.0 * mid - n).clamp(0.2 * mid, 5.0 * mid));
                }
                self.put(b, Cam::still()).ok()?;
            }
        }
        if self.pts.iter().flatten().count() < NEED {
            return None;
        }
        let mut views = vec![a];
        let mut last = Cam::still();
        for f in mid {
            self.put(*f, last).ok()?;
            last = self.cams[*f]?;
            views.push(*f);
        }
        views.push(b);
        self.adjust(&views, Free { moves: true, f: false, k: false, steps: 10 });
        let c = self.adjust(&views, Free { moves: true, f: true, k: false, steps: 30 });
        let f = self.lens.f / self.w.max(self.h);
        // points left out count as wrong, else a start with few points wins
        let used = self.pts.iter().flatten().count() as f64 / s.len().max(1) as f64;
        ((0.3..6.0).contains(&f)).then_some(c + (1.0 - used).max(0.0))
    }
}

enum Start {
    Two(Matrix3<f64>),
    Flat,
    Swapped(Vec<(usize, Vector3<f64>)>),
}

/// The fundamental matrix of two frames (pixels from the middle, divided by `s`), from the best of many sets of 8 points.
fn fundamental(m: &[(usize, Vector2<f64>, Vector2<f64>)], s: f64) -> Option<Matrix3<f64>> {
    if m.len() < 16 {
        return None;
    }
    let row = |p: Vector2<f64>, q: Vector2<f64>| {
        let (p, q) = (p / s, q / s);
        SVector::<f64, 9>::from([q.x * p.x, q.x * p.y, q.x, q.y * p.x, q.y * p.y, q.y, p.x, p.y, 1.0])
    };
    let fit = |ids: &mut dyn Iterator<Item = usize>| {
        let mut a = SMatrix::<f64, 9, 9>::zeros();
        for i in ids {
            let r = row(m[i].1, m[i].2);
            a += r * r.transpose();
        }
        let e = a.symmetric_eigen();
        let k = e.eigenvalues.imin();
        let v = e.eigenvectors.column(k);
        let f = Matrix3::new(v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8]);
        let mut d = f.svd(true, true);
        let low = d.singular_values.imin();
        d.singular_values[low] = 0.0;
        d.recompose().ok()
    };
    let off = |f: &Matrix3<f64>, i: usize| {
        let (p, q) = ((m[i].1 / s).push(1.0), (m[i].2 / s).push(1.0));
        let (l, r) = (f * p, f.transpose() * q);
        let e = q.dot(&l);
        (e * e / (l.x * l.x + l.y * l.y + r.x * r.x + r.y * r.y).max(1e-18)).sqrt() * s
    };
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    let mut best = (f64::INFINITY, None);
    for _ in 0..500 {
        let ids: Vec<usize> = (0..8).map(|_| dice.below(m.len())).collect();
        let Some(f) = fit(&mut ids.into_iter()) else { continue };
        let c: f64 = (0..m.len()).map(|i| off(&f, i).min(2.0)).sum();
        if c < best.0 {
            best = (c, Some(f));
        }
    }
    let mut f = best.1?;
    for _ in 0..3 {
        let good: Vec<usize> = (0..m.len()).filter(|i| off(&f, *i) < 1.5).collect();
        if good.len() < 12 {
            return None;
        }
        f = fit(&mut good.into_iter())?;
    }
    Some(f)
}

/// The second camera (the first is at the origin) out of the fundamental matrix, for this lens.
fn two_views(f: &Matrix3<f64>, m: &[(usize, Vector2<f64>, Vector2<f64>)], lens: &Lens) -> Option<Cam> {
    // `f` is for pixels divided by the scale `two_views` is given with the lens
    let k = Matrix3::new(lens.f, 0.0, 0.0, 0.0, lens.f, 0.0, 0.0, 0.0, 1.0);
    let d = (k.transpose() * f * k).svd(true, true);
    let (mut u, mut v) = (d.u?, d.v_t?);
    // the smallest one last
    let low = d.singular_values.imin();
    u.swap_columns(low, 2);
    v.swap_rows(low, 2);
    if u.determinant() < 0.0 {
        u = -u;
    }
    if v.determinant() < 0.0 {
        v = -v;
    }
    let w = Matrix3::new(0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0);
    let t: Vector3<f64> = u.column(2).into();
    let mut best = (0, None);
    for r in [u * w * v, u * w.transpose() * v] {
        for t in [t, -t] {
            let c = Cam { r, t };
            let front = |(_, p, q): &&(usize, Vector2<f64>, Vector2<f64>)| {
                ba::meet(&[(Cam::still(), lens.ray(*p)), (c, lens.ray(*q))]).is_some()
            };
            let n = m.iter().filter(front).count();
            if n > best.0 {
                best = (n, Some(c));
            }
        }
    }
    best.1.filter(|_| best.0 * 2 > m.len())
}

/// Solve the followed points of a clip of `w` x `h` pixels. `focal`: the lens is known (pixels).
pub fn solve(tracks: &[Track], alive: &[usize], w: usize, h: usize, focal: Option<f64>) -> Result<Solved, Error> {
    let frames = alive.len();
    if frames < 8 {
        return Err(Error::no(format!("{frames} frames are too few"), "8 or more"));
    }
    let long = w.max(h) as f64;
    let j = Job {
        w: w as f64,
        h: h as f64,
        frames,
        tracks: tracks.to_vec(),
        cams: vec![None; frames],
        pts: vec![None; tracks.len()],
        dead: vec![false; tracks.len()],
        lens: Lens { f: focal.unwrap_or(long), k: 0.0 },
        fixed: focal.is_some(),
    };
    let film = "film something with corners and texture, sharp, and walk while you film";
    // enough points, everywhere, in every frame
    let few = median(alive.iter().map(|n| *n as f64).collect()) as usize;
    if few < 30 {
        return Err(Error::no(format!("only {few} points can be followed: the picture is plain or blurred"), film));
    }
    for f in 1..frames {
        let both = j.shared(f - 1, f).len();
        if both < NEED || both * 8 < alive[f - 1] {
            let why = format!("nearly all points are lost at frame {f} ({both} of {} are left)", alive[f - 1]);
            return Err(Error::no(why, "a cut or a blurred frame: track the part before or after it with --frames a..b"));
        }
    }
    let mut cells = [false; 16];
    for t in tracks {
        if let Some(p) = t.get(frames / 2) {
            cells[((p[1] / j.h * 4.0) as usize).min(3) * 4 + ((p[0] / j.w * 4.0) as usize).min(3)] = true;
        }
    }
    let cells = cells.iter().filter(|c| **c).count();
    if cells < 5 {
        return Err(Error::no(format!("the points cover only {cells} of 16 parts of the picture"), film));
    }
    let gone = tracks.iter().filter(|t| t.at.len() > 5).map(|t| {
        let far = |p: &[f64; 2]| (p[0] - t.at[0][0]).hypot(p[1] - t.at[0][1]);
        t.at.iter().map(far).fold(0.0, f64::max)
    });
    if median(gone.collect()) < 0.0015 * long {
        return Err(Error::no("the camera stands still", "a still camera needs no tracking: place it by hand"));
    }

    // two frames with much depth and many common points
    let keys = j.keys();
    let guess = Lens { f: focal.unwrap_or(long), k: 0.0 };
    let mut pairs: Vec<(f64, usize, usize, f64)> = vec![];
    for (i, a) in keys.iter().enumerate() {
        for b in &keys[i + 1..] {
            let (n, d) = j.depth(*a, *b, &guess);
            if n < 30 {
                break;
            }
            pairs.push((d.min(0.05 * long) * (n as f64).sqrt(), *a, *b, d));
        }
    }
    pairs.sort_by(|x, y| y.0.total_cmp(&x.0));
    let turned = j.turning(&keys);
    let only = "the camera only turns: nothing in the picture shows how far away things are";
    let walk = "walk or move the camera sideways while filming; half a metre is enough in a room";
    let Some(best) = pairs.first().copied() else {
        return Err(Error::no("no two views share 30 points", film));
    };
    if turned < 0.0003 * long || best.3 < 0.001 * long {
        return Err(Error::no(only, walk));
    }

    // the first views: the best pair and the next one that is not nearly the same
    let near = |p: &(f64, usize, usize, f64)| p.1.abs_diff(best.1) + p.2.abs_diff(best.2) > frames / 6;
    let mut firsts = vec![best];
    firsts.extend(pairs.iter().copied().find(near));
    let mut found: Option<(f64, Job)> = None;
    for (_, a, b, _) in firsts {
        let between: Vec<usize> = keys.iter().copied().filter(|k| *k > a && *k < b).collect();
        let step = between.len().div_ceil(4).max(1);
        let mid: Vec<usize> = between.into_iter().skip(step / 2).step_by(step).collect();
        let f = fundamental(&j.shared(a, b), long);
        let tries = if j.fixed { vec![guess.f] } else { TRY.map(|k| k * long).to_vec() };
        let mut all: Vec<Option<(f64, Job)>> = vec![];
        std::thread::scope(|s| {
            let run: Vec<_> = tries.iter().map(|focal| s.spawn(|| first(&j, a, b, &mid, f.as_ref(), *focal))).collect();
            all.extend(run.into_iter().map(|r| r.join().unwrap_or(None)));
        });
        for x in all.into_iter().flatten() {
            if found.as_ref().is_none_or(|f| x.0 < f.0) {
                found = Some(x);
            }
        }
    }
    let Some((_, mut j)) = found else {
        return Err(Error::no("no first pair of views fits together", walk));
    };

    // outwards from there
    let all = Free { moves: true, f: true, k: true, steps: 15 };
    let mut fresh = 0;
    loop {
        let have = j.posed();
        let next = keys.iter().filter(|k| j.cams[**k].is_none());
        let near = |k: usize| have.iter().map(|h| (h.abs_diff(k), *h)).min().unwrap_or((0, 0));
        let Some((f, from)) = next.map(|k| (*k, near(*k))).min_by_key(|x| x.1).map(|x| (x.0, x.1 .1)) else { break };
        j.put(f, j.cams[from].unwrap_or(Cam::still()))?;
        let have = j.posed();
        j.points(&have, false);
        fresh += 1;
        if fresh % 4 == 0 || have.len() < 8 {
            j.adjust(&have, Free { k: have.len() > 8, ..all });
            j.prune();
        }
    }
    for _ in 0..3 {
        j.adjust(&keys, all);
        let n = j.prune();
        j.points(&keys, false);
        if n == 0 {
            break;
        }
    }
    // the frames between
    for f in 0..frames {
        if j.cams[f].is_none() {
            let from = j.cams[f - 1].unwrap_or(Cam::still());
            j.put(f, from)?;
        }
    }
    let every: Vec<usize> = (0..frames).collect();
    j.points(&every, false);
    j.prune();
    if frames <= TOGETHER {
        j.adjust(&every, all);
        j.prune();
        j.adjust(&every, all);
    } else {
        j.adjust(&keys, all);
        for f in 0..frames {
            if keys.binary_search(&f).is_err() {
                j.put(f, j.cams[f].unwrap_or(Cam::still()))?;
            }
        }
    }

    let e: Vec<f64> = j.errors().into_iter().map(|e| e.2).collect();
    let mean = e.iter().sum::<f64>() / e.len().max(1) as f64;
    let mid = median(e);
    let mut wide = vec![];
    for t in 0..j.tracks.len() {
        let rays: Vec<_> = every.iter().filter_map(|f| Some((j.cams[*f]?, j.lens.ray(j.at(t, *f)?)))).collect();
        if j.pts[t].is_some() && rays.len() > 1 {
            wide.extend(ba::meet(&rays).map(|x| x.1.to_degrees()));
        }
    }
    let angle = median(wide);
    if mean > 1.5 * long / 1280.0 {
        let why = format!("the best camera still misses the points by {mean:.1} pixels");
        return Err(Error::no(why, "does most of the picture move by itself, or does the lens zoom? try a part: --frames a..b"));
    }
    if turned < 1.5 * mid || angle < 0.7 {
        return Err(Error::no(only, walk));
    }
    let (world, obs, _) = j.world(&keys);
    // three times the standard error: neighbouring points err alike, so one is too good to be true
    let lens_off = if j.fixed { 0.0 } else { 3.0 * ba::focal_error(&world, &obs, true) };
    if lens_off > 0.08 {
        let mm = 36.0 * j.lens.f / long;
        let why = format!("the clip leaves the lens open: {mm:.0} mm, but it may be {:.0} % off", lens_off * 100.0);
        return Err(Error::no(why, "say it: --lens 26 (mm on a full frame; phones write it into the clip's details)"));
    }
    let pts = (0..j.tracks.len()).filter_map(|t| Some((j.pts[t]?, t))).collect();
    let cams = j.cams.iter().map(|c| c.unwrap_or(Cam::still())).collect();
    Ok(Solved { cams, pts, lens: j.lens, mean, median: mid, lens_off, angle })
}

/// All starts for one lens; the best.
fn first(j: &Job, a: usize, b: usize, mid: &[usize], f: Option<&Matrix3<f64>>, focal: f64) -> Option<(f64, Job)> {
    let long = j.w.max(j.h);
    let empty = || Job {
        cams: vec![None; j.frames],
        pts: vec![None; j.tracks.len()],
        tracks: j.tracks.clone(),
        dead: j.dead.clone(),
        lens: Lens { f: focal, k: 0.0 },
        ..*j
    };
    let mut best: Option<(f64, Job)> = None;
    let mut keep = |c: Option<f64>, j: Job| {
        if let Some(c) = c {
            if best.as_ref().is_none_or(|b| c < b.0) {
                best = Some((c, j));
            }
        }
    };
    if let Some(f) = f {
        // from pixels divided by the long side to pixels
        let s = Matrix3::new(1.0 / long, 0.0, 0.0, 0.0, 1.0 / long, 0.0, 0.0, 0.0, 1.0);
        let mut x = empty();
        let c = x.start(a, b, mid, &Start::Two(s.transpose() * f * s));
        keep(c, x);
    }
    let mut x = empty();
    let c = x.start(a, b, mid, &Start::Flat);
    let old = (0..x.pts.len()).filter_map(|t| Some((t, x.pts[t]?))).collect();
    let mut y = empty();
    y.lens.f = x.lens.f;
    if c.is_some() {
        let c = y.start(a, b, mid, &Start::Swapped(old));
        keep(c, y);
    }
    keep(c, x);
    best
}

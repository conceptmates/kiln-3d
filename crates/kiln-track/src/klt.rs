//! Corners, and following them: Shi-Tomasi corners, pyramid Lucas-Kanade from frame to frame, then a match against the patch
//! where the point was first seen (it may stretch and change brightness), which keeps long tracks from drifting.

use nalgebra::{Matrix6, Vector6};

/// Half the side of the window for the frame to frame step, and its side.
const R: i32 = 7;
const W: usize = (2 * R + 1) as usize;
/// Half the side of the remembered patch.
const P: i32 = 10;
const SIDE: usize = (2 * P + 1) as usize;
const LEVELS: usize = 5;
/// Cells across the longer side; each holds one point.
const CELLS: usize = 28;
/// A corner has at least this much change in every direction (grey levels per pixel, squared).
const CORNER: f32 = 6.0;

/// A grey picture.
#[derive(Clone, Debug)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<f32>,
}

impl Img {
    fn at(&self, x: i32, y: i32) -> f32 {
        let (x, y) = (x.clamp(0, self.w as i32 - 1), y.clamp(0, self.h as i32 - 1));
        self.px[y as usize * self.w + x as usize]
    }

    fn get(&self, x: f64, y: f64) -> f32 {
        let (i, j) = (x.floor(), y.floor());
        let (a, b) = ((x - i) as f32, (y - j) as f32);
        let (i, j) = (i as i32, j as i32);
        (self.at(i, j) * (1.0 - a) + self.at(i + 1, j) * a) * (1.0 - b)
            + (self.at(i, j + 1) * (1.0 - a) + self.at(i + 1, j + 1) * a) * b
    }

    /// `N` x `N` places one pixel apart, from `x`, `y` on, each as [`Img::get`] has it: they all lie between their pixels alike, so
    /// whole rows go at once.
    fn patch<const N: usize>(&self, x: f64, y: f64) -> [[f32; N]; N] {
        let (i, j) = (x.floor(), y.floor());
        let part = [(x - i) as f32, (y - j) as f32];
        let (i, j) = (i as i32, j as i32);
        if i >= 0 && j >= 0 && i as usize + N < self.w && j as usize + N < self.h {
            return blend(|k| &self.px[(j as usize + k) * self.w + i as usize..], part);
        }
        // beyond the border lies the border again
        let near: [[f32; W + 3]; W + 3] = std::array::from_fn(|k| std::array::from_fn(|l| self.at(i + l as i32, j + k as i32)));
        blend(|k| &near[k], part)
    }

    fn inside(&self, p: [f64; 2], edge: f64) -> bool {
        p[0] >= edge && p[1] >= edge && p[0] < self.w as f64 - 1.0 - edge && p[1] < self.h as f64 - 1.0 - edge
    }

    /// Half the size, smoothed first.
    fn half(&self) -> Img {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let k = [1.0, 4.0, 6.0, 4.0, 1.0].map(|x: f32| x / 16.0);
        let mix = |v: [f32; 5]| v[0] * k[0] + v[1] * k[1] + v[2] * k[2] + v[3] * k[3] + v[4] * k[4];
        let mut row = vec![0f32; w * self.h];
        for (y, to) in row.chunks_exact_mut(w).enumerate() {
            let from = &self.px[y * self.w..(y + 1) * self.w];
            for (x, to) in to.iter_mut().enumerate() {
                *to = match from.get((2 * x).wrapping_sub(2)..2 * x + 3) {
                    Some(v) => mix([v[0], v[1], v[2], v[3], v[4]]),
                    None => mix(std::array::from_fn(|i| self.at(2 * x as i32 + i as i32 - 2, y as i32))),
                };
            }
        }
        let mut px = vec![0f32; w * h];
        for (y, to) in px.chunks_exact_mut(w).enumerate() {
            let [a, b, c, d, e]: [&[f32]; 5] = std::array::from_fn(|i| {
                let y = (2 * y as i32 + i as i32 - 2).clamp(0, self.h as i32 - 1) as usize;
                &row[y * w..(y + 1) * w]
            });
            for x in 0..w {
                to[x] = mix([a[x], b[x], c[x], d[x], e[x]]);
            }
        }
        Img { w, h, px }
    }
}

/// Between the four pixels around each place: `part` of the way to the next one, right and down.
fn blend<'a, const N: usize>(row: impl Fn(usize) -> &'a [f32], part: [f32; 2]) -> [[f32; N]; N] {
    let [a, b] = part;
    let mut out = [[0.0; N]; N];
    for (k, out) in out.iter_mut().enumerate() {
        let (p, q) = (&row(k)[..=N], &row(k + 1)[..=N]);
        for x in 0..N {
            out[x] = (p[x] * (1.0 - a) + p[x + 1] * a) * (1.0 - b) + (q[x] * (1.0 - a) + q[x + 1] * a) * b;
        }
    }
    out
}

/// The sum of all products of two windows.
fn dot(a: &[[f32; W]; W], b: &[[f32; W]; W]) -> f64 {
    let mut sum = [0f32; W];
    for (a, b) in a.iter().zip(b) {
        for x in 0..W {
            sum[x] += a[x] * b[x];
        }
    }
    sum.iter().map(|x| f64::from(*x)).sum()
}

/// A picture and its halves.
pub fn pyramid(i: Img) -> Vec<Img> {
    let mut v = vec![i];
    while v.len() < LEVELS && v[v.len() - 1].w.min(v[v.len() - 1].h) > 40 {
        v.push(v[v.len() - 1].half());
    }
    v
}

/// Where the window around `p` of `a` is in `b`, starting at `q`.
fn step(a: &[Img], b: &[Img], p: [f64; 2], q: [f64; 2]) -> Option<[f64; 2]> {
    let mut d = [q[0] - p[0], q[1] - p[1]];
    for l in (0..a.len()).rev() {
        let s = 1.0 / (1 << l) as f64;
        // the corner of the window
        let c = p.map(|x| x * s - f64::from(R));
        let mut v = [d[0] * s, d[1] * s];
        let t = a[l].patch::<{ W + 2 }>(c[0] - 1.0, c[1] - 1.0);
        let (mut gx, mut gy) = ([[0f32; W]; W], [[0f32; W]; W]);
        for j in 0..W {
            for i in 0..W {
                gx[j][i] = 0.5 * (t[j + 1][i + 2] - t[j + 1][i]);
                gy[j][i] = 0.5 * (t[j + 2][i + 1] - t[j][i + 1]);
            }
        }
        let (xx, xy, yy) = (dot(&gx, &gx), dot(&gx, &gy), dot(&gy, &gy));
        let det = xx * yy - xy * xy;
        if det < 1e-3 * (W * W) as f64 {
            if l == 0 {
                return None;
            }
            continue;
        }
        for _ in 0..25 {
            let mut e = b[l].patch::<W>(c[0] + v[0], c[1] + v[1]);
            for j in 0..W {
                for i in 0..W {
                    e[j][i] = t[j + 1][i + 1] - e[j][i];
                }
            }
            let (ex, ey) = (dot(&e, &gx), dot(&e, &gy));
            let (dx, dy) = ((yy * ex - xy * ey) / det, (xx * ey - xy * ex) / det);
            v = [v[0] + dx, v[1] + dy];
            if dx.hypot(dy) < 0.01 {
                break;
            }
        }
        d = [v[0] / s, v[1] / s];
    }
    let q = [p[0] + d[0], p[1] + d[1]];
    b[0].inside(q, 2.0).then_some(q)
}

/// The patch a point is known by.
#[derive(Clone, Debug)]
struct Patch {
    /// Brightness taken out: mean 0, length 1.
    t: Vec<f32>,
    jac: Vec<[f32; 6]>,
    inv: Matrix6<f64>,
}

/// Mean 0 and length 1; `None` when it is flat.
fn flat(v: &mut [f32]) -> Option<f32> {
    let m = v.iter().sum::<f32>() / v.len() as f32;
    v.iter_mut().for_each(|x| *x -= m);
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n < 1.0 {
        return None;
    }
    v.iter_mut().for_each(|x| *x /= n);
    Some(n)
}

impl Patch {
    fn new(im: &Img, p: [f64; 2]) -> Option<Patch> {
        if !im.inside(p, f64::from(P) + 1.0) {
            return None;
        }
        let mut t = Vec::with_capacity(SIDE * SIDE);
        let mut g = Vec::with_capacity(SIDE * SIDE);
        for j in -P..=P {
            for i in -P..=P {
                let (x, y) = (p[0] + f64::from(i), p[1] + f64::from(j));
                t.push(im.get(x, y));
                g.push([0.5 * (im.get(x + 1.0, y) - im.get(x - 1.0, y)), 0.5 * (im.get(x, y + 1.0) - im.get(x, y - 1.0))]);
            }
        }
        let n = flat(&mut t)?;
        let mut jac = Vec::with_capacity(t.len());
        let mut h = Matrix6::<f64>::zeros();
        for (k, g) in g.iter().enumerate() {
            let (i, j) = ((k % SIDE) as f32 - P as f32, (k / SIDE) as f32 - P as f32);
            let (gx, gy) = (g[0] / n, g[1] / n);
            let r = [gx, gy, gx * i, gx * j, gy * i, gy * j];
            let v = Vector6::from_iterator(r.iter().map(|x| f64::from(*x)));
            h += v * v.transpose();
            jac.push(r);
        }
        Some(Patch { t, jac, inv: h.try_inverse()? })
    }

    /// Fit the patch at `q` with the stretch `a`; how alike they are, -1..1.
    fn fit(&self, im: &Img, q: &mut [f64; 2], a: &mut [f64; 4]) -> Option<f32> {
        let mut v = vec![0f32; self.t.len()];
        let mut alike = -1.0;
        for turn in 0..16 {
            if !im.inside(*q, 3.0) {
                return None;
            }
            for (k, v) in v.iter_mut().enumerate() {
                let (i, j) = ((k % SIDE) as f64 - f64::from(P), (k / SIDE) as f64 - f64::from(P));
                *v = im.get(q[0] + a[0] * i + a[1] * j, q[1] + a[2] * i + a[3] * j);
            }
            flat(&mut v)?;
            alike = v.iter().zip(&self.t).map(|(x, y)| x * y).sum::<f32>();
            if turn == 15 {
                break;
            }
            let mut b = Vector6::<f64>::zeros();
            for ((x, t), r) in v.iter().zip(&self.t).zip(&self.jac) {
                let e = f64::from(x - t);
                for k in 0..6 {
                    b[k] += e * f64::from(r[k]);
                }
            }
            let d = self.inv * b;
            // the step was found on the patch, so its inverse goes in front: A <- A D^-1
            let m = [1.0 + d[2], d[3], d[4], 1.0 + d[5]];
            let det = m[0] * m[3] - m[1] * m[2];
            if det.abs() < 0.2 {
                return None;
            }
            let i = [m[3] / det, -m[1] / det, -m[2] / det, m[0] / det];
            let n = [
                a[0] * i[0] + a[1] * i[2],
                a[0] * i[1] + a[1] * i[3],
                a[2] * i[0] + a[3] * i[2],
                a[2] * i[1] + a[3] * i[3],
            ];
            let s = [n[0] * d[0] + n[1] * d[1], n[2] * d[0] + n[3] * d[1]];
            *a = n;
            *q = [q[0] - s[0], q[1] - s[1]];
            if s[0].hypot(s[1]) < 0.003 && d.norm() < 0.01 {
                break;
            }
        }
        Some(alike)
    }
}

/// One point through the clip: its places from frame `start` on, in pixels from the top left corner.
#[derive(Clone, Debug)]
pub struct Track {
    pub start: usize,
    pub at: Vec<[f64; 2]>,
}

impl Track {
    /// Its place in frame `f`.
    pub fn get(&self, f: usize) -> Option<[f64; 2]> {
        self.at.get(f.checked_sub(self.start)?).copied()
    }
}

struct Live {
    id: usize,
    patch: Patch,
    a: [f64; 4],
    p: [f64; 2],
    v: [f64; 2],
}

/// Follows points through frames given one after the other.
#[derive(Default)]
pub struct Follow {
    pub tracks: Vec<Track>,
    /// Points alive in each frame.
    pub alive: Vec<usize>,
    live: Vec<Live>,
    last: Vec<Img>,
}

/// The smallest eigenvalue of the gradients around each pixel, mean over a 7 x 7 window.
fn corners(im: &Img) -> Vec<f32> {
    let (w, h) = (im.w, im.h);
    let mut out = vec![0f32; w * h];
    if w < 8 || h < 8 {
        return out;
    }
    let n = w - 7;
    let three = |n: usize| -> [Vec<f32>; 3] { std::array::from_fn(|_| vec![0f32; n]) };
    // the three products of the gradients: of one row, the sums of seven beside each other in the last seven rows, and of these
    let (mut own, mut last, mut all) = (three(w), std::array::from_fn::<_, 7, _>(|_| three(n)), three(n));
    let mut gx = vec![0f32; w];
    for y in 0..h - 1 {
        let row = |y: usize| &im.px[y * w..(y + 1) * w];
        let (up, at, low) = (row(y.saturating_sub(1)), row(y), row(y + 1));
        gx[1..w - 1].iter_mut().zip(at.windows(3)).for_each(|(g, v)| *g = 0.5 * (v[2] - v[0]));
        (gx[0], gx[w - 1]) = (0.5 * (at[1] - at[0]), 0.5 * (at[w - 1] - at[w - 2]));
        let [xx, xy, yy] = own.each_mut().map(|v| &mut v[..w]);
        for x in 0..w {
            let (gx, gy) = (gx[x], 0.5 * (low[x] - up[x]));
            (xx[x], xy[x], yy[x]) = (gx * gx, gx * gy, gy * gy);
        }
        for (to, from) in last[y % 7].iter_mut().zip(&own) {
            seven(to, std::array::from_fn(|k| &from[k..k + n]));
        }
        if y < 6 {
            continue;
        }
        for (k, to) in all.iter_mut().enumerate() {
            seven(to, std::array::from_fn(|r| &last[r][k][..n]));
        }
        let [xx, xy, yy] = all.each_ref().map(|v| &v[..n]);
        for (x, to) in out[(y - 3) * w + 3..][..n].iter_mut().enumerate() {
            let (a, b, c) = (xx[x] / 49.0, xy[x] / 49.0, yy[x] / 49.0);
            *to = 0.5 * (a + c - ((a - c) * (a - c) + 4.0 * b * b).sqrt());
        }
    }
    out
}

/// The sum of seven rows.
fn seven(to: &mut [f32], rows: [&[f32]; 7]) {
    let n = to.len();
    let [a, b, c, d, e, f, g] = rows.map(|r| &r[..n]);
    for x in 0..n {
        to[x] = a[x] + b[x] + c[x] + d[x] + e[x] + f[x] + g[x];
    }
}

/// Corners of `a`, one in each of `cells` fields across its longer side, and where they are in `b`, both in pixels from the top left
/// corner: only those that come back to their place when they are followed the other way. Both are pictures as [`pyramid`]s.
pub fn moved(a: &[Img], b: &[Img], cells: usize) -> Vec<([f64; 2], [f64; 2])> {
    let im = &a[0];
    let cell = im.w.max(im.h).div_ceil(cells.max(1));
    let edge = R as usize + 2;
    let c = corners(im);
    let mut at = vec![];
    for y0 in (0..im.h).step_by(cell) {
        for x0 in (0..im.w).step_by(cell) {
            let mut best = (CORNER, 0, 0);
            for y in y0.max(edge)..(y0 + cell).min(im.h.saturating_sub(edge)) {
                for x in x0.max(edge)..(x0 + cell).min(im.w.saturating_sub(edge)) {
                    if c[y * im.w + x] > best.0 {
                        best = (c[y * im.w + x], x, y);
                    }
                }
            }
            if best.0 > CORNER {
                at.push([best.1 as f64, best.2 as f64]);
            }
        }
    }
    let go = |p: &[f64; 2]| {
        let q = step(a, b, *p, *p)?;
        let r = step(b, a, q, q)?;
        ((r[0] - p[0]).hypot(r[1] - p[1]) < 0.5).then_some(([p[0] + 0.5, p[1] + 0.5], [q[0] + 0.5, q[1] + 0.5]))
    };
    at.iter().filter_map(go).collect()
}

impl Follow {
    /// Follow the points into the next frame and start new ones where there are none.
    pub fn add(&mut self, im: Img) {
        let f = self.alive.len();
        let next = pyramid(im);
        if !self.last.is_empty() {
            let (a, b) = (&self.last, &next);
            let n = std::thread::available_parallelism().map_or(4, |n| n.get()).min(6);
            let size = self.live.len().div_ceil(n).max(1);
            std::thread::scope(|s| {
                for part in self.live.chunks_mut(size) {
                    s.spawn(move || part.iter_mut().for_each(|l| l.go(a, b)));
                }
            });
            self.live.retain(|l| l.p[0].is_finite());
            for l in &self.live {
                self.tracks[l.id].at.push([l.p[0] + 0.5, l.p[1] + 0.5]);
            }
        }
        self.seed(&next[0], f);
        self.alive.push(self.live.len());
        self.last = next;
    }

    fn seed(&mut self, im: &Img, f: usize) {
        let cell = im.w.max(im.h).div_ceil(CELLS);
        let (cw, ch) = (im.w.div_ceil(cell), im.h.div_ceil(cell));
        let mut taken = vec![false; cw * ch];
        for l in &self.live {
            let (x, y) = (l.p[0].max(0.0) as usize / cell, l.p[1].max(0.0) as usize / cell);
            taken[y.min(ch - 1) * cw + x.min(cw - 1)] = true;
        }
        if taken.iter().all(|t| *t) {
            return;
        }
        let c = corners(im);
        let edge = P as usize + 2;
        for (k, _) in taken.iter().enumerate().filter(|t| !*t.1) {
            let (x0, y0) = ((k % cw) * cell, (k / cw) * cell);
            let mut best = (CORNER, 0, 0);
            for y in y0.max(edge)..(y0 + cell).min(im.h.saturating_sub(edge)) {
                for x in x0.max(edge)..(x0 + cell).min(im.w.saturating_sub(edge)) {
                    if c[y * im.w + x] > best.0 {
                        best = (c[y * im.w + x], x, y);
                    }
                }
            }
            if best.0 <= CORNER {
                continue;
            }
            let p = [best.1 as f64, best.2 as f64];
            // two cells can find the same corner at their border
            if self.live.iter().any(|l| (l.p[0] - p[0]).hypot(l.p[1] - p[1]) < cell as f64 * 0.4) {
                continue;
            }
            let Some(patch) = Patch::new(im, p) else { continue };
            self.live.push(Live { id: self.tracks.len(), patch, a: [1.0, 0.0, 0.0, 1.0], p, v: [0.0; 2] });
            self.tracks.push(Track { start: f, at: vec![[p[0] + 0.5, p[1] + 0.5]] });
        }
    }
}

impl Live {
    /// The next frame; a lost point gets a place that is no number.
    fn go(&mut self, a: &[Img], b: &[Img]) {
        let p = self.p;
        let new = self.find(a, b);
        self.p = new.unwrap_or([f64::NAN; 2]);
        self.v = [self.p[0] - p[0], self.p[1] - p[1]];
    }

    fn find(&mut self, a: &[Img], b: &[Img]) -> Option<[f64; 2]> {
        let guess = [self.p[0] + self.v[0], self.p[1] + self.v[1]];
        let q = step(a, b, self.p, guess)?;
        // and back again
        let r = step(b, a, q, self.p)?;
        if (r[0] - self.p[0]).hypot(r[1] - self.p[1]) > 0.7 {
            return None;
        }
        let (mut z, mut m) = (q, self.a);
        let alike = self.patch.fit(&b[0], &mut z, &mut m)?;
        if alike < 0.8 || (z[0] - q[0]).hypot(z[1] - q[1]) > 2.0 {
            return None;
        }
        self.a = m;
        let det = m[0] * m[3] - m[1] * m[2];
        if alike < 0.93 || !(0.6..1.7).contains(&det) {
            // it looks different by now: remember it as it is here
            self.patch = Patch::new(&b[0], z)?;
            self.a = [1.0, 0.0, 0.0, 1.0];
        }
        Some(z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(x: f64, y: f64) -> f32 {
        let s = |a: f64, b: f64, c: f64| (x * a + y * b + c).sin();
        (128.0 + 30.0 * s(0.31, 0.12, 0.0) + 30.0 * s(-0.17, 0.29, 1.0) + 20.0 * s(0.07, -0.4, 2.0) + 25.0 * s(0.05, 0.06, 0.5)) as f32
    }

    #[test]
    fn follows_a_turn_a_zoom_and_a_change_of_light() {
        let (w, h) = (320usize, 200usize);
        let mut f = Follow::default();
        // the picture turns, grows and gets darker by a little each frame
        let place = |k: f64, x: f64, y: f64| {
            let (a, s) = (k * 0.004, 1.0 + k * 0.004);
            let (x, y) = (x - 160.0, y - 100.0);
            [(a.cos() * x - a.sin() * y) * s + 160.0 + k * 0.9, (a.sin() * x + a.cos() * y) * s + 100.0 - k * 0.3]
        };
        for k in 0..40 {
            let k = f64::from(k);
            let mut px = vec![0f32; w * h];
            for y in 0..h {
                for x in 0..w {
                    let (a, s) = (k * 0.004, 1.0 + k * 0.004);
                    let (u, v) = ((x as f64 - 160.0 - k * 0.9) / s, (y as f64 - 100.0 + k * 0.3) / s);
                    let p = [a.cos() * u + a.sin() * v + 160.0, -a.sin() * u + a.cos() * v + 100.0];
                    px[y * w + x] = wave(p[0], p[1]) * (1.0 - k as f32 * 0.01);
                }
            }
            f.add(Img { w, h, px });
        }
        let long: Vec<_> = f.tracks.iter().filter(|t| t.start == 0 && t.at.len() == 40).collect();
        assert!(long.len() > 60, "{}", long.len());
        let mut err: Vec<f64> = vec![];
        for t in long {
            let p = place(39.0, t.at[0][0] - 0.5, t.at[0][1] - 0.5);
            err.push((p[0] + 0.5 - t.at[39][0]).hypot(p[1] + 0.5 - t.at[39][1]));
        }
        err.sort_by(f64::total_cmp);
        assert!(err[err.len() / 2] < 0.05 && err[err.len() * 9 / 10] < 0.15, "{} {}", err[err.len() / 2], err[err.len() * 9 / 10]);
    }

    #[test]
    fn a_window_is_what_its_places_are() {
        let im = Img { w: 50, h: 40, px: (0..50 * 40).map(|i| wave((i % 50) as f64, (i / 50) as f64)).collect() };
        // in the middle, over each border and far beyond it
        for (x, y) in [(10.25, 7.5), (-3.3, 30.9), (41.6, -5.2), (30.0, 33.7), (-40.0, 90.5)] {
            let v = im.patch::<17>(x, y);
            for (k, v) in v.iter().flatten().enumerate() {
                let one = im.get(x + (k % 17) as f64, y + (k / 17) as f64);
                assert!((v - one).abs() < 1e-3, "{x},{y} {k}: {v} {one}");
            }
        }
        // the corners of a square, and nothing on its sides
        let px = (0..50 * 40).map(|i| if (12..30).contains(&(i % 50)) && (10..26).contains(&(i / 50)) { 200.0 } else { 40.0 }).collect();
        let c = corners(&Img { w: 50, h: 40, px });
        let at = |x: usize, y: usize| c[y * 50 + x];
        assert!([(12, 10), (29, 10), (12, 25), (29, 25)].iter().all(|p| at(p.0, p.1) > 100.0), "{} {}", at(12, 10), at(29, 25));
        assert!(at(20, 10).abs() < 0.01 && at(12, 18).abs() < 0.01 && at(20, 18) == 0.0 && at(2, 2) == 0.0);
    }

    #[test]
    fn two_frames_are_enough_to_say_how_far_it_went() {
        let of = |dx: f64, dy: f64| {
            let px = (0..320 * 200).map(|i| wave((i % 320) as f64 - dx, (i / 320) as f64 - dy)).collect();
            pyramid(Img { w: 320, h: 200, px })
        };
        let v = moved(&of(0.0, 0.0), &of(6.4, -2.2), 16);
        assert!(v.len() > 80, "{}", v.len());
        let right = v.iter().filter(|(p, q)| (q[0] - p[0] - 6.4).hypot(q[1] - p[1] + 2.2) < 0.1).count();
        assert!(right * 10 > v.len() * 9, "{right} of {}", v.len());
    }

    #[test]
    fn a_plain_wall_has_no_points() {
        let mut f = Follow::default();
        let px = (0..320 * 200).map(|i| 90.0 + (i % 320) as f32 * 0.1).collect();
        f.add(Img { w: 320, h: 200, px });
        assert_eq!(f.alive, [0]);
    }
}

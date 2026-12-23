//! Corners, and following them: Shi-Tomasi corners, pyramid Lucas-Kanade from frame to frame, then a match against the patch
//! where the point was first seen (it may stretch and change brightness), which keeps long tracks from drifting.

use nalgebra::{Matrix6, Vector6};

/// Half the side of the window for the frame to frame step.
const R: i32 = 7;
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

    fn inside(&self, p: [f64; 2], edge: f64) -> bool {
        p[0] >= edge && p[1] >= edge && p[0] < self.w as f64 - 1.0 - edge && p[1] < self.h as f64 - 1.0 - edge
    }

    /// Half the size, smoothed first.
    fn half(&self) -> Img {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let k = [1.0, 4.0, 6.0, 4.0, 1.0].map(|x: f32| x / 16.0);
        let mut row = vec![0f32; w * self.h];
        for y in 0..self.h {
            for x in 0..w {
                row[y * w + x] = (0..5).map(|i| k[i] * self.at(2 * x as i32 + i as i32 - 2, y as i32)).sum();
            }
        }
        let t = Img { w, h: self.h, px: row };
        let mut px = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                px[y * w + x] = (0..5).map(|i| k[i] * t.at(x as i32, 2 * y as i32 + i as i32 - 2)).sum();
            }
        }
        Img { w, h, px }
    }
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
    let top = a.len() - 1;
    for l in (0..=top).rev() {
        let s = 1.0 / (1 << l) as f64;
        let c = [p[0] * s, p[1] * s];
        let mut v = [d[0] * s, d[1] * s];
        let n = ((2 * R + 1) * (2 * R + 1)) as usize;
        let (mut t, mut g) = (Vec::with_capacity(n), Vec::with_capacity(n));
        let (mut xx, mut xy, mut yy) = (0f64, 0f64, 0f64);
        for j in -R..=R {
            for i in -R..=R {
                let (x, y) = (c[0] + f64::from(i), c[1] + f64::from(j));
                let gx = 0.5 * (a[l].get(x + 1.0, y) - a[l].get(x - 1.0, y));
                let gy = 0.5 * (a[l].get(x, y + 1.0) - a[l].get(x, y - 1.0));
                t.push(a[l].get(x, y));
                g.push([gx, gy]);
                xx += f64::from(gx * gx);
                xy += f64::from(gx * gy);
                yy += f64::from(gy * gy);
            }
        }
        let det = xx * yy - xy * xy;
        if det < 1e-3 * n as f64 {
            if l == 0 {
                return None;
            }
            continue;
        }
        for _ in 0..25 {
            let (mut ex, mut ey) = (0f64, 0f64);
            let mut k = 0;
            for j in -R..=R {
                for i in -R..=R {
                    let e = t[k] - b[l].get(c[0] + v[0] + f64::from(i), c[1] + v[1] + f64::from(j));
                    ex += f64::from(e * g[k][0]);
                    ey += f64::from(e * g[k][1]);
                    k += 1;
                }
            }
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
    let mut sum = vec![[0f64; 3]; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = [0f64; 3];
        for x in 0..w {
            let (i, j) = (x as i32, y as i32);
            let gx = f64::from(0.5 * (im.at(i + 1, j) - im.at(i - 1, j)));
            let gy = f64::from(0.5 * (im.at(i, j + 1) - im.at(i, j - 1)));
            for (r, v) in row.iter_mut().zip([gx * gx, gx * gy, gy * gy]) {
                *r += v;
            }
            for k in 0..3 {
                sum[(y + 1) * (w + 1) + x + 1][k] = sum[y * (w + 1) + x + 1][k] + row[k];
            }
        }
    }
    let mut out = vec![0f32; w * h];
    for y in 3..h.saturating_sub(4) {
        for x in 3..w.saturating_sub(4) {
            let s = |k: usize| {
                let at = |x: usize, y: usize| sum[y * (w + 1) + x][k];
                (at(x + 4, y + 4) - at(x - 3, y + 4) - at(x + 4, y - 3) + at(x - 3, y - 3)) / 49.0
            };
            let (a, b, c) = (s(0), s(1), s(2));
            out[y * w + x] = (0.5 * (a + c - ((a - c) * (a - c) + 4.0 * b * b).sqrt())) as f32;
        }
    }
    out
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
    fn a_plain_wall_has_no_points() {
        let mut f = Follow::default();
        let px = (0..320 * 200).map(|i| 90.0 + (i % 320) as f32 * 0.1).collect();
        f.add(Img { w: 320, h: 200, px });
        assert_eq!(f.alive, [0]);
    }
}

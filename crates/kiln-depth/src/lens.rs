// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! The lens and the tilt that explain best what GeoCalib sees: for each pixel the direction of up in the picture, and how far above
//! eye level it looks. Least squares that few wrong pixels do not pull away (Levenberg-Marquardt, pseudo-Huber).

/// What the network says of a picture, in samples of equal size.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub w: usize,
    pub h: usize,
    /// Up in the picture, x to the right and y down, length 1.
    pub up: Vec<[f32; 2]>,
    pub upc: Vec<f32>,
    /// How far above eye level, radians.
    pub lat: Vec<f32>,
    pub latc: Vec<f32>,
}

/// Radians, and the focal length in samples of the field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// How far the camera was turned clockwise about its view.
    pub roll: f64,
    /// How far it looked up.
    pub pitch: f64,
    pub f: f64,
}

/// From this size on an error counts less than its square.
const SOFT: f64 = 0.1;

impl Pose {
    /// Up, in the camera's right, up and ahead.
    ///
    /// ```
    /// use kiln_depth::lens::Pose;
    /// let up = Pose { roll: 0.0, pitch: 0.1, f: 500.0 }.up();
    /// // it looks up a little: up is a little ahead of its own up
    /// assert!(up[0] == 0.0 && up[1] > 0.99 && up[2] > 0.09);
    /// ```
    pub fn up(&self) -> [f64; 3] {
        let ((sr, cr), (sp, cp)) = (self.roll.sin_cos(), self.pitch.sin_cos());
        [-sr * cp, cr * cp, sp]
    }

    /// Up in the picture and the sine of the height at a pixel, from the middle, y down.
    fn at(&self, x: f64, y: f64) -> [f64; 3] {
        let u = self.up();
        let (x, y) = (x / self.f, y / self.f);
        let (a, b) = (u[0] - x * u[2], -u[1] - y * u[2]);
        let n = a.hypot(b).max(1e-9);
        [a / n, b / n, (u[0] * x - u[1] * y + u[2]) / (1.0 + x * x + y * y).sqrt()]
    }
}

/// One pixel: place, what is seen there and the roots of how sure that is.
struct Seen {
    x: f64,
    y: f64,
    see: [f64; 3],
    sure: [f64; 2],
}

fn errors(p: &Pose, s: &[Seen], out: &mut Vec<f64>) {
    out.clear();
    for s in s {
        let m = p.at(s.x, s.y);
        out.extend([(m[0] - s.see[0]) * s.sure[0], (m[1] - s.see[1]) * s.sure[0], (m[2] - s.see[2]) * s.sure[1]]);
    }
}

fn cost(e: &[f64]) -> f64 {
    e.iter().map(|e| 2.0 * SOFT * SOFT * ((1.0 + (e / SOFT).powi(2)).sqrt() - 1.0)).sum()
}

/// `x` with `a x = b`, of `n` unknowns (at most 3).
fn solve(mut a: [[f64; 3]; 3], mut b: [f64; 3], n: usize) -> Option<[f64; 3]> {
    for i in 0..n {
        let top = (i..n).max_by(|p, q| a[*p][i].abs().total_cmp(&a[*q][i].abs()))?;
        a.swap(i, top);
        b.swap(i, top);
        if a[i][i].abs() < 1e-15 {
            return None;
        }
        for j in i + 1..n {
            let k = a[j][i] / a[i][i];
            (i..n).for_each(|c| a[j][c] -= k * a[i][c]);
            b[j] -= k * b[i];
        }
    }
    let mut x = [0.0; 3];
    for i in (0..n).rev() {
        x[i] = (b[i] - (i + 1..n).map(|c| a[i][c] * x[c]).sum::<f64>()) / a[i][i];
    }
    Some(x)
}

/// The best pose; with `f` (in samples of the field) the lens is known.
pub fn fit(q: &Field, f: Option<f64>) -> Option<Pose> {
    let (w, h) = (q.w as f64, q.h as f64);
    let mut s = vec![];
    for y in 0..q.h {
        for x in 0..q.w {
            let i = y * q.w + x;
            let u = q.up[i].map(f64::from);
            let sure = [q.upc[i], q.latc[i]].map(|c| f64::from(c.max(0.0)).sqrt());
            let one = Seen { x: x as f64 + 0.5 - w / 2.0, y: y as f64 + 0.5 - h / 2.0, see: [u[0], u[1], f64::from(q.lat[i]).sin()], sure };
            if one.see.iter().chain(&one.sure).all(|x| x.is_finite()) {
                s.push(one);
            }
        }
    }
    if s.len() < 12 {
        return None;
    }
    let free = if f.is_some() { 2 } else { 3 };
    let starts = f.map_or(vec![0.55 * w, 0.9 * w, 1.5 * w], |f| vec![f]);
    let of = |v: [f64; 3]| Pose { roll: v[0], pitch: v[1], f: v[2].exp() };
    let mut best: Option<(f64, Pose)> = None;
    let (mut e, mut e2) = (vec![], vec![]);
    let mut slope = vec![vec![]; free];
    for start in starts {
        let mut v = [0.0, 0.0, start.ln()];
        errors(&of(v), &s, &mut e);
        let (mut c, mut damp) = (cost(&e), 1e-3);
        for _ in 0..40 {
            const D: f64 = 1e-5;
            for (k, j) in slope.iter_mut().enumerate() {
                let mut near = v;
                near[k] += D;
                errors(&of(near), &s, j);
                j.iter_mut().zip(&e).for_each(|(a, b)| *a = (*a - b) / D);
            }
            let (mut a, mut b) = ([[0.0; 3]; 3], [0.0; 3]);
            for (i, e) in e.iter().enumerate() {
                let t = 1.0 / (1.0 + (e / SOFT).powi(2)).sqrt();
                for r in 0..free {
                    b[r] -= t * slope[r][i] * e;
                    (0..free).for_each(|k| a[r][k] += t * slope[r][i] * slope[k][i]);
                }
            }
            (0..free).for_each(|k| a[k][k] += damp * (a[k][k] + 1e-9));
            let Some(d) = solve(a, b, free) else { break };
            let mut new = v;
            (0..free).for_each(|k| new[k] += d[k]);
            if f.is_none() {
                new[2] = new[2].clamp((0.2 * w).ln(), (8.0 * w).ln());
            }
            errors(&of(new), &s, &mut e2);
            let c2 = cost(&e2);
            if c2 < c {
                let done = c - c2 < 1e-8 * c;
                std::mem::swap(&mut e, &mut e2);
                (v, c, damp) = (new, c2, damp * 0.2);
                if done {
                    break;
                }
            } else {
                damp *= 8.0;
                if damp > 1e8 {
                    break;
                }
            }
        }
        if best.is_none_or(|b| c < b.0) {
            best = Some((c, of(v)));
        }
    }
    best.map(|b| b.1).filter(|p| p.pitch.is_finite() && p.roll.is_finite() && p.f.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a camera of this pose sees, a tenth of the pixels wrong.
    fn field(p: Pose, wrong: bool) -> Field {
        let (w, h) = (68, 40);
        let mut q = Field { w, h, up: vec![], upc: vec![0.8; w * h], lat: vec![], latc: vec![0.6; w * h] };
        for i in 0..w * h {
            let (x, y) = ((i % w) as f64 + 0.5 - w as f64 / 2.0, (i / w) as f64 + 0.5 - h as f64 / 2.0);
            let m = p.at(x, y);
            let odd = wrong && i / 7 % 10 == 0;
            q.up.push(if odd { [1.0, 0.0] } else { [m[0] as f32, m[1] as f32] });
            q.lat.push(if odd { 1.0 } else { m[2].asin() as f32 });
        }
        q
    }

    #[test]
    fn the_camera_comes_back_out_of_what_it_sees() {
        for (roll, pitch, f) in [(0.0, 0.0, 62.5), (0.05, -0.4, 37.5), (-0.3, 0.6, 87.5), (0.02, -1.2, 52.5)] {
            let want = Pose { roll, pitch, f };
            let p = fit(&field(want, false), None).unwrap();
            assert!((p.roll - roll).abs() < 1e-3 && (p.pitch - pitch).abs() < 1e-3 && (p.f / f - 1.0).abs() < 2e-3, "{want:?} {p:?}");
            let p = fit(&field(want, true), None).unwrap();
            assert!((p.roll - roll).abs() < 0.02 && (p.pitch - pitch).abs() < 0.02 && (p.f / f - 1.0).abs() < 0.06, "{want:?} {p:?}");
            let p = fit(&field(want, false), Some(f)).unwrap();
            assert!((p.pitch - pitch).abs() < 1e-3 && (p.f - f).abs() < 1e-6, "{want:?} {p:?}");
        }
    }

    #[test]
    fn nothing_to_see_is_no_camera() {
        let mut q = field(Pose { roll: 0.0, pitch: 0.0, f: 62.5 }, false);
        q.lat.iter_mut().for_each(|x| *x = f32::NAN);
        assert_eq!(fit(&q, None), None);
    }
}

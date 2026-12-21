// SPDX-License-Identifier: GPL-2.0-or-later
// Ported from Blender (source/blender/blenkernel/intern/colortools.cc and curve.cc),
// Copyright Blender Authors, GPL-2.0-or-later. Kiln as a whole is GPL-3.0-or-later.

//! RGB Curves: Blender's curve-map tables (auto Bezier handles, 256-step table, extrapolation), built on the
//! CPU and uploaded as a LUT.

use crate::ir::Curves;

const CM_RESOL: usize = 32;
const CM_TABLE: usize = 256;

/// One curve's evaluation table.
#[derive(Clone, Debug)]
pub struct CurveTable {
    pub min: f32,
    pub max: f32,
    /// 1 / table step.
    pub range: f32,
    pub y: Vec<f32>,
    pub ext_in: [f32; 2],
    pub ext_out: [f32; 2],
}

#[derive(Clone, Copy, Default)]
struct Bez {
    v: [[f32; 3]; 3],
}

fn len2(a: [f32; 2]) -> f32 {
    (a[0] * a[0] + a[1] * a[1]).sqrt()
}

fn len3(a: [f32; 3]) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// calchandle_curvemap for HD_AUTO handles.
fn calc_handle(b: &mut Bez, prev: Option<Bez>, next: Option<Bez>) {
    let p2 = b.v[1];
    let p1 = match prev {
        Some(p) => p.v[1],
        None => {
            let p3 = next.expect("curve needs 2 points").v[1];
            [2.0 * p2[0] - p3[0], 2.0 * p2[1] - p3[1], 0.0]
        }
    };
    let p3 = match next {
        Some(n) => n.v[1],
        None => [2.0 * p2[0] - p1[0], 2.0 * p2[1] - p1[1], 0.0],
    };
    let da = [p2[0] - p1[0], p2[1] - p1[1]];
    let db = [p3[0] - p2[0], p3[1] - p2[1]];
    let mut la = len2(da);
    let mut lb = len2(db);
    if la == 0.0 {
        la = 1.0;
    }
    if lb == 0.0 {
        lb = 1.0;
    }
    let t = [db[0] / lb + da[0] / la, db[1] / lb + da[1] / la];
    let len = len2(t) * 2.5614;
    if len != 0.0 {
        let la = la / len;
        b.v[0][0] = p2[0] - t[0] * la;
        b.v[0][1] = p2[1] - t[1] * la;
        let lb = lb / len;
        b.v[2][0] = p2[0] + t[0] * lb;
        b.v[2][1] = p2[1] + t[1] * lb;
    }
}

fn correct_bezpart(v1: [f32; 2], v2: &mut [f32; 2], v3: &mut [f32; 2], v4: [f32; 2]) {
    let h1 = [v1[0] - v2[0], v1[1] - v2[1]];
    let h2 = [v4[0] - v3[0], v4[1] - v3[1]];
    let len = v4[0] - v1[0];
    let len1 = h1[0].abs();
    let len2 = h2[0].abs();
    if len1 + len2 == 0.0 {
        return;
    }
    if len1 + len2 > len {
        let fac = len / (len1 + len2);
        v2[0] = v1[0] - fac * h1[0];
        v2[1] = v1[1] - fac * h1[1];
        v3[0] = v4[0] - fac * h2[0];
        v3[1] = v4[1] - fac * h2[1];
    }
}

fn forward_diff(q0: f32, q1: f32, q2: f32, q3: f32, out: &mut [f32], it: usize) {
    let f = it as f32;
    let rt0 = q0;
    let rt1 = 3.0 * (q1 - q0) / f;
    let f2 = f * f;
    let rt2 = 3.0 * (q0 - 2.0 * q1 + q2) / f2;
    let f3 = f2 * f;
    let rt3 = (q3 - q0 + 3.0 * (q1 - q2)) / f3;
    let (mut a, mut b, mut c) = (rt0, rt1 + rt2 + rt3, 2.0 * rt2 + 6.0 * rt3);
    let d = 6.0 * rt3;
    for o in out.iter_mut().take(it + 1) {
        *o = a;
        a += b;
        b += c;
        c += d;
    }
}

fn calc_extend(
    extrapolate: bool,
    ext_in: [f32; 2],
    ext_out: [f32; 2],
    x: f32,
    first: [f32; 2],
    last: [f32; 2],
) -> f32 {
    if x <= first[0] {
        if !extrapolate {
            return first[1];
        }
        if ext_in[0] == 0.0 {
            return first[1] + ext_in[1] * 10000.0;
        }
        return first[1] + ext_in[1] * (x - first[0]) / ext_in[0];
    }
    if x >= last[0] {
        if !extrapolate {
            return last[1];
        }
        if ext_out[0] == 0.0 {
            return last[1] - ext_out[1] * 10000.0;
        }
        return last[1] + ext_out[1] * (x - last[0]) / ext_out[0];
    }
    0.0
}

impl CurveTable {
    /// ffmpeg `curves` (`interp=natural`): a natural cubic spline through the points, flat outside
    /// them, clipped to 0..1, tabulated on 0..1 like [`CurveTable::new`].
    ///
    /// ```
    /// let t = kiln_comp::curves::CurveTable::natural(&[[0.0, 0.0], [0.5, 0.0], [1.0, 1.0]]);
    /// assert!((t.eval(false, 0.75) - 0.40625).abs() < 1e-3); // M1 = 6: 0.5 - 0.09375
    /// assert_eq!(t.eval(false, 0.25), 0.0); // the spline dips below 0 there: clipped
    /// ```
    pub fn natural(points: &[[f32; 2]]) -> CurveTable {
        let mut p: Vec<[f64; 2]> = points
            .iter()
            .map(|p| [p[0].clamp(0.0, 1.0) as f64, p[1].clamp(0.0, 1.0) as f64])
            .collect();
        p.sort_by(|a, b| a[0].total_cmp(&b[0]));
        p.dedup_by(|a, b| a[0] == b[0]);
        if p.is_empty() {
            p = vec![[0.0, 0.0], [1.0, 1.0]];
        }
        let n = p.len();
        // second derivatives (natural ends: 0), tridiagonal solve
        let mut m = vec![0f64; n];
        if n > 2 {
            let h: Vec<f64> = (0..n - 1).map(|i| p[i + 1][0] - p[i][0]).collect();
            let (mut c, mut d) = (vec![0f64; n], vec![0f64; n]);
            for i in 1..n - 1 {
                let r = 6.0 * ((p[i + 1][1] - p[i][1]) / h[i] - (p[i][1] - p[i - 1][1]) / h[i - 1]);
                let den = 2.0 * (h[i - 1] + h[i]) - h[i - 1] * c[i - 1];
                c[i] = h[i] / den;
                d[i] = (r - h[i - 1] * d[i - 1]) / den;
            }
            for i in (1..n - 1).rev() {
                m[i] = d[i] - c[i] * m[i + 1];
            }
        }
        let eval = |x: f64| -> f64 {
            if n == 1 || x <= p[0][0] {
                return p[0][1];
            }
            if x >= p[n - 1][0] {
                return p[n - 1][1];
            }
            let i = (0..n - 1).find(|&i| x <= p[i + 1][0]).unwrap_or(n - 2);
            let h = p[i + 1][0] - p[i][0];
            let (a, b) = ((p[i + 1][0] - x) / h, (x - p[i][0]) / h);
            a * p[i][1]
                + b * p[i + 1][1]
                + ((a * a * a - a) * m[i] + (b * b * b - b) * m[i + 1]) * h * h / 6.0
        };
        CurveTable {
            min: 0.0,
            max: 1.0,
            range: CM_TABLE as f32,
            y: (0..=CM_TABLE)
                .map(|i| eval(i as f64 / CM_TABLE as f64).clamp(0.0, 1.0) as f32)
                .collect(),
            // zero slope both ways: held flat
            ext_in: [1.0, 0.0],
            ext_out: [1.0, 0.0],
        }
    }

    /// curvemap_make_table (no wrapping, clip rect 0..1, auto handles).
    pub fn new(points: &[[f32; 2]], extrapolate: bool) -> CurveTable {
        let mut pts: Vec<[f32; 2]> = points
            .iter()
            .map(|p| [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0)])
            .collect();
        // BKE_curvemapping_changed: sort by x (CUMA_DO_CLIP clamps to the clip rect).
        pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let (mut min, mut max) = (0.0f32, 1.0f32);
        let n = pts.len().max(2);
        let mut bez = vec![Bez::default(); n];
        if pts.len() >= 2 {
            for (b, p) in bez.iter_mut().zip(&pts) {
                min = min.min(p[0]);
                max = max.max(p[0]);
                b.v[1] = [p[0], p[1], 0.0];
            }
        } else {
            min = 0.0;
            max = 0.0;
        }
        let table_range = max - min;
        for a in 0..n {
            let prev = (a > 0).then(|| bez[a - 1]);
            let next = (a + 1 < n).then(|| bez[a + 1]);
            calc_handle(&mut bez[a], prev, next);
        }
        if n > 2 {
            // First and last handles point to the nearest handle instead of the next point.
            let hlen = len3(sub3(bez[0].v[1], bez[0].v[2]));
            let mut vec = bez[1].v[0];
            vec[0] = vec[0].max(bez[0].v[1][0]);
            let vec = sub3(vec, bez[0].v[1]);
            let nlen = len3(vec);
            if nlen > f32::EPSILON {
                let vec = mul3(vec, hlen / nlen);
                bez[0].v[2] = add3(vec, bez[0].v[1]);
                bez[0].v[0] = sub3(bez[0].v[1], vec);
            }
            let a = n - 1;
            let hlen = len3(sub3(bez[a].v[1], bez[a].v[0]));
            let mut vec = bez[a - 1].v[2];
            vec[0] = vec[0].min(bez[a].v[1][0]);
            let vec = sub3(vec, bez[a].v[1]);
            let nlen = len3(vec);
            if nlen > f32::EPSILON {
                let vec = mul3(vec, hlen / nlen);
                bez[a].v[0] = add3(vec, bez[a].v[1]);
                bez[a].v[2] = sub3(bez[a].v[1], vec);
            }
        }
        let total = (n - 1) * CM_RESOL;
        let mut xs = vec![0.0f32; total];
        let mut ys = vec![0.0f32; total];
        for a in 0..n - 1 {
            let (s, e) = (bez[a], bez[a + 1]);
            let mut h1 = [s.v[2][0], s.v[2][1]];
            let mut h2 = [e.v[0][0], e.v[0][1]];
            correct_bezpart(
                [s.v[1][0], s.v[1][1]],
                &mut h1,
                &mut h2,
                [e.v[1][0], e.v[1][1]],
            );
            let o = a * CM_RESOL;
            forward_diff(
                s.v[1][0],
                h1[0],
                h2[0],
                e.v[1][0],
                &mut xs[o..o + CM_RESOL],
                CM_RESOL - 1,
            );
            forward_diff(
                s.v[1][1],
                h1[1],
                h2[1],
                e.v[1][1],
                &mut ys[o..o + CM_RESOL],
                CM_RESOL - 1,
            );
        }
        let mut ext_in = [
            bez[0].v[0][0] - bez[0].v[1][0],
            bez[0].v[0][1] - bez[0].v[1][1],
        ];
        let l = len2(ext_in);
        ext_in = [ext_in[0] / l, ext_in[1] / l];
        let la = n - 1;
        let mut ext_out = [
            bez[la].v[1][0] - bez[la].v[2][0],
            bez[la].v[1][1] - bez[la].v[2][1],
        ];
        let l = len2(ext_out);
        ext_out = [ext_out[0] / l, ext_out[1] / l];

        let step = table_range / CM_TABLE as f32;
        let range = 1.0 / step;
        let first = [xs[0], ys[0]];
        let last = [xs[total - 1], ys[total - 1]];
        let mut y = vec![0.0f32; CM_TABLE + 1];
        let mut pi = 0usize;
        for (a, ya) in y.iter_mut().enumerate() {
            let cur = min + step * a as f32;
            while cur >= xs[pi] && pi != total - 1 {
                pi += 1;
            }
            if pi == 0 || (pi == total - 1 && cur >= xs[pi]) {
                if (cur - xs[pi]).abs() <= 1e-6 {
                    *ya = ys[pi];
                } else {
                    *ya = calc_extend(extrapolate, ext_in, ext_out, cur, first, last);
                }
            } else {
                let mut f1 = xs[pi] - xs[pi - 1];
                let f2 = xs[pi] - cur;
                f1 = if f1 > f32::EPSILON { f2 / f1 } else { 0.0 };
                *ya = f1 * ys[pi - 1] + (1.0 - f1) * ys[pi];
            }
        }
        CurveTable {
            min,
            max,
            range,
            y,
            ext_in,
            ext_out,
        }
    }

    /// BKE_curvemap_evaluateF.
    pub fn eval(&self, extrapolate: bool, v: f32) -> f32 {
        let fi = (v - self.min) * self.range;
        let i = fi as i32;
        if fi < 0.0 || fi > CM_TABLE as f32 {
            return calc_extend(
                extrapolate,
                self.ext_in,
                self.ext_out,
                v,
                [self.min, self.y[0]],
                [self.min + CM_TABLE as f32 / self.range, self.y[CM_TABLE]],
            );
        }
        if i < 0 {
            return self.y[0];
        }
        if i >= CM_TABLE as i32 {
            return self.y[CM_TABLE];
        }
        let f = fi - i as f32;
        (1.0 - f) * self.y[i as usize] + f * self.y[i as usize + 1]
    }
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn mul3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

/// GPU LUT layout (vec4 per entry): `[0..=256]` table y for (R, G, B, C); then min, max, ext_in.x, ext_in.y,
/// ext_out.x, ext_out.y per curve.
///
/// Blender 5.3's compositor evaluates the combined curve first and the channel curve on its result,
/// `out.r = R(C(r))` (measured against Blender on a ramp; see the parity harness), so the tables are kept
/// separate and composed on the GPU.
pub const LUT_LEN: usize = CM_TABLE + 1 + 6;

/// Build the LUT for [`Curves`].
pub fn lut(c: &Curves) -> Vec<[f32; 4]> {
    let ex = c.extrapolate;
    let t: Vec<CurveTable> = [&c.r, &c.g, &c.b, &c.c]
        .iter()
        .map(|p| {
            if c.natural {
                CurveTable::natural(p)
            } else {
                CurveTable::new(p, ex)
            }
        })
        .collect();
    let mut out = vec![[0.0f32; 4]; LUT_LEN];
    for (k, ch) in t.iter().enumerate() {
        for (i, y) in ch.y.iter().enumerate() {
            out[i][k] = *y;
        }
        let b = CM_TABLE + 1;
        out[b][k] = ch.min;
        out[b + 1][k] = ch.min + CM_TABLE as f32 / ch.range;
        out[b + 2][k] = ch.ext_in[0];
        out[b + 3][k] = ch.ext_in[1];
        out[b + 4][k] = ch.ext_out[0];
        out[b + 5][k] = ch.ext_out[1];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_curve_is_identity() {
        let t = CurveTable::new(&[[0.0, 0.0], [1.0, 1.0]], true);
        for v in [0.0f32, 0.25, 0.5, 0.9, 1.0] {
            assert!(
                (t.eval(true, v) - v).abs() < 1e-4,
                "{v} -> {}",
                t.eval(true, v)
            );
        }
        // Extrapolates along the end slope.
        assert!((t.eval(true, 2.0) - 2.0).abs() < 1e-3);
        assert!((t.eval(false, 2.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn s_curve_monotone_and_bounded() {
        let t = CurveTable::new(&[[0.0, 0.0], [0.25, 0.15], [0.75, 0.85], [1.0, 1.0]], true);
        let mut last = -1.0;
        for i in 0..=100 {
            let y = t.eval(true, i as f32 / 100.0);
            assert!(y >= last - 1e-5);
            last = y;
        }
        assert!(t.eval(true, 0.25) < 0.2);
    }
}

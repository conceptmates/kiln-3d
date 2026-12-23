//! Colour ramps and curves as Blender evaluates them (BKE_colorband_evaluate, BKE_curvemapping with vector-free auto
//! handles).

/// A ramp at `t`; `interp` as `spec::INTERPS`.
pub fn ramp(st: &[(f32, [f32; 3])], interp: u8, t: f32) -> [f32; 3] {
    let n = st.len();
    let t = t.clamp(0.0, 1.0);
    let i = st.iter().position(|s| s.0 > t).unwrap_or(n);
    if i == 0 && interp < 3 {
        return st[0].1;
    }
    if i == n && interp < 3 {
        return st[n - 1].1;
    }
    // left / right stop, extended flat past the ends
    let at = |k: isize| st[k.clamp(0, n as isize - 1) as usize];
    let (l, r) = (at(i as isize - 1), at(i as isize));
    let (lp, rp) = (if i == 0 { 0.0 } else { l.0 }, if i == n { 1.0 } else { r.0 });
    let f = if rp - lp > 0.0 { ((t - lp) / (rp - lp)).clamp(0.0, 1.0) } else { 0.0 };
    let mix = |w: [f32; 4], c: [[f32; 3]; 4]| std::array::from_fn(|k| (0..4).map(|j| w[j] * c[j][k]).sum::<f32>().clamp(0.0, 1.0));
    match interp {
        1 => l.1,
        3 | 4 => {
            let c = [at(i as isize - 2).1, l.1, r.1, at(i as isize + 1).1];
            let (t2, t3) = (f * f, f * f * f);
            let w = if interp == 3 {
                let fc = 0.71;
                [-fc * t3 + 2.0 * fc * t2 - fc * f, (2.0 - fc) * t3 + (fc - 3.0) * t2 + 1.0, (fc - 2.0) * t3 + (3.0 - 2.0 * fc) * t2 + fc * f, fc * t3 - fc * t2]
            } else {
                [-t3 / 6.0 + 0.5 * t2 - 0.5 * f + 1.0 / 6.0, 0.5 * t3 - t2 + 2.0 / 3.0, -0.5 * t3 + 0.5 * t2 + 0.5 * f + 1.0 / 6.0, t3 / 6.0]
            };
            mix(w, c)
        }
        _ => {
            let f = if interp == 2 { f * f * (3.0 - 2.0 * f) } else { f };
            std::array::from_fn(|k| l.1[k] + (r.1[k] - l.1[k]) * f)
        }
    }
}

/// A float curve at `x`, flat past its ends.
pub fn curve(st: &[(f32, [f32; 3])], x: f32) -> f32 {
    let p: Vec<[f32; 2]> = st.iter().map(|s| [s.0, s.1[0]]).collect();
    let n = p.len();
    if x <= p[0][0] {
        return p[0][1];
    }
    if x >= p[n - 1][0] {
        return p[n - 1][1];
    }
    // auto handles (calchandle_curvemap)
    let mut h: Vec<([f32; 2], [f32; 2])> = (0..n)
        .map(|i| {
            let c = p[i];
            let prev = if i > 0 { p[i - 1] } else { [2.0 * c[0] - p[1][0], 2.0 * c[1] - p[1][1]] };
            let next = if i + 1 < n { p[i + 1] } else { [2.0 * c[0] - p[n - 2][0], 2.0 * c[1] - p[n - 2][1]] };
            let (a, b) = ([c[0] - prev[0], c[1] - prev[1]], [next[0] - c[0], next[1] - c[1]]);
            let (la, lb) = (a[0].hypot(a[1]).max(1e-9), b[0].hypot(b[1]).max(1e-9));
            let t = [b[0] / lb + a[0] / la, b[1] / lb + a[1] / la];
            let len = t[0].hypot(t[1]) * 2.5614;
            if len == 0.0 {
                return (c, c);
            }
            let (ka, kb) = (la / len, lb / len);
            ([c[0] - t[0] * ka, c[1] - t[1] * ka], [c[0] + t[0] * kb, c[1] + t[1] * kb])
        })
        .collect();
    if n > 2 {
        // the end handles point at their neighbour's handle (curvemap_make_table)
        let aim = |c: [f32; 2], own: [f32; 2], mut to: [f32; 2], first: bool| {
            to[0] = if first { to[0].max(c[0]) } else { to[0].min(c[0]) };
            let (v, len) = ([to[0] - c[0], to[1] - c[1]], (own[0] - c[0]).hypot(own[1] - c[1]));
            let l = v[0].hypot(v[1]);
            if l > f32::EPSILON { [c[0] + v[0] * len / l, c[1] + v[1] * len / l] } else { own }
        };
        h[0].1 = aim(p[0], h[0].1, h[1].0, true);
        h[n - 1].0 = aim(p[n - 1], h[n - 1].0, h[n - 2].1, false);
    }
    let i = (1..n).find(|&i| x <= p[i][0]).unwrap_or(n - 1);
    let (a, mut b, mut c, d) = (p[i - 1], h[i - 1].1, h[i].0, p[i]);
    if n == 2 {
        // two points: a straight line
        b = a;
        c = d;
    }
    // keep x monotonic (correct_bezpart)
    let len = d[0] - a[0];
    let (l1, l2) = ((a[0] - b[0]).abs(), (d[0] - c[0]).abs());
    if l1 + l2 > len {
        let f = len / (l1 + l2);
        b = [a[0] - f * (a[0] - b[0]), a[1] - f * (a[1] - b[1])];
        c = [d[0] - f * (d[0] - c[0]), d[1] - f * (d[1] - c[1])];
    }
    let bz = |k: usize, t: f32| {
        let u = 1.0 - t;
        u * u * u * a[k] + 3.0 * u * u * t * b[k] + 3.0 * u * t * t * c[k] + t * t * t * d[k]
    };
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..32 {
        let m = 0.5 * (lo + hi);
        if bz(0, m) < x { lo = m } else { hi = m }
    }
    bz(1, 0.5 * (lo + hi))
}

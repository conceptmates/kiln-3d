// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! What the lens and the film add to a picture: noise, dark corners, the glow round lights, colour fringes. All of it is measured in the
//! picture itself, in its own pixels; the same is measured in ours, and what differs has a line of Kiln that repairs it.
use kiln_io::seen::Shown;
use rayon::prelude::*;

/// Pixels of the longer side that sizes are told for.
const LONG: f32 = 1920.0;
/// How far from a bright part its glow is read, pixels of 1920.
const RINGS: [f32; 5] = [4.0, 8.0, 16.0, 32.0, 64.0];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Glass {
    /// Noise where nothing is drawn. None: no part of the picture is that plain.
    pub grain: Option<Grain>,
    /// Stops of light that the corners are under the middle: upper left, upper right, lower left, lower right.
    pub corners: [f32; 4],
    /// Light (white is 1; red, green, blue) at some distances from its bright parts. None: nothing bright with dark beside it.
    pub glow: Option<[[f32; 3]; 5]>,
    /// Pixels that red lies further out than blue in the corners, under 0 further in. None: not enough edges.
    pub fringe: Option<f32>,
}

/// Noise as Kiln's `comp .. grain` makes it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Grain {
    /// Its spread in stops of light.
    pub much: f32,
    /// Pixels of a grain, `size=`.
    pub size: f32,
    /// 0: grey, 1: every colour has its own.
    pub color: f32,
    /// The `amount=` that makes as much.
    pub amount: f32,
}

fn luma(c: [u8; 3]) -> f32 {
    0.2126 * f32::from(c[0]) + 0.7152 * f32::from(c[1]) + 0.0722 * f32::from(c[2])
}

fn lin(v: f32) -> f32 {
    let v = v / 255.0;
    if v > 0.040_45 { ((v + 0.055) / 1.055).powf(2.4) } else { v / 12.92 }
}

/// How many of the 255 steps one stop of light is at `v`.
fn stop(v: f32) -> f32 {
    let l = lin(v);
    // d(shown)/d(light) times d(light)/d(stop)
    255.0 * 1.055 / 2.4 * l.powf(1.0 / 2.4 - 1.0) * l * std::f32::consts::LN_2
}

fn rank(v: &mut [f32], q: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let i = ((v.len() - 1) as f32 * q).round() as usize;
    *v.select_nth_unstable_by(i, f32::total_cmp).1
}

/// Side of the fields that noise is looked for in.
const FIELD: usize = 32;

/// Takes the mean and the slope out of a field of N x N, so that a soft shade does not count as noise.
fn plain(v: &mut [f32; FIELD * FIELD]) -> f32 {
    let n = (FIELD * FIELD) as f32;
    let c = (FIELD - 1) as f32 / 2.0;
    let (mut m, mut x, mut y) = (0.0, 0.0, 0.0);
    for (i, a) in v.iter().enumerate() {
        m += a;
        x += a * ((i % FIELD) as f32 - c);
        y += a * ((i / FIELD) as f32 - c);
    }
    let all = n * (FIELD * FIELD - 1) as f32 / 12.0;
    let (m, x, y) = (m / n, x / all, y / all);
    for (i, a) in v.iter_mut().enumerate() {
        *a -= m + x * ((i % FIELD) as f32 - c) + y * ((i / FIELD) as f32 - c);
    }
    m
}

/// Mean square of the means of `k` x `k` pixels.
fn power(v: &[f32; FIELD * FIELD], k: usize) -> f32 {
    let n = FIELD / k;
    let mut sum = 0.0;
    for by in 0..n {
        for bx in 0..n {
            let mut m = 0.0;
            for y in by * k..by * k + k {
                m += v[y * FIELD + bx * k..y * FIELD + bx * k + k].iter().sum::<f32>();
            }
            sum += (m / (k * k) as f32).powi(2);
        }
    }
    sum / (n * n) as f32
}

/// Kiln's `grain amount=1` in a picture 1920 wide, for each `size=`: its spread in stops and which part of its power is left in the
/// means of 2 x 2 and of 4 x 4 pixels, first with `color=0`, then with `color=1` (measured with examples/glass.rs).
const SIZES: [(f32, [[f32; 3]; 2]); 8] = [
    (1.0, [[0.156, 0.285, 0.065], [0.138, 0.201, 0.039]]),
    (1.3, [[0.198, 0.302, 0.073], [0.143, 0.204, 0.037]]),
    (1.6, [[0.197, 0.375, 0.099], [0.143, 0.254, 0.047]]),
    (2.0, [[0.208, 0.336, 0.104], [0.145, 0.299, 0.051]]),
    (2.5, [[0.195, 0.530, 0.181], [0.143, 0.429, 0.092]]),
    (3.0, [[0.195, 0.601, 0.232], [0.142, 0.512, 0.140]]),
    (4.0, [[0.190, 0.741, 0.281], [0.141, 0.643, 0.217]]),
    (6.0, [[0.183, 0.810, 0.488], [0.137, 0.780, 0.433]]),
];

/// The power of Kiln's grain of this size and colour (`amount=1`) in single pixels, in 2 x 2 and in 4 x 4.
fn kilns(size: f32, color: f32) -> [f32; 3] {
    let i = SIZES.iter().rposition(|r| r.0 <= size).unwrap_or(0).min(SIZES.len() - 2);
    let (a, b) = (SIZES[i], SIZES[i + 1]);
    let k = ((size - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    // red keeps the grey noise, green and blue turn to their own by `color`
    let w = [(1.0 - 0.787 * color).powi(2) - 0.045 * color * color, color * color];
    let of = |r: &[[f32; 3]; 2], j: usize| (0..2).map(|c| w[c] * r[c][0].powi(2) * if j == 0 { 1.0 } else { r[c][j] }).sum::<f32>();
    std::array::from_fn(|j| of(&a.1, j) + (of(&b.1, j) - of(&a.1, j)) * k)
}

/// Noise in the plainest fields of a picture, squared stops: that of single pixels, of 2 x 2, of 4 x 4, and of its colours in 2 x 2.
pub fn spread(s: &Shown) -> Option<[f32; 4]> {
    let (nx, ny) = (s.w / FIELD, s.h / FIELD);
    // each: how much is drawn there, then its noise in single pixels, in 2 x 2, in 4 x 4, and that of its colours in 2 x 2
    let mut all: Vec<[f32; 5]> = (0..nx * ny)
        .into_par_iter()
        .filter_map(|b| {
            let (x0, y0) = (b % nx * FIELD, b / nx * FIELD);
            let at = |i: usize| s.px[(y0 + i / FIELD) * s.w + x0 + i % FIELD];
            let mut l: [f32; FIELD * FIELD] = std::array::from_fn(|i| luma(at(i)));
            let m = plain(&mut l);
            // in black and white the noise is cut off
            if !(36.0..228.0).contains(&m) {
                return None;
            }
            // every value is a whole number, and that is noise too: 1/12 in each colour, and less of it in more pixels
            let own = |sum: f32, k: usize, whole: f32| (sum - whole / (k * k) as f32).max(0.0) / stop(m).powi(2);
            let c = [(0, 0.095), (2, 0.118)].map(|(k, whole)| {
                let mut c: [f32; FIELD * FIELD] = std::array::from_fn(|i| f32::from(at(i)[k]) - luma(at(i)));
                plain(&mut c);
                own(power(&c, 2), 2, whole)
            });
            let l = [8, 1, 2, 4].map(|k| own(power(&l, k), k, 0.047));
            Some([l[0], l[1], l[2], l[3], (c[0] + c[1]) / 2.0])
        })
        .collect();
    if all.len() < 24 {
        return None;
    }
    all.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
    let few = &all[..(all.len() / 8).max(12)];
    let mid = |k: usize| rank(&mut few.iter().map(|f| f[k]).collect::<Vec<_>>(), 0.5);
    let [far, one, two, four, tint] = [0, 1, 2, 3, 4].map(mid);
    // what is drawn is as strong in large as in small; noise is not
    (far <= 0.45 * four).then_some([one, two, four, tint])
}

fn grain(s: &Shown) -> Option<Grain> {
    let [one, two, four, tint] = spread(s)?;
    if one < 1e-8 {
        return Some(Grain { size: 1.0, ..Grain::default() });
    }
    // red keeps the grey noise, green and blue turn to their own by `color` c. So 1 - 1.575 c + 1.137 c² of the grey one is left, and red
    // and blue are beside it by 1.277 c², the mean of both
    let q = tint / two.max(1e-12) / 1.277;
    let color = (2.0 * q / (1.575 * q + ((1.575 * q).powi(2) + 4.0 * q * (1.0 - 1.137 * q)).max(0.0).sqrt()).max(1e-6)).clamp(0.0, 1.0);
    let color = if color < 0.1 { 0.0 } else { color };
    // the size of which as much is left in larger pixels, in both
    let off = |size: f32| {
        let [k1, k2, k4] = kilns(size, color);
        ((two / one * k1 / k2).max(1e-3).ln()).powi(2) + ((four / one * k1 / k4).max(1e-3).ln()).powi(2)
    };
    let size = (10..=60).map(|i| i as f32 / 10.0).min_by(|a, b| off(*a).total_cmp(&off(*b))).unwrap_or(1.0);
    Some(Grain { much: one.sqrt(), size: size * LONG / s.w.max(s.h) as f32, color, amount: (one / kilns(size, color)[0]).sqrt() })
}

/// Stops that the corners are under the middle.
fn corners(s: &Shown) -> [f32; 4] {
    let mean = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let (a, b) = ((x0 * s.w as f32) as usize, ((x1 * s.w as f32) as usize).min(s.w));
        let rows = (y0 * s.h as f32) as usize..((y1 * s.h as f32) as usize).min(s.h);
        let (mut sum, mut n) = (0.0f32, 0.0f32);
        for y in rows.step_by(2) {
            for x in (a..b).step_by(2) {
                sum += lin(luma(s.px[y * s.w + x])).max(1e-3).log2();
                n += 1.0;
            }
        }
        sum / n.max(1.0)
    };
    let mid = mean(0.3, 0.3, 0.7, 0.7);
    [[0.0, 0.0], [0.88, 0.0], [0.0, 0.88], [0.88, 0.88]].map(|[x, y]| mid - mean(x, y, x + 0.12, y + 0.12))
}

/// Light round bright parts, where it is dark beside them.
fn glow(s: &Shown) -> Option<[[f32; 3]; 5]> {
    let small = s.clone().fit(480);
    let (w, h) = (small.w, small.h);
    let k = w.max(h) as f32 / LONG;
    let l: Vec<[f32; 3]> = small.px.iter().map(|c| c.map(|v| lin(f32::from(v)))).collect();
    let y = |i: usize| 0.2126 * l[i][0] + 0.7152 * l[i][1] + 0.0722 * l[i][2];
    // how far the next bright part is: there and back over the picture
    let mut far: Vec<f32> = (0..w * h).map(|i| if y(i) > 0.82 { 0.0 } else { 1e9 }).collect();
    if far.iter().filter(|f| **f == 0.0).count() < 6 {
        return None;
    }
    let near = |far: &mut Vec<f32>, i: usize, d: [(isize, isize); 4]| {
        let (x, y) = ((i % w) as isize, (i / w) as isize);
        for (dx, dy) in d {
            let (a, b) = (x + dx, y + dy);
            if a >= 0 && b >= 0 && a < w as isize && b < h as isize {
                let step = if dx != 0 && dy != 0 { std::f32::consts::SQRT_2 } else { 1.0 };
                far[i] = far[i].min(far[b as usize * w + a as usize] + step);
            }
        }
    };
    (0..w * h).for_each(|i| near(&mut far, i, [(-1, 0), (-1, -1), (0, -1), (1, -1)]));
    (0..w * h).rev().for_each(|i| near(&mut far, i, [(1, 0), (1, 1), (0, 1), (-1, 1)]));
    let ring = |r: f32| {
        let r = r * k;
        let mut v: Vec<usize> = (0..w * h).filter(|i| (r * 0.7..r * 1.4 + 0.3).contains(&far[*i])).collect();
        // the dark side only: a white wall beside a lamp is no glow
        v.sort_unstable_by(|a, b| y(*a).total_cmp(&y(*b)));
        let v = &v[..v.len() * 3 / 10];
        (v.len() >= 8).then(|| [0, 1, 2].map(|c| v.iter().map(|i| l[*i][c]).sum::<f32>() / v.len() as f32))
    };
    let mut out = [[0.0; 3]; 5];
    for (o, r) in out.iter_mut().zip(RINGS) {
        *o = ring(r)?;
    }
    (out[4][1] < 0.2).then_some(out)
}

/// How far red lies outside of blue in the corners, if that grows from the middle as it does with Kiln's `lens dispersion`. In fields with
/// edges green is moved along the way out until it is most like red, and most like blue.
fn fringe(s: &Shown) -> Option<f32> {
    // a lens does it everywhere alike; a drawing whose lines have a colour does it here so and there so
    let [low, mid, high] = fringes(s)?;
    (mid.abs() < 0.5 || low * high > 0.0 && (high - low).abs() < 1.2 * mid.abs() + 0.5).then_some(mid)
}

/// What a quarter, half and three quarters of all places say of it.
pub fn fringes(s: &Shown) -> Option<[f32; 3]> {
    const N: usize = 24;
    // quarters of a pixel, so many both ways
    const WAY: i32 = 16;
    // half as wide: a film keeps its colours in every second pixel
    let s = s.clone().fit(LONG as usize / 2 * s.w / s.w.max(s.h));
    let (w, h) = (s.w, s.h);
    if w.min(h) < 4 * N {
        return None;
    }
    // and a little softer, so that part of a pixel counts as that part
    let px: Vec<[f32; 3]> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let mut c = [0.0; 3];
            for (j, a) in [(y.max(1) - 1, 0.25), (y, 0.5), ((y + 1).min(h - 1), 0.25)] {
                for (i, b) in [(x.max(1) - 1, 0.25), (x, 0.5), ((x + 1).min(w - 1), 0.25)] {
                    let p = s.px[j * w + i];
                    (0..3).for_each(|k| c[k] += a * b * f32::from(p[k]));
                }
            }
            c
        })
        .collect();
    let (cx, cy) = ((w - 1) as f32 / 2.0, (h - 1) as f32 / 2.0);
    let green = |x: f32, y: f32| {
        let (x, y) = (x.clamp(0.0, 2.0 * cx), y.clamp(0.0, 2.0 * cy));
        let (i, j) = ((x as usize).min(w - 2), (y as usize).min(h - 2));
        let (a, b) = (x - i as f32, y - j as f32);
        let v = |i: usize, j: usize| px[j * w + i][1];
        (v(i, j) * (1.0 - a) + v(i + 1, j) * a) * (1.0 - b) + (v(i, j + 1) * (1.0 - a) + v(i + 1, j + 1) * a) * b
    };
    // each: pixels that red is outside of blue there, the part of what it is in the corners that this should be, how sure
    let mut all: Vec<[f32; 3]> = (0..(w / N) * (h / N))
        .into_par_iter()
        .filter_map(|b| {
            let (x0, y0) = (b % (w / N) * N, b / (w / N) * N);
            let at: Vec<[f32; 4]> = (0..N * N)
                .map(|i| {
                    let (x, y) = ((x0 + i % N) as f32, (y0 + i / N) as f32);
                    let r = (x - cx).hypot(y - cy).max(1.0);
                    [x, y, (x - cx) / r, (y - cy) / r]
                })
                .collect();
            let n = (N * N) as f32;
            // edges that go across the way out
            if at.iter().map(|[x, y, a, b]| (green(x + a, y + b) - green(x - a, y - b)).powi(2) / 4.0).sum::<f32>() < 4.0 * n {
                return None;
            }
            let own = [0, 2].map(|k| {
                let v: Vec<f32> = at.iter().map(|p| px[p[1] as usize * w + p[0] as usize][k]).collect();
                let m = v.iter().sum::<f32>() / n;
                let v: Vec<f32> = v.iter().map(|x| x - m).collect();
                let all = v.iter().map(|x| x * x).sum::<f32>();
                (v, all)
            });
            // how like green is to red and to blue, moved out so far
            let like: Vec<[f32; 2]> = (-WAY..=WAY)
                .map(|t| {
                    let t = t as f32 / 4.0;
                    let g: Vec<f32> = at.iter().map(|[x, y, a, b]| green(x - t * a, y - t * b)).collect();
                    let m = g.iter().sum::<f32>() / n;
                    let gg = g.iter().map(|x| (x - m).powi(2)).sum::<f32>();
                    [0, 1].map(|k| {
                        let cg: f32 = own[k].0.iter().zip(&g).map(|(c, g)| c * (g - m)).sum();
                        cg.max(0.0).powi(2) / (gg * own[k].1).max(1e-3)
                    })
                })
                .collect();
            let best = [0, 1].map(|k| {
                let i = (1..like.len() - 1).max_by(|a, b| like[*a][k].total_cmp(&like[*b][k]))?;
                let [a, b, c] = [i - 1, i, i + 1].map(|i| like[i][k]);
                let bend = 2.0 * b - a - c;
                // the two colours must have the same edges
                (b > 0.9 && b > a && b > c).then_some([(i as f32 - WAY as f32 + (c - a) / (2.0 * bend)) / 4.0, bend / (1.002 - b)])
            });
            let [red, blue] = [best[0]?, best[1]?];
            let (x, y) = ((x0 as f32 + 11.5 - cx) / cx, (y0 as f32 + 11.5 - cy) / cy);
            let part = (x * cx).hypot(y * cy) / cx.hypot(cy) * (x * x + y * y) / 2.0;
            (part > 0.02).then(|| [red[0] - blue[0], part, red[1].min(blue[1])])
        })
        .collect();
    // nothing to see in the outer parts
    if all.iter().filter(|a| a[1] > 0.15).count() < 10 {
        return None;
    }
    // the middle one of all, those that show more of it count more
    all.sort_unstable_by(|a, b| (a[0] / a[1]).total_cmp(&(b[0] / b[1])));
    let much = |a: &[f32; 3]| a[1] * a[2].sqrt();
    let full = all.iter().map(much).sum::<f32>();
    let up_to = |part: f32| {
        let mut sum = 0.0;
        let a = all.iter().find(|a| { sum += much(a); sum >= part * full }).unwrap_or(&all[0]);
        a[0] / a[1] * LONG / w.max(h) as f32
    };
    Some([0.25, 0.5, 0.75].map(up_to))
}

impl Glass {
    /// All of it in one row, `nan` for what is not known, and back.
    pub fn numbers(&self) -> Vec<f32> {
        let g = self.grain.map_or([f32::NAN; 4], |g| [g.much, g.size, g.color, g.amount]);
        let glow = self.glow.unwrap_or([[f32::NAN; 3]; 5]);
        g.iter().chain(&self.corners).chain(&[self.fringe.unwrap_or(f32::NAN)]).chain(glow.as_flattened()).copied().collect()
    }

    pub fn from(v: &[f32]) -> Option<Glass> {
        let v: &[f32; 24] = v.try_into().ok()?;
        let known = |x: f32| x.is_finite();
        Some(Glass {
            grain: known(v[0]).then(|| Grain { much: v[0], size: v[1], color: v[2], amount: v[3] }),
            corners: [v[4], v[5], v[6], v[7]],
            fringe: known(v[8]).then_some(v[8]),
            glow: known(v[9]).then(|| std::array::from_fn(|r| std::array::from_fn(|c| v[9 + r * 3 + c]))),
        })
    }

    /// `s`: a picture in its own pixels.
    pub fn of(s: &Shown) -> Glass {
        let ((grain, corners), (glow, fringe)) = rayon::join(|| rayon::join(|| grain(s), || corners(s)), || rayon::join(|| glow(s), || fringe(s)));
        Glass { grain, corners, glow, fringe }
    }
}

/// The middle one of what is known.
fn mid(v: impl Iterator<Item = f32>) -> Option<f32> {
    let mut v: Vec<f32> = v.filter(|x| x.is_finite()).collect();
    (!v.is_empty()).then(|| rank(&mut v, 0.5))
}

/// Pixels (of 1920) that red lies inside of blue in the corners with `lens dispersion=0.01`: that is the one way round Kiln draws it.
const FRINGE: f32 = 7.3;
/// Less noise than this nobody sees, stops.
const CLEAN: f32 = 0.012;

fn size_word(g: &Grain) -> String {
    format!("{}, grains of {:.1} px", if g.color > 0.45 { "coloured" } else if g.color > 0.15 { "a little coloured" } else { "grey" }, g.size)
}

fn line(g: &Grain) -> String {
    format!("`comp Film grain amount={:.2} size={:.1} color={:.1}`", g.amount.max(0.01), g.size, g.color)
}

/// Where red is in the corners, from blue.
fn shifted(f: f32) -> String {
    format!("{:.1} px {}", f.abs(), if f > 0.0 { "further out" } else { "further in" })
}

/// What makes fringes like these, red so many pixels further out than blue.
fn edge(f: f32) -> String {
    if f < 0.0 { format!("`comp Edge lens dispersion={:.4}`", -f / FRINGE * 0.01) } else { "Kiln's `lens dispersion` makes it the other way round, so leave it".into() }
}

/// The noise of a film: the middle of its shots.
pub fn noise<'a>(all: impl Iterator<Item = &'a Glass>) -> Option<Grain> {
    let v: Vec<Grain> = all.filter_map(|g| g.grain).collect();
    let of = |f: fn(&Grain) -> f32| mid(v.iter().map(f));
    Some(Grain { much: of(|g| g.much)?, size: of(|g| g.size)?, color: of(|g| g.color)?, amount: of(|g| g.amount)? })
}

/// What the lens and the film of the real pictures add, for who builds them again. Empty: nothing that shows.
pub fn said(all: &[&Glass]) -> Vec<String> {
    let mut out = vec![];
    if let Some(g) = noise(all.iter().copied()).filter(|g| g.much > CLEAN) {
        out.push(format!("noise {:.3} stops, {}: {}", g.much, size_word(&g), line(&g)));
    }
    if let Some(f) = mid(all.iter().filter_map(|g| g.fringe)).filter(|f| f.abs() > 0.8) {
        out.push(format!("colour fringes, red {} than blue in the corners: {}", shifted(f), edge(f)));
    }
    out
}

/// What lens and film add to the real pictures and not to ours, or the other way round: pairs of the same moments, real and ours. `same`:
/// their pixels look the same, so there is no other light in the corners or round what is bright.
pub fn apart(all: &[(Glass, Glass)], same: bool) -> Vec<String> {
    let mut out = vec![];
    let both: Vec<(Grain, Grain)> = all.iter().filter_map(|(a, b)| a.grain.zip(b.grain)).collect();
    let real = mid(both.iter().map(|g| g.0.much));
    if let (Some(r), Some(m)) = (real, mid(both.iter().map(|g| g.1.much))) {
        let of = |f: fn(&Grain) -> f32| mid(both.iter().map(|g| f(&g.0))).unwrap_or(0.0);
        let g = Grain { much: r, size: of(|g| g.size), color: of(|g| g.color), amount: of(|g| g.amount) };
        if r > 1.4 * m + 0.006 && r > CLEAN {
            // noise on noise adds as squares
            let more = Grain { amount: g.amount * (1.0 - (m / r).powi(2)).sqrt(), ..g };
            out.push(format!("noise {m:.3} stops, real {r:.3} ({}): {}", size_word(&g), line(&more)));
        } else if m > 1.4 * r + 0.008 {
            out.push(format!("noise {m:.3} stops, real only {r:.3}: less `comp grain`, or more samples"));
        }
    }
    let d: Vec<f32> = all.iter().flat_map(|(a, b)| (0..4).map(move |k| a.corners[k] - b.corners[k])).collect();
    if let Some(m) = mid(d.iter().copied()).filter(|m| m.abs() > 0.2 && !same) {
        // a lens does it in all corners of all shots
        let same = d.iter().filter(|x| **x * m.signum() > 0.1).count();
        if all.len() >= 2 && same * 4 >= d.len() * 3 {
            out.push(if m > 0.0 {
                format!("corners {m:.1} stops too light: `comp Corners vignette amount={:.2}`", (1.15 * (1.0 - 0.5f32.powf(m))).min(0.9))
            } else {
                format!("corners {:.1} stops too dark: less `vignette`, or more light there", -m)
            });
        }
    }
    let rings: Vec<_> = all.iter().filter_map(|(a, b)| a.glow.zip(b.glow)).collect();
    let ring = |k: usize, c: usize| [mid(rings.iter().map(|g| g.0[k][c])).unwrap_or(0.0), mid(rings.iter().map(|g| g.1[k][c])).unwrap_or(0.0)];
    let light: Vec<[f32; 2]> = (0..5).map(|k| { let [r, g, b] = [0, 1, 2].map(|c| ring(k, c)); [0, 1].map(|i| 0.2126 * r[i] + 0.7152 * g[i] + 0.0722 * b[i]) }).collect();
    if !rings.is_empty() && !same {
        let more = light[1..4].iter().filter(|l| l[0] > 1.5 * l[1] + 0.02).count();
        let less = light[1..4].iter().filter(|l| l[1] > 1.5 * l[0] + 0.02).count();
        let say = |i: usize| light[1..4].iter().map(|l| format!("{:.0}", l[i] * 100.0)).collect::<Vec<_>>().join("/");
        if more >= 2 {
            let [red, blue] = [ring(2, 0)[0] - ring(2, 0)[1], ring(2, 2)[0] - ring(2, 2)[1]];
            let how = if red > 2.0 * blue.max(0.005) { "red-orange, as film does: `comp Glow halation strength=0.5`".into() } else { format!("`comp Glow glare type=bloom threshold=1 strength={:.1} size=0.5`", ((light[2][0] - light[2][1]) * 3.0).clamp(0.2, 1.5)) };
            out.push(format!("light round bright parts {}% at 8/16/32 px, real {}%: {how}", say(1), say(0)));
        } else if less >= 2 {
            out.push(format!("light round bright parts {}% at 8/16/32 px, real {}%: less `bloom`, or a higher threshold=", say(1), say(0)));
        }
    }
    let [r, m] = [mid(all.iter().filter_map(|g| g.0.fringe)), mid(all.iter().filter_map(|g| g.1.fringe))];
    if let Some((r, m)) = r.zip(m).filter(|(r, m)| (r - m).abs() > 0.8) {
        let how = if r.abs() < 0.8 { "none, so less `lens dispersion`".into() } else { edge(r) };
        out.push(format!("colour fringes: in the corners red is {} than blue, real {}: {how}", shifted(m), shifted(r)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same numbers every time, -1 to 1.
    fn dice(seed: u32) -> impl FnMut() -> f32 {
        let mut x = seed;
        move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as f32 / 8_388_608.0 - 1.0
        }
    }

    /// A shaded wall with some boxes on it. `f` changes what a pixel shows.
    fn wall(w: usize, h: usize, mut f: impl FnMut(usize, usize, [f32; 3]) -> [f32; 3]) -> Shown {
        let px = (0..w * h).map(|i| {
            let (x, y) = (i % w, i / w);
            let base = 90.0 + 60.0 * x as f32 / w as f32 + 20.0 * y as f32 / h as f32;
            let c = if (x / 90 + y / 70) % 5 == 0 { [base * 1.4, base * 1.2, base * 0.7] } else { [base; 3] };
            f(x, y, c).map(|v| v.round().clamp(0.0, 255.0) as u8)
        });
        Shown { w, h, px: px.collect() }
    }

    #[test]
    fn noise_is_measured_where_nothing_is_drawn() {
        let clean = Glass::of(&wall(960, 540, |_, _, c| c)).grain.unwrap();
        assert!(clean.much < 0.012, "{clean:?}");
        for (much, coloured) in [(0.05f32, false), (0.15, false), (0.1, true)] {
            let mut r = dice(5);
            // even numbers from -1 to 1 spread by 0.577
            let g = Glass::of(&wall(960, 540, |_, _, c| { let one = r(); c.map(|v| { let n = if coloured { r() } else { one }; let s = n * much / 0.577; (lin(v) * s.exp2()).powf(1.0 / 2.4).mul_add(1.055, -0.055) * 255.0 }) })).grain.unwrap();
            // three noises of their own make a smaller one together
            let want = if coloured { much * 0.75 } else { much };
            assert!((g.much / want - 1.0).abs() < 0.15, "{much} {coloured}: {g:?}");
            // of Kiln's sizes 1.7 is most like coloured noise of single pixels
            assert!(if coloured { g.color > 0.9 && g.size * 0.5 < 1.9 } else { g.color == 0.0 && g.size * 0.5 < 1.1 }, "{g:?}");
            let made = kilns(g.size * 0.5, g.color)[0].sqrt() * g.amount;
            assert!((made / g.much - 1.0).abs() < 0.02, "{made} {g:?}");
        }
        // leaves everywhere are no noise
        let leaves = wall(960, 540, |x, y, c| c.map(|v| v + 25.0 * ((x as f32 / 7.0).sin() * (y as f32 / 9.0).cos() + (x as f32 / 23.0 + y as f32 / 31.0).sin())));
        assert!(Glass::of(&leaves).grain.is_none_or(|g| g.much < 0.02));
    }

    #[test]
    fn fringes_corners_and_glow_are_measured_and_told() {
        let (w, h) = (1920, 1080);
        let picture = |f: f32, dark: f32, glow: f32| {
            let at = |x: f32, y: f32, c: usize| {
                // edges a pixel and a half wide, as a lens draws them
                let (i, j) = (x / 41.3, y / 37.7);
                let soft = |v: f32, side: f32| (v.rem_euclid(1.0) * side / 1.5).min(1.0);
                let on = |i: f32, j: f32| f32::from(u8::from((i.floor() as i32 * 7 + j.floor() as i32 * 5).rem_euclid(3) == 0));
                let (a, b) = (soft(i, 41.3), soft(j, 37.7));
                let on = (on(i - 1.0, j - 1.0) * (1.0 - a) + on(i, j - 1.0) * a) * (1.0 - b) + (on(i - 1.0, j) * (1.0 - a) + on(i, j) * a) * b;
                let v = [60.0, 50.0, 45.0][c] + [90.0, 80.0, 75.0][c] * on;
                let lamp = (x - 900.0).hypot(y - 500.0);
                let v = if lamp < 40.0 { 255.0 } else if lamp < 170.0 { 8.0 } else { v };
                let near = if lamp < 40.0 { 0.0 } else { glow * 255.0 * (-(lamp - 40.0) / 25.0).exp() };
                v + near
            };
            let (cx, cy) = (959.5f32, 539.5f32);
            let far = cx.hypot(cy);
            Shown { w, h, px: (0..w * h).map(|i| {
                let (x, y) = ((i % w) as f32 - cx, (i / w) as f32 - cy);
                let k = 1.0 - dark * (x.hypot(y) / far).powi(2);
                let out = ((x / cx).powi(2) + (y / cy).powi(2)) / 2.0;
                std::array::from_fn(|c| {
                    // red a little larger, blue a little smaller, more so further out; four samples a pixel
                    let s = 1.0 - [f, 0.0, -f][c] / 2.0 / far * out;
                    let v = [-0.25f32, 0.25].iter().flat_map(|a| [-0.25f32, 0.25].map(|b| at(cx + (x + a) * s, cy + (y + b) * s, c))).sum::<f32>() / 4.0;
                    (v * k).clamp(0.0, 255.0) as u8
                })
            }).collect() }
        };
        let plain = Glass::of(&picture(0.0, 0.0, 0.0));
        assert!(plain.fringe.unwrap().abs() < 0.2, "{plain:?}");
        for f in [1.5, 3.0, -2.0, -9.0] {
            let g = Glass::of(&picture(f, 0.0, 0.0));
            assert!((g.fringe.unwrap() - f).abs() < 0.1 * f.abs() + 0.15, "{f}: {:?}", g.fringe);
        }
        let film = Glass::of(&picture(-2.2, 0.5, 0.4));
        let t = apart(&[(film, plain), (film, plain)], false).join("\n");
        assert!(t.contains("vignette amount=") && t.contains("lens dispersion=0.00") && t.contains("type=bloom"), "{t}");
        let t = apart(&[(plain, film), (plain, film)], false).join("\n");
        assert!(t.contains("too dark") && t.contains("less `bloom`") && t.contains("less `lens dispersion`"), "{t}");
        // the other way round there is nothing of Kiln's to do
        assert!(said(&[&Glass { fringe: Some(2.0), ..plain }]).join(" ").contains("red 2.0 px further out than blue in the corners: Kiln's"));
        assert!(apart(&[(film, film), (plain, plain)], false).is_empty());
        // pixels that look the same: there is no other light in them
        let t = apart(&[(film, plain), (film, plain)], true).join("\n");
        assert!(!t.contains("bright parts") && !t.contains("vignette") && t.contains("lens dispersion=0.00"), "{t}");
        assert!([film, plain].iter().all(|g| Glass::from(&g.numbers()) == Some(*g)) && Glass::from(&[]).is_none());
    }
}

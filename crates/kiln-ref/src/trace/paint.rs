// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! The colours of an area: what its own pixels show, carried on smoothly to where others cover it.
use super::areas::{apart, each, C3};

/// How far from the border a pixel shows its area purely.
const PURE: i32 = 4;
/// What is left along a line, of 255: a fine one was drawn from here on, a soft one from there on; and so many times what is left
/// along no line, which is grain.
const FINE: f32 = 1.5;
const SOFT: f32 = 0.5;
const GRAIN: f32 = 2.0;

/// How much each pixel says about the colour of its own area, 0 to 1: at the border the next one is mixed in.
pub fn pure(of: &[u32], n: usize, w: usize, h: usize) -> Vec<f32> {
    let mut steps: Vec<[i32; 3]> = (-PURE..=PURE).flat_map(|y| (-PURE..=PURE).map(move |x| [x * x + y * y, x, y])).filter(|s| s[0] > 0 && s[0] <= PURE * PURE).collect();
    steps.sort_unstable();
    let far = each(w, h, |x, y| {
        let me = of[y * w + x];
        let other = |s: &&[i32; 3]| {
            let (u, v) = (x as i32 + s[1], y as i32 + s[2]);
            u >= 0 && v >= 0 && u < w as i32 && v < h as i32 && of[v as usize * w + u as usize] != me
        };
        steps.iter().find(other).map_or(PURE as f32, |s| (s[0] as f32).sqrt())
    });
    let mut most = vec![0.0f32; n];
    of.iter().zip(&far).for_each(|(k, d)| most[*k as usize] = most[*k as usize].max(*d));
    each(w, h, |x, y| (far[y * w + x] / most[of[y * w + x] as usize]).powi(3))
}

/// Means over 5 x 5 pixels of the same area with the lines drawn in it, and what they rest on.
pub fn means(px: &[C3], of: &[u32], pure: &[f32], w: usize, h: usize) -> Vec<[f32; 4]> {
    // twice: what is left of the grain would need a corner for each of its dots
    let once: Vec<C3> = mean(px, of, pure, w, h).iter().map(|c| [c[0], c[1], c[2]]).collect();
    let twice = mean(&once, of, pure, w, h);
    // the first mean takes a fine line away, a nostril, the second a soft one, the corner of a mouth
    let less = |a: C3, b: C3| std::array::from_fn(|k| a[k] - b[k]);
    let fine = lines(&each(w, h, |x, y| less(px[y * w + x], once[y * w + x])), of, w, h, FINE);
    let soft = lines(&each(w, h, |x, y| { let c = twice[y * w + x]; less(once[y * w + x], [c[0], c[1], c[2]]) }), of, w, h, SOFT);
    each(w, h, |x, y| {
        let i = y * w + x;
        let c = twice[i];
        [c[0] + fine[i][0] + soft[i][0], c[1] + fine[i][1] + soft[i][1], c[2] + fine[i][2] + soft[i][2], c[3]]
    })
}

/// What of `rest` belongs to lines: grain is dots, a drawn line goes on, so it counts what is left along seven pixels some way through a pixel.
fn lines(rest: &[C3], of: &[u32], w: usize, h: usize, drawn: f32) -> Vec<C3> {
    let ways: Vec<[[i32; 2]; 7]> = (0..8)
        .map(|k| (k as f32 * std::f32::consts::PI / 8.0).sin_cos())
        .map(|(s, c)| std::array::from_fn(|t| [(t as f32 - 3.0) * c, (t as f32 - 3.0) * s].map(|x| x.round() as i32)))
        .collect();
    let far = each(w, h, |x, y| {
        let i = y * w + x;
        let along = |way: &[[i32; 2]; 7]| {
            let mut c = [0.0f32; 3];
            for s in way {
                let (u, v) = (x as i32 + s[0], y as i32 + s[1]);
                if u >= 0 && v >= 0 && u < w as i32 && v < h as i32 {
                    let j = v as usize * w + u as usize;
                    if of[j] == of[i] {
                        (0..3).for_each(|k| c[k] += rest[j][k] / 7.0);
                    }
                }
            }
            apart(c, [0.0; 3])
        };
        ways.iter().map(along).fold(0.0, f32::max).sqrt()
    });
    let mut some: Vec<f32> = far.iter().copied().step_by(13).collect();
    let half = some.len() / 2;
    let grain = *some.select_nth_unstable_by(half, f32::total_cmp).1;

    let least = drawn.max(GRAIN * grain);
    each(w, h, |x, y| {
        let i = y * w + x;
        let t = (far[i] / least - 1.0).clamp(0.0, 1.0);
        rest[i].map(|r| t * t * (3.0 - 2.0 * t) * r)
    })
}

fn mean(px: &[C3], of: &[u32], pure: &[f32], w: usize, h: usize) -> Vec<[f32; 4]> {
    each(w, h, |x, y| {
        let i = y * w + x;
        let mut c = [0.0f32; 4];
        for v in y.saturating_sub(2)..(y + 3).min(h) {
            for u in x.saturating_sub(2)..(x + 3).min(w) {
                let j = v * w + u;
                if of[j] == of[i] {
                    (0..3).for_each(|k| c[k] += pure[j] * px[j][k]);
                    c[3] += pure[j];
                }
            }
        }
        let n = c[3].max(1e-6);
        [c[0] / n, c[1] / n, c[2] / n, pure[i]]
    })
}

/// Fills a box from the pixels that count: `[r g b, 1]` times how much each does. Far from them it takes the mean of a wider surrounding.
pub fn spread(w: usize, h: usize, base: Vec<[f32; 4]>) -> Vec<C3> {
    let mut all = vec![(w, h, base)];
    while let Some((w, h, b)) = all.last().filter(|l| l.0.max(l.1) > 1) {
        let (u, v) = (w.div_ceil(2), h.div_ceil(2));
        let mut next = vec![[0.0f32; 4]; u * v];
        for (y, row) in b.chunks(*w).enumerate() {
            let to = &mut next[y / 2 * u..][..u];
            for (x, p) in row.iter().enumerate() {
                let t = &mut to[x / 2];
                (0..4).for_each(|k| t[k] += p[k]);
            }
        }
        next.iter_mut().filter(|p| p[3] > 1.0).for_each(|p| *p = p.map(|x| x / p[3]));
        all.push((u, v, next));
    }
    let mut up: Vec<C3> = vec![];
    let mut size = (0, 0);
    for (w, h, b) in all.into_iter().rev() {
        if up.is_empty() {
            up = b.iter().map(|p| [p[0], p[1], p[2]].map(|x| x / p[3].max(1e-9))).collect();
        } else {
            let (uw, uh) = size;
            let near = |x: usize, n: usize| {
                let f = (x as f32 - 0.5) / 2.0;
                let i = f.floor().max(0.0);
                (i as usize, (i as usize + 1).min(n - 1), (f - i).clamp(0.0, 1.0))
            };
            let mut fine = vec![[0.0f32; 3]; w * h];
            for (y, row) in fine.chunks_mut(w).enumerate() {
                let (y0, y1, fy) = near(y, uh);
                for (x, o) in row.iter_mut().enumerate() {
                    let p = b[y * w + x];
                    *o = [p[0], p[1], p[2]];
                    if p[3] < 1.0 {
                        let (x0, x1, fx) = near(x, uw);
                        let (a, b, c, d) = (up[y0 * uw + x0], up[y0 * uw + x1], up[y1 * uw + x0], up[y1 * uw + x1]);
                        (0..3).for_each(|k| {
                            let s = (a[k] + (b[k] - a[k]) * fx) * (1.0 - fy) + (c[k] + (d[k] - c[k]) * fx) * fy;
                            o[k] += (1.0 - p[3]) * s;
                        });
                    }
                }
            }
            up = fine;
        }
        size = (w, h);
    }
    up
}

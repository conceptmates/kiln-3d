// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! What may be behind the people of a drawing and beside its picture: the background carried on, soft. The film never shows it; a camera
//! that moves a little sees it instead of nothing.
use super::areas::{each, Pic};
use super::paint::spread;
use super::shape::{Piece, COARSE};
use crate::frames::Labs;

/// The background is what is about as far away as the farthest within this part of the picture's longer side.
const ROUND: usize = 10;
/// So many times nearer it may be.
const DEEP: f32 = 1.2;
/// Points of the net this far from what stands before it do not count, they have its colours: and one of so many becomes a corner.
const CLEAR: usize = 3;
const GRID: usize = 8;

/// The least of `v` within `r` on both sides, along the rows and then along the columns.
fn least(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let one = |v: &[f32], w: usize, h: usize| -> Vec<f32> { each(h, w, |y, x| v[y * w..][x.saturating_sub(r)..(x + r + 1).min(w)].iter().copied().fold(f32::MAX, f32::min)) };
    one(&one(v, w, h), h, w)
}

/// Where the background is seen, 1 or 0. The middle of a large head has nothing farther away around it either: a part by itself, nearer
/// than the largest one and not a quarter of it, belongs to what stands before.
fn seen(near: &[f32], w: usize, h: usize) -> Vec<f32> {
    let far = least(near, w, h, w.max(h) / ROUND);
    let mut is: Vec<f32> = near.iter().zip(&far).map(|(q, f)| f32::from(*q <= f * DEEP)).collect();
    let mut of = vec![usize::MAX; w * h];
    // how many points each part has, and all their nearness
    let mut parts: Vec<[f32; 2]> = vec![];
    for i in 0..w * h {
        if is[i] == 0.0 || of[i] != usize::MAX {
            continue;
        }
        let (n, mut all, mut todo) = (parts.len(), [0.0, 0.0], vec![i]);
        of[i] = n;
        while let Some(j) = todo.pop() {
            all = [all[0] + 1.0, all[1] + near[j]];
            let (x, y) = (j % w, j / w);
            for k in [(x > 0).then(|| j - 1), (x + 1 < w).then_some(j + 1), (y > 0).then(|| j - w), (y + 1 < h).then_some(j + w)].into_iter().flatten() {
                if is[k] > 0.0 && of[k] == usize::MAX {
                    of[k] = n;
                    todo.push(k);
                }
            }
        }
        parts.push(all);
    }
    let most = parts.iter().copied().max_by(|a, b| a[0].total_cmp(&b[0])).unwrap_or([1.0, 1.0]);
    is.iter_mut().zip(&of).filter(|(_, n)| parts.get(**n).is_some_and(|p| p[0] * 4.0 < most[0] && p[1] / p[0] > DEEP * most[1] / most[0])).for_each(|(i, _)| *i = 0.0);
    is
}

/// The background as one piece, to lie below all others. `near`: one divided by the metres, for every [`COARSE`] pixels.
pub fn behind(p: &Pic, near: &[f32], labs: &Labs) -> Piece {
    let [w, h] = [p.w, p.h].map(|n| n.div_ceil(COARSE));
    let is = least(&seen(near, w, h), w, h, CLEAR);
    // as much again on every side as a camera that turns a little sees
    let m = (w.max(h) / 7).next_multiple_of(GRID);
    let (gw, gh) = ((w + 2 * m).next_multiple_of(GRID) + 1, (h + 2 * m).next_multiple_of(GRID) + 1);
    let field = |f: &(dyn Fn(usize, usize) -> [f32; 3] + Sync)| {
        let base = each(gw, gh, |x, y| match (x.checked_sub(m).filter(|x| *x < w), y.checked_sub(m).filter(|y| *y < h)) {
            (Some(x), Some(y)) if is[y * w + x] > 0.0 => { let c = f(x, y); [c[0], c[1], c[2], 1.0] }
            _ => [0.0; 4],
        });
        spread(gw, gh, base)
    };
    let color = field(&|x, y| p.flat[(y * COARSE + COARSE / 2).min(p.h - 1) * p.w + (x * COARSE + COARSE / 2).min(p.w - 1)]);
    let deep = field(&|x, y| [near[y * w + x], 0.0, 0.0]);
    let (cw, ch) = (gw / GRID + 1, gh / GRID + 1);
    let at = |i: usize| (i / cw * GRID) * gw + i % cw * GRID;
    let place = |i: usize| [i % cw * GRID, i / cw * GRID].map(|v| ((v as f64 - m as f64) + 0.5) * COARSE as f64);
    let cell = |i: usize| [[i, i + 1, i + cw + 1], [i, i + cw + 1, i + cw]].map(|t| t.map(|i| i as u32));
    Piece {
        at: (0..cw * ch).map(place).collect(),
        near: (0..cw * ch).map(|i| deep[at(i)][0]).collect(),
        color: (0..cw * ch).map(|i| labs.light(color[at(i)])).collect(),
        tri: (0..cw * (ch - 1)).filter(|i| i % cw + 1 < cw).flat_map(cell).collect(),
    }
}

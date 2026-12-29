// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! The areas of a picture drawn one over the other, from the lowest up: each gets the outline that makes the picture when it lies on what
//! is drawn already, and triangles with colours at their corners.
use super::areas::{apart, each, Areas, Pic, C3};
use super::behind::behind;
use super::paint::{means, pure, spread};
use super::Near;
use crate::frames::Labs;
use kiln_curves::flat::{self, P2};
use std::collections::BTreeSet;

/// So many pixels everything goes on beyond the edge of the picture.
pub const EDGE: usize = 8;
/// So far an area goes on under those above it, pixels.
const UNDER: f32 = 10.0;
/// So far from the border between two areas the edge may lie.
const BAND: f32 = 3.0;
/// Colours that a triangle may be off, of 255: a large one, one that would be cut to 4 pixels, and one that would be cut to 2.
const OFF: [f32; 3] = [2.0, 3.0, 4.0];

/// How far an outline may be off, pixels, and how long its sides are at most.
const LINE: f64 = 0.2;
const LONG: f64 = 10.0;
/// Where the rim of an area begins and where it ends: outside it has the colour of what lies below, inside its own. So an edge is as soft
/// as it is in the picture and nothing has to be seen through.
const RIM: [f32; 2] = [0.15, 0.85];

/// One area as triangles.
#[derive(Clone, Debug, Default)]
pub struct Piece {
    /// Places in the picture, pixels from its top left.
    pub at: Vec<P2>,
    /// How near each of them is: one divided by the metres. That goes evenly over a flat thing, and so over a triangle.
    pub near: Vec<f32>,
    /// Light, 0 to 1.
    pub color: Vec<C3>,
    pub tri: Vec<[u32; 3]>,
}

/// The pixels whose middle lies in a triangle, and how much each of its corners counts there.
fn inside(t: [P2; 3], w: usize, h: usize, mut on: impl FnMut(usize, [f32; 3])) {
    let [a, b, c] = t;
    let all = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if all.abs() < 1e-9 {
        return;
    }
    let ends = |k: usize, n: usize| {
        let lo = (a[k].min(b[k]).min(c[k]) - 0.5).ceil().max(0.0) as usize;
        let hi = a[k].max(b[k]).max(c[k]) - 0.5;
        lo..if hi < 0.0 { 0 } else { (hi as usize + 1).min(n) }
    };
    for y in ends(1, h) {
        for x in ends(0, w) {
            let p = [x as f64 + 0.5, y as f64 + 0.5];
            let u = ((b[0] - p[0]) * (c[1] - p[1]) - (b[1] - p[1]) * (c[0] - p[0])) / all;
            let v = ((c[0] - p[0]) * (a[1] - p[1]) - (c[1] - p[1]) * (a[0] - p[0])) / all;
            if u >= 0.0 && v >= 0.0 && u + v <= 1.0 {
                on(y * w + x, [u as f32, v as f32, (1.0 - u - v) as f32]);
            }
        }
    }
}

/// How far each pixel is from the nearest that is 0.
fn march(d: &mut [f32], w: usize, h: usize) {
    const S: f32 = std::f32::consts::SQRT_2;
    for i in 0..w * h {
        let (x, y) = (i % w, i / w);
        let mut m = d[i];
        if x > 0 {
            m = m.min(d[i - 1] + 1.0);
        }
        if y > 0 {
            m = m.min(d[i - w] + 1.0);
            if x > 0 {
                m = m.min(d[i - w - 1] + S);
            }
            if x + 1 < w {
                m = m.min(d[i - w + 1] + S);
            }
        }
        d[i] = m;
    }
    for i in (0..w * h).rev() {
        let (x, y) = (i % w, i / w);
        let mut m = d[i];
        if x + 1 < w {
            m = m.min(d[i + 1] + 1.0);
        }
        if y + 1 < h {
            m = m.min(d[i + w] + 1.0);
            if x + 1 < w {
                m = m.min(d[i + w + 1] + S);
            }
            if x > 0 {
                m = m.min(d[i + w - 1] + S);
            }
        }
        d[i] = m;
    }
}

/// The lines where `a` goes through `level`, closed, what is above it on their left; outside the box is nothing. Places in pixels.
pub fn rings(a: &[f32], w: usize, h: usize, level: f32) -> Vec<Vec<P2>> {
    let val = |x: usize, y: usize| if x == 0 || y == 0 || x > w || y > h { 0.0 } else { a[(y - 1) * w + x - 1] };
    // the points of the net are numbered from 0 with a rim of nothing; a side of it is a point and the way to the right or down
    let wide = w + 2;
    let mut next = vec![u32::MAX; 2 * wide * (h + 2)];
    let mut starts = vec![];
    for y in 0..=h {
        for x in 0..=w {
            let v = [val(x, y), val(x + 1, y), val(x + 1, y + 1), val(x, y + 1)];
            let k = (0..4).fold(0, |k, i| k | usize::from(v[i] > level) << i);
            if k == 0 || k == 15 {
                continue;
            }
            let p = y * wide + x;
            // top, right, bottom, left
            let e = [2 * p, 2 * (p + 1) + 1, 2 * (p + wide), 2 * p + 1];
            let mut go = |a: usize, b: usize| {
                next[e[a]] = e[b] as u32;
                starts.push(e[a] as u32);
            };
            let mid = v.iter().sum::<f32>() / 4.0 > level;
            match k {
                1 => go(3, 0),
                2 => go(0, 1),
                3 => go(3, 1),
                4 => go(1, 2),
                5 if mid => (go(3, 2), go(1, 0)).0,
                5 => (go(3, 0), go(1, 2)).0,
                6 => go(0, 2),
                7 => go(3, 2),
                8 => go(2, 3),
                9 => go(2, 0),
                10 if mid => (go(0, 3), go(2, 1)).0,
                10 => (go(0, 1), go(2, 3)).0,
                11 => go(2, 1),
                12 => go(1, 3),
                13 => go(1, 0),
                _ => go(0, 3),
            }
        }
    }
    let place = |e: u32| -> P2 {
        let (p, down) = (e as usize / 2, e % 2 == 1);
        let (x, y) = (p % wide, p / wide);
        let (a, b) = (val(x, y), if down { val(x, y + 1) } else { val(x + 1, y) });
        let t = f64::from(((level - a) / (b - a)).clamp(0.02, 0.98));
        let (x, y) = (x as f64 - 0.5, y as f64 - 0.5);
        if down { [x, y + t] } else { [x + t, y] }
    };
    let mut out = vec![];
    for s in starts {
        let mut ring = vec![];
        let mut at = s;
        while next[at as usize] != u32::MAX {
            ring.push(place(at));
            at = std::mem::replace(&mut next[at as usize], u32::MAX);
        }
        if ring.len() > 2 {
            out.push(ring);
        }
    }
    out
}

/// The same line with a little less of the steps of the pixels in it.
fn eased(r: &[P2]) -> Vec<P2> {
    let n = r.len();
    (0..n).map(|i| std::array::from_fn(|k| 0.25 * r[(i + n - 1) % n][k] + 0.5 * r[i][k] + 0.25 * r[(i + 1) % n][k])).collect()
}

/// A closed line with as few points as leave it within `off` of each, and none of its sides longer than `long`.
fn thin(r: &[P2], off: impl Fn(P2) -> f64, long: f64) -> Vec<P2> {
    let n = r.len();
    let far = |a: P2, b: P2| (a[0] - b[0]).hypot(a[1] - b[1]);
    let other = (0..n).max_by(|a, b| far(r[0], r[*a]).total_cmp(&far(r[0], r[*b]))).unwrap_or(0);
    let mut keep = vec![false; n + 1];
    (keep[0], keep[other], keep[n]) = (true, true, true);
    let mut todo = vec![(0, other), (other, n)];
    while let Some((a, b)) = todo.pop() {
        if b < a + 2 {
            continue;
        }
        let (p, q) = (r[a], r[b % n]);
        let l = far(p, q);
        let d = |c: P2| {
            if l < 1e-9 {
                return far(c, p);
            }
            let t = (((c[0] - p[0]) * (q[0] - p[0]) + (c[1] - p[1]) * (q[1] - p[1])) / (l * l)).clamp(0.0, 1.0);
            far(c, [p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])])
        };
        let (mut most, mut at) = (0.0, a);
        for (i, c) in r.iter().enumerate().take(b).skip(a + 1) {
            let e = d(*c) / off(*c);
            if e > most {
                (most, at) = (e, i);
            }
        }
        if most > 1.0 {
            keep[at] = true;
            todo.extend([(a, at), (at, b)]);
        }
    }
    let left: Vec<P2> = (0..n).filter(|i| keep[*i]).map(|i| r[i]).collect();
    let m = left.len();
    let mut out = Vec::with_capacity(m);
    for i in 0..m {
        let (p, q) = (left[i], left[(i + 1) % m]);
        let parts = (far(p, q) / long).ceil().max(1.0);
        out.extend((0..parts as usize).map(|k| k as f64 / parts).map(|t| [p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])]));
    }
    out
}

/// Points inside an area, closer to each other where its colour bends.
fn inner(paint: &[C3], see: &[f32], w: usize, h: usize) -> Vec<P2> {
    let mut out = BTreeSet::new();
    let mut todo: Vec<[usize; 3]> = (0..h).step_by(64).flat_map(|y| (0..w).step_by(64).map(move |x| [x, y, 64])).collect();
    while let Some([x, y, s]) = todo.pop() {
        if x + 1 >= w || y + 1 >= h {
            continue;
        }
        let (x1, y1) = ((x + s).min(w - 1), (y + s).min(h - 1));
        let q = [paint[y * w + x], paint[y * w + x1], paint[y1 * w + x], paint[y1 * w + x1]];
        let (mut any, mut off) = (false, 0.0f32);
        for v in (y..=y1).step_by((s / 8).max(1)) {
            for u in (x..=x1).step_by((s / 8).max(1)) {
                let i = v * w + u;
                if see[i] > 0.5 {
                    any = true;
                    let (fx, fy) = ((u - x) as f32 / (x1 - x) as f32, (v - y) as f32 / (y1 - y) as f32);
                    for k in 0..3 {
                        let e = (q[0][k] * (1.0 - fx) + q[1][k] * fx) * (1.0 - fy) + (q[2][k] * (1.0 - fx) + q[3][k] * fx) * fy;
                        off = off.max((e - paint[i][k]).abs());
                    }
                }
            }
        }
        if any && s > 2 && off > OFF[usize::from(s <= 8) + usize::from(s <= 4)] {
            let t = s / 2;
            todo.extend([[x, y, t], [x + t, y, t], [x, y + t, t], [x + t, y + t, t]]);
        } else if any {
            out.extend([(y, x), (y, x1), (y1, x), (y1, x1)]);
        }
    }
    let deep = |x: usize, y: usize| {
        let all = |x: i64, y: i64| x < 0 || y < 0 || x >= w as i64 || y >= h as i64 || see[y as usize * w + x as usize] >= 0.999;
        (0..9).all(|k| all(x as i64 + (k % 3 - 1) * 2, y as i64 + (k / 3 - 1) * 2))
    };
    out.into_iter().filter(|(y, x)| *x > 1 && *y > 1 && *x + 2 < w && *y + 2 < h && deep(*x, *y)).map(|(y, x)| [x as f64 + 0.5, y as f64 + 0.5]).collect()
}

pub fn shown(l: f32) -> f32 {
    255.0 * if l <= 0.003_130_8 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
}

/// What is drawn so far: light, and how near it is, for each pixel.
pub struct Canvas {
    pub color: Vec<C3>,
    near: Vec<f32>,
}

/// Distances are taken from a net with one point for so many pixels both ways.
pub const COARSE: usize = 4;

/// Draws the areas in this order, the lowest first: a piece for each, and what the picture is then. The first piece is what lies behind
/// all of them.
pub fn draw(p: &Pic, a: &Areas, order: &[u32], far: &Near, labs: &Labs) -> (Vec<Piece>, Canvas) {
    let (w, h) = (p.w + 2 * EDGE, p.h + 2 * EDGE);
    let from = |x: usize, y: usize| y.saturating_sub(EDGE).min(p.h - 1) * p.w + x.saturating_sub(EDGE).min(p.w - 1);
    let mut rank = vec![0u32; a.n];
    order.iter().enumerate().for_each(|(i, k)| rank[*k as usize] = i as u32);
    let clean = pure(&a.of, a.n, p.w, p.h);
    let mean = means(&p.seen, &a.of, &clean, p.w, p.h);
    let of: Vec<u32> = each(w, h, |x, y| rank[a.of[from(x, y)] as usize]);
    let mean: Vec<[f32; 4]> = each(w, h, |x, y| mean[from(x, y)]);
    let seen: Vec<C3> = each(w, h, |x, y| labs.light(p.seen[from(x, y)]));
    let mut boxes = vec![[usize::MAX, usize::MAX, 0, 0]; a.n];
    for (i, k) in of.iter().enumerate() {
        let (b, x, y) = (&mut boxes[*k as usize], i % w, i / w);
        *b = [b[0].min(x), b[1].min(y), b[2].max(x + 1), b[3].max(y + 1)];
    }
    // how far inside its area each pixel lies: at a border the distances of two things are mixed
    let mut deep: Vec<f32> = each(w, h, |x, y| {
        let me = of[y * w + x];
        let other = |u: usize, v: usize| u < w && v < h && of[v * w + u] != me;
        if other(x + 1, y) || other(x, y + 1) || x > 0 && other(x - 1, y) || y > 0 && other(x, y - 1) { 0.5 } else { 1e6 }
    });
    march(&mut deep, w, h);
    let mut most = vec![0.0f32; a.n];
    of.iter().zip(&deep).for_each(|(k, d)| most[*k as usize] = most[*k as usize].max(d.min(MIXED)));
    let deep: Vec<f32> = each(w, h, |x, y| (deep[y * w + x].min(MIXED) / most[of[y * w + x] as usize]).powi(3));
    let (cw, ch) = (p.w.div_ceil(COARSE), p.h.div_ceil(COARSE));
    let wide = |v: &[f32]| each(w.div_ceil(COARSE), h.div_ceil(COARSE), |x, y| v[y.saturating_sub(EDGE / COARSE).min(ch - 1) * cw + x.saturating_sub(EDGE / COARSE).min(cw - 1)]);
    let near = [&far.all, &far.front].map(|v| wide(v));
    let strip = order.iter().map(|k| far.thin[*k as usize]).collect();
    let mut canvas = Canvas { color: vec![[0.0; 3]; w * h], near: vec![0.0; w * h] };
    let mut all = vec![behind(p, &far.all, labs)];
    for t in &all[0].tri {
        let e = EDGE as f64;
        inside(t.map(|i| all[0].at[i as usize]).map(|q| [q[0] + e, q[1] + e]), w, h, |i, s| canvas.near[i] = (0..3).map(|k| s[k] * all[0].near[t[k] as usize]).sum());
    }
    let see = See { w, h, of, mean, seen, deep, near, strip };
    all.extend((0..a.n as u32).map(|k| one(k, boxes[k as usize], &see, &mut canvas, labs)));
    (all, canvas)
}

/// So near its border a pixel may have the distance of the thing beside it.
const MIXED: f32 = 12.0;
/// Each area lies nearer than what is below it by at least this part.
const STEP: f32 = 1e-4;

/// What is known of the picture with its edge: the areas by their place in the order, their colours, what is seen, how far inside its area
/// each pixel is, how near things are, all and the front ones, and which areas are outlines ([`Near`]).
struct See {
    w: usize,
    h: usize,
    of: Vec<u32>,
    mean: Vec<[f32; 4]>,
    seen: Vec<C3>,
    deep: Vec<f32>,
    near: [Vec<f32>; 2],
    strip: Vec<bool>,
}

fn one(me: u32, b: [usize; 4], all: &See, canvas: &mut Canvas, labs: &Labs) -> Piece {
    let See { w, h, of, mean, seen, deep, near, strip } = all;
    let (w, h, near) = (*w, *h, &near[usize::from(strip[me as usize])]);
    let m = UNDER as usize + 3;
    let (x0, y0, x1, y1) = (b[0].saturating_sub(m), b[1].saturating_sub(m), (b[2] + m).min(w), (b[3] + m).min(h));
    let (bw, bh) = (x1 - x0, y1 - y0);
    let n = bw * bh;
    let at = |i: usize| (y0 + i / bw) * w + x0 + i % bw;
    let (mut own, mut low) = (vec![1e6f32; n], vec![1e6f32; n]);
    let mut base = vec![[0.0f32; 4]; n];
    for i in 0..n {
        let r = of[at(i)];
        if r == me {
            own[i] = 0.0;
            let c = mean[at(i)];
            base[i] = [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]];
        } else if r < me {
            low[i] = 0.0;
        }
    }
    march(&mut own, bw, bh);
    march(&mut low, bw, bh);
    let paint = spread(bw, bh, base);
    let see: Vec<f32> = (0..n)
        .map(|i| {
            let r = of[at(i)];
            if r > me {
                // it goes on under what lies above it, but looks out at none of its far sides
                return ((UNDER - own[i]) / 3.0 + 0.5).min(low[i] - (0.5 + own[i]).min(2.5) + 0.5).clamp(0.0, 1.0);
            }
            let inside = r == me;
            let d = if inside { low[i] } else { own[i] };
            if d > BAND + 1.0 {
                return f32::from(inside);
            }
            let (l, c, s) = (labs.light(paint[i]), canvas.color[at(i)], seen[at(i)]);
            let (mut up, mut down) = (0.0, 1e-9);
            for k in 0..3 {
                up += (s[k] - c[k]) * (l[k] - c[k]);
                down += (l[k] - c[k]) * (l[k] - c[k]);
            }
            // where both have nearly the same colour the picture does not say where the edge is
            let t = ((apart(paint[i], c.map(shown)).sqrt() - 4.0) / 10.0).clamp(0.0, 1.0);
            let half = if inside { 0.5 + (d - 0.5) / 3.0 } else { 0.5 - (d - 0.5) / 3.0 }.clamp(0.0, 1.0);
            let v = t * (up / down).clamp(0.0, 1.0) + (1.0 - t) * half;
            let q = ((d - 1.5) / (BAND - 0.5)).clamp(0.0, 1.0);
            let q = q * q * (3.0 - 2.0 * q);
            if inside { v.max(q) } else { v.min(1.0 - q) }
        })
        .collect();
    // where others lie on it nobody sees the line
    let hidden = |p: P2| {
        let i = (p[1] as usize).min(bh - 1) * bw + (p[0] as usize).min(bw - 1);
        if own[i] > 2.0 && low[i] > 2.0 { 1.0 } else { LINE }
    };
    let line = |level: f32| rings(&see, bw, bh, level).into_iter().map(|r| thin(&eased(&r), hidden, LONG)).filter(|r| r.len() > 2);
    let mut lines: Vec<Vec<P2>> = line(RIM[0]).filter(|r| flat::area(r).abs() > 2.0).collect();
    let within: Vec<Vec<P2>> = line(RIM[1]).filter(|r| flat::area(r).abs() > 0.5).collect();
    let grid = inner(&paint, &see, bw, bh);
    let above = |p: &P2| of[at((p[1] as usize).min(bh - 1) * bw + (p[0] as usize).min(bw - 1))] > me;
    // what is too thin to have an inside: the middle of it
    let mut inside = vec![];
    for y in 1..bh - 1 {
        for x in 1..bw - 1 {
            let i = y * bw + x;
            let v = see[i];
            if v > 0.3 && v < RIM[1] && (v > see[i - 1] && v >= see[i + 1] || v > see[i - bw] && v >= see[i + bw]) {
                inside.push([x as f64 + 0.5, y as f64 + 0.5]);
            }
        }
    }

    // the inside, and the rim around it
    let (mut net, mut tri) = flat::mesh(&within, &grid);
    let pure = net.len();
    lines.extend(within);
    let (rim, more) = flat::mesh(&lines, &inside);
    net.extend(rim);
    tri.extend(more.iter().map(|t| t.map(|i| i + pure as u32)));
    // between four pixels
    let mixed = |p: &P2, c: &dyn Fn(usize) -> C3| -> C3 {
        let (x, y) = ((p[0] as f32 - 0.5).clamp(0.0, (bw - 1) as f32), (p[1] as f32 - 0.5).clamp(0.0, (bh - 1) as f32));
        let (u, v) = ((x as usize).min(bw.saturating_sub(2)), (y as usize).min(bh.saturating_sub(2)));
        let (fx, fy) = (x - u as f32, y - v as f32);
        let i = v * bw + u;
        let (r, d) = (usize::from(bw > 1), if bh > 1 { bw } else { 0 });
        let (a, b, c, d) = (c(i), c(i + r), c(i + d), c(i + d + r));
        std::array::from_fn(|k| (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy)
    };
    let color = net
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let own = labs.light(mixed(p, &|i| paint[i]));
            let a = if i < pure || above(p) { 1.0 } else { ((mixed(p, &|i| [see[i]; 3])[0] - 0.3) / 0.4).clamp(0.0, 1.0) };
            if a >= 1.0 {
                return own;
            }
            let low = mixed(p, &|i| canvas.color[at(i)]);
            std::array::from_fn(|k| low[k] + a * (own[k] - low[k]))
        })
        .collect();
    let near = relief(&net, &tri, me, [x0, y0, bw, bh], (w, of, deep, near), &mut canvas.near);
    for i in 0..n {
        let a = ((see[i] - RIM[0]) / (RIM[1] - RIM[0])).clamp(0.0, 1.0);
        if a > 0.0 {
            let (l, o) = (labs.light(paint[i]), &mut canvas.color[at(i)]);
            *o = std::array::from_fn(|k| o[k] + a * (l[k] - o[k]));
        }
    }
    let place = |p: &P2| [p[0] + x0 as f64 - EDGE as f64, p[1] + y0 as f64 - EDGE as f64];
    Piece { at: net.iter().map(place).collect(), near, color, tri }
}

/// How near each corner of an area is: as its own pixels say, but before everything that is drawn below it.
fn relief(net: &[P2], tri: &[[u32; 3]], me: u32, [x0, y0, bw, bh]: [usize; 4], (w, of, deep, near): (usize, &[u32], &[f32], &[f32]), drawn: &mut [f32]) -> Vec<f32> {
    let (cx, cy) = (x0 / COARSE, y0 / COARSE);
    let (cw, ch) = ((x0 + bw).div_ceil(COARSE) - cx, (y0 + bh).div_ceil(COARSE) - cy);
    let mut base = vec![[0.0f32; 4]; cw * ch];
    for y in y0..y0 + bh {
        for x in x0..x0 + bw {
            let i = y * w + x;
            if of[i] == me {
                base[(y / COARSE - cy) * cw + x / COARSE - cx][3] += deep[i].max(1e-3) / (COARSE * COARSE) as f32;
            }
        }
    }
    for (i, b) in base.iter_mut().enumerate() {
        b[0] = near[(cy + i / cw) * w.div_ceil(COARSE) + cx + i % cw] * b[3];
    }
    let field = spread(cw, ch, base);
    let far = |p: &P2| {
        let at = |v: f64, from: usize, c: usize, n: usize| {
            let v = ((v + from as f64) / COARSE as f64 - 0.5 - c as f64).clamp(0.0, (n - 1) as f64);
            ((v as usize).min(n.saturating_sub(2)), v.fract() as f32, usize::from(n > 1))
        };
        let ((x, fx, r), (y, fy, d)) = (at(p[0], x0, cx, cw), at(p[1], y0, cy, ch));
        let f = |x: usize, y: usize| field[y * cw + x][0];
        (f(x, y) * (1.0 - fx) + f(x + r, y) * fx) * (1.0 - fy) + (f(x, y + d) * (1.0 - fx) + f(x + r, y + d) * fx) * fy
    };
    let mut out: Vec<f32> = net.iter().map(far).collect();
    // the nearest of what lies below a pixel and beside it: between the middles of the pixels it may stand out a little
    let below = |x: usize, y: usize| {
        let row = |v: usize| (x.saturating_sub(1)..(x + 2).min(bw)).map(move |u| (y0 + v) * w + x0 + u);
        (y.saturating_sub(1)..(y + 2).min(bh)).flat_map(row).map(|i| drawn[i]).fold(0.0, f32::max) * (1.0 + STEP)
    };
    let mut lift = vec![0.0f32; net.len()];
    for t in tri {
        let q = t.map(|i| out[i as usize]);
        let mut up = 0.0f32;
        for (i, q) in t.iter().zip(q) {
            let p = net[*i as usize];
            up = up.max(below((p[0] as usize).min(bw - 1), (p[1] as usize).min(bh - 1)) - q);
        }
        inside(t.map(|i| net[i as usize]), bw, bh, |i, s| up = up.max(below(i % bw, i / bw) - (0..3).map(|k| s[k] * q[k]).sum::<f32>()));
        t.iter().for_each(|i| lift[*i as usize] = lift[*i as usize].max(up));
    }
    out.iter_mut().zip(&lift).for_each(|(q, l)| *q += l);
    for t in tri {
        let q = t.map(|i| out[i as usize]);
        inside(t.map(|i| net[i as usize]), bw, bh, |i, s| {
            let o = &mut drawn[(y0 + i / bw) * w + x0 + i % bw];
            *o = o.max((0..3).map(|k| s[k] * q[k]).sum());
        });
    }
    out
}

// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! The areas of a drawn picture: pixels of one colour, or of one that changes evenly, up to the lines where it jumps.
use crate::frames::Labs;
use kiln_io::seen::Shown;
use rayon::prelude::*;
use std::cmp::Ordering;
use std::collections::hash_map::Entry;
use std::collections::{BinaryHeap, HashMap};

pub type C3 = [f32; 3];

/// Every pixel of a picture, its rows at once.
pub fn each<T: Clone + Default + Send>(w: usize, h: usize, f: impl Fn(usize, usize) -> T + Sync) -> Vec<T> {
    let mut out = vec![T::default(); w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| row.iter_mut().enumerate().for_each(|(x, o)| *o = f(x, y)));
    out
}

/// How far two colours are apart, squared.
pub fn apart(a: C3, b: C3) -> f32 {
    (0..3).map(|k| (a[k] - b[k]) * (a[k] - b[k])).sum()
}

/// A picture without its noise, colours as they are shown, 0 to 255.
pub struct Pic {
    pub w: usize,
    pub h: usize,
    /// The mean of the frames that show this drawing.
    pub seen: Vec<C3>,
    /// The same, smoothed up to its edges.
    pub flat: Vec<C3>,
}

/// Noise of a film in steps of 255: frames further apart than this are another drawing there.
const NOISE: f32 = 4.0;
/// Colours this far apart are no noise of one area.
const RANGE: f32 = 9.0;

/// Means of 3 x 3 pixels.
fn blurred(px: &[C3], w: usize, h: usize) -> Vec<C3> {
    each(w, h, |x, y| {
        let mut c = [0.0; 3];
        for v in [y.saturating_sub(1), y, (y + 1).min(h - 1)] {
            for u in [x.saturating_sub(1), x, (x + 1).min(w - 1)] {
                let p = px[v * w + u];
                (0..3).for_each(|k| c[k] += p[k] / 9.0);
            }
        }
        c
    })
}

/// Smooths what is alike and leaves the edges.
fn calmed(px: &[C3], w: usize, h: usize) -> Vec<C3> {
    let mid = blurred(px, w, h);
    each(w, h, |x, y| {
        let i = y * w + x;
        let (mut n, mut c) = (0.0, [0.0; 3]);
        for v in y.saturating_sub(2)..(y + 3).min(h) {
            for u in x.saturating_sub(2)..(x + 3).min(w) {
                let j = v * w + u;
                let near = (u.abs_diff(x).pow(2) + v.abs_diff(y).pow(2)) as f32 / 8.0;
                let s = (-near - (apart(px[i], px[j]) + apart(mid[i], mid[j])) / (4.0 * RANGE * RANGE)).exp();
                n += s;
                (0..3).for_each(|k| c[k] += s * px[j][k]);
            }
        }
        c.map(|x| x / n)
    })
}

impl Pic {
    /// The first of `all` is the picture; the others are frames around it, which count where they show the same.
    pub fn of(all: &[Shown]) -> Pic {
        let (w, h) = (all[0].w, all[0].h);
        let raw: Vec<Vec<C3>> = all.iter().map(|s| s.px.iter().map(|c| c.map(f32::from)).collect()).collect();
        let mid: Vec<Vec<C3>> = raw.iter().map(|r| blurred(r, w, h)).collect();
        let seen = each(w, h, |x, y| {
            let i = y * w + x;
            let (mut n, mut c) = (1.0, raw[0][i]);
            for (r, m) in raw.iter().zip(&mid).skip(1) {
                let s = (-apart(m[i], mid[0][i]) / (2.0 * NOISE * NOISE)).exp();
                n += s;
                (0..3).for_each(|k| c[k] += s * r[i][k]);
            }
            c.map(|x| x / n)
        });
        let flat = calmed(&calmed(&seen, w, h), w, h);
        Pic { w, h, seen, flat }
    }
}

/// Sums over the pixels of an area: places, colours, and their products.
#[derive(Clone, Copy, Debug, Default)]
struct Sum {
    n: f64,
    x: f64,
    y: f64,
    xx: f64,
    xy: f64,
    yy: f64,
    c: [f64; 3],
    xc: [f64; 3],
    yc: [f64; 3],
    cc: f64,
}

impl Sum {
    fn add(&mut self, x: f64, y: f64, c: C3) {
        let c = c.map(f64::from);
        (self.n, self.x, self.y) = (self.n + 1.0, self.x + x, self.y + y);
        (self.xx, self.xy, self.yy) = (self.xx + x * x, self.xy + x * y, self.yy + y * y);
        for (k, c) in c.into_iter().enumerate() {
            self.c[k] += c;
            self.xc[k] += x * c;
            self.yc[k] += y * c;
            self.cc += c * c;
        }
    }

    fn and(&self, o: &Sum) -> Sum {
        let v = |a: [f64; 3], b: [f64; 3]| std::array::from_fn(|k| a[k] + b[k]);
        Sum {
            n: self.n + o.n,
            x: self.x + o.x,
            y: self.y + o.y,
            xx: self.xx + o.xx,
            xy: self.xy + o.xy,
            yy: self.yy + o.yy,
            c: v(self.c, o.c),
            xc: v(self.xc, o.xc),
            yc: v(self.yc, o.yc),
            cc: self.cc + o.cc,
        }
    }

    /// The squares that a colour which changes evenly over the area leaves.
    fn left(&self) -> f64 {
        let (mx, my) = (self.x / self.n, self.y / self.n);
        // two pixels of play, or small areas would be explained by anything
        let xx = self.xx - self.x * mx + 2.0 * self.n;
        let yy = self.yy - self.y * my + 2.0 * self.n;
        let xy = self.xy - self.x * my;
        let det = xx * yy - xy * xy;
        let mut e = self.cc;
        for k in 0..3 {
            let (u, v) = (self.xc[k] - mx * self.c[k], self.yc[k] - my * self.c[k]);
            e -= self.c[k] * self.c[k] / self.n + (yy * u * u - 2.0 * xy * u * v + xx * v * v) / det;
        }
        e.max(0.0)
    }
}

/// Two areas side by side, the cheapest pair first.
struct Pair {
    cost: f64,
    a: u32,
    b: u32,
}

impl Ord for Pair {
    fn cmp(&self, o: &Pair) -> Ordering {
        o.cost.total_cmp(&self.cost).then((o.a, o.b).cmp(&(self.a, self.b)))
    }
}
impl PartialOrd for Pair {
    fn partial_cmp(&self, o: &Pair) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl PartialEq for Pair {
    fn eq(&self, o: &Pair) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Pair {}

fn key(a: u32, b: u32) -> u64 {
    u64::from(a.min(b)) << 32 | u64::from(a.max(b))
}

fn top(up: &mut [u32], mut i: u32) -> u32 {
    while up[i as usize] != i {
        up[i as usize] = up[up[i as usize] as usize];
        i = up[i as usize];
    }
    i
}

/// Numbers from 0 for whatever numbers stand there, in the order they come.
fn counted(of: &mut [u32], many: usize) -> usize {
    let mut new = vec![u32::MAX; many];
    let mut n = 0;
    for o in of {
        let k = &mut new[*o as usize];
        if *k == u32::MAX {
            *k = n;
            n += 1;
        }
        *o = *k;
    }
    n as usize
}

/// Which area every pixel belongs to.
pub struct Areas {
    pub of: Vec<u32>,
    pub n: usize,
}

impl Areas {
    /// `keep`: how much an area must show, for each pixel of its border, to stay by itself: squares of Lab. `most`: no more areas than that.
    pub fn of(p: &Pic, labs: &Labs, keep: f64, most: usize) -> Areas {
        let (w, h) = (p.w, p.h);
        let lab = each(w, h, |x, y| labs.at(p.flat[y * w + x]));
        let soft = blurred(&lab, w, h);
        let steep: Vec<f32> = each(w, h, |x, y| {
            let at = |x: usize, y: usize| soft[y * w + x];
            apart(at((x + 1).min(w - 1), y), at(x.saturating_sub(1), y)) + apart(at(x, (y + 1).min(h - 1)), at(x, y.saturating_sub(1)))
        });
        // every pixel runs down to where the picture changes least
        let down: Vec<u32> = each(w, h, |x, y| {
            let mut best = (steep[y * w + x], y * w + x);
            for v in y.saturating_sub(1)..(y + 2).min(h) {
                for u in x.saturating_sub(1)..(x + 2).min(w) {
                    let j = v * w + u;
                    if (steep[j], j) < best {
                        best = (steep[j], j);
                    }
                }
            }
            best.1 as u32
        });
        let mut up: Vec<u32> = (0..(w * h) as u32).collect();
        for (i, d) in down.iter().enumerate() {
            let (a, b) = (top(&mut up, i as u32), top(&mut up, *d));
            up[a.max(b) as usize] = a.min(b);
        }
        let mut of: Vec<u32> = (0..(w * h) as u32).map(|i| top(&mut up, i)).collect();
        let n = counted(&mut of, w * h);
        let mut sum = vec![Sum::default(); n];
        for (i, k) in of.iter().enumerate() {
            sum[*k as usize].add((i % w) as f64 - w as f64 / 2.0, (i / w) as f64 - h as f64 / 2.0, lab[i]);
        }
        // borders: how many pixels long, and how steep in all
        let mut side: HashMap<u64, [f64; 2]> = HashMap::new();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                for j in [(x + 1 < w).then_some(i + 1), (y + 1 < h).then_some(i + w)].into_iter().flatten().filter(|j| of[*j] != of[i]) {
                    let s = side.entry(key(of[i], of[j])).or_default();
                    *s = [s[0] + 1.0, s[1] + f64::from(apart(lab[i], lab[j]).sqrt())];
                }
            }
        }
        let gone = joined(sum, side, keep, most);
        of.par_iter_mut().for_each(|k| *k = gone[*k as usize]);
        let n = counted(&mut of, n);
        Areas { of, n }
    }
}

/// Joins what is no area by itself, the least first. For each the one it went to.
fn joined(mut sum: Vec<Sum>, mut side: HashMap<u64, [f64; 2]>, keep: f64, most: usize) -> Vec<u32> {
    let mut left: Vec<f64> = sum.par_iter().map(Sum::left).collect();
    let mut near: Vec<Vec<u32>> = vec![vec![]; sum.len()];
    let mut all: Vec<u64> = side.keys().copied().collect();
    all.sort_unstable();
    let two = |k: u64| ((k >> 32) as u32, k as u32);
    for (a, b) in all.iter().map(|k| two(*k)) {
        near[a as usize].push(b);
        near[b as usize].push(a);
    }
    // what more an evenly changing colour leaves over when they are one; where a border is soft, the colour only goes on changing
    let cost = |sum: &[Sum], left: &[f64], s: [f64; 2], a: u32, b: u32| {
        let (a, b) = (a as usize, b as usize);
        let grow = (sum[a].and(&sum[b]).left() - left[a] - left[b]) / s[0];
        let steep = s[1] / s[0];
        let tiny = if sum[a].n.min(sum[b].n) < 4.0 { 0.1 } else { 1.0 };
        grow.min(12.0 * steep * steep) * tiny
    };
    let mut heap: BinaryHeap<Pair> = all.par_iter().map(|k| two(*k)).map(|(a, b)| Pair { cost: cost(&sum, &left, side[&key(a, b)], a, b), a, b }).collect::<Vec<_>>().into();
    let mut up: Vec<u32> = (0..sum.len() as u32).collect();
    let mut live = sum.len();
    while let Some(p) = heap.pop() {
        let Some(s) = side.get(&key(p.a, p.b)).copied() else { continue };
        let now = cost(&sum, &left, s, p.a, p.b);
        if now > p.cost * 1.02 + 1e-6 {
            heap.push(Pair { cost: now, ..p });
            continue;
        }
        if now > keep && live <= most {
            break;
        }
        // the one with more neighbours stays
        let (a, b) = if near[p.a as usize].len() >= near[p.b as usize].len() { (p.a, p.b) } else { (p.b, p.a) };
        let (ai, bi) = (a as usize, b as usize);
        sum[ai] = sum[ai].and(&sum[bi]);
        left[ai] = sum[ai].left();
        up[bi] = a;
        live -= 1;
        side.remove(&key(a, b));
        near[ai].retain(|x| *x != b);
        for c in std::mem::take(&mut near[bi]) {
            if c == a {
                continue;
            }
            let Some(e) = side.remove(&key(b, c)) else { continue };
            let l = &mut near[c as usize];
            l.retain(|x| *x != b);
            let s = match side.entry(key(a, c)) {
                Entry::Occupied(mut o) => {
                    let o = o.get_mut();
                    *o = [o[0] + e[0], o[1] + e[1]];
                    *o
                }
                Entry::Vacant(v) => {
                    l.push(a);
                    near[ai].push(c);
                    *v.insert(e)
                }
            };
            heap.push(Pair { cost: cost(&sum, &left, s, a, c), a, b: c });
        }
    }
    (0..up.len() as u32).map(|i| top(&mut up, i)).collect()
}

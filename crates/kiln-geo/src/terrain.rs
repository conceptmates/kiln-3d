//! `terrain`: land shaped the way land is. A rough lie of the land rises while running water cuts into it (a stream takes
//! away more the more land drains through it and the steeper it runs), walls that are too steep for their rock fall, and
//! what falls comes to rest as scree at its natural angle. Then rock gets its layers and cracks at several sizes, pushed
//! out sideways on steep faces, and one set of masks says where snow, grass and scree lie.
//!
//! The mesh is cut for the camera: fine where a triangle would show, coarse on flat ground and far away, without cracks
//! (right triangles halved over a square grid). Same settings and seed, same land.
//!
//! Own code from published methods: the implicit stream power law (Braun and Willett 2013), priority flood (Barnes et al.
//! 2014), right-triangulated irregular networks (Evans et al. 2001).
use crate::displace::{Eye, Grey};
use crate::hash::{hash3, hash4, to_01};
use kiln_ir::{GeoNode, MeshData, PrimData};
use rayon::prelude::*;
use std::sync::{Arc, LazyLock, Mutex};

type V3 = [f32; 3];

/// Keys and what they say.
pub const KEYS: &[(&str, &str)] = &[
    ("size", "metres along x and y: 4000, or 3000,2000"),
    (
        "height",
        "highest point above the lowest, m (default: from form and size)",
    ),
    (
        "form",
        "ridge peaks hills valley island plain (default ridge)",
    ),
    (
        "from",
        "or a grey picture from above, white = high; north is up",
    ),
    ("seed", "another land"),
    (
        "erode",
        "0 to 2: how far water and falling stones have shaped it (default 1)",
    ),
    (
        "rock",
        "cliff (layers, slabs, cracks), round, or none (default cliff)",
    ),
    (
        "snow",
        "height above which snow lies, as a share of the height (default 1 = none)",
    ),
    (
        "grass",
        "height up to which grass grows, as a share of the height (default 0.6)",
    ),
    (
        "sun",
        "compass direction the sun shines from, degrees (default 180 = south, -y)",
    ),
    (
        "wind",
        "compass direction the wind comes from (default 270 = west, -x)",
    ),
    ("detail", "pixels a triangle may be wrong by (default 0.7)"),
    (
        "cells",
        "finest grid along a side, 256 to 4096 (default 2048)",
    ),
];

/// Names `place mask=` may use on a terrain.
pub const MASKS: &[&str] = &["grass", "snow", "scree", "rock"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Ridge,
    Peaks,
    Hills,
    Valley,
    Island,
    Plain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rock {
    Cliff,
    Round,
    None,
}

#[derive(Clone, Debug)]
pub struct Setup {
    size: [f32; 2],
    height: f32,
    form: Form,
    /// File of a height picture.
    pub from: Option<String>,
    seed: u32,
    erode: f32,
    rock: Rock,
    snow: f32,
    grass: f32,
    sun: f32,
    wind: f32,
    pub detail: f32,
    cells: usize,
}

impl Setup {
    pub fn new(n: &GeoNode) -> Result<Setup, String> {
        for (k, _) in &n.args {
            if !KEYS.iter().any(|x| x.0 == k) {
                let all: Vec<_> = KEYS.iter().map(|x| x.0).collect();
                return Err(format!("terrain takes {}", all.join(" ")));
            }
        }
        let help = |k: &str| KEYS.iter().find(|x| x.0 == k).map_or("", |x| x.1);
        let nums = |k: &str, most: usize| match n.arg(k) {
            None => Ok(None),
            Some(kiln_ir::GeoArg::Num(v)) if !v.is_empty() && v.len() <= most => {
                Ok(Some(v.iter().map(|x| *x as f32).collect::<Vec<_>>()))
            }
            _ => Err(format!("{k}=: {}", help(k))),
        };
        let one = |k: &str, d: f32| nums(k, 1).map(|v| v.map_or(d, |v| v[0]));
        let word = |k: &str| match n.arg(k) {
            None => Ok(None),
            Some(kiln_ir::GeoArg::Text(t)) => Ok(Some(t.as_str())),
            _ => Err(format!("{k}=: {}", help(k))),
        };
        let form = match word("form")? {
            None | Some("ridge") => Form::Ridge,
            Some("peaks") => Form::Peaks,
            Some("hills") => Form::Hills,
            Some("valley") => Form::Valley,
            Some("island") => Form::Island,
            Some("plain") => Form::Plain,
            Some(x) => return Err(format!("form={x}: {}", help("form"))),
        };
        let rock = match word("rock")? {
            None | Some("cliff") => Rock::Cliff,
            Some("round") => Rock::Round,
            Some("none") => Rock::None,
            Some(x) => return Err(format!("rock={x}: {}", help("rock"))),
        };
        let size = nums("size", 2)?.unwrap_or(vec![1000.0]);
        let size = [size[0], size[size.len() - 1]];
        if size.iter().any(|s| !(*s > 0.0 && *s < 1e6))
            || size[0].max(size[1]) > 8.0 * size[0].min(size[1])
        {
            return Err("size=: above 0, one side at most 8 times the other".into());
        }
        let share = match form {
            Form::Ridge | Form::Peaks => 0.28,
            Form::Valley | Form::Island => 0.18,
            Form::Hills => 0.08,
            Form::Plain => 0.015,
        };
        let height = one("height", share * size[0].min(size[1]))?;
        if height.is_nan() || height <= 0.0 {
            return Err("height=: above 0".into());
        }
        Ok(Setup {
            size,
            height,
            form,
            from: word("from")?.map(String::from),
            seed: one("seed", 0.0)? as i32 as u32,
            erode: one("erode", 1.0)?.clamp(0.0, 2.0),
            rock,
            snow: one("snow", 1.0)?,
            grass: one("grass", 0.6)?,
            sun: one("sun", 180.0)?.to_radians(),
            wind: one("wind", 270.0)?.to_radians(),
            detail: one("detail", 0.7)?.clamp(0.1, 20.0),
            cells: (one("cells", 2048.0)? as usize)
                .clamp(256, 4096)
                .next_power_of_two(),
        })
    }
}

// ---------------------------------------------------------------- noise

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn step(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Gradient noise, about -1 to 1.
fn noise2(x: f32, y: f32, seed: u32) -> f32 {
    let (i, j) = (x.floor(), y.floor());
    let (u, v) = (x - i, y - j);
    let (i, j) = (i as i32 as u32, j as i32 as u32);
    let g = |di: u32, dj: u32| {
        let a = to_01(hash3(i.wrapping_add(di), j.wrapping_add(dj), seed)) * std::f32::consts::TAU;
        (u - di as f32) * a.cos() + (v - dj as f32) * a.sin()
    };
    let (fu, fv) = (fade(u), fade(v));
    mix(mix(g(0, 0), g(1, 0), fu), mix(g(0, 1), g(1, 1), fu), fv) * 1.5
}

fn noise3(p: V3, seed: u32) -> f32 {
    let i = p.map(f32::floor);
    let f = [0, 1, 2].map(|k| p[k] - i[k]);
    let i = i.map(|x| x as i32 as u32);
    let g = |c: [u32; 3]| {
        let h = hash4(
            i[0].wrapping_add(c[0]),
            i[1].wrapping_add(c[1]),
            i[2].wrapping_add(c[2]),
            seed,
        );
        let d = [0, 1, 2].map(|k| f[k] - c[k] as f32);
        // one of the twelve edges of a cube
        let (a, b) = match h % 3 {
            0 => (d[0], d[1]),
            1 => (d[1], d[2]),
            _ => (d[2], d[0]),
        };
        (if h & 16 == 0 { a } else { -a }) + if h & 32 == 0 { b } else { -b }
    };
    let w = f.map(fade);
    let x = |y: u32, z: u32| mix(g([0, y, z]), g([1, y, z]), w[0]);
    mix(
        mix(x(0, 0), x(1, 0), w[1]),
        mix(x(0, 1), x(1, 1), w[1]),
        w[2],
    )
}

fn fbm(x: f32, y: f32, oct: u32, seed: u32) -> f32 {
    let (mut s, mut a, mut f) = (0.0, 0.5, 1.0);
    for o in 0..oct {
        // turned, so the lattices of two octaves never line up
        let (sn, cs) = (0.6 * o as f32 + 0.3).sin_cos();
        s += a * noise2(
            (x * cs - y * sn) * f,
            (x * sn + y * cs) * f,
            seed ^ (o * 7919),
        );
        a *= 0.5;
        f *= 2.03;
    }
    s
}

/// Blocks around scattered points: how far a crack is (0 = on it), and a number of the block's own, -0.5 to 0.5.
fn crack(p: V3, seed: u32) -> (f32, f32) {
    let i = p.map(|x| x.floor() as i32);
    let (mut a, mut b, mut own) = (9.0f32, 9.0f32, 0);
    for z in -1..=1 {
        for y in -1..=1 {
            for x in -1..=1 {
                let c = [i[0] + x, i[1] + y, i[2] + z];
                let h = hash4(c[0] as u32, c[1] as u32, c[2] as u32, seed);
                let q = [0, 1, 2].map(|k| {
                    let r = to_01(hash3(h, k as u32, 77));
                    c[k] as f32 + 0.1 + 0.8 * r - p[k]
                });
                let d = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt();
                if d < a {
                    (a, b, own) = (d, a, h);
                } else {
                    b = b.min(d);
                }
            }
        }
    }
    (b - a, to_01(hash3(own, 5, 9)) - 0.5)
}

// ---------------------------------------------------------------- the height map

/// Square grid of `n + 1` by `n + 1` values.
#[derive(Clone, Debug)]
struct Map {
    n: usize,
    v: Vec<f32>,
}

impl Map {
    fn make(n: usize, f: impl Fn(f32, f32) -> f32 + Sync) -> Map {
        let v = (0..(n + 1) * (n + 1))
            .into_par_iter()
            .map(|i| {
                f(
                    (i % (n + 1)) as f32 / n as f32,
                    (i / (n + 1)) as f32 / n as f32,
                )
            })
            .collect();
        Map { n, v }
    }
    fn get(&self, x: i64, y: i64) -> f32 {
        let c = |k: i64| k.clamp(0, self.n as i64) as usize;
        self.v[c(x) + c(y) * (self.n + 1)]
    }
    /// Smooth between the points (cubic B-spline would blur, Catmull-Rom keeps them).
    fn at(&self, x: f32, y: f32) -> f32 {
        let (x, y) = (x * self.n as f32, y * self.n as f32);
        let (i, j) = (x.floor(), y.floor());
        let w = |t: f32| {
            let (a, b) = (t * t, t * t * t);
            [
                -0.5 * b + a - 0.5 * t,
                1.5 * b - 2.5 * a + 1.0,
                -1.5 * b + 2.0 * a + 0.5 * t,
                0.5 * b - 0.5 * a,
            ]
        };
        let (wx, wy) = (w(x - i), w(y - j));
        let mut s = 0.0;
        for (k, wy) in wy.iter().enumerate() {
            for (l, wx) in wx.iter().enumerate() {
                s += wx * wy * self.get(i as i64 + l as i64 - 1, j as i64 + k as i64 - 1);
            }
        }
        s
    }
    fn finer(&self, n: usize) -> Map {
        Map::make(n, |x, y| self.at(x, y))
    }
    /// Box blur over `r` cells each way, twice.
    fn blur(&self, r: usize) -> Map {
        let w = self.n + 1;
        let line = |src: &[f32]| -> Vec<f32> {
            let at = |i: i64| src[i.clamp(0, w as i64 - 1) as usize];
            let mut s: f32 = (-(r as i64)..=r as i64).map(at).sum();
            (0..w as i64)
                .map(|i| {
                    let o = s / (2 * r + 1) as f32;
                    s += at(i + r as i64 + 1) - at(i - r as i64);
                    o
                })
                .collect()
        };
        let turn = |v: &[f32]| -> Vec<f32> {
            (0..w * w)
                .into_par_iter()
                .map(|i| v[i % w * w + i / w])
                .collect()
        };
        let pass = |v: &[f32]| -> Vec<f32> { v.par_chunks(w).flat_map_iter(line).collect() };
        let mut v = self.v.clone();
        for _ in 0..2 {
            v = turn(&pass(&turn(&pass(&v))));
        }
        Map { n: self.n, v }
    }
    fn range(&self) -> (f32, f32) {
        self.v
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)))
    }
}

/// The land before water: 0 to about 1, and how fast it rises.
fn lie(s: &Setup, x: f32, y: f32) -> f32 {
    let sd = s.seed.wrapping_mul(0x9e37_79b9) ^ 0x51ed;
    // bent, so nothing is a circle or a straight line
    let (u, v) = (
        x + 0.12 * fbm(x * 2.0, y * 2.0, 4, sd ^ 1),
        y + 0.12 * fbm(x * 2.0 + 7.7, y * 2.0, 4, sd ^ 2),
    );
    let edge = {
        let d = x.min(1.0 - x).min(y).min(1.0 - y);
        step(0.0, 0.22, d + 0.05 * fbm(x * 5.0, y * 5.0, 3, sd ^ 3))
    };
    let soft = 0.5 + 0.5 * fbm(u * 3.0, v * 3.0, 5, sd ^ 4);
    match s.form {
        Form::Ridge => {
            let mid =
                0.5 + 0.13 * noise2(u * 2.2, 3.3, sd ^ 5) + 0.05 * noise2(u * 6.0, 1.3, sd ^ 6);
            let across = 1.0 - ((v - mid).abs() / 0.42).min(1.0);
            let along = 0.72 + 0.28 * noise2(u * 3.7, 9.1, sd ^ 7);
            edge * (0.75 * across.powf(1.15) * along + 0.25 * soft * across.sqrt())
        }
        Form::Peaks => {
            let r = 1.0 - (fbm(u * 2.6, v * 2.6, 4, sd ^ 8) * 1.9).abs().min(1.0);
            edge * (0.65 * r * r + 0.35 * soft)
        }
        Form::Hills => 0.25 + 0.75 * soft * soft * 1.6,
        Form::Valley => {
            let mid = 0.5 + 0.16 * noise2(u * 1.8, 5.5, sd ^ 9);
            let d = ((v - mid).abs() / 0.5).min(1.0);
            0.03 * (1.0 - x) + step(0.06, 0.85, d) * (0.7 + 0.3 * soft)
        }
        Form::Island => {
            let d = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
            let r = step(0.46, 0.05, d + 0.09 * fbm(x * 4.0, y * 4.0, 3, sd ^ 10));
            r * (0.55 * r + 0.45 * soft)
        }
        Form::Plain => 0.3 + 0.5 * soft,
    }
}

/// Neighbours: x, y, distance in cells.
const AROUND: [(i64, i64, f32); 8] = [
    (1, 0, 1.0),
    (-1, 0, 1.0),
    (0, 1, 1.0),
    (0, -1, 1.0),
    (1, 1, std::f32::consts::SQRT_2),
    (-1, 1, std::f32::consts::SQRT_2),
    (1, -1, std::f32::consts::SQRT_2),
    (-1, -1, std::f32::consts::SQRT_2),
];

/// How hard the rock is at a height (0 soft to 1 hard): beds of different thickness, a little tilted.
fn hard(s: &Setup, x: f32, y: f32, h: f32) -> f32 {
    if s.rock != Rock::Cliff {
        return 0.4;
    }
    let sd = s.seed ^ 0xbed5;
    let t = h + 0.12 * (x - 0.5) + 0.07 * (y - 0.5) + 0.03 * noise2(x * 4.0, y * 4.0, sd);
    step(
        -0.25,
        0.35,
        noise2(t * 9.0, 0.5, sd ^ 1) + 0.5 * noise2(t * 23.0, 2.5, sd ^ 2),
    )
}

struct Flow {
    /// Cells from the outlets up.
    order: Vec<u32>,
    /// Where each one drains to, and how far that is in cells.
    down: Vec<(u32, f32)>,
    /// Water level: above the ground in hollows.
    level: Vec<f32>,
}

fn flow(s: &Setup, m: &Map) -> Flow {
    let w = m.n + 1;
    let count = w * w;
    // whole numbers keep the order the same on every machine
    let key = |h: f32| ((h as f64 + 16.0) * 1e8) as u64;
    let mut heap = std::collections::BinaryHeap::with_capacity(w * 8);
    let mut seen = vec![u32::MAX; count];
    let mut parent = vec![u32::MAX; count];
    let mut level = m.v.clone();
    let mut order: Vec<u32> = Vec::with_capacity(count);
    let outlet = |x: usize, y: usize| match s.form {
        // the river leaves at the low end only
        Form::Valley => x == m.n,
        _ => x == 0 || y == 0 || x == m.n || y == m.n,
    };
    for (i, p) in parent.iter_mut().enumerate() {
        if outlet(i % w, i / w) {
            heap.push(std::cmp::Reverse((key(m.v[i]), i as u32)));
            *p = i as u32;
        }
    }
    while let Some(std::cmp::Reverse((_, i))) = heap.pop() {
        seen[i as usize] = order.len() as u32;
        order.push(i);
        let (x, y) = ((i as usize % w) as i64, (i as usize / w) as i64);
        for (dx, dy, _) in AROUND {
            let (a, b) = (x + dx, y + dy);
            if a < 0 || b < 0 || a > m.n as i64 || b > m.n as i64 {
                continue;
            }
            let j = a as usize + b as usize * w;
            if parent[j] != u32::MAX {
                continue;
            }
            parent[j] = i;
            level[j] = m.v[j].max(level[i as usize] + 1e-7);
            heap.push(std::cmp::Reverse((key(level[j]), j as u32)));
        }
    }
    // straight down where there is a way down; distances a little uneven, so valleys do not follow the grid
    let down = (0..count)
        .into_par_iter()
        .map(|i| {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            let mut best = (parent[i], 1.0f32, 0.0f32);
            if parent[i] as usize == i {
                return (i as u32, 1.0);
            }
            for (k, (dx, dy, d)) in AROUND.iter().enumerate() {
                let (a, b) = (x + dx, y + dy);
                if a < 0 || b < 0 || a > m.n as i64 || b > m.n as i64 {
                    continue;
                }
                let j = a as usize + b as usize * w;
                let d = d * (0.75 + 0.5 * to_01(hash3(i as u32, k as u32, s.seed)));
                let fall = (level[i] - level[j]) / d;
                if fall > best.2 && seen[j] < seen[i] {
                    best = (j as u32, d, fall);
                }
            }
            (best.0, best.1)
        })
        .collect();
    Flow { order, down, level }
}

/// Share of the land that drains through each cell.
fn drained(f: &Flow, n: usize) -> Vec<f32> {
    let one = 1.0 / (n * n) as f32;
    let mut a = vec![one; f.down.len()];
    for i in f.order.iter().rev() {
        let d = f.down[*i as usize].0;
        if d != *i {
            a[d as usize] += a[*i as usize];
        }
    }
    a
}

/// What the land is made of, on one grid.
struct Land {
    /// Heights 0 to 1.
    h: Map,
    /// Loose stones lying on the rock, same unit.
    scree: Map,
    /// Water that passes, 0 to 1 (logarithm).
    wet: Map,
}

fn shape(s: &Setup, pic: Option<&Grey>) -> Land {
    // slopes are heights over sides here: this makes them degrees
    let run = (s.size[0] * s.size[1]).sqrt() / s.height;
    let tall = |deg: f32| deg.to_radians().tan() * run;
    let finest = 1024.min(s.cells);
    let given = pic.map(|p| {
        let m = Map::make(finest, |x, y| {
            let e = [0.5 / p.w as f32, 0.5 / p.h as f32];
            p.at([x.clamp(e[0], 1.0 - e[0]), y.clamp(e[1], 1.0 - e[1])])
        });
        // 8 bit pictures come in steps
        m.blur(1)
    });
    let base = |n: usize| match &given {
        Some(g) => g.finer(n),
        None => Map::make(n, |x, y| lie(s, x, y)),
    };
    let sd = s.seed ^ 0xe20d;
    let rounds: &[(usize, usize)] = &[(128, 90), (256, 24), (512, 10), (1024, 4)];
    let mut h = if s.erode > 0.0 && given.is_none() {
        let mut m = base(128);
        // starts flat and rough: rivers find their own way
        m.v.iter_mut()
            .enumerate()
            .for_each(|(i, v)| *v = 0.25 * *v + 0.01 * to_01(hash3(i as u32, 5, sd)));
        m
    } else {
        base(128)
    };
    let mut lift = 0.22;
    let steps: &[(usize, usize)] = if s.erode <= 0.0 {
        &[]
    } else if given.is_some() {
        // the picture has its valleys: only fine ones are added
        &rounds[2..]
    } else {
        rounds
    };
    for (n, times) in steps {
        let n = (*n).min(finest);
        if h.n != n {
            let old = h.finer(n);
            h = if given.is_some() { base(n) } else { old };
            let k = 0.35 / n as f32;
            h.v.iter_mut()
                .enumerate()
                .for_each(|(i, v)| *v += k * (to_01(hash3(i as u32, n as u32, sd)) - 0.5));
        }
        let up = base(n);
        let w = n + 1;
        let cell = 1.0 / n as f32;
        for _ in 0..*times {
            let f = flow(s, &h);
            let area = drained(&f, n);
            let dt = if given.is_some() { 0.05 } else { 0.25 };
            let soft: Vec<(f32, f32)> = (0..h.v.len())
                .into_par_iter()
                .map(|i| {
                    let (x, y) = ((i % w) as f32 * cell, (i / w) as f32 * cell);
                    let q = hard(s, x, y, h.v[i]);
                    // hard beds stand steep and wear slowly
                    let lean = 33.0 + 38.0 * q * q + 5.0 * noise2(x * 31.0, y * 31.0, sd ^ 3);
                    ((1.35 - 0.7 * q) * s.erode.sqrt(), tall(lean) * cell)
                })
                .collect();
            for i in &f.order {
                let i = *i as usize;
                let (d, far) = f.down[i];
                let d = d as usize;
                if d == i {
                    // the rim of the tile
                    if given.is_none() {
                        h.v[i] = 0.1 * up.v[i];
                    }
                    continue;
                }
                let (wear, most) = soft[i];
                let k = wear * area[i].sqrt() * dt / (far * cell);
                let rise = if given.is_some() {
                    0.0
                } else {
                    dt * lift * up.v[i]
                };
                let v = (h.v[i].max(f.level[i] - 1e-6) + rise + k * h.v[d]) / (1.0 + k);
                h.v[i] = v.min(h.v[d] + most * far).max(h.v[d] - 1e-6);
            }
            if given.is_none() {
                let (a, b) = h.range();
                lift *= (1.0 / (b - a).max(1e-3)).clamp(0.8, 1.25);
            }
        }
    }
    if h.n != finest {
        h = if s.erode > 0.0 {
            h.finer(finest)
        } else {
            base(finest)
        };
    }
    if s.erode > 0.0 && s.erode < 1.0 && given.is_none() {
        let b = base(finest);
        let (lo, hi) = h.range();
        h.v.par_iter_mut()
            .zip(&b.v)
            .for_each(|(h, b)| *h = mix(*b, (*h - lo) / (hi - lo).max(1e-6), s.erode));
    }
    let (lo, hi) = h.range();
    h.v.par_iter_mut()
        .for_each(|h| *h = (*h - lo) / (hi - lo).max(1e-6));
    if s.erode > 0.0 && given.is_none() {
        let cell = 1.0 / finest as f32;
        blunt(&mut h, 9, |i| {
            let (x, y) = (
                (i % (finest + 1)) as f32 * cell,
                (i / (finest + 1)) as f32 * cell,
            );
            tall(46.0 + 9.0 * noise2(x * 37.0, y * 37.0, sd ^ 9)) * cell
        });
    }
    let f = flow(s, &h);
    let area = drained(&f, finest);
    let scree = fall(s, &mut h, run);
    // valley floors fill up with what the water carries
    let wet = Map {
        n: finest,
        v: area
            .par_iter()
            .map(|a| ((a * (finest * finest) as f32).ln() / 12.0).clamp(0.0, 1.0))
            .collect(),
    };
    Land {
        h,
        scree,
        wet: wet.blur(1),
    }
}

/// Towers and blades of rock do not last. What is narrower than `2 r` cells and stands above all that is wider
/// keeps only a slope of `most` a cell. A wall with wide ground behind it is not narrow and stays.
fn blunt(h: &mut Map, r: i64, most: impl Fn(usize) -> f32 + Sync) {
    let w = h.n as i64 + 1;
    // the lowest, then the highest, within a disc
    let disc = |v: &[f32], pick: fn(f32, f32) -> f32| -> Vec<f32> {
        (0..w * w)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let mut best = v[i as usize];
                for b in (y - r).max(0)..=(y + r).min(w - 1) {
                    let half = ((r * r - (b - y) * (b - y)) as f32).sqrt() as i64;
                    let (from, to) = ((x - half).max(0), (x + half).min(w - 1));
                    for a in &v[(b * w + from) as usize..=(b * w + to) as usize] {
                        best = pick(best, *a);
                    }
                }
                best
            })
            .collect()
    };
    let wide = disc(&disc(&h.v, f32::min), f32::max);
    let most: Vec<f32> = (0..h.v.len()).into_par_iter().map(&most).collect();
    // on wide ground the height stays, from there up go slopes
    let mut cap: Vec<f32> = (h.v.par_iter().zip(&wide))
        .map(|(h, o)| if h - o > 1e-6 { f32::INFINITY } else { *h })
        .collect();
    let mut sweep = |i: i64, side: [(i64, i64); 4]| {
        let (x, y) = (i % w, i / w);
        let i = i as usize;
        for (dx, dy) in side {
            let (a, b) = (x + dx, y + dy);
            if a >= 0 && b >= 0 && a < w && b < w {
                let d = ((dx * dx + dy * dy) as f32).sqrt();
                cap[i] = cap[i].min(cap[(b * w + a) as usize] + most[i] * d);
            }
        }
        cap[i] = cap[i].min(h.v[i]).max(wide[i].min(h.v[i]));
    };
    for _ in 0..2 {
        (0..w * w).for_each(|i| sweep(i, [(-1, 0), (0, -1), (-1, -1), (1, -1)]));
        (0..w * w)
            .rev()
            .for_each(|i| sweep(i, [(1, 0), (0, 1), (1, 1), (-1, 1)]));
    }
    h.v = cap;
}

/// Stones break off steep rock and lie below it at the angle loose stones keep. Changes the heights, gives what lies.
fn fall(s: &Setup, h: &mut Map, run: f32) -> Map {
    let n = h.n;
    let w = n + 1;
    let cell = 1.0 / n as f32;
    let mut lies = vec![0.0f32; w * w];
    if s.erode <= 0.0 || s.rock == Rock::None {
        return Map { n, v: lies };
    }
    let tall = |deg: f32| deg.to_radians().tan() * run * cell;
    let (rest, loose) = (tall(35.0), tall(48.0));
    let each = 0.010 * s.erode / 12.0;
    let near = |i: usize| {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        AROUND
            .iter()
            .enumerate()
            .filter_map(move |(k, (dx, dy, d))| {
                let (a, b) = (x + dx, y + dy);
                let on = a >= 0 && b >= 0 && a <= n as i64 && b <= n as i64;
                on.then(|| (k, a as usize + b as usize * w, *d))
            })
    };
    for round in 0..72 {
        let top: Vec<f32> = h.v.par_iter().zip(&lies).map(|(a, b)| a + b).collect();
        // per cell: how much leaves, and to which sides
        let out: Vec<[f32; 8]> = (0..w * w)
            .into_par_iter()
            .map(|i| {
                let mut o = [0.0f32; 8];
                let mut sum = 0.0;
                let mut steep = 0.0f32;
                for (k, j, d) in near(i) {
                    let fall = top[i] - top[j];
                    steep = steep.max((h.v[i] - h.v[j]) / d);
                    let over = fall - rest * d;
                    if over > 0.0 {
                        o[k] = over;
                        sum += over;
                    }
                }
                if sum <= 0.0 {
                    return [0.0; 8];
                }
                // fresh stones for the first rounds, then they only settle
                let fresh = if round < 12 && steep > loose {
                    each * ((steep - loose) / loose).min(1.0)
                        * (0.3 + to_01(hash3(i as u32, 3, s.seed)))
                } else {
                    0.0
                };
                let max = o.iter().fold(0.0f32, |a, b| a.max(*b));
                let go = (lies[i] + fresh).min(max * 0.45);
                o.map(|v| v / sum * go)
            })
            .collect();
        let back = [1, 0, 3, 2, 7, 6, 5, 4];
        let gain: Vec<(f32, f32)> = (0..w * w)
            .into_par_iter()
            .map(|i| {
                let mut g = 0.0;
                for (k, j, _) in near(i) {
                    g += out[j][back[k]];
                }
                (g, out[i].iter().sum())
            })
            .collect();
        for (i, (g, l)) in gain.iter().enumerate() {
            // what no loose stone covers comes off the rock itself
            let rock = (l - lies[i]).max(0.0);
            h.v[i] -= rock;
            lies[i] = (lies[i] - l).max(0.0) + g;
        }
    }
    h.v.par_iter_mut().zip(&lies).for_each(|(h, l)| *h += l);
    Map { n, v: lies }
}

// ---------------------------------------------------------------- the surface

/// Everything about one land that does not depend on the camera.
pub struct Made {
    s: Setup,
    land: Land,
    /// grass, snow, scree (rock is the rest), on the grid of the land.
    masks: [Map; 3],
}

impl Made {
    fn new(s: &Setup, pic: Option<&Grey>) -> Made {
        let land = shape(s, pic);
        let masks = cover(s, &land);
        Made {
            s: s.clone(),
            land,
            masks,
        }
    }

    /// Where something lies, seen from above, north up.
    pub fn mask(&self, name: &str) -> Option<Grey> {
        let k = MASKS.iter().position(|m| *m == name)?;
        let w = self.land.h.n + 1;
        let of = |i: usize| match k {
            3 => {
                let [g, s, c] = [0, 1, 2].map(|k| self.masks[k].v[i]);
                (1.0 - g) * (1.0 - s) * (1.0 - c)
            }
            _ => self.masks[k].v[i],
        };
        // Grey counts rows from the top, `place` reads it with v along +y
        Some(Grey {
            w,
            h: w,
            px: (0..w * w)
                .map(|i| of((w - 1 - i / w) * w + i % w))
                .collect(),
        })
    }

    /// Ground and its normal before slabs and cracks.
    fn plain(&self, x: f32, y: f32) -> (V3, V3) {
        let s = &self.s;
        let e = 1.0 / self.land.h.n as f32;
        let h = |x: f32, y: f32| self.land.h.at(x, y) * s.height;
        let z = h(x, y);
        let n = [
            -(h(x + e, y) - h(x - e, y)) / (2.0 * e * s.size[0]),
            -(h(x, y + e) - h(x, y - e)) / (2.0 * e * s.size[1]),
            1.0,
        ];
        let l = (n[0] * n[0] + n[1] * n[1] + 1.0).sqrt();
        (
            [(x - 0.5) * s.size[0], (y - 0.5) * s.size[1], z],
            n.map(|v| v / l),
        )
    }

    /// A point of the surface with all its rock.
    fn point(&self, x: f32, y: f32) -> V3 {
        let s = &self.s;
        let (p, n) = self.plain(x, y);
        let edge = x.min(1.0 - x).min(y).min(1.0 - y);
        if s.rock == Rock::None || edge <= 0.0 {
            return p;
        }
        let sd = s.seed ^ 0x0c11;
        let deg = n[2].clamp(-1.0, 1.0).acos().to_degrees();
        let loose =
            (self.land.scree.at(x, y) * s.height / (0.004 * s.height + 0.05)).clamp(0.0, 1.0);
        let bare = step(30.0, 46.0, deg) * (1.0 - 0.85 * loose);
        let big = (s.size[0] * s.size[1]).sqrt();
        let mut out = 0.0;
        let mut up = 0.0;
        if bare > 0.0 {
            // three sizes, each a quarter of the one before; none finer than the grid can hold
            let mut size = (big / 28.0).min(s.height / 5.0);
            let least = big / s.cells as f32 * 2.5;
            for k in 0..4u32 {
                if size < least {
                    break;
                }
                let q = p.map(|v| v / size);
                let bend = 0.35 * noise3(q.map(|v| v * 0.6), sd ^ k);
                if s.rock == Rock::Cliff {
                    // beds: each stands out by its own amount, with a sharp upper edge and an undercut
                    let t = q[2] * 1.7 + 0.25 * q[0] + 0.14 * q[1] + bend;
                    let (i, f) = (t.floor(), t - t.floor());
                    let own = |i: f32| to_01(hash3(i as i32 as u32, k, sd ^ 21)) - 0.5;
                    let bed = mix(own(i), own(i + 1.0), step(0.82, 1.0, f))
                        + 0.25 * (f - 0.5) * step(1.0, 0.8, f);
                    // slabs between upright cracks
                    let (gap, own) = crack(
                        [q[0] * 1.1 + bend, q[1] * 1.1 - bend, q[2] * 0.45],
                        sd ^ (31 + k),
                    );
                    out += size * (0.30 * bed + 0.20 * own - 0.20 * step(0.16, 0.0, gap));
                } else {
                    out += size * 0.22 * bend;
                }
                size /= 3.7;
            }
            out *= bare;
        }
        // stones and tufts: fine unevenness everywhere, least where stones have settled
        let fine = big / 220.0;
        up += fine * 0.05 * (1.0 - 0.5 * loose) * fbm(p[0] / fine, p[1] / fine, 4, sd ^ 41);
        // sideways on walls, never past the rim
        let flat = (n[0] * n[0] + n[1] * n[1]).sqrt().max(1e-6);
        let side = [n[0] / flat, n[1] / flat];
        // a crest or a gully is no wall: there the land around does not lean the way the spot does
        let wide = |d: f32| {
            let h = |x: f32, y: f32| self.land.h.at(x, y) * s.height;
            let (dx, dy) = (d / s.size[0], d / s.size[1]);
            let gx = (h(x - dx, y) - h(x + dx, y)) / (2.0 * d);
            let gy = (h(x, y - dy) - h(x, y + dy)) / (2.0 * d);
            (gx * side[0] + gy * side[1]) * n[2] / flat
        };
        let lean = if out == 0.0 {
            0.0
        } else {
            wide(big / 90.0).min(wide(big / 40.0))
        };
        let out = out * step(0.0, 0.03, edge) * step(0.15, 0.55, lean);
        [
            p[0] + side[0] * out * 0.92,
            p[1] + side[1] * out * 0.92,
            p[2] + out * 0.18 + up,
        ]
    }

    /// Colour of the ground, linear.
    fn colour(&self, x: f32, y: f32, p: V3) -> V3 {
        let s = &self.s;
        let sd = s.seed ^ 0xc010;
        let big = (s.size[0] * s.size[1]).sqrt();
        let n1 = fbm(p[0] / big * 40.0, p[1] / big * 40.0, 4, sd);
        let n2 = noise3(p.map(|v| v / big * 160.0), sd ^ 1);
        let m = |k: usize| self.masks[k].at(x, y).clamp(0.0, 1.0);
        let lay = |a: V3, b: V3, t: f32| [0, 1, 2].map(|k| mix(a[k], b[k], t));
        let bed = hard(s, x, y, p[2] / s.height);
        let rock = lay([0.15, 0.135, 0.12], [0.27, 0.25, 0.225], bed);
        let rock = rock.map(|v| v * (1.0 + 0.35 * n1 + 0.25 * n2));
        let scree = [0.30, 0.28, 0.25].map(|v: f32| v * (1.0 + 0.25 * n1 + 0.2 * n2));
        let high = step(0.2, 0.9, p[2] / s.height / s.grass.max(0.05));
        let grass = lay(
            [0.075, 0.115, 0.03],
            [0.17, 0.155, 0.065],
            (high + 0.6 * n1).clamp(0.0, 1.0),
        );
        let grass = lay(
            grass,
            [0.05, 0.09, 0.025],
            self.land.wet.at(x, y).clamp(0.0, 1.0) * 0.6,
        )
        .map(|v| v * (1.0 + 0.2 * n2));
        // borders are broken, not blurred
        let cut = |t: f32, k: f32| step(0.35, 0.65, t + k * n2 + 0.5 * k * n1);
        let c = lay(rock, scree, cut(m(2), 0.18));
        let c = lay(c, grass, cut(m(0), 0.25));
        lay(c, [0.80, 0.83, 0.88], cut(m(1), 0.16))
    }
}

/// Where grass, snow and scree lie: 0 to 1 each.
fn cover(s: &Setup, l: &Land) -> [Map; 3] {
    let n = l.h.n;
    let e = 1.0 / n as f32;
    let sd = s.seed ^ 0x5e0;
    // the slope as grass, a drift and a snow field feel it: at three sizes
    let maps = [
        l.h.clone(),
        l.h.blur((n / 256).max(1)),
        l.h.blur((n / 64).max(2)),
    ];
    let slope = |m: &Map, x: f32, y: f32| {
        let dx = (m.at(x + e, y) - m.at(x - e, y)) * s.height / (2.0 * e * s.size[0]);
        let dy = (m.at(x, y + e) - m.at(x, y - e)) * s.height / (2.0 * e * s.size[1]);
        (dx, dy, (dx * dx + dy * dy).sqrt().atan().to_degrees())
    };
    let dir = |a: f32| (a.sin(), a.cos());
    let (sun, wind) = (dir(s.sun), dir(s.wind));
    let scree = Map::make(n, |x, y| {
        let (_, _, d) = slope(&maps[0], x, y);
        let t = l.scree.at(x, y) / 0.0035;
        step(0.15, 0.7, t) * step(50.0, 42.0, d)
    });
    let snow = Map::make(n, |x, y| {
        let q = [0, 1, 2].map(|k| slope(&maps[k], x, y));
        // it lies up to about 50 degrees, and a thin shelf in a wall loses it first
        let lies = step(52.0, 38.0, q[0].2) * step(58.0, 40.0, q[1].2) * step(66.0, 44.0, q[2].2);
        let hollow = ((maps[2].at(x, y) - maps[0].at(x, y)) * 22.0).clamp(-0.12, 0.12);
        // slopes that face the sun lose it, slopes behind the wind gather it
        let k = (q[1].0 * q[1].0 + q[1].1 * q[1].1).sqrt().max(0.2);
        let face = |d: (f32, f32)| -(q[1].0 * d.0 + q[1].1 * d.1) / k;
        let line = s.snow + 0.10 * face(sun) + 0.05 * face(wind) - hollow
            + 0.07 * fbm(x * 9.0, y * 9.0, 4, sd);
        lies * step(-0.05, 0.06, l.h.at(x, y) - line)
    });
    let grass = Map::make(n, |x, y| {
        let q = [slope(&maps[0], x, y).2, slope(&maps[1], x, y).2];
        let wet = l.wet.at(x, y);
        let line = s.grass + 0.08 * fbm(x * 7.0, y * 7.0, 4, sd ^ 1) + 0.12 * (wet - 0.25);
        step(0.05, -0.08, l.h.at(x, y) - line)
            * step(40.0, 29.0, q[0])
            * step(44.0, 30.0, q[1])
            * (1.0 - 0.9 * scree.at(x, y).clamp(0.0, 1.0))
    });
    [grass, snow, scree]
}

// ---------------------------------------------------------------- the mesh

/// Most triangles one terrain is cut into; the allowed error grows until it fits.
pub const MOST: usize = 4_000_000;

/// The land as the eyes see it (`to_world`: the object's matrix).
pub fn mesh(m: &Made, detail: f32, eyes: &[Eye], to_world: &(dyn Fn(V3) -> V3 + Sync)) -> MeshData {
    let n = m.s.cells;
    let w = n + 1;
    let at = |i: usize| ((i % w) as f32 / n as f32, (i / w) as f32 / n as f32);
    let pos: Vec<V3> = (0..w * w)
        .into_par_iter()
        .map(|i| {
            let (x, y) = at(i);
            m.point(x, y)
        })
        .collect();
    let seen: Vec<V3> = eyes.iter().map(|e| e.pos).collect();
    let big = m.s.size[0].max(m.s.size[1]);
    // unseen land is cut as from the height of one side above it
    let px = |p: V3| -> f32 {
        if eyes.is_empty() {
            return 1000.0 / big;
        }
        let p = to_world(p);
        eyes.iter()
            .zip(&seen)
            .map(|(e, c)| {
                if e.px < 0.0 {
                    return -e.px;
                }
                let d = (0..3).map(|k| (p[k] - c[k]).powi(2)).sum::<f32>().sqrt();
                e.px / d.max(big * 1e-4)
            })
            .fold(0.0, f32::max)
    };
    // how wrong the middle of an edge would be, in pixels
    let wrong = |mid: usize, a: usize, b: usize| {
        let (p, q, r) = (pos[mid], pos[a], pos[b]);
        let d = (0..3)
            .map(|k| (p[k] - 0.5 * (q[k] + r[k])).powi(2))
            .sum::<f32>()
            .sqrt();
        d * px(p)
    };
    let mut err = vec![0.0f32; w * w];
    let mut s = 1usize;
    while s < n {
        // middles of straight edges, 2 s long
        let straight: Vec<(usize, f32)> = (0..=n / s)
            .into_par_iter()
            .flat_map_iter(|j| {
                let err = &err;
                let wrong = &wrong;
                (0..=n / s).filter(move |i| (i + j) % 2 == 1).map(move |i| {
                    let (x, y) = (i * s, j * s);
                    let id = x + y * w;
                    let (a, b) = if i % 2 == 1 {
                        (id - s, id + s)
                    } else {
                        (id - s * w, id + s * w)
                    };
                    let mut e = wrong(id, a, b);
                    if s > 1 {
                        let h = (s / 2) as i64;
                        for (dx, dy) in [(-h, -h), (h, -h), (-h, h), (h, h)] {
                            let (u, v) = (x as i64 + dx, y as i64 + dy);
                            if u >= 0 && v >= 0 && u <= n as i64 && v <= n as i64 {
                                e = e.max(err[u as usize + v as usize * w]);
                            }
                        }
                    }
                    (id, e)
                })
            })
            .collect();
        straight.into_iter().for_each(|(i, e)| err[i] = e);
        // middles of squares, on a slope from corner to corner
        let slant: Vec<(usize, f32)> = (0..n / (2 * s))
            .into_par_iter()
            .flat_map_iter(|j| {
                let err = &err;
                let wrong = &wrong;
                (0..n / (2 * s)).map(move |i| {
                    let (x, y) = ((2 * i + 1) * s, (2 * j + 1) * s);
                    let id = x + y * w;
                    let (a, b) = if (i + j) % 2 == 0 {
                        (id - s - s * w, id + s + s * w)
                    } else {
                        (id + s - s * w, id - s + s * w)
                    };
                    let e = [id - s, id + s, id - s * w, id + s * w]
                        .iter()
                        .fold(wrong(id, a, b), |e, k| e.max(err[*k]));
                    (id, e)
                })
            })
            .collect();
        slant.into_iter().for_each(|(i, e)| err[i] = e);
        s *= 2;
    }
    let mut most = detail;
    let tris = loop {
        let t = cut(&err, n, most);
        if t.len() <= MOST {
            break t;
        }
        most *= 1.4;
    };
    // only the points in use
    let mut id = vec![u32::MAX; w * w];
    let mut used: Vec<u32> = vec![];
    let mut indices = Vec::with_capacity(tris.len() * 3);
    for t in &tris {
        for v in t {
            let k = &mut id[*v as usize];
            if *k == u32::MAX {
                *k = used.len() as u32;
                used.push(*v);
            }
            indices.push(*k);
        }
    }
    // shading of the full grid, so a coarse triangle still shows what it leaves out
    let normal = |i: usize| -> V3 {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        let p =
            |x: i64, y: i64| pos[x.clamp(0, n as i64) as usize + y.clamp(0, n as i64) as usize * w];
        let (a, b, c, d) = (p(x + 1, y), p(x - 1, y), p(x, y + 1), p(x, y - 1));
        let (u, v) = (
            [0, 1, 2].map(|k| a[k] - b[k]),
            [0, 1, 2].map(|k| c[k] - d[k]),
        );
        let c = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let l = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        if l > 0.0 {
            c.map(|v| v / l)
        } else {
            [0.0, 0.0, 1.0]
        }
    };
    let used: Vec<usize> = used.into_iter().map(|i| i as usize).collect();
    let p = PrimData {
        positions: used.iter().map(|i| pos[*i]).collect(),
        normals: used.par_iter().map(|i| normal(*i)).collect(),
        // metres, seen from above
        uv0: used
            .iter()
            .map(|i| [pos[*i][0], 1.0 - pos[*i][1]])
            .collect(),
        colors: used
            .par_iter()
            .map(|i| {
                let (x, y) = at(*i);
                let c = m.colour(x, y, pos[*i]).map(|v| v.clamp(0.0, 1.0));
                [c[0], c[1], c[2], 1.0]
            })
            .collect(),
        indices,
        ..PrimData::default()
    };
    MeshData { prims: vec![p] }
}

/// Halve triangles wherever the middle of their long edge would be wrong by more than `most`.
fn cut(err: &[f32], n: usize, most: f32) -> Vec<[u32; 3]> {
    let w = n + 1;
    let id = |p: [usize; 2]| (p[0] + p[1] * w) as u32;
    fn go(
        err: &[f32],
        w: usize,
        most: f32,
        t: [[usize; 2]; 3],
        out: &mut Vec<[u32; 3]>,
        id: &dyn Fn([usize; 2]) -> u32,
    ) {
        let [a, b, c] = t;
        // the slope across one cell has no grid point in its middle
        if a[0].abs_diff(b[0]).max(a[1].abs_diff(b[1])) > 1 {
            let m = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
            if err[m[0] + m[1] * w] > most {
                go(err, w, most, [c, a, m], out, id);
                go(err, w, most, [b, c, m], out, id);
                return;
            }
        }
        out.push([id(a), id(b), id(c)]);
    }
    let mut out = vec![];
    go(err, w, most, [[n, n], [0, 0], [n, 0]], &mut out, &id);
    go(err, w, most, [[0, 0], [n, n], [0, n]], &mut out, &id);
    out
}

type Kept = (String, Arc<Made>);
static KEPT: LazyLock<Mutex<Vec<Kept>>> = LazyLock::new(Default::default);

/// The land of these settings; the last four are kept.
pub fn made(s: &Setup, pic: Option<&Arc<Grey>>) -> Arc<Made> {
    let mut key = Setup {
        // these only matter to the mesh
        detail: 0.0,
        ..s.clone()
    };
    key.from = pic.map(|p| {
        let h = p.px.iter().fold(p.w as u64, |h, v| {
            (h ^ u64::from(v.to_bits())).wrapping_mul(0x100_0000_01b3)
        });
        format!("{h:x}")
    });
    let key = format!("{key:?}");
    if let Some(m) = KEPT
        .lock()
        .expect("no panic inside")
        .iter()
        .find(|x| x.0 == key)
    {
        return m.1.clone();
    }
    let m = Arc::new(Made::new(s, pic.map(|p| &**p)));
    let mut k = KEPT.lock().expect("no panic inside");
    if k.len() >= 4 {
        k.remove(0);
    }
    k.push((key, m.clone()));
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn towers_go_and_walls_stay() {
        // a high plain with a wall, a tower on the low ground, a blade on the high one
        let n = 96;
        let start = Map::make(n, |x, y| {
            let (x, y) = (x * n as f32, y * n as f32);
            let wall = if x > 48.0 { 40.0 } else { 0.0 };
            let tower = if (x - 24.0).hypot(y - 48.0) < 5.0 {
                30.0
            } else {
                0.0
            };
            let blade = if (x - 72.0).abs() < 2.5 { 20.0 } else { 0.0 };
            wall + tower + blade
        });
        let mut h = start.clone();
        blunt(&mut h, 9, |_| 1.0);
        let at = |m: &Map, x: usize, y: usize| m.v[y * (n + 1) + x];
        assert!(at(&h, 24, 48) <= 6.0, "tower {}", at(&h, 24, 48));
        assert!(at(&h, 72, 48) - 40.0 <= 4.0, "blade {}", at(&h, 72, 48));
        assert!(at(&h, 24, 48) >= 3.0 && at(&h, 72, 48) >= 41.0);
        for y in 0..=n {
            for x in (0..12).chain(36..60) {
                assert_eq!(at(&h, x, y), at(&start, x, y), "{x} {y}");
            }
        }
    }
}

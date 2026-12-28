// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `world photo= depth=`: what stands in an ordinary photo, as a surface of its own in front of the flat ground, so that things of
//! the scene can go behind it. How far each pixel is comes from a file another program made ([`crate::deep`]).
//!
//! Such files often have the wrong size. The flat ground in them gives it: it is as far below the camera as `ground=` says, and
//! where it would end is eye level.
use crate::deep::Deep;
use crate::snap::Lens;
use kiln_ir::{MeshData, PrimData};

type D3 = [f64; 3];

/// Flat ground in a depth picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Floor {
    /// How high the camera is over it, in the numbers of the file.
    pub high: f64,
    /// Where eye level is by it, 0 to 1 from the top, and how many degrees that falls to the right.
    pub horizon: f32,
    pub roll: f32,
    /// Its part of the picture.
    pub share: f32,
    /// Up, in the camera's right, up and ahead.
    up: D3,
}

/// Depth within this part of what the ground has there is ground.
const FLAT: f64 = 0.03;
/// What is this part of the camera's height over the ground stands on it.
const STANDS: f64 = 0.05;
/// Two neighbours with distances further apart than this are not one surface.
const JUMP: f64 = 1.1;
/// Points in a row of the surface.
const WIDE: usize = 512;

fn dot(a: D3, b: D3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `n` with `m n = b`.
fn solve(m: [D3; 3], b: D3) -> Option<D3> {
    let cross = |a: D3, b: D3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let c = [cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1])];
    let det = dot(m[0], c[0]);
    (det.abs() > 1e-9 * (m[0][0] + m[1][1] + m[2][2]).powi(3)).then(|| std::array::from_fn(|k| (0..3).map(|i| c[i][k] * b[i]).sum::<f64>() / det))
}

/// The plane through `v`, as the `n` with `n.p = 1` on it: its length is one over the distance of the plane.
fn fit(v: impl Iterator<Item = D3>) -> Option<D3> {
    let (mut m, mut b) = ([[0.0; 3]; 3], [0.0; 3]);
    for p in v {
        for i in 0..3 {
            b[i] += p[i];
            (0..3).for_each(|j| m[i][j] += p[i] * p[j]);
        }
    }
    solve(m, b)
}

impl Floor {
    /// The largest flat ground in `d`, for a photo that shows `half` of its width and height a metre ahead.
    pub fn find(d: &Deep, half: [f64; 2]) -> Option<Floor> {
        let step = (d.w / 120).max(1);
        let mut all = 0;
        let mut pts: Vec<D3> = vec![];
        for y in (step / 2..d.h).step_by(step) {
            for x in (step / 2..d.w).step_by(step) {
                all += 1;
                let z = f64::from(d.z[y * d.w + x]);
                if z.is_finite() {
                    pts.push(at(d, half, x, y).map(|c| c * z));
                }
            }
        }
        if pts.len() < 50 {
            return None;
        }
        // it points down in the photo, by 60 degrees at most from its lower edge: no wall, no ceiling
        let level = |n: &D3| -n[1] > 0.5 * dot(*n, *n).sqrt();
        let on = |n: D3| move |p: &&D3| (dot(n, **p) - 1.0).abs() < FLAT;
        let mut seed = 1_u64;
        let mut any = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            pts[(seed >> 33) as usize % pts.len()]
        };
        let mut best: Option<(usize, D3)> = None;
        for _ in 0..600 {
            let Some(n) = fit([any(), any(), any()].into_iter()).filter(level) else { continue };
            let k = pts.iter().filter(on(n)).count();
            if best.is_none_or(|b| k > b.0) {
                best = Some((k, n));
            }
        }
        let mut n = best?.1;
        for _ in 0..4 {
            n = fit(pts.iter().filter(on(n)).copied()).filter(level)?;
        }
        let k = pts.iter().filter(on(n)).count();
        let share = k as f32 / all as f32;
        let high = 1.0 / dot(n, n).sqrt();
        let up = n.map(|x| -x * high);
        // a direction in which up is level: eye level, in the middle column
        let y = -up[2] / up[1];
        let horizon = (0.5 - y / (2.0 * half[1])) as f32;
        (share >= 0.04).then(|| Floor { high, horizon, roll: (up[0] / up[1]).atan().to_degrees() as f32, share, up })
    }
}

/// The direction of a pixel, for a metre ahead: right, up, ahead. The outermost ones reach to the edge of the photo.
fn at(d: &Deep, half: [f64; 2], x: usize, y: usize) -> D3 {
    let of = |i: usize, n: usize| match i {
        0 => -1.0,
        i if i + 1 == n => 1.0,
        i => (2 * i + 1) as f64 / n as f64 - 1.0,
    };
    [of(x, d.w) * half[0], -of(y, d.h) * half[1], 1.0]
}

/// What stands in the photo.
#[derive(Clone, Debug)]
pub struct Stands {
    /// In the photo's own axes: it looks along +y from `eye` metres over the ground at 0, 0, 0.
    pub mesh: MeshData,
    /// Its part of the photo, and from where to where it stands (all but the last hundredth on each side), metres.
    pub share: f32,
    pub from: f32,
    pub to: f32,
    pub floor: Option<Floor>,
}

/// The surface of all that stands on the ground in `d`, up to `far` metres away.
pub fn stands(d: &Deep, lens: &Lens, eye: f64, far: f64) -> Stands {
    let half = lens.half();
    let floor = Floor::find(d, half);
    // without ground its numbers are taken as metres
    let k = floor.map_or(1.0, |f| eye / f.high);
    let step = d.w.div_ceil(WIDE).max(1);
    let line = |n: usize| (0..n - 1).step_by(step).chain([n - 1]).collect::<Vec<_>>();
    let (xs, ys) = (line(d.w), line(d.h));
    struct Point {
        z: f64,
        up: bool,
        id: u32,
    }
    let mut p = PrimData::default();
    let mut points = Vec::with_capacity(xs.len() * ys.len());
    let mut z_of = vec![];
    for &y in &ys {
        for &x in &xs {
            let z = f64::from(d.z[y * d.w + x]) * k;
            let c = at(d, half, x, y);
            let near = z.is_finite() && z * dot(c, c).sqrt() < far;
            let up = near && floor.is_none_or(|f| dot(f.up, c) * z + eye > STANDS * eye);
            if up {
                z_of.push(z as f32);
            }
            points.push(Point { z: if near { z } else { f64::NAN }, up, id: u32::MAX });
        }
    }
    let share = z_of.len() as f32 / points.len() as f32;
    let w = xs.len();
    let mut one = |i: usize, points: &mut Vec<Point>| {
        if points[i].id == u32::MAX {
            points[i].id = p.positions.len() as u32;
            let c = at(d, half, xs[i % w], ys[i / w]);
            let r = lens.ray(c);
            let q = r.map(|x| x * points[i].z);
            let len = dot(r, r).sqrt();
            p.positions.push([q[0] as f32, q[1] as f32, (q[2] + eye) as f32]);
            p.normals.push(r.map(|x| (-x / len) as f32));
            p.uv0.push(lens.uv(r).map(|x| x as f32));
        }
        points[i].id
    };
    let mut tris = vec![];
    for y in 0..ys.len() - 1 {
        for x in 0..w - 1 {
            let i = y * w + x;
            for t in [[i, i + w, i + 1], [i + 1, i + w, i + w + 1]] {
                let z = t.map(|i| points[i].z);
                let (lo, hi) = (z[0].min(z[1]).min(z[2]), z[0].max(z[1]).max(z[2]));
                // it goes down to the ground it stands on, not to the ground behind it
                let near = t.iter().filter(|i| points[**i].up).map(|i| points[*i].z).fold(f64::MAX, f64::min);
                let behind = t.iter().any(|i| !points[*i].up && points[*i].z > near * (1.0 + FLAT));
                if z.iter().all(|z| z.is_finite()) && hi < lo * JUMP && near < f64::MAX && !behind {
                    tris.extend(t.map(|i| one(i, &mut points)));
                }
            }
        }
    }
    p.indices = tris;
    z_of.sort_by(f32::total_cmp);
    let part = |q: usize| z_of.get(z_of.len() * q / 100).copied().unwrap_or(0.0);
    Stands { mesh: MeshData { prims: vec![p] }, share, from: part(1), to: part(98), floor }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wall of 2 m, 5 m away and 1 m wide on flat ground under a sky, 1.6 m under a camera; its numbers `k` times too large.
    fn place(lens: &Lens, k: f64) -> Deep {
        let (w, h) = (400, 300);
        let mut d = Deep { w, h, z: vec![f32::NAN; w * h], fov: None };
        for i in 0..w * h {
            let r = lens.ray(at(&d, lens.half(), i % w, i / w));
            let wall = 5.0 / r[1];
            let q = r.map(|x| x * wall);
            let z = if (-1.0..0.0).contains(&q[0]) && (-1.6..0.4).contains(&q[2]) {
                wall
            } else if r[2] < -0.01 {
                -1.6 / r[2]
            } else {
                continue;
            };
            // depth programs are a little uneven
            let off = 1.0 + 0.01 * ((i * 7919 % 101) as f64 / 50.0 - 1.0);
            d.z[i] = (z * k * off) as f32;
        }
        d
    }

    #[test]
    fn the_ground_gives_size_and_eye_level() {
        let lens = Lens::new([4000, 3000], 28.0, 0.4, 2.0);
        let f = Floor::find(&place(&lens, 3.7), lens.half()).unwrap();
        assert!((f.high / (1.6 * 3.7) - 1.0).abs() < 0.01, "{f:?}");
        assert!((f.horizon - 0.4).abs() < 0.005 && (f.roll - 2.0).abs() < 0.3 && f.share > 0.3, "{f:?}");
        // a wall alone is no ground
        let z = vec![5.0; 400 * 300];
        assert_eq!(Floor::find(&Deep { w: 400, h: 300, z, fov: None }, lens.half()), None);
    }

    #[test]
    fn only_what_stands_is_a_surface() {
        let lens = Lens::new([4000, 3000], 28.0, 0.4, 0.0);
        let s = stands(&place(&lens, 0.3), &lens, 1.6, 100.0);
        assert!((s.from - 5.0).abs() < 0.2 && (s.to - 5.0).abs() < 0.2 && s.share > 0.03, "{} {} {}", s.from, s.to, s.share);
        let p = &s.mesh.prims[0];
        // the wall alone: at its place, as wide and as high as it is, with nothing drawn to the ground behind it
        let ends = |k: usize| p.positions.iter().map(|q| q[k]).fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x), b.max(x)));
        let ((x0, x1), (y0, y1), (z0, z1)) = (ends(0), ends(1), ends(2));
        assert!((x0 + 1.0).abs() < 0.07 && x1.abs() < 0.05 && y0 > 4.6 && y1 < 5.3, "{x0} {x1} {y0} {y1}");
        assert!(z0 > -0.05 && z0 < 0.15 && (z1 - 2.0).abs() < 0.05, "{z0} {z1}");
        assert!(p.indices.len() > 3000 && p.uv0.iter().flatten().all(|x| (0.0..=1.0).contains(x)));
        // one that is behind the dome is on it already
        assert!(stands(&place(&lens, 0.3), &lens, 1.6, 4.0).mesh.prims[0].indices.is_empty());
    }
}

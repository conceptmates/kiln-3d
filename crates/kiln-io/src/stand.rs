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
    pub up: D3,
}

/// Depth within this part of what the ground has there is ground.
const FLAT: f64 = 0.03;
/// Cosine of the angle the ground may have to a known level, 8 degrees.
const LEVEL: f64 = 0.99;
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

/// Some 120 points in each row, and how many there would be without sky.
fn points(d: &Deep, half: [f64; 2]) -> (Vec<D3>, usize) {
    let step = (d.w / 120).max(1);
    let mut all = 0;
    let mut pts = vec![];
    for y in (step / 2..d.h).step_by(step) {
        for x in (step / 2..d.w).step_by(step) {
            all += 1;
            let z = f64::from(d.z[y * d.w + x]);
            if z.is_finite() {
                pts.push(at(d, half, x, y).map(|c| c * z));
            }
        }
    }
    (pts, all)
}

impl Floor {
    /// The plane `n.p = 1` as ground on this part of a photo.
    fn of(n: D3, half: [f64; 2], share: f32) -> Floor {
        let high = 1.0 / dot(n, n).sqrt();
        let up = n.map(|x| -x * high);
        // a direction in which up is level: eye level, in the middle column
        let y = -up[2] / up[1];
        let horizon = (0.5 - y / (2.0 * half[1])) as f32;
        Floor { high, horizon, roll: (up[0] / up[1]).atan().to_degrees() as f32, share, up }
    }

    /// The same ground when up is `up`: as far under the camera as the middle of all that lies on it.
    pub fn along(&self, d: &Deep, half: [f64; 2], up: D3) -> Floor {
        let n = self.up.map(|x| -x / self.high);
        let mut low: Vec<f64> = points(d, half).0.iter().filter(|p| (dot(n, **p) - 1.0).abs() < FLAT).map(|p| -dot(up, *p)).collect();
        low.sort_by(f64::total_cmp);
        let high = low.get(low.len() / 2).copied().filter(|h| *h > 0.0).unwrap_or(self.high);
        Floor::of(up.map(|x| -x / high), half, self.share)
    }

    /// The largest flat ground in `d`, for a photo that shows `half` of its width and height a metre ahead. When `d` says which way is
    /// up, it is the lowest level surface instead: a table is level too.
    pub fn find(d: &Deep, half: [f64; 2]) -> Option<Floor> {
        let (pts, all) = points(d, half);
        if pts.len() < 50 {
            return None;
        }
        // it points down in the photo, by 60 degrees at most from its lower edge: no wall, no ceiling
        let level = |n: &D3| match d.up {
            Some(up) => -dot(*n, up) > LEVEL * dot(*n, *n).sqrt(),
            None => -n[1] > 0.5 * dot(*n, *n).sqrt(),
        };
        let on = |n: D3| move |p: &&D3| (dot(n, **p) - 1.0).abs() < FLAT;
        let n = if let Some(up) = d.up {
            let first = lowest(&pts, up)?;
            let mut n = first;
            for _ in 0..4 {
                match fit(pts.iter().filter(on(n)).copied()).filter(level) {
                    Some(m) => n = m,
                    // too little of it to say how it lies: as level as the photo
                    None => {
                        n = first;
                        break;
                    }
                }
            }
            n
        } else {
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
            n
        };
        let k = pts.iter().filter(on(n)).count();
        let share = k as f32 / all as f32;
        (share >= 0.04).then(|| Floor::of(n, half, share))
    }
}

/// The level surface with the most of the photo on it and the least under it, as the `n` of [`fit`]: the floor goes on under a table,
/// nothing does under the floor.
fn lowest(pts: &[D3], up: D3) -> Option<D3> {
    // the further away, the more a small error of the tilt and of the depth lifts and sinks it
    let all: Vec<[f64; 2]> = pts.iter().map(|p| [-dot(up, *p), dot(*p, *p).sqrt()]).collect();
    let score = |high: f64| {
        let (mut on, mut under) = (0_i64, 0_i64);
        for [low, far] in &all {
            let off = low - high;
            on += i64::from(off.abs() < 0.04 * high + 0.02 * far);
            under += i64::from(off > 0.15 * high + 0.06 * far);
        }
        on - 4 * under
    };
    let step = (all.len() / 400).max(1);
    let highs = all.iter().step_by(step).map(|p| p[0]).filter(|h| *h > 1e-6);
    let best = highs.map(|h| (score(h), h)).max_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)))?;
    // a height at the edge of what lies on it counts as much as one in the middle, and with the foot of a wall more: to the middle
    let mut high = best.1;
    for _ in 0..4 {
        let mut near: Vec<f64> = all.iter().filter(|p| (p[0] - high).abs() < 0.04 * high + 0.02 * p[1]).map(|p| p[0]).collect();
        near.sort_by(f64::total_cmp);
        high = *near.get(near.len() / 2)?;
    }
    (best.0 > 0).then(|| up.map(|x| -x / high))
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
        let mut d = Deep { w, h, z: vec![f32::NAN; w * h], fov: None, up: None };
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
        assert_eq!(Floor::find(&Deep { w: 400, h: 300, z, fov: None, up: None }, lens.half()), None);
    }

    /// A table takes most of the photo, the floor is under it: with the way up known the floor is found, without it the table.
    #[test]
    fn a_table_is_no_floor_when_up_is_known() {
        let lens = Lens::new([400, 300], 28.0, 0.2, 0.0);
        let half = lens.half();
        let (w, h) = (400, 300);
        let up = [0.0, lens.pitch.cos(), lens.pitch.sin()];
        let mut d = Deep { w, h, z: vec![f32::NAN; w * h], fov: None, up: None };
        for y in 0..h {
            for x in 0..w {
                let c = at(&d, half, x, y);
                let down = -dot(up, c);
                if down > 0.02 {
                    // the table is 0.5 under the camera and ends 1.4 ahead, the floor is 1.4 under it
                    let table = 0.5 / down;
                    d.z[y * w + x] = if table < 1.4 { table } else { 1.4 / down } as f32;
                }
            }
        }
        assert!((Floor::find(&d, half).unwrap().high - 0.5).abs() < 0.02);
        d.up = Some(up);
        let f = Floor::find(&d, half).unwrap();
        assert!((f.high - 1.4).abs() < 0.02 && (f.horizon - 0.2).abs() < 0.01, "{f:?}");
        // the way up two degrees wrong
        let off = lens.pitch + 2f64.to_radians();
        d.up = Some([0.0, off.cos(), off.sin()]);
        let f = Floor::find(&d, half).unwrap();
        assert!((f.high - 1.4).abs() < 0.03, "{f:?}");
    }

    /// Ground up to a wall as wide as the photo: the foot of the wall draws the height that has the most on it up, and with some
    /// lenses nothing was found there.
    #[test]
    fn ground_before_a_wall_is_found_with_any_lens() {
        let true_ = Lens::new([504, 284], 28.0, 0.33, 0.0);
        let (w, h) = (504, 284);
        let mut d = Deep { w, h, z: vec![f32::NAN; w * h], fov: None, up: None };
        for i in 0..w * h {
            let r = true_.ray(at(&d, true_.half(), i % w, i / w));
            d.z[i] = if r[2] < -1e-3 { (1.2 / -r[2]).min(7.4 / r[1]) } else { 7.4 / r[1] } as f32;
        }
        for mm in 24..=36 {
            let lens = Lens::new([w, h], mm as f32, 0.33, 0.0);
            d.up = Some([0.0, lens.pitch.cos(), lens.pitch.sin()]);
            let f = Floor::find(&d, lens.half()).unwrap_or_else(|| panic!("none with {mm} mm"));
            // a longer lens makes all of the picture narrower, and the ground nearer
            assert!(f.share > 0.3 && (f.high * f64::from(mm) / 28.0 / 1.2 - 1.0).abs() < 0.08, "{mm} mm: {f:?}");
        }
    }

    #[test]
    fn the_same_ground_lies_elsewhere_when_up_does() {
        let lens = Lens::new([4000, 3000], 28.0, 0.4, 0.0);
        let d = place(&lens, 1.0);
        let f = Floor::find(&d, lens.half()).unwrap();
        let same = f.along(&d, lens.half(), f.up);
        assert!((same.high / f.high - 1.0).abs() < 0.005 && same.share == f.share && (same.horizon - f.horizon).abs() < 1e-5, "{f:?} {same:?}");
        // a camera that looks two degrees further down has eye level higher in its picture, and what lies ahead is deeper under it
        let (s, c) = 2f64.to_radians().sin_cos();
        let up = [f.up[0], f.up[1] * c + f.up[2] * s, f.up[2] * c - f.up[1] * s];
        let low = f.along(&d, lens.half(), up);
        assert!((1.05..1.2).contains(&(low.high / f.high)) && low.horizon < f.horizon - 0.02, "{f:?} {low:?}");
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

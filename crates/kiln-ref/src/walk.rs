// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! How a camera went through a part of a shot: from the points followed from frame to frame, and the distances in one picture of it.
//! When a camera turns, near and far things move alike; when it steps to the side, what is near moves more.
use crate::eye::{middle, Eye};
use crate::way::{mul, spin, turned, Go, Step, M3, ONE, V3};
use kiln_io::deep::Deep;
use nalgebra::{Matrix6, Vector6};

/// Points followed from one frame into the next: from x, y, to x, y, in pixels from the upper left corner.
pub type Pairs = Vec<[f32; 4]>;

/// Fewer points with a distance say nothing.
const LEAST: usize = 20;
/// How far off a point may be, pixels, and what errors of the distances add, a part of its way.
const OFF: f64 = 0.6;
const ROUGH: f64 = 0.1;
/// How well points are followed in a good film, pixels.
const FINE: f64 = 0.15;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Walk {
    /// Into each frame of the part; steps in the numbers of its distances.
    pub goes: Vec<Go>,
    /// One over the distance of the points on the way into its first frame and out of its last one; none is beside its picture.
    pub ends: [Vec<Option<f64>>; 2],
}

/// A picture with its distances, half of its width and height a metre ahead, and how far its middle distance is.
struct Map<'a> {
    deep: &'a Deep,
    half: [f64; 2],
    far: f64,
}

impl Map<'_> {
    /// One over the distance of what a camera at `at`, turned by `rot` in the axes of the picture, sees in direction `d`. 0 is sky.
    fn near(&self, rot: &M3, at: V3, d: V3) -> Option<f64> {
        let v = turned(rot, d);
        let mut k = 1.0 / self.far;
        // where it is in the picture hangs on how far it is, and that on where it is
        for _ in 0..4 {
            let c: V3 = std::array::from_fn(|i| v[i] + at[i] * k);
            let [x, y] = [c[0] / -c[2], c[1] / -c[2]];
            let [a, b] = [x / self.half[0], -y / self.half[1]];
            if c[2] > -0.05 || a.abs().max(b.abs()) > 1.1 {
                return None;
            }
            let cell = |v: f64, n: usize| (((v + 1.0) / 2.0 * n as f64).max(0.0) as usize).min(n - 1);
            let z = f64::from(self.deep.z[cell(b, self.deep.h) * self.deep.w + cell(a, self.deep.w)]);
            if !z.is_finite() {
                return Some(0.0);
            }
            let s = [x * z - at[0], y * z - at[1], -z - at[2]];
            let ahead = -(0..3).map(|i| rot[i][2] * s[i]).sum::<f64>();
            if ahead < 0.02 * self.far {
                return None;
            }
            k = 1.0 / ahead;
        }
        Some(k)
    }
}

/// The turn and step, from `g` on, after which each thing in direction `d`, `k` = one over its distance, is seen at `q`, a metre
/// ahead. `px`: a pixel there.
fn solve(v: &[(V3, f64, [f64; 2])], mut g: Go, px: f64) -> Option<Go> {
    let long = |d: &V3, q: &[f64; 2]| (q[0] - d[0]).hypot(q[1] - d[1]);
    for _ in 0..10 {
        // where each is now, and what is left of its way in units of what is usual
        let now: Vec<(V3, [f64; 2], f64)> = v
            .iter()
            .map(|(d, k, q)| {
                let c: V3 = std::array::from_fn(|i| d[i] - k * g.go[i]);
                let y: V3 = std::array::from_fn(|i| (0..3).map(|j| g.turn[j][i] * c[j]).sum());
                let left = [q[0] + y[0] / y[2], q[1] + y[1] / y[2]];
                let off = if y[2] > -0.05 { f64::INFINITY } else { left[0].hypot(left[1]) / (FINE * px).hypot(ROUGH * long(d, q)) };
                (y, left, off)
            })
            .collect();
        let with = now.iter().zip(v).filter(|((_, l, off), (d, _, q))| off.is_finite() && l[0].hypot(l[1]) < (OFF * px).hypot(ROUGH * long(d, q))).count();
        g.share = with as f64 / v.len() as f64;
        // what is much further off than most goes its own way
        let mut most: Vec<f64> = now.iter().map(|n| n.2).collect();
        most.sort_unstable_by(f64::total_cmp);
        let soft = (1.5 * most[most.len() / 2]).clamp(1.0, 20.0);
        let (mut a, mut b) = (Matrix6::<f64>::zeros(), Vector6::<f64>::zeros());
        for ((y, left, off), (d, k, q)) in now.iter().zip(v).filter(|n| n.0.2.is_finite()) {
            let much = 1.0 / ((1.0 + (off / soft).powi(2)).powi(2) * ((FINE * px).powi(2) + (ROUGH * long(d, q)).powi(2)));
            let z = -1.0 / y[2];
            let (u, w) = (y[0] * z, y[1] * z);
            // what a small turn and a small step change
            let rows = [[-u * y[1], u * y[0] - y[2], y[1], -k, 0.0, -k * u], [y[2] - w * y[1], w * y[0], -y[0], 0.0, -k, -k * w]];
            for (r, row) in left.iter().zip(rows) {
                let row = Vector6::from(row) * z;
                a += much * row * row.transpose();
                b += much * *r * row;
            }
        }
        // what near and far things do alike is a turn: a step to the side has a small price
        for i in 0..3 {
            let price = if i < 2 { 1e-3 } else { 1e-4 } * a[(3 + i, 3 + i)] + 1e-6 * a[(1, 1)];
            a[(3 + i, 3 + i)] += price;
            b[3 + i] -= price * (0..3).map(|j| g.turn[j][i] * g.go[j]).sum::<f64>();
        }
        let x = a.cholesky()?.solve(&b);
        let go = turned(&g.turn, [x[3], x[4], x[5]]);
        (0..3).for_each(|i| g.go[i] += go[i]);
        g.turn = mul(&g.turn, &spin([x[0], x[1], x[2]]));
    }
    Some(g)
}

/// From the frame `key`, which `eye` shows, one by one to the first and to the last frame of a part, each time with the distances as
/// they are from there. `pairs[i]` leads into its frame i, and one more out of it when the shot goes on; where too few of these points
/// are in the picture, `steps` tell the turn alone. `size`: of the frames.
pub fn walk(pairs: &[Pairs], steps: &[Step], key: usize, eye: &Eye, size: [usize; 2]) -> Walk {
    let [w, h] = size.map(|n| n as f64);
    let px = 2.0 * eye.half[0] / w;
    let ray = |x: f32, y: f32| [(f64::from(x) - w / 2.0) * px, (h / 2.0 - f64::from(y)) * px, -1.0];
    let map = Map { deep: &eye.deep, half: eye.half, far: middle(eye.deep.z.clone()).map_or(1.0, f64::from) };
    let far = |g: Go, k: f64| Go { go: g.go.map(|x| x * k), ..g };
    let mut out = Walk { goes: vec![Go::STILL; steps.len()], ends: [vec![], vec![]] };
    for ahead in [false, true] {
        let (mut rot, mut at) = (ONE, [0.0; 3]);
        let mut j = if ahead { key + 1 } else { key };
        while let Some(list) = pairs.get(j) {
            let ways: Vec<(V3, V3)> = list.iter().map(|p| (ray(p[0], p[1]), ray(p[2], p[3]))).map(|(a, b)| if ahead { (a, b) } else { (b, a) }).collect();
            let near: Vec<Option<f64>> = ways.iter().map(|(d, _)| map.near(&rot, at, *d)).collect();
            if j < steps.len() {
                let of = steps[j].go(1.0 / px, map.far);
                let of = if ahead { of } else { of.back() };
                let v: Vec<_> = ways.iter().zip(&near).filter_map(|((d, q), k)| Some((*d, (*k)? * map.far, [q[0], q[1]]))).collect();
                let g = if v.len() < LEAST { None } else { solve(&v, far(of, 1.0 / map.far), px).map(|g| far(g, map.far)) }.unwrap_or(of);
                let go = turned(&rot, g.go);
                (0..3).for_each(|i| at[i] += go[i]);
                rot = mul(&rot, &g.turn);
                out.goes[j] = if ahead { g } else { g.back() };
            }
            if ahead && j == steps.len() {
                out.ends[1] = near;
                break;
            }
            if ahead {
                j += 1;
            } else if j == 0 {
                out.ends[0] = near;
                break;
            } else {
                j -= 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::way::{chain, Path};
    use kiln_ir::math::{euler_to_quat, quat_to_mat3};

    const SIZE: [usize; 2] = [640, 360];
    const HIGH: f64 = 1.3;

    /// How far along `v` (x right, y ahead, z up) a room is hit from `p`: flat ground, a wall 7.5 m ahead, three boxes before it.
    fn hit(p: V3, v: V3) -> f64 {
        let mut t = if v[1] > 1e-6 { (7.5 - p[1]) / v[1] } else { 60.0 };
        if v[2] < -1e-6 {
            t = t.min(-p[2] / v[2]);
        }
        for (x, y) in [(-1.6, 3.0), (0.4, 4.2), (1.9, 2.4)] {
            let s = (y - p[1]) / v[1];
            if s > 0.0 && s < t && (p[0] + v[0] * s - x).abs() < 0.45 && (0.0..1.4).contains(&(p[2] + v[2] * s)) {
                t = s;
            }
        }
        t.min(60.0)
    }

    /// World from right, up, back, for a camera that looks along +y and is then turned by so many degrees: up, to the left, rolled.
    fn stand(up: f64, left: f64, roll: f64) -> M3 {
        quat_to_mat3(euler_to_quat([90.0 + up, roll, left].map(f64::to_radians)))
    }

    fn half(f: f64) -> [f64; 2] {
        [320.0 / f, 180.0 / f]
    }

    /// What `at(i)` = place and turn of a camera in 41 frames gives: its points from frame to frame, and the distances in frame 20, seen
    /// through a lens of `f` pixels.
    fn film(at: &dyn Fn(f64) -> (V3, M3), f: f64) -> (Vec<Pairs>, Vec<Step>, Deep) {
        let ray = |x: f64, y: f64| [(x - 320.0) / f, (180.0 - y) / f, -1.0];
        let mut pairs = vec![vec![]];
        for i in 0..40 {
            let ((p, r), (q, s)) = (at(f64::from(i)), at(f64::from(i) + 1.0));
            let mut v = vec![];
            for n in 0..200 {
                let (x, y) = (16.0 + 32.0 * f64::from(n % 20) + f64::from(n % 7), 18.0 + 36.0 * f64::from(n / 20) + f64::from(n % 5));
                let d = turned(&r, ray(x, y));
                let t = hit(p, d);
                let to: V3 = std::array::from_fn(|k| p[k] + d[k] * t - q[k]);
                let c: V3 = std::array::from_fn(|k| (0..3).map(|j| s[j][k] * to[j]).sum());
                // followed as well as a program does, to a tenth of a pixel
                let off = |k: i32| 0.1 * f64::from((n * k + i * 31) % 11 - 5) / 5.0;
                let to = [320.0 + f * c[0] / -c[2] + off(3), 180.0 - f * c[1] / -c[2] + off(7)];
                if (0.0..640.0).contains(&to[0]) && (0.0..360.0).contains(&to[1]) {
                    v.push([x, y, to[0], to[1]].map(|x| x as f32));
                }
            }
            pairs.push(v);
        }
        let steps = pairs.iter().map(|v| crate::way::step(&v.iter().map(|p| ([p[0], p[1]].map(f64::from), [p[2], p[3]].map(f64::from))).collect::<Vec<_>>(), 640, 360)).collect();
        let (p, r) = at(20.0);
        let z = (0..320 * 180).map(|i| hit(p, turned(&r, ray(f64::from(i % 320) * 2.0 + 1.0, f64::from(i / 320) * 2.0 + 1.0))) as f32).collect();
        (pairs, steps, Deep::new(320, 180, z, None).unwrap())
    }

    /// The way as the axes of the first frame have it, once with everything known, once with a lens a tenth too long and distances
    /// that are up to an eighth off.
    fn found(at: &dyn Fn(f64) -> (V3, M3)) -> [Path; 2] {
        let f = 600.0;
        let (pairs, steps, deep) = film(at, f);
        let eye = |deep: Deep, f: f64| Eye { deep, half: half(f), up: [0.0, 1.0, 0.0], floor: None, metres: 1.0, guess: false };
        let mut rough = deep.clone();
        rough.z.iter_mut().enumerate().for_each(|(i, z)| *z *= 1.0 + 0.12 * ((i % 320) as f32 / 50.0).sin() * ((i / 320) as f32 / 40.0).cos());
        [eye(deep, f), eye(rough, 1.1 * f)].map(|e| chain(&walk(&pairs, &steps, 20, &e, SIZE).goes))
    }

    /// Steps to the right, up, ahead, and turns up, left, and rolled the other way, from the first to the last frame.
    fn sum(p: &Path) -> [f64; 6] {
        let (a, r) = (p.pos[p.pos.len() - 1], &p.rot[p.rot.len() - 1]);
        let ahead = turned(r, [0.0, 0.0, -1.0]);
        [a[0], a[1], -a[2], ahead[1].asin().to_degrees(), (-ahead[0]).atan2(-ahead[2]).to_degrees(), r[1][0].atan2(r[1][1]).to_degrees()]
    }

    fn near(name: &str, got: &Path, want: [f64; 6], off: [f64; 2]) {
        let g = sum(got);
        let good = (0..6).all(|k| (g[k] - want[k]).abs() < off[k / 3]);
        println!("{name}: {g:.3?}, true {want:?}");
        assert!(good, "{name}: {g:.2?} and not {want:?}");
    }

    #[test]
    fn a_step_to_the_side_is_no_turn_and_a_turn_no_step() {
        let level = |i: f64, by: [f64; 6]| ([by[0] * i / 40.0, by[2] * i / 40.0, HIGH + by[1] * i / 40.0], stand(by[3] * i / 40.0, by[4] * i / 40.0, 0.0));
        for (name, by) in [
            ("to the right", [1.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            ("up", [0.0, 0.6, 0.0, 0.0, 0.0, 0.0]),
            ("ahead", [0.0, 0.0, 1.2, 0.0, 0.0, 0.0]),
            ("turns", [0.0, 0.0, 0.0, 0.0, -24.0, 0.0]),
            ("tilts", [0.0, 0.0, 0.0, 8.0, 0.0, 0.0]),
            ("round a thing", [1.5, 0.0, 0.0, 0.0, 20.0, 0.0]),
            ("stands", [0.0; 6]),
        ] {
            let [sure, rough] = found(&|i| level(i, by));
            near(name, &sure, by, [0.05, 0.5]);
            // the lens a tenth too long makes turns a tenth smaller, and wrong distances a step to the side
            near(name, &rough, by, [0.35, 3.0]);
        }
    }

    #[test]
    fn who_walks_through_the_picture_does_not_move_the_camera() {
        let (mut pairs, steps, deep) = film(&|i| ([i / 40.0, 0.0, HIGH], stand(0.0, 0.0, 0.0)), 600.0);
        // a third of the picture goes with the camera, as somebody does whom it follows
        for v in &mut pairs {
            v.iter_mut().filter(|p| (200.0..400.0).contains(&p[0])).for_each(|p| (p[2], p[3]) = (p[0], p[1]));
        }
        let eye = Eye { deep, half: half(600.0), up: [0.0, 1.0, 0.0], floor: None, metres: 1.0, guess: false };
        near("with somebody", &chain(&walk(&pairs, &steps, 20, &eye, SIZE).goes), [1.0, 0.0, 0.0, 0.0, 0.0, 0.0], [0.08, 0.8]);
    }

    #[test]
    fn both_ends_say_how_far_their_points_are() {
        let (pairs, steps, deep) = film(&|i| ([0.0, i / 40.0, HIGH], stand(0.0, 0.0, 0.0)), 600.0);
        let eye = Eye { deep, half: half(600.0), up: [0.0, 1.0, 0.0], floor: None, metres: 1.0, guess: false };
        // the part has 31 frames, and the shot goes on
        let w = walk(&pairs[..32], &steps[..31], 20, &eye, SIZE);
        assert!(w.ends[1].len() == pairs[31].len() && w.goes.len() == 31, "{}", w.ends[1].len());
        // at frame 30 the wall is 6.75 m away
        let wall = w.ends[1].iter().zip(&pairs[31]).filter(|(_, p)| p[1] < 60.0).filter_map(|(k, _)| *k).collect::<Vec<_>>();
        assert!(wall.len() > 20 && wall.iter().all(|k| (1.0 / k - 6.75).abs() < 0.1), "{wall:?}");
        // a picture alone has no way
        assert_eq!(walk(&[vec![]], &[Step::STILL], 0, &eye, SIZE).goes, [Go::STILL]);
    }
}

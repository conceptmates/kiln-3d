// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! How the picture moves from frame to frame, and which turns and steps of a camera do the same.
use kiln_ir::math::{mat3_to_euler, quat_normalize, quat_to_mat3};

pub type M3 = [[f64; 3]; 3];
pub type V3 = [f64; 3];

/// From one frame to the next, about the middle of the picture: `q = scale * turned(p) + (dx, dy)`, pixels, y down, and what a turn
/// of the camera bends further out ([`bend`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub dx: f64,
    pub dy: f64,
    pub scale: f64,
    /// Radians, clockwise in the picture.
    pub turn: f64,
    /// Share of the followed points that move this way. Under a half: something else moves, or the camera passes near things.
    pub share: f64,
}

impl Step {
    pub const STILL: Step = Step { dx: 0.0, dy: 0.0, scale: 1.0, turn: 0.0, share: 0.0 };

    /// The camera that moves a picture like this when it only turns and goes ahead or back: what grows comes nearer. `f`: its lens in
    /// pixels of the frames, `far`: how far off the picture's middle stands.
    pub fn go(&self, f: f64, far: f64) -> Go {
        let turn = turn(self, f);
        Go { turn, go: turned(&turn, [0.0, 0.0, far * (1.0 / self.scale - 1.0)]), share: self.share }
    }
}

/// How a camera went from one frame into the next, in the axes it had in the first of them: right, up, back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Go {
    pub turn: M3,
    pub go: V3,
    /// Share of the followed points that agree.
    pub share: f64,
}

impl Go {
    pub const STILL: Go = Go { turn: ONE, go: [0.0; 3], share: 0.0 };

    /// The same way in the other direction.
    pub fn back(&self) -> Go {
        let turn: M3 = std::array::from_fn(|i| std::array::from_fn(|j| self.turn[j][i]));
        Go { turn, go: turned(&turn, self.go).map(|x| -x), share: self.share }
    }
}

/// Points further off than this do not move with the rest, pixels.
const OFF: f64 = 0.6;
/// Fewer points say nothing.
const LEAST: usize = 12;

/// A camera that turns moves the outer parts of the picture more than its middle: by this much, for a point `p` from the middle that
/// moves as `m` says. `g`: one divided by the lens in pixels, squared; 0 when it goes sideways past a wall instead.
fn bend(m: &[f64; 4], g: f64, p: &[f64; 4]) -> [f64; 2] {
    let k = g * (m[2] * p[0] + m[3] * p[1]);
    [k * p[0], k * p[1]]
}

/// The one movement of a picture of `w` x `h` that most of the points make.
pub fn step(v: &[([f64; 2], [f64; 2])], w: usize, h: usize) -> Step {
    if v.len() < LEAST {
        return Step::STILL;
    }
    let mid = [w as f64 / 2.0, h as f64 / 2.0];
    let v: Vec<[f64; 4]> = v.iter().map(|(p, q)| [p[0] - mid[0], p[1] - mid[1], q[0] - mid[0], q[1] - mid[1]]).collect();
    // m = [cos * scale, sin * scale, dx, dy]; what is left of a point's way
    let left = |m: &[f64; 4], g: f64, p: &[f64; 4]| {
        let b = bend(m, g, p);
        [p[2] - (m[0] * p[0] - m[1] * p[1] + m[2] + b[0]), p[3] - (m[1] * p[0] + m[0] * p[1] + m[3] + b[1])]
    };
    let good = |m: &[f64; 4], g: f64, p: &[f64; 4]| left(m, g, p).iter().map(|x| x * x).sum::<f64>() < OFF * OFF;
    // the best one for these points, bent as `was` is
    let fit = |on: &[&[f64; 4]], was: &[f64; 4], g: f64| -> Option<[f64; 4]> {
        let on: Vec<[f64; 4]> = on
            .iter()
            .map(|p| {
                let b = bend(was, g, p);
                [p[0], p[1], p[2] - b[0], p[3] - b[1]]
            })
            .collect();
        let n = on.len() as f64;
        let c: [f64; 4] = std::array::from_fn(|k| on.iter().map(|p| p[k]).sum::<f64>() / n);
        let (mut a, mut b, mut d) = (0.0, 0.0, 0.0);
        for p in &on {
            let [x, y, u, v] = [0, 1, 2, 3].map(|k| p[k] - c[k]);
            a += x * u + y * v;
            b += x * v - y * u;
            d += x * x + y * y;
        }
        let (a, b) = (a / d, b / d);
        (d > 1.0).then(|| [a, b, c[2] - a * c[0] + b * c[1], c[3] - b * c[0] - a * c[1]])
    };
    let mut seed = 1_u64;
    let mut any = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        &v[(seed >> 33) as usize % v.len()]
    };
    let mut best: (usize, [f64; 4]) = (0, [1.0, 0.0, 0.0, 0.0]);
    // a lens of 36 mm until the points tell
    let side = w.max(h) as f64;
    let usual = 1.0 / (side * side);
    for i in 0..160 {
        // first: it stands still
        let m = if i == 0 {
            Some(best.1)
        } else {
            let two = [any(), any()];
            fit(&two, &best.1, 0.0).and_then(|m| fit(&two, &m, usual))
        };
        let Some(m) = m.filter(|m| (0.5..2.0).contains(&m[0].hypot(m[1]))) else { continue };
        let n = v.iter().filter(|p| good(&m, usual, p)).count();
        if n > best.0 {
            best = (n, m);
        }
    }
    let (mut m, mut g, mut n) = (best.1, usual, best.0);
    for _ in 0..8 {
        let on: Vec<&[f64; 4]> = v.iter().filter(|p| good(&m, g, p)).collect();
        n = on.len();
        if n < 6 {
            return Step::STILL;
        }
        m = fit(&on, &m, g).unwrap_or(m);
        // how much it is bent; little movement says little about it
        let few = (0.25 * side * side).powi(2);
        let (mut a, mut b) = (usual * few, few);
        for p in &on {
            let (r, c) = (left(&m, 0.0, p), bend(&m, 1.0, p));
            a += r[0] * c[0] + r[1] * c[1];
            b += c[0] * c[0] + c[1] * c[1];
        }
        g = (a / b).clamp(0.0, 9.0 * usual);
    }
    Step { dx: m[2], dy: m[3], scale: m[0].hypot(m[1]), turn: m[1].atan2(m[0]), share: n as f64 / v.len() as f64 }
}

pub fn mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

pub fn turned(a: &M3, v: V3) -> V3 {
    std::array::from_fn(|i| (0..3).map(|k| a[i][k] * v[k]).sum())
}

fn unit(v: V3) -> V3 {
    let n = v.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
    v.map(|x| x / n)
}

pub const ONE: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// A small turn about `v`, as many radians as it is long.
pub fn spin(v: V3) -> M3 {
    quat_to_mat3(quat_normalize([v[0] / 2.0, v[1] / 2.0, v[2] / 2.0, 1.0]))
}

/// How the camera turned from the frame before, in its own axes (right, up, back): it goes the other way than the picture.
fn turn(s: &Step, f: f64) -> M3 {
    let (sy, cy) = (s.dx / f).atan().sin_cos();
    let (sx, cx) = (s.dy / f).atan().sin_cos();
    let (sz, cz) = s.turn.sin_cos();
    let y = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let x = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let z = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    mul(&mul(&y, &x), &z)
}

/// Where a camera stands in each frame of a shot, and how it is turned.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub pos: Vec<V3>,
    /// The axes of the path from the camera's right, up, back.
    pub rot: Vec<M3>,
}

/// One step after the other, in the axes the camera has in the first frame of its shot.
pub fn chain(goes: &[Go]) -> Path {
    let (mut p, mut r) = ([0.0; 3], ONE);
    let mut out = Path { pos: vec![], rot: vec![] };
    for (i, g) in goes.iter().enumerate() {
        // the first step leads into the shot, over the cut
        if i > 0 {
            let go = turned(&r, g.go);
            (0..3).for_each(|k| p[k] += go[k]);
            r = mul(&r, &g.turn);
        }
        out.pos.push(p);
        out.rot.push(r);
    }
    out
}

/// The path set upright over the ground, out of `up` in its first frame (right, up, ahead): there the camera stands over the middle
/// and looks along +y. In frame `at` it is `high` up.
pub fn path(up: V3, own: &Path, at: usize, high: f64) -> Path {
    let z = unit([up[0], up[1], -up[2]]);
    let dot = |a: V3, b: V3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    // ahead, made level; straight down it is the upper edge of the picture
    let a = if z[2].abs() < 0.9995 { [0.0, 0.0, -1.0] } else { [0.0, 1.0, 0.0] };
    let y = unit([0, 1, 2].map(|k| a[k] - dot(a, z) * z[k]));
    let x = [y[1] * z[2] - y[2] * z[1], y[2] * z[0] - y[0] * z[2], y[0] * z[1] - y[1] * z[0]];
    let first: M3 = [x, y, z];
    let pos: Vec<V3> = own.pos.iter().map(|p| turned(&first, *p)).collect();
    let low = pos.get(at).map_or(0.0, |p| p[2]);
    Path { pos: pos.into_iter().map(|p| [p[0], p[1], p[2] - low + high]).collect(), rot: own.rot.iter().map(|r| mul(&first, r)).collect() }
}

/// `up` of the first frame out of what each looked at frame says: `(frame of the shot, its up in right, up, ahead)`.
pub fn first_up(turns: &[M3], ups: &[(usize, V3)]) -> V3 {
    let mut s = [0.0; 3];
    for (i, u) in ups {
        let v = turned(&turns[(*i).min(turns.len() - 1)], [u[0], u[1], -u[2]]);
        (0..3).for_each(|k| s[k] += v[k]);
    }
    let s = unit(s);
    [s[0], s[1], -s[2]]
}

/// Keys for a shot: the numbers of its frames, and each frame's place and turn in degrees. As few as keep every frame within
/// `most` (metres, degrees) of the path; one alone when it stands still.
pub fn keys(p: &Path, most: [f64; 2]) -> Vec<(usize, V3, V3)> {
    let mut old = [0.0; 3];
    let all: Vec<(V3, V3)> = p
        .pos
        .iter()
        .zip(&p.rot)
        .map(|(p, r)| {
            old = kiln_track::world::near(mat3_to_euler(r), old);
            (*p, old.map(f64::to_degrees))
        })
        .collect();
    let far = |a: V3, b: V3| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt();
    let off = |i: usize, p: V3, r: V3| (far(all[i].0, p) / most[0]).max(far(all[i].1, r) / most[1]);
    let n = all.len();
    if n == 0 {
        return vec![];
    }
    let mid = &all[n / 2];
    if (0..n).all(|i| off(i, mid.0, mid.1) < 1.5) {
        return vec![(0, mid.0, mid.1)];
    }
    let mut keep = vec![false; n];
    (keep[0], keep[n - 1]) = (true, true);
    let mut todo = vec![(0, n - 1)];
    while let Some((a, b)) = todo.pop() {
        let between = |i: usize| {
            let t = (i - a) as f64 / (b - a) as f64;
            let mix = |p: V3, q: V3| [0, 1, 2].map(|k| p[k] + (q[k] - p[k]) * t);
            off(i, mix(all[a].0, all[b].0), mix(all[a].1, all[b].1))
        };
        let Some((worst, i)) = (a + 1..b).map(|i| (between(i), i)).max_by(|x, y| x.0.total_cmp(&y.0)) else { continue };
        if worst > 1.0 {
            keep[i] = true;
            todo.extend([(a, i), (i, b)]);
        }
    }
    (0..n).filter(|i| keep[*i]).map(|i| (i, all[i].0, all[i].1)).collect()
}

/// In words: pans, tilts, rolls and steps from the first to the last frame, as far as they can be seen.
pub fn said(p: &Path, wide: f64, far: f64) -> String {
    let (Some(a), Some(z)) = (p.rot.first(), p.rot.last()) else { return String::new() };
    let ahead = |r: &M3| turned(r, [0.0, 0.0, -1.0]);
    let (u, v) = (ahead(a), ahead(z));
    let side = |d: V3| d[0].atan2(d[1]).to_degrees();
    let mut pan = side(v) - side(u);
    pan -= (pan / 360.0).round() * 360.0;
    let tilt = v[2].clamp(-1.0, 1.0).asin().to_degrees() - u[2].clamp(-1.0, 1.0).asin().to_degrees();
    let level = |r: &M3| r[2][0].atan2(r[2][1]).to_degrees();
    let roll = level(z) - level(a);
    let mut out = vec![];
    // what is under a hundredth of the picture nobody sees
    let small = wide * 0.01;
    if pan.abs() > small {
        out.push(format!("pans {:.1} to the {}", pan.abs(), if pan > 0.0 { "right" } else { "left" }));
    }
    if tilt.abs() > small {
        out.push(format!("tilts {:.1} {}", tilt.abs(), if tilt > 0.0 { "up" } else { "down" }));
    }
    if roll.abs() > 1.0 {
        out.push(format!("rolls {:.1} to the {}", roll.abs(), if roll > 0.0 { "right" } else { "left" }));
    }
    // the first frame looks along +y; a step that is small beside the others is an error of theirs
    let gone: V3 = std::array::from_fn(|k| p.pos[p.pos.len() - 1][k] - p.pos[0][k]);
    let most = gone.iter().fold(0.0_f64, |m, x| m.max(x.abs()));
    let mut to: Vec<(f64, &str)> = [["to the left", "to the right"], ["back", "ahead"], ["down", "up"]].iter().zip(gone).map(|(w, x)| (x.abs(), w[usize::from(x > 0.0)])).collect();
    to.retain(|x| x.0 > (far * 0.02).max(most * 0.15));
    to.sort_by(|a, b| b.0.total_cmp(&a.0));
    if !to.is_empty() {
        let all: Vec<String> = to.iter().enumerate().map(|(i, (x, w))| format!("{x:.2}{} {w}", if i == 0 { " m" } else { "" })).collect();
        out.push(format!("goes {}", all.join(" and ")));
    }
    out.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The way of a camera 1.5 m up that only turns and goes ahead.
    fn way(up: &V3, steps: &[Step], f: f64, far: f64) -> Path {
        path(*up, &chain(&steps.iter().map(|s| s.go(f, far)).collect::<Vec<_>>()), 0, 1.5)
    }

    /// Points 4 to 12 m away as a camera sees them that looks along +y from `pos`, turned by `rot` (world from right, up, back).
    fn seen(pos: V3, rot: &M3, f: f64, w: f64, h: f64) -> Vec<Option<[f64; 2]>> {
        (0..900)
            .map(|i| {
                let (a, b) = (f64::from(i % 30), f64::from(i / 30));
                let p = [(a - 15.0) * 0.5, 9.0, 1.5 + (b - 15.0) * 0.35];
                let d = [0, 1, 2].map(|k| p[k] - pos[k]);
                let c: V3 = std::array::from_fn(|k| (0..3).map(|r| rot[r][k] * d[r]).sum());
                let q = [w / 2.0 + f * c[0] / -c[2], h / 2.0 - f * c[1] / -c[2]];
                (c[2] < -0.1 && q[0] > 0.0 && q[1] > 0.0 && q[0] < w && q[1] < h).then_some(q)
            })
            .collect()
    }

    #[test]
    fn a_camera_that_pans_tilts_rolls_and_goes_ahead_is_found_again() {
        let (f, w, h) = (560.0, 640.0, 360.0);
        let path = |steps: &[Step]| way(&[0.0, 1.0, 0.0], steps, f, 9.0);
        // a wall 9 m ahead; the camera stands level at first
        let first = path(&[Step::STILL]);
        assert!((first.rot[0][1][2] + 1.0).abs() < 1e-9, "it looks along +y: {:?}", first.rot[0]);
        let one = Step { dx: -3.0, dy: 1.5, scale: 1.004, turn: 0.002, share: 1.0 };
        let steps = vec![one; 40];
        let want = path(&steps);
        let views: Vec<_> = want.pos.iter().zip(&want.rot).map(|(p, r)| seen(*p, r, f, w, h)).collect();
        let mut got = vec![Step::STILL];
        for v in views.windows(2) {
            let pairs: Vec<_> = v[0].iter().zip(&v[1]).filter_map(|(a, b)| Some(((*a)?, (*b)?))).collect();
            got.push(step(&pairs, w as usize, h as usize));
        }
        assert!(got[1..].iter().all(|s| s.share > 0.6), "{:?}", got[20]);
        let p = path(&got);
        let words = [said(&want, 60.0, 9.0), said(&p, 60.0, 9.0)];
        assert!(words[0].contains("to the right") && words[0].contains("up") && words[0].contains("ahead"), "{words:?}");
        let (a, b) = (turned(&want.rot[39], [0.0, 0.0, -1.0]), turned(&p.rot[39], [0.0, 0.0, -1.0]));
        let off = (0..3).map(|k| a[k] * b[k]).sum::<f64>().min(1.0).acos().to_degrees();
        assert!(off < 0.7, "{off} degrees off after 40 frames; {words:?}");
        let off = (0..3).map(|k| (want.pos[39][k] - p.pos[39][k]).powi(2)).sum::<f64>().sqrt();
        assert!(off < 0.25, "{off} m off; {words:?}");
    }

    #[test]
    fn a_quarter_that_goes_its_own_way_does_not_pull_the_camera() {
        let v: Vec<_> = (0..200)
            .map(|i| {
                let p = [f64::from(i % 20) * 32.0, f64::from(i / 20) * 36.0];
                let go = if i % 4 == 0 { [9.0, -5.0] } else { [2.0, 1.0] };
                (p, [p[0] + go[0], p[1] + go[1]])
            })
            .collect();
        let s = step(&v, 640, 360);
        assert!((s.dx - 2.0).abs() < 0.02 && (s.dy - 1.0).abs() < 0.02 && (s.share - 0.75).abs() < 0.01, "{s:?}");
        assert_eq!(step(&v[..5], 640, 360), Step::STILL);
    }

    #[test]
    fn few_keys_hold_a_path_and_a_still_camera_has_one() {
        let steps: Vec<Step> = (0..100).map(|i| Step { dx: if i < 50 { 0.0 } else { -2.0 }, ..Step { share: 1.0, ..Step::STILL } }).collect();
        let p = way(&[0.0, 0.98, 0.199], &steps, 560.0, 5.0);
        let k = keys(&p, [0.01, 0.1]);
        assert!(k.len() < 12 && k[0].0 == 0 && k[k.len() - 1].0 == 99 && k.iter().any(|k| (48..=52).contains(&k.0)), "{k:?}");
        // it looks up 11.5 degrees: rot= is 90 more
        assert!((k[0].2[0] - 101.5).abs() < 0.1 && k[0].2[2].abs() < 0.01, "{:?}", k[0]);
        let still = way(&[0.0, 1.0, 0.0], &[Step::STILL; 30], 560.0, 5.0);
        assert_eq!(keys(&still, [0.01, 0.1]).len(), 1);
        assert_eq!(said(&still, 50.0, 5.0), "");
    }

    #[test]
    fn steps_to_the_side_and_up_are_told_and_the_way_back_undoes_them() {
        // in each frame 0.03 to the right, 0.01 up and 0.001 back, with a small turn
        let one = Go { turn: spin([0.0, -0.002, 0.0]), go: [0.03, 0.01, 0.001], share: 1.0 };
        let own = chain(&[one; 41]);
        let p = path([0.0, 1.0, 0.0], &own, 40, 2.0);
        assert!((p.pos[40][2] - 2.0).abs() < 1e-9 && (p.pos[0][2] - 1.6).abs() < 1e-9 && p.pos[0][..2] == [0.0, 0.0], "{:?}", p.pos[0]);
        let t = said(&p, 60.0, 6.0);
        assert!(t.starts_with("pans 4.6 to the right, goes 1.20 m to the right and 0.40 up"), "{t}");
        let there = chain(&[Go::STILL, one, one.back()]);
        assert!(there.pos[2].iter().all(|x| x.abs() < 1e-12) && (0..9).all(|i| (there.rot[2][i / 3][i % 3] - ONE[i / 3][i % 3]).abs() < 1e-12), "{there:?}");
    }

    #[test]
    fn up_comes_from_every_frame_that_was_looked_at() {
        let t = chain(&[Step { dy: 4.0, share: 1.0, ..Step::STILL }.go(560.0, 5.0); 60]).rot;
        // the camera tilts up all the time; seen level at frame 30
        let up = first_up(&t, &[(30, [0.0, 1.0, 0.0])]);
        let down = (30.0 * (4.0_f64 / 560.0).atan()).sin();
        assert!((up[2] + down).abs() < 1e-3, "it looked down before: {up:?}");
    }
}

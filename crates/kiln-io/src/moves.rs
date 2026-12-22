//! Camera moves ([`kiln_ir::moves`]) as plain keys. Every frame of the timeline is computed from the scene alone, in
//! order from its first frame, so the same text gives the same bytes and a frame drawn alone equals the one in a film.
use kiln_ir::math::{self, Mat4, Quat};
use kiln_ir::moves::{Ease, Move, MoveKind, Via};
use kiln_ir::{Clip, Id, Interp, ObjKind, Prop, Scene, Track};
use kiln_phys::setup::Hier;
use std::borrow::Cow;

type V = [f64; 3];

/// A camera at one frame, in the world.
#[derive(Clone, Copy, Debug)]
struct Pose {
    p: V,
    q: Quat,
    lens: f64,
    focus: f64,
}

fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn mul(a: V, k: f64) -> V {
    a.map(|v| v * k)
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len(a: V) -> f64 {
    dot(a, a).sqrt()
}
fn turn(q: Quat, v: V) -> V {
    let m = math::quat_to_mat3(q);
    std::array::from_fn(|i| dot(m[i], v))
}
fn about(axis: V, a: f64) -> Quat {
    let (s, c) = (a * 0.5).sin_cos();
    let l = len(axis).max(1e-12);
    [axis[0] / l * s, axis[1] / l * s, axis[2] / l * s, c]
}
const UP: V = [0.0, 0.0, 1.0];

/// Heading (from +y towards -x, as a camera pans left) and height angle of a direction.
fn angles(d: V) -> [f64; 2] {
    [(-d[0]).atan2(d[1]), d[2].atan2(d[0].hypot(d[1]))]
}
/// Upright camera with that heading and height angle.
fn aimed(a: [f64; 2]) -> Quat {
    math::quat_mul(about(UP, a[0]), about([1.0, 0.0, 0.0], std::f64::consts::FRAC_PI_2 + a[1]))
}
fn wrap(a: f64) -> f64 {
    let t = std::f64::consts::TAU;
    a - t * (a / t).round()
}
fn view(q: Quat) -> V {
    turn(q, [0.0, 0.0, -1.0])
}
/// `q` turned as far as the direction to a thing turned, so the thing keeps its place in the picture.
fn keep(q: Quat, from: V, to: V) -> Quat {
    if len(from) < 1e-9 || len(to) < 1e-9 {
        return q;
    }
    let (a, b) = (angles(from), angles(to));
    let right = [b[0].cos(), b[0].sin(), 0.0];
    math::quat_mul(about(right, b[1] - a[1]), math::quat_mul(about(UP, wrap(b[0] - a[0])), q))
}
fn slerp(a: Quat, b: Quat, t: f64) -> Quat {
    let d: f64 = (0..4).map(|i| a[i] * b[i]).sum();
    let s = if d < 0.0 { -1.0 } else { 1.0 };
    let w = (d * s).min(1.0).acos();
    let (x, y) = if w < 1e-6 { (1.0 - t, t) } else { (((1.0 - t) * w).sin() / w.sin(), (t * w).sin() / w.sin()) };
    math::quat_normalize(std::array::from_fn(|i| a[i] * x + b[i] * s * y))
}

/// Critically damped spring: `x` follows `goal` about `lag` s late and never swings past a goal that stands still.
struct Late<const N: usize> {
    x: [f64; N],
    v: [f64; N],
}
impl<const N: usize> Late<N> {
    fn new(x: [f64; N]) -> Self {
        Late { x, v: [0.0; N] }
    }
    fn step(&mut self, goal: [f64; N], lag: f64, dt: f64) -> [f64; N] {
        if lag <= 1e-6 {
            self.x = goal;
            self.v = [0.0; N];
            return goal;
        }
        // exact for a goal that stands still during the step
        let w = 2.0 / lag;
        let e = (-w * dt).exp();
        for ((x, v), g) in self.x.iter_mut().zip(&mut self.v).zip(goal) {
            let d = *x - g;
            let k = *v + w * d;
            *x = g + (d + k * dt) * e;
            *v = (*v - w * k * dt) * e;
        }
        self.x
    }
}

/// Smooth noise in -1..1 with about `t` zero crossings: value noise on a hash of the whole part of `t`.
fn noise(seed: u32, lane: u32, t: f64) -> f64 {
    let h = |i: i64| {
        let mut x = (i as u64) ^ (u64::from(seed) << 32) ^ (u64::from(lane) << 20) ^ 0x9e37_79b9_7f4a_7c15;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((x ^ (x >> 31)) >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    };
    let i = t.floor();
    let f = t - i;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let i = i as i64;
    h(i) * (1.0 - u) + h(i + 1) * u
}
fn layered(seed: u32, lane: u32, t: f64) -> f64 {
    noise(seed, lane, t) + 0.45 * noise(seed, lane + 8, t * 2.3) + 0.2 * noise(seed, lane + 16, t * 5.1)
}

/// A smooth line through points: centripetal Catmull-Rom, which has no loops or overshoots between them.
fn curve(pts: &[V], n: usize) -> Vec<V> {
    let k = pts.len();
    let at = |i: isize| -> V {
        if i < 0 {
            sub(mul(pts[0], 2.0), pts[1])
        } else if i as usize >= k {
            sub(mul(pts[k - 1], 2.0), pts[k - 2])
        } else {
            pts[i as usize]
        }
    };
    let mut out = Vec::with_capacity((k - 1) * n + 1);
    for s in 0..k - 1 {
        let p: [V; 4] = std::array::from_fn(|j| at(s as isize + j as isize - 1));
        let mut t = [0.0; 4];
        for j in 1..4 {
            t[j] = t[j - 1] + len(sub(p[j], p[j - 1])).sqrt().max(1e-6);
        }
        for i in 0..n {
            let u = t[1] + (t[2] - t[1]) * i as f64 / n as f64;
            let mix = |a: V, b: V, x: f64, y: f64| add(mul(a, (y - u) / (y - x)), mul(b, (u - x) / (y - x)));
            let a: [V; 3] = std::array::from_fn(|j| mix(p[j], p[j + 1], t[j], t[j + 1]));
            let b: [V; 2] = std::array::from_fn(|j| mix(a[j], a[j + 1], t[j], t[j + 2]));
            out.push(mix(b[0], b[1], t[1], t[2]));
        }
    }
    out.push(pts[k - 1]);
    out
}

/// The point after the part `u` of a line's length; past its end, straight on.
fn along(line: &[V], u: f64) -> V {
    let mut total = 0.0;
    let steps: Vec<f64> = line
        .windows(2)
        .map(|w| {
            total += len(sub(w[1], w[0]));
            total
        })
        .collect();
    let s = u.max(0.0) * total;
    let i = steps.partition_point(|x| *x < s).min(steps.len() - 1);
    let (a, b) = (line[i], line[i + 1]);
    let from = if i == 0 { 0.0 } else { steps[i - 1] };
    let l = steps[i] - from;
    add(a, mul(sub(b, a), if l > 1e-12 { (s - from) / l } else { 0.0 }))
}

struct Bake<'a> {
    s: &'a Scene,
    h: Hier<'a>,
    first: i32,
    dt: f64,
    mid: &'a dyn Fn(Id) -> V,
}

impl Bake<'_> {
    fn world(&self, id: Id, i: usize) -> Mat4 {
        self.h.world(id, f64::from(self.first) + i as f64, &|_| None)
    }
    /// The middle of an object at frame `i`.
    fn place(&self, id: Id, i: usize) -> V {
        math::mat4_point(&self.world(id, i), (self.mid)(id))
    }

    /// Frames `a..=b` of `m` as indices into the timeline of `n` frames.
    fn span(&self, m: &Move, n: usize) -> (usize, usize) {
        let c = |f: i32| (f - self.first).clamp(0, n as i32 - 1) as usize;
        m.frames.map_or((0, n - 1), |[a, b]| (c(a.min(b)), c(a.max(b))))
    }

    fn apply(&self, m: &Move, cam: &mut [Pose]) {
        use MoveKind::*;
        let n = cam.len();
        let (a, b) = self.span(m, n);
        let ease = m.ease.unwrap_or(match m.kind {
            Whip => Ease::Snap,
            _ => Ease::Smooth,
        });
        // part of the move done at frame `i`
        let done = |i: usize| if b == a { f64::from(u8::from(i >= a)) } else { ease.at((i as f64 - a as f64) / (b - a) as f64) };
        let by = f64::from(m.by.unwrap_or(match m.kind {
            Orbit => 45.0,
            Push => 0.5,
            Pull => 1.0,
            _ => 0.0,
        }));
        let rad = by.to_radians();
        let start = cam[a];
        let lag = |d: f32| f64::from(m.lag.unwrap_or(d)).max(0.0);
        let amount = f64::from(m.amount.unwrap_or(1.0));
        let seed = m.seed.unwrap_or(0);
        match m.kind {
            Dolly | Truck | Crane => {
                let axis = match m.kind {
                    Dolly => view(start.q),
                    Truck => turn(start.q, [1.0, 0.0, 0.0]),
                    _ => UP,
                };
                for (i, c) in cam.iter_mut().enumerate().skip(a) {
                    let p = add(c.p, mul(axis, by * done(i)));
                    if let Some(of) = m.of {
                        let t = self.place(of, i);
                        c.q = keep(c.q, sub(t, c.p), sub(t, p));
                    }
                    c.p = p;
                }
            }
            Orbit => {
                let Some(of) = m.of else { return };
                let rise = f64::from(m.rise.unwrap_or(0.0));
                for (i, c) in cam.iter_mut().enumerate().skip(a) {
                    let t = self.place(of, i);
                    let r = about(UP, rad * done(i));
                    let from = turn(r, sub(c.p, t));
                    let to = add(from, [0.0, 0.0, rise * done(i)]);
                    c.p = add(t, to);
                    c.q = keep(math::quat_mul(r, c.q), mul(from, -1.0), mul(to, -1.0));
                }
            }
            Push | Pull => {
                let Some(of) = m.of else { return };
                for (i, c) in cam.iter_mut().enumerate().skip(a) {
                    let t = self.place(of, i);
                    let k = if m.kind == Push { 1.0 - by * done(i) } else { 1.0 + by * done(i) };
                    c.p = add(t, mul(sub(c.p, t), k));
                }
            }
            Pan | Tilt | Roll => {
                for (i, c) in cam.iter_mut().enumerate().skip(a) {
                    let axis = match m.kind {
                        Pan => UP,
                        Tilt => turn(c.q, [1.0, 0.0, 0.0]),
                        _ => view(c.q),
                    };
                    c.q = math::quat_mul(about(axis, rad * done(i)), c.q);
                }
            }
            Zoom => {
                let to = f64::from(m.lens.unwrap_or(50.0)).max(0.1);
                // even steps of size in the picture
                cam.iter_mut().enumerate().skip(a).for_each(|(i, c)| c.lens *= (to / c.lens).powf(done(i)));
            }
            Dollyzoom => {
                let to = f64::from(m.lens.unwrap_or(50.0)).max(0.1);
                for (i, c) in cam.iter_mut().enumerate().skip(a) {
                    let l = c.lens * (to / c.lens).powf(done(i));
                    let k = l / c.lens;
                    // size = lens / distance along the view axis
                    let t = match m.of {
                        Some(of) => dot(sub(self.place(of, i), c.p), view(c.q)),
                        None => c.focus,
                    };
                    c.p = add(c.p, mul(view(c.q), t - t * k));
                    c.focus += t * k - t;
                    c.lens = l;
                }
            }
            Focus => {
                for (i, c) in cam.iter_mut().enumerate().skip(a) {
                    let to = match m.of {
                        Some(of) => dot(sub(self.place(of, i), c.p), view(c.q)).abs(),
                        None => by,
                    };
                    c.focus += (to - c.focus) * done(i);
                }
            }
            Whip => {
                let to = match m.of {
                    Some(of) => angles(sub(self.place(of, b), cam[b].p)),
                    None => {
                        let v = angles(view(start.q));
                        [v[0] + rad, v[1]]
                    }
                };
                let from = angles(view(start.q));
                let d = [wrap(to[0] - from[0]), to[1] - from[1]];
                for (i, c) in cam.iter_mut().enumerate().skip(a) {
                    let k = done(i);
                    let v = angles(view(c.q));
                    c.q = keep(c.q, view(c.q), view(aimed([v[0] + d[0] * k, v[1] + d[1] * k])));
                }
            }
            Look => {
                let Some(of) = m.of else { return };
                let mut late = Late::new([0.0; 2]);
                for (i, c) in cam.iter_mut().enumerate().take(b + 1).skip(a) {
                    let goal = angles(sub(self.place(of, i), c.p));
                    if i == a {
                        // with a lag it turns to the thing from where it looks now
                        let now = if m.lag.is_some_and(|l| l > 0.0) { angles(view(c.q)) } else { goal };
                        late.x = [goal[0] + wrap(now[0] - goal[0]), now[1]];
                    }
                    let near = [late.x[0] + wrap(goal[0] - late.x[0]), goal[1]];
                    c.q = aimed(late.step(near, lag(0.0), if i == a { 0.0 } else { self.dt }));
                }
                hold(cam, b);
            }
            Follow | Chase => {
                let Some(of) = m.of else { return };
                let chase = m.kind == Chase;
                let head = |i: usize| {
                    let w = self.world(of, i);
                    (-w[0][1]).atan2(w[1][1])
                };
                let t0 = self.place(of, a);
                let (mut place, mut dir) = (Late::new(t0), Late::new([head(a)]));
                let h0 = dir.x[0];
                for (i, c) in cam.iter_mut().enumerate().take(b + 1).skip(a) {
                    let dt = if i == a { 0.0 } else { self.dt };
                    let t = self.place(of, i);
                    let p = place.step(t, lag(if chase { 0.35 } else { 0.0 }), dt);
                    let off = sub(c.p, t0);
                    if chase {
                        let near = dir.x[0] + wrap(head(i) - dir.x[0]);
                        let r = about(UP, dir.step([near], lag(0.35), dt)[0] - h0);
                        c.p = add(p, turn(r, off));
                        c.q = aimed(angles(sub(t, c.p)));
                    } else {
                        c.p = add(p, off);
                    }
                }
                hold(cam, b);
            }
            Pov => {
                let Some(of) = m.of else { return };
                let eye = m.at.map_or((self.mid)(of), |v| v.map(f64::from));
                for (i, c) in cam.iter_mut().enumerate().take(b + 1).skip(a) {
                    let w = self.world(of, i);
                    c.p = math::mat4_point(&w, eye);
                    // upright in the object, looking along its -y
                    let r = math::mat4_decompose(&w).1;
                    c.q = math::quat_mul(r, aimed(angles([0.0, -1.0, 0.0])));
                }
                hold(cam, b);
            }
            Path | Drone => {
                let drone = m.kind == Drone;
                let ahead = f64::from(m.ahead.unwrap_or(0.5)) / (self.dt * (b - a).max(1) as f64);
                let fixed = m.via.iter().all(|v| matches!(v, Via::At(_)));
                let line = |i: usize| {
                    let pts: Vec<V> = m
                        .via
                        .iter()
                        .map(|v| match v {
                            Via::At(p) => p.map(f64::from),
                            Via::Obj(id) => self.place(*id, i),
                        })
                        .collect();
                    curve(&pts, 32)
                };
                let still = line(a);
                for (i, c) in cam.iter_mut().enumerate().take(b + 1).skip(a) {
                    let moved;
                    let l = if fixed {
                        &still
                    } else {
                        moved = line(i);
                        &moved
                    };
                    let u = done(i);
                    c.p = along(l, u);
                    let d = sub(along(l, u + ahead.max(1e-4)), c.p);
                    if len(d) > 1e-9 {
                        c.q = aimed(angles(d));
                    }
                }
                if drone {
                    self.spring(&mut cam[a..=b], lag(0.25));
                    self.bank(&mut cam[a..=b], amount);
                }
                hold(cam, b);
            }
            Handheld => {
                let hz = 0.9 * f64::from(m.speed.unwrap_or(1.0));
                // a walking operator shakes more than a standing one
                let way: Vec<f64> = (0..n).map(|i| len(sub(cam[(i + 1).min(n - 1)].p, cam[i].p)) / self.dt).collect();
                let mut pace = Late::new([way[a]]);
                for (i, c) in cam.iter_mut().enumerate().take(b + 1).skip(a) {
                    let t = (f64::from(self.first) + i as f64) * self.dt * hz + 100.0;
                    let pace = pace.step([way[i.min(n.saturating_sub(2))]], 0.4, if i == a { 0.0 } else { self.dt })[0];
                    let k = amount * (1.0 + (pace / 1.5).min(1.5)) * fade(i, a, b, n, 0.3 / self.dt);
                    // the same way in the picture through every lens
                    let deg = (0.45 * k * (35.0 / c.lens).min(1.5)).to_radians();
                    let r: V = std::array::from_fn(|j| layered(seed, j as u32, t));
                    let d: V = std::array::from_fn(|j| layered(seed, 3 + j as u32, t * 0.8) * 0.012 * k);
                    shaken(c, [r[0] * deg, r[1] * deg, r[2] * deg * 0.6], d);
                }
            }
            Shake => {
                let decay = f64::from(m.decay.unwrap_or(0.25)).max(0.01);
                let hz = 11.0 * f64::from(m.speed.unwrap_or(1.0));
                let beat = m.bpm.filter(|v| *v > 0.0).map(|v| 60.0 / f64::from(v) / self.dt);
                for (i, c) in cam.iter_mut().enumerate().take(b + 1).skip(a) {
                    let f = f64::from(self.first) + i as f64;
                    let mut k: f64 = m.hits.iter().map(|h| f - f64::from(*h)).filter(|d| *d >= 0.0).map(|d| (-d * self.dt / decay).exp()).sum();
                    if let Some(b) = beat {
                        let since = i as f64 - a as f64;
                        k += (-(since - b * (since / b + 1e-9).floor()).max(0.0) * self.dt / decay).exp();
                    }
                    let k = k.min(2.0) * amount;
                    let t = f * self.dt * hz + 100.0;
                    let deg = (1.1 * k * (35.0 / c.lens).min(1.5)).to_radians();
                    let r: V = std::array::from_fn(|j| noise(seed ^ 0x5bd1, j as u32, t));
                    let d: V = std::array::from_fn(|j| noise(seed ^ 0x5bd1, 3 + j as u32, t) * 0.02 * k);
                    shaken(c, [r[0] * deg, r[1] * deg, r[2] * deg], d);
                }
            }
            Spring => {
                self.spring(&mut cam[a..=b], lag(0.4));
                hold(cam, b);
            }
            Bank => self.bank(&mut cam[a..=b], amount),
        }
    }

    fn spring(&self, cam: &mut [Pose], lag: f64) {
        let Some(c0) = cam.first().copied() else { return };
        let (mut p, mut q) = (Late::new(c0.p), c0.q);
        // the turn follows through two equal steps, which start and stop as softly as the spring
        let mut mid = c0.q;
        let k = 1.0 - (-2.0 * self.dt / lag.max(1e-6)).exp();
        for (i, c) in cam.iter_mut().enumerate() {
            c.p = p.step(c.p, lag, if i == 0 { 0.0 } else { self.dt });
            mid = slerp(mid, c.q, k);
            q = slerp(q, mid, k);
            c.q = q;
        }
    }

    /// Lean into turns as a plane does: the angle at which weight and the push of the turn point down in the picture.
    fn bank(&self, cam: &mut [Pose], amount: f64) {
        let p: Vec<V> = cam.iter().map(|c| c.p).collect();
        let n = p.len();
        if n < 3 {
            return;
        }
        let mut late = Late::new([0.0]);
        for (i, c) in cam.iter_mut().enumerate() {
            let j = i.clamp(1, n - 2);
            let v = mul(sub(p[j + 1], p[j - 1]), 0.5 / self.dt);
            let acc = mul(add(sub(p[j + 1], p[j]), sub(p[j - 1], p[j])), 1.0 / (self.dt * self.dt));
            let flat = v[0].hypot(v[1]);
            // to the left of the way
            let side = if flat > 1e-3 { (v[0] * acc[1] - v[1] * acc[0]) / flat } else { 0.0 };
            let lean = (side / 9.81).atan().clamp(-1.0, 1.0) * amount;
            let lean = late.step([lean], 0.3, if i == 0 { 0.0 } else { self.dt })[0];
            c.q = math::quat_mul(about(view(c.q), -lean), c.q);
        }
    }
}

/// After a move that sets the camera anew, it stays as the move left it.
fn hold(cam: &mut [Pose], b: usize) {
    let c = cam[b];
    cam.iter_mut().skip(b + 1).for_each(|x| (x.p, x.q) = (c.p, c.q));
}

/// 0..1 over the first and last `n` frames of a move, except at the ends of the film.
fn fade(i: usize, a: usize, b: usize, all: usize, n: f64) -> f64 {
    let up = if a == 0 { 1.0 } else { (i - a) as f64 / n };
    let down = if b + 1 >= all { 1.0 } else { (b - i) as f64 / n };
    Ease::Smooth.at(up.min(down))
}

fn shaken(c: &mut Pose, r: V, d: V) {
    c.p = add(c.p, turn(c.q, d));
    let q = math::quat_mul(about([1.0, 0.0, 0.0], r[0]), math::quat_mul(about([0.0, 1.0, 0.0], r[1]), about([0.0, 0.0, 1.0], r[2])));
    c.q = math::quat_normalize(math::quat_mul(c.q, q));
}

/// The keys the moves of `s` amount to: place, turn, and where they change lens and focus. `tracks`: the animation of
/// `s`, `mid`: the middle of an object in its own axes.
pub fn tracks(s: &Scene, tracks: &[Track], mid: &dyn Fn(Id) -> V) -> Vec<Track> {
    let tl = &s.timeline;
    let n = (tl.end - tl.start).max(0) as usize + 1;
    let times: Vec<f32> = (0..n).map(|i| (tl.start + i as i32) as f32).collect();
    let mut out = vec![];
    for o in &s.objects {
        let ObjKind::Camera(c) = &o.kind else { continue };
        if c.moves.is_empty() {
            continue;
        }
        let b = Bake {
            s,
            h: Hier::new(s, tracks, &crate::extras::sample),
            first: tl.start,
            dt: 1.0 / f64::from(tl.fps.max(1e-3)),
            mid,
        };
        let own = |p: Prop| tracks.iter().find(|t| t.target == o.id && t.prop == p);
        let num = |p: Prop, f: f32, d: f32| own(p).map_or(d, |t| crate::extras::sample(t, f)[0]);
        let focus = |i: usize| match c.dof.as_ref() {
            Some(d) => match d.focus_obj {
                Some(id) => {
                    let (m, w) = (b.world(id, i), b.world(o.id, i));
                    len(std::array::from_fn(|k| m[k][3] - w[k][3])) as f32
                }
                None => num(Prop::Focus, times[i], d.focus),
            },
            None => 10.0,
        };
        let mut cam: Vec<Pose> = (0..n)
            .map(|i| {
                let (p, q, _) = math::mat4_decompose(&b.world(o.id, i));
                Pose { p, q, lens: f64::from(num(Prop::Lens, times[i], c.lens)), focus: f64::from(focus(i)) }
            })
            .collect();
        c.moves.iter().filter(|m| m.complete()).for_each(|m| b.apply(m, &mut cam));

        let (mut pos, mut quat) = (Vec::with_capacity(3 * n), Vec::with_capacity(4 * n));
        let mut last: Option<Quat> = None;
        for (i, c) in cam.iter().enumerate() {
            let w = math::trs_to_mat4(c.p, c.q, [1.0; 3]);
            let up = b.s.object(o.id).and_then(|o| o.parent).and_then(|p| math::mat4_affine_inverse(&b.world(p, i)));
            let (p, mut q, _) = math::mat4_decompose(&up.map_or(w, |u| math::mat4_mul(&u, &w)));
            if last.is_some_and(|l| (0..4).map(|k| l[k] * q[k]).sum::<f64>() < 0.0) {
                q = q.map(|v| -v);
            }
            last = Some(q);
            pos.extend(p.map(|v| v as f32));
            quat.extend(q.map(|v| v as f32));
        }
        let mut key = |prop, values: Vec<f32>| out.push(Track { target: o.id, prop, interp: Interp::Linear, times: times.clone(), values });
        key(Prop::Pos, pos);
        key(Prop::Quat, quat);
        let does = |k: &[MoveKind]| c.moves.iter().any(|m| k.contains(&m.kind));
        if does(&[MoveKind::Zoom, MoveKind::Dollyzoom]) {
            key(Prop::Lens, cam.iter().map(|c| c.lens as f32).collect());
        }
        if c.dof.is_some() && does(&[MoveKind::Focus, MoveKind::Dollyzoom]) {
            key(Prop::Focus, cam.iter().map(|c| c.focus.max(1e-3) as f32).collect());
        }
    }
    out
}

/// `s` with its moves as keys in a clip of their own; borrowed when it has none.
pub fn keyed<'a>(s: Cow<'a, Scene>, all: &[Track], mid: &dyn Fn(Id) -> V) -> Cow<'a, Scene> {
    if !s.has_moves() {
        return s;
    }
    let new = tracks(&s, all, mid);
    let mut s = s.into_owned();
    let over = |t: &Track| {
        new.iter().any(|n| {
            n.target == t.target && (n.prop == t.prop || (n.prop == Prop::Quat && t.prop == Prop::Rot))
        })
    };
    s.clips.iter_mut().for_each(|c| c.tracks.retain(|t| !over(t)));
    for o in &mut s.objects {
        if let ObjKind::Camera(c) = &mut o.kind {
            let pulled = c.moves.iter().any(|m| matches!(m.kind, MoveKind::Focus | MoveKind::Dollyzoom));
            c.moves.clear();
            if let Some(d) = c.dof.as_mut().filter(|_| pulled) {
                d.focus_obj = None;
            }
        }
    }
    let id = s.alloc_id();
    s.clips.push(Clip { id, name: "camera moves".into(), src: None, bind: vec![], tracks: new, extras: Default::default() });
    Cow::Owned(s)
}

/// The keys the moves of a scene amount to, with its animation as it is written (nothing simulated).
pub fn of_scene(s: &Scene, assets: &mut crate::glb::Assets) -> Result<Vec<Track>, crate::Error> {
    let (all, mids) = crate::phys::targets(s, assets)?;
    Ok(tracks(s, &all, &|id| mids.get(&id).copied().unwrap_or_default()))
}

//! Figures on their feet: `move Hero walk|run|idle` as keys of the rig and of its bones.
//!
//! The footfalls come first. The way of the body gives its speed at every moment, the speed the length of a stride and
//! the part of it a foot is down (Alexander 1976: stride = 2.3 h (v² / g h)^0.3, h the height of the hips), and a foot
//! stands where the body is in the middle of that time. The pelvis then goes as high as the standing legs reach, and
//! the knees bend for the rest. So a foot that stands does not move, at any speed and on any way.
use crate::moves::{about, add, cross, curve, dot, len, mul, slerp, sub, turn, UP, V};
use crate::rig::{channel_at, Key};
use kiln_ir::math::{self, Quat};
use kiln_ir::moves::{Ease, Move, MoveKind};
use kiln_ir::{Id, Object, Scene};
use kiln_rig::Channel;
use std::f64::consts::TAU;
use std::fmt::Write as _;

const G: f64 = 9.81;
/// A foot in the middle of its time on the ground: where a walk starts and ends.
const MID: f64 = 0.31;
const ONE: Quat = [0.0, 0.0, 0.0, 1.0];

pub(crate) fn ramp(x: f64, a: f64, b: f64) -> f64 {
    Ease::Smooth.at((x - a) / (b - a))
}
pub(crate) fn conj([x, y, z, w]: Quat) -> Quat {
    [-x, -y, -z, w]
}
pub(crate) fn qm(a: Quat, b: Quat) -> Quat {
    math::quat_mul(a, b)
}
pub(crate) fn rx(a: f64) -> Quat {
    about([1.0, 0.0, 0.0], a)
}
pub(crate) fn ry(a: f64) -> Quat {
    about([0.0, 1.0, 0.0], a)
}
pub(crate) fn rz(a: f64) -> Quat {
    about(UP, a)
}
pub(crate) fn unit(a: V) -> V {
    mul(a, 1.0 / len(a).max(1e-12))
}
/// The part of `a` across the unit vector `u`.
fn across(a: V, u: V) -> V {
    sub(a, mul(u, dot(a, u)))
}
/// The shortest turn from the unit vector `a` to `b`.
pub(crate) fn shortest(a: V, b: V) -> Quat {
    let c = cross(a, b);
    if len(c) < 1e-9 {
        return ONE;
    }
    about(c, len(c).atan2(dot(a, b)))
}
/// Axes with y along `y` and x along `x`, two unit vectors square to each other.
fn axes(y: V, x: V) -> Quat {
    let z = cross(x, y);
    math::mat3_to_quat(&std::array::from_fn(|i| [x[i], y[i], z[i]]))
}
/// Means over the `w` around each value; the ends count on.
fn smoothed(v: &[f64], w: &[f64]) -> Vec<f64> {
    let (n, r, all) = (v.len() as isize, w.len() as isize / 2, w.iter().sum::<f64>());
    let at = |i: isize| v[i.clamp(0, n - 1) as usize];
    (0..n).map(|i| w.iter().enumerate().map(|(k, w)| w * at(i + k as isize - r)).sum::<f64>() / all).collect()
}
/// [`smoothed`] with `r` equal weights on each side, for long rows.
fn boxed(v: &[f64], r: usize) -> Vec<f64> {
    let n = v.len();
    let mut sum = vec![0.0; n + 2 * r + 2];
    for i in 0..n + 2 * r + 1 {
        sum[i + 1] = sum[i] + v[i.saturating_sub(r).min(n - 1)];
    }
    (0..n).map(|i| (sum[i + 2 * r + 1] - sum[i]) / (2 * r + 1) as f64).collect()
}
fn hann(r: usize) -> Vec<f64> {
    (1..2 * r + 2).map(|i| 0.5 - 0.5 * (TAU * i as f64 / (2 * r + 2) as f64).cos()).collect()
}

/// A bone at rest, in metres, upright, its armature's origin at 0.
struct Bone {
    name: String,
    up: Option<usize>,
    h: V,
    t: V,
    q: Quat,
    connect: bool,
}
struct Leg {
    thigh: usize,
    shin: usize,
    foot: Option<usize>,
    toes: Option<usize>,
    /// Where it is in the stride when the first one lands, and how much later in a trot.
    off: f64,
    trot: f64,
    long: [f64; 2],
    /// Ankle and, from there, toe.
    ankle: V,
    toe: V,
    /// The way its knee points, at rest and always.
    bend: V,
    /// Turns of the thigh and the shin that a leg straight down with its knee to the front has taken at rest.
    rest: [Quat; 2],
}
/// The keys and rest pose written for a bone.
pub(crate) struct Own {
    base: Channel,
    keys: Vec<Key>,
    always: bool,
    pub(crate) loc: bool,
    rot: bool,
    scale: bool,
}
impl Own {
    /// What the lines `rig` say about `bone`, if they do.
    pub(crate) fn new(rig: &[String], bone: &str, base: Channel, keys: Vec<Key>) -> Option<Own> {
        let mine = || rig.iter().filter_map(|l| l.strip_prefix("pose ")).filter(|l| l.split(' ').next() == Some(bone));
        let sets = |k: &[&str]| mine().any(|l| l.split(' ').any(|w| k.iter().any(|k| w.strip_prefix(k).is_some_and(|r| r.starts_with('=')))));
        let still = mine().any(|l| !l.contains(" frame="));
        mine().next()?;
        Some(Own { base, always: still || keys.len() < 2, keys, loc: sets(&["loc"]), rot: sets(&["rot", "quat", "axis_angle"]), scale: sets(&["scale"]) })
    }
    /// `q`, where its own keys do not turn it.
    pub(crate) fn turned(&self, q: Quat, frame: f64, fps: f64) -> Quat {
        if !self.rot {
            return q;
        }
        let (c, part) = self.at(frame, fps);
        let r = Channel { rot: c.rot, ..Channel::default() }.rot_m3();
        slerp(q, math::mat3_to_quat(&std::array::from_fn(|y| std::array::from_fn(|x| f64::from(r[x][y])))), part)
    }
    pub(crate) fn at(&self, frame: f64, fps: f64) -> (Channel, f64) {
        let part = match (self.keys.first(), self.keys.last()) {
            (Some(a), Some(b)) if !self.always => {
                let out = (f64::from(a.frame) - frame).max(frame - f64::from(b.frame)).max(0.0);
                1.0 - ramp(out, 0.0, 0.25 * fps)
            }
            _ => 1.0,
        };
        (channel_at(self.base, &self.keys, frame as f32), part)
    }
}
struct Body {
    bones: Vec<Bone>,
    own: Vec<Option<Own>>,
    legs: Vec<Leg>,
    pelvis: usize,
    /// Of the hips above the ground.
    h: f64,
    /// The ground below the origin.
    floor: f64,
    /// Metres in a unit of the armature.
    k: f64,
}

impl Body {
    /// `k`: metres in a unit of the armature, `tilt`: its turn without the heading.
    fn new(s: &Scene, o: &Object, k: f64, tilt: Quat) -> Result<Body, String> {
        let names: Vec<&str> = s.objects.iter().map(|o| o.name.as_str()).collect();
        let (rig, base) = kiln_lang::rig::doc(&o.rig).and_then(|d| d.build(&names)).map_err(|e| e.to_string())?;
        let v = |p: [f32; 3]| mul(turn(tilt, p.map(f64::from)), k);
        let of = |m: &[[f32; 4]; 4]| math::mat3_to_quat(&std::array::from_fn(|r| std::array::from_fn(|c| f64::from(m[c][r]))));
        let bones: Vec<Bone> = rig
            .arm
            .bones
            .iter()
            .map(|b| Bone { name: b.def.name.clone(), up: b.parent, h: v(b.def.head), t: v(b.def.tail), q: qm(tilt, of(&b.arm_mat)), connect: b.def.connect })
            .collect();
        let mut keys = crate::rig::keys(&o.rig);
        let own = bones.iter().zip(base).map(|(b, base)| Own::new(&o.rig, &b.name, base, keys.remove(&b.name).unwrap_or_default())).collect();
        let find = |n: &str| bones.iter().position(|b| b.name == n);
        let mut legs = vec![];
        for [a, b, c] in kiln_lang::rig::legs(&bones.iter().map(|b| b.name.clone()).collect::<Vec<_>>()) {
            let (Some(thigh), Some(shin), foot) = (find(&a), find(&b), find(&c)) else { continue };
            if bones[shin].up != Some(thigh) || foot.is_some_and(|f| bones[f].up != Some(shin)) {
                return Err(format!("{b} has to hang on {a} and {c} on {b}"));
            }
            let (hip, knee, ankle) = (bones[thigh].h, bones[shin].h, bones[shin].t);
            let down = unit(sub(ankle, hip));
            let side = across(sub(knee, hip), down);
            // straight at rest: to the front (the front legs of an animal turn it back, below)
            let bend = if len(side) > 0.01 * len(sub(ankle, hip)) { unit(side) } else { unit(across([0.0, -1.0, 0.0], down)) };
            let hinge = cross(down, bend);
            let rest = [thigh, shin].map(|i| {
                let y = unit(across(sub(bones[i].t, bones[i].h), hinge));
                qm(conj(axes(y, hinge)), bones[i].q)
            });
            let long = [len(sub(knee, hip)), len(sub(ankle, knee))];
            let toes = foot.and_then(|f| bones.iter().position(|b| b.up == Some(f) && b.name.starts_with("toes")));
            legs.push(Leg { thigh, shin, foot, toes, off: 0.0, trot: 0.0, long, ankle, toe: foot.map_or([0.0; 3], |f| sub(bones[f].t, ankle)), bend, rest });
        }
        match legs.len() {
            2 => legs[1].off = 0.5,
            4 => {
                // back left, front left, back right, front right; the two across from each other together in a trot
                legs.sort_by(|a, b| b.ankle[1].total_cmp(&a.ankle[1]));
                legs[..2].sort_by(|a, b| b.ankle[0].total_cmp(&a.ankle[0]));
                legs[2..].sort_by(|a, b| b.ankle[0].total_cmp(&a.ankle[0]));
                for (l, (off, trot)) in legs.iter_mut().zip([(0.0, 0.0), (0.5, 0.0), (0.25, 0.25), (0.75, 0.25)]) {
                    (l.off, l.trot) = (off, trot);
                }
                for l in &mut legs[2..] {
                    let (hip, knee) = (bones[l.thigh].h, bones[l.shin].h);
                    let down = unit(sub(l.ankle, hip));
                    if len(across(sub(knee, hip), down)) <= 0.01 * len(sub(l.ankle, hip)) {
                        l.bend = mul(l.bend, -1.0);
                        l.rest = l.rest.map(|q| qm(ry(0.5 * TAU), q));
                    }
                }
            }
            n => return Err(format!("{n} legs (thigh_L, shin_L, foot_L and so on), and it takes two or four")),
        }
        let hip = legs.iter().map(|l| bones[l.thigh].h[2]).sum::<f64>() / legs.len() as f64;
        let sole = legs.iter().map(|l| l.ankle[2].min(l.ankle[2] + l.toe[2])).fold(f64::MAX, f64::min);
        // the origin is on the ground, unless the feet are far from it
        let floor = if (-0.05 * hip.abs()..0.2 * hip.abs()).contains(&sole) { 0.0 } else { sole };
        let mut pelvis = bones[legs[0].thigh].up.ok_or_else(|| format!("{} hangs on no bone", bones[legs[0].thigh].name))?;
        while let Some(up) = bones[pelvis].up.filter(|_| bones[pelvis].connect) {
            pelvis = up;
        }
        if hip - floor < 1e-3 {
            return Err("its hips are not above its feet".into());
        }
        Ok(Body { own, legs, pelvis, h: hip - floor, floor, k, bones })
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b.name == name)
    }
    fn dir(&self, i: usize) -> V {
        unit(sub(self.bones[i].t, self.bones[i].h))
    }
}

/// The way over the ground.
struct Way {
    c: Vec<V>,
    s: Vec<f64>,
}
impl Way {
    fn new(c: Vec<V>) -> Way {
        let mut s = vec![0.0];
        for w in c.windows(2) {
            s.push(s[s.len() - 1] + len(sub(w[1], w[0])));
        }
        Way { c, s }
    }
    /// After `x` metres; before its start and past its end, straight on.
    fn at(&self, x: f64) -> V {
        let i = self.s.partition_point(|s| *s < x).clamp(1, self.s.len() - 1);
        let l = self.s[i] - self.s[i - 1];
        let u = if l > 1e-12 { (x - self.s[i - 1]) / l } else { 0.0 };
        add(self.c[i - 1], mul(sub(self.c[i], self.c[i - 1]), u))
    }
    /// 0: to the front, -y.
    fn yaw(&self, x: f64, near: f64) -> f64 {
        let d = sub(self.at(x + near), self.at(x - near));
        d[0].atan2(-d[1])
    }
}

/// One line of the way: what it does from `a` to `b` (s).
struct Part {
    kind: MoveKind,
    a: f64,
    b: f64,
    /// It has to end at `b`, whatever its speed.
    timed: bool,
    /// Metres.
    long: f64,
    v: f64,
    /// Starts, ends standing.
    rests: [bool; 2],
    amount: f64,
}

/// Seconds to get to the speed `v`.
fn start_up(v: f64, h: f64) -> f64 {
    (0.45 * v / (G * h).sqrt() + 0.3).max(0.5) * (h / 0.88).sqrt()
}

/// What a figure is given: the lines, where it is at every frame of the film (place and heading, 0 = -y), and its film.
pub(crate) struct Ask<'a> {
    pub s: &'a Scene,
    pub o: &'a Object,
    pub lines: Vec<&'a Move>,
    /// Metres in a unit of the armature.
    pub k: f64,
    pub tilt: Quat,
    pub first: i32,
    pub fps: f64,
    /// The points of a line at a frame of the film.
    pub via: &'a dyn Fn(&Move, usize) -> Vec<V>,
    /// What a line meets first that a figure can stand on, as a part of its length.
    pub meets: &'a dyn Fn(V, V) -> Option<(f64, Id)>,
}
/// How high a step up and how deep a drop legs take, as parts of their length.
const STEP: [f64; 2] = [0.45, 0.6];
impl Ask<'_> {
    /// The ground near `p` for legs `h` long: its height, and what it is.
    fn below(&self, p: V, h: f64) -> Option<(f64, Id)> {
        let [up, down] = STEP.map(|s| s * h);
        let (u, id) = (self.meets)([p[0], p[1], p[2] + up], [p[0], p[1], p[2] - down])?;
        Some((p[2] + up - u * (up + down), id))
    }
}
/// What comes of it: `pose` lines for its armature, what to tell, and the bones whose own lines are in them.
pub(crate) struct Walk {
    pub pose: Vec<String>,
    pub bones: Vec<String>,
    pub told: Vec<String>,
}
impl Walk {
    /// Writes its keys into the lines `rig`, in place of what was written for these bones.
    pub fn put(&self, rig: &mut Vec<String>) {
        let old = |l: &String| l.strip_prefix("pose ").and_then(|l| l.split(' ').next()).is_some_and(|b| self.bones.iter().any(|x| x == b));
        rig.retain(|l| !old(l));
        rig.extend(self.pose.iter().cloned());
    }
}

/// Where the body is, sample by sample, from before the film to after it.
struct Run {
    dt: f64,
    sub: usize,
    /// Frames before and after the film.
    pad: usize,
    p: Vec<V>,
    yaw: Vec<f64>,
    v: Vec<f64>,
    run: Vec<f64>,
    amount: Vec<f64>,
}
impl Run {
    fn at(&self, frame: isize) -> usize {
        ((frame + self.pad as isize).max(0) as usize * self.sub).min(self.p.len() - 1)
    }
    fn frame(&self, i: usize, first: i32) -> i32 {
        first + (i as f64 / self.sub as f64).round() as i32 - self.pad as i32
    }
}

/// A stretch in which it goes, first sample and the one after the last.
struct Going {
    a: usize,
    b: usize,
    rests: bool,
}
/// A foot on the ground, from the sample `on` until `off`.
#[derive(Clone, Copy, Debug)]
struct Stand {
    on: usize,
    off: usize,
    p: V,
    yaw: f64,
    /// Speed over √(g h) in its middle.
    pace: f64,
    /// The ground rises to its toe by this angle.
    slope: f64,
    /// How high it goes on its way to the next place, for what stands between.
    over: f64,
}

/// What the body goes over, where there is nothing below it, and what it walks into.
#[derive(Default)]
struct Under {
    on: Vec<Id>,
    off: Option<usize>,
    into: Option<(usize, Id)>,
}

/// Puts the body on the ground.
fn on_ground(x: &Ask<'_>, h: f64, r: &mut Run) -> Under {
    let (film, last) = (r.at(0), r.p.len() - 1);
    let Under { mut on, mut off, mut into } = Under::default();
    // forward from the first frame, and back from it into what came before
    for back in [false, true] {
        let (mut z, mut from, mut found) = (r.p[film][2], None::<V>, true);
        for n in 0..=if back { film } else { last - film } {
            let i = if back { film - n } else { film + n };
            let p = r.p[i];
            if on.is_empty() {
                // nothing found yet: as high as the points of the way say
                z = p[2];
            }
            if from.is_none_or(|f| (f[0] - p[0]).hypot(f[1] - p[1]) > 0.02 * h) {
                let before = from.replace(p);
                let hit = x.below([p[0], p[1], z], h);
                if let (Some(f), None, false) = (before, into, back) {
                    let knee = z + 0.5 * h;
                    into = (x.meets)([f[0], f[1], knee], [p[0], p[1], knee]).map(|m| (i, m.1));
                }
                if let Some((to, id)) = hit {
                    z = to;
                    if !on.contains(&id) {
                        on.push(id);
                    }
                } else if found && !on.is_empty() && !back {
                    off = off.or(Some(i));
                }
                found = hit.is_some();
            }
            r.p[i][2] = z;
        }
    }
    Under { on, off, into }
}

/// The height and the slope of the ground under a sole from `heel` along `sole`: flat on its highest point, unless it is a slope.
fn under(x: &Ask<'_>, h: f64, heel: V, sole: V) -> (f64, f64) {
    const N: usize = 5;
    let long = sole[0].hypot(sole[1]);
    let at = |u: f64| x.below(add(heel, mul([sole[0], sole[1], 0.0], u)), h).map(|g| g.0);
    let all: Vec<Option<f64>> = (0..N).map(|i| at(i as f64 / (N - 1) as f64)).collect();
    let Some(top) = all.iter().flatten().copied().max_by(f64::total_cmp) else { return (heel[2], 0.0) };
    if let (Some(a), Some(b), true) = (all[0], all[N - 1], long > 1e-6) {
        let line = |i: usize| a + (b - a) * i as f64 / (N - 1) as f64;
        let even = all.iter().enumerate().all(|(i, g)| g.is_some_and(|g| (g - line(i)).abs() < 0.012 * h));
        if even && (b - a).abs() < 0.7 * long {
            // rests on the points that stand out
            let more = all.iter().enumerate().filter_map(|(i, g)| Some(g.as_ref()? - line(i))).fold(0.0, f64::max);
            return (a + more, (b - a).atan2(long));
        }
    }
    (top, 0.0)
}

/// Lays out the lines `x` as parts of one way.
fn plan(x: &Ask<'_>, b: &Body, place: &[(V, f64)], told: &mut Vec<String>) -> (Way, Vec<Part>) {
    let (h, n) = (b.h, place.len());
    let natural = (G * h).sqrt();
    let end = (n - 1) as f64 / x.fps;
    // a line may have begun before the film does
    let sec = |f: i32| f64::from(f - x.first) / x.fps;
    let start = x.lines[0].frames.map_or(0, |f| (f[0] - x.first).clamp(0, n as i32 - 1) as usize);
    let (p0, yaw) = place[start];
    let mut pts = vec![add(p0, [0.0, 0.0, b.floor])];
    let mut marks: Vec<usize> = vec![];
    let ahead = |pts: &[V]| match pts {
        [.., a, b] => unit([b[0] - a[0], b[1] - a[1], 0.0]),
        _ => [yaw.sin(), -yaw.cos(), 0.0],
    };
    let speed = |m: &Move| f64::from(m.speed.unwrap_or(if m.kind == MoveKind::Run { 1.1 * natural as f32 } else { 0.45 * natural as f32 }));
    for (i, m) in x.lines.iter().enumerate() {
        let from = pts[pts.len() - 1];
        let mut new = if m.kind == MoveKind::Idle { vec![] } else { (x.via)(m, start) };
        if new.first().is_some_and(|p| (p[0] - from[0]).hypot(p[1] - from[1]) < 0.1 * h) {
            new.remove(0);
        }
        if m.via.is_empty() && m.kind != MoveKind::Idle {
            let left = m.frames.map_or(end, |f| sec(f[1])) - m.frames.map_or(0.0, |f| sec(f[0]));
            let v = speed(m);
            let by = m.by.map_or_else(|| if i + 1 == x.lines.len() || m.frames.is_some() { v * (left - start_up(v, h)).max(0.0) } else { 0.0 }, f64::from);
            if by.abs() > 1e-6 {
                new.push(add(from, mul(ahead(&pts), by)));
            }
        }
        for p in new {
            if len(sub(p, pts[pts.len() - 1])) > 1e-4 {
                pts.push(p);
            }
        }
        marks.push(pts.len() - 1);
    }
    if pts.len() == 1 {
        pts.push(add(pts[0], mul(ahead(&pts), 1e-3)));
    }
    const N: usize = 32;
    let way = Way::new(curve(&pts, N));
    // lines that touch do not stop between
    let mut parts: Vec<Part> = vec![];
    for (i, m) in x.lines.iter().enumerate() {
        let from = if i == 0 { 0.0 } else { way.s[marks[i - 1] * N] };
        let long = way.s[marks[i] * N] - from;
        let mut comes = !matches!(m.ease, Some(Ease::Linear | Ease::Out));
        let mut a = m.frames.map_or(0.0, |f| sec(f[0]));
        if let Some(p) = parts.last_mut() {
            a = m.frames.map_or(p.b, |_| a.max(p.a));
            if a < p.b + 1.5 / x.fps && p.long > 0.0 && long > 0.0 {
                p.rests[1] = false;
                if m.frames.is_some() {
                    // it has to be there by then
                    (p.b, p.timed) = (a, true);
                }
                p.settle(h);
                a = p.b;
                comes = false;
            } else {
                p.b = p.b.min(a);
                comes = true;
            }
        } else if a > 1e-6 {
            comes = true;
        }
        let timed = m.frames.is_some() && m.speed.is_none();
        let b = m.frames.filter(|_| timed || long == 0.0).map_or(a, |f| sec(f[1]).max(a));
        let mut p = Part { kind: m.kind, a, b, timed, long, v: speed(m), rests: [comes, true], amount: f64::from(m.amount.unwrap_or(1.0)).max(0.0) };
        p.settle(h);
        parts.push(p);
    }
    if let Some((p, m)) = parts.last_mut().zip(x.lines.last()) {
        if p.b >= end - 1e-6 && matches!(m.ease, Some(Ease::Linear | Ease::In)) {
            p.rests[1] = false;
            p.settle(h);
        }
    }
    for p in parts.iter().filter(|p| p.long > 0.0) {
        let (top, need) = (3.0 * natural, |v: f64| ((p.long / v + start_up(v, h)) * x.fps).ceil());
        let who = format!("! {} {}", x.o.name, p.kind.name());
        if !p.v.is_finite() || p.v > top {
            told.push(format!(
                "{who}: {:.1} m in {:.0} frames is more than these legs can do; give it {:.0} (a run) or {:.0} (a walk)",
                p.long,
                (p.b - p.a) * x.fps,
                need(1.1 * natural),
                need(0.45 * natural)
            ));
        } else if p.kind == MoveKind::Walk && p.v > 0.6 * natural {
            told.push(format!("{who}: {:.1} m/s is a run for these legs; {:.0} frames would be a walk", p.v, need(0.45 * natural)));
        }
        if p.b > end + 0.5 / x.fps {
            told.push(format!("{who}: it needs until f{:.0}, the film ends at f{}", f64::from(x.first) + p.b * x.fps, x.first + n as i32 - 1));
        }
    }
    (way, parts)
}

impl Part {
    /// Ends at which it stands, each half a start-up long in lost time.
    fn ends(&self) -> f64 {
        self.rests.iter().filter(|r| **r).count() as f64 * 0.5
    }
    /// Seconds it takes to start and to stop.
    fn soft(&self, h: f64) -> f64 {
        let d = self.b - self.a;
        start_up(self.v, h).min(if self.ends() > 0.5 { 0.5 * d } else { d }).max(1e-6)
    }
    /// Its speed from its frames, or its end from its speed.
    fn settle(&mut self, h: f64) {
        if self.long <= 0.0 {
            self.v = 0.0;
            return;
        }
        let ends = self.ends();
        if self.timed {
            self.v = self.long / (self.b - self.a);
            for _ in 0..20 {
                self.v = self.long / (self.b - self.a - ends * self.soft(h)).max(1e-9);
            }
            return;
        }
        // a short way is gone slowly
        if ends > 0.0 {
            self.v = self.v.min(self.long / (ends * start_up(self.v, h)));
        }
        self.b = self.a + self.long / self.v + ends * start_up(self.v, h);
    }
}

/// The body along the parts of a way.
fn along(x: &Ask<'_>, h: f64, way: &Way, parts: &[Part], mut r: Run) -> Run {
    let n = r.p.len();
    let t = |i: usize| i as f64 * r.dt - r.pad as f64 / x.fps;
    // 0 before the edge between two parts, 1 after
    let edge = |i: usize, first: bool, t: f64| -> f64 {
        let p = &parts[i];
        if first && p.rests[0] {
            return ramp(t, p.a, p.a + p.soft(h));
        }
        if !first && p.rests[1] {
            return ramp(t, p.b - p.soft(h), p.b);
        }
        let two = if first { i.checked_sub(1).map(|j| (j, i)) } else { (i + 1 < parts.len()).then_some((i, i + 1)) };
        let Some((j, k)) = two else { return f64::from(u8::from(first)) };
        let w = 0.5 * parts[j].soft(h).min(parts[k].soft(h));
        ramp(t, parts[k].a - w, parts[k].a + w)
    };
    let mut s = vec![0.0; n];
    for i in 0..n {
        let t = t(i);
        for (j, p) in parts.iter().enumerate().filter(|p| p.1.long > 0.0) {
            let on = edge(j, true, t) - edge(j, false, t);
            r.v[i] += p.v * on;
            r.run[i] += f64::from(u8::from(p.kind == MoveKind::Run)) * on;
        }
        r.amount[i] = parts.iter().rfind(|p| p.a <= t + 1e-9).or(parts.first()).map_or(1.0, |p| p.amount);
        if i > 0 {
            s[i] = s[i - 1] + (r.v[i] + r.v[i - 1]) * 0.5 * r.dt;
        }
    }
    // the way starts with its first line or with the film, or before it when it comes walking
    let zero = s[r.at((parts.first().map_or(0.0, |p| p.a).min(0.0) * x.fps).round() as isize)];
    s.iter_mut().for_each(|s| *s -= zero);
    r.p = s.iter().map(|s| way.at(*s)).collect();
    r.yaw = s.iter().map(|s| way.yaw(*s, 0.17 * h)).collect();
    r
}

/// The body on a way that something else gives it: its place and heading at every frame.
fn follows(x: &Ask<'_>, b: &Body, place: &[(V, f64)], mut r: Run) -> Run {
    let n = place.len() as f64 - 1.0;
    let at = |f: f64| -> (V, f64) {
        let i = (f.floor().clamp(0.0, (n - 1.0).max(0.0))) as usize;
        let (a, c) = (place[i], place[(i + 1).min(place.len() - 1)]);
        // past the ends of the film it goes on
        let (u, turn) = (f - i as f64, c.1 - a.1 - TAU * ((c.1 - a.1) / TAU).round());
        (add(a.0, mul(sub(c.0, a.0), u)), a.1 + turn * u.clamp(0.0, 1.0))
    };
    let every: Vec<(V, f64)> = (0..r.p.len()).map(|i| at(i as f64 / r.sub as f64 - r.pad as f64)).collect();
    r.p = every.iter().map(|e| add(e.0, [0.0, 0.0, b.floor])).collect();
    r.yaw = every.iter().map(|e| e.1).collect();
    let v: Vec<f64> = (0..every.len())
        .map(|i| {
            let (a, c) = (every[i.saturating_sub(1)].0, every[(i + 1).min(every.len() - 1)].0);
            (c[0] - a[0]).hypot(c[1] - a[1]) / ((i + 1).min(every.len() - 1) - i.saturating_sub(1)) as f64 / r.dt
        })
        .collect();
    r.v = boxed(&v, (0.1 / r.dt) as usize);
    let t = |i: usize| i as f64 / r.sub as f64 - r.pad as f64 + f64::from(x.first);
    for i in 0..r.v.len() {
        let m = x.lines.iter().rfind(|m| m.frames.is_none_or(|f| f64::from(f[0]) <= t(i))).unwrap_or(&x.lines[0]);
        r.run[i] = f64::from(u8::from(m.kind == MoveKind::Run));
        r.amount[i] = f64::from(m.amount.unwrap_or(1.0)).max(0.0);
    }
    r
}

/// Its feet: when they stand and where.
struct Feet {
    stands: Vec<Vec<Stand>>,
    /// Strides a second, part of a stride a foot is down, how much of a run it is, where in the stride the first foot is.
    f: Vec<f64>,
    down: Vec<f64>,
    run: Vec<f64>,
    ph: Vec<f64>,
    /// How much of a trot it is, on four legs.
    trot: Vec<f64>,
}

fn feet(x: &Ask<'_>, b: &Body, r: &Run) -> Feet {
    let (n, h, natural) = (r.p.len(), b.h, (G * b.h).sqrt());
    // turning on the spot takes steps too
    let pace: Vec<f64> = (0..n)
        .map(|i| {
            let (a, c) = (i.saturating_sub(1), (i + 1).min(n - 1));
            r.v[i].max(0.35 * h * (r.yaw[c] - r.yaw[a]).abs() / ((c - a) as f64 * r.dt))
        })
        .collect();
    let stride = |v: f64| 2.3 * h * (v * v / (G * h)).powf(0.3);
    let f: Vec<f64> = pace.iter().map(|v| if *v > 1e-3 { v / stride(*v) } else { 0.0 }).collect();
    let down: Vec<f64> = (0..n)
        .map(|i| {
            // what the legs reach
            let d = if pace[i] > 1e-3 { (0.86 * h / stride(pace[i])).min(0.62) } else { 0.62 };
            d.min(0.62 - 0.18 * r.run[i] * ramp(pace[i] / natural, 0.1, 0.5))
        })
        .collect();
    let run: Vec<f64> = down.iter().map(|d| ramp(0.55 - d, 0.0, 0.13)).collect();
    // stretches in which it goes; a short stop between does not count
    let mut on: Vec<Going> = vec![];
    let short = (0.45 / r.dt) as usize;
    for i in (0..n).filter(|i| pace[*i] > 0.02 * natural) {
        match on.last_mut().filter(|g| i - g.b < short) {
            Some(g) => g.b = i + 1,
            None => on.push(Going { a: i, b: i + 1, rests: true }),
        }
    }
    // four legs: one order of the feet for a stretch at one speed, a walk or a trot
    let mut trot = vec![0.0; n];
    if b.legs.len() == 4 {
        let near = (1.1 * (h / 0.88).sqrt() / r.dt) as usize;
        for g in &on {
            let mut to = g.a;
            for i in (g.a..g.b).filter(|i| pace[*i] > 0.7 * natural) {
                let (from, end) = (to.max(i.saturating_sub(near).max(g.a)), (i + near).min(g.b));
                if from < end {
                    trot[from..end].fill(1.0);
                    to = end;
                }
            }
        }
        let slow = boxed(&trot, (0.25 * (h / 0.88).sqrt() / r.dt) as usize);
        for g in &on {
            // it comes from standing and ends standing in one order
            trot[g.a..g.b].copy_from_slice(&slow[g.a..g.b]);
        }
    }
    let mut ph = vec![MID; n];
    for g in &mut on {
        g.rests = g.b < n;
        for i in g.a + 1..g.b {
            ph[i] = ph[i - 1] + (f[i] + f[i - 1]) * 0.5 * r.dt;
        }
        // it comes to stand in the middle of a step
        let all = ph[g.b - 1] - MID;
        let k = if g.rests { (all * 2.0).round().max(1.0) * 0.5 / all.max(1e-9) } else { 1.0 };
        ph[g.a..g.b].iter_mut().for_each(|p| *p = MID + (*p - MID) * k);
        ph[g.b..].fill(MID);
    }
    let sec = |s: f64| (s / r.dt) as usize;
    let stands = b.legs.iter().map(|l| {
        // `mid`: the sample in the middle of its time on the ground
        let stand = |on: usize, mid: usize| {
            let pace = r.v[mid] / natural;
            // who stands with the feet apart sets them below the hips to walk
            let wide = l.ankle[0].abs();
            let wide = wide + (wide.min(b.bones[l.thigh].h[0].abs()) - wide) * (pace / 0.2).min(1.0);
            let side = wide.copysign(l.ankle[0]) * (1.0 - 0.35 * run[mid] * (pace / 0.45).min(1.0));
            let o = [side, l.ankle[1] + 0.03 * h * (pace / 0.45).min(1.0), 0.0];
            let mut p = add(r.p[mid], turn(rz(r.yaw[mid]), o));
            let (z, slope) = under(x, h, p, turn(rz(r.yaw[mid]), l.toe));
            p[2] = z;
            Stand { on, off: usize::MAX, p, yaw: r.yaw[mid], pace, slope, over: 0.0 }
        };
        let mut out = vec![stand(0, 0)];
        for g in &on {
            let at = |i: usize| ph[i] + l.off + l.trot * trot[i];
            // up when its time is over, or to close a step at the end
            let end = at(g.b - 1);
            let lifts = |i: usize, k: f64| at(i) - down[i] >= k || (g.rests && end - k > 0.4 && at(i) - k >= 0.9 * (end - k));
            let (mut k, mut from) = (at(g.a).floor(), g.a);
            while let Some(mut off) = (from..g.b).find(|i| lifts(*i, k)) {
                if from == g.a {
                    off = off.max(g.a + sec(0.08));
                }
                if g.rests && off + 1 >= g.b {
                    break;
                }
                let lands = (off..g.b).find(|i| at(*i) >= k + 1.0).map(|i| i.max(off + sec(0.12)));
                let last = lands.is_none();
                // the last foot closes
                let on = match lands {
                    Some(i) => i,
                    None if g.rests => (g.b + sec(0.06)).max(off + sec(0.22)),
                    None => break,
                };
                k += 1.0;
                let next = (on..g.b).find(|i| lifts(*i, k)).filter(|i| !g.rests || i + 1 < g.b);
                let mid = match next {
                    Some(i) => (on + i) / 2,
                    None if g.rests => g.b - 1,
                    None => (on..g.b).find(|i| at(*i) - 0.5 * down[*i] >= k).unwrap_or(n - 1),
                };
                if let Some(s) = out.last_mut() {
                    s.off = off;
                }
                out.push(stand(on, mid));
                from = on;
                if last {
                    break;
                }
            }
        }
        // over what stands between two places, heel and toe
        for k in 1..out.len() {
            let (a, c): (Stand, Stand) = (out[k - 1], out[k]);
            let most = (1..12).map(|i| {
                let w = f64::from(i) / 12.0;
                let p = add(a.p, mul(sub(c.p, a.p), forward(w)));
                let toe = turn(rz(a.yaw), l.toe);
                let top = [p, add(p, [toe[0], toe[1], 0.0])].iter().filter_map(|q| x.below([q[0], q[1], a.p[2].max(c.p[2])], h)).map(|g| g.0).fold(f64::MIN, f64::max);
                if top > p[2] + 1e-6 { (top + 0.03 * h - p[2]) / arch(w).max(0.25) } else { 0.0 }
            });
            out[k - 1].over = most.fold(0.0, f64::max).min(0.7 * h);
        }
        out
    });
    let stands = stands.collect();
    Feet { stands, f, down, run, ph, trot }
}

/// The part of the way a swinging foot has gone, and how high it is, after the part `w` of its time.
fn forward(w: f64) -> f64 {
    w - (TAU * w).sin() / TAU
}
fn arch(w: f64) -> f64 {
    (TAU * 0.5 * w).sin().max(0.0).powf(1.5)
}

impl Feet {
    /// Ankle and turn of foot `j` at the sample `i`, whether it stands, and the turn of its toes.
    fn at(&self, b: &Body, j: usize, i: usize, dt: f64) -> (V, Quat, bool, Quat) {
        let (l, all) = (&b.legs[j], &self.stands[j]);
        let k = all.partition_point(|s| s.on <= i).saturating_sub(1);
        let high = [0.0, 0.0, l.ankle[2] - b.floor];
        let standing = |s: &Stand, i: usize| -> (V, Quat, Quat) {
            let time = 0.6 / self.f[i].max(0.6) / dt;
            let c = (s.pace / 0.45).min(1.0);
            // lands with the toe up, leaves over the toe
            let up = if s.on > 0 && l.foot.is_some() { 18f64.to_radians() * c * (1.0 - self.run[i]) * (1.0 - ramp((i as f64 - s.on as f64) / (0.18 * time), 0.0, 1.0)) } else { 0.0 };
            let over = if s.off < usize::MAX { 48f64.to_radians() * c * ramp((i as f64 - (s.off as f64 - 0.42 * time)) / (0.42 * time), 0.0, 1.0) } else { 0.0 };
            let y = qm(rz(s.yaw), rx(-s.slope));
            if over > 0.0 {
                let q = qm(y, rx(over));
                let toe = add(add(s.p, turn(y, high)), turn(y, l.toe));
                // the toes stay flat
                return (sub(toe, turn(q, l.toe)), q, y);
            }
            let q = qm(y, rx(-up));
            (add(s.p, turn(q, high)), q, q)
        };
        let s = &all[k];
        if i <= s.off || k + 1 >= all.len() {
            let (p, q, toes) = standing(s, i);
            return (p, q, true, toes);
        }
        let to = &all[k + 1];
        let w = (i - s.off) as f64 / (to.on - s.off).max(1) as f64;
        let ((p0, q0, t0), (p1, q1, _)) = (standing(s, s.off), standing(to, to.on));
        let lift = (b.h * (0.045 + 0.16 * self.run[i]) * (s.pace.max(to.pace) / 0.3).clamp(0.4, 1.0)).max(s.over) * arch(w);
        (add(add(p0, mul(sub(p1, p0), forward(w))), [0.0, 0.0, lift]), slerp(q0, q1, Ease::Smooth.at(w * 1.15)), false, slerp(t0, q1, Ease::Smooth.at(w * 1.5)))
    }
}

/// One frame of the body, in its own axes: heading taken out, its origin on the ground.
struct Moment {
    origin: V,
    yaw: f64,
    feet: Vec<(V, Quat, bool)>,
    toes: Vec<Quat>,
    /// Left foot before the right one, -1..1.
    fore: f64,
    /// How much it walks and stands (each with the amount), how much of it is a run.
    walk: f64,
    idle: f64,
    run: f64,
    /// Weight on the left (1) or right (-1) foot.
    side: f64,
    /// Pelvis: from the middle, turn, height, and how high the legs let it go.
    x: f64,
    q: Quat,
    z: f64,
    most: f64,
    twist: f64,
    list: f64,
    /// On four legs: how much the ground rises to the front (angle), and the nod of the head.
    rise: f64,
    nod: f64,
}

/// Walks a figure: its place and heading at every frame go into `place`.
pub(crate) fn walk(x: &Ask<'_>, place: &mut [(V, f64)]) -> Result<Walk, String> {
    let b = Body::new(x.s, x.o, x.k, x.tilt)?;
    let (n, h, fps) = (place.len(), b.h, x.fps);
    let natural = (G * h).sqrt();
    let mut told = vec![];
    let per = (384.0 / fps).ceil().max(1.0) as usize;
    // without points it goes where its keys, its path or its parent take it
    let gone: f64 = place.windows(2).map(|w| (w[1].0[0] - w[0].0[0]).hypot(w[1].0[1] - w[0].0[1])).sum();
    let given = x.lines.iter().any(|m| !m.via.is_empty() || m.by.is_some());
    let own = !given && gone > 0.05 * h;
    // from three seconds before the film on, or before its first line when that has begun by then
    let early = x.lines[0].frames.filter(|_| !own).map_or(0, |f| (x.first - f[0]).max(0)) as usize;
    let pad = (3.0 * fps).ceil() as usize + early;
    let all = (n - 1 + 2 * pad) * per + 1;
    let blank = Run { dt: 1.0 / fps / per as f64, sub: per, pad, p: vec![[0.0; 3]; all], yaw: vec![], v: vec![0.0; all], run: vec![0.0; all], amount: vec![1.0; all] };
    let mut parts = vec![];
    let mut r = if own {
        follows(x, &b, place, blank)
    } else {
        let (way, p) = plan(x, &b, place, &mut told);
        parts = p;
        along(x, h, &way, &parts, blank)
    };
    // one turn after the other, none over a full circle, and no corner sharper than a quarter second
    for i in 1..all {
        r.yaw[i] -= TAU * ((r.yaw[i] - r.yaw[i - 1]) / TAU).round();
    }
    if !own {
        r.yaw = boxed(&r.yaw, (0.125 / r.dt) as usize);
    }
    r.amount = boxed(&r.amount, (0.125 / r.dt) as usize);
    let Under { on, off, into } = on_ground(x, h, &mut r);
    let ft = feet(x, &b, &r);
    let ground = boxed(&r.p.iter().map(|p| p[2]).collect::<Vec<_>>(), (0.3 / r.dt) as usize);

    // the pelvis: as high as the standing legs reach. A few frames more than the film, for what is smoothed over time
    // and moments between them, so it goes the same way at every frame rate
    let more = (0.5 * fps).ceil() as usize;
    let fine = (96.0 / fps).round().max(1.0) as usize;
    let rate = fps * fine as f64;
    let at = |m: usize| (((pad - more) * per) as f64 + (m * per) as f64 / fine as f64).round() as usize;
    let stride = |v: f64| 2.3 * h * (v.max(0.34 * h) * v.max(0.34 * h) / (G * h)).powf(0.3);
    let mut film: Vec<Moment> = (0..=(n - 1 + 2 * more) * fine)
        .map(|f| {
            let i = at(f);
            let (yaw, back) = (r.yaw[i], rz(-r.yaw[i]));
            let origin = [r.p[i][0], r.p[i][1], ground[i]];
            let (feet, toes): (Vec<(V, Quat, bool)>, Vec<Quat>) = (0..b.legs.len())
                .map(|j| {
                    let (p, q, d, toes) = ft.at(&b, j, i, r.dt);
                    ((turn(back, sub(p, origin)), qm(back, q), d), qm(back, toes))
                })
                .unzip();
            let fast = (r.v[i] / natural / 0.45).min(1.0);
            let side = feet.iter().zip(&b.legs).map(|(f, l)| f64::from(u8::from(f.2)) * l.ankle[0].signum()).sum::<f64>() * 2.0 / b.legs.len() as f64;
            let left = b.legs[0].ankle[0].signum();
            let fore = (left * (feet[1].0[1] - feet[0].0[1]) / (0.5 * stride(r.v[i]))).clamp(-1.0, 1.0);
            Moment { origin, yaw, feet, toes, fore, walk: fast * r.amount[i], idle: (1.0 - fast) * r.amount[i], run: ft.run[i] * fast, side, x: 0.0, q: ONE, z: 0.0, most: f64::MAX, twist: 0.0, list: 0.0, rise: 0.0, nod: 0.0 }
        })
        .collect();
    let side = smoothed(&film.iter().map(|m| m.side).collect::<Vec<_>>(), &hann((0.15 * rate).round().max(1.0) as usize));
    let hips = b.bones[b.pelvis].h;
    // a long trunk lies along the ground from its hind feet to its front feet
    let four = b.legs.len() == 4;
    if four {
        let y = |i: usize| 0.5 * (b.legs[i].ankle[1] + b.legs[i + 1].ankle[1]);
        let (hind, front) = (y(0), y(2));
        let rise = film.iter().enumerate().map(|(f, m)| {
            let p = r.p[at(f)];
            let z = |y: f64| x.below(add(p, turn(rz(m.yaw), [0.0, y, 0.0])), h).map_or(p[2], |g| g.0);
            ((z(front) - z(hind)) / (hind - front)).atan().clamp(-0.6, 0.6)
        });
        let rise = smoothed(&rise.collect::<Vec<_>>(), &hann((0.25 * rate).round().max(1.0) as usize));
        film.iter_mut().zip(rise).for_each(|(m, a)| m.rise = a);
    }
    for (f, m) in film.iter_mut().enumerate() {
        let i = at(f);
        let t = f as f64 / rate + (f64::from(x.first) - more as f64) / fps;
        m.side = side[f];
        m.twist = 6f64.to_radians() * m.fore * m.walk;
        m.list = -3.5f64.to_radians() * m.side * m.walk * (1.0 - m.run);
        let lean = (2.0 * m.walk + 7.0 * m.run * m.walk).to_radians();
        m.x = 0.022 * h * m.side * (1.0 - 0.6 * m.run) * r.amount[i].min(1.0) + 0.014 * h * m.idle * (TAU * 0.13 * t).sin();
        m.q = qm(rz(-m.twist), qm(ry(m.list), rx(lean)));
        if four {
            m.list *= 0.5;
            m.q = qm(rx(-m.rise), qm(rz(-0.3 * m.twist), ry(m.list)));
            // down when a front foot takes the weight; hardly in a trot
            m.nod = 3f64.to_radians() * m.walk * (1.0 - 0.7 * ft.trot[i]) * (TAU * 2.0 * (ft.ph[i] + 0.1)).sin();
        }
        // running: low in the middle of a step, high in the air
        let bounce = -0.03 * h * m.run * (TAU * 2.0 * (ft.ph[i] - 0.5 * ft.down[i])).cos();
        m.z = hips[2] - b.floor - h * (0.012 + 0.05 * m.run) + bounce + 0.004 * h * m.idle * (TAU * 0.25 * t).sin() - hips[1] * m.rise.tan();
        for (l, (foot, _, down)) in b.legs.iter().zip(&m.feet) {
            if !down {
                continue;
            }
            let hip = turn(m.q, sub(b.bones[l.thigh].h, hips));
            let far = (hip[0] + m.x + hips[0] - foot[0]).hypot(hip[1] + hips[1] - foot[1]);
            let long = (l.long[0] + l.long[1]) * 0.997;
            m.most = m.most.min(foot[2] + (long * long - far * far).max(1e-4).sqrt() - hip[2]);
        }
    }
    let w = (rate / 24.0).round().max(1.0) as usize;
    let want: Vec<f64> = film.iter().map(|m| m.z.min(m.most)).collect();
    let mut low: Vec<f64> = (0..want.len()).map(|i| want[i.saturating_sub(w)..(i + w + 1).min(want.len())].iter().copied().fold(f64::MAX, f64::min)).collect();
    // no faster than hips go up and down, so they sink before a leg asks for it and rise after it lets go
    let most = 0.6 * (h / 0.88).sqrt() / rate;
    for i in 1..low.len() {
        low[i] = low[i].min(low[i - 1] + most);
    }
    for i in (1..low.len()).rev() {
        low[i - 1] = low[i - 1].min(low[i] + most);
    }
    let z = smoothed(&low, &hann(2 * w));
    film.iter_mut().zip(z).for_each(|(m, z)| m.z = z.min(m.most));

    let mut out = Out { quat: vec![vec![]; b.bones.len()], loc: vec![vec![]; b.bones.len()], scale: vec![vec![]; b.bones.len()], short: (0.0, 0) };
    for f in 0..n {
        let m = &film[(f + more) * fine];
        let frame = f64::from(x.first) + f as f64;
        b.pose(m, frame, fps, &mut out);
        place[f] = (sub(m.origin, [0.0, 0.0, b.floor]), m.yaw);
    }
    report(x, &b, &r, &ft, &parts, own, n, &mut told);
    let names: Vec<&str> = on.iter().filter_map(|i| Some(x.s.object(*i)?.name.as_str())).collect();
    if let Some(first) = told.first_mut().filter(|_| !names.is_empty()) {
        let more = if names.len() > 3 { format!(" and {} more", names.len() - 3) } else { String::new() };
        let _ = write!(first, "; on {}{more}", names[..names.len().min(3)].join(", "));
    }
    let film = |i: &usize| *i < r.at(n as isize - 1);
    if let Some((i, id)) = into.filter(|w| film(&w.0)) {
        let what = x.s.object(id).map_or("something", |o| o.name.as_str());
        told.push(format!("! {}: walks into {what} at f{}; lead the way around it", x.o.name, r.frame(i, x.first)));
    }
    if let Some(i) = off.filter(film) {
        told.push(format!(
            "! {}: no ground from f{} on within a step ({:.0} cm up, {:.0} cm down); its feet stay level there",
            x.o.name,
            r.frame(i, x.first),
            STEP[0] * 100.0 * h,
            STEP[1] * 100.0 * h
        ));
    }
    if out.short.0 > 0.01 {
        told.push(format!("! {}: a foot is {:.0} cm short of the ground at f{}", x.o.name, out.short.0 * 100.0, out.short.1));
    }
    let bones: Vec<usize> = (0..b.bones.len()).filter(|i| !out.quat[*i].is_empty()).collect();
    let mut pose = vec![];
    for &i in &bones {
        let (q, l, s) = (&out.quat[i], &out.loc[i], &out.scale[i]);
        let still = |v: &[Vec<f64>]| v.iter().all(|x| x.iter().zip(&v[0]).all(|(a, b)| (a - b).abs() < 1e-6));
        let one = still(q) && still(l) && still(s);
        for f in 0..if one { 1 } else { n } {
            let mut t = format!("pose {} frame={}", b.bones[i].name, x.first + f as i32);
            for (k, v) in [("loc", l), ("quat", q), ("scale", s)] {
                if let Some(v) = v.get(f) {
                    let _ = write!(t, " {k}={}", v.iter().map(|v| short(*v)).collect::<Vec<_>>().join(","));
                }
            }
            pose.push(t);
        }
    }
    Ok(Walk { pose, bones: bones.iter().map(|i| b.bones[*i].name.clone()).collect(), told })
}

pub(crate) fn short(v: f64) -> String {
    let t = format!("{v:.6}");
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t == "-0" { "0" } else { t }.to_string()
}

/// Keys of the bones, by bone and frame.
struct Out {
    quat: Vec<Vec<Vec<f64>>>,
    loc: Vec<Vec<Vec<f64>>>,
    scale: Vec<Vec<Vec<f64>>>,
    /// The most a standing foot is off, and when.
    short: (f64, i32),
}

impl Body {
    /// Turns of the bones of the trunk and the arms at a moment, in the body's axes.
    fn upper(&self, m: &Moment, t: f64) -> Vec<Option<Quat>> {
        let mut want: Vec<Option<Quat>> = vec![None; self.bones.len()];
        let mut set = |i: Option<usize>, q: Quat| {
            if let Some(i) = i.filter(|i| *i != self.pelvis) {
                want[i] = Some(qm(q, self.bones[i].q));
            }
        };
        if self.legs.len() == 4 {
            // one piece from the hips to the shoulders; neck and head keep nearer to level
            for l in &self.legs {
                let mut up = self.bones[l.thigh].up;
                while let Some(i) = up {
                    set(Some(i), m.q);
                    up = self.bones[i].up;
                }
            }
            set(self.find("neck"), rx(-0.5 * m.rise + m.nod));
            set(self.find("head"), rx(-0.2 * m.rise + 0.5 * m.nod));
            return want;
        }
        let breath = 1.2f64.to_radians() * (TAU * 0.25 * t).sin() * (m.idle + 0.5 * m.walk).min(1.0);
        let lean = (2.0 * m.walk + 9.0 * m.run * m.walk).to_radians();
        set(self.find("spine"), qm(rz(m.twist * 0.3), qm(ry(-0.4 * m.list), rx(0.9 * lean))));
        set(self.find("chest"), qm(rz(m.twist * 1.3), qm(ry(-0.6 * m.list), rx(lean + breath))));
        set(self.find("neck"), qm(rz(m.twist * 0.6), rx(0.7 * lean)));
        // the head keeps to the front
        set(self.find("head"), rx(0.4 * lean - breath));
        let chest = rz(m.twist * 1.3);
        if self.find("upper_arm_L").is_some_and(|a| self.bones[a].up == Some(self.pelvis)) {
            // the wings of a bird: folded
            for (i, q) in crate::flap::folded(&|n| self.find(n)) {
                want[i] = Some(qm(m.q, qm(q, self.bones[i].q)));
            }
            return want;
        }
        for (side, g) in [("L", 1.0), ("R", -1.0)] {
            let (Some(a), Some(f)) = (self.find(&format!("upper_arm_{side}")), self.find(&format!("forearm_{side}"))) else { continue };
            // against the leg of its side
            let run = m.run * m.walk;
            let sw = -g * m.fore * (24.0 * m.walk * (1.0 - m.run) + 38.0 * run).to_radians() + (4.0 * m.walk - 6.0 * run).to_radians();
            let d = unit([9f64.to_radians().sin() * g, -sw.sin(), -sw.cos()]);
            let elbow = (12.0 + 14.0 * m.walk * (1.0 - m.run) * (0.5 + sw.sin()) + 78.0 * run).to_radians();
            let e = unit(add(turn(rx(-elbow), d), [-0.18 * g * run, 0.0, 0.0]));
            // its front stays to the front
            let front = |y: V| unit(cross(y, [0.0, -1.0, 0.05]));
            let rest = self.dir(a);
            let up = qm(chest, qm(axes(d, front(d)), conj(axes(rest, front(rest)))));
            want[a] = Some(qm(up, self.bones[a].q));
            let now = turn(up, self.dir(f));
            want[f] = Some(qm(shortest(now, turn(chest, e)), qm(up, self.bones[f].q)));
        }
        want
    }

    /// Adds the keys of all bones at a moment.
    fn pose(&self, m: &Moment, frame: f64, fps: f64, out: &mut Out) {
        let bones = &self.bones;
        let mut want = self.upper(m, frame / fps);
        want[self.pelvis] = Some(qm(m.q, bones[self.pelvis].q));
        // turns and heads in the body's axes, its origin on the ground
        let mut at: Vec<(Quat, V)> = Vec::with_capacity(bones.len());
        for (i, b) in bones.iter().enumerate() {
            let low = [0.0, 0.0, -self.floor];
            let (base, h0) = match b.up {
                Some(u) => {
                    let turned = qm(at[u].0, conj(bones[u].q));
                    (qm(turned, b.q), add(at[u].1, turn(turned, sub(b.h, bones[u].h))))
                }
                None => (b.q, add(b.h, low)),
            };
            if let Some(((l, (foot, turned, down)), toes)) = self.legs.iter().zip(&m.feet).zip(&m.toes).find(|x| x.0 .0.thigh == i) {
                // knees go between the way the body and the foot point
                let y = 2.0 * turned[2].atan2(turned[3]);
                let bend = turn(rz(0.5 * (y - TAU * (y / TAU).round())), l.bend);
                let way = sub(*foot, h0);
                let (d, [l1, l2]) = (len(way), l.long);
                let c = d.clamp((l1 - l2).abs() * 1.0005 + 1e-6, (l1 + l2) * 0.9995);
                if *down && d - c > out.short.0 {
                    out.short = (d - c, frame as i32);
                }
                let u = unit(way);
                let side = unit(across(bend, u));
                let a = ((l1 * l1 + c * c - l2 * l2) / (2.0 * l1 * c)).clamp(-1.0, 1.0).acos();
                let knee = add(mul(u, l1 * a.cos()), mul(side, l1 * a.sin()));
                let hinge = cross(u, side);
                want[i] = Some(qm(axes(unit(knee), hinge), l.rest[0]));
                want[l.shin] = Some(qm(axes(unit(sub(mul(u, c), knee)), hinge), l.rest[1]));
                if let Some(f) = l.foot {
                    want[f] = Some(qm(*turned, bones[f].q));
                }
                if let Some(f) = l.toes {
                    want[f] = Some(qm(*toes, bones[f].q));
                }
            }
            let mut q = want[i].map_or(ONE, |w| qm(conj(base), w));
            let hips = i == self.pelvis;
            let mut loc = [0.0; 3];
            if hips {
                let goal = [m.x + b.h[0], b.h[1], m.z];
                loc = turn(conj(base), sub(goal, h0));
            }
            // its own keys win while they last
            let own = self.own[i].as_ref().map(|o| (o, o.at(frame, fps)));
            if let Some((o, (c, part))) = &own {
                q = o.turned(q, frame, fps);
                if o.loc {
                    let l = c.loc.map(|v| f64::from(v) * self.k);
                    loc = add(loc, mul(sub(l, loc), *part));
                }
                if o.scale {
                    out.scale[i].push(c.scale.map(f64::from).to_vec());
                }
            }
            at.push((qm(base, q), if b.connect && b.up.is_some() { h0 } else { add(h0, turn(base, loc)) }));
            if want[i].is_none() && own.is_none() {
                continue;
            }
            // no jump between two ways to write the same turn
            let mut q = [q[3], q[0], q[1], q[2]];
            if out.quat[i].last().is_some_and(|l| l.iter().zip(q).map(|(a, b)| a * b).sum::<f64>() < 0.0) {
                q = q.map(|v| -v);
            }
            out.quat[i].push(q.to_vec());
            if hips || own.is_some_and(|o| o.0.loc) {
                out.loc[i].push(mul(loc, 1.0 / self.k).to_vec());
            }
        }
    }
}

/// One line for each line, and what is wrong with them.
#[allow(clippy::too_many_arguments)]
fn report(x: &Ask<'_>, b: &Body, r: &Run, ft: &Feet, parts: &[Part], own: bool, n: usize, told: &mut Vec<String>) {
    let name = &x.o.name;
    let (from, to) = (r.at(0), r.at(n as isize - 1));
    let steps = |a: usize, b: usize| ft.stands.iter().flatten().filter(|s| s.on > a && s.on <= b).count();
    let mut lines = vec![];
    let mut say = |kind: MoveKind, long: f64, a: usize, e: usize, v: f64, rests: bool| {
        let (fa, fe) = (r.frame(a, x.first), r.frame(e, x.first));
        let rate = 60.0 * b.legs.len() as f64 * ft.f[(a + e) / 2];
        let after = if rests && e < to { format!("; stands from f{}", fe + 1) } else { String::new() };
        let close = (0.3 / r.dt) as usize;
        lines.push(format!("{name} {}: {:.1} m f{fa}..{fe}, {v:.1} m/s, {rate:.0} steps/min, {} steps{after}", kind.name(), long, steps(a, (e + close).min(to))));
    };
    let index = |t: f64| ((t / r.dt).round() as usize + from).min(to);
    if own {
        let going: Vec<usize> = (from..=to).filter(|i| r.v[*i] > 0.02 * (G * b.h).sqrt()).collect();
        if let (Some(a), Some(e)) = (going.first(), going.last()) {
            let long = r.v[*a..=*e].iter().sum::<f64>() * r.dt;
            say(x.lines[0].kind, long, *a, *e, long / ((e - a).max(1) as f64 * r.dt), true);
        }
    }
    for p in parts.iter().filter(|p| p.long > 0.0) {
        say(p.kind, p.long, index(p.a), index(p.b), p.v, p.rests[1]);
    }
    if lines.is_empty() {
        lines.push(format!("{name}: stands"));
    }
    // what a look at the feet shows
    let mut turned = (0.0f64, 0);
    let mut brief = (f64::MAX, 0);
    for s in ft.stands.iter().flatten() {
        let (a, e) = (s.on.max(from), s.off.min(to));
        for i in (a..e).step_by(r.sub) {
            let d = (r.yaw[i] - s.yaw).abs();
            if d > turned.0 {
                turned = (d, r.frame(i, x.first));
            }
        }
        if s.on > from && s.off < to {
            let d = (s.off - s.on) as f64 / r.sub as f64;
            if d < brief.0 {
                brief = (d, r.frame(s.on, x.first));
            }
        }
    }
    if turned.0 > 45f64.to_radians() {
        lines.push(format!("! {name}: turns {:.0}° over a standing foot at f{}; too tight, give the way another point", turned.0.to_degrees(), turned.1));
    }
    if brief.0 < 2.0 {
        lines.push(format!("! {name}: steps too fast for {:.0} fps, a foot is down for {:.1} frames at f{}", x.fps, brief.0, brief.1));
    }
    lines.append(told);
    *told = lines;
}

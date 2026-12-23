//! What hangs on a figure and swings: `move Hero.tail_1 spring` as keys of that bone and of those that hang on it.
//!
//! Every bone is a mass at its tip on a spring. The spring pulls to where the bone would point without any swinging (its
//! rest pose, or its own keys) and has the period of a hanging rod as long as the whole chain, so a long braid is slow and
//! a short one quick. What carries it drives it, the air slows it, and the bones above hold it off when it comes nearer
//! than at rest.
use crate::gait::{conj, qm, short, shortest, unit, Walk};
use crate::moves::{about, add, cross, dot, len, mul, slerp, sub, turn, V};
use kiln_ir::math::{self, Quat};
use kiln_ir::{Id, Object, Scene, Track};
use kiln_phys::setup::Hier;
use std::collections::{HashMap, HashSet};
use std::f64::consts::TAU;
use std::fmt::Write as _;

const G: f64 = 9.81;
/// Steps a second.
const STEPS: f64 = 480.0;
/// Speed at which the air holds as strongly as the weight pulls, m/s.
const AIR: f64 = 6.0;
/// How much stiffer than its spring the bones above hold it off.
const HOLD: f64 = 4.0;
/// The most a bone swings away.
const MOST: f64 = 75.0;

/// A bone that swings, those it hangs on first.
struct Hung {
    bone: usize,
    /// The one before it, when that swings too.
    on: Option<usize>,
    long: f64,
    period: f64,
    /// Seconds until a swing has died down to a third.
    decay: f64,
    amount: f64,
    /// The bones above the first one, and how near its tip is to them at rest.
    above: Vec<(usize, f64)>,
}

/// A frame: turn and head of every bone in the world, before anything swings; last the armature itself.
type Pose = Vec<(Quat, V)>;

/// From `p` to the nearest point of the line from `a` to `b`, the other way round.
fn off(p: V, a: V, b: V) -> V {
    let ab = sub(b, a);
    let u = (dot(sub(p, a), ab) / dot(ab, ab).max(1e-12)).clamp(0.0, 1.0);
    sub(p, add(a, mul(ab, u)))
}

/// The keys of the bones of `o` that swing, under the animation `tracks`.
pub(crate) fn swing(s: &Scene, o: &Object, tracks: &[Track]) -> Result<Walk, String> {
    let tl = &s.timeline;
    let (n, fps) = ((tl.end - tl.start).max(0) as usize + 1, f64::from(tl.fps.max(1e-3)));
    let sample = |t: &Track, f: f32| crate::extras::sample_at(t, f, tl.fps);
    let h = Hier::new(s, tracks, &sample);
    // the armature and what its lines look at
    let looks = |x: &Object| o.rig.iter().any(|l| (l.starts_with("ik ") || l.starts_with("con ")) && l.contains(x.name.as_str()));
    let need: Vec<Id> = s.objects.iter().filter(|x| x.id == o.id || looks(x)).map(|x| x.id).collect();
    let posed = |i: usize| -> Result<(crate::rig::Posed, f64), String> {
        let f = f64::from(tl.start) + i as f64;
        let worlds: HashMap<Id, math::Mat4> = need.iter().map(|i| (*i, h.world(*i, f, &|_| None))).collect();
        let k = math::mat4_decompose(&worlds[&o.id]).2.iter().map(|v| v.abs()).sum::<f64>() / 3.0;
        Ok((crate::rig::pose_arm(s, &worlds, o, f as f32).map_err(|e| e.to_string())?, k))
    };
    let mut frames: Vec<Pose> = Vec::with_capacity(n);
    let mut chans = Vec::with_capacity(n);
    let mut first = None;
    for i in 0..n {
        let (p, k) = posed(i)?;
        let w = crate::rig::to_ir(&p.world);
        let whole = |m: &kiln_rig::bmath::M4| {
            let (at, q, _) = math::mat4_decompose(&math::mat4_mul(&w, &crate::rig::to_ir(m)));
            (q, at)
        };
        let (at, q, _) = math::mat4_decompose(&w);
        frames.push(p.pose.pose_mat.iter().map(whole).chain([(q, at)]).collect());
        chans.push(p.chans.clone());
        first.get_or_insert((p.rig, k));
    }
    let Some((rig, k)) = first else { return Err("no frames".into()) };
    let bones = &rig.arm.bones;

    // each line takes its bone and all that hangs on it; a later line for a bone further down wins there
    let mut hung: Vec<Hung> = vec![];
    let line = |b: usize| -> Option<&kiln_ir::moves::Move> {
        std::iter::successors(Some(b), |b| bones[*b].parent).find_map(|b| o.moves.iter().rfind(|m| m.bone.as_deref() == Some(bones[b].def.name.as_str())))
    };
    // the length of what hangs on the first bone of a line, itself with it
    let mut reach = vec![0.0f64; bones.len()];
    for b in (0..bones.len()).rev() {
        reach[b] += f64::from(bones[b].length);
        if let Some(u) = bones[b].parent {
            reach[u] = reach[u].max(reach[b]);
        }
    }
    let whole = |n: Option<&str>| bones.iter().position(|b| Some(b.def.name.as_str()) == n).map_or(0.0, |b| reach[b]).max(1e-3);
    for b in 0..bones.len() {
        let Some(m) = line(b) else { continue };
        let long = f64::from(bones[b].length) * k;
        let period = TAU * (2.0 * whole(m.bone.as_deref()) * k / (3.0 * G)).sqrt() / f64::from(m.speed.unwrap_or(1.0)).clamp(0.2, 5.0);
        let on = bones[b].parent.and_then(|p| hung.iter().position(|h| h.bone == p));
        let ups = std::iter::successors(bones[b].parent, |b| bones[*b].parent);
        let tip = bones[b].def.tail.map(f64::from);
        let above = ups
            .filter(|u| !hung.iter().any(|h| h.bone == *u))
            .map(|u| (u, k * len(off(tip, bones[u].def.head.map(f64::from), bones[u].def.tail.map(f64::from)))))
            .collect();
        let decay = m.decay.map_or(0.55 * period, f64::from).max(0.02);
        hung.push(Hung { bone: b, on, long, period, decay, amount: f64::from(m.amount.unwrap_or(1.0)).max(0.0), above });
    }
    if hung.is_empty() {
        return Err("no such bone".into());
    }

    // turns of the swinging bones in the world, by bone and frame
    let mut out: Vec<Vec<Quat>> = vec![Vec::with_capacity(n); hung.len()];
    let mut state: Vec<(V, V, V)> = vec![]; // tip, its speed against its aim, the aim's last speed
    let mut aims: Vec<V> = vec![];
    let mut most = vec![0.0f64; hung.len()];
    let steps = (STEPS / fps).ceil().max(1.0) as usize;
    let dt = 1.0 / fps / steps as f64;
    // where the head of a bone is, for the one it hangs on
    let rel = |p: &Pose, b: usize| bones[b].parent.map_or([0.0; 3], |u| turn(conj(p[u].0), sub(p[b].1, p[u].1)));
    for i in 0..n {
        let (a, b) = (&frames[i.saturating_sub(1)], &frames[i]);
        for step in 1..=if i == 0 { 1 } else { steps } {
            let u = if i == 0 { 1.0 } else { step as f64 / steps as f64 };
            let mix = |x: (Quat, V), y: (Quat, V)| (slerp(x.0, y.0, u), add(mul(x.1, 1.0 - u), mul(y.1, u)));
            // from a bone above to `x`, how far that is, and at rest
            let to_bone = |x: V, up: usize, near: f64| {
                let (q, p) = mix(a[up], b[up]);
                let e = off(x, p, add(p, turn(q, [0.0, f64::from(bones[up].length) * k, 0.0])));
                (e, len(e), near)
            };
            let mut now: Vec<(Quat, V)> = Vec::with_capacity(hung.len());
            for (j, h) in hung.iter().enumerate() {
                let (aim, mut head) = mix(a[h.bone], b[h.bone]);
                if let Some(on) = h.on {
                    let (q, p) = now[on];
                    head = add(p, turn(q, add(mul(rel(a, h.bone), 1.0 - u), mul(rel(b, h.bone), u))));
                }
                let to = turn(aim, [0.0, 1.0, 0.0]);
                let goal = add(head, mul(to, h.long));
                if state.len() <= j {
                    state.push((goal, [0.0; 3], [0.0; 3]));
                    aims.push(goal);
                }
                let (from, mut v, was) = state[j];
                let speed = mul(sub(goal, aims[j]), 1.0 / dt);
                // comes into the film as it goes
                let was = if i <= 1 && step == 1 { speed } else { was };
                let push = mul(sub(speed, was), 1.0 / dt);
                let wind = add(speed, v);
                let w = TAU / h.period;
                // softly held off the bones above, so a touch does not throw it about
                let mut held = [0.0; 3];
                for (e, l, near) in h.above.iter().map(|x| to_bone(from, x.0, x.1)) {
                    if l < near && l > 1e-6 {
                        let out = mul(e, 1.0 / l);
                        held = add(held, mul(out, (HOLD * w).powi(2) * (near - l) + HOLD * w * (-dot(v, out)).max(0.0)));
                    }
                }
                let acc: V = std::array::from_fn(|c| {
                    held[c] + w * w * (aims[j][c] - from[c]) - 2.0 / h.decay * v[c] - h.amount * (push[c] + G * wind[c] * len(wind) / (AIR * AIR))
                });
                v = add(v, mul(acc, dt));
                let mut d = unit(sub(add(from, mul(add(speed, v), dt)), head));
                let far = dot(d, to).clamp(-1.0, 1.0).acos();
                if far > MOST.to_radians() {
                    d = turn(about(cross(to, d), MOST.to_radians()), to);
                }
                for &(up, near) in &h.above {
                    let (e, l, _) = to_bone(add(head, mul(d, h.long)), up, near);
                    if l < 0.7 * near && l > 1e-6 {
                        d = unit(add(mul(d, h.long), mul(e, (0.7 * near - l) / l)));
                    }
                }
                // as fast as it really went, with its length and what stopped it
                let x = add(head, mul(d, h.long));
                v = sub(mul(sub(x, from), 1.0 / dt), speed);
                most[j] = most[j].max(dot(d, to).clamp(-1.0, 1.0).acos());
                (state[j], aims[j]) = ((x, v, speed), goal);
                now.push((qm(shortest(to, d), aim), head));
            }
            if step == steps || i == 0 {
                now.iter().zip(&mut out).for_each(|(p, o)| o.push(p.0));
            }
        }
    }

    // as keys: against the bone each one hangs on, as that is then
    let mut pose = vec![];
    for (j, h) in hung.iter().enumerate() {
        let b = &bones[h.bone];
        let rest = math::mat3_to_quat(&std::array::from_fn(|r| std::array::from_fn(|c| f64::from(b.bone_mat[c][r]))));
        let mut last: Option<[f64; 4]> = None;
        for (i, q) in out[j].iter().enumerate() {
            let on = h.on.map_or_else(|| frames[i][b.parent.unwrap_or(bones.len())].0, |on| out[on][i]);
            let base = qm(on, rest);
            let [x, y, z, w] = qm(conj(base), *q);
            let mut q = [w, x, y, z];
            if last.is_some_and(|l| l.iter().zip(q).map(|(a, b)| a * b).sum::<f64>() < 0.0) {
                q = q.map(|v| -v);
            }
            last = Some(q);
            let list = |v: &[f64]| v.iter().map(|v| short(*v)).collect::<Vec<_>>().join(",");
            let mut t = format!("pose {} frame={}", b.def.name, tl.start + i as i32);
            let c = &chans[i][h.bone];
            if c.loc != [0.0; 3] {
                let _ = write!(t, " loc={}", list(&c.loc.map(f64::from)));
            }
            let _ = write!(t, " quat={}", list(&q));
            if c.scale != [1.0; 3] {
                let _ = write!(t, " scale={}", list(&c.scale.map(f64::from)));
            }
            pose.push(t);
        }
    }
    let own: HashSet<&str> = o.moves.iter().filter_map(|m| m.bone.as_deref()).collect();
    let told = hung.iter().enumerate().filter(|h| own.contains(bones[h.1.bone].def.name.as_str())).map(|(j, h)| {
        // with those that hang on it
        let mine = |mut i: usize| loop {
            if i == j {
                break true;
            }
            match hung[i].on {
                Some(on) => i = on,
                None => break false,
            }
        };
        let up = (0..hung.len()).filter(|i| mine(*i)).map(|i| most[i]).fold(0.0, f64::max);
        format!("{}.{} swings up to {:.0}°, once in {:.1} s", o.name, bones[h.bone].def.name, up.to_degrees(), h.period)
    });
    let told = told.collect();
    Ok(Walk { pose, bones: hung.iter().map(|h| bones[h.bone].def.name.clone()).collect(), told })
}

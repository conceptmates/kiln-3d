//! `move Bird flap`: wings that beat, as keys of the bones `upper_arm`, `forearm` and `hand` of both sides.
//!
//! A beat is 55 % down and the rest up. The outer parts follow the inner ones late, and on the way up the wing folds. The
//! beats a second go with the span (5 / span^2/3), as they do between birds of one build.
use crate::gait::{conj, qm, ramp, rx, ry, rz, short, Own, Walk};
use kiln_ir::math::{self, Quat};
use kiln_ir::moves::{Move, MoveKind};
use kiln_ir::{Object, Scene};
use std::f64::consts::{PI, TAU};

const PARTS: [&str; 3] = ["upper_arm", "forearm", "hand"];

/// Turns of the wing bones of a bird that does not fly: along the body, the wrist to the front.
pub(crate) fn folded(find: &dyn Fn(&str) -> Option<usize>) -> Vec<(usize, Quat)> {
    let mut out = vec![];
    for (side, g) in [("L", 1.0), ("R", -1.0)] {
        for (part, (low, back)) in PARTS.iter().zip([(20.0f64, 65.0f64), (-5.0, -50.0), (8.0, 95.0)]) {
            if let Some(i) = find(&format!("{part}_{side}")) {
                out.push((i, qm(rz(g * back.to_radians()), ry(g * low.to_radians()))));
            }
        }
    }
    out
}

/// Beats a second of wings `span` metres wide.
fn beats(span: f64) -> f64 {
    5.0 / span.max(1e-3).powf(2.0 / 3.0)
}

/// The keys of the wings of `o` on its `flap` lines. `k`: metres in a unit of its armature, `tilt`: its turn without the
/// heading, `walks`: it has legs that do something (else they are held under the tail).
pub(crate) fn flap(s: &Scene, o: &Object, k: f64, tilt: Quat, walks: bool) -> Result<Walk, String> {
    let names: Vec<&str> = s.objects.iter().map(|o| o.name.as_str()).collect();
    let (rig, base) = kiln_lang::rig::doc(&o.rig).and_then(|d| d.build(&names)).map_err(|e| e.to_string())?;
    let bones = &rig.arm.bones;
    let find = |n: &str| bones.iter().position(|b| b.def.name == n);
    let mut keys = crate::rig::keys(&o.rig);
    let tl = &s.timeline;
    let (n, fps) = ((tl.end - tl.start).max(0) as usize + 1, f64::from(tl.fps.max(1e-3)));
    let lines: Vec<&Move> = o.moves.iter().filter(|m| m.kind == MoveKind::Flap).collect();

    // wing tip to wing tip
    let tip = |side: &str| PARTS.iter().rev().find_map(|p| find(&format!("{p}_{side}"))).map(|i| bones[i].def.tail.map(f64::from));
    let (Some(a), Some(b)) = (tip("L"), tip("R")) else { return Err("no upper_arm_L and upper_arm_R".into()) };
    let span = k * (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt();
    let rate = |m: &Move| (beats(span) * f64::from(m.speed.unwrap_or(1.0)).clamp(0.2, 5.0)).min(0.25 * fps);
    // for every frame: where in the beat, and how much of one
    let mut at = Vec::with_capacity(n);
    let mut turn = 0.0f64;
    for i in 0..n {
        let f = f64::from(tl.start) + i as f64;
        let on = |m: &&&Move| m.frames.is_none_or(|r| (f64::from(r[0])..=f64::from(r[1])).contains(&f));
        let m = lines.iter().rfind(on).copied();
        let part = m.map_or(0.0, |m| {
            let [a, b] = m.frames.map_or([f64::MIN, f64::MAX], |r| r.map(f64::from));
            let ends = ramp(f, a, a + 0.2 * fps).min(1.0 - ramp(f, b - 0.2 * fps, b));
            ends * f64::from(m.amount.unwrap_or(1.0)).clamp(0.0, 2.0)
        });
        at.push((turn, part));
        turn += m.or(lines.first().copied()).map_or(0.0, rate) / fps;
    }
    // 0 at the top, PI at the bottom
    let beat = |turn: f64, late: f64| {
        let u = (turn - late / TAU).rem_euclid(1.0);
        if u < 0.55 { u / 0.55 * PI } else { PI + (u - 0.55) / 0.45 * PI }
    };

    // turns of each bone in the axes of the body at rest, upright
    let mut want: Vec<Option<Vec<Quat>>> = vec![None; bones.len()];
    let glide = walks.then(|| folded(&find));
    for (side, g) in [("L", 1.0), ("R", -1.0)] {
        for (j, part) in PARTS.iter().enumerate() {
            let Some(b) = find(&format!("{part}_{side}")) else { continue };
            let rest = glide.as_ref().and_then(|g| g.iter().find(|x| x.0 == b)).map(|x| x.1);
            let turns = at.iter().map(|&(t, part)| {
                let (up, most, late, fold) = [(8.0f64, 38.0f64, 0.0, 0.25f64), (4.0, 30.0, 0.8, -0.45), (2.0, 42.0, 1.5, 1.2)][j];
                let up = (up + most * part * beat(t, late).cos()).to_radians();
                let back = fold * part * (beat(t, 0.0) - PI).sin().max(0.0);
                // the front edge goes first, down and up
                let edge = [4.0f64, 9.0, 14.0][j].to_radians() * part * beat(t, late).sin();
                let q = qm(rz(g * back), qm(ry(-g * up), rx(edge)));
                rest.map_or(q, |r| crate::moves::slerp(r, q, (part * 4.0).min(1.0)))
            });
            want[b] = Some(turns.collect());
        }
        if !walks {
            for (part, back) in [("thigh", 80.0f64), ("shin", 55.0), ("foot", 120.0)] {
                if let Some(b) = find(&format!("{part}_{side}")) {
                    want[b] = Some(vec![rx(back.to_radians()); n]);
                }
            }
        }
    }

    let mut pose = vec![];
    let mut named = vec![];
    let list = |v: &[f64]| v.iter().map(|v| short(*v)).collect::<Vec<_>>().join(",");
    let of = |b: usize| {
        let m = &bones[b].arm_mat;
        qm(tilt, math::mat3_to_quat(&std::array::from_fn(|r| std::array::from_fn(|c| f64::from(m[c][r])))))
    };
    let root = (0..bones.len()).find(|i| bones[*i].parent.is_none());
    for (i, b) in bones.iter().enumerate() {
        let heaves = Some(i) == root && !walks;
        if want[i].is_none() && !heaves {
            continue;
        }
        let own = Own::new(&o.rig, &b.def.name, base[i], keys.remove(&b.def.name).unwrap_or_default());
        let rest = of(i);
        let mut last: Option<[f64; 4]> = None;
        for (f, &(t, part)) in at.iter().enumerate() {
            let frame = f64::from(tl.start) + f as f64;
            // against the bone it hangs on, as that is then
            let up = std::iter::successors(b.parent, |u| bones[*u].parent).find_map(|u| want[u].as_ref()).map_or([0.0, 0.0, 0.0, 1.0], |w| w[f]);
            let now = if heaves { rx(4f64.to_radians() * part * (TAU * t).sin()) } else { qm(conj(up), want[i].as_ref().map_or(up, |w| w[f])) };
            let mut q = qm(conj(rest), qm(now, rest));
            // the body goes up while the wings go down
            let lift = -0.05 * span * part * beat(t, -0.9).cos();
            let mut loc = if heaves { crate::moves::turn(conj(rest), [0.0, 0.0, lift / k]) } else { [0.0; 3] };
            let mut scale = [1.0; 3];
            if let Some(w) = &own {
                q = w.turned(q, frame, fps);
                let (c, part) = w.at(frame, fps);
                if w.loc {
                    loc = std::array::from_fn(|i| loc[i] + (f64::from(c.loc[i]) - loc[i]) * part);
                }
                scale = c.scale.map(f64::from);
            }
            let mut q = [q[3], q[0], q[1], q[2]];
            if last.is_some_and(|l| l.iter().zip(q).map(|(a, b)| a * b).sum::<f64>() < 0.0) {
                q = q.map(|v| -v);
            }
            last = Some(q);
            let mut l = format!("pose {} frame={}", b.def.name, tl.start + f as i32);
            if loc != [0.0; 3] || heaves {
                l += &format!(" loc={}", list(&loc));
            }
            l += &format!(" quat={}", list(&q));
            if scale != [1.0; 3] {
                l += &format!(" scale={}", list(&scale));
            }
            pose.push(l);
        }
        named.push(b.def.name.clone());
    }
    let told = lines.iter().map(|m| {
        let r = rate(m);
        let f = m.frames.map_or(String::new(), |f| format!(" f{}..{}", f[0], f[1]));
        let full = beats(span) * f64::from(m.speed.unwrap_or(1.0)).clamp(0.2, 5.0);
        let slow = if full > r + 1e-6 { format!("; {full:.1} would be natural, more than {fps:.0} fps can show") } else { String::new() };
        format!("{} flap{f}: {r:.1} beats/s, span {span:.2} m{slow}", o.name)
    });
    let told = told.collect();
    Ok(Walk { pose, bones: named, told })
}

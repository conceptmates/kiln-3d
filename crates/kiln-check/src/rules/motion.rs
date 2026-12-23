//! Motion: easing, overlap, glitches.
use super::*;
use kiln_ir::{Clip, Interp, Prop, Track};

/// Machines run at one speed.
const MACHINE: &[&str] = &[
    "wheel",
    "belt",
    "gear",
    "cog",
    "fan",
    "rotor",
    "propeller",
    "conveyor",
    "clock",
    "turntable",
    "record",
    "train",
    "elevator",
    "lift",
    "escalator",
    "drill",
    "saw",
    "shaft",
    "axle",
    "axis",
    "turbine",
    "planet",
    "moon",
    "orbit",
    "earth",
    "piston",
    "crane",
    "car",
    "truck",
    "bus",
    "tyre",
    "tire",
    "rig",
    "pivot",
];

fn spatial(p: Prop) -> bool {
    matches!(p, Prop::Pos | Prop::Rot | Prop::Quat | Prop::Scale)
}

/// Values of key `i` (the value, not the tangents).
fn key(t: &Track, i: usize) -> &[f32] {
    let w = t.width();
    let per = if t.interp == Interp::Cubic { 3 } else { 1 };
    let a = (i * per + per / 3) * w;
    &t.values[a..a + w]
}

fn dist(p: Prop, a: &[f32], b: &[f32]) -> f32 {
    if p == Prop::Quat {
        let d: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
        return 2.0 * d.abs().min(1.0).acos();
    }
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y) * (x - y))
        .sum::<f32>()
        .sqrt()
}

/// Movement too small to see: a millimetre of position per metre away, half a degree, half a percent.
fn small(p: Prop) -> f32 {
    match p {
        Prop::Pos => 0.01,
        Prop::Scale => 0.02,
        _ => 0.02,
    }
}

fn prop(p: Prop) -> &'static str {
    match p {
        Prop::Pos => "pos",
        Prop::Rot => "rot",
        Prop::Quat => "quat",
        _ => "scale",
    }
}

/// Clip and track of every edit-able spatial track of visible or camera objects: `(clip, object index, track)`.
fn tracks<'a>(v: &'a View) -> Vec<(&'a Clip, usize, &'a Track)> {
    // which clip a track comes from: several may key the same thing
    let mut from: HashMap<(kiln_ir::Id, u8), Vec<(&Clip, &Track)>> = HashMap::new();
    let mut bound: HashMap<kiln_ir::Id, &Clip> = HashMap::new();
    for c in &v.s.clips {
        for t in &c.tracks {
            let e = from.entry((t.target, t.prop as u8)).or_default();
            e.push((c, t));
        }
        for b in &c.bind {
            bound.entry(b.1).or_insert(c);
        }
    }
    let mut out: Vec<(&Clip, usize, &Track)> = vec![];
    for (id, ts) in &v.anim.tracks {
        let Some(&i) = v.idx.get(id) else { continue };
        if v.s.objects[i].name.is_empty() {
            continue;
        }
        for t in ts.iter().filter(|t| {
            spatial(t.prop) && t.times.len() >= 2 && t.width() > 0 && crate::view::varies(t)
        }) {
            // the clip that drives the object: its own track, or the one bound to it
            let own = match from.get(&(*id, t.prop as u8)) {
                Some(all) if all.len() > 1 => {
                    let same =
                        |x: &&(&Clip, &Track)| x.1.times == t.times && x.1.values == t.values;
                    all.iter().find(same).map(|x| x.0)
                }
                Some(all) => all.first().map(|x| x.0),
                None => bound.get(id).copied(),
            };
            if let Some(c) = own {
                out.push((c, i, t));
            }
        }
    }
    out.sort_by_key(|x| (x.1, x.2.prop as u8));
    out
}

/// The object moves something the camera sees (or is the camera): share of the frame.
fn weight(v: &View, i: usize) -> f32 {
    if v.cam.as_ref().is_some_and(|c| v.idx[&c.id] == i) {
        return 1.0;
    }
    v.carries[i]
}

/// `track` line for values in the IR's units (`tan` = per-second tangents: a cubic track).
fn line(
    v: &View,
    c: &Clip,
    i: usize,
    p: Prop,
    times: &[f32],
    vals: &[Vec<f32>],
    tan: Option<&[Vec<f32>]>,
) -> String {
    let u = |x: f32| {
        if p == Prop::Rot {
            (x as f64).to_degrees()
        } else {
            x as f64
        }
    };
    let f = |a: &[f32]| {
        a.iter()
            .map(|x| kiln_lang::edit::short((u(*x) * 1e4).round() / 1e4))
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut s = format!(
        "track {} {}.{} {}",
        q(&c.name),
        q(&v.s.objects[i].name),
        prop(p),
        if tan.is_some() { "cubic" } else { "linear" }
    );
    for (k, (t, x)) in times.iter().zip(vals).enumerate() {
        let t = kiln_lang::edit::short((*t as f64 * 1e3).round() / 1e3);
        s += &match tan {
            Some(d) => format!(" {t}:{}/{}/{}", f(&d[k]), f(x), f(&d[k])),
            None => format!(" {t}:{}", f(x)),
        };
    }
    s
}

/// Tangents that ease in and out: Catmull-Rom inside, zero at the ends and where the motion turns back; a loop keeps
/// its speed over the seam.
fn ease(times: &[f32], vals: &[Vec<f32>], fps: f32, loops: bool) -> Vec<Vec<f32>> {
    let m = times.len();
    let slope = |a: usize, b: usize, c: usize| {
        (vals[b][c] - vals[a][c]) / ((times[b] - times[a]) / fps).max(1e-6)
    };
    (0..m)
        .map(|k| {
            (0..vals[k].len())
                .map(|c| {
                    let (a, b) = match (k, loops) {
                        (0, true) => (slope(m - 2, m - 1, c), slope(0, 1, c)),
                        (x, true) if x == m - 1 => (slope(m - 2, m - 1, c), slope(0, 1, c)),
                        (0, _) => return 0.0,
                        (x, _) if x == m - 1 => return 0.0,
                        _ => (slope(k - 1, k, c), slope(k, k + 1, c)),
                    };
                    // harmonic mean: no overshoot past a key
                    if a * b <= 0.0 {
                        0.0
                    } else {
                        2.0 * a * b / (a + b)
                    }
                })
                .collect()
        })
        .collect()
}

pub fn linear(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let t = &v.s.timeline;
    let (mut fix, mut names, mut share, mut why) = (vec![], vec![], 0f32, String::new());
    for (c, i, tr) in tracks(v) {
        let k = tr.times.len();
        let ob = &v.s.objects[i];
        // baked and captured motion has a key on almost every frame: it is what it is
        let gap = (tr.times[k - 1] - tr.times[0]) / (k - 1) as f32;
        if tr.interp != Interp::Linear || gap < 3.0 || k > 60 || says(&ob.name, MACHINE) {
            continue;
        }
        let whole = tr.times[0] <= t.start as f32 + 0.5 && tr.times[k - 1] >= t.end as f32 - 1.5;
        let step: Vec<f32> = (1..k)
            .map(|j| {
                dist(tr.prop, key(tr, j), key(tr, j - 1))
                    / (tr.times[j] - tr.times[j - 1]).max(1e-3)
            })
            .collect();
        let top = step.iter().fold(0f32, |a, x| a.max(*x));
        let range = (1..k)
            .map(|j| dist(tr.prop, key(tr, j), key(tr, 0)))
            .fold(0.0, f32::max);
        if range < small(tr.prop) {
            continue;
        }
        // the worst change of velocity at a key, as a share of the top speed
        let mut jerk = if whole {
            0.0
        } else {
            step[0].max(step[k - 2]) / top
        };
        for j in 1..k - 1 {
            let d = |a: usize, b: usize| -> Vec<f32> {
                let dt = (tr.times[b] - tr.times[a]).max(1e-3);
                key(tr, a)
                    .iter()
                    .zip(key(tr, b))
                    .map(|(x, y)| (y - x) / dt)
                    .collect()
            };
            let (a, b) = (d(j - 1, j), d(j, j + 1));
            let diff = a
                .iter()
                .zip(&b)
                .map(|(x, y)| (x - y) * (x - y))
                .sum::<f32>()
                .sqrt();
            let most = a
                .iter()
                .map(|x| x * x)
                .sum::<f32>()
                .sqrt()
                .max(b.iter().map(|x| x * x).sum::<f32>().sqrt());
            if most > 0.1 * top {
                jerk = jerk.max(diff / most.max(1e-9));
            }
        }
        let w = weight(v, i);
        if jerk < 0.5 || w < 0.003 {
            continue;
        }
        let vals: Vec<Vec<f32>> = (0..k).map(|j| key(tr, j).to_vec()).collect();
        let loops =
            whole && k > 2 && dist(tr.prop, key(tr, 0), key(tr, k - 1)) < small(tr.prop) * 0.1;
        // neighbours on the same side of the quaternion sphere
        let vals = if tr.prop == Prop::Quat {
            same_side(vals)
        } else {
            vals
        };
        let tan = ease(&tr.times, &vals, t.fps, loops);
        fix.push(line(v, c, i, tr.prop, &tr.times, &vals, Some(&tan)));
        if !names.contains(&ob.name) {
            names.push(ob.name.clone());
        }
        share = share.max(w);
        if why.is_empty() {
            why = format!(
                "speed changes {} in one frame at linear keys",
                pct(jerk.min(2.0))
            );
        }
        if fix.len() >= 24 {
            break;
        }
    }
    if !fix.is_empty() {
        cx.hit(r, share * 2.0, names, why, fix);
    }
}

fn same_side(mut v: Vec<Vec<f32>>) -> Vec<Vec<f32>> {
    for i in 1..v.len() {
        if v[i].iter().zip(&v[i - 1]).map(|(a, b)| a * b).sum::<f32>() < 0.0 {
            v[i].iter_mut().for_each(|x| *x = -*x);
        }
    }
    v
}

/// yt_models: the tip of a tail follows its root one to three frames later.
pub fn in_sync(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let tl = &v.s.timeline;
    let nf = (tl.end - tl.start).clamp(0, 240) as usize;
    if nf < 8 {
        return;
    }
    let all = tracks(v);
    // angular speed per frame, normalised, of every turning object
    let mut speed: HashMap<usize, (Vec<f32>, &Clip, &Track)> = HashMap::new();
    for (c, i, t) in all
        .iter()
        .filter(|x| matches!(x.2.prop, Prop::Rot | Prop::Quat))
        .take(400)
    {
        let p: Vec<Vec<f32>> = (0..=nf)
            .map(|f| kiln_io::extras::sample(t, tl.start as f32 + f as f32))
            .collect();
        let s: Vec<f32> = p.windows(2).map(|w| dist(t.prop, &w[0], &w[1])).collect();
        let m = s.iter().sum::<f32>() / s.len() as f32;
        let sd = (s.iter().map(|x| (x - m) * (x - m)).sum::<f32>()).sqrt();
        // constant speed has no rhythm to share
        if m * nf as f32 > 0.05 && sd / (m * (nf as f32).sqrt()) > 0.1 {
            speed.insert(*i, (s.iter().map(|x| (x - m) / sd).collect(), c, t));
        }
    }
    let same = |a: usize, b: usize| {
        speed[&a]
            .0
            .iter()
            .zip(&speed[&b].0)
            .map(|(x, y)| x * y)
            .sum::<f32>()
            > 0.995
    };
    let up = |i: usize| {
        v.s.objects[i]
            .parent
            .and_then(|p| v.idx.get(&p))
            .copied()
            .filter(|p| speed.contains_key(p) && same(i, *p))
    };
    let mut best: Vec<usize> = vec![];
    let mut keys: Vec<usize> = speed.keys().copied().collect();
    keys.sort_unstable();
    for i in keys {
        let mut ch = vec![i];
        while let Some(p) = up(*ch.last().expect("not empty")) {
            if ch.len() > 64 {
                break;
            }
            ch.push(p);
        }
        if ch.len() > best.len() && !ch.iter().any(|&k| says(&v.s.objects[k].name, MACHINE)) {
            best = ch;
        }
    }
    if best.len() < 3 {
        return;
    }
    best.reverse();
    let w = weight(v, best[0]);
    if w < 0.003 {
        return;
    }
    let lag = (tl.fps / 15.0).round().clamp(1.0, 4.0);
    let fix = best
        .iter()
        .enumerate()
        .skip(1)
        .take(16)
        .map(|(k, i)| {
            let (_, c, t) = &speed[i];
            shifted(v, c, *i, t, k as f32 * lag)
        })
        .collect();
    let names = best.iter().map(|i| v.s.objects[*i].name.clone()).collect();
    cx.hit(
        r,
        0.3 + w * 2.0,
        names,
        format!("{} chained parts turn at the same moment", best.len()),
        fix,
    );
}

/// The track `d` frames later; a loop stays a loop.
fn shifted(v: &View, c: &Clip, i: usize, t: &Track, d: f32) -> String {
    let k = t.times.len();
    let (a, b) = (t.times[0], t.times[k - 1]);
    let len = b - a;
    // one wave in the middle of a shot ends where it began, and is no loop
    let tl = &v.s.timeline;
    let whole = a <= tl.start as f32 + 0.5 && b >= tl.end as f32 - 1.5;
    // nor is a wave between two rests
    let goes = |i: usize, j: usize| dist(t.prop, key(t, i), key(t, j)) > small(t.prop);
    let whole = whole && goes(0, 1) && goes(k - 2, k - 1);
    let loops = whole && dist(t.prop, key(t, 0), key(t, k - 1)) < 0.01 && len > d;
    let at = |x: f32| kiln_io::extras::sample(t, x);
    let (times, vals): (Vec<f32>, Vec<Vec<f32>>) = if loops {
        let mut p: Vec<(f32, Vec<f32>)> = (0..k - 1)
            .map(|j| (a + (t.times[j] - a + d).rem_euclid(len), key(t, j).to_vec()))
            .filter(|x| x.0 > a + 0.01 && x.0 < b - 0.01)
            .collect();
        let edge = at(b - d);
        p.push((a, edge.clone()));
        p.push((b, edge));
        p.sort_by(|x, y| x.0.total_cmp(&y.0));
        p.into_iter().unzip()
    } else {
        // the last key stays in the film: the thing comes to rest in it
        let end = tl.end as f32;
        let fit = match b <= end && b + d > end && a + d < end {
            true => (end - a - d) / len,
            false => 1.0,
        };
        (
            t.times.iter().map(|x| a + d + (x - a) * fit).collect(),
            (0..k).map(|j| key(t, j).to_vec()).collect(),
        )
    };
    let vals = if t.prop == Prop::Quat {
        same_side(vals)
    } else {
        vals
    };
    let tan = (t.interp == Interp::Cubic).then(|| ease(&times, &vals, v.s.timeline.fps, loops));
    line(v, c, i, t.prop, &times, &vals, tan.as_deref())
}

/// A key far off the path between its neighbours: out and back within a few frames.
pub fn jump(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (mut fix, mut names, mut why, mut share) = (vec![], vec![], String::new(), 0f32);
    for (c, i, t) in tracks(v) {
        let k = t.times.len();
        if t.interp == Interp::Step || k < 5 {
            continue;
        }
        let step: Vec<f32> = (1..k)
            .map(|j| {
                dist(t.prop, key(t, j), key(t, j - 1)) / (t.times[j] - t.times[j - 1]).max(1e-3)
            })
            .collect();
        let mut s = step.clone();
        s.sort_by(f32::total_cmp);
        let med = s[s.len() / 2];
        // a glitch sits on the path of something that moves, keyed as densely as the rest. Out and back from rest, or
        // on keys set closer for it, is a blink, a blow, a button
        let mut gaps: Vec<f32> = t.times.windows(2).map(|w| w[1] - w[0]).collect();
        gaps.sort_by(f32::total_cmp);
        let gap = gaps[gaps.len() / 2];
        let rests = med * (t.times[k - 1] - t.times[0]) < 3.0 * small(t.prop);
        let baked = k >= 12 && gaps[gaps.len() - 1] <= 2.0;
        if rests && !baked {
            continue;
        }
        let off = |j: usize| {
            let across = dist(t.prop, key(t, j - 1), key(t, j + 1));
            let (a, b) = (
                dist(t.prop, key(t, j - 1), key(t, j)),
                dist(t.prop, key(t, j), key(t, j + 1)),
            );
            t.times[j + 1] - t.times[j - 1] <= 6.0
                && t.times[j + 1] - t.times[j - 1] >= 1.5 * gap
                && step[j - 1].min(step[j]) > 8.0 * med.max(1e-5)
                && a.min(b) > 4.0 * across.max(small(t.prop))
        };
        let bad: Vec<usize> = (1..k - 1).filter(|j| off(*j)).collect();
        // out of a rest one single key can be a slip; what takes two is a thing that happens
        let still = |j: usize| dist(t.prop, key(t, j), key(t, j + 1)) <= small(t.prop);
        let slip = |j: usize| bad.len() == 1 && j > 1 && j + 2 < k && still(j - 2) && still(j + 1);
        let Some(&j) = bad.first().filter(|j| !rests || slip(**j)) else {
            continue;
        };
        let w = weight(v, i);
        if w < 0.003 {
            continue;
        }
        let keep: Vec<usize> = (0..k).filter(|x| *x != j).collect();
        let times: Vec<f32> = keep.iter().map(|x| t.times[*x]).collect();
        let vals: Vec<Vec<f32>> = keep.iter().map(|x| key(t, *x).to_vec()).collect();
        let tan = (t.interp == Interp::Cubic).then(|| ease(&times, &vals, v.s.timeline.fps, false));
        fix.push(line(v, c, i, t.prop, &times, &vals, tan.as_deref()));
        if why.is_empty() {
            why = format!(
                "jumps at f{}, {}x its usual speed, and back",
                n(t.times[j]),
                degs(step[j] / med.max(1e-3))
            );
        }
        names.push(v.s.objects[i].name.clone());
        share = share.max(w);
        if fix.len() >= 8 {
            break;
        }
    }
    if !fix.is_empty() {
        cx.hit(r, 0.5 + share, names, why, fix);
    }
}

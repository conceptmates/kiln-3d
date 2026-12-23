//! Motion of one skeleton on another: bones are matched by their names, and each turns in the world as the one it
//! follows does. Different rest poses (arms out, arms down), sizes, facings and bone axes are taken out.
use crate::model::*;
use crate::{err, Error};
use std::collections::BTreeMap;

type D3 = [f64; 3];
type Q = [f64; 4];

pub fn qmul(a: Q, b: Q) -> Q {
    let ([x, y, z, w], [bx, by, bz, bw]) = (a, b);
    [
        w * bx + x * bw + y * bz - z * by,
        w * by - x * bz + y * bw + z * bx,
        w * bz + x * by - y * bx + z * bw,
        w * bw - x * bx - y * by - z * bz,
    ]
}
pub fn inv(q: Q) -> Q {
    [-q[0], -q[1], -q[2], q[3]]
}
pub fn turn(q: Q, v: D3) -> D3 {
    let r = qmul(qmul(q, [v[0], v[1], v[2], 0.0]), inv(q));
    [r[0], r[1], r[2]]
}
fn norm(q: Q) -> Q {
    let l = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    if l > 1e-12 {
        q.map(|x| x / l)
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}
fn sub(a: D3, b: D3) -> D3 {
    std::array::from_fn(|i| a[i] - b[i])
}
fn cross(a: D3, b: D3) -> D3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: D3, b: D3) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}
/// The shortest turn from `a` to `b`.
fn between(a: D3, b: D3) -> Q {
    let l = (dot(a, a) * dot(b, b)).sqrt();
    if l < 1e-12 || dot(a, b) < -0.9999 * l {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let c = cross(a, b);
    norm([c[0], c[1], c[2], l + dot(a, b)])
}
fn slerp(a: Q, b: Q, t: f64) -> Q {
    let d: f64 = (0..4).map(|i| a[i] * b[i]).sum();
    let b = if d < 0.0 { b.map(|x| -x) } else { b };
    let d = d.abs().min(1.0);
    if d > 0.9995 {
        return norm(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t));
    }
    let o = d.acos();
    let (p, q) = (((1.0 - t) * o).sin() / o.sin(), (t * o).sin() / o.sin());
    std::array::from_fn(|i| a[i] * p + b[i] * q)
}

/// Bones that are matched, with their side (`l`, `r`, or a space).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bone {
    Hips,
    /// The n-th from the hips up.
    Spine(u8),
    Neck,
    Head,
    Shoulder,
    UpperArm,
    ForeArm,
    Hand,
    Thigh,
    Shin,
    Foot,
    Toe,
}

/// What a joint's name says: `mixamorig:LeftForeArm`, `forearm.L`, `Bip01 L Forearm`, `lForeArm`.
pub fn bone(name: &str) -> Option<(Bone, char)> {
    let n = name.rsplit(':').next().unwrap_or(name);
    // words: at case changes, digits off, everything else a gap
    let mut words: Vec<String> = vec![];
    let mut last = ' ';
    for c in n.chars() {
        if c.is_alphabetic() {
            if !last.is_alphabetic() || (c.is_uppercase() && last.is_lowercase()) {
                words.push(String::new());
            }
            words.last_mut()?.extend(c.to_lowercase());
        }
        last = c;
    }
    // CMU's `LHipJoint` sits between the hips and the thigh
    if words.concat().ends_with("hipjoint") {
        return None;
    }
    let mut side = ' ';
    let mut w = String::new();
    for x in &words {
        match x.as_str() {
            "l" | "left" => side = 'l',
            "r" | "right" => side = 'r',
            "mixamorig" | "bip" | "def" | "cc" | "base" | "bone" | "jnt" | "joint" | "j" | "org" | "bind" | "b" => {}
            x => w += x,
        }
    }
    // `leftarm`, `rfoot`, `LHand` written as one word
    if side == ' ' {
        for (p, s) in [("left", 'l'), ("right", 'r'), ("l", 'l'), ("r", 'r')] {
            if let Some(r) = w.strip_prefix(p).filter(|r| part(r, s).is_some()) {
                (side, w) = (s, r.to_string());
                break;
            }
        }
    }
    part(&w, side).map(|b| (b, side))
}

fn part(w: &str, side: char) -> Option<Bone> {
    let paired = side != ' ';
    Some(match w {
        "hips" | "pelvis" | "hip" if !paired => Bone::Hips,
        "spine" | "chest" | "upperchest" | "lowerback" | "torso" | "abdomen" | "spinelower" | "spineupper" | "waist" if !paired => Bone::Spine(0),
        "neck" if !paired => Bone::Neck,
        "head" if !paired => Bone::Head,
        "shoulder" | "clavicle" | "collar" | "collarbone" if paired => Bone::Shoulder,
        "upperarm" | "arm" | "uparm" | "shldr" if paired => Bone::UpperArm,
        "forearm" | "lowerarm" | "lowarm" | "elbow" if paired => Bone::ForeArm,
        "hand" | "wrist" if paired => Bone::Hand,
        "upleg" | "upperleg" | "thigh" | "hip" if paired => Bone::Thigh,
        "leg" | "lowerleg" | "lowleg" | "shin" | "calf" | "knee" if paired => Bone::Shin,
        "foot" | "ankle" if paired => Bone::Foot,
        "toe" | "toebase" | "toes" | "ball" if paired => Bone::Toe,
        _ => return None,
    })
}

type Found = BTreeMap<(Bone, char), usize>;

/// Bone -> node of a skeleton.
fn bones(m: &Model) -> Found {
    let mut out = Found::new();
    let mut spine = vec![];
    for (i, n) in m.nodes.iter().enumerate() {
        match bone(&n.name) {
            Some((Bone::Spine(_), _)) => spine.push(i),
            Some(b) => {
                out.entry(b).or_insert(i);
            }
            None => {}
        }
    }
    let depth = |mut i: usize| {
        let mut d = 0;
        while let Some(p) = m.nodes[i].parent.filter(|_| d < 10_000) {
            (i, d) = (p, d + 1);
        }
        d
    };
    spine.sort_by_key(|i| depth(*i));
    for (k, i) in spine.into_iter().take(32).enumerate() {
        out.insert((Bone::Spine(k as u8), ' '), i);
    }
    // old BVH files: the shoulder is the upper arm, the collar the shoulder
    for s in ['l', 'r'] {
        if !out.contains_key(&(Bone::UpperArm, s)) {
            if let Some(i) = out.remove(&(Bone::Shoulder, s)) {
                out.insert((Bone::UpperArm, s), i);
            }
        }
    }
    out
}

/// World rotation, position and size of every node, from local ones; parents may come after their children.
struct World {
    r: Vec<Q>,
    p: Vec<D3>,
    s: Vec<f64>,
}

fn order(m: &Model) -> Vec<usize> {
    let mut out = vec![];
    let mut kids: Vec<Vec<usize>> = vec![vec![]; m.nodes.len()];
    for (i, n) in m.nodes.iter().enumerate() {
        match n.parent {
            Some(p) => kids[p].push(i),
            None => out.push(i),
        }
    }
    let mut k = 0;
    while k < out.len() {
        out.extend(kids[out[k]].iter().copied());
        k += 1;
    }
    out
}

fn world(m: &Model, order: &[usize], r: &[Q], t: &[D3]) -> World {
    let n = m.nodes.len();
    let mut w = World { r: vec![[0.0, 0.0, 0.0, 1.0]; n], p: vec![[0.0; 3]; n], s: vec![1.0; n] };
    for &i in order {
        let (pr, pp, ps) = m.nodes[i].parent.map_or(([0.0, 0.0, 0.0, 1.0], [0.0; 3], 1.0), |p| (w.r[p], w.p[p], w.s[p]));
        let o = turn(pr, t[i].map(|x| x * ps));
        w.r[i] = norm(qmul(pr, r[i]));
        w.p[i] = std::array::from_fn(|k| pp[k] + o[k]);
        let s = m.nodes[i].s.map(|x| f64::from(x).abs());
        w.s[i] = ps * (s[0] * s[1] * s[2]).cbrt();
    }
    w
}

fn rest(m: &Model) -> (Vec<Q>, Vec<D3>) {
    (
        m.nodes.iter().map(|n| norm(n.r.map(f64::from))).collect(),
        m.nodes.iter().map(|n| n.t.map(f64::from)).collect(),
    )
}

/// Axes of a standing body: a turn that takes X to its left, Y to up and Z to the front.
fn facing(b: &Found, w: &World) -> Q {
    let at = |k: Bone, s: char| b.get(&(k, s)).map(|i| w.p[*i]);
    let pair = [Bone::Thigh, Bone::UpperArm, Bone::Shoulder].into_iter().find_map(|k| Some(sub(at(k, 'l')?, at(k, 'r')?)));
    let Some(l) = pair else { return [0.0, 0.0, 0.0, 1.0] };
    // the bodies stand on the ground: only the heading differs
    let a = (-l[2]).atan2(l[0]);
    [0.0, (a / 2.0).sin(), 0.0, (a / 2.0).cos()]
}

/// The mapped bone further out, which gives this one its direction.
fn outer(b: Bone) -> Option<Bone> {
    Some(match b {
        Bone::UpperArm => Bone::ForeArm,
        Bone::ForeArm => Bone::Hand,
        Bone::Thigh => Bone::Shin,
        Bone::Shin => Bone::Foot,
        Bone::Foot => Bone::Toe,
        _ => return None,
    })
}

/// Clip `clip` of `src` on the skeleton of `tgt`: a clip for `tgt`'s nodes, and how many bones follow.
pub fn retarget(src: &Model, clip: &Clip, tgt: &Model, fps: f64) -> Result<(Clip, usize), Error> {
    let (sb, tb) = (bones(src), bones(tgt));
    let (Some(&sh), Some(&th)) = (sb.get(&(Bone::Hips, ' ')), tb.get(&(Bone::Hips, ' '))) else {
        let who = if sb.contains_key(&(Bone::Hips, ' ')) { "the rig" } else { "the motion file" };
        return err(format!("{who} has no hips bone (names like Hips, LeftArm, spine.001 or upper_arm.L are matched)"));
    };
    let (so, to) = (order(src), order(tgt));
    let ((sr, st), (tr, tt)) = (rest(src), rest(tgt));
    let (s0, t0) = (world(src, &so, &sr, &st), world(tgt, &to, &tr, &tt));
    let h = norm(qmul(facing(&tb, &t0), inv(facing(&sb, &s0))));
    let spine = |b: &Found| b.keys().filter(|k| matches!(k.0, Bone::Spine(_))).count();
    let (sn, tn) = (spine(&sb), spine(&tb));
    // target node -> (source node, turn of its rest direction onto the source's)
    let mut follow: Vec<Option<(usize, Q)>> = vec![None; tgt.nodes.len()];
    for (&(b, side), &t) in &tb {
        let from = match b {
            Bone::Spine(i) if sn > 0 => {
                let k = if tn > 1 { (f64::from(i) * (sn - 1) as f64 / (tn - 1) as f64).round() as u8 } else { (sn / 2) as u8 };
                sb.get(&(Bone::Spine(k), ' '))
            }
            b => sb.get(&(b, side)),
        };
        let Some(&s) = from else { continue };
        let dir = |b: &Found, w: &World, i: usize| {
            let o = outer(tb_key(b, i)?)?;
            b.get(&(o, side)).map(|k| sub(w.p[*k], w.p[i]))
        };
        let a = match (dir(&tb, &t0, t), dir(&sb, &s0, s)) {
            (Some(a), Some(b)) => between(a, turn(h, b)),
            _ => [0.0, 0.0, 0.0, 1.0],
        };
        follow[t] = Some((s, a));
    }
    // a hand goes on where its arm points
    for (end, arm) in [(Bone::Hand, Bone::ForeArm)] {
        for s in ['l', 'r'] {
            if let (Some(&e), Some(&a)) = (tb.get(&(end, s)), tb.get(&(arm, s))) {
                if let (Some((n, _)), Some((_, q))) = (follow[e], follow[a]) {
                    follow[e] = Some((n, q));
                }
            }
        }
    }
    let n = follow.iter().flatten().count();
    if n < 3 {
        return err(format!("only {n} bones match by name"));
    }
    let tracks = |i: usize| clip.tracks.iter().filter(move |t| t.0 == i).map(|t| &t.1);
    let end = clip
        .tracks
        .iter()
        .filter_map(|t| match &t.1 {
            Keys::Move(v) | Keys::Scale(v) => v.last().map(|k| k.0),
            Keys::Turn(v) => v.last().map(|k| k.0),
            Keys::Shape(_) => None,
        })
        .fold(0.0, f32::max);
    let frames = (f64::from(end) * fps).round() as usize + 1;
    if frames > 200_000 {
        return err("the motion is too long");
    }
    // both bodies are measured by the bones they share: hips down to the lowest one
    let (mine, its): (Vec<usize>, Vec<usize>) = follow.iter().enumerate().filter_map(|(t, f)| Some((t, f.as_ref()?.0))).unzip();
    let low = |w: &World, ids: &[usize]| ids.iter().map(|i| w.p[*i][1]).fold(f64::INFINITY, f64::min);
    // the source at each frame
    let at: Vec<World> = (0..frames)
        .map(|f| {
            let t = (f as f64 / fps) as f32;
            let (mut r, mut p) = (sr.clone(), st.clone());
            for i in 0..src.nodes.len() {
                for k in tracks(i) {
                    match k {
                        Keys::Turn(v) if !v.is_empty() => r[i] = pick(v, t, |a, b, x| slerp(norm(a.map(f64::from)), norm(b.map(f64::from)), x)),
                        Keys::Move(v) if !v.is_empty() => {
                            p[i] = pick(v, t, |a, b, x| std::array::from_fn(|i| f64::from(a[i]) + f64::from(b[i] - a[i]) * x))
                        }
                        _ => {}
                    }
                }
            }
            world(src, &so, &r, &p)
        })
        .collect();
    let floor = at.iter().map(|w| low(w, &its)).fold(f64::INFINITY, f64::min);
    let (its_leg, leg) = (s0.p[sh][1] - low(&s0, &its), t0.p[th][1] - low(&t0, &mine));
    let size = if its_leg > 1e-6 && leg > 1e-6 { leg / its_leg } else { 1.0 };
    let (from, tfloor) = (at[0].p[sh], low(&t0, &mine));
    let mut turns: Vec<Vec<(f32, Quat)>> = vec![vec![]; tgt.nodes.len()];
    let mut moves = vec![];
    for (f, w) in at.iter().enumerate() {
        let time = (f as f64 / fps) as f32;
        let (mut r, mut p) = (tr.clone(), tt.clone());
        let mut now = World { r: t0.r.clone(), p: t0.p.clone(), s: t0.s.clone() };
        for &i in &to {
            let parent = tgt.nodes[i].parent.map_or([0.0, 0.0, 0.0, 1.0], |p| now.r[p]);
            if let Some((s, a)) = follow[i] {
                // how far the source bone has turned from its rest, seen from the target's side
                let d = qmul(qmul(h, qmul(w.r[s], inv(s0.r[s]))), inv(h));
                r[i] = norm(qmul(inv(parent), qmul(d, qmul(a, t0.r[i]))));
                let q = r[i].map(|x| x as f32);
                let q = match turns[i].last() {
                    Some(l) if (0..4).map(|k| l.1[k] * q[k]).sum::<f32>() < 0.0 => q.map(|x| -x),
                    _ => q,
                };
                turns[i].push((time, q));
            }
            now.r[i] = norm(qmul(parent, r[i]));
            if i == th {
                let step = turn(h, [w.p[sh][0] - from[0], 0.0, w.p[sh][2] - from[2]]);
                let to = [
                    t0.p[th][0] + step[0] * size,
                    tfloor + (w.p[sh][1] - floor) * size,
                    t0.p[th][2] + step[2] * size,
                ];
                let (pr, pp, ps) = tgt.nodes[i].parent.map_or(([0.0, 0.0, 0.0, 1.0], [0.0; 3], 1.0), |p| (now.r[p], now.p[p], now.s[p]));
                p[i] = turn(inv(pr), sub(to, pp)).map(|x| x / ps.max(1e-9));
                moves.push((time, p[i].map(|x| x as f32)));
            }
        }
    }
    let mut out = Clip { name: clip.name.clone(), tracks: vec![(th, Keys::Move(moves))] };
    out.tracks.extend(turns.into_iter().enumerate().filter(|t| !t.1.is_empty()).map(|(i, k)| (i, Keys::Turn(k))));
    Ok((out, n))
}

fn tb_key(b: &Found, i: usize) -> Option<Bone> {
    b.iter().find(|k| *k.1 == i).map(|k| k.0 .0)
}

fn pick<T: Copy, R>(v: &[(f32, T)], t: f32, mix: impl Fn(T, T, f64) -> R) -> R {
    let i = v.partition_point(|k| k.0 <= t);
    let (a, b) = (v[i.saturating_sub(1)], v[i.min(v.len() - 1)]);
    let x = if b.0 > a.0 { ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0) } else { 0.0 };
    mix(a.1, b.1, f64::from(x))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for (n, want) in [
            ("mixamorig:LeftForeArm", Some((Bone::ForeArm, 'l'))),
            ("upper_arm.R", Some((Bone::UpperArm, 'r'))),
            ("Bip01 L Thigh", Some((Bone::Thigh, 'l'))),
            ("spine.003", Some((Bone::Spine(0), ' '))),
            ("lShldr", Some((Bone::UpperArm, 'l'))),
            ("rightFoot", Some((Bone::Foot, 'r'))),
            ("RightToeBase", Some((Bone::Toe, 'r'))),
            ("LHipJoint", None),
            ("LeftHandIndex1", None),
            ("Head", Some((Bone::Head, ' '))),
            ("leg_l", Some((Bone::Shin, 'l'))),
        ] {
            assert_eq!(bone(n), want, "{n}");
        }
    }

    fn body(arm: D3, turned: Q) -> Model {
        let mut m = Model::default();
        let mut add = |n: &str, p: Option<usize>, t: D3| {
            let mut x = Node::new(n);
            (x.parent, x.t) = (p, t.map(|v| v as f32));
            m.nodes.push(x);
            m.nodes.len() - 1
        };
        let root = add("root", None, [0.0; 3]);
        let hips = add("Hips", Some(root), [0.0, 1.0, 0.0]);
        for (s, x) in [("Left", 1.0), ("Right", -1.0)] {
            let a = add(&format!("{s}Arm"), Some(hips), [0.2 * x, 0.5, 0.0]);
            let f = add(&format!("{s}ForeArm"), Some(a), [arm[0] * x, arm[1], arm[2]]);
            add(&format!("{s}Hand"), Some(f), [arm[0] * x, arm[1], arm[2]]);
            add(&format!("{s}UpLeg"), Some(hips), [0.1 * x, -1.0, 0.0]);
        }
        m.nodes[root].r = turned.map(|v| v as f32);
        m
    }

    #[test]
    fn arms_point_where_the_actor_points() {
        // the actor rests with arms out, the rig with arms down and seen from behind
        let mut a = body([0.3, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
        let q = std::f64::consts::FRAC_PI_4;
        // left arm up: a quarter turn about Z; and a step of 1 m to the front
        a.clips.push(Clip {
            name: "wave".into(),
            tracks: vec![
                (2, Keys::Turn(vec![(0.0, [0.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, q.sin() as f32, q.cos() as f32])])),
                (1, Keys::Move(vec![(0.0, [0.0, 1.0, 0.0]), (1.0, [0.0, 1.0, 1.0])])),
            ],
        });
        let mut b = body([0.0, -0.3, 0.0], [0.0, 1.0, 0.0, 0.0]);
        let (c, n) = retarget(&a, &a.clips[0], &b, 10.0).unwrap();
        assert_eq!(n, 9);
        for (i, k) in &c.tracks {
            match k {
                Keys::Turn(v) => b.nodes[*i].r = v.last().unwrap().1,
                Keys::Move(v) => b.nodes[*i].t = v.last().unwrap().1,
                _ => {}
            }
        }
        let p = |i: usize| -> D3 {
            let w = b.world(i);
            [w[0][3], w[1][3], w[2][3]]
        };
        let (up, side) = (sub(p(4), p(2)), sub(p(8), p(6)));
        assert!((up[1] - 0.6).abs() < 1e-5 && up[0].abs() < 1e-5, "left arm up: {up:?}");
        // the rig faces the other way, so its right arm goes to +x
        assert!((side[0] - 0.6).abs() < 1e-5, "right arm out: {side:?}");
        assert!((p(1)[2] + 1.0).abs() < 1e-5, "a step to its own front: {:?}", p(1));
    }
}

//! Native answers to the scene reads agents made with bpy `run` calls. In agent test v8, 11 of
//! 13 `run` calls were reads `inspect` could not answer:
//! - keys per clip and object (`what=keys`);
//! - local, world and pose rotation per frame, with the rotation mode (`what=rot`);
//! - skin joint heads and tails per frame (`what=joints`);
//! - mesh counts, dimensions and the distinct planes of its vertices (`what=mesh`);
//! - line art and outline settings (`what=lineart`).
//!
//! Images are in [`crate::texinfo`].

use crate::text::quote;
use kiln_ir::math::{self, Mat4, Quat};
use kiln_ir::{Id, Interp, MeshSrc, ObjKind, Prop, Scene, Track};
use kiln_oracle::report::num;
use kiln_oracle::{Anim, Geo};
use std::collections::{HashMap, HashSet};

/// One clip's tracks, loaded on their own so each object can name the clip that moves it.
pub struct ClipTracks {
    pub name: String,
    /// `file.glb#anim:Name` or `inline`.
    pub src: String,
    pub tracks: Result<Vec<Track>, String>,
}

/// Every clip's tracks (`assets`: the project's glb cache).
pub fn load_clips(s: &Scene, assets: &mut kiln_io::glb::Assets) -> Vec<ClipTracks> {
    s.clips
        .iter()
        .map(|c| ClipTracks {
            name: c.name.clone(),
            src: c
                .src
                .as_ref()
                .map(|r| format!("{}#{}", r.file, r.frag))
                .unwrap_or_else(|| "inline".into()),
            tracks: kiln_io::load::clip_tracks(s, c, assets)
                .map(|t| t.0)
                .map_err(|e| e.to_string()),
        })
        .collect()
}

/// Numbers joined by commas, `-0` printed as `0`.
///
/// ```
/// assert_eq!(kiln_mcp::probe::nums(&[-0.0001, 1.25, 2.0], 1), "0,1.2,2");
/// ```
pub fn nums(p: &[f64], dp: usize) -> String {
    p.iter()
        .map(|x| {
            let s = num(*x, dp);
            if s == "-0" {
                "0".to_string()
            } else {
                s
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn deg(e: [f64; 3]) -> [f64; 3] {
    e.map(f64::to_degrees)
}

/// XYZ Euler degrees of a rotation; at y = ±90° (gimbal lock) the form with z = 0, as Blender
/// shows it, not an equal 180,90,180.
fn qdeg(q: Quat) -> [f64; 3] {
    let m = math::quat_to_mat3(math::quat_normalize(q));
    let cy = (m[0][0] * m[0][0] + m[1][0] * m[1][0]).sqrt();
    if cy < 1e-5 {
        return deg([(-m[1][2]).atan2(m[1][1]), (-m[2][0]).atan2(cy), 0.0]);
    }
    deg(math::mat3_to_euler(&m))
}

fn qinv(q: Quat) -> Quat {
    [-q[0], -q[1], -q[2], q[3]]
}

/// Blender's order: w,x,y,z.
fn qwxyz(q: Quat) -> String {
    nums(&[q[3], q[0], q[1], q[2]], 3)
}

fn frame(f: f32) -> String {
    num(f as f64, 1)
}

fn prop_word(p: Prop) -> &'static str {
    match p {
        Prop::Rot => "rot°",
        Prop::Quat => "quat (as rot°)",
        _ => p.key(),
    }
}

/// A track's value at `f` as text: rotations in XYZ euler degrees.
fn value(t: &Track, f: f32) -> String {
    let x: Vec<f64> = kiln_io::extras::sample(t, f)
        .iter()
        .map(|v| *v as f64)
        .collect();
    match t.prop {
        Prop::Rot if x.len() >= 3 => nums(&deg([x[0], x[1], x[2]]), 1),
        Prop::Quat if x.len() >= 4 => nums(&qdeg([x[0], x[1], x[2], x[3]]), 1),
        _ => nums(&x, 3),
    }
}

fn track_quat(t: &Track, f: f32) -> Option<Quat> {
    let x = kiln_io::extras::sample(t, f);
    match t.prop {
        Prop::Rot if x.len() >= 3 => {
            Some(math::euler_to_quat([x[0] as f64, x[1] as f64, x[2] as f64]))
        }
        Prop::Quat if x.len() >= 4 => Some(math::quat_normalize([
            x[0] as f64,
            x[1] as f64,
            x[2] as f64,
            x[3] as f64,
        ])),
        _ => None,
    }
}

/// `+z`, `-x`, or the unit vector when it is not along an axis.
fn axis_word(a: [f64; 3]) -> String {
    for (i, n) in ["x", "y", "z"].iter().enumerate() {
        if a[i].abs() > 0.985 {
            return format!("{}{n}", if a[i] < 0.0 { "-" } else { "+" });
        }
    }
    nums(&a, 2)
}

/// How a rotation track moves, sampled every frame over its keys: a steady spin (angle and
/// axis in the parent's axes) or a swing (largest angle from the first key).
fn turn(t: &Track) -> Option<String> {
    let (t0, t1) = (*t.times.first()?, *t.times.last()?);
    let first = track_quat(t, t0)?;
    let (mut prev, mut total, mut acc, mut most) = (first, 0.0f64, [0.0f64; 3], 0.0f64);
    let steps = ((t1 - t0).ceil() as usize).clamp(1, 4000);
    for i in 1..=steps {
        let f = t0 + (t1 - t0) * i as f32 / steps as f32;
        let q = track_quat(t, f)?;
        let mut dq = math::quat_mul(q, qinv(prev));
        if dq[3] < 0.0 {
            dq = dq.map(|x| -x);
        }
        let ang = 2.0 * dq[3].min(1.0).acos();
        let s = (ang / 2.0).sin();
        if s > 1e-9 {
            for k in 0..3 {
                acc[k] += dq[k] / s * ang;
            }
        }
        total += ang;
        let dot = (0..4).map(|k| first[k] * q[k]).sum::<f64>().abs().min(1.0);
        most = most.max(2.0 * dot.acos());
        prev = q;
    }
    if total.to_degrees() < 0.5 {
        return Some("still".into());
    }
    let net = (acc[0] * acc[0] + acc[1] * acc[1] + acc[2] * acc[2]).sqrt();
    Some(if net > 0.9 * total && total.to_degrees() > 30.0 {
        format!(
            "spins {}° about {}",
            num(total.to_degrees(), 0),
            axis_word(acc.map(|x| x / net))
        )
    } else {
        format!(
            "swings up to {}° from f{}",
            num(most.to_degrees(), 0),
            frame(t0)
        )
    })
}

/// One track: prop, key count, range, interpolation, values at up to 5 keys, and how a rotation
/// turns.
///
/// ```
/// use kiln_ir::*;
/// let t = Track { target: Id(1), prop: Prop::Pos, interp: Interp::Linear, times: vec![0.0, 10.0], values: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.5] };
/// assert_eq!(kiln_mcp::probe::track_text(&t), "pos 2 keys f0..10 linear: f0 0,0,0 f10 1,0,0.5");
/// ```
pub fn track_text(t: &Track) -> String {
    let n = t.times.len();
    let Some((t0, t1)) = t.times.first().zip(t.times.last()) else {
        return format!("{} no keys", prop_word(t.prop));
    };
    let baked = n > 2 && t.times.windows(2).all(|w| (w[1] - w[0] - 1.0).abs() < 1e-3);
    let interp = match t.interp {
        Interp::Step => "step",
        Interp::Linear => "linear",
        Interp::Cubic => "cubic",
    };
    let picks: Vec<usize> = if n <= 6 {
        (0..n).collect()
    } else {
        let mut v: Vec<usize> = (0..5).map(|i| i * (n - 1) / 4).collect();
        v.dedup();
        v
    };
    let mut s = format!(
        "{} {n} key{} f{}..{} {interp}{}: {}",
        prop_word(t.prop),
        if n == 1 { "" } else { "s" },
        frame(*t0),
        frame(*t1),
        if baked { " (every frame)" } else { "" },
        picks
            .iter()
            .map(|i| format!("f{} {}", frame(t.times[*i]), value(t, t.times[*i])))
            .collect::<Vec<_>>()
            .join(" ")
    );
    if matches!(t.prop, Prop::Rot | Prop::Quat) && n > 1 {
        if let Some(w) = turn(t) {
            s += "; ";
            s += &w;
        }
    }
    s
}

/// `what=keys`: the clips, then one line per animated object (or `ids`) with the clip(s) that
/// move it and each track; key values when `ids` are given or few objects move.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nobj A\nclip c\ntrack c A.pos linear 0:0,0,0 10:1,0,0\n").unwrap();
/// let c = kiln_mcp::probe::load_clips(&s, &mut kiln_io::glb::Assets::new("."));
/// let t = kiln_mcp::probe::keys(&s, &c, None);
/// assert_eq!(t, "clip c (inline): 1 object (A) f0..10, 1 track\nA [c] pos 2 keys f0..10 linear: f0 0,0,0 f10 1,0,0");
/// ```
pub fn keys(s: &Scene, clips: &[ClipTracks], ids: Option<&[Id]>) -> String {
    let mut out = vec![];
    let mut moved: Vec<Id> = vec![];
    for c in clips {
        match &c.tracks {
            Ok(ts) => {
                let mut objs: Vec<Id> = ts.iter().map(|t| t.target).collect();
                objs.sort();
                objs.dedup();
                let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
                for t in ts {
                    if let (Some(a), Some(b)) = (t.times.first(), t.times.last()) {
                        lo = lo.min(*a);
                        hi = hi.max(*b);
                    }
                }
                let span = if lo <= hi {
                    format!(" f{}..{}", frame(lo), frame(hi))
                } else {
                    String::new()
                };
                if objs.is_empty() {
                    out.push(format!(
                        "clip {} ({}): moves nothing here (its channels name no object of this scene)",
                        quote(&c.name),
                        c.src
                    ));
                    continue;
                }
                let mut who: Vec<String> = objs
                    .iter()
                    .take(4)
                    .filter_map(|i| s.object(*i).map(|o| quote(&o.name)))
                    .collect();
                if objs.len() > 4 {
                    who.truncate(3);
                    who.push(format!("+{}", objs.len() - 3));
                }
                out.push(format!(
                    "clip {} ({}): {} object{} ({}){span}, {} track{}",
                    quote(&c.name),
                    c.src,
                    objs.len(),
                    if objs.len() == 1 { "" } else { "s" },
                    who.join(","),
                    ts.len(),
                    if ts.len() == 1 { "" } else { "s" },
                ));
                for o in objs {
                    if !moved.contains(&o) {
                        moved.push(o);
                    }
                }
            }
            Err(e) => out.push(format!("clip {} ({}): {e}", quote(&c.name), c.src)),
        }
    }
    if clips.is_empty() {
        out.push("no clips: nothing is keyed (`track` lines inside a `clip` key objects)".into());
    }
    let list: Vec<Id> = match ids {
        Some(v) => v.to_vec(),
        None => s
            .objects
            .iter()
            .map(|o| o.id)
            .filter(|id| moved.contains(id))
            .collect(),
    };
    let detail = list.len() <= ids.map_or(6, |_| 8);
    if !detail {
        out.push(format!(
            "{} objects keyed: sel=<names> gives the key values",
            list.len()
        ));
    }
    for id in list {
        let Some(o) = s.object(id) else { continue };
        let mut names: Vec<&str> = vec![];
        let mut mine: Vec<(&str, &Track)> = vec![];
        for c in clips {
            let Ok(ts) = &c.tracks else { continue };
            for t in ts.iter().filter(|t| t.target == id) {
                if !names.contains(&c.name.as_str()) {
                    names.push(&c.name);
                }
                mine.push((&c.name, t));
            }
        }
        // later clips win per property, as the renderer evaluates them
        let rotish = |p: Prop| matches!(p, Prop::Rot | Prop::Quat);
        let parts: Vec<String> = mine
            .iter()
            .enumerate()
            .map(|(i, (c, t))| {
                let mut x = track_text(t);
                if !detail {
                    x = x.split(':').next().unwrap_or_default().to_string();
                }
                if names.len() > 1 {
                    x = format!("{c}: {x}");
                }
                if let Some((by, _)) = mine[i + 1..]
                    .iter()
                    .find(|(_, u)| u.prop == t.prop || (rotish(u.prop) && rotish(t.prop)))
                {
                    x += &format!(" (overridden by {by})");
                }
                x
            })
            .collect();
        if parts.is_empty() {
            out.push(format!("{} no keys (static)", quote(&o.name)));
        } else {
            out.push(format!(
                "{} [{}] {}",
                quote(&o.name),
                names.join(","),
                parts.join(" | ")
            ));
        }
    }
    out.join("\n")
}

/// Local rotation of `o` at `f` as the renderer evaluates it (the last rot/quat track wins,
/// else the `.kiln` rot=), with the Euler angles when the source holds them.
fn local_rot(o: &kiln_ir::Object, anim: &Anim, f: f32) -> (Quat, Option<[f64; 3]>) {
    let rest = o.xf.rot.map(|x| x as f64);
    let mut r = (math::euler_to_quat(rest), Some(rest));
    for t in anim.tracks.get(&o.id).into_iter().flatten() {
        let x = kiln_io::extras::sample(t, f);
        match t.prop {
            Prop::Rot if x.len() >= 3 => {
                let e = [x[0] as f64, x[1] as f64, x[2] as f64];
                r = (math::euler_to_quat(e), Some(e));
            }
            Prop::Quat if x.len() >= 4 => {
                r = (
                    math::quat_normalize([x[0] as f64, x[1] as f64, x[2] as f64, x[3] as f64]),
                    None,
                );
            }
            _ => {}
        }
    }
    r
}

fn world_q(m: &Mat4) -> Quat {
    math::mat4_decompose(m).1
}

/// `what=rot`: per object and frame the local rotation (XYZ Euler ° and quaternion w,x,y,z), the
/// world rotation, and for skin joints the pose (rotation from the rest pose, Blender's pose
/// bone rotation). Head: the rotation mode and parent.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nobj P rot=90,0,0\nobj A parent=P rot=0,0,30\n").unwrap();
/// let a = kiln_oracle::Anim::default();
/// let ids: Vec<_> = s.objects.iter().map(|o| o.id).collect();
/// let t = kiln_mcp::probe::rot(&s, &a, &ids[1..], &[0, 10]);
/// assert!(t.contains("A euler XYZ parent=P: static rot 0,0,30 q 0.966,0,0,0.259 world 90,-30,0"), "{t}");
/// ```
pub fn rot(s: &Scene, anim: &Anim, ids: &[Id], frames: &[i32]) -> String {
    let poses: Vec<(i32, HashMap<Id, Mat4>)> = frames
        .iter()
        .map(|f| (*f, anim.pose(s, *f as f32)))
        .collect();
    let joints: HashSet<Id> = s
        .skins
        .iter()
        .flat_map(|k| k.joints.iter().copied())
        .collect();
    let mut out = vec![format!(
        "rot = local XYZ Euler ° (the .kiln rot=), q = local quaternion w,x,y,z, world = world XYZ Euler °{}",
        if ids.iter().any(|i| joints.contains(i)) {
            ", pose = joint rotation from its rest (Blender pose bone)"
        } else {
            ""
        }
    )];
    for id in ids {
        let Some(o) = s.object(*id) else { continue };
        let ts = anim.tracks.get(id);
        let mode = if ts.is_some_and(|ts| ts.iter().any(|t| t.prop == Prop::Quat)) {
            "quaternion (keyed)"
        } else if ts.is_some_and(|ts| ts.iter().any(|t| t.prop == Prop::Rot)) {
            "euler XYZ (keyed)"
        } else {
            "euler XYZ"
        };
        let rest_q = math::euler_to_quat(o.xf.rot.map(|x| x as f64));
        let mut prev: Option<Quat> = None;
        let each: Vec<String> = poses
            .iter()
            .map(|(f, p)| {
                let (mut q, e) = local_rot(o, anim, *f as f32);
                // keep quaternion signs continuous between frames, as Blender's keys do
                let flip = match prev {
                    Some(pq) => (0..4).map(|k| pq[k] * q[k]).sum::<f64>() < 0.0,
                    None => q[3] < 0.0,
                };
                if flip {
                    q = q.map(|x| -x);
                }
                prev = Some(q);
                let e = e.map(deg).unwrap_or_else(|| qdeg(q));
                let w = p.get(id).map(world_q).unwrap_or([0.0, 0.0, 0.0, 1.0]);
                let mut t = format!(
                    "rot {} q {} world {}",
                    nums(&e, 1),
                    qwxyz(q),
                    nums(&qdeg(w), 1)
                );
                if joints.contains(id) {
                    t += &format!(" pose {}", nums(&qdeg(math::quat_mul(qinv(rest_q), q)), 1));
                }
                t
            })
            .collect();
        let head = format!(
            "{} {mode}{}",
            quote(&o.name),
            o.parent
                .and_then(|p| s.object(p))
                .map(|p| format!(" parent={}", quote(&p.name)))
                .unwrap_or_default()
        );
        if each.iter().all(|x| *x == each[0]) {
            out.push(format!("{head}: static {}", each[0]));
        } else {
            out.push(format!(
                "{head}: {}",
                frames
                    .iter()
                    .zip(&each)
                    .map(|(f, x)| format!("f{f} {x}"))
                    .collect::<Vec<_>>()
                    .join(" | ")
            ));
        }
    }
    out.join("\n")
}

fn pos_of(m: &Mat4) -> [f64; 3] {
    [m[0][3], m[1][3], m[2][3]]
}

/// `what=joints`: per skin, each joint's world head (its origin) and tail (its child joint's
/// head) at each frame, Blender's `matrix_world @ pose_bone.head/tail`. `sel` names joints, or
/// the skin, a mesh it deforms or the rig object to list all of them.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nobj Rig pos=1,0,0\nobj a parent=Rig\nobj b parent=a pos=0,0,1\nskin Rig joints=a,b\n").unwrap();
/// let t = kiln_mcp::probe::joints(&s, &kiln_oracle::Anim::default(), None, &[0]);
/// assert!(t.contains("a head 1,0,0 tail 1,0,1 len 1"), "{t}");
/// ```
pub fn joints(s: &Scene, anim: &Anim, sel: Option<&[Id]>, frames: &[i32]) -> String {
    if s.skins.is_empty() {
        return "no skins (rigs) here: every object is posed by its own transform, so what=rot frames= and what=anim frames= read them".into();
    }
    let poses: Vec<(i32, HashMap<Id, Mat4>)> = frames
        .iter()
        .map(|f| (*f, anim.pose(s, *f as f32)))
        .collect();
    let name = |id: Id| s.object(id).map(|o| quote(&o.name)).unwrap_or_default();
    let mut out = vec![];
    for k in &s.skins {
        let users: Vec<Id> = s
            .objects
            .iter()
            .filter(|o| matches!(&o.kind, ObjKind::Mesh(m) if m.skin == Some(k.id)))
            .map(|o| o.id)
            .collect();
        let rig = k
            .joints
            .first()
            .and_then(|j| s.object(*j))
            .and_then(|o| o.parent);
        let all = match sel {
            None => true,
            Some(v) => v.iter().any(|id| {
                users.contains(id)
                    || Some(*id) == rig
                    || s.object(*id).is_some_and(|o| o.name == k.name)
            }),
        };
        let list: Vec<Id> = k
            .joints
            .iter()
            .copied()
            .filter(|j| all || sel.is_some_and(|v| v.contains(j)))
            .collect();
        if list.is_empty() {
            continue;
        }
        out.push(format!(
            "skin {} ({} joints{}{}): head = joint origin, tail = its child joint's head (world m)",
            quote(&k.name),
            k.joints.len(),
            rig.map(|r| format!(", rig {}", name(r)))
                .unwrap_or_default(),
            if users.is_empty() {
                String::new()
            } else {
                format!(
                    ", deforms {}",
                    users.iter().map(|u| name(*u)).collect::<Vec<_>>().join(",")
                )
            }
        ));
        for j in list {
            let child = k
                .joints
                .iter()
                .copied()
                .find(|c| s.object(*c).and_then(|o| o.parent) == Some(j));
            let each: Vec<String> = poses
                .iter()
                .map(|(_, p)| {
                    let h = p.get(&j).map(pos_of).unwrap_or_default();
                    let mut t = format!("head {}", nums(&h, 3));
                    if let Some(c) = child.and_then(|c| p.get(&c)).map(pos_of) {
                        let l =
                            ((c[0] - h[0]).powi(2) + (c[1] - h[1]).powi(2) + (c[2] - h[2]).powi(2))
                                .sqrt();
                        t += &format!(" tail {} len {}", nums(&c, 3), num(l, 3));
                    }
                    t
                })
                .collect();
            let parent = s
                .object(j)
                .and_then(|o| o.parent)
                .filter(|p| k.joints.contains(p))
                .map(|p| format!(" (parent {})", name(p)))
                .unwrap_or_default();
            if each.iter().all(|x| *x == each[0]) {
                out.push(format!("{}{parent} {}", name(j), each[0]));
            } else {
                out.push(format!(
                    "{}{parent} {}",
                    name(j),
                    frames
                        .iter()
                        .zip(&each)
                        .map(|(f, x)| format!("f{f} {x}"))
                        .collect::<Vec<_>>()
                        .join(" | ")
                ));
            }
        }
    }
    if out.is_empty() {
        return "sel= names no joint of any skin; joints: ".to_string()
            + &s.skins
                .iter()
                .flat_map(|k| k.joints.iter().map(|j| name(*j)))
                .collect::<Vec<_>>()
                .join(",");
    }
    out.join("\n")
}

/// Distinct values (clustered within 2 mm), listed when few.
///
/// ```
/// assert_eq!(kiln_mcp::probe::levels(vec![0.0, 1.0005, 1.0, 3.0]), "0,1,3");
/// assert_eq!(kiln_mcp::probe::levels((0..40).map(|i| i as f64).collect()), "40 distinct 0..39");
/// ```
pub fn levels(mut v: Vec<f64>) -> String {
    v.sort_by(f64::total_cmp);
    let mut groups: Vec<(f64, usize)> = vec![];
    for x in v {
        match groups.last_mut() {
            Some((m, n)) if (x - *m / *n as f64).abs() <= 0.002 => {
                *m += x;
                *n += 1;
            }
            _ => groups.push((x, 1)),
        }
    }
    let vals: Vec<f64> = groups.iter().map(|(m, n)| m / *n as f64).collect();
    match vals.as_slice() {
        [] => String::new(),
        v if v.len() <= 12 => nums(v, 3),
        v => format!(
            "{} distinct {}..{}",
            v.len(),
            nums(&v[..1], 3),
            nums(&v[v.len() - 1..], 3)
        ),
    }
}

/// Where a flat mesh points (a triangle, star, arrow): the tips of its outline in its two widest
/// own axes, as angles from the first toward the second, and their distance from the centre.
/// `None` for round, square-ish or thick shapes.
///
/// ```
/// let c: Vec<[f32; 3]> = [90f32, 210.0, 330.0].iter().map(|a| { let r = a.to_radians(); [0.2 * r.cos(), 0.2 * r.sin(), 0.0] }).collect();
/// assert_eq!(kiln_mcp::probe::tips(&[[c[0], c[1], c[2]]]).as_deref(), Some("tips(own x>y)=3 at 90,210,330° r=0.2"));
/// ```
pub fn tips(tris: &[[[f32; 3]; 3]]) -> Option<String> {
    // the outline: points along every triangle edge (vertices alone leave straight edges empty)
    let mut verts: Vec<[f32; 3]> = Vec::with_capacity(tris.len() * 24);
    for t in tris.iter().take(20_000) {
        for e in 0..3 {
            let (p, q) = (t[e], t[(e + 1) % 3]);
            for s in 0..8 {
                let k = s as f32 / 8.0;
                verts.push([0, 1, 2].map(|i| p[i] + (q[i] - p[i]) * k));
            }
        }
    }
    let verts = verts.as_slice();
    if verts.len() < 3 {
        return None;
    }
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for v in verts {
        for i in 0..3 {
            lo[i] = lo[i].min(v[i]);
            hi[i] = hi[i].max(v[i]);
        }
    }
    let mut ax = [0usize, 1, 2];
    ax.sort_by(|a, b| (hi[*b] - lo[*b]).total_cmp(&(hi[*a] - lo[*a])));
    let (a, b, thin) = (ax[0], ax[1], ax[2]);
    if hi[thin] - lo[thin] > 0.5 * (hi[b] - lo[b]) {
        return None;
    }
    let n = verts.len() as f32;
    let c = [
        verts.iter().map(|v| v[a]).sum::<f32>() / n,
        verts.iter().map(|v| v[b]).sum::<f32>() / n,
    ];
    let mut bins = [0f32; 36];
    for v in verts {
        let (x, y) = (v[a] - c[0], v[b] - c[1]);
        let k = ((y.atan2(x).to_degrees().rem_euclid(360.0) / 10.0) as usize).min(35);
        bins[k] = bins[k].max((x * x + y * y).sqrt());
    }
    let top = bins.iter().copied().fold(0.0, f32::max);
    let filled: Vec<f32> = bins.iter().copied().filter(|r| *r > 0.0).collect();
    let low = filled.iter().copied().fold(f32::MAX, f32::min);
    if top <= 0.0 || filled.len() < 6 || low > 0.8 * top {
        return None;
    }
    let mut at = vec![];
    for k in 0..36 {
        let (p, q) = (bins[(k + 35) % 36], bins[(k + 1) % 36]);
        if bins[k] >= 0.85 * top && bins[k] >= p && bins[k] > q {
            let mut best = None;
            let mut far = 0.0;
            for v in verts {
                let (x, y) = (v[a] - c[0], v[b] - c[1]);
                let d = y.atan2(x).to_degrees().rem_euclid(360.0);
                if (d / 10.0) as usize == k && (x * x + y * y).sqrt() > far {
                    far = (x * x + y * y).sqrt();
                    best = Some(d);
                }
            }
            at.extend(best.map(|d| d.round() as i64 % 360));
        }
    }
    if at.is_empty() || at.len() > 12 {
        return None;
    }
    // a rectangle's four corners are not tips
    let near = |x: i64, y: i64| (x - y).rem_euclid(360).min((y - x).rem_euclid(360)) <= 4;
    if at.len() == 4
        && at
            .iter()
            .all(|d| at.iter().any(|e| near(*e, d + 180)) && at.iter().any(|e| near(*e, 180 - d)))
    {
        return None;
    }
    let names = ["x", "y", "z"];
    Some(format!(
        "tips(own {}>{})={} at {}° r={}",
        names[a],
        names[b],
        at.len(),
        at.iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join(","),
        num(top as f64, 3)
    ))
}

/// `what=mesh`: per mesh object, the mesh and its source, vertex / distinct point / triangle
/// counts, dimensions (local bounds x the object's scale, Blender `dimensions`), world bounds and
/// materials. With `planes` (always for meshes of up to 64 points): the distinct world x, y, z of
/// its vertices (wall openings, steps, shelf heights), and a mesh of up to 8 points its points in
/// its own axes.
pub fn meshes(s: &Scene, geo: &Geo, ids: &[Id], planes: bool) -> String {
    let mut out = vec![];
    for id in ids {
        let Some(o) = s.object(*id) else { continue };
        let ObjKind::Mesh(mi) = &o.kind else {
            continue;
        };
        let Some(me) = s.mesh(mi.mesh) else { continue };
        let src = match &me.src {
            MeshSrc::Ref(r) => format!("{}#{}", r.file, r.frag),
            MeshSrc::Prim(_) => "primitive".into(),
            MeshSrc::Inline(_) => "inline".into(),
        };
        let mats: Vec<String> = me
            .mats
            .iter()
            .enumerate()
            .map(|(i, m)| o.mats.get(i).copied().unwrap_or(*m))
            .filter_map(|m| s.material(m).map(|x| x.name.clone()))
            .collect();
        let Some(k) = geo.inst(*id) else {
            out.push(format!(
                "{} mesh={} ({src}): not placed (hidden or failed to load)",
                quote(&o.name),
                quote(&me.name)
            ));
            continue;
        };
        let inst = &geo.insts[k];
        let g = &inst.mesh;
        let key = |p: &[f32; 3]| p.map(|x| (x * 1e4).round() as i64);
        let pts: HashSet<[i64; 3]> = g.verts.iter().map(key).collect();
        let skinned = mi.skin.is_some();
        let size: Vec<f64> = (0..3)
            .map(|i| {
                let e = (g.bb.max[i] - g.bb.min[i]) as f64;
                if skinned {
                    e
                } else {
                    e * o.xf.scale[i].abs() as f64
                }
            })
            .collect();
        let bb = &inst.bb;
        let f3 = |p: [f32; 3]| nums(&p.map(|x| x as f64), 3);
        let mut l = format!(
            "{} mesh={} ({src}) verts={} points={} tris={} dims={} bb={}..{} mats={}",
            quote(&o.name),
            quote(&me.name),
            g.verts.len(),
            pts.len(),
            g.tris.len(),
            nums(&size, 3),
            f3(bb.min),
            f3(bb.max),
            if mats.is_empty() {
                "-".to_string()
            } else {
                mats.join(",")
            }
        );
        if planes || pts.len() <= 64 {
            let w: Vec<[f64; 3]> = g
                .verts
                .iter()
                .map(|v| math::mat4_point(&inst.m, [v[0] as f64, v[1] as f64, v[2] as f64]))
                .collect();
            l += &format!(
                " planes x={} y={} z={}",
                levels(w.iter().map(|p| p[0]).collect()),
                levels(w.iter().map(|p| p[1]).collect()),
                levels(w.iter().map(|p| p[2]).collect())
            );
            if let Some(x) = tips(&g.tris) {
                l += " ";
                l += &x;
            }
            if pts.len() <= 8 {
                let mut p: Vec<&[f32; 3]> = vec![];
                for v in &g.verts {
                    if !p.iter().any(|q| key(q) == key(v)) {
                        p.push(v);
                    }
                }
                l += &format!(
                    " points(own axes)={}",
                    p.iter().map(|v| f3(**v)).collect::<Vec<_>>().join(" ")
                );
            }
        }
        out.push(l);
    }
    if out.is_empty() {
        return "no mesh objects in sel=".into();
    }
    out.join("\n")
}

/// `what=lineart`: the line art lines (Blender Line Art / Grease Pencil) with every setting, and
/// the objects' outlines (inverted hull) grouped by thickness and ink.
pub fn lineart(s: &Scene) -> String {
    let mut out = vec![];
    for l in &s.lineart {
        let mut one = Scene::new("t");
        one.lineart.push(l.clone());
        let line = kiln_lang::print(&one)
            .lines()
            .find(|x| x.starts_with("lineart "))
            .unwrap_or_default()
            .to_string();
        out.push(format!(
            "{line}\n  Blender Line Art on {}: radius {} m, opacity {}, crease {}°, edges {}, material {}{}; renders in mode=blender only",
            l.source,
            num(l.radius as f64, 4),
            num(l.opacity as f64, 2),
            num((l.crease as f64).to_degrees(), 1),
            if l.edges.is_empty() { "-".to_string() } else { l.edges.join(",") },
            if l.material.is_empty() { "-" } else { &l.material },
            if l.layer.is_empty() { String::new() } else { format!(", layer {}", l.layer) },
        ));
    }
    if out.is_empty() {
        out.push("no lineart lines (`lineart L source=scene edges=contour,crease` adds Blender Line Art)".into());
    }
    let mut groups: Vec<(String, Vec<String>)> = vec![];
    let mut bare: Vec<String> = vec![];
    for o in &s.objects {
        let ObjKind::Mesh(mi) = &o.kind else { continue };
        match &mi.outline {
            Some(ol) => {
                let ink = ol
                    .ink
                    .and_then(|i| s.material(i))
                    .map(|m| format!(" ink={}", quote(&m.name)))
                    .unwrap_or_default();
                let key = format!(
                    "{}{ink}{}{}",
                    num(ol.thickness as f64, 4),
                    if ol.rim { " rim" } else { "" },
                    if ol.baked { " baked" } else { "" }
                );
                match groups.iter_mut().find(|g| g.0 == key) {
                    Some(g) => g.1.push(quote(&o.name)),
                    None => groups.push((key, vec![quote(&o.name)])),
                }
            }
            None if o.visible => bare.push(quote(&o.name)),
            None => {}
        }
    }
    if !groups.is_empty() {
        out.push(format!(
            "outline (inverted hull, every renderer): {}",
            groups
                .iter()
                .map(|(k, v)| format!("{k}: {}", v.join(",")))
                .collect::<Vec<_>>()
                .join(" | ")
        ));
    }
    if !bare.is_empty() && !groups.is_empty() {
        out.push(format!("no outline: {}", bare.join(",")));
    }
    out.join("\n")
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Parity and timing driver: reads `parity/bexport.py` JSON, rebuilds each armature from `.kiln`
//! lines, evaluates animation, pose, constraints, IK, shape keys and skinning natively, and
//! compares with Blender's evaluated results.
//!
//! cargo run --release -p kiln-rig --example rig_parity -- a.json [b.json ...] [--reps N]
//!     [--dump <frame> <out.json>] [--fixture <out.json>]
//!
//! `--fixture` writes a Blender-free regression fixture for `tests/blender_parity.rs`: the rig as
//! `.kiln` lines, per frame `pose` lines, world / object matrices and Blender's head / tail.

use kiln_rig::bmath::*;
use kiln_rig::*;
use serde_json::Value;
use std::time::Instant;

fn f(v: &Value) -> f32 {
    v.as_f64().unwrap_or(0.0) as f32
}
fn v3(v: &Value) -> V3 {
    [f(&v[0]), f(&v[1]), f(&v[2])]
}
fn m4(v: &Value) -> M4 {
    let mut m = [[0.0f32; 4]; 4];
    for (c, col) in m.iter_mut().enumerate() {
        for (r, x) in col.iter_mut().enumerate() {
            *x = f(&v[c][r]);
        }
    }
    m
}
fn flat(v: &Value) -> Vec<V3> {
    let a = v.as_array().unwrap();
    a.chunks(3)
        .map(|c| [f(&c[0]), f(&c[1]), f(&c[2])])
        .collect()
}
fn mdiff(a: &M4, b: &M4) -> f32 {
    let mut d = 0.0f32;
    for c in 0..4 {
        for r in 0..4 {
            d = d.max((a[c][r] - b[c][r]).abs());
        }
    }
    d
}
fn name(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join("_")
}
fn axis(s: &str) -> &'static str {
    match s {
        "TRACK_X" | "UP_X" => "x",
        "TRACK_Y" | "UP_Y" => "y",
        "TRACK_Z" | "UP_Z" => "z",
        "TRACK_NEGATIVE_X" => "-x",
        "TRACK_NEGATIVE_Y" => "-y",
        _ => "-z",
    }
}
fn deg(r: f32) -> f32 {
    r.to_degrees()
}

/// Constraint line for a Blender constraint, or None (unsupported, reported as a gap).
fn con_line(c: &Value, arm: &str, gaps: &mut Vec<String>) -> Option<String> {
    let bone = name(c["bone"].as_str().unwrap_or(""));
    let tgt_ob = c["target"].as_str().unwrap_or("");
    let sub = c["subtarget"].as_str().unwrap_or("");
    let target = if tgt_ob == arm && !sub.is_empty() {
        name(sub)
    } else if !sub.is_empty() {
        gaps.push(format!("{bone}: target bone of another armature"));
        return None;
    } else {
        name(tgt_ob)
    };
    if c["mute"].as_bool() == Some(true) || target.is_empty() {
        return None;
    }
    let inf = f(&c["influence"]);
    let ht = f(&c["head_tail"]);
    let ty = c["type"].as_str().unwrap_or("");
    if c["owner_space"] != "WORLD" || c["target_space"] != "WORLD" {
        gaps.push(format!("{bone} {ty}: non-world spaces"));
    }
    Some(match ty {
        "TRACK_TO" => format!(
            "con {bone} track_to target={target} head_tail={ht} track={} up={} target_z={} influence={inf}",
            axis(c["track"].as_str().unwrap()),
            axis(c["up"].as_str().unwrap()),
            if c["target_z"].as_bool().unwrap() { "on" } else { "off" }
        ),
        "DAMPED_TRACK" => format!(
            "con {bone} damped_track target={target} head_tail={ht} track={} influence={inf}",
            axis(c["track"].as_str().unwrap())
        ),
        "IK" => {
            let mut l = format!(
                "ik {bone} target={target} chain={} tail={} iterations={} position={} weight={} rotation={} orient_weight={} influence={inf}",
                c["chain"],
                if c["use_tail"].as_bool().unwrap() { "on" } else { "off" },
                c["iterations"],
                if c["use_location"].as_bool().unwrap() { "on" } else { "off" },
                f(&c["weight"]),
                if c["use_rotation"].as_bool().unwrap() { "on" } else { "off" },
                f(&c["orient_weight"]),
            );
            if let Some(p) = c["pole"].as_str() {
                let ps = c["pole_subtarget"].as_str().unwrap_or("");
                let pn = if p == arm && !ps.is_empty() { name(ps) } else { name(p) };
                l += &format!(" pole={pn} pole_angle={}", deg(f(&c["pole_angle"])));
            }
            l
        }
        other => {
            gaps.push(format!("{bone}: {other} not supported"));
            return None;
        }
    })
}

fn chan_of(c: &Value) -> Channel {
    let r = &c["rot"];
    let rot = match c["mode"].as_str().unwrap() {
        "QUATERNION" => Rot::Quat([f(&r[0]), f(&r[1]), f(&r[2]), f(&r[3])]),
        "AXIS_ANGLE" => Rot::AxisAngle([f(&r[1]), f(&r[2]), f(&r[3])], f(&r[0])),
        m => Rot::Euler(v3(r), EulerOrder::parse(m).unwrap()),
    };
    Channel {
        loc: v3(&c["loc"]),
        rot,
        scale: v3(&c["scale"]),
    }
}

fn rest_chan(mode: &str) -> Channel {
    let rot = match mode {
        "QUATERNION" => Rot::Quat([1.0, 0.0, 0.0, 0.0]),
        "AXIS_ANGLE" => Rot::AxisAngle([0.0, 1.0, 0.0], 0.0),
        m => Rot::Euler([0.0; 3], EulerOrder::parse(m).unwrap()),
    };
    Channel {
        rot,
        ..Channel::default()
    }
}

fn curve(v: &Value) -> Curve {
    Curve {
        keys: v["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| (f(&k[0]), f(&k[1])))
            .collect(),
        interp: if v["interp"] == "constant" {
            Interp::Constant
        } else {
            Interp::Linear
        },
    }
}

fn chan_diff(a: &Channel, b: &Channel) -> f32 {
    let mut d = 0.0f32;
    for i in 0..3 {
        d = d
            .max((a.loc[i] - b.loc[i]).abs())
            .max((a.scale[i] - b.scale[i]).abs());
    }
    let (ra, rb) = (a.rot_m3(), b.rot_m3());
    for c in 0..3 {
        for r in 0..3 {
            d = d.max((ra[c][r] - rb[c][r]).abs());
        }
    }
    d
}

struct ArmOut {
    rig: Rig,
    pose: Vec<Pose>,
    world: Vec<M4>,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut files = vec![];
    let mut reps = 5usize;
    let mut dump: Option<(i64, String)> = None;
    let mut fixture: Option<String> = None;
    let mut fixtures = vec![];
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--reps" => {
                reps = args[i + 1].parse().unwrap();
                i += 1
            }
            "--fixture" => {
                fixture = Some(args[i + 1].clone());
                i += 1
            }
            "--dump" => {
                dump = Some((args[i + 1].parse().unwrap(), args[i + 2].clone()));
                i += 2
            }
            a => files.push(a.to_string()),
        }
        i += 1;
    }
    let mut report = vec![];
    for file in &files {
        let r: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        let frames: Vec<i64> = r["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_i64().unwrap())
            .collect();
        let nf = frames.len();
        let obj_names: Vec<String> = r["objects"].as_object().unwrap().keys().cloned().collect();
        let obj_names_s: Vec<String> = obj_names.iter().map(|n| name(n)).collect();
        let obj_refs: Vec<&str> = obj_names_s.iter().map(|s| s.as_str()).collect();
        let objs: Vec<Vec<M4>> = (0..nf)
            .map(|k| obj_names.iter().map(|n| m4(&r["objects"][n][k])).collect())
            .collect();
        let mut arms: std::collections::HashMap<String, ArmOut> = Default::default();
        for a in r["armatures"].as_array().unwrap() {
            let an = a["name"].as_str().unwrap();
            let mut gaps = vec![];
            if a["solver"] != "LEGACY" {
                gaps.push("iTaSC solver".to_string());
            }
            let mut text = String::new();
            let bones = a["bones"].as_array().unwrap();
            for b in bones {
                let mut l = format!(
                    "bone {} head={},{},{} tail={},{},{} roll={}",
                    name(b["name"].as_str().unwrap()),
                    f(&b["head"][0]),
                    f(&b["head"][1]),
                    f(&b["head"][2]),
                    f(&b["tail"][0]),
                    f(&b["tail"][1]),
                    f(&b["tail"][2]),
                    deg(f(&b["roll"]))
                );
                if let Some(p) = b["parent"].as_str() {
                    l += &format!(" parent={}", name(p));
                    if b["connect"].as_bool().unwrap() {
                        l += " connect";
                    }
                }
                if !b["inherit_rotation"].as_bool().unwrap() {
                    l += " inherit_rotation=off";
                }
                l += &format!(" inherit_scale={}", b["inherit_scale"].as_str().unwrap());
                if !b["local_location"].as_bool().unwrap() {
                    l += " local_location=off";
                }
                if !b["deform"].as_bool().unwrap() {
                    l += " deform=off";
                }
                let st = v3(&b["stiffness"]);
                if st != [0.0; 3] {
                    l += &format!(" stiffness={},{},{}", st[0], st[1], st[2]);
                }
                if b["bbone_segments"].as_i64().unwrap_or(1) > 1 {
                    gaps.push(format!("{}: B-bone segments", b["name"]));
                }
                if b["ik_locks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|x| x.as_bool() == Some(true))
                    || b["ik_limits"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|x| x.as_bool() == Some(true))
                {
                    gaps.push(format!("{}: IK locks / limits", b["name"]));
                }
                text += &l;
                text.push('\n');
            }
            for c in a["cons"].as_array().unwrap() {
                if let Some(l) = con_line(c, an, &mut gaps) {
                    text += &l;
                    text.push('\n');
                }
            }
            let doc = parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
            let (rig, _) = doc.build(&obj_refs).unwrap();
            let rest_err = bones
                .iter()
                .enumerate()
                .map(|(i, b)| mdiff(&rig.arm.bones[i].arm_mat, &m4(&b["matrix_local"])))
                .fold(0.0, f32::max);
            // Channels: native curves when the action is constant / linear, else Blender's values.
            let base: Vec<Channel> = bones
                .iter()
                .map(|b| rest_chan(b["rotation_mode"].as_str().unwrap()))
                .collect();
            let curves: Option<Vec<BoneCurve>> = a["curves"].as_array().map(|cs| {
                cs.iter()
                    .filter_map(|c| {
                        let bone = rig.arm.find(&name(c["bone"].as_str().unwrap()))?;
                        let ix = c["index"].as_u64().unwrap() as u8;
                        let prop = match c["prop"].as_str().unwrap() {
                            "location" => Prop::Loc(ix),
                            "scale" => Prop::Scale(ix),
                            _ => Prop::Rot(ix),
                        };
                        Some(BoneCurve {
                            bone,
                            prop,
                            curve: curve(c),
                        })
                    })
                    .collect()
            });
            let fr = a["frames"].as_array().unwrap();
            let chans: Vec<Vec<Channel>> = (0..nf)
                .map(|k| match &curves {
                    Some(cv) => anim::eval_channels(&base, cv, frames[k] as f32),
                    None => fr[k]["chans"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(chan_of)
                        .collect(),
                })
                .collect();
            let chan_err = (0..nf)
                .flat_map(|k| {
                    let bl: Vec<Channel> = fr[k]["chans"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(chan_of)
                        .collect();
                    chans[k]
                        .iter()
                        .zip(bl)
                        .map(|(a, b)| chan_diff(a, &b))
                        .collect::<Vec<_>>()
                })
                .fold(0.0, f32::max);
            let worlds: Vec<M4> = (0..nf).map(|k| m4(&fr[k]["world"])).collect();
            let mut poses = vec![];
            let (mut e_head, mut e_tail, mut e_mat) = (0.0f32, 0.0f32, 0.0f32);
            let mut per_bone = vec![0.0f32; bones.len()];
            for k in 0..nf {
                let p = rig.evaluate(&chans[k], &worlds[k], &objs[k]).unwrap();
                for (b, _) in bones.iter().enumerate() {
                    e_head = e_head.max(len(sub(
                        xform(&worlds[k], p.head[b]),
                        v3(&fr[k]["head"][b]),
                    )));
                    let et = len(sub(xform(&worlds[k], p.tail[b]), v3(&fr[k]["tail"][b])));
                    e_tail = e_tail.max(et);
                    per_bone[b] = per_bone[b].max(et);
                    e_mat = e_mat.max(mdiff(&p.pose_mat[b], &m4(&fr[k]["pose"][b])));
                }
                poses.push(p);
            }
            if std::env::var("KILN_RIG_DEBUG").is_ok() {
                for (b, e) in per_bone.iter().enumerate() {
                    let r = mdiff(&rig.arm.bones[b].arm_mat, &m4(&bones[b]["matrix_local"]));
                    println!(
                        "    {:<16} tail {e:.2e} rest {r:.2e}",
                        bones[b]["name"].as_str().unwrap()
                    );
                }
            }
            if fixture.is_some() {
                let names: Vec<String> = bones
                    .iter()
                    .map(|b| name(b["name"].as_str().unwrap()))
                    .collect();
                let fr_fix: Vec<Value> = (0..nf)
                    .map(|k| {
                        let pose: String = chans[k]
                            .iter()
                            .zip(&names)
                            .map(|(c, n)| {
                                let rot = match c.rot {
                                    Rot::Euler(e, o) => format!("rot={},{},{} order={}", deg(e[0]), deg(e[1]), deg(e[2]), o.name()),
                                    Rot::Quat(q) => format!("quat={},{},{},{}", q[0], q[1], q[2], q[3]),
                                    Rot::AxisAngle(a, an) => format!("axis_angle={},{},{},{}", a[0], a[1], a[2], deg(an)),
                                };
                                format!(
                                    "pose {n} loc={},{},{} {rot} scale={},{},{}\n",
                                    c.loc[0], c.loc[1], c.loc[2], c.scale[0], c.scale[1], c.scale[2]
                                )
                            })
                            .collect();
                        serde_json::json!({"pose": pose, "world": fr[k]["world"], "objects": obj_names.iter().map(|n| &r["objects"][n][k]).collect::<Vec<_>>(),
                            "head": fr[k]["head"], "tail": fr[k]["tail"]})
                    })
                    .collect();
                fixtures.push(serde_json::json!({"name": format!("{file}:{an}"), "kiln": text, "objects": obj_names_s, "frames": fr_fix}));
            }
            let t0 = Instant::now();
            for _ in 0..reps {
                for k in 0..nf {
                    let c = match &curves {
                        Some(cv) => anim::eval_channels(&base, cv, frames[k] as f32),
                        None => chans[k].clone(),
                    };
                    std::hint::black_box(rig.evaluate(&c, &worlds[k], &objs[k]).unwrap());
                }
            }
            let ms = t0.elapsed().as_secs_f64() * 1e3 / (reps * nf) as f64;
            println!(
                "{file} {an}: {} bones, {nf} frames, curves={} | rest {rest_err:.2e} chan {chan_err:.2e} | head {e_head:.2e} tail {e_tail:.2e} pose_mat {e_mat:.2e} | {ms:.4} ms/frame{}",
                bones.len(),
                curves.is_some(),
                if gaps.is_empty() { String::new() } else { format!(" | gaps: {}", gaps.join("; ")) }
            );
            report.push(serde_json::json!({"file": file, "armature": an, "bones": bones.len(), "frames": nf,
                "native_curves": curves.is_some(), "rest_err": rest_err, "chan_err": chan_err, "head_err": e_head,
                "tail_err": e_tail, "pose_mat_err": e_mat, "ms_per_frame": ms, "gaps": gaps}));
            arms.insert(
                an.to_string(),
                ArmOut {
                    rig,
                    pose: poses,
                    world: worlds,
                },
            );
        }
        let mut dumped = serde_json::Map::new();
        for m in r["meshes"].as_array().unwrap() {
            let mn = m["name"].as_str().unwrap();
            let rest = flat(&m["rest"]);
            let keys: Vec<ShapeKey> = m["keys"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| ShapeKey {
                    name: k["name"].as_str().unwrap().into(),
                    co: flat(&k["co"]),
                    relative_to: k["relative"].as_u64().unwrap() as usize,
                    mute: k["mute"].as_bool().unwrap(),
                })
                .collect();
            let mut gaps = vec![];
            if m["preserve_volume"].as_bool() == Some(true) {
                gaps.push("preserve volume".to_string());
            }
            if m["envelopes"].as_bool() == Some(true) {
                gaps.push("envelopes".to_string());
            }
            if m["keys"]
                .as_array()
                .unwrap()
                .iter()
                .any(|k| k["vgroup"] != "")
            {
                gaps.push("shape-key vertex groups".to_string());
            }
            let kcurves: Option<Vec<(usize, Curve)>> = m["key_curves"].as_array().map(|cs| {
                cs.iter()
                    .filter_map(|c| {
                        Some((
                            keys.iter()
                                .position(|k| k.name == c["key"].as_str().unwrap())?,
                            curve(c),
                        ))
                    })
                    .collect()
            });
            let arm = m["armature"]
                .as_str()
                .or(m["parent"].as_str())
                .and_then(|a| arms.get(a));
            let weights: Weights = match (m["armature"].as_str(), arm) {
                (Some(_), Some(ao)) => {
                    let gmap: Vec<Option<u32>> = m["group_names"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|g| {
                            let b = ao.rig.arm.find(&name(g.as_str().unwrap()))?;
                            ao.rig.arm.bones[b].def.deform.then_some(b as u32)
                        })
                        .collect();
                    m["groups"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| {
                            v.as_array()
                                .unwrap()
                                .iter()
                                .filter_map(|g| {
                                    Some((gmap.get(g[0].as_u64()? as usize).copied()??, f(&g[1])))
                                })
                                .collect()
                        })
                        .collect()
                }
                _ => vec![],
            };
            let fr = m["frames"].as_array().unwrap();
            let (mut e_v, mut e_w) = (0.0f32, 0.0f32);
            let mut deform_ms = 0.0f64;
            for k in 0..nf {
                let mut vals: Vec<f32> = fr[k]["key_values"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(f)
                    .collect();
                if let Some(kc) = &kcurves {
                    for (ki, c) in kc {
                        vals[*ki] = c.eval(frames[k] as f32);
                    }
                }
                let t0 = Instant::now();
                let mut world = m4(&fr[k]["world"]);
                let mut co = if keys.is_empty() {
                    rest.clone()
                } else {
                    blend_shape_keys(&keys, &vals)
                };
                if let (Some(_), Some(ao)) = (m["armature"].as_str(), arm) {
                    let t2a = mul4(&inv4(&ao.world[k]), &world);
                    co = armature_deform(&co, &weights, &ao.pose[k], &t2a);
                }
                if let (Some(pb), Some(ao)) = (m["parent_bone"].as_str(), arm) {
                    let b = ao.rig.arm.find(&name(pb)).unwrap();
                    let w = mul4(
                        &mul4(
                            &mul4(&ao.world[k], &ao.pose[k].bone_parent_matrix(b)),
                            &m4(&m["parent_inverse"]),
                        ),
                        &m4(&fr[k]["basis"]),
                    );
                    e_w = e_w.max(mdiff(&w, &world));
                    world = w;
                }
                let out: Vec<V3> = co.iter().map(|p| xform(&world, *p)).collect();
                deform_ms += t0.elapsed().as_secs_f64() * 1e3;
                let bl = flat(&fr[k]["verts"]);
                e_v = e_v.max(deform::max_error(&out, &bl));
                if let Some((df, _)) = &dump {
                    if frames[k] == *df {
                        dumped.insert(
                            mn.into(),
                            serde_json::json!(out.iter().flatten().collect::<Vec<_>>()),
                        );
                    }
                }
            }
            let vcount = rest.len();
            println!(
                "  mesh {mn}: {vcount} verts, {} keys | verts max err {e_v:.2e} | parent world {e_w:.2e} | {:.4} ms/frame{}",
                keys.len(),
                deform_ms / nf as f64,
                if gaps.is_empty() { String::new() } else { format!(" | gaps: {}", gaps.join("; ")) }
            );
            report.push(
                serde_json::json!({"file": file, "mesh": mn, "verts": vcount, "keys": keys.len(),
                "native_key_curves": kcurves.is_some(), "vert_err": e_v, "parent_world_err": e_w,
                "deform_ms_per_frame": deform_ms / nf as f64, "gaps": gaps}),
            );
        }
        for d in r["object_cons"].as_array().unwrap() {
            let owner = d["owner"].as_str().unwrap();
            let mut e = (0.0f32, 0.0f32);
            for k in 0..nf {
                let mut stack = vec![];
                for c in d["cons"].as_array().unwrap() {
                    if c["mute"].as_bool() == Some(true) {
                        continue;
                    }
                    let tn = c["target"].as_str().unwrap_or("");
                    let Some(ti) = obj_names.iter().position(|n| n == tn) else {
                        continue;
                    };
                    let tr = |s: &str| {
                        ["x", "y", "z", "-x", "-y", "-z"]
                            .iter()
                            .position(|a| *a == axis(s))
                            .unwrap() as u8
                    };
                    let kind = match c["type"].as_str().unwrap() {
                        "TRACK_TO" => ConKind::TrackTo {
                            track: tr(c["track"].as_str().unwrap()),
                            up: tr(c["up"].as_str().unwrap()),
                            target_z: c["target_z"].as_bool().unwrap(),
                        },
                        _ => ConKind::DampedTrack {
                            track: tr(c["track"].as_str().unwrap()),
                        },
                    };
                    stack.push((kind, objs[k][ti], f(&c["influence"])));
                }
                let w = rig::solve_constraints(&m4(&d["frames"][k]["pre"]), &stack);
                let bl = m4(&d["frames"][k]["world"]);
                e.0 = e.0.max(len(sub(loc(&w), loc(&bl))));
                e.1 = e.1.max(mdiff(&w, &bl));
            }
            println!("  object {owner}: Track To / Damped Track world matrix max err {:.2e} (loc {:.2e})", e.1, e.0);
            report.push(
                serde_json::json!({"file": file, "object": owner, "mat_err": e.1, "loc_err": e.0}),
            );
        }
        if let Some((_, out)) = &dump {
            if !dumped.is_empty() {
                std::fs::write(out, serde_json::to_string(&dumped).unwrap()).unwrap();
            }
        }
    }
    if let Some(out) = &fixture {
        std::fs::write(out, serde_json::to_string(&fixtures).unwrap()).unwrap();
    }
    std::fs::write(
        "parity_report.json",
        serde_json::to_string_pretty(&report).unwrap(),
    )
    .unwrap();
}

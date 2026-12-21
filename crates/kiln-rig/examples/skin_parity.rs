// SPDX-License-Identifier: GPL-3.0-or-later
//! glTF skin → bones parity against Blender's glTF importer (`parity/bskin.py`).
//!
//! `cargo run --release -p kiln-rig --example skin_parity -- bskin.json [bones.kiln]`
//!
//! Builds [`kiln_rig::skin_to_bones`] from the file's joints and inverse bind matrices and compares
//! head, tail and roll with the bones Blender made (armature space). With a second path, writes
//! the `bone` lines.

use kiln_rig::bmath::{len, sub};
use kiln_rig::skin::from_gltf;
use kiln_rig::{bone_lines, skin_to_bones, SkinJoint};
use serde_json::{json, Value};

fn v3(v: &Value) -> [f32; 3] {
    [0, 1, 2].map(|i| v[i].as_f64().unwrap() as f32)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let d: Value = serde_json::from_str(&std::fs::read_to_string(&args[0]).unwrap()).unwrap();
    let joints: Vec<SkinJoint> = d["joints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| {
            let m16 = |v: &Value| -> Option<[f32; 16]> {
                let a = v.as_array()?;
                let mut m = [0.0f32; 16];
                for (k, x) in a.iter().enumerate() {
                    m[k] = x.as_f64().unwrap() as f32;
                }
                Some(m)
            };
            SkinJoint {
                name: j["name"].as_str().unwrap().into(),
                parent: j["parent"].as_u64().map(|p| p as usize),
                local: from_gltf(&m16(&j["local"]).unwrap()),
                ibm: m16(&j["ibm"]).map(|m| from_gltf(&m)),
            }
        })
        .collect();
    let t0 = std::time::Instant::now();
    let bones = skin_to_bones(&joints, d["arma_bound"].as_bool().unwrap()).unwrap();
    let us = t0.elapsed().as_secs_f64() * 1e6;
    let (mut eh, mut et, mut er) = (0.0f32, 0.0f32, 0.0f32);
    let mut parent_ok = true;
    let mut worst = String::new();
    let blender = d["bones"].as_array().unwrap();
    for b in blender {
        let name = b["name"].as_str().unwrap();
        let Some(k) = bones.iter().find(|x| x.name == name) else {
            println!("missing bone {name}");
            parent_ok = false;
            continue;
        };
        let h = len(sub(k.head, v3(&b["head"])));
        let t = len(sub(k.tail, v3(&b["tail"])));
        eh = eh.max(h);
        if t > et {
            et = t;
            worst = name.into();
        }
        let mut dr = (k.roll - b["roll"].as_f64().unwrap() as f32).abs();
        dr = dr.min((std::f32::consts::TAU - dr).abs());
        er = er.max(dr);
        parent_ok &= k.parent.as_deref() == b["parent"].as_str();
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "joints": joints.len(), "blender_bones": blender.len(),
            "head_max": eh, "tail_max": et, "worst_tail": worst,
            "roll_max_deg": er.to_degrees(),
            "parents_match": parent_ok, "kiln_us": us,
        }))
        .unwrap()
    );
    if let Some(p) = args.get(1) {
        std::fs::write(p, bone_lines(&bones)).unwrap();
    }
}

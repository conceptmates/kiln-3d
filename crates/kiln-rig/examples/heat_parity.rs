// SPDX-License-Identifier: GPL-3.0-or-later
//! Automatic-weights parity against Blender (`parity/bauto.py`).
//!
//! `cargo run --release -p kiln-rig --example heat_parity -- bauto.json [kiln_weights.json]`
//!
//! Rebuilds the armature from the dumped bones, runs [`kiln_rig::auto_weights`] on the dumped
//! world-space mesh and compares every (vertex, bone) weight with Blender's. With a second path,
//! writes kiln's weights as `{"weights": [[[bone, w], …] per vertex]}` for `parity/bweights.py`.

use kiln_rig::bmath::M4;
use kiln_rig::{auto_weights, triangulate, Armature, BoneDef};
use serde_json::{json, Value};
use std::collections::HashMap;

fn v3(v: &Value) -> [f32; 3] {
    [0, 1, 2].map(|i| v[i].as_f64().unwrap() as f32)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let d: Value = serde_json::from_str(&std::fs::read_to_string(&args[0]).unwrap()).unwrap();
    let mut defs: Vec<BoneDef> = d["bones"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            let mut def = BoneDef::new(b["name"].as_str().unwrap(), v3(&b["head"]), v3(&b["tail"]));
            def.roll = b["roll"].as_f64().unwrap() as f32;
            def.parent = b["parent"].as_str().map(String::from);
            def.deform = b["deform"].as_bool().unwrap();
            def
        })
        .collect();
    // Parents first.
    let mut ordered = Vec::new();
    while !defs.is_empty() {
        let i = defs
            .iter()
            .position(|b| {
                b.parent
                    .as_ref()
                    .is_none_or(|p| ordered.iter().any(|o: &BoneDef| &o.name == p))
            })
            .expect("bone parent cycle");
        ordered.push(defs.remove(i));
    }
    let arm = Armature::new(ordered).unwrap();
    let mut aw: M4 = [[0.0; 4]; 4];
    for c in 0..4 {
        for r in 0..4 {
            aw[c][r] = d["arm_world"][c][r].as_f64().unwrap() as f32;
        }
    }
    let verts: Vec<[f32; 3]> = d["verts"].as_array().unwrap().iter().map(v3).collect();
    let polys: Vec<Vec<u32>> = d["polys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            p.as_array()
                .unwrap()
                .iter()
                .map(|i| i.as_u64().unwrap() as u32)
                .collect()
        })
        .collect();
    let t0 = std::time::Instant::now();
    let tris = triangulate(&verts, &polys);
    let w = auto_weights(&arm, &aw, &verts, &tris).unwrap();
    let ms = t0.elapsed().as_secs_f64() * 1e3;

    let names: Vec<&str> = arm.bones.iter().map(|b| b.def.name.as_str()).collect();
    let (mut max, mut sum, mut cnt, mut over) = (0.0f32, 0.0f64, 0usize, 0usize);
    let mut worst = (0usize, String::new(), 0.0f32, 0.0f32);
    // Normalised weights are what the Armature modifier applies.
    let (mut nmax, mut nsum) = (0.0f32, 0.0f64);
    for (vi, bw) in d["weights"].as_array().unwrap().iter().enumerate() {
        let mut b: HashMap<String, f32> = HashMap::new();
        for g in bw.as_array().unwrap() {
            b.insert(g[0].as_str().unwrap().into(), g[1].as_f64().unwrap() as f32);
        }
        let k: HashMap<String, f32> = w[vi]
            .iter()
            .map(|(bi, x)| (names[*bi as usize].to_string(), *x))
            .collect();
        let bs: f32 = b.values().sum();
        let ks: f32 = k.values().sum();
        let mut vmax = 0.0f32;
        for name in &names {
            let bx = b.get(*name).copied().unwrap_or(0.0);
            let kx = k.get(*name).copied().unwrap_or(0.0);
            let e = (bx - kx).abs();
            sum += e as f64;
            cnt += 1;
            if e > max {
                max = e;
                worst = (vi, name.to_string(), bx, kx);
            }
            vmax = vmax.max(e);
            let bn = if bs > 0.0 { bx / bs } else { 0.0 };
            let kn = if ks > 0.0 { kx / ks } else { 0.0 };
            nmax = nmax.max((bn - kn).abs());
            nsum += (bn - kn).abs() as f64;
        }
        if vmax > 0.01 {
            over += 1;
        }
    }
    let report = json!({
        "verts": verts.len(), "tris": tris.len(),
        "bones": names.len(),
        "deform_bones": arm.bones.iter().filter(|b| b.def.deform).count(),
        "max_abs": max, "mean_abs": sum / cnt as f64,
        "max_normalised": nmax, "mean_normalised": nsum / cnt as f64,
        "verts_over_0.01": over,
        "worst": {"vertex": worst.0, "bone": worst.1, "blender": worst.2, "kiln": worst.3},
        "kiln_ms": ms,
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    if let Some(p) = args.get(1) {
        let out: Vec<Vec<Value>> = w
            .iter()
            .map(|vw| {
                vw.iter()
                    .map(|(bi, x)| json!([names[*bi as usize], x]))
                    .collect()
            })
            .collect();
        std::fs::write(p, serde_json::to_string(&json!({"weights": out})).unwrap()).unwrap();
    }
}

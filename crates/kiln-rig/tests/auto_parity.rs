// SPDX-License-Identifier: GPL-3.0-or-later
//! Blender parity without Blender: automatic weights (`parity/bauto.py` on character_anim's Body)
//! and glTF skin → bones (`parity/bskin.py` on character_anim and, when its fixture is present, a
//! third-party character not shipped with the repo).

use kiln_rig::bmath::{len, sub, M4};
use kiln_rig::skin::from_gltf;
use kiln_rig::{auto_weights, skin_to_bones, triangulate, Armature, BoneDef, SkinJoint};
use serde_json::Value;
use std::collections::HashMap;

fn load(name: &str) -> Value {
    let p = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn v3(v: &Value) -> [f32; 3] {
    [0, 1, 2].map(|i| v[i].as_f64().unwrap() as f32)
}

#[test]
fn automatic_weights_match_blender() {
    let d = load("auto_weights_character_anim.json");
    let mut defs: Vec<BoneDef> = vec![];
    let mut pending: Vec<&Value> = d["bones"].as_array().unwrap().iter().collect();
    while !pending.is_empty() {
        let i = pending
            .iter()
            .position(|b| {
                b["parent"]
                    .as_str()
                    .is_none_or(|p| defs.iter().any(|x| x.name == p))
            })
            .unwrap();
        let b = pending.remove(i);
        let mut def = BoneDef::new(b["name"].as_str().unwrap(), v3(&b["head"]), v3(&b["tail"]));
        def.roll = b["roll"].as_f64().unwrap() as f32;
        def.parent = b["parent"].as_str().map(String::from);
        defs.push(def);
    }
    let arm = Armature::new(defs).unwrap();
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
    let w = auto_weights(&arm, &aw, &verts, &triangulate(&verts, &polys)).unwrap();
    let mut max = 0.0f32;
    for (vi, bw) in d["weights"].as_array().unwrap().iter().enumerate() {
        let b: HashMap<&str, f32> = bw
            .as_array()
            .unwrap()
            .iter()
            .map(|g| (g[0].as_str().unwrap(), g[1].as_f64().unwrap() as f32))
            .collect();
        for (bi, bone) in arm.bones.iter().enumerate() {
            let k = w[vi]
                .iter()
                .find(|e| e.0 as usize == bi)
                .map_or(0.0, |e| e.1);
            let x = b.get(bone.def.name.as_str()).copied().unwrap_or(0.0);
            max = max.max((k - x).abs());
        }
    }
    assert!(max < 1e-5, "max weight error {max}");
}

fn skin_case(name: &str, tol: f32) {
    let d = load(name);
    let m16 = |v: &Value| -> Option<[f32; 16]> {
        let a = v.as_array()?;
        let mut m = [0.0f32; 16];
        for (k, x) in a.iter().enumerate() {
            m[k] = x.as_f64().unwrap() as f32;
        }
        Some(m)
    };
    let joints: Vec<SkinJoint> = d["joints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| SkinJoint {
            name: j["name"].as_str().unwrap().into(),
            parent: j["parent"].as_u64().map(|p| p as usize),
            local: from_gltf(&m16(&j["local"]).unwrap()),
            ibm: m16(&j["ibm"]).map(|m| from_gltf(&m)),
        })
        .collect();
    let bones = skin_to_bones(&joints, d["arma_bound"].as_bool().unwrap()).unwrap();
    for b in d["bones"].as_array().unwrap() {
        let k = bones
            .iter()
            .find(|x| x.name == b["name"].as_str().unwrap())
            .unwrap();
        assert!(len(sub(k.head, v3(&b["head"]))) < tol, "{} head", k.name);
        assert!(len(sub(k.tail, v3(&b["tail"]))) < tol, "{} tail", k.name);
        let dr = (k.roll - b["roll"].as_f64().unwrap() as f32).abs();
        assert!(dr.min(std::f32::consts::TAU - dr) < 1e-4, "{} roll", k.name);
        assert_eq!(k.parent.as_deref(), b["parent"].as_str());
    }
}

#[test]
fn gltf_skin_bones_match_blender_importer() {
    skin_case("skin_character_anim.json", 1e-5);
    // Centimetre bones under a scaled armature node, no `skeleton`: 1e-4 relative. Third-party
    // model (not in the public repo): skipped when its fixture is absent.
    let swat = "skin_character_swat.json";
    if std::path::Path::new(&format!(
        "{}/tests/fixtures/{swat}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .is_file()
    {
        skin_case(swat, 2e-4);
    } else {
        kiln_skip::skip(format!("{swat} absent (third-party model, not shipped)"));
    }
}

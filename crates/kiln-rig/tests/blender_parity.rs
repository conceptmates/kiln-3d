// SPDX-License-Identifier: GPL-3.0-or-later
//! Regression against Blender 5.3 results (fixture from `examples/rig_parity --fixture`): synthetic
//! IK (pole, bone target, rotation goal, influence, stiffness), Track To / Damped Track, every
//! inherit-scale mode, hinge, local location and rotation mode, and character_anim's 18-bone Rig.

use kiln_rig::bmath::*;
use kiln_rig::*;
use serde_json::Value;

fn m4(v: &Value) -> M4 {
    let mut m = [[0.0f32; 4]; 4];
    for (c, col) in m.iter_mut().enumerate() {
        for (r, x) in col.iter_mut().enumerate() {
            *x = v[c][r].as_f64().unwrap() as f32;
        }
    }
    m
}

#[test]
fn matches_blender_bone_positions() {
    let fx: Vec<Value> = serde_json::from_str(include_str!("fixtures/blender53.json")).unwrap();
    assert!(fx.len() >= 4);
    for rig_fx in &fx {
        let objects: Vec<&str> = rig_fx["objects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o.as_str().unwrap())
            .collect();
        let mut worst = 0.0f32;
        for f in rig_fx["frames"].as_array().unwrap() {
            let text = format!(
                "{}{}",
                rig_fx["kiln"].as_str().unwrap(),
                f["pose"].as_str().unwrap()
            );
            let (rig, chans) = parse(&text).unwrap().build(&objects).unwrap();
            let world = m4(&f["world"]);
            let objs: Vec<M4> = f["objects"].as_array().unwrap().iter().map(m4).collect();
            let p = rig.evaluate(&chans, &world, &objs).unwrap();
            for b in 0..p.head.len() {
                for (mine, theirs) in [(p.head[b], &f["head"][b]), (p.tail[b], &f["tail"][b])] {
                    let t = [0, 1, 2].map(|i| theirs[i].as_f64().unwrap() as f32);
                    worst = worst.max(len(sub(xform(&world, mine), t)));
                }
            }
        }
        assert!(worst < 2e-5, "{}: max bone error {worst}", rig_fx["name"]);
    }
}

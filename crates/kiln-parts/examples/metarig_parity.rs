// SPDX-License-Identifier: GPL-3.0-or-later
//! Metarig flow and its Blender parity data.
//!
//! `cargo run --release -p kiln-parts --example metarig_parity -- <biped.glb> <out.json>`
//!
//! Does what an agent does: puts BoneDry's biped proxy mesh (`bonedry eval` of `biped_rig(...)`,
//! turned to face -Y and scaled ×1.2) in a scene as `Body`, adds `biped_rig` as `Hero`, moves every
//! landmark onto the bigger mesh (×1.2), fits the bones, binds `Body` with automatic weights and
//! poses a few bones. Writes the mesh, bones, pose, kiln's weights and posed vertices (plus a
//! rigid-weights control) for `parity/bmetarig.py`.

use kiln_ir::{AssetRef, Id, Mesh, MeshInst, MeshSrc, ObjKind, Object, Scene};
use kiln_parts::{add_part, rigs, AddOpts};
use kiln_rig::bmath::{inv4, EulerOrder};
use kiln_rig::{armature_deform, Channel, Rig, Rot};
use serde_json::json;
use std::path::Path;

const SCALE: f32 = 1.2;
const POSE: &[(&str, [f32; 3])] = &[
    ("thigh_L", [35.0, 0.0, 0.0]),
    ("shin_L", [-50.0, 0.0, 0.0]),
    ("upper_arm_R", [0.0, 0.0, 45.0]),
    ("forearm_R", [-60.0, 0.0, 0.0]),
    ("chest", [0.0, 15.0, 0.0]),
    ("head", [20.0, 0.0, 10.0]),
    ("spine", [0.0, 0.0, 12.0]),
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let glb = Path::new(&args[0]);
    let dir = glb.parent().unwrap();
    let mut assets = kiln_io::glb::Assets::new(dir);
    let r = AssetRef {
        file: glb.file_name().unwrap().to_string_lossy().into(),
        frag: "mesh:@0".into(),
    };
    let mut data = kiln_io::load::mesh_data(&mut assets, &r).unwrap();
    for p in &mut data.prims {
        // BoneDry faces +X with left at +Y; kiln parts face -Y with left at +X.
        for v in p.positions.iter_mut() {
            *v = [v[1] * SCALE, -v[0] * SCALE, v[2] * SCALE];
        }
        p.normals.clear();
        p.joints.clear();
        p.weights.clear();
    }

    let mut scene = Scene::new("metarig");
    let mut tx = scene.begin();
    let mid = tx
        .add_mesh(Mesh {
            id: Id(0),
            name: "body".into(),
            src: MeshSrc::Inline(Box::new(data)),
            mats: vec![],
            targets: vec![],
            extras: Default::default(),
        })
        .unwrap();
    let mut body = Object::new(Id(0), "Body");
    body.kind = ObjKind::Mesh(MeshInst {
        mesh: mid,
        skin: None,
        morph: vec![],
        outline: None,
    });
    tx.add_object(body).unwrap();
    tx.commit().unwrap();

    // add part=biped_rig
    let added = add_part(
        &mut scene,
        dir,
        "biped_rig",
        &[],
        &AddOpts {
            name: Some("Hero".into()),
            ..Default::default()
        },
    )
    .unwrap();
    println!("{}", added.summary(scene.rev));
    // The agent moves each landmark onto the mesh (here: the mesh is the BoneDry proxy ×1.2).
    let moves: Vec<(Id, kiln_ir::Transform)> = scene
        .objects
        .iter()
        .filter(|o| o.parent == Some(added.object))
        .map(|o| {
            let mut xf = o.xf;
            xf.pos = xf.pos.map(|c| c * SCALE);
            (o.id, xf)
        })
        .collect();
    let mut tx = scene.begin();
    for (id, xf) in moves {
        tx.set_xf(id, xf).unwrap();
    }
    tx.commit().unwrap();

    let t0 = std::time::Instant::now();
    let rig = rigs::scene_rig(&scene, "Hero").unwrap();
    let bones = rigs::fit(rig.template, &rig.landmarks, rig.with_optional).unwrap();
    let t_fit = t0.elapsed().as_secs_f64() * 1e3;
    let lines = rigs::rig_lines("Hero", rig.template, &bones);
    let mesh = rigs::scene_mesh(&scene, dir, "Body").unwrap();
    let t1 = std::time::Instant::now();
    let (arm, w) = rigs::bind(&bones, &rig.world, &mesh.verts, &mesh.polys).unwrap();
    let t_bind = t1.elapsed().as_secs_f64() * 1e3;

    let names: Vec<String> = arm.bones.iter().map(|b| b.def.name.clone()).collect();
    let mut chans = vec![Channel::default(); arm.bones.len()];
    for (bone, deg) in POSE {
        let i = arm.find(bone).unwrap();
        chans[i].rot = Rot::Euler(deg.map(f32::to_radians), EulerOrder::Xyz);
    }
    let t2 = std::time::Instant::now();
    let pose = Rig::new(arm.clone())
        .evaluate(&chans, &rig.world, &[])
        .unwrap();
    let to_arm = inv4(&rig.world);
    let posed = armature_deform(&mesh.verts, &w, &pose, &to_arm);
    let t_pose = t2.elapsed().as_secs_f64() * 1e3;
    let rigid: kiln_rig::Weights = w
        .iter()
        .map(|vw| {
            vw.iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|e| vec![(e.0, 1.0)])
                .unwrap_or_default()
        })
        .collect();
    let posed_rigid = armature_deform(&mesh.verts, &rigid, &pose, &to_arm);

    let out = json!({
        "verts": mesh.verts,
        "polys": mesh.polys,
        "bones": bones.iter().map(|b| json!({
            "name": b.name, "parent": b.parent, "head": b.head, "tail": b.tail,
            "roll": b.roll, "connect": b.connect,
        })).collect::<Vec<_>>(),
        "pose": POSE.iter().map(|(b, d)| json!({"bone": b, "euler_deg": d})).collect::<Vec<_>>(),
        "kiln_weights": w.iter().map(|vw| vw.iter().map(|(b, x)| json!([names[*b as usize], x])).collect::<Vec<_>>()).collect::<Vec<_>>(),
        "kiln_posed": posed,
        "rigid_posed": posed_rigid,
        "rig_lines": lines,
        "kiln_ms": {"fit": t_fit, "bind": t_bind, "pose_deform": t_pose},
    });
    std::fs::write(&args[1], out.to_string()).unwrap();
    println!(
        "{} verts (welded), {} tris, {} bones; fit {t_fit:.3} ms, bind {t_bind:.1} ms, pose+deform {t_pose:.3} ms",
        mesh.verts.len(),
        mesh.polys.len(),
        names.len()
    );
    print!("{lines}");
}

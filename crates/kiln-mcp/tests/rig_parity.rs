//! Rig lowering vs Blender, on the CPU: bone heads / tails, bone-parented object matrices and
//! skinned vertices (world space) against `kiln-rig/parity/bexport.py` output.
//!
//! `KILN_RIG_PARITY=<dir>` with `scene.kiln` (rig lines, e.g. from `tests/rig/blend2kiln.py` +
//! `tests/rig/mkvariant.py`) and `bexport.json` of the source .blend; skipped without it.
use kiln_ir::math::mat4_point;
use kiln_ir::{MeshSrc, ObjKind};
use kiln_mcp::riglower;
use serde_json::Value;
use std::path::PathBuf;

fn v3(v: &Value) -> [f64; 3] {
    [0, 1, 2].map(|i| v[i].as_f64().unwrap())
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[test]
fn rig_parity_vs_blender() {
    let Ok(dir) = std::env::var("KILN_RIG_PARITY") else {
        kiln_skip::skip("KILN_RIG_PARITY not set");
        return;
    };
    let dir = PathBuf::from(dir);
    let src = std::fs::read_to_string(dir.join("scene.kiln")).unwrap();
    let s = kiln_lang::parse(&src).unwrap();
    let b: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("bexport.json")).unwrap()).unwrap();
    let mut assets = kiln_io::glb::Assets::new(&dir);
    let anim = kiln_oracle::Anim::load(&s, &mut assets);
    let mut cache = riglower::RigCache::default();
    let frames: Vec<f32> = b["frames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_f64().unwrap() as f32)
        .collect();
    let (mut bone_err, mut obj_err, mut vert_err, mut nv) = (0f64, 0f64, 0f64, 0usize);
    for (fi, &f) in frames.iter().enumerate() {
        let worlds = anim.pose(&s, f);
        let (posed, warn) = riglower::pose_all(&s, &worlds, f);
        assert!(warn.is_empty(), "{warn:?}");
        for a in b["armatures"].as_array().unwrap() {
            let arm = s
                .objects
                .iter()
                .find(|o| o.name == a["name"].as_str().unwrap())
                .unwrap();
            let p = &posed[&arm.id];
            let fr = &a["frames"][fi];
            for (bi, bone) in a["bones"].as_array().unwrap().iter().enumerate() {
                let i = p.rig.arm.find(bone["name"].as_str().unwrap()).unwrap();
                let (h, t) = p.bone_world(i);
                let f64v = |v: [f32; 3]| v.map(|x| x as f64);
                bone_err = bone_err.max(dist(f64v(h), v3(&fr["head"][bi])));
                bone_err = bone_err.max(dist(f64v(t), v3(&fr["tail"][bi])));
            }
        }
        let (low, warn) = riglower::lowered(&s, &dir, &anim, f, &mut cache);
        assert!(warn.is_empty(), "{warn:?}");
        let lw = anim.pose(&low, f);
        for m in b["meshes"].as_array().unwrap() {
            let o = low
                .objects
                .iter()
                .find(|o| o.name == m["name"].as_str().unwrap())
                .unwrap();
            let w = lw[&o.id];
            let bw = &m["frames"][fi]["world"];
            if m["parent_bone"].is_string() {
                for c in 0..4 {
                    for r in 0..3 {
                        let e = (w[r][c] - bw[c][r].as_f64().unwrap()).abs();
                        obj_err = obj_err.max(e);
                    }
                }
                continue;
            }
            // skinned: kiln vertices (split per corner) matched to Blender's by rest position
            let ObjKind::Mesh(mi) = &o.kind else {
                panic!("{} not a mesh", o.name)
            };
            let mesh = low.meshes.iter().find(|x| x.id == mi.mesh).unwrap();
            let MeshSrc::Inline(d) = &mesh.src else {
                panic!("{} not lowered", o.name)
            };
            let so = s.objects.iter().find(|x| x.id == o.id).unwrap();
            let rw = s.world_matrices()[&o.id];
            let (rest, _) = cache.mesh(&s, &dir, so, &rw).unwrap();
            let bw4: kiln_ir::math::Mat4 =
                std::array::from_fn(|r| std::array::from_fn(|c| bw[c][r].as_f64().unwrap()));
            let brest: Vec<[f64; 3]> = m["rest"]
                .as_array()
                .unwrap()
                .chunks(3)
                .map(|c| mat4_point(&bw4, [0, 1, 2].map(|i| c[i].as_f64().unwrap())))
                .collect();
            let bv: Vec<[f64; 3]> = m["frames"][fi]["verts"]
                .as_array()
                .unwrap()
                .chunks(3)
                .map(|c| [0, 1, 2].map(|i| c[i].as_f64().unwrap()))
                .collect();
            for (pr, rp) in d.prims.iter().zip(&rest.prims) {
                for (v, r) in pr.positions.iter().zip(&rp.positions) {
                    let r = mat4_point(&w, r.map(|x| x as f64));
                    let j = (0..brest.len())
                        .min_by(|&a, &b| dist(brest[a], r).total_cmp(&dist(brest[b], r)))
                        .unwrap();
                    let kw = mat4_point(&w, v.map(|x| x as f64));
                    vert_err = vert_err.max(dist(kw, bv[j]));
                    nv += 1;
                }
            }
        }
    }
    eprintln!(
        "rig parity: {} frames, bones max {bone_err:.2e} m, bone-parented objects max {obj_err:.2e}, {nv} skinned vertices max {vert_err:.2e} m",
        frames.len()
    );
    assert!(bone_err < 1e-4 && obj_err < 1e-4 && vert_err < 1e-4);
}

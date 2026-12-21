//! `kiln_io::bounds` (bbox only: glTF accessor min/max, no BVH) against the oracle's exact
//! per-vertex bounds, for primitives and for the same scene after a glb round trip.
use kiln_io::glb::Assets;
use kiln_oracle::{Anim, Geo, MeshCache};
use std::path::{Path, PathBuf};

const SRC: &str = "kiln 1
scene b
mat m base=0.5,0.5,0.5
mesh box cube size=1 mat=m
mesh tube cylinder r=0.25 depth=2 mat=m
obj Floor mesh=box pos=0,0,-0.5 scale=4,4,1
obj Crate mesh=box pos=1,0.5,0.5 scale=0.5,1,0.5
obj Pole mesh=tube pos=-1,0,1 rot=0,0,30 parent=Crate
";

fn check(s: &kiln_ir::Scene, dir: &Path) {
    let b = kiln_io::bounds::bounds(s, dir);
    let mut a = Assets::new(dir);
    let anim = Anim::load(s, &mut a);
    let mut cache = MeshCache::new(dir);
    let g = Geo::build(s, &anim, &mut cache, 0);
    assert_eq!((b.len(), g.insts.len()), (3, 3), "{:?}", g.warnings);
    for i in &g.insts {
        let bb = b[&i.id];
        let (emin, emax) = (i.bb.min.map(|x| x as f64), i.bb.max.map(|x| x as f64));
        let rotated = i.name == "Pole";
        for k in 0..3 {
            let (lo, hi) = (bb[0][k], bb[1][k]);
            assert!(
                lo <= emin[k] + 1e-4 && hi >= emax[k] - 1e-4,
                "{} axis {k}: {bb:?} vs {:?}",
                i.name,
                i.bb
            );
            if !rotated {
                assert!(
                    (lo - emin[k]).abs() < 1e-4 && (hi - emax[k]).abs() < 1e-4,
                    "{} axis {k}",
                    i.name
                );
            }
        }
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn bounds_match_oracle_for_prims_and_glb() {
    let s = kiln_lang::parse(SRC).unwrap();
    let d = tmp("bounds");
    check(&s, &d);
    let mut assets = Assets::new(&d);
    kiln_io::export::export_glb(&s, &mut assets, &d.join("scene.glb")).unwrap();
    // the same meshes as glb references (`scene.glb#<node>`): accessor min/max path
    let mut t = s.clone();
    for m in &mut t.meshes {
        let user = s
            .objects
            .iter()
            .find(|o| matches!(&o.kind, kiln_ir::ObjKind::Mesh(mi) if mi.mesh == m.id))
            .unwrap();
        m.src = kiln_ir::MeshSrc::Ref(kiln_ir::AssetRef::parse(&format!(
            "scene.glb#{}",
            user.name
        )));
    }
    check(&t, &d);
}

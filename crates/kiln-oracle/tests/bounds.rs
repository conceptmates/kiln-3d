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

/// `vis` keys decide over `hide=`, both ways.
#[test]
fn vis_keys_win_over_hide() {
    let s = kiln_lang::parse(&format!("{SRC}clip c\ntrack c Crate.vis step 0:0 5:1\ntrack c Floor.vis step 0:1 5:0\n").replace("0.5,1,0.5\n", "0.5,1,0.5 hide=true\n")).unwrap();
    let anim = Anim::load(&s, &mut Assets::new("."));
    let mut cache = MeshCache::new(Path::new("."));
    for (f, crate_, floor) in [(1, false, true), (6, true, false)] {
        let g = Geo::build(&s, &anim, &mut cache, f);
        let has = |n: &str| g.insts.iter().any(|i| i.name == n);
        assert_eq!((has("Crate"), has("Floor")), (crate_, floor), "frame {f}");
    }
}

/// A box that was kept is the box a new look gives, also after its object moved or got another mesh.
#[test]
fn kept_boxes_are_the_right_ones() {
    let scene = |a: &str, m: &str| {
        kiln_lang::parse(&format!("kiln 1\nscene s\nmesh b cube size=1\nmesh c sphere r=2\nobj A mesh={m} {a}\nobj B mesh=b pos=4,0,0 rot=10,20,30\n")).unwrap()
    };
    let mut kept = kiln_oracle::MeshCache::new(".");
    for (a, m) in [("", "b"), ("pos=1,2,3", "b"), ("pos=1,2,3 rot=0,0,45", "b"), ("pos=1,2,3 rot=0,0,45", "c"), ("", "b")] {
        let s = scene(a, m);
        let boxes = |c: &mut kiln_oracle::MeshCache| kiln_oracle::Geo::build(&s, &kiln_oracle::Anim::default(), c, 0).insts.iter().map(|i| i.bb).collect::<Vec<_>>();
        assert_eq!(boxes(&mut kept), boxes(&mut kiln_oracle::MeshCache::new(".")), "{a} {m}");
    }
}

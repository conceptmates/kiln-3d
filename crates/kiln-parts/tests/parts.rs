//! kiln-parts correctness: bboxes match params, solids are watertight/manifold by Sculta's own checks,
//! GLBs import through kiln-io (normals, UVs, one primitive per slot, Z-up), scenes round-trip through
//! `.kiln` text, outputs and hashes are deterministic, the GLB cache is reused.
use kiln_parts::params::split_kv;
use kiln_parts::{add_part, catalog, find, make, AddOpts, Kind};
use std::path::PathBuf;

fn kv(s: &[&str]) -> Vec<(String, String)> {
    split_kv(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>()).unwrap()
}

fn tmpdir(tag: &str) -> PathBuf {
    let base = std::env::var_os("KILN_PARTS_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let d = base.join(format!("kiln-parts-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn size(name: &str, args: &[&str]) -> [f64; 3] {
    let m = make(name, &kv(args)).unwrap();
    let bb = m.mesh.aabb();
    assert!(
        bb.min.z.abs() < 1e-9,
        "{name} does not sit on z=0 ({})",
        bb.min.z
    );
    [
        bb.max.x - bb.min.x,
        bb.max.y - bb.min.y,
        bb.max.z - bb.min.z,
    ]
}

fn close(name: &str, got: [f64; 3], want: [Option<f64>; 3], tol: f64) {
    for (i, w) in want.iter().enumerate() {
        if let Some(w) = w {
            assert!(
                (got[i] - w).abs() <= tol,
                "{name}: axis {i} size {} != {w} (tol {tol})",
                got[i]
            );
        }
    }
}

const MM: f64 = 0.001;

#[test]
fn bboxes_match_params() {
    close(
        "table",
        size("table", &["w=1.2", "d=0.6", "h=0.75"]),
        [Some(1.2), Some(0.6), Some(0.75)],
        MM,
    );
    close(
        "table",
        size("table", &["w=1.8", "d=0.9", "h=0.72"]),
        [Some(1.8), Some(0.9), Some(0.72)],
        MM,
    );
    close(
        "table round",
        size("table", &["shape=round", "w=1.0", "h=0.7"]),
        [Some(1.0), Some(1.0), Some(0.7)],
        MM,
    );
    close(
        "cube",
        size("cube", &["w=2", "d=0.5", "h=0.25"]),
        [Some(2.0), Some(0.5), Some(0.25)],
        MM,
    );
    close(
        "cube bevel",
        size("cube", &["bevel=0.05"]),
        [Some(1.0), Some(1.0), Some(1.0)],
        MM,
    );
    close(
        "plane",
        size("plane", &["w=3", "d=1.5"]),
        [Some(3.0), Some(1.5), Some(0.0)],
        MM,
    );
    close(
        "sphere",
        size("sphere", &["r=0.3"]),
        [Some(0.6), Some(0.6), Some(0.6)],
        MM,
    );
    close(
        "ico",
        size("ico", &["r=0.3"]),
        [None, None, Some(0.6)],
        0.02,
    );
    close(
        "cylinder",
        size("cylinder", &["r=0.2", "h=0.7"]),
        [Some(0.4), Some(0.4), Some(0.7)],
        MM,
    );
    close(
        "cone",
        size("cone", &["r1=0.3", "h=0.5"]),
        [Some(0.6), Some(0.6), Some(0.5)],
        MM,
    );
    close(
        "torus",
        size("torus", &["r=0.4", "minor=0.1"]),
        [Some(1.0), Some(1.0), Some(0.2)],
        MM,
    );
    close(
        "capsule",
        size("capsule", &["r=0.1", "h=0.6"]),
        [Some(0.2), Some(0.2), Some(0.6)],
        MM,
    );
    close(
        "text3d",
        size("text3d", &["size=0.3", "depth=0.05"]),
        [None, Some(0.05), Some(0.3)],
        0.003,
    );
    close(
        "chair",
        size("chair", &["w=0.5", "d=0.48", "h=0.95"]),
        [Some(0.5), Some(0.48), Some(0.95)],
        MM,
    );
    close(
        "shelf",
        size("shelf", &["w=1.0", "d=0.35", "h=2.0"]),
        [Some(1.0), Some(0.35), Some(2.0)],
        MM,
    );
    close(
        "box_lid",
        size("box_lid", &["w=0.4", "d=0.25", "h=0.2"]),
        [Some(0.4), Some(0.25), Some(0.2)],
        MM,
    );
    close(
        "bottle",
        size("bottle", &["h=0.3"]),
        [None, None, Some(0.3)],
        MM,
    );
    close(
        "drinking_glass",
        size("drinking_glass", &["r=0.05", "h=0.15"]),
        [Some(0.1), Some(0.1), Some(0.15)],
        MM,
    );
    close(
        "mug",
        size("mug", &["r=0.05", "h=0.1"]),
        [None, Some(0.1), Some(0.1)],
        MM,
    );
    close(
        "plate",
        size("plate", &["r=0.15", "h=0.025"]),
        [Some(0.3), Some(0.3), Some(0.025)],
        MM,
    );
    close(
        "picture_frame",
        size("picture_frame", &["w=0.5", "h=0.7", "depth=0.03"]),
        [Some(0.5), Some(0.03), Some(0.7)],
        MM,
    );
    close(
        "stairs",
        size("stairs", &["w=1.2", "steps=4", "rise=0.2", "run=0.3"]),
        [Some(1.2), Some(1.2), Some(0.8)],
        MM,
    );
    close(
        "door leaf+frame",
        size("door", &["w=0.8", "h=2.0"]),
        [Some(0.8 + 0.124), None, Some(2.062)],
        MM,
    );
    close(
        "window_frame",
        size("window_frame", &["w=1.0", "h=1.2", "depth=0.1"]),
        [Some(1.0), Some(0.1), Some(1.2)],
        MM,
    );
    close(
        "gear",
        size("gear", &["thick=0.04"]),
        [None, None, Some(0.04)],
        MM,
    );
    close(
        "column",
        size("column", &["r=0.2", "h=3.0"]),
        [Some(0.52), Some(0.52), Some(3.0)],
        MM,
    );
    close(
        "podium",
        size("podium", &["w=0.8", "h=0.4"]),
        [Some(0.8), Some(0.8), Some(0.4)],
        MM,
    );
    close(
        "podium 3 tiers",
        size("podium", &["w=0.5", "h=0.45", "tiers=3", "shape=square"]),
        [Some(0.5 * 1.36), Some(0.5 * 1.36), Some(0.45)],
        MM,
    );
    close(
        "phone",
        size("phone", &["w=0.07", "h=0.145"]),
        [Some(0.07), None, Some(0.145)],
        MM,
    );
    close(
        "phone flat",
        size("phone", &["upright=false", "w=0.07", "h=0.145"]),
        [Some(0.07), Some(0.145), None],
        MM,
    );
    close(
        "laptop closed",
        size("laptop", &["open=0", "w=0.3", "d=0.21"]),
        [Some(0.3), Some(0.21), None],
        MM,
    );
    close(
        "laptop",
        size("laptop", &["w=0.34"]),
        [Some(0.34), None, None],
        MM,
    );
    close(
        "sign",
        size("sign", &["w=2", "h=1", "post=1.5"]),
        [Some(2.0), None, Some(2.5)],
        MM,
    );
    close(
        "sign ground",
        size("sign", &["w=2", "h=1", "post=0"]),
        // The face panel stands 1.5 mm proud of the 50 mm panel.
        [Some(2.0), Some(0.0515), Some(1.0)],
        MM,
    );
    // pipe: start leg + bend radius + outer radius, straight leg along +X.
    close(
        "pipe_elbow",
        size("pipe_elbow", &["r=0.05", "bend_r=0.12", "leg=0.15"]),
        [
            Some(0.05 + 0.12 + 0.15),
            Some(0.1),
            Some(0.15 + 0.12 + 0.05),
        ],
        MM,
    );
    close(
        "pipe straight",
        size("pipe_elbow", &["bend=0", "leg=0.2"]),
        [Some(0.1), Some(0.1), Some(0.4)],
        MM,
    );
}

#[test]
fn every_part_is_watertight_and_manifold() {
    for d in catalog() {
        let m = kiln_parts::make_with(d, kiln_parts::params::defaults(d.params)).unwrap();
        assert!(m.warnings.is_empty(), "{}: {:?}", d.name, m.warnings);
        let inv = m.invariants();
        assert_eq!(inv.non_manifold_edges, 0, "{}", d.name);
        assert_eq!(inv.non_manifold_verts, 0, "{}", d.name);
        assert_eq!(inv.nan_verts, 0, "{}", d.name);
        assert_eq!(inv.degenerate_faces, 0, "{}", d.name);
        if d.solid {
            assert!(
                inv.is_valid_solid(),
                "{}: {}",
                d.name,
                inv.summary_line(d.name)
            );
            assert!(
                !sculta_core::boolean::has_overlapping_components(&m.mesh),
                "{}: shells overlap",
                d.name
            );
        }
        // UVs on every face corner, one material per used slot.
        assert!(
            m.mesh.faces.iter().all(|f| f.uvs.len() == f.verts.len()),
            "{}",
            d.name
        );
        assert_eq!(m.mesh.materials.len(), m.slots.len(), "{}", d.name);
    }
}

#[test]
fn variants_stay_valid() {
    let cases: &[(&str, &[&str])] = &[
        ("table", &["shape=round", "w=0.9"]),
        ("table", &["round=0.1", "leg=0.08"]),
        ("chair", &["h=0.45"]),
        ("shelf", &["n=8", "back=false"]),
        ("box_lid", &["state=beside"]),
        ("box_lid", &["state=off"]),
        ("bottle", &["cap=0", "label=false"]),
        ("mug", &["handle=false"]),
        ("desk_lamp", &["tilt=10", "reach=0.4"]),
        ("door", &["panels=0", "frame=false"]),
        ("window_frame", &["cols=3", "rows=1"]),
        ("gear", &["teeth=40", "upright=true", "bore=0"]),
        ("pipe_elbow", &["bend=45"]),
        ("pipe_elbow", &["bend=180", "leg=0"]),
        ("podium", &["shape=hex", "tiers=2"]),
        ("laptop", &["open=0"]),
        ("laptop", &["open=135"]),
        ("sign", &["posts=1"]),
        ("cube", &["bevel=0.1", "bseg=4"]),
        ("text3d", &["text=Hello World 2026"]),
    ];
    for (name, args) in cases {
        let m = make(name, &kv(args)).unwrap_or_else(|e| panic!("{name} {args:?}: {e}"));
        let inv = m.invariants();
        assert!(
            inv.is_valid_solid(),
            "{name} {args:?}: {}",
            inv.summary_line(name)
        );
        assert!(m.warnings.is_empty(), "{name} {args:?}: {:?}", m.warnings);
    }
}

#[test]
fn deterministic_bytes_and_hashes() {
    for d in catalog() {
        let p = kiln_parts::params::defaults(d.params);
        let a = kiln_parts::make_with(d, p.clone()).unwrap().glb().unwrap();
        let b = kiln_parts::make_with(d, p).unwrap().glb().unwrap();
        assert_eq!(a, b, "{} GLB bytes differ between runs", d.name);
    }
    // Golden: the content hash of a default cube must never drift without a GEN_VERSION bump.
    let cube = make("cube", &[]).unwrap();
    assert_eq!(cube.hash(), "720f6e3bf7b34acb");
    assert_eq!(cube.key(), "cube?bevel=0&bseg=3&d=1&h=1&w=1");
    // Equal values name the same instance; key order and number spelling do not matter.
    let a = make("table", &kv(&["w=1.20", "d=0.6"])).unwrap();
    let b = make("table", &kv(&["d=.6", "w=1.2"])).unwrap();
    assert_eq!(a.hash(), b.hash());
    assert_ne!(a.hash(), make("table", &kv(&["w=1.21"])).unwrap().hash());
}

#[test]
fn glbs_import_through_kiln_io() {
    let dir = tmpdir("io");
    for d in catalog() {
        let p = kiln_parts::params::defaults(d.params);
        let made = kiln_parts::make_with(d, p.clone()).unwrap();
        let ens = kiln_parts::ensure_glb(&dir, d, &p).unwrap();
        assert_eq!(ens.slots, made.slots, "{}", d.name);
        // Full importer: one mesh object.
        let imp = kiln_io::import::import_gltf(&ens.path, &Default::default()).unwrap();
        assert_eq!(imp.scene.meshes.len(), 1, "{}", d.name);
        // Mesh loader (the path renderers use): Z-up arrays with normals and UVs, one prim per slot.
        let mut assets = kiln_io::glb::Assets::new(&dir);
        let r = kiln_ir::AssetRef::parse(&format!("{}#mesh:@0", ens.rel));
        let md = kiln_io::load::mesh_data(&mut assets, &r).unwrap();
        assert_eq!(md.prims.len(), made.slots.len(), "{}", d.name);
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for pr in &md.prims {
            assert_eq!(pr.normals.len(), pr.positions.len(), "{} normals", d.name);
            assert_eq!(pr.uv0.len(), pr.positions.len(), "{} uvs", d.name);
            for q in &pr.positions {
                for i in 0..3 {
                    lo[i] = lo[i].min(q[i]);
                    hi[i] = hi[i].max(q[i]);
                }
            }
        }
        let bb = made.mesh.aabb();
        let want = [
            [bb.min.x, bb.min.y, bb.min.z],
            [bb.max.x, bb.max.y, bb.max.z],
        ];
        for i in 0..3 {
            assert!(
                (lo[i] as f64 - want[0][i]).abs() < 1e-4,
                "{} min[{i}]",
                d.name
            );
            assert!(
                (hi[i] as f64 - want[1][i]).abs() < 1e-4,
                "{} max[{i}]",
                d.name
            );
        }
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn scene_roundtrips_through_kiln_text() {
    let dir = tmpdir("rt");
    let mut s = kiln_ir::Scene::new("parts_rt");
    {
        let mut tx = s.begin();
        let mut m = kiln_ir::Material::new(kiln_ir::Id(0), "oak");
        m.base = [0.5, 0.3, 0.1, 1.0];
        tx.add_material(m).unwrap();
        tx.commit().unwrap();
    }
    let rev0 = s.rev;
    let o = AddOpts {
        name: Some("Table".into()),
        pos: [1.0, 2.0, 0.0],
        rot_deg: [0.0, 0.0, 30.0],
        mats: vec![("top".into(), "oak".into())],
        ..Default::default()
    };
    let a = add_part(&mut s, &dir, "table", &kv(&["w=1.4"]), &o).unwrap();
    assert_eq!(s.rev, rev0 + 1, "one transaction = one rev");
    assert!(!a.changes.is_empty());
    assert_eq!(
        a.slot_mats,
        vec![
            ("top".into(), "oak".into()),
            ("legs".into(), "table_legs".into())
        ]
    );
    assert_eq!(a.mats_created, vec!["table_legs".to_string()]);
    // Same part again: GLB cached, mesh shared.
    let b = add_part(
        &mut s,
        &dir,
        "table",
        &kv(&["w=1.4"]),
        &AddOpts {
            mats: o.mats.clone(),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(b.glb_cached && b.mesh_reused && b.mesh == a.mesh);
    assert_eq!(b.name, "table");
    for part in ["mug", "laptop", "desk_lamp", "text3d", "podium"] {
        add_part(
            &mut s,
            &dir,
            part,
            &[],
            &AddOpts {
                pos: [0.0, 0.0, 0.75],
                ..Default::default()
            },
        )
        .unwrap();
    }
    let t1 = kiln_lang::print(&s);
    let back = kiln_lang::parse(&t1).unwrap();
    let t2 = kiln_lang::print(&back);
    assert_eq!(t1, t2, "print -> parse -> print must be identical");
    // Structural equality of what parts add (ids are reassigned by name on parse).
    assert_eq!(back.meshes.len(), s.meshes.len());
    for (m0, m1) in s.meshes.iter().zip(&back.meshes) {
        assert_eq!(m0.name, m1.name);
        assert_eq!(m0.src, m1.src);
        assert_eq!(m0.extras, m1.extras);
        let n0: Vec<_> = m0
            .mats
            .iter()
            .map(|i| {
                s.materials
                    .iter()
                    .find(|m| m.id == *i)
                    .unwrap()
                    .name
                    .clone()
            })
            .collect();
        let n1: Vec<_> = m1
            .mats
            .iter()
            .map(|i| {
                back.materials
                    .iter()
                    .find(|m| m.id == *i)
                    .unwrap()
                    .name
                    .clone()
            })
            .collect();
        assert_eq!(n0, n1);
    }
    for (o0, o1) in s.objects.iter().zip(&back.objects) {
        assert_eq!(o0.name, o1.name);
        assert_eq!(o0.src, o1.src);
        for i in 0..3 {
            assert!((o0.xf.pos[i] - o1.xf.pos[i]).abs() < 1e-6);
            assert!((o0.xf.rot[i] - o1.xf.rot[i]).abs() < 1e-5);
        }
    }
    for (m0, m1) in s.materials.iter().zip(&back.materials) {
        assert_eq!(m0.name, m1.name);
        assert_eq!(m0.base, m1.base, "{}", m0.name);
        assert_eq!(m0.emit_strength, m1.emit_strength, "{}", m0.name);
    }
    // The text names the part GLB and its slots.
    assert!(t1.contains("assets/parts/table-"), "{t1}");
    assert!(t1.contains("\"slots\""), "{t1}");
    assert!(s.object(a.object).unwrap().src.as_ref().unwrap().frag == "node:@0");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn structured_errors() {
    let mut s = kiln_ir::Scene::new("e");
    let dir = tmpdir("err");
    let e = |r: Result<kiln_parts::Added, kiln_parts::PartError>| r.unwrap_err().code;
    assert_eq!(
        e(add_part(&mut s, &dir, "ottoman", &[], &Default::default())),
        "unknown_part"
    );
    assert_eq!(
        e(add_part(
            &mut s,
            &dir,
            "table",
            &kv(&["wid=1"]),
            &Default::default()
        )),
        "unknown_param"
    );
    assert_eq!(
        e(add_part(
            &mut s,
            &dir,
            "table",
            &kv(&["w=99"]),
            &Default::default()
        )),
        "out_of_range"
    );
    assert_eq!(
        e(add_part(
            &mut s,
            &dir,
            "table",
            &kv(&["w=abc"]),
            &Default::default()
        )),
        "bad_value"
    );
    let bad_slot = AddOpts {
        mats: vec![("seat".into(), "x".into())],
        ..Default::default()
    };
    assert_eq!(
        e(add_part(&mut s, &dir, "table", &[], &bad_slot)),
        "unknown_slot"
    );
    let bad_mat = AddOpts {
        mats: vec![("top".into(), "nope".into())],
        ..Default::default()
    };
    assert_eq!(
        e(add_part(&mut s, &dir, "table", &[], &bad_mat)),
        "unknown_material"
    );
    let named = AddOpts {
        name: Some("T".into()),
        ..Default::default()
    };
    add_part(&mut s, &dir, "table", &[], &named).unwrap();
    assert_eq!(
        e(add_part(&mut s, &dir, "table", &[], &named)),
        "name_taken"
    );
    assert_eq!(
        make("text3d", &kv(&["text=héllo"])).err().unwrap().code,
        "geometry"
    );
    assert_eq!(
        make("capsule", &kv(&["r=0.5", "h=0.5"]))
            .err()
            .unwrap()
            .code,
        "geometry"
    );
    // Errors do not touch the scene: one successful add = one rev.
    assert_eq!(s.rev, 1);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn catalog_is_complete_and_described() {
    let prims = catalog()
        .iter()
        .filter(|d| d.kind == Kind::Primitive)
        .count();
    let parts = catalog().iter().filter(|d| d.kind == Kind::Part).count();
    assert_eq!((prims, parts), (9, 28));
    let mut names: Vec<_> = catalog().iter().map(|d| d.name).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), catalog().len(), "names are unique");
    for d in catalog() {
        assert!(!d.desc.is_empty() && !d.slots.is_empty());
        let schema = kiln_parts::params::schema(d.params);
        assert_eq!(
            schema["properties"].as_object().unwrap().len(),
            d.params.len()
        );
        assert_eq!(find(d.name).unwrap().name, d.name);
    }
}

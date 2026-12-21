//! The three shipped examples, end to end: array (WASM), scatter (Python plugin) and
//! align_to_floor (plain script). Each lands as one transaction with a rev bump.
mod common;
use common::*;
use kiln_ir::{Kind, Scene};
use kiln_plugin::*;
use serde_json::json;
use std::path::{Path, PathBuf};

fn examples_host() -> Host {
    let reg = Registry::discover(&[(examples(), Origin::Dir)]);
    assert!(reg.broken.is_empty(), "{:?}", reg.broken);
    Host::new(reg, HostConfig::default())
}

fn pos(s: &Scene, name: &str) -> [f32; 3] {
    s.object(
        s.find(Kind::Object, name)
            .unwrap_or_else(|| panic!("no {name}")),
    )
    .unwrap()
    .xf
    .pos
}

fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
}

#[test]
fn listing_is_compact() {
    let d = examples_host().describe();
    assert_eq!(d.lines().count(), 3, "{d}");
    assert!(
        d.contains("array sel count:int=2 offset:vec3=1,0,0 relative:bool=false |"),
        "{d}"
    );
    assert!(
        d.contains("scatter source:str target:str count:int=10"),
        "{d}"
    );
    assert!(d.contains("align_to_floor sel z:num=0 |"), "{d}");
    assert!(d.len() < 600, "{} bytes", d.len());
}

#[test]
fn array_wasm_duplicates_along_offset() {
    let mut h = examples_host();
    let mut s = scene();
    let out = h
        .run(
            &mut s,
            Path::new("."),
            "array",
            &json!({"count": 3, "offset": [0, 0, 1]}),
            Some("Box"),
        )
        .unwrap();
    assert_eq!((out.changes.from, out.changes.to, s.rev), (0, 1, 1));
    assert_eq!(out.edits, 3);
    for (i, z) in [(1, 2.3), (2, 3.3), (3, 4.3)] {
        assert!(near(pos(&s, &format!("Box.{i:03}")), [0.0, 0.0, z]));
    }
    // Relative offset: steps of the Ball's bbox width (0.5).
    let out = h
        .run(
            &mut s,
            Path::new("."),
            "array.array",
            &json!({"relative": true, "sel": "Ball"}),
            None,
        )
        .unwrap();
    assert_eq!(out.changes.to, 2);
    assert!(near(pos(&s, "Ball.001"), [3.5, 0.0, 2.0]));
    assert!(near(pos(&s, "Ball.002"), [4.0, 0.0, 2.0]));
    // The copies are linked duplicates (same mesh) and survive print -> parse.
    let back = kiln_lang::parse(&kiln_lang::print(&s)).unwrap();
    assert_eq!(back.rev, 2);
    assert_eq!(back.objects.len(), s.objects.len());
    // Errors: selection required, args validated.
    let e = h
        .run(&mut s, Path::new("."), "array", &json!({}), None)
        .unwrap_err();
    assert_eq!(e[0].code, "E_SEL");
    let e = h
        .run(
            &mut s,
            Path::new("."),
            "array",
            &json!({"count": 0}),
            Some("Box"),
        )
        .unwrap_err();
    assert_eq!(
        (e[0].code, e[0].msg.as_str()),
        ("E_ARG", "args.count: must be >= 1")
    );
    assert!(e[0].hint.starts_with("args: count:int=2"));
    let e = h
        .run(
            &mut s,
            Path::new("."),
            "array",
            &json!({"cnt": 2}),
            Some("Box"),
        )
        .unwrap_err();
    assert!(e[0].msg.contains("unknown arg"), "{}", e[0]);
}

#[test]
fn scatter_python_is_deterministic_and_on_top() {
    let mut h = examples_host();
    let args = json!({"source": "Box", "target": "Table", "count": 5, "seed": 3, "rotate": false});
    let mut a = scene();
    let out = h
        .run(&mut a, Path::new("."), "scatter", &args, None)
        .unwrap();
    assert_eq!((out.changes.to, out.edits), (1, 5));
    let mut b = scene();
    h.run(&mut b, Path::new("."), "scatter", &args, None)
        .unwrap();
    assert_eq!(
        kiln_lang::print(&a),
        kiln_lang::print(&b),
        "same seed, same scene"
    );
    for i in 1..=5 {
        let p = pos(&a, &format!("Box.{i:03}"));
        // Box bottom (pos.z - 0.5) on the table top (0.8); footprint inside the table.
        assert!((p[2] - 1.3).abs() < 1e-4, "{p:?}");
        assert!(p[0].abs() <= 0.5 + 1e-4 && p[1].abs() <= 1e-4, "{p:?}");
    }
    let mut c = scene();
    h.run(
        &mut c,
        Path::new("."),
        "scatter",
        &json!({"source": "Box", "target": "Table", "count": 5, "seed": 4}),
        None,
    )
    .unwrap();
    assert_ne!(kiln_lang::print(&a), kiln_lang::print(&c));
    let e = h
        .run(
            &mut c,
            Path::new("."),
            "scatter",
            &json!({"source": "Bx", "target": "Table"}),
            None,
        )
        .unwrap_err();
    assert_eq!(e[0].code, "E_ARG");
    assert!(e[0].hint.contains("Box"), "{}", e[0]);
}

#[test]
fn align_to_floor_script_drops_by_bbox() {
    let script = Plugin::script(&examples().join("align_to_floor.py")).unwrap();
    let mut h = Host::new(Registry::default(), HostConfig::default());
    h.add(script);
    let mut s = scene();
    let out = h
        .run(
            &mut s,
            Path::new("."),
            "align_to_floor",
            &json!({}),
            Some("Ball,Box"),
        )
        .unwrap();
    assert_eq!(out.changes.to, 1);
    assert!(
        near(pos(&s, "Ball"), [3.0, 0.0, 0.25]),
        "{:?}",
        pos(&s, "Ball")
    );
    assert!(near(pos(&s, "Box"), [0.0, 0.0, 0.5]));
    assert!(out.log.starts_with("dropped 2"), "{}", out.log);
    let out = h
        .run(
            &mut s,
            Path::new("."),
            "align_to_floor",
            &json!({"z": 1}),
            Some("Ball"),
        )
        .unwrap();
    assert!(near(pos(&s, "Ball"), [3.0, 0.0, 1.25]));
    assert_eq!(out.changes.to, 2);
}

fn smoke_dir() -> Option<PathBuf> {
    let d = std::env::var_os("KILN_SMOKE_DIR").map(PathBuf::from)?;
    (d.join("product_pbr.kiln").is_file() && d.join("scene.glb").is_file()).then_some(d)
}

/// The real product_pbr scene (glb meshes): run all three, write, re-read, check.
#[test]
fn product_pbr_end_to_end() {
    let Some(src) = smoke_dir() else {
        eprintln!("skipped: KILN_SMOKE_DIR (product_pbr.kiln + scene.glb) not set or incomplete");
        return;
    };
    let d = dir("pbr");
    for f in ["product_pbr.kiln", "scene.glb"] {
        std::fs::copy(src.join(f), d.join(f)).unwrap();
    }
    let path = d.join("product_pbr.kiln");
    let mut s = kiln_lang::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let rev0 = s.rev;
    let n0 = s.objects.len();
    let bottle = pos(&s, "Bottle");
    let mut h = examples_host();
    h.run(
        &mut s,
        &d,
        "array",
        &json!({"count": 3, "offset": [0.25, 0, 0]}),
        Some("Bottle"),
    )
    .unwrap();
    h.run(
        &mut s,
        &d,
        "scatter",
        &json!({"source": "PlasticBlock", "target": "TableTop", "count": 4, "seed": 7}),
        None,
    )
    .unwrap();
    let script = Plugin::script(&examples().join("align_to_floor.py")).unwrap();
    h.add(script);
    h.run(
        &mut s,
        &d,
        "align_to_floor",
        &json!({}),
        Some("Glass,Bottle"),
    )
    .unwrap();
    std::fs::write(&path, kiln_lang::print(&s)).unwrap();

    let back = kiln_lang::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(back.rev, rev0 + 3);
    assert_eq!(back.objects.len(), n0 + 7);
    assert!(near(
        pos(&back, "Bottle.003"),
        [bottle[0] + 0.75, bottle[1], bottle[2]]
    ));
    let b = Bounds::compute(&back, &d);
    for n in ["Bottle", "Glass"] {
        let bb = b.bb[&back.find(Kind::Object, n).unwrap()];
        assert!(bb[2].abs() < 1e-3, "{n} min z {}", bb[2]);
    }
    let top = b.bb[&back.find(Kind::Object, "TableTop").unwrap()][5];
    for i in 1..=4 {
        let bb = b.bb[&back
            .find(Kind::Object, &format!("PlasticBlock.{i:03}"))
            .unwrap()];
        assert!(
            (bb[2] - top).abs() < 1e-3,
            "block {i} bottom {} vs table top {top}",
            bb[2]
        );
    }
}

/// Relative roots (`--dir plugins/examples`) must still give the Python child an absolute entry.
#[test]
fn relative_root_works_for_python() {
    let reg = Registry::discover(&[(PathBuf::from("../../plugins/examples"), Origin::Dir)]);
    assert!(reg.get("scatter").unwrap().dir.is_absolute());
    let mut h = Host::new(reg, HostConfig::default());
    let mut s = scene();
    let args = json!({"source": "Box", "target": "Table", "count": 2});
    assert_eq!(
        h.run(&mut s, Path::new("."), "scatter", &args, None)
            .unwrap()
            .edits,
        2
    );
}

#[test]
fn relative_wasm_cache_dir_is_accepted() {
    // wasmtime rejects relative cache dirs; the host must resolve them (bug found by the macOS check).
    let reg = Registry::discover(&[(examples(), Origin::Dir)]);
    let rel = PathBuf::from("../../target/kp-test-relcache");
    Host::new(
        reg,
        HostConfig {
            cache_dir: Some(rel),
            ..Default::default()
        },
    )
    .load("array")
    .expect("a relative wasm cache dir must be accepted");
}

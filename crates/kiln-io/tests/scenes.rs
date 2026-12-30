//! Real-scene round trips (gated: set `KILN_SCENES` to the Phase 0 root, optionally `KILN_OUT`).
//!
//! glb + extras.json -> IR -> .kiln -> IR (exact) -> glb + extras.json -> IR (approx, incl. mesh,
//! skin and animation data). Every canonical .kiln must match the GBNF grammar. Writes `report.md`.
use kiln_io::glb::Assets;
use kiln_io::import::{import_gltf, ImportOpts};
use kiln_ir::*;
use serde_json::Value;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 2e-5 + 2e-5 * a.abs().max(b.abs())
}

fn quat_of(rot: &Value) -> Option<[f64; 4]> {
    let r: Vec<f64> = rot.as_array()?.iter().filter_map(Value::as_f64).collect();
    Some(math::euler_to_quat([r[0], r[1], r[2]]))
}

/// Approximate structural comparison; transforms compare rotations as quaternions.
fn approx(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    if out.len() >= 8 {
        return;
    }
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            if !close(x.as_f64().unwrap(), y.as_f64().unwrap()) {
                out.push(format!("{path}: {x} != {y}"));
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                out.push(format!("{path}: len {} != {}", x.len(), y.len()));
                return;
            }
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                approx(p, q, &format!("{path}[{i}]"), out);
            }
        }
        (Value::Object(x), Value::Object(y)) => {
            if x.contains_key("rot") && x.contains_key("pos") && x.contains_key("scale") {
                let (p, q) = (quat_of(&x["rot"]).unwrap(), quat_of(&y["rot"]).unwrap());
                let d: f64 = (0..4).map(|i| p[i] * q[i]).sum();
                if d.abs() < 1.0 - 1e-9 {
                    out.push(format!("{path}.rot: {} != {}", x["rot"], y["rot"]));
                }
                approx(&x["pos"], &y["pos"], &format!("{path}.pos"), out);
                approx(&x["scale"], &y["scale"], &format!("{path}.scale"), out);
                return;
            }
            for k in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                let (p, q) = (
                    x.get(k).unwrap_or(&Value::Null),
                    y.get(k).unwrap_or(&Value::Null),
                );
                approx(p, q, &format!("{path}.{k}"), out);
            }
        }
        _ => {
            if a != b {
                out.push(format!("{path}: {a} != {b}"));
            }
        }
    }
}

/// IR as JSON without asset file paths, fragments, bind maps and id counters (checked via data).
fn norm(s: &Scene) -> Value {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(m) => {
                if m.contains_key("file") && m.contains_key("frag") {
                    m.remove("file");
                    m.remove("frag");
                }
                m.remove("bind");
                m.remove("next_id");
                m.values_mut().for_each(strip);
            }
            Value::Array(a) => a.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut v = serde_json::to_value(s).unwrap();
    strip(&mut v);
    v
}

fn data_diffs(a: &Scene, aa: &mut Assets, b: &Scene, ab: &mut Assets, out: &mut Vec<String>) {
    for (ma, mb) in a.meshes.iter().zip(&b.meshes) {
        if let (MeshSrc::Ref(ra), MeshSrc::Ref(rb)) = (&ma.src, &mb.src) {
            let da = serde_json::to_value(kiln_io::load::mesh_data(aa, ra).unwrap()).unwrap();
            let db = serde_json::to_value(kiln_io::load::mesh_data(ab, rb).unwrap()).unwrap();
            approx(&da, &db, &format!("mesh {}", ma.name), out);
        }
    }
    for (ca, cb) in a.clips.iter().zip(&b.clips) {
        let (ta, sa) = kiln_io::load::clip_tracks(a, ca, aa).unwrap();
        let (tb, sb) = kiln_io::load::clip_tracks(b, cb, ab).unwrap();
        if sa + sb > 0 {
            out.push(format!("clip {}: {sa}/{sb} channels unresolved", ca.name));
        }
        approx(
            &serde_json::to_value(&ta).unwrap(),
            &serde_json::to_value(&tb).unwrap(),
            &format!("clip {}", ca.name),
            out,
        );
    }
    for (ka, kb) in a.skins.iter().zip(&b.skins) {
        let ia = kiln_io::load::skin_ibm(a, ka, aa).unwrap();
        let ib = kiln_io::load::skin_ibm(b, kb, ab).unwrap();
        approx(
            &serde_json::to_value(ia).unwrap(),
            &serde_json::to_value(ib).unwrap(),
            &format!("skin {}", ka.name),
            out,
        );
    }
}

struct Row {
    name: String,
    bytes: usize,
    lines: usize,
    import_ms: f64,
    parse_ms: f64,
    print_ms: f64,
    export_ms: f64,
    dropped: Vec<String>,
    export_dropped: Vec<String>,
}

fn time<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let t = Instant::now();
    let r = f();
    (r, t.elapsed().as_secs_f64() * 1e3)
}

fn check_text(s: &Scene, g: &kiln_lang::Grammar, name: &str) -> (String, f64, f64) {
    let (text, mut print_ms) = time(|| kiln_lang::print(s));
    for _ in 0..4 {
        print_ms = print_ms.min(time(|| kiln_lang::print(s)).1);
    }
    let (back, mut parse_ms) = time(|| kiln_lang::parse(&text));
    for _ in 0..4 {
        parse_ms = parse_ms.min(time(|| kiln_lang::parse(&text)).1);
    }
    let back = back.unwrap_or_else(|e| panic!("{name}: canonical text does not parse: {}", e[0]));
    assert!(back == *s, "{name}: parse(print(ir)) != ir");
    assert_eq!(kiln_lang::print(&back), text, "{name}: print not canonical");
    assert_eq!(
        g.first_bad_line("stmt", &text["kiln 1\n".len()..]),
        None,
        "{name}: GBNF"
    );
    assert!(g.matches("root", &text), "{name}: GBNF root");
    (text, print_ms, parse_ms)
}

#[test]
fn real_scenes_roundtrip() {
    let Ok(root) = std::env::var("KILN_SCENES") else {
        kiln_skip::skip("KILN_SCENES not set");
        return;
    };
    let root = PathBuf::from(root);
    let out =
        PathBuf::from(std::env::var("KILN_OUT").unwrap_or_else(|_| "target/kiln-scenes".into()));
    let g = kiln_lang::Grammar::parse(kiln_lang::GRAMMAR).unwrap();
    let mut dirs: Vec<PathBuf> = [
        "product_pbr",
        "character_anim",
        "motion_graphics",
        "toon_npr",
    ]
    .iter()
    .map(|s| root.join("baseline/scenes").join(s))
    .collect();
    // Third-party (Sketchfab) scenes are not in the repo: use them when present.
    let mut sk: Vec<PathBuf> = match std::fs::read_dir(root.join("sketchfab/scenes")) {
        Ok(rd) => rd.map(|e| e.unwrap().path()).collect(),
        Err(_) => vec![],
    };
    // (the folder can be there without its big files)
    sk.retain(|d| d.join("scene.glb").exists());
    sk.sort();
    if sk.is_empty() {
        let at = root.join("sketchfab/scenes");
        kiln_skip::skip(format!("only the third-party scenes, none in {}", at.display()));
    }
    let want = if sk.is_empty() { 4 } else { 14 };
    dirs.extend(sk);
    assert_eq!(
        dirs.len(),
        want,
        "expected 4 baseline (+ 10 sketchfab) scenes"
    );
    let mut rows = Vec::new();
    let mut failures = Vec::new();
    for d in &dirs {
        let name = d.file_name().unwrap().to_string_lossy().into_owned();
        let od = out.join(&name);
        std::fs::create_dir_all(od.join("rt")).unwrap();
        let glb = od.join("scene.glb");
        let _ = std::fs::remove_file(&glb);
        #[cfg(unix)]
        std::os::unix::fs::symlink(d.join("scene.glb"), &glb).unwrap();
        #[cfg(not(unix))]
        std::fs::copy(d.join("scene.glb"), &glb).unwrap();
        let ex: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("extras.json")).unwrap()).unwrap();
        let opts = ImportOpts {
            asset_ref: "scene.glb".into(),
            extras: Some(ex),
            base: Some(od.clone()),
            name: Some(name.clone()),
        };
        let (r, import_ms) = time(|| import_gltf(&glb, &opts).unwrap());
        let ir1 = r.scene;
        let (text, print_ms, parse_ms) = check_text(&ir1, &g, &name);
        std::fs::write(od.join("scene.kiln"), &text).unwrap();

        // IR -> glb + extras -> IR
        let mut a1 = Assets::new(&od);
        let rt = od.join("rt/scene.glb");
        let (ex2, export_ms) = time(|| kiln_io::export::export_glb(&ir1, &mut a1, &rt).unwrap());
        let ex3: Value =
            serde_json::from_str(&std::fs::read_to_string(od.join("rt/extras.json")).unwrap())
                .unwrap();
        let opts3 = ImportOpts {
            asset_ref: "scene.glb".into(),
            extras: Some(ex3),
            base: Some(od.join("rt")),
            name: Some(name.clone()),
        };
        let ir3 = import_gltf(&rt, &opts3).unwrap().scene;
        let mut diffs = Vec::new();
        approx(&norm(&ir1), &norm(&ir3), "ir", &mut diffs);
        let mut a3 = Assets::new(od.join("rt"));
        data_diffs(&ir1, &mut a1, &ir3, &mut a3, &mut diffs);
        if !diffs.is_empty() {
            failures.push(format!("{name}:\n  {}", diffs.join("\n  ")));
        }
        rows.push(Row {
            name,
            bytes: text.len(),
            lines: text.lines().count(),
            import_ms,
            parse_ms,
            print_ms,
            export_ms,
            dropped: r.dropped,
            export_dropped: ex2.dropped,
        });
    }

    // sequence.json -> IR -> .kiln -> IR -> sequence.json -> IR
    let sj: Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("baseline/scenes/sequence/sequence.json")).unwrap(),
    )
    .unwrap();
    let (r, import_ms) = time(|| kiln_io::sequence::import_sequence(&sj, "sequence").unwrap());
    let (text, print_ms, parse_ms) = check_text(&r.scene, &g, "sequence");
    std::fs::create_dir_all(out.join("sequence")).unwrap();
    std::fs::write(out.join("sequence/scene.kiln"), &text).unwrap();
    let back = kiln_io::sequence::import_sequence(
        &kiln_io::sequence::export_sequence(&r.scene),
        "sequence",
    )
    .unwrap();
    assert!(back.scene == r.scene, "sequence: export/import differs");
    rows.push(Row {
        name: "sequence".into(),
        bytes: text.len(),
        lines: text.lines().count(),
        import_ms,
        parse_ms,
        print_ms,
        export_ms: 0.0,
        dropped: r.dropped,
        export_dropped: vec![],
    });

    let mut rep = String::from("| scene | .kiln B | lines | import ms | parse ms | print ms | export ms |\n|---|---|---|---|---|---|---|\n");
    for r in &rows {
        writeln!(
            rep,
            "| {} | {} | {} | {:.2} | {:.2} | {:.2} | {:.1} |",
            r.name, r.bytes, r.lines, r.import_ms, r.parse_ms, r.print_ms, r.export_ms
        )
        .unwrap();
    }
    rep.push_str("\n## dropped on import\n");
    for r in &rows {
        writeln!(rep, "- **{}**: {}", r.name, r.dropped.join(", ")).unwrap();
        if !r.export_dropped.is_empty() {
            writeln!(rep, "  - export: {}", r.export_dropped.join(", ")).unwrap();
        }
    }
    std::fs::write(out.join("report.md"), &rep).unwrap();
    assert!(
        failures.is_empty(),
        "round-trip differences:\n{}",
        failures.join("\n")
    );
    let pbr = rows.iter().find(|r| r.name == "product_pbr").unwrap();
    assert!(pbr.bytes <= 3072, "product_pbr .kiln is {} B", pbr.bytes);
}

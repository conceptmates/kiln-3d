//! Compiler tests on IR-only scenes (no assets, no Blender).
use kiln_bridge::compile::{compile, delta, hier_order, plan, MatMode, Opts};
use kiln_bridge::BridgeError;
use kiln_ir::*;
use std::path::Path;

fn scene() -> Scene {
    let src = r#"kiln 1
scene t
timeline fps=24 frames=1..10
render mode=blender res=640x360
world color=0.1,0.1,0.1 strength=1
mat red base=0.8,0.1,0.1 rough=0.4
mesh Box cube size=1 mat=red
obj A mesh=Box pos=0,0,1
obj B parent=A pos=1,0,0
light Key area power=100 size=1,1 pos=0,-2,3
cam Cam lens=35 pos=0,-6,1 rot=90,0,0
"#;
    kiln_lang::parse(src).unwrap_or_else(|e| panic!("{e:?}"))
}

fn opts() -> Opts {
    let d = std::env::temp_dir().join("kiln-bridge-test");
    Opts {
        native_materials: false,
        cache: d,
    }
}

#[test]
fn full_compile_builds_everything_natively() {
    let s = scene();
    let p = plan(&s, Path::new("."), &opts()).unwrap();
    assert_eq!(p.files.len(), 0);
    assert_eq!(
        p.mats.values().copied().collect::<Vec<_>>(),
        vec![MatMode::Native]
    );
    let c = compile(&s, &p).unwrap();
    let sc = &c.script;
    assert!(sc.starts_with("begin(\"t\",24.0,1,10)\n"));
    for call in [
        "mat_graph(\"red\"",
        "mesh_bin(\"Box\"",
        "mesh_obj(\"A\",\"Box\"",
        "empty(\"B\",\"A\"",
        "light(\"Key\",\"AREA\"",
        "cam(\"Cam\"",
        "world(",
        "render(",
        "end(\"Cam\")",
    ] {
        assert!(sc.contains(call), "missing {call} in\n{sc}");
    }
    assert_eq!(c.stats.native_objects, 4);
    // deterministic
    assert_eq!(compile(&s, &p).unwrap().script, c.script);
}

#[test]
fn hierarchy_parents_first() {
    let s = scene();
    let names: Vec<String> = hier_order(&s)
        .iter()
        .map(|i| s.object(*i).unwrap().name.clone())
        .collect();
    let a = names.iter().position(|n| n == "A").unwrap();
    let b = names.iter().position(|n| n == "B").unwrap();
    assert!(a < b);
}

#[test]
fn deltas_patch_without_rebuild() {
    let s = scene();
    let p = plan(&s, Path::new("."), &opts()).unwrap();
    // transform
    let mut s1 = s.clone();
    let a = s1.index().find(Kind::Object, "A").unwrap();
    s1.object_mut(a).unwrap().xf.pos[0] = 2.0;
    let c = delta(&s, &s1, &diff(&s, &s1), &p).unwrap();
    assert!(
        c.script.starts_with("xf(\"A\",[[2.0,0.0,1.0]"),
        "{}",
        c.script
    );
    // material
    let mut s2 = s1.clone();
    s2.materials[0].rough = 0.9;
    let c = delta(&s1, &s2, &diff(&s1, &s2), &p).unwrap();
    assert!(c.script.starts_with("mat_graph(\"red\""), "{}", c.script);
    // light + camera + world + visibility
    let mut s3 = s2.clone();
    let k = s3.index().find(Kind::Object, "Key").unwrap();
    if let ObjKind::Light(l) = &mut s3.object_mut(k).unwrap().kind {
        l.power = 50.0;
    }
    s3.object_mut(a).unwrap().visible = false;
    s3.world.strength = 2.0;
    let c = delta(&s2, &s3, &diff(&s2, &s3), &p).unwrap();
    for call in ["light_set(\"Key\"", "vis(\"A\",False)", "world("] {
        assert!(c.script.contains(call), "missing {call} in {}", c.script);
    }
}

#[test]
fn mesh_change_needs_reload() {
    let s = scene();
    let p = plan(&s, Path::new("."), &opts()).unwrap();
    let mut s1 = s.clone();
    s1.meshes[0].src = MeshSrc::Prim(Prim::Sphere {
        r: 1.0,
        seg: 16,
        rings: 8,
    });
    match delta(&s, &s1, &diff(&s, &s1), &p) {
        Err(BridgeError::NeedsReload { why }) => assert!(why.contains("mesh"), "{why}"),
        other => panic!("expected NeedsReload, got {:?}", other.map(|c| c.script)),
    }
}

#[test]
fn missing_asset_is_a_compile_error() {
    let mut s = scene();
    s.meshes[0].src = MeshSrc::Ref(AssetRef::parse("nope.glb#Box"));
    match plan(&s, Path::new("/nonexistent"), &opts()) {
        Err(BridgeError::Compile { msg }) => assert!(msg.contains("nope.glb")),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("expected an error"),
    }
}

/// A transmissive material raises the Cycles light-path limits sent to Blender (its default 4
/// glossy bounces render thick glass black); `render bounces=` overrides both.
#[test]
fn glass_raises_cycles_bounces() {
    let b = |src: &str| {
        let s = kiln_lang::parse(src).unwrap_or_else(|e| panic!("{e:?}"));
        let c = compile(&s, &plan(&s, Path::new("."), &opts()).unwrap()).unwrap();
        let i = c
            .script
            .find("\"glossy_bounces\":")
            .expect("no glossy_bounces");
        c.script[i + 17..]
            .split([',', '}'])
            .next()
            .unwrap()
            .to_string()
    };
    let src = kiln_lang::print(&scene());
    assert_eq!(b(&src), "4");
    let glass = src.replace("rough=0.4", "rough=0.4 transmission=1");
    assert_eq!(b(&glass), "16");
    let set = glass.replace("res=640x360", "res=640x360 bounces=8");
    assert_eq!(b(&set), "8");
    let set = glass.replace("res=640x360", "res=640x360 bounces=8,2,6,8,8");
    assert_eq!(b(&set), "6");
    // render x= bpy paths reach Blender, after render() so they win
    let x = src.replace(
        "res=640x360",
        r#"res=640x360 x={"bpy":{"cycles":{"glossy_bounces":32}}}"#,
    );
    let s = kiln_lang::parse(&x).unwrap();
    let sc = compile(&s, &plan(&s, Path::new("."), &opts()).unwrap())
        .unwrap()
        .script;
    let i = sc
        .find(r#"extras("","cycles",{"glossy_bounces":32})"#)
        .unwrap_or_else(|| panic!("{sc}"));
    assert!(sc.find("render(").unwrap() < i);
    // adaptive sampling stops at noise 0.1 unless x= cycles says otherwise
    let sc = compile(&s, &plan(&s, Path::new("."), &opts()).unwrap())
        .unwrap()
        .script;
    assert!(sc.contains(r#""adaptive_threshold":0.1"#), "{sc}");
    let x = src.replace(
        "res=640x360",
        r#"res=640x360 x={"cycles":{"adaptive_threshold":0.01}}"#,
    );
    let s = kiln_lang::parse(&x).unwrap();
    let sc = compile(&s, &plan(&s, Path::new("."), &opts()).unwrap())
        .unwrap()
        .script;
    assert!(
        sc.contains(r#""adaptive_threshold":0.01"#) && !sc.contains(r#""adaptive_threshold":0.1"#),
        "{sc}"
    );
}

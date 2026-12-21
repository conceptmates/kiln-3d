//! Warm-session round trip against a real Blender (GPU): `cargo test -p kiln-bridge -- --ignored`,
//! run through timed.sh. Skips (passes) when Blender is not installed.
use kiln_bridge::session::{find_blender, BlenderSession, SessionCfg};
use std::path::Path;

const SRC: &str = r#"kiln 1
scene t
timeline fps=24 frames=1..2
render mode=blender res=320x180
world color=0.2,0.2,0.25 strength=1
mat red base=0.8,0.1,0.1 rough=0.4
mesh Box cube size=1 mat=red
obj A mesh=Box pos=0,0,0.5
light Sun sun strength=3 rot=40,0,30
cam Cam lens=35 pos=0,-6,1.5 rot=80,0,0
"#;

#[test]
#[ignore = "needs Blender + GPU; run through timed.sh"]
fn load_apply_render() {
    if find_blender(None).is_err() {
        eprintln!("no Blender: skipped");
        return;
    }
    let work = std::env::temp_dir().join(format!("kiln-bridge-it-{}", std::process::id()));
    let cfg = SessionCfg {
        work: work.clone(),
        ..SessionCfg::default()
    };
    let s = kiln_lang::parse(SRC).unwrap();
    let mut ss = BlenderSession::start(cfg).unwrap();
    let l = ss.load(&s, Path::new(".")).unwrap();
    assert!(l.warn.is_empty(), "{:?}", l.warn);
    let mut s2 = s.clone();
    s2.objects[0].xf.pos[0] = 0.5;
    s2.materials[0].base = [0.1, 0.8, 0.1, 1.0];
    let a = ss.apply(&s2, None).unwrap();
    assert!(a.reloaded.is_none());
    let pos = ss
        .run_bpy("print('hi'); RESULT = list(bpy.data.objects['A'].location)")
        .unwrap();
    assert_eq!(pos["stdout"], "hi\n", "{pos}");
    assert!(ss.alive() && ss.pid() > 0);
    assert!(
        (pos["result"][0].as_f64().unwrap() - 0.5).abs() < 1e-5,
        "{pos}"
    );
    let r = ss.render(&[1], "eevee", 4, &work.join("out")).unwrap();
    assert!(r.files[0].is_file());
    ss.invalidate();
    assert!(ss.scene().is_none() && ss.apply(&s2, None).is_err());
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

/// `run` snippets (agent test v2: `cam = ...`, `del os`, `K.x = ...`) never break the runtime:
/// each runs in its own namespace and rebound runtime globals are restored, so the next load works.
#[test]
#[ignore = "needs Blender + GPU; run through timed.sh"]
fn run_snippets_cannot_break_the_runtime() {
    if find_blender(None).is_err() {
        eprintln!("no Blender: skipped");
        return;
    }
    let work = std::env::temp_dir().join(format!("kiln-bridge-run-{}", std::process::id()));
    let cfg = SessionCfg {
        work: work.clone(),
        ..SessionCfg::default()
    };
    let src = SRC.replace(
        "obj A mesh=Box pos=0,0,0.5",
        "obj A mesh=Box pos=0,0,0.5\nobj B mesh=Box pos=2,0,0.5 shadow=false camera=false x={\"hide_select\":true,\"note\":\"data\"}",
    );
    let s = kiln_lang::parse(&src).unwrap();
    let mut ss = BlenderSession::start(cfg).unwrap();
    ss.load(&s, Path::new(".")).unwrap();
    // ray visibility and flat x= keys reach Blender; unknown flat keys stay data
    let v = ss
        .run_bpy("b = D.objects['B']; RESULT = [b.visible_shadow, b.visible_camera, b.hide_select, D.objects['A'].visible_shadow]")
        .unwrap();
    assert_eq!(
        v["result"],
        serde_json::json!([false, false, true, true]),
        "{v}"
    );
    // snippets that shadow runtime calls, delete names and rebind module globals
    for code in [
        "cam = D.objects['Cam']; xf = 1; obj = None; S = 0; print(type(cam).__name__)",
        "del os, bpy\nimport kiln_rt; print(callable(kiln_rt.cam))",
        "K.cam = 5; K.mesh_obj = None",
    ] {
        let r = ss.run_bpy(code).unwrap();
        assert!(r["stdout"].as_str().is_some(), "{r}");
    }
    let r = ss
        .run_bpy("print(callable(K.cam), callable(K.mesh_obj), type(K.S).__name__)")
        .unwrap();
    assert_eq!(r["stdout"], "True True _S\n", "{r}");
    // a full reload and an incremental apply both still work
    ss.invalidate();
    ss.load(&s, Path::new(".")).unwrap();
    let mut s2 = s.clone();
    s2.objects[0].xf.pos[0] = 0.25;
    s2.objects[1].shadow = true;
    ss.apply(&s2, None).unwrap();
    let v = ss
        .run_bpy("RESULT = [round(D.objects['A'].location.x, 3), D.objects['B'].visible_shadow]")
        .unwrap();
    assert_eq!(v["result"], serde_json::json!([0.25, true]), "{v}");
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

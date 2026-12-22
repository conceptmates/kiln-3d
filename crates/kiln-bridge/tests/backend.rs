//! Which renderer a Blender-mode job uses: Blender Cycles and standalone Cycles (`kiln-cycles`) are
//! never swapped silently. No Blender or GPU needed: the jobs stop where they would start one.
use kiln_bridge::{render_blender, BackendPick, BridgeError, Job};
use kiln_cycles::standalone::CyclesCfg;
use kiln_ir::Engine;
use std::path::{Path, PathBuf};

fn job<'a>(s: &'a kiln_ir::Scene, tmp: &Path, engine: Engine, pick: BackendPick) -> Job<'a> {
    let session = kiln_bridge::session::SessionCfg {
        blender: Some(PathBuf::from("/nonexistent/blender-for-kiln-test")),
        work: tmp.join("work"),
        ..Default::default()
    };
    Job {
        scene: s,
        base: Path::new("."),
        frames: vec![0],
        engine,
        out: tmp.join("out"),
        spp: Some(1),
        backend: pick,
        mp4: false,
        session,
        cycles: Some(CyclesCfg {
            binary: PathBuf::from("/nonexistent/cycles-for-kiln-test"),
            ocio: PathBuf::from("/nonexistent/config.ocio"),
            work: tmp.join("cycles"),
        }),
    }
}

#[test]
fn cycles_jobs_never_swap_blender_and_standalone() {
    let s = kiln_lang::parse(
        "kiln 1\nscene t\nrender engine=cycles res=64x36\nmesh B cube size=1\nobj A mesh=B\ncam C pos=0,-4,1 rot=80,0,0\n",
    )
    .unwrap();
    let tmp = std::env::temp_dir().join(format!("kiln-bridge-backend-{}", std::process::id()));
    // Blender Cycles: goes to Blender (and fails here only because there is no Blender)
    let e = render_blender(&job(&s, &tmp, Engine::Cycles, BackendPick::Bridge)).unwrap_err();
    assert!(matches!(e, BridgeError::NeedsBlender { .. }), "{e}");
    // Auto with no standalone binary: Blender, not a failing standalone run
    let e = render_blender(&job(&s, &tmp, Engine::Cycles, BackendPick::Auto)).unwrap_err();
    assert!(matches!(e, BridgeError::NeedsBlender { .. }), "{e}");
    // kiln-cycles: standalone or an error, never Blender
    let e = render_blender(&job(&s, &tmp, Engine::Cycles, BackendPick::Standalone)).unwrap_err();
    assert!(e.to_string().contains("set KILN_CYCLES"), "{e}");
    let e = render_blender(&job(&s, &tmp, Engine::Eevee, BackendPick::Standalone)).unwrap_err();
    assert!(matches!(e, BridgeError::Unsupported { .. }), "{e}");
    let _ = std::fs::remove_dir_all(&tmp);
}

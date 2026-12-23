//! The `kiln-blender` command line (also `kiln blender ...`): Blender-identical render mode.
//!
//! ```text
//! kiln-blender render scene.kiln [--mode blender] --engine eevee|cycles|kiln-cycles --frames a..b|a,b -o out
//!              [--spp N] [--backend auto|bridge|standalone] [--mp4] [--native-materials]
//!     --engine cycles = Blender Cycles (always the bridge), kiln-cycles = standalone Cycles only
//!     (Cycles XML, not Blender); --backend overrides (auto: standalone when it can, the old default)
//! kiln-blender script scene.kiln [--native-materials]      print the compiled bpy script
//! kiln-blender bench scene.kiln --engine eevee --frames 0 -o out   warm-session latencies vs cold
//! kiln-blender check scene.kiln                             features standalone Cycles cannot render
//! kiln-blender geo-import file.blend                        its Geometry Nodes modifiers as `geo` lines
//! kiln-blender import file.blend -o scene.kiln [--frame N]  the scene as .kiln (+ .glb, .extras.json), drops
//! ```
//! Prints one JSON object (the result, or `{"error": {...}}`) on stdout; exit 1 on error.
use crate::session::{render_cold, BlenderSession, SessionCfg};
use crate::{compile, parse_frames, render_blender, BackendPick, BridgeError, Job};
use kiln_ir::{Engine, ObjKind, Scene};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

struct Args {
    cmd: String,
    scene: PathBuf,
    engine: Engine,
    frames: Option<String>,
    out: Option<PathBuf>,
    spp: Option<u32>,
    backend: BackendPick,
    mp4: bool,
    native: bool,
}

fn usage() -> String {
    "usage: kiln-blender render|script|bench|check <scene.kiln> | geo-import <file.blend> | import <file.blend> -o <scene.kiln> [--frame N] [--engine eevee|cycles|kiln-cycles|workbench] [--frames a..b] [-o out] [--spp N] [--backend auto|bridge|standalone] [--mp4] [--native-materials]\n  --engine cycles = Blender Cycles (always Blender), kiln-cycles = standalone Cycles (KILN_CYCLES; Cycles XML, not Blender)".into()
}

fn args(argv: Vec<String>) -> Result<Args, String> {
    let mut it = argv.into_iter();
    let cmd = it.next().ok_or_else(usage)?;
    let mut a = Args {
        cmd,
        scene: PathBuf::new(),
        engine: Engine::Eevee,
        frames: None,
        out: None,
        spp: None,
        backend: BackendPick::Bridge,
        mp4: false,
        native: false,
    };
    let mut backend_flag = None;
    while let Some(x) = it.next() {
        let mut val = |n: &str| it.next().ok_or(format!("{n} needs a value"));
        match x.as_str() {
            "--mode" => {
                let m = val("--mode")?;
                if m != "blender" {
                    return Err(format!("--mode {m}: kiln-blender only does --mode blender"));
                }
            }
            "--engine" => {
                (a.engine, a.backend) = crate::parse_engine(&val("--engine")?)?;
            }
            "--frames" | "--frame" => a.frames = Some(val("--frames")?),
            "-o" | "--out" => a.out = Some(PathBuf::from(val("-o")?)),
            "--spp" => a.spp = Some(val("--spp")?.parse().map_err(|_| "bad --spp")?),
            "--backend" => {
                backend_flag = Some(match val("--backend")?.as_str() {
                    "auto" => BackendPick::Auto,
                    "bridge" => BackendPick::Bridge,
                    "standalone" => BackendPick::Standalone,
                    b => return Err(format!("unknown backend {b}")),
                })
            }
            "--mp4" => a.mp4 = true,
            "--native-materials" => a.native = true,
            s if s.starts_with('-') => return Err(format!("unknown flag {s}\n{}", usage())),
            s => a.scene = PathBuf::from(s),
        }
    }
    if a.scene.as_os_str().is_empty() {
        return Err(usage());
    }
    // an explicit --backend wins over the engine's (backward compatible: --backend auto)
    if let Some(b) = backend_flag {
        a.backend = b;
    }
    Ok(a)
}

fn load_scene(p: &Path) -> Result<(Scene, PathBuf), BridgeError> {
    let src = std::fs::read_to_string(p).map_err(|e| BridgeError::Io {
        msg: format!("{}: {e}", p.display()),
    })?;
    let s = kiln_lang::seq::parse_scene(&src).map_err(|e| BridgeError::Compile {
        msg: format!(
            "{}: {}",
            p.display(),
            e.iter()
                .take(3)
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        ),
    })?;
    let base = std::fs::canonicalize(p)
        .ok()
        .and_then(|c| c.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    // `geo` lines: evaluated by kiln-geo, as the native renderer sees them
    let mut low = crate::geo::lowered(&s, &base).0.into_owned();
    kiln_io::geo::raised(&s, &mut low, &mut kiln_io::glb::Assets::new(&base));
    let s = low;
    Ok((s, base))
}

fn exec(a: &Args) -> Result<Value, BridgeError> {
    if a.cmd == "geo-import" {
        return geo_import(&a.scene);
    }
    if a.cmd == "import" {
        return blend_import(a);
    }
    let (mut s, base) = load_scene(&a.scene)?;
    if a.cmd != "render" {
        // a render bakes itself, and shows the particles frame by frame
        s = crate::baked(&s, &base)?.0.into_owned();
    }
    let cfg = SessionCfg {
        native_materials: a.native,
        ..SessionCfg::default()
    };
    let frames = match &a.frames {
        Some(f) => parse_frames(f).map_err(|msg| BridgeError::Compile { msg })?,
        None => (s.timeline.start..=s.timeline.end).collect(),
    };
    match a.cmd.as_str() {
        "render" => {
            let out = a.out.clone().ok_or(BridgeError::Compile {
                msg: "-o <dir> required".into(),
            })?;
            let job = Job {
                scene: &s,
                base: &base,
                frames,
                engine: a.engine,
                out,
                spp: a.spp,
                backend: a.backend,
                mp4: a.mp4,
                session: cfg,
                cycles: None,
            };
            let r = render_blender(&job)?;
            Ok(serde_json::to_value(&r).unwrap())
        }
        "script" => {
            let opts = compile::Opts {
                native_materials: a.native,
                cache: cfg.work.clone(),
            };
            let plan = compile::plan(&s, &base, &opts)?;
            let c = compile::compile(&s, &plan)?;
            print!("{}", c.script);
            Ok(json!({"stats": c.stats, "notes": c.notes}))
        }
        "bench" => bench(a, &s, &base, cfg, &frames),
        "check" => Ok(
            json!({"scene": s.name, "standalone_unsupported": kiln_cycles::standalone::unsupported(&s)}),
        ),
        c => Err(BridgeError::Compile {
            msg: format!("unknown command {c}; {}", usage()),
        }),
    }
}

/// `geo-import`: each GN modifier as `.kiln` lines, or what kiln-geo lacks for it.
fn geo_import(blend: &Path) -> Result<Value, BridgeError> {
    let t0 = Instant::now();
    let im = crate::geo::import_blend(blend, None)?;
    let mods: Vec<Value> = im
        .iter()
        .map(|m| {
            let mut v =
                json!({"obj": m.obj, "modifier": m.modifier, "group": m.group, "graph": m.graph});
            match &m.graph {
                Some(g) => v["kiln"] = json!(kiln_lang::geo::print(&m.obj, g)),
                None => v["dropped"] = json!(m.dropped),
            }
            v
        })
        .collect();
    Ok(
        json!({"file": blend.display().to_string(), "modifiers": mods, "ms": t0.elapsed().as_millis() as u64}),
    )
}

/// `import`: `.blend` -> `.kiln` through the Blender exporter; what did not reach Kiln, with why.
fn blend_import(a: &Args) -> Result<Value, BridgeError> {
    let out = a.out.clone().ok_or(BridgeError::Compile {
        msg: "import: -o <scene.kiln> required".into(),
    })?;
    let frame = match &a.frames {
        Some(f) => Some(f.parse::<i32>().map_err(|_| BridgeError::Compile {
            msg: format!("import: --frame {f}: one frame number"),
        })?),
        None => None,
    };
    let r = crate::export::import_blend(&a.scene, &out, frame, None)?;
    let s = &r.scene;
    let mesh = s
        .objects
        .iter()
        .filter(|o| matches!(o.kind, ObjKind::Mesh(_)))
        .count();
    Ok(json!({
        "kiln": r.kiln.display().to_string(),
        "glb": r.glb.display().to_string(),
        "extras": r.extras.display().to_string(),
        "objects": s.objects.len(), "meshes": mesh, "materials": s.materials.len(),
        "notes": r.notes,
        "dropped": r.dropped.iter().map(|d| json!({"what": d.what, "why": d.why})).collect::<Vec<_>>(),
        "ms": {"blender": r.blender_ms.round(), "gltf_export": r.export_ms.round(), "import": (r.import_ms * 10.0).round() / 10.0},
    }))
}

/// Warm-session numbers: first load, apply (transform / material), warm render vs a cold launch.
fn bench(
    a: &Args,
    s: &Scene,
    base: &Path,
    cfg: SessionCfg,
    frames: &[i32],
) -> Result<Value, BridgeError> {
    let out = a.out.clone().ok_or(BridgeError::Compile {
        msg: "-o <dir> required".into(),
    })?;
    if a.backend == BackendPick::Standalone {
        return Err(BridgeError::Unsupported {
            backend: "cycles-standalone".into(),
            features: vec!["bench (it times the Blender bridge)".into()],
        });
    }
    let eng = match a.engine {
        Engine::Eevee => "eevee",
        Engine::Cycles => "cycles",
        Engine::Workbench => "workbench",
    };
    let spp = a.spp.unwrap_or(s.render.spp);
    let mut ss = BlenderSession::start(cfg.clone())?;
    let ping = ss.ping()?;
    let l0 = ss.load(s, base)?;
    let r1 = ss.render(frames, eng, spp, &out.join("warm1"))?;
    let r2 = ss.render(frames, eng, spp, &out.join("warm2"))?;
    // transform change on the first mesh object
    let mut s1 = s.clone();
    let oi = s1
        .objects
        .iter()
        .position(|o| matches!(o.kind, ObjKind::Mesh(_)))
        .unwrap_or(0);
    s1.objects[oi].xf.pos[0] += 0.05;
    let xf = ss.apply(&s1, None)?;
    // material change (first edit turns an asset material native, the second reuses it)
    let mut s2 = s1.clone();
    let mi = 0;
    if let Some(m) = s2.materials.get_mut(mi) {
        m.base[0] = (m.base[0] * 0.8).min(1.0);
    }
    let mat1 = ss.apply(&s2, None)?;
    let mut s3 = s2.clone();
    if let Some(m) = s3.materials.get_mut(mi) {
        m.rough = (m.rough + 0.05).min(1.0);
    }
    let mat2 = ss.apply(&s3, None)?;
    let r3 = ss.render(frames, eng, spp, &out.join("after"))?;
    let start_ms = ss.start_ms;
    ss.close()?;
    // cold: a fresh Blender process doing the same load + render
    let opts = compile::Opts {
        native_materials: cfg.native_materials,
        cache: cfg.work.clone(),
    };
    let plan = compile::plan(s, base, &opts)?;
    let c = compile::compile(s, &plan)?;
    let (cold_ms, cold_frames) = render_cold(&cfg, &c.script, frames, eng, spp, &out.join("cold"))?;
    let lat = |l: &crate::session::Loaded| json!({"wall_ms": l.wall_ms, "compile_ms": l.compile_ms, "blender_ms": l.blender_ms, "reloaded": l.reloaded});
    Ok(json!({
        "scene": s.name, "engine": eng, "spp": spp, "frames": frames,
        "renderer": crate::renderer_name(a.engine, crate::Backend::BlenderBridge),
        "start_ms": start_ms, "ping_ms": ping,
        "load": {"wall_ms": l0.wall_ms, "compile_ms": l0.compile_ms, "blender_ms": l0.blender_ms, "stats": l0.stats, "n_warn": l0.n_warn},
        "warm_render_1": {"wall_ms": r1.wall_ms, "frame_ms": r1.frame_ms},
        "warm_render_2": {"wall_ms": r2.wall_ms, "frame_ms": r2.frame_ms},
        "apply_transform": lat(&xf), "apply_material_first": lat(&mat1), "apply_material_again": lat(&mat2),
        "render_after_apply": {"wall_ms": r3.wall_ms, "frame_ms": r3.frame_ms},
        "cold": {"wall_ms": cold_ms, "frame_ms": cold_frames},
    }))
}

/// Run the CLI on `argv` (without the program name): one JSON object on stdout, exit 1 on error.
///
/// ```
/// use std::process::ExitCode;
/// assert_eq!(kiln_bridge::cli::run(vec![]), ExitCode::FAILURE); // usage error as JSON
/// ```
pub fn run(argv: Vec<String>) -> ExitCode {
    let a = match args(argv) {
        Ok(a) => a,
        Err(e) => {
            println!("{}", json!({"error": {"kind": "usage", "msg": e}}));
            return ExitCode::FAILURE;
        }
    };
    match exec(&a) {
        Ok(v) => {
            if a.cmd == "script" {
                eprintln!("{v}");
            } else {
                println!("{v}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("{}", json!({"error": e}));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Args {
        args(v.iter().map(|x| x.to_string()).collect()).unwrap()
    }

    #[test]
    fn engine_names_the_renderer() {
        // cycles = Blender Cycles always (KILN_CYCLES set or not); kiln-cycles = standalone only
        let c = a(&["render", "s.kiln", "--engine", "cycles"]);
        assert_eq!((c.engine, c.backend), (Engine::Cycles, BackendPick::Bridge));
        let k = a(&["render", "s.kiln", "--engine", "kiln-cycles"]);
        assert_eq!(
            (k.engine, k.backend),
            (Engine::Cycles, BackendPick::Standalone)
        );
        let e = a(&["render", "s.kiln"]);
        assert_eq!((e.engine, e.backend), (Engine::Eevee, BackendPick::Bridge));
        // an explicit --backend still wins, in either order (old scripts: --backend auto)
        let o = a(&[
            "render",
            "s.kiln",
            "--backend",
            "auto",
            "--engine",
            "cycles",
        ]);
        assert_eq!(o.backend, BackendPick::Auto);
        let o = a(&[
            "render",
            "s.kiln",
            "--engine",
            "cycles",
            "--backend",
            "standalone",
        ]);
        assert_eq!(o.backend, BackendPick::Standalone);
        assert!(args(vec![
            "render".into(),
            "s.kiln".into(),
            "--engine".into(),
            "blender".into()
        ])
        .is_err());
    }
}

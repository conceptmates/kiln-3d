//! # kiln-bridge
//!
//! Blender-identical render mode. [`compile`] turns Kiln IR into a short bpy script that rebuilds
//! the scene in a factory-empty Blender 5.3.1 (glTF assets through Blender's own importer, the rest
//! from IR). [`session::BlenderSession`] keeps one Blender warm: `load`, incremental `apply`,
//! `render`, `run_bpy`. [`render_blender`] is the one entry point; [`BackendPick`] says whether a
//! Cycles job may use standalone Cycles (`kiln-cycles`, Cycles XML: NOT Blender), and every result
//! names its renderer ([`renderer_name`]: "Blender Cycles", "kiln-cycles (standalone Cycles)", ...).
//! The command lines (`kiln render`, `kiln-blender`) render `--engine cycles` with Blender Cycles
//! always; standalone Cycles only with `--engine kiln-cycles`.
pub mod cli;
pub mod comp;
pub mod compile;
pub mod export;
pub mod geo;
pub mod glbinfo;
mod particles;
pub mod pyfmt;
pub mod rig;
pub mod session;

use kiln_ir::{Engine, Scene};
use serde::Serialize;
use session::{BlenderSession, SessionCfg};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Structured errors (compact; `kind` first).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BridgeError {
    /// No Blender binary: install Blender 5.3.1 or set `KILN_BLENDER`.
    NeedsBlender { msg: String, hint: String },
    /// The scene cannot be compiled (missing asset, bad reference).
    Compile { msg: String },
    /// Blender raised or died.
    Blender {
        op: String,
        msg: String,
        trace: String,
    },
    /// File system / protocol error.
    Io { msg: String },
    /// The requested backend cannot render these features.
    Unsupported {
        backend: String,
        features: Vec<String>,
    },
    /// A change needs a full load (internal to `apply`).
    NeedsReload { why: String },
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BridgeError::NeedsBlender { msg, hint } => write!(f, "needs Blender: {msg} ({hint})"),
            BridgeError::Compile { msg } => write!(f, "compile: {msg}"),
            BridgeError::Blender { op, msg, .. } => write!(f, "blender {op}: {msg}"),
            BridgeError::Io { msg } => write!(f, "io: {msg}"),
            BridgeError::Unsupported { backend, features } => {
                write!(f, "{backend} cannot render: {}", features.join(", "))
            }
            BridgeError::NeedsReload { why } => write!(f, "needs reload: {why}"),
        }
    }
}

impl std::error::Error for BridgeError {}

/// Which renderer produced a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Backend {
    /// The standalone Cycles binary from IR -> Cycles XML (`kiln-cycles`).
    CyclesStandalone,
    /// Blender itself through this crate's bridge.
    BlenderBridge,
}

impl Backend {
    /// Label as printed in results.
    ///
    /// ```
    /// assert_eq!(kiln_bridge::Backend::BlenderBridge.label(), "blender-bridge");
    /// ```
    pub fn label(self) -> &'static str {
        match self {
            Backend::CyclesStandalone => "cycles-standalone",
            Backend::BlenderBridge => "blender-bridge",
        }
    }
}

/// The renderer that made a result, by name: Blender's engines through the bridge, or the
/// standalone Cycles build (`kiln-cycles`, which is not Blender and can differ from it).
///
/// ```
/// use kiln_bridge::{renderer_name, Backend};
/// use kiln_ir::Engine;
/// assert_eq!(renderer_name(Engine::Cycles, Backend::BlenderBridge), "Blender Cycles");
/// assert_eq!(renderer_name(Engine::Eevee, Backend::BlenderBridge), "Blender EEVEE");
/// assert_eq!(
///     renderer_name(Engine::Cycles, Backend::CyclesStandalone),
///     "kiln-cycles (standalone Cycles, not Blender)"
/// );
/// ```
pub fn renderer_name(e: Engine, b: Backend) -> &'static str {
    match (b, e) {
        (Backend::CyclesStandalone, _) => "kiln-cycles (standalone Cycles, not Blender)",
        (Backend::BlenderBridge, Engine::Cycles) => "Blender Cycles",
        (Backend::BlenderBridge, Engine::Eevee) => "Blender EEVEE",
        (Backend::BlenderBridge, Engine::Workbench) => "Blender Workbench",
    }
}

/// Backend choice for a job.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackendPick {
    /// Library default: standalone Cycles for Cycles jobs whose features it supports when its
    /// binary is configured, else the bridge. The command lines never use it implicitly.
    #[default]
    Auto,
    /// Blender (EEVEE / Cycles / Workbench) through the bridge, always.
    Bridge,
    /// Standalone Cycles only (`kiln-cycles`); an error if the scene needs Blender.
    Standalone,
}

/// An `--engine` value of the command lines: `eevee`, `cycles` (Blender Cycles, always the bridge),
/// `kiln-cycles` (standalone Cycles only) or `workbench`.
///
/// ```
/// use kiln_bridge::{parse_engine, BackendPick};
/// use kiln_ir::Engine;
/// assert_eq!(parse_engine("cycles").unwrap(), (Engine::Cycles, BackendPick::Bridge));
/// assert_eq!(parse_engine("kiln-cycles").unwrap(), (Engine::Cycles, BackendPick::Standalone));
/// assert_eq!(parse_engine("eevee").unwrap(), (Engine::Eevee, BackendPick::Bridge));
/// assert!(parse_engine("blender").is_err());
/// ```
pub fn parse_engine(s: &str) -> Result<(Engine, BackendPick), String> {
    Ok(match s {
        "eevee" => (Engine::Eevee, BackendPick::Bridge),
        "cycles" => (Engine::Cycles, BackendPick::Bridge),
        "kiln-cycles" => (Engine::Cycles, BackendPick::Standalone),
        "workbench" => (Engine::Workbench, BackendPick::Bridge),
        e => {
            return Err(format!(
                "unknown engine {e}: eevee, cycles (Blender Cycles), kiln-cycles (standalone Cycles) or workbench"
            ))
        }
    })
}

/// A render job.
#[derive(Clone, Debug)]
pub struct Job<'a> {
    pub scene: &'a Scene,
    /// Directory asset paths in the scene are relative to (the `.kiln` file's directory).
    pub base: &'a Path,
    pub frames: Vec<i32>,
    pub engine: Engine,
    /// Output directory (`frame_%04d.png`).
    pub out: PathBuf,
    /// Samples (`None`: the scene's `render.spp`).
    pub spp: Option<u32>,
    pub backend: BackendPick,
    /// Also encode `out.mp4` (GPU H.264) from the frames.
    pub mp4: bool,
    pub session: SessionCfg,
    /// Standalone Cycles settings (`None`: from the environment, see [`cycles_cfg`]).
    pub cycles: Option<kiln_cycles::standalone::CyclesCfg>,
}

/// Wall times, ms.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Timings {
    /// Blender start-up (bridge) .
    pub start_ms: f64,
    /// Scene build: compile + load (bridge) or XML export (standalone), all shots.
    pub load_ms: f64,
    pub render_ms: f64,
    pub frame_ms: Vec<f64>,
    pub encode_ms: f64,
    pub total_ms: f64,
}

/// What `render_blender` returns.
#[derive(Clone, Debug, Serialize)]
pub struct RenderResult {
    pub images: Vec<PathBuf>,
    pub mp4: Option<PathBuf>,
    /// Always "blender".
    pub mode: &'static str,
    pub engine: Engine,
    pub backend: Backend,
    /// [`renderer_name`] of the engine and backend ("Blender Cycles", "kiln-cycles (standalone
    /// Cycles, not Blender)", ...); "mixed: ..." when shots of a sequence used different ones.
    pub renderer: String,
    pub timings: Timings,
    /// Why the bridge was used for a Cycles job (standalone-unsupported features), and compile notes.
    pub notes: Vec<String>,
    /// Blender warnings (capped).
    pub warn: Vec<String>,
}

/// Standalone Cycles config: `KILN_CYCLES` (binary; unset = no standalone Cycles, jobs use Blender)
/// and `KILN_OCIO` (config.ocio), else Blender's own config under `$HOME`.
pub fn cycles_cfg(work: &Path) -> kiln_cycles::standalone::CyclesCfg {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let binary = std::env::var_os("KILN_CYCLES")
        .map(PathBuf::from)
        .unwrap_or_default();
    let ocio = std::env::var_os("KILN_OCIO")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            home.join("sdk/blender-5.3.1-linux-x64/5.3/datafiles/colormanagement/config.ocio")
        });
    kiln_cycles::standalone::CyclesCfg {
        binary,
        ocio,
        work: work.join("cycles"),
    }
}

/// Parse frames: `a..b`, `a,b,c`, or a single number.
///
/// ```
/// assert_eq!(kiln_bridge::parse_frames("3..5").unwrap(), vec![3, 4, 5]);
/// assert_eq!(kiln_bridge::parse_frames("0,30,59").unwrap(), vec![0, 30, 59]);
/// ```
pub fn parse_frames(s: &str) -> Result<Vec<i32>, String> {
    if let Some((a, b)) = s.split_once("..") {
        let a: i32 = a
            .trim()
            .parse()
            .map_err(|_| format!("bad frame range {s:?}"))?;
        let b: i32 = b
            .trim()
            .parse()
            .map_err(|_| format!("bad frame range {s:?}"))?;
        if b < a {
            return Err(format!("empty frame range {s:?}"));
        }
        return Ok((a..=b).collect());
    }
    s.split(',')
        .map(|x| x.trim().parse().map_err(|_| format!("bad frame {x:?}")))
        .collect()
}

fn engine_name(e: Engine) -> &'static str {
    match e {
        Engine::Eevee => "eevee",
        Engine::Cycles => "cycles",
        Engine::Workbench => "workbench",
    }
}

/// Render `job.frames` of `job.scene` in Blender-identical mode.
///
/// Cycles jobs use standalone Cycles when [`kiln_cycles::standalone::unsupported`] is empty (and
/// `job.backend` allows it); everything else goes through a warm Blender. Scenes made of external
/// shots (sequences) are rendered shot by shot, each from its own `.kiln`.
pub fn render_blender(job: &Job) -> Result<RenderResult, BridgeError> {
    let t = Instant::now();
    let mut sess: Option<BlenderSession> = None;
    let mut res = RenderResult {
        images: vec![],
        mp4: None,
        mode: "blender",
        engine: job.engine,
        backend: Backend::BlenderBridge,
        renderer: String::new(),
        timings: Timings::default(),
        notes: vec![],
        warn: vec![],
    };
    std::fs::create_dir_all(&job.out).map_err(|e| BridgeError::Io { msg: e.to_string() })?;
    let ext: Vec<&kiln_ir::Shot> = job
        .scene
        .timeline
        .shots
        .iter()
        .filter(|s| s.ext.is_some())
        .collect();
    if ext.is_empty() {
        render_one(
            job,
            job.scene,
            job.base,
            &job.frames,
            None,
            &mut sess,
            &mut res,
        )?;
    } else {
        for sh in ext {
            let e = sh.ext.as_ref().unwrap();
            let fr: Vec<i32> = job
                .frames
                .iter()
                .copied()
                .filter(|f| *f >= sh.start && *f <= sh.end)
                .collect();
            if fr.is_empty() {
                continue;
            }
            let path = compile::abs_file(job.base, &e.scene);
            let src = std::fs::read_to_string(&path).map_err(|er| BridgeError::Compile {
                msg: format!("shot {}: {path}: {er}", sh.name),
            })?;
            let sub = kiln_lang::seq::parse_scene(&src).map_err(|er| BridgeError::Compile {
                msg: format!(
                    "shot {}: {path}: {}",
                    sh.name,
                    er.first().map(|x| x.to_string()).unwrap_or_default()
                ),
            })?;
            let sub_base = Path::new(&path)
                .parent()
                .unwrap_or(Path::new("."))
                .to_path_buf();
            let local: Vec<i32> = fr.iter().map(|f| e.src + (f - sh.start)).collect();
            let map: Vec<(i32, i32)> = local.iter().copied().zip(fr.iter().copied()).collect();
            render_one(
                job,
                &sub,
                &sub_base,
                &local,
                Some(&map),
                &mut sess,
                &mut res,
            )?;
        }
    }
    if let Some(s) = sess.take() {
        s.close()?;
    }
    if job.mp4 && !res.images.is_empty() {
        let te = Instant::now();
        res.mp4 = Some(encode_mp4(&job.out, &job.frames, job.scene.timeline.fps)?);
        res.timings.encode_ms = ms(te);
    }
    res.timings.total_ms = ms(t);
    Ok(res)
}

/// `s` with its physics simulated (kiln-phys, cached next to the scene): Blender gets keyframes and shape keys, and
/// the particle systems frame by frame.
pub(crate) fn baked<'a>(
    s: &'a Scene,
    base: &Path,
) -> Result<(std::borrow::Cow<'a, Scene>, Vec<kiln_io::cloud::Cloud>), BridgeError> {
    let mut assets = kiln_io::glb::Assets::new(base);
    let bad = |e: kiln_io::Error| BridgeError::Compile { msg: e.to_string() };
    // Blender gets no liquid, so none is simulated
    let (mut s, clouds) = match kiln_io::liquid::without(s) {
        std::borrow::Cow::Borrowed(s) => kiln_io::phys::lowered_all(s, &mut assets).map_err(bad)?,
        std::borrow::Cow::Owned(dry) => {
            let (s, clouds) = kiln_io::phys::lowered_all(&dry, &mut assets).map_err(bad)?;
            (std::borrow::Cow::Owned(s.into_owned()), clouds)
        }
    };
    if !assets.gas.is_empty() {
        kiln_io::gas::hide(&assets.gas, s.to_mut());
    }
    if !assets.seas.is_empty() {
        kiln_io::water::hide(&assets.seas, s.to_mut());
    }
    Ok((s, clouds))
}

#[allow(clippy::too_many_arguments)]
fn render_one(
    job: &Job,
    s: &Scene,
    base: &Path,
    frames: &[i32],
    remap: Option<&[(i32, i32)]>,
    sess: &mut Option<BlenderSession>,
    res: &mut RenderResult,
) -> Result<(), BridgeError> {
    let (plain, clouds) = baked(s, base)?;
    let s: &Scene = &plain;
    let spp = job.spp.unwrap_or(s.render.spp);
    let mut backend = Backend::BlenderBridge;
    if job.engine != Engine::Cycles && job.backend == BackendPick::Standalone {
        return Err(BridgeError::Unsupported {
            backend: "cycles-standalone".into(),
            features: vec![format!("engine {}", engine_name(job.engine))],
        });
    }
    if job.engine == Engine::Cycles && job.backend != BackendPick::Bridge {
        let mut un = kiln_cycles::standalone::unsupported(s);
        if !clouds.is_empty() {
            un.push("particles".into());
        }
        // Auto never picks a standalone binary that is not there (KILN_CYCLES unset)
        let have = job.backend == BackendPick::Standalone
            || job
                .cycles
                .clone()
                .unwrap_or_else(|| cycles_cfg(&job.session.work))
                .binary
                .is_file();
        if un.is_empty() && have {
            backend = Backend::CyclesStandalone;
        } else if job.backend == BackendPick::Standalone {
            return Err(BridgeError::Unsupported {
                backend: "cycles-standalone".into(),
                features: un,
            });
        } else if !un.is_empty() {
            res.notes.push(format!(
                "{}: Blender Cycles (standalone lacks: {})",
                s.name,
                un.join(", ")
            ));
        }
    }
    res.backend = backend;
    let name = renderer_name(job.engine, backend);
    if res.renderer.is_empty() {
        res.renderer = name.to_string();
    } else if !res.renderer.contains(name) {
        let prev = res.renderer.trim_start_matches("mixed: ").to_string();
        res.renderer = format!("mixed: {prev} + {name}");
    }
    let tmp = if remap.is_some() {
        job.out.join(format!(".shot-{}", s.name))
    } else {
        job.out.clone()
    };
    let files: Vec<(i32, PathBuf)> = match backend {
        Backend::CyclesStandalone => {
            let cfg = job
                .cycles
                .clone()
                .unwrap_or_else(|| cycles_cfg(&job.session.work));
            let tr = Instant::now();
            let fr = kiln_cycles::standalone::render(s, base, frames, spp, &tmp, &cfg)
                .map_err(|msg| BridgeError::Io { msg })?;
            res.timings.render_ms += ms(tr);
            res.timings.frame_ms.extend(fr.iter().map(|x| x.ms));
            for e in fr.iter().flat_map(|x| x.errors.iter()) {
                let n = format!("cycles: {e}");
                if !res.warn.contains(&n) && res.warn.len() < 50 {
                    res.warn.push(n);
                }
            }
            fr.into_iter().map(|x| (x.frame, x.png)).collect()
        }
        Backend::BlenderBridge => {
            if sess.is_none() {
                let ss = BlenderSession::start(job.session.clone())?;
                res.timings.start_ms += ss.start_ms;
                *sess = Some(ss);
            }
            let ss = sess.as_mut().unwrap();
            let l = ss.load_baked(s, clouds, base)?;
            res.timings.load_ms += l.wall_ms;
            res.notes.extend(l.notes.iter().take(20).cloned());
            res.warn.extend(l.warn.iter().take(50).cloned());
            let r = ss.render(frames, engine_name(job.engine), spp, &tmp)?;
            res.timings.render_ms += r.wall_ms;
            res.timings.frame_ms.extend(&r.frame_ms);
            frames.iter().copied().zip(r.files).collect()
        }
    };
    for (f, p) in files {
        let g = remap.and_then(|m| m.iter().find(|(l, _)| *l == f).map(|x| x.1));
        match g {
            Some(g) => {
                let dst = job.out.join(format!("frame_{g:04}.png"));
                std::fs::rename(&p, &dst).map_err(|e| BridgeError::Io { msg: e.to_string() })?;
                res.images.push(dst);
            }
            None => res.images.push(p),
        }
    }
    if remap.is_some() {
        let _ = std::fs::remove_dir(&tmp);
    }
    Ok(())
}

/// The GPU H.264 encoder for this platform: VideoToolbox on macOS, NVENC elsewhere (never a CPU
/// encoder).
///
/// ```
/// let e = kiln_bridge::h264_encoder();
/// assert_eq!(e, if cfg!(target_os = "macos") { "h264_videotoolbox" } else { "h264_nvenc" });
/// ```
pub fn h264_encoder() -> &'static str {
    if cfg!(target_os = "macos") {
        "h264_videotoolbox"
    } else {
        "h264_nvenc"
    }
}

/// Encode `out/frame_%04d.png` (a contiguous frame range) into `out/out.mp4` with GPU H.264
/// ([`h264_encoder`]).
///
/// ```
/// let e = kiln_bridge::encode_mp4(std::path::Path::new("."), &[0, 2], 30.0).unwrap_err();
/// assert!(e.to_string().contains("contiguous"));
/// ```
pub fn encode_mp4(out: &Path, frames: &[i32], fps: f32) -> Result<PathBuf, BridgeError> {
    let contiguous = frames.windows(2).all(|w| w[1] == w[0] + 1);
    if !contiguous || frames.is_empty() {
        return Err(BridgeError::Io {
            msg: "mp4 needs a contiguous frame range".into(),
        });
    }
    let mp4 = out.join("out.mp4");
    let o = std::process::Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-framerate"])
        .arg(format!("{fps}"))
        .args(["-start_number"])
        .arg(frames[0].to_string())
        .arg("-i")
        .arg(out.join("frame_%04d.png"))
        .args(["-vf", kiln_io::film::TO_VIDEO, "-c:v", h264_encoder(), "-b:v", "16M"])
        .arg(&mp4)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| BridgeError::Io {
            msg: format!("ffmpeg: {e}"),
        })?;
    if !o.status.success() {
        let said = String::from_utf8_lossy(&o.stderr);
        return Err(BridgeError::Io {
            msg: format!("ffmpeg failed ({}): {}", o.status, kiln_io::film::ffmpeg_said(&said)),
        });
    }
    Ok(mp4)
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1e5).round() / 100.0
}

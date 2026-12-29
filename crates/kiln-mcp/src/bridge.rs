//! The `kiln-bridge` backend (feature `bridge`): one warm headless Blender per open project.
//!
//! - The session starts lazily on the first `mode=blender` render or `run`, loads the scene once,
//!   then brings it up to each committed revision with `BlenderSession::apply` (incremental: a
//!   transform is ~1 ms, a material ~3 ms; mesh/skin changes fall back to a reload, and the job
//!   line says so).
//! - `engine=cycles` is always Blender's Cycles. The standalone Cycles build (`KILN_CYCLES`, Cycles
//!   XML, not Blender) runs only for `engine=kiln-cycles`, which fails when the build is missing or
//!   cannot render the scene; neither ever stands in for the other.
//! - `run` executes bpy in the same session; its output is capped by the caller and nothing is
//!   written back. A snippet may change Blender behind the IR, so the next render reloads first.
//! - A Blender crash returns `E_BRIDGE` and drops the session; the next call starts a fresh one.
//! - Dropping the backend (server exit) quits Blender.
use crate::backend::*;
use kiln_bridge::session::{BlenderSession, Loaded, SessionCfg};
use kiln_bridge::BridgeError;
use kiln_ir::{Engine, Scene};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Samples for a Blender-mode render: the scene's `render.spp`, except that Cycles uses 128 when
/// samples were never set (the Phase 0 reference setting, kiln-bridge spp policy). An explicit
/// `render samples=64` is kept even though it equals the default.
///
/// ```
/// let mut s = kiln_ir::Scene::new("s");
/// assert_eq!(kiln_mcp::bridge::spp_for(&s, kiln_ir::Engine::Cycles), 128);
/// assert_eq!(kiln_mcp::bridge::spp_for(&s, kiln_ir::Engine::Eevee), 64);
/// s.render.spp = 32;
/// assert_eq!(kiln_mcp::bridge::spp_for(&s, kiln_ir::Engine::Cycles), 32);
/// let s = kiln_lang::parse("kiln 1\nscene s\nrender samples=64\n").unwrap();
/// assert_eq!(kiln_mcp::bridge::spp_for(&s, kiln_ir::Engine::Cycles), 64);
/// ```
pub fn spp_for(s: &Scene, engine: Engine) -> u32 {
    let d = kiln_ir::Render::default().spp;
    match engine {
        Engine::Cycles if s.render.spp == d && !s.render.spp_set => 128,
        _ => s.render.spp.max(1),
    }
}

/// A `run` snippet's own Python error (`E_RUN`), told apart from a broken bridge (`E_BRIDGE`):
/// the snippet runs in its own namespace, so the scene and the runtime are unchanged.
///
/// ```
/// let e = kiln_mcp::bridge::run_error("KeyError: 'Cube'", "line 2, in <module>");
/// assert_eq!(e.code, "E_RUN");
/// assert!(e.msg.contains("KeyError") && e.hint.contains("line 2"));
/// ```
pub fn run_error(msg: &str, trace: &str) -> BackendError {
    let at = trace
        .lines()
        .rev()
        .find(|l| l.contains("line ") && !l.contains("kiln_server"))
        .map(|l| format!("{}; ", l.trim()))
        .unwrap_or_default();
    BackendError::new(
        "E_RUN",
        format!("snippet raised {}", crate::out::clip(msg, 300)),
        format!("{at}fix the snippet; the scene and the bridge are unchanged"),
    )
}

/// Map a bridge error to a tool error (`E_NO_BLENDER` or `E_BRIDGE`, one line, capped).
///
/// ```
/// let e = kiln_bridge::BridgeError::Compile { msg: "no asset a.glb".into() };
/// assert_eq!(kiln_mcp::bridge::conv(e).code, "E_BRIDGE");
/// ```
pub fn conv(e: BridgeError) -> BackendError {
    let cap = |s: String| -> String {
        let s = s.replace('\n', " | ");
        if s.len() > 400 {
            format!("{}...", &s[..s.floor_char_boundary(400)])
        } else {
            s
        }
    };
    match e {
        BridgeError::NeedsBlender { msg, hint } => BackendError::new("E_NO_BLENDER", msg, hint),
        BridgeError::Compile { msg } => BackendError::new(
            "E_BRIDGE",
            cap(format!("compile: {msg}")),
            "check asset paths in the scene",
        ),
        BridgeError::Blender { op, msg, trace } => {
            let last = trace
                .lines()
                .rev()
                .find(|l| !l.starts_with("warn:") && !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .to_string();
            let m = if last.is_empty() || msg.contains(&last) {
                format!("blender {op}: {msg}")
            } else {
                format!("blender {op}: {msg} ({last})")
            };
            BackendError::new("E_BRIDGE", cap(m), "")
        }
        other => {
            let m = other.to_string();
            let hint = kiln_io::film::card_full(&m).unwrap_or("");
            BackendError::new("E_BRIDGE", cap(m), hint)
        }
    }
}

/// The standalone Cycles build for `engine=kiln-cycles`, or why it cannot render `s` (`particles`: it had some).
fn standalone_cfg(
    s: &Scene,
    particles: bool,
    work: &Path,
) -> Result<kiln_cycles::standalone::CyclesCfg, BackendError> {
    let hint = "engine=cycles is Blender Cycles";
    let cfg = kiln_bridge::cycles_cfg(work);
    if !cfg.binary.is_file() {
        return Err(BackendError::new(
            "E_NO_CYCLES",
            format!("no standalone Cycles at {}", cfg.binary.display()),
            format!("set KILN_CYCLES to its binary; {hint}"),
        ));
    }
    let mut un = kiln_cycles::standalone::unsupported(s);
    if crate::riglower::has_rig(s) {
        un.push("rig lines".into());
    }
    if particles {
        un.push("particles".into());
    }
    if un.is_empty() {
        return Ok(cfg);
    }
    Err(BackendError::new(
        "E_UNSUPPORTED",
        format!(
            "standalone Cycles lacks {}",
            crate::out::clip(&un.join(", "), 200)
        ),
        hint,
    ))
}

fn engine_name(e: Engine) -> &'static str {
    match e {
        Engine::Eevee => "eevee",
        Engine::Cycles => "cycles",
        Engine::Workbench => "workbench",
    }
}

fn ms_txt(ms: f64) -> String {
    if ms < 10.0 {
        format!("{ms:.1}ms")
    } else {
        format!("{ms:.0}ms")
    }
}

/// Sync summary, rendered `(frame, png)` files, mean wall ms per frame.
type Frames = (String, Vec<(i32, PathBuf)>, f64);

/// Notes of the compiler and warnings of the Blender side as lines for a reply: the first four, then a count.
fn told(notes: &[String], warn: &[String], n_warn: usize) -> String {
    const MOST: usize = 4;
    let mut t = String::new();
    for l in notes.iter().chain(warn).take(MOST) {
        let short: String = l.chars().take(240).collect();
        t += &format!("\nnote: {}{}", short.replace('\n', " "), if short.len() < l.len() { "..." } else { "" });
    }
    let all = notes.len() + n_warn.max(warn.len());
    if all > MOST {
        t += &format!("\nnote: {} more", all - MOST);
    }
    t
}

/// Whether a `run` snippet looks like it changes Blender data (an attribute or item assignment,
/// an operator, a data-block new/remove/link, a keyframe), not only reads it.
///
/// ```
/// use kiln_mcp::bridge::writes;
/// assert!(writes("bpy.data.objects['A'].location.x = 2"));
/// assert!(writes("for d in prefs.devices: d.use = True"));
/// assert!(writes("o.scale *= 2"));
/// assert!(writes("bpy.ops.object.delete()"));
/// assert!(!writes("print(bpy.data.objects['A'].location.x == 2)"));
/// assert!(!writes("me = bpy.data.objects['Glass'].data\nprint(len(me.vertices))"));
/// assert!(!writes("f(a=1, b=[2])  # x.y = 3"));
/// ```
pub fn writes(code: &str) -> bool {
    const CALLS: [&str; 8] = [
        "bpy.ops.",
        ".new(",
        ".remove(",
        ".link(",
        ".unlink(",
        ".clear(",
        "keyframe_",
        ".foreach_set(",
    ];
    code.lines().any(|l| {
        let l = l.split('#').next().unwrap_or("");
        if CALLS.iter().any(|c| l.contains(c)) {
            return true;
        }
        let b = l.as_bytes();
        let mut depth = 0i32;
        for (i, &c) in b.iter().enumerate() {
            match c {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth -= 1,
                b'=' if depth == 0 => {
                    let prev = if i > 0 { b[i - 1] } else { b' ' };
                    if matches!(prev, b'=' | b'<' | b'>' | b'!') || b.get(i + 1) == Some(&b'=') {
                        continue;
                    }
                    let lhs = l[..i].trim_end_matches(['+', '-', '*', '/', '%', '|', '&', ' ']);
                    return lhs.contains('.') || lhs.contains('[');
                }
                _ => {}
            }
        }
        false
    })
}

/// The warm-Blender backend.
pub struct KilnBridge {
    cfg: SessionCfg,
    sess: Option<BlenderSession>,
    /// Project directory of the loaded scene.
    dir: PathBuf,
    /// A `run` snippet ran since the last load: reload before the next render.
    stale: bool,
    /// The "bpy changes stay until the next render" note was given since the last load.
    noted: bool,
    /// Crashes so far (the session was restarted after each).
    pub crashes: u32,
    /// Last sync, e.g. `apply 0.8ms` (for tests and logs).
    pub last_sync: String,
    /// What the last load or edit could not carry over to Blender, as `note:` lines.
    told: String,
    /// Rest meshes of `armature=` objects (vertex groups for Blender's Armature modifier).
    rigs: crate::riglower::RigCache,
    /// The loaded scene had per-object material overrides (lowered to mesh copies): the next
    /// sync loads in full instead of diffing the copies.
    over: bool,
}

impl Default for KilnBridge {
    fn default() -> Self {
        Self::new(SessionCfg::default())
    }
}

impl KilnBridge {
    /// New backend; Blender starts on first use.
    ///
    /// ```
    /// let b = kiln_mcp::bridge::KilnBridge::new(Default::default());
    /// assert!(!b.started());
    /// ```
    pub fn new(cfg: SessionCfg) -> KilnBridge {
        KilnBridge {
            cfg,
            sess: None,
            dir: PathBuf::new(),
            stale: false,
            noted: false,
            crashes: 0,
            last_sync: String::new(),
            told: String::new(),
            over: false,
            rigs: Default::default(),
        }
    }

    /// Whether a Blender session is running.
    pub fn started(&self) -> bool {
        self.sess.is_some()
    }

    /// Blender's pid, when running.
    pub fn pid(&self) -> Option<u32> {
        self.sess.as_ref().map(|s| s.pid())
    }

    /// Turn a session error into a tool error; a dead Blender is dropped (restarted next call).
    fn fail(&mut self, e: BridgeError) -> BackendError {
        let closed = matches!(&e, BridgeError::Io { .. })
            || matches!(&e, BridgeError::Blender { msg, .. } if msg.contains("closed the connection"));
        let dead = closed || self.sess.as_mut().is_some_and(|s| !s.alive());
        if dead && self.sess.is_some() {
            self.sess = None;
            self.crashes += 1;
            let op = match &e {
                BridgeError::Blender { op, .. } => op.clone(),
                _ => "a call".into(),
            };
            return BackendError::new(
                "E_BRIDGE",
                format!("Blender crashed during {op}; session restarted"),
                "retry: the next call starts a fresh Blender and reloads the scene",
            );
        }
        conv(e)
    }

    /// Bring the warm session to `scene` (start + load, apply, or nothing). `render` reloads a
    /// session a `run` snippet touched.
    fn sync(
        &mut self,
        scene: &Scene,
        dir: &Path,
        render: Option<&[i32]>,
    ) -> Result<String, BackendError> {
        // Blender binds materials per mesh here: overrides become mesh copies, loaded in full
        let frames = render.and_then(|f| crate::geolower::span(scene, f));
        let render = render.is_some();
        let (geo, _) = crate::geolower::lowered_at(scene, dir, frames);
        let geo = crate::geolower::raised(scene, geo, dir);
        // rigs: Blender poses them; skinned meshes go over with their rest mesh and weights
        let (geo, unrigged) = crate::riglower::for_bridge(&geo, dir, &mut self.rigs);
        let geo = geo.into_owned();
        let scene: &Scene = &geo;
        let over = scene.objects.iter().any(|o| !o.mats.is_empty());
        let lowered = scene.lower_mat_overrides();
        let scene: &Scene = &lowered;
        let mut parts = vec![];
        if self.sess.as_mut().is_some_and(|s| !s.alive()) {
            self.sess = None;
            self.crashes += 1;
        }
        if self.sess.is_none() {
            let s = BlenderSession::start(self.cfg.clone()).map_err(conv)?;
            parts.push(format!("start {}", ms_txt(s.start_ms)));
            self.sess = Some(s);
            self.stale = false;
            self.noted = false;
        }
        let s = self.sess.as_mut().expect("session");
        let load =
            s.scene().is_none() || self.dir != dir || (render && self.stale) || over || self.over;
        let mut r: Result<Option<Loaded>, BridgeError> = if load {
            s.load(scene, dir).map(Some)
        } else if s
            .scene()
            .is_some_and(|c| kiln_ir::diff(c, scene).is_empty())
        {
            Ok(None)
        } else {
            s.apply(scene, None).map(Some)
        };
        if matches!(r, Err(BridgeError::Blender { .. })) && self.stale {
            // a `run` snippet left Blender in a state the scene no longer loads into: start a
            // fresh Blender once and load again, instead of failing every later call
            if let Some(old) = self.sess.take() {
                let _ = old.close();
            }
            let mut s = BlenderSession::start(self.cfg.clone()).map_err(conv)?;
            parts.push(format!("restart {} (after run)", ms_txt(s.start_ms)));
            r = s.load(scene, dir).map(Some);
            self.sess = Some(s);
        }
        match r {
            Ok(l) => {
                let why_stale = load && self.stale;
                self.dir = dir.to_path_buf();
                self.over = over;
                if load {
                    self.stale = false;
                    self.noted = false;
                }
                self.told = l.as_ref().map_or(String::new(), |l| {
                    let notes: Vec<String> = unrigged.iter().chain(&l.notes).cloned().collect();
                    told(&notes, &l.warn, l.n_warn)
                });
                parts.push(match l {
                    None => "warm".into(),
                    Some(l) => match (&l.reloaded, load) {
                        (Some(why), _) => format!("reload {} ({why})", ms_txt(l.wall_ms)),
                        (None, true) if why_stale => {
                            format!("reload {} (after run)", ms_txt(l.wall_ms))
                        }
                        (None, true) => format!("load {}", ms_txt(l.wall_ms)),
                        (None, false) => format!("apply {}", ms_txt(l.wall_ms)),
                    },
                });
                self.last_sync = parts.join(" + ");
                Ok(self.last_sync.clone())
            }
            Err(e) => Err(self.fail(e)),
        }
    }

    /// Render through the warm session into `tmp/frame_%04d.png`, one frame per call so the job
    /// shows progress. Returns the files and the mean wall ms per frame.
    fn bridge_frames(
        &mut self,
        scene: &Scene,
        dir: &Path,
        req: &BlenderReq,
        spp: u32,
        tmp: &Path,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Frames, BackendError> {
        let sync = self.sync(scene, dir, Some(&req.frames))?;
        let mut files = vec![];
        if let Some(s) = self.sess.as_mut() {
            s.layers.clone_from(&req.layers);
        }
        let t = Instant::now();
        for (i, f) in req.frames.iter().enumerate() {
            let r = self.sess.as_mut().expect("session").render(
                &[*f],
                engine_name(req.engine),
                spp,
                tmp,
            );
            match r {
                Ok(r) => files.extend(r.files.into_iter().map(|p| (*f, p))),
                Err(e) => return Err(self.fail(e)),
            }
            progress(i + 1);
        }
        let per = t.elapsed().as_secs_f64() * 1000.0 / req.frames.len().max(1) as f64;
        Ok((sync, files, per))
    }
}

impl BlenderBridge for KilnBridge {
    fn backend(&self) -> String {
        "kiln-bridge".into()
    }

    fn render(
        &mut self,
        scene: &Scene,
        dir: &Path,
        req: &BlenderReq,
        progress: &mut dyn FnMut(usize),
    ) -> Result<BridgeDone, BackendError> {
        let mut s = scene.clone();
        s.render.res = req.res;
        s.render.pct = 100;
        let spp = spp_for(&s, req.engine);
        let parent = req.out.parent().unwrap_or(dir).to_path_buf();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let tmp = parent.join(format!(
            ".kiln-tmp-{}-{}-{nanos}",
            std::process::id(),
            scene.rev
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| io_err(&tmp, e))?;
        let r = self.render_into(&s, dir, req, spp, &tmp, progress);
        let _ = std::fs::remove_dir_all(&tmp);
        r
    }

    fn run(&mut self, scene: &Scene, dir: &Path, code: &str) -> Result<String, BackendError> {
        let sync = self.sync(scene, dir, None)?;
        let r = self.sess.as_mut().expect("session").run_bpy(code);
        self.stale = true;
        let alive = self.sess.as_mut().is_some_and(|s| s.alive());
        let v = match r {
            Ok(v) => v,
            Err(BridgeError::Blender { op, msg, trace })
                if op == "exec" && alive && !msg.contains("closed the connection") =>
            {
                return Err(run_error(&msg, &trace));
            }
            Err(e) => return Err(self.fail(e)),
        };
        let mut out = String::new();
        if let Some(t) = v["stdout"].as_str() {
            out.push_str(t.trim_end());
        }
        if !v["result"].is_null() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("RESULT {}", v["result"]));
        }
        for w in v["warn"].as_array().into_iter().flatten().take(5) {
            out.push_str(&format!("\nwarn: {}", w.as_str().unwrap_or("")));
        }
        if out.is_empty() {
            out.push_str("(no output; print() or set RESULT)");
        }
        if !self.noted && writes(code) {
            self.noted = true;
            // agent test v3 product: run changes outlived several calls and were taken for bugs
            out.push_str(
                "\nnote: bpy changes stay for later run calls only; the next render reloads the \
                 scene from the .kiln (keep a change: edit)",
            );
        }
        out.push_str(&format!(
            "\n({} in Blender, {sync})",
            ms_txt(v["ms"].as_f64().unwrap_or(0.0))
        ));
        out.push_str(&self.told);
        Ok(out)
    }
}

impl KilnBridge {
    fn render_into(
        &mut self,
        s: &Scene,
        dir: &Path,
        req: &BlenderReq,
        spp: u32,
        tmp: &Path,
        progress: &mut dyn FnMut(usize),
    ) -> Result<BridgeDone, BackendError> {
        let n = req.frames.len();
        // standalone Cycles reads plain meshes and keyframes: run code, parametric shapes and physics here (the
        // bridge session does it for Blender)
        let made = if req.standalone {
            let at = crate::geolower::span(s, &req.frames);
            let geo = crate::geolower::raised(s, crate::geolower::lowered_at(s, dir, at).0, dir).into_owned();
            let mut assets = kiln_io::glb::Assets::new(dir);
            let dry = kiln_io::liquid::without(&geo);
            let baked = kiln_io::phys::lowered_all(&dry, &mut assets).map_err(|e| {
                BackendError::new("E_RENDER", e.to_string(), "engine=cycles is Blender Cycles")
            })?;
            let mut s = baked.0.into_owned();
            kiln_io::gas::hide(&assets.gas, &mut s);
            kiln_io::water::hide(&assets.seas, &mut s);
            Some((s, !baked.1.is_empty()))
        } else {
            None
        };
        let (s, particles) = made.as_ref().map_or((s, false), |m| (&m.0, m.1));
        // standalone Cycles and shot sequences bind materials per mesh: lower overrides first
        let lowered = s.lower_mat_overrides();
        let mut said = String::new();
        let (note, files): (String, Vec<(i32, PathBuf)>) = if s
            .timeline
            .shots
            .iter()
            .any(|x| x.ext.is_some())
        {
            // a sequence of external shots: kiln-bridge renders shot by shot (own sessions)
            let job = kiln_bridge::Job {
                scene: &lowered,
                base: dir,
                frames: req.frames.clone(),
                engine: req.engine,
                out: tmp.to_path_buf(),
                spp: Some(spp),
                backend: if req.standalone {
                    kiln_bridge::BackendPick::Standalone
                } else {
                    kiln_bridge::BackendPick::Bridge
                },
                mp4: false,
                session: self.cfg.clone(),
                cycles: None,
            };
            let r = kiln_bridge::render_blender(&job).map_err(conv)?;
            progress(n);
            let files = req.frames.iter().copied().zip(r.images).collect();
            (
                format!(
                    "{} per shot; {:.2}s/f",
                    r.backend.label(),
                    r.timings.total_ms / 1000.0 / n.max(1) as f64
                ),
                files,
            )
        } else {
            let standalone = req
                .standalone
                .then(|| standalone_cfg(&lowered, particles, &self.cfg.work))
                .transpose()?;
            match standalone {
                Some(cfg) => {
                    let fr =
                        kiln_cycles::standalone::render(&lowered, dir, &req.frames, spp, tmp, &cfg)
                            .map_err(|m| {
                                BackendError::new("E_RENDER", m, "engine=cycles is Blender Cycles")
                            })?;
                    progress(n);
                    let per = fr.iter().map(|x| x.ms).sum::<f64>() / n.max(1) as f64;
                    let files = fr.into_iter().map(|x| (x.frame, x.png)).collect();
                    (
                        format!("cycles-standalone spp={spp}; {:.2}s/f", per / 1000.0),
                        files,
                    )
                }
                None => {
                    let (sync, files, per) = self.bridge_frames(s, dir, req, spp, tmp, progress)?;
                    said.clone_from(&self.told);
                    (
                        format!("blender-bridge spp={spp}; {sync}; {:.2}s/f", per / 1000.0),
                        files,
                    )
                }
            }
        };
        // inline: one frame, or a contact sheet of the stills / evenly picked frames
        let (jpeg, note) = if req.inline {
            let st: Vec<i32> = req.stills.iter().map(|s| s.0).collect();
            let all: Vec<i32> = files.iter().map(|x| x.0).collect();
            let pick = crate::preview::sheet_pick(&all, &st);
            let paths: Vec<PathBuf> = pick
                .iter()
                .filter_map(|f| files.iter().find(|x| x.0 == *f).map(|x| x.1.clone()))
                .collect();
            let note = if paths.len() > 1 {
                let fs: Vec<String> = pick.iter().map(|f| f.to_string()).collect();
                format!("{note}; inline sheet f{}", fs.join(","))
            } else {
                note
            };
            (crate::preview::sheet_files(&paths).ok(), note)
        } else {
            (None, note)
        };
        if req.video {
            for (f, dst) in &req.stills {
                if let Some((_, p)) = files.iter().find(|x| x.0 == *f) {
                    if let Some(d) = dst.parent() {
                        std::fs::create_dir_all(d).map_err(|e| io_err(d, e))?;
                    }
                    std::fs::copy(p, dst).map_err(|e| io_err(dst, e))?;
                }
            }
            let mp4 = kiln_bridge::encode_mp4(tmp, &req.frames, s.timeline.fps).map_err(conv)?;
            std::fs::rename(&mp4, &req.out).map_err(|e| io_err(&req.out, e))?;
        } else {
            for (f, p) in &files {
                let dst = frame_path(&req.out, *f, n > 1);
                std::fs::rename(p, &dst).map_err(|e| io_err(&dst, e))?;
                if !req.layers.is_empty() {
                    let dst = dst.with_extension("exr");
                    std::fs::rename(p.with_extension("exr"), &dst).map_err(|e| io_err(&dst, e))?;
                }
            }
        }
        Ok(BridgeDone { note: note + &said, jpeg })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Blender cannot carry over reaches the reply: a few lines, then a count.
    #[test]
    fn notes_become_lines_of_the_reply() {
        let l = |n: usize| (0..n).map(|i| format!("thing {i}\nis left out")).collect::<Vec<_>>();
        assert_eq!(told(&[], &[], 0), "");
        assert_eq!(told(&l(1), &["W".into()], 1), "\nnote: thing 0 is left out\nnote: W");
        let t = told(&l(3), &l(5), 9);
        assert!(t.matches("\nnote: ").count() == 5 && t.ends_with("\nnote: 8 more"), "{t}");
        assert!(told(&["x".repeat(900)], &[], 0).ends_with("x..."));
    }
}

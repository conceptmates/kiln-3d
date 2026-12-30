//! One warm headless Blender process driven over a socket (line JSON, see `py/kiln_server.py`): a Unix socket, on Windows, whose
//! Python has none, a port that only this computer reaches.
//! `load` builds a scene from IR, `apply` patches it from a [`ChangeSet`] without a rebuild when it
//! can, `render` writes PNG frames, `run_bpy` runs a snippet. Every call records its latency.
use crate::compile::{self, Opts, Plan, Stats};
use crate::BridgeError;
use kiln_ir::{ChangeSet, Scene};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(not(unix))]
use port::{listen, Stream};
#[cfg(unix)]
use unix::{listen, Stream};

const RT_PY: &str = include_str!("../py/kiln_rt.py");
const SERVER_PY: &str = include_str!("../py/kiln_server.py");

/// Blender 5.3.1 location used when neither `KILN_BLENDER` nor an explicit path is given.
pub const DEFAULT_BLENDER: &str = "sdk/blender-5.3.1-linux-x64/blender";

/// Session settings.
#[derive(Clone, Debug)]
pub struct SessionCfg {
    /// Blender binary (`None`: `KILN_BLENDER`, then `~/sdk/blender-5.3.1-linux-x64/blender`, then `PATH`).
    pub blender: Option<PathBuf>,
    /// Work dir: runtime scripts, socket, Blender log, extracted images, binary meshes.
    pub work: PathBuf,
    /// Start-up timeout.
    pub timeout: Duration,
    /// Compile options for `load`.
    pub native_materials: bool,
}

impl Default for SessionCfg {
    fn default() -> Self {
        SessionCfg {
            blender: None,
            work: default_work(),
            timeout: Duration::from_secs(120),
            native_materials: false,
        }
    }
}

/// `KILN_CACHE`/bridge, else `$XDG_CACHE_HOME/kiln/bridge`, else `~/.cache/kiln/bridge`.
///
/// ```
/// assert!(kiln_bridge::session::default_work().ends_with("bridge"));
/// ```
pub fn default_work() -> PathBuf {
    if let Some(c) = std::env::var_os("KILN_CACHE") {
        return PathBuf::from(c).join("bridge");
    }
    if let Some(c) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(c).join("kiln/bridge");
    }
    let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".cache/kiln/bridge")
}

/// Find Blender: explicit path, `KILN_BLENDER`, `~/sdk/blender-5.3.1-linux-x64/blender`, `blender` on `PATH`.
///
/// ```
/// use std::path::Path;
/// let e = kiln_bridge::session::find_blender(Some(Path::new("/nonexistent/blender"))).unwrap_err();
/// assert!(matches!(e, kiln_bridge::BridgeError::NeedsBlender { .. }));
/// ```
pub fn find_blender(explicit: Option<&Path>) -> Result<PathBuf, BridgeError> {
    let hint = "install Blender 5.3.1 and set KILN_BLENDER=/path/to/blender".to_string();
    if let Some(p) = explicit {
        return if p.is_file() {
            Ok(p.to_path_buf())
        } else {
            Err(BridgeError::NeedsBlender {
                msg: format!("{} not found", p.display()),
                hint,
            })
        };
    }
    if let Some(p) = std::env::var_os("KILN_BLENDER") {
        let p = PathBuf::from(p);
        return if p.is_file() {
            Ok(p)
        } else {
            Err(BridgeError::NeedsBlender {
                msg: format!("KILN_BLENDER={} not found", p.display()),
                hint,
            })
        };
    }
    if let Some(h) = std::env::home_dir() {
        let p = h.join(DEFAULT_BLENDER);
        if p.is_file() {
            return Ok(p);
        }
    }
    for d in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let p = d.join("blender");
        if p.is_file() {
            return Ok(p);
        }
    }
    Err(BridgeError::NeedsBlender {
        msg: "Blender not found (KILN_BLENDER, ~/sdk, PATH)".into(),
        hint,
    })
}

/// Write the runtime scripts into `work/py-<hash>/` (once per content) and return the server path.
fn install_py(work: &Path) -> Result<PathBuf, BridgeError> {
    let h = kiln_cycles::imgcache::fnv(format!("{RT_PY}{SERVER_PY}").as_bytes());
    let dir = work.join(format!("py-{h:08x}"));
    let server = dir.join("kiln_server.py");
    if !server.is_file() {
        std::fs::create_dir_all(&dir).map_err(io)?;
        kiln_cycles::imgcache::write_atomic(&dir.join("kiln_rt.py"), RT_PY.as_bytes())
            .map_err(|msg| BridgeError::Io { msg })?;
        kiln_cycles::imgcache::write_atomic(&server, SERVER_PY.as_bytes())
            .map_err(|msg| BridgeError::Io { msg })?;
    }
    Ok(server)
}

fn io(e: std::io::Error) -> BridgeError {
    BridgeError::Io { msg: e.to_string() }
}

#[cfg(unix)]
mod unix {
    use std::ffi::OsString;
    use std::os::unix::net::UnixListener;
    pub use std::os::unix::net::UnixStream as Stream;
    use std::path::Path;

    /// Listens at `sock`: what waits for Blender, and the address Blender is given.
    pub fn listen(
        sock: &Path,
    ) -> std::io::Result<(impl FnOnce() -> std::io::Result<Stream> + Send, OsString)> {
        let _ = std::fs::remove_file(sock);
        let l = UnixListener::bind(sock)?;
        Ok((move || l.accept().map(|(s, _)| s), sock.into()))
    }
}

/// Every program of this computer can reach a port, so Blender first says a word that only it was told.
#[cfg_attr(unix, allow(dead_code))]
mod port {
    use std::ffi::OsString;
    use std::hash::{BuildHasher, RandomState};
    use std::io::Read;
    use std::net::TcpListener;
    pub use std::net::TcpStream as Stream;
    use std::path::Path;
    use std::time::Duration;

    /// Listens at a free port: what waits for Blender, and the address Blender is given, `tcp:<port>:<word>`.
    pub fn listen(
        _: &Path,
    ) -> std::io::Result<(impl FnOnce() -> std::io::Result<Stream> + Send, OsString)> {
        let l = TcpListener::bind(("127.0.0.1", 0))?;
        // two hashers with random keys of the system
        let word = format!(
            "{:016x}{:016x}",
            RandomState::new().hash_one(0),
            RandomState::new().hash_one(1)
        );
        let address = format!("tcp:{}:{word}", l.local_addr()?.port()).into();
        let accept = move || loop {
            let (mut s, _) = l.accept()?;
            s.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut said = vec![0; word.len()];
            if s.read_exact(&mut said).is_ok() && said == word.as_bytes() {
                s.set_read_timeout(None)?;
                // one line there, one line back: nothing to collect
                s.set_nodelay(true)?;
                return Ok(s);
            }
        };
        Ok((accept, address))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::io::Write;

        #[test]
        fn only_who_knows_the_word_gets_in() {
            let (accept, address) = listen(Path::new("")).unwrap();
            let address = address.into_string().unwrap();
            let [_, port, word] = address.split(':').collect::<Vec<_>>()[..] else {
                panic!("{address}")
            };
            let to = ("127.0.0.1", port.parse::<u16>().unwrap());
            let wait = std::thread::spawn(accept);
            let mut other = Stream::connect(to).unwrap();
            other.write_all(&[b'0'; 32]).unwrap();
            let mut blender = Stream::connect(to).unwrap();
            blender
                .write_all(format!("{word}hello").as_bytes())
                .unwrap();
            let mut got = [0; 5];
            wait.join().unwrap().unwrap().read_exact(&mut got).unwrap();
            assert_eq!(&got, b"hello");
        }
    }
}

/// One latency record.
#[derive(Clone, Debug, Serialize)]
pub struct Lat {
    pub op: String,
    /// Wall time seen by Rust (compile + round trip).
    pub wall_ms: f64,
    /// Time inside Blender.
    pub blender_ms: f64,
}

/// Result of `load` / `apply`.
#[derive(Clone, Debug, Serialize)]
pub struct Loaded {
    pub wall_ms: f64,
    pub compile_ms: f64,
    pub blender_ms: f64,
    /// `Some(reason)` when `apply` fell back to a full load.
    pub reloaded: Option<String>,
    pub stats: Stats,
    pub notes: Vec<String>,
    pub log: Vec<String>,
    pub warn: Vec<String>,
    pub n_warn: usize,
}

/// Result of `render`.
#[derive(Clone, Debug, Serialize)]
pub struct Rendered {
    pub files: Vec<PathBuf>,
    pub frame_ms: Vec<f64>,
    pub wall_ms: f64,
    pub device: Value,
}

/// A warm Blender.
pub struct BlenderSession {
    child: Child,
    rd: BufReader<Stream>,
    wr: Stream,
    id: u64,
    cfg: SessionCfg,
    /// `{"blender": version, "pid"}` from the hello.
    pub hello: Value,
    /// Start-up latency (spawn to hello).
    pub start_ms: f64,
    /// Every call's latency, in order.
    pub lat: Vec<Lat>,
    /// Blender's stdout/stderr.
    pub log_path: PathBuf,
    sock: PathBuf,
    cur: Option<(Scene, Plan)>,
    /// Baked particle systems of the loaded scene, with the lowered scene that names their objects.
    clouds: Option<(Scene, Vec<kiln_io::cloud::Cloud>)>,
    /// Picture layers to write as an EXR beside every PNG of the next renders (names as `render layers=`).
    pub layers: Vec<String>,
}

impl BlenderSession {
    /// Start Blender (factory startup, background) and wait for its hello.
    pub fn start(cfg: SessionCfg) -> Result<BlenderSession, BridgeError> {
        let t = Instant::now();
        let bl = find_blender(cfg.blender.as_deref())?;
        std::fs::create_dir_all(&cfg.work).map_err(io)?;
        let server = install_py(&cfg.work)?;
        let tag = format!(
            "{}-{}",
            std::process::id(),
            t.elapsed().as_nanos() % 1_000_000
        );
        let sock = cfg.work.join(format!("s-{tag}.sock"));
        let (accept, address) = listen(&sock).map_err(io)?;
        let log_path = cfg.work.join(format!("blender-{tag}.log"));
        let log = std::fs::File::create(&log_path).map_err(io)?;
        let mut child = Command::new(&bl)
            .args(["-b", "--factory-startup", "--python"])
            .arg(&server)
            .arg("--")
            .arg(&address)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(io)?)
            .stderr(log)
            .spawn()
            .map_err(|e| BridgeError::NeedsBlender {
                msg: format!("{}: {e}", bl.display()),
                hint: "check KILN_BLENDER".into(),
            })?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(accept());
        });
        let stream = loop {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(Ok(s)) => break s,
                Ok(Err(e)) => return Err(io(e)),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Ok(Some(st)) = child.try_wait() {
                        return Err(BridgeError::Blender {
                            op: "start".into(),
                            msg: format!(
                                "Blender exited ({st}) before connecting; log {}",
                                log_path.display()
                            ),
                            trace: tail(&log_path, 6),
                        });
                    }
                    if t.elapsed() > cfg.timeout {
                        let _ = child.kill();
                        return Err(BridgeError::Blender {
                            op: "start".into(),
                            msg: "start-up timeout".into(),
                            trace: tail(&log_path, 6),
                        });
                    }
                }
                Err(e) => return Err(BridgeError::Io { msg: e.to_string() }),
            }
        };
        let wr = stream.try_clone().map_err(io)?;
        let mut rd = BufReader::new(stream);
        let mut line = String::new();
        rd.read_line(&mut line).map_err(io)?;
        let hello: Value = serde_json::from_str(&line).map_err(|e| BridgeError::Io {
            msg: format!("hello: {e}"),
        })?;
        let start_ms = ms(t);
        Ok(BlenderSession {
            child,
            rd,
            wr,
            id: 0,
            cfg,
            hello,
            start_ms,
            lat: vec![],
            log_path,
            sock,
            cur: None,
            clouds: None,
            layers: vec![],
        })
    }

    fn call(&mut self, op: &str, mut req: Value) -> Result<Value, BridgeError> {
        self.id += 1;
        req["id"] = json!(self.id);
        req["op"] = json!(op);
        let mut line = req.to_string();
        line.push('\n');
        self.wr.write_all(line.as_bytes()).map_err(io)?;
        let mut buf = String::new();
        let n = self.rd.read_line(&mut buf).map_err(io)?;
        if n == 0 {
            return Err(BridgeError::Blender {
                op: op.into(),
                msg: "Blender closed the connection".into(),
                trace: tail(&self.log_path, 8),
            });
        }
        let rep: Value = serde_json::from_str(&buf).map_err(|e| BridgeError::Io {
            msg: format!("reply: {e}"),
        })?;
        if rep["ok"] != json!(true) {
            let e = &rep["error"];
            let mut trace: Vec<String> = e["trace"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(String::from))
                .collect();
            trace.extend(
                rep["warn"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(5)
                    .filter_map(|x| x.as_str().map(|w| format!("warn: {w}"))),
            );
            return Err(BridgeError::Blender {
                op: op.into(),
                msg: format!(
                    "{}: {}",
                    e["kind"].as_str().unwrap_or("?"),
                    e["msg"].as_str().unwrap_or("?")
                ),
                trace: trace.join("\n"),
            });
        }
        Ok(rep)
    }

    fn exec(&mut self, op: &str, code: &str, t: Instant) -> Result<(Value, f64), BridgeError> {
        let rep = self.call("exec", json!({"code": code}))?;
        let bms = rep["ms"].as_f64().unwrap_or(0.0);
        self.lat.push(Lat {
            op: op.into(),
            wall_ms: ms(t),
            blender_ms: bms,
        });
        Ok((rep, bms))
    }

    /// Build `s` (assets relative to `base`) in a factory-empty file.
    pub fn load(&mut self, s: &Scene, base: &Path) -> Result<Loaded, BridgeError> {
        self.load_why(s, base, None)
    }

    fn load_why(
        &mut self,
        s: &Scene,
        base: &Path,
        why: Option<String>,
    ) -> Result<Loaded, BridgeError> {
        let t = Instant::now();
        let opts = Opts {
            native_materials: self.cfg.native_materials,
            cache: self.cfg.work.clone(),
        };
        let (baked, clouds) = crate::baked(s, base)?;
        let plan = compile::plan(&baked, base, &opts)?;
        let c = compile::compile(&baked, &plan)?;
        let compile_ms = ms(t);
        let (rep, bms) = self.exec(if why.is_some() { "reload" } else { "load" }, &c.script, t)?;
        self.cur = Some((s.clone(), plan));
        self.clouds = None;
        if !clouds.is_empty() {
            self.set_clouds(baked.into_owned(), clouds)?;
        }
        Ok(loaded(rep, ms(t), compile_ms, bms, why, c.stats, c.notes))
    }

    /// [`Self::load`] of an already baked scene and its particle systems.
    pub(crate) fn load_baked(
        &mut self,
        s: &Scene,
        clouds: Vec<kiln_io::cloud::Cloud>,
        base: &Path,
    ) -> Result<Loaded, BridgeError> {
        let l = self.load(s, base)?;
        if !clouds.is_empty() {
            self.set_clouds(s.clone(), clouds)?;
        }
        Ok(l)
    }

    fn set_clouds(
        &mut self,
        s: Scene,
        clouds: Vec<kiln_io::cloud::Cloud>,
    ) -> Result<(), BridgeError> {
        self.exec("particles", crate::particles::PY, Instant::now())?;
        self.clouds = Some((s, clouds));
        Ok(())
    }

    /// [`Self::render`] with particles: a few frames at a time, their quads and copies on disk meanwhile.
    fn render_particles(
        &mut self,
        frames: &[i32],
        engine: &str,
        spp: u32,
        out: &Path,
    ) -> Result<Rendered, BridgeError> {
        let Some((s, clouds)) = self.clouds.take() else {
            return self.render(frames, engine, spp, out);
        };
        let dir = self.cfg.work.join("particles");
        let mut files = vec![];
        let r = (|| {
            std::fs::create_dir_all(&dir).map_err(io)?;
            let per = crate::particles::frame_bytes(&clouds).max(1);
            let batch = (crate::particles::BATCH_BYTES / per).clamp(1, 64) as usize;
            let mut all: Option<Rendered> = None;
            for part in frames.chunks(batch) {
                let (rep, _) = self.exec(
                    "particle views",
                    &format!("RESULT = particle_views({part:?})"),
                    Instant::now(),
                )?;
                let mut show = serde_json::Map::new();
                for (k, f) in part.iter().enumerate() {
                    let v = crate::particles::view(&rep["result"][k]).ok_or(BridgeError::Io {
                        msg: "no camera from Blender".into(),
                    })?;
                    let d = crate::particles::write(&s, &clouds, *f, &v, &dir, &mut files)?;
                    show.insert(f.to_string(), json!(d));
                }
                let code = format!(
                    "import json\nparticle_frames(json.loads({}))",
                    json!(Value::Object(show).to_string())
                );
                self.exec("particle frames", &code, Instant::now())?;
                let r = self.render(part, engine, spp, out)?;
                for p in files.drain(..) {
                    let _ = std::fs::remove_file(p);
                }
                match &mut all {
                    None => all = Some(r),
                    Some(a) => {
                        a.files.extend(r.files);
                        a.frame_ms.extend(r.frame_ms);
                        a.wall_ms += r.wall_ms;
                    }
                }
            }
            all.ok_or(BridgeError::Io {
                msg: "no frames to render".into(),
            })
        })();
        for p in files {
            let _ = std::fs::remove_file(p);
        }
        self.clouds = Some((s, clouds));
        r
    }

    /// Bring the loaded scene to `new`. `cs` defaults to `kiln_ir::diff(old, new)`. Changes that need a
    /// rebuild (meshes, skins, clips, ...) fall back to a full load; `reloaded` says why.
    pub fn apply(&mut self, new: &Scene, cs: Option<&ChangeSet>) -> Result<Loaded, BridgeError> {
        let t = Instant::now();
        let Some((old, plan)) = self.cur.take() else {
            return Err(BridgeError::Compile {
                msg: "apply before load".into(),
            });
        };
        let own;
        let cs = match cs {
            Some(c) => c,
            None => {
                own = kiln_ir::diff(&old, new);
                &own
            }
        };
        let base = plan.base.clone();
        if old.needs_bake() || new.needs_bake() {
            return self.load_why(new, &base, Some("physics and code are baked again".into()));
        }
        if old.has_moves() || new.has_moves() || old.has_shots() || new.has_shots() {
            return self.load_why(new, &base, Some("camera moves are keyed again".into()));
        }
        match compile::delta(&old, new, cs, &plan) {
            Ok(c) => {
                let compile_ms = ms(t);
                self.cur = Some((new.clone(), plan));
                let (rep, bms) = self.exec("apply", &c.script, t)?;
                Ok(loaded(rep, ms(t), compile_ms, bms, None, c.stats, c.notes))
            }
            Err(BridgeError::NeedsReload { why }) => self.load_why(new, &base, Some(why)),
            Err(e) => {
                self.cur = Some((old, plan));
                Err(e)
            }
        }
    }

    /// Render `frames` with `engine` ("eevee" | "cycles") at `spp` into `out/frame_%04d.png`.
    pub fn render(
        &mut self,
        frames: &[i32],
        engine: &str,
        spp: u32,
        out: &Path,
    ) -> Result<Rendered, BridgeError> {
        if self.clouds.is_some() && !frames.is_empty() {
            return self.render_particles(frames, engine, spp, out);
        }
        let t = Instant::now();
        let rep = self.call(
            "render",
            json!({"engine": engine, "spp": spp, "frames": frames, "out": out, "layers": self.layers}),
        )?;
        let frame_ms: Vec<f64> = rep["frame_ms"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        let files = rep["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(PathBuf::from))
            .collect();
        let device = json!({"devices": rep["devices"], "gpu": rep["gpu"]});
        self.lat.push(Lat {
            op: format!("render:{engine}"),
            wall_ms: ms(t),
            blender_ms: rep["ms"].as_f64().unwrap_or(0.0),
        });
        Ok(Rendered {
            files,
            frame_ms,
            wall_ms: ms(t),
            device,
        })
    }

    /// Run a bpy snippet in its own fresh namespace (`bpy`, `C`, `D`, `math`, `Vector`, `Matrix`,
    /// `Euler`, `S`, and `K` = the runtime module), so names it assigns never replace the runtime's
    /// own calls. A snippet may set `RESULT` to return a JSON value; its `print()` / stderr output
    /// comes back as `stdout` (last 8 KB).
    pub fn run_bpy(&mut self, code: &str) -> Result<Value, BridgeError> {
        let t = Instant::now();
        let rep = self.call("exec", json!({"code": code, "capture": true, "ns": "run"}))?;
        self.lat.push(Lat {
            op: "run_bpy".into(),
            wall_ms: ms(t),
            blender_ms: rep["ms"].as_f64().unwrap_or(0.0),
        });
        Ok(
            json!({"result": rep.get("result").cloned().unwrap_or(Value::Null), "stdout": rep["stdout"], "log": rep["log"], "warn": rep["warn"], "ms": ms(t)}),
        )
    }

    /// Round trip with no work (protocol latency).
    pub fn ping(&mut self) -> Result<f64, BridgeError> {
        let t = Instant::now();
        self.call("ping", json!({}))?;
        Ok(ms(t))
    }

    /// Whether the Blender process is still running (false after a crash or `quit`).
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Blender's process id.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Forget the loaded scene, so the next `apply` fails and callers `load` again (used after a
    /// `run_bpy` snippet that may have changed Blender's state behind the IR).
    pub fn invalidate(&mut self) {
        self.cur = None;
    }

    /// The scene currently loaded.
    pub fn scene(&self) -> Option<&Scene> {
        self.cur.as_ref().map(|c| &c.0)
    }

    /// Quit Blender.
    pub fn close(mut self) -> Result<(), BridgeError> {
        self.shutdown();
        Ok(())
    }

    fn shutdown(&mut self) {
        let _ = self.call("quit", json!({}));
        for _ in 0..40 {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.sock);
    }
}

impl Drop for BlenderSession {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            self.shutdown();
        }
    }
}

fn loaded(
    rep: Value,
    wall_ms: f64,
    compile_ms: f64,
    blender_ms: f64,
    why: Option<String>,
    stats: Stats,
    notes: Vec<String>,
) -> Loaded {
    let strs = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(String::from))
            .collect()
    };
    Loaded {
        wall_ms,
        compile_ms,
        blender_ms,
        reloaded: why,
        stats,
        notes,
        log: strs(&rep["log"]),
        warn: strs(&rep["warn"]),
        n_warn: rep["n_warn"].as_u64().unwrap_or(0) as usize,
    }
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1e5).round() / 100.0
}

fn tail(p: &Path, n: usize) -> String {
    let s = std::fs::read_to_string(p).unwrap_or_default();
    let v: Vec<&str> = s.lines().collect();
    v[v.len().saturating_sub(n)..].join("\n")
}

/// Cold path for comparison: one fresh Blender process that loads `script` and renders, then exits.
/// Returns the wall time of the whole process (ms) and Blender's per-frame times.
pub fn render_cold(
    cfg: &SessionCfg,
    script: &str,
    frames: &[i32],
    engine: &str,
    spp: u32,
    out: &Path,
) -> Result<(f64, Vec<f64>), BridgeError> {
    let t = Instant::now();
    let bl = find_blender(cfg.blender.as_deref())?;
    std::fs::create_dir_all(&cfg.work).map_err(io)?;
    let server = install_py(&cfg.work)?;
    let req = cfg.work.join(format!("cold-{}.json", std::process::id()));
    let reqs = json!([{"id": 1, "op": "exec", "code": script}, {"id": 2, "op": "render", "engine": engine, "spp": spp, "frames": frames, "out": out}]);
    std::fs::write(&req, reqs.to_string()).map_err(io)?;
    let o = Command::new(&bl)
        .args(["-b", "--factory-startup", "--python"])
        .arg(&server)
        .args(["--", "-"])
        .arg(&req)
        .output()
        .map_err(io)?;
    let _ = std::fs::remove_file(&req);
    let txt = String::from_utf8_lossy(&o.stdout);
    let mut frame_ms = vec![];
    let mut n_ok = 0;
    for l in txt.lines().filter_map(|l| l.strip_prefix("KILN_REPLY ")) {
        let v: Value = serde_json::from_str(l).unwrap_or(Value::Null);
        if v["ok"] != json!(true) {
            return Err(BridgeError::Blender {
                op: "cold".into(),
                msg: v["error"]["msg"].as_str().unwrap_or("?").into(),
                trace: String::new(),
            });
        }
        n_ok += 1;
        if let Some(a) = v["frame_ms"].as_array() {
            frame_ms = a.iter().filter_map(Value::as_f64).collect();
        }
    }
    if n_ok < 2 {
        return Err(BridgeError::Blender {
            op: "cold".into(),
            msg: "no reply".into(),
            trace: String::from_utf8_lossy(&o.stderr)
                .lines()
                .rev()
                .take(5)
                .collect::<Vec<_>>()
                .join("\n"),
        });
    }
    Ok((ms(t), frame_ms))
}

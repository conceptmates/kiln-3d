//! # kiln-plugin
//!
//! Plug-and-play plugins and custom scripts for Kiln: drop a folder into `./plugins/` (project)
//! or `~/.kiln/plugins/` (user) and it is usable at once, by people and agents. No rebuild.
//!
//! - **WASM** plugins run in wasmtime: fresh instance per call, epoch timeout, memory cap, no
//!   WASI; file access only through `kiln.read_asset` for files the manifest lists.
//! - **Python** plugins and plain scripts run in a warm subprocess speaking newline JSON-RPC,
//!   with timeout + kill, capped output and a memory limit.
//!
//! Operators never touch the scene. They get a read-only JSON view ([`build_view`]) plus args and
//! return proposed edits ([`Proposal`]); the host checks them against the manifest's
//! capabilities ([`check`]) and applies them as ONE kiln-ir transaction ([`apply`]): one rev,
//! one [`ChangeSet`](kiln_ir::ChangeSet), undo for free. Errors are structured
//! ([`PluginError`]: code, message, hint), like kiln-mcp.
//!
//! ```no_run
//! use kiln_plugin::*;
//! let reg = Registry::discover(&Registry::default_roots(std::path::Path::new(".")));
//! println!("{}", reg.describe()); // one line per operator
//! let mut host = Host::new(reg, HostConfig::default());
//! let mut scene = kiln_lang::parse(&std::fs::read_to_string("scene.kiln").unwrap()).unwrap();
//! let out = host
//!     .run(&mut scene, std::path::Path::new("."), "array", &serde_json::json!({"count": 3}), Some("Bottle"))
//!     .unwrap();
//! println!("{}", out.summary(&scene)); // ok rev 1: + Bottle.001, ...
//! ```
pub mod cli;
mod edit;
mod error;
pub mod files;
mod install;
mod manifest;
pub mod particles;
mod py;
mod registry;
pub mod schema;
mod view;
mod wasm;

pub use edit::{apply, check, parse_output, Edit, Policy, Proposal, XfPatch};
pub use error::{render_errors, PluginError};
pub use install::install;
pub use manifest::{
    valid_name, Capability, Manifest, ManifestLimits, OpSpec, PluginKind, ABI_VERSION, MANIFEST,
};
pub use py::KILN_PLUGIN_PY;
pub use registry::{kiln_home, Origin, Plugin, Registry};
pub use view::{build_view, Bounds};

use error::e1;
use kiln_ir::{ChangeSet, Kind, Scene};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Host-wide limits. Manifests may ask for other per-call limits up to the `max_*` values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub timeout_ms: u64,
    /// WASM linear memory cap (MB).
    pub memory_mb: u64,
    /// Python address-space cap (MB, RLIMIT_AS counts virtual memory, so it is larger).
    pub py_memory_mb: u64,
    pub max_timeout_ms: u64,
    pub max_memory_mb: u64,
    /// Output cap per call (bytes).
    pub out_bytes: usize,
    /// Bytes of new files per call (`assets.write`; base64 output may be 4/3 of it larger).
    pub write_bytes: u64,
    pub max_edits: usize,
    /// Python spawn + init budget.
    pub py_start_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            timeout_ms: 2000,
            memory_mb: 256,
            py_memory_mb: 1024,
            max_timeout_ms: 30_000,
            max_memory_mb: 2048,
            out_bytes: 4 << 20,
            write_bytes: 16 << 20,
            max_edits: 10_000,
            py_start_ms: 5000,
        }
    }
}

/// Host configuration.
#[derive(Clone, Debug)]
pub struct HostConfig {
    pub limits: Limits,
    /// Compiled-WASM cache directory (None = compile on every load).
    pub cache_dir: Option<PathBuf>,
    /// Python interpreter (`$KILN_PYTHON`, default [`PYTHON`]).
    pub python: String,
}

/// What Python 3 is called here: its installer for Windows makes no `python3`.
pub const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

impl Default for HostConfig {
    fn default() -> Self {
        HostConfig {
            limits: Limits::default(),
            cache_dir: None,
            python: std::env::var("KILN_PYTHON").unwrap_or_else(|_| PYTHON.into()),
        }
    }
}

/// Result of a successful [`Host::run`].
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub changes: ChangeSet,
    pub edits: usize,
    pub log: String,
    pub render: Vec<Value>,
}

impl Outcome {
    /// `ok rev N: <change summary>` plus the plugin's log line, if any.
    ///
    /// ```
    /// let s = kiln_ir::Scene::new("s");
    /// let o = kiln_plugin::Outcome { changes: Default::default(), edits: 0, log: "nothing to do".into(), render: vec![] };
    /// assert_eq!(o.summary(&s), "ok unchanged @rev 0 (nothing to do)");
    /// ```
    pub fn summary(&self, scene: &Scene) -> String {
        let mut s = if self.changes.is_empty() {
            format!("ok unchanged @rev {}", scene.rev)
        } else {
            format!("ok {}", self.changes.summary(scene, 8))
        };
        if !self.log.is_empty() {
            s.push_str(&format!(" ({})", self.log));
        }
        if !self.render.is_empty() {
            s.push_str(&format!("; {} render request(s)", self.render.len()));
        }
        s
    }
}

#[derive(Clone, Debug, PartialEq)]
struct BoundsKey {
    dir: PathBuf,
    name: String,
    rev: u64,
    objects: usize,
    next_id: u64,
}

/// The plugin host: registry + loaded WASM modules + warm Python processes.
pub struct Host {
    reg: Registry,
    cfg: HostConfig,
    wasm: Option<wasm::WasmEngine>,
    mods: HashMap<String, wasm::WasmPlugin>,
    py: HashMap<String, py::PyProc>,
    bounds: Option<(BoundsKey, Bounds)>,
}

impl Host {
    /// New host over a registry.
    ///
    /// ```
    /// let h = kiln_plugin::Host::new(kiln_plugin::Registry::default(), Default::default());
    /// assert_eq!(h.describe(), "plugins: none\n");
    /// ```
    pub fn new(reg: Registry, cfg: HostConfig) -> Host {
        Host {
            reg,
            cfg,
            wasm: None,
            mods: HashMap::new(),
            py: HashMap::new(),
            bounds: None,
        }
    }

    /// The registry.
    pub fn registry(&self) -> &Registry {
        &self.reg
    }

    /// Add a plugin (e.g. [`Plugin::script`]) to the registry; drops any loaded copy.
    pub fn add(&mut self, p: Plugin) {
        self.mods.remove(&p.manifest.name);
        self.py.remove(&p.manifest.name);
        self.reg.insert(p);
    }

    /// Compact listing for agents (see [`Registry::describe`]).
    pub fn describe(&self) -> String {
        self.reg.describe()
    }

    fn limits_for(&self, m: &Manifest) -> (u64, u64) {
        let l = &self.cfg.limits;
        let t = m
            .limits
            .timeout_ms
            .unwrap_or(l.timeout_ms)
            .clamp(1, l.max_timeout_ms);
        let mem = m
            .limits
            .memory_mb
            .unwrap_or(match m.kind {
                PluginKind::Wasm => l.memory_mb,
                PluginKind::Python => l.py_memory_mb,
            })
            .clamp(1, l.max_memory_mb);
        (t, mem)
    }

    /// Load (compile or spawn) a plugin now and return how long it took. Calls do this lazily;
    /// this is for warm-up and measurement.
    pub fn load(&mut self, name: &str) -> Result<Duration, PluginError> {
        let p = self
            .reg
            .get(name)
            .ok_or_else(|| PluginError::new("E_NOT_FOUND", format!("no plugin '{name}'"), ""))?
            .clone();
        let t0 = Instant::now();
        match p.manifest.kind {
            PluginKind::Wasm => {
                self.mods.remove(name);
                self.wasm_mod(&p)?;
            }
            PluginKind::Python => {
                self.py.remove(name);
                self.py_proc(&p)?;
            }
        }
        Ok(t0.elapsed())
    }

    fn wasm_mod(&mut self, p: &Plugin) -> Result<(), PluginError> {
        if self.wasm.is_none() {
            self.wasm = Some(wasm::WasmEngine::new(self.cfg.cache_dir.as_deref())?);
        }
        let name = &p.manifest.name;
        if self.mods.get(name).is_some_and(|m| !m.stale()) {
            return Ok(());
        }
        let m = wasm::WasmPlugin::load(self.wasm.as_ref().unwrap(), &p.entry())?;
        self.mods.insert(name.clone(), m);
        Ok(())
    }

    fn py_proc(&mut self, p: &Plugin) -> Result<(), PluginError> {
        let name = &p.manifest.name;
        if let Some(proc_) = self.py.get_mut(name) {
            if !proc_.stale() {
                return Ok(());
            }
            self.py.remove(name);
        }
        let (_, mem) = self.limits_for(&p.manifest);
        let entry = p.entry();
        let entry = entry.canonicalize().unwrap_or(entry);
        let spec = py::PySpec {
            python: &self.cfg.python,
            entry: &entry,
            memory_mb: mem,
            net: p.manifest.has(Capability::Net),
            out_cap: self.cfg.limits.out_bytes,
        };
        let proc_ = py::PyProc::spawn(&spec, Duration::from_millis(self.cfg.limits.py_start_ms))?;
        self.py.insert(name.clone(), proc_);
        Ok(())
    }

    fn bounds_for(&mut self, scene: &Scene, dir: &Path) -> &Bounds {
        let key = BoundsKey {
            dir: dir.to_path_buf(),
            name: scene.name.clone(),
            rev: scene.rev,
            objects: scene.objects.len(),
            next_id: scene.next_id,
        };
        if self.bounds.as_ref().is_none_or(|(k, _)| *k != key) {
            self.bounds = Some((key, Bounds::compute(scene, dir)));
        }
        &self.bounds.as_ref().unwrap().1
    }

    /// Run an operator and return its checked proposal without applying it. `target` is
    /// `plugin.op` or `plugin`; `sel` is a kiln selector (also accepted as `args.sel`); `dir`
    /// resolves mesh assets and `assets.read` paths (the scene's folder).
    pub fn propose(
        &mut self,
        scene: &Scene,
        dir: &Path,
        target: &str,
        args: &Value,
        sel: Option<&str>,
    ) -> Result<Proposal, Vec<PluginError>> {
        let (plugin, op) = self.reg.resolve(target).map_err(|e| vec![e])?;
        let (plugin, op) = (plugin.clone(), op.clone());
        let m = &plugin.manifest;
        let mut args = if args.is_null() {
            json!({})
        } else {
            args.clone()
        };
        let mut sel = sel.map(str::to_string);
        if let Some(o) = args.as_object_mut() {
            if let Some(Value::String(s)) = o.get("sel") {
                if sel.is_none() {
                    sel = Some(s.clone());
                }
                o.remove("sel");
            }
        }
        let args = schema::validate(&op.args, &args).map_err(|errs| {
            let hint = format!("args: {}", schema::summary(&op.args));
            errs.into_iter()
                .map(|e| PluginError::new("E_ARG", e, hint.clone()))
                .collect::<Vec<_>>()
        })?;
        let sel_ids = match &sel {
            None => vec![],
            Some(s) if s.trim().is_empty() => vec![],
            Some(s) => {
                let ids = kiln_ir::select(scene, s)
                    .map_err(|i| vec![PluginError::new("E_SEL", i.msg, i.hint)])?;
                ids.into_iter()
                    .filter(|id| matches!(scene.name_of(*id), Some((Kind::Object, _))))
                    .collect()
            }
        };
        if op.selection && sel_ids.is_empty() {
            return Err(e1(
                "E_SEL",
                format!("{}.{} needs a selection", m.name, op.name),
                if sel.is_some() {
                    "the selector matched no objects"
                } else {
                    "pass sel=<names|globs|tag=...>"
                },
            ));
        }
        let full = m.has(Capability::SceneRead);
        let view = {
            let b = self.bounds_for(scene, dir);
            build_view(scene, b, &sel_ids, full)
        };
        let policy = Policy {
            can_edit: m.has(Capability::SceneEdit),
            can_render: m.has(Capability::RenderRequest),
            can_write: m.has(Capability::AssetsWrite),
            visible: view["objects"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|o| o["name"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            materials: if full {
                scene
                    .entities(Kind::Material)
                    .map(|(_, n)| n.to_string())
                    .collect()
            } else {
                Default::default()
            },
            max_edits: self.cfg.limits.max_edits,
        };
        let assets: Vec<(String, PathBuf)> = if m.has(Capability::AssetsRead) {
            m.assets.iter().map(|a| (a.clone(), dir.join(a))).collect()
        } else {
            vec![]
        };
        let (timeout_ms, memory_mb) = self.limits_for(m);
        let proposal = match m.kind {
            PluginKind::Wasm => {
                self.wasm_mod(&plugin).map_err(|e| vec![e])?;
                let input = serde_json::to_vec(
                    &json!({"abi": ABI_VERSION, "op": op.name, "args": args, "scene": view}),
                )
                .map_err(|e| e1("E_IO", format!("encode input: {e}"), ""))?;
                let spec = wasm::CallSpec {
                    timeout_ms,
                    memory_mb,
                    out_cap: self.cfg.limits.out_bytes
                        + if m.has(Capability::AssetsWrite) {
                            self.cfg.limits.write_bytes as usize / 3 * 4
                        } else {
                            0
                        },
                    assets,
                    root: dir,
                };
                let module = &self.mods[&m.name];
                let (out, log) = module
                    .call(self.wasm.as_ref().unwrap(), &input, &spec)
                    .map_err(|e| vec![e])?;
                let mut p = parse_output(&out, self.cfg.limits.max_edits)?;
                if p.log.is_empty() {
                    p.log = log.lines().last().unwrap_or("").chars().take(200).collect();
                }
                p
            }
            PluginKind::Python => {
                self.py_proc(&plugin).map_err(|e| vec![e])?;
                let params = json!({
                    "op": op.name,
                    "args": args,
                    "scene": view,
                    "assets": assets.iter().map(|(_, p)| p).collect::<Vec<_>>(),
                    "root": dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()),
                });
                let proc_ = self.py.get_mut(&m.name).unwrap();
                let r = proc_.request("call", params, Duration::from_millis(timeout_ms), memory_mb);
                if proc_.stale() {
                    self.py.remove(&m.name);
                }
                let out = r.map_err(|e| vec![e])?;
                edit::parse_value(out, self.cfg.limits.max_edits)?
            }
        };
        check(&proposal, &policy, &m.name)?;
        Ok(proposal)
    }

    /// Write a proposal's new files under `dir`; call [`files::Written::undo`] if the edits then
    /// do not apply.
    pub fn write_files(
        &self,
        dir: &Path,
        p: &Proposal,
    ) -> Result<files::Written, Vec<PluginError>> {
        files::write(dir, &p.files, self.cfg.limits.write_bytes)
    }

    /// [`propose`](Self::propose) then [`apply`] as one transaction.
    pub fn run(
        &mut self,
        scene: &mut Scene,
        dir: &Path,
        target: &str,
        args: &Value,
        sel: Option<&str>,
    ) -> Result<Outcome, Vec<PluginError>> {
        let p = self.propose(scene, dir, target, args, sel)?;
        let w = self.write_files(dir, &p)?;
        let changes = apply(scene, &p).inspect_err(|_| w.undo())?;
        Ok(Outcome {
            changes,
            edits: p.edits.len(),
            log: p.log,
            render: p.render,
        })
    }
}

/// Scratch dir for unit tests, under the target dir (never /tmp).
#[cfg(test)]
pub(crate) fn test_dir(tag: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let d = exe
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("kp-test-tmp")
        .join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

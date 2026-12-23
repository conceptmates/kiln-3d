//! WASM plugins on wasmtime. ABI 1 (JSON in, JSON out over linear memory):
//!
//! Exports (all required):
//! - `memory`
//! - `kiln_abi() -> i32` returns 1
//! - `kiln_reserve(len: i32) -> i32` returns a pointer to `len` writable bytes for the input
//! - `kiln_call(len: i32) -> i64` runs the operator on the `len` input bytes and returns
//!   `(out_ptr << 32) | out_len` of the output JSON
//!
//! Imports (module `kiln`, all optional):
//! - `log(ptr: i32, len: i32)` appends to the call log (capped at 2 KB)
//! - `read_asset(path_ptr, path_len, out_ptr, out_cap: i32) -> i64` returns the file size and,
//!   when `out_cap >= size`, copies the file to `out_ptr`. Errors: -1 denied (no `assets.read` or
//!   path not listed), -2 not found, -3 too large, -4 out of bounds.
//!
//! No WASI: modules that import anything else are rejected at load, so a plugin has no
//! filesystem, clock, random or network beyond these imports. Every call runs in a fresh
//! instance (state never leaks between calls) with an epoch deadline and a memory cap.
use crate::error::PluginError;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};
use wasmtime::{
    Cache, CacheConfig, Caller, Config, Engine, InstancePre, Linker, Module, ResourceLimiter,
    Store, Trap,
};

/// Epoch tick. Deadlines are rounded up to whole ticks.
const TICK_MS: u64 = 2;
const LOG_CAP: usize = 2048;
const ASSET_CAP: u64 = 64 << 20;

/// Advances the engine epoch only while calls are running (no idle wakeups).
struct Ticker {
    active: Mutex<usize>,
    cv: Condvar,
}

impl Ticker {
    fn start(engine: Engine) -> Arc<Ticker> {
        let t = Arc::new(Ticker {
            active: Mutex::new(0),
            cv: Condvar::new(),
        });
        let weak = Arc::downgrade(&t);
        std::thread::Builder::new()
            .name("kiln-plugin-epoch".into())
            .spawn(move || loop {
                let Some(t) = weak.upgrade() else { return };
                {
                    let mut n = t.active.lock().unwrap();
                    while *n == 0 {
                        // Re-check periodically so the thread exits once the host is dropped.
                        let (g, to) = t.cv.wait_timeout(n, Duration::from_millis(500)).unwrap();
                        n = g;
                        if to.timed_out() && Arc::strong_count(&t) == 1 {
                            return;
                        }
                    }
                }
                drop(t);
                std::thread::sleep(Duration::from_millis(TICK_MS));
                engine.increment_epoch();
            })
            .expect("spawn epoch thread");
        t
    }

    fn enter(self: &Arc<Self>) -> TickGuard {
        *self.active.lock().unwrap() += 1;
        self.cv.notify_all();
        TickGuard(self.clone())
    }
}

struct TickGuard(Arc<Ticker>);

impl Drop for TickGuard {
    fn drop(&mut self) {
        *self.0.active.lock().unwrap() -= 1;
    }
}

/// Shared wasmtime engine (+ optional on-disk compile cache) and its epoch ticker.
pub(crate) struct WasmEngine {
    engine: Engine,
    ticker: Arc<Ticker>,
    linker: Linker<Ctx>,
}

/// Per-call store data.
pub(crate) struct Ctx {
    max_mem: usize,
    mem_hit: bool,
    log: String,
    /// Allowed asset files: (as listed, absolute path). Empty = denied.
    assets: Vec<(String, PathBuf)>,
    root: PathBuf,
}

impl ResourceLimiter for Ctx {
    fn memory_growing(
        &mut self,
        _cur: usize,
        desired: usize,
        _max: Option<usize>,
    ) -> wasmtime::Result<bool> {
        if desired > self.max_mem {
            self.mem_hit = true;
            return Ok(false);
        }
        Ok(true)
    }

    fn table_growing(
        &mut self,
        _cur: usize,
        desired: usize,
        _max: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(desired <= 100_000)
    }
}

fn read_mem(caller: &mut Caller<'_, Ctx>, ptr: i32, len: i32) -> Option<Vec<u8>> {
    let mem = caller.get_export("memory")?.into_memory()?;
    let (p, l) = (usize::try_from(ptr).ok()?, usize::try_from(len).ok()?);
    mem.data(&caller)
        .get(p..p.checked_add(l)?)
        .map(<[u8]>::to_vec)
}

fn host_read_asset(mut caller: Caller<'_, Ctx>, pp: i32, pl: i32, op: i32, oc: i32) -> i64 {
    let Some(path) = read_mem(&mut caller, pp, pl.min(4096)) else {
        return -4;
    };
    let Ok(path) = String::from_utf8(path) else {
        return -1;
    };
    let want = path.trim_start_matches("./");
    let Some(abs) = caller
        .data()
        .assets
        .iter()
        .find(|(k, _)| k == want)
        .map(|(_, p)| p.clone())
    else {
        return -1;
    };
    // Resolve symlinks and stay inside the project root.
    let root = caller.data().root.canonicalize().unwrap_or_default();
    let Ok(real) = abs.canonicalize() else {
        return -2;
    };
    if !real.starts_with(&root) {
        return -1;
    }
    let Ok(meta) = std::fs::metadata(&real) else {
        return -2;
    };
    if meta.len() > ASSET_CAP {
        return -3;
    }
    if (oc as i64) < meta.len() as i64 || oc < 0 {
        return meta.len() as i64; // size query
    }
    let Ok(bytes) = std::fs::read(&real) else {
        return -2;
    };
    let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
        return -4;
    };
    let Ok(p) = usize::try_from(op) else {
        return -4;
    };
    match mem.write(&mut caller, p, &bytes) {
        Ok(()) => bytes.len() as i64,
        Err(_) => -4,
    }
}

impl WasmEngine {
    /// New engine; `cache` = directory for compiled-module cache (None = always compile).
    pub(crate) fn new(cache: Option<&Path>) -> Result<WasmEngine, PluginError> {
        let mut cfg = Config::new();
        cfg.epoch_interruption(true);
        cfg.parallel_compilation(true);
        cfg.cranelift_opt_level(wasmtime::OptLevel::Speed);
        if let Some(dir) = cache {
            // wasmtime requires an absolute cache path; resolve relative ones against the cwd.
            let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
            let dir = dir.as_path();
            let mut cc = CacheConfig::new();
            cc.with_directory(dir);
            match Cache::new(cc) {
                Ok(c) => {
                    cfg.cache(Some(c));
                }
                Err(e) => {
                    return Err(PluginError::new(
                        "E_LOAD",
                        format!("wasm cache at {}: {e}", dir.display()),
                        "set KILN_HOME to a writable dir",
                    ))
                }
            }
        }
        let engine = Engine::new(&cfg)
            .map_err(|e| PluginError::new("E_LOAD", format!("wasm engine: {e}"), ""))?;
        let mut linker: Linker<Ctx> = Linker::new(&engine);
        linker
            .func_wrap(
                "kiln",
                "log",
                |mut caller: Caller<'_, Ctx>, ptr: i32, len: i32| {
                    if let Some(b) = read_mem(&mut caller, ptr, len.min(LOG_CAP as i32)) {
                        let log = &mut caller.data_mut().log;
                        if log.len() < LOG_CAP {
                            if !log.is_empty() {
                                log.push('\n');
                            }
                            log.push_str(&String::from_utf8_lossy(&b));
                            log.truncate(LOG_CAP);
                        }
                    }
                },
            )
            .and_then(|l| l.func_wrap("kiln", "read_asset", host_read_asset))
            .map_err(|e| PluginError::new("E_LOAD", format!("linker: {e}"), ""))?;
        let ticker = Ticker::start(engine.clone());
        Ok(WasmEngine {
            engine,
            ticker,
            linker,
        })
    }
}

/// A loaded (compiled + linked) WASM plugin.
pub(crate) struct WasmPlugin {
    pre: InstancePre<Ctx>,
    path: PathBuf,
    mtime: Option<SystemTime>,
}

/// One instance kept alive over many calls: particle code (`crate::particles`).
pub(crate) struct Session {
    eng: WasmEngine,
    store: Store<Ctx>,
    inst: wasmtime::Instance,
    mem: wasmtime::Memory,
    step: wasmtime::TypedFunc<(i32, i32, f64, f64), i32>,
    timeout_ms: u64,
    memory_mb: u64,
    out_cap: usize,
}

impl Session {
    fn call<A: wasmtime::WasmParams, R: wasmtime::WasmResults>(
        &mut self,
        f: &wasmtime::TypedFunc<A, R>,
        a: A,
        what: &str,
    ) -> Result<R, PluginError> {
        let _tick = self.eng.ticker.enter();
        self.store
            .set_epoch_deadline(self.timeout_ms.div_ceil(TICK_MS) + 1);
        f.call(&mut self.store, a).map_err(|e| {
            let spec = CallSpec {
                timeout_ms: self.timeout_ms,
                memory_mb: self.memory_mb,
                out_cap: 0,
                assets: vec![],
                root: Path::new("."),
            };
            trap_err(e, self.store.data(), &spec, what)
        })
    }
    fn func<A: wasmtime::WasmParams, R: wasmtime::WasmResults>(
        &mut self,
        name: &str,
    ) -> Result<wasmtime::TypedFunc<A, R>, PluginError> {
        self.inst
            .get_typed_func(&mut self.store, name)
            .map_err(|e| PluginError::new("E_ABI", format!("{name}: {e}"), PARTICLE_ABI))
    }
    /// `kiln_particles_init`: JSON in, JSON out.
    pub(crate) fn init(&mut self, input: &[u8]) -> Result<Vec<u8>, PluginError> {
        let reserve = self.func::<i32, i32>("kiln_reserve")?;
        let init = self.func::<i32, i64>("kiln_particles_init")?;
        let at = self.call(&reserve, input.len() as i32, "kiln_reserve")? as u32 as usize;
        self.bytes(at, input.len())?.copy_from_slice(input);
        let r = self.call(&init, input.len() as i32, "kiln_particles_init")? as u64;
        let n = (r & 0xffff_ffff) as usize;
        if n > self.out_cap {
            return Err(PluginError::new(
                "E_OUTPUT",
                format!("the answer is {n} bytes"),
                "",
            ));
        }
        Ok(self.bytes((r >> 32) as usize, n)?.to_vec())
    }
    /// Room for `bytes` in the plugin's memory.
    pub(crate) fn block(&mut self, bytes: usize) -> Result<usize, PluginError> {
        let f = self.func::<i32, i32>("kiln_particles_block")?;
        let n = i32::try_from(bytes).map_err(|_| {
            PluginError::new(
                "E_MEMORY",
                format!("{bytes} bytes of particles"),
                "lower max= or \"most\"",
            )
        })?;
        Ok(self.call(&f, n, "kiln_particles_block")? as u32 as usize)
    }
    pub(crate) fn bytes(&mut self, at: usize, n: usize) -> Result<&mut [u8], PluginError> {
        self.mem
            .data_mut(&mut self.store)
            .get_mut(at..at.saturating_add(n))
            .ok_or_else(|| {
                PluginError::new(
                    "E_ABI",
                    format!("{n} bytes at {at} are outside the plugin's memory"),
                    "",
                )
            })
    }
    pub(crate) fn step(
        &mut self,
        n: usize,
        cap: usize,
        time: f64,
        dt: f64,
    ) -> Result<usize, PluginError> {
        let f = self.step.clone();
        let r = self.call(&f, (n as i32, cap as i32, time, dt), "kiln_particles_step")?;
        Ok(r.max(0) as usize)
    }
}

const ABI: &str = "export memory, kiln_abi() -> i32 (1), kiln_reserve(len: i32) -> i32 (where the input goes) and kiln_call(len: i32) -> i64 (output address << 32 | length)";

const PARTICLE_ABI: &str =
    "particle code exports kiln_particles_init, kiln_particles_block and kiln_particles_step";

/// Limits and grants for one call.
pub(crate) struct CallSpec<'a> {
    pub timeout_ms: u64,
    pub memory_mb: u64,
    pub out_cap: usize,
    pub assets: Vec<(String, PathBuf)>,
    pub root: &'a Path,
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn trap_err(e: wasmtime::Error, ctx: &Ctx, spec: &CallSpec, what: &str) -> PluginError {
    if ctx.mem_hit {
        return PluginError::new(
            "E_MEMORY",
            format!(
                "plugin hit its memory limit ({} MB) during {what}",
                spec.memory_mb
            ),
            "process less at once or raise [limits] memory_mb in kiln-plugin.toml",
        );
    }
    match e.downcast_ref::<Trap>() {
        Some(Trap::Interrupt) => PluginError::new(
            "E_TIMEOUT",
            format!(
                "plugin ran past its {} ms timeout during {what}",
                spec.timeout_ms
            ),
            "make the operator faster or raise [limits] timeout_ms",
        ),
        Some(t) => {
            let mut msg = format!("plugin trapped during {what}: {t}");
            if !ctx.log.is_empty() {
                msg.push_str(&format!(" (log: {})", ctx.log.lines().last().unwrap_or("")));
            }
            PluginError::new(
                "E_TRAP",
                msg,
                "a Rust panic shows as 'unreachable'; log with kiln.log",
            )
        }
        None => PluginError::new("E_TRAP", format!("plugin failed during {what}: {e}"), ""),
    }
}

impl WasmPlugin {
    /// Compile (or fetch from the cache) and link. Checks imports and the ABI exports.
    pub(crate) fn load(eng: &WasmEngine, path: &Path) -> Result<WasmPlugin, PluginError> {
        let bytes = std::fs::read(path).map_err(|e| {
            PluginError::new(
                "E_LOAD",
                format!("read {}: {e}", path.display()),
                "check entry in kiln-plugin.toml",
            )
        })?;
        let module = Module::new(&eng.engine, &bytes).map_err(|e| {
            PluginError::new(
                "E_LOAD",
                format!("{} is not a valid wasm module: {e}", path.display()),
                "build with --target wasm32-unknown-unknown",
            )
        })?;
        for imp in module.imports() {
            let ok = imp.module() == "kiln" && ["log", "read_asset"].contains(&imp.name());
            if !ok {
                let wasi = imp.module().starts_with("wasi");
                return Err(PluginError::new(
                    "E_ABI",
                    format!(
                        "module imports {}.{}, which ABI 1 does not provide",
                        imp.module(),
                        imp.name()
                    ),
                    if wasi {
                        "no WASI in plugins (no filesystem/network): build for wasm32-unknown-unknown and use kiln.read_asset"
                    } else {
                        "allowed imports: kiln.log, kiln.read_asset"
                    },
                ));
            }
        }
        for need in ["memory", "kiln_abi", "kiln_reserve", "kiln_call"] {
            if module.get_export(need).is_none() {
                return Err(PluginError::new(
                    "E_ABI",
                    format!("module does not export '{need}'"),
                    ABI,
                ));
            }
        }
        let pre = eng.linker.instantiate_pre(&module).map_err(|e| {
            PluginError::new(
                "E_ABI",
                format!("link: {e}"),
                "kiln.log(i32,i32), kiln.read_asset(i32,i32,i32,i32)->i64",
            )
        })?;
        let p = WasmPlugin {
            pre,
            path: path.to_path_buf(),
            mtime: mtime(path),
        };
        // ABI handshake in a throwaway instance (under the epoch deadline: a looping start
        // function or kiln_abi must not hang the host).
        let _tick = eng.ticker.enter();
        let spec = CallSpec {
            timeout_ms: 1000,
            memory_mb: 1024,
            out_cap: 0,
            assets: vec![],
            root: Path::new("."),
        };
        let (mut store, inst) = p.instance(eng, &spec)?;
        let abi = inst
            .get_typed_func::<(), i32>(&mut store, "kiln_abi")
            .and_then(|f| f.call(&mut store, ()))
            .map_err(|e| {
                if e.downcast_ref::<Trap>() == Some(&Trap::Interrupt) {
                    return PluginError::new(
                        "E_TIMEOUT",
                        "kiln_abi() ran past 1000 ms at load",
                        "kiln_abi must just return 1",
                    );
                }
                PluginError::new(
                    "E_ABI",
                    format!("kiln_abi(): {e}"),
                    "fn kiln_abi() -> i32 { 1 }",
                )
            })?;
        if abi != crate::ABI_VERSION as i32 {
            return Err(PluginError::new(
                "E_ABI",
                format!(
                    "plugin speaks ABI {abi}, host speaks {}",
                    crate::ABI_VERSION
                ),
                "rebuild against ABI 1",
            ));
        }
        Ok(p)
    }

    /// Has the file changed since load (hot reload)?
    pub(crate) fn stale(&self) -> bool {
        mtime(&self.path) != self.mtime
    }

    fn instance(
        &self,
        eng: &WasmEngine,
        spec: &CallSpec,
    ) -> Result<(Store<Ctx>, wasmtime::Instance), PluginError> {
        let ctx = Ctx {
            max_mem: (spec.memory_mb as usize) << 20,
            mem_hit: false,
            log: String::new(),
            assets: spec.assets.clone(),
            root: spec.root.to_path_buf(),
        };
        let mut store = Store::new(&eng.engine, ctx);
        store.limiter(|c| c as &mut dyn ResourceLimiter);
        store.set_epoch_deadline(spec.timeout_ms.div_ceil(TICK_MS) + 1);
        match self.pre.instantiate(&mut store) {
            Ok(i) => Ok((store, i)),
            Err(e) => Err(trap_err(e, store.data(), spec, "instantiate")),
        }
    }

    /// An instance for particle code; it owns the engine.
    pub(crate) fn session(&self, eng: WasmEngine, spec: &CallSpec) -> Result<Session, PluginError> {
        let (mut store, inst) = {
            let _tick = eng.ticker.enter();
            self.instance(&eng, spec)?
        };
        let abi = |m: String| PluginError::new("E_ABI", m, PARTICLE_ABI);
        let mem = inst
            .get_memory(&mut store, "memory")
            .ok_or_else(|| abi("no exported memory".into()))?;
        let step = inst
            .get_typed_func(&mut store, "kiln_particles_step")
            .map_err(|e| abi(format!("kiln_particles_step: {e}")))?;
        Ok(Session {
            eng,
            store,
            inst,
            mem,
            step,
            timeout_ms: spec.timeout_ms,
            memory_mb: spec.memory_mb,
            out_cap: spec.out_cap,
        })
    }

    /// Run one call: input JSON bytes in, output JSON bytes + log out.
    pub(crate) fn call(
        &self,
        eng: &WasmEngine,
        input: &[u8],
        spec: &CallSpec,
    ) -> Result<(Vec<u8>, String), PluginError> {
        let _tick = eng.ticker.enter();
        let (mut store, inst) = self.instance(eng, spec)?;
        let abi = |m: String| PluginError::new("E_ABI", m, ABI);
        let reserve = inst
            .get_typed_func::<i32, i32>(&mut store, "kiln_reserve")
            .map_err(|e| abi(format!("kiln_reserve: {e}")))?;
        let call = inst
            .get_typed_func::<i32, i64>(&mut store, "kiln_call")
            .map_err(|e| abi(format!("kiln_call: {e}")))?;
        let mem = inst
            .get_memory(&mut store, "memory")
            .ok_or_else(|| abi("no exported memory".into()))?;
        let len = i32::try_from(input.len()).map_err(|_| abi("input over 2 GB".into()))?;
        let ptr = match reserve.call(&mut store, len) {
            Ok(p) => p,
            Err(e) => return Err(trap_err(e, store.data(), spec, "kiln_reserve")),
        };
        mem.write(&mut store, ptr as u32 as usize, input)
            .map_err(|_| abi(format!("kiln_reserve returned {ptr}, outside memory")))?;
        let packed = match call.call(&mut store, len) {
            Ok(r) => r,
            Err(e) => return Err(trap_err(e, store.data(), spec, "kiln_call")),
        };
        let (op, ol) = (
            (packed as u64 >> 32) as usize,
            (packed as u64 & 0xffff_ffff) as usize,
        );
        if ol > spec.out_cap {
            return Err(PluginError::new(
                "E_OUTPUT",
                format!("output is {ol} bytes, cap {}", spec.out_cap),
                "return fewer edits per call",
            ));
        }
        let out = mem
            .data(&store)
            .get(op..op + ol)
            .ok_or_else(|| {
                abi(format!(
                    "kiln_call returned ptr {op} len {ol}, outside memory"
                ))
            })?
            .to_vec();
        Ok((out, std::mem::take(&mut store.data_mut().log)))
    }
}

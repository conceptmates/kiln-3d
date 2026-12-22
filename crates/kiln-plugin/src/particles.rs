//! Particles driven by a plugin: `particles Name code=<plugin>[.<op>] args={...}`. The plugin gets the system's arrays
//! once per step ([`kiln_phys::arrays`]) in its own memory, may change them, and may add and remove particles. It keeps
//! its state from step to step; the result is baked and cached like every simulation, keyed by the plugin's file.
//!
//! WASM exports, besides `memory`, `kiln_abi`, `kiln_reserve` and `kiln_call` (which may do nothing):
//! - `kiln_particles_init(len: i32) -> i64`: `len` bytes of JSON are at the address `kiln_reserve(len)` gave:
//!   `{"op", "args", "seed", "fps", "dt", "max"}`. Returns `(ptr << 32) | len` of a JSON answer, all keys optional:
//!   `{"objects": ["Goal"], "distance": 2.0, "most": 50000}`: objects whose world matrix it wants every step, how far
//!   around each particle to look for bodies, and how many particles it will hold at most.
//! - `kiln_particles_block(bytes: i32) -> i32`: room for the step's block, 4-byte aligned. Asked for again only when
//!   more is needed. The block holds one 3x4 matrix (12 floats, row by row) per object, then `(WIDTH + 1) * cap`
//!   floats of arrays, then, with `distance`, four more arrays: distance to the nearest body (the reach if there is
//!   none) and the direction to it.
//! - `kiln_particles_step(n: i32, cap: i32, time: f64, dt: f64) -> i32`: one step; returns how many particles there are
//!   now (new ones follow the old).
//!
//! Python: `def op(p, args)` once per step, and optionally `def op_init(args)` returning the same answer.
use crate::error::PluginError;
use crate::py::{PyProc, PySpec};
use crate::wasm::{CallSpec, Session, WasmEngine, WasmPlugin};
use crate::{schema, Capability, HostConfig, PluginKind, Registry};
use kiln_ir::particles::Code;
use kiln_phys::arrays::{self, ARRAYS, WIDTH};
use kiln_phys::particles::{col, set_loader, DriveCx, DriveInfo, Driver, Soa};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Let `code=` in every scene of this process name plugins from the usual folders.
pub fn register() {
    set_loader(load);
}

/// What a plugin asked for at the start.
struct Wants {
    objects: Vec<String>,
    distance: f32,
    most: usize,
}

impl Wants {
    fn of(v: &Value) -> Wants {
        Wants {
            objects: v["objects"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| o.as_str().map(String::from))
                .take(64)
                .collect(),
            distance: v["distance"].as_f64().unwrap_or(0.0).max(0.0) as f32,
            most: v["most"].as_u64().unwrap_or(4096) as usize,
        }
    }
    fn matrices(&self, c: &DriveCx) -> Result<Vec<[f32; 12]>, String> {
        self.objects
            .iter()
            .map(|n| {
                let m = (c.object)(n).ok_or(format!(
                    "the plugin asks for object '{n}', which is not in the scene"
                ))?;
                Ok(std::array::from_fn(|i| m[i / 4][i % 4] as f32))
            })
            .collect()
    }
    fn near(&self, c: &DriveCx, soa: &Soa, i: usize) -> [f32; 4] {
        let p = std::array::from_fn(|a| soa.f[col::POS + a][i]);
        match (c.nearest)(p, self.distance) {
            Some((d, n)) => [d, n[0], n[1], n[2]],
            None => [self.distance, 0.0, 0.0, 0.0],
        }
    }
}

fn say(e: PluginError) -> String {
    if e.hint.is_empty() {
        format!("{}: {}", e.code, e.msg)
    } else {
        format!("{}: {} ({})", e.code, e.msg, e.hint)
    }
}

fn load(dir: &Path, code: &Code, info: &DriveInfo) -> Result<(Box<dyn Driver>, String), String> {
    let reg = Registry::discover(&Registry::default_roots(dir));
    let (plugin, op) = reg.resolve(&code.op).map_err(say)?;
    let m = &plugin.manifest;
    let args: Value = serde_json::from_str(&code.args).unwrap_or_else(|_| json!({}));
    let args = schema::validate(&op.args, &args)
        .map_err(|e| format!("{} (args: {})", e.join("; "), schema::summary(&op.args)))?;
    let input = json!({"abi": crate::ABI_VERSION, "op": op.name, "args": args, "seed": info.seed,
        "fps": info.fps, "dt": info.dt, "max": info.max});
    let bytes =
        std::fs::read(plugin.entry()).map_err(|e| format!("{}: {e}", plugin.entry().display()))?;
    let cfg = HostConfig::default();
    let l = &cfg.limits;
    let timeout_ms = m
        .limits
        .timeout_ms
        .unwrap_or(l.timeout_ms)
        .clamp(1, l.max_timeout_ms);
    let memory = |d: u64| m.limits.memory_mb.unwrap_or(d).clamp(1, l.max_memory_mb);
    let assets: Vec<(String, PathBuf)> = if m.has(Capability::AssetsRead) {
        m.assets.iter().map(|a| (a.clone(), dir.join(a))).collect()
    } else {
        vec![]
    };
    // everything the result depends on; assets by content
    let mut key = format!("{} {} {}", input, m.version, digest(&bytes));
    for (n, p) in &assets {
        key += &format!(
            " {n} {}",
            std::fs::read(p).map_or(String::new(), |b| digest(&b))
        );
    }
    let driver: Box<dyn Driver> = match m.kind {
        PluginKind::Wasm => {
            let home = crate::kiln_home().join("cache").join("wasm");
            let eng = WasmEngine::new(Some(&home))
                .or_else(|_| WasmEngine::new(None))
                .map_err(say)?;
            let spec = CallSpec {
                timeout_ms,
                memory_mb: memory(l.memory_mb),
                out_cap: l.out_bytes,
                assets,
                root: dir,
            };
            let module = WasmPlugin::load(&eng, &plugin.entry()).map_err(say)?;
            let mut s = module.session(eng, &spec).map_err(say)?;
            let text = serde_json::to_vec(&input).unwrap_or_default();
            let out = s.init(&text).map_err(say)?;
            let v: Value = serde_json::from_slice(&out).unwrap_or(Value::Null);
            Box::new(Wasm {
                s,
                want: Wants::of(&v),
                cap: 0,
                at: 0,
            })
        }
        PluginKind::Python => {
            let entry = plugin.entry();
            let entry = entry.canonicalize().unwrap_or(entry);
            let memory_mb = memory(l.py_memory_mb);
            let mut p = PyProc::spawn(
                &PySpec {
                    python: &cfg.python,
                    entry: &entry,
                    memory_mb,
                    net: false,
                    out_cap: 256 << 20,
                },
                Duration::from_millis(l.py_start_ms),
            )
            .map_err(say)?;
            let v = p
                .request(
                    "particles_init",
                    input.clone(),
                    Duration::from_millis(timeout_ms),
                    memory_mb,
                )
                .map_err(say)?;
            Box::new(Py {
                p,
                op: op.name.clone(),
                args,
                want: Wants::of(&v),
                timeout: Duration::from_millis(timeout_ms),
                memory_mb,
            })
        }
    };
    Ok((driver, key))
}

/// Two independent 64-bit FNV sums, enough to notice an edited file.
fn digest(b: &[u8]) -> String {
    let sum = |mut h: u64| {
        for x in b {
            h = (h ^ *x as u64).wrapping_mul(0x100_0000_01b3);
        }
        h
    };
    format!(
        "{:016x}{:016x}",
        sum(0xcbf2_9ce4_8422_2325),
        sum(0x9e37_79b9_7f4a_7c15)
    )
}

struct Wasm {
    s: Session,
    want: Wants,
    cap: usize,
    /// Address of the block.
    at: usize,
}

impl Driver for Wasm {
    fn step(
        &mut self,
        c: &DriveCx,
        soa: &mut Soa,
        births: &mut Vec<[f32; col::N]>,
    ) -> Result<usize, String> {
        let n = soa.len();
        let near = if self.want.distance > 0.0 { 4 } else { 0 };
        let head = 48 * self.want.objects.len();
        let size = |cap: usize| head + 4 * cap * (WIDTH + 1 + near);
        if self.cap == 0 || n > self.cap {
            let cap = n.next_power_of_two().max(self.want.most).max(1);
            self.at = self.s.block(size(cap)).map_err(say)?;
            self.cap = cap;
        }
        let cap = self.cap;
        let mats = self.want.matrices(c)?;
        let block = self.s.bytes(self.at, size(cap)).map_err(say)?;
        for (o, v) in block
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(mats.iter().flatten())
        {
            *o = v.to_le_bytes();
        }
        arrays::read(soa, cap, &mut block[head..]);
        if near > 0 {
            let from = head + 4 * cap * (WIDTH + 1);
            for i in 0..n {
                for (k, v) in self.want.near(c, soa, i).into_iter().enumerate() {
                    let at = from + 4 * (k * cap + i);
                    block[at..at + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
        }
        let m = self.s.step(n, cap, c.time, c.dt).map_err(say)?;
        if m < n || m > cap {
            return Err(format!(
                "the plugin says it has {m} particles; it was given {n} and has room for {cap} (remove with life = 0, ask for room with \"most\")"
            ));
        }
        let block = self.s.bytes(self.at, size(cap)).map_err(say)?;
        Ok(arrays::write(&block[head..], cap, m, soa, births))
    }
}

struct Py {
    p: PyProc,
    op: String,
    args: Value,
    want: Wants,
    timeout: Duration,
    memory_mb: u64,
}

impl Driver for Py {
    fn step(
        &mut self,
        c: &DriveCx,
        soa: &mut Soa,
        births: &mut Vec<[f32; col::N]>,
    ) -> Result<usize, String> {
        let n = soa.len();
        let mut arr = serde_json::Map::new();
        for a in ARRAYS {
            let v: Vec<Value> = (0..n)
                .map(|i| match a.width {
                    1 => json!(soa.f[a.col][i]),
                    w => json!((0..w).map(|k| soa.f[a.col + k][i]).collect::<Vec<_>>()),
                })
                .collect();
            arr.insert(a.name.into(), Value::Array(v));
        }
        let mats = self.want.matrices(c)?;
        let objects: serde_json::Map<String, Value> = self
            .want
            .objects
            .iter()
            .cloned()
            .zip(mats.iter().map(|m| json!(m.to_vec())))
            .collect();
        let near: Vec<[f32; 4]> = match self.want.distance > 0.0 {
            true => (0..n).map(|i| self.want.near(c, soa, i)).collect(),
            false => vec![],
        };
        let q = json!({"op": self.op, "args": self.args, "time": c.time, "dt": c.dt, "frame": c.frame,
            "seed": c.seed, "id": soa.id, "arrays": arr, "objects": objects, "near": near});
        let r = self
            .p
            .request("particles", q, self.timeout, self.memory_mb)
            .map_err(say)?;
        // back through the same block as WASM, so the same rules hold
        let m = r["n"].as_u64().unwrap_or(n as u64) as usize;
        if m < n || m > 1 << 20 {
            return Err(format!("the plugin returned {m} particles for {n}"));
        }
        let mut block = vec![0u8; 4 * (WIDTH + 1) * m.max(1)];
        let mut comp = 0;
        for a in ARRAYS {
            let rows = r["arrays"][a.name]
                .as_array()
                .ok_or(format!("the plugin lost p.{}", a.name))?;
            if rows.len() != m {
                return Err(format!(
                    "p.{} has {} entries for {m} particles",
                    a.name,
                    rows.len()
                ));
            }
            for (i, row) in rows.iter().enumerate() {
                for k in 0..a.width {
                    let v = if a.width == 1 { row } else { &row[k] };
                    let v = v.as_f64().map_or(f32::NAN, |v| v as f32);
                    let at = 4 * ((comp + k) * m + i);
                    block[at..at + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
            comp += a.width;
        }
        Ok(arrays::write(&block, m.max(1), m, soa, births))
    }
}

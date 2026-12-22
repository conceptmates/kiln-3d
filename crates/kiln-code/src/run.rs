//! Running compiled code in the sandbox: no file, clock, network or process is reachable, time and memory are
//! limited, and a trap becomes an error at a place in the text.
use crate::check::*;
use crate::gen::{self, ATTRS};
use kiln_ir::code::CodeError;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use wasmtime::*;

/// Limits of one run.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub ms: u64,
    pub memory_mb: usize,
    /// Statement calls.
    pub calls: usize,
    /// Bytes of values handed to statements.
    pub bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            ms: if cfg!(test) { 1000 } else { 10_000 },
            memory_mb: if cfg!(test) { 128 } else { 1024 },
            calls: 1_000_000,
            bytes: 1 << 30,
        }
    }
}

const TICK: u64 = 2;
/// Runs going on: the clock thread sleeps when there are none.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

static ENGINE: LazyLock<Engine> = LazyLock::new(|| {
    let mut c = Config::new();
    c.epoch_interruption(true);
    c.parallel_compilation(true);
    c.cranelift_opt_level(OptLevel::Speed);
    // the same bytes on every machine
    c.cranelift_nan_canonicalization(true);
    c.max_wasm_stack(1 << 20);
    let e = Engine::new(&c).expect("wasm engine");
    let t = e.clone();
    std::thread::Builder::new()
        .name("kiln-code-clock".into())
        .spawn(move || loop {
            if ACTIVE.load(Ordering::Acquire) == 0 {
                std::thread::park();
            } else {
                std::thread::sleep(Duration::from_millis(TICK));
                t.increment_epoch();
            }
        })
        .map(|h| CLOCK.set(h.thread().clone()))
        .expect("clock thread")
        .expect("one clock");
    e
});
static CLOCK: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();

struct Busy;
impl Busy {
    fn new() -> Busy {
        LazyLock::force(&ENGINE);
        if ACTIVE.fetch_add(1, Ordering::AcqRel) == 0 {
            if let Some(c) = CLOCK.get() {
                c.unpark();
            }
        }
        Busy
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A value handed to a statement call.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Num(f64),
    Vec([f64; 3]),
    Str(String),
    /// Result of call number n.
    Thing(usize),
    Nums(Vec<f64>),
    Vecs(Vec<[f32; 3]>),
    List(Vec<Val>),
    Rec(Vec<(String, Val)>),
}

/// One statement call.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    /// Index into [`Prog::sites`].
    pub site: usize,
    pub vals: Vec<Val>,
}

struct Ctx {
    sites: std::sync::Arc<Vec<Site>>,
    lim: Limits,
    bytes: usize,
    out: Vec<Made>,
    full: Option<&'static str>,
    mem_hit: bool,
    alloc: Option<TypedFunc<u32, u32>>,
    mem: Option<Memory>,
}

impl ResourceLimiter for Ctx {
    fn memory_growing(&mut self, _: usize, want: usize, _: Option<usize>) -> Result<bool> {
        let ok = want <= self.lim.memory_mb << 20;
        self.mem_hit |= !ok;
        Ok(ok)
    }
    fn table_growing(&mut self, _: usize, _: usize, _: Option<usize>) -> Result<bool> {
        Ok(true)
    }
}

fn u32_at(m: &[u8], a: usize) -> Option<usize> {
    Some(u32::from_le_bytes(m.get(a..a + 4)?.try_into().ok()?) as usize)
}
fn f64_at(m: &[u8], a: usize) -> Option<f64> {
    Some(f64::from_le_bytes(m.get(a..a + 8)?.try_into().ok()?))
}
fn str_at(m: &[u8], a: usize) -> Option<&str> {
    if a == 0 {
        return Some("");
    }
    std::str::from_utf8(m.get(a + 4..a + 4 + u32_at(m, a)?)?).ok()
}

/// Read a value of shape `s` at `a`; `left` counts bytes down so shared lists cannot blow up.
fn read(m: &[u8], a: usize, s: &Shape, left: &mut usize) -> Option<Val> {
    *left = left.checked_sub(gen::size(s) as usize + 1)?;
    Some(match s {
        Shape::Num => Val::Num(f64_at(m, a)?),
        Shape::Vec => Val::Vec([f64_at(m, a)?, f64_at(m, a + 8)?, f64_at(m, a + 16)?]),
        Shape::Str => {
            let t = str_at(m, u32_at(m, a)?)?;
            *left = left.checked_sub(t.len())?;
            Val::Str(t.into())
        }
        Shape::Thing => Val::Thing(u32_at(m, a)?),
        Shape::List(e) => {
            let l = u32_at(m, a)?;
            let (d, n) = if l == 0 {
                (0, 0)
            } else {
                (u32_at(m, l)?, u32_at(m, l + 4)?)
            };
            let sz = gen::size(e) as usize;
            match **e {
                Shape::Num | Shape::Vec => {
                    *left = left.checked_sub(n.checked_mul(sz)?)?;
                    let b = m.get(d..d + n * sz)?;
                    let f = |b: &[u8; 8]| f64::from_le_bytes(*b);
                    if **e == Shape::Num {
                        Val::Nums(b.as_chunks().0.iter().map(f).collect())
                    } else {
                        Val::Vecs(
                            b.as_chunks::<24>()
                                .0
                                .iter()
                                .map(|c| [0, 1, 2].map(|k| f(&c.as_chunks().0[k]) as f32))
                                .collect(),
                        )
                    }
                }
                _ => Val::List(
                    (0..n)
                        .map(|k| read(m, d + k * sz, e, left))
                        .collect::<Option<_>>()?,
                ),
            }
        }
        Shape::Rec(f) => {
            let mut o = u32_at(m, a)?;
            let mut v = vec![];
            for (n, s) in f {
                v.push((n.clone(), read(m, o, s, left)?));
                o += gen::size(s) as usize;
            }
            Val::Rec(v)
        }
        Shape::Void | Shape::Fn(_) => return None,
    })
}

/// A number as `.kiln` text has it: whole numbers plain, others with up to 6 digits after the point.
///
/// ```
/// assert_eq!(kiln_code::num_text(3.0), "3");
/// assert_eq!(kiln_code::num_text(0.1 + 0.2), "0.3");
/// assert_eq!(kiln_code::num_text(-0.0), "0");
/// ```
pub fn num_text(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    if !v.is_finite() || v.abs() < 1e-4 || v.abs() >= 1e15 {
        return format!("{v:e}");
    }
    format!("{v:.6}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

fn put(c: &mut Caller<'_, Ctx>, s: &str) -> Result<u32> {
    let (alloc, mem) = (
        c.data().alloc.clone().expect("set"),
        c.data().mem.expect("set"),
    );
    let a = alloc.call(&mut *c, s.len() as u32 + 4)?;
    let d = &mut mem.data_mut(&mut *c)[a as usize..];
    d[..4].copy_from_slice(&(s.len() as u32).to_le_bytes());
    d[4..4 + s.len()].copy_from_slice(s.as_bytes());
    Ok(a)
}

static LINKER: LazyLock<Linker<Ctx>> = LazyLock::new(|| {
    use kiln_ir::noise;
    let mut l: Linker<Ctx> = Linker::new(&ENGINE);
    let e = "import";
    let v = |x: f64, y: f64, z: f64| [x as f32, y as f32, z as f32];
    l.func_wrap(
        "k",
        "emit",
        |mut c: Caller<'_, Ctx>, site: u32, at: u32| -> Result<u32> {
            let mem = c.data().mem.expect("set");
            let (m, x) = mem.data_and_store_mut(&mut c);
            if x.out.len() >= x.lim.calls {
                x.full = Some("too many things");
                return Err(Trap::UnreachableCodeReached.into());
            }
            let sites = x.sites.clone();
            let (mut a, mut left) = (at as usize, x.lim.bytes.saturating_sub(x.bytes));
            let start = left;
            let mut vals = vec![];
            for s in &sites[site as usize].args {
                let Some(r) = read(m, a, &s.shape, &mut left) else {
                    x.full = Some("too much data");
                    return Err(Trap::UnreachableCodeReached.into());
                };
                vals.push(r);
                a += gen::size(&s.shape) as usize;
            }
            x.bytes += start - left;
            x.out.push(Made {
                site: site as usize,
                vals,
            });
            Ok(x.out.len() as u32 - 1)
        },
    )
    .expect(e);
    l.func_wrap("k", "str_num", |mut c: Caller<'_, Ctx>, v: f64| {
        put(&mut c, &num_text(v))
    })
    .expect(e);
    l.func_wrap(
        "k",
        "str_vec",
        |mut c: Caller<'_, Ctx>, x: f64, y: f64, z: f64| {
            let t = [x, y, z].map(num_text).join(",");
            put(&mut c, &t)
        },
    )
    .expect(e);
    // the host puts the name in when it knows it
    l.func_wrap("k", "str_thing", |mut c: Caller<'_, Ctx>, i: u32| {
        put(&mut c, &format!("\u{1}{i}\u{2}"))
    })
    .expect(e);
    l.func_wrap(
        "k",
        "concat",
        |mut c: Caller<'_, Ctx>, a: u32, b: u32| -> Result<u32> {
            let m = c.data().mem.expect("set").data(&c);
            let (Some(x), Some(y)) = (str_at(m, a as usize), str_at(m, b as usize)) else {
                return Err(Trap::MemoryOutOfBounds.into());
            };
            let s = [x, y].concat();
            put(&mut c, &s)
        },
    )
    .expect(e);
    l.func_wrap("k", "str_eq", |c: Caller<'_, Ctx>, a: u32, b: u32| {
        let m = c.data().mem.expect("set").data(&c);
        (str_at(m, a as usize) == str_at(m, b as usize)) as u32
    })
    .expect(e);
    l.func_wrap("k", "tan", libm::tan).expect(e);
    l.func_wrap("k", "asin", |x: f64| libm::asin(x.clamp(-1.0, 1.0)))
        .expect(e);
    l.func_wrap("k", "acos", |x: f64| libm::acos(x.clamp(-1.0, 1.0)))
        .expect(e);
    l.func_wrap("k", "atan", libm::atan).expect(e);
    l.func_wrap("k", "exp", libm::exp).expect(e);
    l.func_wrap(
        "k",
        "log",
        |x: f64| if x > 0.0 { libm::log(x) } else { 0.0 },
    )
    .expect(e);
    l.func_wrap("k", "atan2", libm::atan2).expect(e);
    l.func_wrap("k", "pow", |x: f64, y: f64| {
        if x < 0.0 && y.fract() != 0.0 {
            0.0
        } else {
            libm::pow(x, y)
        }
    })
    .expect(e);
    l.func_wrap("k", "noise", move |x: f64, y: f64, z: f64| {
        let mut o = [0.5f32];
        noise::add_perlin_n(&v(x, y, z).map(|a| [a]), 1.0, 0.5, &mut o);
        o[0] as f64
    })
    .expect(e);
    l.func_wrap("k", "white", move |x: f64, y: f64, z: f64| {
        noise::white(v(x, y, z)) as f64
    })
    .expect(e);
    l.func_wrap("k", "fbm", move |x: f64, y: f64, z: f64, n: f64| {
        let mut o = [0f32];
        noise::fbm_n(&v(x, y, z).map(|a| [a]), n.clamp(1.0, 8.0) as u32, &mut o);
        o[0] as f64 * 0.5 + 0.5
    })
    .expect(e);
    l.func_wrap("k", "curl", move |x: f64, y: f64, z: f64| {
        let r = noise::curl(v(x, y, z));
        (r[0] as f64, r[1] as f64, r[2] as f64)
    })
    .expect(e);
    l
});

/// Compiled code.
pub struct Compiled {
    pub sites: std::sync::Arc<Vec<Site>>,
    pub slots: Vec<Slot>,
    pub uses_rand: bool,
    map: Vec<(Vec<(u32, u32)>, bool)>,
    imports: u32,
    names: Vec<String>,
    /// `None`: [`Compiled::flat`] does it all.
    pre: Option<InstancePre<Ctx>>,
    /// Vertex code that needs no sandbox.
    pub flat: Option<crate::flat::Flat>,
    pub compile_ms: f64,
}

impl Compiled {
    pub fn new(p: &Prog, verts: bool) -> std::result::Result<Compiled, CodeError> {
        let t = Instant::now();
        let Some(f) = verts.then(|| crate::flat::Flat::new(p)).flatten() else {
            return Self::sandboxed(p, verts);
        };
        Ok(Compiled {
            sites: Default::default(),
            slots: p.slots.clone(),
            uses_rand: false,
            map: vec![],
            imports: 0,
            names: vec![],
            pre: None,
            flat: Some(f),
            compile_ms: t.elapsed().as_secs_f64() * 1e3,
        })
    }
    /// Always as WebAssembly.
    pub fn sandboxed(p: &Prog, verts: bool) -> std::result::Result<Compiled, CodeError> {
        let t = Instant::now();
        let w = gen::wasm(p, verts);
        let bad = |e: Error| {
            CodeError::new(
                0,
                format!("the compiler failed: {e:#}"),
                "please report this code",
            )
        };
        let m = Module::new(&ENGINE, &w.bytes).map_err(bad)?;
        Ok(Compiled {
            sites: std::sync::Arc::new(p.sites.clone()),
            slots: p.slots.clone(),
            uses_rand: w.uses_rand,
            map: w.map,
            imports: w.imports,
            names: p.funcs.iter().map(|f| f.name.clone()).collect(),
            pre: Some(LINKER.instantiate_pre(&m).map_err(bad)?),
            flat: None,
            compile_ms: t.elapsed().as_secs_f64() * 1e3,
        })
    }
    /// A fresh instance: its own memory, nothing shared. Only for code without [`Compiled::flat`].
    pub fn start(&self, lim: Limits) -> Run<'_> {
        let ctx = Ctx {
            sites: self.sites.clone(),
            lim,
            bytes: 0,
            out: vec![],
            full: None,
            mem_hit: false,
            alloc: None,
            mem: None,
        };
        let mut st = Store::new(&ENGINE, ctx);
        st.limiter(|c| c);
        st.set_epoch_deadline(u64::MAX >> 1);
        let inst = self
            .pre
            .as_ref()
            .expect("not flat")
            .instantiate(&mut st)
            .expect("own module");
        let mem = inst.get_memory(&mut st, "memory").expect("own export");
        let alloc = inst.get_typed_func(&mut st, "alloc").expect("own export");
        st.data_mut().mem = Some(mem);
        st.data_mut().alloc = Some(alloc);
        let globals = self
            .slots
            .iter()
            .enumerate()
            .flat_map(|(i, s)| {
                (0..if s.vec { 3 } else { 1 }).map(move |k| (i, k, format!("v{}_{k}", s.var)))
            })
            .filter_map(|(i, k, n)| inst.get_global(&mut st, &n).map(|g| ((i, k), g)))
            .collect();
        Run {
            c: self,
            st,
            inst,
            globals,
        }
    }
}

/// An instance: values in, a run, values out. Frame code keeps one for all its frames.
pub struct Run<'a> {
    c: &'a Compiled,
    st: Store<Ctx>,
    inst: Instance,
    globals: HashMap<(usize, usize), Global>,
}

impl Run<'_> {
    /// Set slot `i` (a number uses the first part).
    pub fn set(&mut self, i: usize, v: [f64; 3]) {
        for (k, x) in v.into_iter().enumerate() {
            if let Some(g) = self.globals.get(&(i, k)) {
                g.set(&mut self.st, x.into()).expect("own global");
            }
        }
    }
    pub fn get(&mut self, i: usize) -> [f64; 3] {
        [0, 1, 2].map(|k| {
            self.globals
                .get(&(i, k))
                .and_then(|g| g.get(&mut self.st).f64())
                .unwrap_or(0.0)
        })
    }
    fn glob(&mut self, n: &str) -> Global {
        self.inst.get_global(&mut self.st, n).expect("own global")
    }
    /// Start the random numbers from `s`.
    pub fn seed(&mut self, s: u64) {
        self.glob("rand")
            .set(&mut self.st, Val_::I64(s as i64))
            .expect("own global");
    }
    fn go<P: WasmParams>(&mut self, p: P) -> std::result::Result<(), CodeError> {
        let _b = Busy::new();
        let ms = self.st.data().lim.ms;
        self.st.set_epoch_deadline(ms.div_ceil(TICK) + 1);
        let f: TypedFunc<P, ()> = self
            .inst
            .get_typed_func(&mut self.st, "main")
            .expect("own export");
        f.call(&mut self.st, p).map_err(|e| self.why(e))
    }
    /// Run the top level; gives the statement calls it made.
    pub fn main(&mut self) -> std::result::Result<Vec<Made>, CodeError> {
        self.go(())?;
        self.st.data_mut().bytes = 0;
        Ok(std::mem::take(&mut self.st.data_mut().out))
    }
    /// Room for `n` vertices: copies `cols` (by [`ATTRS`]) in and makes the output columns.
    pub fn load(&mut self, n: usize, cols: [&[f32]; 4]) -> std::result::Result<(), CodeError> {
        let alloc = self.st.data().alloc.clone().expect("set");
        let mem = self.st.data().mem.expect("set");
        for (k, (name, w)) in ATTRS.iter().enumerate() {
            let used = |w_: bool| {
                self.c
                    .slots
                    .iter()
                    .any(|s| s.thing.is_none() && s.key == *name && (w_ || s.write))
            };
            let (r, wr) = (used(true), used(false));
            for (io, want) in [("in", r), ("out", wr)] {
                if !want {
                    continue;
                }
                let bytes = n * *w as usize * 4;
                let a = alloc
                    .call(&mut self.st, bytes as u32)
                    .map_err(|e| self.why(e))?;
                self.glob(&format!("{io}_{name}"))
                    .set(&mut self.st, Val_::I32(a as i32))
                    .expect("own global");
                if io == "in" {
                    let d = &mut mem.data_mut(&mut self.st)[a as usize..a as usize + bytes];
                    for (b, v) in d.as_chunks_mut().0.iter_mut().zip(cols[k]) {
                        *b = v.to_le_bytes();
                    }
                }
            }
        }
        Ok(())
    }
    /// Run for vertices `first..first + n` of what [`Run::load`] put in.
    pub fn verts(&mut self, first: u32, n: u32) -> std::result::Result<(), CodeError> {
        self.go((first, n))
    }
    /// Copy an output column.
    pub fn column(&mut self, k: usize, out: &mut [f32]) {
        let a = self
            .glob(&format!("out_{}", ATTRS[k].0))
            .get(&mut self.st)
            .unwrap_i32() as usize;
        let m = &self.st.data().mem.expect("set").data(&self.st)[a..a + out.len() * 4];
        for (v, b) in out.iter_mut().zip(m.as_chunks().0) {
            *v = f32::from_le_bytes(*b);
        }
    }

    /// The error of a trap: what happened, at the place in the text.
    fn why(&mut self, e: Error) -> CodeError {
        let bt = e.downcast_ref::<WasmBacktrace>();
        let mut at = 0;
        let mut inside = String::new();
        for f in bt.iter().flat_map(|b| b.frames()) {
            let Some(k) = f.func_index().checked_sub(self.c.imports) else {
                continue;
            };
            let Some((map, lib)) = self.c.map.get(k as usize) else {
                continue;
            };
            let o = f.func_offset().unwrap_or(0) as u32;
            // the entry of the instruction at or before the offset
            at = map.iter().rev().find(|m| m.0 <= o).map_or(0, |m| m.1) as usize;
            if *lib {
                inside = format!(" in {}", self.c.names[k as usize]);
                continue;
            }
            break;
        }
        let code = self.glob("err").get(&mut self.st).unwrap_i32();
        self.glob("err")
            .set(&mut self.st, Val_::I32(0))
            .expect("own global");
        let (a, b) = (
            self.glob("err_a").get(&mut self.st).unwrap_f64(),
            self.glob("err_b").get(&mut self.st).unwrap_f64(),
        );
        let x = self.st.data();
        let (lim, full, mem) = (x.lim, x.full, x.mem_hit);
        let (m, h) = match (code, e.downcast_ref::<Trap>()) {
            (gen::E_INDEX, _) if b < 0.0 => (
                format!("no part {a}: a vector has 0, 1 and 2"),
                "[1, 2] is a vector; list(1, 2) is a list of numbers".into(),
            ),
            (gen::E_INDEX, _) => {
                let h = if b == 0.0 {
                    "the list is empty; push something first".into()
                } else {
                    format!("valid: 0..{b}; the last one is xs[-1]")
                };
                (format!("no item {a}: the list has {b}"), h)
            }
            (gen::E_NORET, _) => (
                "the function ended without return".into(),
                "return a value on every path".into(),
            ),
            (gen::E_UNSET, _) => (
                "this was never set".into(),
                "set it before the if or loop that may skip it".into(),
            ),
            (gen::E_EMPTY, _) => (
                "pop from an empty list".into(),
                "check xs.count > 0 first".into(),
            ),
            (gen::E_STEP, _) => (
                "a range step of 0 never ends".into(),
                "for x in 0..1 step 0.1".into(),
            ),
            _ if full.is_some() => (
                format!(
                    "{} (more than {})",
                    full.unwrap(),
                    if full == Some("too many things") {
                        lim.calls.to_string()
                    } else {
                        format!("{} MB", lim.bytes >> 20)
                    }
                ),
                "make one mesh of many parts, or fewer things".into(),
            ),
            (gen::E_MEMORY, _) => (
                format!("out of memory (limit {} MB)", lim.memory_mb),
                "does a loop push forever? keep fewer lists".into(),
            ),
            _ if mem => (
                format!("out of memory (limit {} MB)", lim.memory_mb),
                "does a loop push forever? keep fewer lists".into(),
            ),
            (_, Some(Trap::Interrupt)) => (
                format!("still running after {} s", lim.ms as f64 / 1e3),
                "does this loop end? use fewer steps".into(),
            ),
            (_, Some(Trap::StackOverflow)) => (
                "the functions call each other too deeply".into(),
                "stop the recursion: if depth <= 0 { return }".into(),
            ),
            (_, t) => (
                format!(
                    "the code stopped: {}",
                    t.map_or(e.to_string(), |t| t.to_string())
                ),
                "simplify this line".into(),
            ),
        };
        CodeError::new(at, format!("{m}{inside}"), h)
    }
}
use wasmtime::Val as Val_;

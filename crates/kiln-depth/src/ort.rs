// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! ONNX Runtime (Microsoft, MIT), loaded while Kiln runs: the few calls that run a network on the processor.
//!
//! Its C interface is one table of functions that only grows at its end, so a place in it means the same in every version from
//! [`OLDEST`] on. The places are declared here directly; there is no third-party binding and nothing to link at build time.
use std::path::Path;

/// Numbers a network answered with.
#[derive(Clone, Debug, PartialEq)]
pub struct Tensor {
    pub shape: Vec<usize>,
    pub v: Vec<f32>,
}

/// The oldest and the newest interface these calls were written for: 1.17 and 1.32.
pub const OLDEST: u32 = 17;
pub const NEWEST: u32 = 32;

/// The interface to ask a library for that calls itself `version`.
///
/// ```
/// use kiln_depth::ort::asked;
/// assert_eq!((asked("1.32.0"), asked("1.24.1"), asked("1.40.2")), (Some(32), Some(24), Some(32)));
/// assert_eq!((asked("1.9.0"), asked("soon")), (None, None));
/// ```
pub fn asked(version: &str) -> Option<u32> {
    let mut n = version.split('.').map(|x| x.parse::<u32>().ok());
    match (n.next()??, n.next()??) {
        (1, m) if m >= OLDEST => Some(m.min(NEWEST)),
        _ => None,
    }
}

/// Microsoft's builds of the library report their use to Microsoft from the first call on, before they can be asked not to. This
/// keeps that off as long as the program runs. Best called at its start, while nothing else runs; [`Net::open`] does it too.
pub fn no_reports() {
    if std::env::var_os("ORT_DISABLE_TELEMETRY").is_none() {
        std::env::set_var("ORT_DISABLE_TELEMETRY", "1");
    }
}

/// Reads the numbers of a network once from end to end, and says how many bytes that were. The library maps this file and fetches it
/// page by page, which takes longer from a cold or a busy disk. What is in memory already costs a blink.
#[cfg(unix)]
fn ahead(model: &Path) -> u64 {
    use rayon::prelude::*;
    use std::os::unix::fs::FileExt;
    const BLOCK: u64 = 4 << 20;
    let Ok(f) = std::fs::File::open(model.with_extension("onnx_data")) else { return 0 };
    let blocks = f.metadata().map_or(0, |m| m.len().div_ceil(BLOCK));
    let read = |buf: &mut Vec<u8>, i| f.read_at(buf, i * BLOCK).unwrap_or(0) as u64;
    (0..blocks).into_par_iter().map_init(|| vec![0; BLOCK as usize], read).sum()
}

/// Threads a network gets: half of what there is, and never all of a large computer.
#[cfg(unix)]
fn threads() -> i32 {
    std::thread::available_parallelism().map_or(2, |n| n.get() as i32 / 2).clamp(1, 8)
}

#[cfg(not(unix))]
pub struct Net;

#[cfg(not(unix))]
impl Net {
    pub fn open(_: &Path, _: &Path) -> Result<Net, String> {
        Err("depth and camera of a picture work on macOS and Linux only so far".into())
    }

    pub fn run(&self, _: &str, _: &[i64], _: &mut [f32], _: &[&str]) -> Result<Vec<Tensor>, String> {
        Err("not on this system".into())
    }
}

#[cfg(unix)]
pub use unix::Net;

#[cfg(unix)]
mod unix {
    use super::{asked, threads, Path, Tensor};
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;

    /// Anything of the library: a handle, or a status, which is null when all is well.
    type Ptr = *mut c_void;

    extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> Ptr;
        fn dlsym(handle: Ptr, symbol: *const c_char) -> Ptr;
        fn dlerror() -> *const c_char;
    }

    const RTLD_NOW: c_int = 2;
    #[cfg(target_os = "macos")]
    const RTLD_LOCAL: c_int = 4;
    #[cfg(not(target_os = "macos"))]
    const RTLD_LOCAL: c_int = 0;

    // places in the table
    const ERROR_TEXT: usize = 2;
    const NEW_ENV: usize = 3;
    const NO_TELEMETRY: usize = 6;
    const NEW_SESSION: usize = 7;
    const RUN: usize = 9;
    const NEW_OPTIONS: usize = 10;
    const NO_PATTERN: usize = 17;
    const NO_ARENA: usize = 19;
    const LEVEL: usize = 23;
    const THREADS: usize = 24;
    const NEW_TENSOR: usize = 49;
    const DATA: usize = 51;
    const DIMS: usize = 61;
    const SHAPE: usize = 62;
    const COUNT: usize = 64;
    const INFO: usize = 65;
    const NEW_MEMORY: usize = 69;
    const END_STATUS: usize = 93;
    const END_MEMORY: usize = 94;
    const END_SESSION: usize = 95;
    const END_VALUE: usize = 96;
    const END_INFO: usize = 99;
    const END_OPTIONS: usize = 100;
    const SETTING: usize = 130;

    /// Only errors are written to the terminal.
    const QUIET: c_int = 3;
    const FLOAT: c_int = 1;
    /// All the rewriting it can do.
    const FULL: c_int = 99;

    #[repr(C)]
    struct Base {
        get: unsafe extern "C" fn(u32) -> *const Ptr,
        version: unsafe extern "C" fn() -> *const c_char,
    }

    struct Api {
        table: *const Ptr,
        env: Ptr,
    }

    // SAFETY: the table is constant, and an environment may be used by all threads at once.
    unsafe impl Send for Api {}
    unsafe impl Sync for Api {}

    /// Calls the function at a place of the table with these types.
    macro_rules! call {
        ($api:expr, $at:expr, ($($t:ty),*) $(-> $r:ty)?, $($a:expr),*) => {{
            let f: unsafe extern "C" fn($($t),*) $(-> $r)? = std::mem::transmute::<Ptr, _>(*$api.table.add($at));
            f($($a),*)
        }};
    }

    fn name(t: &[u8]) -> Result<CString, String> {
        CString::new(t).map_err(|_| "a name with a zero in it".to_string())
    }

    impl Api {
        /// SAFETY: `s` is a status the library returned; it is taken.
        unsafe fn ok(&self, s: Ptr) -> Result<(), String> {
            if s.is_null() {
                return Ok(());
            }
            let t = CStr::from_ptr(call!(self, ERROR_TEXT, (Ptr) -> *const c_char, s)).to_string_lossy().into_owned();
            call!(self, END_STATUS, (Ptr), s);
            Err(format!("ONNX Runtime: {t}"))
        }

        fn load(lib: &Path) -> Result<Api, String> {
            super::no_reports();
            let show = lib.display();
            let c = name(lib.as_os_str().as_bytes())?;
            // SAFETY: a valid C string; the library stays open as long as Kiln runs. OrtGetApiBase is its one documented entry.
            unsafe {
                let h = dlopen(c.as_ptr(), RTLD_NOW | RTLD_LOCAL);
                if h.is_null() {
                    let e = dlerror();
                    let e = if e.is_null() { String::new() } else { CStr::from_ptr(e).to_string_lossy().into_owned() };
                    return Err(format!("ONNX Runtime does not load from {show}: {}", e.lines().next().unwrap_or("no reason given")));
                }
                let f = dlsym(h, c"OrtGetApiBase".as_ptr());
                if f.is_null() {
                    return Err(format!("{show} is no ONNX Runtime"));
                }
                let base = std::mem::transmute::<Ptr, unsafe extern "C" fn() -> *const Base>(f)();
                let version = CStr::from_ptr(((*base).version)()).to_string_lossy().into_owned();
                let table = asked(&version).map(|v| ((*base).get)(v)).filter(|t| !t.is_null());
                let table = table.ok_or_else(|| format!("{show} is ONNX Runtime {version}; 1.{} or newer is needed", super::OLDEST))?;
                let mut api = Api { table, env: null_mut() };
                let mut env: Ptr = null_mut();
                api.ok(call!(api, NEW_ENV, (c_int, *const c_char, *mut Ptr) -> Ptr, QUIET, c"kiln".as_ptr(), &mut env))?;
                api.ok(call!(api, NO_TELEMETRY, (Ptr) -> Ptr, env))?;
                api.env = env;
                Ok(api)
            }
        }
    }

    /// The library, loaded once; the first one asked for stays.
    fn api(lib: &Path) -> Result<&'static Api, String> {
        static API: OnceLock<Result<Api, String>> = OnceLock::new();
        API.get_or_init(|| Api::load(lib)).as_ref().map_err(Clone::clone)
    }

    /// An open network.
    pub struct Net {
        api: &'static Api,
        session: Ptr,
    }

    // SAFETY: a session may move between threads, and `Run` may be called from several.
    unsafe impl Send for Net {}
    unsafe impl Sync for Net {}

    impl Drop for Net {
        fn drop(&mut self) {
            // SAFETY: made by `open`, let go once.
            unsafe { call!(self.api, END_SESSION, (Ptr), self.session) }
        }
    }

    /// Values of the library that go back to it, whatever happens.
    struct Values<'a>(&'a Api, Vec<Ptr>);

    impl Drop for Values<'_> {
        fn drop(&mut self) {
            for v in self.1.iter().filter(|v| !v.is_null()) {
                // SAFETY: made by the library for us, let go once.
                unsafe { call!(self.0, END_VALUE, (Ptr), *v) }
            }
        }
    }

    impl Net {
        pub fn open(lib: &Path, model: &Path) -> Result<Net, String> {
            let api = api(lib)?;
            let path = name(model.as_os_str().as_bytes())?;
            super::ahead(model);
            // SAFETY: all pointers live through the calls, and the types are those of the C header.
            unsafe {
                let mut o: Ptr = null_mut();
                api.ok(call!(api, NEW_OPTIONS, (*mut Ptr) -> Ptr, &mut o))?;
                let mut session: Ptr = null_mut();
                let made = (|| {
                    api.ok(call!(api, LEVEL, (Ptr, c_int) -> Ptr, o, FULL))?;
                    api.ok(call!(api, THREADS, (Ptr, c_int) -> Ptr, o, threads()))?;
                    // threads that wait let others work: on a busy computer they took two thirds of all processor time by waiting
                    let spin = (c"session.intra_op.allow_spinning", c"0");
                    api.ok(call!(api, SETTING, (Ptr, *const c_char, *const c_char) -> Ptr, o, spin.0.as_ptr(), spin.1.as_ptr()))?;
                    // a picture or a few: memory goes back at once instead of being kept for the next
                    api.ok(call!(api, NO_ARENA, (Ptr) -> Ptr, o))?;
                    api.ok(call!(api, NO_PATTERN, (Ptr) -> Ptr, o))?;
                    api.ok(call!(api, NEW_SESSION, (Ptr, *const c_char, Ptr, *mut Ptr) -> Ptr, api.env, path.as_ptr(), o, &mut session))
                })();
                call!(api, END_OPTIONS, (Ptr), o);
                made.map(|()| Net { api, session })
            }
        }

        /// Runs it on one array of numbers, row by row, and gives the answers `outs`.
        pub fn run(&self, input: &str, shape: &[i64], data: &mut [f32], outs: &[&str]) -> Result<Vec<Tensor>, String> {
            if shape.iter().product::<i64>() != data.len() as i64 {
                return Err(format!("{} numbers are no {shape:?}", data.len()));
            }
            let api = self.api;
            let input = name(input.as_bytes())?;
            let names = outs.iter().map(|n| name(n.as_bytes())).collect::<Result<Vec<_>, _>>()?;
            let names: Vec<*const c_char> = names.iter().map(|n| n.as_ptr()).collect();
            // SAFETY: the input borrows `data`, which outlives it here; what comes out is copied before it goes back to the library.
            unsafe {
                let mut memory: Ptr = null_mut();
                api.ok(call!(api, NEW_MEMORY, (c_int, c_int, *mut Ptr) -> Ptr, 0, 0, &mut memory))?;
                let mut x = Values(api, vec![null_mut()]);
                type New = unsafe extern "C" fn(Ptr, Ptr, usize, *const i64, usize, c_int, *mut Ptr) -> Ptr;
                let new = std::mem::transmute::<Ptr, New>(*api.table.add(NEW_TENSOR));
                let made = new(memory, data.as_mut_ptr().cast(), size_of_val(data), shape.as_ptr(), shape.len(), FLOAT, x.1.as_mut_ptr());
                call!(api, END_MEMORY, (Ptr), memory);
                api.ok(made)?;
                let mut y = Values(api, vec![null_mut(); outs.len()]);
                type Run = unsafe extern "C" fn(Ptr, *const c_void, *const *const c_char, *const Ptr, usize, *const *const c_char, usize, *mut Ptr) -> Ptr;
                let run = std::mem::transmute::<Ptr, Run>(*api.table.add(RUN));
                api.ok(run(self.session, null(), &input.as_ptr(), x.1.as_ptr(), 1, names.as_ptr(), names.len(), y.1.as_mut_ptr()))?;
                y.1.iter().map(|v| read(api, *v)).collect()
            }
        }
    }

    /// SAFETY: `v` is a tensor of floats that the library holds.
    unsafe fn read(api: &Api, v: Ptr) -> Result<Tensor, String> {
        let mut info: Ptr = null_mut();
        api.ok(call!(api, INFO, (Ptr, *mut Ptr) -> Ptr, v, &mut info))?;
        let (mut n, mut count) = (0usize, 0usize);
        let mut dims = vec![];
        let told = (|| {
            api.ok(call!(api, DIMS, (Ptr, *mut usize) -> Ptr, info, &mut n))?;
            dims = vec![0i64; n];
            api.ok(call!(api, SHAPE, (Ptr, *mut i64, usize) -> Ptr, info, dims.as_mut_ptr(), n))?;
            api.ok(call!(api, COUNT, (Ptr, *mut usize) -> Ptr, info, &mut count))
        })();
        call!(api, END_INFO, (Ptr), info);
        told?;
        let mut p: *mut f32 = std::ptr::null_mut();
        api.ok(call!(api, DATA, (Ptr, *mut *mut f32) -> Ptr, v, &mut p))?;
        let v = if count == 0 || p.is_null() { vec![] } else { std::slice::from_raw_parts(p, count).to_vec() };
        Ok(Tensor { shape: dims.into_iter().map(|d| d as usize).collect(), v })
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn the_numbers_are_read_to_the_end_and_nothing_is_reported() {
        let dir = std::env::temp_dir().join(format!("kiln-ahead-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("model.onnx");
        assert_eq!(super::ahead(&model), 0, "a network without such a file");
        std::fs::write(dir.join("model.onnx_data"), vec![7u8; (9 << 20) + 5]).unwrap();
        assert_eq!(super::ahead(&model), (9 << 20) + 5);
        std::fs::remove_dir_all(&dir).unwrap();
        super::no_reports();
        assert_eq!(std::env::var("ORT_DISABLE_TELEMETRY").as_deref(), Ok("1"));
    }
}

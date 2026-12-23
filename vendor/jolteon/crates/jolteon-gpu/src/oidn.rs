//! kiln patch k41 (k63): Intel Open Image Denoise (Apache-2.0) for path-traced stills, loaded at run time.
//!
//! The library is optional: Jolteon has no build-time dependency on it (cargo feature `oidn` only compiles this
//! loader) and keeps its own denoiser when the library is missing. The C API is declared here directly (a handful
//! of functions), so there is no third-party binding.
//!
//! Library search order: `JOLTEON_OIDN_LIB` (a file), `KILN_OIDN` (an OIDN install dir holding `lib/`, a `lib`
//! dir, or the library file), the platform name on the dynamic loader's path, then next to the executable
//! (`<exe dir>` and `<exe dir>/lib`). kiln patch r01: on macOS then Homebrew's `lib` and the copy inside Blender.app
//! ([`usual`]), which nobody has to point at. `JOLTEON_OIDN=0` or `KILN_OIDN=off` disables it.
//!
//! Device: `KILN_OIDN_DEVICE` = `auto` (default: OIDN's pick, a GPU when the library supports one, else the CPU),
//! `cuda`, `metal`, `hip`, `sycl` or `cpu`. Aux images (first-hit albedo and normal, averaged over the samples):
//! `KILN_OIDN_AUX` = `prefilter` (default, except on Metal: denoised first by their own RT filters, OIDN's
//! "prefiltering", then flagged clean), `raw` (passed as they are; Metal's default) or `clean` (flagged clean as they
//! are). Prefiltering raised SSIM vs a converged frame by 0.0005-0.0034 (most on glossy / glass products) for
//! 170-330 ms on an RTX 3050, but took 2.5-3.6 GB more unified memory on Apple silicon, so Metal skips it.
//! Each filter's scratch memory is capped (OIDN works in overlapping tiles above the cap) at 1024 MB. kiln patch k96:
//! when memory runs out the filters are made again with 512, 256 and 128 MB, then the render fails. `KILN_OIDN_MAX_MB`
//! sets the first cap, `KILN_OIDN_FIT=1` (off by default) picks it from the card's free memory; `KILN_OIDN_FAIL_MB=<n>` (tests) makes every cap above `n` MB
//! run out of memory.

use jolteon_ir::Vec3;
use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};

type Handle = *mut c_void;

const RTLD_NOW: c_int = 2;
#[cfg(target_os = "linux")]
const RTLD_LOCAL: c_int = 0;
#[cfg(target_os = "macos")]
const RTLD_LOCAL: c_int = 4;
#[cfg(target_os = "linux")]
const LIB_NAME: &str = "libOpenImageDenoise.so.2";
#[cfg(target_os = "macos")]
const LIB_NAME: &str = "libOpenImageDenoise.2.dylib";

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> Handle;
    fn dlsym(handle: Handle, symbol: *const c_char) -> *mut c_void;
}

const DEVICE_TYPE_DEFAULT: c_int = 0;
const DEVICE_TYPE_CPU: c_int = 1;
const FORMAT_FLOAT3: c_int = 3;
const QUALITY_BALANCED: c_int = 5;
const QUALITY_HIGH: c_int = 6;
const ERROR_OUT_OF_MEMORY: c_int = 4;

struct Api {
    new_device: unsafe extern "C" fn(c_int) -> Handle,
    commit_device: unsafe extern "C" fn(Handle),
    get_device_int: unsafe extern "C" fn(Handle, *const c_char) -> c_int,
    get_device_error: unsafe extern "C" fn(Handle, *mut *const c_char) -> c_int,
    release_device: unsafe extern "C" fn(Handle),
    /// kiln patch k124: waits for everything the device still does.
    sync_device: unsafe extern "C" fn(Handle),
    new_buffer: unsafe extern "C" fn(Handle, usize) -> Handle,
    write_buffer: unsafe extern "C" fn(Handle, usize, usize, *const c_void),
    read_buffer: unsafe extern "C" fn(Handle, usize, usize, *mut c_void),
    release_buffer: unsafe extern "C" fn(Handle),
    new_filter: unsafe extern "C" fn(Handle, *const c_char) -> Handle,
    set_filter_image: unsafe extern "C" fn(Handle, *const c_char, Handle, c_int, usize, usize, usize, usize, usize),
    set_filter_bool: unsafe extern "C" fn(Handle, *const c_char, bool),
    set_filter_int: unsafe extern "C" fn(Handle, *const c_char, c_int),
    commit_filter: unsafe extern "C" fn(Handle),
    execute_filter: unsafe extern "C" fn(Handle),
    release_filter: unsafe extern "C" fn(Handle),
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// `KILN_OIDN` / `JOLTEON_OIDN` turned the denoiser off.
fn disabled() -> bool {
    env("JOLTEON_OIDN").is_some_and(|v| v == "0")
        || env("KILN_OIDN").is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "0" | "off" | "none"))
}

/// Library files to try, in order (see the module docs).
fn candidates() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Some(p) = env("JOLTEON_OIDN_LIB") {
        paths.push(p.into());
    }
    if let Some(p) = env("KILN_OIDN") {
        let p = PathBuf::from(p);
        if p.is_dir() {
            paths.push(p.join("lib").join(LIB_NAME));
            paths.push(p.join(LIB_NAME));
        } else {
            paths.push(p);
        }
    }
    paths.push(LIB_NAME.into());
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        paths.push(dir.join(LIB_NAME));
        paths.push(dir.join("lib").join(LIB_NAME));
    }
    paths.extend(usual(env("HOME").as_deref()));
    paths
}

/// kiln patch r01: where programs of a Mac keep the library: Homebrew, and Blender (its file has no version in the name).
#[cfg(target_os = "macos")]
fn usual(home: Option<&str>) -> Vec<PathBuf> {
    let brew = ["/opt/homebrew/lib", "/usr/local/lib"].map(|d| Path::new(d).join(LIB_NAME));
    let apps = [Some(PathBuf::from("/Applications")), home.map(|h| Path::new(h).join("Applications"))];
    let blender = apps.into_iter().flatten().map(|a| a.join("Blender.app/Contents/Resources/lib/libOpenImageDenoise.dylib"));
    brew.into_iter().chain(blender).collect()
}

/// Linux packages put it on the loader's path.
#[cfg(not(target_os = "macos"))]
fn usual(_: Option<&str>) -> Vec<PathBuf> {
    vec![]
}

/// kiln patch r01: how to get the library, for the message that it is missing.
#[cfg(target_os = "macos")]
const GET: &str = "install Blender in Applications or run `brew install open-image-denoise`";
#[cfg(not(target_os = "macos"))]
const GET: &str = "unpack a release from github.com/RenderKit/oidn/releases and set KILN_OIDN to its folder";

/// kiln patch r01: the library was not found. `set`: what `KILN_OIDN` says, which holds none.
fn missing(set: Option<&str>) -> String {
    let wrong = set.map_or(String::new(), |p| format!(" (not in KILN_OIDN={p} either)"));
    format!("Open Image Denoise is not on this computer{wrong}; to get it, {GET}")
}

impl Api {
    fn load() -> Result<(Self, String), String> {
        let tried = candidates();
        let (lib, path) = tried
            .iter()
            .find_map(|p| {
                let c = CString::new(p.to_string_lossy().as_bytes()).ok()?;
                // SAFETY: dlopen with a valid C string; the handle stays open for the process lifetime.
                let h = unsafe { dlopen(c.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
                (!h.is_null()).then(|| (h, p.to_string_lossy().into_owned()))
            })
            .ok_or_else(|| missing(env("KILN_OIDN").as_deref()))?;
        macro_rules! sym {
            ($name:literal) => {{
                // SAFETY: the symbol is looked up by its documented OIDN 2 name and transmuted to its C signature.
                let p = unsafe { dlsym(lib, concat!($name, "\0").as_ptr().cast()) };
                if p.is_null() {
                    return Err(format!("{path}: no symbol {} (need OIDN 2.x)", $name));
                }
                unsafe { std::mem::transmute::<*mut c_void, _>(p) }
            }};
        }
        Ok((
            Self {
                new_device: sym!("oidnNewDevice"),
                commit_device: sym!("oidnCommitDevice"),
                get_device_int: sym!("oidnGetDeviceInt"),
                get_device_error: sym!("oidnGetDeviceError"),
                release_device: sym!("oidnReleaseDevice"),
                sync_device: sym!("oidnSyncDevice"),
                new_buffer: sym!("oidnNewBuffer"),
                write_buffer: sym!("oidnWriteBuffer"),
                read_buffer: sym!("oidnReadBuffer"),
                release_buffer: sym!("oidnReleaseBuffer"),
                new_filter: sym!("oidnNewFilter"),
                set_filter_image: sym!("oidnSetFilterImage"),
                set_filter_bool: sym!("oidnSetFilterBool"),
                set_filter_int: sym!("oidnSetFilterInt"),
                commit_filter: sym!("oidnCommitFilter"),
                execute_filter: sym!("oidnExecuteFilter"),
                release_filter: sym!("oidnReleaseFilter"),
            },
            path,
        ))
    }
}

/// OIDN device type for `KILN_OIDN_DEVICE` (`None` = unknown name).
fn device_type(name: &str) -> Option<c_int> {
    Some(match name.to_ascii_lowercase().as_str() {
        "" | "auto" | "default" => DEVICE_TYPE_DEFAULT,
        "cpu" => DEVICE_TYPE_CPU,
        "sycl" => 2,
        "cuda" => 3,
        "hip" => 4,
        "metal" => 5,
        _ => return None,
    })
}

fn kind_str(kind: c_int) -> &'static str {
    match kind {
        1 => "cpu",
        2 => "sycl",
        3 => "cuda",
        4 => "hip",
        5 => "metal",
        _ => "unknown",
    }
}

/// kiln patch k96: why a call failed.
enum Fail {
    /// The card (or the machine) is out of memory: a smaller scratch cap may do.
    Memory(String),
    Other(String),
}

/// kiln patch k96: scratch caps to try, in MB, largest first. `cap` (`KILN_OIDN_MAX_MB`) sets the first; without it
/// the first is the largest that leaves room in `free` MB of card memory for the `images` and [`FIXED_MB`].
fn scratch_caps(cap: Option<c_int>, free: Option<u64>, images: u64) -> Vec<c_int> {
    const STEPS: [c_int; 4] = [1024, 512, 256, 128];
    if let Some(c) = cap {
        return std::iter::once(c).chain(STEPS.into_iter().filter(|&s| s < c)).collect();
    }
    let fits = |s: c_int| free.is_none_or(|f| s as u64 + images + FIXED_MB <= f);
    let from = STEPS.iter().position(|&s| fits(s)).unwrap_or(STEPS.len() - 1);
    STEPS[from..].to_vec()
}

/// Card memory OIDN takes beside images and scratch (its CUDA context and the networks), roughly, in MB.
const FIXED_MB: u64 = 300;

/// kiln patch k96: `probe`'s message says that the device ran out of memory (worth another try later).
pub(crate) fn is_out_of_memory(why: &str) -> bool {
    why.contains("out of memory")
}

/// How the aux images reach the beauty filter (`KILN_OIDN_AUX`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Aux {
    Raw,
    Prefilter,
    Clean,
}

fn aux_mode(kind: c_int) -> Aux {
    match env("KILN_OIDN_AUX").as_deref() {
        Some("prefilter") => Aux::Prefilter,
        Some("clean") => Aux::Clean,
        Some("raw") => Aux::Raw,
        _ if kind == 5 => Aux::Raw,
        _ => Aux::Prefilter,
    }
}

/// Device buffers and the committed filters for one image size and quality, reused across calls.
struct Frame {
    w: usize,
    h: usize,
    quality: c_int,
    aux: Aux,
    cap: Option<c_int>, // kiln patch k96: `KILN_OIDN_MAX_MB` when it was made
    max_mb: c_int,      // and the scratch cap it got
    bufs: [Handle; 6], // color, albedo, normal, output, albedo (clean), normal (clean)
    filters: [Handle; 3], // beauty, albedo prefilter, normal prefilter (null without prefilter)
}

/// An OIDN device. Not `Send`/`Sync`: it lives in the (single-threaded) `GpuContext`.
pub(crate) struct Oidn {
    api: Api,
    dev: Handle,
    kind: c_int,
    version: c_int,
    lib: String,
    frame: RefCell<Option<Frame>>,
    /// kiln patch k95: ms of the last call: images in, aux prefilters, beauty filter, image out.
    pub(crate) last: std::cell::Cell<[f64; 4]>,
}

impl Oidn {
    /// Load the library and create the device, or say why not.
    pub(crate) fn probe() -> Result<Self, String> {
        if disabled() {
            return Err("disabled (KILN_OIDN=off or JOLTEON_OIDN=0)".into());
        }
        let want_name = env("KILN_OIDN_DEVICE").unwrap_or_default();
        let want = device_type(&want_name)
            .ok_or_else(|| format!("KILN_OIDN_DEVICE={want_name}: use auto, cuda, metal, hip, sycl or cpu"))?;
        let (api, lib) = Api::load()?;
        // SAFETY: plain OIDN calls on a device handle we own; it is released on every early return.
        unsafe {
            let dev = (api.new_device)(want);
            if dev.is_null() {
                return Err(format!("{lib}: no {} device", if want == 0 { "usable" } else { kind_str(want) }));
            }
            (api.commit_device)(dev);
            let kind = (api.get_device_int)(dev, c"type".as_ptr());
            let version = (api.get_device_int)(dev, c"version".as_ptr());
            let mut msg: *const c_char = std::ptr::null();
            let code = (api.get_device_error)(dev, &mut msg);
            if code != 0 {
                let mut text = if msg.is_null() { String::new() } else { CStr::from_ptr(msg).to_string_lossy().into_owned() };
                if code == ERROR_OUT_OF_MEMORY && !is_out_of_memory(&text) {
                    text = format!("out of memory: {text}");
                }
                (api.release_device)(dev);
                return Err(format!("{lib}: device error: {text}"));
            }
            Ok(Self { api, dev, kind, version, lib, frame: RefCell::new(None), last: Default::default() })
        }
    }

    /// Short device kind ("cuda", "metal", "cpu", ...).
    pub(crate) fn kind_name(&self) -> &'static str {
        kind_str(self.kind)
    }

    /// Library version as `major.minor.patch`.
    pub(crate) fn version(&self) -> String {
        let v = self.version;
        format!("{}.{}.{}", v / 10000, v / 100 % 100, v % 100)
    }

    /// The library file that was loaded.
    pub(crate) fn lib_path(&self) -> &str {
        &self.lib
    }

    fn check(&self) -> Result<(), Fail> {
        let mut msg: *const c_char = std::ptr::null();
        // SAFETY: OIDN returns a static or device-owned message string valid until the next call.
        let code = unsafe { (self.api.get_device_error)(self.dev, &mut msg) };
        if code == 0 {
            return Ok(());
        }
        let text = if msg.is_null() { String::new() } else { unsafe { CStr::from_ptr(msg) }.to_string_lossy().into_owned() };
        let text = format!("OIDN error {code}: {text}");
        Err(if code == ERROR_OUT_OF_MEMORY { Fail::Memory(text) } else { Fail::Other(text) })
    }

    fn release_frame(&self, f: Frame) {
        // kiln patch k124: a filter that ran out of memory comes back while its first tiles are still at work; freeing
        // their buffers then is a memory fault on the card.
        // SAFETY: the device is ours and alive until `drop`.
        unsafe { (self.api.sync_device)(self.dev) };
        // SAFETY: handles created by this device and not used after this point.
        unsafe {
            for flt in f.filters {
                if !flt.is_null() {
                    (self.api.release_filter)(flt);
                }
            }
            for b in f.bufs {
                if !b.is_null() {
                    (self.api.release_buffer)(b);
                }
            }
        }
    }

    /// Buffers and filters for `w * h` at `quality`, each filter's scratch memory capped at `max_mb` (roughly).
    ///
    /// # Safety
    /// Plain OIDN calls on our device.
    unsafe fn new_frame(&self, w: usize, h: usize, quality: c_int, aux: Aux, cap: Option<c_int>, max_mb: c_int) -> Result<Frame, Fail> {
        let a = &self.api;
        let prefilter = aux == Aux::Prefilter;
        let bytes = w * h * std::mem::size_of::<Vec3>();
        let nb = if prefilter { 6 } else { 4 };
        let mut bufs = [std::ptr::null_mut(); 6];
        for b in bufs.iter_mut().take(nb) {
            *b = (a.new_buffer)(self.dev, bytes);
        }
        let mut filters = [std::ptr::null_mut(); 3];
        for f in filters.iter_mut().take(if prefilter { 3 } else { 1 }) {
            *f = (a.new_filter)(self.dev, c"RT".as_ptr());
        }
        let f = Frame { w, h, quality, aux, cap, max_mb, bufs, filters };
        if bufs[..nb].iter().any(|b| b.is_null()) || filters[..if prefilter { 3 } else { 1 }].iter().any(|x| x.is_null()) {
            let e = self.check().err().unwrap_or_else(|| Fail::Memory("OIDN: allocation failed".into()));
            self.release_frame(f);
            return Err(e);
        }
        // OIDN's scratch memory per filter (approximate; it tiles above it). Unbounded, the three filters took ~4 GB
        // at 1024^2 on Apple silicon (unified memory).
        let img = |flt: Handle, name: &CStr, b: Handle| (a.set_filter_image)(flt, name.as_ptr(), b, FORMAT_FLOAT3, w, h, 0, 0, 0);
        let (albedo, normal) = if prefilter { (bufs[4], bufs[5]) } else { (bufs[1], bufs[2]) };
        img(filters[0], c"color", bufs[0]);
        img(filters[0], c"albedo", albedo);
        img(filters[0], c"normal", normal);
        img(filters[0], c"output", bufs[3]);
        (a.set_filter_bool)(filters[0], c"hdr".as_ptr(), true);
        (a.set_filter_bool)(filters[0], c"cleanAux".as_ptr(), aux != Aux::Raw);
        (a.set_filter_int)(filters[0], c"quality".as_ptr(), quality);
        (a.set_filter_int)(filters[0], c"maxMemoryMB".as_ptr(), max_mb);
        (a.commit_filter)(filters[0]);
        if prefilter {
            // OIDN's prefiltering: the aux images denoised on their own (an RT filter with only that input).
            for (flt, name, src, dst) in [(filters[1], c"albedo", bufs[1], bufs[4]), (filters[2], c"normal", bufs[2], bufs[5])] {
                img(flt, name, src);
                img(flt, c"output", dst);
                (a.set_filter_int)(flt, c"quality".as_ptr(), quality);
                (a.set_filter_int)(flt, c"maxMemoryMB".as_ptr(), max_mb);
                (a.commit_filter)(flt);
            }
        }
        if let Err(e) = self.check() {
            self.release_frame(f);
            return Err(e);
        }
        Ok(f)
    }

    /// Denoise linear HDR `beauty` in place with the first-hit `albedo` and `normal` (row-major, `w * h` each).
    /// `high` selects OIDN's high quality (finals); otherwise balanced. kiln patch k96: when memory runs out it tries
    /// again with less scratch memory ([`scratch_caps`]); `free_mb` asks for the card's free memory. `beauty` is
    /// untouched on an error.
    pub(crate) fn denoise(
        &self,
        w: usize,
        h: usize,
        beauty: &mut [Vec3],
        albedo: &[Vec3],
        normal: &[Vec3],
        high: bool,
        free_mb: &dyn Fn() -> Option<u64>,
    ) -> Result<(), String> {
        let n = w * h;
        if beauty.len() != n || albedo.len() != n || normal.len() != n {
            return Err("OIDN: image size mismatch".into());
        }
        let quality = if high { QUALITY_HIGH } else { QUALITY_BALANCED };
        let aux = aux_mode(self.kind);
        let cap = env("KILN_OIDN_MAX_MB").and_then(|v| v.parse::<c_int>().ok());
        for p in beauty.iter_mut() {
            if !(p.x.is_finite() && p.y.is_finite() && p.z.is_finite()) {
                *p = Vec3::ZERO;
            }
        }
        let mut slot = self.frame.borrow_mut();
        if slot.as_ref().is_some_and(|f| f.w != w || f.h != h || f.quality != quality || f.aux != aux || f.cap != cap) {
            if let Some(f) = slot.take() {
                self.release_frame(f);
            }
        }
        // The filters of the last call keep their cap, so every frame of a film is denoised alike.
        let caps = match slot.as_ref() {
            Some(f) => scratch_caps(Some(f.max_mb), None, 0),
            None => {
                let images = (6 * n * std::mem::size_of::<Vec3>()) as u64 >> 20;
                // CUDA and HIP filters live on the renderer's card. Off by default: whether another cap (other tiles)
                // gives the same picture is not measured yet, and free memory differs from run to run.
                let fit = matches!(self.kind, 3 | 4) && env("KILN_OIDN_FIT").is_some_and(|v| v == "1");
                scratch_caps(cap, if fit { free_mb() } else { None }, images)
            }
        };
        let mut why = String::new();
        for (i, &max_mb) in caps.iter().enumerate() {
            match self.denoise_once(&mut slot, (w, h, quality, aux, cap, max_mb), beauty, albedo, normal) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    if let Some(f) = slot.take() {
                        self.release_frame(f);
                    }
                    match e {
                        Fail::Other(e) => return Err(e),
                        Fail::Memory(e) => why = e,
                    }
                    if let Some(next) = caps.get(i + 1) {
                        eprintln!("jolteon: {why} with {max_mb} MB of scratch memory; trying {next} MB");
                    }
                }
            }
        }
        Err(format!("{why} with {} MB of scratch memory, the least that is tried", caps.last().copied().unwrap_or(0)))
    }

    /// One try with the filters in `slot`, made first when it is empty.
    #[allow(clippy::type_complexity)]
    fn denoise_once(
        &self,
        slot: &mut Option<Frame>,
        (w, h, quality, aux, cap, max_mb): (usize, usize, c_int, Aux, Option<c_int>, c_int),
        beauty: &mut [Vec3],
        albedo: &[Vec3],
        normal: &[Vec3],
    ) -> Result<(), Fail> {
        if env("KILN_OIDN_FAIL_MB").and_then(|v| v.parse::<c_int>().ok()).is_some_and(|n| max_mb > n) {
            return Err(Fail::Memory("OIDN error 4: out of memory (KILN_OIDN_FAIL_MB)".into()));
        }
        let bytes = w * h * std::mem::size_of::<Vec3>();
        if slot.is_none() {
            // SAFETY: new buffers / filters on our device; images describe `w * h` packed float3 pixels.
            *slot = Some(unsafe { self.new_frame(w, h, quality, aux, cap, max_mb) }?);
        }
        let f = slot.as_ref().expect("frame");
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
        let mut last = [0.0; 4];
        let t = std::time::Instant::now();
        // SAFETY: Vec3 is repr(C) [f32; 3]; every slice holds exactly `bytes` bytes (checked by the caller). Filters run
        // in order (synchronous execute), the prefilters first.
        unsafe {
            (self.api.write_buffer)(f.bufs[0], 0, bytes, beauty.as_ptr().cast());
            (self.api.write_buffer)(f.bufs[1], 0, bytes, albedo.as_ptr().cast());
            (self.api.write_buffer)(f.bufs[2], 0, bytes, normal.as_ptr().cast());
            last[0] = ms(t);
            let t = std::time::Instant::now();
            if f.aux == Aux::Prefilter {
                (self.api.execute_filter)(f.filters[1]);
                (self.api.execute_filter)(f.filters[2]);
            }
            last[1] = ms(t);
            let t = std::time::Instant::now();
            (self.api.execute_filter)(f.filters[0]);
            last[2] = ms(t);
        }
        self.check()?;
        let t = std::time::Instant::now();
        // SAFETY: as above; the filter finished (synchronous execute).
        unsafe { (self.api.read_buffer)(f.bufs[3], 0, bytes, beauty.as_mut_ptr().cast()) };
        last[3] = ms(t);
        self.last.set(last);
        self.check()
    }
}

impl Drop for Oidn {
    fn drop(&mut self) {
        if let Some(f) = self.frame.get_mut().take() {
            self.release_frame(f);
        }
        // SAFETY: the device is not used after drop.
        unsafe { (self.api.release_device)(self.dev) };
    }
}

#[cfg(test)]
mod tests {
    use super::{candidates, device_type, env, is_out_of_memory, missing, scratch_caps, usual, Oidn, GET};
    use std::path::Path;
    use jolteon_ir::Vec3;

    fn mean_var(b: &[Vec3]) -> (f32, f32) {
        let m = b.iter().map(|p| p.x).sum::<f32>() / b.len() as f32;
        (m, b.iter().map(|p| (p.x - m).powi(2)).sum::<f32>() / b.len() as f32)
    }

    #[test]
    fn device_names() {
        assert_eq!(device_type("auto"), Some(0));
        assert_eq!(device_type("CPU"), Some(1));
        assert_eq!(device_type("cuda"), Some(3));
        assert_eq!(device_type("metal"), Some(5));
        assert_eq!(device_type("vulkan"), None);
    }

    /// kiln patch r01
    #[test]
    fn it_is_looked_for_where_it_usually_is() {
        let all = usual(Some("/home/me"));
        if cfg!(target_os = "macos") {
            for p in ["/opt/homebrew/lib/libOpenImageDenoise.2.dylib", "/Applications/Blender.app/Contents/Resources/lib/libOpenImageDenoise.dylib", "/home/me/Applications/Blender.app/Contents/Resources/lib/libOpenImageDenoise.dylib"] {
                assert!(all.iter().any(|a| a == Path::new(p)), "{p} is not in {all:?}");
            }
        }
        // what was asked for comes first
        assert!(candidates().ends_with(&usual(env("HOME").as_deref())));
        let m = missing(Some("/no/such"));
        assert!(m.contains("KILN_OIDN=/no/such") && m.contains(GET) && !missing(None).contains("either"), "{m}");
    }

    #[test]
    fn scratch_caps_step_down() {
        let all = vec![1024, 512, 256, 128];
        assert_eq!(scratch_caps(None, None, 142), all);
        assert_eq!(scratch_caps(None, Some(1600), 142), all);
        assert_eq!(scratch_caps(None, Some(1400), 142), all[1..]);
        assert_eq!(scratch_caps(None, Some(700), 142), all[2..]);
        // nothing fits by the estimate: the least is still tried
        assert_eq!(scratch_caps(None, Some(50), 142), [128]);
        // a cap from the environment comes first, whatever is free
        assert_eq!(scratch_caps(Some(2048), Some(50), 142), [2048, 1024, 512, 256, 128]);
        assert_eq!(scratch_caps(Some(256), None, 142), all[2..]);
        assert_eq!(scratch_caps(Some(64), None, 142), [64]);
        assert!(is_out_of_memory("x: device error: out of memory: y") && !is_out_of_memory("not found"));
    }

    /// With an OIDN device present, a noisy flat HDR image comes back much smoother at the same mean, through
    /// two image sizes (the per-size buffers and filters are rebuilt). Skipped when OIDN is absent.
    #[test]
    fn oidn_smooths_a_noisy_flat_image_when_available() {
        let o = match Oidn::probe() {
            Ok(o) => o,
            Err(e) => {
                crate::tests::test_skipped(&format!("OIDN not available ({e}; set KILN_OIDN)")); // kiln patch e03
                return;
            }
        };
        for (w, h) in [(64usize, 48usize), (96, 96)] {
            let mut beauty: Vec<Vec3> = (0..w * h)
                .map(|i| {
                    let n = ((i as u32).wrapping_mul(2_654_435_761) >> 8) as f32 / 16_777_216.0;
                    Vec3::splat(2.0 + (n - 0.5) * 1.6)
                })
                .collect();
            let albedo = vec![Vec3::splat(0.8); w * h];
            let normal = vec![Vec3::new(0.0, 0.0, 1.0); w * h];
            let (m0, v0) = mean_var(&beauty);
            o.denoise(w, h, &mut beauty, &albedo, &normal, true, &|| None).expect("denoise");
            let (m1, v1) = mean_var(&beauty);
            assert!(v1 < v0 * 0.1, "{} {w}x{h}: variance {v0} -> {v1}", o.kind_name());
            assert!((m1 - m0).abs() < 0.05 * m0, "{} {w}x{h}: mean {m0} -> {m1}", o.kind_name());
        }
    }
}

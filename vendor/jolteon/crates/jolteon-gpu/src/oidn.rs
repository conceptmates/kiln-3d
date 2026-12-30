//! kiln patch k41 (k63): Intel Open Image Denoise (Apache-2.0) for path-traced stills, loaded at run time.
//!
//! The library is optional: Jolteon has no build-time dependency on it (cargo feature `oidn` only compiles this
//! loader) and keeps its own denoiser when the library is missing. The C API is declared here directly (a handful
//! of functions), so there is no third-party binding.
//!
//! Library search order: `JOLTEON_OIDN_LIB` (a file), `KILN_OIDN` (an OIDN install dir holding `lib/`, a `lib`
//! dir, or the library file), the platform name on the dynamic loader's path, then next to the executable
//! (`<exe dir>` and `<exe dir>/lib`). kiln patch w02: on Windows a release holds it in `bin/`, and its own folder is searched for the rest. kiln patch r01: on macOS then Homebrew's `lib` and the copy inside Blender.app
//! ([`usual`]), which nobody has to point at. `JOLTEON_OIDN=0` or `KILN_OIDN=off` disables it.
//!
//! Device: `KILN_OIDN_DEVICE` = `auto` (default: OIDN's pick, a GPU when the library supports one, else the CPU),
//! `cuda`, `metal`, `hip`, `sycl` or `cpu`. Aux images (first-hit albedo and normal, averaged over the samples):
//! `KILN_OIDN_AUX` = `prefilter` (default: denoised first by their own RT filters, OIDN's "prefiltering", then flagged
//! clean), `raw` (passed as they are) or `clean` (flagged clean as they are). Prefiltering raised SSIM vs a converged
//! frame by 0.0005-0.0034 (most on glossy / glass products) for 170-330 ms on an RTX 3050.
//! kiln patch k228: on Metal too. Metal got raw ones to save memory, and hair, wool and skin kept a grain that no number
//! of samples took away: what is finer than a pixel is noise in the guides, and the filter believes them. On an M6 it
//! takes 0.5 GB and 0.15 s more at 1120x630, 1.3 GB and 0.4 s at 1920x1080; `raw` is the way out where memory is short.
//! Each filter's scratch memory is capped (OIDN works in overlapping tiles above the cap) at 1024 MB. kiln patch k96:
//! when memory runs out the filters are made again with 512, 256 and 128 MB, then the render fails. `KILN_OIDN_MAX_MB`
//! sets the first cap, `KILN_OIDN_FIT=1` (off by default) picks it from the card's free memory; `KILN_OIDN_FAIL_MB=<n>` (tests) makes every cap above `n` MB
//! run out of memory.
//! kiln patch k184: a picture drawn in parts ([`crate::GpuContext::set_parts`]) is cleaned piece by piece, which takes the memory of
//! one piece: [`Oidn::denoise_parts`].
//! kiln patch k217: on Metal OIDN does not notice that the card threw its work away; [`crate::Sent`] does. It is made again.

use jolteon_ir::Vec3;
use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::path::{Path, PathBuf};

type Handle = *mut c_void;

#[cfg(target_os = "linux")]
const LIB_NAME: &str = "libOpenImageDenoise.so.2";
#[cfg(target_os = "macos")]
const LIB_NAME: &str = "libOpenImageDenoise.2.dylib";
#[cfg(target_os = "windows")]
const LIB_NAME: &str = "OpenImageDenoise.dll";
/// kiln patch w02: the folder of a release that holds the library.
const LIB_DIR: &str = if cfg!(target_os = "windows") { "bin" } else { "lib" };

/// kiln patch w02: opens a library for as long as the program runs, and finds a function in it.
#[cfg(not(target_os = "windows"))]
mod dl {
    use super::{c_char, c_int, c_void, CStr, Handle, Path};
    use std::ffi::CString;

    const RTLD_NOW: c_int = 2;
    const RTLD_LOCAL: c_int = if cfg!(target_os = "macos") { 4 } else { 0 };

    extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> Handle;
        fn dlsym(handle: Handle, symbol: *const c_char) -> *mut c_void;
    }

    pub fn open(p: &Path) -> Option<Handle> {
        let c = CString::new(p.to_string_lossy().as_bytes()).ok()?;
        // SAFETY: dlopen with a valid C string; the handle stays open for the process lifetime.
        let h = unsafe { dlopen(c.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
        (!h.is_null()).then_some(h)
    }

    pub fn find(lib: Handle, name: &CStr) -> *mut c_void {
        // SAFETY: `lib` is a handle of `open`, the name a C string.
        unsafe { dlsym(lib, name.as_ptr()) }
    }
}
#[cfg(target_os = "windows")]
mod dl {
    use super::{c_char, c_void, CStr, Handle, Path};
    use std::os::windows::ffi::OsStrExt;

    /// The library's own folder is searched for what it needs (its core, a device, TBB), then the usual places. The current folder
    /// is none of them.
    const SEARCH_DLL_LOAD_DIR: u32 = 0x100;
    const SEARCH_DEFAULT_DIRS: u32 = 0x1000;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: Handle, flags: u32) -> Handle;
        fn GetProcAddress(lib: Handle, name: *const c_char) -> *mut c_void;
    }

    /// `p`: a whole path, or a bare name that is looked for in the folders of `PATH`.
    pub fn open(p: &Path) -> Option<Handle> {
        let on_path = || std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(p)).find(|p| p.is_absolute() && p.is_file());
        let p = if p.components().count() == 1 { on_path()? } else { std::path::absolute(p).ok()? };
        let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a path that ends with 0; the handle stays open for the process lifetime.
        let h = unsafe { LoadLibraryExW(w.as_ptr(), std::ptr::null_mut(), SEARCH_DLL_LOAD_DIR | SEARCH_DEFAULT_DIRS) };
        (!h.is_null()).then_some(h)
    }

    pub fn find(lib: Handle, name: &CStr) -> *mut c_void {
        // SAFETY: `lib` is a handle of `open`, the name a C string.
        unsafe { GetProcAddress(lib, name.as_ptr()) }
    }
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
    set_filter_float: unsafe extern "C" fn(Handle, *const c_char, f32),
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
            paths.push(p.join(LIB_DIR).join(LIB_NAME));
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
            .find_map(|p| Some((dl::open(p)?, p.to_string_lossy().into_owned())))
            .ok_or_else(|| missing(env("KILN_OIDN").as_deref()))?;
        macro_rules! sym {
            ($name:literal) => {{
                let p = dl::find(lib, $name);
                if p.is_null() {
                    return Err(format!("{path}: no symbol {} (need OIDN 2.x)", $name.to_string_lossy()));
                }
                // SAFETY: the symbol was looked up by its documented OIDN 2 name and gets its C signature.
                unsafe { std::mem::transmute::<*mut c_void, _>(p) }
            }};
        }
        Ok((
            Self {
                new_device: sym!(c"oidnNewDevice"),
                commit_device: sym!(c"oidnCommitDevice"),
                get_device_int: sym!(c"oidnGetDeviceInt"),
                get_device_error: sym!(c"oidnGetDeviceError"),
                release_device: sym!(c"oidnReleaseDevice"),
                sync_device: sym!(c"oidnSyncDevice"),
                new_buffer: sym!(c"oidnNewBuffer"),
                write_buffer: sym!(c"oidnWriteBuffer"),
                read_buffer: sym!(c"oidnReadBuffer"),
                release_buffer: sym!(c"oidnReleaseBuffer"),
                new_filter: sym!(c"oidnNewFilter"),
                set_filter_image: sym!(c"oidnSetFilterImage"),
                set_filter_bool: sym!(c"oidnSetFilterBool"),
                set_filter_int: sym!(c"oidnSetFilterInt"),
                set_filter_float: sym!(c"oidnSetFilterFloat"),
                commit_filter: sym!(c"oidnCommitFilter"),
                execute_filter: sym!(c"oidnExecuteFilter"),
                release_filter: sym!(c"oidnReleaseFilter"),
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
    /// kiln patch k217: the card threw the work away, mostly because another program crashed it: the same again may do.
    Dropped(String),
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

/// kiln patch k96: `why` says that the device ran out of memory (worth another try later). On an NVIDIA card with hardly any
/// room OIDN also ends with its error 1, "CUTLASS error".
pub(crate) fn is_out_of_memory(why: &str) -> bool {
    why.contains("out of memory") || why.contains("CUTLASS error")
}

/// How the aux images reach the beauty filter (`KILN_OIDN_AUX`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Aux {
    Raw,
    Prefilter,
    Clean,
}

fn aux_mode() -> Aux {
    match env("KILN_OIDN_AUX").as_deref() {
        Some("prefilter") => Aux::Prefilter,
        Some("clean") => Aux::Clean,
        Some("raw") => Aux::Raw,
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
    scale: Option<f32>, // kiln patch k184: the beauty filter's `inputScale`; `None`: OIDN finds it
}

/// kiln patch k184: a piece begins at a multiple of this many pixels: OIDN's `tileAlignment`, as 2.5 names it.
const ALIGN: usize = 32;

/// kiln patch k184: where the pieces of `full` pixels begin, at most `most` of them, and their one size, so that one filter does them
/// all. It is the smallest with which neighbours share twice the border. Every piece begins at a multiple of [`ALIGN`], and the last one
/// ends with the picture.
fn pieces(full: usize, most: usize, border: usize) -> (Vec<usize>, usize) {
    let mut size = 2 * border / ALIGN * ALIGN + full % ALIGN;
    while size + ALIGN < full {
        size += ALIGN;
        let (room, step) = ((full - size) / ALIGN, size.saturating_sub(2 * border) / ALIGN);
        if step > 0 && room.div_ceil(step) < most {
            let n = room.div_ceil(step) + 1;
            return ((0..n).map(|i| room * i / (n - 1) * ALIGN).collect(), size);
        }
    }
    (vec![0], full)
}

/// kiln patch k184: the part of piece `i` that is taken: from the middle of what it shares with the one before to the middle of what it
/// shares with the next.
fn taken(at: &[usize], size: usize, full: usize, i: usize) -> (usize, usize) {
    let seam = |i: usize| (at[i] + at[i - 1] + size) / 2;
    (if i == 0 { 0 } else { seam(i) }, if i + 1 == at.len() { full } else { seam(i + 1) })
}

fn finite(p: Vec3) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.z.is_finite()
}

/// kiln patch k184: `f(row, its pixels)` for every row of `px`, in several threads.
fn each_row(px: &mut [Vec3], w: usize, f: impl Fn(usize, &mut [Vec3]) + Sync) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    let rows = (px.len() / w).div_ceil(threads).max(1);
    std::thread::scope(|s| {
        for (i, part) in px.chunks_mut(rows * w).enumerate() {
            let f = &f;
            s.spawn(move || part.chunks_mut(w).enumerate().for_each(|(r, px)| f(i * rows + r, px)));
        }
    });
}

/// kiln patch k184: the `inputScale` that OIDN finds for a whole HDR picture: it brings the mean brightness, on a log scale, of blocks of
/// 16 x 16 pixels to 0.18. Pieces need the one of their picture, or each would get its own and their edges would show.
pub(crate) fn auto_scale(px: &[Vec3], w: usize, h: usize) -> f32 {
    let (nw, nh) = (w.div_ceil(16), h.div_ceil(16));
    let (mut sum, mut n) = (0.0f64, 0u32);
    for by in 0..nh {
        let (y0, y1) = (by * h / nh, (by + 1) * h / nh);
        for bx in 0..nw {
            let (x0, x1) = (bx * w / nw, (bx + 1) * w / nw);
            let row = |y: usize| px[y * w + x0..y * w + x1].iter().filter(|p| finite(**p));
            let l: f32 = (y0..y1).flat_map(row).map(|p| 0.212671 * p.x.max(0.0) + 0.715160 * p.y.max(0.0) + 0.072169 * p.z.max(0.0)).sum();
            let l = l / ((y1 - y0) * (x1 - x0)) as f32;
            if l > 1e-8 {
                sum += f64::from(l.log2());
                n += 1;
            }
        }
    }
    if n == 0 { 1.0 } else { (0.18 / (sum / f64::from(n)).exp2()) as f32 }
}

/// An OIDN device. Not `Send`/`Sync`: it lives in the (single-threaded) `GpuContext`.
pub(crate) struct Oidn {
    api: Api,
    dev: Handle,
    kind: c_int,
    version: c_int,
    lib: String,
    frame: RefCell<Option<Frame>>,
    /// kiln patch k184: size, `KILN_OIDN_MAX_MB` and scratch cap of the filters that [`Oidn::let_go`] gave back.
    known: std::cell::Cell<Option<(usize, usize, Option<c_int>, c_int)>>,
    /// kiln patch k95: ms of the last call: images in, aux prefilters, beauty filter, image out.
    pub(crate) last: std::cell::Cell<[f64; 4]>,
    /// kiln patch k184: the picture before the last call of [`Oidn::denoise_parts`]: its memory is the next result's.
    spare: std::cell::Cell<Vec<Vec3>>,
    /// kiln patch k217, tests: so many of the next tries come to nothing, and the command buffers of the last filter.
    #[cfg(test)]
    lose: std::cell::Cell<u32>,
    #[cfg(test)]
    sent: std::cell::Cell<usize>,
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
            Ok(Self {
                api,
                dev,
                kind,
                version,
                lib,
                frame: RefCell::new(None),
                known: Default::default(),
                last: Default::default(),
                spare: Default::default(),
                #[cfg(test)]
                lose: Default::default(),
                #[cfg(test)]
                sent: Default::default(),
            })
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
        Err(if code == ERROR_OUT_OF_MEMORY || is_out_of_memory(&text) { Fail::Memory(text) } else { Fail::Other(text) })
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
        // kiln patch k184: the buffers its network worked in fit no other size
        #[cfg(target_os = "macos")]
        crate::metal_ffi::mps_buffers::let_go();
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
        let f = Frame { w, h, quality, aux, cap, max_mb, bufs, filters, scale: None };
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
        self.denoise_scaled((w, h), beauty, albedo, normal, high, None, free_mb)
    }

    /// kiln patch k184: [`Oidn::denoise`] piece by piece: `nx` pieces beside each other (at most), `ny` above each other, and how many
    /// pixels beyond its own each one sees. The memory is that of one piece, and the border comes from the raw picture beside it. Out of
    /// memory is as there.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn denoise_parts(
        &self,
        (w, h): (usize, usize),
        beauty: &mut Vec<Vec3>,
        albedo: &[Vec3],
        normal: &[Vec3],
        high: bool,
        ([nx, ny], border): ([usize; 2], usize),
        free_mb: &dyn Fn() -> Option<u64>,
    ) -> Result<(), String> {
        let n = w * h;
        if beauty.len() != n || albedo.len() != n || normal.len() != n {
            return Err("OIDN: image size mismatch".into());
        }
        let ((xs, bw), (ys, bh)) = (pieces(w, nx, border), pieces(h, ny, border));
        if xs.len() * ys.len() == 1 {
            return self.denoise(w, h, beauty, albedo, normal, high, free_mb);
        }
        let scale = auto_scale(beauty, w, h);
        // the next piece needs the raw pixels beside this one
        let mut out = self.spare.take();
        out.resize(n, Vec3::ZERO);
        let mut ms = [0.0; 4];
        let mut cut = [(); 3].map(|_| vec![Vec3::ZERO; bw * bh]);
        for (j, &y) in ys.iter().enumerate() {
            let (top, end) = taken(&ys, bh, h, j);
            for (i, &x) in xs.iter().enumerate() {
                for (to, from) in cut.iter_mut().zip([&beauty[..], albedo, normal]) {
                    each_row(to, bw, |r, to| to.copy_from_slice(&from[(y + r) * w + x..][..bw]));
                }
                let [b, a, nrm] = &mut cut;
                self.denoise_scaled((bw, bh), b, a, nrm, high, Some(scale), free_mb)?;
                ms.iter_mut().zip(self.last.get()).for_each(|(s, v)| *s += v);
                let (left, right) = taken(&xs, bw, w, i);
                each_row(&mut out[top * w..end * w], w, |r, out| {
                    let at = (top + r - y) * bw;
                    out[left..right].copy_from_slice(&b[at + left - x..at + right - x]);
                });
            }
        }
        std::mem::swap(beauty, &mut out);
        self.spare.set(out);
        self.last.set(ms);
        Ok(())
    }

    /// kiln patch k184: give the filters and their buffers back; the next call makes them again.
    pub(crate) fn let_go(&self) {
        if let Some(f) = self.frame.borrow_mut().take() {
            self.known.set(Some((f.w, f.h, f.cap, f.max_mb)));
            self.release_frame(f);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn denoise_scaled(
        &self,
        (w, h): (usize, usize),
        beauty: &mut [Vec3],
        albedo: &[Vec3],
        normal: &[Vec3],
        high: bool,
        scale: Option<f32>,
        free_mb: &dyn Fn() -> Option<u64>,
    ) -> Result<(), String> {
        let n = w * h;
        if beauty.len() != n || albedo.len() != n || normal.len() != n {
            return Err("OIDN: image size mismatch".into());
        }
        let quality = if high { QUALITY_HIGH } else { QUALITY_BALANCED };
        let aux = aux_mode();
        let cap = env("KILN_OIDN_MAX_MB").and_then(|v| v.parse::<c_int>().ok());
        for p in beauty.iter_mut() {
            if !finite(*p) {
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
        // So do those that were given back in between (`let_go`).
        let known = self.known.get().filter(|k| (k.0, k.1, k.2) == (w, h, cap)).map(|k| k.3);
        let caps = match slot.as_ref().map(|f| f.max_mb).or(known) {
            Some(mb) => scratch_caps(Some(mb), None, 0),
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
            let mut once = || self.denoise_once(&mut slot, (w, h, quality, aux, cap, max_mb), scale, beauty, albedo, normal);
            let mut r = once();
            // kiln patch k217: with the same filters, so that the picture is the one it would have been
            for wait in [100, 400, 1600] {
                let Err(Fail::Dropped(e)) = &r else { break };
                eprintln!("jolteon: {e}; the denoiser runs once more");
                std::thread::sleep(std::time::Duration::from_millis(wait));
                r = once();
            }
            match r {
                Ok(()) => return Ok(()),
                Err(e) => {
                    if let Some(f) = slot.take() {
                        self.release_frame(f);
                    }
                    match e {
                        Fail::Other(e) | Fail::Dropped(e) => return Err(e),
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
        scale: Option<f32>,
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
        let f = slot.as_mut().expect("frame");
        if f.scale != scale {
            // SAFETY: a parameter of our filter; not a number = OIDN finds it by itself
            unsafe {
                (self.api.set_filter_float)(f.filters[0], c"inputScale".as_ptr(), scale.unwrap_or(f32::NAN));
                (self.api.commit_filter)(f.filters[0]);
            }
            f.scale = scale;
        }
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
        let mut last = [0.0; 4];
        let t = std::time::Instant::now();
        // kiln patch k217: the first thing that came to nothing
        let mut lost = None;
        #[cfg(test)]
        let lose = self.lose.replace(self.lose.get().saturating_sub(1)) > 0;
        let mut run = |f: Handle| {
            #[cfg(test)]
            if lose {
                lost = Some("lost by a test".into());
                return;
            }
            // SAFETY: a filter of our device with all its images set
            let go = || unsafe { (self.api.execute_filter)(f) };
            #[cfg(target_os = "macos")]
            let go = || crate::metal_ffi::mps_buffers::again(go); // kiln patch k184
            let ((), sent) = crate::Sent::by(go);
            #[cfg(test)]
            self.sent.set(sent.runs());
            lost = lost.take().or(sent.ended().err());
        };
        // SAFETY: Vec3 is repr(C) [f32; 3]; every slice holds exactly `bytes` bytes (checked by the caller). Filters run
        // in order (synchronous execute), the prefilters first.
        unsafe {
            (self.api.write_buffer)(f.bufs[0], 0, bytes, beauty.as_ptr().cast());
            (self.api.write_buffer)(f.bufs[1], 0, bytes, albedo.as_ptr().cast());
            (self.api.write_buffer)(f.bufs[2], 0, bytes, normal.as_ptr().cast());
            last[0] = ms(t);
            let t = std::time::Instant::now();
            if f.aux == Aux::Prefilter {
                run(f.filters[1]);
                run(f.filters[2]);
            }
            last[1] = ms(t);
            let t = std::time::Instant::now();
            run(f.filters[0]);
            last[2] = ms(t);
        }
        self.check()?;
        // kiln patch k217: what lies in the output is not of this picture
        if let Some(e) = lost {
            return Err(if e.contains("OutOfMemory") { Fail::Memory(format!("out of memory: {e}")) } else { Fail::Dropped(e) });
        }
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
    use super::{auto_scale, candidates, device_type, env, is_out_of_memory, missing, pieces, scratch_caps, taken, usual, Oidn, ALIGN, GET};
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
        assert!(is_out_of_memory("OIDN error 1: CUTLASS error"));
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

    /// kiln patch k184
    #[test]
    fn pieces_cover_a_picture_with_borders() {
        for (full, most, border) in [(3840, 4, 96), (2160, 4, 96), (2160, 2, 48), (1000, 5, 32), (999, 9, 40), (640, 1, 64), (333, 20, 8), (40, 8, 100), (31, 3, 0)] {
            let (at, size) = pieces(full, most, border);
            assert!(size <= full && at.len() <= most && (at.len() > 1 || size == full), "{full} {most} {border}: {at:?} {size}");
            let mut next = 0;
            for (i, &x) in at.iter().enumerate() {
                let (a, b) = taken(&at, size, full, i);
                assert_eq!((x % ALIGN, a), (0, next), "{full} {most} {border}: {at:?} {size}");
                assert!(b > a && x + size <= full, "{at:?} {size}");
                assert!(i == 0 || a - x >= border, "too little on the left: {at:?} {size}");
                assert!(i + 1 == at.len() || x + size - b >= border, "too little on the right: {at:?} {size}");
                next = b;
            }
            assert_eq!((next, at[at.len() - 1] + size), (full, full));
        }
        // no larger than it takes
        assert_eq!((pieces(3840, 4, 96).1, pieces(3840, 2, 96)), (1120, (vec![0, 1824], 2016)));
        assert_eq!((pieces(2160, 4, 96).1, pieces(2160, 2, 96)), (720, (vec![0, 960], 1200)));
    }

    /// A picture with a bright and a dark half and `grain`, its albedo and normal.
    fn halves(w: usize, h: usize, grain: f32) -> [Vec<Vec3>; 3] {
        let noise = |i: usize| ((i as u32).wrapping_mul(2_654_435_761).rotate_left(11).wrapping_mul(0x9E37_79B9) >> 8) as f32 / 16_777_216.0;
        let px = |f: &dyn Fn(usize, usize, usize) -> Vec3| (0..w * h).map(|i| f(i % w, i / w, i)).collect::<Vec<_>>();
        let stripe = |x: usize, y: usize| if (x / 23 + y / 17) % 2 == 0 { 0.8 } else { 0.3 };
        [
            px(&|x, y, i| Vec3::splat(stripe(x, y) * if x < w / 2 { 6.0 } else { 0.05 } * (1.0 + (noise(i) - 0.5) * grain))),
            px(&|x, y, _| Vec3::splat(stripe(x, y))),
            px(&|_, _, _| Vec3::new(0.0, 0.0, 1.0)),
        ]
    }

    /// kiln patch k184: with an OIDN device, a picture cleaned in pieces is the one cleaned whole, also at the seams, and the scale found
    /// here is the one that OIDN finds. Each piece with its own scale is not.
    #[test]
    fn pieces_come_out_as_the_whole_when_available() {
        let o = match Oidn::probe() {
            Ok(o) => o,
            Err(e) => return crate::tests::test_skipped(&format!("OIDN not available ({e}; set KILN_OIDN)")),
        };
        let (w, h) = (900, 500);
        let [raw, a, n] = halves(w, h, 1.4);
        let off = |x: &[Vec3], y: &[Vec3]| {
            let d = |i: usize| ((x[i].x - y[i].x) / (0.5 * (x[i].x + y[i].x)).max(1e-3)).abs();
            let mut d: Vec<f32> = (0..x.len()).map(d).collect();
            d.sort_by(f32::total_cmp);
            (d.iter().sum::<f32>() / d.len() as f32, d[d.len() * 999 / 1000])
        };
        let (mut whole, mut same, mut parts) = (raw.clone(), raw.clone(), raw.clone());
        o.denoise(w, h, &mut whole, &a, &n, true, &|| None).unwrap();
        o.denoise_scaled((w, h), &mut same, &a, &n, true, Some(auto_scale(&raw, w, h)), &|| None).unwrap();
        let (mean, most) = off(&whole, &same);
        assert!(mean < 1e-3 && most < 1e-2, "another scale than OIDN's: {mean} {most}");
        o.denoise_parts((w, h), &mut parts, &a, &n, true, ([3, 2], 96), &|| None).unwrap();
        let (mean, most) = off(&whole, &parts);
        let grain = off(&whole, &raw).0;
        eprintln!("pieces against the whole: mean {mean:.5}, one pixel of 1000 over {most:.5}; the grain was {grain:.5}");
        assert!(mean < 0.01 && most < 0.1 && mean < grain * 0.05, "pieces differ from the whole: {mean} {most}, grain {grain}");
        // kiln patch k217: work that the card threw away is done again, and the picture is the same: what lies in the buffers now is another
        // piece. In the end the denoiser says so and leaves the picture as it was
        for (lose, sent) in [(1, true), (3, true), (4, false)] {
            let mut px = raw.clone();
            o.lose.set(lose);
            let r = o.denoise_parts((w, h), &mut px, &a, &n, true, ([3, 2], 96), &|| None);
            assert_eq!((r.is_ok(), o.lose.get()), (sent, 0), "{lose}: {r:?}");
            assert!(px == if sent { parts.clone() } else { raw.clone() }, "{lose}: {:?}", off(&parts, &px));
        }
        // and on Metal there is something to ask
        assert!(o.kind_name() != "metal" || o.sent.get() > 0, "OIDN's work is not seen");
        // a whole picture afterwards has OIDN's own scale again
        let mut again = raw.clone();
        o.denoise(w, h, &mut again, &a, &n, true, &|| None).unwrap();
        assert_eq!(off(&whole, &again).1, 0.0);
        o.let_go();
    }
}

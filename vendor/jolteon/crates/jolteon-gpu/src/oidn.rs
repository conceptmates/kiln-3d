//! kiln patch k41 (k63): Intel Open Image Denoise (Apache-2.0) for path-traced stills, loaded at run time.
//!
//! The library is optional: Jolteon has no build-time dependency on it (cargo feature `oidn` only compiles this
//! loader) and keeps its own denoiser when the library is missing. The C API is declared here directly (a handful
//! of functions), so there is no third-party binding.
//!
//! Library search order: `JOLTEON_OIDN_LIB` (a file), `KILN_OIDN` (an OIDN install dir holding `lib/`, a `lib`
//! dir, or the library file), the platform name on the dynamic loader's path, then next to the executable
//! (`<exe dir>` and `<exe dir>/lib`). `JOLTEON_OIDN=0` or `KILN_OIDN=off` disables it.
//!
//! Device: `KILN_OIDN_DEVICE` = `auto` (default: OIDN's pick, a GPU when the library supports one, else the CPU),
//! `cuda`, `metal`, `hip`, `sycl` or `cpu`. Aux images (first-hit albedo and normal, averaged over the samples):
//! `KILN_OIDN_AUX` = `prefilter` (default, except on Metal: denoised first by their own RT filters, OIDN's
//! "prefiltering", then flagged clean), `raw` (passed as they are; Metal's default) or `clean` (flagged clean as they
//! are). Prefiltering raised SSIM vs a converged frame by 0.0005-0.0034 (most on glossy / glass products) for
//! 170-330 ms on an RTX 3050, but took 2.5-3.6 GB more unified memory on Apple silicon, so Metal skips it.
//! Each filter's scratch memory is capped at `KILN_OIDN_MAX_MB` (default 1024).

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

struct Api {
    new_device: unsafe extern "C" fn(c_int) -> Handle,
    commit_device: unsafe extern "C" fn(Handle),
    get_device_int: unsafe extern "C" fn(Handle, *const c_char) -> c_int,
    get_device_error: unsafe extern "C" fn(Handle, *mut *const c_char) -> c_int,
    release_device: unsafe extern "C" fn(Handle),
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
    paths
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
            .ok_or_else(|| format!("{LIB_NAME} not found (set KILN_OIDN to the OIDN install dir)"))?;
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
            if (api.get_device_error)(dev, &mut msg) != 0 {
                let text = if msg.is_null() { String::new() } else { CStr::from_ptr(msg).to_string_lossy().into_owned() };
                (api.release_device)(dev);
                return Err(format!("{lib}: device error: {text}"));
            }
            Ok(Self { api, dev, kind, version, lib, frame: RefCell::new(None) })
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

    fn check(&self) -> Result<(), String> {
        let mut msg: *const c_char = std::ptr::null();
        // SAFETY: OIDN returns a static or device-owned message string valid until the next call.
        let code = unsafe { (self.api.get_device_error)(self.dev, &mut msg) };
        if code == 0 {
            return Ok(());
        }
        let text = if msg.is_null() { String::new() } else { unsafe { CStr::from_ptr(msg) }.to_string_lossy().into_owned() };
        Err(format!("OIDN error {code}: {text}"))
    }

    fn release_frame(&self, f: Frame) {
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

    /// Buffers and filters for `w * h` at `quality`.
    ///
    /// # Safety
    /// Plain OIDN calls on our device.
    unsafe fn new_frame(&self, w: usize, h: usize, quality: c_int, aux: Aux) -> Result<Frame, String> {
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
        let f = Frame { w, h, quality, aux, bufs, filters };
        if bufs[..nb].iter().any(|b| b.is_null()) || filters[..if prefilter { 3 } else { 1 }].iter().any(|x| x.is_null()) {
            let e = self.check().err().unwrap_or_else(|| "OIDN: allocation failed".into());
            self.release_frame(f);
            return Err(e);
        }
        // OIDN's scratch memory per filter (approximate; it tiles above it). Unbounded, the three filters took ~4 GB
        // at 1024^2 on Apple silicon (unified memory).
        let max_mb = env("KILN_OIDN_MAX_MB").and_then(|v| v.parse::<c_int>().ok()).unwrap_or(1024);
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
    /// `high` selects OIDN's high quality (finals); otherwise balanced.
    pub(crate) fn denoise(
        &self,
        w: usize,
        h: usize,
        beauty: &mut [Vec3],
        albedo: &[Vec3],
        normal: &[Vec3],
        high: bool,
    ) -> Result<(), String> {
        let n = w * h;
        if beauty.len() != n || albedo.len() != n || normal.len() != n {
            return Err("OIDN: image size mismatch".into());
        }
        let bytes = n * std::mem::size_of::<Vec3>();
        let quality = if high { QUALITY_HIGH } else { QUALITY_BALANCED };
        let aux = aux_mode(self.kind);
        let mut slot = self.frame.borrow_mut();
        if slot.as_ref().is_some_and(|f| f.w != w || f.h != h || f.quality != quality || f.aux != aux) {
            if let Some(f) = slot.take() {
                self.release_frame(f);
            }
        }
        if slot.is_none() {
            // SAFETY: new buffers / filters on our device; images describe `w * h` packed float3 pixels.
            *slot = Some(unsafe { self.new_frame(w, h, quality, aux) }?);
        }
        let f = slot.as_ref().expect("frame");
        for p in beauty.iter_mut() {
            if !(p.x.is_finite() && p.y.is_finite() && p.z.is_finite()) {
                *p = Vec3::ZERO;
            }
        }
        // SAFETY: Vec3 is repr(C) [f32; 3]; every slice holds exactly `bytes` bytes. Filters run in order
        // (synchronous execute), the prefilters first.
        unsafe {
            (self.api.write_buffer)(f.bufs[0], 0, bytes, beauty.as_ptr().cast());
            (self.api.write_buffer)(f.bufs[1], 0, bytes, albedo.as_ptr().cast());
            (self.api.write_buffer)(f.bufs[2], 0, bytes, normal.as_ptr().cast());
            if f.aux == Aux::Prefilter {
                (self.api.execute_filter)(f.filters[1]);
                (self.api.execute_filter)(f.filters[2]);
            }
            (self.api.execute_filter)(f.filters[0]);
        }
        self.check()?;
        // SAFETY: as above; the filter finished (synchronous execute).
        unsafe { (self.api.read_buffer)(f.bufs[3], 0, bytes, beauty.as_mut_ptr().cast()) };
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
    use super::{device_type, Oidn};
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
            o.denoise(w, h, &mut beauty, &albedo, &normal, true).expect("denoise");
            let (m1, v1) = mean_var(&beauty);
            assert!(v1 < v0 * 0.1, "{} {w}x{h}: variance {v0} -> {v1}", o.kind_name());
            assert!((m1 - m0).abs() < 0.05 * m0, "{} {w}x{h}: mean {m0} -> {m1}", o.kind_name());
        }
    }
}

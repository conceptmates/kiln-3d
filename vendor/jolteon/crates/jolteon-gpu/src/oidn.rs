//! kiln patch k41: Intel Open Image Denoise (Apache-2.0) for path-traced stills, loaded at run time.
//!
//! The library is optional: Jolteon has no build-time dependency on it and keeps its own GPU denoiser when the
//! library or a GPU device is missing. Only GPU devices (CUDA, HIP, SYCL, Metal) are used; a CPU-only OIDN is
//! ignored. The C API is declared here directly (a handful of functions), so there is no third-party binding.
//!
//! Search order for the library: `JOLTEON_OIDN_LIB` (a file path), the platform name on the dynamic loader's path,
//! next to the executable (`<exe dir>` and `<exe dir>/lib`), then `$HOME/sdk/oidn/lib`. `JOLTEON_OIDN=0` disables it.
//! On the Phase 2 reference scene (1024^2 vs Cycles 128 spp + OIDN) it raises SSIM from 0.965 / 0.973 / 0.982 to
//! 0.986 / 0.989 / 0.990 at 8 / 32 / 96 spp.

use jolteon_ir::Vec3;
use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_void, CStr, CString};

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

impl Api {
    fn load() -> Option<Self> {
        let mut paths: Vec<String> = Vec::new();
        if let Ok(p) = std::env::var("JOLTEON_OIDN_LIB") {
            if !p.is_empty() {
                paths.push(p);
            }
        }
        paths.push(LIB_NAME.to_string());
        if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())) {
            paths.push(dir.join(LIB_NAME).to_string_lossy().into_owned());
            paths.push(dir.join("lib").join(LIB_NAME).to_string_lossy().into_owned());
        }
        if let Some(home) = std::env::var_os("HOME") {
            paths.push(std::path::Path::new(&home).join("sdk/oidn/lib").join(LIB_NAME).to_string_lossy().into_owned());
        }
        let lib = paths.iter().find_map(|p| {
            let c = CString::new(p.as_str()).ok()?;
            // SAFETY: dlopen with a valid C string; the handle stays open for the process lifetime.
            let h = unsafe { dlopen(c.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
            (!h.is_null()).then_some(h)
        })?;
        macro_rules! sym {
            ($name:literal) => {{
                // SAFETY: the symbol is looked up by its documented OIDN 2 name and transmuted to its C signature.
                let p = unsafe { dlsym(lib, concat!($name, "\0").as_ptr().cast()) };
                if p.is_null() {
                    return None;
                }
                unsafe { std::mem::transmute::<*mut c_void, _>(p) }
            }};
        }
        Some(Self {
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
        })
    }
}

/// Device buffers and the committed RT filter for one image size and quality, reused across calls.
struct Frame {
    w: usize,
    h: usize,
    quality: c_int,
    bufs: [Handle; 4], // color, albedo, normal, output
    filter: Handle,
}

/// An OIDN GPU device. Not `Send`/`Sync`: it lives in the (single-threaded) `GpuContext`.
pub(crate) struct Oidn {
    api: Api,
    dev: Handle,
    kind: c_int,
    frame: RefCell<Option<Frame>>,
}

impl Oidn {
    /// The OIDN GPU device, or `None` when disabled, the library is missing, or it only offers the CPU.
    pub(crate) fn load() -> Option<Self> {
        if std::env::var("JOLTEON_OIDN").is_ok_and(|v| v.trim() == "0") {
            return None;
        }
        let api = Api::load()?;
        // SAFETY: plain OIDN calls on a device handle we own; it is released on every early return.
        unsafe {
            let dev = (api.new_device)(DEVICE_TYPE_DEFAULT);
            if dev.is_null() {
                return None;
            }
            (api.commit_device)(dev);
            let kind = (api.get_device_int)(dev, c"type".as_ptr());
            let mut msg: *const c_char = std::ptr::null();
            if (api.get_device_error)(dev, &mut msg) != 0 || kind == DEVICE_TYPE_CPU {
                (api.release_device)(dev);
                return None;
            }
            Some(Self { api, dev, kind, frame: RefCell::new(None) })
        }
    }

    /// Short device kind for audit summaries ("cuda", "metal", ...).
    pub(crate) fn kind_name(&self) -> &'static str {
        match self.kind {
            2 => "sycl",
            3 => "cuda",
            4 => "hip",
            5 => "metal",
            _ => "gpu",
        }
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
            (self.api.release_filter)(f.filter);
            for b in f.bufs {
                (self.api.release_buffer)(b);
            }
        }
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
        let mut slot = self.frame.borrow_mut();
        if slot.as_ref().is_some_and(|f| f.w != w || f.h != h || f.quality != quality) {
            if let Some(f) = slot.take() {
                self.release_frame(f);
            }
        }
        if slot.is_none() {
            // SAFETY: new buffers / filter on our device; images describe `w * h` packed float3 pixels.
            unsafe {
                let bufs = [0; 4].map(|_| (self.api.new_buffer)(self.dev, bytes));
                let filter = (self.api.new_filter)(self.dev, c"RT".as_ptr());
                let f = Frame { w, h, quality, bufs, filter };
                if bufs.iter().any(|b| b.is_null()) || filter.is_null() {
                    self.release_frame(f);
                    return Err(self.check().err().unwrap_or_else(|| "OIDN: allocation failed".into()));
                }
                for (name, b) in [(c"color", bufs[0]), (c"albedo", bufs[1]), (c"normal", bufs[2]), (c"output", bufs[3])] {
                    (self.api.set_filter_image)(filter, name.as_ptr(), b, FORMAT_FLOAT3, w, h, 0, 0, 0);
                }
                (self.api.set_filter_bool)(filter, c"hdr".as_ptr(), true);
                (self.api.set_filter_int)(filter, c"quality".as_ptr(), quality);
                (self.api.commit_filter)(filter);
                *slot = Some(f);
            }
            if let Err(e) = self.check() {
                if let Some(f) = slot.take() {
                    self.release_frame(f);
                }
                return Err(e);
            }
        }
        let f = slot.as_ref().expect("frame");
        for p in beauty.iter_mut() {
            if !(p.x.is_finite() && p.y.is_finite() && p.z.is_finite()) {
                *p = Vec3::ZERO;
            }
        }
        // SAFETY: Vec3 is repr(C) [f32; 3]; every slice holds exactly `bytes` bytes.
        unsafe {
            (self.api.write_buffer)(f.bufs[0], 0, bytes, beauty.as_ptr().cast());
            (self.api.write_buffer)(f.bufs[1], 0, bytes, albedo.as_ptr().cast());
            (self.api.write_buffer)(f.bufs[2], 0, bytes, normal.as_ptr().cast());
            (self.api.execute_filter)(f.filter);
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
    use super::Oidn;
    use jolteon_ir::Vec3;

    fn mean_var(b: &[Vec3]) -> (f32, f32) {
        let m = b.iter().map(|p| p.x).sum::<f32>() / b.len() as f32;
        (m, b.iter().map(|p| (p.x - m).powi(2)).sum::<f32>() / b.len() as f32)
    }

    /// With an OIDN GPU device present, a noisy flat HDR image comes back much smoother at the same mean, through
    /// two image sizes (the per-size buffers and filter are rebuilt). Skipped when OIDN is absent.
    #[test]
    fn oidn_smooths_a_noisy_flat_image_when_available() {
        let Some(o) = Oidn::load() else {
            eprintln!("OIDN GPU device not available: skipped");
            return;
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

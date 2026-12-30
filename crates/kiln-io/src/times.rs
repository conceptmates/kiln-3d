//! `KILN_TIMES=1`: where the time before a picture goes, a line on stderr for every step that ends.
//!
//! ```
//! let all = kiln_io::times::step("load");
//! drop(kiln_io::times::step("read files")); // `TIME     0.0 ms    12 MB   read files`, when it is switched on
//! drop(all);
//! ```
use std::cell::Cell;
use std::sync::OnceLock;
use std::time::Instant;

thread_local!(static DEPTH: Cell<usize> = const { Cell::new(0) });

/// Ends when it is dropped.
pub struct Step(Option<(&'static str, Instant)>);

/// Is `KILN_TIMES` set?
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("KILN_TIMES").is_some())
}

/// Starts a step; steps inside it are printed further in, before it.
pub fn step(name: &'static str) -> Step {
    if !on() {
        return Step(None);
    }
    DEPTH.set(DEPTH.get() + 1);
    Step(Some((name, Instant::now())))
}

/// The parts of a step of `all` ms by name, one line; what they leave is `other`. Those that start with `gpu_` lie inside others.
pub fn parts(of: &str, parts: &[(&str, f64)], all: f64) {
    let own = parts.iter().filter(|p| !p.0.starts_with("gpu_"));
    let other = all - own.clone().map(|p| p.1).sum::<f64>();
    let line: String = own
        .filter(|p| p.1 >= 1.0)
        .map(|p| format!("{} {:.0} ms, ", p.0, p.1))
        .collect();
    eprintln!("PARTS {of}: {line}other {other:.0} ms");
}

/// Memory of this program, MB: what the system holds against it, the buffers of the card too.
#[cfg(target_os = "macos")]
pub fn memory() -> u64 {
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, out: *mut u64) -> i32;
    }
    let mut r = [0u64; 64];
    // SAFETY: flavor 0 (`rusage_info_v0`) writes 96 bytes: 16 of a uuid, then ten numbers, the eighth is `ri_phys_footprint`.
    let ok = unsafe { proc_pid_rusage(std::process::id() as i32, 0, r.as_mut_ptr()) } == 0;
    if ok {
        r[9] >> 20
    } else {
        0
    }
}

/// Memory of the computer, MB (0 = not known).
///
/// ```
/// let (own, all) = (kiln_io::times::memory(), kiln_io::times::computer());
/// assert!(all == 0 || own < all);
/// ```
pub fn computer() -> u64 {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn sysctlbyname(
                name: *const std::ffi::c_char,
                out: *mut u64,
                len: *mut usize,
                new: *const u8,
                n: usize,
            ) -> i32;
        }
        let (mut v, mut len) = (0u64, 8usize);
        // SAFETY: `hw.memsize` is a 64 bit number, and `len` says that there is room for one.
        let ok = unsafe {
            sysctlbyname(
                c"hw.memsize".as_ptr(),
                &mut v,
                &mut len,
                std::ptr::null(),
                0,
            )
        } == 0;
        if ok {
            v >> 20
        } else {
            0
        }
    }
    #[cfg(windows)]
    {
        windows::computer()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let s = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let kb = s.lines().find_map(|l| {
            l.strip_prefix("MemTotal:")?
                .trim()
                .strip_suffix("kB")?
                .trim()
                .parse::<u64>()
                .ok()
        });
        kb.unwrap_or(0) / 1024
    }
}

/// Memory of this program, MB.
#[cfg(windows)]
pub fn memory() -> u64 {
    windows::memory()
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;

    /// `MEMORYSTATUSEX`
    #[repr(C)]
    struct Status {
        size: u32,
        load: u32,
        /// The first is all memory of the computer, bytes.
        bytes: [u64; 7],
    }

    /// `PROCESS_MEMORY_COUNTERS`
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        size: u32,
        faults: u32,
        /// The second is what of this program lies in memory now, bytes.
        bytes: [usize; 8],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(out: *mut Status) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn K32GetProcessMemoryInfo(process: *mut c_void, out: *mut Counters, size: u32) -> i32;
    }

    pub fn computer() -> u64 {
        let mut s = Status { size: size_of::<Status>() as u32, load: 0, bytes: [0; 7] };
        // SAFETY: the struct has the layout of the system and says its size
        let ok = unsafe { GlobalMemoryStatusEx(&mut s) } != 0;
        if ok { s.bytes[0] >> 20 } else { 0 }
    }

    pub fn memory() -> u64 {
        let size = size_of::<Counters>() as u32;
        let mut c = Counters { size, ..Default::default() };
        // SAFETY: as above; the handle of the own process needs no closing
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, size) } != 0;
        if ok { c.bytes[1] as u64 >> 20 } else { 0 }
    }
}

/// Memory of this program, MB.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn memory() -> u64 {
    // quick, where there is one: starting `ps` takes longer than many a step on a busy machine
    if let Ok(s) = std::fs::read_to_string("/proc/self/statm") {
        return s.split(' ').nth(1).and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) * 4 / 1024;
    }
    let pid = std::process::id().to_string();
    let o = std::process::Command::new("ps").args(["-o", "rss=", "-p", &pid]).output();
    let kb = o.ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok());
    kb.unwrap_or(0) / 1024
}

impl Drop for Step {
    fn drop(&mut self) {
        if let Some((name, t)) = self.0.take() {
            let ms = t.elapsed().as_secs_f64() * 1e3;
            let d = DEPTH.get();
            DEPTH.set(d - 1);
            eprintln!("TIME {ms:9.1} ms {:6} MB {}{name}", memory(), "  ".repeat(d));
        }
    }
}

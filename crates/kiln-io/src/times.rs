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

/// Memory of this program, MB.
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

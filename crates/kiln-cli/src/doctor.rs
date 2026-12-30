//! `kiln doctor [--json]`: what this machine can run, one line per check (`ok`, `warn`, `fail`)
//! with a fix hint. Checks: the kiln build, GPU backend (Vulkan / Metal device), Blender, standalone
//! Cycles, ffmpeg + its hardware encoder (a real 0.2 s encode), the Python for plugins, the networks
//! of `kiln ref`, a writable `KILN_HOME`, and a display for `kiln view`. Exit 1 when any check fails.
//!
//! Read-only apart from a probe file in an existing `KILN_HOME` (a missing one is not created).
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

/// Outcome of one check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "fail",
        }
    }
}

/// One check: name, status, what was found, how to fix it (empty when ok).
#[derive(Clone, Debug)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
    pub hint: String,
}

impl Check {
    fn ok(name: &'static str, detail: impl Into<String>) -> Check {
        Check {
            name,
            status: Status::Ok,
            detail: detail.into(),
            hint: String::new(),
        }
    }

    fn warn(name: &'static str, detail: impl Into<String>, hint: impl Into<String>) -> Check {
        Check {
            name,
            status: Status::Warn,
            detail: detail.into(),
            hint: hint.into(),
        }
    }

    fn fail(name: &'static str, detail: impl Into<String>, hint: impl Into<String>) -> Check {
        Check {
            name,
            status: Status::Fail,
            detail: detail.into(),
            hint: hint.into(),
        }
    }

    /// `ok   gpu      vulkan NVIDIA ...` / `warn blender  ...; fix: ...`.
    pub fn line(&self) -> String {
        let mut l = format!(
            "{:<4} {:<8} {}",
            self.status.as_str(),
            self.name,
            self.detail
        );
        if !self.hint.is_empty() {
            l += "; fix: ";
            l += &self.hint;
        }
        l
    }

    /// `{"name", "status", "detail", "hint"}`.
    pub fn json(&self) -> Value {
        json!({"name": self.name, "status": self.status.as_str(), "detail": self.detail, "hint": self.hint})
    }
}

/// `kiln doctor [--json]`.
pub fn run(args: &[String]) -> ExitCode {
    let mut as_json = false;
    for a in args {
        match a.as_str() {
            "--json" => as_json = true,
            "-h" | "--help" => {
                println!("usage: kiln doctor [--json]   one line per check: ok/warn/fail + fix");
                return ExitCode::SUCCESS;
            }
            x => {
                eprintln!("kiln doctor: unknown argument {x}\nusage: kiln doctor [--json]");
                return ExitCode::from(2);
            }
        }
    }
    let checks = all();
    let failed = checks.iter().any(|c| c.status == Status::Fail);
    if as_json {
        let v = json!({
            "ok": !failed,
            "checks": checks.iter().map(Check::json).collect::<Vec<_>>(),
        });
        println!("{v}");
    } else {
        for c in &checks {
            println!("{}", c.line());
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Every check, in report order.
pub fn all() -> Vec<Check> {
    vec![
        build(),
        gpu(),
        oidn(),
        blender(),
        cycles(),
        ffmpeg(),
        python(),
        reference(),
        home(),
        display(),
    ]
}

/// The features this `kiln` was built with.
pub fn features() -> Vec<&'static str> {
    let mut f = vec![];
    if cfg!(feature = "render") {
        f.push("render");
    }
    if cfg!(feature = "oidn") {
        f.push("oidn");
    }
    if cfg!(feature = "bridge") {
        f.push("bridge");
    }
    if cfg!(feature = "viewer") {
        f.push("viewer");
    }
    if cfg!(feature = "plugins") {
        f.push("plugins");
    }
    if cfg!(feature = "seq") {
        f.push("seq");
    }
    f
}

/// kiln-cli's default features (Cargo.toml).
const DEFAULT_FEATURES: [&str; 6] = ["render", "oidn", "bridge", "viewer", "plugins", "seq"];

fn build() -> Check {
    let f = features();
    let detail = format!(
        "kiln {} ({}-{}), features: {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        if f.is_empty() {
            "none (lean)".to_string()
        } else {
            f.join(" ")
        }
    );
    if DEFAULT_FEATURES.iter().all(|d| f.contains(d)) {
        Check::ok("kiln", detail)
    } else {
        Check::warn(
            "kiln",
            detail,
            format!(
                "cargo install --path crates/kiln-cli (default features: {})",
                DEFAULT_FEATURES.join(" ")
            ),
        )
    }
}

#[cfg(feature = "render")]
fn gpu() -> Check {
    let backend = kiln_render::ENGINE.trim_start_matches("jolteon-");
    match kiln_render::Session::new() {
        Ok(s) => Check::ok(
            "gpu",
            format!("{backend} {} ({})", s.device_name(), kiln_render::ENGINE),
        ),
        Err(e) => Check::fail(
            "gpu",
            format!("{backend}: {e}"),
            if cfg!(target_os = "macos") {
                "kiln renders on a Metal GPU (Apple silicon); render with --mode blender meanwhile"
            } else {
                "install the GPU driver with Vulkan ray queries (vulkaninfo lists VK_KHR_ray_query); render with --mode blender meanwhile"
            },
        ),
    }
}

#[cfg(not(feature = "render"))]
fn gpu() -> Check {
    Check::warn(
        "gpu",
        "native renderer not built into this kiln (fast/pt off)",
        "build with --features render",
    )
}

/// Open Image Denoise for `pt` renders (library from `KILN_OIDN` or a usual place, loaded at run time).
#[cfg(feature = "oidn")]
fn oidn() -> Check {
    match kiln_render::oidn_status() {
        Ok(s) => Check::ok("oidn", format!("Open Image Denoise {s}")),
        Err(e) => Check::warn(
            "oidn",
            format!("pt uses Kiln's own denoiser: {e}"),
            "KILN_OIDN=<folder> also points at an unpacked release (github.com/RenderKit/oidn/releases)",
        ),
    }
}

#[cfg(not(feature = "oidn"))]
fn oidn() -> Check {
    Check::warn(
        "oidn",
        "built without the oidn feature: pt uses Kiln's own denoiser",
        "build with --features oidn",
    )
}

#[cfg(feature = "bridge")]
fn blender() -> Check {
    let via = if std::env::var_os("KILN_BLENDER").is_some() {
        " (KILN_BLENDER)"
    } else {
        ""
    };
    let p = match kiln_bridge::session::find_blender(None) {
        Ok(p) => p,
        Err(kiln_bridge::BridgeError::NeedsBlender { msg, hint }) => {
            return Check::warn("blender", format!("{msg}: mode=blender off"), hint)
        }
        Err(e) => return Check::warn("blender", e.to_string(), "set KILN_BLENDER"),
    };
    match run_cmd(p.as_os_str(), &["--version"], 60) {
        Ok(o) if o.ok => {
            let v = o
                .out
                .lines()
                .find(|l| l.starts_with("Blender "))
                .unwrap_or("Blender ?")
                .trim()
                .to_string();
            let d = format!("{v} {}{via}", p.display());
            if v.starts_with("Blender 5.3") {
                Check::ok("blender", d)
            } else {
                Check::warn(
                    "blender",
                    d,
                    "Kiln targets Blender 5.3.1; set KILN_BLENDER=/path/to/blender-5.3.1",
                )
            }
        }
        Ok(o) => Check::fail(
            "blender",
            format!("{} --version failed: {}", p.display(), last_line(&o.err)),
            "reinstall Blender 5.3.1 or point KILN_BLENDER at a working binary",
        ),
        Err(e) => Check::fail(
            "blender",
            format!("{}: {e}", p.display()),
            "point KILN_BLENDER at a working Blender 5.3.1",
        ),
    }
}

#[cfg(not(feature = "bridge"))]
fn blender() -> Check {
    Check::warn(
        "blender",
        "Blender bridge not built into this kiln (mode=blender off)",
        "build with --features bridge",
    )
}

#[cfg(feature = "bridge")]
fn cycles() -> Check {
    let cfg = kiln_bridge::cycles_cfg(std::path::Path::new("."));
    let via = if std::env::var_os("KILN_CYCLES").is_some() {
        " (KILN_CYCLES)"
    } else {
        ""
    };
    if !cfg.binary.is_file() {
        return Check::warn(
            "cycles",
            if cfg.binary.as_os_str().is_empty() {
                "KILN_CYCLES not set".to_string()
            } else {
                format!("standalone Cycles not at {}", cfg.binary.display())
            },
            "set KILN_CYCLES=/path/to/cycles; only --engine kiln-cycles needs it (cycles is Blender Cycles)",
        );
    }
    if !cfg.ocio.is_file() {
        return Check::warn(
            "cycles",
            format!(
                "{}{via}, but no OCIO config at {}",
                cfg.binary.display(),
                cfg.ocio.display()
            ),
            "set KILN_OCIO to Blender's datafiles/colormanagement/config.ocio",
        );
    }
    Check::ok("cycles", format!("{}{via}", cfg.binary.display()))
}

#[cfg(not(feature = "bridge"))]
fn cycles() -> Check {
    Check::warn(
        "cycles",
        "standalone Cycles not built into this kiln",
        "build with --features bridge",
    )
}

/// The hardware encoder kiln-render's MP4 writer uses on this OS.
pub fn video_codec() -> &'static str {
    if cfg!(target_os = "macos") {
        "h264_videotoolbox"
    } else {
        "h264_nvenc"
    }
}

fn ffmpeg() -> Check {
    let ff = OsStr::new("ffmpeg");
    let ver = match run_cmd(ff, &["-hide_banner", "-version"], 20) {
        Ok(o) if o.ok => o
            .out
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(2))
            .unwrap_or("?")
            .to_string(),
        _ => {
            return Check::fail(
                "ffmpeg",
                "ffmpeg not found on PATH or in Homebrew's folders (MP4 output off)",
                "install ffmpeg with NVENC (Linux + NVIDIA) or VideoToolbox (macOS)",
            )
        }
    };
    let encs = run_cmd(ff, &["-hide_banner", "-encoders"], 20)
        .map(|o| o.out)
        .unwrap_or_default();
    let hw: Vec<&str> = [
        "h264_nvenc",
        "hevc_nvenc",
        "h264_videotoolbox",
        "hevc_videotoolbox",
    ]
    .into_iter()
    .filter(|e| encs.split_whitespace().any(|w| w == *e))
    .collect();
    let want = video_codec();
    let list = if hw.is_empty() {
        "no hardware encoders".to_string()
    } else {
        hw.join(",")
    };
    if !hw.contains(&want) {
        return Check::fail(
            "ffmpeg",
            format!("ffmpeg {ver}: {list} (needs {want})"),
            format!("install an ffmpeg build with {want}"),
        );
    }
    let trial = run_cmd(
        ff,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=gray:s=256x256:d=0.2",
            "-c:v",
            want,
            "-f",
            "null",
            "-",
        ],
        30,
    );
    match trial {
        Ok(o) if o.ok => Check::ok("ffmpeg", format!("ffmpeg {ver}: {list}; {want} encodes")),
        Ok(o) => Check::fail(
            "ffmpeg",
            format!(
                "ffmpeg {ver}: {want} listed but a test encode failed: {}",
                last_line(&o.err)
            ),
            if want.contains("nvenc") {
                "NVENC needs the NVIDIA driver (nvidia-smi) and a free encoder session"
            } else {
                "VideoToolbox needs macOS on Apple hardware"
            },
        ),
        Err(e) => Check::fail(
            "ffmpeg",
            format!("ffmpeg {ver}: test encode: {e}"),
            "check the GPU driver",
        ),
    }
}

/// The interpreter Python plugins run with (`KILN_PYTHON`, else `python3`, on Windows `python`) and where it came from.
pub fn python_cmd() -> (String, &'static str) {
    match std::env::var("KILN_PYTHON") {
        Ok(p) if !p.is_empty() => (p, " (KILN_PYTHON)"),
        _ => (if cfg!(windows) { "python" } else { "python3" }.into(), ""),
    }
}

fn python() -> Check {
    if !cfg!(feature = "plugins") {
        return Check::warn(
            "python",
            "plugins not built into this kiln",
            "build with --features plugins",
        );
    }
    let (py, via) = python_cmd();
    match run_cmd(OsStr::new(&py), &["--version"], 20) {
        Ok(o) if o.ok => {
            let v = format!("{}{}", o.out.trim(), o.err.trim());
            Check::ok("python", format!("{v} ({py}){via}"))
        }
        _ => Check::warn(
            "python",
            format!("{py} not runnable: Python plugins and scripts off (WASM plugins work)"),
            "install python3 or set KILN_PYTHON=/path/to/python3",
        ),
    }
}

/// `$KILN_HOME`, else `~/.kiln` (same rule as `kiln_plugin::kiln_home`).
pub fn kiln_home() -> PathBuf {
    if let Some(h) = std::env::var_os("KILN_HOME") {
        return PathBuf::from(h);
    }
    std::env::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".kiln")
}

/// What `kiln ref` sees depth and the camera with.
fn reference() -> Check {
    match kiln_ref::eye::ready() {
        Ok(t) => Check::ok("ref", t),
        Err(e) => Check::warn("ref", e, "without them: kiln ref <film> depth=off"),
    }
}

fn home() -> Check {
    let h = kiln_home();
    let via = if std::env::var_os("KILN_HOME").is_some() {
        " (KILN_HOME)"
    } else {
        ""
    };
    let hint = "set KILN_HOME to a writable folder (plugins, WASM cache)";
    if h.is_dir() {
        let probe = h.join(format!(".kiln-doctor-{}", std::process::id()));
        return match std::fs::write(&probe, b"ok") {
            Ok(()) => {
                let _ = std::fs::remove_file(&probe);
                Check::ok("home", format!("{} writable{via}", h.display()))
            }
            Err(e) => Check::fail("home", format!("{} not writable: {e}", h.display()), hint),
        };
    }
    // missing: fine if the nearest existing parent is writable (it is created on first use)
    let parent = h.ancestors().skip(1).find(|p| p.is_dir());
    match parent {
        Some(p)
            if !std::fs::metadata(p)
                .map(|m| m.permissions().readonly())
                .unwrap_or(true) =>
        {
            Check::ok(
                "home",
                format!("{} (created on first use){via}", h.display()),
            )
        }
        _ => Check::fail(
            "home",
            format!("{} missing and its parent is not writable", h.display()),
            hint,
        ),
    }
}

fn display() -> Check {
    if !cfg!(feature = "viewer") {
        return Check::warn(
            "display",
            "viewer not built into this kiln",
            "build with --features viewer",
        );
    }
    if cfg!(target_os = "macos") {
        return Check::ok("display", "macOS window server");
    }
    if cfg!(windows) {
        return Check::ok("display", "Windows desktop");
    }
    for v in ["WAYLAND_DISPLAY", "DISPLAY"] {
        if let Some(d) = std::env::var_os(v).filter(|d| !d.is_empty()) {
            return Check::ok("display", format!("{v}={}", d.to_string_lossy()));
        }
    }
    Check::warn(
        "display",
        "no DISPLAY or WAYLAND_DISPLAY: kiln view runs headless only",
        "kiln view <scene> --once --out f.png (or --script), or run in a desktop session",
    )
}

struct Out {
    ok: bool,
    out: String,
    err: String,
}

fn last_line(s: &str) -> &str {
    s.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
}

/// Run `prog args` with a timeout, capturing stdout and stderr.
fn run_cmd(prog: &OsStr, args: &[&str], secs: u64) -> Result<Out, String> {
    let mut c = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut so = c.stdout.take().ok_or("no stdout")?;
    let mut se = c.stderr.take().ok_or("no stderr")?;
    let t1 = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = so.read_to_string(&mut s);
        s
    });
    let t2 = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = se.read_to_string(&mut s);
        s
    });
    let end = Instant::now() + Duration::from_secs(secs);
    let status = loop {
        match c.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = c.kill();
                let _ = c.wait();
                break None;
            }
        }
    };
    let out = t1.join().unwrap_or_default();
    let err = t2.join().unwrap_or_default();
    match status {
        Some(s) => Ok(Out {
            ok: s.success(),
            out,
            err,
        }),
        None => Err(format!("timed out after {secs} s")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_and_json() {
        let c = Check::warn("blender", "not found", "set KILN_BLENDER");
        assert_eq!(c.line(), "warn blender  not found; fix: set KILN_BLENDER");
        assert_eq!(c.json()["status"], "warn");
        assert_eq!(
            Check::ok("gpu", "vulkan X").line(),
            "ok   gpu      vulkan X"
        );
    }

    #[test]
    fn run_cmd_captures_and_times_out() {
        let (says, waits) = if cfg!(windows) {
            (["cmd", "/C", "echo hi& echo err 1>&2"], ["ping", "-t", "127.0.0.1"])
        } else {
            (["sh", "-c", "echo hi; echo err >&2"], ["sh", "-c", "sleep 5"])
        };
        let o = run_cmd(OsStr::new(says[0]), &says[1..], 10).unwrap();
        assert!(o.ok && o.out.trim() == "hi" && o.err.trim() == "err");
        assert!(run_cmd(OsStr::new(waits[0]), &waits[1..], 1).is_err());
        assert!(run_cmd(OsStr::new("/nonexistent/x"), &[], 1).is_err());
    }

    #[test]
    fn home_follows_env_rule() {
        let h = kiln_home();
        assert!(h.ends_with(".kiln") || std::env::var_os("KILN_HOME").is_some());
        #[cfg(feature = "plugins")]
        assert_eq!(h, kiln_plugin::kiln_home());
    }

    #[test]
    fn codec_and_python_defaults() {
        assert_eq!(video_codec().ends_with("nvenc"), !cfg!(target_os = "macos"));
        let (py, via) = python_cmd();
        assert!(!py.is_empty() && (via.is_empty() || std::env::var_os("KILN_PYTHON").is_some()));
        let b = build();
        assert!(b
            .detail
            .starts_with(&format!("kiln {} (", env!("CARGO_PKG_VERSION"))));
        let all = DEFAULT_FEATURES.iter().all(|d| features().contains(d));
        assert_eq!(b.status == Status::Ok, all);
    }
}

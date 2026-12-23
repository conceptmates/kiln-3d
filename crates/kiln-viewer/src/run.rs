//! Headless front end (`--once`, `--script`) and the shared JSON-lines log.

use crate::cli::Args;
use crate::hud;
use crate::over::Over;
use crate::runner::{Runner, Tick};
use crate::script;
use crate::stats::{FrameTimes, Summary};
use crate::viewer::{EditReport, ViewError, Viewer};
use kiln_render::Frame;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

/// Optional JSON-lines log (`--log`).
pub struct Log(Option<std::fs::File>);

impl Log {
    /// Open `path` for writing (no log when `None`).
    ///
    /// ```
    /// let mut l = kiln_viewer::run::Log::open(None).unwrap();
    /// l.frame(0, 0, &Default::default());
    /// ```
    pub fn open(path: Option<&Path>) -> Result<Log, ViewError> {
        match path {
            None => Ok(Log(None)),
            Some(p) => std::fs::File::create(p)
                .map(|f| Log(Some(f)))
                .map_err(|e| ViewError::new("E_IO", format!("{}: {e}", p.display()))),
        }
    }

    fn line(&mut self, v: serde_json::Value) {
        if let Some(f) = self.0.as_mut() {
            let _ = writeln!(f, "{v}");
        }
    }

    /// Log one frame's timings.
    pub fn frame(&mut self, i: u64, frame: i64, t: &FrameTimes) {
        self.line(serde_json::json!({
            "t": "frame", "i": i, "frame": frame, "update": t.update, "render": t.render,
            "readback": t.readback, "blit": t.blit, "present": t.present, "total": t.total,
        }));
    }

    /// Log one live edit.
    pub fn edit(&mut self, r: &EditReport) {
        self.line(serde_json::json!({
            "t": "edit", "rev": r.rev, "changes": r.changes, "count": r.count, "parse_ms": r.parse_ms,
            "apply_ms": r.apply_ms, "in_place": r.incremental, "reloaded": r.reloaded, "reason": r.reason,
            "error": r.error, "save_to_pixels_ms": r.save_to_pixels_ms,
            "detect_to_pixels_ms": r.detect_to_pixels_ms,
        }));
    }

    /// Log a free-form event.
    pub fn note(&mut self, what: &str, text: &str) {
        self.line(serde_json::json!({ "t": what, "text": text }));
    }
}

/// Write `f` as PNG to `path`, with what is over it burned in.
pub fn save_png(f: &Frame, path: &Path, over: &Over) -> Result<(), ViewError> {
    let bytes = if over.is_empty() {
        f.to_png()?
    } else {
        let (w, h) = (f.width as usize, f.height as usize);
        let mut px = vec![0u32; w * h];
        hud::blit_rgba(&f.rgba, w, h, &mut px, w, h);
        over.draw(&mut px, w, h);
        kiln_render::encode_png(f.width, f.height, &hud::to_rgba(&px))?
    };
    std::fs::write(path, bytes)
        .map_err(|e| ViewError::new("E_IO", format!("{}: {e}", path.display())))
}

/// The HUD's lines, and the selection's panels when something is selected.
fn over(v: &mut Viewer, hud: bool, ms: f64) -> Over {
    let lines = v.hud(ms, 0.0, false);
    match (hud, v.selected().is_some()) {
        (true, false) => Over {
            lines,
            ..Over::default()
        },
        (hud, _) => v.over(hud.then_some(lines)),
    }
}

/// First line printed after a scene opens.
pub fn opened_line(v: &Viewer) -> String {
    let tl = v.timeline();
    let (w, h) = v.size();
    format!(
        "kiln-view: {} rev {} loaded in {:.0} ms on {} ({}) | frames {}..{} @ {} fps | {w}x{h} {}",
        v.path().display(),
        v.rev(),
        v.load_ms(),
        v.device(),
        kiln_render::ENGINE,
        tl.start,
        tl.end,
        tl.fps,
        v.mode()
    )
}

/// Run `--once` or a headless `--script`; returns the frame timings.
pub fn headless(args: &Args) -> Result<Summary, ViewError> {
    let mut v = Viewer::open(&args.scene, &args.options())?;
    println!("{}", opened_line(&v));
    let mut log = Log::open(args.log.as_deref())?;
    let mut sum = Summary::default();
    let out = args.out.clone().unwrap_or_default();
    if args.once {
        let t0 = Instant::now();
        let f = v.render()?;
        let t = times(&f, t0);
        sum.frames.push(t);
        log.frame(0, v.frame(), &t);
        save_png(&f, &out, &over(&mut v, args.hud, t.total))?;
        println!("{} frame={} {:.1} ms", out.display(), v.frame(), t.total);
        return Ok(sum);
    }
    let src = args.script.as_deref().unwrap_or(Path::new(""));
    let txt = std::fs::read_to_string(src)
        .map_err(|e| ViewError::new("E_IO", format!("{}: {e}", src.display())))?;
    let steps = script::parse(&txt).map_err(|e| ViewError::new("E_SCRIPT", e))?;
    std::fs::create_dir_all(&out)
        .map_err(|e| ViewError::new("E_IO", format!("{}: {e}", out.display())))?;
    v.watch(None);
    let mut r = Runner::new(steps);
    let mut i = 0u64;
    loop {
        if let Some(e) = v.poll_file()? {
            if e.error.is_some() {
                println!("{}", e.line());
                log.edit(&e);
            }
        }
        match r.tick(&mut v)? {
            Tick::Done => break,
            Tick::Wait(until) => {
                let d = until
                    .map(|t| t.saturating_duration_since(Instant::now()))
                    .unwrap_or(Duration::from_millis(1))
                    .min(Duration::from_millis(2));
                std::thread::sleep(d);
            }
            Tick::Capture(file) => {
                let f = v.render()?;
                save_png(&f, &out.join(&file), &v.over(None))?;
                println!(
                    "{} (headless capture = rendered frame)",
                    out.join(&file).display()
                );
            }
            Tick::Render(dump) => {
                let t0 = Instant::now();
                let f = v.render()?;
                let t = times(&f, t0);
                sum.frames.push(t);
                log.frame(i, v.frame(), &t);
                i += 1;
                if let Some(e) = v.shown() {
                    println!("{}", e.line());
                    sum.edits.extend(e.save_to_pixels_ms);
                    sum.applies.push(e.apply_ms);
                    log.edit(&e);
                }
                if let Some(name) = dump {
                    let p = out.join(format!("{name}.png"));
                    save_png(&f, &p, &over(&mut v, args.hud, t.total))?;
                    println!(
                        "{} frame={} {}cam {} {:.1} ms",
                        p.display(),
                        v.frame(),
                        if v.viewer_cam() { "viewer " } else { "scene " },
                        v.mode(),
                        t.total
                    );
                }
            }
        }
    }
    Ok(sum)
}

fn times(f: &Frame, t0: Instant) -> FrameTimes {
    FrameTimes {
        update: f.timing.update_ms,
        render: f.timing.render_ms,
        readback: f.timing.readback_ms,
        blit: 0.0,
        present: 0.0,
        total: t0.elapsed().as_secs_f64() * 1e3,
    }
}

/// Grab the whole screen into `path` with the platform tool and return the command used: `screencapture -x` on
/// macOS; on X11 `import -window root`, else `ffmpeg -f x11grab` (whichever is installed).
pub fn screen_capture(path: &Path) -> Result<String, ViewError> {
    let p = path.as_os_str().to_os_string();
    let tries: Vec<(&str, Vec<std::ffi::OsString>)> = if cfg!(target_os = "macos") {
        vec![("screencapture", vec!["-x".into(), p])]
    } else {
        let disp = std::env::var_os("DISPLAY").unwrap_or_else(|| ":0".into());
        vec![
            ("import", vec!["-window".into(), "root".into(), p.clone()]),
            (
                "ffmpeg",
                ["-loglevel", "error", "-y", "-f", "x11grab", "-i"]
                    .iter()
                    .map(|s| s.into())
                    .chain([
                        disp,
                        "-frames:v".into(),
                        "1".into(),
                        "-update".into(),
                        "1".into(),
                        p,
                    ])
                    .collect(),
            ),
        ]
    };
    let mut last = String::from("no capture tool found");
    for (cmd, args) in tries {
        let line = format!(
            "{cmd} {}",
            args.iter()
                .map(|a| a.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ")
        );
        match std::process::Command::new(cmd).args(&args).status() {
            Ok(st) if st.success() => return Ok(line),
            Ok(st) => last = format!("{cmd} exited with {st}"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => last = format!("{cmd}: {e}"),
        }
    }
    Err(ViewError::new("E_CAPTURE", last))
}

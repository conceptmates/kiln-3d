//! Standalone Cycles backend: IR -> Cycles XML ([`crate::xml`]) -> the Phase 0 standalone binary on
//! the GPU (OptiX, GPU OIDN) -> linear EXR -> Glare bloom, exposure, AgX/Standard ([`crate::color`])
//! -> 8-bit PNG, matching what Blender writes.
use crate::color::{bloom, read_exr, write_png, View};
use crate::xml::{self, Exporter};
use kiln_ir::Scene;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

/// Where the standalone binary and the OCIO config are.
#[derive(Clone, Debug)]
pub struct CyclesCfg {
    /// The `cycles` binary (`KILN_CYCLES`; a standalone Cycles build's `install/cycles`).
    pub binary: PathBuf,
    /// Blender's `config.ocio` (Cycles reads it through `OCIO`; the AgX LUT is next to it).
    pub ocio: PathBuf,
    /// Work dir: XML, EXR, logs, extracted images.
    pub work: PathBuf,
}

/// One rendered frame.
#[derive(Clone, Debug, Serialize)]
pub struct Frame {
    pub frame: i32,
    pub png: PathBuf,
    pub exr: PathBuf,
    /// Cycles process wall time (scene load, kernels, BVH, render, denoise, write).
    pub ms: f64,
    pub xml_ms: f64,
    pub post_ms: f64,
    pub triangles: usize,
    /// Distinct `ERROR` lines from the Cycles log (capped at 5).
    pub errors: Vec<String>,
}

/// Features of `s` the standalone backend cannot render (empty: use it). Includes a missing binary.
///
/// ```
/// let s = kiln_ir::Scene::new("s");
/// let _ = kiln_cycles::standalone::unsupported(&s, std::path::Path::new("."));
/// ```
pub fn unsupported(s: &Scene, base: &Path) -> Vec<String> {
    xml::unsupported(&s.lower_mat_overrides(), base)
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1e5).round() / 100.0
}

/// Render `frames` of `s` at `spp` samples into `out/frame_%04d.png`.
pub fn render(
    s: &Scene,
    base: &Path,
    frames: &[i32],
    spp: u32,
    out: &Path,
    cfg: &CyclesCfg,
) -> Result<Vec<Frame>, String> {
    // Cycles XML binds materials per mesh: per-object overrides become mesh copies
    let lowered = s.lower_mat_overrides();
    let s: &Scene = &lowered;
    if !cfg.binary.is_file() {
        return Err(format!(
            "standalone Cycles not found at {} (set KILN_CYCLES)",
            cfg.binary.display()
        ));
    }
    let un = unsupported(s, base);
    if !un.is_empty() {
        return Err(format!(
            "standalone Cycles cannot render: {}",
            un.join(", ")
        ));
    }
    let r = &s.render;
    let view = View::new(&r.view, &r.look, r.exposure, r.gamma, &cfg.ocio)?;
    let dir = cfg.work.join(&s.name);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let mut ex = Exporter::new(s, base, &cfg.work, &dir)?;
    let mut res = Vec::new();
    for &f in frames {
        let t = Instant::now();
        let fr = ex.frame(f)?;
        let xml = dir.join(format!("frame_{f:04}.xml"));
        std::fs::write(&xml, &fr.xml).map_err(|e| e.to_string())?;
        let xml_ms = ms(t);
        let exr = dir.join(format!("frame_{f:04}.exr"));
        let log = dir.join(format!("frame_{f:04}.log"));
        let _ = std::fs::remove_file(&exr);
        let t = Instant::now();
        let o = Command::new(&cfg.binary)
            .env("OCIO", &cfg.ocio)
            .args(["--device", "OPTIX", "--background", "--samples"])
            .arg(spp.to_string())
            .arg("--width")
            .arg(fr.width.to_string())
            .arg("--height")
            .arg(fr.height.to_string())
            .args(["--log-level", "info", "--output"])
            .arg(&exr)
            .arg(&xml)
            .output()
            .map_err(|e| format!("{}: {e}", cfg.binary.display()))?;
        let ms_r = ms(t);
        let mut txt = String::from_utf8_lossy(&o.stdout).into_owned();
        txt.push_str(&String::from_utf8_lossy(&o.stderr));
        let _ = std::fs::write(&log, &txt);
        if !o.status.success() || !exr.is_file() {
            let tail: Vec<&str> = txt.lines().rev().take(6).collect();
            return Err(format!(
                "cycles frame {f} failed ({}): {}",
                o.status,
                tail.join(" | ")
            ));
        }
        if !txt.contains("OptiX") && !txt.contains("OPTIX") {
            return Err(format!(
                "frame {f}: no OptiX device in the Cycles log (refusing a CPU render); see {}",
                log.display()
            ));
        }
        let mut errors: Vec<String> = Vec::new();
        for l in txt.lines().filter(|l| l.contains("ERROR")) {
            let e = l.split("ERROR:").nth(1).unwrap_or(l).trim().to_string();
            if errors.len() < 5 && !errors.contains(&e) {
                errors.push(e);
            }
        }
        let t = Instant::now();
        let mut im = read_exr(&exr)?;
        if let Some(b) = &r.bloom {
            im = bloom(&im, b);
        }
        let png = out.join(format!("frame_{f:04}.png"));
        write_png(&png, im.w, im.h, &view.to_rgb8(&im))?;
        res.push(Frame {
            frame: f,
            png,
            exr,
            ms: ms_r,
            xml_ms,
            post_ms: ms(t),
            triangles: fr.triangles,
            errors,
        });
    }
    Ok(res)
}

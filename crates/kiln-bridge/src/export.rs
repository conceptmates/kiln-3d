//! `.blend` -> `.kiln` (`kiln blender import`): Blender exports the scene (`py/kiln_export.py`: stock glTF
//! export, extras.json, card-alpha and back-face-cull patches), then kiln-io imports it. Every item that
//! does not reach Kiln is returned with why, from both halves.
use crate::session::{default_work, find_blender};
use crate::BridgeError;
use kiln_io::import::{Dropped, ImportOpts};
use kiln_ir::Scene;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

const EXPORT_PY: &str = include_str!("../py/kiln_export.py");

/// A finished `.blend` import.
#[derive(Clone, Debug)]
pub struct BlendImport {
    pub scene: Scene,
    /// Written files: the `.kiln`, the GLB it references, and the extras it was imported with.
    pub kiln: PathBuf,
    pub glb: PathBuf,
    pub extras: PathBuf,
    /// What did not reach Kiln (Blender-side and kiln-io), sorted by what.
    pub dropped: Vec<Dropped>,
    /// What the exporter converted (card materials, back-face culling).
    pub notes: Vec<String>,
    /// Blender process wall time, of which the glTF export; kiln-io import; ms.
    pub blender_ms: f64,
    pub export_ms: f64,
    pub import_ms: f64,
}

/// Sibling file of `out` with another extension (`scene.kiln` -> `scene.glb`).
fn sibling(out: &Path, ext: &str) -> PathBuf {
    let stem = out
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "scene".into());
    out.with_file_name(format!("{stem}.{ext}"))
}

fn io(p: &Path) -> impl Fn(std::io::Error) -> BridgeError + '_ {
    move |e| BridgeError::Io {
        msg: format!("{}: {e}", p.display()),
    }
}

/// The export script, written once per content under the bridge work dir.
fn install_script() -> Result<PathBuf, BridgeError> {
    let h = kiln_cycles::imgcache::fnv(EXPORT_PY.as_bytes());
    let dir = default_work().join(format!("py-export-{h:08x}"));
    let p = dir.join("kiln_export.py");
    if !p.is_file() {
        std::fs::create_dir_all(&dir).map_err(io(&dir))?;
        kiln_cycles::imgcache::write_atomic(&p, EXPORT_PY.as_bytes())
            .map_err(|msg| BridgeError::Io { msg })?;
    }
    Ok(p)
}

/// Import `blend` (at `frame`, else its current frame) as the `.kiln` file `out`; `out.glb` and
/// `out.extras.json` are written next to it.
///
/// ```no_run
/// let r = kiln_bridge::export::import_blend("shot.blend".as_ref(), "shot.kiln".as_ref(), None, None).unwrap();
/// for d in &r.dropped { println!("{}: {}", d.what, d.why); }
/// ```
pub fn import_blend(
    blend: &Path,
    out: &Path,
    frame: Option<i32>,
    blender: Option<&Path>,
) -> Result<BlendImport, BridgeError> {
    let bl = find_blender(blender)?;
    let script = install_script()?;
    if let Some(d) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d).map_err(io(d))?;
    }
    let abs = |p: PathBuf| std::path::absolute(&p).unwrap_or(p);
    let glb = abs(sibling(out, "glb"));
    let extras = abs(sibling(out, "extras.json"));
    let t0 = Instant::now();
    let o = Command::new(&bl)
        .arg("-b")
        .arg(blend)
        .args(["--python-exit-code", "1", "--python"])
        .arg(&script)
        .arg("--")
        .arg(&glb)
        .arg(&extras)
        .arg(frame.map(|f| f.to_string()).unwrap_or_default())
        .output()
        .map_err(io(&bl))?;
    let blender_ms = t0.elapsed().as_secs_f64() * 1e3;
    let text = String::from_utf8_lossy(&o.stdout);
    let rep = text.lines().find_map(|l| l.strip_prefix("KILNEXPORT "));
    let Some(rep) = rep.filter(|_| o.status.success()) else {
        let err = String::from_utf8_lossy(&o.stderr);
        let tail = text.lines().chain(err.lines()).rev().take(12);
        return Err(BridgeError::Blender {
            op: "import".into(),
            msg: format!("{}: export failed", blend.display()),
            trace: tail.collect::<Vec<_>>().join("\n"),
        });
    };
    let rep: Value = serde_json::from_str(rep).map_err(|e| BridgeError::Io {
        msg: format!("export report: {e}"),
    })?;
    let ex_text = std::fs::read_to_string(&extras).map_err(io(&extras))?;
    let ex: Value = serde_json::from_str(&ex_text).map_err(|e| BridgeError::Io {
        msg: format!("{}: {e}", extras.display()),
    })?;
    let t1 = Instant::now();
    let base = glb.parent().map(Path::to_path_buf);
    let opts = ImportOpts {
        asset_ref: glb
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        extras: Some(ex),
        base,
        name: blend.file_stem().map(|s| s.to_string_lossy().into_owned()),
    };
    let r = kiln_io::import::import_gltf(&glb, &opts).map_err(|e| BridgeError::Compile {
        msg: format!("{}: {e}", glb.display()),
    })?;
    let import_ms = t1.elapsed().as_secs_f64() * 1e3;
    let text = kiln_lang::print(&r.scene);
    std::fs::write(out, &text).map_err(io(out))?;
    let strs = |k: &str| -> Vec<String> {
        rep[k]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect()
    };
    let mut dropped = r.reasons();
    dropped.extend(strs("drops").iter().map(|d| kiln_io::import::reason(d)));
    dropped.sort_by(|a, b| a.what.cmp(&b.what));
    dropped.dedup();
    Ok(BlendImport {
        scene: r.scene,
        kiln: out.to_path_buf(),
        glb,
        extras,
        dropped,
        notes: strs("notes"),
        blender_ms,
        export_ms: rep["export_ms"].as_f64().unwrap_or(0.0),
        import_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn siblings() {
        let o = Path::new("out/shot.kiln");
        assert_eq!(sibling(o, "glb"), Path::new("out/shot.glb"));
        assert_eq!(sibling(o, "extras.json"), Path::new("out/shot.extras.json"));
    }

    #[test]
    fn script_reports_on_one_line() {
        assert!(EXPORT_PY.contains("print('KILNEXPORT '"));
        assert!(EXPORT_PY.starts_with("# SPDX-License-Identifier: GPL-3.0-or-later"));
    }
}

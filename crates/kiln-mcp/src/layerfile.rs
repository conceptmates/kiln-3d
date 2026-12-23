//! `render layers=depth,object`: the picture taken apart, as passes in one multilayer EXR per frame and, with
//! `layers_as=png`, as pictures to look at. The same layers are sources in `comp` lines:
//!
//! ```text
//! comp far map_range in=depth from_min=5 from_max=40
//! comp fog mix in=render b=0.6,0.7,0.8,1 fac=far
//! comp up exposure in=render ev=1
//! comp out mix in=fog b=up fac=mask:Hero
//! ```
use crate::out::ToolError;
use std::path::{Path, PathBuf};
#[cfg(feature = "render")]
pub use write::{save, want};

/// `help` topic `layers`.
pub const HELP: &str = "layers: `render layers=all` (or a list: depth, normal, color, glow, sky, light, shadow, object, material) writes <out>.exr beside the picture, one multilayer file per frame with the pass names Blender and Nuke read: ViewLayer.Combined (the picture before comp lines, exposure and view transform; always in), Depth (metres along the view axis, not the distance; 1e10 = nothing), Normal (world), Color (surfaces without light), Emission (glow), Environment (sky: world and fog), Light, Shadow (1 = none; lamps only) and Cryptomatte masks by name (CryptoObject, CryptoAsset = by topmost parent, CryptoMaterial). Combined = max(Color, 0.02) x Light + Emission + Environment. layers_as=png: a folder <out>_layers/ of PNGs instead, with mask_<object>.png; layers_as=exr,png: both. out=x.exr alone means layers=all. mode=blender: Blender's own passes in the same names, Color is there `Diffuse Color` (metals black); motion only there.
In `comp` lines depth, normal, color, glow, sky, shadow, mask:<object> (with its children) and mat:<material> work like `render`: `comp far map_range in=depth from_min=5 from_max=40` then `comp fog mix in=render b=0.6,0.7,0.8,1 fac=far`; `comp up exposure in=render ev=1` then `comp out mix in=render b=up fac=mask:Chair` lifts only the chair.
Depth, normal and masks are sharp: no motion blur or depth of field. Light painted by a shader graph's emit counts as Light, not Emission.";

/// Every layer a file can have; `picture` is always in.
const ALL: [&str; 9] = ["depth", "normal", "color", "glow", "sky", "light", "shadow", "object", "material"];

/// What `layers=` and `layers_as=` ask for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    /// Names as kiln-render has them, `picture` first.
    pub names: Vec<String>,
    pub exr: bool,
    pub png: bool,
}

/// Is this the name of a file of layers?
pub fn is(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exr"))
}

impl Ask {
    /// Read `layers=`, `layers_as=` and an `out=` that is an EXR file.
    ///
    /// ```
    /// use kiln_mcp::layerfile::Ask;
    /// let a = Ask::parse(Some("colour, depth"), None, None).unwrap().unwrap();
    /// assert_eq!((a.names, a.exr, a.png), (vec!["picture".to_string(), "color".into(), "depth".into()], true, false));
    /// assert_eq!(Ask::parse(None, None, Some("a.exr")).unwrap().unwrap().names.len(), 10);
    /// assert_eq!(Ask::parse(None, None, Some("a.png")).unwrap(), None);
    /// assert!(Ask::parse(Some("depht"), None, None).is_err());
    /// ```
    pub fn parse(layers: Option<&str>, kind: Option<&str>, out: Option<&str>) -> Result<Option<Ask>, ToolError> {
        let file = out.is_some_and(|o| is(o.as_ref()));
        if layers.is_none() && kind.is_none() && !file {
            return Ok(None);
        }
        let mut names = vec!["picture".to_string()];
        for n in layers.unwrap_or("all").split(',').map(str::trim).filter(|n| !n.is_empty()) {
            let n = n.to_lowercase();
            let more = match n.as_str() {
                "all" => ALL.to_vec(),
                "colour" => vec!["color"],
                "masks" => vec!["object", "material"],
                k if k == "picture" || k == "motion" || ALL.contains(&k) => vec![k],
                _ => return Err(ToolError::new("E_ARG", format!("layers={n}: no such layer"), format!("layers: all, or of {}", ALL.join(", ")))),
            };
            for m in more {
                if !names.iter().any(|x| x == m) {
                    names.push(m.to_string());
                }
            }
        }
        let (mut exr, mut png) = (file || kind.is_none(), false);
        for k in kind.unwrap_or_default().split(',').map(str::trim).filter(|k| !k.is_empty()) {
            match k {
                "exr" => exr = true,
                "png" => png = true,
                _ => return Err(ToolError::new("E_ARG", format!("layers_as={k}"), "layers_as: exr, png or exr,png")),
            }
        }
        Ok(Some(Ask { names, exr, png }))
    }
}

/// `; layers a.exr`, relative to `dir`.
///
/// ```
/// let d = std::path::PathBuf::from("/w");
/// assert_eq!(kiln_mcp::layerfile::txt(&d, &[d.join("r/a.exr")]), "; layers r/a.exr");
/// assert_eq!(kiln_mcp::layerfile::txt(&d, &[]), "");
/// ```
pub fn txt(dir: &Path, files: &[PathBuf]) -> String {
    let rel = |p: &PathBuf| p.strip_prefix(dir).unwrap_or(p).to_string_lossy().to_string();
    match files {
        [] => String::new(),
        [a] => format!("; layers {}", rel(a)),
        [a, b] => format!("; layers {} {}", rel(a), rel(b)),
        [a, .., b] => format!("; layers {} .. {} ({})", rel(a), rel(b), files.len()),
    }
}

#[cfg(feature = "render")]
mod write {
    use super::*;
    use crate::backend::{png_bytes, write_file, BackendError};
    use kiln_io::convert::files::layers::{exr, view, Px};
    use kiln_oracle::Image;
    use kiln_render::{LayerPx, Session};

    /// Mask pictures a folder gets at most (the EXR file has every object).
    const MASKS: usize = 32;

    fn err(e: impl ToString) -> BackendError {
        BackendError::new("E_LAYERS", e.to_string(), "help topic: layers")
    }

    /// Ask for the layers of the next pictures, or for none.
    pub fn want(s: &mut Session, ask: Option<&Ask>) -> Result<(), BackendError> {
        if ask.is_some_and(|a| a.names.iter().any(|n| n == "motion")) {
            return Err(BackendError::new("E_LAYERS", "Kiln's own renderers have no motion layer yet", "leave motion out, or mode=blender"));
        }
        s.set_layers(ask.map_or(&[][..], |a| &a.names)).map_err(err)
    }

    /// Write the layers of the last picture beside `out`.
    pub fn save(s: &Session, [w, h]: [u32; 2], out: &Path, ask: &Ask) -> Result<Vec<PathBuf>, BackendError> {
        let all: Vec<(&str, Px)> = s
            .layers()
            .iter()
            .filter(|l| ask.names.contains(&l.name) || l.name == "group")
            .map(|l| {
                let p = match &l.px {
                    LayerPx::Color(p) => Px::Color(p),
                    LayerPx::Value(p) => Px::Value(p),
                    LayerPx::Cover(c) => Px::Cover(&c.names, &c.px),
                };
                (l.name.as_str(), p)
            })
            .collect();
        let mut files = vec![];
        if ask.exr {
            let p = out.with_extension("exr");
            write_file(&p, &exr(w, h, &all).map_err(err)?)?;
            files.push(p);
        }
        if ask.png {
            let dir = out.with_file_name(format!("{}_layers", out.file_stem().unwrap_or_default().to_string_lossy()));
            std::fs::create_dir_all(&dir).map_err(|e| crate::backend::io_err(&dir, e))?;
            let png = |name: &str, rgba: Vec<u8>| {
                let name: String = name.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
                write_file(&dir.join(format!("{name}.png")), &png_bytes(&Image { w, h, rgba }))
            };
            for (n, p) in &all {
                png(n, view(n, *p))?;
            }
            for l in s.layers().iter().filter(|l| l.name == "group") {
                let LayerPx::Cover(c) = &l.px else { continue };
                let mut seen = vec![0u64; c.names.len() + 1];
                c.px.iter().flatten().for_each(|r| seen[r[0] as usize] += u64::from(r[1]));
                // the largest in the picture first
                let mut most: Vec<usize> = (1..seen.len()).filter(|k| seen[*k] > 0).collect();
                most.sort_by_key(|k| std::cmp::Reverse(seen[*k]));
                for k in most.into_iter().take(MASKS) {
                    let name = &c.names[k - 1];
                    png(&format!("mask_{name}"), view("mask", Px::Value(&c.share(|n| n == name))))?;
                }
            }
            files.push(dir);
        }
        Ok(files)
    }
}

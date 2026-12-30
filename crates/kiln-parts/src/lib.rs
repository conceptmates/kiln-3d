//! # kiln-parts
//!
//! Kiln's standard parts library: 9 primitives and 28 parametric parts (table, chair, mug, sofa, ...)
//! built with the vendored Sculta kernel (`vendor/sculta`), so agents can assemble scenes with no Blender and
//! no hand-written geometry.
//!
//! * Conventions: metres, Z-up, front faces -Y, origin at the bottom centre (parts sit on z=0).
//! * Output: GLB (Y-up glTF) with normals and `TEXCOORD_0`, one primitive per used material slot, at a
//!   content-addressed path `<project>/assets/parts/<part>-<hash>.glb`; the same params reuse the file.
//! * Deterministic: the same params give the same bytes.
//! * [`add_part`] adds an object referencing the GLB to a kiln-ir scene as one transaction.
//!
//! ```
//! let made = kiln_parts::make("table", &[("w".into(), "1.2".into())]).unwrap();
//! let bb = made.mesh.aabb();
//! assert!((bb.max.x - bb.min.x - 1.2).abs() < 1e-3);
//! assert_eq!(made.slots, vec!["top", "legs"]);
//! assert!(made.glb().unwrap().starts_with(b"glTF"));
//! ```
pub mod bark;
pub mod build;
pub mod catalog;
pub mod cli;
mod feather;
mod forest;
mod gobo;
pub mod params;
mod eye;
mod open;
mod plant;
pub mod rigs;
pub mod scene;
mod sprig;
#[cfg(test)]
mod version;
mod step;

pub use build::{Slot, Uv};
pub use catalog::{catalog, find, Kind, PartDef};
pub use params::{ParamSpec, Params, Ty, Val};
pub use scene::{add_part, cover, AddOpts, Added};

use sculta_core::{MeshInvariants, PolyMesh};
use std::path::{Path, PathBuf};

/// The compact agent-facing catalog (`kiln-parts list`): one line per part, `name: what | params`,
/// then one line naming the metarigs ([`rigs`]). The card of a lamp (`gobo`) is not in it: `light .. pattern=` makes it. Budget: about 660 o200k tokens with the room parts, feathers and plants
/// (only `inspect what=parts` returns it, not tools/list).
///
/// ```
/// let t = kiln_parts::list_text();
/// assert_eq!(t.lines().count(), 1 + kiln_parts::catalog().len());
/// assert!(t.len() <= 2420, "catalog listing grew: {} chars", t.len());
/// ```
pub fn list_text() -> String {
    let mut s =
        String::from("# metres, Z-up, front -Y, on z=0. name: what | params (describe <name>)\n");
    for d in catalog().iter().filter(|d| d.name != "gobo") {
        let keys: Vec<&str> = d.params.iter().map(|p| p.key).collect();
        if d.desc == d.name {
            s.push_str(&format!("{} | {}\n", d.name, keys.join(" ")));
        } else {
            s.push_str(&format!("{}: {} | {}\n", d.name, d.desc, keys.join(" ")));
        }
    }
    let rigs: Vec<&str> = rigs::RIGS.iter().map(|r| r.name).collect();
    s.push_str(&format!("rigs (landmarks to fit): {}\n", rigs.join(" ")));
    s
}

/// Generator version: part of the name of every file that is kept (shapes, bark, leaves), so a change never uses a stale one.
/// `cargo test -p kiln-parts` asks for a new one when a shape or a picture changes.
pub const GEN_VERSION: &str = "kiln-parts/9 sculta/b7079ac7+k03";

/// Where part GLBs live, relative to the project (scene) directory.
pub const PARTS_DIR: &str = "assets/parts";

/// Structured error: a stable `code`, a message and a hint for the next step.
#[derive(Clone, Debug, PartialEq)]
pub struct PartError {
    pub code: &'static str,
    pub msg: String,
    pub hint: String,
}

impl PartError {
    /// New error.
    ///
    /// ```
    /// let e = kiln_parts::PartError::new("io", "disk full", "free space");
    /// assert_eq!(e.to_string(), "io: disk full (hint: free space)");
    /// ```
    pub fn new(code: &'static str, msg: impl Into<String>, hint: impl Into<String>) -> PartError {
        PartError {
            code,
            msg: msg.into(),
            hint: hint.into(),
        }
    }
}

impl std::fmt::Display for PartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.hint.is_empty() {
            write!(f, "{}: {}", self.code, self.msg)
        } else {
            write!(f, "{}: {} (hint: {})", self.code, self.msg, self.hint)
        }
    }
}

impl std::error::Error for PartError {}

/// A built part.
pub struct Made {
    pub def: &'static PartDef,
    pub params: Params,
    /// Z-up mesh in metres, one material per used slot.
    pub mesh: PolyMesh,
    /// Used slot names, in GLB primitive order.
    pub slots: Vec<&'static str>,
    /// Non-fatal notes (e.g. a union that fell back to separate shells).
    pub warnings: Vec<String>,
    /// How each vertex of a plant hangs on it (see [`build::Sway`]); empty for all other parts.
    pub sway: Vec<build::Sway>,
}

/// Canonical instance key: `table?d=0.6&h=0.75&...` (every param, sorted). Also the proposed
/// `part:<key>` mesh-source scheme.
///
/// ```
/// let def = kiln_parts::find("cube").unwrap();
/// let p = kiln_parts::params::defaults(def.params);
/// assert_eq!(kiln_parts::part_key(def, &p), "cube?bevel=0&bseg=3&d=1&h=1&w=1");
/// ```
pub fn part_key(def: &PartDef, p: &Params) -> String {
    format!("{}?{}", def.name, p.canonical())
}

/// Content hash of an instance: FNV-1a 64 of [`GEN_VERSION`] + key, 16 hex digits.
///
/// ```
/// let def = kiln_parts::find("cube").unwrap();
/// let p = kiln_parts::params::defaults(def.params);
/// assert_eq!(kiln_parts::part_hash(def, &p).len(), 16);
/// ```
pub fn part_hash(def: &PartDef, p: &Params) -> String {
    params::fnv1a_hex(&format!("{GEN_VERSION}\n{}", part_key(def, p)))
}

/// GLB file path relative to the project: `assets/parts/<part>-<hash>.glb`.
///
/// ```
/// let def = kiln_parts::find("mug").unwrap();
/// let p = kiln_parts::params::defaults(def.params);
/// assert!(kiln_parts::part_rel_path(def, &p).starts_with("assets/parts/mug-"));
/// ```
pub fn part_rel_path(def: &PartDef, p: &Params) -> String {
    format!("{PARTS_DIR}/{}-{}.glb", def.name, part_hash(def, p))
}

/// Build a part from `k=v` pairs (unknown keys / bad values are errors).
///
/// ```
/// let m = kiln_parts::make("mug", &[]).unwrap();
/// assert_eq!(m.def.name, "mug");
/// ```
pub fn make(name: &str, kv: &[(String, String)]) -> Result<Made, PartError> {
    let def = find(name)?;
    let p = params::resolve(def.name, def.params, kv)?;
    make_with(def, p)
}

/// Build a part from resolved params.
///
/// ```
/// let def = kiln_parts::find("sphere").unwrap();
/// let m = kiln_parts::make_with(def, kiln_parts::params::defaults(def.params)).unwrap();
/// assert!(m.mesh.faces.len() > 100);
/// ```
pub fn make_with(def: &'static PartDef, p: Params) -> Result<Made, PartError> {
    let mut b = build::B::new(def.slots);
    (def.build)(&p, &mut b).map_err(|e| {
        PartError::new(
            "geometry",
            format!("{}: {e}", def.name),
            format!("check params with `kiln-parts describe {}`", def.name),
        )
    })?;
    let f = b
        .finish(def.slots, def.smooth)
        .map_err(|e| PartError::new("geometry", format!("{}: {e}", def.name), ""))?;
    Ok(Made {
        def,
        params: p,
        mesh: f.mesh,
        slots: f.slots,
        warnings: f.warnings,
        sway: f.sway,
    })
}

impl Made {
    /// Instance key (see [`part_key`]).
    ///
    /// ```
    /// assert!(kiln_parts::make("plane", &[]).unwrap().key().starts_with("plane?"));
    /// ```
    pub fn key(&self) -> String {
        part_key(self.def, &self.params)
    }

    /// Content hash (see [`part_hash`]).
    ///
    /// ```
    /// assert_eq!(kiln_parts::make("plane", &[]).unwrap().hash().len(), 16);
    /// ```
    pub fn hash(&self) -> String {
        part_hash(self.def, &self.params)
    }

    /// Relative GLB path (see [`part_rel_path`]).
    ///
    /// ```
    /// assert!(kiln_parts::make("plane", &[]).unwrap().rel_path().ends_with(".glb"));
    /// ```
    pub fn rel_path(&self) -> String {
        part_rel_path(self.def, &self.params)
    }

    /// GLB bytes (glTF Y-up, metres, normals + TEXCOORD_0, one primitive per slot).
    ///
    /// ```
    /// let g = kiln_parts::make("cube", &[]).unwrap().glb().unwrap();
    /// assert_eq!(&g[..4], b"glTF");
    /// ```
    pub fn glb(&self) -> Result<Vec<u8>, PartError> {
        let e = |e: String| PartError::new("export", e, "");
        let glb = sculta_core::export::write_glb_bytes(&self.mesh, true).map_err(e)?;
        if self.sway.is_empty() {
            return Ok(glb);
        }
        build::add_sway(&glb, &sculta_core::export::glb_sources(&self.mesh), &self.sway).map_err(e)
    }

    /// Sculta's topology and geometry invariants (watertight, manifold, volume, bbox, ...).
    ///
    /// ```
    /// assert!(kiln_parts::make("cube", &[]).unwrap().invariants().is_valid_solid());
    /// ```
    pub fn invariants(&self) -> MeshInvariants {
        MeshInvariants::compute(&self.mesh)
    }
}

/// A GLB on disk for a part instance.
#[derive(Clone, Debug, PartialEq)]
pub struct Ensured {
    /// Path relative to the project, `/`-separated.
    pub rel: String,
    pub path: PathBuf,
    /// Slot names in primitive order (read back from the GLB when cached).
    pub slots: Vec<String>,
    /// The file already existed (no geometry was built).
    pub cached: bool,
    pub bytes: u64,
}

/// Make sure `<project>/assets/parts/<part>-<hash>.glb` exists; build and write it (atomically) if not.
///
/// ```
/// let dir = std::env::temp_dir().join(format!("kp-doc-{}", std::process::id()));
/// let def = kiln_parts::find("cube").unwrap();
/// let p = kiln_parts::params::defaults(def.params);
/// let a = kiln_parts::ensure_glb(&dir, def, &p).unwrap();
/// let b = kiln_parts::ensure_glb(&dir, def, &p).unwrap();
/// assert!(!a.cached && b.cached && a.slots == b.slots);
/// std::fs::remove_dir_all(&dir).ok();
/// ```
pub fn ensure_glb(project: &Path, def: &'static PartDef, p: &Params) -> Result<Ensured, PartError> {
    let rel = part_rel_path(def, p);
    let path = project.join(&rel);
    if let Ok(md) = std::fs::metadata(&path) {
        if md.len() > 0 {
            let slots = glb_slots(&path)?;
            return Ok(Ensured {
                rel,
                path,
                slots,
                cached: true,
                bytes: md.len(),
            });
        }
    }
    let made = make_with(def, p.clone())?;
    let bytes = made.glb()?;
    write_atomic(&path, &bytes)?;
    Ok(Ensured {
        rel,
        path,
        slots: made.slots.iter().map(|s| s.to_string()).collect(),
        cached: false,
        bytes: bytes.len() as u64,
    })
}

/// Write a file through a temp name + rename so readers never see a partial GLB.
///
/// ```
/// let p = std::env::temp_dir().join(format!("kp-atomic-{}.bin", std::process::id()));
/// kiln_parts::write_atomic(&p, b"x").unwrap();
/// assert_eq!(std::fs::read(&p).unwrap(), b"x");
/// std::fs::remove_file(&p).ok();
/// ```
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), PartError> {
    let io = |e: std::io::Error| {
        PartError::new(
            "io",
            format!("{}: {e}", path.display()),
            "check the directory is writable",
        )
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(io)?;
    std::fs::rename(&tmp, path).map_err(io)
}

/// Slot (material) names of a part GLB, in primitive order of its first mesh.
///
/// ```no_run
/// let s = kiln_parts::glb_slots(std::path::Path::new("assets/parts/table-0123.glb")).unwrap();
/// assert_eq!(s, vec!["top", "legs"]);
/// ```
pub fn glb_slots(path: &Path) -> Result<Vec<String>, PartError> {
    let doc = kiln_io::glb::read_doc(path)
        .map_err(|e| PartError::new("io", e.to_string(), "delete the file to rebuild it"))?;
    let mesh = doc
        .meshes()
        .next()
        .ok_or_else(|| PartError::new("io", format!("{}: no mesh", path.display()), ""))?;
    Ok(mesh
        .primitives()
        .map(|p| p.material().name().unwrap_or("body").to_string())
        .collect())
}

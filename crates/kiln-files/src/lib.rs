//! # kiln-files
//!
//! Files from other programs. [`read`] turns an OBJ, STL, PLY, FBX, BVH, SPZ or DNA file into a [`Model`], and [`Model::glb`]
//! writes that as one `.glb` with everything in it. Kiln then imports the `.glb`, so materials, bones, shape keys and
//! clips of an FBX take the same way as those of a glTF. [`write()`] is the other direction: OBJ, STL and PLY.
//!
//! OBJ, STL, PLY and BVH are read by plain Rust here, FBX by [ufbx](https://github.com/ufbx/ufbx). A broken file is an
//! [`Error`] with the place in the file, and counts in a file are checked against its size before memory is taken.
//!
//! ```
//! let m = kiln_files::parse("obj", b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n", &Default::default()).unwrap();
//! assert_eq!(m.triangles(), 1);
//! assert!(m.glb().starts_with(b"glTF"));
//! ```
pub mod bvh;
pub mod cube;
pub mod dna;
pub mod face;
pub mod vdb;
mod fbx;
pub mod layers;
mod mesh;
pub mod model;
mod obj;
mod ply;
pub mod retarget;
pub mod splat;
mod stl;
pub mod tex;
mod write;

pub use model::*;
pub use write::write;

use std::path::{Path, PathBuf};

/// Why a file was not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

pub(crate) fn err<T>(m: impl Into<String>) -> Result<T, Error> {
    Err(Error(m.into()))
}

/// Which axis of the file points up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Up {
    Y,
    Z,
}

/// How to read a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Opts {
    /// Metres per unit of the file (default: what the file says, else the habit of its format).
    pub scale: Option<f64>,
    /// Up axis (default: OBJ and BVH `y`, STL and PLY `z`; FBX files say it themselves).
    pub up: Option<Up>,
    /// Folder of the file, where its material library and textures are looked for.
    pub dir: PathBuf,
    /// Name for a mesh without one.
    pub name: String,
    /// DNA: the expression of the face, or several after their frames ([`face`]). Empty: at rest.
    pub face: String,
    /// DNA: the bones and all shape keys too, not the meshes alone.
    pub bones: bool,
    /// Frames per second of the scene the file goes into, for the frames in `face` (30).
    pub fps: Option<f32>,
}

/// Larger files are refused.
pub const MAX_BYTES: u64 = 2 << 30;
/// More triangles are refused.
pub const MAX_TRIS: usize = 40_000_000;

/// Extensions [`read`] takes (lower case).
pub const READS: [&str; 7] = ["obj", "stl", "ply", "fbx", "bvh", "spz", "dna"];

/// The lower-case extension when [`read`] takes the file.
///
/// ```
/// assert_eq!(kiln_files::kind(std::path::Path::new("a/Chair.OBJ")), Some("obj"));
/// assert_eq!(kiln_files::kind(std::path::Path::new("a.glb")), None);
/// ```
pub fn kind(p: &Path) -> Option<&'static str> {
    let e = p.extension()?.to_str()?.to_ascii_lowercase();
    READS.into_iter().find(|k| *k == e)
}

/// Read a file by its extension.
pub fn read(p: &Path, o: &Opts) -> Result<Model, Error> {
    let k = kind(p).ok_or_else(|| Error(format!("not one of {}", READS.join(", "))))?;
    let n = std::fs::metadata(p).map_err(|e| Error(e.to_string()))?.len();
    if n > MAX_BYTES {
        return err(format!(
            "{:.1} GB is more than the {} GB Kiln reads; reduce the mesh first",
            n as f64 / 1e9,
            MAX_BYTES >> 30
        ));
    }
    let b = std::fs::read(p).map_err(|e| Error(e.to_string()))?;
    let mut o = o.clone();
    if o.name.is_empty() {
        o.name = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    }
    if o.dir.as_os_str().is_empty() {
        o.dir = p.parent().unwrap_or(Path::new(".")).to_path_buf();
    }
    parse(k, &b, &o)
}

/// Read the bytes of a file of `kind` (`obj`, `stl`, `ply`, `fbx`, `bvh`, `spz`, `dna`).
pub fn parse(kind: &str, b: &[u8], o: &Opts) -> Result<Model, Error> {
    if o.scale.is_some_and(|s| !(s.is_finite() && s > 0.0)) {
        return err("scale must be a number above 0");
    }
    let m = match kind {
        "obj" => obj::read(b, o),
        "stl" => stl::read(b, o),
        "ply" => ply::read(b, o),
        "fbx" => fbx::read(b, o),
        "bvh" => bvh::read(b, o),
        "spz" => splat::from_spz(b, o),
        "dna" => dna::read(b, o),
        k => err(format!("{k}: not one of {}", READS.join(", "))),
    }?;
    if m.triangles() > MAX_TRIS {
        return err(format!("{} triangles are more than the {MAX_TRIS} Kiln takes", m.triangles()));
    }
    Ok(m)
}

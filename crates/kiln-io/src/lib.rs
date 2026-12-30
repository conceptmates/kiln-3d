#![recursion_limit = "512"]
//! Kiln scene I/O.
//!
//! * [`import::import_gltf`]: glTF/GLB (+ Phase 0 `extras.json`) -> [`kiln_ir::Scene`]. Reads only the
//!   JSON chunk; mesh/skin/animation data stays in the file as asset references.
//! * [`load`]: resolve those references into IR-space arrays (meshes, tracks, inverse binds).
//! * [`export::export_glb`]: IR -> GLB + `extras.json` for the Blender bridge (`port/bridge/rebuild.py`).
//! * [`sequence`]: Phase 0 `sequence.json` <-> a scene whose shots reference other scenes.
//! * [`prim`]: procedural primitive meshes.
//!
//! Units: metres, radians, linear colour, Z-up (Blender). glTF is Y-up: converted here, nowhere else.
#[cfg(target_os = "macos")]
pub mod alloc;
pub mod backdrop;
pub mod bounds;
pub mod code;
pub mod conv;
pub mod convert;
pub mod export;
pub mod extras;
pub mod film;
pub mod fit;
pub mod geo;
pub mod gloss;
pub mod glb;
pub mod import;
pub mod keep;
pub mod load;
mod flap;
mod gait;
mod swing;
pub mod moves;
pub mod focus;
pub mod game;
pub mod gas;
pub mod liquid;
pub mod relief;
pub mod rig;
pub mod shots;
pub mod stage;
pub mod times;
pub mod views;
mod bake;
mod flat;
mod leaves;
mod paint;
mod three;
pub mod phys;
/// Baked particle systems (`Exported::clouds`).
pub use kiln_phys::cloud;
pub mod prim;
pub mod sequence;
pub mod carve;
pub mod clouds;
mod air;
pub mod daylight;
pub mod far;
pub mod pano;
pub mod snap;
pub mod stand;
pub mod reel;
mod shade;
pub mod seen;
pub mod like;
pub mod deep;
pub mod sky;
pub mod smoke;
pub mod tex2d;
pub mod mask;
pub mod hair;
pub mod water;
mod worn;
pub mod webp;
pub mod photo;

/// I/O errors.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// File error: (path, message).
    Io(String, String),
    /// Malformed or unsupported glTF.
    Gltf(String),
    /// Malformed extras/sequence JSON.
    Json(String),
    /// Unresolvable asset reference.
    Ref(String),
    /// The physics of a scene cannot be simulated.
    Phys(String),
    /// A `code` block of the scene has a mistake.
    Code(String),
    /// A camera's shot has nothing to film.
    Shot(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Io(p, m) => write!(f, "{p}: {m}"),
            Error::Gltf(m) => write!(f, "glTF: {m}"),
            Error::Json(m) => write!(f, "json: {m}"),
            Error::Ref(m) => write!(f, "asset ref: {m}"),
            Error::Phys(m) | Error::Code(m) | Error::Shot(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}

/// Sun strength in Blender W/m² for an IR sun power in lux: the shortest decimal that maps back to the
/// same `f32` lux value (`lux = w_m2 * 683`).
///
/// ```
/// assert_eq!(kiln_io::sun_w_m2(4.0 * 683.0), 4.0);
/// assert_eq!(kiln_io::sun_w_m2(2.5 * 683.0), 2.5);
/// ```
pub fn sun_w_m2(lux: f32) -> f64 {
    let x = lux as f64 / kiln_ir::LUX_PER_W_M2 as f64;
    for d in 0..10 {
        let s = format!("{x:.d$}");
        if let Ok(v) = s.parse::<f32>() {
            if v * kiln_ir::LUX_PER_W_M2 == lux {
                return s.parse().unwrap();
            }
        }
    }
    (lux / kiln_ir::LUX_PER_W_M2) as f64
}

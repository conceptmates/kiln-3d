//! # kiln-geo
//!
//! Geometry Nodes for Kiln: a CPU, deterministic evaluator for the `geo` graphs objects carry in
//! kiln-ir. Primitives, Distribute Points on Faces, Random Value and the hashes behind them are
//! ported from Blender 5.3.1 (GPL-2.0-or-later, notices kept per file), so the same seed gives
//! the same points, ids and random values as Blender.
//!
//! - [`nodes`]: the node catalog (kinds, inputs, defaults, Blender idnames);
//! - [`eval::eval`]: graph -> [`geom::Geometry`];
//! - [`lower::lower`]: scene -> scene with every graph's result as plain IR (inline meshes, and
//!   instances as child objects sharing one mesh id);
//! - [`recipe`]: the one-line `scatter` / `array` / `grid` / `tube` forms.
pub mod eval;
pub mod field;
pub mod geom;
pub mod hash;
pub mod lower;
pub mod nodes;
pub mod polyfill;
pub mod prim;
pub mod recipe;

pub use eval::{eval, Env, GeoError};
pub use geom::Geometry;
pub use lower::{has_geo, lower, Stat};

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
//! - [`subsurf`]: Catmull-Clark subdivision surfaces (`subsurf=` on an object);
//! - [`uv`]: UVs for meshes without any, or other ones (`uv=` on an object);
//! - [`displace`]: heights that move the surface (`disp=` on an object), diced for the camera;
//! - [`relief`]: the same for the height picture of a material, where the camera is near;
//! - [`place`]: copies over a surface by spacing, slope, height, patches, clearances and camera;
//! - [`curves`]: the shapes made from curves of [`kiln_curves`], one line each;
//! - [`terrain`]: land shaped by water and falling stones, cut for the camera;
//! - [`recipe`]: the one-line `scatter` / `array` / `grid` / `tube` forms.
pub mod curves;
pub mod delaunay;
pub mod displace;
pub mod eval;
pub mod field;
pub mod geom;
pub mod hash;
pub mod lod;
pub mod lower;
pub mod more;
pub mod nodes;
pub mod place;
pub mod polyfill;
pub mod prim;
pub mod recipe;
pub mod quick;
pub mod relief;
pub mod subsurf;
mod store;
pub mod terrain;
pub mod uv;

pub use eval::{eval, Env, GeoError};
pub use geom::Geometry;
pub use kiln_curves;
pub use lower::{has_geo, lower, Source, Stat};
pub use store::tidy;

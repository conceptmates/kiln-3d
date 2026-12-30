//! # kiln-ir
//!
//! Kiln's scene IR: plain typed structs with serde (stable, diffable JSON), stable [`Id`]s and
//! unique names, [`Tx`] transactions that bump [`Scene::rev`] and emit typed [`ChangeSet`]s,
//! [`diff`] / [`History`] for `unchanged @rev N`, and [`Selector`]s.
//!
//! Units: metres, radians, linear colour, Z-up (Blender). Lights: W (sun: lux). No rendering or
//! Blender details live here: Blender-only data rides in `extras`.
//!
//! ```
//! use kiln_ir::*;
//! let mut s = Scene::new("demo");
//! let mut tx = s.begin();
//! let mut sun = Object::new(Id(0), "Sun");
//! sun.kind = ObjKind::Light(Light::new(LightKind::Sun));
//! let id = tx.add_object(sun).unwrap();
//! let cs = tx.commit().unwrap();
//! assert_eq!(cs.changes, vec![Change::Add(Kind::Object, id)]);
//! assert_eq!(select(&s, "type=light").unwrap(), vec![id]);
//! ```
pub mod camera;
pub mod code;
pub mod keys;
pub use code::Code;
pub mod moves;
pub mod expr;
pub mod math;
pub mod matgraph;
pub mod noise;
pub mod paint;
pub mod particles;
pub mod water;
pub mod phys;
mod scene;
mod select;
pub mod shot;
pub mod seq;
pub mod smoke;
pub mod liquid;
pub mod strands;
pub mod sun;
mod tx;
pub mod worn;

pub use matgraph::*;
pub use scene::*;
pub use select::{glob, select, Selector};
pub use tx::{diff, Change, ChangeSet, History, Issue, Tx};

//! # kiln-cycles
//!
//! Kiln IR -> standalone Cycles: material node graphs shared with the Blender bridge ([`graph`]),
//! asset image extraction ([`imgcache`]), animation evaluation ([`eval`]), Cycles XML ([`xml`]),
//! Blender's colour pipeline ([`color`]) and the standalone backend ([`standalone`]).
pub mod color;
pub mod eval;
pub mod graph;
pub mod matgraph;
pub mod imgcache;
pub mod standalone;
pub mod xml;

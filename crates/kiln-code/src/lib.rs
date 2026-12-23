//! Runs the `code` blocks of a `.kiln` file ([`kiln_ir::code`]): types them ([`check`]), compiles them to WebAssembly
//! ([`gen`]), runs them in wasmtime with no access to files, clock, network or processes ([`run`]) and writes the
//! result as plain scene data ([`lower()`]). Vertex code that is only arithmetic skips the sandbox ([`flat`]).
pub mod check;
pub mod flat;
mod gen;
mod lower;
mod make;
mod mesh;
pub mod run;
mod shape;
pub use lower::{forget, library, lower, Host, Stat};
pub use make::{Draw, Picture};
pub use run::{num_text, Compiled, Limits, Made, Val};

/// The language on one page, for agents: `inspect what=help sel=code`.
pub const CARD: &str = include_str!("card.txt");

#[cfg(test)]
mod tests;

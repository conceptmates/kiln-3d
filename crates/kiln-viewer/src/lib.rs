//! `kiln-view`: a small native viewer for `.kiln` scenes, with click and move ([`edit`]).
//!
//! One resident `kiln-render` [`Session`](kiln_render::Session) shows the scene (fast, or pt refining while
//! idle). A human orbits, pans, zooms, scrubs and plays; when the `.kiln` file is saved (by an agent or an
//! editor) the viewer re-parses it, diffs it against the loaded IR with [`kiln_ir::diff`] and applies the change
//! set through `Session::apply`, the same incremental path kiln-mcp uses. Headless, `--once` and `--script`
//! render the same way and dump PNGs, so agents can "look through the viewer".
//!
//! Present path: the renderer's RGBA readback is blitted into a `softbuffer` surface (X11 / Wayland / macOS),
//! with an 8x8-font HUD and a scrub bar drawn on top.

#![deny(unsafe_code)]

pub mod cli;
pub mod edit;
pub mod hud;
pub mod orbit;
pub mod over;
pub mod run;
pub mod runner;
pub mod script;
pub mod sliders;
pub mod stats;
pub mod viewer;
pub mod watch;
pub mod window;

pub use orbit::Orbit;
pub use runner::{Runner, Tick};
pub use viewer::{EditReport, Options, ViewError, Viewer};

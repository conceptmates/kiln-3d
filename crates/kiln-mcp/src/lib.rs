//! # kiln-mcp
//!
//! Kiln's agent interface: a stdio MCP server whose six tools let an agent build, check and
//! render a 3D scene in few turns and few tokens (PLAN 6, 10.1).
//!
//! | tool | does |
//! |---|---|
//! | `scene` | read canonical `.kiln` text (`open=`, `since=` diff, `sel=`, paging); `open` adds one `!` line per look a mode drops, and says once when Blender is missing |
//! | `edit` | `.kiln` lines as one step; bad lines are left out and named, the others go in; returns `ok rev N` + new problems only; `check=fast` fuses a fast render + oracles (`check=image` adds its JPEG); `add part=<name> k=v at=x,y,z` adds a kiln-parts catalog part |
//! | `inspect` | bbox, contacts, framing, occlusion, exposure, animation (evaluated poses per frame), rendered vs material colour as numbers; `what=parts` is the parts catalog, `what=help` the field guide |
//! | `render` | `fast` / `pt` / `blender` to PNG or MP4 (+ `stills` from the same pass); long renders are jobs (`wait=true` blocks); `inline=true` adds a small JPEG; a `!` line names what the mode drops |
//! | `wait` | one blocking wait on jobs |
//! | `run` | `bpy` escape hatch via the bridge, or `code=plugin:<name> {args}`: a kiln-plugin operator committed like an `edit` |
//!
//! Rules for every output: compact text, capped (2 KB; scene reads 4 KB) and paged with a
//! cursor, structured errors `CODE at line:col: msg; hint: ...`, deterministic. Every commit
//! rewrites the scene file and `PROJECT.kiln.md`.
//!
//! ```
//! use kiln_mcp::{Config, Server};
//! let dir = std::env::temp_dir().join(format!("kiln-mcp-doc-{}", std::process::id()));
//! std::fs::create_dir_all(&dir).unwrap();
//! std::fs::write(dir.join("a.kiln"), "kiln 1\nscene a\nmesh box cube size=1\nobj Floor mesh=box pos=0,0,-0.5 scale=4,4,1\nobj Box mesh=box pos=0,0,0.5\n").unwrap();
//! let mut s = Server::new(Config::stub(dir.clone(), 0));
//! let (t, _) = s.call("scene", &serde_json::json!({"open": "a.kiln"}));
//! assert!(t.starts_with("@rev 0 a.kiln"));
//! let (t, _) = s.call("edit", &serde_json::json!({"kiln": "obj Box pos+=0,0,0.1"}));
//! assert_eq!(t, "ok rev 1: xf Box\n! Box floats 0.1 above Floor\nnot seen yet");
//! assert_eq!(s.call("scene", &serde_json::json!({"since": 1})).0, "unchanged @rev 1");
//! std::fs::remove_dir_all(&dir).unwrap();
//! ```
pub mod aim;
pub mod assets;
pub mod backdrop;
pub mod backend;
pub mod baked;
pub mod blend;
#[cfg(feature = "bridge")]
pub mod bridge;
pub mod carry;
pub(crate) mod client;
pub mod cli;
pub mod comp;
pub mod digest;
pub mod dress;
pub mod far;
pub mod filein;
pub mod filetext;
pub mod first;
pub mod geolower;
#[cfg(feature = "render")]
pub mod gpu;
pub mod guide;
pub mod jobs;
pub mod keep;
pub mod keys;
pub mod layerfile;
pub mod lamp;
pub mod library;
pub mod light;
pub mod lightrig;
pub mod likeness;
pub mod look;
pub mod mp4;
pub mod near;
pub mod odd;
pub mod out;
pub mod held;
pub mod parts;
pub mod people;
pub mod meter;
pub mod pattern;
pub mod place;
pub mod plain;
pub mod plugins;
pub mod presets;
pub mod preview;
pub mod probe;
pub mod project;
pub mod expose;
pub mod realism;
pub mod relief;
pub mod review;
pub mod rigbind;
pub mod rigcheck;
pub mod rigedit;
pub mod riglower;
pub mod roles;
pub mod route;
pub mod rpc;
pub mod samecam;
mod seethrough;
pub mod seqcheck;
pub mod seqedit;
pub mod simedit;
pub mod sun;
pub mod swing;
pub mod takeback;
pub mod texinfo;
pub mod text;
pub mod tools;
pub mod topics;
pub mod tries;
pub mod tune;
pub mod unseen;
pub mod view;
pub mod web;
pub mod views;
pub mod words;

pub use tools::{Config, Server};

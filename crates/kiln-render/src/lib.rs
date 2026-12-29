//! # kiln-render
//!
//! Kiln's renderer: a resident GPU render session on the Kiln-owned Jolteon fork (`vendor/jolteon`).
//!
//! ```no_run
//! use kiln_render::{Assets, RenderRequest, Session};
//! let mut s = Session::new()?; // E_NO_GPU without a Vulkan ray-query GPU
//! # let mut scene = kiln_ir::Scene::new("demo"); // usually kiln_lang::parse(text) or a kiln_io import
//! let mut assets = Assets::new(".");
//! s.load(&scene, &mut assets)?; // export in memory + upload once
//! let frame = s.render_frame(30, &RenderRequest::fast(1920, 1080))?; // sample animation, incremental update
//! println!("{} {:?}", frame.label, frame.timing);
//! let id = scene.find(kiln_ir::Kind::Object, "Cube").unwrap();
//! let mut tx = scene.begin();
//! let mut xf = tx.object(id).unwrap().xf;
//! xf.pos[2] += 1.0; // any edit ...
//! tx.set_xf(id, xf).unwrap();
//! let cs = tx.commit().unwrap();
//! let report = s.apply(&scene, &cs, &mut assets)?; // ... in place when possible, else re-upload of the shot
//! # let _ = report;
//! # Ok::<(), kiln_render::RenderError>(())
//! ```
//!
//! glTF scenes (and any other [`SceneSource`]) load with [`Session::load_source`]:
//! `s.load_source(Box::new(GltfScene::load(path, &GltfOptions::default())?))`.
//!
//! Every frame carries a [`Label`] (mode, engine, device, spp). Errors are [`RenderError`]s with stable codes.

#![deny(unsafe_code)]

pub mod anim;
mod error;
pub mod extras;
mod flare;
mod fog;
mod frame;
mod gas;
mod liquid;
mod reel;
mod gltf_scene;
mod ir;
mod lamps;
mod lens;
mod matgraph;
pub mod motion;
mod open;
mod particles;
mod pictures;
mod room;
mod water;
mod session;
mod share;
mod splats;
mod source;
mod still;
mod strands;
mod vary;
mod video;

pub use error::{ErrorKind, RenderError, Result};
pub use frame::{encode_png, Frame, FrameTiming, Label, Mode, Passes, ENGINE, PASS_NO_HIT_DEPTH};
pub use gltf_scene::{scene_files, GltfOptions, GltfScene};
pub use ir::{ApplyReport, IrOptions, IrSource};
pub use jolteon_ir::{Camera, Vec3};
pub use kiln_ir::Denoise;

/// Open Image Denoise status for `pt` renders, without a GPU session: `Ok("cuda 2.5.1 <library path>")` when
/// `pt` would denoise with it, else why not (`oidn` feature off, library not found: set `KILN_OIDN`, no device).
pub fn oidn_status() -> std::result::Result<String, String> {
    jolteon_gpu::oidn_probe()
}
pub use kiln_io::glb::Assets;
pub use room::RoomStats;
pub use session::{
    is_software_device, preparing, prepared_secs, Ahead, Cover, Cut, Layer, LayerPx, MemoryStats, MotionStats, RenderRequest, Secs,
    SequenceReport, Session, ShotId, ShotInfo, Sum, LAYERS, MAX_SIDE, RANKS,
};
pub use still::{StillStats, StillSum, Tile};
pub use source::{
    DeformSpec, FrameDeltas, LightState, MaterialParams, SceneSnapshot, SceneSource, StaticSource,
    Timeline,
};
pub use video::{Mp4Writer, VideoOptions, VideoReport};

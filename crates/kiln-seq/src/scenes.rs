//! The renderer of scene strips comes from outside: [`SceneRender`] is what the sequencer asks of it. kiln-mcp's
//! `EditScenes` implements it with the renderer a scene has on its own, so a strip shows the picture the scene shows.
use crate::{Error, Options, Result};
use kiln_ir::Scene;
use std::path::Path;

/// One picture of a scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    /// sRGB RGBA8 at the size [`SceneRender::load`] was given.
    pub rgba: Vec<u8>,
    /// Part of the time that copied it to host memory.
    pub readback_ms: f64,
}

/// Renders the scenes of scene strips.
pub trait SceneRender {
    /// Make a scene ready (its camera is chosen, its files are in `dir`); returns its number. `opts` holds what the call
    /// says about the scenes: [`Options::mode`], [`Options::spp`], [`Options::denoise`], [`Options::draft`].
    fn load(&mut self, scene: &Scene, dir: &Path, size: [u32; 2], opts: &Options) -> Result<usize>;

    /// The scene of `shot` comes from this file (`None`: nobody said which) and is seen through this camera (`None`: as its own
    /// lines say). Called right after [`SceneRender::load`].
    fn comes_from(&mut self, _shot: usize, _file: Option<&Path>, _cam: Option<&str>) {}

    /// All pictures of `shot` that the edit shows, told as in [`SceneRender::expect`], also those an earlier render made
    /// (`begun`: there is more than one). `louder`: what the edit does to them that brings their noise out, as a sentence begins.
    /// Called right before [`SceneRender::expect`].
    fn shows(&mut self, _shot: usize, _pictures: &[[f64; 2]], _begun: bool, _louder: Option<&str>) {}

    /// The edit is about to ask for these pictures of `shot`, one after the other: the scene frame of each, and for how many
    /// scene frames its shutter is open.
    fn expect(&mut self, _shot: usize, _pictures: &[[f64; 2]]) {}

    /// The scene at `frame` (between two frames too), the shutter open for `open` scene frames. `cut`: the last picture
    /// asked for is not the one before this one.
    fn picture(&mut self, shot: usize, frame: f64, open: f64, cut: bool) -> Result<Picture>;

    /// The device, once a scene is loaded.
    fn device(&self) -> Option<String> {
        None
    }

    /// How the scenes were rendered: `pt spp=128 oidn-cuda`.
    fn label(&self) -> String {
        String::new()
    }
}

/// For edits without scene strips: a scene strip is an error.
///
/// ```no_run
/// let doc = kiln_seq::frames_doc("frames".as_ref())?;
/// kiln_seq::render(&doc, ".".as_ref(), "out.mp4".as_ref(), &Default::default(), &mut kiln_seq::NoScenes)?;
/// # Ok::<(), kiln_seq::Error>(())
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct NoScenes;

impl SceneRender for NoScenes {
    fn load(&mut self, scene: &Scene, _: &Path, _: [u32; 2], _: &Options) -> Result<usize> {
        Err(Error::new(
            "E_NO_RENDER",
            format!("scene {}: no renderer for scene strips here", scene.name),
            "pass kiln_mcp::gpu::EditScenes",
        ))
    }

    fn picture(&mut self, _: usize, _: f64, _: f64, _: bool) -> Result<Picture> {
        Err(Error::new("E_NO_RENDER", "no renderer for scene strips here", ""))
    }
}

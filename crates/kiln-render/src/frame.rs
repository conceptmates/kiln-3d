//! Rendered frames: pixels plus the label every Kiln result carries (mode, engine, device).

use crate::error::{ErrorKind, RenderError, Result};
use std::fmt;

/// Render mode (PLAN §7.1). `blender` mode lives in `kiln-bridge`, not here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Realtime GPU ray-query engine, resident session (the preview / playback mode).
    Fast,
    /// GPU path tracer over the same resident scene.
    Pt,
}

impl Mode {
    /// Parse `fast` / `pt`.
    ///
    /// ```
    /// assert_eq!(kiln_render::Mode::parse("pt"), Some(kiln_render::Mode::Pt));
    /// assert_eq!(kiln_render::Mode::parse("x"), None);
    /// ```
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "fast" => Some(Mode::Fast),
            "pt" => Some(Mode::Pt),
            _ => None,
        }
    }

    /// `fast` / `pt`.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Fast => "fast",
            Mode::Pt => "pt",
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Engine name of this renderer: Jolteon's backend on this OS (Metal on macOS, Vulkan elsewhere).
pub const ENGINE: &str = if cfg!(target_os = "macos") {
    "jolteon-metal"
} else {
    "jolteon-vulkan"
};

/// What produced a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub mode: Mode,
    pub engine: &'static str,
    pub device: String,
    pub spp: u32,
}

impl fmt::Display for Label {
    /// ```
    /// let l = kiln_render::Label { mode: kiln_render::Mode::Fast, engine: "jolteon-vulkan", device: "GPU".into(), spp: 1 };
    /// assert_eq!(l.to_string(), "mode=fast engine=jolteon-vulkan device=\"GPU\" spp=1");
    /// ```
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "mode={} engine={} device={:?} spp={}",
            self.mode, self.engine, self.device, self.spp
        )
    }
}

/// Where one frame's time went, in milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameTiming {
    /// Sample animation + apply deltas + GPU deformation / BLAS refit / TLAS rebuild.
    pub update_ms: f64,
    /// GPU render passes (submit to completion).
    pub render_ms: f64,
    /// Copy of the finished RGBA8 image to host memory.
    pub readback_ms: f64,
}

impl FrameTiming {
    /// Sum of the stages.
    ///
    /// ```
    /// let t = kiln_render::FrameTiming { update_ms: 1.0, render_ms: 2.0, readback_ms: 0.5 };
    /// assert_eq!(t.total_ms(), 3.5);
    /// ```
    pub fn total_ms(&self) -> f64 {
        self.update_ms + self.render_ms + self.readback_ms
    }
}

/// A rendered image (sRGB RGBA8, row-major, top row first) and its label.
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub label: Label,
    pub timing: FrameTiming,
    /// Audit summary (opt-in `RenderRequest::audit`).
    pub audit: Option<String>,
}

impl Frame {
    /// Encode as PNG.
    ///
    /// ```
    /// let f = kiln_render::Frame {
    ///     width: 1, height: 1, rgba: vec![255, 0, 0, 255], audit: None, timing: Default::default(),
    ///     label: kiln_render::Label { mode: kiln_render::Mode::Fast, engine: kiln_render::ENGINE, device: "x".into(), spp: 1 },
    /// };
    /// assert_eq!(&f.to_png().unwrap()[1..4], b"PNG");
    /// ```
    pub fn to_png(&self) -> Result<Vec<u8>> {
        encode_png(self.width, self.height, &self.rgba)
    }

    /// Write a PNG file.
    pub fn save_png(&self, path: &std::path::Path) -> Result<()> {
        std::fs::write(path, self.to_png()?)
            .map_err(|e| RenderError::new(ErrorKind::Io, format!("{}: {e}", path.display())))
    }
}

/// Compositor passes of a render ([`crate::Session::set_passes`]), as Blender's Normal and Depth passes for kiln-comp:
/// RGBA f32 per pixel, same size and row order as the [`Frame`] (top row first). Fast mode takes them from the sample
/// nearest the pixel centre, as EEVEE's data passes (not anti-aliased; blended surfaces write none); pt from the
/// first-hit buffers, as Cycles.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Passes {
    pub width: u32,
    pub height: u32,
    /// World-space shading normal of the first opaque hit in xyz, w = 1; `[0, 0, 0, 1]` where nothing was hit.
    pub normal: Vec<[f32; 4]>,
    /// Camera-space Z (m along the view axis) in x, y and z, w = 1; 1e10 where nothing was hit (Blender's value).
    pub depth: Vec<[f32; 4]>,
}

/// Blender's Depth pass value where nothing was hit.
pub const PASS_NO_HIT_DEPTH: f32 = 1e10;

impl Passes {
    /// From `[n.x, n.y, n.z, z]` pixels at `sw` x `sh` (z non-finite or >= 1e10: nothing hit), resampled (nearest)
    /// to `width` x `height`.
    ///
    /// ```
    /// let p = kiln_render::Passes::from_nz(1, 1, &[[0.0, 0.0, 1.0, 2.5]], 2, 1);
    /// assert_eq!(p.normal, vec![[0.0, 0.0, 1.0, 1.0]; 2]);
    /// assert_eq!(p.depth[1], [2.5, 2.5, 2.5, 1.0]);
    /// let bg = kiln_render::Passes::from_nz(1, 1, &[[0.3, 0.0, 0.0, f32::INFINITY]], 1, 1);
    /// assert_eq!((bg.normal[0], bg.depth[0][0]), ([0.0, 0.0, 0.0, 1.0], 1e10));
    /// ```
    pub fn from_nz(sw: u32, sh: u32, px: &[[f32; 4]], width: u32, height: u32) -> Self {
        let n = (width as usize) * (height as usize);
        let (mut normal, mut depth) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for y in 0..height as usize {
            let sy = (y * sh as usize / height.max(1) as usize).min(sh.saturating_sub(1) as usize);
            for x in 0..width as usize {
                let sx = (x * sw as usize / width.max(1) as usize).min(sw.saturating_sub(1) as usize);
                let [nx, ny, nz, z] = px.get(sy * sw as usize + sx).copied().unwrap_or([0.0, 0.0, 0.0, f32::INFINITY]);
                if z.is_finite() && z < PASS_NO_HIT_DEPTH {
                    normal.push([nx, ny, nz, 1.0]);
                    depth.push([z, z, z, 1.0]);
                } else {
                    normal.push([0.0, 0.0, 0.0, 1.0]);
                    depth.push([PASS_NO_HIT_DEPTH, PASS_NO_HIT_DEPTH, PASS_NO_HIT_DEPTH, 1.0]);
                }
            }
        }
        Self { width, height, normal, depth }
    }
}

/// Encode RGBA8 pixels as PNG (fast compression).
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    if rgba.len() != (width as usize) * (height as usize) * 4 {
        return Err(RenderError::new(
            ErrorKind::InvalidInput,
            "rgba length does not match width x height x 4",
        ));
    }
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let io = |e: png::EncodingError| RenderError::new(ErrorKind::Io, format!("png: {e}"));
    let mut w = enc.write_header().map_err(io)?;
    w.write_image_data(rgba).map_err(io)?;
    w.finish().map_err(io)?;
    Ok(out)
}

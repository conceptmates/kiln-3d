//! Kiln native GPU compositor.
//!
//! Blender-compatible compositor nodes on wgpu compute, working on scene-linear HDR RGBA f32 frames before
//! the view transform (as Blender's compositor does). Node formulas are ported from Blender's CPU
//! compositor (GPL-2.0-or-later code, notices kept in the ported files), so a `comp` graph matches the same
//! Blender node tree.
//!
//! Nodes: Glare (Bloom, Streaks, Ghosts, Simple Star), Blur (separable: Gaussian, Box, Tent, Quadratic,
//! Cubic, Catmull-Rom, Mitchell), Filter (Soften, Sharpen, Laplace, Sobel, Prewitt, Kirsch, Shadow,
//! Diamond), Mix (all 19 colour blend modes), Exposure, Brightness/Contrast, Hue/Saturation/Value,
//! Colour Balance (Lift/Gamma/Gain, Offset/Power/Slope, White Point), RGB Curves, Lens Distortion (radial
//! with dispersion, horizontal), Ellipse and Box Mask, Alpha Over, Math (all 41 operations), Vector Math
//! (all 30), Map Range (float and vector; linear, stepped, smooth step, smoother step).
//!
//! ```no_run
//! use kiln_comp::{Comp, Graph};
//! let g = Graph::parse("comp glow glare type=bloom quality=high threshold=1 strength=0.8 size=0.6\n\
//!                       comp grade color_balance mode=lgg gain=1.05")?;
//! let mut comp = Comp::new()?;
//! let (w, h) = (1920, 1080);
//! let frame = vec![0.5f32; (w * h * 4) as usize]; // top-down RGBA, scene-linear
//! let out = comp.run(&g, &frame, w, h)?;
//! # Ok::<(), kiln_comp::Error>(())
//! ```
//!
//! For the renderer: [`Comp::glare_rgba`] / [`Comp::glare_rgb`] apply one Glare node to a CPU buffer in
//! place; [`Comp::from_device`] + [`Comp::run_image`] keep frames on a shared wgpu device.

pub mod color;
pub mod curves;
#[cfg(feature = "gpu")]
mod gpu;
pub mod ir;
pub mod look;
#[cfg(feature = "jolteon")]
mod card;

#[cfg(feature = "gpu")]
pub use gpu::{
    blur_weights, card_error, filter_kernel, filter_kernel_value, is_cpu_adapter, memory_hints, Comp, Image, NodeTime, BACKENDS,
};
#[cfg(feature = "jolteon")]
pub use card::CardComp;
/// Work given to the card, to ask how it ended. On Metal wgpu takes work that the card threw away for finished.
#[cfg(feature = "jolteon")]
pub use jolteon_gpu::Sent;
#[cfg(not(feature = "jolteon"))]
pub use alone::Sent;
pub use look::{FlareLight, Shot};
pub use ir::{
    Glare, GlareKind, Graph, Kind, MapInterp, MapRange, MathOp, Node, Op, Quality, Src, VecOp,
};

/// Without the renderer nobody asks.
#[cfg(not(feature = "jolteon"))]
mod alone {
    pub struct Sent;

    impl Sent {
        pub fn by<T>(f: impl FnOnce() -> T) -> (T, Sent) {
            (f(), Sent)
        }

        pub fn ended(self) -> Result<(), String> {
            Ok(())
        }
    }
}

/// An error with a stable code and a fix hint.
#[derive(Clone, Debug, PartialEq)]
pub struct Error {
    pub code: &'static str,
    pub msg: String,
    pub hint: String,
}

impl Error {
    pub fn new(code: &'static str, msg: impl Into<String>, hint: impl Into<String>) -> Error {
        Error {
            code,
            msg: msg.into(),
            hint: hint.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.msg)?;
        if !self.hint.is_empty() {
            write!(f, " ({})", self.hint)?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

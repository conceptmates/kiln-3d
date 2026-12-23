//! The lens look: vignette, film grain, lens flare and lens dirt, plus the `halation` and `anamorphic` shorthands of the
//! Glare node. Geometry is relative to the frame, so a look is the same at every resolution. kiln-bridge builds each one
//! from Blender's own nodes.

use crate::{Glare, GlareKind, Quality};

/// Vignette: the picture darkens towards the corners, following the frame's shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vignette {
    /// Light lost at the end of the falloff (0..1).
    pub amount: f32,
    /// Where the falloff starts and how wide it is: 0 is the centre, 1 a corner.
    pub size: f32,
    pub soft: f32,
}

impl Default for Vignette {
    fn default() -> Self {
        Vignette { amount: 0.35, size: 0.3, soft: 0.9 }
    }
}

/// Film grain: brightness noise in stops, a new pattern every frame, the same one every time that frame is rendered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grain {
    /// Stops at the strongest grains.
    pub amount: f32,
    /// Grain size in pixels of a frame whose longer side is 1920.
    pub size: f32,
    /// 0: brightness only, 1: every channel its own grain.
    pub color: f32,
    pub seed: i32,
}

impl Default for Grain {
    fn default() -> Self {
        Grain { amount: 0.2, size: 1.6, color: 0.3, seed: 0 }
    }
}

impl Grain {
    /// Noise cells per unit of Blender's Uniform image coordinates (the longer side is 2 units).
    pub fn scale(&self) -> f32 {
        960.0 / self.size.max(0.1)
    }

    /// Noise depth at frame 0. A frame is 2 deep, so neighbouring frames share no noise lattice plane.
    pub fn depth(&self) -> f32 {
        0.5 + 4096.0 * self.seed.rem_euclid(100) as f32
    }
}

/// Lens flare: a glow at a light and ghosts on the line through the image centre, hidden with the light.
#[derive(Clone, Debug, PartialEq)]
pub struct Flare {
    pub strength: f32,
    pub size: f32,
    pub tint: [f32; 3],
    /// The light, by name. Default: the scene's first sun.
    pub light: Option<String>,
    /// A fixed place (fractions of the frame, y up) instead of a light. Nothing hides it.
    pub at: Option<[f32; 2]>,
}

impl Default for Flare {
    fn default() -> Self {
        Flare { strength: 0.3, size: 1.0, tint: [1.0; 3], light: None, at: None }
    }
}

/// One ghost: `(place, radius, weight, tint)`. `place` scales the light's position (1: on it, 0: the image centre,
/// negative: the far side); the radius is in units of half the longer side.
pub const GHOSTS: [(f32, f32, f32, [f32; 3]); 7] = [
    (0.55, 0.045, 0.35, [1.0, 0.75, 0.4]),
    (0.32, 0.09, 0.16, [0.5, 0.9, 1.0]),
    (-0.22, 0.035, 0.45, [0.6, 1.0, 0.55]),
    (-0.42, 0.13, 0.12, [1.0, 0.55, 0.3]),
    (-0.62, 0.06, 0.3, [0.45, 0.6, 1.0]),
    (-0.95, 0.22, 0.08, [0.9, 0.5, 1.0]),
    (-1.25, 0.1, 0.18, [1.0, 0.85, 0.5]),
];
/// Radius of the glow at the light, in the same units.
pub const GLOW: f32 = 0.07;

/// The light of a flare in this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlareLight {
    /// Fractions of the frame, y up.
    pub at: [f32; 2],
    /// How much of the light the lens sees (0: hidden or outside the frame, 1: free).
    pub seen: f32,
    /// Its colour, brightest channel 1.
    pub color: [f32; 3],
}

/// What a graph needs to know about the frame it runs on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shot {
    /// Frame number: film grain changes with it.
    pub frame: f32,
    /// The light of each flare node without `at=`, by node name.
    pub flares: Vec<(String, FlareLight)>,
    /// Picture layers by name, RGBA f32 as large as the frame.
    pub layers: Vec<(String, std::sync::Arc<Vec<[f32; 4]>>)>,
}

/// Lens dirt: smudges and specks on the front glass that light up in the bloom of bright things.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dirt {
    /// Bloom threshold, strength and size (as Glare Bloom).
    pub threshold: f32,
    pub strength: f32,
    pub size: f32,
    /// Size of the marks.
    pub scale: f32,
    pub seed: i32,
}

impl Default for Dirt {
    fn default() -> Self {
        Dirt { threshold: 1.0, strength: 0.6, size: 0.9, scale: 1.0, seed: 0 }
    }
}

impl Dirt {
    pub fn glare(&self) -> Glare {
        Glare::bloom(self.threshold, 0.1, self.strength, self.size)
    }

    /// Noise cells per Uniform coordinate unit for smudges and specks, and the noise depth.
    pub fn noise(&self) -> [f32; 3] {
        let s = 1.0 / self.scale.max(0.01);
        [3.0 * s, 26.0 * s, 0.5 + 16.0 * self.seed.rem_euclid(4096) as f32]
    }
}

/// Defaults of the `halation` shorthand: bright light that comes back from the film base into the red layer.
pub fn halation() -> Glare {
    Glare {
        tint: [1.0, 0.22, 0.06],
        ..Glare::bloom(1.0, 0.3, 0.5, 0.35)
    }
}

/// Defaults of the `anamorphic` shorthand: long level blue streaks from bright lights.
pub fn anamorphic() -> Glare {
    Glare {
        kind: GlareKind::Streaks,
        quality: Quality::Medium,
        threshold: 2.0,
        streaks: 2,
        iterations: 5,
        fade: 0.99,
        color_modulation: 0.0,
        strength: 0.4,
        tint: [0.35, 0.6, 1.0],
        ..Glare::default()
    }
}

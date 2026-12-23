//! Paint on a mesh (`paint` lines): strokes, splats and dirt, placed by points on the object instead of by UV.
//! `kiln_io::paint` turns them into pictures, so every renderer sees an ordinary texture.
use serde::{Deserialize, Serialize};

/// What a [`Paint`] line puts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaintKind {
    /// A brush drawn along the points.
    Stroke,
    /// Paint thrown at each point: a blob, drops around it, runs below it.
    Splat,
    /// Spots all over, more in corners and near the bottom.
    Dirt,
    /// A picture stuck on at each point: posters, signs, cracks, leaks.
    Stamp,
}

impl PaintKind {
    /// The words of the `paint` line.
    pub const NAMES: [&'static str; 4] = ["stroke", "splat", "dirt", "stamp"];

    /// From its word.
    ///
    /// ```
    /// use kiln_ir::paint::PaintKind;
    /// assert_eq!(PaintKind::of("dirt"), Some(PaintKind::Dirt));
    /// assert_eq!(PaintKind::Dirt.name(), "dirt");
    /// ```
    pub fn of(s: &str) -> Option<PaintKind> {
        [PaintKind::Stroke, PaintKind::Splat, PaintKind::Dirt, PaintKind::Stamp].into_iter().find(|k| k.name() == s)
    }

    /// Its word.
    pub fn name(self) -> &'static str {
        PaintKind::NAMES[self as usize]
    }
}

fn zero(v: &f32) -> bool {
    *v == 0.0
}

/// One `paint` line. Later lines lie on top of earlier ones.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Paint {
    pub name: String,
    pub kind: PaintKind,
    /// Points in metres along the object's axes, from its origin; each goes to the nearest place on the surface.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at: Vec<[f32; 3]>,
    /// Half the width of a stroke, the radius of a blob, or how far from `at` dirt reaches, metres.
    pub r: f32,
    /// Linear RGB.
    pub color: [f32; 3],
    /// How much covers what is below.
    pub alpha: f32,
    pub rough: f32,
    pub metal: f32,
    /// Part of `r` over which the edge fades.
    pub soft: f32,
    /// Bristle marks and a torn edge.
    pub ragged: f32,
    /// Drops around a blob.
    pub drops: u32,
    /// Length of the runs below a blob, metres.
    pub drip: f32,
    /// How much of the surface dirt covers.
    pub amount: f32,
    /// Size of the dirt's spots, metres; 0 = a tenth of the object. Width of a stamp.
    pub size: f32,
    /// The picture of a stamp; where it is transparent nothing is stuck on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tex: Option<crate::AssetRef>,
    /// How far a stamp is turned, degrees, against the clock.
    #[serde(default, skip_serializing_if = "crate::paint::zero")]
    pub turn: f32,
    /// Extra dirt in corners and gaps.
    pub gaps: f32,
    /// Extra dirt up to this height above the lowest point, metres.
    pub low: f32,
    pub seed: u32,
}

impl Paint {
    /// The defaults of a kind.
    ///
    /// ```
    /// use kiln_ir::paint::{Paint, PaintKind};
    /// assert!(Paint::new("mud", PaintKind::Dirt).rough > Paint::new("line", PaintKind::Stroke).rough);
    /// ```
    pub fn new(name: &str, kind: PaintKind) -> Paint {
        Paint {
            name: name.into(),
            kind,
            at: vec![],
            r: if kind == PaintKind::Splat { 0.1 } else { 0.05 },
            color: match kind {
                PaintKind::Dirt => [0.09, 0.06, 0.035],
                PaintKind::Stamp => [1.0; 3],
                _ => [0.6, 0.02, 0.02],
            },
            alpha: 1.0,
            rough: match kind {
                PaintKind::Dirt => 0.95,
                PaintKind::Stamp => 0.8,
                _ => 0.45,
            },
            metal: 0.0,
            soft: match kind {
                PaintKind::Dirt => 0.5,
                PaintKind::Stamp => 0.0,
                _ => 0.1,
            },
            ragged: if kind == PaintKind::Splat { 0.4 } else { 0.3 },
            drops: 14,
            drip: 0.0,
            amount: 0.4,
            size: if kind == PaintKind::Stamp { 0.5 } else { 0.0 },
            tex: None,
            turn: 0.0,
            gaps: 0.6,
            low: 0.0,
            seed: 0,
        }
    }
}

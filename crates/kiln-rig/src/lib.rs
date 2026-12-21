// SPDX-License-Identifier: GPL-3.0-or-later
//! Kiln rigging: Blender-compatible armatures on the CPU, deterministic.
//!
//! - [`rig`]: rest bones (head / tail / roll), pose evaluation with Blender's bone-roll convention,
//!   parent chains, inherit-rotation and all inherit-scale modes, local location, connected bones;
//!   Track To and Damped Track constraints with influence; Blender's standard IK ([`ik`]).
//! - [`deform`]: relative shape keys and Armature-modifier skinning (vertex groups, linear blend).
//! - [`heat`]: automatic weights (Blender bone heat).
//! - [`skin`]: glTF skins to editable bones (`bone` lines), placed like Blender's glTF importer.
//! - [`anim`]: constant / linear keyframe curves for bone channels and shape-key values.
//! - [`kiln`]: the `.kiln` lines (`bone`, `pose`, `ik`, `con`) until kiln-lang wires them.
//!
//! The math is ported from Blender's source (armature.cc, constraint.cc, armature_deform.cc,
//! key.cc, intern/iksolver), GPL-2.0-or-later, Copyright Blender Authors; those files keep the
//! notice. Kiln as a whole is GPL-3.0-or-later.

// Index loops mirror Blender's C loops, which keeps the ports easy to check against the source.
#![allow(clippy::needless_range_loop)]

pub mod anim;
pub mod bmath;
pub mod deform;
pub mod heat;
pub mod ik;
pub mod kiln;
pub mod rig;
pub mod skin;

pub use anim::{BoneCurve, Curve, Interp, Prop};
pub use deform::{armature_deform, blend_shape_keys, ShapeKey, Weights};
pub use heat::{auto_weights, bone_heat, triangulate};
pub use kiln::{parse, RigDoc};
pub use rig::{
    Armature, BoneDef, Channel, ConKind, Constraint, Ik, InheritScale, Pose, Rig, Rot, Target,
};
pub use skin::{bone_lines, skin_to_bones, SkinJoint};

/// Error with a stable code, a message and a hint for agents.
#[derive(Debug, Clone, PartialEq)]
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

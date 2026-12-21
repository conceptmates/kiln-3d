// SPDX-License-Identifier: GPL-2.0-or-later
// Ported from Blender's blenkernel (key.cc: relative shape keys; armature_deform.cc: vertex-group
// linear blend skinning), Copyright Blender Authors, GPL-2.0-or-later. Kiln is GPL-3.0-or-later.

//! Shape-key blending and Armature-modifier skinning.

use crate::bmath::*;
use crate::rig::Pose;

/// A relative shape key (Blender `KeyBlock` with `use_relative`).
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeKey {
    pub name: String,
    pub co: Vec<V3>,
    /// Index of the key this one is relative to (0 = the basis).
    pub relative_to: usize,
    pub mute: bool,
}

/// Relative shape keys: `keys[0]` is the basis (reference key), `values[k]` the value of `keys[k]`
/// (`values[0]` is ignored). `key_evaluate_relative`.
pub fn blend_shape_keys(keys: &[ShapeKey], values: &[f32]) -> Vec<V3> {
    let Some(basis) = keys.first() else {
        return vec![];
    };
    let n = basis.co.len();
    let mut out = basis.co.clone();
    for (k, kb) in keys.iter().enumerate().skip(1) {
        let w = values.get(k).copied().unwrap_or(0.0);
        if kb.mute || kb.co.len() != n || w == 0.0 {
            continue;
        }
        let Some(rf) = keys.get(kb.relative_to) else {
            continue;
        };
        if rf.co.len() != n {
            continue;
        }
        for i in 0..n {
            for c in 0..3 {
                out[i][c] += w * (kb.co[i][c] - rf.co[i][c]);
            }
        }
    }
    out
}

/// Per-vertex bone weights: (bone index, weight). Groups without a deform bone are left out.
pub type Weights = Vec<Vec<(u32, f32)>>;

/// Armature modifier (vertex groups, linear blend). `target_to_armature` maps mesh-local coordinates
/// to armature space (`inv(armature_world) · mesh_world`).
pub fn armature_deform(
    co: &[V3],
    weights: &Weights,
    pose: &Pose,
    target_to_armature: &M4,
) -> Vec<V3> {
    let armature_to_target = inv4(target_to_armature);
    co.iter()
        .enumerate()
        .map(|(i, p)| {
            let c = xform(target_to_armature, *p);
            let mut delta = [0.0f32; 3];
            let mut contrib = 0.0f32;
            if let Some(ws) = weights.get(i) {
                for &(b, w) in ws {
                    let Some(m) = pose.deform.get(b as usize) else {
                        continue;
                    };
                    if w == 0.0 {
                        continue;
                    }
                    let d = sub(xform(m, c), c);
                    delta = add(delta, scale(d, w));
                    contrib += w;
                }
            }
            let mut c = c;
            if contrib > 0.0001 {
                c = add(c, scale(delta, 1.0 / contrib));
            }
            xform(&armature_to_target, c)
        })
        .collect()
}

/// Max distance between two point sets.
pub fn max_error(a: &[V3], b: &[V3]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(x, y)| len(sub(*x, *y)))
        .fold(0.0, f32::max)
}

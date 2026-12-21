// SPDX-License-Identifier: GPL-3.0-or-later
// Bone placement follows the glTF importer shipped with Blender (io_scene_gltf2/blender/imp/
// vnode.py: pick_bind_pose, pick_bone_length, the "BLENDER" bone heuristic; node.py: edit bones),
// Copyright The glTF-Blender-IO authors, Apache-2.0. `align_roll` follows Blender's
// ED_armature_ebone_roll_to_vector (armature_edit.cc, GPL-2.0-or-later).

//! glTF skins to editable bones: a skin's joints become [`BoneDef`]s (and `bone` lines) laid out
//! exactly like Blender's glTF importer with its default "Blender" bone heuristic, so an imported
//! character gets the same armature it would get in Blender.
//!
//! Input is what the importer sees: the bones are the skin's joints plus any node between them and
//! the armature node (the joints' deepest common ancestor), each with its node-local transform and,
//! for joints, its inverse bind matrix. A bone whose own and parent's inverse bind matrices are
//! known gets its bind pose from them (`guess_original_bind_pose`, on by default):
//! local bind = `ibm(parent) · inv(ibm(bone))`; any other bone keeps its node-local transform. Only
//! translation and rotation are kept. Bones come out in the armature node's space; place the
//! armature object at that node's world transform, as Blender does.
//!
//! Each bone's head is the joint, its tail lies along the joint's glTF +Y axis (IR +Z after the
//! axis change) at the bone length (shortest distance to a child bone, else the parent's
//! length), and its roll turns the bone's Z toward the joint's -Y (IR).

use crate::bmath::*;
use crate::rig::{vec_roll_to_mat3_normalized, BoneDef};
use crate::{Error, Result};

/// Blender importer `MIN_BONE_LENGTH`.
const MIN_BONE_LENGTH: f32 = 0.004;

/// One bone of a skin: a joint, or a node between the joints and the armature node.
#[derive(Clone, Debug, PartialEq)]
pub struct SkinJoint {
    pub name: String,
    /// Parent bone, an index into the same list (`None`: child of the armature node).
    pub parent: Option<usize>,
    /// Node-local transform in IR space ([`from_gltf`] of the glTF node matrix / TRS).
    pub local: M4,
    /// Inverse bind matrix in IR space ([`from_gltf`] of the skin's matrix); `None` for nodes that
    /// are not joints, or when the skin has no inverse bind matrices.
    pub ibm: Option<M4>,
}

/// A glTF matrix (column-major, 16 floats, Y-up) in IR space (Z-up), like kiln-io and Blender:
/// `C · m · C⁻¹` with `C` mapping glTF (x, y, z) to (x, -z, y).
pub fn from_gltf(m: &[f32; 16]) -> M4 {
    gltf_to_ir(&[
        [m[0], m[1], m[2], m[3]],
        [m[4], m[5], m[6], m[7]],
        [m[8], m[9], m[10], m[11]],
        [m[12], m[13], m[14], m[15]],
    ])
}

/// A glTF-space (Y-up) matrix to IR space: `C · m · C⁻¹`.
pub fn gltf_to_ir(m: &M4) -> M4 {
    // C as columns: x -> x, y -> z, z -> -y.
    let c: M4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let ci: M4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    mul4(&mul4(&c, m), &ci)
}

/// Rotation part of `mat4_decompose` (normalised axes, sign fixed for mirrored matrices).
fn rot_of(m: &M4) -> M3 {
    let mut r = normalize3(&m3_of(m));
    if det3(&r) < 0.0 {
        for c in r.iter_mut() {
            for v in c.iter_mut() {
                *v = -*v;
            }
        }
    }
    quat_to_m3(m3_to_quat(&r))
}

/// `T(t) · R` as a 4×4.
fn tr(t: V3, r: &M3) -> M4 {
    let mut m = m4_of(r);
    set_col3(&mut m, 3, t);
    m
}

/// `ED_armature_ebone_roll_to_vector`: the roll that turns the bone's Z toward `axis`.
pub fn roll_to_vector(head: V3, tail: V3, axis: V3) -> f32 {
    let (nor, l) = normalize(sub(tail, head));
    if l <= f32::EPSILON || dot(axis, nor).abs() >= 1.0 - f32::EPSILON {
        return 0.0;
    }
    let mat = vec_roll_to_mat3_normalized(nor, 0.0);
    let proj = sub(axis, scale(nor, dot(axis, nor)));
    let (a, _) = normalize(proj);
    let (b, _) = normalize(mat[2]);
    let roll = if dot(a, b) >= 0.0 {
        2.0 * (len(sub(a, b)) / 2.0).clamp(-1.0, 1.0).asin()
    } else {
        std::f32::consts::PI - 2.0 * (len(add(a, b)) / 2.0).clamp(-1.0, 1.0).asin()
    };
    if dot(cross(mat[2], proj), nor) < 0.0 {
        -roll
    } else {
        roll
    }
}

/// Skin bones to [`BoneDef`]s (parents first), placed like Blender's glTF importer. Bones are not
/// connected, as in Blender. `arma_bound`: the armature node counts as bound at identity, which
/// the importer assumes when it is the scene root or the skin's `skeleton` (or that joint's
/// parent); then root joints take their bind pose from their inverse bind matrix alone.
pub fn skin_to_bones(joints: &[SkinJoint], arma_bound: bool) -> Result<Vec<BoneDef>> {
    let n = joints.len();
    for (i, j) in joints.iter().enumerate() {
        if let Some(p) = j.parent {
            if p >= n || p == i {
                return Err(Error::new(
                    "E_RIG_SKIN",
                    format!("joint '{}': parent index {p} is not another joint", j.name),
                    "parent indexes the same joint list",
                ));
            }
        }
    }
    let mut kids: Vec<Vec<usize>> = vec![vec![]; n];
    for (i, j) in joints.iter().enumerate() {
        if let Some(p) = j.parent {
            kids[p].push(i);
        }
    }
    // Depth-first order from the roots, in joint order (Blender visits the same way).
    let mut order = Vec::with_capacity(n);
    let mut stack: Vec<usize> = (0..n)
        .rev()
        .filter(|&i| joints[i].parent.is_none())
        .collect();
    while let Some(i) = stack.pop() {
        order.push(i);
        stack.extend(kids[i].iter().rev());
    }
    if order.len() != n {
        return Err(Error::new(
            "E_RIG_SKIN",
            "joint parents form a cycle",
            "each joint chain must end at a root",
        ));
    }
    // Local bind translation / rotation (pick_bind_pose), then the importer's arma matrices.
    let local: Vec<(V3, M3)> = joints
        .iter()
        .map(|j| {
            let parent_ibm = match j.parent {
                Some(p) => joints[p].ibm,
                None => arma_bound.then_some(UNIT4),
            };
            let m = match (j.ibm, parent_ibm) {
                (Some(ibm), Some(pibm)) => mul4(&pibm, &inv4(&ibm)),
                _ => j.local,
            };
            (loc(&m), rot_of(&m))
        })
        .collect();
    let mut arma = vec![UNIT4; n];
    let mut length = vec![1.0f32; n];
    for &i in &order {
        let (t, r) = &local[i];
        let parent = joints[i].parent;
        let pm = parent.map(|p| arma[p]).unwrap_or(UNIT4);
        arma[i] = mul4(&pm, &tr(*t, r));
        let child = kids[i]
            .iter()
            .map(|&c| len(local[c].0))
            .filter(|l| *l > MIN_BONE_LENGTH)
            .fold(f32::INFINITY, f32::min);
        length[i] = if child.is_finite() {
            child
        } else if let Some(p) = parent {
            length[p]
        } else if len(*t) > MIN_BONE_LENGTH {
            len(*t)
        } else {
            1.0
        };
    }
    let mut out = Vec::with_capacity(n);
    for &i in &order {
        let m = &arma[i];
        let head = loc(m);
        // arma · Rx(90°): bone Y = joint +Z, bone Z = joint -Y.
        let (mut dir, l) = normalize(col3(m, 2));
        if l == 0.0 {
            dir = [0.0, 0.0, 1.0];
        }
        let tail = add(head, scale(dir, length[i]));
        let up = norm(scale(col3(m, 1), -1.0));
        let mut b = BoneDef::new(&joints[i].name, head, tail);
        b.roll = roll_to_vector(head, tail, up);
        b.parent = joints[i].parent.map(|p| joints[p].name.clone());
        out.push(b);
    }
    Ok(out)
}

/// `bone` lines for bone definitions (head / tail in armature space, roll in degrees).
pub fn bone_lines(bones: &[BoneDef]) -> String {
    let f = |v: V3| {
        let s: Vec<String> = v.iter().map(|x| num(*x)).collect();
        s.join(",")
    };
    let mut s = String::new();
    for b in bones {
        s.push_str(&format!(
            "bone {} head={} tail={}",
            b.name,
            f(b.head),
            f(b.tail)
        ));
        if b.roll != 0.0 {
            s.push_str(&format!(" roll={}", num(b.roll.to_degrees())));
        }
        if let Some(p) = &b.parent {
            s.push_str(&format!(" parent={p}"));
        }
        if b.connect {
            s.push_str(" connect");
        }
        if !b.deform {
            s.push_str(" deform=off");
        }
        s.push('\n');
    }
    s
}

/// Shortest decimal that reads back to the same f32 (`-0` as `0`).
fn num(x: f32) -> String {
    if x == 0.0 {
        "0".into()
    } else {
        format!("{x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kiln::RigDoc;

    #[test]
    fn chain_along_gltf_y() {
        // Three joints straight up glTF +Y (IR +Z), 0.5 apart, identity rotations.
        let ibm = |y: f32| -> [f32; 16] {
            let mut m = [0.0f32; 16];
            m[0] = 1.0;
            m[5] = 1.0;
            m[10] = 1.0;
            m[15] = 1.0;
            m[13] = -y;
            m
        };
        let joints: Vec<SkinJoint> = [0.0, 0.5, 1.0]
            .iter()
            .enumerate()
            .map(|(i, y)| SkinJoint {
                name: format!("j{i}"),
                parent: i.checked_sub(1),
                local: UNIT4,
                ibm: Some(from_gltf(&ibm(*y))),
            })
            .collect();
        let bones = skin_to_bones(&joints, true).unwrap();
        // Unbound armature node: the root keeps its node transform (identity here), same result.
        assert_eq!(skin_to_bones(&joints, false).unwrap(), bones);
        assert_eq!(bones[0].head, [0.0, 0.0, 0.0]);
        assert!(len(sub(bones[0].tail, [0.0, 0.0, 0.5])) < 1e-6);
        // The leaf takes its parent's length.
        assert!(len(sub(bones[2].tail, [0.0, 0.0, 1.5])) < 1e-6);
        assert!(bones.iter().all(|b| b.roll.abs() < 1e-6));
        let text = bone_lines(&bones);
        let mut doc = RigDoc::default();
        for (k, l) in text.lines().enumerate() {
            assert!(doc.parse_line(l, k + 1).unwrap());
        }
        assert_eq!(doc.bones.len(), 3);
        assert_eq!(doc.bones[2].parent.as_deref(), Some("j1"));
    }
}

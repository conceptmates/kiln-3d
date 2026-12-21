// SPDX-License-Identifier: GPL-2.0-or-later
// Pose evaluation ported from Blender's blenkernel (armature.cc: vec_roll_to_mat3_normalized,
// BKE_bone_parent_transform_calc_from_matrices, BKE_pchan_to_mat4, BKE_pose_where_is_bone,
// BKE_pose_where_is; constraint.cc: Track To, Damped Track, constraint solving) and ikplugin
// (iksolver_plugin.cc), Copyright Blender Authors, GPL-2.0-or-later. Kiln as a whole is GPL-3.0-or-later.

//! Armatures (rest bones), pose channels and pose evaluation with constraints and IK.

use crate::bmath::*;
use crate::ik;
use crate::{Error, Result};
use std::collections::HashMap;

/// Bone scale inheritance (Blender `inherit_scale`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InheritScale {
    #[default]
    Full,
    FixShear,
    Aligned,
    Average,
    None,
    NoneLegacy,
}

impl InheritScale {
    pub const ALL: [(&'static str, InheritScale); 6] = [
        ("full", InheritScale::Full),
        ("fix_shear", InheritScale::FixShear),
        ("aligned", InheritScale::Aligned),
        ("average", InheritScale::Average),
        ("none", InheritScale::None),
        ("none_legacy", InheritScale::NoneLegacy),
    ];
}

/// A bone as authored: armature-space head, tail and roll (Blender edit-bone values).
#[derive(Clone, Debug, PartialEq)]
pub struct BoneDef {
    pub name: String,
    pub parent: Option<String>,
    pub head: V3,
    pub tail: V3,
    /// Roll, radians.
    pub roll: f32,
    /// Head locked to the parent's tail (the pose location is ignored).
    pub connect: bool,
    pub inherit_rotation: bool,
    pub inherit_scale: InheritScale,
    /// Location in the bone's own space (Blender `use_local_location`).
    pub local_location: bool,
    pub deform: bool,
    /// IK stiffness per axis (0..1).
    pub ik_stiffness: V3,
}

impl BoneDef {
    pub fn new(name: &str, head: V3, tail: V3) -> BoneDef {
        BoneDef {
            name: name.into(),
            parent: None,
            head,
            tail,
            roll: 0.0,
            connect: false,
            inherit_rotation: true,
            inherit_scale: InheritScale::Full,
            local_location: true,
            deform: true,
            ik_stiffness: [0.0; 3],
        }
    }
}

/// A bone with its rest matrices.
#[derive(Clone, Debug)]
pub struct Bone {
    pub def: BoneDef,
    pub parent: Option<usize>,
    pub length: f32,
    /// Rest matrix in armature space (`Bone.matrix_local`).
    pub arm_mat: M4,
    /// Rest rotation relative to the parent (`Bone.matrix`).
    pub bone_mat: M3,
    /// `BKE_bone_offset_matrix_get` (parent space), or `arm_mat` for roots.
    pub offs: M4,
}

/// `vec_roll_to_mat3_normalized`: bone matrix from a unit Y direction and a roll.
pub fn vec_roll_to_mat3_normalized(nor: V3, roll: f32) -> M3 {
    const SAFE_THRESHOLD: f32 = 6.1e-3;
    const CRITICAL_THRESHOLD: f32 = 2.5e-4;
    const THRESHOLD_SQUARED: f32 = CRITICAL_THRESHOLD * CRITICAL_THRESHOLD;
    let (x, y, z) = (nor[0], nor[1], nor[2]);
    let mut theta = 1.0 + y;
    let theta_alt = x * x + z * z;
    let mut b = [[0.0f32; 3]; 3];
    if theta > SAFE_THRESHOLD || theta_alt > THRESHOLD_SQUARED {
        b[0][1] = -x;
        b[1][0] = x;
        b[1][1] = y;
        b[1][2] = z;
        b[2][1] = -z;
        if theta <= SAFE_THRESHOLD {
            theta = theta_alt * 0.5 + theta_alt * theta_alt * 0.125;
        }
        b[0][0] = 1.0 - x * x / theta;
        b[2][2] = 1.0 - z * z / theta;
        b[2][0] = -x * z / theta;
        b[0][2] = b[2][0];
    } else {
        b = UNIT3;
        b[0][0] = -1.0;
        b[1][1] = -1.0;
    }
    let r = axis_angle_n_to_m3(nor, roll);
    mul3(&r, &b)
}

/// `vec_roll_to_mat3`.
pub fn vec_roll_to_mat3(vec: V3, roll: f32) -> M3 {
    vec_roll_to_mat3_normalized(norm(vec), roll)
}

/// Rest bones in evaluation order (parents first).
#[derive(Clone, Debug, Default)]
pub struct Armature {
    pub bones: Vec<Bone>,
    pub index: HashMap<String, usize>,
}

impl Armature {
    pub fn new(defs: Vec<BoneDef>) -> Result<Armature> {
        let mut a = Armature::default();
        for d in defs {
            if a.index.contains_key(&d.name) {
                return Err(Error::new(
                    "E_RIG_BONE",
                    format!("duplicate bone '{}'", d.name),
                    "each bone needs its own name",
                ));
            }
            let parent = match &d.parent {
                Some(p) => Some(*a.index.get(p).ok_or_else(|| {
                    Error::new(
                        "E_RIG_REF",
                        format!("bone '{}': parent '{p}' is not an earlier bone", d.name),
                        "list parents before their children",
                    )
                })?),
                None => None,
            };
            if len(sub(d.tail, d.head)) == 0.0 {
                return Err(Error::new(
                    "E_RIG_BONE",
                    format!("bone '{}' has zero length", d.name),
                    "head and tail must differ",
                ));
            }
            // ED_armature_from_edit + armature_finalize_restpose: local head / tail in the parent's
            // rest space, a first pass with roll 0, the roll that matches the edit-bone matrix, then
            // BKE_armature_where_is_bone again.
            let (pmat, plen, ptail) = match parent {
                Some(p) => (a.bones[p].arm_mat, a.bones[p].length, a.bones[p].def.tail),
                None => (UNIT4, 0.0, [0.0; 3]),
            };
            let (head, tail) = match parent {
                Some(_) => {
                    let pinv = m3_of(&inv4(&pmat));
                    (
                        mul3v(&pinv, sub(d.head, ptail)),
                        mul3v(&pinv, sub(d.tail, ptail)),
                    )
                }
                None => (d.head, d.tail),
            };
            let vec = sub(tail, head);
            let length = len(vec);
            let where_is = |roll: f32| -> (M3, M4, M4) {
                let bm = vec_roll_to_mat3(vec, roll);
                let mut offs = m4_of(&bm);
                let mut h = head;
                if parent.is_some() {
                    h[1] += plen;
                }
                set_col3(&mut offs, 3, h);
                let arm = if parent.is_some() {
                    mul4(&pmat, &offs)
                } else {
                    offs
                };
                (bm, offs, arm)
            };
            let premat = vec_roll_to_mat3(sub(d.tail, d.head), d.roll);
            let (_, _, arm0) = where_is(0.0);
            let dif = mul3(&inv3(&premat), &m3_of(&arm0));
            let roll = -dif[2][0].atan2(dif[2][2]);
            let (bone_mat, offs, arm_mat) = where_is(roll);
            a.index.insert(d.name.clone(), a.bones.len());
            a.bones.push(Bone {
                def: d,
                parent,
                length,
                arm_mat,
                bone_mat,
                offs,
            });
        }
        Ok(a)
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.index.get(name).copied()
    }
}

/// Pose channel rotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rot {
    Euler(V3, EulerOrder),
    /// w, x, y, z (normalized before use).
    Quat(Quat),
    AxisAngle(V3, f32),
}

/// A pose channel's local transform (Blender pose bone loc / rotation / scale).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Channel {
    pub loc: V3,
    pub rot: Rot,
    pub scale: V3,
}

impl Default for Channel {
    fn default() -> Self {
        Channel {
            loc: [0.0; 3],
            rot: Rot::Quat([1.0, 0.0, 0.0, 0.0]),
            scale: [1.0; 3],
        }
    }
}

impl Channel {
    /// `BKE_pchan_rot_to_mat3`.
    pub fn rot_m3(&self) -> M3 {
        match self.rot {
            Rot::Euler(e, o) => euler_to_m3(e, o),
            Rot::AxisAngle(ax, an) => axis_angle_to_m3(ax, an),
            Rot::Quat(q) => quat_to_m3(quat_normalize(q)),
        }
    }

    /// `BKE_pchan_to_mat4`.
    pub fn to_mat4(&self, connected: bool) -> M4 {
        let s = [
            [self.scale[0], 0.0, 0.0],
            [0.0, self.scale[1], 0.0],
            [0.0, 0.0, self.scale[2]],
        ];
        let mut m = m4_of(&mul3(&self.rot_m3(), &s));
        if !connected {
            set_col3(&mut m, 3, self.loc);
        }
        m
    }
}

/// A constraint target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// A bone of this armature, at `head_tail` (0 head .. 1 tail).
    Bone { bone: usize, head_tail: f32 },
    /// An external object by index into the world matrices passed to [`Rig::evaluate`].
    Object(usize),
}

/// Track axis (Blender `track_axis`): X, Y, Z, -X, -Y, -Z.
pub const TRACK_AXES: [&str; 6] = ["x", "y", "z", "-x", "-y", "-z"];

/// IK constraint settings (Blender's standard IK solver).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ik {
    pub pole: Option<Target>,
    /// Pole angle, radians.
    pub pole_angle: f32,
    /// Chain length (0 = up to the root).
    pub chain: u32,
    /// Include the owner bone itself (its tail reaches the target).
    pub use_tail: bool,
    pub iterations: u32,
    pub use_position: bool,
    pub weight: f32,
    pub use_rotation: bool,
    pub orient_weight: f32,
}

impl Default for Ik {
    fn default() -> Self {
        Ik {
            pole: None,
            pole_angle: 0.0,
            chain: 0,
            use_tail: true,
            iterations: 500,
            use_position: true,
            weight: 1.0,
            use_rotation: false,
            orient_weight: 1.0,
        }
    }
}

/// Constraint kinds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ConKind {
    /// Track To: `track` axis 0..5 (X Y Z -X -Y -Z) points at the target, `up` axis 0..2 up.
    TrackTo { track: u8, up: u8, target_z: bool },
    /// Damped Track: the smallest rotation pointing `track` (0..5) at the target.
    DampedTrack { track: u8 },
    /// Standard IK.
    Ik(Ik),
}

/// A constraint (world space owner and target, as Blender's defaults).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Constraint {
    pub kind: ConKind,
    pub target: Target,
    pub influence: f32,
}

/// An armature with per-bone constraints.
#[derive(Clone, Debug, Default)]
pub struct Rig {
    pub arm: Armature,
    /// Constraints per bone, in stack order.
    pub cons: Vec<Vec<Constraint>>,
}

/// Evaluated pose.
#[derive(Clone, Debug)]
pub struct Pose {
    /// Pose matrices in armature space (`PoseBone.matrix`).
    pub pose_mat: Vec<M4>,
    pub head: Vec<V3>,
    pub tail: Vec<V3>,
    /// Deform matrices `pose_mat · arm_mat⁻¹` (what skinning uses).
    pub deform: Vec<M4>,
}

impl Pose {
    /// Parent matrix of an object parented to a bone (`ob_parbone`): the pose matrix moved to the
    /// bone's tail, armature space. World = armature world · this · parent inverse · local.
    pub fn bone_parent_matrix(&self, bone: usize) -> M4 {
        let mut m = self.pose_mat[bone];
        set_col3(&mut m, 3, self.tail[bone]);
        m
    }
}

/// `BoneParentTransform`.
struct Bpt {
    rotscale: M4,
    loc: M4,
    post_scale: V3,
}

fn bpt_calc(b: &Bone, parent: Option<(&Bone, &M4)>) -> Bpt {
    let d = &b.def;
    let mut post_scale = [1.0f32; 3];
    let Some((pb, ppose)) = parent else {
        let rotscale = b.offs;
        let locm = if !d.local_location {
            let mut l = UNIT4;
            set_col3(&mut l, 3, loc(&b.offs));
            l
        } else {
            rotscale
        };
        return Bpt {
            rotscale,
            loc: locm,
            post_scale,
        };
    };
    let use_rotation = d.inherit_rotation;
    let mode = d.inherit_scale;
    let full = use_rotation && mode == InheritScale::Full;
    let rotscale = if full {
        mul4(ppose, &b.offs)
    } else {
        let mut tmat;
        if use_rotation {
            tmat = *ppose;
            match mode {
                InheritScale::Full | InheritScale::FixShear => {}
                InheritScale::None | InheritScale::Average => {
                    orthogonalize4_stable(&mut tmat, 1, true)
                }
                InheritScale::Aligned => {
                    orthogonalize4_stable(&mut tmat, 1, false);
                    post_scale = normalize4_ex(&mut tmat);
                }
                InheritScale::NoneLegacy => tmat = normalize4(&tmat),
            }
        } else {
            tmat = pb.arm_mat;
            match mode {
                InheritScale::Full => rescale4(&mut tmat, size4(ppose)),
                InheritScale::FixShear => rescale4(&mut tmat, size_fix_shear(ppose)),
                InheritScale::Aligned => post_scale = size_fix_shear(ppose),
                _ => {}
            }
        }
        if mode == InheritScale::Average {
            let f = det4_m3(ppose).abs().cbrt();
            for c in tmat.iter_mut().take(3) {
                for x in c.iter_mut().take(3) {
                    *x *= f;
                }
            }
        }
        let mut r = mul4(&tmat, &b.offs);
        if mode == InheritScale::FixShear {
            orthogonalize4_stable(&mut r, 1, false);
        }
        r
    };
    let locm = if !d.local_location {
        let mut bone_loc = UNIT4;
        set_col3(&mut bone_loc, 3, xform(ppose, loc(&b.offs)));
        let t4 = m4_of(&m3_of(ppose));
        mul4(&bone_loc, &t4)
    } else if !full {
        mul4(ppose, &b.offs)
    } else {
        rotscale
    };
    Bpt {
        rotscale,
        loc: locm,
        post_scale,
    }
}

/// `BKE_bone_parent_transform_apply`.
fn bpt_apply(bpt: &Bpt, inmat: &M4) -> M4 {
    let tmploc = loc(inmat);
    let mut out = mul4(&bpt.rotscale, inmat);
    set_col3(&mut out, 3, xform(&bpt.loc, tmploc));
    rescale4(&mut out, bpt.post_scale);
    out
}

/// `vectomat` (Track To).
fn vectomat(vec: V3, target_up: V3, axis: u8, upflag: u8, target_z: bool) -> M3 {
    let (mut n, l) = normalize(vec);
    if l == 0.0 {
        n = [0.0, 0.0, 1.0];
    }
    let mut axis = axis as usize;
    if axis > 2 {
        axis -= 3;
    } else {
        n = scale(n, -1.0);
    }
    let u = if target_z { target_up } else { [0.0, 0.0, 1.0] };
    let proj0 = project(u, n);
    let (mut proj, pl) = normalize(sub(u, proj0));
    if pl == 0.0 {
        proj = [0.0, 1.0, 0.0];
    }
    let right = norm(cross(proj, n));
    let upflag = upflag as usize;
    if axis != upflag {
        let ri = 3 - axis - upflag;
        let neg = match axis as i32 - upflag as i32 {
            1 | -2 => 1.0,
            -1 | 2 => -1.0,
            _ => 0.0,
        };
        let mut m = [[0.0f32; 3]; 3];
        m[ri] = scale(right, neg);
        m[upflag] = proj;
        m[axis] = n;
        m
    } else {
        UNIT3
    }
}

const TRACK_DIRS: [V3; 6] = [
    [1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, 1.0],
    [-1.0, 0.0, 0.0],
    [0.0, -1.0, 0.0],
    [0.0, 0.0, -1.0],
];

/// `cross_high_precision`.
fn cross_hp(a: V3, b: V3) -> V3 {
    let (a0, a1, a2) = (a[0] as f64, a[1] as f64, a[2] as f64);
    let (b0, b1, b2) = (b[0] as f64, b[1] as f64, b[2] as f64);
    [
        (a1 * b2 - a2 * b1) as f32,
        (a2 * b0 - a0 * b2) as f32,
        (a0 * b1 - a1 * b0) as f32,
    ]
}

fn damptrack(m: &mut M4, tarvec_in: V3, track: usize) {
    let (tarvec, tl) = normalize(tarvec_in);
    if tl == 0.0 {
        return;
    }
    let (mut obvec, ol) = normalize(xform_dir(m, TRACK_DIRS[track]));
    if ol == 0.0 {
        obvec = TRACK_DIRS[track];
    }
    let obloc = loc(m);
    let raxis0 = cross_hp(obvec, tarvec);
    let mut rangle = dot(obvec, tarvec).clamp(-1.0, 1.0).acos();
    let (mut raxis, normv) = normalize(raxis0);
    if normv < f32::EPSILON {
        if rangle.abs() < std::f32::consts::PI - 0.01 {
            return;
        }
        rangle = std::f32::consts::PI;
        let tmp = xform_dir(m, TRACK_DIRS[(track + 1) % 6]);
        let (r, rl) = normalize(cross(obvec, tmp));
        if rl == 0.0 {
            return;
        }
        raxis = r;
    } else if normv < 0.1 {
        rangle = if rangle > std::f32::consts::FRAC_PI_2 {
            std::f32::consts::PI - normv.asin()
        } else {
            normv.asin()
        };
    }
    let rmat = axis_angle_n_to_m3(raxis, rangle);
    let mut t = mul_m4_m3m4(&rmat, m);
    set_col3(&mut t, 3, obloc);
    *m = t;
}

/// Apply one non-IK constraint to a world-space owner matrix.
pub fn apply_constraint(kind: &ConKind, owner: &mut M4, target: &M4) {
    match *kind {
        ConKind::TrackTo {
            track,
            up,
            target_z,
        } => {
            let size = size4(owner);
            for (c, s) in size.iter().enumerate() {
                let mut col = [0.0f32; 3];
                col[c] = *s;
                set_col3(owner, c, col);
            }
            let vec = sub(loc(owner), loc(target));
            let tot = vectomat(vec, col3(target, 2), track.min(5), up.min(2), target_z);
            *owner = mul_m4_m3m4(&tot, owner);
        }
        ConKind::DampedTrack { track } => {
            damptrack(owner, sub(loc(target), loc(owner)), (track as usize).min(5))
        }
        ConKind::Ik(_) => {}
    }
}

/// Solve an object-level constraint stack (`BKE_constraints_solve` in world space).
pub fn solve_constraints(owner: &M4, stack: &[(ConKind, M4, f32)]) -> M4 {
    let mut m = *owner;
    for (kind, tar, inf) in stack {
        if *inf <= 0.0 || matches!(kind, ConKind::Ik(_)) {
            continue;
        }
        let old = m;
        apply_constraint(kind, &mut m, tar);
        if *inf < 1.0 {
            m = interp4(&old, &m, *inf);
        }
    }
    m
}

struct Eval<'a> {
    rig: &'a Rig,
    ob: M4,
    ob_inv: M4,
    objects: &'a [M4],
    pose: Vec<M4>,
    head: Vec<V3>,
    tail: Vec<V3>,
    done: Vec<bool>,
}

impl Eval<'_> {
    fn target_world(&self, t: &Target) -> M4 {
        match *t {
            Target::Object(i) => self.objects.get(i).copied().unwrap_or(UNIT4),
            Target::Bone { bone, head_tail } => {
                let mut m = self.pose[bone];
                if head_tail >= 0.000001 {
                    set_col3(&mut m, 3, lerp(self.head[bone], self.tail[bone], head_tail));
                }
                mul4(&self.ob, &m)
            }
        }
    }

    fn update_tail(&mut self, i: usize) {
        let b = &self.rig.arm.bones[i];
        self.head[i] = loc(&self.pose[i]);
        self.tail[i] = add(self.head[i], scale(col3(&self.pose[i], 1), b.length));
    }

    /// `BKE_pose_where_is_bone`.
    fn where_is_bone(&mut self, i: usize, chan: &Channel) {
        let arm = &self.rig.arm;
        let b = &arm.bones[i];
        let cm = chan.to_mat4(b.def.connect);
        let bpt = bpt_calc(b, b.parent.map(|p| (&arm.bones[p], &self.pose[p])));
        self.pose[i] = bpt_apply(&bpt, &cm);
        let stack: Vec<Constraint> = self.rig.cons[i]
            .iter()
            .filter(|c| !matches!(c.kind, ConKind::Ik(_)) && c.influence > 0.0)
            .copied()
            .collect();
        if !stack.is_empty() {
            let keep = loc(&self.pose[i]);
            let mut m = mul4(&self.ob, &self.pose[i]);
            for c in &stack {
                let old = m;
                let tar = self.target_world(&c.target);
                apply_constraint(&c.kind, &mut m, &tar);
                if c.influence < 1.0 {
                    m = interp4(&old, &m, c.influence);
                }
            }
            self.pose[i] = mul4(&self.ob_inv, &m);
            if b.def.connect {
                set_col3(&mut self.pose[i], 3, keep);
            }
        }
        self.update_tail(i);
        self.done[i] = true;
    }
}

/// An IK tree: chain bones root..tip and its constraint.
struct Tree {
    chain: Vec<usize>,
    con: Constraint,
    ik: Ik,
}

impl Rig {
    pub fn new(arm: Armature) -> Rig {
        let n = arm.bones.len();
        Rig {
            arm,
            cons: vec![vec![]; n],
        }
    }

    fn ik_trees(&self) -> Result<Vec<Tree>> {
        let mut trees: Vec<Tree> = vec![];
        for (i, cons) in self.cons.iter().enumerate() {
            let Some(con) = cons.iter().find(|c| matches!(c.kind, ConKind::Ik(_))) else {
                continue;
            };
            let ConKind::Ik(ik) = con.kind else { continue };
            let bones = &self.arm.bones;
            let tip = if ik.use_tail {
                i
            } else {
                match bones[i].parent {
                    Some(p) => p,
                    None => continue,
                }
            };
            let mut chain = vec![];
            let mut cur = Some(tip);
            while let Some(c) = cur {
                chain.push(c);
                if chain.len() as u32 == ik.chain || chain.len() > 255 {
                    break;
                }
                cur = bones[c].parent;
            }
            chain.reverse();
            if trees.iter().any(|t| t.chain[0] == chain[0]) {
                return Err(Error::new(
                    "E_RIG_IK",
                    format!(
                        "bone '{}': IK chains sharing the root '{}' (tree IK) are not supported yet",
                        bones[i].def.name, bones[chain[0]].def.name
                    ),
                    "give each IK chain its own root (chain=)",
                ));
            }
            trees.push(Tree {
                chain,
                con: *con,
                ik,
            });
        }
        Ok(trees)
    }

    /// Evaluate the pose (`BKE_pose_where_is`). `ob` is the armature object's world matrix and `objects`
    /// the world matrices of object targets.
    pub fn evaluate(&self, chans: &[Channel], ob: &M4, objects: &[M4]) -> Result<Pose> {
        let n = self.arm.bones.len();
        if chans.len() != n {
            return Err(Error::new(
                "E_RIG_POSE",
                format!("{} channels for {n} bones", chans.len()),
                "pass one channel per bone, in bone order",
            ));
        }
        let mut e = Eval {
            rig: self,
            ob: *ob,
            ob_inv: inv4(ob),
            objects,
            pose: self.arm.bones.iter().map(|b| b.arm_mat).collect(),
            head: vec![[0.0; 3]; n],
            tail: vec![[0.0; 3]; n],
            done: vec![false; n],
        };
        for i in 0..n {
            e.update_tail(i);
        }
        let trees = self.ik_trees()?;
        let mut tree_of: Vec<Option<usize>> = vec![None; n];
        for (k, t) in trees.iter().enumerate() {
            for &c in &t.chain {
                if tree_of[c].is_some() {
                    return Err(Error::new(
                        "E_RIG_IK",
                        format!(
                            "bone '{}' is in two IK chains (tree IK is not supported yet)",
                            self.arm.bones[c].def.name
                        ),
                        "shorten one chain (chain=)",
                    ));
                }
                tree_of[c] = Some(k);
            }
        }
        let bone_ready = |e: &Eval, t: &Target| match *t {
            Target::Bone { bone, .. } => e.done[bone],
            Target::Object(_) => true,
        };
        let mut tree_done = vec![false; trees.len()];
        loop {
            let mut progress = false;
            for i in 0..n {
                if e.done[i] {
                    continue;
                }
                let parent_ok = self.arm.bones[i].parent.is_none_or(|p| e.done[p]);
                if let Some(k) = tree_of[i] {
                    let t = &trees[k];
                    if tree_done[k] || t.chain[0] != i || !parent_ok {
                        continue;
                    }
                    let in_chain = |tg: &Target| matches!(*tg, Target::Bone { bone, .. } if t.chain.contains(&bone));
                    let ready = (in_chain(&t.con.target) || bone_ready(&e, &t.con.target))
                        && t.ik
                            .pole
                            .as_ref()
                            .is_none_or(|p| in_chain(p) || bone_ready(&e, p));
                    if !ready {
                        continue;
                    }
                    self.solve_tree(&mut e, t, chans)?;
                    tree_done[k] = true;
                    progress = true;
                } else if parent_ok && self.cons[i].iter().all(|c| bone_ready(&e, &c.target)) {
                    e.where_is_bone(i, &chans[i]);
                    progress = true;
                }
            }
            if e.done.iter().all(|d| *d) {
                break;
            }
            if !progress {
                let stuck = (0..n).find(|&i| !e.done[i]).unwrap_or(0);
                return Err(Error::new(
                    "E_RIG_CYCLE",
                    format!(
                        "bone '{}' depends on itself through a constraint target",
                        self.arm.bones[stuck].def.name
                    ),
                    "a constraint cannot target its own bone or a child of it",
                ));
            }
        }
        let deform = (0..n)
            .map(|i| mul4(&e.pose[i], &inv4(&self.arm.bones[i].arm_mat)))
            .collect();
        Ok(Pose {
            pose_mat: e.pose,
            head: e.head,
            tail: e.tail,
            deform,
        })
    }

    /// `iksolver_execute_tree`: FK for the chain, solve, then apply the basis changes.
    fn solve_tree(&self, e: &mut Eval, t: &Tree, chans: &[Channel]) -> Result<()> {
        for &c in &t.chain {
            if !e.done[c] {
                e.where_is_bone(c, &chans[c]);
            }
        }
        if t.con.influence <= 0.0 {
            return Ok(());
        }
        let change = self.execute_tree(e, t)?;
        let dmats: Vec<M4> = t
            .chain
            .iter()
            .map(|&c| match self.arm.bones[c].parent {
                Some(p) => mul4(&inv4(&e.pose[p]), &e.pose[c]),
                None => e.pose[c],
            })
            .collect();
        for (a, &c) in t.chain.iter().enumerate() {
            let mut pm = match self.arm.bones[c].parent {
                Some(p) => mul4(&e.pose[p], &dmats[a]),
                None => dmats[a],
            };
            let sc = size4(&pm);
            set_axis_len(&mut pm, 0, sc[1]);
            set_axis_len(&mut pm, 2, sc[1]);
            pm = mul4(&pm, &m4_of(&change[a]));
            let iks = size3(&change[a]);
            set_axis_len(&mut pm, 0, sc[0] * iks[0]);
            set_axis_len(&mut pm, 2, sc[2] * iks[2]);
            e.pose[c] = pm;
            e.update_tail(c);
            e.done[c] = true;
        }
        Ok(())
    }

    /// `execute_posetree`: returns the basis change per chain bone.
    fn execute_tree(&self, e: &Eval, t: &Tree) -> Result<Vec<M3>> {
        let bones = &self.arm.bones;
        let mut segs = vec![];
        for (a, &c) in t.chain.iter().enumerate() {
            let b = &bones[c];
            let r_bonemat = m3_of(&e.pose[c]);
            let r_parmat = match b.parent {
                Some(p) => m3_of(&e.pose[p]),
                None => UNIT3,
            };
            let mut start = match b.parent {
                Some(p) if a > 0 => sub(e.head[c], e.tail[p]),
                _ => [0.0; 3],
            };
            let length = b.length * len(r_bonemat[1]);
            let r_bonemat = normalize3(&r_bonemat);
            let r_parmat = normalize3(&r_parmat);
            let rest_basis = b.bone_mat;
            let irest = transpose3(&b.bone_mat);
            let ipar = inv3(&r_parmat);
            let full = mul3(&ipar, &r_bonemat);
            let basis = mul3(&irest, &full);
            start = mul3v(&ipar, start);
            segs.push(ik::SegmentDef {
                start,
                rest_basis,
                basis,
                length,
                weight: b.def.ik_stiffness.map(|s| {
                    let s = (s as f64).min(1.0 - ik::STRETCH_STIFF_EPS);
                    if s < 0.0 {
                        1.0
                    } else {
                        1.0 - s
                    }
                }),
            });
        }
        let root = t.chain[0];
        let mut rootmat = match bones[root].parent {
            Some(p) => normalize4(&e.pose[p]),
            None => UNIT4,
        };
        set_col3(&mut rootmat, 3, e.head[root]);
        let imat = mul4(&e.ob, &rootmat);
        let goalinv = inv4(&imat);
        let tar = e.target_world(&t.con.target);
        let goal = mul4(&goalinv, &tar);
        let mut goalpos = loc(&goal);
        let mut goalrot = normalize3(&m3_of(&goal));
        let mut pole = None;
        let inf = t.con.influence;
        if let Some(pt) = &t.ik.pole {
            let pm = mul4(&goalinv, &e.target_world(pt));
            pole = Some((loc(&pm), t.ik.pole_angle));
        } else if inf != 1.0 {
            let tip = *t.chain.last().unwrap();
            let mut end_pose = e.pose[tip];
            set_col3(&mut end_pose, 3, e.tail[tip]);
            let wp = mul4(&mul4(&goalinv, &e.ob), &end_pose);
            goalpos = lerp(loc(&wp), goalpos, inf);
            let q = quat_slerp(m3_to_quat(&goalrot), m3_to_quat(&m3_of(&wp)), 1.0 - inf);
            goalrot = quat_to_m3(q);
        }
        let mut change = ik::solve(
            &segs,
            if t.ik.use_position && t.ik.weight != 0.0 {
                Some((goalpos, t.ik.weight))
            } else {
                None
            },
            if t.ik.use_rotation && t.ik.orient_weight != 0.0 {
                Some((goalrot, t.ik.orient_weight))
            } else {
                None
            },
            pole,
            t.ik.iterations,
        );
        if pole.is_some() && inf != 1.0 {
            for c in change.iter_mut() {
                // blend_m3_m3m3(identity, change, influence)
                let sz = size3(c);
                let q = quat_slerp([1.0, 0.0, 0.0, 0.0], m3_to_quat(&normalize3(c)), inf);
                let r = quat_to_m3(q);
                let s = lerp([1.0; 3], sz, inf);
                *c = [scale(r[0], s[0]), scale(r[1], s[1]), scale(r[2], s[2])];
            }
        }
        Ok(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roll_matrix_points_y_along_bone() {
        let m = vec_roll_to_mat3([0.0, 0.0, 1.0], 0.0);
        assert!((m[1][2] - 1.0).abs() < 1e-6);
        let m = vec_roll_to_mat3([0.0, -1.0, 0.0], 0.3);
        assert!((m[1][1] + 1.0).abs() < 1e-6);
    }

    #[test]
    fn rest_pose_is_rest() {
        let mut b = BoneDef::new("b", [0.0, 0.0, 1.0], [0.0, 0.0, 2.0]);
        b.parent = Some("a".into());
        b.connect = true;
        let a = BoneDef::new("a", [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        let rig = Rig::new(Armature::new(vec![a, b]).unwrap());
        let p = rig
            .evaluate(&[Channel::default(), Channel::default()], &UNIT4, &[])
            .unwrap();
        assert!((p.tail[1][2] - 2.0).abs() < 1e-6);
        for d in &p.deform {
            for (c, col) in d.iter().enumerate() {
                for (r, x) in col.iter().enumerate() {
                    assert!((x - UNIT4[c][r]).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn ik_reaches_a_reachable_target() {
        let a = BoneDef::new("a", [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        let mut b = BoneDef::new("b", [0.0, 0.0, 1.0], [0.0, 0.0, 2.0]);
        b.parent = Some("a".into());
        b.connect = true;
        let mut rig = Rig::new(Armature::new(vec![a, b]).unwrap());
        rig.cons[1].push(Constraint {
            kind: ConKind::Ik(Ik::default()),
            target: Target::Object(0),
            influence: 1.0,
        });
        let mut goal = UNIT4;
        set_col3(&mut goal, 3, [1.0, 0.3, 1.2]);
        let p = rig
            .evaluate(&[Channel::default(); 2], &UNIT4, &[goal])
            .unwrap();
        let d = len(sub(p.tail[1], [1.0, 0.3, 1.2]));
        assert!(d < 1e-3, "tail {:?}", p.tail[1]);
    }
}

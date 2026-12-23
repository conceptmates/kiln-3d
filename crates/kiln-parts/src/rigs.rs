// SPDX-License-Identifier: GPL-3.0-or-later
// The biped, quadruped and arm layouts are BoneDry's generators (`build_standard_biped_rig` in
// bonedry-bind/src/biped.rs, `build_quadruped_rig_3d` in bonedry-bind/src/props.rs and the
// `examples/ik_robot_arm.bd` assembly), MIT OR Apache-2.0, Copyright (c) 2026 wrong-nebula, turned
// to kiln's part convention (BoneDry faces +X with left at +Y; kiln parts face -Y with left at +X,
// so (x, y, z) -> (y, -x, z)).

//! Metarigs: rig parts an agent adds, fits to its mesh, binds and poses.
//!
//! `add part=biped_rig` ([`crate::add_part`]) puts an empty `<Rig>` in the scene with one child
//! empty per named landmark (`<Rig>.hips`, `<Rig>.knee_L`, ...) and per control (`<Rig>.target`).
//! The agent moves landmarks onto its mesh like any object. Then:
//!
//! 1. [`fit`]: landmarks to bones (head / tail on landmarks, roll kept close to the template's),
//!    and [`rig_lines`] gives them as kiln-rig `bone` / `ik` lines;
//! 2. [`bind`]: Blender's automatic weights (bone heat, [`kiln_rig::heat`]) for a mesh;
//! 3. pose with [`kiln_rig::Rig`] channels and deform with [`kiln_rig::armature_deform`].
//!
//! Landmark positions are in the rig empty's space (the armature space); the rig empty's world
//! matrix places the armature.

use crate::scene::{AddOpts, Added};
use crate::PartError;
use kiln_ir::{ChangeSet, Id, Kind, Object, Scene, Transform};
use kiln_rig::bmath::{norm, sub, M4, V3};
use kiln_rig::rig::vec_roll_to_mat3;
use kiln_rig::skin::roll_to_vector;
use kiln_rig::{Armature, BoneDef, Weights};
use serde_json::json;
use std::collections::HashMap;

/// A bone between two landmarks.
#[derive(Clone, Copy, Debug)]
pub struct RigBone {
    pub name: &'static str,
    pub parent: Option<&'static str>,
    pub head: &'static str,
    pub tail: &'static str,
    /// Head on the parent's tail.
    pub connect: bool,
}

/// An IK chain ending at `bone`, reaching for a control empty.
#[derive(Clone, Copy, Debug)]
pub struct RigIk {
    pub bone: &'static str,
    pub target: &'static str,
    pub chain: u32,
}

/// A rig template.
#[derive(Clone, Copy, Debug)]
pub struct RigTemplate {
    pub name: &'static str,
    pub desc: &'static str,
    /// Named points in the rig's space, metres, Z-up, front -Y.
    pub landmarks: &'static [(&'static str, V3)],
    pub bones: &'static [RigBone],
    /// Control empties: (name, landmark it starts on).
    pub controls: &'static [(&'static str, &'static str)],
    pub iks: &'static [RigIk],
    /// Bones and landmarks whose names start with this are optional (`tail=on`).
    pub optional: Option<&'static str>,
    /// The same rig with more bones (`full=on`).
    pub full: Option<&'static RigTemplate>,
}

const fn b(
    name: &'static str,
    parent: Option<&'static str>,
    head: &'static str,
    tail: &'static str,
    connect: bool,
) -> RigBone {
    RigBone {
        name,
        parent,
        head,
        tail,
        connect,
    }
}

const BIPED_LM: &[(&str, V3)] = &[
    ("hips", [0.0, 0.0, 0.88]),
    ("spine", [0.0, 0.0, 1.06]),
    ("chest", [0.0, 0.0, 1.28]),
    ("neck", [0.0, 0.0, 1.48]),
    ("head_top", [0.0, 0.0, 1.68]),
    ("hip_L", [0.11, 0.0, 0.88]),
    // the knees a little to the front: a leg that is straight at rest cannot bend for `ik`
    ("knee_L", [0.11, -0.03, 0.46]),
    ("ankle_L", [0.11, 0.0, 0.05]),
    ("toe_L", [0.11, -0.11, 0.04]),
    ("hip_R", [-0.11, 0.0, 0.88]),
    ("knee_R", [-0.11, -0.03, 0.46]),
    ("ankle_R", [-0.11, 0.0, 0.05]),
    ("toe_R", [-0.11, -0.11, 0.04]),
    ("shoulder_L", [0.21, 0.0, 1.38]),
    ("elbow_L", [0.36, 0.0, 1.13]),
    ("wrist_L", [0.48, 0.0, 0.90]),
    ("shoulder_R", [-0.21, 0.0, 1.38]),
    ("elbow_R", [-0.36, 0.0, 1.13]),
    ("wrist_R", [-0.48, 0.0, 0.90]),
    ("tail_base", [0.0, 0.10, 0.90]),
    ("tail_mid", [0.0, 0.32, 0.84]),
    ("tail_tip", [0.0, 0.54, 0.78]),
];

const BIPED_BONES: &[RigBone] = &[
    b("pelvis", None, "hips", "spine", false),
    b("spine", Some("pelvis"), "spine", "chest", true),
    b("chest", Some("spine"), "chest", "neck", true),
    b("head", Some("chest"), "neck", "head_top", true),
    b("thigh_L", Some("pelvis"), "hip_L", "knee_L", false),
    b("shin_L", Some("thigh_L"), "knee_L", "ankle_L", true),
    b("foot_L", Some("shin_L"), "ankle_L", "toe_L", true),
    b("thigh_R", Some("pelvis"), "hip_R", "knee_R", false),
    b("shin_R", Some("thigh_R"), "knee_R", "ankle_R", true),
    b("foot_R", Some("shin_R"), "ankle_R", "toe_R", true),
    b("upper_arm_L", Some("chest"), "shoulder_L", "elbow_L", false),
    b("forearm_L", Some("upper_arm_L"), "elbow_L", "wrist_L", true),
    b("upper_arm_R", Some("chest"), "shoulder_R", "elbow_R", false),
    b("forearm_R", Some("upper_arm_R"), "elbow_R", "wrist_R", true),
    b("tail_1", Some("pelvis"), "tail_base", "tail_mid", false),
    b("tail_2", Some("tail_1"), "tail_mid", "tail_tip", true),
];

/// `full=on`: with a neck, toes and hands.
const BIPED_FULL_LM: &[(&str, V3)] = &[
    ("hips", [0.0, 0.0, 0.88]),
    ("spine", [0.0, 0.0, 1.06]),
    ("chest", [0.0, 0.0, 1.28]),
    ("neck", [0.0, 0.0, 1.48]),
    ("head_top", [0.0, 0.0, 1.68]),
    ("hip_L", [0.11, 0.0, 0.88]),
    // the knees a little to the front: a leg that is straight at rest cannot bend for `ik`
    ("knee_L", [0.11, -0.03, 0.46]),
    ("ankle_L", [0.11, 0.0, 0.05]),
    ("toe_L", [0.11, -0.11, 0.04]),
    ("hip_R", [-0.11, 0.0, 0.88]),
    ("knee_R", [-0.11, -0.03, 0.46]),
    ("ankle_R", [-0.11, 0.0, 0.05]),
    ("toe_R", [-0.11, -0.11, 0.04]),
    ("shoulder_L", [0.21, 0.0, 1.38]),
    ("elbow_L", [0.36, 0.0, 1.13]),
    ("wrist_L", [0.48, 0.0, 0.90]),
    ("shoulder_R", [-0.21, 0.0, 1.38]),
    ("elbow_R", [-0.36, 0.0, 1.13]),
    ("wrist_R", [-0.48, 0.0, 0.90]),
    ("tail_base", [0.0, 0.10, 0.90]),
    ("tail_mid", [0.0, 0.32, 0.84]),
    ("tail_tip", [0.0, 0.54, 0.78]),
    ("skull", [0.0, 0.0, 1.55]),
    ("toe_tip_L", [0.11, -0.17, 0.03]),
    ("toe_tip_R", [-0.11, -0.17, 0.03]),
    ("fingers_L", [0.56, 0.0, 0.75]),
    ("fingers_R", [-0.56, 0.0, 0.75]),
];

const BIPED_FULL_BONES: &[RigBone] = &[
    b("pelvis", None, "hips", "spine", false),
    b("spine", Some("pelvis"), "spine", "chest", true),
    b("chest", Some("spine"), "chest", "neck", true),
    b("neck", Some("chest"), "neck", "skull", true),
    b("head", Some("neck"), "skull", "head_top", true),
    b("thigh_L", Some("pelvis"), "hip_L", "knee_L", false),
    b("shin_L", Some("thigh_L"), "knee_L", "ankle_L", true),
    b("foot_L", Some("shin_L"), "ankle_L", "toe_L", true),
    b("toes_L", Some("foot_L"), "toe_L", "toe_tip_L", true),
    b("thigh_R", Some("pelvis"), "hip_R", "knee_R", false),
    b("shin_R", Some("thigh_R"), "knee_R", "ankle_R", true),
    b("foot_R", Some("shin_R"), "ankle_R", "toe_R", true),
    b("toes_R", Some("foot_R"), "toe_R", "toe_tip_R", true),
    b("upper_arm_L", Some("chest"), "shoulder_L", "elbow_L", false),
    b("forearm_L", Some("upper_arm_L"), "elbow_L", "wrist_L", true),
    b("hand_L", Some("forearm_L"), "wrist_L", "fingers_L", true),
    b("upper_arm_R", Some("chest"), "shoulder_R", "elbow_R", false),
    b("forearm_R", Some("upper_arm_R"), "elbow_R", "wrist_R", true),
    b("hand_R", Some("forearm_R"), "wrist_R", "fingers_R", true),
    b("tail_1", Some("pelvis"), "tail_base", "tail_mid", false),
    b("tail_2", Some("tail_1"), "tail_mid", "tail_tip", true),
];

const QUAD_LM: &[(&str, V3)] = &[
    ("hips", [0.0, 0.28, 0.62]),
    ("spine", [0.0, 0.14, 0.63]),
    ("chest", [0.0, -0.14, 0.65]),
    ("neck", [0.0, -0.38, 0.72]),
    ("head", [0.0, -0.54, 0.85]),
    ("snout", [0.0, -0.74, 0.88]),
    ("tail_base", [0.0, 0.42, 0.63]),
    ("tail_mid", [0.0, 0.66, 0.65]),
    ("tail_tip", [0.0, 0.89, 0.66]),
    ("shoulder_FL", [0.14, -0.32, 0.60]),
    ("knee_FL", [0.14, -0.32, 0.32]),
    ("paw_FL", [0.14, -0.32, 0.04]),
    ("shoulder_FR", [-0.14, -0.32, 0.60]),
    ("knee_FR", [-0.14, -0.32, 0.32]),
    ("paw_FR", [-0.14, -0.32, 0.04]),
    ("hip_BL", [0.14, 0.30, 0.59]),
    ("knee_BL", [0.14, 0.30, 0.32]),
    ("paw_BL", [0.14, 0.30, 0.04]),
    ("hip_BR", [-0.14, 0.30, 0.59]),
    ("knee_BR", [-0.14, 0.30, 0.32]),
    ("paw_BR", [-0.14, 0.30, 0.04]),
];

const QUAD_BONES: &[RigBone] = &[
    b("pelvis", None, "hips", "spine", false),
    b("spine", Some("pelvis"), "spine", "chest", true),
    b("chest", Some("spine"), "chest", "neck", true),
    b("neck", Some("chest"), "neck", "head", true),
    b("head", Some("neck"), "head", "snout", true),
    b("tail_1", Some("pelvis"), "tail_base", "tail_mid", false),
    b("tail_2", Some("tail_1"), "tail_mid", "tail_tip", true),
    b("thigh_FL", Some("chest"), "shoulder_FL", "knee_FL", false),
    b("shin_FL", Some("thigh_FL"), "knee_FL", "paw_FL", true),
    b("thigh_FR", Some("chest"), "shoulder_FR", "knee_FR", false),
    b("shin_FR", Some("thigh_FR"), "knee_FR", "paw_FR", true),
    b("thigh_BL", Some("pelvis"), "hip_BL", "knee_BL", false),
    b("shin_BL", Some("thigh_BL"), "knee_BL", "paw_BL", true),
    b("thigh_BR", Some("pelvis"), "hip_BR", "knee_BR", false),
    b("shin_BR", Some("thigh_BR"), "knee_BR", "paw_BR", true),
];

/// A bird on its feet with its wings out, 1 m from tip to tip. The bones of legs and wings have the names of a biped.
const BIRD_LM: &[(&str, V3)] = &[
    ("rump", [0.0, 0.10, 0.20]),
    ("breast", [0.0, -0.12, 0.22]),
    ("neck_top", [0.0, -0.20, 0.27]),
    ("beak", [0.0, -0.29, 0.27]),
    ("tail_tip", [0.0, 0.30, 0.20]),
    ("shoulder_L", [0.05, -0.08, 0.23]),
    ("elbow_L", [0.17, -0.05, 0.23]),
    ("wrist_L", [0.31, -0.09, 0.23]),
    ("wingtip_L", [0.50, -0.02, 0.23]),
    ("shoulder_R", [-0.05, -0.08, 0.23]),
    ("elbow_R", [-0.17, -0.05, 0.23]),
    ("wrist_R", [-0.31, -0.09, 0.23]),
    ("wingtip_R", [-0.50, -0.02, 0.23]),
    ("hip_L", [0.03, 0.04, 0.17]),
    ("knee_L", [0.03, 0.0, 0.10]),
    ("ankle_L", [0.03, 0.04, 0.02]),
    ("toe_L", [0.03, -0.03, 0.012]),
    ("hip_R", [-0.03, 0.04, 0.17]),
    ("knee_R", [-0.03, 0.0, 0.10]),
    ("ankle_R", [-0.03, 0.04, 0.02]),
    ("toe_R", [-0.03, -0.03, 0.012]),
];

const BIRD_BONES: &[RigBone] = &[
    b("body", None, "rump", "breast", false),
    b("neck", Some("body"), "breast", "neck_top", true),
    b("head", Some("neck"), "neck_top", "beak", true),
    b("tail", Some("body"), "rump", "tail_tip", false),
    b("upper_arm_L", Some("body"), "shoulder_L", "elbow_L", false),
    b("forearm_L", Some("upper_arm_L"), "elbow_L", "wrist_L", true),
    b("hand_L", Some("forearm_L"), "wrist_L", "wingtip_L", true),
    b("upper_arm_R", Some("body"), "shoulder_R", "elbow_R", false),
    b("forearm_R", Some("upper_arm_R"), "elbow_R", "wrist_R", true),
    b("hand_R", Some("forearm_R"), "wrist_R", "wingtip_R", true),
    b("thigh_L", Some("body"), "hip_L", "knee_L", false),
    b("shin_L", Some("thigh_L"), "knee_L", "ankle_L", true),
    b("foot_L", Some("shin_L"), "ankle_L", "toe_L", true),
    b("thigh_R", Some("body"), "hip_R", "knee_R", false),
    b("shin_R", Some("thigh_R"), "knee_R", "ankle_R", true),
    b("foot_R", Some("shin_R"), "ankle_R", "toe_R", true),
];

const ARM_LM: &[(&str, V3)] = &[
    ("base", [0.0, 0.0, 0.0]),
    ("yaw", [0.0, 0.0, 0.06]),
    ("elbow", [0.0, 0.0, 0.30]),
    ("wrist", [0.0, -0.24, 0.30]),
    ("tip", [0.0, -0.38, 0.30]),
];

const ARM_BONES: &[RigBone] = &[
    b("base", None, "base", "yaw", false),
    b("shoulder", Some("base"), "yaw", "elbow", true),
    b("elbow", Some("shoulder"), "elbow", "wrist", true),
    b("wrist", Some("elbow"), "wrist", "tip", true),
];

const BIPED_FULL: RigTemplate = RigTemplate {
    name: "biped_rig",
    desc: "biped metarig with neck, hands and toes",
    landmarks: BIPED_FULL_LM,
    bones: BIPED_FULL_BONES,
    controls: &[],
    iks: &[],
    optional: Some("tail"),
    full: None,
};

/// The metarig pack.
pub const RIGS: &[RigTemplate] = &[
    RigTemplate {
        name: "biped_rig",
        desc: "biped metarig: spine, head, legs, arms (BoneDry)",
        landmarks: BIPED_LM,
        bones: BIPED_BONES,
        controls: &[],
        iks: &[],
        optional: Some("tail"),
        full: Some(&BIPED_FULL),
    },
    RigTemplate {
        name: "quadruped_rig",
        desc: "four-legged metarig with neck and tail (BoneDry)",
        landmarks: QUAD_LM,
        bones: QUAD_BONES,
        controls: &[],
        iks: &[],
        optional: None,
        full: None,
    },
    RigTemplate {
        name: "bird_rig",
        desc: "bird metarig: body, neck, wings of three bones, tail, legs (for move flap, walk)",
        landmarks: BIRD_LM,
        bones: BIRD_BONES,
        controls: &[],
        iks: &[],
        optional: None,
        full: None,
    },
    RigTemplate {
        name: "arm_rig",
        desc: "3-joint IK arm reaching for <Rig>.target (BoneDry)",
        landmarks: ARM_LM,
        bones: ARM_BONES,
        controls: &[("target", "tip")],
        iks: &[RigIk {
            bone: "wrist",
            target: "target",
            chain: 3,
        }],
        optional: None,
        full: None,
    },
];

/// A metarig by name.
pub fn find_rig(name: &str) -> Option<&'static RigTemplate> {
    let n = name.trim().to_ascii_lowercase().replace('-', "_");
    RIGS.iter().find(|r| r.name == n)
}

impl RigTemplate {
    fn keep(&self, name: &str, with_optional: bool) -> bool {
        with_optional || self.optional.is_none_or(|p| !name.starts_with(p))
    }

    /// Landmarks used (optional ones only with `with_optional`).
    pub fn landmarks(&self, with_optional: bool) -> Vec<(&'static str, V3)> {
        self.landmarks
            .iter()
            .filter(|(n, _)| self.keep(n, with_optional))
            .copied()
            .collect()
    }

    /// Bones used.
    pub fn bones(&self, with_optional: bool) -> Vec<RigBone> {
        self.bones
            .iter()
            .filter(|b| self.keep(b.name, with_optional))
            .copied()
            .collect()
    }

    /// The switches it takes, all off by default.
    pub fn switches(&self) -> Vec<&'static str> {
        self.optional.into_iter().chain(self.full.map(|_| "full")).collect()
    }

    fn landmark(&self, name: &str) -> V3 {
        self.landmarks
            .iter()
            .find(|(n, _)| *n == name)
            .map(|l| l.1)
            .unwrap_or([0.0; 3])
    }
}

fn err(code: &'static str, msg: impl Into<String>, hint: impl Into<String>) -> PartError {
    PartError::new(code, msg, hint)
}

/// `tail=on|off full=on|off` (biped only).
fn parse_kv(t: &RigTemplate, kv: &[(String, String)]) -> Result<(bool, bool), PartError> {
    let (mut opt, mut full) = (false, false);
    for (k, v) in kv {
        match t.switches().iter().position(|p| *p == k.as_str()) {
            Some(i) => {
                *(if t.switches()[i] == "full" { &mut full } else { &mut opt }) = match v.as_str() {
                    "on" | "true" | "1" => true,
                    "off" | "false" | "0" => false,
                    _ => return Err(err("bad_value", format!("{k}={v}"), "use on or off")),
                }
            }
            _ => {
                return Err(err(
                    "unknown_param",
                    format!("{} has no param '{k}'", t.name),
                    match t.switches().as_slice() {
                        [] => "no params; size it with --scale".into(),
                        s => format!("params: {}=on|off", s.join("=on|off ")),
                    },
                ))
            }
        }
    }
    Ok((opt, full))
}

/// Add a metarig as one transaction: the rig empty and its landmark and control empties.
pub fn add_rig(
    scene: &mut Scene,
    t: &RigTemplate,
    kv: &[(String, String)],
    opts: &AddOpts,
) -> Result<Added, PartError> {
    let (with_opt, full) = parse_kv(t, kv)?;
    let t = t.full.filter(|_| full).unwrap_or(t);
    if !opts.mats.is_empty() {
        return Err(err(
            "unknown_slot",
            format!("{} has no material slots", t.name),
            "",
        ));
    }
    let idx = scene.index();
    let name = match &opts.name {
        Some(n) => {
            if idx.find(Kind::Object, n).is_some() {
                return Err(err(
                    "name_taken",
                    format!("object '{n}' already exists"),
                    "pick another --name, or omit it for an automatic one",
                ));
            }
            n.clone()
        }
        None => {
            let base = t.name.trim_end_matches("_rig");
            let base = format!("{}{}", base[..1].to_ascii_uppercase(), &base[1..]);
            (1..)
                .map(|i| {
                    if i == 1 {
                        base.clone()
                    } else {
                        format!("{base}_{i}")
                    }
                })
                .find(|n| idx.find(Kind::Object, n).is_none())
                .unwrap_or(base)
        }
    };
    let parent = match &opts.parent {
        Some(pn) => Some(
            idx.find(Kind::Object, pn)
                .ok_or_else(|| err("unknown_parent", format!("no object '{pn}'"), ""))?,
        ),
        None => None,
    };
    let lms = t.landmarks(with_opt);
    let mut kids: Vec<(String, V3)> = lms
        .iter()
        .map(|(n, p)| (format!("{name}.{n}"), *p))
        .collect();
    kids.extend(
        t.controls
            .iter()
            .map(|(c, at)| (format!("{name}.{c}"), t.landmark(at))),
    );
    for (k, _) in &kids {
        if idx.find(Kind::Object, k).is_some() {
            return Err(err(
                "name_taken",
                format!("object '{k}' already exists"),
                "",
            ));
        }
    }
    let mut tx = scene.begin();
    let mut root = Object::new(Id(0), &name);
    root.parent = parent;
    root.xf = Transform {
        pos: opts.pos,
        rot: opts.rot_deg.map(|d| d.to_radians()),
        scale: opts.scale,
    };
    let mut info = json!({"part": t.name, "optional": with_opt});
    if full {
        info["full"] = json!(true);
    }
    root.extras.insert("rig".into(), info);
    let rid = tx
        .add_object(root)
        .map_err(|e| err("scene", e.to_string(), ""))?;
    for (k, p) in &kids {
        let mut o = Object::new(Id(0), k);
        o.parent = Some(rid);
        o.xf.pos = *p;
        tx.add_object(o)
            .map_err(|e| err("scene", e.to_string(), ""))?;
    }
    let changes: ChangeSet = tx.commit().map_err(|v| {
        err(
            "scene",
            v.iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join("; "),
            "",
        )
    })?;
    Ok(Added {
        object: rid,
        name,
        mesh: Id(0),
        mesh_name: String::new(),
        mesh_reused: false,
        glb: String::new(),
        glb_cached: false,
        slot_mats: vec![],
        mats_created: vec![],
        rig: Some((t.name.to_string(), lms.len(), t.controls.len())),
        step: None,
        changes,
    })
}

/// A rig as found in a scene: its template, landmark positions (rig space) and world matrix.
#[derive(Clone, Debug)]
pub struct SceneRig {
    pub name: String,
    pub template: &'static RigTemplate,
    pub with_optional: bool,
    pub landmarks: HashMap<String, V3>,
    /// The rig empty's world matrix (kiln-rig layout: `m[col][row]`).
    pub world: M4,
}

/// Read a rig added by [`add_rig`] back from `scene` (after the agent moved its landmarks).
pub fn scene_rig(scene: &Scene, rig: &str) -> Result<SceneRig, PartError> {
    let o = scene
        .objects
        .iter()
        .find(|o| o.name == rig)
        .ok_or_else(|| err("unknown_object", format!("no object '{rig}'"), ""))?;
    let info = o.extras.get("rig").ok_or_else(|| {
        err(
            "not_a_rig",
            format!("'{rig}' is not a rig"),
            "add one with `add <scene> biped_rig`",
        )
    })?;
    let part = info["part"].as_str().unwrap_or("");
    let template =
        find_rig(part).ok_or_else(|| err("unknown_part", format!("no rig '{part}'"), ""))?;
    let template = template.full.filter(|_| info["full"].as_bool() == Some(true)).unwrap_or(template);
    let with_optional = info["optional"].as_bool().unwrap_or(false);
    let prefix = format!("{rig}.");
    let mut landmarks = HashMap::new();
    for c in scene.objects.iter().filter(|c| c.parent == Some(o.id)) {
        if let Some(n) = c.name.strip_prefix(&prefix) {
            landmarks.insert(n.to_string(), c.xf.pos);
        }
    }
    let w = scene.world_matrices()[&o.id];
    let mut world = [[0.0f32; 4]; 4];
    for (c, col) in world.iter_mut().enumerate() {
        for (r, v) in col.iter_mut().enumerate() {
            *v = w[r][c] as f32;
        }
    }
    Ok(SceneRig {
        name: rig.into(),
        template,
        with_optional,
        landmarks,
        world,
    })
}

/// Landmarks to bones. Each bone's roll keeps its Z axis as close as possible to the template's,
/// so moved landmarks do not twist the rig.
pub fn fit(
    t: &RigTemplate,
    landmarks: &HashMap<String, V3>,
    with_optional: bool,
) -> Result<Vec<BoneDef>, PartError> {
    let get = |n: &str| {
        landmarks.get(n).copied().ok_or_else(|| {
            err(
                "missing_landmark",
                format!("landmark '{n}' is missing"),
                "landmarks are the rig's child empties; re-add the rig",
            )
        })
    };
    let mut out = Vec::new();
    for rb in t.bones(with_optional) {
        let (h, tl) = (get(rb.head)?, get(rb.tail)?);
        if h == tl {
            return Err(err(
                "landmarks_coincide",
                format!(
                    "bone {}: landmarks {} and {} are at the same point",
                    rb.name, rb.head, rb.tail
                ),
                "move one of them",
            ));
        }
        let zref = vec_roll_to_mat3(sub(t.landmark(rb.tail), t.landmark(rb.head)), 0.0)[2];
        let mut d = BoneDef::new(rb.name, h, tl);
        d.roll = roll_to_vector(h, tl, norm(zref));
        if d.roll.abs() < 1e-6 {
            d.roll = 0.0; // float noise of an unmoved axis
        }
        d.parent = rb.parent.map(String::from);
        d.connect = rb.connect
            && rb
                .parent
                .is_some_and(|p| t.bones.iter().any(|pb| pb.name == p && pb.tail == rb.head));
        out.push(d);
    }
    Ok(out)
}

/// kiln-rig `bone` and `ik` lines for fitted bones; IK targets are the rig's control empties.
pub fn rig_lines(rig: &str, t: &RigTemplate, bones: &[BoneDef]) -> String {
    let mut s = kiln_rig::bone_lines(bones);
    for ik in t.iks {
        s.push_str(&format!(
            "ik {} target={rig}.{} chain={}\n",
            ik.bone, ik.target, ik.chain
        ));
    }
    s
}

/// Bind a mesh to fitted bones with Blender's automatic weights. `verts` are world positions,
/// `polys` the mesh's faces, `arm_world` the rig empty's world matrix. Bone indices of the
/// weights follow the returned armature.
pub fn bind(
    bones: &[BoneDef],
    arm_world: &M4,
    verts: &[V3],
    polys: &[Vec<u32>],
) -> Result<(Armature, Weights), PartError> {
    let arm = Armature::new(bones.to_vec()).map_err(|e| err(e.code, e.msg, e.hint))?;
    let tris = kiln_rig::triangulate(verts, polys);
    let w = kiln_rig::auto_weights(&arm, arm_world, verts, &tris)
        .map_err(|e| err(e.code, e.msg, e.hint))?;
    Ok((arm, w))
}

/// A mesh object's triangles in world space, welded by exact position (split normals / UV seams
/// would otherwise cut the heat flow), ready for [`bind`].
#[derive(Clone, Debug, Default)]
pub struct BindMesh {
    pub verts: Vec<V3>,
    pub polys: Vec<Vec<u32>>,
    /// Per primitive, per original vertex: its welded index.
    pub remap: Vec<Vec<u32>>,
}

/// Load a mesh object of `scene` (GLB reference or inline data) for binding.
pub fn scene_mesh(
    scene: &Scene,
    project: &std::path::Path,
    obj: &str,
) -> Result<BindMesh, PartError> {
    use kiln_ir::{MeshSrc, ObjKind};
    let o = scene
        .objects
        .iter()
        .find(|o| o.name == obj)
        .ok_or_else(|| err("unknown_object", format!("no object '{obj}'"), ""))?;
    let ObjKind::Mesh(mi) = &o.kind else {
        return Err(err(
            "not_a_mesh",
            format!("'{obj}' is not a mesh object"),
            "",
        ));
    };
    let mesh = scene
        .meshes
        .iter()
        .find(|m| m.id == mi.mesh)
        .ok_or_else(|| err("scene", format!("'{obj}': mesh missing"), ""))?;
    let data = match &mesh.src {
        MeshSrc::Ref(r) => {
            let mut a = kiln_io::glb::Assets::new(project);
            kiln_io::load::mesh_data(&mut a, r)
                .map_err(|e| err("io", format!("{}#{}: {e}", r.file, r.frag), ""))?
        }
        MeshSrc::Inline(d) => (**d).clone(),
        MeshSrc::Prim(_) => {
            return Err(err(
                "unsupported",
                format!("'{obj}' is a procedural primitive"),
                "bind meshes from GLB files or parts",
            ))
        }
    };
    let w = scene.world_matrices()[&o.id];
    let mut out = BindMesh::default();
    let mut at: HashMap<[u32; 3], u32> = HashMap::new();
    for p in &data.prims {
        if p.mode != 4 {
            continue;
        }
        let mut map = Vec::with_capacity(p.positions.len());
        for v in &p.positions {
            let q = kiln_ir::math::mat4_point(&w, [v[0] as f64, v[1] as f64, v[2] as f64]);
            let q = [q[0] as f32, q[1] as f32, q[2] as f32];
            let k = q.map(f32::to_bits);
            let i = *at.entry(k).or_insert_with(|| {
                out.verts.push(q);
                (out.verts.len() - 1) as u32
            });
            map.push(i);
        }
        let idx: Vec<u32> = if p.indices.is_empty() {
            (0..p.positions.len() as u32).collect()
        } else {
            p.indices.clone()
        };
        for t in idx.as_chunks::<3>().0 {
            let f: Vec<u32> = t.iter().map(|&i| map[i as usize]).collect();
            if f[0] != f[1] && f[1] != f[2] && f[0] != f[2] {
                out.polys.push(f);
            }
        }
        out.remap.push(map);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_are_consistent() {
        for t in RIGS {
            for b in t.bones {
                assert!(
                    t.landmarks.iter().any(|l| l.0 == b.head),
                    "{} {}",
                    t.name,
                    b.head
                );
                assert!(
                    t.landmarks.iter().any(|l| l.0 == b.tail),
                    "{} {}",
                    t.name,
                    b.tail
                );
            }
            let lm: HashMap<String, V3> = t
                .landmarks
                .iter()
                .map(|(n, p)| (n.to_string(), *p))
                .collect();
            let bones = fit(t, &lm, true).unwrap();
            // Rest landmarks give the template's own bones: roll 0.
            assert!(bones.iter().all(|b| b.roll.abs() < 1e-5), "{}", t.name);
            Armature::new(bones).unwrap();
        }
    }

    #[test]
    fn add_move_fit_bind_pose() {
        use kiln_ir::{Mesh, MeshData, MeshInst, MeshSrc, ObjKind, PrimData};
        let mut s = Scene::new("t");
        // A closed box column along the arm's reach (-Y), 0.4 long, 6 rings.
        let mut pd = PrimData::default();
        for r in 0..6 {
            let y = -0.38 * r as f32 / 5.0;
            for (x, z) in [(-0.03, 0.27), (0.03, 0.27), (0.03, 0.33), (-0.03, 0.33)] {
                pd.positions.push([x, y, z]);
            }
        }
        for r in 0..5u32 {
            for k in 0..4u32 {
                let (a, b) = (r * 4 + k, r * 4 + (k + 1) % 4);
                pd.indices.extend([a, b, b + 4, a, b + 4, a + 4]);
            }
        }
        pd.indices
            .extend([0, 2, 1, 0, 3, 2, 20, 21, 22, 20, 22, 23]);
        let mut tx = s.begin();
        let mid = tx
            .add_mesh(Mesh {
                id: Id(0),
                name: "m".into(),
                src: MeshSrc::Inline(Box::new(MeshData { prims: vec![pd] })),
                mats: vec![],
                targets: vec![],
                extras: Default::default(),
            })
            .unwrap();
        let mut o = Object::new(Id(0), "Body");
        o.kind = ObjKind::Mesh(MeshInst {
            mesh: mid,
            skin: None,
            morph: vec![],
            outline: None,
        });
        tx.add_object(o).unwrap();
        tx.commit().unwrap();
        let dir = std::env::temp_dir();
        let a = crate::add_part(&mut s, &dir, "arm_rig", &[], &AddOpts::default()).unwrap();
        assert_eq!(a.name, "Arm");
        assert!(a
            .summary(s.rev)
            .contains("rig=arm_rig landmarks=5 controls=1"));
        // Move the elbow landmark up 2 cm, as an agent would.
        let el = s.objects.iter().find(|o| o.name == "Arm.elbow").unwrap();
        let (id, mut xf) = (el.id, el.xf);
        xf.pos[2] += 0.02;
        let mut tx = s.begin();
        tx.set_xf(id, xf).unwrap();
        tx.commit().unwrap();
        let r = scene_rig(&s, "Arm").unwrap();
        let bones = fit(r.template, &r.landmarks, false).unwrap();
        assert!((bones[2].head[2] - 0.32).abs() < 1e-6);
        let lines = rig_lines("Arm", r.template, &bones);
        assert!(
            lines.ends_with("ik wrist target=Arm.target chain=3\n"),
            "{lines}"
        );
        let mut doc = kiln_rig::RigDoc::default();
        for (i, l) in lines.lines().enumerate() {
            assert!(doc.parse_line(l, i + 1).unwrap(), "{l}");
        }
        let m = scene_mesh(&s, &dir, "Body").unwrap();
        assert_eq!(m.verts.len(), 24);
        let (arm, w) = bind(&bones, &r.world, &m.verts, &m.polys).unwrap();
        // The far ring follows the wrist, the near ring the elbow.
        let elbow = arm.find("elbow").unwrap() as u32;
        let wrist = arm.find("wrist").unwrap() as u32;
        let wt = |v: usize, b: u32| w[v].iter().find(|e| e.0 == b).map_or(0.0, |e| e.1);
        assert!(wt(22, wrist) > 0.9, "{:?}", w[22]);
        assert!(wt(5, elbow) > 0.9, "{:?}", w[5]);
        // Pose: bend the elbow 90 degrees; the tip ring swings, the ring at the elbow barely moves.
        let mut ch = vec![kiln_rig::Channel::default(); arm.bones.len()];
        ch[elbow as usize].rot = kiln_rig::Rot::Euler(
            [90f32.to_radians(), 0.0, 0.0],
            kiln_rig::bmath::EulerOrder::Xyz,
        );
        let pose = kiln_rig::Rig::new(arm)
            .evaluate(&ch, &r.world, &[])
            .unwrap();
        let p = kiln_rig::armature_deform(&m.verts, &w, &pose, &kiln_rig::bmath::inv4(&r.world));
        let moved = |v: usize| kiln_rig::bmath::len(sub(p[v], m.verts[v]));
        assert!(
            moved(22) > 0.1 && moved(1) < 0.25 * moved(22),
            "{} {}",
            moved(1),
            moved(22)
        );
        // Errors stay structured.
        assert_eq!(
            crate::add_part(
                &mut s,
                &dir,
                "biped_rig",
                &[("tial".into(), "on".into())],
                &AddOpts::default()
            )
            .unwrap_err()
            .code,
            "unknown_param"
        );
    }

    #[test]
    fn mirrored_sides_match() {
        for (n, p) in BIPED_LM.iter().chain(QUAD_LM) {
            for (a, b) in [("_L", "_R"), ("_FL", "_FR"), ("_BL", "_BR")] {
                if let Some(base) = n.strip_suffix(a) {
                    let other = format!("{base}{b}");
                    let q = BIPED_LM
                        .iter()
                        .chain(QUAD_LM)
                        .find(|l| l.0 == other)
                        .map(|l| l.1)
                        .unwrap();
                    assert_eq!([-p[0], p[1], p[2]], q, "{n}");
                }
            }
        }
    }
}

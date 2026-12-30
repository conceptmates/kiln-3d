//! The skeleton: Kiln's bones on the joints of the model, and which bone moves which point.
use crate::geo::*;
use crate::model::Model;
use crate::person::Body;

/// Which bones move a point, and how much of it each.
pub type Bind = [(u32, f32); 4];

pub struct Bone {
    pub name: String,
    /// The bone it hangs on.
    pub up: Option<usize>,
    pub head: V,
    pub tail: V,
}

pub struct Rig {
    pub bones: Vec<Bone>,
    /// The bone of each joint of the model.
    of: Vec<u32>,
}

/// What a joint of the model is called in Kiln: the names walks, poses and retargeted motion look for.
pub fn name(joint: &str) -> String {
    let (n, side) = joint.strip_prefix("left_").map(|n| (n, "_L")).or_else(|| joint.strip_prefix("right_").map(|n| (n, "_R"))).unwrap_or((joint, ""));
    let n = match n.strip_prefix("hand_").unwrap_or(n) {
        "hips" => "pelvis",
        "spine_1" => "spine",
        "spine_3" => "chest",
        "arm" => "upper_arm",
        "elbow" => "forearm",
        "leg" => "thigh",
        "knee" => "shin",
        "toe_base" => "toes",
        n => n,
    };
    format!("{n}{side}")
}

impl Rig {
    /// `fingers`: a bone for each part of a finger; without them they go with the hand.
    pub fn new(m: &Model, b: &Body, fingers: bool) -> Rig {
        let n = m.names.len();
        let finger = |i: usize| m.names[i].contains("_hand_");
        // the last joint of a finger is its tip
        let tip = |i: usize| finger(i) && m.names[i].ends_with("_4");
        let up = |i: usize| Some(m.up[i] as usize).filter(|u| *u != i);
        let mut of = vec![0u32; n];
        let mut bones: Vec<Bone> = vec![];
        for i in 0..n {
            if finger(i) && !fingers || tip(i) {
                of[i] = of[m.up[i] as usize];
                continue;
            }
            of[i] = bones.len() as u32;
            // the joint its tail lies on
            let joint = m.names[i].as_str();
            let to = match joint {
                "hips" => Some("spine_1".to_string()),
                "spine_3" => Some("neck".into()),
                j if j.ends_with("_hand") => Some(format!("{j}_middle_1")),
                _ => (0..n).find(|k| up(*k) == Some(i) && !m.names[*k].ends_with("_eye")).map(|k| m.names[k].clone()),
            };
            let (mut head, eye) = (b.j[i], joint.ends_with("_eye"));
            if eye {
                head = b.eyes[usize::from(joint.starts_with("right"))].0;
            }
            let tail = match to {
                Some(t) => b.j[m.joint(&t)],
                None if joint == "head" => add(head, [0.0, 0.0, 0.18]),
                None if eye => add(head, [0.0, 0.0, 0.02]),
                None => {
                    // toes: the way they came, level
                    let d = sub(head, b.j[m.up[i] as usize]);
                    on(head, unit([d[0], d[1], 0.0]), 0.06)
                }
            };
            bones.push(Bone { name: name(joint), up: up(i).map(|u| of[u] as usize), head, tail });
        }
        Rig { bones, of }
    }

    /// The bones of a point that goes with these joints.
    pub fn bind(&self, b: &Bind) -> Bind {
        let mut o: Bind = [(0, 0.0); 4];
        let mut n = 0;
        for (j, w) in b.iter().filter(|b| b.1 > 0.0) {
            let bone = self.of[*j as usize];
            match o[..n].iter_mut().find(|o| o.0 == bone) {
                Some(o) => o.1 += w,
                None => (o[n], n) = ((bone, *w), n + 1),
            }
        }
        o.sort_by(|a, b| b.1.total_cmp(&a.1));
        o
    }

    /// The lines of the bones, with `%` for the name of the person.
    pub fn lines(&self) -> String {
        // a tenth of a millimetre, as short as it can be written
        let p = |v: V| v.map(|v| { let t = format!("{v:.4}"); match t.trim_end_matches('0').trim_end_matches('.') { "-0" => "0".into(), t => t.to_string() } }).join(",");
        self.bones.iter().map(|b| format!("bone %.{} head={} tail={}{}\n", b.name, p(b.head), p(b.tail), b.up.map_or(String::new(), |u| format!(" parent={}", self.bones[u].name)))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::name;

    #[test]
    fn joints_have_the_names_kiln_walks_with() {
        let is = ["hips", "spine_1", "spine_2", "spine_3", "neck", "head", "left_eye", "right_arm", "left_elbow", "right_leg", "left_knee", "left_foot", "right_toe_base", "left_hand", "left_hand_index_2"].map(name);
        assert_eq!(is, ["pelvis", "spine", "spine_2", "chest", "neck", "head", "eye_L", "upper_arm_R", "forearm_L", "thigh_R", "shin_L", "foot_L", "toes_R", "hand_L", "index_2_L"]);
    }
}

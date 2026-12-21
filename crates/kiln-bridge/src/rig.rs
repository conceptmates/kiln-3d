//! Rig lines in Blender: an armature object from the `bone` lines, its rest-time pose, bone
//! constraints and bone keys (`pose ... frame=`), Armature modifiers on `armature=` meshes (vertex
//! groups from the skin weights, named by joint), bone parenting (`bone=`) and object Track To /
//! Damped Track (`con <obj>`). Blender then poses and deforms them itself.
use kiln_ir::{Object, Scene};
use kiln_rig::bmath::EulerOrder;
use kiln_rig::{ConKind, InheritScale, Rot};
use serde_json::{json, Map, Value};

/// Mesh extras key with the joint names of an inline skinned mesh (its vertex groups).
pub const JOINTS: &str = "kiln_joints";

fn order(o: EulerOrder) -> &'static str {
    match o {
        EulerOrder::Xyz => "XYZ",
        EulerOrder::Xzy => "XZY",
        EulerOrder::Yxz => "YXZ",
        EulerOrder::Yzx => "YZX",
        EulerOrder::Zxy => "ZXY",
        EulerOrder::Zyx => "ZYX",
    }
}

fn inherit(s: InheritScale) -> &'static str {
    match s {
        InheritScale::Full => "FULL",
        InheritScale::FixShear => "FIX_SHEAR",
        InheritScale::Aligned => "ALIGNED",
        InheritScale::Average => "AVERAGE",
        InheritScale::None => "NONE",
        InheritScale::NoneLegacy => "NONE_LEGACY",
    }
}

/// Blender rotation mode and value of a channel rotation: (mode, key, value).
fn rot(r: &Rot) -> (&'static str, &'static str, Value) {
    match r {
        Rot::Euler(e, o) => (order(*o), "rot", json!(e)),
        Rot::Quat(q) => ("QUATERNION", "quat", json!(q)),
        Rot::AxisAngle(ax, an) => ("AXIS_ANGLE", "aa", json!([an, ax[0], ax[1], ax[2]])),
    }
}

/// The `armature` call's bone list.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nobj Rig\nbone Rig.a head=0,0,0 tail=0,0,1 roll=90\nbone Rig.b head=0,0,1 tail=0,0,2 parent=a connect\n").unwrap();
/// let b = kiln_bridge::rig::bones(&s.objects[0]).unwrap();
/// assert_eq!(b[1]["parent"], "a");
/// assert!((b[0]["roll"].as_f64().unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-6);
/// assert_eq!(b[1]["inherit_scale"], "FULL");
/// ```
pub fn bones(o: &Object) -> Result<Value, String> {
    let d = kiln_lang::rig::doc(&o.rig).map_err(|e| e.to_string())?;
    Ok(Value::Array(
        d.bones
            .iter()
            .map(|b| {
                json!({"name": b.name, "head": b.head, "tail": b.tail, "roll": b.roll,
                    "parent": b.parent, "connect": b.connect, "inherit_rotation": b.inherit_rotation,
                    "inherit_scale": inherit(b.inherit_scale), "local_location": b.local_location,
                    "deform": b.deform})
            })
            .collect(),
    ))
}

/// Target of a constraint on armature `arm`: a bone of it (armature + subtarget) or an object.
fn target(arm: &str, bone_names: &[String], t: &str, s: &Scene) -> (String, String) {
    if bone_names.iter().any(|b| b == t) {
        return (arm.to_string(), t.to_string());
    }
    if s.objects.iter().any(|o| o.name == t) {
        return (t.to_string(), String::new());
    }
    // `Arm.bone` of another armature
    match kiln_lang::rig::split(t, |n| s.objects.iter().any(|o| o.name == n)) {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (t.to_string(), String::new()),
    }
}

fn con(kind: &ConKind, influence: f32) -> Map<String, Value> {
    let mut c = Map::new();
    match kind {
        ConKind::Ik(ik) => {
            c.insert("type".into(), json!("IK"));
            c.insert("chain".into(), json!(ik.chain));
            c.insert("use_tail".into(), json!(ik.use_tail));
            c.insert("iterations".into(), json!(ik.iterations));
            c.insert("use_position".into(), json!(ik.use_position));
            c.insert("weight".into(), json!(ik.weight));
            c.insert("use_rotation".into(), json!(ik.use_rotation));
            c.insert("orient_weight".into(), json!(ik.orient_weight));
            c.insert("pole_angle".into(), json!(ik.pole_angle));
        }
        ConKind::TrackTo {
            track,
            up,
            target_z,
        } => {
            c.insert("type".into(), json!("TRACK_TO"));
            c.insert("track".into(), json!(track));
            c.insert("up".into(), json!(up));
            c.insert("target_z".into(), json!(target_z));
        }
        ConKind::DampedTrack { track } => {
            c.insert("type".into(), json!("DAMPED_TRACK"));
            c.insert("track".into(), json!(track));
        }
    }
    c.insert("influence".into(), json!(influence));
    c
}

/// The `rig_pose` call's data: rest-time channels (every bone, with its rotation mode), bone
/// constraints and bone keys.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nobj Rig\nobj Goal\nbone Rig.a head=0,0,0 tail=0,0,1\nbone Rig.b head=0,0,1 tail=0,0,2 parent=a connect\n\
///     ik Rig.b target=Goal chain=2\npose Rig.a rot=0,0,90\npose Rig.b frame=5 quat=1,0,0,0 interp=step\n").unwrap();
/// let d = kiln_bridge::rig::pose(&s, &s.objects[0]).unwrap();
/// assert_eq!(d["chans"]["a"]["mode"], "XYZ");
/// assert_eq!(d["chans"]["b"]["mode"], "QUATERNION");
/// assert_eq!(d["cons"][0]["type"], "IK");
/// assert_eq!(d["cons"][0]["target"], "Goal");
/// assert_eq!(d["keys"]["b"][0]["step"], true);
/// ```
pub fn pose(s: &Scene, o: &Object) -> Result<Value, String> {
    let d = kiln_lang::rig::doc(&o.rig).map_err(|e| e.to_string())?;
    let keys = kiln_lang::rig::keys(&o.rig);
    let names: Vec<String> = d.bones.iter().map(|b| b.name.clone()).collect();
    let mut chans = Map::new();
    for b in &d.bones {
        let rest = d
            .poses
            .iter()
            .rev()
            .find(|(n, _)| *n == b.name)
            .map(|(_, c)| *c)
            .unwrap_or_default();
        // the rotation mode the keys use, else the rest-time pose's
        let r = keys
            .get(&b.name)
            .and_then(|k| k.iter().find_map(|k| k.rot))
            .unwrap_or(rest.rot);
        let (mode, _, _) = rot(&r);
        let mut c = Map::new();
        c.insert("mode".into(), json!(mode));
        c.insert("loc".into(), json!(rest.loc));
        c.insert("scale".into(), json!(rest.scale));
        let (rmode, k, v) = rot(&rest.rot);
        if rmode == mode {
            c.insert(k.into(), v);
        } else if rest.rot != kiln_rig::Channel::default().rot {
            return Err(format!(
                "bone {}: its rest pose and its keys use different rotation kinds",
                b.name
            ));
        }
        chans.insert(b.name.clone(), Value::Object(c));
    }
    let cons: Vec<Value> = d
        .cons
        .iter()
        .map(|c| {
            let mut m = con(&c.kind, c.influence);
            let (t, sub) = target(&o.name, &names, &c.target, s);
            m.insert("bone".into(), json!(c.bone));
            m.insert("target".into(), json!(t));
            m.insert("sub".into(), json!(sub));
            m.insert("head_tail".into(), json!(c.head_tail));
            if let Some(p) = &c.pole {
                let (pt, ps) = target(&o.name, &names, p, s);
                m.insert("pole".into(), json!(pt));
                m.insert("pole_sub".into(), json!(ps));
            }
            Value::Object(m)
        })
        .collect();
    let mut km = Map::new();
    for (b, ks) in keys {
        let v: Vec<Value> = ks
            .iter()
            .map(|k| {
                let mut m = Map::new();
                m.insert("f".into(), json!(k.frame));
                m.insert("step".into(), json!(k.step));
                if let Some(l) = k.loc {
                    m.insert("loc".into(), json!(l));
                }
                if let Some(r) = &k.rot {
                    let (_, key, v) = rot(r);
                    m.insert(key.into(), v);
                }
                if let Some(sc) = k.scale {
                    m.insert("scale".into(), json!(sc));
                }
                Value::Object(m)
            })
            .collect();
        km.insert(b, Value::Array(v));
    }
    Ok(json!({"chans": chans, "cons": cons, "keys": km}))
}

/// The `obj_cons` call's list for an object's `con` lines.
pub fn obj_cons(s: &Scene, o: &Object) -> Result<Value, String> {
    let mut out = vec![];
    for c in &o.cons {
        let mut d = kiln_rig::RigDoc::default();
        d.parse_line(&format!("con _ {c}"), 1)
            .map_err(|e| e.to_string())?;
        let Some(cd) = d.cons.pop() else { continue };
        let mut m = con(&cd.kind, cd.influence);
        let (t, sub) = target("", &[], &cd.target, s);
        m.insert("target".into(), json!(t));
        m.insert("sub".into(), json!(sub));
        m.insert("head_tail".into(), json!(cd.head_tail));
        out.push(Value::Object(m));
    }
    Ok(Value::Array(out))
}

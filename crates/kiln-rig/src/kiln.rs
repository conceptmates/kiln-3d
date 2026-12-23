// SPDX-License-Identifier: GPL-3.0-or-later
//! `.kiln` rig lines, parsed here until kiln-lang wires them:
//!
//! ```text
//! bone <name> head=x,y,z tail=x,y,z [roll=deg] [parent=<bone>] [connect]
//!      [inherit_rotation=off] [inherit_scale=full|fix_shear|aligned|average|none|none_legacy]
//!      [local_location=off] [deform=off] [stiffness=x,y,z]
//! pose <bone> [loc=x,y,z] [rot=x,y,z order=XYZ | quat=w,x,y,z | axis_angle=x,y,z,deg] [scale=x,y,z|s]
//! ik <bone> target=<name> [head_tail=f] [pole=<name>] [pole_angle=deg] [chain=n] [tail=on|off]
//!    [iterations=n] [weight=f] [rotation=on] [orient_weight=f] [influence=f]
//! con <bone> track_to|damped_track target=<name> [head_tail=f] [track=x|y|z|-x|-y|-z]
//!     [up=x|y|z] [target_z=on] [influence=f]
//! ```
//!
//! Positions are armature space (Blender edit-bone head / tail), angles in degrees. A target or pole
//! names a bone of the rig, otherwise an object passed to [`RigDoc::build`].

use crate::bmath::EulerOrder;
use crate::rig::*;
use crate::{Error, Result};

/// A constraint with unresolved target names.
#[derive(Clone, Debug, PartialEq)]
pub struct ConDoc {
    pub bone: String,
    pub kind: ConKind,
    pub target: String,
    pub head_tail: f32,
    pub pole: Option<String>,
    pub influence: f32,
}

/// Parsed rig lines.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RigDoc {
    pub bones: Vec<BoneDef>,
    pub poses: Vec<(String, Channel)>,
    pub cons: Vec<ConDoc>,
}

fn err(line: usize, msg: impl Into<String>, hint: &str) -> Error {
    Error::new("E_RIG_PARSE", format!("line {line}: {}", msg.into()), hint)
}

fn floats(v: &str, n: usize, line: usize, key: &str) -> Result<Vec<f32>> {
    let out: std::result::Result<Vec<f32>, _> =
        v.split(',').map(|s| s.trim().parse::<f32>()).collect();
    match out {
        Ok(o) if o.len() == n => Ok(o),
        _ => Err(err(
            line,
            format!("{key}={v}: expected {n} numbers"),
            "e.g. head=0,0,1",
        )),
    }
}

fn v3(v: &str, line: usize, key: &str) -> Result<[f32; 3]> {
    let f = floats(v, 3, line, key)?;
    Ok([f[0], f[1], f[2]])
}

fn f1(v: &str, line: usize, key: &str) -> Result<f32> {
    Ok(floats(v, 1, line, key)?[0])
}

fn on(v: &str, line: usize, key: &str) -> Result<bool> {
    match v {
        "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        _ => Err(err(line, format!("{key}={v}"), "use on or off")),
    }
}

fn axis(v: &str, line: usize) -> Result<u8> {
    TRACK_AXES
        .iter()
        .position(|a| *a == v.to_ascii_lowercase())
        .map(|i| i as u8)
        .ok_or_else(|| err(line, format!("axis '{v}'"), "use x, y, z, -x, -y or -z"))
}

/// Split `key=value` words; bare words come back with an empty value.
fn kvs(words: &[&str]) -> Vec<(String, String)> {
    words
        .iter()
        .map(|w| match w.split_once('=') {
            Some((k, v)) => (k.to_string(), v.to_string()),
            None => (w.to_string(), String::new()),
        })
        .collect()
}

impl RigDoc {
    /// Parse one line into the doc. Returns false when the line is not a rig line.
    pub fn parse_line(&mut self, text: &str, line: usize) -> Result<bool> {
        let t = text.split('#').next().unwrap_or("").trim();
        let words: Vec<&str> = t.split_whitespace().collect();
        let (Some(kw), Some(name)) = (words.first(), words.get(1)) else {
            return Ok(false);
        };
        let name = name.to_string();
        match *kw {
            "bone" => {
                let mut b = BoneDef::new(&name, [0.0; 3], [0.0; 3]);
                let (mut head, mut tail) = (false, false);
                for (k, v) in kvs(&words[2..]) {
                    match k.as_str() {
                        "head" => {
                            b.head = v3(&v, line, &k)?;
                            head = true
                        }
                        "tail" => {
                            b.tail = v3(&v, line, &k)?;
                            tail = true
                        }
                        "roll" => b.roll = f1(&v, line, &k)?.to_radians(),
                        "parent" => b.parent = Some(v),
                        "connect" => b.connect = v.is_empty() || on(&v, line, &k)?,
                        "inherit_rotation" => b.inherit_rotation = on(&v, line, &k)?,
                        "inherit_scale" => {
                            b.inherit_scale = InheritScale::ALL
                                .iter()
                                .find(|(n, _)| *n == v)
                                .map(|p| p.1)
                                .ok_or_else(|| {
                                    err(
                                        line,
                                        format!("inherit_scale={v}"),
                                        "full, fix_shear, aligned, average, none or none_legacy",
                                    )
                                })?
                        }
                        "local_location" => b.local_location = on(&v, line, &k)?,
                        "deform" => b.deform = on(&v, line, &k)?,
                        "stiffness" => b.ik_stiffness = v3(&v, line, &k)?,
                        _ => {
                            return Err(err(
                                line,
                                format!("bone: unknown key '{k}'"),
                                "valid: head tail roll parent connect inherit_rotation inherit_scale local_location deform stiffness",
                            ))
                        }
                    }
                }
                if !head || !tail {
                    return Err(err(
                        line,
                        format!("bone '{name}' needs head= and tail="),
                        "bone b head=0,0,0 tail=0,0,1",
                    ));
                }
                if b.connect && b.parent.is_none() {
                    return Err(err(
                        line,
                        format!("bone '{name}': connect without parent"),
                        "add parent=<bone>",
                    ));
                }
                self.bones.push(b);
            }
            "pose" => {
                let mut c = Channel::default();
                let mut order = EulerOrder::Xyz;
                let mut euler = None;
                for (k, v) in kvs(&words[2..]) {
                    match k.as_str() {
                        "loc" => c.loc = v3(&v, line, &k)?,
                        "rot" => euler = Some(v3(&v, line, &k)?),
                        "order" => {
                            order = EulerOrder::parse(&v).ok_or_else(|| {
                                err(line, format!("order={v}"), "XYZ, XZY, YXZ, YZX, ZXY or ZYX")
                            })?
                        }
                        "quat" => {
                            let q = floats(&v, 4, line, &k)?;
                            c.rot = Rot::Quat([q[0], q[1], q[2], q[3]])
                        }
                        "axis_angle" => {
                            let q = floats(&v, 4, line, &k)?;
                            c.rot = Rot::AxisAngle([q[0], q[1], q[2]], q[3].to_radians())
                        }
                        "scale" => {
                            c.scale = match floats(&v, 1, line, &k) {
                                Ok(s) => [s[0]; 3],
                                Err(_) => v3(&v, line, &k)?,
                            }
                        }
                        _ => {
                            return Err(err(
                                line,
                                format!("pose: unknown key '{k}'"),
                                "valid: loc rot order quat axis_angle scale",
                            ))
                        }
                    }
                }
                if let Some(e) = euler {
                    c.rot = Rot::Euler(e.map(f32::to_radians), order);
                }
                self.poses.push((name, c));
            }
            "ik" | "con" => {
                let mut rest = &words[2..];
                let mut kind = None;
                if *kw == "con" {
                    let k = rest.first().copied().unwrap_or("");
                    kind = Some(match k {
                        "track_to" => ConKind::TrackTo {
                            track: 1,
                            up: 2,
                            target_z: false,
                        },
                        "damped_track" => ConKind::DampedTrack { track: 1 },
                        _ => {
                            return Err(err(
                                line,
                                format!("con: unknown type '{k}'"),
                                "track_to or damped_track (IK uses the ik line)",
                            ))
                        }
                    });
                    rest = &rest[1..];
                }
                let mut ik = Ik::default();
                let mut cd = ConDoc {
                    bone: name,
                    kind: ConKind::Ik(ik),
                    target: String::new(),
                    head_tail: 0.0,
                    pole: None,
                    influence: 1.0,
                };
                for (k, v) in kvs(rest) {
                    match (k.as_str(), &mut kind) {
                        ("target", _) => cd.target = v,
                        ("head_tail", _) => cd.head_tail = f1(&v, line, &k)?,
                        ("influence", _) => cd.influence = f1(&v, line, &k)?.clamp(0.0, 1.0),
                        ("track", Some(ConKind::TrackTo { track, .. }))
                        | ("track", Some(ConKind::DampedTrack { track })) => {
                            *track = axis(&v, line)?
                        }
                        ("up", Some(ConKind::TrackTo { up, .. })) => {
                            let a = axis(&v, line)?;
                            if a > 2 {
                                return Err(err(line, "up axis must be x, y or z", "up=z"));
                            }
                            *up = a
                        }
                        ("target_z", Some(ConKind::TrackTo { target_z, .. })) => {
                            *target_z = on(&v, line, &k)?
                        }
                        ("pole", None) => cd.pole = Some(v),
                        ("pole_angle", None) => ik.pole_angle = f1(&v, line, &k)?.to_radians(),
                        ("chain", None) => ik.chain = f1(&v, line, &k)?.max(0.0) as u32,
                        ("tail", None) => ik.use_tail = on(&v, line, &k)?,
                        ("iterations", None) => ik.iterations = f1(&v, line, &k)?.max(1.0) as u32,
                        ("weight", None) => ik.weight = f1(&v, line, &k)?,
                        ("position", None) => ik.use_position = on(&v, line, &k)?,
                        ("rotation", None) => ik.use_rotation = on(&v, line, &k)?,
                        ("orient_weight", None) => ik.orient_weight = f1(&v, line, &k)?,
                        _ => {
                            return Err(err(
                                line,
                                format!("{kw}: unknown key '{k}'"),
                                match kind {
                                    None => "valid: target pole pole_angle chain tail iterations weight position rotation orient_weight head_tail influence",
                                    Some(ConKind::TrackTo { .. }) => "valid: target track up target_z head_tail influence",
                                    _ => "valid: target track head_tail influence",
                                },
                            ))
                        }
                    }
                }
                if cd.target.is_empty() {
                    return Err(err(
                        line,
                        format!("{kw} on '{}' needs target=", cd.bone),
                        "target=<bone or object>",
                    ));
                }
                if let ConKind::TrackTo { track, up, .. } = kind.unwrap_or(ConKind::Ik(ik)) {
                    if track % 3 == up {
                        return Err(err(
                            line,
                            "track and up axes are the same",
                            "pick different axes",
                        ));
                    }
                }
                cd.kind = kind.unwrap_or(ConKind::Ik(ik));
                self.cons.push(cd);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Resolve names into a rig and its pose channels. `objects` names the object targets, in the
    /// order of the world matrices later passed to [`Rig::evaluate`].
    pub fn build(&self, objects: &[&str]) -> Result<(Rig, Vec<Channel>)> {
        let arm = Armature::new(self.bones.clone())?;
        let mut rig = Rig::new(arm);
        let resolve = |rig: &Rig, n: &str, head_tail: f32| -> Result<Target> {
            if let Some(b) = rig.arm.find(n) {
                return Ok(Target::Bone { bone: b, head_tail });
            }
            objects
                .iter()
                .position(|o| *o == n)
                .map(Target::Object)
                .ok_or_else(|| {
                    Error::new(
                        "E_RIG_REF",
                        format!("unknown target '{n}'"),
                        "name a bone of the rig or a scene object",
                    )
                })
        };
        for c in &self.cons {
            let b = rig.arm.find(&c.bone).ok_or_else(|| {
                Error::new(
                    "E_RIG_REF",
                    format!("constraint on unknown bone '{}'", c.bone),
                    "add a bone line first",
                )
            })?;
            let target = resolve(&rig, &c.target, c.head_tail)?;
            let mut kind = c.kind;
            if let (ConKind::Ik(ik), Some(p)) = (&mut kind, &c.pole) {
                ik.pole = Some(resolve(&rig, p, 0.0)?);
            }
            rig.cons[b].push(Constraint {
                kind,
                target,
                influence: c.influence,
            });
        }
        let mut chans = vec![Channel::default(); rig.arm.bones.len()];
        for (n, c) in &self.poses {
            let b = rig.arm.find(n).ok_or_else(|| {
                Error::new(
                    "E_RIG_REF",
                    format!("pose for unknown bone '{n}'"),
                    "pose lines name bones",
                )
            })?;
            chans[b] = *c;
        }
        Ok((rig, chans))
    }
}

/// Parse rig lines from a `.kiln` text, skipping other lines.
pub fn parse(text: &str) -> Result<RigDoc> {
    let mut d = RigDoc::default();
    for (i, l) in text.lines().enumerate() {
        d.parse_line(l, i + 1)?;
    }
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_arm_with_ik() {
        let d = parse(
            "camera cam pos=0,0,5\n\
             bone upper head=0,0,0 tail=0,0,1\n\
             bone lower parent=upper connect head=0,0,1 tail=0,0,2 inherit_scale=aligned\n\
             pose upper rot=10,0,0\n\
             ik lower target=goal chain=2 pole=pole pole_angle=-90\n\
             con upper damped_track target=goal track=y influence=0.5\n",
        )
        .unwrap();
        assert_eq!(d.bones.len(), 2);
        let (rig, ch) = d.build(&["goal", "pole"]).unwrap();
        assert!(matches!(ch[0].rot, Rot::Euler(..)));
        let ConKind::Ik(ik) = rig.cons[1][0].kind else {
            panic!()
        };
        assert_eq!(ik.chain, 2);
        assert_eq!(ik.pole, Some(Target::Object(1)));
        assert!(parse("bone a head=0,0,0").is_err());
        assert!(parse("con a track_to target=b track=z up=z").is_err());
    }
}

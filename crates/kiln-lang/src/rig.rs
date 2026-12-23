//! Rig lines: kiln-rig's `bone` / `pose` / `ik` / `con` (see `docs/RIG.md`) on an armature object.
//!
//! ```text
//! obj Rig pos=0,0,0                               # the armature: an empty with bone lines
//! bone Rig.upper head=0,0,1 tail=0.1,0,1.5
//! bone Rig.lower parent=upper connect head=0.1,0,1.5 tail=0,0.1,2
//! ik Rig.lower target=Goal chain=2 pole=Pole pole_angle=-90
//! pose Rig.upper rot=0,0,20                       # rest-time pose
//! pose Rig.upper frame=10 rot=0,0,45              # a keyframe (interp=linear|step)
//! con Cam track_to target=Rig                     # object constraint (no bone)
//! obj Body mesh=body armature=Rig parent=Rig      # skinned by Rig (joints bind by name)
//! obj Hat mesh=hat parent=Rig bone=upper           # follows bone `upper` (relative to its tail)
//! ```
//!
//! `<Arm>.<bone>`: the longest dotted prefix that names an object is the armature, so bone and
//! object names may contain dots (`Rig.upper_arm.L`). Lines are checked by kiln-rig's parser and
//! stored on the armature object with bare bone names ([`kiln_ir::Object::rig`]); a `con` on an
//! object goes to [`kiln_ir::Object::cons`].
//!
//! ```
//! let src = "kiln 1\nscene s\nobj Rig\nobj Goal pos=1,0,1\nbone Rig.a head=0,0,0 tail=0,0,1\nbone Rig.b.L head=0,0,1 tail=0,0,2 parent=a connect\nik Rig.b.L target=Goal chain=2\npose Rig.a frame=10 rot=0,30,0\ncon Goal track_to target=Rig\n";
//! let s = kiln_lang::parse(src).unwrap();
//! let rig = &s.objects[0].rig;
//! assert_eq!(rig[1], "bone b.L connect head=0,0,1 tail=0,0,2 parent=a");
//! assert_eq!(rig[3], "pose a frame=10 rot=0,30,0");
//! // keys in canonical order
//! let s2 = kiln_lang::parse("kiln 1\nscene s\nobj Rig\nbone Rig.a tail=0,0,1 head=0,0,0\npose Rig.a interp=step rot=0,0,9 frame=3 loc=0,0,1\n").unwrap();
//! assert_eq!(s2.objects[0].rig, ["bone a head=0,0,0 tail=0,0,1", "pose a frame=3 loc=0,0,1 rot=0,0,9 interp=step"]);
//! assert_eq!(s.objects[1].cons, ["track_to target=Rig"]);
//! assert_eq!(kiln_lang::print(&s), kiln_lang::canonical(src).unwrap());
//! assert!(kiln_lang::parse("kiln 1\nscene s\nobj Rig\nbone Rig.a head=0,0,0 tail=0,0,1\nik Rig.a target=nope\n").is_err());
//! ```
use crate::lex::Tok;
use crate::Error;
use kiln_ir::{ObjKind, Scene};

/// Rig lines of one file, in order.
#[derive(Default)]
pub(crate) struct Acc {
    lines: Vec<Line>,
}

struct Line {
    no: usize,
    col: usize,
    kw: String,
    target: String,
    /// The words after the target: bare words first, then key=value in canonical order
    /// ([`rank`]: `frame=` first, `interp=` / `influence=` last, the rest as written).
    rest: String,
}

/// Collect one rig line.
pub(crate) fn line(
    no: usize,
    kw_col: usize,
    kw: &str,
    pos: &[Tok],
    kv: &[(Tok, Tok)],
    acc: &mut Acc,
) {
    let target = pos.first().map(|t| unq(&t.text)).unwrap_or_default();
    let mut rest: Vec<String> = pos.iter().skip(1).map(|t| t.text.clone()).collect();
    let mut kvs: Vec<&(Tok, Tok)> = kv.iter().collect();
    kvs.sort_by_key(|(k, _)| rank(kw, &k.text));
    rest.extend(kvs.iter().map(|(k, v)| format!("{}={}", k.text, v.text)));
    acc.lines.push(Line {
        no,
        col: pos.first().map_or(kw_col, |t| t.col),
        kw: kw.into(),
        target,
        rest: rest.join(" "),
    });
}

/// A bare rig line (`bone b head=.. tail=.. parent=a connect`) in the form the parser stores:
/// keyword, target, bare words, then the keys in canonical order.
///
/// ```
/// assert_eq!(
///     kiln_lang::rig::canon("bone b head=0,0,1 tail=0,0,2 roll=5 parent=a connect"),
///     "bone b connect head=0,0,1 tail=0,0,2 roll=5 parent=a"
/// );
/// ```
pub fn canon(l: &str) -> String {
    let mut w = l.split_whitespace();
    let (Some(kw), Some(t)) = (w.next(), w.next()) else {
        return l.trim().to_string();
    };
    let (bare, mut kv): (Vec<&str>, Vec<&str>) = w.partition(|x| !x.contains('='));
    kv.sort_by_key(|x| rank(kw, x.split('=').next().unwrap_or("")));
    let mut out = vec![kw, t];
    out.extend(bare);
    out.extend(kv);
    out.join(" ")
}

/// Key order of rig lines, so an edit merged into a line prints the same as one written fresh.
fn rank(kw: &str, k: &str) -> u8 {
    match (kw, k) {
        (_, "frame") => 0,
        ("bone", "head") | (_, "target") => 1,
        ("pose", "loc") | ("bone", "tail") | ("ik", "chain") | ("con", "track") => 2,
        ("pose", "rot") | ("bone", "roll") | (_, "pole") | ("con", "up") => 3,
        ("pose", "order") | ("bone", "parent") | (_, "pole_angle") | ("con", "head_tail") => 4,
        ("pose", "quat") => 5,
        ("pose", "axis_angle") => 6,
        ("pose", "scale") => 7,
        (_, "interp") | (_, "influence") => 9,
        _ => 8,
    }
}

fn unq(t: &str) -> String {
    t.strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .unwrap_or(t)
        .to_string()
}

/// Split `<Arm>.<bone>` at the longest prefix `is_obj` accepts.
///
/// ```
/// let objs = ["Rig", "Sphere.002"];
/// let f = |n: &str| objs.contains(&n);
/// assert_eq!(kiln_lang::rig::split("Rig.upper_arm.L", f), Some(("Rig", "upper_arm.L")));
/// assert_eq!(kiln_lang::rig::split("Sphere.002", f), None);
/// ```
pub fn split(target: &str, is_obj: impl Fn(&str) -> bool) -> Option<(&str, &str)> {
    target
        .rmatch_indices('.')
        .map(|(i, _)| (&target[..i], &target[i + 1..]))
        .find(|(a, b)| !b.is_empty() && is_obj(a))
}

/// The legs among the bones of a rig: thigh, shin and foot (which may not be there) of each side, by their names.
///
/// ```
/// let b = ["pelvis", "thigh_L", "shin_L", "foot_L", "thigh_R", "shin_R", "tail"].map(String::from);
/// let l = kiln_lang::rig::legs(&b);
/// assert_eq!(l, [["thigh_L", "shin_L", "foot_L"], ["thigh_R", "shin_R", "foot_R"]]);
/// ```
pub fn legs(bones: &[String]) -> Vec<[String; 3]> {
    let side = |b: &String| b.strip_prefix("thigh").map(str::to_string);
    let has = |n: &String| bones.contains(n);
    bones.iter().filter_map(side).map(|s| ["thigh", "shin", "foot"].map(|p| format!("{p}{s}"))).filter(|l| has(&l[1])).collect()
}

/// One bone keyframe (`pose <Arm>.<bone> frame=N ...`): the components it sets.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub frame: f32,
    pub step: bool,
    pub loc: Option<[f32; 3]>,
    pub rot: Option<kiln_rig::Rot>,
    pub scale: Option<[f32; 3]>,
}

/// Keys of an armature's lines, per bone, in frame order.
///
/// ```
/// let l = vec!["bone a head=0,0,0 tail=0,0,1".to_string(), "pose a frame=10 rot=0,90,0".into(), "pose a frame=0 loc=0,0,1".into()];
/// let k = kiln_lang::rig::keys(&l);
/// assert_eq!(k["a"].iter().map(|k| k.frame).collect::<Vec<_>>(), [0.0, 10.0]);
/// assert!(k["a"][0].rot.is_none() && k["a"][1].rot.is_some());
/// ```
pub fn keys(lines: &[String]) -> std::collections::HashMap<String, Vec<Key>> {
    let mut out: std::collections::HashMap<String, Vec<Key>> = Default::default();
    for l in lines {
        let Some(r) = l.strip_prefix("pose ") else {
            continue;
        };
        let (bone, rest) = r.split_once(' ').unwrap_or((r, ""));
        let (words, frame, interp) = pose_key(rest);
        let Some(frame) = frame else { continue };
        let mut d = kiln_rig::RigDoc::default();
        if d.parse_line(&format!("pose {bone} {words}"), 1).is_err() {
            continue;
        }
        let Some((_, c)) = d.poses.pop() else {
            continue;
        };
        let has = |k: &str| words.split_whitespace().any(|w| w.starts_with(k));
        out.entry(bone.to_string()).or_default().push(Key {
            frame,
            step: interp.as_deref() == Some("step"),
            loc: has("loc=").then_some(c.loc),
            rot: (has("rot=") || has("quat=") || has("axis_angle=")).then_some(c.rot),
            scale: has("scale=").then_some(c.scale),
        });
    }
    for v in out.values_mut() {
        v.sort_by(|a, b| a.frame.total_cmp(&b.frame));
    }
    out
}

/// `pose` words without `frame=` / `interp=`, and the frame (None = the rest-time pose).
pub fn pose_key(rest: &str) -> (String, Option<f32>, Option<String>) {
    let mut frame = None;
    let mut interp = None;
    let mut out = vec![];
    for w in rest.split_whitespace() {
        match w.split_once('=') {
            Some(("frame", v)) => frame = Some(v.parse::<f32>().unwrap_or(f32::NAN)),
            Some(("interp", v)) => interp = Some(v.to_string()),
            _ => out.push(w),
        }
    }
    (out.join(" "), frame, interp)
}

fn strip_line(msg: &str) -> String {
    match msg.split_once(": ") {
        Some((a, b)) if a.starts_with("line ") => b.to_string(),
        _ => msg.to_string(),
    }
}

/// Resolve and check the lines; store them on their objects.
pub(crate) fn finish(
    acc: &Acc,
    s: &mut Scene,
    objl: &[(kiln_ir::Id, usize)],
    errs: &mut Vec<Error>,
) {
    let at = |id: kiln_ir::Id| objl.iter().find(|(i, _)| *i == id).map_or(0, |x| x.1);
    let names: Vec<String> = s.objects.iter().map(|o| o.name.clone()).collect();
    let is_obj = |n: &str| names.iter().any(|x| x == n);
    let hint = "bone <Arm>.<bone> head=x,y,z tail=x,y,z: <Arm> is an obj line";
    // first line of each armature, to point whole-rig errors at
    let mut first: Vec<(String, usize)> = vec![];
    for l in &acc.lines {
        let rig_line = |bone: &str| format!("{} {bone} {}", l.kw, l.rest).trim_end().to_string();
        if l.kw == "con" && is_obj(&l.target) {
            let t = format!("con _ {}", l.rest);
            if let Err(e) = kiln_rig::RigDoc::default().parse_line(&t, l.no) {
                errs.push(Error::new(l.no, l.col, strip_line(&e.msg), e.hint));
                continue;
            }
            if let Some(o) = s.objects.iter_mut().find(|o| o.name == l.target) {
                o.cons.push(l.rest.clone());
            }
            continue;
        }
        let Some((arm, bone)) = split(&l.target, is_obj) else {
            errs.push(Error::new(
                l.no,
                l.col,
                format!("{} {}: no armature object in the name", l.kw, l.target),
                hint,
            ));
            continue;
        };
        let checked = if l.kw == "pose" {
            let (words, frame, interp) = pose_key(&l.rest);
            if frame.is_some_and(|f| !f.is_finite()) {
                Err((
                    "frame= needs a number".to_string(),
                    "pose Rig.arm frame=10 rot=0,0,45".to_string(),
                ))
            } else if interp
                .as_deref()
                .is_some_and(|i| !matches!(i, "linear" | "step"))
            {
                Err(("interp: linear or step".into(), String::new()))
            } else {
                let t = format!("pose {bone} {words}");
                kiln_rig::RigDoc::default()
                    .parse_line(&t, l.no)
                    .map_err(|e| (strip_line(&e.msg), e.hint))
            }
        } else {
            kiln_rig::RigDoc::default()
                .parse_line(&rig_line(bone), l.no)
                .map_err(|e| (strip_line(&e.msg), e.hint))
        };
        if let Err((m, h)) = checked {
            errs.push(Error::new(l.no, l.col, m, h));
            continue;
        }
        let Some(o) = s.objects.iter_mut().find(|o| o.name == arm) else {
            continue;
        };
        if !matches!(o.kind, ObjKind::Empty) {
            errs.push(Error::new(
                l.no,
                l.col,
                format!("{arm} is not an empty: an armature is an obj with no mesh"),
                format!("obj {arm}_rig, then bone {arm}_rig.{bone} ..."),
            ));
            continue;
        }
        if !first.iter().any(|(a, _)| a == arm) {
            first.push((arm.to_string(), l.no));
        }
        o.rig.push(rig_line(bone));
    }
    // whole rigs: references, chains, cycles
    for (arm, no) in &first {
        let o = s.objects.iter().find(|o| &o.name == arm).unwrap();
        if let Err(e) = doc(&o.rig).and_then(|d| {
            let refs: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
            d.build(&refs).map(|_| ())
        }) {
            errs.push(Error::new(
                *no,
                1,
                format!("rig {arm}: {}", strip_line(&e.msg)),
                e.hint,
            ));
        }
    }
    // armature= and bone= on objects
    let bones_of = |s: &Scene, id: kiln_ir::Id| -> Option<Vec<String>> {
        let o = s.object(id)?;
        (!o.rig.is_empty()).then(|| bone_names(&o.rig))
    };
    for i in 0..s.objects.len() {
        let o = &s.objects[i];
        let no = at(o.id);
        if let Some(a) = o.armature {
            if bones_of(s, a).is_none() {
                let an = s.object(a).map(|x| x.name.clone()).unwrap_or_default();
                errs.push(Error::new(
                    no,
                    1,
                    format!("obj {}: armature={an} has no bone lines", o.name),
                    format!("bone {an}.<bone> head=x,y,z tail=x,y,z"),
                ));
            }
        }
        if let Some(b) = &o.parent_bone {
            let bones = o.parent.and_then(|p| bones_of(s, p));
            match bones {
                Some(bs) if bs.contains(b) => {}
                Some(bs) => errs.push(Error::new(
                    no,
                    1,
                    format!("obj {}: no bone '{b}' in its parent", o.name),
                    crate::parse::suggest(b, bs.iter().map(|x| x.as_str())),
                )),
                None => errs.push(Error::new(
                    no,
                    1,
                    format!("obj {}: bone={b} needs parent=<armature>", o.name),
                    "parent=Rig bone=hand.L",
                )),
            }
        }
    }
}

/// kiln-rig doc of an armature's stored lines (keyframe `pose` lines left out).
pub fn doc(lines: &[String]) -> kiln_rig::Result<kiln_rig::RigDoc> {
    let mut d = kiln_rig::RigDoc::default();
    for (i, l) in lines.iter().enumerate() {
        if l.starts_with("pose ") && pose_key(l).1.is_some() {
            continue;
        }
        d.parse_line(l, i + 1)?;
    }
    Ok(d)
}

/// Bone names of an armature's stored lines, in order.
pub fn bone_names(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .filter_map(|l| l.strip_prefix("bone "))
        .filter_map(|r| r.split_whitespace().next())
        .map(|n| n.to_string())
        .collect()
}

/// The `.kiln` text of an object's rig and constraint lines (names qualified with the object).
pub(crate) fn print(o: &kiln_ir::Object) -> String {
    let mut t = String::new();
    for l in &o.rig {
        let mut w = l.splitn(3, ' ');
        let (kw, bone, rest) = (w.next().unwrap_or(""), w.next().unwrap_or(""), w.next());
        t += &format!("{kw} {}", crate::print::name(&format!("{}.{bone}", o.name)));
        if let Some(r) = rest {
            t += " ";
            t += r;
        }
        t.push('\n');
    }
    for c in &o.cons {
        t += &format!("con {} {c}\n", crate::print::name(&o.name));
    }
    t
}

/// What the rig lines can say, for `inspect what=help`.
pub fn help() -> String {
    "rig (armature = an obj with no mesh; names <Arm>.<bone>):
  bone Rig.b head=x,y,z tail=x,y,z [roll=deg] [parent=bone] [connect] [deform=off] [inherit_scale=full|none|..]
  pose Rig.b [loc=x,y,z] [rot=x,y,z order=XYZ | quat=w,x,y,z] [scale=s] [frame=N interp=linear|step]  (frame = a key; edit `key Rig.b frame=N rot=..` writes one)
  ik Rig.b target=<bone|obj> [chain=n] [pole=<bone|obj> pole_angle=deg] [tail=off] [influence=f]
  con Rig.b|<obj> track_to|damped_track target=<bone|obj> [track=y] [up=z] [influence=f]
  obj Body mesh=m armature=Rig: skin by Rig (the mesh's joints / vertex groups bind by bone name); obj Hat parent=Rig bone=b: follow a bone (pos relative to its tail)"
        .into()
}

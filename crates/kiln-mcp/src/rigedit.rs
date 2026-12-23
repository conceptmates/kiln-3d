//! Rig lines in `edit`: `key <Arm>.<bone> frame=N rot=..` becomes the bone key line
//! `pose <Arm>.<bone> frame=N rot=..` (merged with a key already at that frame), and `rm bone|pose|ik|con`
//! removes rig lines. Removing an armature object takes its rig lines and `armature=` / `bone=` uses along.
use crate::out::ToolError;
use crate::text::{self, Key, Tok};
use std::collections::HashMap;

const KEY_HINT: &str = "key <Arm>.<bone> frame=N rot=x,y,z (degrees) loc=x,y,z quat=w,x,y,z scale=s interp=linear|step";

/// Bones (`Arm.bone`) of the edited text.
fn bones(index: &HashMap<Key, usize>) -> Vec<&str> {
    index
        .keys()
        .filter_map(|k| match k {
            Key::Rig(kw, t, _) if kw == "bone" => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

/// `key` words naming a bone (`Arm.bone`, the armature having bone lines and no object being
/// called that) as a `pose ... frame=` line; None when the target is not a bone.
///
/// ```
/// use kiln_mcp::text::{key, tokens, Key};
/// let mut ix = std::collections::HashMap::new();
/// ix.insert(Key::Ent("obj", "Rig".into()), 0);
/// ix.insert(Key::Rig("bone".into(), "Rig.arm".into(), "".into()), 1);
/// let t = tokens("key Rig.arm frame=12 rot=0,0,45 pos=0,0.1,0 interp=step");
/// let l = kiln_mcp::rigedit::key_line(&t[1..], &ix).unwrap().unwrap();
/// assert_eq!(l, "pose Rig.arm frame=12 loc=0,0.1,0 rot=0,0,45 interp=step");
/// assert_eq!(key(&tokens(&l)), Some(Key::Rig("pose".into(), "Rig.arm".into(), "12".into())));
/// assert!(kiln_mcp::rigedit::key_line(&tokens("Box frame=1 rot=0,0,1"), &ix).is_none());
/// let e = kiln_mcp::rigedit::key_line(&tokens("Rig.amr frame=1 rot=0,0,1"), &ix).unwrap().unwrap_err();
/// assert!(e.hint.contains("Rig.arm"), "{e:?}");
/// ```
pub fn key_line(toks: &[Tok], index: &HashMap<Key, usize>) -> Option<Result<String, ToolError>> {
    let target = text::unquote(&toks.first()?.text);
    if index.contains_key(&Key::Ent("obj", target.clone())) {
        return None;
    }
    let bs = bones(index);
    let is_obj = |a: &str| index.contains_key(&Key::Ent("obj", a.to_string()));
    let (arm, _) = kiln_lang::rig::split(&target, is_obj)?;
    let pre = format!("{arm}.");
    let arm_bones: Vec<&str> = bs.iter().copied().filter(|b| b.starts_with(&pre)).collect();
    if arm_bones.is_empty() {
        return None;
    }
    let err = |m: String, h: String| ToolError::new("E_PARSE", m, h);
    if !bs.contains(&target.as_str()) {
        return Some(Err(err(
            format!("no bone '{target}'"),
            crate::project::did_you_mean(&target, &arm_bones),
        )));
    }
    let (mut frame, mut loc, mut rot, mut quat, mut scale, mut interp) =
        (None, None, None, None, None, None);
    for t in &toks[1..] {
        let Some((k, v)) = text::kv(&t.text) else {
            return Some(Err(err(
                format!("unexpected '{}'", t.text),
                KEY_HINT.into(),
            )));
        };
        match k.to_lowercase().as_str() {
            "frame" | "f" => frame = Some(v.to_string()),
            "pos" | "loc" | "location" => loc = Some(v.to_string()),
            "rot" | "rotation" | "rotation_euler" => rot = Some(v.to_string()),
            "quat" | "rotation_quaternion" => quat = Some(v.to_string()),
            "scale" => scale = Some(v.to_string()),
            "interp" | "interpolation" => match v.to_lowercase().as_str() {
                "linear" => interp = None,
                "step" | "constant" => interp = Some("step"),
                _ => {
                    return Some(Err(err(
                        format!("bone keys are linear or step, not '{v}'"),
                        KEY_HINT.into(),
                    )))
                }
            },
            other => {
                return Some(Err(err(
                    format!("a bone key has no '{other}'"),
                    format!("{KEY_HINT}; vis, colour and lens key objects"),
                )))
            }
        }
    }
    let Some(frame) = frame else {
        return Some(Err(err("key needs frame=N".into(), KEY_HINT.into())));
    };
    if loc.is_none() && rot.is_none() && quat.is_none() && scale.is_none() {
        return Some(Err(err("key sets nothing".into(), KEY_HINT.into())));
    }
    let mut l = format!("pose {} frame={frame}", text::quote(&target));
    for (k, v) in [("loc", loc), ("rot", rot), ("quat", quat), ("scale", scale)] {
        if let Some(v) = v {
            l += &format!(" {k}={v}");
        }
    }
    if let Some(i) = interp {
        l += &format!(" interp={i}");
    }
    Some(Ok(l))
}

fn clear(
    keys: Vec<Key>,
    no: usize,
    lines: &mut [(String, Option<usize>)],
    index: &mut HashMap<Key, usize>,
) {
    for k in keys {
        if let Some(j) = index.remove(&k) {
            lines[j].0.clear();
            lines[j].1 = Some(no);
        }
    }
}

/// `rm bone <Arm>.<b>` (with its pose / ik / con lines), `rm pose <Arm>.<b> [frame=N]` (one key, or
/// all of the bone's pose lines), `rm ik <Arm>.<b>`, `rm con <owner> [kind]`. `i` points at the
/// keyword and moves past what was used; false when `w` is not a rig keyword.
pub(crate) fn rm(
    w: &str,
    args: &[Tok],
    i: &mut usize,
    no: usize,
    lines: &mut [(String, Option<usize>)],
    index: &mut HashMap<Key, usize>,
    errs: &mut Vec<ToolError>,
) -> bool {
    if !matches!(w, "bone" | "pose" | "ik" | "con") {
        return false;
    }
    let Some(n) = args.get(*i + 1) else {
        errs.push(
            ToolError::new(
                "E_ARG",
                format!("rm {w} needs a target"),
                format!("rm {w} Rig.upper_arm.L"),
            )
            .at(no, args[*i].col),
        );
        *i = args.len();
        return true;
    };
    let target = text::unquote(&n.text);
    *i += 2;
    // optional selector: `frame=N` for pose, the kind for con
    let mut sub: Option<String> = None;
    if let Some(x) = args.get(*i) {
        match (w, text::kv(&x.text)) {
            ("pose", Some(("frame", v))) => {
                sub = Some(
                    v.parse::<f64>()
                        .map(text::short)
                        .unwrap_or_else(|_| v.to_string()),
                );
                *i += 1;
            }
            ("con", None) if matches!(x.text.as_str(), "track_to" | "damped_track") => {
                sub = Some(x.text.clone());
                *i += 1;
            }
            _ => {}
        }
    }
    let ks: Vec<Key> = index
        .keys()
        .filter(|k| match k {
            Key::Rig(kw, t, s) if *t == target => {
                (w == "bone" || kw == w) && sub.as_ref().is_none_or(|x| x == s)
            }
            _ => false,
        })
        .cloned()
        .collect();
    if ks.is_empty() {
        let have: Vec<&str> = index
            .keys()
            .filter_map(|k| match k {
                Key::Rig(kw, t, _) if kw == w => Some(t.as_str()),
                _ => None,
            })
            .collect();
        errs.push(
            ToolError::new(
                "E_EDIT",
                format!(
                    "no {w} line for '{target}'{}",
                    sub.map(|s| format!(" {s}")).unwrap_or_default()
                ),
                crate::project::did_you_mean(&target, &have),
            )
            .at(no, n.col),
        );
        return true;
    }
    clear(ks, no, lines, index);
    if w == "bone" {
        rm_moves(|n| n == target, no, lines);
    }
    true
}

/// Takes out the `move` lines of the bones `of` names: without their bone the file would not open.
fn rm_moves(of: impl Fn(&str) -> bool, no: usize, lines: &mut [(String, Option<usize>)]) {
    for l in lines.iter_mut().filter(|l| l.0.trim_start().starts_with("move ")) {
        if text::tokens(&l.0).get(1).is_some_and(|t| of(&text::unquote(&t.text))) {
            l.0.clear();
            l.1 = Some(no);
        }
    }
}

/// Removing object `n`: its rig lines (bones `n.*`, constraints it owns) go, and lines using it as
/// `armature=` lose that key (and `bone=` with `parent=`, which `rm` drops already).
pub(crate) fn rm_obj(
    n: &str,
    no: usize,
    lines: &mut [(String, Option<usize>)],
    index: &mut HashMap<Key, usize>,
) {
    let pre = format!("{n}.");
    let ks: Vec<Key> = index
        .keys()
        .filter(
            |k| matches!(k, Key::Rig(kw, t, _) if (matches!(kw.as_str(), "bone" | "pose" | "ik" | "con") && t.starts_with(&pre)) || (kw == "con" && t == n)),
        )
        .cloned()
        .collect();
    clear(ks, no, lines, index);
    rm_moves(|t| t.starts_with(&pre) && !index.contains_key(&Key::Ent("obj", t.to_string())), no, lines);
    for l in lines.iter_mut() {
        let t = text::tokens(&l.0);
        let has = |key: &str| {
            t.iter()
                .any(|x| text::kv(&x.text).is_some_and(|(k, v)| k == key && text::unquote(v) == n))
        };
        if has("armature") {
            l.0 = text::drop_key(&l.0, "armature", 1);
            l.1 = Some(no);
        }
        if has("parent")
            && t.iter()
                .any(|x| text::kv(&x.text).is_some_and(|(k, _)| k == "bone"))
        {
            l.0 = text::drop_key(&l.0, "bone", 1);
            l.1 = Some(no);
        }
    }
}

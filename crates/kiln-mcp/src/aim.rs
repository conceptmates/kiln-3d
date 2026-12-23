//! `aim=<object|x,y,z>` on a `light` or `cam` edit line: the server turns it into the `rot=` that
//! points the light or camera (local -Z, +Y up, no roll) at the target, both where they stand after the
//! whole edit. Agent test P2 motion: 3 of 4 runs tried `aim=` / `target=` on a
//! light and paid an error plus a manual `rot=` each.
use crate::text;
use kiln_ir::math::{euler_to_quat, mat3_to_euler, mat4_decompose, quat_to_mat3, Mat4};
use kiln_ir::{Id, Scene};
use std::collections::HashMap;

/// Euler XYZ degrees (Blender) that point local -Z from `from` at `to`, +Y up.
///
/// ```
/// let r = kiln_mcp::aim::rot_to([0.0, -4.0, 0.0], [0.0, 0.0, 0.0]);
/// assert!((r[0] - 90.0).abs() < 1e-3 && r[1] == 0.0 && r[2].abs() < 1e-3, "{r:?}");
/// let r = kiln_mcp::aim::rot_to([0.0, 0.0, 5.0], [0.0, 0.0, 0.0]);
/// assert_eq!(r, [0.0, 0.0, 0.0]); // straight down
/// let r = kiln_mcp::aim::rot_to([4.0, 0.0, 0.0], [0.0, 0.0, 0.0]);
/// assert!((r[0] - 90.0).abs() < 1e-3 && (r[2] - 90.0).abs() < 1e-3, "{r:?}");
/// ```
pub fn rot_to(from: [f64; 3], to: [f64; 3]) -> [f64; 3] {
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-9);
    let d = d.map(|x| x / len);
    let a = (-d[2]).clamp(-1.0, 1.0).acos().to_degrees();
    let h = (d[0] * d[0] + d[1] * d[1]).sqrt();
    let c = if h < 1e-6 {
        0.0
    } else {
        (-d[0]).atan2(d[1]).to_degrees()
    };
    let r = |x: f64| (x * 1000.0).round() / 1000.0 + 0.0;
    [r(a), 0.0, r(c)]
}

/// `x,y,z`.
pub(crate) fn v3(v: &str) -> Option<[f64; 3]> {
    let n: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    (n.len() == 3).then(|| [n[0], n[1], n[2]])
}

/// Words for `aim`.
const WORDS: &[&str] = &["aim", "target", "look_at", "lookat", "lookAt"];

/// A `light` / `cam` statement with `aim=` (also `target=`, `look_at=`): the statement without it and without the `rot=` it
/// replaces, the name, and what it aims at. `None` for every other statement.
///
/// ```
/// let t = kiln_mcp::aim::taken("light Key area power=300 pos=0,-4,0 aim=Box").unwrap();
/// assert_eq!(t, ("light Key area power=300 pos=0,-4,0".into(), "Key".into(), "Box".into()));
/// assert!(kiln_mcp::aim::taken("obj Box aim=0,0,0").is_none());
/// ```
pub fn taken(st: &str) -> Option<(String, String, String)> {
    let toks = text::tokens(st);
    let kw = text::keyword(&toks.first()?.text);
    if !matches!(kw.as_str(), "light" | "cam") {
        return None;
    }
    let key = |t: &text::Tok| text::kv(&t.text).map(|x| x.0.trim_end_matches('+').to_string());
    let is = |t: &text::Tok, k: &[&str]| key(t).is_some_and(|x| k.contains(&x.as_str()));
    let to = toks.iter().find(|t| is(t, WORDS)).and_then(|t| Some(text::kv(&t.text)?.1.to_string()))?;
    let name = text::unquote(&toks.get(1)?.text);
    let rest = toks.iter().filter(|t| !is(t, WORDS) && !is(t, &["rot", "rotation"]));
    Some((rest.map(|t| t.text.clone()).collect::<Vec<_>>().join(" "), name, to))
}

/// `focus=` or `sharp=` of a camera on a thing that only a `code` block makes.
#[derive(Clone, Debug, PartialEq)]
pub struct Sharp {
    pub cam: String,
    pub to: String,
    /// `sharp=`, else `focus=`.
    front: bool,
}

/// A `cam` line whose `focus=`, `focus_obj=` or `sharp=` is a name that `made` knows: the line with a distance of 1 m in its
/// place, and what to measure.
///
/// ```
/// let (st, a) = kiln_mcp::aim::sharp("cam Cam lens=50 focus=Row.1", &|n| n == "Row.1").unwrap();
/// assert_eq!((st.as_str(), a.cam.as_str(), a.to.as_str()), ("cam Cam lens=50 focus=1", "Cam", "Row.1"));
/// assert!(kiln_mcp::aim::sharp("cam Cam focus=Box", &|_| false).is_none());
/// ```
pub fn sharp(st: &str, made: &dyn Fn(&str) -> bool) -> Option<(String, Sharp)> {
    let toks = text::tokens(st);
    if text::keyword(&toks.first()?.text) != "cam" {
        return None;
    }
    let mut found = None;
    let mut out = vec![];
    for t in &toks {
        let kv = text::kv(&t.text).filter(|(k, v)| {
            matches!(*k, "focus" | "focus_obj" | "sharp") && v.trim().parse::<f64>().is_err() && made(&text::unquote(v))
        });
        out.push(match kv {
            Some((k, v)) => {
                found = Some((text::unquote(v), k == "sharp"));
                format!("{}=1", if k == "sharp" { k } else { "focus" })
            }
            None => t.text.clone(),
        });
    }
    let (to, front) = found?;
    Some((out.join(" "), Sharp { cam: text::unquote(&toks.get(1)?.text), to, front }))
}

impl Sharp {
    /// Focus the camera at `d` metres.
    pub fn set(&self, s: &mut Scene, d: f32) {
        let d = (d * 1000.0).round() / 1000.0;
        let cam = s.objects.iter_mut().find(|o| o.name == self.cam);
        let Some(kiln_ir::ObjKind::Camera(c)) = cam.map(|o| &mut o.kind) else { return };
        match &mut c.dof {
            _ if self.front => c.sharp = Some(kiln_ir::shot::Sharp::At(d)),
            Some(f) => (f.focus, f.focus_obj) = (d, None),
            None => {}
        }
    }
}

/// Turn the light or camera `name` so that it looks at `to` (`<object>` or `x,y,z`) in the scene `s` whose objects stand at
/// `world`: with everything the same edit made and moved. A parent carries it. `mid`: the middle of the thing called `to`, which
/// it looks at then; an object without a mesh is looked at where it stands.
///
/// ```
/// let turned = |src: &str| {
///     let mut s = kiln_lang::parse(&format!("kiln 1\nscene s\nmesh b cube\nobj Box mesh=b\nobj Rig rot=0,0,90\n{src}\n")).unwrap();
///     let w = kiln_oracle::Anim::default().pose(&s, 0.0);
///     kiln_mcp::aim::turn(&mut s, &w, "Key", "Box", None).unwrap();
///     kiln_lang::print(&s).lines().find(|l| l.starts_with("light")).unwrap().to_string()
/// };
/// assert!(turned("light Key area pos=0,-4,0").contains("rot=90,0,0"));
/// assert!(turned("light Key area pos=4,0,0").contains("rot=90,0,90"));
/// assert!(turned("light Key area pos=-4,0,0 parent=Rig").contains("rot=90,0,-90")); // Rz90 * Rz-90 Rx90 = Rx90
/// ```
pub fn turn(s: &mut Scene, world: &HashMap<Id, Mat4>, name: &str, to: &str, mid: Option<[f64; 3]>) -> Result<(), String> {
    let at = |m: &Mat4| [m[0][3], m[1][3], m[2][3]];
    let find = |n: &str| s.objects.iter().find(|o| o.name == n);
    let target = mid
        .or_else(|| v3(to))
        .or_else(|| find(&text::unquote(to)).and_then(|o| world.get(&o.id)).map(at))
        .ok_or_else(|| format!("aim={to}: no object or x,y,z by that name"))?;
    let o = find(name).ok_or_else(|| format!("aim=: there is no {name}"))?;
    let from = world.get(&o.id).map(at).unwrap_or_default();
    let mut r = rot_to(from, target);
    // rot= is local: undo what the parent turns
    if let Some(m) = o.parent.and_then(|p| world.get(&p)) {
        let rw = quat_to_mat3(euler_to_quat(r.map(f64::to_radians)));
        let rp = quat_to_mat3(mat4_decompose(m).1);
        let mut rl = [[0.0; 3]; 3];
        for (i, row) in rl.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = (0..3).map(|k| rp[k][i] * rw[k][j]).sum();
            }
        }
        r = mat3_to_euler(&rl).map(f64::to_degrees);
    }
    let id = o.id;
    if let Some(o) = s.object_mut(id) {
        o.xf.rot = r.map(|d| kiln_lang::num::deg_to_rad((d * 100.0).round() / 100.0 + 0.0));
    }
    Ok(())
}

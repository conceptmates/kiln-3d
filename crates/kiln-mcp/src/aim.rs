//! `aim=<object|x,y,z>` on a `light` or `cam` edit line: the server turns it into the `rot=` that
//! points the light or camera (local -Z, +Y up, no roll) at the target, from the line's `pos=` or
//! the object's current position. Agent test P2 motion: 3 of 4 runs tried `aim=` / `target=` on a
//! light and paid an error plus a manual `rot=` each.
use kiln_ir::Scene;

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

fn v3(v: &str) -> Option<[f64; 3]> {
    let n: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    (n.len() == 3).then(|| [n[0], n[1], n[2]])
}

/// A `light` / `cam` statement with `aim=` (also `target=`, `look_at=`): the statement with it
/// replaced by `rot=`, or an error message. Other statements come back unchanged.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh b cube\nobj Box mesh=b pos=0,0,0\n").unwrap();
/// let st = kiln_mcp::aim::rewrite("light Key area power=300 pos=0,-4,0 aim=Box", &s).unwrap();
/// assert_eq!(st, "light Key area power=300 pos=0,-4,0 rot=90,0,0");
/// assert!(kiln_mcp::aim::rewrite("light Key area aim=Nope", &s).is_err());
/// assert_eq!(kiln_mcp::aim::rewrite("obj Box aim=0,0,0", &s).unwrap(), "obj Box aim=0,0,0");
/// // under a parent turned 90° about Z: pos= is parent space, rot= comes out local
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh b cube\nobj Box mesh=b pos=0,0,0\nobj Rig pos=0,0,0 rot=0,0,90\n").unwrap();
/// let st = kiln_mcp::aim::rewrite("light Key area pos=-4,0,0 parent=Rig aim=Box", &s).unwrap();
/// assert_eq!(st, "light Key area pos=-4,0,0 parent=Rig rot=90,0,-90"); // Rz90 * Rz-90 Rx90 = Rx90
/// ```
pub fn rewrite(st: &str, s: &Scene) -> Result<String, String> {
    let toks = crate::text::tokens(st);
    let kw = toks.first().map(|t| crate::text::keyword(&t.text));
    if !matches!(kw.as_deref(), Some("light") | Some("cam")) {
        return Ok(st.to_string());
    }
    let aim = toks.iter().position(|t| {
        crate::text::kv(&t.text).is_some_and(|(k, _)| matches!(k, "aim" | "target" | "look_at"))
    });
    let Some(ai) = aim else {
        return Ok(st.to_string());
    };
    let name = toks
        .get(1)
        .map(|t| crate::text::unquote(&t.text))
        .unwrap_or_default();
    let world = kiln_oracle::Anim::default().pose(s, s.timeline.start as f32);
    let at = |n: &str| {
        s.objects
            .iter()
            .find(|o| o.name == n)
            .and_then(|o| world.get(&o.id))
            .map(|m| [m[0][3], m[1][3], m[2][3]])
    };
    let (_, tv) = crate::text::kv(&toks[ai].text).unwrap_or_default();
    let target = v3(tv)
        .or_else(|| at(&crate::text::unquote(tv)))
        .ok_or_else(|| format!("aim={tv}: no object or x,y,z by that name"))?;
    // a parent (the line's parent= or the object's): pos= is in its space and rot= is local,
    // so aim from the world position and undo the parent's rotation (mcp5 follow-up)
    let parent = toks
        .iter()
        .find_map(|t| match crate::text::kv(&t.text) {
            Some(("parent", v)) => Some(crate::text::unquote(v)),
            _ => None,
        })
        .and_then(|p| s.objects.iter().find(|o| o.name == p).map(|o| o.id))
        .or_else(|| {
            s.objects
                .iter()
                .find(|o| o.name == name)
                .and_then(|o| o.parent)
        })
        .and_then(|id| world.get(&id).copied());
    let local_pos = toks.iter().find_map(|t| match crate::text::kv(&t.text) {
        Some(("pos" | "location" | "loc" | "position", v)) => v3(v),
        _ => None,
    });
    let from = match (local_pos, &parent) {
        (Some(p), Some(m)) => kiln_ir::math::mat4_point(m, p),
        (Some(p), None) => p,
        (None, _) => at(&name).unwrap_or([0.0; 3]),
    };
    let mut r = rot_to(from, target);
    if let Some(m) = &parent {
        use kiln_ir::math::*;
        let rw = quat_to_mat3(euler_to_quat(r.map(f64::to_radians)));
        let rp = quat_to_mat3(mat4_decompose(m).1);
        // local = Rp^T * Rw
        let mut rl = [[0.0; 3]; 3];
        for (i, row) in rl.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = (0..3).map(|k| rp[k][i] * rw[k][j]).sum();
            }
        }
        r = mat3_to_euler(&rl).map(|x| (x.to_degrees() * 1000.0).round() / 1000.0 + 0.0);
    }
    let n = |x: f64| kiln_oracle::report::num(x, 2);
    let rot = format!("rot={},{},{}", n(r[0]), n(r[1]), n(r[2]));
    Ok(toks
        .iter()
        .enumerate()
        .filter(|(i, t)| {
            *i == ai
                || !crate::text::kv(&t.text).is_some_and(|(k, _)| matches!(k, "rot" | "rotation"))
        })
        .map(|(i, t)| if i == ai { rot.clone() } else { t.text.clone() })
        .collect::<Vec<_>>()
        .join(" "))
}

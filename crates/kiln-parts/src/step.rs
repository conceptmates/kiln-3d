//! `detail=auto`: which step a tree needs, from how wide its leaves are in the picture, not from metres.
//!
//! The camera's nearest point in the whole shot decides once, so nothing changes while the film runs. The word that comes out
//! (`near`, `mid`, `far`) is what the scene keeps; writing it by hand pins it.
use crate::params::Params;
use crate::PartError;
use kiln_ir::{ObjKind, Prop, Scene};
use kiln_oracle::Anim;
use std::path::Path;

/// Leaves wider than this many pixels get their drawn picture.
const NEAR: f64 = 22.0;
/// Below this one bigger leaf stands for several.
const FAR: f64 = 2.0;

/// The step for a leaf that is `px` pixels wide.
pub(crate) fn word(px: f64) -> &'static str {
    match px {
        p if p >= NEAR => "near",
        p if p >= FAR => "mid",
        _ => "far",
    }
}

/// Puts the step in place of `detail=auto` (`seen=` metres: how near the camera comes) and says why; nothing to say without it.
pub(crate) fn auto(
    scene: &Scene,
    project: &Path,
    part: &str,
    kv: &mut Vec<(String, String)>,
    place: Option<([f32; 3], [f32; 3])>,
) -> Result<Option<String>, PartError> {
    if !matches!(part, "tree" | "bush") {
        return Ok(None);
    }
    let seen = kv
        .iter()
        .position(|p| p.0 == "seen")
        .map(|i| kv.remove(i).1);
    let Some(at) = kv.iter().position(|p| p.0 == "detail" && p.1 == "auto") else {
        return match seen {
            None => Ok(None),
            Some(_) => Err(PartError::new("seen", "seen= belongs to detail=auto", "")),
        };
    };
    kv.remove(at);
    let bad = |m: &str| PartError::new("detail", m, "or write detail=near, mid or far");
    let seen = match seen {
        None => None,
        Some(v) => match v.trim_end_matches('m').parse::<f64>() {
            Ok(d) if d > 0.0 && d.is_finite() => Some(d),
            _ => return Err(bad("seen= is how near the camera comes, in metres")),
        },
    };
    let def = crate::find(part)?;
    let p = crate::params::resolve(def.name, def.params, kv)?;
    let (px, d) = match (seen, place) {
        (None, None) => {
            return Err(bad(
                "detail=auto needs seen=<metres to the nearest one> for many copies",
            ))
        }
        (seen, place) => {
            let [pos, scale] = place.map_or([[0.0; 3], [1.0; 3]], |p| [p.0, p.1]);
            let px = look(scene, project, |cam| {
                seen.unwrap_or_else(|| away(part, &p, cam, pos, scale))
            });
            px.ok_or_else(|| bad("detail=auto needs a camera in the scene"))?
        }
    };
    let leaf = crate::sprig::wide(part, &p) * place.map_or(1.0, |p| f64::from(p.1[2]).abs());
    let w = word(px * leaf);
    kv.push(("detail".into(), w.into()));
    Ok(Some(format!(
        "detail={w} (a leaf is {:.1} pixels wide at {d:.1} m, the nearest)",
        px * leaf
    )))
}

/// Metres from the camera to the crown.
fn away(part: &str, p: &Params, cam: [f64; 3], pos: [f32; 3], scale: [f32; 3]) -> f64 {
    let h = p.f("h") * f64::from(scale[2]).abs();
    let r = f64::from(scale[0]).abs()
        * match part {
            "bush" => p.f("w") / 2.0,
            _ => 0.35 * p.f("h") * p.f("wide"),
        };
    let d: [f64; 3] = std::array::from_fn(|i| cam[i] - f64::from(pos[i]));
    let up = (d[2] - d[2].clamp(0.0, h)).abs();
    let side = (d[0].hypot(d[1]) - r).max(0.0);
    side.hypot(up).max(0.1)
}

/// Most pixels per metre over the shot, and the distance where that is.
fn look(s: &Scene, project: &Path, away: impl Fn([f64; 3]) -> f64) -> Option<(f64, f64)> {
    let anim = Anim::load(s, &mut kiln_io::glb::Assets::new(project));
    let by: std::collections::HashMap<_, _> = s.objects.iter().map(|o| (o.id, o)).collect();
    let mut best: Option<(f64, f64)> = None;
    let mut last = None;
    for f in s.timeline.start..=s.timeline.end.max(s.timeline.start) {
        let Some(id) = s.active_camera(f) else {
            continue;
        };
        let cam = by.get(&id)?;
        let ObjKind::Camera(c) = &cam.kind else {
            continue;
        };
        let read = |id, prop| {
            let t = anim.tracks.get(&id)?.iter().find(|t| t.prop == prop)?;
            Some(kiln_io::extras::sample(t, f as f32))
        };
        // up through its parents
        let (mut p, mut o) = ([0.0; 3], Some(*cam));
        for _ in 0..100 {
            let Some(x) = o else { break };
            let mut xf = x.xf;
            for (prop, to) in [
                (Prop::Pos, &mut xf.pos),
                (Prop::Rot, &mut xf.rot),
                (Prop::Scale, &mut xf.scale),
            ] {
                if let Some(v) = read(x.id, prop).filter(|v| v.len() >= 3) {
                    to.copy_from_slice(&v[..3]);
                }
            }
            let mut m = xf.matrix();
            if let Some(q) = read(x.id, Prop::Quat).filter(|v| v.len() >= 4) {
                let q = kiln_ir::math::quat_normalize([0, 1, 2, 3].map(|i| f64::from(q[i])));
                m = kiln_ir::math::trs_to_mat4(xf.pos.map(f64::from), q, xf.scale.map(f64::from));
            }
            p = std::array::from_fn(|i| m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2] + m[i][3]);
            o = x.parent.and_then(|i| by.get(&i).copied());
        }
        let lens = read(id, Prop::Lens).and_then(|v| v.first().copied());
        let lens = f64::from(lens.unwrap_or(c.lens));
        if last == Some((p, lens)) {
            continue;
        }
        last = Some((p, lens));
        let [w, h] = s.render.res.map(|x| f64::from(x * s.render.pct) / 100.0);
        let d = away(p);
        let px = w.max(h) * lens / f64::from(c.sensor).max(1e-3) / d;
        if best.is_none_or(|b| px > b.0) {
            best = Some((px, d));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(text: &str, args: &[(&str, &str)], pos: Option<[f32; 3]>) -> Result<String, PartError> {
        let s = kiln_lang::parse(text).expect("scene");
        let mut kv: Vec<_> = args
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        kv.push(("detail".into(), "auto".into()));
        let said = auto(
            &s,
            Path::new("."),
            "tree",
            &mut kv,
            pos.map(|p| (p, [1.0; 3])),
        )?;
        assert!(said.expect("why").contains(&kv.last().expect("step").1));
        assert!(kv.iter().all(|p| p.0 != "seen"));
        Ok(kv.pop().expect("step").1)
    }

    /// The same distance is far in a small picture and nearer in a big one with a long lens.
    #[test]
    fn pixels_choose_not_metres() {
        let cam = |res: &str, lens: u32| {
            format!("render res={res}\ncam C lens={lens} pos=0,-40,1.6 rot=90,0,0\n")
        };
        let at = Some([0.0; 3]);
        let oak = [("kind", "oak"), ("h", "12")];
        for (res, lens, want) in [
            ("640x360", 35, "far"),
            ("1920x1080", 35, "mid"),
            ("1920x1080", 85, "mid"),
            ("3840x2160", 300, "near"),
        ] {
            assert_eq!(
                step(&cam(res, lens), &oak, at).expect(res),
                want,
                "{res} {lens}"
            );
        }
        let many = [("kind", "oak"), ("seen", "3")];
        assert_eq!(
            step(&cam("1920x1080", 35), &many, None).expect("3 m"),
            "near"
        );
        assert!(
            step(&cam("1920x1080", 35), &oak, None).is_err(),
            "copies: where?"
        );
        assert!(step("render res=640x360\n", &oak, at).is_err(), "no camera");
    }

    /// One step for the whole shot: the camera's nearest point decides.
    #[test]
    fn the_nearest_point_of_the_path_decides() {
        let far = "timeline fps=24 frames=0..48\nrender res=1920x1080\ncam C lens=35 pos=0,-90,1.6 rot=90,0,0\n";
        let oak = [("kind", "oak"), ("h", "12")];
        let at = Some([0.0; 3]);
        assert_eq!(step(far, &oak, at).expect("still"), "far");
        let goes =
            format!("{far}clip Go\ntrack Go C.pos linear 0:0,-90,1.6 24:0,-6,1.6 48:0,-90,1.6\n");
        assert_eq!(step(&goes, &oak, at).expect("moves"), "near");
    }
}

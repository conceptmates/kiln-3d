//! `world pano=`: what a 360 picture is and what was measured in it, so that an agent that cannot see all of it can keep it
//! or take another; and the rule for the camera: a flat picture has no depth, so what is far slides when the camera travels.

use crate::text::quote;
use kiln_io::{glb::Assets, pano};
use kiln_ir::{LightKind, ObjKind, Scene};
use kiln_oracle::report::num;
use std::path::Path;

/// Sun lamps the scene has of its own.
fn suns(s: &Scene) -> bool {
    s.objects.iter().any(|o| o.visible && matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Sun))
}

/// The picture of `s` in words: `None` without one.
pub fn told(s: &Scene, dir: &Path) -> Option<String> {
    let p = s.world.pano.as_ref()?;
    let mut a = Assets::new(dir);
    let f = match pano::facts(s, p, &a) {
        Ok(f) => f,
        Err(e) => return Some(format!("! {e}; world pano= takes a 360 picture: .exr, .hdr, .jpg or .png, twice as wide as high, or a film of them (.mp4, p_####.jpg)")),
    };
    let r = pano::ride(s, &mut a)?;
    let mut out = vec![];
    let [w, h] = f.size;
    let whole = w.abs_diff(2 * h) <= 2;
    if !whole {
        out.push(format!("! not a full 360 picture: {w}x{h}, that is twice as wide as high; it is shown stretched"));
    }
    if f.seam > 4.0 || f.pole > 0.35 {
        let what = if f.seam > 4.0 { "left and right edge do not meet" } else { "the top row is not one point" };
        out.push(format!("! {what}: a wide panorama, not a 360 picture? A line shows in the sky"));
    }
    let [low, mid] = f.horizon;
    let level = if low.abs() > 4.0 { "! the horizon is not at its middle, so it is tilted or cut: ground= will be wrong; " } else { "" };
    let kind = if f.hdr { "its light is measured" } else { "a photo, its light is an estimate" };
    out.push(format!(
        "{level}{w}x{h}, {}{kind}, lowest skyline {}\u{b0}, usual {}\u{b0}",
        if whole && f.seam <= 4.0 { "closed all round, " } else { "" },
        num(low.into(), 1), num(mid.into(), 1)
    ));
    if let Some((n, stops)) = f.film {
        let all = (s.timeline.end - s.timeline.start).max(0) as usize + 1;
        out.push(format!("a film: {n} pictures, one a frame; dome and ground move, the light is their mean and stays"));
        if n < all {
            out.push(format!("! it is shorter than the scene: it stands still from f{}", s.timeline.start + n as i32 - 1));
        }
        if stops > 1.0 {
            out.push(format!("! its light changes by {} stops, that of the scene does not: cut it into scenes with one light each", num(stops.into(), 1)));
        }
    }
    let turn = f64::from(s.world.rot[2]).to_degrees();
    out.push(match f.sun {
        Some(sun) => {
            let to = sun.dir[1].atan2(sun.dir[0]).to_degrees() - turn;
            let z = (to + 90.0 + 180.0).rem_euclid(360.0) - 180.0;
            let c = sun.color.map(|c| num(c.into(), 2)).join(",");
            let line = format!("light Sun sun strength={} color={c} rot={},0,{} angle=0.53", num(sun.power.into(), 1), num(90.0 - sun.height(), 1), num(z, 1));
            let has = if suns(s) {
                "your own sun replaces the picture's; to stand where that one is: "
            } else {
                "lights and throws shadows already; to change it: "
            };
            format!("sun {}\u{b0} high, {}% of the light on the ground, {has}`{line}`", num(sun.height(), 0), num(f64::from(f.sunny) * 100.0, 0))
        }
        None => "no sun in it (overcast, shade or indoors): soft light, faint shadows".into(),
    });
    if f.under.abs() > 0.8 {
        out.push("something is right below the camera (tripod, patch or shadow): keep it out of view or put something on it".into());
    }
    let need = r.sharp * 360.0;
    if need > 1.5 * f64::from(w) {
        out.push(format!("! too coarse for this lens: {w} wide, {} would be sharp", num((need / 1024.0).ceil() * 1024.0, 0)));
    }
    let f_px = r.sharp * 180.0 / std::f64::consts::PI;
    let step = 2.0 * r.far / f_px.max(1.0) * f64::from(s.timeline.fps);
    out.push(format!("dome {} m away: turning is free, travel up to {} m/s", num(r.far, 0), num(step, 1)));
    // no guess behind anyone's back: the distance is offered, the picture decides
    if let (Some(h), None, Some(foot)) = (p.ground, p.dome, f.foot) {
        let [far, mid, near] = foot.map(|a| f64::from(h) / f64::from(a).max(0.35).to_radians().tan());
        if far < 0.75 * r.far {
            out.push(format!(
                "the clearest edge on the ground is about {} m away ({} to {} m round you): if trees or walls start there, dome={} stands them up, now their feet lie on the floor; if it is only a path, leave it",
                num(mid, 0), num(near, 0), num(far, 0), num(far.ceil(), 0)
            ));
        }
    }
    out.push(format!("air for fog: fog_color={}", hue(f.haze)));
    out.push("people, cars and signs in it are not measured: look at the file before you keep it".into());
    Some(format!("pano {}: {}", quote(&p.file), out.join("\n  ")))
}

/// A colour with its largest part at most 1.
fn hue(c: [f32; 3]) -> String {
    let m = c[0].max(c[1]).max(c[2]).max(1.0);
    c.map(|x| num((x / m).into(), 2)).join(",")
}

/// What the cameras do that a picture cannot follow.
pub fn wrong(s: &Scene, dir: &Path) -> Vec<String> {
    let Some(p) = &s.world.pano else { return vec![] };
    let mut out = vec![];
    let Some(r) = pano::ride(s, &mut Assets::new(dir)) else { return out };
    if r.over > 0.5 {
        let near = if p.ground.is_some() {
            "a flat place takes about 1 m of travel; with high things nearer than 10 m under half a metre, or only turn"
        } else {
            "all of it is far away: with near things in the picture only turn, or say ground="
        };
        let (bad, what) = match r.slide > 2.0 {
            true => ("! ", format!(" at f{}, a real one stands still: dome={} (or more), or a slower camera", r.frame, num(r.right.ceil(), 0))),
            false => ("", String::new()),
        };
        out.push(format!("{bad}pano: the camera travels, so the far view slides {} px over the shot, {} px a frame{what}; {near}", num(r.over, 0), num(r.slide, 1)));
    }
    if r.away > r.far / 3.0 && p.ground.is_some() {
        out.push(format!("! pano: a camera is {} m from where the picture was taken, the dome only {} m: what stands in it looks bent; stay near, or pano_at=", num(r.away, 0), num(r.far, 0)));
    }
    out
}

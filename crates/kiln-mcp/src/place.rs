//! `world pano=`: what a 360 picture is and what was measured in it, so that an agent that cannot see all of it can keep it
//! or take another; and the rule for the camera: a flat picture has no depth, so what is far slides when the camera travels.

use crate::text::quote;
use kiln_io::pano::{self, Facts, SunAt};
use kiln_io::{glb::Assets, snap::Eye, stand::Stands};
use kiln_ir::{Id, LightKind, ObjKind, Object, Pano, Scene};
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
        Ok(Facts { photo: Some(e), sun, .. }) => {
            let at = pano::stand(s, p, &mut a);
            let far = pano::reach(s, p, at, &mut a);
            let stands = pano::stands(p, &e, 0.98 * far, &a).ok().flatten();
            return Some(one(s, p, &e, sun, stands.as_ref()));
        }
        Ok(f) => f,
        Err(e) if p.photo.is_some() => return Some(format!("! {e}; world photo= takes a JPEG, PNG or WebP picture")),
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

/// An ordinary photo as a place, in words.
fn one(s: &Scene, p: &Pano, e: &Eye, sun: Option<SunAt>, stands: Option<&Stands>) -> String {
    let said = p.photo.unwrap_or_default();
    let mut out = vec![];
    let lens = if e.known { "" } else { " is a guess (a phone): lens=" };
    let at = match (said.horizon, e.edge, e.ground) {
        (Some(_), ..) => "",
        (_, _, Some(_)) if e.edge.is_none() => ", by the flat ground in the depth file",
        (_, Some(_), _) => ", where the sky ends in a straight line",
        _ => " is a guess, its middle: level lines that run away from you (roofs, tables, a road) meet at eye level, say it as horizon=",
    };
    out.push(format!("{}x{}, lens {} mm{lens}; eye level at {}{at}", e.size[0], e.size[1], num(e.mm.into(), 0), num(e.horizon.into(), 2)));
    if let Some([fall, _]) = e.edge.filter(|x| said.roll == 0.0 && x[0].abs() >= 0.5) {
        out.push(format!("that line falls {}\u{b0} to the {}: roll={} sets it straight", num(f64::from(fall).abs(), 1), if fall > 0.0 { "right" } else { "left" }, num(fall.into(), 1)));
    }
    if let Some([at, fall, _]) = e.ground {
        if (at - e.horizon).abs() > 0.02 {
            out.push(format!("! the flat ground in the depth file has eye level at {}: horizon= that, or the ground is a slope", num(at.into(), 2)));
        }
        if (fall - said.roll).abs() >= 1.0 {
            out.push(format!("that ground falls {}\u{b0} to the {}: roll={} sets it straight", num(f64::from(fall).abs(), 1), if fall > 0.0 { "right" } else { "left" }, num(fall.into(), 1)));
        }
    }
    if let Some(t) = stands {
        let size = match t.floor {
            Some(f) => format!("its flat ground, {}% of the photo, gives the metres", num(f64::from(f.share) * 100.0, 0)),
            None => "! no flat ground in it, so its numbers are taken as metres".into(),
        };
        out.push(format!(
            "depth: {size}; {}% stands up, {} to {} m away: things go behind it, their shadows fall on flat ground only",
            num(f64::from(t.share) * 100.0, 0), num(t.from.into(), 1), num(t.to.into(), 1)
        ));
    } else if p.depth.is_none() {
        out.push("nothing goes behind what stands in it: that takes depth=<.npz, .npy or .exr of a depth program>".into());
    }
    if let Some(h) = p.ground {
        out.push(format!("flat ground {} m under it, things at z=0 stand on it: too large or small beside what is in the photo? ground= is how high it was held", num(h.into(), 2)));
    }
    let turn = f64::from(s.world.rot[2]).to_degrees();
    let lamp = |to: f64, high: f64| format!("rot={},0,{}", num(90.0 - high, 0), num((to + 90.0 + 180.0).rem_euclid(360.0) - 180.0, 0));
    out.push(match sun {
        Some(x) => {
            let to = x.dir[1].atan2(x.dir[0]).to_degrees() - turn;
            let mine = if suns(s) { "your own sun replaces it" } else { "it lights the scene already" };
            format!("a sun or a bright lamp is in it, {}\u{b0} high: {mine}; as a lamp of yours: {}", num(x.height(), 0), lamp(to, x.height()))
        }
        None => {
            let from = |to: f64| lamp(to - turn, 45.0);
            format!(
                "soft light only, no sun in it. Look at the photo: are there hard shadows? Then `light Sun sun strength=3.5 angle=0.53` (the soft light steps back for it) and, as they fall to the right {}, left {}, towards you {}, away from you {}",
                from(180.0), from(0.0), from(90.0), from(-90.0)
            )
        }
    });
    out.push("only this side is real: turn and zoom inside it, travel under 1 m; round it are its soft colours".into());
    format!("photo {}: {}", quote(&p.file), out.join("\n  "))
}

/// A new photo and its camera: one that nobody has touched, and one that this set for the photo before, goes where the photo
/// was taken. Any other stays, and the answer has the line for it.
pub fn camera(was: &Scene, s: &mut Scene, dir: &Path) -> Option<String> {
    let of = |s: &Scene| (s.world.pano.clone(), s.render.res, s.world.rot);
    s.world.pano.as_ref()?.photo?;
    if of(was) == of(s) {
        return None;
    }
    let cams = |s: &Scene| -> Vec<Object> { s.objects.iter().filter(|o| matches!(o.kind, ObjKind::Camera(_))).cloned().collect() };
    let all = cams(s);
    let line = |n: &str, (pos, mm, rot): &([f64; 3], f64, [f64; 2])| {
        format!("cam {} lens={} pos={} rot={},0,{}", quote(n), num(*mm, 2), pos.map(|x| num(x, 3)).join(","), num(rot[0], 2), num(rot[1], 2))
    };
    let same = |o: &Object, (pos, mm, rot): &([f64; 3], f64, [f64; 2])| {
        let ObjKind::Camera(c) = &o.kind else { return false };
        let near = |a: f32, b: f64| (f64::from(a) - b).abs() < 2e-3;
        let r = o.xf.rot.map(f32::to_degrees);
        near(c.lens, *mm) && (0..3).all(|k| near(o.xf.pos[k], pos[k])) && near(r[0], rot[0]) && r[1].abs() < 1e-3 && near(r[2], rot[1])
    };
    let place = |s: &Scene, o: &Object, first: bool| {
        let ObjKind::Camera(c) = &o.kind else { return None };
        pano::taken(s, (!first).then_some([o.xf.pos[0], o.xf.pos[1]]), c.sensor, &Assets::new(dir))
    };
    let shape = |s: &Scene| {
        let [w, h] = s.world.pano.as_ref().and_then(|p| pano::facts(s, p, &Assets::new(dir)).ok()).map_or([1, 1], |f| f.size).map(f64::from);
        let [x, y] = s.render.res.map(f64::from);
        let part = (x * h / (y * w)).min(y * w / (x * h));
        let long = x.max(y);
        let all = if w > h { [long, long * h / w] } else { [long * w / h, long] }.map(|x| (x / 2.0).round() * 2.0);
        if part > 0.97 { String::new() } else { format!("; the film shows {}% of the photo, render res={}x{} all of it", num(part * 100.0, 0), num(all[0], 0), num(all[1], 0)) }
    };
    match &all[..] {
        [] => {
            let to = pano::taken(s, None, 36.0, &Assets::new(dir))?;
            let name = ["Cam", "PhotoCam"].into_iter().find(|n| s.objects.iter().all(|o| o.name != *n))?;
            let new = kiln_lang::parse(&format!("kiln 1\nscene s\n{}\n", line(name, &to))).ok()?;
            let mut o = cams(&new).pop()?;
            o.id = Id(0);
            s.add_object(o);
            Some(format!("the scene had no camera, now it has the photo's: {}{}", line(name, &to), shape(s)))
        }
        [o, rest @ ..] => {
            let start = ([0.0, -4.0, 1.2], 50.0, [80.0, 0.0]);
            let before = was.objects.iter().find(|b| b.name == o.name && b.xf == o.xf && b.kind == o.kind);
            let ours = before.is_some_and(|b| same(b, &start) || place(was, b, true).is_some_and(|w| same(b, &w)));
            let held = !o.cons.is_empty() || o.parent.is_some() || s.clips.iter().flat_map(|c| &c.tracks).any(|t| t.target == o.id);
            let stays = !ours || held || !rest.is_empty();
            let to = place(s, o, !stays)?;
            if same(o, &to) {
                return None;
            }
            let l = line(&o.name, &to);
            if stays {
                return Some(format!("your camera stays as it is; to see the photo as it was taken: `{l}`{}", shape(s)));
            }
            let (id, name) = (o.id, quote(&o.name));
            let o = s.objects.iter_mut().find(|o| o.id == id)?;
            o.xf.pos = to.0.map(|x| x as f32);
            o.xf.rot = [to.2[0].to_radians() as f32, 0.0, to.2[1].to_radians() as f32];
            if let ObjKind::Camera(c) = &mut o.kind {
                c.lens = to.1 as f32;
            }
            Some(format!("{name}, which nobody had moved, stands where the photo was taken: {l}{}", shape(s)))
        }
    }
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
    let mut a = Assets::new(dir);
    let name = if p.photo.is_some() { "photo" } else { "pano" };
    if let Some((f, share)) = p.photo.and_then(|_| pano::facts(s, p, &a).ok()?.photo).and_then(|e| pano::beside(s, &e.lens(), &mut a)).filter(|b| b.1 > 0.04) {
        out.push(format!("! photo: at f{f} {}% of the view is beside the photo, only soft colours there: turn back, a longer lens on the camera, or a wider photo", num(share * 100.0, 0)));
    }
    let Some(r) = pano::ride(s, &mut a) else { return out };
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
        out.push(format!("{bad}{name}: the camera travels, so the far view slides {} px over the shot, {} px a frame{what}; {near}", num(r.over, 0), num(r.slide, 1)));
    }
    if r.away > r.far / 3.0 && p.ground.is_some() {
        out.push(format!("! {name}: a camera is {} m from where the picture was taken, the dome only {} m: what stands in it looks bent; stay near, or pano_at=", num(r.away, 0), num(r.far, 0)));
    }
    out
}

//! Camera and finish: motion blur, focus, exposure, bloom.
use super::*;
use crate::view::pose_at;
use kiln_ir::phys::BodyKind;
use kiln_ir::{ObjKind, Prop};
use kiln_oracle::bvh::V3;
use kiln_oracle::geo::{inverse, xform};
use kiln_oracle::{CamView, RayOpts};

/// Pixels per frame (1920 wide) above which a sharp moving thing strobes.
const FAST: f32 = 12.0;

/// Fastest thing on screen: `(pixels per frame at 1920, object or camera name, share of the frame)`.
fn fastest(v: &View) -> Option<(f32, String, f32)> {
    let t = &v.s.timeline;
    let cam = v.cam.as_ref()?;
    if t.end <= t.start || v.anim.tracks.is_empty() {
        return None;
    }
    let ci = v.idx[&cam.id];
    // what passes through the frame need not be in it now: rank by how large it looks from the camera
    let look = |k: usize| {
        let w = v.size(k) * v.px_per_m(v.obs[k].dist) / 1920.0;
        v.obs[k].seen.max((w * w).min(0.25))
    };
    let mut movers: Vec<usize> = (0..v.obs.len())
        .filter(|&k| v.obs[k].moves && look(k) > 0.001)
        .collect();
    movers.sort_by(|a, b| look(*b).total_cmp(&look(*a)).then(a.cmp(b)));
    movers.truncate(12);
    let mut still: Vec<usize> = vec![];
    if movers.is_empty() && !v.moving[ci] {
        return None;
    }
    if v.moving[ci] {
        still = (0..v.obs.len())
            .filter(|&k| !v.obs[k].moves && v.obs[k].seen > 0.01)
            .collect();
        still.truncate(12);
    }
    let pts = |k: usize| -> Vec<(Option<usize>, V3)> {
        let o = &v.obs[k];
        if o.skinned {
            // a few joints
            let ObjKind::Mesh(m) = &v.ob(k).kind else {
                return vec![];
            };
            let j: Vec<usize> =
                v.s.skins
                    .iter()
                    .find(|s| Some(s.id) == m.skin)
                    .map(|s| {
                        s.joints
                            .iter()
                            .filter_map(|j| v.idx.get(j).copied())
                            .collect()
                    })
                    .unwrap_or_default();
            return j
                .iter()
                .step_by((j.len() / 8).max(1))
                .map(|&j| (Some(j), [0.0; 3]))
                .collect();
        }
        let inv = inverse(&o.m);
        (0..8)
            .map(|c| {
                [0, 1, 2].map(|a| {
                    if c >> a & 1 == 1 {
                        o.bb.max[a]
                    } else {
                        o.bb.min[a]
                    }
                })
            })
            .map(|p| (Some(o.i), xform(&inv, p)))
            .collect()
    };
    let view = |f: i32| {
        let m = pose_at(v.s, v.anim, &v.idx, ci, f as f32);
        CamView {
            inv: inverse(&m),
            m,
            ..cam.clone()
        }
    };
    // stay inside the shot: a cut is not motion
    let (mut a0, mut a1) = (t.start, t.end);
    if let Some(s) = t
        .shots
        .iter()
        .find(|s| (s.start..=s.end).contains(&v.frame))
    {
        (a0, a1) = (s.start.max(a0), s.end.min(a1));
    }
    let mut best: Option<(f32, String, f32)> = None;
    let len = a1 - a0;
    for q in 0..6 {
        let f = a0 + (len - 1).max(0) * q / 5;
        let (a, b) = (view(f), view(f + 1));
        for &k in movers.iter().chain(&still) {
            let p = pts(k);
            let (mut sum, mut cnt) = (0.0, 0);
            for (i, l) in &p {
                let Some(i) = i else { continue };
                let (pa, pb) = if v.obs[k].moves {
                    (
                        xform(&pose_at(v.s, v.anim, &v.idx, *i, f as f32), *l),
                        xform(&pose_at(v.s, v.anim, &v.idx, *i, (f + 1) as f32), *l),
                    )
                } else {
                    let w = xform(&v.world[*i], *l);
                    (w, w)
                };
                if let (Some(x), Some(y)) = (a.project(pa), b.project(pb)) {
                    let (dx, dy) = (
                        (x.0 - y.0) * 1920.0,
                        (x.1 - y.1) * 1920.0 * a.half[1] / a.half[0],
                    );
                    let on = |p: &(f64, f64, f64)| {
                        (-0.1..1.1).contains(&p.0) && (-0.1..1.1).contains(&p.1)
                    };
                    if on(&x) || on(&y) {
                        sum += dx.hypot(dy) as f32;
                        cnt += 1;
                    }
                }
            }
            if cnt < 2 {
                continue;
            }
            let s = sum / cnt as f32;
            if best.as_ref().is_none_or(|b| s > b.0) {
                let name = if v.obs[k].moves {
                    v.ob(k).name.clone()
                } else {
                    cam.name.clone()
                };
                let share = if v.obs[k].moves { look(k) * 4.0 } else { 1.0 };
                best = Some((s, name, share));
            }
        }
    }
    best
}

/// The fastest thing that physics moves, as [`fastest`]; the simulation is not run. A body falls to what is under it, or as
/// long as the film lasts, or it starts with the speed its line gives.
fn falling(v: &View) -> Option<(f32, String, f32)> {
    let (t, cam) = (&v.s.timeline, v.cam.as_ref()?);
    let phys = v.s.physics.clone().unwrap_or_default();
    let frames = phys.frames.map_or(t.end - t.start, |[a, b]| b - a);
    if frames <= 0 || t.end <= t.start || t.fps <= 0.0 {
        return None;
    }
    let secs = frames as f32 / t.fps;
    let mut best: Option<(f32, String, f32)> = None;
    for (g, &k) in v.geo_ob.iter().enumerate() {
        let ob = v.ob(k);
        let Some(body) = ob.phys.as_ref().and_then(|p| p.body.as_ref()) else {
            continue;
        };
        if !matches!(body.kind, BodyKind::Active | BodyKind::Soft) || !ob.camera {
            continue;
        }
        let bb = v.obs[k].bb;
        let (c, half) = (bb.center(), bb.size().map(|x| x / 2.0));
        // where it is, and one frame on: at the start, and at three heights of the fall
        let mut steps = vec![(c, body.vel.map(|x| x / t.fps))];
        let pull = -phys.gravity[2];
        if pull > 0.0 {
            let far = 0.5 * pull * secs * secs;
            let down = |x: f32, y: f32| {
                let from = [c[0] + x * half[0], c[1] + y * half[1], bb.min[2] + 0.1 * half[2]];
                let opts = RayOpts {
                    skip: Some(g),
                    ..Default::default()
                };
                let hit = v.geo.ray(from, [0.0, 0.0, -1.0], far + half[2], opts);
                hit.map_or(far, |h| (h.1 - 0.1 * half[2]).max(0.0))
            };
            let at = [(0.0, 0.0), (0.5, 0.5), (-0.5, 0.5), (0.5, -0.5), (-0.5, -0.5)];
            let fall = at.map(|(x, y)| down(x, y)).into_iter().fold(far, f32::min);
            for part in [1.0, 0.6, 0.3] {
                let h = fall * part;
                let step = (2.0 * pull * h).sqrt() / t.fps;
                steps.push(([c[0], c[1], c[2] - (h - step).max(0.0)], [0.0, 0.0, -step.min(h)]));
            }
        }
        for (p, d) in steps {
            let to = [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
            let (Some(x), Some(y)) = (cam.project(p), cam.project(to)) else {
                continue;
            };
            let on = |p: &(f64, f64, f64)| (0.0..1.0).contains(&p.0) && (0.0..1.0).contains(&p.1);
            if !on(&x) && !on(&y) {
                continue;
            }
            let tall = 1920.0 * cam.half[1] / cam.half[0];
            let s = ((x.0 - y.0) * 1920.0).hypot((x.1 - y.1) * tall) as f32;
            if best.as_ref().is_none_or(|b| s > b.0) {
                let w = v.size(k) * v.px_per_m(v.obs[k].dist) / 1920.0;
                best = Some((s, ob.name.clone(), (w * w * 4.0).min(1.0)));
            }
        }
    }
    best
}

pub fn no_blur(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    if v.s.render.shutter > 0.0 {
        return;
    }
    let (keyed, falls) = (fastest(v), falling(v));
    let fix = vec!["render shutter=0.5".into()];
    if let Some((s, name, share)) = keyed.filter(|x| x.0 >= FAST) {
        let why = format!("moves {} px a frame with no motion blur", degs(s));
        cx.hit(r, share, vec![name], why, fix);
    } else if let Some((s, name, share)) = falls.filter(|x| x.0 >= FAST) {
        let why = format!("physics moves it about {} px a frame, with no motion blur", degs(s));
        cx.hit(r, share, vec![name], why, fix);
    }
}

pub fn long_blur(cx: &mut Cx, r: &Rule) {
    let sh = cx.v.s.render.shutter;
    let fast = |x: Option<(f32, String, f32)>| x.is_some_and(|x| x.0 >= FAST);
    if sh > 0.75 && (fast(fastest(cx.v)) || fast(falling(cx.v))) {
        let why = format!("shutter {} smears; film cameras use 0.5", n(sh));
        cx.hit(r, 0.8, vec![], why, vec!["render shutter=0.5".into()]);
    }
}

/// Lens numbers: focal length (m), f-stop, focus distance (m), sensor width (m).
fn lens(v: &View) -> Option<(f32, f32, f32, f32)> {
    let c = v.cam.as_ref()?;
    let ObjKind::Camera(k) = &v.s.objects[v.idx[&c.id]].kind else {
        return None;
    };
    let d = k.dof.as_ref()?;
    let stop = v
        .anim
        .value(c.id, Prop::Fstop, v.frame as f32)
        .unwrap_or(d.fstop);
    let s = c.focus?;
    (!c.ortho && stop > 0.0 && s > c.lens / 1000.0 * 1.5).then_some((
        c.lens / 1000.0,
        stop,
        s,
        k.sensor / 1000.0,
    ))
}

/// Blur disc at distance `d` as a share of the frame's width.
fn blur((f, stop, s, sensor): (f32, f32, f32, f32), d: f32) -> f32 {
    let k = if d == f32::MAX {
        1.0
    } else {
        (d - s).abs() / d.max(1e-3)
    };
    f * f / (stop * (s - f)) * k / sensor
}

/// Is the focus set by keys or by an object? Then it is meant.
fn focus_meant(v: &View) -> bool {
    v.cam.as_ref().is_none_or(|c| {
        let keyed = v
            .anim
            .tracks
            .get(&c.id)
            .is_some_and(|t| t.iter().any(|t| t.prop == Prop::Focus));
        let ob = matches!(&v.s.objects[v.idx[&c.id]].kind,
            ObjKind::Camera(k) if k.dof.as_ref().is_some_and(|d| d.focus_obj.is_some()));
        keyed || ob
    })
}

pub fn focus(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (Some(l), Some(cam), Some(s), false) = (lens(v), &v.cam, &v.subject, focus_meant(v)) else {
        return;
    };
    let Some(&k) = s
        .obs
        .iter()
        .max_by(|a, b| v.obs[**a].seen.total_cmp(&v.obs[**b].seen))
    else {
        return;
    };
    let o = &v.obs[k];
    if o.seen < 0.02 {
        return;
    }
    // sharp anywhere on the subject is a choice
    let depth = |p: V3| -xform(&cam.inv, p)[2];
    let ds: Vec<f32> = (0..8)
        .map(|c| {
            depth([0, 1, 2].map(|a| {
                if c >> a & 1 == 1 {
                    o.bb.max[a]
                } else {
                    o.bb.min[a]
                }
            }))
        })
        .collect();
    let (near, far) = ds
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
    if s.obs.iter().any(|&j| {
        let c = depth(v.obs[j].bb.center());
        let h = v.size(j) / 2.0;
        (c - h..=c + h).contains(&l.2)
    }) || near <= 0.0
    {
        return;
    }
    let px = blur(l, if l.2 < near { near } else { far }) * 1920.0;
    if px < 4.0 {
        return;
    }
    let fix = vec![format!(
        "cam {} focus={}",
        q(&cam.name),
        n(near + (far - near) * 0.3)
    )];
    let why = format!(
        "focus at {} m, it is at {} m: {} px blur",
        n(l.2),
        n((near + far) / 2.0),
        degs(px)
    );
    cx.hit(r, 0.5 + o.seen * 2.0, vec![v.ob(k).name.clone()], why, fix);
}

/// yt_light: a landscape with a visibly soft distance reads as a tabletop model.
pub fn miniature(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (Some(l), Some(cam)) = (lens(v), &v.cam) else {
        return;
    };
    let far = v
        .obs
        .iter()
        .filter(|o| o.seen > 0.005)
        .map(|o| o.dist + v.size_of(o) / 2.0)
        .fold(0.0, f32::max);
    if l.2 < 15.0 || l.0 > 0.1 || far < l.2 * 1.5 {
        return;
    }
    let b = blur(l, far);
    if b < 0.004 {
        return;
    }
    let stop = (l.0 * l.0 / (l.2 * l.3 * 0.0008)).max(2.8);
    let fix = vec![format!(
        "cam {} fstop={}",
        q(&cam.name),
        n((stop * 2.0).ceil() / 2.0)
    )];
    let why = format!(
        "blur of {} px at {} m makes it a tabletop model",
        degs(b * 1920.0),
        n(l.2)
    );
    cx.hit(r, 1.0, vec![cam.name.clone()], why, fix);
}

/// CPP3D study: finish you notice first is too much (bloom 2..12 % of the light, vignette 0.16..0.25, grain 1..3
/// codes of 255).
pub fn strong(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (mut fix, mut why) = (vec![], vec![]);
    if let Some(b) = &v.s.render.bloom {
        let (mut kv, mut w) = (String::new(), vec![]);
        if b.strength > 1.0 {
            kv += " strength=0.3";
            w.push(format!("strength {}", n(b.strength)));
        }
        if b.threshold < 0.5 {
            kv += " threshold=1";
            w.push(format!("threshold {}", n(b.threshold)));
        }
        if !w.is_empty() {
            fix.push(format!("bloom{kv}"));
            why.push(format!("bloom {}", w.join(" and ")));
        }
    }
    for l in &v.s.render.comp {
        let t = kiln_lang::edit::tokens(l);
        let word = |i: usize| t.get(i).map(|x| x.text.as_str()).unwrap_or("");
        let at = (word(0) == "comp") as usize;
        let op = word(at + 1);
        let caps: &[(&str, f32, &str)] = match op {
            "lens" => &[("dispersion", 0.05, "0.01"), ("distort", 0.12, "0.03")],
            "vignette" => &[("amount", 0.45, "0.2"), ("strength", 0.45, "0.2")],
            "grain" => &[("amount", 0.03, "0.01"), ("strength", 0.03, "0.01")],
            _ => &[],
        };
        let mut out = vec![];
        let mut bad = false;
        for x in &t {
            match kiln_lang::edit::split_kv(&x.text) {
                Some((k, val)) => match caps.iter().find(|c| c.0 == k) {
                    Some(c) if val.parse::<f32>().is_ok_and(|f| f.abs() > c.1) => {
                        bad = true;
                        why.push(format!("{op} {k} {val}"));
                        out.push(format!("{k}={}", c.2));
                    }
                    _ => out.push(x.text.clone()),
                },
                None => out.push(x.text.clone()),
            }
        }
        if bad {
            if at == 0 {
                out.insert(0, "comp".into());
            }
            fix.push(out.join(" "));
        }
    }
    if !fix.is_empty() {
        cx.hit(
            r,
            0.8,
            vec![],
            format!("{}: you notice the effect first", why.join(", ")),
            fix,
        );
    }
}

/// Over 5 % of the picture at white, or over 35 % at black.
pub fn clipped(cx: &mut Cx, r: &Rule) {
    let Some(p) = cx.preview else { return };
    let ex = cx.v.s.render.exposure;
    let (why, ev) = if p.clip > 5.0 {
        (
            format!("{:.0}% of the last preview is burnt out", p.clip),
            ex - if p.clip > 20.0 { 1.5 } else { 0.7 },
        )
    } else if p.crush > 35.0 && p.p95 < 0.6 {
        (
            format!("{:.0}% of the last preview is black", p.crush),
            ex + 1.0,
        )
    } else {
        return;
    };
    cx.hit(
        r,
        1.0,
        vec![],
        why,
        vec![format!("render exposure={}", n(ev))],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_matches_the_thin_lens() {
        // 50 mm f/2 focused at 2 m, background at infinity: 0.64 mm on a 36 mm sensor
        let b = blur((0.05, 2.0, 2.0, 0.036), f32::MAX);
        assert!((b - 0.0178).abs() < 2e-4, "{b}");
        assert_eq!(blur((0.05, 2.0, 2.0, 0.036), 2.0), 0.0);
    }
}

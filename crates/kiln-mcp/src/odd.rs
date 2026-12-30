// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! Lines that are allowed and do nothing, or not what they seem to: said once, with the line that puts it right.
use crate::text::quote;
use kiln_ir::particles::OnHit;
use kiln_ir::phys::BodyKind;
use kiln_ir::{Id, Light, LightKind, ObjKind, Object, Prop, Scene};
use kiln_oracle::{Aabb, CamView, Geo};

/// A sentence for each: a file only named, `hit=` with nothing to hit, keys on a body that stands still, frames with two shots or none.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\ntimeline fps=24 frames=1..90\nmesh b cube\nobj B mesh=b\nbody B passive\nclip go\ntrack go B.pos linear 1:0,0,0 20:1,0,0\n\
///     cam A pos=0,-5,0\ncam C pos=0,-9,0\nshot one frames=1..40 cam=A\nshot two frames=30..60 cam=C\n").unwrap();
/// let fog = |w: &str, sun: &str| kiln_mcp::odd::lines(&kiln_lang::parse(&format!("kiln 1\nscene s\nworld {w}\nlight Sun sun strength=3 {sun}\n")).unwrap()).join("\n");
/// let t = fog("fog=0.03", "");
/// assert!(t.contains("swallows 83% of Sun: `world fog=0.03 fog_height=3`"), "{t}");
/// for (w, sun) in [("fog=0.03 fog_height=3", ""), ("fog=0.03 fog_min=-9,-9,0 fog_max=9,9,5", ""), ("fog=0.006", ""), ("fog=0.06", "angle=25")] {
///     assert_eq!(fog(w, sun), "");
/// }
/// // a layer: 800 m of 0.0025 take 1 - exp(-2) of a sun overhead, more of a low one
/// let t = fog("fog=0.0025 fog_height=800", "");
/// assert!(t.contains("takes 86% of Sun") && t.contains("fog_height=0"), "{t}");
/// assert_eq!(fog("fog=0.0012 fog_height=800", ""), "");
/// assert!(fog("fog=0.0012 fog_height=800", "rot=65,0,0").contains("takes 90% of Sun"));
/// let t = fog("fog=0.5 fog_height=4 fog_base=1", "");
/// assert!(t.contains("takes 92% of Sun") && t.contains("fog=0.14"), "{t}");
/// let t = kiln_mcp::odd::lines(&s).join("\n");
/// for want in ["body B animated", "f30..40 are in the shots one and two", "f61..90 are in no shot: A films them"] {
///     assert!(t.contains(want), "{t}");
/// }
/// // a file only named on an empty thing; what an import left (`#node:`) and what carries others is fine
/// let of = |l: &str| kiln_mcp::odd::lines(&kiln_lang::parse(&format!("kiln 1\nscene s\nmesh b cube\n{l}\n")).unwrap()).join("\n");
/// assert!(of("obj Wall src=\"wall.glb\"").contains("Wall shows nothing: `src=` only says where a thing is from, `import \"wall.glb\"` brings it in"));
/// for fine in ["obj Wall mesh=b src=\"wall.glb\"", "obj Wall src=\"wall.glb#node:Hook\"", "obj Wall src=\"wall.glb\"\nobj A mesh=b parent=Wall", "obj Wall src=\"note.txt\""] {
///     assert_eq!(of(fine), "");
/// }
/// ```
pub fn lines(s: &Scene) -> Vec<String> {
    let mut out = vec![];
    let body = |o: &Object| Some(o.phys.as_ref()?.body.as_ref()?.kind);
    let solid = s.objects.iter().any(|o| body(o).is_some());
    for o in &s.objects {
        let n = quote(&o.name);
        let file = o.src.as_ref().filter(|f| f.frag.is_empty() && crate::filein::opens(std::path::Path::new(&f.file)));
        if let (ObjKind::Empty, Some(f)) = (&o.kind, file) {
            if !s.objects.iter().any(|c| c.parent == Some(o.id)) {
                out.push(format!("! {n} shows nothing: `src=` only says where a thing is from, `import {:?}` brings it in", f.file));
            }
        }
        let sys = o.phys.as_ref().and_then(|p| p.particles.as_ref());
        if !solid && s.code.is_empty() && sys.is_some_and(|p| p.hit != OnHit::None) {
            out.push(format!("! {n}: hit= meets nothing, no thing in the scene is a body: `body <floor> passive`"));
        }
        let keyed = || s.clips.iter().flat_map(|c| &c.tracks).any(|t| t.target == o.id && turns(t.prop));
        if body(o) == Some(BodyKind::Passive) && (!o.moves.is_empty() || keyed()) {
            out.push(format!("! {n} moves, but a passive body is solid only where it starts: `body {n} animated`"));
        }
    }
    // fog without a box is 60 m deep on the way to the sun too (`max_distance` of the renderer), in Blender endless
    if let Some(f) = s.world.fog.as_ref().filter(|f| f.bounds.is_none() && f.height <= 0.0) {
        let lost = 1.0 - (-60.0 * f.density).exp();
        // a wide disc is a sun behind clouds: pale on purpose
        let clear = |o: &&Object| o.visible && matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Sun && l.power > 0.0 && l.angle.to_degrees() < 10.0);
        if let (true, Some(sun)) = (lost > 0.5, s.objects.iter().find(clear)) {
            let (n, d, pct) = (quote(&sun.name), kiln_oracle::report::num(f.density.into(), 4), (lost * 100.0).round());
            out.push(format!("! fog without a box swallows {pct}% of {n}: `world fog={d} fog_height=3` lets it in from above, or a box: fog_min= fog_max="));
        }
    }
    if let Some(f) = s.world.fog.as_ref().filter(|f| f.bounds.is_none() && f.height > 0.0) {
        // full density up to `base`, then 1/e per `height`; the ground is at 0, over `fog_over=` things too
        let deep = f64::from(if f.base > 0.0 { f.base + f.height } else { f.height * (f.base / f.height).exp() });
        let through = s
            .objects
            .iter()
            .filter(|o| o.visible)
            .find_map(|o| match &o.kind {
                ObjKind::Light(l)
                    if l.kind == LightKind::Sun && l.power > 0.0 && l.angle.to_degrees() < 10.0 =>
                {
                    let up = kiln_ir::math::quat_to_mat3(kiln_ir::math::euler_to_quat(
                        o.xf.rot.map(f64::from),
                    ))[2][2];
                    (up > 0.05).then(|| (quote(&o.name), up))
                }
                _ => None,
            });
        if let Some((n, up)) = through {
            let lost = 1.0 - (-f64::from(f.density) * deep / up).exp();
            if lost > 0.8 {
                let num = kiln_oracle::report::num;
                let how = if f.height >= 200.0 {
                    "far land goes dark instead of pale: `world fog=0.0002 fog_color=0.75,0.87,1 fog_height=0` pales it".into()
                } else {
                    // half of the sun comes through
                    let d = 0.69 * up / deep;
                    format!("the ground under it is dark: `world fog={}` lets half of it in", num(d, if d < 0.01 { 4 } else { 2 }))
                };
                out.push(format!("! the fog layer takes {}% of {n} before it reaches the ground, {how}", (lost * 100.0).round()));
            }
        }
    }
    // what no native renderer reads; mode=blender does
    if s.render.mode != kiln_ir::Mode::Blender {
        for (word, has) in [("range", (|l| l.range.is_some()) as fn(&kiln_ir::Light) -> bool), ("soft_falloff", |l| !l.soft_falloff)] {
            let own = s.objects.iter().filter(|o| matches!(&o.kind, ObjKind::Light(l) if has(l)));
            let own: Vec<String> = own.map(|o| quote(&o.name)).collect();
            if let [first, rest @ ..] = own.as_slice() {
                let more = if rest.is_empty() { String::new() } else { format!(" and {} more", rest.len()) };
                out.push(format!("! {first}{more}: {word}= does nothing in pt and fast; power= and the distance set how far a lamp reaches"));
            }
        }
    }
    let t = &s.timeline;
    let mut shots: Vec<_> = t.shots.iter().filter(|x| x.camera.is_some() && x.end >= x.start).collect();
    if shots.is_empty() || t.shots.iter().any(|x| x.ext.is_some()) {
        return out;
    }
    for (i, a) in shots.iter().enumerate() {
        for b in &shots[i + 1..] {
            let (from, to) = (a.start.max(b.start), a.end.min(b.end));
            if from <= to {
                out.push(format!(
                    "! f{} are in the shots {} and {}: {} is shown",
                    span(from, to), quote(&a.name), quote(&b.name), quote(&a.name)
                ));
            }
        }
    }
    shots.sort_by_key(|x| x.start);
    let first = s.objects.iter().find(|o| matches!(o.kind, ObjKind::Camera(_)));
    let mut next = t.start;
    let ends = shots.iter().map(|x| (x.start, x.end)).chain([(t.end + 1, t.end)]);
    for (from, to) in ends {
        let till = (from - 1).min(t.end);
        if let (true, Some(c)) = (next <= till, first) {
            out.push(format!("! f{} are in no shot: {} films them", span(next, till), quote(&c.name)));
        }
        next = next.max(to + 1);
    }
    out
}

fn turns(p: Prop) -> bool {
    matches!(p, Prop::Pos | Prop::Rot | Prop::Quat | Prop::Scale)
}

fn span(a: i32, b: i32) -> String {
    if a == b { a.to_string() } else { format!("{a}..{b}") }
}

/// Something is somewhere else, or of another shape, at another frame: by keys, physics, particles or code. (`move` lines
/// open the shutter by themselves, [`Scene::shutter`].)
fn moving(s: &Scene) -> bool {
    let to = |p: Prop| turns(p) || matches!(p, Prop::Morph | Prop::Lens);
    let keyed = s.clips.iter().flat_map(|c| &c.tracks).filter(|t| to(t.prop)).any(|t| {
        let n = (t.values.len() / t.times.len().max(1)).max(1);
        t.values.chunks(n).any(|v| v != &t.values[..n])
    });
    keyed || s.has_phys() || s.code.iter().any(|c| c.kind != kiln_ir::code::CodeKind::Build)
}

/// Motion blur for a film in which this edit makes the first thing move, unless the scene says `shutter=` or is drawn: written
/// into the scene, so every renderer has it, and Blender. What the reply says then.
///
/// ```
/// let at = |l: &str| kiln_lang::parse(&format!("kiln 1\nscene s\ntimeline frames=1..48\nmesh b cube\nobj B mesh=b\n{l}\n")).unwrap();
/// let go = "clip go\ntrack go B.pos linear 1:0,0,0 20:1,0,0";
/// let mut s = at(go);
/// assert!(kiln_mcp::odd::blur(&at(""), &mut s).unwrap().contains("shutter=0.5") && s.render.shutter == 0.5);
/// let set = "render shutter=0\n";
/// assert!(kiln_mcp::odd::blur(&at(set), &mut at(&format!("{set}{go}"))).is_none());
/// ```
pub fn blur(was: &Scene, s: &mut Scene) -> Option<String> {
    let film = s.timeline.end > s.timeline.start;
    if s.render.shutter_set || s.shutter() != 0.0 || !film || moving(was) || !moving(s) || crate::look::fast_look(s).is_some() {
        return None;
    }
    s.render.shutter = 0.5;
    Some("things move now, so render shutter=0.5 is set (motion blur); shutter=0 turns it off".into())
}

/// The lamp a new scene starts with: turned to the place where the first thing will stand, as bright as white needs there.
pub const START: &str = "light Key area power=125 size=1.4 pos=-1.5,-2,3 rot=45,0,-36.87";

/// The lamp of [`START`].
fn lamp() -> Option<&'static Object> {
    static LAMP: std::sync::OnceLock<Option<Scene>> = std::sync::OnceLock::new();
    LAMP.get_or_init(|| kiln_lang::parse(&format!("kiln 1\nscene s\n{START}\n")).ok()).as_ref()?.objects.first()
}

/// A lamp of this size that lights as `was` does from as many times as far.
fn power(was: &Light, size: f32) -> f32 {
    (was.power * (size / was.size[0]).powi(2)).round()
}

/// The start lamp as it was made, or as [`stand`] put it?
pub(crate) fn is_start(o: &Object) -> bool {
    let Some(k) = lamp() else { return false };
    let mut o = Object { id: k.id, ..o.clone() };
    if let (ObjKind::Light(l), ObjKind::Light(was)) = (&mut o.kind, &k.kind) {
        if l.size != was.size && l.size[0] == l.size[1] && l.power == power(was, l.size[0]) && o.xf.rot[..2] == k.xf.rot[..2] {
            (l.size, l.power, o.xf.pos, o.xf.rot) = (was.size, was.power, k.xf.pos, k.xf.rot);
        }
    }
    o == *k
}

/// Take the start lamp out of `s` when this edit brings a sun, a sky or the first other lamp and nobody ever set the start lamp;
/// what the reply says then. `lamps`: another lamp counts; not when this edit brings lamps that go by the one that is there.
///
/// ```
/// let new = kiln_mcp::project::new_scene("s");
/// let was = kiln_lang::parse(&new).unwrap();
/// let mut s = kiln_lang::parse(&format!("{new}light Sun sun strength=3\n")).unwrap();
/// let t = kiln_mcp::odd::start_lamp(&was, &mut s, true).unwrap();
/// assert!(t.contains("Sun lights the scene") && s.objects.iter().all(|o| o.name != "Key"), "{t}");
/// let mut s = kiln_lang::parse(&format!("{}light Sun sun strength=3\n", new.replace("power=125", "power=50"))).unwrap();
/// assert!(kiln_mcp::odd::start_lamp(&was, &mut s, true).is_none()); // set by somebody: it stays
/// let with = |l: &str| kiln_lang::parse(&format!("{new}light Fill area pos=2,-3,2\n{l}")).unwrap();
/// assert!(kiln_mcp::odd::start_lamp(&was, &mut with(""), true).unwrap().starts_with("Fill lights the scene"));
/// // a scene that had both before is left alone
/// assert!(kiln_mcp::odd::start_lamp(&with(""), &mut with("light Rim spot\n"), true).is_none());
/// ```
pub fn start_lamp(was: &Scene, s: &mut Scene, lamps: bool) -> Option<String> {
    let same = |o: &&Object| is_start(o);
    was.objects.iter().find(same)?;
    // the ids of the two are not the same
    let id = s.objects.iter().find(same)?.id;
    let sun = |s: &Scene| {
        let o = s.objects.iter().find(|o| o.visible && matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Sun));
        o.map(|o| quote(&o.name))
    };
    let picture = |s: &Scene| s.world.hdri.is_some() || s.world.pano.is_some();
    let by = match (sun(was), sun(s), picture(was), picture(s)) {
        (None, Some(n), ..) => n,
        (.., false, true) => "the sky picture".into(),
        (None, None, false, false) if lamps && was.world.sky.is_none() => {
            let lamp = |o: &&Object| matches!(o.kind, ObjKind::Light(_)) && !is_start(o);
            if was.objects.iter().any(|o| lamp(&o)) {
                return None;
            }
            quote(&s.objects.iter().find(|o| lamp(o) && o.visible)?.name)
        }
        _ => return None,
    };
    let named = s.refs().iter().any(|r| r.1 == id) || s.clips.iter().flat_map(|c| &c.tracks).any(|t| t.target == id);
    let kept = named || s.objects.iter().flat_map(|o| o.cons.iter().chain(&o.rig)).any(|w| w.contains("Key"));
    if kept {
        return None;
    }
    s.objects.retain(|o| o.id != id);
    Some(format!("{by} lights the scene, so the start lamp Key is gone; to have it: {START}"))
}

/// The camera a new scene starts with: right for what stands on a table.
pub const START_CAM: &str = "cam Cam lens=50 pos=0,-4,1.2 rot=80,0,0";

/// The start camera as it was made?
fn is_start_cam(o: &Object) -> bool {
    static CAM: std::sync::OnceLock<Option<Scene>> = std::sync::OnceLock::new();
    let start = CAM.get_or_init(|| kiln_lang::parse(&format!("kiln 1\nscene s\n{START_CAM}\n")).ok());
    let own = start.as_ref().and_then(|s| s.objects.first());
    own.is_some_and(|k| k.name == o.name && Object { id: k.id, ..o.clone() } == *k)
}

/// The start camera and the one or two things of the scene, when nobody ever set that camera and this edit brings one of them.
/// With more things it stays: a room is looked at from inside.
pub(crate) fn waits_for_cam(was: &Scene, s: &Scene) -> Option<(Id, Vec<Id>)> {
    was.objects.iter().find(|o| is_start_cam(o))?;
    let mut cams = s.objects.iter().filter(|o| matches!(o.kind, ObjKind::Camera(_)));
    let cam = cams.next().filter(|o| is_start_cam(o))?.id;
    let led = s.refs().iter().any(|r| r.1 == cam) || s.clips.iter().flat_map(|c| &c.tracks).any(|t| t.target == cam);
    if led || cams.next().is_some() || !s.code.is_empty() {
        return None;
    }
    let mut things: Vec<Id> = vec![];
    for o in s.objects.iter().filter(|o| matches!(o.kind, ObjKind::Mesh(_))) {
        let r = crate::filein::root(s, o).id;
        if !things.contains(&r) {
            things.push(r);
        }
    }
    Some((cam, things))
}

/// This scene with a camera that shows the things whole that the start camera cuts off ([`waits_for_cam`]), and their names. Grounds and
/// walls do not count. Who moves is whole in the last frame, when they are nearest: people walk to where they look.
pub(crate) fn whole(was: &Scene, s: &Scene, (cam, things): &(Id, Vec<Id>), geo: &Geo, view: &CamView) -> Option<(Scene, String, [f64; 3])> {
    let mut seen: Vec<(Id, Aabb, bool)> = vec![];
    for (i, x) in geo.insts.iter().enumerate().filter(|(_, x)| !x.unseen) {
        let r = crate::filein::root(s, s.object(x.id)?).id;
        if !things.contains(&r) {
            return None;
        }
        let cut = crate::project::newly_cut(&kiln_oracle::framing(geo, view, i), None);
        match seen.iter_mut().find(|t| t.0 == r) {
            Some(t) => {
                t.1.union(&x.bb);
                t.2 |= cut;
            }
            None => seen.push((r, x.bb, cut)),
        }
    }
    // a ground, a wall, a picture: one side is nothing beside the other two
    seen.retain(|(_, b, _)| {
        let mut d = [0, 1, 2].map(|k| b.max[k] - b.min[k]);
        d.sort_by(f32::total_cmp);
        d[0] >= 0.05 * d[1]
    });
    let new = |id: Id| s.object(id).is_some_and(|o| was.objects.iter().all(|w| w.name != o.name));
    if seen.is_empty() || seen.len() > 2 || !seen.iter().any(|t| t.2 && new(t.0)) {
        return None;
    }
    let of: Vec<&Object> = seen.iter().filter_map(|t| s.object(t.0)).collect();
    let names: Vec<String> = of.iter().map(|o| quote(&o.name)).collect();
    let when = if of.iter().any(|o| !o.moves.is_empty()) { format!(" when={}", s.timeline.end) } else { String::new() };
    let there: String = names.iter().map(|n| format!("obj {n}\n")).collect();
    let line = format!("cam Cam shot=full side=front of={}{when}", names.join(","));
    let made = kiln_lang::parse(&format!("kiln 1\nscene s\n{there}{line}\n")).ok()?;
    let mut new = made.objects.into_iter().find(|o| matches!(o.kind, ObjKind::Camera(_)))?;
    let ObjKind::Camera(c) = &mut new.kind else { return None };
    c.shot.as_mut()?.of = seen.iter().map(|t| t.0).collect();
    new.id = *cam;
    let mut t = s.clone();
    *t.objects.iter_mut().find(|o| o.id == *cam)? = new;
    let mut all = seen[0].1;
    seen.iter().for_each(|x| all.union(&x.1));
    Some((t, names.join(","), [0, 1, 2].map(|k| f64::from(all.min[k] + all.max[k]) / 2.0)))
}

/// The start camera stands where `view` is from now on; what the reply says. Plain numbers, as it had them: a line that names the thing would hold
/// it, and turn with it. The start lamp keeps its place beside the camera: as much further from `mid`, larger and stronger, so that a house is
/// as bright as a cup.
pub(crate) fn stand(s: &mut Scene, cam: Id, view: &CamView, names: &str, mid: [f64; 3]) -> Option<String> {
    let (pos, turn, _) = kiln_ir::math::mat4_decompose(&view.m);
    let round = |x: f64, by: f64| (x * by).round() / by + 0.0; // no "-0" in what it says
    let o = s.objects.iter_mut().find(|o| o.id == cam)?;
    o.xf.pos = pos.map(|x| round(x, 100.0) as f32);
    let rot = kiln_ir::math::quat_to_euler(turn).map(|r| round(r.to_degrees(), 10.0) as f32);
    o.xf.rot = rot.map(f32::to_radians);
    let ObjKind::Camera(c) = &mut o.kind else { return None };
    c.lens = view.lens.round();
    let ([p, r], lens) = ([o.xf.pos, rot].map(|v| v.map(|x| x.to_string()).join(",")), c.lens);
    let mut with = "";
    if let (Some(o), Some(k)) = (s.objects.iter_mut().find(|o| is_start(o)), lamp()) {
        // the start camera looks past (0, 0, 0.5) with 50 mm, 4.06 m away; the lamp is turned to that place
        let far = (0..3).map(|k| (pos[k] - mid[k]).powi(2)).sum::<f64>().sqrt() / f64::from(view.lens) * 50.0 / 4.06;
        let (sin, cos) = f64::from(rot[2]).to_radians().sin_cos();
        let [x, y, z] = [0, 1, 2].map(|i| (f64::from(k.xf.pos[i]) - [0.0, 0.0, 0.5][i]) * far);
        let at = [x * cos - y * sin, x * sin + y * cos, z];
        if let (ObjKind::Light(l), ObjKind::Light(was)) = (&mut o.kind, &k.kind) {
            l.size = [round(f64::from(was.size[0]) * far, 100.0) as f32; 2];
            l.power = power(was, l.size[0]);
            o.xf.pos = [0, 1, 2].map(|i| round(mid[i] + at[i], 100.0) as f32);
            o.xf.rot[2] = (round(f64::from(k.xf.rot[2]).to_degrees() + f64::from(rot[2]), 100.0) as f32).to_radians();
            with = ", the start lamp beside it";
        }
    }
    Some(format!(
        "the start camera cut {} off and shows all of it now{with}: `cam Cam lens={lens} pos={p} rot={r}`; nearer, from the side: `cam Cam shot=medium of={names} side=left`",
        names.replace(',', " and "),
    ))
}

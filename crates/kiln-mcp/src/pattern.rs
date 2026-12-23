// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `pattern=window|blinds|leaves|none` on a `light` edit line: an even lamp becomes light through a window.
//!
//! The edit writes ordinary lines: a small lamp, a black card in front of it (part `gobo`) as its child `<lamp>_pattern`, and
//! for leaves in a film one line that lets it sway. Kind, power, colour and keys of the lamp stay. The card at 15 % of the way
//! to the thing follows Angelo's `light_shape.py` (see kiln-parts `gobo.rs`).
use crate::out::ToolError;
use crate::text;
use kiln_ir::code::CodeKind;
use kiln_ir::math::Mat4;
use kiln_ir::{Code, Extras, Id, LightKind, ObjKind, Object, Scene};
use kiln_oracle::geo::RayOpts;
use kiln_oracle::{Aabb, Anim, CamView, Geo};
use serde_json::{json, Value};
use std::path::Path;

const KINDS: [&str; 3] = ["window", "blinds", "leaves"];
const USAGE: &str = "light Key pattern=window aim=<thing>";
/// `inspect what=help sel=light`.
pub const HELP: &str = "In an edit, light through a window: `light Key pattern=window aim=Bottle` (also blinds, leaves; window,1.2 = 1.2 m high on the thing; none takes it off). It makes the lamp small and puts a black card Key_pattern in front; power stays. Softer: size=; bigger or aside: obj Key_pattern scale= pos=.";
/// Blender's words for the rays that must not see the card; its shadow is all there is of it.
const UNSEEN: [&str; 4] = ["visible_diffuse", "visible_glossy", "visible_transmission", "visible_volume_scatter"];

/// What an edit line asks of a lamp's card.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub lamp: String,
    pub want: Want,
    /// `aim=` of the same line.
    aim: Option<String>,
    /// `size=` or `radius=` stands on the same line.
    sized: bool,
    /// `pos=` stands on the same line.
    placed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    Off,
    /// A pattern, and its height on the thing in metres.
    Put(&'static str, Option<f64>),
    /// The lamp of a card was moved: fit it again.
    Again,
}

/// The card of the lamp `id`.
fn card(s: &Scene, id: Id) -> Option<&Object> {
    s.objects.iter().find(|o| o.parent == Some(id) && is_card(o))
}

fn is_card(o: &Object) -> bool {
    o.extras.get("pattern").is_some_and(Value::is_string)
}

/// `window,0.8` of a card.
fn spec(o: &Object) -> Option<(&'static str, f64)> {
    let (k, w) = o.extras.get("pattern")?.as_str()?.split_once(',')?;
    Some((KINDS.into_iter().find(|x| *x == k)?, w.parse().ok()?))
}

/// A `light` statement that sets a pattern, or moves a lamp that has one: the statement without `pattern=` (and the `aim=` that
/// goes to the card's fit), and what it asks. `None` for every other statement.
///
/// ```
/// use kiln_mcp::pattern::{taken, Want};
/// let s = kiln_ir::Scene::new("s");
/// let (st, a) = taken("light Key power=30 pattern=window,1.2 aim=Bottle", &s).unwrap().unwrap();
/// assert_eq!((st.as_str(), a.want), ("light Key power=30", Want::Put("window", Some(1.2))));
/// assert!(taken("light Key pos=0,0,1 aim=Bottle", &s).unwrap().is_none());
/// let e = taken("light Key pattern=curtain", &s).unwrap_err();
/// assert_eq!(e.msg, "pattern=curtain: window, blinds, leaves or none");
/// ```
pub fn taken(st: &str, s: &Scene) -> Result<Option<(String, Ask)>, ToolError> {
    let toks = text::tokens(st);
    if toks.len() < 2 || text::keyword(&toks[0].text) != "light" {
        return Ok(None);
    }
    let key = |t: &text::Tok| {
        let k = text::kv(&t.text)?.0.trim_end_matches('+').to_string();
        Some(kiln_lang::edit::canon_key("light", &k).unwrap_or(k))
    };
    let is = |t: &text::Tok, k: &[&str]| key(t).is_some_and(|x| k.contains(&x.as_str()));
    let val = |k: &[&str]| toks.iter().find(|t| is(t, k)).and_then(|t| Some(text::kv(&t.text)?.1.to_string()));
    let lamp = text::unquote(&toks[1].text);
    let aim = val(&["aim", "target", "look_at"]);
    let want = match val(&["pattern"]) {
        Some(v) => {
            let v = text::unquote(&v);
            let (k, w) = v.split_once(',').map_or((v.as_str(), None), |(k, w)| (k, Some(w)));
            if matches!(k, "none" | "off") {
                Want::Off
            } else {
                let bad = |m: String| ToolError::new("E_EDIT", m, USAGE);
                let k = KINDS.into_iter().find(|x| *x == k).ok_or_else(|| bad(format!("pattern={v}: window, blinds, leaves or none")))?;
                let w = w.map(|w| w.trim().parse::<f64>().ok().filter(|w| *w > 0.0 && w.is_finite()));
                if w == Some(None) {
                    return Err(bad(format!("pattern={v}: its height on the thing is in metres, like {k},1.2")));
                }
                Want::Put(k, w.flatten())
            }
        }
        None => {
            let id = s.objects.iter().find(|o| o.name == lamp).map(|o| o.id);
            if id.and_then(|i| card(s, i)).is_none() || !toks.iter().any(|t| is(t, &["pos", "rot", "aim", "target", "look_at"])) {
                return Ok(None);
            }
            Want::Again
        }
    };
    // without a card aim= is the plain one
    let mine = want != Want::Off;
    let gone = |t: &text::Tok| is(t, &["pattern"]) || (mine && aim.is_some() && is(t, &["aim", "target", "look_at"]));
    let rest: Vec<String> = toks.iter().filter(|t| !gone(t)).map(|t| t.text.clone()).collect();
    let any = |k: &[&str]| toks.iter().any(|t| is(t, k));
    let (sized, placed) = (any(&["size", "radius"]), any(&["pos"]));
    Ok(Some((rest.join(" "), Ask { lamp, want, aim: aim.filter(|_| mine), sized, placed })))
}

/// The scene as it is drawn at its first frame.
pub struct Now<'a> {
    pub low: &'a Scene,
    pub anim: &'a Anim,
    pub geo: &'a Geo,
    pub cam: Option<&'a CamView>,
}

pub(crate) type P = [f64; 3];
pub(crate) fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn far(a: P, b: P) -> f64 {
    dot(sub(a, b), sub(a, b)).sqrt()
}
pub(crate) fn along(a: P, d: P, t: f64) -> P {
    [a[0] + d[0] * t, a[1] + d[1] * t, a[2] + d[2] * t]
}
pub(crate) fn at(m: &Mat4) -> P {
    [m[0][3], m[1][3], m[2][3]]
}
/// `n` digits: short lines, and the same numbers again.
pub(crate) fn digits(x: f64, n: i32) -> f64 {
    if x == 0.0 {
        return 0.0;
    }
    let k = 10f64.powi(n - 1 - x.abs().log10().floor() as i32);
    (x * k).round() / k
}
fn r4(x: f64) -> f64 {
    digits(x, 4)
}
/// The width or radius of a lamp.
pub(crate) fn r3(x: f64) -> f64 {
    digits(x, 3)
}
pub(crate) fn num(x: f64) -> String {
    kiln_oracle::report::num(x, 2)
}

/// What a lamp shines at.
struct Goal {
    mid: P,
    /// Its largest side; `None` for a place or a wide surface.
    side: Option<f64>,
    name: Option<String>,
}

/// The box around `name` and what hangs on it.
fn boxed(n: &Now, name: &str) -> Option<Goal> {
    let root = n.low.objects.iter().find(|o| o.name == name)?;
    let on = |id: Id| {
        let mut at = Some(id);
        for _ in 0..64 {
            match at {
                Some(i) if i == root.id => return true,
                Some(i) => at = n.low.object(i).and_then(|o| o.parent),
                None => return false,
            }
        }
        false
    };
    let mut bb = Aabb::EMPTY;
    for i in n.geo.insts.iter().filter(|i| !i.unseen && !i.bb.is_empty() && on(i.id)) {
        bb.grow(i.bb.min);
        bb.grow(i.bb.max);
    }
    let name = Some(name.to_string());
    if bb.is_empty() {
        return n.geo.world.get(&root.id).map(|m| Goal { mid: at(m), side: None, name });
    }
    let c = bb.center().map(f64::from);
    Some(Goal { mid: c, side: Some(bb.size().into_iter().fold(0.0, f32::max).into()), name })
}

/// The width of the lamp whose edges on the thing are 2.5 % of the pattern's height (leaves 5 %), and the card's share of the way.
fn small(kind: &str, w: f64) -> (f64, f64) {
    let f = if w < 0.23 { 0.35 } else { 0.15 };
    (if kind == "leaves" { 0.05 } else { 0.025 } * w * f / (1.0 - f), f)
}

/// Do what `a` asks for in `s`; the line for the reply.
pub fn apply(s: &mut Scene, dir: &Path, n: &Now, a: &Ask) -> Result<String, ToolError> {
    let bad = |m: String| ToolError::new("E_EDIT", m, USAGE);
    let q = text::quote(&a.lamp);
    let found = s.objects.iter().find(|o| o.name == a.lamp).and_then(|o| match &o.kind {
        ObjKind::Light(l) => Some((o.id, l.clone())),
        _ => None,
    });
    let (id, light) = found.ok_or_else(|| bad(format!("pattern= is for a light; {} is none", a.lamp)))?;
    let old = card(s, id).map(|c| (c.id, spec(c), c.extras.clone()));
    let word = |k: &str| old.as_ref().and_then(|o| o.2.get(k)?.as_str().map(str::to_string));
    let (kind, asked) = match a.want {
        Want::Off => {
            let Some((c, _, x)) = &old else { return Ok(format!("{q} has no pattern")) };
            if let (Some(o), Some(was)) = (s.object_mut(id), x.get("was").and_then(Value::as_str)) {
                restore(o, was);
            }
            let c = *c;
            drop_card(s, c);
            tidy(s);
            return Ok(format!("{q}: pattern off{}", word("was").map(|w| format!(", {w} again")).unwrap_or_default()));
        }
        Want::Put(k, w) => (k, w),
        Want::Again => match old.as_ref().and_then(|o| o.1) {
            Some((k, w)) => (k, Some(w)),
            None => return Ok(String::new()),
        },
    };
    let sun = light.kind == LightKind::Sun;
    // where it shines
    let world = |s: &Scene| n.anim.pose(s, n.low.timeline.start as f32).get(&id).copied().unwrap_or(kiln_ir::math::IDENTITY);
    let place = |v: &str| -> Option<Goal> {
        let p: Vec<f64> = v.split(',').map_while(|x| x.trim().parse().ok()).collect();
        (p.len() == 3).then(|| Goal { mid: [p[0], p[1], p[2]], side: None, name: None })
    };
    let mut goal = None;
    if let Some(to) = &a.aim {
        let g = place(to).or_else(|| boxed(n, &text::unquote(to))).ok_or_else(|| bad(format!("aim={to}: no object or x,y,z by that name")))?;
        // where a sun stands says nothing about its light: it keeps its direction, unless the line places it
        if !sun || a.placed {
            let w = n.geo.world.iter().filter(|w| *w.0 != id).map(|w| (*w.0, *w.1)).chain([(id, world(s))]).collect();
            crate::aim::turn(s, &w, &a.lamp, &format!("{},{},{}", g.mid[0], g.mid[1], g.mid[2]), None).map_err(bad)?;
        }
        goal = Some(g);
    }
    let m = world(s);
    // the lamp's axes and what they are scaled by
    let col = |i: usize| [m[0][i], m[1][i], m[2][i]];
    let scale = [0, 1, 2].map(|i| dot(col(i), col(i)).sqrt().max(1e-9));
    let (p, axis) = (at(&m), col(2).map(|x| -x / scale[2]));
    if goal.is_none() {
        let hit = || {
            let f = |v: P| v.map(|x| x as f32);
            let o = RayOpts::SEEN;
            let (i, t) = n.geo.ray(f(p), f(axis), 1e4, o)?;
            let k = &n.geo.insts[i];
            let g = boxed(n, &k.name)?;
            // a wall or a floor is lit where the lamp points
            let wide = g.side.is_none_or(|x| x > f64::from(t));
            Some(if wide { Goal { mid: along(p, axis, t.into()), side: None, name: g.name } } else { g })
        };
        let seen = || {
            let sj = kiln_oracle::subject(n.geo, n.cam?)?;
            boxed(n, sj.names.first()?)
        };
        let before = || word("on").and_then(|o| place(&o).or_else(|| boxed(n, &o)));
        goal = if sun { before().or_else(seen) } else { hit() };
    }
    let Some(goal) = goal else {
        if a.want == Want::Again {
            return Ok(format!("! {q} points at nothing now; its pattern stays as it was: light {q} aim=<thing>"));
        }
        return Err(bad(format!("{q} points at nothing: light {q} pattern={kind} aim=<thing>")));
    };
    let d = far(p, goal.mid).max(1e-3);
    // how high the pattern is there
    let w = r4(asked.unwrap_or_else(|| {
        let mut w = goal.side.map_or(0.4 * d, |x| x * if kind == "leaves" { 3.5 } else { 2.5 });
        if let Some(c) = n.cam {
            // the picture's height where the thing is
            let ray = |v: f64| {
                let (o, d) = c.ray(0.5, v);
                (o.map(f64::from), d.map(f64::from))
            };
            let (eye, look) = ray(0.5);
            let deep = dot(sub(goal.mid, eye), look);
            let end = |v: f64| {
                let (o, d) = ray(v);
                along(o, d, deep / dot(d, look).max(1e-3))
            };
            if deep > 0.0 {
                w = w.min(1.6 * far(end(0.0), end(1.0)));
            }
        }
        if sun { w } else { w.min(2.0 * d) }
    }));
    let (fine, f) = small(kind, w);
    // the card, in the lamp's axes; a window moves a quarter, so the thing stands behind a pane and not behind a bar
    let aside = if kind == "window" { 0.2125 } else { 0.0 };
    let (pos, size) = if sun {
        let c = sub(along(goal.mid, axis, -w), p);
        let own = [0, 1, 2].map(|i| dot(col(i), c) / (scale[i] * scale[i]));
        ([own[0] + aside * w / scale[0], own[1], own[2]], scale.map(|k| w / k))
    } else {
        ([aside * f * w / scale[0], 0.0, -f * d / scale[2]], [f * w / scale[0], f * w / scale[1], f * d / scale[2]])
    };
    let name = format!("{}_pattern", a.lamp);
    if old.is_none() && s.objects.iter().any(|o| o.name == name) {
        return Err(bad(format!("{name} is the name of the card, and another thing has it")));
    }
    let wall = if sun && kind != "leaves" { "flat" } else { "box" };
    let kv = [("kind".to_string(), kind.to_string()), ("wall".to_string(), wall.to_string())];
    let fresh = !s.materials.iter().any(|m| m.name == "gobo_card");
    let new = kiln_parts::add_part(s, dir, "gobo", &kv, &Default::default()).map_err(crate::parts::tool_error)?;
    if let Some(m) = s.materials.iter_mut().find(|m| fresh && m.name == "gobo_card") {
        (m.specular, m.cull) = (0.0, true);
    }
    // a card that is there keeps its line
    let mut made = s.objects.iter().position(|o| o.id == new.object).map(|i| s.objects.remove(i)).ok_or_else(|| bad("the card was not made".into()))?;
    if let Some((c, ..)) = &old {
        made.id = *c;
    }
    made.name = name.clone();
    made.parent = Some(id);
    made.src = None;
    made.camera = false;
    made.xf.pos = pos.map(|x| r4(x) as f32);
    made.xf.rot = [0.0; 3];
    made.xf.scale = size.map(|x| r4(x) as f32);
    // how sharp: a size that keeps the pattern's bars wins, any other is what the lamp goes back to
    let round = matches!(light.kind, LightKind::Point | LightKind::Spot);
    let now = if round { f64::from(light.radius) * 2.0 } else { f64::from(light.size[0]) * scale[0] };
    let sharp = a.sized && now <= 2.0 * fine;
    let was = match (sun, word("was")) {
        (true, _) => None,
        (_, Some(w)) if !a.sized || sharp => Some(w),
        _ if sharp => None,
        _ if round => Some(format!("radius={}", light.radius)),
        _ if light.size[0] == light.size[1] => Some(format!("size={}", light.size[0])),
        _ => Some(format!("size={},{}", light.size[0], light.size[1])),
    };
    let on = goal.name.clone().unwrap_or_else(|| goal.mid.map(|x| r4(x).to_string()).join(","));
    let mut x = Extras::new();
    x.insert("pattern".into(), json!(format!("{kind},{w}")));
    x.insert("on".into(), json!(on));
    if let Some(w) = &was {
        x.insert("was".into(), json!(w));
    }
    for k in UNSEEN {
        x.insert(k.into(), json!(false));
    }
    made.extras = x;
    match &old {
        Some((c, ..)) => {
            if let Some(o) = s.object_mut(*c) {
                *o = made;
            }
        }
        None => s.objects.push(made),
    }
    let set = !sun && !sharp && a.want != Want::Again;
    if let Some(ObjKind::Light(l)) = s.object_mut(id).filter(|_| set).map(|o| &mut o.kind) {
        if round {
            l.radius = r3(fine / 2.0) as f32;
        } else {
            l.size = [r3(fine / scale[0]) as f32; 2];
        }
    }
    let was_leaves = old.as_ref().and_then(|o| o.1).is_some_and(|o| o.0 == "leaves");
    let sway = sway_name(&name);
    if kind != "leaves" {
        s.code.retain(|c| Some(&c.name) != sway.as_ref());
    } else if let Some(c) = sway.filter(|_| !was_leaves && s.timeline.end > s.timeline.start) {
        s.code.retain(|x| x.name != c);
        let text = format!(" {name}.rot.z = 1.5*sin(time*2.7) + 0.7*sin(time*4.4) ");
        s.code.push(Code { name: c, kind: CodeKind::Frame, text, ..Default::default() });
    }
    tidy(s);
    let base = if set { fine } else { now };
    let edge = if sun { w * f64::from(light.angle) } else { base * (1.0 - f) / f };
    let wide = match kind {
        "window" => 0.85 * w,
        _ => 1.15 * w,
    };
    let soft = match light.kind {
        LightKind::Sun => format!("angle={}", num((2.0 * f64::from(light.angle)).to_degrees())),
        _ if round => format!("radius={}", r3(0.85 * base)),
        _ => format!("size={}", r3(1.7 * base / scale[0])),
    };
    let mut t = format!("{q}: {kind} {} x {} m on {on}, edges {} cm; softer: {soft}; pattern=none takes it off", num(wide), num(w), num(100.0 * edge));
    let need = 2.0 * (0.5 * (wide / w + 2.0 * aside).hypot(1.0) * w / d).atan().to_degrees();
    if light.kind == LightKind::Spot && f64::from(light.cone).to_degrees() < need {
        t += &format!("\n! the cone of {q} cuts the {kind}: cone={}", need.ceil());
    }
    Ok(t)
}

fn sway_name(card: &str) -> Option<String> {
    let n = card.strip_suffix("_pattern")?;
    let plain = n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !n.starts_with(|c: char| c.is_ascii_digit());
    plain.then(|| format!("{n}_sway"))
}

fn restore(o: &mut Object, was: &str) {
    let ObjKind::Light(l) = &mut o.kind else { return };
    let Some((k, v)) = was.split_once('=') else { return };
    let v: Vec<f32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
    match (k, v.as_slice()) {
        ("radius", [r]) => l.radius = *r,
        ("size", [a]) => l.size = [*a; 2],
        ("size", [a, b]) => l.size = [*a, *b],
        _ => {}
    }
}

fn drop_card(s: &mut Scene, id: Id) {
    let Some(i) = s.objects.iter().position(|o| o.id == id) else { return };
    let gone = s.objects.remove(i);
    if let Some(c) = sway_name(&gone.name) {
        s.code.retain(|x| x.name != c);
    }
}

/// Cards whose lamp is gone go too, and so do the mesh and the material nothing uses any more.
pub fn tidy(s: &mut Scene) {
    let lone: Vec<Id> = s.objects.iter().filter(|o| is_card(o) && o.parent.is_none_or(|p| s.object(p).is_none())).map(|o| o.id).collect();
    for id in lone {
        drop_card(s, id);
    }
    let used: Vec<Id> = s.objects.iter().filter_map(|o| match &o.kind {
        ObjKind::Mesh(m) => Some(m.mesh),
        _ => None,
    }).collect();
    let gobo = |m: &kiln_ir::Mesh| m.extras.get("part").and_then(Value::as_str).is_some_and(|p| p.starts_with("gobo?"));
    let had = s.meshes.len();
    s.meshes.retain(|m| !gobo(m) || used.contains(&m.id));
    if s.meshes.len() < had && !s.meshes.iter().any(gobo) {
        let card = s.materials.iter().find(|m| m.name == "gobo_card").map(|m| m.id);
        if card.is_some_and(|c| !s.refs().iter().any(|r| r.1 == c)) {
            s.materials.retain(|m| Some(m.id) != card);
        }
    }
}

/// Lamps too wide for their card: the light leaks past its bars.
pub fn washed(s: &Scene) -> Vec<String> {
    let mut out = vec![];
    for c in s.objects.iter().filter(|o| is_card(o)) {
        let (Some((kind, w)), Some(o)) = (spec(c), c.parent.and_then(|p| s.object(p))) else { continue };
        let ObjKind::Light(l) = &o.kind else { continue };
        let (now, key, half) = match l.kind {
            LightKind::Sun => continue,
            LightKind::Area => (f64::from(l.size[0] * o.xf.scale[0]), "size", 1.0),
            _ => (2.0 * f64::from(l.radius), "radius", 0.5),
        };
        let fine = small(kind, w).0;
        if kind != "leaves" && now > 2.05 * fine {
            let q = text::quote(&o.name);
            out.push(format!("! {q} {key}={}: washed out, light leaks past the {kind}; {key}={}", r3(now * half), r3(fine * half)));
        }
    }
    out
}

/// Other lamps that the card of `lamp` shades: a wall in front of a sun does that.
pub fn shades(s: &Scene, geo: &Geo, cam: &CamView, lamp: &str) -> Vec<String> {
    let Some(me) = s.objects.iter().find(|o| o.name == lamp) else { return vec![] };
    let Some(c) = card(s, me.id) else { return vec![] };
    let lamps = s.objects.iter().filter(|o| o.visible && o.id != me.id && matches!(o.kind, ObjKind::Light(_)));
    lamps
        .filter_map(|o| {
            let r = kiln_oracle::lands(s, geo, cam, o.id, 24)?;
            let by = r.by.iter().find(|b| geo.insts[b.0].id == c.id)?.1;
            let could = r.n.saturating_sub(r.away + r.outside).max(1);
            let pc = 100.0 * by as f64 / could as f64;
            (pc > 30.0).then(|| format!("! {}: {}% shaded by {}", o.name, pc.round(), c.name))
        })
        .collect()
}

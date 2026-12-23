// SPDX-License-Identifier: GPL-2.0-or-later
// The sides, heights and stops of the roles come from Angelo's light_spec.py, Copyright (C) Hyperbond Studio, GPL-2.0-or-later.
// Changed for Kiln: a smaller main lamp higher up, the soft lamp at -3 stops, the edge lamp a spot that lights the thing alone, white lamps, power measured at the thing.
//! `add lights=main,soft,edge of=<thing>`: lamps by what they do for a thing, placed round it as the camera sees it. The main lamp
//! gives it form, the soft one opens its shadows, the edge lamp from behind draws a bright line round it and lights nothing else (`only=`).
//!
//! It writes ordinary lamps. Said again, or on a lamp of that name, it places and measures that lamp anew and keeps its colour.
use crate::meter::{self, Read, Target};
use crate::out::ToolError;
use crate::pattern::{along, far, num, r3, Now, P};
use crate::text;
use kiln_ir::{AreaShape, Id, Light, LightKind, Object, ObjKind, Scene};

const USAGE: &str = "add lights=main,soft,edge of=<thing>; one lamp also side=40 up=35 stops=-1 size=30 name=Key";

/// `help sel=light`.
pub const HELP: &str = "In an edit, lamps round a thing by what they do: `add lights=main,soft,edge of=Hero` (Key: form, 3 W/m2; Fill: opens the shadows, -3 stops = 1/8; Rim: a bright line from behind, +0.5, `only=` the thing: `only=none` lights the floor too). \
One lamp also side= (degrees from the camera, + is the picture's right) up= stops= (against the main lamp, +1 = twice) size= (degrees: 5 hard, 90 soft) name=: `add lights=edge of=Hero side=-120 stops=1`. \
Said again it places them anew and keeps colours; all start white (film look: `light Key temp=5200`, `light Fill temp=7000`). `inspect what=light` shows what each gives";

struct Role {
    word: &'static str,
    also: &'static str,
    lamp: &'static str,
    side: f64,
    up: f64,
    stops: f64,
    size: f64,
    /// How far, in radii of the thing: far lamps light what stands behind it too.
    far: f64,
}
const ROLES: [Role; 3] = [
    Role { word: "main", also: "key", lamp: "Key", side: 50.0, up: 40.0, stops: 0.0, size: 15.0, far: 6.0 },
    Role { word: "soft", also: "fill", lamp: "Fill", side: 55.0, up: 20.0, stops: -3.0, size: 40.0, far: 6.0 },
    Role { word: "edge", also: "rim", lamp: "Rim", side: 145.0, up: 25.0, stops: 0.5, size: 15.0, far: 3.0 },
];
/// W/m² of a main lamp.
const MAIN: f64 = 3.0;
const CONE: f64 = 75.0;

/// One `add lights=` with roles.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    /// Places in [`ROLES`], in its order.
    roles: Vec<usize>,
    of: Vec<String>,
    side: Option<f64>,
    up: Option<f64>,
    stops: Option<f64>,
    size: Option<f64>,
    name: Option<String>,
}

fn bad(m: impl Into<String>) -> ToolError {
    ToolError::new("E_EDIT", m, USAGE)
}

/// The roles in `add lights=...`; `None` when it asks for something else (`lights=interior`).
///
/// ```
/// use kiln_mcp::roles::asked;
/// let kv = |t: &str| -> Vec<(String, String)> {
///     t.split(' ').map(|x| x.split_once('=').map(|(k, v)| (k.into(), v.into())).unwrap()).collect()
/// };
/// assert!(asked(&kv("lights=main,soft,edge of=Hero")).unwrap().is_ok());
/// assert!(asked(&kv("lights=interior window=Win")).is_none());
/// let e = |t: &str| asked(&kv(t)).unwrap().unwrap_err().msg;
/// assert_eq!(e("lights=main"), "lights on what? of=<thing>");
/// assert_eq!(e("lights=main,back of=Hero"), "no role 'back': main, soft or edge; from behind: lights=edge side=180 up=50 name=Behind");
/// assert_eq!(e("lights=main of=Hero side=left"), "side=left: degrees from the camera: -40 is the picture's left");
/// ```
pub fn asked(kv: &[(String, String)]) -> Option<Result<Ask, ToolError>> {
    let words: Vec<&str> = kv.iter().find(|(k, _)| k == "lights")?.1.split(',').map(str::trim).filter(|w| !w.is_empty()).collect();
    let role = |w: &str| ROLES.iter().position(|r| r.word == w || r.also == w);
    if !words.iter().any(|w| role(w).is_some() || matches!(*w, "back" | "top" | "kicker" | "hair")) {
        return None;
    }
    Some(ask(kv, &words, &role))
}

fn ask(kv: &[(String, String)], words: &[&str], role: &dyn Fn(&str) -> Option<usize>) -> Result<Ask, ToolError> {
    let mut a = Ask::default();
    for w in words {
        let i = role(w).ok_or_else(|| {
            let way = match *w {
                "back" | "hair" | "kicker" => "; from behind: lights=edge side=180 up=50 name=Behind",
                "top" => "; from above: lights=soft side=0 up=80 name=Above",
                _ => "",
            };
            bad(format!("no role '{w}': main, soft or edge{way}"))
        })?;
        if !a.roles.contains(&i) {
            a.roles.push(i);
        }
    }
    a.roles.sort_unstable();
    for (k, v) in kv {
        let num = |lo: f64, hi: f64, what: &str| -> Result<Option<f64>, ToolError> {
            match v.parse::<f64>() {
                Ok(x) if (lo..=hi).contains(&x) => Ok(Some(x)),
                _ => Err(bad(format!("{k}={v}: {what}"))),
            }
        };
        match k.as_str() {
            "lights" => {}
            "of" | "on" | "aim" => a.of = v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
            "side" => a.side = num(-180.0, 180.0, "degrees from the camera: -40 is the picture's left")?,
            "up" => a.up = num(-60.0, 89.0, "degrees above the middle of the thing, -60 to 89")?,
            "stops" => a.stops = num(-6.0, 4.0, "against the main lamp, -6 to 4: +1 is twice the light")?,
            "size" => a.size = num(5.0, 90.0, "degrees, 5 hard to 90 soft; metres afterwards: light Key size=0.4")?,
            "name" => a.name = Some(v.clone()),
            _ => return Err(bad(format!("'{k}' in add lights={}", words.join(",")))),
        }
    }
    if a.of.is_empty() {
        return Err(bad("lights on what? of=<thing>"));
    }
    if a.roles.len() > 1 {
        if let Some((k, v)) = kv.iter().find(|(k, _)| matches!(k.as_str(), "side" | "up" | "stops" | "size" | "name")) {
            let (one, rest) = (words[0], words[1..].join(","));
            let of = a.of.join(",");
            return Err(bad(format!("{k}= is for one lamp: add lights={one} of={of} {k}={v}, then add lights={rest} of={of}")));
        }
    }
    Ok(a)
}

impl Ask {
    fn name(&self, role: usize) -> String {
        self.name.clone().unwrap_or_else(|| ROLES[role].lamp.into())
    }
    /// The lamps it sets.
    pub fn names(&self) -> Vec<String> {
        self.roles.iter().map(|&i| self.name(i)).collect()
    }
    /// Lamps with a pattern: their cards are fitted again.
    pub fn cards(&self, s: &Scene) -> Vec<crate::pattern::Ask> {
        let moved = |i: &usize| crate::pattern::taken(&format!("light {} rot=0,0,0", text::quote(&self.name(*i))), s);
        self.roles.iter().filter_map(|i| Some(moved(i).ok()??.1)).collect()
    }
    /// The lines of lamps that are not there yet, and what is wrong with those that are.
    /// `low` is `s` as it is drawn, with the things that code makes.
    pub fn missing(&self, s: &Scene, low: &Scene) -> Result<Vec<String>, ToolError> {
        let mut out = vec![];
        for n in &self.of {
            if things(s, low, n).is_empty() {
                let names: Vec<&str> = low.objects.iter().filter(|o| matches!(o.kind, ObjKind::Mesh(_) | ObjKind::Empty)).map(|o| o.name.as_str()).collect();
                return Err(ToolError::new("E_REF", format!("no object '{n}'"), crate::project::did_you_mean(n, &names)));
            }
        }
        for &i in &self.roles {
            let (n, q) = (self.name(i), text::quote(&self.name(i)));
            let Some(o) = s.objects.iter().find(|o| o.name == n) else {
                // on the floor the edge lamp would draw a patch brighter than the thing
                let only = self.of.iter().map(|n| text::quote(n)).collect::<Vec<_>>().join(",");
                out.push(format!("light {q} {}", if ROLES[i].word == "edge" { format!("spot only={only}") } else { "area".into() }));
                continue;
            };
            let other = format!("name={n}2");
            let ObjKind::Light(l) = &o.kind else { return Err(bad(format!("{n} is an object: {other}"))) };
            if l.kind == LightKind::Sun {
                return Err(bad(format!("{n} is a sun: {other}")));
            }
            if let Some(p) = o.parent.and_then(|p| s.object(p)) {
                return Err(bad(format!("{n} hangs on {}: {other}", p.name)));
            }
            if !o.visible {
                return Err(bad(format!("{n} is hidden: light {q} hide=false")));
            }
        }
        Ok(out)
    }
}

/// The lamp of `role` for a thing of the radius `r` that sees it from `d` away.
fn lamp(l: &Light, role: usize, a: &Ask, scale: [f32; 3], d: f64, small: bool) -> Light {
    let half = d * (0.5 * a.size.unwrap_or(ROLES[role].size)).to_radians().tan();
    let mut l = l.clone();
    if ROLES[role].word == "edge" {
        let new = Light::new(LightKind::Spot);
        (l.kind, l.cone, l.blend) = (LightKind::Spot, (CONE as f32).to_radians(), 1.0);
        (l.shape, l.size, l.spread, l.soft) = (new.shape, new.size, new.spread, 0.0);
        if !small {
            l.radius = r3(half) as f32;
        }
    } else {
        if l.kind != LightKind::Area {
            let new = Light::new(LightKind::Area);
            (l.kind, l.radius, l.cone, l.blend) = (LightKind::Area, new.radius, new.cone, new.blend);
        }
        if !small {
            let k = |i: usize| 2.0 * half / f64::from(scale[i]).abs().max(1e-6);
            // the shape stays; the longer side is as wide as asked
            let w = l.size[0].max(l.size[1]).max(1e-6);
            let part = if l.shape == AreaShape::Rectangle { l.size.map(|x| f64::from(x / w)) } else { [1.0; 2] };
            l.size = [r3(k(0) * part[0]) as f32, r3(k(1) * part[1]) as f32];
            if l.shape != AreaShape::Rectangle {
                l.size[1] = l.size[0];
            }
        }
    }
    l
}

/// Place and measure the lamps of `a`, which are in `s` already; the lines for the reply.
pub fn apply(s: &mut Scene, n: &Now, a: &Ask) -> Result<String, ToolError> {
    let ids: Vec<Id> = a.of.iter().flat_map(|x| things(s, n.low, x)).collect();
    let mut t = Target::new(n.low, n.geo, &ids).ok_or_else(|| bad(format!("{} has no mesh to light", a.of.join(", "))))?;
    t.name = a.of.join(", ");
    let (mid, r) = (t.mid(), t.radius().max(1e-3));
    let mine: Vec<String> = a.roles.iter().map(|&i| a.name(i)).collect();
    if let Some(k) = mine.iter().find(|m| s.objects.iter().any(|o| o.name == **m && n.anim.tracks.contains_key(&o.id))) {
        return Err(bad(format!("{k} has keys: name={k}2")));
    }
    let there: Vec<Read> = meter::read(n, &t).into_iter().filter(|r| !mine.contains(&r.name)).collect();
    let ahead = meter::front(mid, n.cam.map(|c| c.pos().map(f64::from)));
    // against what: the main lamp of this line, else the one that is there
    let main = meter::main(&there);
    let mut base = main.map_or(MAIN, |k| there[k].level);
    let mut hand = main.map_or(1.0, |k| if there[k].side < 0.0 { -1.0 } else { 1.0 });
    let mut said = vec![];
    for (&i, name) in a.roles.iter().zip(&mine) {
        let role = &ROLES[i];
        let first = role.word == "main";
        let side = a.side.unwrap_or(if first { role.side } else { -hand * role.side });
        let up = a.up.unwrap_or(role.up).to_radians();
        let az = ahead + side.to_radians();
        let to: P = [up.cos() * az.cos(), up.cos() * az.sin(), up.sin()];
        let o = s.objects.iter().find(|o| o.name == *name).ok_or_else(|| bad(format!("no light {name}")))?;
        let ObjKind::Light(old) = &o.kind else { return Err(bad(format!("{name} is no light"))) };
        let (id, old, scale) = (o.id, old.clone(), o.xf.scale);
        let small = s.objects.iter().any(|c| c.parent == Some(id) && c.extras.contains_key("pattern"));
        // in front of a wall it comes closer
        let mut d = role.far * r;
        let at_d = |d: f64| along(mid, to, d).map(|x| crate::pattern::digits(x, 4));
        for _ in 0..4 {
            let Some((k, free)) = in_the_way(n, &t, at_d(d)) else { break };
            d = 0.9 * free.min(d);
            if d < 1.5 * r {
                let other = -side.signum() * (side.abs() - 25.0).max(15.0);
                return Err(bad(format!(
                    "no room for {}: {} is {} m from {}; side={}, or move {}",
                    role.word, n.geo.insts[k].name, num((free - r).max(0.0)), t.name, num(other), t.name
                )));
            }
        }
        let pos = at_d(d);
        let mut l = lamp(&old, i, a, scale, d, small);
        l.power = 1.0;
        let mut o = Object::new(id, name);
        (o.xf.pos, o.xf.scale) = (pos.map(|x| x as f32), scale);
        o.xf.rot = crate::aim::rot_to(pos, mid).map(|x| x.to_radians() as f32);
        let one = meter::level(&l, &o.xf.matrix(), mid);
        if one <= 0.0 {
            return Err(bad(format!("{name} gives no light: light {} color=1,1,1", text::quote(name))));
        }
        let stops = a.stops.unwrap_or(role.stops);
        let want = if first { MAIN } else { base } * 2f64.powf(stops);
        l.power = r3(want / one) as f32;
        if !l.only.is_empty() || !l.only_made.is_empty() {
            // the thing may be another one now
            let id = |n: &String| s.objects.iter().find(|o| o.name == *n).map(|o| o.id);
            l.only = a.of.iter().filter_map(id).collect();
            l.only_made = a.of.iter().filter(|n| id(n).is_none()).cloned().collect();
        }
        if first {
            (base, hand) = (want, if side < 0.0 { -1.0 } else { 1.0 });
            said.push(format!("{name} {} W/m2", kiln_oracle::report::num(want, 2)));
        } else {
            let part = if stops <= -1.0 { format!(" (1/{} of main)", num(2f64.powf(-stops))) } else { String::new() };
            said.push(format!("{name} {}{part}", meter::stops(stops)));
        }
        if let Some(x) = s.object_mut(id) {
            x.xf = o.xf;
            x.kind = ObjKind::Light(l);
        }
    }
    let also: Vec<String> = there
        .iter()
        .filter(|r| r.got() > base / 8.0)
        .map(|r| format!("{} {}", r.name, meter::stops((r.got() / base).log2())))
        .collect();
    let mut out = format!("lights on {}: {}", t.name, said.join(", "));
    if !also.is_empty() {
        out += &format!("; also lit by {}", also.join(", "));
    }
    out += "; twice the power = +1 stop";
    if ids.iter().any(|i| moves(n, *i)) {
        out += &format!("\n{} moves; the lamps stand for f{}", t.name, n.geo.frame);
    }
    Ok(out)
}

/// The thing called `name`, or all that the `code` block of that name makes; `low` is `s` as it is drawn.
pub(crate) fn things(s: &Scene, low: &Scene, name: &str) -> Vec<Id> {
    if let Some(o) = low.objects.iter().find(|o| o.name == name) {
        return vec![o.id];
    }
    let Some(c) = s.code.iter().find(|c| c.name == name) else { return vec![] };
    low.objects.iter().filter(|o| c.makes(&o.name) && s.object(o.id).is_none()).map(|o| o.id).collect()
}

fn moves(n: &Now, id: Id) -> bool {
    let mut at = Some(id);
    for _ in 0..64 {
        let Some(i) = at else { return false };
        if n.anim.tracks.get(&i).is_some_and(|t| t.iter().any(|t| t.prop.group() == kiln_ir::Prop::Pos)) {
            return true;
        }
        at = n.low.object(i).and_then(|o| o.parent);
    }
    false
}

/// What stands between the thing and a lamp at `p`, when it stops most of the light, and how far from the middle it is.
fn in_the_way(n: &Now, t: &Target, p: P) -> Option<(usize, f64)> {
    let passes = |k: usize| t.insts.contains(&k) || n.low.object(n.geo.insts[k].id).is_some_and(|o| !o.shadow);
    let (lo, size, mid) = (t.bb.min.map(f64::from), t.bb.size().map(f64::from), t.mid());
    let way = |a: P| {
        let d = far(p, a).max(1e-9);
        let to: P = std::array::from_fn(|k| (p[k] - a[k]) / d);
        meter::first(n.geo, a, to, d, &passes)
    };
    let mut hits: Vec<usize> = vec![];
    for i in 0..27usize {
        let g = [i % 3, i / 3 % 3, i / 9];
        hits.extend(way(std::array::from_fn(|k| lo[k] + size[k] * (g[k] as f64 + 0.5) / 3.0)));
    }
    if hits.len() <= 13 {
        return None;
    }
    let k = way(mid).unwrap_or(hits[hits.len() / 2]);
    // how far it is towards the lamp, from the middle
    let d = far(p, mid).max(1e-9);
    let to: P = std::array::from_fn(|k| (p[k] - mid[k]) / d);
    let hit = n.geo.insts[k].ray(mid.map(|x| x as f32), to.map(|x| x as f32), d as f32, kiln_oracle::RayOpts::default());
    Some((k, hit.map_or(0.5 * d, f64::from)))
}

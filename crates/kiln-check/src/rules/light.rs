//! Light: is there a main light, does it model the form, does it fit the scene.
use super::*;
use crate::view::{add, len, unit, Lamp};
use kiln_ir::{LightKind, ObjKind, LUX_PER_W_M2};
use kiln_oracle::bvh::{dot, sub, V3};
use kiln_oracle::RayOpts;
use std::f32::consts::PI;

/// Brightness a white surface should get from the main light: about what a clear sun or a studio key gives.
const KEY: f32 = 1.0;

fn mean_lamps(v: &View) -> f32 {
    v.lamps.iter().map(|l| l.level).sum()
}

/// Is the lamp's power written in keys? A number on its line then changes nothing.
fn keyed(v: &View, l: &Lamp) -> bool {
    has_track(v, l, kiln_ir::Prop::Power)
}

fn has_track(v: &View, l: &Lamp, p: kiln_ir::Prop) -> bool {
    let mine = v.anim.tracks.get(&v.s.objects[l.i].id);
    mine.is_some_and(|t| t.iter().any(|t| t.prop == p))
}

/// Things that glow may light the scene, or an HDRI that nobody could read does: no verdict on the light.
fn unknown(v: &View) -> bool {
    v.points.is_empty() || v.world_level.is_none() || glow_counts(v)
}

/// Do things that glow bring a real share of the light (a fifth)? Not a small LED in the picture. Estimated at the
/// subject, as from a ball of the thing's size.
fn glow_counts(v: &View) -> bool {
    let Some((c, _)) = v.centre() else {
        return false;
    };
    let glow = |k: usize| {
        let o = &v.obs[k];
        let mats = o.mats.iter().map(|&m| &v.s.materials[m]);
        let e = mats
            .filter(|m| glows(m) && !m.unlit)
            .map(|m| lum(m.emit) * m.emit_strength)
            .fold(0.0, f32::max);
        if e <= 0.0 {
            return 0.0;
        }
        let s = o.bb.size();
        let area = 0.5 * (s[0] * s[1] + s[1] * s[2] + s[0] * s[2]);
        let far = len(sub(o.bb.center(), c));
        e * area / (PI * far.powi(2).max(area))
    };
    let glow: f32 = (0..v.obs.len()).map(glow).sum();
    glow > 0.2 * (glow + mean_lamps(v) + v.world_level.unwrap_or(0.0))
}

/// Lines that give the lamp `k` times its power: the number on its line, or every key of its power.
fn brighter(v: &View, l: &Lamp, k: f32) -> Vec<String> {
    use kiln_ir::Prop::Power;
    let o = &v.s.objects[l.i];
    if !keyed(v, l) {
        return vec![format!(
            "light {} {}",
            who(o),
            power_kv(l.kind, l.power / l.times * k)
        )];
    }
    let mine = |t: &&kiln_ir::Track| t.target == o.id && t.prop == Power;
    let mut out = vec![];
    for c in &v.s.clips {
        for t in c.tracks.iter().filter(mine) {
            let mut s = kiln_ir::Scene::new("s");
            let mut t = t.clone();
            t.values.iter_mut().for_each(|x| *x *= k);
            s.objects.push(Object {
                parent: None,
                ..o.clone()
            });
            s.clips.push(kiln_ir::Clip {
                tracks: vec![t],
                src: None,
                bind: vec![],
                ..c.clone()
            });
            out.extend(
                kiln_lang::print(&s)
                    .lines()
                    .filter(|l| l.starts_with("track "))
                    .map(String::from),
            );
        }
    }
    out
}

/// `(rx, rz)` in degrees that point a lamp along `f`.
pub fn aim(f: V3) -> (f32, f32) {
    let f = unit(f);
    let rz = if f[0].abs() + f[1].abs() < 1e-5 {
        0.0
    } else {
        (-f[0]).atan2(f[1])
    };
    (
        (-f[2]).clamp(-1.0, 1.0).acos().to_degrees(),
        rz.to_degrees(),
    )
}

/// Direction from the subject to a light `side` degrees off the camera (+ = camera left) and `up` degrees high.
fn beside(v: &View, c: V3, side: f32, up: f32) -> V3 {
    let cam = v.cam.as_ref().map(|c| c.pos()).unwrap_or([0.0, -1.0, 0.0]);
    let d = sub(cam, c);
    let a = d[1].atan2(d[0]) - side.to_radians();
    let e = up.to_radians();
    [a.cos() * e.cos(), a.sin() * e.cos(), e.sin()]
}

/// Free way from the subject along `d`, m (`f32::MAX` = open sky).
fn free_way(v: &View, c: V3, r: f32, d: V3) -> f32 {
    let mut o = c;
    let mut gone = 0.0;
    for _ in 0..6 {
        match v.geo.ray(
            o,
            d,
            1e5,
            RayOpts {
                opaque_only: true,
                ..Default::default()
            },
        ) {
            None => return f32::MAX,
            Some((i, t)) => {
                gone += t;
                let mine = v
                    .subject
                    .as_ref()
                    .is_some_and(|s| s.obs.contains(&v.geo_ob[i]));
                if !mine && gone > r * 0.5 {
                    return gone;
                }
                o = add(o, d, t + 1e-3);
                gone += 1e-3;
            }
        }
    }
    gone
}

/// Power key of a lamp line for a wanted `power` in the scene's units.
fn power_kv(kind: LightKind, power: f32) -> String {
    match kind {
        LightKind::Sun => format!("strength={}", n(power / LUX_PER_W_M2)),
        _ => format!("power={}", n(power)),
    }
}

/// `name`, or the first of `name2`, `name3`, .. that no object has: a line with a taken name would replace that object.
fn free_name(v: &View, name: &str) -> String {
    let taken = |n: &str| v.s.objects.iter().any(|o| o.name == n);
    if !taken(name) {
        return name.into();
    }
    (2..)
        .map(|i| format!("{name}{i}"))
        .find(|n| !taken(n))
        .expect("numbers do not run out")
}

/// The line for a new main light that reaches the subject: a sun when the way is open, else a lamp in the room.
fn new_key(v: &View) -> Option<String> {
    let (c, r) = v.centre()?;
    let r = r.max(0.05);
    let mut best: Option<(f32, V3)> = None;
    for side in [50.0, -50.0, 70.0, -70.0] {
        let d = beside(v, c, side, 40.0);
        let way = free_way(v, c, r, d);
        if way == f32::MAX {
            let (rx, rz) = aim(d.map(|x| -x));
            // a real sky has a sun of its own
            let (name, what) = match v.s.world.sky {
                Some(_) => ("Sun", "sky=true"),
                None => ("Key", "strength=3 temp=5000 angle=2"),
            };
            return Some(format!(
                "light {} sun {what} rot={},0,{}",
                free_name(v, name),
                degs(rx),
                degs(rz)
            ));
        }
        if best.is_none_or(|b| way > b.0) {
            best = Some((way, d));
        }
    }
    let (way, d) = best?;
    let far = (way * 0.75).min(r * 3.0).max(0.1);
    let (rx, rz) = aim(d.map(|x| -x));
    let size = (far * 0.35).clamp(0.05, 2.0);
    let p = KEY * PI * PI * far * far;
    Some(format!(
        "light {} area power={} temp=4500 size={} pos={} rot={},0,{}",
        free_name(v, "Key"),
        n(p),
        n(size),
        n3(add(c, d, far)),
        degs(rx),
        degs(rz)
    ))
}

/// World light a picture with a clear main light can take, as a share of that light.
const FILL: f32 = 0.15;

fn world_line(v: &View, key: f32) -> Option<String> {
    let w = v.world_level?;
    let want = key * FILL;
    (!placed(v) && w > want * 1.5)
        .then(|| format!("world strength={}", n(v.s.world.strength * want / w)))
}

/// Does the light come from the picture of a place: an HDRI, a 360 picture, a photo? It has sides and colours of its own.
fn placed(v: &View) -> bool {
    v.s.world.hdri.is_some() || v.s.world.pano.is_some()
}

/// Does the light of a real sky follow a sun lamp? Then the scene has the light of an hour that was chosen.
fn at_an_hour(v: &View) -> bool {
    let sun = |o: &Object| o.visible && matches!(&o.kind, ObjKind::Light(l) if l.sky);
    v.s.world.sky.is_some() && v.s.objects.iter().any(sun)
}

/// Soft light on purpose: fog, a closed layer of clouds, a sun behind them (a wide disc), or a name that says so.
fn soft(v: &View) -> bool {
    const ON: &[&str] = &[
        "overcast", "fog", "foggy", "mist", "misty", "haze", "hazy", "cloudy", "rain", "rainy",
        "snow", "snowy", "dusk", "twilight",
    ];
    let wide = |l: &Lamp| l.kind == LightKind::Sun && v.light_of(l).angle.to_degrees() >= 10.0;
    let clouds = v.s.world.sky.and_then(|k| k.clouds);
    v.s.world.fog.is_some()
        || clouds.is_some_and(|c| c.cover > 0.8)
        || v.lamps.iter().any(wide)
        || says(&v.s.name, ON)
}

/// yt_light: key : fill of 3:1 or more; a scene lit by the world alone has no form.
pub fn flat(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    if unknown(v) || placed(v) || at_an_hour(v) {
        return;
    }
    let (lamps, world) = (mean_lamps(v), v.world_level.unwrap_or(0.0));
    if (lamps > 0.35 * world && lamps > 0.0) || (world > 0.0 && soft(v)) {
        return;
    }
    let weak = v
        .lamps
        .iter()
        .filter(|l| l.level > 1e-4)
        .max_by(|a, b| a.level.total_cmp(&b.level));
    let (why, mut fix) = match weak {
        Some(l) => (
            format!(
                "world gives {} of the light, lamps too weak",
                pct(world / (world + lamps))
            ),
            brighter(v, l, KEY / l.level),
        ),
        None => {
            let why = match (v.lamps.is_empty(), world > 0.0) {
                (true, true) if v.s.world.sky.is_some() => "a sky without its sun",
                (true, true) => "lit by the plain world only, no main light",
                (true, false) => "no light at all",
                _ => "no lamp reaches what the camera sees",
            };
            let Some(k) = new_key(v) else { return };
            (why.to_string(), vec![k])
        }
    };
    fix.extend(world_line(v, KEY));
    cx.hit(r, 1.0, vec![], why, fix);
}

/// Does the scene's name say that it is dark on purpose (`night_room`, `DarkForest`, `NIGHT`, `low_key`)? Whole words:
/// a nightstand is furniture.
fn dark_name(name: &str) -> bool {
    const ON: &[&str] = &[
        "night",
        "midnight",
        "nighttime",
        "darkness",
        "moon",
        "moonlight",
        "moonlit",
        "dusk",
        "twilight",
        "noir",
        "candlelight",
        "candlelit",
        "lowkey",
        "horror",
        "scary",
        "haunted",
        "basement",
        "cellar",
        "cave",
        "dungeon",
        "crypt",
        "space",
    ];
    // dark oak and a candle holder are things
    const THING: &[&str] = &[
        "oak",
        "wood",
        "walnut",
        "leather",
        "chocolate",
        "stone",
        "red",
        "green",
        "blue",
        "brown",
        "grey",
        "gray",
        "holder",
        "stick",
        "stand",
        "table",
    ];
    let w = words(name);
    let on = |i: usize| match w[i].as_str() {
        "dark" | "candle" => !w.get(i + 1).is_some_and(|x| THING.contains(&x.as_str())),
        x => ON.contains(&x),
    };
    (0..w.len()).any(on) || w.windows(2).any(|w| w == ["low", "key"])
}

/// Stops the scene sets itself, on its `render` line and in `comp … exposure` lines, and whether it sets any: then the
/// brightness is somebody's decision.
///
/// ```
/// let own = |l: &str| kiln_check::own_exposure(&kiln_lang::parse(&format!("kiln 1\nscene s\n{l}\n")).unwrap());
/// assert_eq!([own("render exposure=1.5"), own("render exposure=0")], [(1.5, true), (0.0, true)]);
/// assert_eq!([own("render mode=pt"), own("render exposure=auto")], [(0.0, false); 2]);
/// ```
pub fn own_exposure(s: &kiln_ir::Scene) -> (f32, bool) {
    let r = &s.render;
    let comp: Vec<f32> = r
        .comp
        .iter()
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .filter(|t| t.get(2) == Some(&"exposure"))
        .map(|t| {
            t.iter()
                .find_map(|x| x.strip_prefix("ev=")?.parse().ok())
                .unwrap_or(0.0)
        })
        .collect();
    (
        r.exposure + comp.iter().sum::<f32>(),
        r.exposure != 0.0 || r.exposure_set || !comp.is_empty(),
    )
}

/// Brightness of a white surface before any exposure, with the lamps at their full power or as they are `now`.
struct Bright {
    /// In the part of the picture that lamps light, a small spot in a dark room too, with the world.
    lit: f32,
    /// In the upper quarter of the whole picture, from the lamps alone and with the world.
    wide: (f32, f32),
    /// At the brightest spots.
    top: f32,
}

/// `None`: nothing in view gets light.
fn brightness(v: &View, now: bool) -> Option<Bright> {
    let of = |x: &Vec<f32>| -> f32 {
        let lamps = x.iter().zip(&v.lamps);
        lamps.map(|(x, l)| if now { x * l.now } else { *x }).sum()
    };
    let mut p: Vec<f32> = v.points.iter().map(of).collect();
    p.sort_by(f32::total_cmp);
    let upper = |p: &[f32]| p.get(p.len() * 3 / 4).copied().unwrap_or(0.0);
    let world = v.world_level.unwrap_or(0.0);
    let (all, top) = (upper(&p), *p.get(p.len().checked_sub(3)?)?);
    // a faint second lamp does not make the dark around a spot a part that is lit
    p.retain(|x| *x > 0.03 * top);
    let lit = upper(&p);
    let wide = if all > 0.0 { all } else { lit };
    let b = Bright {
        lit: lit + world,
        wide: (wide, wide + world),
        top: top + world,
    };
    (b.lit > 0.0 && b.lit.is_finite()).then_some(b)
}

/// How bright the scene is at the frame of `v`, exposure included, in stops from a white surface at brightness 1.
pub fn stops(v: &View) -> Option<f32> {
    Some(brightness(v, true)?.lit.log2() + own_exposure(v.s).0)
}

/// Exposure 0 shows a white surface at brightness 1; four stops either way is a mistake, not a mood. Lamps count at the
/// strongest moment of the film: one dark beat, or the night after a day, is no fault.
pub fn level(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    if unknown(v) || cx.fired("flat-light") {
        return;
    }
    let ev = 2f32.powf(own_exposure(v.s).0);
    let Some(b) = brightness(v, false) else {
        return;
    };
    let Some(top) = v.lamps.iter().max_by(|a, b| a.level.total_cmp(&b.level)) else {
        return;
    };
    let dark = b.lit * ev < 0.1 && b.top * ev < 0.3;
    let burnt = b.wide.1 * ev > 16.0 && b.wide.0 > 0.8 * b.wide.1;
    let all = if dark { b.lit } else { b.wide.1 } * ev;
    let k = KEY / all;
    if !(dark || burnt) || top.level <= 0.0 || !k.is_finite() || (dark && dark_name(&v.s.name)) {
        return;
    }
    let main = v.lamps.iter().filter(|l| l.level > 0.1 * top.level);
    let fix = main.take(6).flat_map(|l| brighter(v, l, k)).collect();
    let name = v.s.objects[top.i].name.clone();
    let what = if dark { "too dark" } else { "too bright" };
    let why = format!("{what}, x{} off for this scene size", n(k.max(1.0 / k)));
    cx.hit(r, 1.0, vec![name], why, fix);
}

/// The lamp that does most of the lighting, with its share of everything.
fn key<'a>(v: &'a View) -> Option<(&'a Lamp, f32)> {
    let l = v.lamps.iter().max_by(|a, b| a.level.total_cmp(&b.level))?;
    let all = mean_lamps(v) + v.world_level.unwrap_or(0.0);
    (l.level > 0.0).then_some((l, l.level / all.max(1e-9)))
}

/// Light from the lens: move the key 45 degrees or more to the side.
pub fn axis(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (Some(cam), Some((c, _)), false) = (&v.cam, v.centre(), unknown(v)) else {
        return;
    };
    let Some((l, share)) = key(v) else { return };
    // a lamp in the hand of who films is what the picture is about
    const HAND: &[&str] = &["flashlight", "torch", "headlamp", "headlight", "flash"];
    let o = &v.s.objects[l.i];
    if says(&o.name, HAND) || o.parent == Some(cam.id) {
        return;
    }
    let to_cam = unit(sub(cam.pos(), c));
    let cos = dot(l.dir, to_cam);
    // looking down on a scene from under the sun is noon, not a flash
    if share < 0.5
        || cos < 25f32.to_radians().cos()
        || !l.free
        || to_cam[2] > 0.8
        || v.moving[v.idx[&cam.id]]
    {
        return;
    }
    let li = v.light_of(l);
    let d = len(sub(l.pos, c));
    let rad = v.centre().map(|c| c.1).unwrap_or(1.0);
    // a sun of the real sky keeps its height: that is the hour
    let up = match v.s.world.sky {
        Some(_) if li.sky => l.dir[2].clamp(-1.0, 1.0).asin().to_degrees(),
        _ => 40.0,
    };
    let ok = |side: f32| {
        let u = beside(v, c, side, up);
        let need = if li.kind == LightKind::Sun { 1e4 } else { d };
        (free_way(v, c, rad, u) >= need).then_some(u)
    };
    let Some(u) = ok(50.0)
        .or_else(|| ok(-50.0))
        .or_else(|| ok(35.0))
        .or_else(|| ok(-35.0))
    else {
        return;
    };
    let (rx, rz) = aim(u.map(|x| -x));
    let o = &v.s.objects[l.i];
    let pos = if li.kind == LightKind::Sun {
        String::new()
    } else {
        format!("pos={} ", n3(add(c, u, d)))
    };
    let fix = vec![format!(
        "light {} {pos}rot={},0,{}",
        who(o),
        degs(rx),
        degs(rz)
    )];
    let why = format!(
        "main light {}° from the camera: no shading",
        degs(cos.clamp(-1.0, 1.0).acos().to_degrees())
    );
    cx.hit(r, 1.0, vec![o.name.clone()], why, fix);
}

/// Two lamps of one colour, left and right in front of the subject, within 20 % of each other, and hardly any other light:
/// each fills the shade of the other.
fn twins(v: &View, big: &[&Lamp], all: f32) -> bool {
    let ([a, b], Some((mid, _)), Some(cam)) = (big, v.centre(), &v.cam) else {
        return false;
    };
    let eye = unit(sub(cam.pos(), mid));
    let aside = |l: &Lamp| add(l.dir, eye, -dot(l.dir, eye));
    let front = |l: &Lamp| dot(l.dir, eye) > 0.2 && len(aside(l)) > 0.3;
    let hue = |l: &Lamp| l.rgb.map(|c| c / l.rgb.iter().sum::<f32>().max(1e-6));
    let same = (0..3).all(|i| (hue(a)[i] - hue(b)[i]).abs() < 0.08);
    // alike where the subject stands; the measured levels have the shadows in them, so they only have to be near
    let near = |k: f32, x: f32, y: f32| x.min(y) > k * x.max(y);
    let lands =
        |l: &Lamp| lum(l.rgb) * l.power * l.now / dot(sub(l.pos, mid), sub(l.pos, mid)).max(1e-4);
    let (x, y) = (a.level * a.now, b.level * b.now);
    let sun = a.kind == LightKind::Sun || b.kind == LightKind::Sun;
    !sun && same
        && front(a)
        && front(b)
        && dot(unit(aside(a)), unit(aside(b))) < -0.3
        && near(0.8, lands(a), lands(b))
        && near(0.5, x, y)
        && x + y > 0.85 * all
        && v.world_level.unwrap_or(0.0) < 0.5 * all
}

/// The strongest side gives about half the light or less, and no spot has a lamp of its own; or two equal lamps in front.
pub fn no_key(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    if unknown(v) || cx.fired("flat-light") {
        return;
    }
    // lamps that take turns are no equal lights
    let all: f32 = v.lamps.iter().map(|l| l.level * l.now).sum();
    let big: Vec<&Lamp> = v
        .lamps
        .iter()
        .filter(|l| l.level * l.now > 0.15 * all)
        .collect();
    // three different sides (over 60 degrees apart)
    let mut sides: Vec<V3> = vec![];
    for l in &big {
        if sides.iter().all(|s| dot(*s, l.dir) < 0.5) {
            sides.push(l.dir);
        }
    }
    let pair = twins(v, &big, all);
    if (sides.len() < 3 && !pair) || all < v.world_level.unwrap_or(0.0) {
        return;
    }
    let mut share: Vec<f32> = v
        .points
        .iter()
        .filter_map(|p| {
            let sum: f32 = p.iter().sum();
            let side = |s: &V3| -> f32 {
                p.iter()
                    .zip(&v.lamps)
                    .filter(|(_, l)| dot(*s, l.dir) >= 0.5)
                    .map(|(x, _)| x)
                    .sum()
            };
            (sum > 0.05 * all).then(|| sides.iter().map(side).fold(0.0, f32::max) / sum)
        })
        .collect();
    if share.is_empty() {
        return;
    }
    share.sort_by(f32::total_cmp);
    let med = share[share.len() / 2];
    let side = |s: &V3| -> f32 {
        v.lamps
            .iter()
            .filter(|l| dot(*s, l.dir) >= 0.5)
            .map(|l| l.level)
            .sum()
    };
    let lead_share = sides.iter().map(side).fold(0.0, f32::max) / all;
    // where each spot has its own lamp (a street at night) that lamp leads
    if (lead_share > 0.45 && !pair) || med > if pair { 0.95 } else { 0.75 } {
        return;
    }
    // the leader stays: the one furthest from the camera axis among the strong ones, so it models the form
    let to_cam = match (&v.cam, v.centre()) {
        (Some(c), Some((p, _))) => unit(sub(c.pos(), p)),
        _ => return,
    };
    let score = |l: &Lamp| l.level * (1.0 - (dot(l.dir, to_cam) - 0.6).abs());
    let Some(lead) = big.iter().max_by(|a, b| score(a).total_cmp(&score(b))) else {
        return;
    };
    let fix: Vec<String> = big
        .iter()
        .filter(|l| l.i != lead.i && !keyed(v, l))
        .take(8)
        .flat_map(|l| brighter(v, l, (lead.level / 4.0 / l.level).min(1.0)))
        .collect();
    if fix.is_empty() {
        return;
    }
    let names = big.iter().map(|l| v.s.objects[l.i].name.clone()).collect();
    cx.hit(
        r,
        0.9,
        names,
        format!(
            "{} sides equally bright, strongest only {}",
            sides.len(),
            pct(lead_share)
        ),
        fix,
    );
}

/// Two shadow-casting suns.
pub fn two_suns(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let mut suns: Vec<&Lamp> = v
        .lamps
        .iter()
        .filter(|l| l.kind == LightKind::Sun && v.light_of(l).shadow && l.free)
        .collect();
    // (the moon rises when the sun is down)
    let e = |l: &Lamp| lum(l.rgb) * l.power * l.now;
    suns.sort_by(|a, b| e(b).total_cmp(&e(a)));
    let Some(first) = suns.first() else { return };
    let bad: Vec<&&Lamp> = suns[1..]
        .iter()
        .filter(|l| e(l) > 0.25 * e(first) && dot(l.dir, first.dir) < 15f32.to_radians().cos())
        .collect();
    if bad.is_empty() || v.points.is_empty() {
        return;
    }
    let deg = dot(bad[0].dir, first.dir)
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees();
    let fix = bad
        .iter()
        .map(|l| format!("light {} hide=on", who(&v.s.objects[l.i])))
        .collect();
    let names = std::iter::once(&v.s.objects[first.i].name)
        .chain(bad.iter().map(|l| &v.s.objects[l.i].name))
        .cloned()
        .collect();
    cx.hit(
        r,
        0.8,
        names,
        format!("shadows {}° apart, one sky has one sun", degs(deg)),
        fix,
    );
}

/// Daylight: the sun brings five to eight times the light of a clear sky. Less, and shadows wash out outdoors and no
/// sun patch reads indoors.
pub fn weak_sun(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    // (the light of a photo steps back for a sun by itself, to a third at least)
    if v.points.is_empty()
        || cx.fired("flat-light")
        || v.s.world.pano.is_some()
        || soft(v)
        || v.sky.is_some_and(|k| k.sun.is_some())
        || v.open < 1e-4
    {
        return;
    }
    let sky = v.world_level.unwrap_or(0.0) / v.open;
    let sun = |l: &Lamp| lum(l.rgb) * l.power / LUX_PER_W_M2 / PI;
    let suns = v
        .lamps
        .iter()
        .filter(|l| l.kind == LightKind::Sun && l.level > 0.0);
    let Some(l) = suns.max_by(|a, b| sun(a).total_cmp(&sun(b))) else {
        return;
    };
    let ratio = sun(l) / sky.max(1e-9);
    // under an overcast HDRI the sky is the light, and a faint sun an accent
    if sky < 0.1 || ratio > 3.5 || (ratio < 0.5 && v.s.world.hdri.is_some()) || keyed(v, l) {
        return;
    }
    let o = &v.s.objects[l.i];
    let up = |x: f32| {
        format!(
            "light {} strength={}",
            who(o),
            n(l.power / l.times / LUX_PER_W_M2 * x)
        )
    };
    // the picture stays about as bright: the sky gives way to a third at most, the sun brings the rest
    let less = (6.0 / ratio).min(3.0);
    let mut fix = vec![format!("world strength={}", n(v.s.world.strength / less))];
    if 6.0 / ratio > less {
        fix.push(up(6.0 / ratio / less));
    }
    let why = format!("sun only {}x the sky, outdoors it is 5 to 8x", n(ratio));
    cx.hit(r, 1.0 - ratio / 7.0, vec![o.name.clone()], why, fix);
}

/// The lamp has to come from where the HDRI, the 360 picture or the photo shows its sun.
pub fn sky_sun(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let Some((d, e)) = v.sky.and_then(|k| k.sun) else {
        return;
    };
    let Some((l, _)) = key(v) else { return };
    let cos = dot(d, l.dir);
    let level = lum(l.rgb) * l.power / LUX_PER_W_M2 / PI;
    let e = e * v.s.world.strength;
    if l.kind != LightKind::Sun
        || !l.free
        || d[2] < 0.05
        || cos > 40f32.to_radians().cos()
        // a second shadow under a third as strong is not noticed (tried on three scenes: no visible gain)
        || e < 0.3 * level
    {
        return;
    }
    let (rx, rz) = aim(d.map(|x| -x));
    let o = &v.s.objects[l.i];
    let why = format!(
        "{}° from the sun in the {}: two shadow directions",
        degs(cos.clamp(-1.0, 1.0).acos().to_degrees()),
        if v.s.world.hdri.is_some() {
            "HDRI"
        } else {
            "picture"
        }
    );
    cx.hit(
        r,
        0.8,
        vec![o.name.clone()],
        why,
        vec![format!("light {} rot={},0,{}", who(o), degs(rx), degs(rz))],
    );
}

/// Real sources have a size: the sun 0.5 degrees, a bulb 3 cm, a softbox more.
pub fn hard(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (Some((l, share)), Some((c, _)), false) = (key(v), v.centre(), unknown(v)) else {
        return;
    };
    let li = v.light_of(l);
    if share < 0.4 || !li.shadow {
        return;
    }
    let d = len(sub(l.pos, c)).max(1e-3);
    let o = &v.s.objects[l.i];
    let (size, fix) = match li.kind {
        LightKind::Sun => (li.angle.to_degrees(), "angle=2".to_string()),
        LightKind::Area => return,
        _ => (
            (2.0 * li.radius / d).to_degrees(),
            format!("radius={}", n(d * 0.035)),
        ),
    };
    if size >= 0.25 {
        return;
    }
    let fix = vec![format!("light {} {fix}", who(o))];
    cx.hit(
        r,
        0.6,
        vec![o.name.clone()],
        format!("source looks {}° wide: razor-sharp shadows", n(size)),
        fix,
    );
}

/// yt_light: warm key against cool fill (or the reverse); one neutral colour everywhere reads as a viewport.
pub fn one_colour(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    if unknown(v) || v.s.world.pictured() || cx.fired("flat-light") || studio(v) {
        return;
    }
    // a colour in keys is a colour
    if v.lamps
        .iter()
        .any(|l| has_track(v, l, kiln_ir::Prop::Color))
    {
        return;
    }
    let world = v.world_level.unwrap_or(0.0);
    let all = mean_lamps(v) + world;
    let chroma = |c: [f32; 3]| {
        let m = c.iter().fold(1e-6f32, |a, x| a.max(*x));
        c.map(|x| x / m)
    };
    let mut parts: Vec<[f32; 3]> = v
        .lamps
        .iter()
        .filter(|l| l.level > 0.05 * all)
        .map(|l| chroma(l.rgb))
        .collect();
    if world > 0.03 * all {
        parts.push(chroma(v.s.world.color));
    }
    let neutral = |c: &[f32; 3]| c.iter().all(|x| *x > 0.93);
    if parts.len() < 2 || !parts.iter().all(neutral) {
        return;
    }
    let Some((l, _)) = key(v) else { return };
    let mut fix = vec![format!("light {} temp=4500", who(&v.s.objects[l.i]))];
    for k in v
        .lamps
        .iter()
        .filter(|k| k.i != l.i && k.level > 0.05 * all)
        .take(4)
    {
        fix.push(format!("light {} temp=7500", who(&v.s.objects[k.i])));
    }
    if world > 0.03 * all {
        let w = lum(v.s.world.color);
        fix.push(format!(
            "world color={},{},{}",
            n(w * 0.75),
            n(w),
            n(w * 1.6)
        ));
    }
    cx.hit(
        r,
        0.8,
        vec![v.s.objects[l.i].name.clone()],
        "all light is neutral white".into(),
        fix,
    );
}

/// Directions a lamp shines to: all around, or the inner part of its cone or face.
fn rays(l: &Lamp) -> Vec<V3> {
    const N: usize = 48;
    let all = (0..N * 4).map(|i| {
        let z = 1.0 - (2.0 * i as f32 + 1.0) / (N * 4) as f32;
        let (r, a) = ((1.0 - z * z).sqrt(), i as f32 * 2.399_963);
        [r * a.cos(), r * a.sin(), z]
    });
    match l.kind {
        LightKind::Point => all.step_by(4).collect(),
        _ => all.filter(|d| dot(*d, l.fwd) > 0.8).collect(),
    }
}

/// Share of `rays` that end within `far` at something dark, and the thing that stops most of them.
fn stopped(v: &View, from: V3, rays: &[V3], far: f32) -> (f32, Option<usize>) {
    let opts = RayOpts {
        opaque_only: true,
        ..Default::default()
    };
    let mut by: Vec<(usize, usize)> = vec![];
    for d in rays {
        let Some((g, _)) = v.geo.ray(from, *d, far, opts) else {
            continue;
        };
        let k = v.geo_ob[g];
        // a bulb or a paper shade shines itself
        let lets = |m: &kiln_ir::Material| {
            glows(m) || m.transmission > 0.0 || m.translucency > 0.0 || m.subsurface > 0.0
        };
        if !v.ob(k).shadow || v.obs[k].mats.iter().any(|&m| lets(&v.s.materials[m])) {
            continue;
        }
        match by.iter_mut().find(|x| x.0 == k) {
            Some(x) => x.1 += 1,
            None => by.push((k, 1)),
        }
    }
    let all: usize = by.iter().map(|x| x.1).sum();
    let top = by.iter().max_by_key(|x| x.1).map(|x| x.0);
    (all as f32 / rays.len().max(1) as f32, top)
}

/// A lamp set into its own pole, housing or ceiling: all it gives stays inside.
pub fn buried(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let Some((c, _)) = v.centre() else { return };
    let (mut fix, mut names, mut inside) = (vec![], vec![], String::new());
    for l in v.lamps.iter().filter(|l| l.kind != LightKind::Sun) {
        let li = v.light_of(l);
        if !li.shadow && !v.traced_light() {
            continue;
        }
        let (dirs, far) = (rays(l), 0.1 * len(sub(l.pos, c)));
        let (share, Some(k)) = stopped(v, l.pos, &dirs, far) else {
            continue;
        };
        if share < 0.95 {
            continue;
        }
        let bb = v.obs[k].bb;
        let gap = li.radius.max(0.02) + 0.02;
        // out through each side of the thing: the way that frees the most light, then the shortest. Beside a pole half the
        // ground stays dark, so up and down go first
        let out = (0..6).map(|i| {
            let (a, up) = (i / 2, i % 2 == 1);
            let mut p = l.pos;
            p[a] = if up { bb.max[a] + gap } else { bb.min[a] - gap };
            let shut = (stopped(v, p, &dirs, far).0 * 10.0).round() as i32;
            (shut, (p[a] - l.pos[a]).abs(), p, if a < 2 { 2 } else { 0 })
        });
        let out = out.filter(|x| x.0 <= 6 && x.1 <= far);
        let out = out.min_by(|a, b| (a.0 + a.3).cmp(&(b.0 + b.3)).then(a.1.total_cmp(&b.1)));
        let name = v.s.objects[l.i].name.clone();
        if inside.is_empty() {
            inside = v.ob(k).name.clone();
        }
        // a lamp under a parent or with keys stays, and so does one with no way out: the thing lets its light through
        let line = match out.filter(|_| l.free) {
            Some((_, _, p, _)) => format!("light {} pos={}", q(&name), n3(p)),
            None => format!("obj {} shadow=off", who(v.ob(k))),
        };
        if !fix.contains(&line) {
            fix.push(line);
        }
        names.push(name);
        if names.len() == 16 {
            break;
        }
    }
    if names.is_empty() {
        return;
    }
    let why = match names.len() {
        1 => format!("stands inside {inside}: its light does not get out"),
        x => format!("{x} lamps stand inside things ({inside}): their light does not get out"),
    };
    cx.hit(r, 0.8, names, why, fix);
}

/// A lit lamp has to light what is next to it. Path tracing does that by itself; the other modes need a light.
pub fn dead_lamp(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    if v.traced_light() {
        return;
    }
    let mut fix = vec![];
    let mut names = vec![];
    let mut seen = 0.0;
    for (k, o) in v.obs.iter().enumerate() {
        let Some(m) = o
            .mats
            .iter()
            .map(|&m| &v.s.materials[m])
            .find(|m| glows(m) && !m.unlit && !has(m, TexSlot::Emit))
        else {
            continue;
        };
        let ob = v.ob(k);
        let size = v.size(k);
        let bright = lum(m.emit) * m.emit_strength;
        if o.seen < 0.002 || o.moves || bright < 1.5 || size > 3.0 || size < 0.005 || v.is_set(k) {
            continue;
        }
        let c = o.bb.center();
        let near = v
            .lamps
            .iter()
            .any(|l| l.kind != LightKind::Sun && len(sub(l.pos, c)) < size * 1.5 + 0.3)
            || v.s.objects.iter().enumerate().any(|(i, x)| {
                matches!(&x.kind, ObjKind::Light(l) if l.kind != LightKind::Sun)
                    && len(sub(crate::view::at(&v.world[i]), c)) < size * 1.5 + 0.3
            });
        // something close enough to be lit
        let lit = v.obs.iter().enumerate().any(|(j, b)| {
            j != k
                && (0..3).all(|a| {
                    b.bb.min[a] < o.bb.max[a] + size * 2.0 && b.bb.max[a] > o.bb.min[a] - size * 2.0
                })
        });
        if near || !lit {
            continue;
        }
        let s = o.bb.size();
        let area = 2.0 * (s[0] * s[1] + s[1] * s[2] + s[0] * s[2]);
        let top = m.emit.iter().fold(1e-6f32, |a, x| a.max(*x));
        let col = m.emit.map(|x| n(x / top)).join(",");
        let p = (PI * area * top * m.emit_strength).min(2000.0);
        fix.push(format!(
            "light {} point power={} color={col} radius={} pos={}",
            q(&free_name(v, &format!("{}Light", ob.name))),
            n(p),
            n(size * 0.4),
            n3(c)
        ));
        if ob.shadow {
            fix.push(format!("obj {} shadow=off", who(ob)));
        }
        names.push(ob.name.clone());
        seen += o.seen;
        if names.len() == 8 {
            break;
        }
    }
    if !names.is_empty() {
        cx.hit(
            r,
            0.4 + seen * 4.0,
            names,
            "glows but lights nothing around it".into(),
            fix,
        );
    }
}

//! The look library: one runnable scene per look in `looks/`, each with a card (words to find it, KEEP, CHANGE, CHECK,
//! RISK, WITHOUT) and a technique that [`use_look`] puts onto somebody else's objects. The look's own subject never
//! travels: only its light, world, render settings, helper materials and the recipe for surfaces.
//!
//! File format: an ordinary `.kiln` scene. `# key: value` comment lines at the top are the card; everything after the
//! line `# technique` travels. `# on <role>: <line>` is a line per material or object of the target scene: `@` is its
//! name, `{f:1.3}` a frequency and `{s:0.01}` a length measured in the look's own scene (both rescaled to the target),
//! `{right}` `{up}` `{light}` are directions seen from the target's camera, `{rise:62}` `{fall:62}` its diagonals times a
//! frequency, and `{colour}` is the material's own colour.
use crate::rules::{glows, n, n3, q, says, shader};
use crate::view::{add, len, unit, View};
use kiln_ir::{LightKind, Material, ObjKind, Prim, Scene};
use kiln_oracle::bvh::{dot, sub, V3};
use kiln_oracle::geo::{xdir, xform};
use kiln_oracle::{Anim, MeshCache, RayOpts};
use std::collections::HashMap;
use std::sync::LazyLock;

/// One look.
#[derive(Debug, Default)]
pub struct Look {
    pub name: &'static str,
    /// What it looks like, in one line.
    pub title: &'static str,
    /// Words that find it.
    pub find: &'static str,
    pub keep: &'static str,
    pub change: &'static str,
    pub check: &'static str,
    pub risk: &'static str,
    /// Lines that switch the main effect off in the look's own scene (the control picture).
    pub without: Vec<String>,
    /// Hide the target's own lamps? If not (`lamps: keep`, signs and street lamps at night), only its suns go.
    pub hide_lamps: bool,
    /// It is night: daylight goes (suns, large area lamps), the scene's own small lamps stay.
    pub night: bool,
    /// `(role, line)` templates.
    pub on: Vec<(&'static str, &'static str)>,
    /// Lines that travel.
    pub technique: Vec<&'static str>,
    /// The whole runnable scene.
    pub scene: &'static str,
}

macro_rules! looks {
    ($($n:literal),*) => { &[$(($n, include_str!(concat!("../../../looks/", $n, ".kiln")))),*] };
}
const FILES: &[(&str, &str)] = looks![
    "studio-metal",
    "glass-table",
    "neon-night",
    "golden-hour",
    "misty-morning",
    "clay",
    "paper-cut",
    "toon",
    "halftone",
    "blueprint",
    "shadow-picture",
    "cosy-interior"
];

/// Every look, in library order.
pub static LOOKS: LazyLock<Vec<Look>> =
    LazyLock::new(|| FILES.iter().map(|(n, t)| parse(n, t)).collect());

fn parse(name: &'static str, scene: &'static str) -> Look {
    let mut l = Look {
        name,
        scene,
        hide_lamps: true,
        ..Default::default()
    };
    let mut tech = false;
    for line in scene.lines() {
        if line.trim() == "# technique" {
            tech = true;
        } else if let Some(c) = line.strip_prefix("# ") {
            let (k, v) = c.split_once(": ").unwrap_or((c, ""));
            match k {
                "find" => l.find = v,
                "keep" => l.keep = v,
                "change" => l.change = v,
                "check" => l.check = v,
                "risk" => l.risk = v,
                "without" => l.without = v.split("; ").map(str::to_string).collect(),
                "lamps" => {
                    l.hide_lamps = v != "keep" && v != "night";
                    l.night = v == "night";
                }
                _ if k.starts_with("look ") => l.title = v,
                _ => {
                    if let Some(r) = k.strip_prefix("on ") {
                        l.on.push((r, v));
                    }
                }
            }
        } else if tech && !line.trim().is_empty() {
            l.technique.push(line);
        }
    }
    l
}

/// A look by name.
///
/// ```
/// assert_eq!(kiln_check::looks::get("clay").unwrap().name, "clay");
/// assert!(kiln_check::looks::get("nope").is_err());
/// ```
pub fn get(name: &str) -> Result<&'static Look, String> {
    LOOKS.iter().find(|l| l.name == name.trim()).ok_or_else(|| {
        let near: Vec<&str> = find(name).iter().map(|l| l.name).collect();
        format!("no look '{name}'; nearest: {}", near.join(", "))
    })
}

/// The three looks that fit `words` best, best first.
///
/// ```
/// assert_eq!(kiln_check::looks::find("rainy city street with signs")[0].name, "neon-night");
/// assert_eq!(kiln_check::looks::find("comic print poster")[0].name, "halftone");
/// ```
pub fn find(words: &str) -> Vec<&'static Look> {
    let split = |t: &str| -> Vec<String> {
        t.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 2)
            .map(str::to_string)
            .collect()
    };
    let ask = split(words);
    let hit = |w: &str, t: &str| -> usize {
        split(t)
            .iter()
            .map(|x| {
                let same = x.chars().zip(w.chars()).take_while(|(a, b)| a == b).count();
                let short = x.len().min(w.len());
                if x == w {
                    6
                } else if same == short && short >= 4 || same >= 5 {
                    4
                } else {
                    0
                }
            })
            .max()
            .unwrap_or(0)
    };
    let mut all: Vec<(usize, usize)> = LOOKS
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let score = ask
                .iter()
                .map(|w| 2 * hit(w, l.name) + 2 * hit(w, l.find) + hit(w, l.title))
                .sum::<usize>();
            (score, i)
        })
        .collect();
    all.sort_by_key(|x| (std::cmp::Reverse(x.0), x.1));
    all.into_iter().take(3).map(|x| &LOOKS[x.1]).collect()
}

/// The answer to a search: three looks, one line each (at most 120 tokens).
///
/// ```
/// let t = kiln_check::looks::find_text("perfume bottle advert");
/// assert!(t.contains("studio-metal") && kiln_check::tokens(&t) <= 120, "{t}");
/// ```
pub fn find_text(words: &str) -> String {
    let mut t = String::from(
        "looks (edit `add look=<name>` puts one on your scene; sel=<name> shows its card)",
    );
    for l in find(words) {
        t += &format!("\n{}: {}", l.name, l.title);
    }
    t
}

/// What to keep, what to change, what to check: read it before using the look.
///
/// ```
/// let t = kiln_check::looks::card("toon").unwrap();
/// assert!(t.contains("\nCHECK f1: ") && t.contains("\nRISK "));
/// ```
pub fn card(name: &str) -> Result<String, String> {
    let l = get(name)?;
    Ok(format!(
        "{}: {}\nKEEP {}\nCHANGE {}\nCHECK {}\nRISK {}\nWITHOUT {}",
        l.name,
        l.title,
        l.keep,
        l.change,
        l.check,
        l.risk,
        l.without.first().map(String::as_str).unwrap_or("")
    ))
}

/// Middle, radius and camera of a scene's subject.
struct Stage {
    c: V3,
    r: f32,
    /// Azimuth of the camera seen from the subject.
    az: f32,
    right: V3,
    up: V3,
    /// From the subject to the camera.
    back: V3,
}

fn stage(v: &View) -> Option<Stage> {
    let cam = v.cam.as_ref()?;
    let (c, r) = v.centre()?;
    let d = sub(cam.pos(), c);
    Some(Stage {
        c,
        r: r.max(1e-3),
        az: d[1].atan2(d[0]),
        right: unit(xdir(&cam.m, [1.0, 0.0, 0.0])),
        up: unit(xdir(&cam.m, [0.0, 1.0, 0.0])),
        back: unit(if cam.ortho {
            xdir(&cam.m, [0.0, 0.0, 1.0])
        } else {
            d
        }),
    })
}

/// `rgb(…)` as the surface programs write a vector.
fn vec3(v: V3) -> String {
    format!(
        "rgb({})",
        v.map(|x| kiln_lang::edit::short((x as f64 * 1e3).round() / 1e3))
            .join(",")
    )
}

/// Most lines per material or object a look writes.
const EACH: usize = 48;

/// The edit lines that put look `name` onto scene `s`: its light, world and render settings fitted to the subject's
/// place, size and camera, and its surface recipe on the scene's own materials. Objects are not moved, added or
/// replaced; the scene's own lamps are hidden when the look brings the light.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmat m base=0.2,0.4,0.6\nmesh f plane size=20\nmesh b cube size=2\nobj Floor mesh=f mat=m\nobj Box mesh=b mat=m pos=0,0,1\nlight Old sun strength=3\ncam C pos=0,-12,4 rot=74,0,0\n").unwrap();
/// let mut cache = kiln_oracle::MeshCache::new(".");
/// let l = kiln_check::looks::use_look("clay", &s, &mut cache, None).unwrap();
/// assert!(l.iter().any(|x| x.starts_with("light LookWindow area power=")) && l.contains(&"light Old hide=on".to_string()));
/// let t = kiln_check::apply(&s, &l).unwrap();
/// assert_eq!(t.objects.len(), s.objects.len() + 1);
/// ```
pub fn use_look(
    name: &str,
    s: &Scene,
    cache: &mut MeshCache,
    frame: Option<i32>,
) -> Result<Vec<String>, String> {
    let look = get(name)?;
    let own = kiln_lang::parse(look.scene).map_err(|e| format!("{name}: {e:?}"))?;
    let mut boxes = HashMap::new();
    let still = Anim::default();
    let mut oc = MeshCache::new(".");
    let ov = View::build(&own, &still, &mut oc, &mut boxes, None, own.timeline.start);
    let from = stage(&ov).ok_or("look without a camera")?;
    let anim = Anim::load(s, &mut cache.assets);
    let mut tb = HashMap::new();
    let v = View::build(
        s,
        &anim,
        cache,
        &mut tb,
        None,
        frame.unwrap_or(s.timeline.start),
    );
    let to = stage(&v).ok_or("a look needs a camera that sees something: add a cam first")?;
    let k = to.r / from.r;
    let turn = to.az - from.az;
    let mut out = vec![];
    if let Some(st) = own.extras.get(crate::STYLE_KEY).and_then(|x| x.as_str()) {
        out.push(format!("extra {} \"{st}\"", crate::STYLE_KEY));
    }
    // a room: the walls stop lamps and sun that stand outside
    let indoors = v.open < 0.25;
    let mut own_lamp = false;
    for o in &s.objects {
        let ObjKind::Light(li) = &o.kind else {
            continue;
        };
        let sun = li.kind == LightKind::Sun;
        let day = sun || li.kind == LightKind::Area && li.size[0].max(li.size[1]) > 0.4 * to.r;
        let theirs = o.visible && !o.name.starts_with("Look");
        if look.night && !day {
            own_lamp |= theirs;
            continue;
        }
        if theirs && !o.name.is_empty() && (look.hide_lamps || look.night || sun) {
            out.push(format!("light {} hide=on", q(&o.name)));
        }
    }
    if own_lamp {
        // at night they are the main light, by day they were decoration
        let small = |l: &&crate::view::Lamp| {
            l.kind != LightKind::Sun
                && !out.contains(&format!("light {} hide=on", q(&s.objects[l.i].name)))
        };
        let free = |l: &&crate::view::Lamp| small(l) && !s.objects[l.i].name.starts_with("Look");
        let sum: f32 = v.lamps.iter().filter(small).map(|l| l.level).sum();
        let f = (0.3 / sum.max(1e-6)).clamp(1.0, 5.0);
        let mut up = vec![];
        for l in v.lamps.iter().filter(free) {
            // a closed shade that nothing shines through: cloth lets the light out
            let shade = v.obs.iter().enumerate().find(|(k, o)| {
                says(&v.ob(*k).name, &["shade", "lampshade"])
                    && (0..3).all(|a| o.bb.min[a] <= l.pos[a] && l.pos[a] <= o.bb.max[a])
            });
            let cloth: Vec<&Material> = shade
                .iter()
                .flat_map(|(_, o)| o.mats.iter().map(|&m| &s.materials[m]))
                .filter(|m| m.translucency == 0.0 && m.transmission < 0.1)
                .collect();
            let f = if cloth.is_empty() { f } else { 1.5 };
            for m in cloth {
                let line = format!("mat {} translucency=0.6", q(&m.name));
                if !up.contains(&line) {
                    up.push(line);
                }
            }
            if f > 1.2 {
                let (name, p) = (q(&s.objects[l.i].name), v.light_of(l).power);
                up.push(format!("light {name} power={}", n(p * f)));
            }
        }
        out.extend(up);
    }
    for l in &look.technique {
        let words = kiln_lang::edit::tokens(l);
        match words.first().map(|w| w.text.as_str()) {
            Some("light") => {
                let name = words.get(1).map(|w| w.text.clone()).unwrap_or_default();
                let i = own
                    .objects
                    .iter()
                    .position(|o| o.name == name)
                    .ok_or("look: unknown lamp")?;
                // a room with lamps of its own is lit by them, not by one the picture does not show
                if own_lamp
                    && look.night
                    && !matches!(&own.objects[i].kind, ObjKind::Light(l) if l.kind == LightKind::Area)
                {
                    continue;
                }
                let line = lamp(l, &own, i, &from, &to, k, turn);
                out.push(if indoors {
                    inside(&v, &to, &line, name.as_str())?
                } else {
                    line
                });
            }
            Some("world") => out.push(world(l, &own, s, k, indoors)),
            // open air is drawn as fog by `fast`; a room needs its walls to keep the sky out
            _ if indoors && own.world.fog.is_some() => {
                out.push(l.replace("mode=fast", "mode=pt"));
            }
            _ => out.push(l.to_string()),
        }
    }
    let light = unit(add(
        add(to.back.map(|x| x * 0.6), to.right, -0.55),
        to.up,
        0.58,
    ));
    let fill = |t: &str, name: &str, m: Option<&Material>| -> String {
        let mut o = t
            .replace('@', &q(name))
            .replace("{right}", &vec3(to.right))
            .replace("{up}", &vec3(to.up));
        o = o.replace("{light}", &vec3(light));
        if let Some(m) = m {
            let c = if glows(m) {
                m.emit
            } else {
                [m.base[0], m.base[1], m.base[2]]
            };
            o = o.replace("{colour}", &vec3(c));
        }
        // the two diagonals of the picture, times a frequency (one constant: programs hold 64 steps)
        for (tag, sign) in [("{rise:", 1.0), ("{fall:", -1.0)] {
            while let Some(a) = o.find(tag) {
                let b = a + o[a..].find('}').unwrap_or(0);
                let x: f32 = o[a + tag.len()..b].parse().unwrap_or(1.0);
                o.replace_range(a..=b, &vec3(add(to.right, to.up, sign).map(|d| d * x / k)));
            }
        }
        for (tag, f) in [("{f:", 1.0 / k), ("{s:", k)] {
            while let Some(a) = o.find(tag) {
                let b = a + o[a..].find('}').unwrap_or(0);
                let x: f32 = o[a + 3..b].parse().unwrap_or(1.0);
                o.replace_range(a..=b, &n(x * f));
            }
        }
        o
    };
    // the look's own helpers never get the recipe twice
    let helper = |n: &str| n.starts_with("Look") || n.is_empty();
    let uses = v.mat_use();
    let sub_obs = v
        .subject
        .as_ref()
        .map(|s| s.obs.clone())
        .unwrap_or_default();
    for (role, t) in &look.on {
        if *role == "part" {
            out.extend(parts(&v, &to, k));
            continue;
        }
        if *role == "solid" {
            let mut obs: Vec<usize> = (0..v.obs.len())
                .filter(|&i| v.obs[i].rect.is_some() && !v.is_set(i) && !helper(&v.ob(i).name))
                .filter(|&i| !v.ob(i).tags.iter().any(|t| t == "geo"))
                .collect();
            obs.sort_by(|a, b| v.obs[*b].seen.total_cmp(&v.obs[*a].seen).then(a.cmp(b)));
            out.extend(obs.iter().take(EACH).map(|&i| fill(t, &v.ob(i).name, None)));
            continue;
        }
        let takes = |i: usize| -> bool {
            let m = &s.materials[i];
            if helper(&m.name) || (glows(m) && *role != "set") {
                return false;
            }
            let (seen, obs) = &uses[i];
            let floor = |&k: &usize| {
                let z = v.obs[k].bb.size();
                v.is_set(k) && z[2] < 0.2 * z[0].max(z[1])
            };
            match *role {
                "all" => obs.iter().any(|&k| v.obs[k].rect.is_some()),
                "subject" => obs.iter().any(|k| sub_obs.contains(k)),
                "set" => *seen > 0.0 && obs.iter().any(|&k| v.is_set(k)),
                "ground" => *seen > 0.0 && obs.iter().any(floor),
                _ => false,
            }
        };
        for i in (0..s.materials.len()).filter(|&i| takes(i)).take(EACH) {
            let m = &s.materials[i];
            out.push(keep_extras(&fill(t, &m.name, Some(m)), m));
        }
    }
    Ok(out)
}

/// A template's `x={…}` replaces the surface program only, not the material's other extras.
fn keep_extras(line: &str, m: &Material) -> String {
    let Some((head, x)) = line.split_once(" x=") else {
        return line.to_string();
    };
    let Ok(serde_json::Value::Object(new)) = serde_json::from_str(x) else {
        return line.to_string();
    };
    let mut all: serde_json::Map<String, serde_json::Value> = m
        .extras
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if new.is_empty() && shader(m).is_some() {
        all.remove("jolteon_shader");
    }
    all.extend(new);
    format!("{head} x={}", serde_json::Value::Object(all))
}

/// A lamp of the look, at the same place around the target's subject.
fn lamp(line: &str, own: &Scene, i: usize, from: &Stage, to: &Stage, k: f32, turn: f32) -> String {
    let o = &own.objects[i];
    let ObjKind::Light(l) = &o.kind else {
        return line.to_string();
    };
    let deg = |x: f32| kiln_lang::edit::short((x.to_degrees() as f64 * 10.0).round() / 10.0);
    let mut rz = o.xf.rot[2] + turn;
    rz = (rz + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    let d = sub(o.xf.pos, from.c);
    let (s, c) = turn.sin_cos();
    let p = add(to.c, [c * d[0] - s * d[1], s * d[0] + c * d[1], d[2]], k);
    let mut out = vec![];
    for t in kiln_lang::edit::tokens(line) {
        out.push(match kiln_lang::edit::split_kv(&t.text) {
            Some(("power", _)) => format!("power={}", n(l.power * k * k)),
            Some(("size", v)) => {
                format!(
                    "size={}",
                    v.split(',')
                        .map(|x| n(x.parse::<f32>().unwrap_or(1.0) * k))
                        .collect::<Vec<_>>()
                        .join(",")
                )
            }
            Some(("radius", _)) => format!("radius={}", n(l.radius * k)),
            Some(("pos", _)) => format!("pos={}", n3(p)),
            Some(("rot", _)) => {
                format!("rot={},{},{}", deg(o.xf.rot[0]), deg(o.xf.rot[1]), deg(rz))
            }
            _ => t.text,
        });
    }
    out.join(" ")
}

/// A lamp line for a room: a lamp behind a wall comes in front of it (weaker and smaller, so that the light stays the
/// same), a sun turns to where a window lets it in.
fn inside(v: &View, to: &Stage, line: &str, name: &str) -> Result<String, String> {
    let words = kiln_lang::edit::tokens(line);
    let nums = |key: &str| -> Option<Vec<f32>> {
        words
            .iter()
            .find_map(|t| match kiln_lang::edit::split_kv(&t.text) {
                Some((k, v)) if k == key => {
                    Some(v.split(',').filter_map(|x| x.parse().ok()).collect())
                }
                _ => None,
            })
    };
    let with = |new: &[(&str, String)]| -> String {
        let w: Vec<String> = words
            .iter()
            .map(|t| match kiln_lang::edit::split_kv(&t.text) {
                Some((k, _)) => match new.iter().find(|x| x.0 == k) {
                    Some((_, v)) => format!("{k}={v}"),
                    None => t.text.clone(),
                },
                None => t.text.clone(),
            })
            .collect();
        w.join(" ")
    };
    let opaque = RayOpts {
        opaque_only: true,
        ..Default::default()
    };
    if let Some(p) = nums("pos").filter(|p| p.len() == 3) {
        let d = sub([p[0], p[1], p[2]], to.c);
        let far = len(d);
        // the first wall on the way out; furniture is let through
        let (mut from, mut gone) = (to.c, 0.0);
        let u = unit(d);
        let wall = (0..24).find_map(|_| {
            let (i, t) = v.geo.ray(from, u, far - gone, opaque)?;
            gone += t + 1e-3;
            from = add(to.c, u, gone);
            let k = v.geo_ob[i];
            (v.is_set(k) || v.size(k) > 2.2 && v.obs[k].flat).then_some(gone)
        });
        let Some(t) = wall else {
            return Ok(line.to_string());
        };
        let f = 0.88 * t / far;
        let mut new = vec![("pos", n3(add(to.c, d, f)))];
        for (key, e) in [("power", 2), ("size", 1), ("radius", 1)] {
            if let Some(x) = nums(key) {
                let x: Vec<String> = x.iter().map(|x| n(x * f.powi(e))).collect();
                new.push((key, x.join(",")));
            }
        }
        return Ok(with(&new));
    }
    let Some(rot) = nums("rot").filter(|r| r.len() == 3) else {
        return Ok(line.to_string());
    };
    let pts = v.hits();
    let step = (pts.len() / 400).max(1);
    let reach = |rx: f32, rz: f32| -> f32 {
        let (rx, rz) = (rx.to_radians(), rz.to_radians());
        // towards the sun
        let d = [rx.sin() * rz.sin(), -rx.sin() * rz.cos(), rx.cos()];
        let k = pts.iter().step_by(step);
        let all = k.len().max(1) as f32;
        k.filter(|(_, p, m)| {
            dot(*m, d) > 0.05 && v.geo.ray(add(*p, *m, 3e-3), d, 1e4, opaque).is_none()
        })
        .count() as f32
            / all
    };
    if reach(rot[0], rot[2]) > 0.02 {
        return Ok(line.to_string());
    }
    let mut best = (0.0, rot[0], rot[2]);
    for rx in [rot[0], 70.0, 58.0] {
        for i in 0..24 {
            let rz = -180.0 + 15.0 * i as f32;
            // low light is the look: a higher sun has to bring clearly more
            let r = reach(rx, rz) * if rx == rot[0] { 1.5 } else { 1.0 };
            if r > best.0 {
                best = (r, rx, rz);
            }
        }
    }
    if best.0 < 0.01 {
        return Err(format!(
            "{name}: its light comes from outside and no window lets a sun in; indoors try cosy-interior"
        ));
    }
    let r = [best.1, 0.0, best.2].map(n).join(",");
    Ok(with(&[("rot", r)]))
}

/// The look's world; fog thins with the size of the place, an HDRI or a real sky makes way (a photo is the place itself).
fn world(line: &str, own: &Scene, s: &Scene, k: f32, indoors: bool) -> String {
    let mut out: Vec<String> = vec![];
    for t in kiln_lang::edit::tokens(line) {
        out.push(match kiln_lang::edit::split_kv(&t.text) {
            Some(("fog" | "fog_color", _)) if indoors => continue,
            Some(("fog", _)) => format!(
                "fog={}",
                n(own.world.fog.as_ref().map(|f| f.density).unwrap_or(0.0) / k)
            ),
            _ => t.text,
        });
    }
    if (own.world.fog.is_none() || indoors) && s.world.fog.is_some() {
        out.push("fog=0".into());
    }
    if s.world.hdri.is_some() {
        out.push("hdri=\"\"".into());
    }
    if s.world.sky.is_some() {
        out.push("sky=false".into());
    }
    out.join(" ")
}

/// Line drawing: every part gets a material of its own whose surface program draws its edges, one width everywhere.
/// Boxes and round prisms get all their edges, other shapes their outline.
fn parts(v: &View, to: &Stage, k: f32) -> Vec<String> {
    let w = (0.011 * k).max(1e-4);
    let mut out = vec![];
    let mut obs: Vec<usize> = (0..v.obs.len())
        .filter(|&i| {
            v.obs[i].rect.is_some() && !v.is_set(i) && !v.ob(i).name.is_empty() && !v.obs[i].skinned
        })
        .filter(|&i| !v.ob(i).tags.iter().any(|t| t == "geo"))
        .collect();
    obs.sort_by(|a, b| v.obs[*b].seen.total_cmp(&v.obs[*a].seen).then(a.cmp(b)));
    for i in obs.into_iter().take(EACH) {
        let name = format!("Look{}", v.ob(i).name);
        let prog = edges(v, i, to, w);
        out.push(format!(
            "mat {} base=0,0,0 rough=1 metal=0 clearcoat=0 emit=0.014,0.07,0.24 emit_strength=1 x={}",
            q(&name),
            serde_json::json!({ "jolteon_shader": prog })
        ));
        out.push(format!("obj {} mat={}", q(&v.ob(i).name), q(&name)));
    }
    out
}

/// Surface program that turns `emission` to line white within `w` of an edge of object `i`.
fn edges(v: &View, i: usize, to: &Stage, w: f32) -> String {
    let m = &v.obs[i].m;
    let axis = |a: V3| {
        let x = xdir(m, a);
        let l = len(x);
        // abs() follows, so the sign that needs fewer minus signs is as good
        let u = unit(x);
        let neg = u.iter().filter(|x| **x < -5e-4).count();
        (if neg > 1 { u.map(|x| -x) } else { u }, l)
    };
    let (ax, lx) = axis([1.0, 0.0, 0.0]);
    let (ay, ly) = axis([0.0, 1.0, 0.0]);
    let (az, lz) = axis([0.0, 0.0, 1.0]);
    let c = xform(m, [0.0; 3]);
    let still = !v.obs[i].moves;
    // `d` is the distance to the nearest edge
    let paint = format!(
        "emission=mix(emission,rgb(0.75,0.88,1),min(max(({}-d)*{},0),1))",
        n(w),
        n(2.0 / w)
    );
    let rim = |r: f32| {
        // on a round side the outline is where the surface turns away: the same width for any radius
        let t = (2.0 * w / r.max(1e-6)).min(0.8).sqrt();
        format!("abs(dot(normal,{}))*{}", vec3(to.back), n(w / t))
    };
    match v.prim(i) {
        Some(Prim::Cube { size }) if still => {
            let h = [lx, ly, lz].map(|l| l * size / 2.0);
            format!(
                "p=pos-{};q={}-abs(rgb(dot(p,{}),dot(p,{}),dot(p,{})));a=x(q);b=y(q);d=max(min(a,b),min(max(a,b),z(q)));{paint}",
                vec3(c),
                vec3(h),
                vec3(ax),
                vec3(ay),
                vec3(az)
            )
        }
        Some(Prim::Cylinder { r, depth, .. }) if still => {
            let (r, h) = (r * (lx + ly) / 2.0, depth * lz / 2.0);
            format!(
                "p=pos-{};u={};t=dot(p,u);d=max({}-abs(t),{}-length(p-u*t));d=min(d,{});{paint}",
                vec3(c),
                vec3(az),
                n(h),
                n(r),
                rim(r)
            )
        }
        Some(Prim::Torus { minor, .. }) => format!("d={};{paint}", rim(minor * (lx + ly) / 2.0)),
        _ => format!("d={};{paint}", rim(v.size(i) / 2.0)),
    }
}

/// Lines of `without` that fit a scene the look was put on (its lamps and settings, not the look's own subject).
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nlight LookLamp area\n").unwrap();
/// assert_eq!(kiln_check::looks::without("paper-cut", &s).unwrap(), ["world color=0.9,0.85,0.8 strength=1", "light LookLamp power=0"]);
/// ```
pub fn without(name: &str, s: &Scene) -> Result<Vec<String>, String> {
    let l = get(name)?;
    let here = |line: &&String| {
        let t = kiln_lang::edit::tokens(line);
        let w = |i: usize| t.get(i).map(|x| x.text.as_str()).unwrap_or("");
        match w(0) {
            "light" | "obj" => s.objects.iter().any(|o| o.name == w(1)),
            "mat" => s.materials.iter().any(|m| m.name == w(1)),
            _ => true,
        }
    };
    Ok(l.without.iter().filter(here).cloned().collect())
}

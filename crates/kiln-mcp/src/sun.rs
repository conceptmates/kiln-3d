//! `world time=golden`, `world place=38.72,-9.14 date=2027-03-21 time=17:40+0`, `world sun=3,250`: a real sun and its sky.
//!
//! One line becomes two plain ones: `light Sun sky=true rot=` ([`kiln_ir::sun`] says where it stands) and `world sky=true`, whose
//! sky goes by that lamp ([`kiln_io::sky`]). The request stays in `world x=`, so `world time=blue` alone works later.
use crate::out::ToolError;
use crate::text::{self, quote, short};
use kiln_ir::sun::{at, date, day, noon, passes, seen, RISE};
use kiln_ir::{Light, LightKind, ObjKind, Object, Prop, Scene};

const USAGE: &str = "world time=golden (dawn sunrise noon sunset blue dusk), world place=38.72,-9.14 date=2027-03-21 time=17:40+0, or world sun=3,250";
const PLACE: &str = "place=latitude,longitude, e.g. place=38.72,-9.14";
const DAY: f64 = 86400.0;
/// Between daylight and the 20 000 K and more of the sky after sunset: white is white again, the evening stays blue.
const BALANCE: &str = "comp Balance color_balance mode=whitepoint in_temp=9000";

/// `help sel=light`.
pub const HELP: &str = "A real sun with its sky, in an edit: `world time=golden` (dawn, sunrise, noon, sunset, blue, dusk), for a place on Earth `world place=38.72,-9.14 date=2027-03-21 time=golden` (or a clock with its distance to UTC: time=17:40+1), or height and direction `world sun=3,250` (0 = +Y = north, 90 = +X = east). \
It writes light Sun and world sky=true, which go together: `light Sun rot=` moves both, its strength= is a factor. Clouds: `world clouds=broken`";

/// Names of moments: the sun's height, and whether before noon.
const TIMES: [(&str, f64, bool); 6] = [
    ("dawn", -9.0, true),
    ("sunrise", RISE, true),
    ("golden", 3.0, false),
    ("sunset", RISE, false),
    ("blue", -5.0, false),
    ("dusk", -9.0, false),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Time {
    /// A place in [`TIMES`].
    Named(usize),
    Noon,
    /// Seconds of the local day, and the clock's distance to UTC.
    Clock(f64, f64),
}

/// What one `world` line asks for; joined with what was asked before.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    sun: Option<(f64, f64)>,
    time: Option<(Time, String)>,
    place: Option<(f64, f64)>,
    day: Option<i64>,
}

fn bad(m: impl Into<String>, hint: impl Into<String>) -> ToolError {
    ToolError::new("E_EDIT", m, hint)
}

fn pair(v: &str) -> Option<(f64, f64)> {
    let (a, b) = v.split_once(',')?;
    let n = |x: &str| x.trim().parse::<f64>().ok().filter(|x| x.is_finite());
    Some((n(a)?, n(b)?))
}

/// `17:40` in seconds.
fn clock(v: &str) -> Option<f64> {
    let (h, m) = v.split_once(':')?;
    let n = |x: &str, end: u32| x.parse::<u32>().ok().filter(|n| *n < end && x.len() <= 2 && !x.starts_with('+'));
    Some(f64::from(n(h, 24)? * 60 + n(m, 60)?) * 60.0)
}

fn time(v: &str) -> Result<Time, ToolError> {
    if v == "noon" {
        return Ok(Time::Noon);
    }
    if let Some(i) = TIMES.iter().position(|t| t.0 == v) {
        return Ok(Time::Named(i));
    }
    if !v.contains(':') {
        return Err(bad(format!("time={v}: no such moment"), "dawn sunrise noon golden sunset blue dusk, or a clock with its distance to UTC: time=17:40+1"));
    }
    let cut = v.find(['+', '-']).unwrap_or(v.len());
    let t = clock(&v[..cut]).ok_or_else(|| bad(format!("time={v}: no such clock time"), "time=17:40+1"))?;
    if cut == v.len() {
        return Err(bad(format!("time={v}: whose clock?"), format!("add the clock's distance to UTC that day, summer time included: time={v}+1")));
    }
    let (sign, z) = (if v[cut..].starts_with('-') { -1.0 } else { 1.0 }, &v[cut + 1..]);
    let z = clock(z).or_else(|| z.parse::<u32>().ok().map(|h| f64::from(h) * 3600.0)).filter(|z| *z <= 14.0 * 3600.0);
    let z = z.ok_or_else(|| bad(format!("time={v}: a clock is at most 14 hours from UTC"), "time=17:40+1, -3:30 or +5:45"))?;
    Ok(Time::Clock(t, sign * z))
}

impl Ask {
    fn take(&mut self, k: &str, v: &str) -> Result<(), ToolError> {
        match k {
            "sun" => {
                let (h, d) = pair(v).or_else(|| Some((v.trim().parse().ok()?, 270.0))).ok_or_else(|| bad(format!("sun={v}: not a height"), "sun=<height>,<direction> in degrees, e.g. sun=3,250"))?;
                if h < -12.0 {
                    return Err(night(h));
                }
                if h > 90.0 || !d.is_finite() {
                    return Err(bad(format!("sun={v}: the height goes from -12 to 90"), "sun=<height>,<direction>, e.g. sun=3,250"));
                }
                self.sun = Some((h, d.rem_euclid(360.0)));
            }
            "time" => {
                let v = v.to_ascii_lowercase();
                self.time = Some((time(&v)?, v));
            }
            "place" => {
                let p = pair(v).filter(|p| p.0.abs() <= 90.0 && p.1.abs() <= 180.0);
                self.place = Some(p.ok_or_else(|| bad(format!("place={v}: not a latitude (to ±90) and a longitude (to ±180)"), PLACE))?);
            }
            _ => {
                let n: Vec<&str> = v.split('-').collect();
                let d = match n[..] {
                    [y, m, d] => (|| day(y.parse().ok().filter(|y| (1901..=2099).contains(y))?, m.parse().ok()?, d.parse().ok()?))(),
                    _ => None,
                };
                self.day = Some(d.ok_or_else(|| bad(format!("date={v}: no such day from 1901 to 2099"), "date=2027-03-21"))?);
            }
        }
        Ok(())
    }

    /// The request that made the sun and sky of `s`.
    fn of(s: &Scene) -> Option<Ask> {
        let mut a = Ask::default();
        for t in s.world.extras.get("sun")?.as_str()?.split(' ') {
            let (k, v) = t.split_once('=')?;
            a.take(k, v).ok()?;
        }
        (a.sun.is_some() || a.time.is_some()).then_some(a)
    }

    fn text(&self) -> String {
        let mut o = vec![];
        o.extend(self.sun.map(|(h, d)| format!("sun={},{}", short(h), short(d))));
        o.extend(self.place.map(|(a, b)| format!("place={},{}", short(a), short(b))));
        o.extend(self.day.map(|d| format!("date={}", iso(d))));
        o.extend(self.time.as_ref().map(|t| format!("time={}", t.1)));
        o.join(" ")
    }

    /// This line on top of what was asked before.
    fn over(mut self, old: Option<Ask>) -> Result<Ask, ToolError> {
        if self.sun.is_some() && self.time.is_some() {
            return Err(bad("sun= says where the sun stands, time= works it out: give one", USAGE));
        }
        if let Some(o) = old {
            self.place = self.place.or(o.place);
            self.day = self.day.or(o.day);
            if self.sun.is_none() && self.time.is_none() {
                // a new place or day: the same moment there
                self.time = o.time;
            }
        }
        if self.sun.is_some() {
            return Ok(self);
        }
        let Some((t, word)) = &self.time else {
            return Err(bad("place= and date= need a moment", "say when: time=noon, golden, sunset, blue, or a clock like time=17:40+1"));
        };
        if self.place.is_none() && (self.day.is_some() || matches!(t, Time::Clock(..))) {
            let what = if self.day.is_some() { "date=".to_string() } else { format!("time={word}") };
            return Err(bad(format!("{what} needs a place on Earth"), PLACE));
        }
        Ok(self)
    }

    /// Where the sun stands, and what the reply says about the moment.
    fn stand(&self) -> Result<(f64, f64, String), ToolError> {
        if let Some((h, d)) = self.sun {
            return Ok((h, d, String::new()));
        }
        let Some((t, word)) = &self.time else {
            return Err(bad("no moment", USAGE));
        };
        let Some((lat, lon)) = self.place else {
            return Ok(match t {
                Time::Named(i) => (TIMES[*i].1, if TIMES[*i].2 { 90.0 } else { 270.0 }, String::new()),
                _ => (45.0, 180.0, String::new()),
            });
        };
        let d = self.day.unwrap_or_else(spring);
        let when = match t {
            Time::Clock(s, zone) => d as f64 * DAY + s - zone,
            Time::Noon => noon(lat, lon, d),
            Time::Named(i) => {
                let (_, h, before) = TIMES[*i];
                passes(lat, lon, d, h, before).map_err(|(got, at)| {
                    let than = if got < h { "higher" } else { "lower" };
                    let msg = format!("time={word}: at {},{} on {} the sun gets no {than} than {}° ({} UTC)", short(lat), short(lon), iso(d), deg(got), hm(at));
                    bad(msg, "another date= or place=, or sun=<height>,<direction>")
                })?
            }
        };
        let (h, dir) = at(lat, lon, when);
        let mut o = format!(", {} UTC, {}", hm(when), iso(d));
        if self.day.is_none() {
            o += " (no date= given)";
        }
        // by the clock that was asked for, else in UTC
        let (zone, name) = match t {
            Time::Clock(_, z) => (*z, " by that clock"),
            _ => (0.0, " UTC"),
        };
        match (passes(lat, lon, d, RISE, true), passes(lat, lon, d, RISE, false)) {
            (Ok(a), Ok(b)) => o += &format!("; sunrise {} sunset {}{name}", hm(a + zone), hm(b + zone)),
            (Err((h, _)), _) | (_, Err((h, _))) => o += if h > RISE { "; the sun never sets that day" } else { "; the sun never rises that day" },
        }
        Ok((seen(h), dir, format!("{o}, at {},{}", short(lat), short(lon))))
    }
}

/// The day taken when none is given: 21 March of a year whose spring is typical.
fn spring() -> i64 {
    day(2027, 3, 21).unwrap_or_default()
}

fn iso(d: i64) -> String {
    let (y, m, d) = date(d);
    format!("{y}-{m:02}-{d:02}")
}

fn hm(t: f64) -> String {
    let m = (t / 60.0).round() as i64;
    format!("{:02}:{:02}", m.div_euclid(60).rem_euclid(24), m.rem_euclid(60))
}

fn deg(x: f64) -> String {
    short((x * 10.0).round() / 10.0)
}

fn night(h: f64) -> ToolError {
    bad(format!("the sun stands {}° under the horizon: night", deg(-h)), "use lamps and world color=")
}

fn wind(d: f64) -> &'static str {
    ["N", "NE", "E", "SE", "S", "SW", "W", "NW"][((d + 22.5) / 45.0) as usize % 8]
}

/// The sun in a `world` line, and the line without it; `None` when it asks for none.
///
/// ```
/// use kiln_mcp::sun::taken;
/// let (line, ask) = taken("world time=golden strength=0.5").unwrap().unwrap();
/// assert_eq!(line, "world strength=0.5 hdri=none pano=none photo=none sky=true");
/// assert_eq!(taken("world time=GOLDEN strength=2").unwrap().unwrap().1, ask);
/// assert!(taken("world color=1,1,1").unwrap().is_none() && taken("obj Box time=1").unwrap().is_none());
/// let hint = |t: &str| taken(t).unwrap_err().hint;
/// assert!(hint("world place=38.72,-9.14 time=17:40").ends_with("time=17:40+1"));
/// assert_eq!(hint("world place=Lisbon time=noon"), "place=latitude,longitude, e.g. place=38.72,-9.14");
/// assert!(hint("world time=evening").contains("golden sunset"));
/// ```
pub fn taken(st: &str) -> Result<Option<(String, Ask)>, ToolError> {
    let toks = text::tokens(st);
    if toks.first().is_none_or(|t| text::keyword(&t.text) != "world") {
        return Ok(None);
    }
    let (mut a, mut keep, mut any) = (Ask::default(), vec![], false);
    for t in &toks {
        match text::kv(&t.text) {
            Some((k @ ("sun" | "time" | "place" | "date"), v)) => {
                a.take(k, &text::unquote(v))?;
                any = true;
            }
            _ => keep.push(t.text.as_str()),
        }
    }
    if any && keep.iter().any(|t| ["hdri=", "sky=", "pano=", "photo="].iter().any(|k| t.starts_with(k))) {
        return Err(bad("time= and sun= make the sky themselves", "leave hdri=, sky=, pano= and photo= out"));
    }
    if any {
        keep.extend(["hdri=none", "pano=none", "photo=none", "sky=true"]);
    }
    Ok(any.then(|| (keep.join(" "), a)))
}

/// The sun lamps of a scene.
fn suns(s: &Scene) -> impl Iterator<Item = &Object> {
    s.objects.iter().filter(|o| matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Sun))
}

/// The lamp's rot= for a sun at a height and direction.
fn rot(h: f64, d: f64) -> [f32; 3] {
    let z = (180.0 - d + 180.0).rem_euclid(360.0) - 180.0;
    [90.0 - h, 0.0, z].map(|x| kiln_lang::num::deg_to_rad((x * 100.0).round() / 100.0 + 0.0))
}

/// Put the sun and sky of `ask` into `s`; `was` is the scene before the edit. Gives the reply's line.
pub fn apply(s: &mut Scene, was: &Scene, ask: &Ask) -> Result<String, ToolError> {
    let a = ask.clone().over(Ask::of(s).or_else(|| Ask::of(was)))?;
    let (h, d, when) = a.stand()?;
    if h < -12.0 {
        return Err(night(h));
    }
    let names: Vec<String> = suns(s).map(|o| o.name.clone()).collect();
    if names.len() > 1 {
        return Err(bad(format!("{} suns: {}", names.len(), names.join(" ")), format!("there is one sun: `rm {}`", quote(&names[1]))));
    }
    let old = suns(s).next().map(|o| (o.id, o.name.clone(), o.parent.is_some()));
    if let Some((id, name, held)) = &old {
        let keyed = |p: &Prop| s.clips.iter().flat_map(|c| &c.tracks).any(|t| t.target == *id && t.prop == *p);
        if [Prop::Rot, Prop::Quat].iter().any(keyed) {
            return Err(bad(format!("light {name} has keys that turn it, they would win over this"), format!("take its keys off, or `rm {}`: a new sun is made", quote(name))));
        }
        if *held {
            return Err(bad(format!("light {name} hangs on a parent that turns it"), format!("`light {} parent=none`", quote(name))));
        }
    }
    let mut notes = vec![];
    // the lamp
    let id = match &old {
        Some((id, ..)) => *id,
        None => {
            let mut name = "Sun".to_string();
            while s.objects.iter().any(|o| o.name == name) {
                name += "_";
            }
            let mut o = Object::new(s.alloc_id(), &name);
            o.kind = ObjKind::Light(Light::new(LightKind::Sun));
            let id = o.id;
            s.objects.push(o);
            id
        }
    };
    let mut name = String::new();
    if let Some(o) = s.object_mut(id) {
        o.xf.rot = rot(h, d);
        name = o.name.clone();
        if let ObjKind::Light(l) = &mut o.kind {
            // a factor that was given to such a lamp stays
            if !l.sky {
                (l.power, l.color, l.temp) = (kiln_ir::LUX_PER_W_M2, [1.0; 3], None);
                l.angle = kiln_lang::num::deg_to_rad(0.53);
            }
            l.sky = true;
        }
    }
    if let Some(h) = &was.world.hdri {
        notes.push(format!("took hdri {h} away"));
    }
    if let Some(p) = &was.world.pano {
        notes.push(format!("took {} {} away", if p.photo.is_some() { "photo" } else { "pano" }, p.file));
    }
    s.world.hdri = None;
    s.world.sky.get_or_insert_default();
    s.world.extras.insert("sun".into(), a.text().into());
    let rest: Vec<&str> = s.objects.iter().filter(|o| matches!(o.kind, ObjKind::Light(_)) && o.id != id && !crate::odd::is_start(o)).map(|o| o.name.as_str()).collect();
    if !rest.is_empty() {
        let more = if rest.len() > 4 { format!(" and {} more", rest.len() - 4) } else { String::new() };
        notes.push(format!("also lit by {}{more}", rest[..rest.len().min(4)].join(" ")));
    }
    if h < -0.3 {
        notes.push("the sun is down, no direct light: world sun=1 shows it".into());
    }
    let balance = |l: &String| l.contains(" color_balance");
    if h < -3.0 && !s.render.comp.iter().any(balance) {
        notes.push(format!("the light is very blue, on white walls too; the camera's white balance for this hour: `{BALANCE}`"));
    } else if h >= -3.0 && s.render.comp.iter().any(|l| balance(l) && l.starts_with("comp Balance ") && l.contains("in_temp=9000")) {
        notes.push("the white balance of the blue hour is still on: `rm comp Balance`".into());
    }
    let notes: String = notes.iter().map(|n| format!("; {n}")).collect();
    Ok(format!("sun {}° high from {}° ({}){when}; wrote light {}, world sky{notes}", deg(h), short(d.round()), wind(d), quote(&name)))
}

/// After an edit without a word about the sun: without its sky the request is over.
pub fn follow(s: &mut Scene) {
    if s.world.sky.is_none() {
        s.world.extras.remove("sun");
    }
}

/// For `inspect` of a sun lamp whose light travels along `d`: its height and direction.
///
/// ```
/// assert_eq!(kiln_mcp::sun::stands([0.0, 1.0, -1.0]), "sun 45° high from 180° (S)");
/// ```
pub fn stands(d: [f32; 3]) -> String {
    let d = d.map(f64::from);
    let up = (-d[2]).atan2(d[0].hypot(d[1])).to_degrees();
    let from = ((-d[0]).atan2(-d[1]).to_degrees()).rem_euclid(360.0);
    format!("sun {}° high from {}° ({})", deg(up), short(from.round() % 360.0), wind(from))
}

/// Whether clouds hide the sun `id` where `r` says it lands, and what helps; the words are tried first.
pub fn clouded(s: &Scene, geo: &kiln_oracle::Geo, id: kiln_ir::Id, r: &kiln_oracle::Lands) -> Option<String> {
    // a closed sky was asked for without a sun
    let c = s.world.sky?.clouds.filter(|c| c.cover < 0.9)?;
    let m = geo.world.get(&id)?;
    let to = [m[0][2], m[1][2], m[2][2]];
    let len = to.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
    let to = to.map(|x| (x / len) as f32);
    let at: Vec<([f32; 3], f32)> = r.on.iter().filter(|o| o.lit > 0).map(|o| (o.at, o.lit as f32)).collect();
    let left = |c: &kiln_ir::Clouds| kiln_io::daylight::left(c, to, &at);
    let now = left(&c);
    if now >= HIDDEN {
        return None;
    }
    let few = kiln_ir::Clouds::NAMES[0].1;
    let mut tries: Vec<(String, kiln_ir::Clouds)> = vec![];
    tries.extend((1..4).map(|k| c.seed + k).map(|seed| (format!("clouds_seed={seed}"), kiln_ir::Clouds { seed, ..c })));
    if c.cover > few {
        tries.push(("clouds=few".into(), kiln_ir::Clouds { cover: few, ..c }));
        tries.extend((1..4).map(|k| c.seed + k).map(|seed| (format!("clouds=few clouds_seed={seed}"), kiln_ir::Clouds { cover: few, seed, ..c })));
    }
    let pc = |x: f32| (100.0 * x).round();
    let fix = tries.iter().find_map(|(t, c)| Some((t, left(c))).filter(|(_, l)| *l >= 0.8));
    let fix = fix.map_or("a higher sun, or `world clouds=0`".into(), |(t, l)| format!("`world {t}` lets {}% through", pc(l)));
    Some(format!("! the sun is behind the clouds here, {}% of it comes through: {fix}", pc(now)))
}

/// Less than this share of the sun looks like shade.
const HIDDEN: f32 = 0.4;

#[cfg(test)]
mod tests {
    use super::*;

    fn go(s: &mut Scene, line: &str) -> Result<String, ToolError> {
        let (_, a) = taken(line)?.unwrap();
        let mut new = s.clone();
        let r = apply(&mut new, s, &a)?;
        *s = new;
        Ok(r)
    }
    fn lamp(s: &Scene) -> (Light, [f32; 3]) {
        let o = suns(s).next().unwrap();
        let ObjKind::Light(l) = &o.kind else { panic!() };
        let [x, _, z] = o.xf.rot.map(f64::from);
        // the way the light travels: -Z, tilted by x, turned by z
        (l.clone(), [-x.sin() * z.sin(), x.sin() * z.cos(), -x.cos()].map(|v| v as f32))
    }

    #[test]
    fn a_later_line_keeps_the_place() {
        let mut s = kiln_lang::parse(&crate::project::new_scene("s")).unwrap();
        let r = go(&mut s, "world place=38.72,-9.14 date=2027-03-21 time=golden").unwrap();
        assert!(r.starts_with("sun 3.2° high from 268° (W), 18:2"), "{r}");
        assert!(r.contains("; sunrise 06:3"), "{r}");
        let (l, d) = lamp(&s);
        assert!(l.sky && l.power == kiln_ir::LUX_PER_W_M2 && s.world.sky.is_some() && d[0] > 0.99, "{l:?} {d:?}");
        let r = go(&mut s, "world time=blue").unwrap();
        assert!(r.contains("at 38.72,-9.14") && r.contains("sun is down"), "{r}");
        assert_eq!(s.world.extras["sun"], "place=38.72,-9.14 date=2027-03-21 time=blue");
        // the camera's white balance is offered as a line that works, until there is one
        assert!(r.contains(BALANCE), "{r}");
        s.render.comp = kiln_lang::parse(&format!("kiln 1\nscene s\n{BALANCE}\n")).unwrap().render.comp;
        assert!(!go(&mut s, "world time=dusk").unwrap().contains("white balance"));
        assert!(go(&mut s, "world time=golden").unwrap().contains("`rm comp Balance`"));
        // a moment after a height, and the other way round
        go(&mut s, "world sun=20,90").unwrap();
        assert_eq!(s.world.extras["sun"], "sun=20,90 place=38.72,-9.14 date=2027-03-21");
        assert!(go(&mut s, "world date=2027-06-21").unwrap_err().hint.starts_with("say when"));
        go(&mut s, "world time=noon date=2027-06-21").unwrap();
        assert_eq!(s.world.extras["sun"], "place=38.72,-9.14 date=2027-06-21 time=noon");
        assert_eq!(suns(&s).count(), 1);
    }

    #[test]
    fn what_cannot_be_says_so() {
        let mut s = Scene::new("s");
        for (line, msg, hint) in [
            ("world time=17:40", "whose clock", "summer time included: time=17:40+1"),
            ("world time=17:40+1", "needs a place", "latitude"),
            ("world time=noon date=2027-03-21", "needs a place", "latitude"),
            ("world time=noon sun=3", "give one", "time=golden"),
            ("world place=1,2", "need a moment", "time=noon"),
            ("world date=2027-02-29 time=noon place=1,2", "no such day", "2027"),
            ("world place=95,0 time=noon", "not a latitude", "38.72"),
            ("world sun=-20", "night", "use lamps and world color="),
            ("world time=midnight", "no such moment", "dawn sunrise noon"),
            ("world time=25:00+1 place=1,2", "no such clock", "17:40"),
            ("world time=golden hdri=a.exr", "make the sky themselves", "leave"),
            ("world time=golden place=69.65,18.96 date=2026-12-21", "the sun gets no higher than -3.1° (10:42 UTC)", "another date"),
        ] {
            let e = go(&mut s, line).unwrap_err();
            assert!(e.msg.contains(msg) && e.hint.contains(hint), "{line}: {e}");
        }
        s = kiln_lang::parse("light A sun\nlight B sun").unwrap();
        assert_eq!(go(&mut s, "world time=noon").unwrap_err().hint, "there is one sun: `rm B`");
        s = kiln_lang::parse("light A sun\nclip c\ntrack c A.rot linear 1:1,2,3 24:3,4,5").unwrap();
        assert!(go(&mut s, "world time=noon").unwrap_err().msg.contains("has keys"));
    }

    /// A sun behind clouds is told, and what the line offers lets it through; a clear sky says nothing.
    #[test]
    fn clouds_before_the_sun_are_told() {
        let t = "kiln 1\nscene s\nmesh g plane size=40\nobj Floor mesh=g\ncam C lens=35 pos=0,-8,3 rot=70,0,0\n";
        let told = |line: &str| {
            let mut s = kiln_lang::parse(t).unwrap();
            go(&mut s, "world sun=8,90").unwrap();
            let c = |k: &str| line.split(' ').find_map(|x| x.strip_prefix(k).map(str::to_string));
            s.world.sky.as_mut().unwrap().clouds = c("clouds=").map(|w| kiln_ir::Clouds {
                cover: kiln_ir::Clouds::NAMES.iter().find(|n| n.0 == w).unwrap().1,
                seed: c("clouds_seed=").map_or(0, |n| n.parse().unwrap()),
                ..Default::default()
            });
            let a = kiln_oracle::Anim::default();
            let g = kiln_oracle::Geo::build(&s, &a, &mut kiln_oracle::MeshCache::new("."), 0);
            let cam = kiln_oracle::CamView::active(&s, &a, &g.world, 0).unwrap();
            let id = suns(&s).next().unwrap().id;
            clouded(&s, &g, id, &kiln_oracle::lands(&s, &g, &cam, id, 24).unwrap())
        };
        let said = told("clouds=broken").unwrap();
        assert!(said.starts_with("! the sun is behind the clouds here"), "{said}");
        let fix = said.split("`world ").nth(1).and_then(|x| x.split('`').next()).unwrap();
        let fix = if fix.contains("clouds=") { fix.to_string() } else { format!("clouds=broken {fix}") };
        assert_eq!(told(&fix), None, "{fix}");
        assert!(told("").is_none() && told("clouds=overcast").is_none());
    }

    /// The lamp stands where the words say; what the sky does with it is tested beside the sky.
    #[test]
    fn the_sky_goes_with_the_lamp() {
        for (h, dir) in [(40.0, 90.0), (20.0, 250.0)] {
            let mut s = Scene::new("s");
            go(&mut s, &format!("world sun={h},{dir}")).unwrap();
            assert_eq!(stands(lamp(&s).1), format!("sun {h}° high from {dir}° ({})", wind(dir)));
            // the way to the sun, 0 = +Y and 90 = +X
            let (a, up): (f64, f64) = (f64::to_radians(dir), f64::to_radians(h));
            let to = [up.cos() * a.sin(), up.cos() * a.cos(), up.sin()];
            let off: f64 = lamp(&s).1.iter().zip(to).map(|(l, t)| (f64::from(*l) + t).abs()).sum();
            assert!(off < 1e-3, "{h} {dir}: {off}");
            // a factor for the lamp stays with the next hour, a lamp without its sky ends the request
            if let ObjKind::Light(l) = &mut s.objects[0].kind {
                l.power *= 0.5;
            }
            go(&mut s, "world time=golden").unwrap();
            assert_eq!(lamp(&s).0.power, 0.5 * kiln_ir::LUX_PER_W_M2);
            follow(&mut s);
            assert!(Ask::of(&s).is_some());
            s.world.sky = None;
            follow(&mut s);
            assert!(Ask::of(&s).is_none());
        }
    }
}

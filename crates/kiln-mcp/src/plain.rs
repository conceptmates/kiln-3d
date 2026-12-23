//! Plain words for how things look: `sky sunset`, `lens=50mm`, `mat Wall brick`. A word is written only where it says one
//! thing in one unit; for every other one [`offer`] has the line to send. What Kiln itself understands is never touched.
use crate::text::{self, kv};
use crate::words::{norm, Things};
use std::collections::BTreeSet;

/// `(words, scan)`: what a surface is called and a CC0 scan of it, all in Poly Haven's list.
pub const SURFACES: &[(&str, &str)] = &[
    ("brick bricks brickwall", "brick_wall_001"),
    ("wood wooden woodfloor floorboards parquet hardwood", "wood_floor"),
    ("oak veneer", "oak_veneer_01"),
    ("concrete cement", "concrete_wall_003"),
    ("plaster stucco drywall", "painted_plaster_wall"),
    ("grass lawn", "leafy_grass"),
    ("gravel", "gravel_concrete_03"),
    ("stonewall", "rustic_stone_wall_02"),
    ("fabric cloth textile", "fabric_pattern_07"),
    ("denim", "denim_fabric"),
    ("leather", "brown_leather"),
    ("marble", "marble_01"),
    ("tiles tile", "floor_tiles_06"),
    ("asphalt tarmac", "asphalt_02"),
    ("sand", "sand_01"),
    ("snow", "snow_02"),
    ("mud", "brown_mud_03"),
    ("rust rusty rustymetal rustedmetal", "rusty_metal_02"),
    ("bark treebark", "bark_brown_02"),
    ("cobblestone cobblestones cobble", "cobblestone_floor_04"),
    ("rock rocks", "rock_face_03"),
    ("carpet", "dirty_carpet"),
];

/// `(words, keys)`: smooth stuff that a few numbers say.
pub const STUFF: &[(&str, &str)] = &[
    ("silver", "base=0.97,0.96,0.92 metal=1 rough=0.15"),
    ("mirror", "base=0.9,0.9,0.9 metal=1 rough=0"),
    ("steel stainlesssteel metal iron aluminium aluminum", "base=0.6,0.6,0.6 metal=1 rough=0.3"),
    ("glass", "base=1,1,1 transmission=1 rough=0 ior=1.5"),
    ("water", "base=1,1,1 transmission=1 rough=0 ior=1.33"),
    ("plastic", "rough=0.35"),
    ("rubber", "rough=0.85"),
    ("ceramic porcelain", "rough=0.1"),
    ("wax", "subsurface=1 rough=0.45"),
];

/// `(words, moment)` of `world time=`.
const MOMENTS: &[(&str, &str)] = &[
    ("golden goldenhour", "golden"),
    ("sunset sundown", "sunset"),
    ("sunrise", "sunrise"),
    ("dawn", "dawn"),
    ("dusk", "dusk"),
    ("bluehour", "blue"),
    ("noon midday", "noon"),
];

/// Kinds of lamps: the same lamp under another name.
const LAMPS: &[(&str, &str)] = &[
    ("rect rectangle rectangular arealight", "area"),
    ("directional directionallight sunlight distant", "sun"),
    ("omni pointlight omnilight", "point"),
    ("spotlight", "spot"),
];

/// Lamps of a studio or a room: a kind that comes close.
const LIKE: &[(&str, &str)] = &[("softbox panel softlight window", "area"), ("bulb lamp candle", "point"), ("beam torch flashlight", "spot")];

const SIZES: &[(&str, &str)] = &[("720p", "1280x720"), ("1080p fullhd fhd", "1920x1080"), ("1440p qhd", "2560x1440"), ("2160p uhd", "3840x2160")];

/// Keys that only one kind of lamp has.
const ONLY: &[(&str, &str)] = &[("cone", "spot"), ("size", "area"), ("shape", "area"), ("spread", "area")];

const WARM: &[(&str, &str)] = &[
    ("candle candlelight", "temp=1900"),
    ("warm warmwhite tungsten", "temp=3000"),
    ("neutral", "temp=4500"),
    ("daylight", "temp=5600"),
    ("cool cold coolwhite", "temp=7500"),
];

/// What a word becomes, and what to say when it is not the only thing it can mean.
struct Way {
    new: Vec<String>,
    why: Option<&'static str>,
}

fn split(s: &str) -> Vec<String> {
    s.split(' ').map(String::from).collect()
}

fn sure(s: impl AsRef<str>) -> Option<Way> {
    Some(Way { new: split(s.as_ref()), why: None })
}

fn maybe(why: &'static str, s: impl AsRef<str>) -> Option<Way> {
    Some(Way { new: split(s.as_ref()), why: Some(why) })
}

fn find<'a>(table: &[(&str, &'a str)], w: &str) -> Option<&'a str> {
    let w = norm(w);
    table.iter().find(|r| r.0.split(' ').any(|x| x == w)).map(|r| r.1)
}

/// A word, not a file, a link or a number.
fn word(v: &str) -> bool {
    let v = text::unquote(v);
    !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ')) && v.chars().any(|c| c.is_ascii_alphabetic())
}

fn picture(v: &str) -> bool {
    let v = text::unquote(v).to_lowercase();
    v.starts_with("polyhaven:") || v.starts_with("https://") || v.starts_with("http://")
}

fn number(v: &str) -> Option<f64> {
    v.trim().parse().ok().filter(|x: &f64| x.is_finite())
}

fn yes(v: &str) -> bool {
    matches!(norm(v).as_str(), "true" | "on" | "yes")
}

fn metal(v: &str) -> Option<&'static str> {
    let v = text::unquote(v).to_lowercase();
    kiln_ir::METALS.iter().map(|m| m.0).find(|m| *m == v)
}

/// `50mm`, `3200K`, `100W`, `f/2.8`, `30cm`: the number in Kiln's unit.
fn unit(kw: &str, k: &str, v: &str) -> Option<String> {
    let low = v.to_lowercase();
    if number(&low).is_some() {
        return None;
    }
    let cut = |ends: &[(&str, f64)]| ends.iter().find_map(|(e, f)| Some(text::short(number(low.strip_suffix(e)?)? * f)));
    match (kw, norm(k).as_str()) {
        ("light", "power") => cut(&[("kw", 1000.0), ("watts", 1.0), ("w", 1.0)]),
        // `3.2k` is 3200 K: no lamp has 3
        ("light", "temp") => cut(&[("kelvin", 1.0), ("k", if low.trim_end_matches('k').parse().is_ok_and(|x: f64| x < 100.0) { 1000.0 } else { 1.0 })]),
        ("cam", "lens" | "sensor") => cut(&[("mm", 1.0)]),
        ("cam", "fstop") => number(low.strip_prefix("f/").or(low.strip_prefix('f'))?).map(text::short),
        ("cam", "fov") | ("light", "angle" | "cone") => cut(&[("degrees", 1.0), ("°", 1.0)]),
        ("render", "exposure") => cut(&[("stops", 1.0), ("stop", 1.0), ("ev", 1.0)]),
        ("mesh", "r" | "size" | "depth" | "w" | "h") | ("light", "size" | "radius") | ("cam", "focus") | ("mat", "size") => {
            cut(&[("mm", 0.001), ("cm", 0.01), ("m", 1.0)])
        }
        _ => None,
    }
}

/// A line with its plain words put into Kiln's.
struct Plain {
    line: String,
    said: Vec<String>,
    whys: Vec<&'static str>,
}

/// `all`: also the words that can mean more than one thing.
fn put(l: &str, things: &Things, all: bool) -> Option<Plain> {
    if l.contains(['{', '(']) {
        return None;
    }
    let mut t: Vec<String> = text::tokens(l).into_iter().map(|t| t.text).collect();
    let (mut said, mut whys) = (vec![], vec![]);
    let mut take = |was: String, w: &Way| -> bool {
        if w.why.is_some() && !all {
            return false;
        }
        whys.extend(w.why);
        said.push(format!("{was} as {}", short(&w.new)));
        true
    };
    if let Some(w) = start(&t, things).filter(|w| take(short(&t), w)) {
        t = w.new;
    }
    let kw = text::keyword(t.first()?);
    let from = usize::from(matches!(kw.as_str(), "mat" | "light" | "cam" | "mesh")) + 1;
    // `color=` counts as base=
    let key = |x: &str| kv(x).map(|k| crate::words::kiln(&kw, k.0.trim_end_matches('+')));
    let named = |x: &str| kv(x).is_some_and(|k| kw == "mat" && (k.0 == "base_tex" || k.0 == "tex") && ["tex", "paint"].iter().any(|t| things.has(t, &text::unquote(k.1))));
    let ways: Vec<Option<Way>> = t.iter().enumerate().skip(from).map(|(i, x)| one(&kw, i, x, &t).filter(|w| !named(x) && (w.why.is_none() || all))).collect();
    // what the line says itself wins over what a word stands for
    let mut keys: BTreeSet<String> = t.iter().skip(from).zip(&ways).filter(|x| x.1.is_none()).filter_map(|x| key(x.0)).collect();
    let mut out: Vec<String> = t.iter().take(from).cloned().collect();
    for (x, w) in t.iter().skip(from).zip(ways) {
        let Some(mut w) = w else {
            out.push(x.clone());
            continue;
        };
        // a metal in a colour of its own is still a metal
        if metal(x.rsplit('=').next().unwrap_or("")).is_some() && kw == "mat" && keys.contains("base") && w.new.iter().all(|y| y.starts_with("base=")) {
            w.new = vec!["metal=1".into()];
        }
        let was = w.new.len();
        w.new.retain(|y| key(y).is_none_or(|k| keys.insert(k)));
        // nothing is left of it: the line says something else already, so the word stays and is asked about
        if w.new.is_empty() && was > 0 {
            out.push(x.clone());
            continue;
        }
        if !w.new.is_empty() {
            take(x.clone(), &w);
        }
        out.extend(w.new);
    }
    if kw == "light" && t.len() > 2 && out.get(2).is_some_and(|x| kv(x).is_some()) {
        let name = text::unquote(&t[1]);
        if let Some(w) = kind(&name, &t, things).filter(|w| take(name.clone(), &Way { new: vec!["a lamp of type".into(), w.new[0].clone()], why: w.why })) {
            out.insert(2, w.new[0].clone());
        }
    }
    (!said.is_empty()).then(|| Plain { line: out.join(" "), said, whys })
}

/// The lamp that is there and called nearly like this.
pub(crate) fn near_lamp(name: &str, things: &Things) -> Option<String> {
    let low = |n: &str| n.to_lowercase();
    let like = |n: &String| n != name && (low(n) == low(name) || n.len().min(name.len()) > 2 && crate::project::lev(&low(n), &low(name)) == 1 || crate::words::close(name, n));
    let digits = |n: &str| n.ends_with(|c: char| c.is_ascii_digit());
    // `Lamp2` beside `Lamp1` is one more
    things.names("light").into_iter().find(|n| like(n) && !(digits(name) && low(n) != low(name)))
}

/// The type a new lamp must have: only one takes this key. Else the likely one.
fn kind(name: &str, t: &[String], things: &Things) -> Option<Way> {
    // `light sun strength=5` beside the lamp Sun is about that one
    if things.kind("light", name).is_some() || near_lamp(name, things).is_some() {
        return None;
    }
    let has = |k: &str| t.iter().filter_map(|x| kv(x)).any(|x| x.0 == k);
    let sun = norm(name).contains("sun");
    match () {
        // `strength=` with a place is somebody's word for power
        _ if has("strength") && !has("pos") => sure("sun"),
        _ if sun => maybe("a sun", "sun"),
        _ => match ONLY.iter().find(|o| has(o.0)) {
            Some(o) => sure(o.1),
            None => maybe("of the kinds point, spot, area and sun", if norm(name).contains("spot") { "spot" } else { "area" }),
        },
    }
}

fn short(t: &[String]) -> String {
    let s = t.iter().take(4).cloned().collect::<Vec<_>>().join(" ");
    if t.len() > 4 { s + " .." } else { s }
}

/// One statement with the plain words that are certain, and what was read as what.
///
/// ```
/// use kiln_mcp::{plain::read, words::Things};
/// let r = |l: &str| read(l, &Things::default()).map(|r| r.0);
/// let is = |l: &str, k: &str| assert_eq!(r(l).as_deref(), Some(k), "{l}");
/// is("mat Ring gold rough=0.1", "mat Ring base=gold rough=0.1");
/// is("sky sunset", "world time=sunset");
/// is("world sky=overcast", "world sky=true clouds=overcast");
/// is("fog density=0.02", "world fog=0.02");
/// is("light Day strength=3", "light Day sun strength=3");
/// is("light Key rect power=100W temp=3200K", "light Key area power=100 temp=3200");
/// is("render res=1080p denoise=true", "render res=1920x1080 denoise=oidn");
/// is("cam Cam lens=50mm fstop=f/2.8", "cam Cam lens=50 fstop=2.8");
/// is("add lights=three_point of=Hero", "add lights=main,soft,edge of=Hero");
/// // Kiln's own lines, and words with more than one meaning
/// for l in ["mat Wall tex=wall.jpg", "mat Wall bricks(scale=2)", "mat Wall brick", "world fog=thin", "light Fill power=20"] {
///     assert_eq!(r(l), None, "{l}");
/// }
/// is("light Key area temp=3.2k", "light Key area temp=3200");
/// is("mat Ring gold color=#ffd700", "mat Ring metal=1 color=#ffd700");
/// // a lamp that is there has its type, and one that is called nearly the same is asked about
/// assert_eq!(read("light day strength=2", &Things::new("light Day sun strength=3".into())), None);
/// assert_eq!(read("light Day strength=2", &Things::new("light Day sun strength=3".into())), None);
/// ```
pub fn read(l: &str, things: &Things) -> Option<(String, Vec<String>)> {
    let p = put(l, things, false)?;
    // what Kiln takes as it stands is not touched
    kiln_lang::parse(&format!("kiln 1\nscene s\n{l}\n")).is_err().then_some((p.line, p.said))
}

/// For a line that was refused: the line its plain words come closest to, with what was not certain.
///
/// ```
/// use kiln_mcp::{plain::offer, words::Things};
/// let o = |l: &str| offer(l, &Things::default());
/// assert_eq!(o("mat Wall brick").unwrap(), "a scan of it: `mat Wall tex=polyhaven:brick_wall_001`");
/// assert_eq!(o("vignette 0.3").unwrap(), "an effect on the finished picture: `comp Edge vignette amount=0.3`");
/// assert_eq!(o("light Fill power=20 pos=1,1,1").unwrap(), "of the kinds point, spot, area and sun: `light Fill area power=20 pos=1,1,1`");
/// assert_eq!(o("obj Ball pos=0,0,1"), None);
/// ```
pub fn offer(l: &str, things: &Things) -> Option<String> {
    let mut p = put(l, things, true)?;
    p.whys.dedup();
    (!p.whys.is_empty()).then(|| format!("{}: `{}`", p.whys.join(", "), p.line))
}

/// A material line without its picture from the web: a line that is only tried fetches nothing.
///
/// ```
/// use kiln_mcp::plain::unfetched;
/// assert_eq!(unfetched("mat Wall tex=polyhaven:brick_wall_001 size=2 rough=0.8"), "mat Wall rough=0.8");
/// assert_eq!(unfetched("mat Wall tex=polyhaven:brick_wall_001"), "mat Wall rough=0.5");
/// assert_eq!(unfetched("mat Wall tex=wall.png"), "mat Wall tex=wall.png");
/// ```
pub fn unfetched(l: &str) -> String {
    let t = text::tokens(l);
    let web = |t: &text::Tok| kv(&t.text).is_some_and(|k| k.0 == "tex" && picture(k.1));
    if t.first().is_none_or(|t| t.text != "mat") || !t.iter().any(web) {
        return l.into();
    }
    let its = |t: &text::Tok| kv(&t.text).is_some_and(|k| matches!(k.0, "size" | "licence" | "by" | "even" | "bright"));
    let mut out: Vec<&str> = t.iter().filter(|t| !web(t) && !its(t)).map(|t| t.text.as_str()).collect();
    if out.len() < 3 {
        out.push("rough=0.5");
    }
    out.join(" ")
}

/// What things are there under this name, the first the likeliest.
fn kinds(name: &str, things: &Things) -> Vec<&'static str> {
    let named = |l: &str, kw: &str| l.starts_with(kw) && text::tokens(l).get(..2).is_some_and(|t| t[0].text == kw && text::unquote(&t[1].text) == name);
    ["obj", "light", "cam", "mat", "mesh"].into_iter().filter(|kw| things.all().any(|l| named(l, kw))).collect()
}

/// A refused line whose words are Kiln's and stand in the wrong place, by its error: the lines that say what was meant.
///
/// ```
/// use kiln_mcp::{plain::mistake, words::Things};
/// let t = Things::new("scene s rev=4\nmat Ink base=0,0,0\nobj Cube mesh=box mat=Ink\nobj Cup mesh=box".into());
/// let m = |msg: &str, l: &str| mistake(msg, "slots: glass", l, &t).unwrap_or_default();
/// assert!(m("unknown key 'cast_shadow' for mat", "mat Ink cast_shadow=false").ends_with("obj NAME shadow=false"));
/// assert!(m("mesh box: expected `from \"file\"` or a primitive, got 'nothing'", "mesh box mat=Ink").ends_with("obj NAME mat=Ink"));
/// assert!(m("unknown mesh 'none'", "obj Cup mesh=none").contains("`obj Cup hide=true`"));
/// assert!(m("unknown_slot: cup has no slot 'body'", "add part=cup mat.body=Ink").ends_with("`add part=cup mat.glass=Ink`"));
/// assert!(m("strip a: unknown scene 'room'", "strip a scene=room frames=1..9").ends_with("`strip a scene=s frames=1..9`"));
/// assert_eq!(m("unknown key 'foo' for mat", "mat Ink foo=1"), "");
/// ```
pub fn mistake(msg: &str, hint: &str, l: &str, things: &Things) -> Option<String> {
    let t: Vec<String> = text::tokens(l).into_iter().map(|t| t.text).collect();
    let kw = text::keyword(t.first()?);
    let val = |k: &str| t.iter().filter_map(|x| kv(x)).find(|x| x.0 == k).map(|x| x.1);
    let quoted = |after: &str| msg.split_once(after).and_then(|r| r.1.split('\'').next());
    let with = |f: &dyn Fn(&str, &str) -> Option<String>| t.iter().map(|x| kv(x).and_then(|k| f(k.0, k.1)).unwrap_or(x.clone())).collect::<Vec<_>>().join(" ");
    match kw.as_str() {
        "mat" => {
            let k = quoted("unknown key '").or(msg.starts_with("bad shadow '").then_some("shadow"))?;
            let no = matches!(norm(val(k)?).as_str(), "false" | "no" | "off" | "none" | "0");
            let shadow = matches!(norm(k).as_str(), "shadow" | "shadows" | "cast" | "casts" | "castshadow" | "castshadows" | "castsshadow" | "castsshadows");
            (no && shadow).then(|| "whether it throws a shadow is said of the object: obj NAME shadow=false".into())
        }
        "mesh" if msg.contains("got 'nothing'") => {
            let m = val("mat")?;
            Some(format!("the material is said of the object: obj NAME mat={m}"))
        }
        "mesh" if msg.starts_with("expected a number, got '") && matches!(t.get(2)?.as_str(), "plane" | "cube") => {
            let v = val("size").filter(|v| v.split(',').all(|x| number(x).is_some()) && v.contains(','))?;
            let v = if v.split(',').count() == 2 { format!("{v},1") } else { v.into() };
            Some(format!("size= is one number, all sides are the same: size=1 here, and scale={v} on its obj"))
        }
        "obj" if msg == "unknown mesh 'none'" => {
            let rest: Vec<&str> = t.iter().map(String::as_str).filter(|x| *x != "mesh=none").collect();
            let there = things.all().any(|x| x.trim() != l.trim() && x.starts_with("obj ") && text::tokens(x).get(1).is_some_and(|x| x.text == t[1]));
            Some(match there {
                true => format!("not to be seen: `obj {} hide=true`; rm takes a thing away", t[1]),
                false => format!("a point without a shape: `{}`", rest.join(" ")),
            })
        }
        "add" if msg.contains("unknown_slot: ") => {
            let (no, one) = (quoted(" has no slot '")?, hint.strip_prefix("slots: ").filter(|s| !s.contains([' ', ',']))?);
            let k = format!("mat.{no}");
            Some(format!("it has one slot: `{}`", with(&|x, v| (x == k).then(|| format!("mat.{one}={v}")))))
        }
        "strip" if msg.contains(": unknown scene '") || msg.ends_with(" has no type") => {
            let here = things.all().find_map(|l| l.strip_prefix("scene ").and_then(|r| r.split_whitespace().next().map(String::from)))?;
            let own = |x: &str, _: &str| (x == "scene").then(|| format!("scene={here}"));
            let mut l = with(&own);
            if val("scene").is_none() {
                l = format!("strip {} scene={here} {}", t[1], t[2..].join(" "));
            }
            Some(format!("the scene of this file is {here}: `{}`", l.trim_end()))
        }
        // the keys of the shape it had stay with it
        "mesh" | "tex" if msg.contains("' does not apply to this ") => {
            let old = quoted("'")?;
            let there = val(old).is_none() && t.get(2).is_some_and(|x| kv(x).is_none());
            there.then(|| format!("{old}= is left from the shape it had, so make it anew: `rm {}; {}`", t[1], t.join(" ")))
        }
        // a lamp made a sun keeps its power=
        "light" if msg.starts_with("sun uses strength=") && val("strength").is_some() && val("power").is_none() => {
            let is = |x: &&str| x.starts_with("light ") && text::tokens(x).get(1).is_some_and(|x| x.text == t[1]) && x.trim() != l.trim();
            let old = text::tokens(things.all().find(is)?);
            let keep = old.iter().map(|x| x.text.as_str()).filter(|x| kv(x).is_some_and(|k| matches!(k.0, "rot" | "color" | "temp") && val(k.0).is_none()));
            let line: Vec<&str> = t.iter().map(String::as_str).chain(keep).collect();
            Some(format!("power= is left from the lamp it was, so make it anew: `rm {}; {}`", t[1], line.join(" ")))
        }
        // a line only for a number or a strength that was sent
        "bloom" if msg.starts_with("unexpected '") => {
            let w = norm(t.get(1)?);
            let off = matches!(w.as_str(), "off" | "none" | "false" | "no" | "disabled" | "disable");
            match off {
                true if things.line("bloom") => Some("without it nothing glows: `rm bloom`".into()),
                true => Some("there is none in this scene: nothing glows without a bloom line".into()),
                false if number(&w).is_some() || matches!(w.as_str(), "on" | "true" | "yes") && val("strength").or(val("intensity")).or(val("amount")).is_some() => None,
                false => Some("what is brighter than threshold= glows, strength= is how much: both are numbers".into()),
            }
        }
        "clip" if msg == "unexpected 'off'" => Some(format!("to take the motion away: `rm {}`", t[1])),
        _ => None,
    }
}

/// A line whose first word is not Kiln's.
fn start(t: &[String], things: &Things) -> Option<Way> {
    let w = norm(t.first()?);
    let rest = &t[1..];
    // `Table pos=1,0,0`: a thing by its name
    let known = kiln_lang::keys::shape(&t[0]).is_some() || matches!(w.as_str(), "add" | "import" | "save" | "undo" | "rm" | "fix");
    if !known && !rest.is_empty() && rest.iter().all(|x| kv(x).is_some()) {
        let of = kinds(&text::unquote(&t[0]), things);
        if let Some(kw) = of.first() {
            return Some(Way { new: [kw.to_string()].into_iter().chain(t.iter().cloned()).collect(), why: (of.len() > 1).then_some("more than one thing has this name") });
        }
    }
    let bare = rest.first().filter(|x| kv(x).is_none());
    let line = |why: Option<&'static str>, head: &str, rest: &[String]| Some(Way { new: split(head).into_iter().chain(rest.iter().cloned()).collect(), why });
    let val = |names: &[&str]| rest.iter().filter_map(|x| kv(x)).find(|k| names.contains(&norm(k.0).as_str())).map(|k| k.1.to_string());
    let amount = || bare.filter(|x| number(x).is_some()).cloned().or_else(|| val(&["amount", "strength", "intensity"]));
    const PICTURE: &str = "an effect on the finished picture";
    let effect = |op: &str, n: String| line(Some(PICTURE), &format!("comp {} {op} amount={n}", if op == "grain" { "Film" } else { "Edge" }), &[]);
    match w.as_str() {
        "sky" | "skybox" | "environment" | "env" | "hdri" | "hdr" => match bare {
            Some(b) if find(MOMENTS, b).is_some() => line(None, &format!("world time={}", find(MOMENTS, b)?), &rest[1..]),
            Some(b) if w == "sky" => line(None, &format!("world sky={b}"), &rest[1..]),
            Some(b) if b.contains(['.', ':']) => line(None, &format!("world hdri={b}"), &rest[1..]),
            None if !rest.is_empty() => line(None, "world", rest),
            _ => None,
        },
        "fog" | "mist" => match (bare.filter(|b| number(b).is_some()).cloned().or(val(&["density"])), rest.len()) {
            (Some(n), 1) if w == "fog" => line(None, &format!("world fog={n}"), &[]),
            _ => line(Some("fog= is its density per metre, 0.02 thin, 0.2 thick"), "world fog=0.05", &[]),
        },
        "sun" => match val(&["elevation"]) {
            Some(_) if rest.len() <= 2 => line(None, "world", rest),
            _ => match bare {
                Some(n) => line(Some("a sun is a lamp"), &format!("light {n} sun"), &rest[1..]),
                None => line(Some("a sun is a lamp"), "light Sun sun", rest),
            },
        },
        "bloom" if bare.is_some() || val(&["intensity", "amount"]).is_some() => {
            line(Some("what is brighter than threshold= glows"), &format!("bloom threshold=1 strength={}", amount()?), &[])
        }
        "vignette" => effect("vignette", amount()?),
        "grain" | "filmgrain" => effect("grain", amount()?),
        "post" | "grade" | "postprocess" | "effect" => effect("vignette", val(&["vignette"])?).or_else(|| effect("grain", val(&["grain"])?)),
        // `comp vignette 0.3`: the name is left out
        "comp" => {
            let op = bare.map(|b| norm(b)).filter(|b| matches!(b.as_str(), "vignette" | "grain"))?;
            let n = rest.get(1)?;
            effect(&op, number(n).map(|_| n.clone()).or_else(|| kv(n).map(|k| k.1.to_string()))?)
        }
        "lights" | "lighting" => match bare {
            Some(b) if three(b) => line(None, "add lights=main,soft,edge", &rest[1..]),
            Some(_) => line(Some("a main lamp, a soft one and one from behind"), "add lights=main,soft,edge", &rest[1..]),
            None => None,
        },
        "texture" | "surface" | "apply" if rest.get(1).is_some_and(|x| find(SURFACES, x).is_some() || picture(x)) => line(Some("a surface is a material"), "mat", rest),
        "add" => add(rest),
        _ => None,
    }
}

fn three(v: &str) -> bool {
    matches!(norm(v).as_str(), "threepoint" | "3point")
}

/// `add look=`, `add lights=`, `add mat=` with a word that belongs elsewhere.
fn add(rest: &[String]) -> Option<Way> {
    let (k, v) = kv(rest.first()?)?;
    let and = |w: Option<Way>| {
        w.map(|mut w| {
            w.new.extend(rest[1..].iter().cloned());
            w
        })
    };
    match norm(k).as_str() {
        "look" | "preset" | "style" => {
            // `golden_hour` is the look golden-hour
            let dash = text::unquote(v).to_lowercase().replace(['_', ' '], "-");
            let own = kiln_check::looks::get(&dash).is_ok();
            match () {
                _ if own && k == "look" => (dash != v).then(|| and(sure(format!("add look={dash}"))))?,
                _ if own => and(maybe("light and colours of a whole scene", format!("add look={dash}"))),
                _ => match grade(&norm(v)) {
                    Some((l, true)) => sure(format!("render look={l}")),
                    Some((l, false)) => maybe("the look of the picture", format!("render look={l}")),
                    None => match (find(MOMENTS, v), norm(v).as_str()) {
                        (Some(m), _) => maybe("the sun and sky of that moment", format!("world time={m}")),
                        (_, "overcast" | "cloudy") => maybe("a sky with clouds", "world sky=true clouds=overcast"),
                        _ => None,
                    },
                },
            }
        }
        "lights" | "light" | "lighting" => match () {
            _ if three(v) => and(sure("add lights=main,soft,edge")),
            _ if matches!(norm(v).as_str(), "studio" | "portrait" | "product") => and(maybe("a main lamp, a soft one and one from behind", "add lights=main,soft,edge")),
            _ => maybe("the sun and sky of that moment", format!("world time={}", find(MOMENTS, v)?)),
        },
        "mat" | "material" | "texture" | "surface" => {
            let id = find(SURFACES, v).map(|s| format!("polyhaven:{s}")).or(picture(v).then(|| v.to_string()))?;
            let name: String = id.split([':', '/']).next_back()?.split(['.', '_']).next()?.to_string();
            let name = name.get(..1)?.to_uppercase() + &name[1..];
            maybe("a surface is a material", format!("mat {name} tex={id}"))
        }
        _ => None,
    }
}

/// A look of `render look=`, and whether the word is just that.
fn grade(w: &str) -> Option<(&'static str, bool)> {
    Some(match w {
        "realistic" => ("realistic", true),
        "cinematic" => ("cinematic", true),
        "photorealistic" | "photoreal" | "realism" | "real" => ("realistic", false),
        "film" | "movie" | "filmlook" => ("cinematic", false),
        _ => return None,
    })
}

/// One word or key of a line.
fn one(kw: &str, i: usize, x: &str, t: &[String]) -> Option<Way> {
    let Some((k, v)) = kv(x) else {
        return match kw {
            "mat" => stuff(x).or_else(|| picture(x).then(|| maybe("a picture that repeats", format!("tex={x}")))?),
            "light" if i == 2 => find(LAMPS, x).and_then(sure).or_else(|| maybe("of the kinds point, spot, area and sun", find(LIKE, x)?)),
            _ => None,
        };
    };
    let w = norm(k);
    let val = |k: &[&str]| t.iter().filter_map(|x| kv(x)).find(|x| k.contains(&norm(x.0).as_str())).map(|x| x.1.to_string());
    if let Some(n) = unit(kw, k, v) {
        return sure(format!("{k}={n}"));
    }
    match (kw, w.as_str()) {
        ("mat", "type" | "kind" | "preset" | "material" | "look" | "surface" | "texture" | "tex" | "basetex" | "pattern" | "style") if word(v) => stuff(v),
        ("mat", "photo" | "image" | "picture" | "src" | "url" | "link" | "file" | "texfile" | "texture") => {
            maybe("a surface that repeats, size= metres across; base_tex= puts a picture on as it is", format!("tex={v}"))
        }
        ("mat", "base") if picture(v) => maybe("a picture that repeats", format!("tex={v}")),
        ("mat", "base" | "color" | "colour") if number(v).is_some_and(|x| (0.0..=1.0).contains(&x)) => sure(format!("{k}={v},{v},{v}")),
        ("mat", _) if k.ends_with("tex_xf") => {
            let n: Vec<&str> = v.split(',').collect();
            if n.iter().any(|x| number(x).is_none()) {
                return None;
            }
            const ORDER: &str = "x, y, turn, times across, times up";
            match n[..] {
                [a, b] => maybe(ORDER, format!("{k}=0,0,0,{a},{b}")),
                [x, y, a, b] => maybe(ORDER, format!("{k}={x},{y},0,{a},{b}")),
                _ => None,
            }
        }
        ("world", "sky" | "time" | "timeofday" | "daytime" | "preset" | "type") if word(v) => day(&w, v),
        ("world", "clouds") if yes(v) => maybe("few, broken, overcast, or the share of the sky", "clouds=broken"),
        ("world", "fog") if word(v) && !matches!(norm(v).as_str(), "off" | "none" | "false" | "no") => {
            let n = match norm(v).as_str() {
                "thin" | "light" | "low" | "subtle" => "0.01",
                "thick" | "dense" | "heavy" | "high" => "0.1",
                _ => "0.02",
            };
            maybe("its density per metre", format!("fog={n}"))
        }
        ("world", "elevation" | "sunelevation") => {
            let (up, side) = (number(v)?, val(&["azimuth", "sunazimuth"]));
            let new = format!("sun={v}{}", side.map(|a| format!(",{a}")).unwrap_or_default());
            // others write it in radians: 90 degrees are 1.57
            if up != 0.0 && up.abs() < 1.6 { maybe("degrees above the horizon, and direction, 0 north, 90 east", new) } else { sure(new) }
        }
        ("world", "azimuth" | "sunazimuth") if val(&["elevation", "sunelevation"]).is_some() => Some(Way { new: vec![], why: None }),
        ("light", "power") if t.get(2).is_some_and(|x| x == "sun") => {
            number(v).filter(|x| *x <= 20.0)?;
            maybe("a sun has no watts, 3 is a clear day", format!("strength={v}"))
        }
        ("light", "temp" | "temperature" | "color") if find(WARM, v).is_some() => maybe("in kelvin", find(WARM, v)?),
        ("light", "size") => {
            let (a, b) = v.split_once('x')?;
            (number(a).is_some() && number(b).is_some()).then(|| sure(format!("size={a},{b}")))?
        }
        ("render", "res" | "resolution") => {
            let n = v.replace([',', '*', '×'], "x");
            let two = n.split_once('x').is_some_and(|(a, b)| a.parse::<u32>().is_ok() && b.parse::<u32>().is_ok());
            match norm(v).as_str() {
                "hd" => maybe("width x height", "res=1280x720"),
                "2k" => maybe("width x height", "res=2560x1440"),
                "4k" => maybe("width x height", "res=3840x2160"),
                _ => find(SIZES, v).map(String::from).or((two && n != v).then_some(n)).and_then(|s| sure(format!("res={s}"))),
            }
        }
        ("render", "denoise" | "denoiser" | "denoising") => match norm(v).as_str() {
            "true" | "on" | "yes" => sure("denoise=oidn"),
            "false" | "no" | "none" => sure("denoise=off"),
            _ => None,
        },
        ("render", "tonemap" | "tonemapping" | "tonemapper") if matches!(norm(v).as_str(), "aces" | "filmic" | "agx" | "standard" | "khronos") => sure(format!("view={}", norm(v))),
        ("render", "engine") if matches!(v, "pt" | "fast") => sure(format!("mode={v}")),
        ("render", "mode") if norm(v) == "cycles" => sure("mode=pt"),
        ("render", "look") => grade(&norm(v)).filter(|g| g.0 != v).and_then(|g| maybe("the look of the picture", format!("look={}", g.0))),
        ("cam", "look") if v.split(',').count() == 3 => sure(format!("aim={v}")),
        ("cam", "look") => maybe("a point or a name to look at", format!("aim={v}")),
        ("bloom", "intensity" | "amount") => maybe("what is brighter than threshold= glows", format!("strength={v}")),
        _ => None,
    }
}

/// `world sky=sunset`, `time_of_day=golden_hour`.
fn day(k: &str, v: &str) -> Option<Way> {
    let m = find(MOMENTS, v);
    match (k, norm(v).as_str()) {
        ("time", _) => m.filter(|m| *m != v).and_then(|m| sure(format!("time={m}"))),
        _ if m.is_some() => sure(format!("time={}", m?)),
        // sun.rs says which moments there are
        ("timeofday" | "daytime", _) => sure(format!("time={v}")),
        (_, "overcast") => sure("sky=true clouds=overcast"),
        ("sky", "physical") => sure("sky=true"),
        (_, "cloudy" | "clouds" | "partlycloudy") => maybe("a sky with clouds", "sky=true clouds=broken"),
        (_, "blue" | "physical" | "nishita" | "hosek" | "preetham" | "clear" | "day" | "daylight" | "sunny" | "atmosphere") => maybe("a clear sky for the sun there is", "sky=true"),
        _ => None,
    }
}

/// A surface by its name.
fn stuff(w: &str) -> Option<Way> {
    if !word(w) {
        return None;
    }
    if let Some(m) = metal(w) {
        return sure(format!("base={m}"));
    }
    if let Some(id) = find(SURFACES, w) {
        return maybe("a scan of it", format!("tex=polyhaven:{id}"));
    }
    maybe("it is said in numbers", find(STUFF, w)?)
}

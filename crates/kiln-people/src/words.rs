//! The words that describe a person (`body=woman hair=bob,brown top=tee,white`), and what is taken when a word is missing:
//! someone, always the same one for the same seed.
use crate::fit::Wish;
use crate::geo::{normal, rnd, V};
use crate::person::{Ask, Detail};
use crate::skin::Look;
use crate::tone::TONES;
use crate::{hair, shoes, wear};

/// Hair, as light. Paler than it looks: light goes through many hairs, and each makes it stronger.
pub const HAIR: [(&str, V); 10] = [
    ("black", [0.011, 0.009, 0.008]),
    ("darkbrown", [0.027, 0.0175, 0.012]),
    ("brown", [0.055, 0.0335, 0.0205]),
    ("lightbrown", [0.118, 0.074, 0.044]),
    ("auburn", [0.088, 0.036, 0.018]),
    ("red", [0.175, 0.078, 0.036]),
    ("blonde", [0.340, 0.215, 0.100]),
    ("platinum", [0.560, 0.450, 0.300]),
    ("grey", [0.185, 0.180, 0.175]),
    ("white", [0.600, 0.590, 0.570]),
];

/// Dyed cloth and leather, as light: never as strong as a screen's colours.
pub const CLOTH: [(&str, V); 26] = [
    ("white", [0.68, 0.67, 0.65]),
    ("cream", [0.62, 0.55, 0.43]),
    ("beige", [0.44, 0.35, 0.25]),
    ("khaki", [0.33, 0.26, 0.16]),
    ("tan", [0.36, 0.22, 0.12]),
    ("camel", [0.40, 0.23, 0.10]),
    ("brown", [0.090, 0.045, 0.024]),
    ("lightgrey", [0.45, 0.45, 0.45]),
    ("grey", [0.19, 0.19, 0.195]),
    ("darkgrey", [0.055, 0.056, 0.060]),
    ("black", [0.014, 0.014, 0.016]),
    ("navy", [0.012, 0.018, 0.050]),
    ("blue", [0.035, 0.090, 0.300]),
    ("lightblue", [0.30, 0.43, 0.60]),
    ("denim", [0.050, 0.085, 0.165]),
    ("teal", [0.020, 0.130, 0.140]),
    ("green", [0.040, 0.170, 0.060]),
    ("darkgreen", [0.016, 0.052, 0.028]),
    ("olive", [0.095, 0.090, 0.035]),
    ("mustard", [0.480, 0.270, 0.035]),
    ("yellow", [0.650, 0.460, 0.060]),
    ("orange", [0.560, 0.170, 0.030]),
    ("red", [0.420, 0.030, 0.026]),
    ("burgundy", [0.110, 0.012, 0.020]),
    ("pink", [0.600, 0.270, 0.300]),
    ("purple", [0.110, 0.045, 0.190]),
];

/// The keys and what they take, for the catalog.
pub const KEYS: [(&str, &str); 22] = [
    ("body", "woman|man"),
    ("height", "metres, 1.4..2.15"),
    ("weight", "kilograms"),
    ("age", "years, 18..95"),
    ("skin", "porcelain|fair|light|olive|tan|brown|dark|deep"),
    ("hair", "long|shoulder|bob|pixie|short|side|swept|buzz|bald, with a colour: hair=bob,red (black darkbrown brown lightbrown auburn red blonde platinum grey white)"),
    ("eyes", "brown|hazel|green|blue|grey|amber|black"),
    ("beard", "none|stubble|short|full"),
    ("lips", "a colour: painted"),
    ("freckles", "0..1"),
    ("top", "tee|sweater, with a colour: top=tee,navy"),
    ("pants", "jeans|chinos|shorts, with a colour"),
    ("shoes", "sneakers|shoes|none, with a colour"),
    ("cloth", "true: top and pants are simulated, they swing and fold as the person moves"),
    ("face", "rest|smile|laugh|sad|angry|surprised, how much: face=smile,0.6"),
    ("chest", "girth in metres"),
    ("waist", "girth in metres"),
    ("hips", "girth in metres"),
    ("detail", "mid|near|far: near for a face that fills the picture, far for a crowd"),
    ("fingers", "true: a bone for each part of a finger (54 bones, not 24)"),
    ("own", "0..1.5: how far from the average (1)"),
    ("seed", "another person (the name decides)"),
];

/// Movements of the face that make an expression, on both sides of it.
const FACES: [(&str, &[(&str, f32)]); 6] = [
    ("rest", &[]),
    ("smile", &[("lip_corner_puller", 0.85), ("cheek_raiser", 0.55), ("lid_tightener", 0.15), ("dimpler", 0.2)]),
    ("laugh", &[("lip_corner_puller", 1.0), ("cheek_raiser", 0.8), ("upper_lip_raiser", 0.4), ("lower_lip_depressor", 0.35), ("jaw_drop", 0.35)]),
    ("sad", &[("lip_corner_depressor", 0.55), ("inner_brow_raiser", 0.7), ("brow_lowerer", 0.2), ("chin_raiser_b", 0.3)]),
    ("angry", &[("brow_lowerer", 0.95), ("lid_tightener", 0.5), ("upper_lid_raiser", 0.35), ("lip_tightener", 0.5), ("nose_wrinkler", 0.25)]),
    ("surprised", &[("inner_brow_raiser", 0.8), ("outer_brow_raiser", 0.8), ("upper_lid_raiser", 0.7), ("jaw_drop", 0.4)]),
];

fn list(names: impl IntoIterator<Item = &'static str>) -> String {
    names.into_iter().collect::<Vec<_>>().join(" ")
}

/// `#rrggbb` as light.
fn hex(v: &str) -> Option<V> {
    let h = v.strip_prefix('#').filter(|h| h.len() == 6)?;
    let mut c = [0.0; 3];
    for (k, c) in c.iter_mut().enumerate() {
        let s = f32::from(u8::from_str_radix(h.get(2 * k..2 * k + 2)?, 16).ok()?) / 255.0;
        *c = if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) };
    }
    Some(c)
}

/// The colour in the words after the kind: a name of `table`, `#rrggbb` (dyed like cloth when `dye`), or three numbers.
fn colour(key: &str, words: &[&str], table: &[(&'static str, V)], dye: bool) -> Result<Option<V>, String> {
    let bad = || format!("{key}={}: a colour is one of {}, #rrggbb or r,g,b", words.join(","), list(table.iter().map(|t| t.0)));
    match words {
        [] => Ok(None),
        [n] => {
            let n = plain(n);
            let own = table.iter().find(|t| t.0 == n).map(|t| t.1);
            own.or_else(|| hex(&n).map(|c| if dye { c.map(|c| 0.014 + 0.66 * c) } else { c })).map(Some).ok_or_else(bad)
        }
        [r, g, b] => {
            let n = [r, g, b].map(|v| v.trim().parse::<f32>().ok().filter(|v| (0.0..=1.0).contains(v)));
            match n {
                [Some(r), Some(g), Some(b)] => Ok(Some([r, g, b])),
                _ => Err(bad()),
            }
        }
        _ => Err(bad()),
    }
}

/// A number with or without its unit; lengths in centimetres are taken as such when they cannot be metres.
fn number(key: &str, v: &str, unit: &str, range: std::ops::RangeInclusive<f32>) -> Result<f32, String> {
    let w = v.trim().to_lowercase();
    let (n, k) = match unit {
        "m" if w.ends_with("cm") => (&w[..w.len() - 2], 0.01),
        "m" => (w.strip_suffix('m').unwrap_or(&w), 1.0),
        "" => (&w[..], 1.0),
        u => (w.strip_suffix(u).unwrap_or(&w), 1.0),
    };
    let x: f32 = n.trim().parse().map_err(|_| format!("{key}={v} is no number"))?;
    let x = x * if unit == "m" && k == 1.0 && x > 3.0 { 0.01 } else { k };
    if range.contains(&x) { Ok(x) } else { Err(format!("{key}={v}: {}..{}", range.start(), range.end())) }
}

/// A number that stands for a name, so that Mia is always the same Mia.
pub fn seed(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193)) % 1_000_000
}

/// The key a word stands for: `trousers` is `pants`.
pub fn key(k: &str) -> Option<&'static str> {
    const SAME: [(&str, &str); 13] =
        [("sex", "body"), ("gender", "body"), ("shirt", "top"), ("trousers", "pants"), ("bottom", "pants"), ("hairstyle", "hair"), ("eye", "eyes"), ("lipstick", "lips"), ("tall", "height"), ("expression", "face"), ("mood", "face"), ("hip", "hips"), ("tone", "skin")];
    let low = k.to_lowercase();
    let k = SAME.iter().find(|s| s.0 == low).map_or(low.as_str(), |s| s.1);
    KEYS.iter().find(|n| n.0 == k).map(|n| n.0)
}

/// The cuts of a piece, or the styles of hair.
fn kinds(key: &str) -> Vec<&'static str> {
    match key {
        "hair" => hair::names().chain(["none"]).collect(),
        "shoes" => shoes::SHOES.iter().map(|s| s.name).chain(["none"]).collect(),
        "top" | "pants" => wear::CUTS.iter().filter(|c| (c.kind == wear::Kind::Top) == (key == "top")).map(|c| c.name).collect(),
        _ => vec![],
    }
}
fn kind(key: &str, w: &str) -> Option<&'static str> {
    let w = w.trim().to_lowercase();
    kinds(key).into_iter().find(|n| *n == w || w.strip_suffix('s') == Some(*n))
}

/// Whether a word of a value is one of ours: a cut, a style, or a colour of the table it is looked up in.
pub fn known(k: &str, w: &str) -> bool {
    let n = plain(w);
    match key(k) {
        Some("hair") => kind("hair", w).is_some() || HAIR.iter().any(|c| c.0 == n),
        Some("lips") => LIPS.iter().any(|c| c.0 == n),
        Some(k @ ("top" | "pants" | "shoes")) => kind(k, w).is_some() || CLOTH.iter().any(|c| c.0 == n),
        _ => true,
    }
}

/// The words of someone with new ones over them. A colour alone keeps the cut or the style; hair keeps its colour in another
/// style, while another piece of clothing comes in its own.
pub fn over(old: &[(String, String)], new: &[(String, String)]) -> Result<Vec<(String, String)>, String> {
    let mut out = old.to_vec();
    for (k, v) in new {
        let k = key(k).ok_or_else(|| format!("a person has no {k}=; keys: {}", list(KEYS.map(|k| k.0))))?;
        let halves = |v: &str| -> (Option<String>, Vec<String>) {
            let (a, b): (Vec<&str>, Vec<&str>) = v.split(',').map(str::trim).filter(|w| !w.is_empty()).partition(|w| kind(k, w).is_some());
            (a.first().map(|w| w.to_string()), b.into_iter().map(str::to_string).collect())
        };
        let mut v = v.trim().to_string();
        let Some(was) = out.iter_mut().find(|o| o.0 == k) else {
            out.push((k.into(), v));
            continue;
        };
        if !kinds(k).is_empty() {
            let ((a, ca), (b, mut cb)) = (halves(&was.1), halves(&v));
            if cb.is_empty() && (k == "hair" || a.as_deref().and_then(|a| kind(k, a)) == b.as_deref().and_then(|b| kind(k, b))) {
                cb = ca;
            }
            v = b.or(a).into_iter().chain(cb).collect::<Vec<_>>().join(",");
        }
        was.1 = v;
    }
    Ok(out)
}

/// The name of a colour, or its three numbers.
fn called(c: V, table: &[(&'static str, V)]) -> String {
    table.iter().find(|t| (0..3).all(|k| (t.1[k] - c[k]).abs() < 1e-5)).map_or_else(|| format!("{:.2},{:.2},{:.2}", c[0], c[1], c[2]), |t| t.0.into())
}

/// One person in words, those that were chosen for them too; colours as they were asked for in `kv`.
pub fn says(a: &Ask, kv: &[(String, String)]) -> String {
    let said = |k: &str| kv.iter().find(|w| key(&w.0) == Some(k)).map(|w| w.1.split(',').map(str::trim).filter(|w| kind(k, w).is_none()).collect::<Vec<_>>().join(",")).filter(|c| !c.is_empty());
    let cloth = |k: &str, name: &str, c: Option<V>| said(k).or_else(|| Some(called(c?, &CLOTH))).map_or_else(|| name.to_string(), |c| format!("{name},{c}"));
    let tone = TONES.iter().find(|t| t.1 == a.look.tone).map_or("own", |t| t.0);
    let hair = if a.hair == "bald" { a.hair.clone() } else { format!("{},{}", a.hair, said("hair").unwrap_or_else(|| called(a.look.hair, &HAIR))) };
    let mut t = format!("{} of {:.0}, {:.2} m, {:.0} kg, skin={tone} hair={hair} eyes={} top={} pants={}", if a.wish.man { "man" } else { "woman" }, a.look.age, a.wish.height, a.wish.weight, a.eyes, cloth("top", a.top.0.name, a.top.1), cloth("pants", a.pants.0.name, a.pants.1));
    if let Some((s, c)) = a.shoes {
        t += &format!(" shoes={}", cloth("shoes", s.name, c));
    }
    if a.look.beard > 0.0 {
        t += if a.look.beard > 0.01 { " beard=full" } else { " beard=short" };
    }
    t
}

/// How a name of a colour is looked up: no gaps, one spelling.
fn plain(n: &str) -> String {
    n.trim().to_lowercase().replace(['_', '-', ' '], "").replace("gray", "grey").replace("blond", "blonde").replace("blondee", "blonde")
}

/// Painted lips.
const LIPS: [(&str, V); 5] = [("red", [0.45, 0.03, 0.04]), ("pink", [0.52, 0.16, 0.20]), ("nude", [0.42, 0.19, 0.15]), ("berry", [0.20, 0.02, 0.05]), ("coral", [0.55, 0.14, 0.09])];

/// Reads the words. Those that are missing are chosen for `name`.
///
/// ```
/// let kv = |s: &str| s.split(' ').filter_map(|w| w.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
/// let a = kiln_people::words::ask("Mia", &kv("body=woman height=168cm hair=bob,red top=tee,navy")).unwrap();
/// assert!(!a.wish.man && a.wish.height == 1.68 && a.hair == "bob" && a.top.0.name == "tee");
/// assert!(kiln_people::words::ask("Mia", &kv("hair=mohawk")).unwrap_err().contains("long shoulder bob"));
/// assert!(kiln_people::words::ask("Mia", &kv("hat=cap")).unwrap_err().contains("keys:"));
/// ```
pub fn ask(name: &str, kv: &[(String, String)]) -> Result<Ask, String> {
    let mut w: std::collections::HashMap<&str, &str> = Default::default();
    for (k, v) in kv {
        let k = key(k).ok_or_else(|| format!("a person has no {k}=; keys: {}", list(KEYS.map(|k| k.0))))?;
        w.insert(k, v.trim());
    }
    let get = |k: &str| w.get(k).copied().filter(|v| !v.is_empty());
    let parts = |k: &str| -> Vec<&str> { get(k).map_or(vec![], |v| v.split(',').map(str::trim).collect()) };
    let seed = get("seed").map_or(Ok(seed(name)), |s| s.parse::<u32>().map_err(|_| format!("seed={s}: a whole number")))?;
    let r = |k: u32| rnd(seed, k, 401);
    let pick = |k: u32, of: &[&'static str]| of[((r(k) * of.len() as f32) as usize).min(of.len() - 1)];
    let man = match get("body").map(str::to_lowercase).as_deref() {
        Some("woman" | "female" | "f" | "she") => false,
        Some("man" | "male" | "m" | "he") => true,
        Some(b) => return Err(format!("body={b}: woman or man")),
        None => r(1) < 0.5,
    };
    let height = get("height").map_or(Ok(if man { 1.77 } else { 1.65 } + 0.060 * normal(seed, 2, 401).clamp(-1.8, 1.8)), |v| number("height", v, "m", 1.4..=2.15))?;
    let mass = if man { 23.6 } else { 21.8 } + 2.2 * normal(seed, 3, 401).clamp(-1.3, 2.0);
    let weight = get("weight").map_or(Ok(height * height * mass), |v| number("weight", v, "kg", 35.0..=220.0))?;
    let age = get("age").map_or(Ok((21.0 + 34.0 * r(4) * r(4).sqrt()).round()), |v| number("age", v, "", 18.0..=95.0)).map_err(|e| if get("age").is_some_and(|a| a.parse::<f32>().is_ok_and(|a| a < 18.0)) { e + ": only grown-ups can be made" } else { e })?;
    let girth = |k: &str| get(k).map(|v| number(k, v, "m", 0.45..=1.9)).transpose();
    let tone = match parts("skin")[..] {
        [] => TONES[((r(5) * TONES.len() as f32) as usize).min(TONES.len() - 1)].1,
        [n] => TONES.iter().find(|t| t.0 == match n.to_lowercase().as_str() { "medium" => "olive".into(), "pale" => "fair".into(), "black" => "dark".into(), n => n.to_string() }).ok_or_else(|| format!("skin={n}: {}", list(TONES.map(|t| t.0))))?.1,
        [m, b] => [number("skin", m, "", 0.001..=0.5)?, number("skin", b, "", 0.001..=0.1)?],
        _ => return Err(format!("skin={}: a name, or the shares of pigment and blood", get("skin").unwrap_or_default())),
    };
    // hair: a style and a colour, in any order
    let (mut style, mut paint) = (None, vec![]);
    for p in parts("hair") {
        let low = p.to_lowercase();
        let low = if low == "none" { "bald" } else { low.as_str() };
        match hair::names().find(|n| *n == low) {
            Some(n) if style.is_none() => style = Some(n),
            _ => paint.push(p),
        }
    }
    let colours = HAIR.map(|h| h.0);
    let shade = colour("hair", &paint, &HAIR, false).map_err(|e| if style.is_none() && paint.len() == 1 { format!("hair={}: {}; colours: {}", paint[0], list(hair::names()), list(colours)) } else { e })?;
    let style = style.unwrap_or_else(|| pick(6, if man { &["short", "side", "swept", "buzz"] } else { &["long", "shoulder", "bob", "pixie"] }));
    let shade = shade.unwrap_or_else(|| {
        // dark skin has dark hair; it turns grey from forty on, and white in the end
        let n = if tone[0] > 0.035 { pick(7, &["black", "black", "darkbrown"]) } else { pick(7, &["black", "darkbrown", "darkbrown", "brown", "brown", "lightbrown", "auburn", "blonde", "red"]) };
        let c = HAIR.iter().find(|h| h.0 == n).map_or(HAIR[1].1, |h| h.1);
        let years = |from: f32, to: f32| ((age - from) / (to - from)).clamp(0.0, 1.0);
        let grey = crate::geo::mix(c, HAIR[8].1, (years(40.0, 72.0) * (0.5 + r(8))).min(1.0));
        crate::geo::mix(grey, HAIR[9].1, years(66.0, 90.0) * r(8))
    });
    let eyes = match get("eyes").map(str::to_lowercase) {
        Some(e) if ["brown", "hazel", "green", "blue", "grey", "amber", "black"].contains(&e.as_str()) => e,
        Some(e) => return Err(format!("eyes={e}: brown hazel green blue grey amber black")),
        None => if tone[0] > 0.02 || shade[0] < 0.012 { "brown" } else { pick(9, &["brown", "brown", "hazel", "green", "blue", "blue", "grey"]) }.into(),
    };
    let (stubble, beard) = match get("beard").map(str::to_lowercase).as_deref() {
        Some("none" | "shaved" | "no") => (if man { 0.12 } else { 0.0 }, 0.0),
        Some("stubble") => (0.9, 0.0),
        Some("short") => (0.5, 0.007),
        Some("full" | "long") => (0.5, 0.024),
        Some(b) => return Err(format!("beard={b}: none stubble short full")),
        None => (if man { 0.12 + 0.75 * r(10) } else { 0.0 }, 0.0),
    };
    let lips = colour("lips", &parts("lips"), &LIPS, false)?;
    // a piece and its colour
    let piece = |k: &'static str, usual: &'static str| -> Result<(&'static str, Option<V>), String> {
        let p = parts(k);
        let names = kinds(k);
        let own = p.first().and_then(|p| kind(k, p));
        match (own, p.len()) {
            (_, 0) => Ok((usual, None)),
            (Some(n), _) => Ok((n, colour(k, &p[1..], &CLOTH, true)?)),
            // the colour alone
            (None, 1 | 3) => match colour(k, &p, &CLOTH, true) {
                Ok(c) => Ok((usual, c)),
                Err(_) => Err(format!("{k}={}: {}, each with a colour ({k}={usual},navy)", get(k).unwrap_or_default(), list(names))),
            },
            _ => Err(format!("{k}={}: {}, each with a colour ({k}={usual},navy)", get(k).unwrap_or_default(), list(names))),
        }
    };
    let dyed = |k: u32, of: &[&'static str]| { let n = pick(k, of); CLOTH.iter().find(|c| c.0 == n).map(|c| c.1) };
    let cut = |(n, c): (&'static str, Option<V>)| wear::cut(n).map(|k| (k, c)).ok_or_else(|| format!("no cut {n}"));
    let mut top = cut(piece("top", if r(11) < 0.72 { "tee" } else { "sweater" })?)?;
    let mut pants = cut(piece("pants", if r(12) < 0.62 { "jeans" } else { "chinos" })?)?;
    top.1 = top.1.or_else(|| dyed(13, &["white", "white", "lightgrey", "grey", "black", "navy", "olive", "burgundy", "teal", "mustard", "lightblue", "cream", "darkgreen", "pink"]));
    if pants.0.name != "jeans" {
        pants.1 = pants.1.or_else(|| dyed(14, &["khaki", "beige", "navy", "olive", "darkgrey", "black"]));
    }
    let (n, c) = piece("shoes", if r(15) < 0.8 { "sneakers" } else { "shoes" })?;
    let on_feet = shoes::shoe(n).map(|s| (s, c));
    let mut face = vec![];
    if let [n, k @ ..] = &parts("face")[..] {
        let k = k.first().map_or(Ok(1.0), |k| number("face", k, "", 0.0..=1.5))?;
        let (_, moves) = FACES.iter().find(|f| f.0 == n.to_lowercase()).ok_or_else(|| format!("face={n}: {}", list(FACES.map(|f| f.0))))?;
        let both = |n: &str| if n == "jaw_drop" || n.starts_with("chin_") { vec![n.to_string()] } else { vec![format!("{n}_l"), format!("{n}_r")] };
        face = moves.iter().flat_map(|(n, v)| both(n).into_iter().map(move |n| (n, v * k))).collect();
    }
    let detail = match get("detail").map(str::to_lowercase).as_deref() {
        None | Some("mid") => Detail::MID,
        Some("near" | "high") => Detail::NEAR,
        Some("far" | "low") => Detail::FAR,
        Some(d) => return Err(format!("detail={d}: near mid far")),
    };
    let on = |k: &str| matches!(get(k), Some("true" | "on" | "yes" | "1"));
    Ok(Ask {
        wish: Wish { man, height, weight, chest: girth("chest")?, waist: girth("waist")?, hips: girth("hips")?, seed, own: get("own").map_or(Ok(1.0), |v| number("own", v, "", 0.0..=1.5))? },
        look: Look { tone, seed, age, man, freckles: get("freckles").map_or(Ok(0.0), |v| number("freckles", v, "", 0.0..=1.0))?, stubble, beard, hair: shade, hairy: if style == "bald" { 0.25 } else { 1.0 }, lipstick: if lips.is_some() { 0.8 } else { 0.0 }, lips: lips.unwrap_or([0.45, 0.06, 0.07]) },
        eyes,
        hair: style.into(),
        top,
        pants,
        shoes: on_feet,
        face,
        detail,
        fingers: on("fingers"),
        moving: on("cloth"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(s: &str) -> Vec<(String, String)> {
        s.split(' ').filter_map(|w| w.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect()
    }

    #[test]
    fn a_name_is_always_the_same_person_and_another_name_another() {
        let of = |n: &str| ask(n, &[]).unwrap();
        assert_eq!(format!("{:?}", of("Mia")), format!("{:?}", of("Mia")));
        assert_ne!(format!("{:?}", of("Mia").wish), format!("{:?}", of("Lea").wish));
        // nobody without a top and trousers, whoever it is
        for i in 0..200 {
            let a = of(&format!("P{i}"));
            assert!(a.top.0.kind == wear::Kind::Top && a.pants.0.kind == wear::Kind::Trousers);
            assert!((1.4..2.1).contains(&a.wish.height) && (18.0..60.0).contains(&a.look.age), "{a:?}");
            assert!((17.0..30.0).contains(&(a.wish.weight / a.wish.height / a.wish.height)), "{a:?}");
        }
    }

    #[test]
    fn words_are_read_in_any_order_and_wrong_ones_say_what_is_right() {
        let a = ask("A", &kv("hair=blonde,long sex=female top=navy pants=jeans,black shoes=none weight=58kg height=1.70m")).unwrap();
        assert!(a.hair == "long" && a.look.hair == HAIR[6].1 && !a.wish.man && a.shoes.is_none());
        assert_eq!((a.top.1, a.pants.1, a.wish.weight), (Some([0.012, 0.018, 0.050]), Some([0.014, 0.014, 0.016]), 58.0));
        let e = |s: &str| ask("A", &kv(s)).unwrap_err();
        for (s, has) in [("top=none", "tee sweater"), ("pants=none", "jeans chinos shorts"), ("age=12", "grown-ups"), ("height=3", "1.4..2.15"), ("skin=blue", "porcelain fair"), ("top=tee,shiny", "white cream"), ("hair=curly", "bald"), ("face=joy", "smile")] {
            assert!(e(s).contains(has), "{s}: {}", e(s));
        }
        assert_eq!(ask("A", &kv("top=tee,#ffffff")).unwrap().top.1, Some([0.014 + 0.66; 3]));
    }

    #[test]
    fn new_words_change_only_what_they_name() {
        let o = |old: &str, new: &str| over(&kv(old), &kv(new)).unwrap().into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
        assert_eq!(o("hair=bob,brown top=tee,navy age=31", "top=red"), "hair=bob,brown top=tee,red age=31");
        assert_eq!(o("hair=bob,brown", "hair=long"), "hair=long,brown");
        assert_eq!(o("hair=brown,bob", "hair=red"), "hair=bob,red");
        assert_eq!(o("top=tee,navy", "top=sweater"), "top=sweater");
        assert_eq!(o("top=tee,navy", "top=tee"), "top=tee,navy");
        assert_eq!(o("skin=tan", "skin=fair shoes=none"), "skin=fair shoes=none");
        assert!(over(&[], &kv("hat=cap")).unwrap_err().contains("keys:"));
        // and are told as they were said
        let w = kv("body=woman age=40 top=tee,#40e0d0 pants=navy");
        let t = says(&ask("A", &w).unwrap(), &w);
        assert!(t.starts_with("woman of 40, ") && t.contains(" top=tee,#40e0d0 ") && t.contains(",navy "), "{t}");
    }

    #[test]
    fn every_face_moves_what_the_model_has() {
        let Some(m) = crate::get::for_test() else { return };
        for (name, _) in FACES {
            for (n, _) in ask("A", &kv(&format!("face={name}"))).unwrap().face {
                assert!(m.pull(&mut m.rest.clone(), &n, 0.0), "{name}: the model has no {n}");
            }
        }
    }
}

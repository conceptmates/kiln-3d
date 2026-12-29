//! What a line is about: one table says for every kind of statement how its lines are told apart. Edits, `rm`, "what
//! changed since" and the writer of scene files ([`crate::filetext`]) all go by it, so a new kind needs one row here.
use crate::edit::{self, split_kv as kv, unquote, Tok};

/// How the lines of one kind of statement are told apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// One line in a file: `world`.
    One,
    /// By name; kinds of one name space share their names: `light Key` and `obj Key` are the same thing.
    Named(&'static str),
    /// One line for each thing: `body Ball ..`.
    On,
    /// Several lines for one thing, told apart by the third word: `force P vortex`, `move Cam orbit`, `rule P size=..`;
    /// coats of `strands` by their `near=`, the `wave` lines of a sea by their order.
    Many,
    Extra,
    Track,
    Geo,
    Comp,
    /// `pose Rig.arm frame=N`: one for each frame.
    Pose,
    /// `con Cam track_to`: one for each kind.
    Con,
}

/// Every kind of statement. A kind that is missing here cannot be changed or removed by an edit
/// (the test below walks the grammar).
pub const SHAPES: &[(&str, Shape)] = &[
    ("kiln", Shape::One),
    ("scene", Shape::One),
    ("timeline", Shape::One),
    ("render", Shape::One),
    ("bloom", Shape::One),
    ("world", Shape::One),
    ("physics", Shape::One),
    ("seq", Shape::One),
    ("extra", Shape::Extra),
    ("ramp", Shape::Named("ramp")),
    ("mat", Shape::Named("mat")),
    ("shader", Shape::Named("shader")),
    ("paint", Shape::Named("paint")),
    ("mesh", Shape::Named("mesh")),
    ("tex", Shape::Named("tex")),
    ("obj", Shape::Named("obj")),
    ("light", Shape::Named("obj")),
    ("cam", Shape::Named("obj")),
    ("skin", Shape::Named("skin")),
    ("clip", Shape::Named("clip")),
    ("shot", Shape::Named("shot")),
    ("lineart", Shape::Named("lineart")),
    ("tune", Shape::Named("tune")),
    ("code", Shape::Named("code")),
    // strips and sounds share one name space (crate::seq)
    ("strip", Shape::Named("strip")),
    ("sound", Shape::Named("strip")),
    ("track", Shape::Track),
    ("geo", Shape::Geo),
    ("comp", Shape::Comp),
    ("bone", Shape::On),
    ("ik", Shape::On),
    ("pose", Shape::Pose),
    ("con", Shape::Con),
    ("body", Shape::On),
    ("cloth", Shape::On),
    ("joint", Shape::On),
    ("particles", Shape::On),
    ("smoke", Shape::On),
    ("liquid", Shape::On),
    ("water", Shape::On),
    ("float", Shape::On),
    ("force", Shape::Many),
    ("rule", Shape::Many),
    ("wave", Shape::Many),
    ("move", Shape::Many),
    ("strands", Shape::Many),
];

/// The row of a (canonical) keyword.
///
/// ```
/// use kiln_lang::keys::{shape, Shape};
/// assert_eq!(shape("body"), Some(Shape::On));
/// assert_eq!(shape("undo"), None);
/// ```
pub fn shape(kw: &str) -> Option<Shape> {
    SHAPES.iter().find(|s| s.0 == kw).map(|s| s.1)
}

/// Canonical statement keyword (lowercase, aliases resolved).
///
/// ```
/// assert_eq!(kiln_lang::keys::keyword("Camera"), "cam");
/// ```
pub fn keyword(w: &str) -> String {
    edit::keyword(w)
        .map(str::to_string)
        .unwrap_or_else(|| w.to_lowercase())
}

/// Name space of an entity keyword (objects, lights and cameras share one).
///
/// ```
/// assert_eq!(kiln_lang::keys::namespace("light"), Some("obj"));
/// assert_eq!(kiln_lang::keys::namespace("world"), None);
/// ```
pub fn namespace(kw: &str) -> Option<&'static str> {
    match shape(kw) {
        Some(Shape::Named(ns)) => Some(ns),
        _ => None,
    }
}

/// What a line is about: edits replace the line with the same key.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    Single(String),
    Ent(&'static str, String),
    Extra(String),
    Track(String, String),
    /// `geo <obj> <node>=<kind>` (node) or `geo <obj> <recipe>` (node `*`).
    Geo(String, String),
    /// `comp <node> <op> ...`: one compositor node.
    Comp(String),
    /// `bone|pose|ik|con <target> ...`: a rig line; the third part is the frame of a bone key
    /// (`pose ... frame=N`) or the kind of a `con` (one per kind and owner), else empty. Also the other lines a thing
    /// has once ([`Shape::On`]).
    Rig(String, String, String),
}

/// Key of a tokenised line.
///
/// ```
/// use kiln_lang::{edit::tokens, keys::*};
/// assert_eq!(key(&tokens("cam Main lens=35")), Some(Key::Ent("obj", "Main".into())));
/// assert_eq!(key(&tokens("track focus Camera.focus linear 0:4")), Some(Key::Track("focus".into(), "Camera.focus".into())));
/// assert_eq!(key(&tokens("render mode=fast")), Some(Key::Single("render".into())));
/// assert_eq!(key(&tokens("paint hit splat on=Crate")), Some(Key::Ent("paint", "hit".into())));
/// assert_eq!(key(&tokens("shader wood(scale=1, dark=#210) { rough = scale }")), Some(Key::Ent("shader", "wood".into())));
/// assert_eq!(key(&tokens("pose Rig.arm frame=10.0 rot=0,0,9")), Some(Key::Rig("pose".into(), "Rig.arm".into(), "10".into())));
/// assert_eq!(key(&tokens("con Cam track_to target=Rig")), Some(Key::Rig("con".into(), "Cam".into(), "track_to".into())));
/// assert_eq!(key(&tokens("body Ball active mass=2")), Some(Key::Rig("body".into(), "Ball".into(), "".into())));
/// // several lines of one thing: see [`part`]
/// assert_eq!(key(&tokens("move Cam orbit of=Ball")), None);
/// ```
pub fn key(t: &[Tok]) -> Option<Key> {
    let kw = keyword(&t.first()?.text);
    let arg = |i: usize| {
        t.get(i)
            .filter(|x| kv(&x.text).is_none())
            .map(|x| unquote(&x.text))
    };
    Some(match shape(&kw)? {
        Shape::One => Key::Single(kw),
        // `shader wood(scale=1) { .. }`
        Shape::Named("shader") => Key::Ent("shader", arg(1)?.split(['(', '{']).next()?.to_string()),
        Shape::Named(ns) => Key::Ent(ns, arg(1)?),
        Shape::On => Key::Rig(kw, arg(1)?, String::new()),
        Shape::Many => return None,
        Shape::Extra => Key::Extra(arg(1)?),
        Shape::Track => Key::Track(arg(1)?, arg(2)?),
        Shape::Geo => {
            let node = match t.get(2).map(|x| kv(&x.text)) {
                Some(Some((n, _))) => n.to_string(),
                _ => "*".to_string(),
            };
            Key::Geo(arg(1)?, node)
        }
        Shape::Comp => Key::Comp(arg(1)?),
        Shape::Pose => {
            let frame = t.iter().skip(2).find_map(|x| match kv(&x.text) {
                Some(("frame", v)) => Some(
                    v.parse::<f64>()
                        .map(edit::short)
                        .unwrap_or_else(|_| v.to_string()),
                ),
                _ => None,
            });
            Key::Rig(kw, arg(1)?, frame.unwrap_or_default())
        }
        Shape::Con => Key::Rig(kw, arg(1)?, arg(2).unwrap_or_default()),
    })
}

/// (keyword, thing, which) of a line of which a thing may have several: `force P vortex ..` is
/// `("force", "P", "vortex")`; a rule goes by what it sets, a coat of strands by where it grows.
///
/// ```
/// let of = |l: &str| kiln_lang::keys::part(l).map(|p| p.2);
/// assert_eq!(of("rule P size = size*2; glow = 1").as_deref(), Some("size"));
/// assert_eq!(of("move Cam orbit of=Ball").as_deref(), Some("orbit"));
/// assert_eq!(of("strands Fox count=24 near=0,-1.0,0,0.2").as_deref(), Some("near=0,-1,0,0.2"));
/// assert_eq!(of("strands Fox count=60000").as_deref(), Some(""));
/// assert_eq!(of("wave Sea height=6").as_deref(), Some(""));
/// assert_eq!(of("obj Ball pos=0,0,0"), None);
/// ```
pub fn part(line: &str) -> Option<(String, String, String)> {
    let t = edit::tokens(line);
    let kw = keyword(&t.first()?.text);
    if shape(&kw) != Some(Shape::Many) {
        return None;
    }
    // any word of a wave means the wave: they go by their order
    if kw == "wave" {
        return Some((kw, unquote(&t.get(1)?.text), String::new()));
    }
    if kw == "strands" {
        let near = t.iter().find_map(|x| kv(&x.text).filter(|k| k.0 == "near"));
        let num = |v: &str| v.trim().parse().map_or(v.to_string(), edit::short);
        let near = near.map(|k| k.1.split(',').map(num).collect::<Vec<_>>().join(","));
        let near = near.map_or(String::new(), |v| format!("near={v}"));
        return Some((kw, unquote(&t.get(1)?.text), near));
    }
    let sub = t.get(2).map_or("", |x| x.text.as_str());
    // `size = ..`, also `vel += ..`
    let sub = sub.split('=').next().unwrap_or("");
    let sub = sub.trim_end_matches(['+', '-', '*', '/']).to_lowercase();
    Some((kw, unquote(&t.get(1)?.text), sub))
}

/// The `.kiln` spelling of a key, for `rm` lines.
///
/// ```
/// use kiln_lang::keys::*;
/// assert_eq!(rm_line(&Key::Ent("obj", "A B".into())), "rm obj \"A B\"");
/// ```
pub fn rm_line(k: &Key) -> String {
    match k {
        Key::Single(s) => format!("rm {s}"),
        Key::Ent(ns, n) => format!("rm {ns} {}", quote(n)),
        Key::Extra(n) => format!("rm extra {}", quote(n)),
        Key::Track(c, t) => format!("rm track {} {}", quote(c), quote(t)),
        Key::Geo(o, _) => format!("rm geo {}", quote(o)),
        Key::Comp(n) => format!("rm comp {}", quote(n)),
        Key::Rig(kw, t, sub) if kw == "pose" && !sub.is_empty() => {
            format!("rm pose {} frame={sub}", quote(t))
        }
        Key::Rig(kw, t, sub) if kw == "con" && !sub.is_empty() => {
            format!("rm con {} {sub}", quote(t))
        }
        Key::Rig(kw, t, _) => format!("rm {kw} {}", quote(t)),
    }
}

/// Quote a name when it is not a plain word.
///
/// ```
/// assert_eq!(kiln_lang::keys::quote("Cube.001"), "Cube.001");
/// assert_eq!(kiln_lang::keys::quote("a b"), "\"a b\"");
/// ```
pub fn quote(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | ':' | '/'));
    if plain {
        return s.to_string();
    }
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_line_has_a_row() {
        for s in crate::schema::SCHEMAS.iter() {
            assert!(
                shape(s.kw).is_some(),
                "`{}` lines have no key: add a row to SHAPES",
                s.kw
            );
        }
    }
}

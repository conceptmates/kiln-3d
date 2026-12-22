//! `.kiln` lines for edits: tokenising, line keys and merging an edit line into an existing one
//! (keys given replace, others stay; `key+=v` adds). The lexer, key schema and merge come from
//! `kiln_lang::edit`; this module adds the server's line keys (`Key`) and statement splitting.

pub use kiln_lang::edit::Tok;

/// Split a line into tokens (`kiln_lang::edit::tokens`, lenient).
///
/// ```
/// let t = kiln_mcp::text::tokens("obj \"A B\" pos = 1, 2,3 # note");
/// let v: Vec<&str> = t.iter().map(|t| t.text.as_str()).collect();
/// assert_eq!(v, vec!["obj", "\"A B\"", "pos=1,2,3"]);
/// ```
pub fn tokens(line: &str) -> Vec<Tok> {
    kiln_lang::edit::tokens(line)
}

/// Strip quotes and escapes from a word.
///
/// ```
/// assert_eq!(kiln_mcp::text::unquote("\"a \\\"b\\\"\""), "a \"b\"");
/// assert_eq!(kiln_mcp::text::unquote("plain"), "plain");
/// ```
pub fn unquote(t: &str) -> String {
    kiln_lang::edit::unquote(t)
}

/// Split `key=value` at the first `=` outside quotes and brackets.
///
/// ```
/// assert_eq!(kiln_mcp::text::kv("pos=1,2,3"), Some(("pos", "1,2,3")));
/// assert_eq!(kiln_mcp::text::kv("\"a=b\""), None);
/// ```
pub fn kv(t: &str) -> Option<(&str, &str)> {
    kiln_lang::edit::split_kv(t)
}

/// Canonical statement keyword (lowercase, aliases resolved).
///
/// ```
/// assert_eq!(kiln_mcp::text::keyword("Camera"), "cam");
/// ```
pub fn keyword(w: &str) -> String {
    kiln_lang::edit::keyword(w)
        .map(str::to_string)
        .unwrap_or_else(|| w.to_lowercase())
}

/// Name space of an entity keyword (objects, lights and cameras share one).
///
/// ```
/// assert_eq!(kiln_mcp::text::namespace("light"), Some("obj"));
/// assert_eq!(kiln_mcp::text::namespace("world"), None);
/// ```
pub fn namespace(kw: &str) -> Option<&'static str> {
    Some(match kw {
        "obj" | "light" | "cam" => "obj",
        "ramp" => "ramp",
        "mat" => "mat",
        "mesh" => "mesh",
        "skin" => "skin",
        "clip" => "clip",
        "shot" => "shot",
        "lineart" => "lineart",
        "code" => "code",
        // sequencer strips and sounds share one name space (kiln_lang::seq)
        "strip" | "sound" => "strip",
        _ => return None,
    })
}

/// Singleton statements (at most one line each).
pub const SINGLES: [&str; 7] = [
    "kiln", "scene", "timeline", "render", "bloom", "world", "seq",
];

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
    /// (`pose ... frame=N`) or the kind of a `con` (one per kind and owner), else empty.
    Rig(String, String, String),
}

/// Key of a tokenised line.
///
/// ```
/// use kiln_mcp::text::*;
/// assert_eq!(key(&tokens("cam Main lens=35")), Some(Key::Ent("obj", "Main".into())));
/// assert_eq!(key(&tokens("track focus Camera.focus linear 0:4")), Some(Key::Track("focus".into(), "Camera.focus".into())));
/// assert_eq!(key(&tokens("render mode=fast")), Some(Key::Single("render".into())));
/// assert_eq!(key(&tokens("pose Rig.arm frame=10.0 rot=0,0,9")), Some(Key::Rig("pose".into(), "Rig.arm".into(), "10".into())));
/// assert_eq!(key(&tokens("con Cam track_to target=Rig")), Some(Key::Rig("con".into(), "Cam".into(), "track_to".into())));
/// ```
pub fn key(t: &[Tok]) -> Option<Key> {
    let kw = keyword(&t.first()?.text);
    let arg = |i: usize| {
        t.get(i)
            .filter(|x| kv(&x.text).is_none())
            .map(|x| unquote(&x.text))
    };
    if SINGLES.contains(&kw.as_str()) {
        return Some(Key::Single(kw));
    }
    if kw == "extra" {
        return Some(Key::Extra(arg(1)?));
    }
    if kw == "track" {
        return Some(Key::Track(arg(1)?, arg(2)?));
    }
    if kw == "geo" {
        let node = match t.get(2).map(|x| kv(&x.text)) {
            Some(Some((n, _))) => n.to_string(),
            _ => "*".to_string(),
        };
        return Some(Key::Geo(arg(1)?, node));
    }
    if kw == "comp" {
        return Some(Key::Comp(arg(1)?));
    }
    if matches!(kw.as_str(), "bone" | "pose" | "ik" | "con") {
        let sub = match kw.as_str() {
            "pose" => t
                .iter()
                .skip(2)
                .find_map(|x| match kv(&x.text) {
                    Some(("frame", v)) => Some(
                        v.parse::<f64>()
                            .map(short)
                            .unwrap_or_else(|_| v.to_string()),
                    ),
                    _ => None,
                })
                .unwrap_or_default(),
            "con" => arg(2).unwrap_or_default(),
            _ => String::new(),
        };
        return Some(Key::Rig(kw, arg(1)?, sub));
    }
    Some(Key::Ent(namespace(&kw)?, arg(1)?))
}

/// The `.kiln` spelling of a key, for `rm` lines.
///
/// ```
/// use kiln_mcp::text::*;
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
/// assert_eq!(kiln_mcp::text::quote("Cube.001"), "Cube.001");
/// assert_eq!(kiln_mcp::text::quote("a b"), "\"a b\"");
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

/// Shortest decimal for an edit result (6 places max, no `-0`).
///
/// ```
/// assert_eq!(kiln_mcp::text::short(0.1 + 0.2), "0.3");
/// assert_eq!(kiln_mcp::text::short(-0.0), "0");
/// ```
pub fn short(x: f64) -> String {
    kiln_lang::edit::short(x)
}

/// Merge an edit line into the existing line with the same key (`kiln_lang::edit::patch_line`):
/// positional words are replaced when the edit gives any beyond the name; keys the edit names
/// replace the existing ones (aliases resolved); `key+=v` adds (pos/rot default 0, scale 1).
/// A different keyword (`light X` over `obj X`) replaces the whole line.
///
/// ```
/// use kiln_mcp::text::merge;
/// let old = "obj Bottle mesh=Bottle pos=-0.35,0.55,0.9 rot=0,0,25";
/// assert_eq!(merge(old, "obj Bottle pos+=-0.1,0,0").unwrap(), "obj Bottle mesh=Bottle rot=0,0,25 pos=-0.45,0.55,0.9");
/// assert_eq!(merge(old, "obj Bottle location=0,0,1").unwrap(), "obj Bottle mesh=Bottle rot=0,0,25 pos=0,0,1");
/// assert!(merge(old, "obj Bottle lens+=1").is_err());
/// ```
pub fn merge(old: &str, edit: &str) -> Result<String, String> {
    let (o, e) = (tokens(old), tokens(edit));
    // geo and comp lines: the same head (recipe / node kind / comp op) keeps the other inputs
    let kw = |t: &[Tok]| t.first().map(|t| keyword(&t.text));
    if kw(&o) == kw(&e) && matches!(kw(&o).as_deref(), Some("geo" | "comp")) {
        return Ok(merge_geo(&o, &e));
    }
    kiln_lang::edit::patch_line(old, edit)
}

/// `mat X base_tex= ...` (also `""` or `none`): the statement without those words, and the texture
/// slots to take off the material. The tokenizer reads `k= v` as `k=v`, so an empty value would
/// swallow the next key.
///
/// ```
/// use kiln_mcp::text::cleared_tex;
/// assert_eq!(cleared_tex("mat W base_tex= base=1,0,0"), Some(("mat W base=1,0,0".into(), vec!["base".into()])));
/// assert_eq!(cleared_tex("mat W normal_tex=\"\" mr_tex=none").unwrap().1, vec!["normal", "mr"]);
/// assert_eq!(cleared_tex("mat W base_tex = a.png"), None);
/// assert_eq!(cleared_tex("mat W base_tex=a.png"), None);
/// ```
pub fn cleared_tex(st: &str) -> Option<(String, Vec<String>)> {
    if keyword(st.split_whitespace().next()?) != "mat" || !st.contains("_tex=") {
        return None;
    }
    let mut slots = vec![];
    let mut keep = vec![];
    let words: Vec<&str> = st.split(' ').collect();
    for (i, w) in words.iter().enumerate() {
        let slot = w.split_once("_tex=").and_then(|(s, v)| {
            // an empty value: the end, or the next word is another key
            let next = words[i + 1..].iter().find(|x| !x.is_empty());
            let empty = v.is_empty() && next.is_none_or(|n| kv(n).is_some());
            (empty || matches!(v, "\"\"" | "none")).then_some(s)
        });
        match slot {
            Some(s) => slots.push(s.to_string()),
            None => keep.push(*w),
        }
    }
    (!slots.is_empty()).then(|| (keep.join(" "), slots))
}

/// Drop key `k` from a line (used when the parser reports it twice under an alias).
///
/// ```
/// assert_eq!(kiln_mcp::text::drop_key("mat red base=1,0,0 rough=0.5 color=0,0,1", "base", 1), "mat red rough=0.5 color=0,0,1");
/// ```
pub fn drop_key(line: &str, k: &str, nth: usize) -> String {
    let t = tokens(line);
    let mut seen = 0;
    let mut out: Vec<String> = vec![];
    for x in t {
        if let Some((key, _)) = kv(&x.text) {
            if key == k {
                seen += 1;
                if seen == nth {
                    continue;
                }
            }
        }
        out.push(x.text);
    }
    out.join(" ")
}

/// Is this a `code` statement?
pub fn is_code(line: &str) -> bool {
    line.split_whitespace()
        .next()
        .is_some_and(|w| w.eq_ignore_ascii_case("code"))
}

/// Split edit text into statements: lines, and `;` outside quotes and brackets. A `code` block is one statement,
/// folded to one line ([`kiln_lang::code::fold`]).
///
/// ```
/// let s = kiln_mcp::text::statements("obj A pos=0,0,1; mat red base=\"#f00;\"\n\nrm B");
/// assert_eq!(s, vec![(1, "obj A pos=0,0,1".to_string()), (1, "mat red base=\"#f00;\"".to_string()), (3, "rm B".to_string())]);
/// ```
pub fn statements(src: &str) -> Vec<(usize, String)> {
    let mut out = vec![];
    let src = kiln_lang::code::fold(src);
    let mut folded = 0;
    for (i, line) in src.lines().enumerate() {
        let i = i + folded;
        folded += line.matches(kiln_lang::code::FOLD).count();
        if is_code(line) {
            out.push((i + 1, line.trim().to_string()));
            continue;
        }
        let mut cur = String::new();
        let (mut q, mut depth) = (false, 0i32);
        for c in line.chars() {
            match c {
                '"' => q = !q,
                '{' | '[' | '(' if !q => depth += 1,
                '}' | ']' | ')' if !q => depth -= 1,
                ';' if !q && depth == 0 => {
                    if !cur.trim().is_empty() {
                        out.push((i + 1, cur.trim().to_string()));
                    }
                    cur.clear();
                    continue;
                }
                _ => {}
            }
            cur.push(c);
        }
        let t = cur.trim();
        if !t.is_empty() && !t.starts_with('#') {
            out.push((i + 1, t.to_string()));
        }
    }
    out
}

/// Merge a `geo` edit line into the existing one: same node kind (or recipe) keeps the other
/// inputs in place; a different kind or recipe replaces the line.
///
/// ```
/// let m = kiln_mcp::text::merge("geo T scatter on=G inst=P density=4", "geo T scatter density=6 seed=2").unwrap();
/// assert_eq!(m, "geo T scatter on=G inst=P density=6 seed=2");
/// let m = kiln_mcp::text::merge("geo T p=scatter mesh=g density=4", "geo T p=scatter density=1").unwrap();
/// assert_eq!(m, "geo T p=scatter mesh=g density=1");
/// assert_eq!(kiln_mcp::text::merge("geo T p=grid", "geo T p=cube").unwrap(), "geo T p=cube");
/// ```
pub fn merge_geo(o: &[Tok], e: &[Tok]) -> String {
    let head = |t: &[Tok]| t.get(2).map(|x| x.text.clone()).unwrap_or_default();
    let line = |t: &[Tok]| {
        t.iter()
            .map(|x| x.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    };
    if o.len() < 3 || e.len() < 3 || head(o) != head(e) {
        return line(e);
    }
    let mut out: Vec<String> = o.iter().map(|x| x.text.clone()).collect();
    for x in &e[3..] {
        match kv(&x.text) {
            Some((k, _)) => match out[3..]
                .iter()
                .position(|y| kv(y).is_some_and(|(a, _)| a == k))
            {
                Some(i) => out[3 + i] = x.text.clone(),
                None => out.push(x.text.clone()),
            },
            None => out.push(x.text.clone()),
        }
    }
    out.join(" ")
}

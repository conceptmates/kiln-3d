//! Sequencer lines in edits (`seq`, `strip`, `sound`, see `kiln_lang::seq`): merging an edit line
//! into a strip or sound line, and the one-line summary of what an edit changed in the sequence.
//!
//! Strips and sounds merge like objects (the keys given replace, the rest stay), with two
//! sequencer rules: a new type key (`image=` on a text strip) drops the old type and its keys,
//! and the fade forms do not clash (`fade_out=` on a `fade=12` strip keeps `fade_in=12`; `in=`
//! replaces `fade_in=`).
use crate::text::{self, kv};
use kiln_ir::seq::Sequence;

/// Type keys of a strip (`color` is the text colour on a text strip).
const KINDS: [&str; 6] = ["scene", "image", "images", "movie", "text", "color"];
/// Keys every strip takes, whatever its type.
const GENERAL: [&str; 13] = [
    "frames", "ch", "trim", "speed", "opacity", "blend", "offset", "scale", "fade", "fade_in",
    "fade_out", "in", "out",
];

fn kind_of(kvs: &[(String, String)], pos: &[String]) -> Option<String> {
    if pos.iter().any(|p| p.eq_ignore_ascii_case("adjust")) {
        return Some("adjust".into());
    }
    let has = |k: &str| kvs.iter().any(|(x, _)| x == k);
    KINDS
        .iter()
        .find(|k| has(k) && !(**k == "color" && has("text")))
        .map(|k| k.to_string())
}

/// Merge edit line `edit` into the current line `old` of a strip or sound (any other line: plain
/// [`text::merge`]).
///
/// ```
/// use kiln_mcp::seqedit::merge;
/// let old = "strip t1 text=Hi size=80 frames=1..30 ch=2 fade=6";
/// assert_eq!(merge(old, "strip t1 fade_out=12").unwrap(), "strip t1 text=Hi size=80 frames=1..30 ch=2 fade_in=6 fade_out=12");
/// assert_eq!(merge(old, "strip t1 image=logo.png").unwrap(), "strip t1 frames=1..30 ch=2 fade=6 image=logo.png");
/// // colour on a text strip is the text colour, not a new type
/// assert_eq!(merge(old, "strip t1 color=#000000").unwrap(), "strip t1 text=Hi size=80 frames=1..30 ch=2 fade=6 color=#000000");
/// assert_eq!(merge("strip a color=#ff0000 frames=1..9", "strip a in=wipe:4").unwrap(), "strip a color=#ff0000 frames=1..9 in=wipe:4");
/// assert_eq!(merge("strip a color=#ff0000 frames=1..9 fade_in=3", "strip a in=wipe:4").unwrap(), "strip a color=#ff0000 frames=1..9 in=wipe:4");
/// assert_eq!(merge("sound m file=m.wav frames=1..90 fade=10", "sound m fade_out=30").unwrap(), "sound m file=m.wav frames=1..90 fade_in=10 fade_out=30");
/// ```
pub fn merge(old: &str, edit: &str) -> Result<String, String> {
    if text::is_code(old) {
        return Ok(kiln_lang::code::merge(old, edit));
    }
    let o = text::tokens(old);
    let e = text::tokens(edit);
    let kw = |t: &[text::Tok]| t.first().map(|x| x.text.to_lowercase());
    let k = kw(&o);
    if k != kw(&e) || !matches!(k.as_deref(), Some("strip" | "sound")) {
        return text::merge(old, edit);
    }
    let split = |t: &[text::Tok]| {
        let (mut pos, mut kvs) = (vec![], vec![]);
        for x in t.iter().skip(1) {
            match kv(&x.text) {
                Some((a, b)) => kvs.push((a.to_string(), b.to_string())),
                None => pos.push(x.text.clone()),
            }
        }
        (pos, kvs)
    };
    let (mut opos, mut okv) = split(&o);
    let (epos, ekv) = split(&e);
    let ehas = |k: &str| ekv.iter().any(|(x, _)| x == k);
    // a new type drops the old type and the keys only it takes
    if k.as_deref() == Some("strip") {
        let old_kind = kind_of(&okv, &opos);
        let mut new_kind = kind_of(&ekv, &epos);
        if new_kind.as_deref() == Some("color") && old_kind.as_deref() == Some("text") {
            new_kind = None;
        }
        if new_kind.is_some() && new_kind != old_kind {
            okv.retain(|(x, _)| GENERAL.contains(&x.as_str()));
            opos.retain(|p| !p.eq_ignore_ascii_case("adjust"));
        }
    }
    // fade forms
    if ehas("fade") {
        okv.retain(|(x, _)| !matches!(x.as_str(), "fade_in" | "fade_out" | "in" | "out"));
    } else if ["fade_in", "fade_out", "in", "out"].iter().any(|k| ehas(k)) {
        if let Some(i) = okv.iter().position(|(x, _)| x == "fade") {
            let (_, n) = okv.remove(i);
            okv.insert(i, ("fade_out".into(), n.clone()));
            okv.insert(i, ("fade_in".into(), n));
        }
        if ehas("in") {
            okv.retain(|(x, _)| x != "fade_in");
        }
        if ehas("fade_in") {
            okv.retain(|(x, _)| x != "in");
        }
        if ehas("out") {
            okv.retain(|(x, _)| x != "fade_out");
        }
        if ehas("fade_out") {
            okv.retain(|(x, _)| x != "out");
        }
    }
    let mut line = o[0].text.clone();
    for p in &opos {
        line += " ";
        line += p;
    }
    for (a, b) in &okv {
        line += &format!(" {a}={b}");
    }
    text::merge(&line, edit)
}

/// What changed in the sequence, for the edit summary: `seq +title ~shotA -logo` (empty when
/// nothing did).
///
/// ```
/// let a = kiln_lang::seq::parse_seq("strip a color=#000 frames=1..9\nstrip b color=#fff frames=10..20").unwrap();
/// let b = kiln_lang::seq::parse_seq("strip a color=#111 frames=1..9\nsound m file=m.wav frames=1..20").unwrap();
/// assert_eq!(kiln_mcp::seqedit::summary(&a, &b), "seq +m ~a -b");
/// assert_eq!(kiln_mcp::seqedit::summary(&a, &a), "");
/// ```
pub fn summary(a: &Sequence, b: &Sequence) -> String {
    if a == b {
        return String::new();
    }
    let mut parts = vec![];
    let head = |q: &Sequence| (q.fps, q.res, q.frames, q.bg);
    if head(a) != head(b) {
        parts.push("header".to_string());
    }
    let items = |q: &Sequence| -> Vec<(String, String)> {
        q.strips
            .iter()
            .map(|s| (s.name.clone(), format!("{s:?}")))
            .chain(q.sounds.iter().map(|s| (s.name.clone(), format!("{s:?}"))))
            .collect()
    };
    let (ia, ib) = (items(a), items(b));
    for (n, _) in &ib {
        if !ia.iter().any(|(m, _)| m == n) {
            parts.push(format!("+{n}"));
        }
    }
    for (n, v) in &ib {
        if ia.iter().any(|(m, w)| m == n && w != v) {
            parts.push(format!("~{n}"));
        }
    }
    for (n, _) in &ia {
        if !ib.iter().any(|(m, _)| m == n) {
            parts.push(format!("-{n}"));
        }
    }
    if parts.is_empty() {
        // only the order changed
        parts.push("order".into());
    }
    format!("seq {}", parts.join(" "))
}

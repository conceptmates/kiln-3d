//! `.kiln` lines for edits: tokenising, line keys and merging an edit line into an existing one
//! (keys given replace, others stay; `key+=v` adds). The lexer, key schema and merge come from
//! `kiln_lang::edit`, line keys (`Key`) from `kiln_lang::keys`; this module adds statement splitting.

pub use kiln_lang::edit::Tok;
pub use kiln_lang::keys::{key, keyword, namespace, quote, rm_line, Key};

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
/// Another kind under the same name (`light X` over `obj X`) is an error.
///
/// ```
/// use kiln_mcp::text::merge;
/// let old = "obj Bottle mesh=Bottle pos=-0.35,0.55,0.9 rot=0,0,25";
/// assert_eq!(merge(old, "obj Bottle pos+=-0.1,0,0").unwrap(), "obj Bottle mesh=Bottle rot=0,0,25 pos=-0.45,0.55,0.9");
/// assert_eq!(merge(old, "obj Bottle location=0,0,1").unwrap(), "obj Bottle mesh=Bottle rot=0,0,25 pos=0,0,1");
/// assert!(merge(old, "obj Bottle lens+=1").is_err());
/// // a shot brings its own lens and place
/// assert_eq!(merge("cam C lens=50 pos=0,-5,1", "cam C shot=portrait of=Fox").unwrap(), "cam C shot=portrait of=Fox");
/// assert_eq!(merge("cam C shot=full of=Fox lens=50", "cam C shot=portrait").unwrap(), "cam C of=Fox lens=50 shot=portrait");
/// // a place of its own ends the shot
/// assert_eq!(merge("cam C shot=full of=Fox side=20 lens=50", "cam C pos=0,-5,1").unwrap(), "cam C lens=50 pos=0,-5,1");
/// ```
pub fn merge(old: &str, edit: &str) -> Result<String, String> {
    let (o, e) = (tokens(old), tokens(edit));
    // geo and comp lines: the same head (recipe / node kind / comp op) keeps the other inputs
    let kw = |t: &[Tok]| t.first().map(|t| keyword(&t.text));
    if kw(&o) == kw(&e) && matches!(kw(&o).as_deref(), Some("geo" | "comp")) {
        return Ok(merge_geo(&o, &e));
    }
    let has = |t: &[Tok], k: &[&str]| t.iter().any(|t| kv(&t.text).is_some_and(|(n, _)| k.contains(&n)));
    let lens = ["lens", "focal", "focal_length", "lens_mm", "fov"];
    if kw(&e).as_deref() == Some("cam") && has(&e, &["shot"]) && !has(&o, &["shot"]) {
        // it brings a lens and a place of its own
        let mine = !has(&e, &lens);
        let old = ["lens", "pos", "rot"].iter().filter(|k| mine || **k != "lens").fold(old.to_string(), |l, k| drop_key(&l, k, 1));
        return kiln_lang::edit::patch_line(&old, edit);
    }
    // placed by hand: the shot no longer has a say (crate::views::by_hand wrote out what it did)
    if kw(&e).as_deref() == Some("cam") && has(&e, &["pos"]) && !has(&e, &["shot"]) && has(&o, &["shot"]) {
        let old = crate::views::SHOT.iter().fold(old.to_string(), |l, k| drop_key(&l, k, 1));
        return kiln_lang::edit::patch_line(&old, edit);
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
/// assert_eq!(cleared_tex("mat W base_tex= mr_tex=").unwrap().1, vec!["base", "mr"]);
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

/// A statement of an edit and its line there.
pub type Stmt = (usize, String);

/// Is this a `code` statement?
pub fn is_code(line: &str) -> bool {
    line.split_whitespace()
        .next()
        .is_some_and(|w| w.eq_ignore_ascii_case("code"))
}

fn is_rule(st: &str) -> bool {
    let w = st.split_whitespace().next();
    w.is_some_and(|w| w.eq_ignore_ascii_case("rule"))
}

/// `glow = ..`, `vel += ..`: one more formula of a rule, not a statement.
fn is_formula(rest: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
    let after = rest.trim_start().trim_start_matches(word);
    let set = after.trim_start();
    ["=", "+=", "-=", "*=", "/="]
        .iter()
        .any(|o| set.starts_with(o))
}

/// Where a statement of this line ends: each `;` outside quotes, brackets and comments.
pub(crate) fn ends(line: &str) -> Vec<usize> {
    let line = &line[..kiln_lang::edit::comment(line).unwrap_or(line.len())];
    let (mut q, mut depth, mut out) = (false, 0i32, vec![]);
    for (at, c) in line.char_indices() {
        match c {
            '"' => q = !q,
            '{' | '[' | '(' if !q => depth += 1,
            '}' | ']' | ')' if !q => depth -= 1,
            ';' if !q && depth == 0 => out.push(at),
            _ => {}
        }
    }
    out
}

/// The text with its blocks folded, those that start behind a `;` too: they get a line of their own. The lines that are
/// new, counted from 0.
fn folded(src: &str) -> (String, Vec<usize>) {
    let block = |l: &str| {
        let own = |w: &str| ["code", "mat", "material", "shader"].iter().any(|k| w.eq_ignore_ascii_case(k));
        l.split_whitespace().next().is_some_and(own) && l.matches('{').count() > l.matches('}').count()
    };
    let (mut done, mut rest, mut new, mut n) = (String::new(), kiln_lang::code::fold(src), vec![], 0);
    loop {
        let (mut from, mut hit) = (0, None);
        for l in rest.split_inclusive('\n') {
            hit = ends(l).into_iter().find(|i| !is_code(l) && block(&l[i + 1..])).map(|i| from + i);
            n += 1;
            if hit.is_some() {
                break;
            }
            from += l.len();
        }
        let Some(at) = hit else {
            return (done + &rest, new);
        };
        new.push(n);
        done += &rest[..at];
        done.push('\n');
        rest = kiln_lang::code::fold(kiln_lang::code::unfold(&rest[at + 1..]).trim_start());
    }
}

/// Split edit text into statements: lines, and `;` outside quotes and brackets. A `code` block is one statement,
/// folded to one line ([`kiln_lang::code::fold`]), and a `rule` keeps its formulas (`rule Embers size=..; glow=..`).
///
/// ```
/// let s = kiln_mcp::text::statements("rule E size=1; glow = glow*(1-age); rm B");
/// assert_eq!(s, vec![(1, "rule E size=1; glow = glow*(1-age)".to_string()), (1, "rm B".to_string())]);
/// for set in ["=", "+=", "-=", "*=", "/="] {
///     let l = format!("rule E k = 1-age; vel {set} curl(pos*2)*k");
///     assert_eq!(kiln_mcp::text::statements(&l), vec![(1, l.clone())]);
/// }
/// let s = kiln_mcp::text::statements("obj A pos=0,0,1; mat red base=\"#f00;\"\n\nrm B");
/// assert_eq!(s, vec![(1, "obj A pos=0,0,1".to_string()), (1, "mat red base=\"#f00;\"".to_string()), (3, "rm B".to_string())]);
/// let s = kiln_mcp::text::statements("# old plan; rm A\nobj N mesh=c # was red; rm A");
/// assert_eq!(s, vec![(2, "obj N mesh=c".to_string())]);
/// // a block is one statement wherever it starts, and the lines keep their numbers
/// let s = kiln_mcp::text::statements("obj D mesh=c; code N {\n  // off; box(size=9)\n  box(size=1)\n}\nobj E; mat M {\n  base = #ff0000\n}\nrm B");
/// assert_eq!(s.iter().map(|s| s.0).collect::<Vec<_>>(), [1, 1, 5, 5, 8]);
/// assert!(s[1].1.contains("// off; box(size=9)") && s[3].1.contains("base = #ff0000"));
/// ```
pub fn statements(src: &str) -> Vec<Stmt> {
    let mut out = vec![];
    let (src, new) = folded(src);
    let mut hidden = 0;
    for (i, line) in src.lines().enumerate() {
        let i = i + hidden - new.iter().filter(|n| **n <= i).count();
        hidden += line.matches(kiln_lang::code::FOLD).count();
        if is_code(line) {
            out.push((i + 1, line.trim().to_string()));
            continue;
        }
        // a comment goes to the end of the line, whatever is in it
        let line = &line[..kiln_lang::edit::comment(line).unwrap_or(line.len())];
        let mut cur = String::new();
        let (mut q, mut depth) = (false, 0i32);
        for (at, c) in line.char_indices() {
            match c {
                '"' => q = !q,
                '{' | '[' | '(' if !q => depth += 1,
                '}' | ']' | ')' if !q => depth -= 1,
                ';' if !q && depth == 0 && !(is_rule(&cur) && is_formula(&line[at + 1..])) => {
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

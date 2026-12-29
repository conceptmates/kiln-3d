//! Public helpers for tools that edit `.kiln` text line by line (kiln-mcp): the tokenizer, the
//! per-statement key schema (canonical keys, value types, aliases) and [`patch_line`], which
//! merges an edit line into an existing entity line so tools need not mirror the lexer.
pub use crate::lex::Tok;
use crate::lex::{eq_pos, scan};
use crate::schema::{schema, KW_ALIASES, SCHEMAS, T};

/// Tokens of one line: whitespace outside quotes and brackets separates, `#` starting a token
/// begins a comment, `k = v` and `1, 2` are joined. Lenient: an unterminated quote or bracket
/// runs to the end of the line (the parser reports it).
///
/// ```
/// let t = kiln_lang::edit::tokens("obj \"A B\" pos = 1, 2,3 # note");
/// let v: Vec<&str> = t.iter().map(|t| t.text.as_str()).collect();
/// assert_eq!(v, vec!["obj", "\"A B\"", "pos=1,2,3"]);
/// assert_eq!(kiln_lang::edit::tokens("mat a base=\"x").len(), 3);
/// ```
pub fn tokens(line: &str) -> Vec<Tok> {
    scan(line, 1, true).unwrap_or_default()
}

/// Where the comment of a line begins (the byte of its `#`), as the parser sees it.
///
/// ```
/// use kiln_lang::edit::comment;
/// assert_eq!(comment("obj A\t# note # two"), Some(6));
/// assert_eq!(comment("mat a base=#ff0000"), None);
/// assert_eq!(comment("extra n {\"a\": \" # no\"}"), None);
/// ```
pub fn comment(line: &str) -> Option<usize> {
    let at = crate::lex::comment(line)?;
    line.char_indices().nth(at).map(|x| x.0)
}

/// Split `key=value` at the first `=` outside quotes and brackets.
///
/// ```
/// assert_eq!(kiln_lang::edit::split_kv("pos=1,2,3"), Some(("pos", "1,2,3")));
/// assert_eq!(kiln_lang::edit::split_kv("\"a=b\""), None);
/// ```
pub fn split_kv(t: &str) -> Option<(&str, &str)> {
    match eq_pos(t) {
        Some(i) if i > 0 => Some((&t[..i], &t[i + 1..])),
        _ => None,
    }
}

/// Strip quotes and escapes from a word (bare words are returned unchanged).
///
/// ```
/// assert_eq!(kiln_lang::edit::unquote("\"a \\\"b\\\"\""), "a \"b\"");
/// assert_eq!(kiln_lang::edit::unquote("plain"), "plain");
/// ```
pub fn unquote(t: &str) -> String {
    let tok = Tok {
        text: t.to_string(),
        col: 1,
    };
    crate::lex::unquote(&tok, 1).unwrap_or_else(|_| t.trim_matches('"').to_string())
}

/// Canonical statement keyword (lowercase, aliases resolved), `None` if unknown.
///
/// ```
/// assert_eq!(kiln_lang::edit::keyword("Camera"), Some("cam"));
/// assert_eq!(kiln_lang::edit::keyword("obj"), Some("obj"));
/// assert_eq!(kiln_lang::edit::keyword("blob"), None);
/// ```
pub fn keyword(w: &str) -> Option<&'static str> {
    let l = w.to_lowercase();
    if let Some((_, k)) = KW_ALIASES.iter().find(|(a, _)| *a == l) {
        return Some(k);
    }
    SCHEMAS
        .iter()
        .map(|s| s.kw)
        .chain(["kiln", "rm", "import", "undo"])
        .find(|k| *k == l)
}

/// One statement's keys in canonical order with their value types, and the aliases it accepts.
#[derive(Clone, Debug, PartialEq)]
pub struct KeySchema {
    pub kw: &'static str,
    /// `(key, type)`; types: `num int bool vec2 vec3 col angle angle3 name names text str
    /// enum(a|b) irange nrange res json nums pairs vec5 keyed`.
    pub keys: Vec<(String, String)>,
    /// `(alias, canonical key)`.
    pub aliases: Vec<(&'static str, &'static str)>,
}

impl KeySchema {
    /// Type of a canonical key.
    pub fn ty(&self, key: &str) -> Option<&str> {
        self.keys
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, t)| t.as_str())
    }
}

fn ty_name(t: T) -> String {
    match t {
        T::Num => "num".into(),
        T::Int => "int".into(),
        T::Bool => "bool".into(),
        T::V2 => "vec2".into(),
        T::V3 => "vec3".into(),
        T::Col => "col".into(),
        T::Ang => "angle".into(),
        T::Ang3 => "angle3".into(),
        T::Name => "name".into(),
        T::Names => "names".into(),
        T::Text => "text".into(),
        T::Str => "str".into(),
        T::Enum(o) => format!("enum({})", o.join("|")),
        T::IRange => "irange".into(),
        T::NRange => "nrange".into(),
        T::Res => "res".into(),
        T::Json => "json".into(),
        T::Nums => "nums".into(),
        T::Pairs => "pairs".into(),
        T::Xf5 => "vec5".into(),
        T::Keyed => "keyed".into(),
    }
}

/// The key schema of a statement keyword (aliases accepted), as the parser and printer use it.
///
/// ```
/// let s = kiln_lang::edit::key_schema("camera").unwrap();
/// assert_eq!(s.kw, "cam");
/// assert_eq!(s.ty("fstop"), Some("num"));
/// assert_eq!(s.ty("lens"), Some("text")); // mm or a name: 85, portrait
/// assert!(s.aliases.contains(&("focal_length", "lens")));
/// ```
pub fn key_schema(kw: &str) -> Option<KeySchema> {
    let sc = schema(keyword(kw)?)?;
    Some(KeySchema {
        kw: sc.kw,
        keys: sc
            .keys
            .iter()
            .map(|(k, t)| (k.clone(), ty_name(*t)))
            .collect(),
        aliases: sc.aliases.to_vec(),
    })
}

/// Canonical key for `key` in statement `kw` (alias resolved), `None` if the key is unknown.
///
/// ```
/// assert_eq!(kiln_lang::edit::canon_key("obj", "location").as_deref(), Some("pos"));
/// assert_eq!(kiln_lang::edit::canon_key("mat", "roughness").as_deref(), Some("rough"));
/// assert_eq!(kiln_lang::edit::canon_key("obj", "lens"), None);
/// ```
pub fn canon_key(kw: &str, key: &str) -> Option<String> {
    let sc = schema(keyword(kw)?)?;
    let k = sc.canon(key);
    sc.ty(k).map(|_| k.to_string())
}

/// Is the value of this key always a word: a name, a file, one of a few, or the text of a title?
///
/// ```
/// use kiln_lang::edit::is_word;
/// assert!(is_word("obj", "mesh") && is_word("world", "hdri") && is_word("strip", "text"));
/// assert!(!is_word("obj", "pos") && !is_word("strip", "pos") && !is_word("obj", "foo"));
/// ```
pub fn is_word(kw: &str, key: &str) -> bool {
    use crate::schema::T;
    /// Strips have no table.
    const STRIP: &[&str] = &["scene", "cam", "image", "images", "movie", "text", "font", "blend", "file"];
    let of = |s: &crate::schema::Schema| s.ty(s.canon(key));
    match keyword(kw).and_then(schema).and_then(of) {
        Some(t) => matches!(t, T::Name | T::Names | T::Str | T::Enum(_)),
        None => kw == "strip" && STRIP.contains(&key),
    }
}

/// A name as it stands in a line: in quotes when it is not one plain word.
///
/// ```
/// assert_eq!(kiln_lang::edit::name("Cam 1"), "\"Cam 1\"");
/// assert_eq!(kiln_lang::edit::name("Cam"), "Cam");
/// ```
pub fn name(s: &str) -> String {
    crate::print::name(s)
}

/// A `mat X openpbr ...` line in Kiln's own keys, for what reads and changes lines word by word.
///
/// ```
/// use kiln_lang::edit::openpbr;
/// let l = openpbr("mat Red openpbr base_color=0.8,0.1,0.1 specular_roughness=0.5 bevel=0.01").unwrap();
/// assert_eq!(l, "mat Red bevel=0.01 metal=0 rough=0.5 ior=1.5 specular=1 base=0.8,0.1,0.1");
/// assert_eq!(openpbr("mat Red base=0.8,0.1,0.1"), None);
/// ```
pub fn openpbr(line: &str) -> Option<String> {
    crate::openpbr::line(line)
}

/// Shortest decimal for an edited number (6 places max, no `-0`).
///
/// ```
/// assert_eq!(kiln_lang::edit::short(0.1 + 0.2), "0.3");
/// assert_eq!(kiln_lang::edit::short(-0.0), "0");
/// ```
pub fn short(x: f64) -> String {
    let s = format!("{x:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s == "-0" {
        "0".into()
    } else {
        s
    }
}

fn nums(v: &str) -> Option<Vec<f64>> {
    let v = v.trim_matches(|c| c == '[' || c == ']' || c == '(' || c == ')');
    v.split(',')
        .map(|x| x.trim().trim_end_matches("deg").parse::<f64>().ok())
        .collect()
}

/// The name of an edit line belongs to `old`, a thing of another kind (objects, lights and cameras
/// share their names, strips and sounds too).
fn clash(kw: &str, old: &[Tok]) -> String {
    let name = old.get(1).map_or("", |t| &t.text);
    let (is, rm) = match kw {
        "obj" => ("an object", "rm"),
        "light" => ("a light", "rm"),
        "cam" => ("a camera", "rm"),
        "strip" => ("a strip", "rm strip"),
        "sound" => ("a sound", "rm sound"),
        _ => ("something else", "rm"),
    };
    format!("{name} is {is}: use another name, or `{rm} {name}` first; to change it write `{kw} {name} ...`")
}

/// Merge an edit line into an existing entity line with the same name (last key wins, aliases
/// resolved through the schema). Positional words (type, `from` source) are replaced when the
/// edit gives any beyond the name; `key+=v` adds to the current value (pos/rot/pose default to
/// 0, scale to 1). Another kind of thing under this name is an error: replacing the line would lose
/// the old one without a word.
///
/// ```
/// use kiln_lang::edit::patch_line;
/// let old = "obj Bottle mesh=Bottle pos=-0.35,0.55,0.9 rot=0,0,25";
/// assert_eq!(patch_line(old, "obj Bottle pos+=-0.1,0,0").unwrap(), "obj Bottle mesh=Bottle rot=0,0,25 pos=-0.45,0.55,0.9");
/// assert_eq!(patch_line(old, "obj Bottle location=0,0,1").unwrap(), "obj Bottle mesh=Bottle rot=0,0,25 pos=0,0,1");
/// assert!(patch_line(old, "obj Bottle lens+=1").is_err());
/// assert!(patch_line(old, "light Bottle area").unwrap_err().contains("Bottle is an object"));
/// // a bare word is not lost
/// assert_eq!(patch_line("render mode=fast", "render pt spp=128").unwrap(), "render pt mode=fast spp=128");
/// ```
pub fn patch_line(old: &str, edit: &str) -> Result<String, String> {
    let o = tokens(old);
    let e = tokens(edit);
    if o.is_empty() || e.is_empty() {
        return Ok(edit.to_string());
    }
    let kw_of = |t: &Tok| {
        keyword(&t.text)
            .map(str::to_string)
            .unwrap_or_else(|| t.text.to_lowercase())
    };
    let kw = kw_of(&o[0]);
    if kw != kw_of(&e[0]) {
        return Err(clash(&kw, &o));
    }
    let canon = |k: &str| canon_key(&kw, k).unwrap_or_else(|| k.to_string());
    let split = |t: &[Tok]| {
        let mut pos = vec![];
        let mut kvs: Vec<(String, String)> = vec![];
        for x in &t[1..] {
            match split_kv(&x.text) {
                Some((k, v)) => kvs.push((k.to_string(), v.to_string())),
                None => pos.push(x.text.clone()),
            }
        }
        (pos, kvs)
    };
    let (opos, okv) = split(&o);
    let (epos, ekv) = split(&e);
    // these have no name, so one bare word is one too many: the parser refuses it as in a file
    let bare = !epos.is_empty() && matches!(kw.as_str(), "render" | "world" | "timeline" | "bloom");
    let pos = if bare || epos.len() > 1 { epos } else { opos };
    let mut out_kv: Vec<(String, String)> = okv;
    for (k, v) in ekv {
        if let Some(base) = k.strip_suffix('+') {
            let ck = canon(base);
            let cur = out_kv
                .iter()
                .find(|(x, _)| canon(x) == ck)
                .map(|(_, v)| v.clone());
            let cur = match (cur, ck.as_str()) {
                (Some(c), _) => c,
                (None, "pos" | "rot" | "pose_pos" | "pose_rot") => "0,0,0".into(),
                (None, "scale" | "pose_scale") => "1,1,1".into(),
                (None, _) => {
                    return Err(format!(
                        "'{base}+=' needs a current value; set {base}= first"
                    ))
                }
            };
            let (Some(a), Some(b)) = (nums(&cur), nums(&v)) else {
                return Err(format!("'{base}+=' takes numbers, e.g. {base}+=0.1,0,0"));
            };
            let b = if b.len() == 1 && a.len() > 1 {
                vec![b[0]; a.len()]
            } else {
                b
            };
            if a.len() != b.len() {
                return Err(format!(
                    "'{base}+=' needs {} numbers (current {base}={cur})",
                    a.len()
                ));
            }
            let sum: Vec<String> = a.iter().zip(&b).map(|(x, y)| short(x + y)).collect();
            out_kv.retain(|(x, _)| canon(x) != ck);
            out_kv.push((ck, sum.join(",")));
        } else {
            let ck = canon(&k);
            out_kv.retain(|(x, _)| x != &k && canon(x) != ck);
            out_kv.push((ck, v));
        }
    }
    let mut s = o[0].text.clone();
    for p in pos {
        s.push(' ');
        s.push_str(&p);
    }
    for (k, v) in out_kv {
        s.push(' ');
        s.push_str(&k);
        s.push('=');
        s.push_str(&v);
    }
    Ok(s)
}

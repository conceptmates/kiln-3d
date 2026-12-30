//! Parser: two passes (names first, so references may point forward), errors with line:col and a
//! fix hint, lenient input (aliases, brackets, spaces, hex colours, `deg`/`rad` suffixes).
use crate::lex::{atoms, split, tokenize, unquote, Atom, Tok};
use crate::num::{deg_to_rad, hex_to_linear, look_name, sun_to_lux, view_name};
use crate::schema::*;
use crate::Error;
use kiln_ir::*;
use std::collections::{HashMap, HashSet};

/// Words that only an edit knows.
const EDITS: [&str; 5] = ["add", "import", "key", "rm", "undo"];

const KEYWORDS: &[&str] = &[
    "kiln",
    "scene",
    "timeline",
    "render",
    "bloom",
    "world",
    "extra",
    "ramp",
    "shader",
    "mat",
    "mesh",
    "obj",
    "light",
    "cam",
    "skin",
    "clip",
    "track",
    "shot",
    "lineart",
    "tune",
    "tex",
    "geo",
    "comp",
    "bone",
    "pose",
    "ik",
    "con",
    "physics",
    "body",
    "cloth",
    "joint",
    "strands",
    "smoke",
    "liquid",
    "paint",
    "particles",
    "force",
    "rule",
    "water",
    "wave",
    "float",
    "move",
    "code",
];

#[path = "moves.rs"]
pub(crate) mod moves;
#[path = "shots.rs"]
pub(crate) mod shots;
#[path = "particles.rs"]
pub(crate) mod particles;
#[path = "phys.rs"]
pub(crate) mod phys;
#[path = "water.rs"]
pub(crate) mod water;
#[path = "paint.rs"]
pub(crate) mod paint;
#[path = "smoke.rs"]
pub(crate) mod smoke;
#[path = "liquid.rs"]
pub(crate) mod liquid;
#[path = "strands.rs"]
pub(crate) mod strands;

fn entity_kind(kw: &str) -> Option<Kind> {
    Some(match kw {
        "ramp" => Kind::Ramp,
        "mat" => Kind::Material,
        "mesh" => Kind::Mesh,
        "obj" | "light" | "cam" => Kind::Object,
        "skin" => Kind::Skin,
        "clip" => Kind::Clip,
        "shot" => Kind::Shot,
        "lineart" => Kind::LineArt,
        "tex" => Kind::Texture,
        _ => return None,
    })
}

fn lev(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for j in 0..b.len() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != b[j]))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// Hint for an unknown key on a `kw` line: a close match or the statements that do take it,
/// then every valid key (texture-slot keys folded) and the `x=` passthrough, so one error is
/// enough to find the right key.
///
/// ```
/// let e = kiln_lang::parse("mat ink base=0,0,0 parent=A").unwrap_err();
/// assert!(e[0].hint.starts_with("'parent' is a "), "{}", e[0].hint);
/// assert!(e[0].hint.contains("emit_strength") && e[0].hint.contains("x={"));
/// // an alias match still lists every key (the room test probed `obj X foo=1` for the list)
/// let e = kiln_lang::parse("obj X foo=1").unwrap_err();
/// assert!(e[0].hint.contains("valid: ") && e[0].hint.contains("parent"), "{}", e[0].hint);
/// // words from other programs: the Kiln way first
/// let e = kiln_lang::parse("cam Cam dof=2").unwrap_err();
/// assert!(e[0].hint.starts_with("fstop=2.8 focus_obj=Ball; valid: "), "{}", e[0].hint);
/// ```
pub(crate) fn key_hint(kw: &str, key: &str, keys: &[&str]) -> String {
    let near = suggest(key, keys.iter().copied());
    let mut h = if let Some(g) = crate::guess::guess(kw, key) {
        format!("{g}; ")
    } else if near.starts_with("did you mean") {
        format!("{near} ")
    } else {
        String::new()
    };
    if h.is_empty() {
        let other: Vec<&str> = SCHEMAS
            .iter()
            .filter(|s| s.kw != kw && s.ty(s.canon(key)).is_some() && key != "x")
            .map(|s| s.kw)
            .collect();
        if !other.is_empty() {
            h = format!("'{key}' is a {} key, not {kw}; ", other.join("/"));
        }
    }
    let mut out: Vec<String> = vec![];
    let mut slots: Vec<&str> = vec![];
    for k in keys {
        if let Some(slot) = k.strip_suffix("_tex") {
            slots.push(slot);
        } else if !["_tex_uv", "_tex_xf", "_tex_wrap", "_tex_filter"]
            .iter()
            .any(|s| k.ends_with(s))
            && *k != "x"
        {
            out.push(k.to_string());
        }
    }
    if !slots.is_empty() {
        out.push(format!(
            "<slot>_tex[_uv|_xf|_wrap|_filter] (slot: {})",
            slots.join(",")
        ));
    }
    format!(
        "{h}valid: {}; x={{json}} keeps data, x={{\"bpy\":{{\"\":{{\"attr\":v}}}}}} sets Blender attributes",
        out.join(" ")
    )
}

/// "did you mean 'x'?" or a capped list of the options.
pub(crate) fn suggest<'a>(got: &str, opts: impl Iterator<Item = &'a str> + Clone) -> String {
    let g = got.to_lowercase();
    let best = opts.clone().map(|o| (lev(&g, &o.to_lowercase()), o)).min();
    match best {
        Some((d, o))
            if d <= 2
                || (!g.is_empty() && (o.starts_with(&g) || (g.starts_with(o) && o.len() >= 3))) =>
        {
            format!("did you mean '{o}'?")
        }
        _ => {
            let all: Vec<&str> = opts.collect();
            let more = if all.len() > 14 {
                format!(", ... ({} total)", all.len())
            } else {
                String::new()
            };
            format!(
                "valid: {}{more}",
                all.iter().take(14).copied().collect::<Vec<_>>().join(" ")
            )
        }
    }
}

#[derive(Clone)]
struct St {
    no: usize,
    kw: String,
    kw_col: usize,
    pos: Vec<Tok>,
    kv: Vec<(Tok, Tok)>,
}

type Names = HashMap<(Kind, String), Id>;

/// The names of a kind in the order of the alphabet: the same mistake gets the same answer every time.
fn known(names: &Names, kind: Kind) -> Vec<&str> {
    let mut v: Vec<&str> = names.keys().filter(|(k, _)| *k == kind).map(|(_, n)| n.as_str()).collect();
    v.sort_unstable();
    v
}

pub(crate) fn p_num(t: &Tok, no: usize) -> Result<f32, Error> {
    match t.text.parse::<f32>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => Err(Error::new(
            no,
            t.col,
            format!("expected a number, got '{}'", t.text),
            "e.g. 0.5 or -2",
        )),
    }
}

fn p_f64(t: &Tok, no: usize) -> Result<f64, Error> {
    match t.text.parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => Err(Error::new(
            no,
            t.col,
            format!("expected a number, got '{}'", t.text),
            "e.g. 0.5 or -2",
        )),
    }
}

fn p_int(t: &Tok, no: usize) -> Result<i64, Error> {
    t.text.parse::<i64>().map_err(|_| {
        Error::new(
            no,
            t.col,
            format!("expected a whole number, got '{}'", t.text),
            "e.g. 64",
        )
    })
}

fn p_ang(t: &Tok, no: usize) -> Result<f32, Error> {
    let s = t.text.as_str();
    if let Some(r) = s.strip_suffix("rad") {
        return p_num(
            &Tok {
                text: r.into(),
                col: t.col,
            },
            no,
        );
    }
    let d = s
        .strip_suffix("deg")
        .or_else(|| s.strip_suffix('°'))
        .unwrap_or(s);
    Ok(deg_to_rad(p_f64(
        &Tok {
            text: d.into(),
            col: t.col,
        },
        no,
    )?))
}

pub(crate) fn p_vec(t: &Tok, no: usize, n: &[usize], key: &str) -> Result<Vec<f32>, Error> {
    if t.text.starts_with('#') && n.iter().any(|&k| k >= 3) {
        let c = hex_to_linear(&t.text).ok_or_else(|| {
            Error::new(
                no,
                t.col,
                format!("bad hex colour '{}'", t.text),
                "use #rrggbb",
            )
        })?;
        let k = *n.iter().max().unwrap();
        return Ok(c[..k.min(4)].to_vec());
    }
    let parts = split(t, ',');
    if !n.contains(&parts.len()) {
        let want = n
            .iter()
            .map(|x| x.to_string())
            .collect::<Vec<_>>()
            .join(" or ");
        let ex = ["x", "y", "z", "w"][..n[0].min(4)].join(",");
        let named =
            parts.len() == 1 && !t.text.starts_with(|c: char| c.is_ascii_digit() || c == '-');
        let ex = match key {
            "base" | "color" | "emit" if named => format!("{ex} (linear 0..1) or {key}=#rrggbb"),
            _ => ex,
        };
        return Err(Error::new(
            no,
            t.col,
            format!("{key} needs {want} numbers, got {}", parts.len()),
            format!("{key}={ex}"),
        ));
    }
    parts.iter().map(|p| p_num(p, no)).collect()
}

fn p_bool(t: &Tok, no: usize) -> Result<bool, Error> {
    match t.text.to_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => Err(Error::new(
            no,
            t.col,
            format!("expected true or false, got '{}'", t.text),
            "true | false",
        )),
    }
}

fn p_range(t: &Tok, no: usize) -> Result<(Tok, Tok), Error> {
    // `a..b`, or `a,b` as agents also write it (`clip=0.1,1000`)
    let sep = if t.text.contains("..") { ".." } else { "," };
    match t.text.split_once(sep) {
        Some((a, b)) => Ok((
            Tok {
                text: a.into(),
                col: t.col,
            },
            Tok {
                text: b.into(),
                col: t.col + a.len() + sep.len(),
            },
        )),
        None => Err(Error::new(
            no,
            t.col,
            format!("expected a range, got '{}'", t.text),
            "write start..end, e.g. 0..59",
        )),
    }
}

struct C<'a> {
    no: usize,
    kw: &'a str,
    kv: HashMap<String, Tok>,
    names: &'a Names,
    errs: &'a mut Vec<Error>,
}

impl<'a> C<'a> {
    fn new(st: &'a St, names: &'a Names, errs: &'a mut Vec<Error>) -> C<'a> {
        let sc = schema(&st.kw).expect("schema");
        let mut kv: HashMap<String, Tok> = HashMap::new();
        for (k, v) in &st.kv {
            let key = sc.canon(k.text.as_str()).to_string();
            let ok = sc.ty(&key).is_some() || (st.kw == "light" && key == "lux");
            if !ok {
                let alias = sc
                    .aliases
                    .iter()
                    .map(|(a, k)| (lev(&key, a), *k))
                    .min()
                    .filter(|(d, _)| *d <= 2 && crate::guess::guess(&st.kw, &key).is_none());
                // the full key list: agents probed `obj X foo=1` for it (P2 room r1/r2: 6 calls
                // each when the alias match gave only "did you mean 'pos'?")
                let keys: Vec<&str> = sc.keys.iter().map(|(k, _)| k.as_str()).collect();
                // a one-letter typo keeps the short hint; a weak match (`foo` ~ `loc`) lists all
                let hint = match alias {
                    Some((d, k)) if d <= 1 => format!("did you mean '{k}'?"),
                    Some((_, k)) => {
                        let h = key_hint(&st.kw, &key, &keys);
                        let rest = h.find("valid: ").map(|i| &h[i..]).unwrap_or(&h);
                        format!("did you mean '{k}'? {rest}")
                    }
                    None => key_hint(&st.kw, &key, &keys),
                };
                let (msg, hint) = match st.kw.as_str() {
                    // the keys last: the help reads them from here
                    "tune" => (format!("tune has no {}=", k.text), format!("fewer samples: spp=12; keys: {}", keys.join(" "))),
                    kw => (format!("unknown key '{}' for {kw}", k.text), hint),
                };
                errs.push(Error::new(st.no, k.col, msg, hint));
            } else {
                match kv.entry(key) {
                    std::collections::hash_map::Entry::Occupied(e) => errs.push(Error::new(
                        st.no,
                        k.col,
                        format!("'{}' given twice", e.key()),
                        "keep one",
                    )),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(v.clone());
                    }
                }
            }
        }
        C {
            no: st.no,
            kw: &st.kw,
            kv,
            names,
            errs,
        }
    }

    fn get<T>(&mut self, k: &str, f: impl FnOnce(&Tok, usize) -> Result<T, Error>) -> Option<T> {
        let t = self.kv.remove(k)?;
        match f(&t, self.no) {
            Ok(v) => Some(v),
            Err(e) => {
                self.errs.push(e);
                None
            }
        }
    }
    fn has(&self, k: &str) -> bool {
        self.kv.contains_key(k)
    }
    /// `k=` does nothing without `other=`.
    fn needs(&mut self, k: &str, other: &str, hint: &str) {
        if self.has(other) {
            return;
        }
        // taken out: said once, with what to write
        if let Some(t) = self.kv.remove(k) {
            self.errs.push(Error::new(self.no, t.col, format!("{k}= needs {other}="), hint));
        }
    }
    fn num(&mut self, k: &str) -> Option<f32> {
        self.get(k, p_num)
    }
    fn int(&mut self, k: &str) -> Option<i64> {
        self.get(k, p_int)
    }
    fn boolean(&mut self, k: &str) -> Option<bool> {
        self.get(k, p_bool)
    }
    fn ang(&mut self, k: &str) -> Option<f32> {
        self.get(k, p_ang)
    }
    fn v2(&mut self, k: &str) -> Option<[f32; 2]> {
        // one number means both (`size=3` on an area light)
        self.get(k, |t, no| {
            p_vec(t, no, &[2, 1], k).map(|v| [v[0], *v.get(1).unwrap_or(&v[0])])
        })
    }
    fn v3(&mut self, k: &str) -> Option<[f32; 3]> {
        self.get(k, |t, no| p_vec(t, no, &[3], k).map(|v| [v[0], v[1], v[2]]))
    }
    fn col(&mut self, k: &str) -> Option<[f32; 4]> {
        self.get(k, |t, no| {
            p_vec(t, no, &[3, 4], k).map(|v| [v[0], v[1], v[2], *v.get(3).unwrap_or(&1.0)])
        })
    }
    /// `base=`: a colour, or a metal by name with its roughness.
    fn base(&mut self) -> Option<([f32; 4], Option<f32>)> {
        self.get("base", |t, no| {
            let word = t.text.trim_matches('"').to_ascii_lowercase();
            if let Some((_, c, r)) = kiln_ir::METALS.iter().find(|m| m.0 == word) {
                return Ok(([c[0], c[1], c[2], 1.0], Some(*r)));
            }
            if word.starts_with(|c: char| c.is_ascii_alphabetic()) && !word.contains(',') {
                let names: Vec<&str> = kiln_ir::METALS.iter().map(|m| m.0).collect();
                return Err(Error::new(no, t.col, format!("no colour '{word}'"), format!("base=#rrggbb or r,g,b; by name only {}", names.join(" "))));
            }
            p_vec(t, no, &[3, 4], "base").map(|v| ([v[0], v[1], v[2], *v.get(3).unwrap_or(&1.0)], None))
        })
    }
    fn ang3(&mut self, k: &str) -> Option<[f32; 3]> {
        self.get(k, |t, no| {
            let parts = split(t, ',');
            if parts.len() != 3 {
                return Err(Error::new(
                    no,
                    t.col,
                    format!("{k} needs 3 angles, got {}", parts.len()),
                    format!("{k}=x,y,z in degrees"),
                ));
            }
            Ok([
                p_ang(&parts[0], no)?,
                p_ang(&parts[1], no)?,
                p_ang(&parts[2], no)?,
            ])
        })
    }
    fn nums(&mut self, k: &str) -> Option<Vec<f32>> {
        self.get(k, |t, no| {
            split(t, ',').iter().map(|p| p_num(p, no)).collect()
        })
    }
    fn text(&mut self, k: &str) -> Option<String> {
        self.get(k, unquote)
    }
    fn words(&mut self, k: &str) -> Option<Vec<String>> {
        self.get(k, |t, no| {
            split(t, ',').iter().map(|p| unquote(p, no)).collect()
        })
    }
    fn en(&mut self, k: &str, opts: &[&str]) -> Option<usize> {
        self.get(k, |t, no| {
            let mut v = t.text.to_lowercase();
            if k == "shape" && v == "rect" {
                v = "rectangle".into();
            }
            opts.iter().position(|o| *o == v).ok_or_else(|| {
                let hint = if k == "alpha" && v.parse::<f32>().is_ok() {
                    format!("opacity is base's 4th number: base=r,g,b,{v} alpha=blend")
                } else {
                    suggest(&v, opts.iter().copied())
                };
                Error::new(no, t.col, format!("bad {k} '{}'", t.text), hint)
            })
        })
    }
    /// `<key>=none` is no `<key>`, unless a thing of this kind has that name.
    fn off(&mut self, key: &str, kind: Kind) {
        let none = |t: &Tok| t.text.eq_ignore_ascii_case("none") && C::resolve(self.names, t, self.no, kind, "").is_err();
        if self.kv.get(key).is_some_and(none) {
            self.kv.remove(key);
        }
    }
    fn resolve(names: &Names, t: &Tok, no: usize, kind: Kind, kw: &str) -> Result<Id, Error> {
        let n = unquote(t, no)?;
        names.get(&(kind, n.clone())).copied().ok_or_else(|| {
            let opts = known(names, kind);
            let prim = kind == Kind::Mesh && crate::schema::PRIM_KEYS.iter().any(|p| p.0 == n);
            let hint = if prim {
                // drawn outlines are no parts
                let one = match n.as_str() {
                    "star" | "poly" | "rrect" => String::new(),
                    _ => format!("; in an edit also in one: `add part={n} name=Ball at=0,0,1`"),
                };
                format!(
                    "a shape gets a line of its own first: `mesh {n}Mesh {n}`, then mesh={n}Mesh{one}"
                )
            } else if opts.is_empty() {
                format!("declare it first, e.g. `{kw} {n} ...`")
            } else {
                suggest(&n, opts.iter().copied())
            };
            Error::new(no, t.col, format!("unknown {} '{n}'", kind.keyword()), hint)
        })
    }
    fn rf(&mut self, k: &str, kind: Kind) -> Option<Id> {
        let names = self.names;
        let kw = kind.keyword();
        self.get(k, |t, no| Self::resolve(names, t, no, kind, kw))
    }
    fn rfs(&mut self, k: &str, kind: Kind) -> Option<Vec<Id>> {
        let names = self.names;
        let kw = kind.keyword();
        self.get(k, |t, no| {
            split(t, ',')
                .iter()
                .map(|p| Self::resolve(names, p, no, kind, kw))
                .collect()
        })
    }
    fn irange(&mut self, k: &str) -> Option<(i32, i32)> {
        self.get(k, |t, no| {
            let (a, b) = p_range(t, no)?;
            Ok((p_int(&a, no)? as i32, p_int(&b, no)? as i32))
        })
    }
    fn nrange(&mut self, k: &str) -> Option<[f32; 2]> {
        self.get(k, |t, no| {
            let (a, b) = p_range(t, no)?;
            Ok([p_num(&a, no)?, p_num(&b, no)?])
        })
    }
    fn res(&mut self, k: &str) -> Option<[u32; 2]> {
        self.get(k, |t, no| {
            let bad = || {
                Error::new(
                    no,
                    t.col,
                    format!("bad resolution '{}'", t.text),
                    "write WxH, e.g. 1920x1080",
                )
            };
            let (w, h) = t.text.split_once(['x', 'X']).ok_or_else(bad)?;
            Ok([w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?])
        })
    }
    fn json(&mut self, k: &str) -> Option<Extras> {
        self.get(k, |t, no| {
            serde_json::from_str::<Extras>(&t.text).map_err(|e| {
                Error::new(
                    no,
                    t.col,
                    format!("bad JSON object: {e}"),
                    "x={\"key\": value} on one line",
                )
            })
        })
    }
    fn xf(&mut self) -> (Option<Id>, Transform, bool, Vec<String>) {
        self.off("parent", Kind::Object);
        let parent = self.rf("parent", Kind::Object);
        let d = Transform::default();
        let xf = Transform {
            pos: self.v3("pos").unwrap_or(d.pos),
            rot: self.ang3("rot").unwrap_or(d.rot),
            // one number scales uniformly
            scale: self
                .get("scale", |t, no| {
                    p_vec(t, no, &[3, 1], "scale")
                        .map(|v| [v[0], *v.get(1).unwrap_or(&v[0]), *v.get(2).unwrap_or(&v[0])])
                })
                .unwrap_or(d.scale),
        };
        let hide = self.boolean("hide").unwrap_or(false);
        (parent, xf, !hide, self.words("tags").unwrap_or_default())
    }
    /// Report keys that are valid for the statement but do not apply in this form.
    fn done(self, why: &str) {
        let mut left: Vec<(String, Tok)> = self.kv.into_iter().collect();
        left.sort_by_key(|(_, t)| t.col);
        for (k, t) in left {
            self.errs.push(Error::new(
                self.no,
                t.col.saturating_sub(k.len() + 1).max(1),
                format!("'{k}' does not apply to this {}", self.kw),
                why.to_string(),
            ));
        }
    }
}

fn need_name(st: &St, errs: &mut Vec<Error>) -> Option<String> {
    match st.pos.first() {
        Some(t) => match unquote(t, st.no) {
            Ok(n) if !n.is_empty() => Some(n),
            Ok(_) => {
                errs.push(Error::new(
                    st.no,
                    t.col,
                    "empty name",
                    "names are words or \"quoted strings\"",
                ));
                None
            }
            Err(e) => {
                errs.push(e);
                None
            }
        },
        None => {
            errs.push(Error::new(
                st.no,
                st.kw_col,
                format!("{} needs a name", st.kw),
                format!("{} <name> key=value ...", st.kw),
            ));
            None
        }
    }
}

/// What a hand writes for a knob; `auto` = Kiln's, as if it was not written.
fn by_hand(k: &kiln_tune::Knob, t: &Tok, no: usize) -> Result<Option<f32>, Error> {
    if t.text == "auto" {
        return Ok(None);
    }
    let v = if k.word == "spp" { p_int(t, no)? as f32 } else { p_num(t, no)? };
    let [least, most] = k.hand;
    if (least..=most).contains(&v) {
        return Ok(Some(v));
    }
    let (msg, hint) = match k.word {
        "poses" => (format!("poses={v} is no number of poses but a factor, {least} to {most}"), "poses=1.5 = half as many again as Kiln would take".to_string()),
        w => (format!("{w}={v} is not from {least} to {most}"), format!("{}; {w}=auto leaves it to Kiln", k.says)),
    };
    Err(Error::new(no, t.col, msg, hint))
}

fn extra_pos(st: &St, from: usize, errs: &mut Vec<Error>, hint: &str) {
    for t in st.pos.iter().skip(from) {
        errs.push(Error::new(
            st.no,
            t.col,
            format!("unexpected '{}'", t.text),
            hint.to_string(),
        ));
    }
}

/// Parse `.kiln` text into a scene with canonical ids. All errors are returned (capped at 50).
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene demo\nmat red base=0.8,0.1,0.1\nmesh ball sphere r=0.5 mat=red\nobj Ball mesh=ball pos=0,0,1\n").unwrap();
/// assert_eq!(s.objects[0].name, "Ball");
/// let e = kiln_lang::parse("scene demo\nobj Ball mesh=bal\n").unwrap_err();
/// assert_eq!(e[0].to_string(), "2:15: unknown mesh 'bal' (declare it first, e.g. `mesh bal ...`)");
/// ```
pub fn parse(src: &str) -> Result<Scene, Vec<Error>> {
    parse_with(None, src)
}

/// Parse more lines onto a scene: they may use its names, and what they declare is added to it.
///
/// ```
/// let s = kiln_lang::parse("mat red base=0.8,0.1,0.1").unwrap();
/// let t = kiln_lang::parse_onto(s, "mesh box cube size=1 mat=red\nobj Box mesh=box").unwrap();
/// assert_eq!((t.materials.len(), t.objects.len()), (1, 1));
/// ```
pub fn parse_onto(base: Scene, src: &str) -> Result<Scene, Vec<Error>> {
    parse_with(Some(base), src)
}

fn parse_with(base: Option<Scene>, src: &str) -> Result<Scene, Vec<Error>> {
    let mut errs: Vec<Error> = vec![];
    let cut = crate::code::extract(src);
    let (src, bodies) = match &cut {
        Some((t, b)) => (t.as_str(), b.as_slice()),
        None => (src, [].as_slice()),
    };
    let mut sts: Vec<St> = vec![];
    let logical = crate::matgraph::lines(src);
    let mut broken_shaders: Vec<String> = vec![];
    for l in &logical {
        let (no, line) = (l.no, l.text.as_str());
        let toks = match tokenize(line, no) {
            Ok(t) => t,
            Err(e) => {
                errs.push(e);
                continue;
            }
        };
        if toks.is_empty() {
            continue;
        }
        let mut at = atoms(toks).into_iter();
        let kwt = match at.next() {
            Some(Atom::Pos(t)) => t,
            Some(Atom::Kv(k, _)) => {
                errs.push(Error::new(
                    no,
                    k.col,
                    format!("line starts with '{}='", k.text),
                    "start each line with a keyword, e.g. `obj NAME pos=x,y,z`",
                ));
                continue;
            }
            None => continue,
        };
        let low = kwt.text.to_lowercase();
        let kw = KW_ALIASES
            .iter()
            .find(|(a, _)| *a == low)
            .map(|(_, k)| k.to_string())
            .unwrap_or(low);
        if !KEYWORDS.contains(&kw.as_str()) {
            errs.push(Error::new(
                no,
                kwt.col,
                format!("unknown statement '{}'", kwt.text),
                {
                    // every statement, not the first 14 (agents probed with fake lines)
                    let s = suggest(&kw, KEYWORDS.iter().copied());
                    let all = format!("statements: {}", KEYWORDS.join(" "));
                    if EDITS.contains(&kw.as_str()) {
                        format!("`{kw}` is an edit, no line of a scene file: kiln edit <file> '{kw} ..' (MCP tool edit) runs it and writes the lines it makes into the file")
                    } else if let Some(g) = crate::guess::guess("", &kw) {
                        g.to_string()
                    } else if st_is_shape(&kw) && !kwt.text.contains('(') {
                        let n = if kw == "box" { "cube" } else { &kw };
                        // the name it was given
                        let to = at.next().and_then(|a| if let Atom::Pos(t) = a { unquote(&t, no).ok() } else { None });
                        let to = to.unwrap_or("Ball".into());
                        let (mesh, to) = (crate::edit::name(&format!("{to}Mesh")), crate::edit::name(&to));
                        format!("a shape and a thing: `mesh {mesh} {n}; obj {to} mesh={mesh} pos=0,0,1`; many of them: calls in a code block")
                    } else if kwt.text.contains('(') || st_is_shape(&kw) {
                        let n = kwt.text.split('(').next().unwrap_or_default();
                        format!("calls belong in a code block: code Make {{ {n}(...) }}")
                    } else if s.starts_with("did you mean") {
                        format!("{s} {all}")
                    } else {
                        all
                    }
                },
            ));
            continue;
        }
        let (mut pos, mut kv) = (vec![], vec![]);
        for a in at {
            match a {
                Atom::Pos(t) => pos.push(t),
                Atom::Kv(k, v) => kv.push((k, v)),
            }
        }
        // `light Key type=area` (agents' form): the type is positional
        if kw == "light" {
            if let Some(i) = kv.iter().position(|(k, v): &(Tok, Tok)| {
                ["type", "kind"].contains(&k.text.to_lowercase().as_str())
                    && LIGHTS.contains(&v.text.to_lowercase().as_str())
            }) {
                let (_, v) = kv.remove(i);
                if pos.len() >= 2 {
                    pos[1] = v;
                } else {
                    pos.push(v);
                }
            }
        }
        sts.push(St {
            no,
            kw,
            kw_col: kwt.col,
            pos,
            kv,
        });
    }

    // pass 1: names -> ids
    let mut names: Names = HashMap::new();
    let mut next = 1u64;
    if let Some(b) = &base {
        names.extend(
            b.index()
                .by_name
                .iter()
                .map(|((k, n), id)| ((*k, n.to_string()), *id)),
        );
        next = b.next_id;
    }
    for st in &sts {
        let Some(kind) = entity_kind(&st.kw) else {
            continue;
        };
        let Some(n) = need_name(st, &mut errs) else {
            continue;
        };
        if names.contains_key(&(kind, n.clone())) {
            errs.push(Error::new(
                st.no,
                st.pos[0].col,
                format!("duplicate {} name '{n}'", kind.keyword()),
                format!("names are unique per kind; e.g. '{n}.001'"),
            ));
        } else {
            names.insert((kind, n), Id(next));
            next += 1;
        }
    }

    // `geo X ...` on a name no statement declares makes an empty X
    // (`particles X` too)
    let mut geo_new: HashSet<String> = HashSet::new();
    for st in sts
        .iter()
        .filter(|st| matches!(st.kw.as_str(), "geo" | "particles" | "smoke" | "liquid" | "water"))
    {
        if let Some(n) = st.pos.first().and_then(|t| unquote(t, st.no).ok()) {
            if !n.is_empty() && !names.contains_key(&(Kind::Object, n.clone())) {
                names.insert((Kind::Object, n.clone()), Id(next));
                next += 1;
                geo_new.insert(n);
            }
        }
    }
    let mut geos: Vec<(Id, crate::geo::Acc)> = vec![];
    let mut comps = crate::comp::Acc::default();
    let mut rigs = crate::rig::Acc::default();
    let mut all_moves = vec![];
    let mut made_names: Vec<(String, Error)> = vec![];
    let mut rig_objs: Vec<(Id, usize)> = vec![];
    // objects with `mat=` and no `mesh=`: right only when a `geo` line makes the mesh
    let mut bare: Vec<(Id, usize)> = vec![];
    let mut phys_acc = phys::Acc::default();
    let mut parts = particles::Acc::default();
    let mut seas = water::Acc::default();
    let mut floats = vec![];
    let mut fur = strands::Acc::default();
    let mut smokes = smoke::Acc::default();
    let mut liquids = liquid::Acc::default();
    let mut coats = paint::Acc::default();
    let raw: Vec<&str> = src.lines().collect();

    // pass 2: build
    let fresh = base.is_none();
    let mut s = base.unwrap_or_else(|| Scene::new("untitled"));
    s.next_id = next;
    let mut singles: HashSet<String> = HashSet::new();
    let mut tracks: HashMap<Id, Vec<Track>> = HashMap::new();
    let mut suns: Vec<(Id, usize, usize)> = vec![];
    for st in &sts {
        if matches!(
            st.kw.as_str(),
            "kiln" | "scene" | "timeline" | "render" | "bloom" | "world" | "physics"
        ) && !singles.insert(st.kw.clone())
        {
            errs.push(Error::new(
                st.no,
                st.kw_col,
                format!("second '{}' line", st.kw),
                "merge it into the first one",
            ));
            continue;
        }
        let id = |kind: Kind| {
            st.pos
                .first()
                .and_then(|t| unquote(t, st.no).ok())
                .and_then(|n| names.get(&(kind, n)).copied())
        };
        match st.kw.as_str() {
            "kiln" => {
                if st.pos.first().map(|t| t.text.as_str()) != Some("1")
                    || st.pos.len() > 1
                    || !st.kv.is_empty()
                {
                    errs.push(Error::new(
                        st.no,
                        st.kw_col,
                        "unsupported header",
                        "the first line is `kiln 1`",
                    ));
                }
            }
            "scene" => {
                if let Some(n) = need_name(st, &mut errs) {
                    s.name = n;
                }
                extra_pos(st, 1, &mut errs, "scene <name> [rev=N]");
                let mut c = C::new(st, &names, &mut errs);
                s.rev = c.int("rev").unwrap_or(0).max(0) as u64;
                if let Some(x) = c.json("x") {
                    s.extras.extend(x);
                }
                c.done("");
            }
            "timeline" => {
                extra_pos(st, 0, &mut errs, "timeline fps=30 frames=0..59");
                let mut c = C::new(st, &names, &mut errs);
                let d = Timeline::default();
                s.timeline.fps = c.num("fps").unwrap_or(d.fps);
                let (a, b) = c.irange("frames").unwrap_or((d.start, d.end));
                (s.timeline.start, s.timeline.end) = (a, b);
                c.done("");
            }
            "render" => {
                extra_pos(
                    st,
                    0,
                    &mut errs,
                    "render mode=fast|pt|blender res=1920x1080 ...",
                );
                let mut c = C::new(st, &names, &mut errs);
                let r = &mut s.render;
                if let Some(i) = c.en("mode", MODES) {
                    r.mode = [Mode::Fast, Mode::Pt, Mode::Blender][i];
                }
                if let Some(i) = c.en("engine", ENGINES) {
                    r.engine = [Engine::Eevee, Engine::Cycles, Engine::Workbench][i];
                }
                r.res = c.res("res").unwrap_or(r.res);
                r.pct = c.int("pct").map(|v| v.max(1) as u32).unwrap_or(r.pct);
                // `auto`: as if it was not written
                let spp = c.get("spp", |t, no| match t.text.as_str() {
                    "auto" => Ok(None),
                    _ => p_int(t, no).map(Some),
                });
                if let Some(v) = spp {
                    r.spp = v.map_or(Render::default().spp, |v| v.max(1) as u32);
                    // only meaningful at the default value; kept false otherwise so print/parse
                    // round-trips exactly
                    r.spp_set = v.is_some() && r.spp == Render::default().spp;
                }
                r.tune = c.en("tune", TUNE).map(|i| i == 1).or(r.tune);
                if let Some(i) = c.en("denoise", DENOISERS) {
                    r.denoise = kiln_ir::Denoise::ALL[i];
                }
                r.still = c.en("still", STILL).map_or(r.still, |i| i == 1);
                let shutter = c.get("shutter", |t, no| match p_num(t, no)? {
                    // 180, 172.8: a camera's angle
                    v if v > 10.0 => Err(Error::new(
                        no,
                        t.col,
                        format!("shutter={} is in frames, not degrees", t.text),
                        format!("shutter={} is {} degrees", crate::num::fmt_f32(v / 360.0), t.text),
                    )),
                    v => Ok(v),
                });
                if let Some(v) = shutter {
                    r.shutter = v.max(0.0);
                    r.shutter_set = r.shutter == 0.0;
                }
                r.lod = c.num("lod").map(|v| v.clamp(0.0, 64.0)).or(r.lod);
                // bounces=N (max, glossy, transmission, transparent = N; diffuse = min(N, 4)) or
                // max,diffuse,glossy,transmission,transparent
                let bn = c.get("bounces", |t, no| {
                    let parts = split(t, ',');
                    if parts.len() != 1 && parts.len() != 5 {
                        return Err(Error::new(
                            no,
                            t.col,
                            format!("bounces needs 1 or 5 numbers, got {}", parts.len()),
                            "bounces=16 or bounces=max,diffuse,glossy,transmission,transparent",
                        ));
                    }
                    parts
                        .iter()
                        .map(|p| p_num(p, no))
                        .collect::<Result<Vec<f32>, _>>()
                });
                if let Some(b) = bn {
                    let u = |x: f32| x.max(0.0).round() as u32;
                    r.bounces = Some(match b.as_slice() {
                        [n] => [u(*n), u(*n).min(4), u(*n), u(*n), u(*n)],
                        _ => [u(b[0]), u(b[1]), u(b[2]), u(b[3]), u(b[4])],
                    });
                }
                r.transparent = c.boolean("transparent").unwrap_or(r.transparent);
                let far = c.get("far", |t, no| match unquote(t, no)?.as_str() {
                    "auto" | "true" | "on" => Ok(Some(0.0)),
                    "off" | "false" | "none" => Ok(None),
                    _ => p_num(t, no).map(|v| (v > 0.0).then_some(v)),
                });
                r.far = far.unwrap_or(r.far);
                if let Some(i) = c.en("far_fog", FAR_FOG) {
                    r.far_fog = [None, Some(false), Some(true)][i];
                }
                let round = c.get("round", |t, no| match unquote(t, no)?.as_str() {
                    "auto" | "true" | "on" => Ok(Some(0.0)),
                    "off" | "false" => Ok(None),
                    _ => p_num(t, no).map(|v| (v > 0.0).then_some(v)),
                });
                r.round = round.unwrap_or(r.round);
                if let Some(v) = c.get("view", |t, no| {
                    let v = view_name(&unquote(t, no)?);
                    if crate::num::VIEWS.contains(&v.as_str()) {
                        return Ok(v);
                    }
                    let all = crate::num::VIEWS.map(|v| if v.contains(' ') { format!("\"{v}\"") } else { v.into() });
                    Err(Error::new(no, t.col, format!("no view '{v}'"), format!("view= is one of {}", all.join(", "))))
                }) {
                    r.view = v;
                }
                r.look = c
                    .text("look")
                    .map(|v| look_name(&r.view, &v))
                    .unwrap_or(r.look.clone());
                if let Some(l) = c.text("lut") {
                    r.lut = (!matches!(l.trim().to_ascii_lowercase().as_str(), "" | "none" | "off" | "false")).then_some(l);
                }
                r.lut_mix = c.num("lut_mix").map_or(r.lut_mix, |v| v.clamp(0.0, 1.0));
                // `auto`: as if it was not written
                let ev = c.get("exposure", |t, no| match t.text.as_str() {
                    "auto" => Ok(None),
                    _ => p_num(t, no).map(Some),
                });
                if let Some(v) = ev {
                    r.exposure = v.unwrap_or(0.0);
                    r.exposure_set = v == Some(0.0);
                }
                r.gamma = c.num("gamma").unwrap_or(r.gamma);
                r.extras = c.json("x").unwrap_or_default();
                c.done("");
            }
            "bloom" => {
                extra_pos(st, 0, &mut errs, "bloom threshold=1 strength=0.8 size=0.6");
                let mut c = C::new(st, &names, &mut errs);
                let d = Bloom::default();
                s.render.bloom = Some(Bloom {
                    threshold: c.num("threshold").unwrap_or(d.threshold),
                    smooth: c.num("smooth").unwrap_or(d.smooth),
                    strength: c.num("strength").unwrap_or(d.strength),
                    size: c.num("size").unwrap_or(d.size),
                    max: c.num("max").unwrap_or(d.max),
                    sat: c.num("sat").unwrap_or(d.sat),
                    tint: c.v3("tint").unwrap_or(d.tint),
                });
                c.done("");
            }
            "world" => {
                extra_pos(
                    st,
                    0,
                    &mut errs,
                    "world color=r,g,b strength=1 [hdri=\"file.exr\" rot=0,0,90]",
                );
                let mut c = C::new(st, &names, &mut errs);
                let w = &mut s.world;
                w.color = c.v3("color").unwrap_or(w.color);
                w.strength = c.num("strength").unwrap_or(w.strength);
                // `hdri=none` / `off` / `""` clear it (agent test v3 product tried all three)
                let some = |h: &String| !matches!(h.trim().to_ascii_lowercase().as_str(), "" | "none" | "off" | "false");
                w.hdri = c.text("hdri").filter(some);
                for k in ["lens", "horizon", "roll", "depth"] {
                    c.needs(k, "photo", "photo=beach.jpg (an ordinary photo of a place; one that goes all round is pano=)");
                }
                c.needs("depth_ends", "depth", "depth=d.png (grey, 16 bits; these are the metres of black and white)");
                let one = c.has("photo");
                for k in ["ground", "dome", "pano_at"].into_iter().filter(|_| !one) {
                    c.needs(k, "pano", "pano=place.jpg (a 360 picture: .exr, .hdr, .jpg, .png, or a film: .mp4, p_####.jpg)");
                }
                if c.has("pano_at") && !one {
                    c.needs("pano_at", "ground", "ground=1.6 (how high the camera stood that took it, metres)");
                }
                let mut metres = |k: &str| {
                    let v = c.num(k)?;
                    if v <= 0.0 {
                        let e = Error::new(c.no, 0, format!("{k}={v} is not a length"), format!("{k}= in metres, more than 0; leave it out for none"));
                        c.errs.push(e);
                    }
                    Some(v).filter(|v| *v > 0.0)
                };
                let (ground, dome) = (metres("ground"), metres("dome"));
                let at = c.v2("pano_at");
                w.pano = c.text("pano").filter(some).map(|file| kiln_ir::Pano { file, ground, dome, at, photo: None, depth: None });
                let mut within = |k: &str, lo: f32, hi: f32, what: &str| {
                    let v = c.num(k)?;
                    if !(lo..=hi).contains(&v) {
                        c.errs.push(Error::new(c.no, 0, format!("{k}={v}: {what}"), format!("{k}={lo} to {hi}")));
                    }
                    Some(v)
                };
                let lens = within("lens", 8.0, 2000.0, "mm, as on a 35 mm camera: 26 a phone, 100 near");
                let horizon = within("horizon", -0.5, 1.5, "where eye level is in the photo: 0 its upper edge, 1 its lower edge");
                let roll = within("roll", -20.0, 20.0, "how many degrees its horizon falls to the right").unwrap_or(0.0);
                if let Some(file) = c.text("photo").filter(some) {
                    if w.pano.is_some() {
                        c.errs.push(Error::new(c.no, 0, "photo= and pano= both make the place", "keep one: add pano=none, or photo=none"));
                    }
                    let photo = Some(kiln_ir::Taken { lens, horizon, roll });
                    let ends = c.v2("depth_ends");
                    let depth = c.text("depth").filter(some).map(|file| kiln_ir::PhotoDepth { file, ends });
                    // held at eye level
                    w.pano = Some(kiln_ir::Pano { file, ground: ground.or(Some(1.6)), dome, at, photo, depth });
                }
                w.rot = c.ang3("rot").unwrap_or([0.0; 3]);
                w.reflect = c.num("reflect");
                w.room_light = c.boolean("room_light").unwrap_or(true);
                for k in ["clouds_height", "clouds_wind", "clouds_seed"] {
                    c.needs(k, "clouds", "clouds=few (or broken, overcast, or the share of the sky, 0 to 1)");
                }
                for k in ["sky_air", "sky_dust", "sky_ozone", "clouds"] {
                    c.needs(k, "sky", "sky=true (a clear sky for the place of the sun lamp)");
                }
                if w.hdri.is_some() && c.has("sky") {
                    let col = c.kv.get("sky").map_or(0, |t| t.col);
                    let e = Error::new(c.no, col, "sky= and hdri= both make the sky", "keep one: hdri=none sky=true, or hdri=\"file.exr\" alone");
                    c.errs.push(e);
                }
                let much = |v: Option<f32>| v.unwrap_or(1.0).clamp(0.0, 20.0);
                let (air, dust, ozone) = (much(c.num("sky_air")), much(c.num("sky_dust")), much(c.num("sky_ozone")));
                let clouds = clouds(&mut c);
                w.sky = c.boolean("sky").filter(|on| *on).map(|_| kiln_ir::Sky { air, dust, ozone, clouds });
                let two = if w.hdri.is_some() { Some(("hdri", "none")) } else { w.sky.map(|_| ("sky", "false")) };
                if let Some((k, off)) = two.filter(|_| w.pano.is_some()) {
                    let pic = if w.pano.as_ref().is_some_and(|p| p.photo.is_some()) { "photo" } else { "pano" };
                    let e = Error::new(c.no, 0, format!("{pic}= and {k}= both make the sky"), format!("keep one: add {k}={off}, or {pic}=none"));
                    c.errs.push(e);
                }
                needs_density(&mut c, "fog", &["fog_color", "fog_aniso", "fog_min", "fog_max", "fog_height", "fog_base", "fog_over", "fog_noise", "fog_noise_size", "fog_wind"], "fog=0.05");
                c.needs("fog_base", "fog_height", "fog_height=2 (metres to 1/e of the density above fog_base)");
                c.needs("fog_over", "fog_height", "fog_height=40 (metres above the ground to 1/e of the density)");
                c.needs("fog_min", "fog_max", "a box has both corners: fog_min=-3,-3,0 fog_max=3,3,3");
                c.needs("fog_max", "fog_min", "a box has both corners: fog_min=-3,-3,0 fog_max=3,3,3");
                let (fog, fog_color, fog_aniso) =
                    (c.num("fog"), c.v3("fog_color"), c.num("fog_aniso"));
                let fog_box = match (c.v3("fog_min"), c.v3("fog_max")) {
                    (Some(a), Some(b)) => Some([
                        [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])],
                        [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])],
                    ]),
                    _ => None,
                };
                let (fog_height, fog_base) = (c.num("fog_height"), c.num("fog_base"));
                let noise = fog_noise(&mut c, "fog");
                w.fog_over = c.rfs("fog_over", Kind::Object).filter(|_| fog.is_some_and(|d| d > 0.0) && fog_height.is_some_and(|h| h > 0.0)).unwrap_or_default();
                w.fog_bounces = c.int("fog_bounces").map_or(w.fog_bounces, |n| n.clamp(0, 64) as u32);
                w.fog = fog.filter(|d| *d > 0.0).map(|density| {
                    let d = kiln_ir::Fog::default();
                    let height = fog_height.unwrap_or(d.height).max(0.0);
                    kiln_ir::Fog {
                        density,
                        color: fog_color.unwrap_or(d.color),
                        anisotropy: fog_aniso.unwrap_or(d.anisotropy).clamp(-0.95, 0.95),
                        bounds: fog_box,
                        height,
                        // without a height the base does nothing: fog_height=0 clears both
                        base: fog_base.filter(|_| height > 0.0).unwrap_or(d.base),
                        noise,
                    }
                });
                w.extras = c.json("x").unwrap_or_default();
                c.done("");
            }
            "extra" => {
                if st.pos.len() != 2 || !st.kv.is_empty() {
                    errs.push(Error::new(
                        st.no,
                        st.kw_col,
                        "extra needs a key and one JSON value",
                        "extra <key> {\"json\": 1}",
                    ));
                    continue;
                }
                let key = match unquote(&st.pos[0], st.no) {
                    Ok(k) => k,
                    Err(e) => {
                        errs.push(e);
                        continue;
                    }
                };
                match serde_json::from_str::<serde_json::Value>(&st.pos[1].text) {
                    Ok(v) => {
                        if s.extras.insert(key.clone(), v).is_some() {
                            errs.push(Error::new(
                                st.no,
                                st.pos[0].col,
                                format!("extra '{key}' given twice"),
                                "keep one",
                            ));
                        }
                    }
                    Err(e) => errs.push(Error::new(
                        st.no,
                        st.pos[1].col,
                        format!("bad JSON: {e}"),
                        "one JSON value on the same line",
                    )),
                }
            }
            "ramp" => {
                let Some(rid) = id(Kind::Ramp) else { continue };
                let name = unquote(&st.pos[0], st.no).unwrap_or_default();
                let interp = match st.pos.get(1).map(|t| t.text.to_lowercase()) {
                    Some(t) if RAMPS.contains(&t.as_str()) => {
                        RAMPS.iter().position(|r| *r == t).unwrap()
                    }
                    _ => {
                        let col = st.pos.get(1).map(|t| t.col).unwrap_or(st.kw_col);
                        errs.push(Error::new(
                            st.no,
                            col,
                            "ramp needs an interpolation",
                            format!(
                                "ramp {name} constant 0:0,0,0 0.5:1,1,1 ({})",
                                RAMPS.join("|")
                            ),
                        ));
                        continue;
                    }
                };
                let mut stops = vec![];
                for t in st.pos.iter().skip(2) {
                    let r = (|| {
                        let (p, c) = t.text.split_once(':').ok_or_else(|| {
                            Error::new(
                                st.no,
                                t.col,
                                format!("bad stop '{}'", t.text),
                                "pos:r,g,b e.g. 0.5:1,1,1",
                            )
                        })?;
                        let pos = p_num(
                            &Tok {
                                text: p.into(),
                                col: t.col,
                            },
                            st.no,
                        )?;
                        let v = p_vec(
                            &Tok {
                                text: c.into(),
                                col: t.col + p.len() + 1,
                            },
                            st.no,
                            &[3, 4],
                            "colour",
                        )?;
                        Ok::<Stop, Error>(Stop {
                            pos,
                            color: [v[0], v[1], v[2], *v.get(3).unwrap_or(&1.0)],
                        })
                    })();
                    match r {
                        Ok(stp) => stops.push(stp),
                        Err(e) => errs.push(e),
                    }
                }
                for (k, _) in &st.kv {
                    errs.push(Error::new(
                        st.no,
                        k.col,
                        "ramp takes no key=value",
                        "ramp <name> <interp> pos:r,g,b ...",
                    ));
                }
                let ri = [
                    RampInterp::Constant,
                    RampInterp::Linear,
                    RampInterp::Ease,
                    RampInterp::Cardinal,
                    RampInterp::Bspline,
                ][interp];
                s.ramps.push(Ramp {
                    id: rid,
                    name,
                    interp: ri,
                    stops,
                });
            }
            "shader" => {
                if let Some(d) = crate::matgraph::def(st.no, st.kw_col, &st.pos, &s, &mut broken_shaders, &mut errs) {
                    s.mat_defs.push(d);
                }
            }
            "mat" => {
                let open = crate::openpbr::native(&st.pos, &st.kv, st.no, &mut errs);
                let open = open.map(|(pos, kv)| St { pos, kv, ..st.clone() });
                let st = open.as_ref().unwrap_or(st);
                let Some(mid) = id(Kind::Material) else {
                    continue;
                };
                // `mat X { ... }` or `mat X shader(...)`: a graph; `mat X laid() dust()` is one shader after the other
                let words = st.pos.iter().skip(1).take_while(|t| crate::matgraph::is_graph(&t.text)).count();
                let words = if st.pos.get(1).is_some_and(|t| t.text.starts_with('{')) { 1 } else { words };
                let gt = (words > 0).then(|| Tok {
                    text: st.pos[1..=words].iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join("; "),
                    ..st.pos[1].clone()
                });
                let graph = gt.and_then(|t| crate::matgraph::graph(&t, st.no, &s.mat_defs, &broken_shaders, &mut errs));
                extra_pos(
                    st,
                    1 + words,
                    &mut errs,
                    "mat <name> [{ graph }] key=value ... (e.g. base=0.8,0.1,0.1 rough=0.4)",
                );
                let mut c = C::new(st, &names, &mut errs);
                let mut m = Material::new(mid, &unquote(&st.pos[0], st.no).unwrap_or_default());
                let own = c.base();
                if let Some((_, Some(r))) = own {
                    (m.metal, m.rough) = (1.0, r);
                }
                m.metal = c.num("metal").unwrap_or(m.metal);
                m.rough = c.num("rough").unwrap_or(m.rough);
                m.ior = c.num("ior").unwrap_or(m.ior);
                m.transmission = c.num("transmission").unwrap_or(m.transmission);
                // glass is clear unless a colour is written; the default grey would take a third of the light of a bottle
                let glass = graph.as_ref().and_then(|g| g.out("transmission"));
                if m.transmission > 0.0 || glass.is_some_and(|a| !matches!(a, kiln_ir::MatArg::F(x) if *x <= 0.0)) {
                    m.base = [1.0; 4];
                }
                if let Some((base, _)) = own {
                    m.base = base;
                }
                m.clearcoat = c.num("clearcoat").unwrap_or(m.clearcoat);
                m.clearcoat_rough = c.num("clearcoat_rough").unwrap_or(m.clearcoat_rough);
                m.specular = c.num("specular").unwrap_or(m.specular);
                m.specular_color = c.v3("specular_color").unwrap_or(m.specular_color);
                m.aniso = c.num("aniso").unwrap_or(m.aniso);
                m.aniso_rot = c.ang("aniso_rot").unwrap_or(m.aniso_rot);
                m.emit = c.v3("emit").unwrap_or(m.emit);
                m.emit_strength = c.num("emit_strength").unwrap_or(m.emit_strength);
                if let Some(i) = c.en("alpha", ALPHAS) {
                    m.alpha = [AlphaMode::Opaque, AlphaMode::Mask, AlphaMode::Blend][i];
                }
                m.cutoff = c.num("cutoff").unwrap_or(m.cutoff);
                m.cull = c.boolean("cull").unwrap_or(m.cull);
                m.unlit = c.boolean("unlit").unwrap_or(m.unlit);
                m.normal_scale = c.num("normal_scale").unwrap_or(m.normal_scale);
                m.relief = c.num("relief").unwrap_or(m.relief).max(0.0);
                m.ao = c.num("ao").unwrap_or(m.ao);
                m.vertex_color = c.boolean("vcol").unwrap_or(m.vertex_color);
                m.clearcoat_normal_scale = c
                    .num("clearcoat_normal_scale")
                    .unwrap_or(m.clearcoat_normal_scale);
                c.off("toon", Kind::Ramp);
                m.toon = c.rf("toon", Kind::Ramp);
                m.rim = c.num("rim").unwrap_or(m.rim);
                m.bevel = c.num("bevel").unwrap_or(m.bevel).max(0.0);
                m.vary = c.num("vary").unwrap_or(m.vary).clamp(0.0, 1.0);
                m.clear_shadow = c.en("shadow", MAT_SHADOWS).map_or(m.clear_shadow, |i| i == 1);
                m.translucency = c
                    .num("translucency")
                    .unwrap_or(m.translucency)
                    .clamp(0.0, 1.0);
                m.translucency_color = c.v3("translucency_color").or(m.translucency_color);
                m.subsurface = c.num("subsurface").unwrap_or(m.subsurface).clamp(0.0, 1.0);
                m.subsurface_radius = c
                    .v3("subsurface_radius")
                    .unwrap_or(m.subsurface_radius)
                    .map(|r| r.max(0.0));
                m.subsurface_anisotropy = c
                    .num("subsurface_anisotropy")
                    .unwrap_or(m.subsurface_anisotropy)
                    .clamp(-0.99, 0.99);
                let d = kiln_ir::Layers::default();
                // never the wrong way round: a colour or a roughness without its layer does nothing
                for (k, of, hint) in [("sheen_rough", "sheen", "sheen=1"), ("sheen_color", "sheen", "sheen=1"), ("film_ior", "film", "film=400 (nanometres)"), ("film_weight", "film", "film=400 (nanometres)")] {
                    c.needs(k, of, hint);
                }
                m.layers = kiln_ir::Layers {
                    sheen: c.num("sheen").unwrap_or(d.sheen).clamp(0.0, 1.0),
                    sheen_rough: c.num("sheen_rough").unwrap_or(d.sheen_rough).clamp(0.0, 1.0),
                    sheen_color: c.v3("sheen_color").unwrap_or(d.sheen_color),
                    coat_color: c.v3("clearcoat_color").unwrap_or(d.coat_color),
                    coat_ior: c.num("clearcoat_ior").unwrap_or(d.coat_ior).clamp(1.0, 3.0),
                    coat_dark: c.num("clearcoat_dark").map(|v| v.clamp(0.0, 1.0)),
                    film: c.num("film").unwrap_or(d.film).max(0.0),
                    film_ior: c.num("film_ior").unwrap_or(d.film_ior).clamp(1.0, 3.0),
                    film_weight: c.num("film_weight").unwrap_or(d.film_weight).clamp(0.0, 1.0),
                    dispersion: c.num("dispersion").unwrap_or(d.dispersion).max(0.0),
                    diffuse_rough: c.num("diffuse_rough").unwrap_or(d.diffuse_rough).clamp(0.0, 1.0),
                    glass_depth: c.num("glass_depth").unwrap_or(d.glass_depth).max(0.0),
                }
                .kept();
                needs_density(&mut c, "volume", &["volume_color", "volume_aniso", "volume_soft", "volume_noise", "volume_noise_size", "volume_wind"], "volume=3");
                let (vol, vol_color) = (c.num("volume"), c.v3("volume_color"));
                let (vol_aniso, vol_soft) = (c.num("volume_aniso"), c.num("volume_soft"));
                let noise = fog_noise(&mut c, "volume");
                m.volume = vol.filter(|d| *d > 0.0).map(|density| {
                    let d = kiln_ir::Volume::default();
                    kiln_ir::Volume {
                        density,
                        color: vol_color.unwrap_or(d.color),
                        anisotropy: vol_aniso.unwrap_or(d.anisotropy).clamp(-0.95, 0.95),
                        soft: vol_soft.unwrap_or(d.soft).clamp(0.0, 1.0),
                        noise,
                    }
                });
                for slot in TexSlot::ALL {
                    let k = slot.key();
                    let src = c.text(&format!("{k}_tex"));
                    let uv = c.int(&format!("{k}_tex_uv"));
                    let xf = c.get(&format!("{k}_tex_xf"), |t, no| {
                        let p = split(t, ',');
                        if p.len() != 5 {
                            return Err(Error::new(
                                no,
                                t.col,
                                "tex_xf needs 5 numbers",
                                "offset_x,offset_y,rot_deg,scale_x,scale_y",
                            ));
                        }
                        Ok(TexXf {
                            offset: [p_num(&p[0], no)?, p_num(&p[1], no)?],
                            rotation: p_ang(&p[2], no)?,
                            scale: [p_num(&p[3], no)?, p_num(&p[4], no)?],
                        })
                    });
                    let wrap = c.en(&format!("{k}_tex_wrap"), &Wrap::NAMES);
                    let filter = c.en(&format!("{k}_tex_filter"), &Filter::NAMES);
                    // a `tex` line's name stands for its generated file
                    let src = src.map(|n| match names.contains_key(&(Kind::Texture, n.clone())) {
                        true => format!("tex/{n}.png"),
                        false => n,
                    });
                    match src {
                        Some(src) => m.tex.push(Tex {
                            slot,
                            src: AssetRef::parse(&src),
                            uv: uv.unwrap_or(0).max(0) as u32,
                            xf,
                            wrap: [Wrap::Repeat, Wrap::Clamp, Wrap::Mirror][wrap.unwrap_or(0)],
                            filter: [Filter::Linear, Filter::Nearest][filter.unwrap_or(0)],
                        }),
                        None if uv.is_some()
                            || xf.is_some()
                            || wrap.is_some()
                            || filter.is_some() =>
                        {
                            c.errs.push(Error::new(
                                c.no,
                                1,
                                format!("{k}_tex_uv/xf/wrap/filter without {k}_tex"),
                                format!("add {k}_tex=\"file.glb#img:Name\""),
                            ))
                        }
                        None => {}
                    }
                }
                // a graph that sets alpha blends, as Blender does, unless `alpha=` says otherwise; toon has no alpha
                if m.toon.is_none() && graph.as_ref().is_some_and(|g| g.out("alpha").is_some()) && !st.kv.iter().any(|(k, _)| k.text == "alpha") {
                    m.alpha = AlphaMode::Blend;
                }
                m.graph = graph;
                m.extras = c.json("x").unwrap_or_default();
                c.done("");
                s.materials.push(m);
            }
            "mesh" => {
                let Some(mid) = id(Kind::Mesh) else { continue };
                let name = unquote(&st.pos[0], st.no).unwrap_or_default();
                let mut c = C::new(st, &names, &mut errs);
                let how = st.pos.get(1).map(|t| t.text.to_lowercase());
                let src = match how.as_deref() {
                    Some("from") => match st.pos.get(2) {
                        Some(t) => {
                            MeshSrc::Ref(AssetRef::parse(&unquote(t, st.no).unwrap_or_default()))
                        }
                        None => {
                            c.errs.push(Error::new(
                                st.no,
                                st.pos[1].col,
                                "from needs a file",
                                "mesh X from \"scene.glb#Node\"",
                            ));
                            continue;
                        }
                    },
                    Some(p) if Prim::default_of(p).is_some() => {
                        let keys = PRIM_KEYS.iter().find(|(n, _)| *n == p).unwrap().1;
                        let dflt = crate::print::prim_vals(&Prim::default_of(p).unwrap());
                        let v: Vec<f32> = keys
                            .iter()
                            .enumerate()
                            .map(|(i, (k, _))| {
                                // `seg` is what agents call a cylinder/cone's `verts`
                                let v = c.num(k);
                                let v = if *k == "verts" {
                                    v.or_else(|| c.num("seg"))
                                } else {
                                    v
                                };
                                v.unwrap_or(dflt[i])
                            })
                            .collect();
                        let u = |x: f32| x.max(0.0).round() as u32;
                        MeshSrc::Prim(match p {
                            "cube" => Prim::Cube { size: v[0] },
                            "plane" => Prim::Plane { size: v[0] },
                            "sphere" => Prim::Sphere {
                                r: v[0],
                                seg: u(v[1]),
                                rings: u(v[2]),
                            },
                            "ico" => Prim::Ico {
                                r: v[0],
                                subdiv: u(v[1]),
                            },
                            "cylinder" => Prim::Cylinder {
                                r: v[0],
                                depth: v[1],
                                verts: u(v[2]),
                            },
                            "cone" => Prim::Cone {
                                r1: v[0],
                                r2: v[1],
                                depth: v[2],
                                verts: u(v[3]),
                            },
                            "star" => Prim::Star {
                                r: v[0],
                                inner: v[1],
                                points: u(v[2]).max(2),
                            },
                            "poly" => Prim::Poly {
                                r: v[0],
                                sides: u(v[1]).max(3),
                            },
                            "rrect" => Prim::Rrect {
                                w: v[0],
                                h: v[1],
                                round: v[2],
                            },
                            _ => Prim::Torus {
                                r: v[0],
                                minor: v[1],
                                seg: u(v[2]),
                                rings: u(v[3]),
                            },
                        })
                    }
                    other => {
                        let col = st.pos.get(1).map(|t| t.col).unwrap_or(st.kw_col);
                        let got = other.unwrap_or("nothing");
                        c.errs.push(Error::new(
                            st.no,
                            col,
                            format!(
                                "mesh {name}: expected `from \"file\"` or a primitive, got '{got}'"
                            ),
                            "from \"scene.glb#Node\" | cube plane sphere ico cylinder cone torus star poly rrect",
                        ));
                        continue;
                    }
                };
                let used = if how.as_deref() == Some("from") { 3 } else { 2 };
                extra_pos(
                    st,
                    used,
                    &mut *c.errs,
                    "mesh <name> from \"file.glb#Node\" | <prim> key=value ... mat=a,b",
                );
                c.off("mat", Kind::Material);
                let mats = c.rfs("mat", Kind::Material).unwrap_or_default();
                let targets = c.words("targets").unwrap_or_default();
                let extras = c.json("x").unwrap_or_default();
                let why = match &src {
                    MeshSrc::Prim(p) => format!(
                        "{} takes {}",
                        p.name(),
                        PRIM_KEYS
                            .iter()
                            .find(|(n, _)| *n == p.name())
                            .unwrap()
                            .1
                            .iter()
                            .map(|k| k.0)
                            .collect::<Vec<_>>()
                            .join(" ")
                    ),
                    _ => "primitive sizes apply to `mesh X <prim>` only".into(),
                };
                c.done(&why);
                s.meshes.push(Mesh {
                    id: mid,
                    name,
                    src,
                    mats,
                    targets,
                    extras,
                });
            }
            "obj" | "light" | "cam" => {
                let Some(oid) = id(Kind::Object) else {
                    continue;
                };
                let name = unquote(&st.pos[0], st.no).unwrap_or_default();
                let mut o = Object::new(oid, &name);
                let lkind = if st.kw == "light" {
                    match st.pos.get(1).map(|t| t.text.to_lowercase()) {
                        Some(t) if LIGHTS.contains(&t.as_str()) => Some(
                            [
                                LightKind::Point,
                                LightKind::Sun,
                                LightKind::Spot,
                                LightKind::Area,
                            ][LIGHTS.iter().position(|l| *l == t).unwrap()],
                        ),
                        _ => {
                            let col = st.pos.get(1).map(|t| t.col).unwrap_or(st.kw_col);
                            errs.push(Error::new(
                                st.no,
                                col,
                                "light needs a type",
                                format!("light {name} point|sun|spot|area power=1000"),
                            ));
                            continue;
                        }
                    }
                } else {
                    None
                };
                let hint = match st.kw.as_str() {
                    "obj" => "obj takes key=value; for a primitive declare `mesh box cube` and use mesh=box",
                    "light" => "light <name> <type> key=value ...",
                    _ => "cam <name> key=value ...",
                };
                extra_pos(st, if lkind.is_some() { 2 } else { 1 }, &mut errs, hint);
                let mut c = C::new(st, &names, &mut errs);
                let meshed = c.has("mesh");
                match (st.kw.as_str(), lkind) {
                    ("light", Some(k)) => {
                        let mut l = Light::new(k);
                        if k == LightKind::Sun {
                            if c.has("power") {
                                let col = c.kv["power"].col.saturating_sub(6);
                                c.errs.push(Error::new(
                                    c.no,
                                    col,
                                    "sun uses strength= (Blender W/m²) or lux=",
                                    "e.g. strength=4",
                                ));
                                c.kv.remove("power");
                            }
                            if let Some(v) = c.get("strength", p_f64) {
                                l.power = sun_to_lux(v);
                            }
                            l.power = c.num("lux").unwrap_or(l.power);
                        } else {
                            l.power = c.num("power").unwrap_or(l.power);
                        }
                        l.color = c.v3("color").unwrap_or(l.color);
                        l.radius = c.num("radius").unwrap_or(l.radius);
                        l.angle = c.ang("angle").unwrap_or(l.angle);
                        l.cone = c.ang("cone").unwrap_or(l.cone);
                        l.blend = c.num("blend").unwrap_or(l.blend);
                        if let Some(i) = c.en("shape", SHAPES) {
                            l.shape = [
                                AreaShape::Square,
                                AreaShape::Rectangle,
                                AreaShape::Disk,
                                AreaShape::Ellipse,
                            ][i];
                        }
                        l.size = c.v2("size").unwrap_or(l.size);
                        let spread = c.get("spread", |t, no| match p_num(t, no)? {
                            v if (0.0..=180.0).contains(&v) => Ok(v.to_radians()),
                            v => Err(Error::new(no, t.col, format!("spread={v} is not between 1 and 180"), "degrees the light opens to; 180 is all of it")),
                        });
                        l.spread = spread.unwrap_or(l.spread);
                        l.soft = c.num("soft").map_or(l.soft, |v| v.clamp(0.0, 1.0));
                        l.shadow = c.boolean("shadow").unwrap_or(l.shadow);
                        c.off("only", Kind::Object);
                        // a name that no line has may be one that code makes: known once all blocks are read
                        for x in c.get("only", |t, no| {
                            let one = |p: &Tok| Ok((unquote(p, no)?, C::resolve(&names, p, no, Kind::Object, "obj")));
                            split(t, ',').iter().map(one).collect::<Result<Vec<_>, Error>>()
                        }).unwrap_or_default() {
                            match x {
                                (_, Ok(id)) => l.only.push(id),
                                (n, Err(e)) => {
                                    l.only_made.push(n.clone());
                                    made_names.push((n, e));
                                }
                            }
                        }
                        l.sky = c.boolean("sky").unwrap_or(l.sky) && l.kind == kiln_ir::LightKind::Sun;
                        l.range = c.num("range");
                        l.soft_falloff = c.boolean("soft_falloff").unwrap_or(l.soft_falloff);
                        // colour temperature, kelvin (tints color)
                        l.temp = c.num("temp");
                        o.kind = ObjKind::Light(l);
                    }
                    ("cam", _) => {
                        let mut cam = Camera::default();
                        if let Some(v) = c.num("ortho") {
                            cam.proj = Proj::Ortho;
                            cam.ortho_scale = v;
                        }
                        // `sensor=super35` is its width and height; `lens=portrait` sees the same on any of them
                        if let Some(s) = c.get("sensor", |t, no| {
                            match kiln_ir::camera::sensor(&unquote(t, no)?) {
                                Some(s) => Ok([s[0], s[1]]),
                                None => p_num(t, no)
                                    .map(|v| [v, Camera::default().sensor_height])
                                    .map_err(|e| Error {
                                        hint: named(&kiln_ir::camera::SENSORS.map(|s| s.0)),
                                        ..e
                                    }),
                            }
                        }) {
                            [cam.sensor, cam.sensor_height] = s;
                        }
                        let (w, d) = (cam.sensor, cam.lens);
                        let given = c.get("lens", |t, no| {
                            match kiln_ir::camera::lens(&unquote(t, no)?, w) {
                                Some(l) => Ok(l),
                                None => p_num(t, no).map_err(|e| Error {
                                    hint: named(&kiln_ir::camera::LENSES.map(|l| l.0)),
                                    ..e
                                }),
                            }
                        });
                        cam.lens = given.unwrap_or(d);
                        cam.sensor_height = c.num("sensor_height").unwrap_or(cam.sensor_height);
                        if let Some(i) = c.en("fit", FITS) {
                            cam.fit =
                                [SensorFit::Auto, SensorFit::Horizontal, SensorFit::Vertical][i];
                        }
                        if let Some(v) = c.nrange("clip") {
                            (cam.clip, cam.clip_set) = (v, true);
                        }
                        cam.shift = c.v2("shift").unwrap_or(cam.shift);
                        let own_lens = given.is_some() || c.has("fov");
                        cam_kind(&mut c, &mut cam, given);
                        cam.shot = shots::keys(&mut c, st);
                        if let (Some(s), false) = (&cam.shot, own_lens) {
                            cam.lens = s.lens() * cam.sensor / 36.0;
                        }
                        cam.blur = c.en("blur", &kiln_ir::shot::Blur::NAMES).map(|i| kiln_ir::shot::Blur::ALL[i]);
                        let names = c.names;
                        // `sharp=none focus_obj=none`: not any more
                        for k in ["sharp", "focus_obj"] {
                            c.off(k, Kind::Object);
                        }
                        cam.sharp = c.get("sharp", |t, no| match p_num(t, no) {
                            Ok(v) => Ok(kiln_ir::shot::Sharp::At(v.max(1e-3))),
                            Err(_) => C::resolve(names, t, no, Kind::Object, "obj").map(kiln_ir::shot::Sharp::On),
                        });
                        // what is left to Kiln is 0
                        let own = cam.shot.is_none() && cam.blur.is_none() && cam.sharp.is_none();
                        // focus=<object>: focus on it (Blender's focus object)
                        if c.kv.get("focus").is_some_and(|t| p_num(t, st.no).is_err()) {
                            if let Some(t) = c.kv.remove("focus") {
                                c.kv.insert("focus_obj".into(), t);
                            }
                        }
                        if [
                            "fstop",
                            "focus",
                            "focus_obj",
                            "blades",
                            "aperture_rot",
                            "aperture_ratio",
                        ]
                        .iter()
                        .any(|k| c.has(k))
                        {
                            let d = Dof::default();
                            let d = if own { d } else { Dof { fstop: 0.0, focus: 0.0, ..d } };
                            cam.dof = Some(Dof {
                                fstop: c.num("fstop").unwrap_or(d.fstop),
                                focus: c.num("focus").unwrap_or(d.focus),
                                focus_obj: c.rf("focus_obj", Kind::Object),
                                blades: c
                                    .int("blades")
                                    .map(|v| v.max(0) as u32)
                                    .unwrap_or(d.blades),
                                rotation: c.ang("aperture_rot").unwrap_or(d.rotation),
                                ratio: c.num("aperture_ratio").unwrap_or(d.ratio),
                            });
                        }
                        o.kind = ObjKind::Camera(cam);
                    }
                    _ => {
                        if let Some(mesh) = c.rf("mesh", Kind::Mesh) {
                            let outline = if c.has("outline") {
                                let d = Outline::default();
                                Some(Outline {
                                    thickness: c.num("outline").unwrap_or(d.thickness),
                                    ink: c.rf("ink", Kind::Material),
                                    offset: c.num("outline_offset").unwrap_or(d.offset),
                                    flip: c.boolean("outline_flip").unwrap_or(d.flip),
                                    rim: c.boolean("outline_rim").unwrap_or(d.rim),
                                    mat_offset: c
                                        .int("outline_mat_offset")
                                        .map(|v| v as i32)
                                        .unwrap_or(d.mat_offset),
                                    baked: c.boolean("outline_baked").unwrap_or(d.baked),
                                })
                            } else {
                                None
                            };
                            o.kind = ObjKind::Mesh(MeshInst {
                                mesh,
                                skin: c.rf("skin", Kind::Skin),
                                morph: c.nums("morph").unwrap_or_default(),
                                outline,
                            });
                        }
                    }
                }
                let (parent, xf, vis, tags) = c.xf();
                (o.parent, o.xf, o.visible, o.tags) = (parent, xf, vis, tags);
                o.src = c.text("src").map(|s| AssetRef::parse(&s));
                if st.kw == "obj" && matches!(o.kind, ObjKind::Mesh(_) | ObjKind::Empty) {
                    c.off("mat", Kind::Material);
                    o.mats = c.rfs("mat", Kind::Material).unwrap_or_default();
                    // a mesh= nobody knows is said by itself
                    if o.kind == ObjKind::Empty && !o.mats.is_empty() && !meshed {
                        bare.push((o.id, st.no));
                    }
                }
                if st.kw == "obj" {
                    o.shadow = c.boolean("shadow").unwrap_or(true);
                    o.camera = c.boolean("camera").unwrap_or(true);
                    o.shadow_catcher = c.boolean("shadow_catcher").unwrap_or(false);
                    o.holdout = c.boolean("holdout").unwrap_or(false);
                    o.subsurf = subsurf(&mut c, st.no);
                    o.uv = uv(&mut c, st.no);
                    o.disp = disp(&mut c, st.no).map(Box::new);
                }
                if st.kw == "obj"
                    && ["pose_pos", "pose_rot", "pose_scale"]
                        .iter()
                        .any(|k| c.has(k))
                {
                    let d = Transform::default();
                    o.pose = Some(Transform {
                        pos: c.v3("pose_pos").unwrap_or(d.pos),
                        rot: c.ang3("pose_rot").unwrap_or(d.rot),
                        scale: c.v3("pose_scale").unwrap_or(d.scale),
                    });
                }
                o.extras = c.json("x").unwrap_or_default();
                if st.kw == "obj" {
                    o.armature = c.rf("armature", Kind::Object);
                    o.parent_bone = c.text("bone");
                    if o.armature.is_some() || o.parent_bone.is_some() {
                        rig_objs.push((o.id, st.no));
                    }
                }
                let why = match st.kw.as_str() {
                    "obj" => "skin/morph/outline/ink need mesh=",
                    "light" => "sun uses strength=/lux=, other lights power=",
                    _ => "",
                };
                c.done(why);
                s.objects.push(o);
            }
            "skin" => {
                let Some(sid) = id(Kind::Skin) else { continue };
                let name = unquote(&st.pos[0], st.no).unwrap_or_default();
                let mut ibm = Ibm::Rest;
                let mut used = 1;
                if st.pos.get(1).map(|t| t.text.as_str()) == Some("from") {
                    match st.pos.get(2) {
                        Some(t) => {
                            ibm = Ibm::Ref(AssetRef::parse(&unquote(t, st.no).unwrap_or_default()))
                        }
                        None => errs.push(Error::new(
                            st.no,
                            st.pos[1].col,
                            "from needs a file",
                            "skin X from \"scene.glb#skin:Name\"",
                        )),
                    }
                    used = 3;
                }
                extra_pos(
                    st,
                    used,
                    &mut errs,
                    "skin <name> [from \"file.glb#skin:Name\"] root=Hips joints=a,b,c",
                );
                let mut c = C::new(st, &names, &mut errs);
                if let Some(i) = c.en("ibm", IBMS) {
                    ibm = if i == 0 { Ibm::Identity } else { Ibm::Rest };
                }
                let root = c.rf("root", Kind::Object);
                if !c.has("joints") {
                    let hint = format!("skin {} joints=Hips,Spine,Head", crate::edit::name(&name));
                    c.errs.push(Error::new(c.no, 1, "a skin needs joints=, the objects that move it", hint));
                }
                let joints = c.rfs("joints", Kind::Object).unwrap_or_default();
                c.done("");
                s.skins.push(Skin {
                    id: sid,
                    name,
                    joints,
                    root,
                    ibm,
                });
            }
            "clip" => {
                let Some(cid) = id(Kind::Clip) else { continue };
                let name = unquote(&st.pos[0], st.no).unwrap_or_default();
                let mut src = None;
                let mut used = 1;
                if st.pos.get(1).map(|t| t.text.as_str()) == Some("from") {
                    match st.pos.get(2) {
                        Some(t) => {
                            src = Some(AssetRef::parse(&unquote(t, st.no).unwrap_or_default()))
                        }
                        None => errs.push(Error::new(
                            st.no,
                            st.pos[1].col,
                            "from needs a file",
                            "clip X from \"scene.glb#anim:Name\"",
                        )),
                    }
                    used = 3;
                }
                extra_pos(
                    st,
                    used,
                    &mut errs,
                    "clip <name> [from \"file.glb#anim:Name\"]; keys go on `track` lines",
                );
                let mut c = C::new(st, &names, &mut errs);
                let names_ref = c.names;
                let bind = c
                    .get("bind", |t, no| {
                        split(t, ',')
                            .iter()
                            .map(|p| {
                                let ab = split(p, ':');
                                let [a, b] = &ab[..] else {
                                    return Err(Error::new(
                                        no,
                                        p.col,
                                        "bind needs src:obj pairs",
                                        "bind=Armature:Rig (quote names that contain ':')",
                                    ));
                                };
                                let src = unquote(a, no)?;
                                let obj = C::resolve(names_ref, b, no, Kind::Object, "obj")?;
                                Ok((src, obj))
                            })
                            .collect::<Result<Vec<_>, Error>>()
                    })
                    .unwrap_or_default();
                let extras = c.json("x").unwrap_or_default();
                c.done("");
                s.clips.push(Clip {
                    id: cid,
                    name,
                    src,
                    bind,
                    tracks: vec![],
                    extras,
                });
            }
            "track" => {
                let hint = "track <clip> <obj>.<prop> linear 0:0,0,0 30:0,0,1";
                let mut look = false;
                for (k, _) in &st.kv {
                    let g = crate::guess::guess("track", &k.text);
                    look |= g.is_some();
                    let hint = g.unwrap_or(hint);
                    errs.push(Error::new(st.no, k.col, "track takes no key=value", hint));
                }
                if look {
                    continue;
                }
                let (Some(ct), Some(tt)) = (st.pos.first(), st.pos.get(1)) else {
                    errs.push(Error::new(
                        st.no,
                        st.kw_col,
                        "track needs a clip and a target",
                        hint,
                    ));
                    continue;
                };
                let clip = match C::resolve(&names, ct, st.no, Kind::Clip, "clip") {
                    Ok(c) => c,
                    Err(e) => {
                        errs.push(e);
                        continue;
                    }
                };
                let (on, pn, pcol) = if tt.text.starts_with('"') {
                    match tt.text[1..].find('"') {
                        Some(i) => (
                            tt.text[..i + 2].to_string(),
                            tt.text[i + 2..].trim_start_matches('.').to_string(),
                            tt.col + i + 3,
                        ),
                        None => (tt.text.clone(), String::new(), tt.col),
                    }
                } else {
                    match tt.text.rsplit_once('.') {
                        Some((a, b)) => (a.to_string(), b.to_string(), tt.col + a.len() + 1),
                        None => (tt.text.clone(), String::new(), tt.col),
                    }
                };
                let target = match C::resolve(
                    &names,
                    &Tok {
                        text: on,
                        col: tt.col,
                    },
                    st.no,
                    Kind::Object,
                    "obj",
                ) {
                    Ok(t) => t,
                    Err(e) => {
                        errs.push(e);
                        continue;
                    }
                };
                // a sun's `strength` is its power in other units, as on its own line
                let sun = pn == "strength";
                let Some(prop) = Prop::ALL.iter().copied().find(|p| p.key() == pn).or(sun.then_some(Prop::Power)) else {
                    errs.push(Error::new(
                        st.no,
                        pcol,
                        format!("unknown property '{pn}'"),
                        format!("{} (write obj.prop)", suggest(&pn, PROPS.iter().copied())),
                    ));
                    continue;
                };
                if sun {
                    suns.push((target, st.no, pcol));
                }
                let mut k0 = 2;
                let mut interp = Interp::Linear;
                if let Some(t) = st.pos.get(2) {
                    if let Some(i) = INTERPS.iter().position(|x| *x == t.text.to_lowercase()) {
                        interp = [Interp::Step, Interp::Linear, Interp::Cubic][i];
                        k0 = 3;
                    }
                }
                let per = if interp == Interp::Cubic { 3 } else { 1 };
                let (mut times, mut values, mut width) = (vec![], vec![], None::<usize>);
                for t in st.pos.iter().skip(k0) {
                    let r = (|| {
                        let (a, b) = t.text.split_once(':').ok_or_else(|| {
                            Error::new(
                                st.no,
                                t.col,
                                format!("bad key '{}'", t.text),
                                "frame:value[,value...] e.g. 30:0,0,1",
                            )
                        })?;
                        let time = p_num(
                            &Tok {
                                text: a.into(),
                                col: t.col,
                            },
                            st.no,
                        )?;
                        let groups: Vec<&str> = b.split('/').collect();
                        if groups.len() != per {
                            return Err(Error::new(
                                st.no,
                                t.col,
                                format!(
                                    "{} key needs {per} value group(s)",
                                    if per == 3 { "cubic" } else { "this" }
                                ),
                                "cubic keys are frame:in/value/out",
                            ));
                        }
                        let mut vals = vec![];
                        for g in groups {
                            let gt = Tok {
                                text: g.into(),
                                col: t.col + a.len() + 1,
                            };
                            let one = vals.len();
                            for p in split(&gt, ',') {
                                vals.push(if prop.is_angle() {
                                    p_ang(&p, st.no)?
                                } else if sun {
                                    sun_to_lux(p_f64(&p, st.no)?)
                                } else {
                                    p_num(&p, st.no)?
                                });
                            }
                            if prop == Prop::Size && vals.len() == one + 1 {
                                vals.push(vals[one]);
                            }
                        }
                        Ok::<(f32, Vec<f32>), Error>((time, vals))
                    })();
                    match r {
                        Ok((time, vals)) => {
                            let w = vals.len() / per;
                            let want = prop.width().or(width).unwrap_or(w);
                            if w != want {
                                errs.push(Error::new(
                                    st.no,
                                    t.col,
                                    format!(
                                        "{} needs {want} value(s) per key, got {w}",
                                        prop.key()
                                    ),
                                    hint,
                                ));
                                continue;
                            }
                            width = Some(w);
                            times.push(time);
                            values.extend(vals);
                        }
                        Err(e) => errs.push(e),
                    }
                }
                if times.is_empty() {
                    if errs.last().is_none_or(|e| e.line != st.no) {
                        errs.push(Error::new(st.no, tt.col, "track has no keys", hint));
                    }
                    continue;
                }
                if times.windows(2).any(|w| w[0] > w[1]) {
                    errs.push(Error::new(
                        st.no,
                        tt.col,
                        "keys out of order",
                        "write keys in increasing frame order",
                    ));
                }
                tracks.entry(clip).or_default().push(Track {
                    target,
                    prop,
                    interp,
                    times,
                    values,
                });
            }
            "shot" => {
                let Some(sid) = id(Kind::Shot) else { continue };
                let name = unquote(&st.pos[0], st.no).unwrap_or_default();
                extra_pos(st, 1, &mut errs, "shot <name> frames=0..59 cam=Camera");
                let mut c = C::new(st, &names, &mut errs);
                let Some((a, b)) = c.irange("frames") else {
                    c.errs.push(Error::new(
                        st.no,
                        st.kw_col,
                        format!("shot {name} needs frames="),
                        "frames=0..59",
                    ));
                    continue;
                };
                let (camera, ext) = match c.text("scene") {
                    Some(scene) => {
                        let camera = c.text("cam").unwrap_or_default();
                        let src = c.int("src").unwrap_or(0) as i32;
                        (None, Some(ExtShot { scene, camera, src }))
                    }
                    None => (c.rf("cam", Kind::Object), None),
                };
                let extras = c.json("x").unwrap_or_default();
                c.done("src= needs scene=");
                s.timeline.shots.push(Shot {
                    id: sid,
                    name,
                    start: a,
                    end: b,
                    camera,
                    ext,
                    extras,
                });
            }
            "tune" => {
                let Some(name) = need_name(st, &mut errs) else { continue };
                extra_pos(st, 1, &mut errs, "tune <name> frames=1..48 spp=24");
                if s.tune.iter().any(|t| t.name == name) {
                    errs.push(Error::new(st.no, st.pos[0].col, format!("duplicate tune name '{name}'"), "one line for each stretch"));
                    continue;
                }
                let mut c = C::new(st, &names, &mut errs);
                let said = c.has("frames");
                let frames = c.irange("frames");
                let set = kiln_tune::KNOBS.iter().filter_map(|k| {
                    let v = c.get(k.word, |t, no| by_hand(k, t, no))??;
                    Some((k.word.to_string(), v))
                });
                let set = set.collect();
                match frames {
                    Some((a, b)) if a <= b => s.tune.push(kiln_ir::Stretch { name, frames: [a, b], set }),
                    Some((a, b)) => c.errs.push(Error::new(st.no, st.kw_col, format!("frames={a}..{b} runs backwards"), format!("frames={b}..{a}"))),
                    None if !said => {
                        let own = "the .tune file beside the scene has the frames of Kiln's stretches";
                        let hint = format!("tune {} frames=1..48 spp=24; {own}", crate::edit::name(&name));
                        c.errs.push(Error::new(st.no, st.kw_col, format!("tune {name} needs frames="), hint));
                    }
                    None => {}
                }
            }
            "tex" => {
                let Some(tid) = id(Kind::Texture) else {
                    continue;
                };
                let name = unquote(&st.pos[0], st.no).unwrap_or_default();
                extra_pos(
                    st,
                    2,
                    &mut errs,
                    "tex <name> star points=5 fill=#ff4fa0 fill2=#9e2f5f",
                );
                let shape = st.pos.get(1).map(|t| t.text.clone());
                let mut c = C::new(st, &names, &mut errs);
                let mut tx = Texture::new(tid, &name);
                let keys = SHAPE_KEYS
                    .iter()
                    .find(|(n, _)| Some(*n) == shape.as_deref())
                    .map(|k| k.1);
                match (shape.as_deref().and_then(Shape2::default_of), keys) {
                    (Some(d), Some(keys)) => {
                        let mut g = |k: &str, v: f32| {
                            if keys.contains(&k) {
                                c.num(k).unwrap_or(v)
                            } else {
                                v
                            }
                        };
                        tx.shape = match d {
                            Shape2::Rect { w, h, round } => Shape2::Rect {
                                w: g("w", w),
                                h: g("h", h),
                                round: g("round", round),
                            },
                            Shape2::Disc { r } => Shape2::Disc { r: g("r", r) },
                            Shape2::Ring { r, inner } => Shape2::Ring {
                                r: g("r", r),
                                inner: g("inner", inner),
                            },
                            Shape2::Star { r, inner, points } => Shape2::Star {
                                r: g("r", r),
                                inner: g("inner", inner),
                                points: g("points", points as f32).round().max(2.0) as u32,
                            },
                            Shape2::Poly { r, sides } => Shape2::Poly {
                                r: g("r", r),
                                sides: g("sides", sides as f32).round().max(3.0) as u32,
                            },
                        };
                    }
                    _ => {
                        let col = st.pos.get(1).map(|t| t.col).unwrap_or(st.kw_col);
                        c.errs.push(Error::new(
                            st.no,
                            col,
                            format!(
                                "tex {name}: expected a shape, got '{}'",
                                shape.as_deref().unwrap_or("nothing")
                            ),
                            "rect disc ring star poly",
                        ));
                        continue;
                    }
                }
                tx.size = c
                    .int("size")
                    .map(|v| v.clamp(8, 4096) as u32)
                    .unwrap_or(tx.size);
                tx.fill = c.col("fill").unwrap_or(tx.fill);
                tx.fill2 = c.col("fill2");
                tx.bg = c.col("bg").unwrap_or(tx.bg);
                tx.extras = c.json("x").unwrap_or_default();
                c.done("");
                s.textures.push(tx);
            }
            "comp" => crate::comp::line(st.no, st.kw_col, &st.pos, &st.kv, &mut comps),
            "bone" | "pose" | "ik" | "con" => {
                crate::rig::line(st.no, st.kw_col, &st.kw, &st.pos, &st.kv, &mut rigs)
            }
            "strands" => strands::line(st, &names, &mut fur, &mut errs),
            "paint" => paint::line(st, &names, &mut coats, &mut errs),
            "code" => {
                crate::code::line(st.no, st.kw_col, &st.pos, &st.kv, bodies, &mut s, &mut errs)
            }
            "physics" | "body" | "cloth" | "joint" => {
                phys::line(st, &names, &mut s, &mut phys_acc, &mut errs)
            }
            "move" => all_moves.extend(moves::line(st, &names, &mut errs)),
            "particles" | "force" | "rule" | "smoke" | "liquid" => {
                let mut made = None;
                if let Some(n) = st.pos.first().and_then(|t| unquote(t, st.no).ok()) {
                    if matches!(st.kw.as_str(), "particles" | "smoke" | "liquid") && geo_new.remove(&n) {
                        if let Some(&oid) = names.get(&(Kind::Object, n.clone())) {
                            s.objects.push(Object::new(oid, &n));
                            made = s.objects.last_mut();
                        }
                    }
                }
                if st.kw == "smoke" {
                    smoke::line(st, &names, made, &mut smokes, &mut errs);
                    continue;
                }
                if st.kw == "liquid" {
                    liquid::line(st, &names, made, &mut liquids, &mut errs);
                    continue;
                }
                let raw = raw[st.no - 1];
                particles::line(st, raw, &names, made, &mut parts, &mut errs)
            }
            // after every sea, which may stand below: `water::line` further down
            "float" => floats.push(st),
            "water" | "wave" => {
                if let Some(n) = st.pos.first().and_then(|t| unquote(t, st.no).ok()) {
                    if st.kw == "water" && geo_new.remove(&n) {
                        if let Some(&oid) = names.get(&(Kind::Object, n.clone())) {
                            s.objects.push(Object::new(oid, &n));
                        }
                    }
                }
                water::line(st, &names, &mut seas, &mut errs)
            }
            "geo" => {
                let Some(on) = need_name(st, &mut errs) else {
                    continue;
                };
                let Some(&oid) = names.get(&(Kind::Object, on.clone())) else {
                    continue;
                };
                if geo_new.remove(&on) {
                    s.objects.push(Object::new(oid, &on));
                }
                let i = match geos.iter().position(|(g, _)| *g == oid) {
                    Some(i) => i,
                    None => {
                        geos.push((oid, crate::geo::Acc::default()));
                        geos.len() - 1
                    }
                };
                crate::geo::line(st.no, &st.pos, &st.kv, &mut geos[i].1, &mut errs);
            }
            "lineart" => {
                let Some(lid) = id(Kind::LineArt) else {
                    continue;
                };
                let name = unquote(&st.pos[0], st.no).unwrap_or_default();
                extra_pos(
                    st,
                    1,
                    &mut errs,
                    "lineart <name> source=scene edges=contour,crease",
                );
                let mut c = C::new(st, &names, &mut errs);
                let mut la = LineArt::new(lid, &name);
                la.source = c.text("source").unwrap_or(la.source);
                la.color = c.col("color").unwrap_or(la.color);
                la.radius = c.num("radius").unwrap_or(la.radius);
                la.opacity = c.num("opacity").unwrap_or(la.opacity);
                la.crease = c.ang("crease").unwrap_or(la.crease);
                if let Some(t) = c.kv.get("edges").cloned() {
                    let e = c.words("edges").unwrap_or_default();
                    for w in &e {
                        if !EDGE_TYPES.contains(&w.as_str()) {
                            c.errs.push(Error::new(
                                st.no,
                                t.col,
                                format!("unknown edge type '{w}'"),
                                suggest(w, EDGE_TYPES.iter().copied()),
                            ));
                        }
                    }
                    la.edges = e;
                }
                la.layer = c.text("layer").unwrap_or(la.layer);
                la.material = c.text("material").unwrap_or(la.material);
                la.extras = c.json("x").unwrap_or_default();
                c.done("");
                s.lineart.push(la);
            }
            _ => unreachable!(),
        }
    }
    for c in &mut s.clips {
        if let Some(t) = tracks.remove(&c.id) {
            c.tracks = t;
        }
    }
    if fresh || sts.iter().any(|st| st.kw == "comp") {
        s.render.comp = crate::comp::finish(&comps, s.render.bloom.as_ref(), &mut errs);
    }
    crate::rig::finish(&rigs, &mut s, &rig_objs, &mut errs);
    for (id, no, col) in suns {
        if !matches!(s.object(id).map(|o| &o.kind), Some(ObjKind::Light(l)) if l.kind == LightKind::Sun) {
            errs.push(Error::new(no, col, "strength keys are for a sun", "other lights: power"));
        }
    }
    for (oid, acc) in geos {
        crate::geo::finish(&acc, &mut errs);
        for (no, col, o) in &acc.objs {
            // what `code` makes is there before the graph runs
            if !names.contains_key(&(Kind::Object, o.clone())) && !s.code.iter().any(|c| c.makes(o)) {
                let objs = known(&names, Kind::Object);
                errs.push(Error::new(
                    *no,
                    *col,
                    format!("no object '{o}'"),
                    suggest(o, objs.iter().copied()),
                ));
            }
        }
        if let Some(o) = s.objects.iter_mut().find(|o| o.id == oid) {
            if matches!(o.kind, ObjKind::Light(_) | ObjKind::Camera(_)) {
                errs.push(Error::new(
                    acc.first,
                    1,
                    format!(
                        "geo on {} '{}'",
                        if matches!(o.kind, ObjKind::Light(_)) {
                            "light"
                        } else {
                            "camera"
                        },
                        o.name
                    ),
                    "geo goes on an obj (mesh or empty)",
                ));
            } else if !acc.graph.nodes.is_empty() {
                o.geo = Some(Box::new(acc.graph));
            }
        }
    }
    for (id, no) in bare {
        if s.object(id).is_some_and(|o| o.geo.is_none()) {
            errs.push(Error::new(
                no,
                1,
                "mat= on an object without a mesh",
                "give it mesh=, or a geo line that makes one",
            ));
        }
    }
    errs.extend(made_names.into_iter().filter(|(n, _)| !s.code.iter().any(|c| c.name == *n || c.makes(n))).map(|x| x.1));
    phys::finish(phys_acc, &mut s, &mut errs);
    // after the bodies: what physics moves has no moves of its own
    moves::finish(all_moves, &mut s, &mut errs);
    strands::finish(fur, &mut s, &mut errs);
    paint::finish(coats, &mut s, &mut errs);
    particles::finish(parts, &mut s, &mut errs);
    smoke::finish(smokes, &mut s, &mut errs);
    liquid::finish(liquids, &mut s, &mut errs);
    for st in floats {
        water::line(st, &names, &mut seas, &mut errs);
    }
    water::finish(seas, &mut s, &mut errs);
    if errs.is_empty() {
        for i in s.validate() {
            errs.push(Error::new(0, 0, i.msg, i.hint));
        }
    }
    // columns of a block that spans lines
    for e in &mut errs {
        if let Some(l) = logical.iter().find(|l| l.no == e.line && l.map.len() > 1) {
            (e.line, e.col) = l.place(e.col);
        }
    }
    if !errs.is_empty() {
        errs.sort_by_key(|e| (e.line, e.col));
        if errs.len() > 50 {
            let n = errs.len() - 50;
            errs.truncate(50);
            errs.push(Error::new(
                0,
                0,
                format!("... {n} more errors"),
                "fix the first ones and re-check",
            ));
        }
        return Err(errs);
    }
    if fresh {
        s.canonical_ids();
    }
    Ok(s)
}

/// The other keys of a fog do nothing without its density `k=`, and a density is not below 0 (0 = no fog).
fn needs_density(c: &mut C, k: &str, keys: &[&str], example: &str) {
    if let Some(key) = keys.iter().find(|key| c.has(key)) {
        c.needs(key, k, &format!("{example} (density per metre)"));
    }
    if let Some(t) = c.kv.get(k).filter(|t| p_num(t, c.no).is_ok_and(|v| v < 0.0)) {
        let e = Error::new(c.no, t.col, format!("{k}={} is below 0", t.text), format!("{example} (density per metre), {k}=0 for none"));
        c.errs.push(e);
    }
}

/// `clouds=` of a `world` line with what belongs to it.
fn clouds(c: &mut C) -> Option<kiln_ir::Clouds> {
    let word = c.text("clouds").map(|w| w.to_ascii_lowercase()).filter(|w| !matches!(w.as_str(), "none" | "off" | "false" | "0"))?;
    let known = kiln_ir::Clouds::NAMES.iter().find(|n| n.0 == word).map(|n| n.1);
    let Some(cover) = known.or_else(|| word.parse().ok().filter(|x| (0.0..=1.0).contains(x))) else {
        let col = c.kv.get("clouds").map_or(0, |t| t.col);
        let e = Error::new(c.no, col, format!("clouds={word} is not known"), "clouds=few, clouds=broken, clouds=overcast, or the share of the sky, 0 to 1");
        c.errs.push(e);
        return None;
    };
    let d = kiln_ir::Clouds::default();
    Some(kiln_ir::Clouds {
        cover,
        height: c.num("clouds_height").unwrap_or(d.height).clamp(20.0, 20_000.0),
        wind: c.v2("clouds_wind").unwrap_or(d.wind),
        seed: c.int("clouds_seed").map_or(d.seed, |n| n.max(0) as u32),
    })
}

/// `<p>_noise=`, `<p>_noise_size=`, `<p>_wind=` of `world fog=` and `mat volume=`.
fn fog_noise(c: &mut C, p: &str) -> kiln_ir::FogNoise {
    let d = kiln_ir::FogNoise::default();
    kiln_ir::FogNoise {
        amount: c.num(&format!("{p}_noise")).unwrap_or(d.amount).clamp(0.0, 1.0),
        size: c.num(&format!("{p}_noise_size")).unwrap_or(d.size).max(1e-3),
        wind: c.v3(&format!("{p}_wind")).unwrap_or(d.wind),
    }
}

fn named(names: &[&str]) -> String {
    format!("mm, or a name: {}", names.join(" "))
}

/// Panorama, field of view, ray code and stereo of a camera line. `lens`: as written.
fn cam_kind(c: &mut C<'_>, cam: &mut Camera, lens: Option<f32>) {
    use kiln_ir::camera::{self, Eyes, Layout, Pano, RayCode, Stereo};
    let deg = |v: [f32; 2]| v.map(f32::to_radians);
    let fov = c.ang("fov");
    if let Some(i) = c.en("pano", &Pano::NAMES) {
        cam.proj = Proj::Pano;
        let mut p = Pano::named(Pano::NAMES[i]).unwrap_or(Pano::Mirror);
        match &mut p {
            Pano::Equirect { lat, lon } => {
                *lat = c.nrange("lat").map_or(*lat, deg);
                *lon = c.nrange("lon").map_or(*lon, deg);
            }
            Pano::Equidistant { fov: f } => *f = fov.unwrap_or(*f),
            Pano::Equisolid { fov: f, lens: l } => {
                *f = fov.unwrap_or(*f);
                *l = lens.unwrap_or(*l);
                cam.lens = *l;
            }
            Pano::Poly { fov: f, k } => {
                *f = fov.unwrap_or(*f);
                let v = c.get("k", |t, no| {
                    let v: Vec<f32> = split(t, ',')
                        .iter()
                        .map(|p| p_num(p, no))
                        .collect::<Result<_, _>>()?;
                    <[f32; 5]>::try_from(v).map_err(|v| {
                        Error::new(
                            no,
                            t.col,
                            format!("k needs 5 numbers, got {}", v.len()),
                            "k0,k1,k2,k3,k4 of the lens, r in mm",
                        )
                    })
                });
                *k = v.unwrap_or(*k);
            }
            Pano::Cylinder { lon, tall, radius } => {
                *lon = c.nrange("lon").map_or(*lon, deg);
                *tall = c.nrange("tall").unwrap_or(*tall);
                *radius = c.num("radius").unwrap_or(*radius);
            }
            Pano::Mirror | Pano::Face => {}
        }
        cam.pano = Some(p);
    } else if let Some(f) = fov {
        // Blender's `angle`: over the side the sensor is fitted to
        let size = if cam.fit == SensorFit::Vertical {
            cam.sensor_height
        } else {
            cam.sensor
        };
        cam.lens = camera::fov_to_lens(f, size);
    }
    let ray = c.get("ray", |t, no| {
        let r = unquote(t, no)?;
        RayCode::new(&r).map_err(|e| Error::new(no, t.col + e.col, e.msg, e.hint))?;
        Ok(r)
    });
    if ray.is_some() {
        (cam.proj, cam.pano, cam.ray) = (Proj::Custom, None, ray);
    }
    if let Some(i) = c.en("stereo", EYES) {
        let d = Stereo::default();
        cam.stereo = Some(Stereo {
            mode: [Eyes::Offaxis, Eyes::Parallel, Eyes::Toe][i],
            ipd: c.num("ipd").unwrap_or(d.ipd),
            converge: c.num("converge").unwrap_or(d.converge),
            pivot: c.en("pivot", PIVOTS).map_or(d.pivot, |i| i as i8 - 1),
            spherical: c.boolean("spherical").unwrap_or(d.spherical),
            poles: c.nrange("poles").map(deg),
            layout: c.en("eyes", LAYOUTS).map_or(d.layout, |i| {
                [Layout::Sbs, Layout::Tb, Layout::Left, Layout::Right][i]
            }),
        });
    }
}

/// Shapes that exist as calls in code (`box(size=1)`), not as statements.
fn st_is_shape(kw: &str) -> bool {
    let more = ["box", "cube", "plane", "for", "copies"];
    more.contains(&kw) || crate::schema::PRIM_KEYS.iter().any(|p| p.0 == kw)
}

/// `subsurf=2 crease=30,0.5`.
fn subsurf(c: &mut C, line: usize) -> Option<kiln_ir::Subsurf> {
    let (n, cr) = (c.int("subsurf"), c.nums("crease"));
    let mut s = kiln_ir::Subsurf::new(0);
    match n {
        Some(n) if (0..=i64::from(kiln_ir::Subsurf::MAX)).contains(&n) => s.levels = n as u8,
        Some(n) => c.errs.push(Error::new(
            line,
            0,
            format!("subsurf={n}"),
            "0 to 6: how many times every face is split in four; 2 is smooth, 3 for close-ups",
        )),
        None if cr.is_some() => c.errs.push(Error::new(
            line,
            0,
            "crease= without subsurf=".to_string(),
            "subsurf=2 crease=30 keeps the edges folded more than 30 degrees sharp",
        )),
        None => return None,
    }
    match cr.as_deref() {
        None => {}
        Some(&[a]) if (0.0..=180.0).contains(&a) => s.angle = a,
        Some(&[a, w]) if (0.0..=180.0).contains(&a) && (0.0..=1.0).contains(&w) => {
            (s.angle, s.crease) = (a, w)
        }
        Some(_) => c.errs.push(Error::new(
            line,
            0,
            "crease= is an angle (0 to 180), then how sharp (0 to 1)".to_string(),
            "crease=30 keeps folds over 30 degrees sharp, crease=30,0.5 rounds them tightly",
        )),
    }
    (s.levels > 0).then_some(s)
}

/// `uv=box`, `uv=box,2`, `uv=auto`.
fn uv(c: &mut C, line: usize) -> Option<kiln_ir::UvMap> {
    let t = c.text("uv")?;
    let (kind, size) = t.split_once(',').map_or((&t[..], None), |x| (x.0, Some(x.1)));
    let size = size.map(|s| s.trim().parse::<f32>().ok().filter(|s| *s > 0.0 && s.is_finite()));
    match (kind.trim(), size) {
        ("auto", None) => Some(kiln_ir::UvMap::Auto),
        ("box", None) => Some(kiln_ir::UvMap::Box(1.0)),
        ("box", Some(Some(s))) => Some(kiln_ir::UvMap::Box(s)),
        _ => {
            c.errs.push(Error::new(
                line,
                0,
                format!("uv={t}"),
                "uv=box (a picture per metre), uv=box,2 (per 2 metres) or uv=auto (each face its own place in the picture)",
            ));
            None
        }
    }
}

/// `disp="rock.png" height=0.05 dice=4`.
fn disp(c: &mut C, line: usize) -> Option<kiln_ir::Disp> {
    let (src, h, px) = (c.text("disp"), c.nums("height"), c.num("dice"));
    let Some(src) = src else {
        if h.is_some() || px.is_some() {
            c.errs.push(Error::new(
                line,
                0,
                "height= and dice= belong to disp=".to_string(),
                "disp=\"assets/rock.png\" height=0.05",
            ));
        }
        return None;
    };
    let mut d = kiln_ir::Disp::new(src);
    match h.as_deref() {
        None => {}
        Some(&[h]) => d.height = h,
        Some(&[h, m]) if (0.0..=1.0).contains(&m) => (d.height, d.mid) = (h, m),
        Some(_) => c.errs.push(Error::new(
            line,
            0,
            "height= is metres from black to white, then the grey that stays in place (0 to 1)"
                .to_string(),
            "height=0.05 only rises, height=0.05,0.5 rises and sinks",
        )),
    }
    match px {
        None => {}
        Some(p) if (0.5..=64.0).contains(&p) => d.dice = p,
        Some(p) => c.errs.push(Error::new(
            line,
            0,
            format!("dice={p}"),
            "0.5 to 64: the longest triangle edge in pixels; 4 is the default, 1 to 2 for stills",
        )),
    }
    Some(d)
}

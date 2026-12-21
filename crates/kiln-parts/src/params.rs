//! Part parameters: typed specs with defaults, units and ranges; `k=v` parsing; the canonical key that names
//! a part instance (`table?d=0.6&h=0.75&w=1.2`); JSON Schema; the content hash.
use crate::PartError;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Parameter type with its default and range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ty {
    /// Length in metres.
    Len { def: f64, min: f64, max: f64 },
    /// Angle in degrees.
    Deg { def: f64, min: f64, max: f64 },
    /// Unitless number.
    Num { def: f64, min: f64, max: f64 },
    /// Integer (counts, segments).
    Int { def: i64, min: i64, max: i64 },
    /// `true` / `false`.
    Bool { def: bool },
    /// Free text up to `max` characters.
    Text { def: &'static str, max: usize },
    /// One of `opts`.
    Choice {
        def: &'static str,
        opts: &'static [&'static str],
    },
}

/// One parameter of a part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamSpec {
    pub key: &'static str,
    pub ty: Ty,
    pub doc: &'static str,
}

/// Length parameter (metres).
///
/// ```
/// let p = kiln_parts::params::len("w", 1.2, 0.1, 5.0, "width");
/// assert_eq!(p.key, "w");
/// ```
pub const fn len(key: &'static str, def: f64, min: f64, max: f64, doc: &'static str) -> ParamSpec {
    ParamSpec {
        key,
        ty: Ty::Len { def, min, max },
        doc,
    }
}

/// Angle parameter (degrees).
///
/// ```
/// assert_eq!(kiln_parts::params::deg("open", 0.0, 0.0, 120.0, "lid angle").key, "open");
/// ```
pub const fn deg(key: &'static str, def: f64, min: f64, max: f64, doc: &'static str) -> ParamSpec {
    ParamSpec {
        key,
        ty: Ty::Deg { def, min, max },
        doc,
    }
}

/// Unitless number parameter.
///
/// ```
/// assert_eq!(kiln_parts::params::num("k", 0.5, 0.0, 1.0, "ratio").key, "k");
/// ```
pub const fn num(key: &'static str, def: f64, min: f64, max: f64, doc: &'static str) -> ParamSpec {
    ParamSpec {
        key,
        ty: Ty::Num { def, min, max },
        doc,
    }
}

/// Integer parameter.
///
/// ```
/// assert_eq!(kiln_parts::params::int("seg", 32, 3, 128, "segments").key, "seg");
/// ```
pub const fn int(key: &'static str, def: i64, min: i64, max: i64, doc: &'static str) -> ParamSpec {
    ParamSpec {
        key,
        ty: Ty::Int { def, min, max },
        doc,
    }
}

/// Boolean parameter.
///
/// ```
/// assert_eq!(kiln_parts::params::flag("lid", true, "with lid").key, "lid");
/// ```
pub const fn flag(key: &'static str, def: bool, doc: &'static str) -> ParamSpec {
    ParamSpec {
        key,
        ty: Ty::Bool { def },
        doc,
    }
}

/// Text parameter.
///
/// ```
/// assert_eq!(kiln_parts::params::text("text", "KILN", 32, "glyphs").key, "text");
/// ```
pub const fn text(
    key: &'static str,
    def: &'static str,
    max: usize,
    doc: &'static str,
) -> ParamSpec {
    ParamSpec {
        key,
        ty: Ty::Text { def, max },
        doc,
    }
}

/// Choice parameter.
///
/// ```
/// assert_eq!(kiln_parts::params::choice("shape", "round", &["round", "square"], "outline").key, "shape");
/// ```
pub const fn choice(
    key: &'static str,
    def: &'static str,
    opts: &'static [&'static str],
    doc: &'static str,
) -> ParamSpec {
    ParamSpec {
        key,
        ty: Ty::Choice { def, opts },
        doc,
    }
}

/// A resolved parameter value.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Num(f64),
    Int(i64),
    Bool(bool),
    Str(String),
}

/// Every parameter of a part, resolved (defaults filled in), sorted by key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Params(pub BTreeMap<String, Val>);

impl Params {
    /// Number value (lengths in metres, angles in degrees); 0 if missing.
    ///
    /// ```
    /// let p = kiln_parts::params::defaults(&[kiln_parts::params::len("w", 1.5, 0.1, 9.0, "")]);
    /// assert_eq!(p.f("w"), 1.5);
    /// ```
    pub fn f(&self, k: &str) -> f64 {
        match self.0.get(k) {
            Some(Val::Num(v)) => *v,
            Some(Val::Int(i)) => *i as f64,
            _ => 0.0,
        }
    }

    /// Integer value; 0 if missing.
    ///
    /// ```
    /// let p = kiln_parts::params::defaults(&[kiln_parts::params::int("n", 4, 1, 9, "")]);
    /// assert_eq!(p.i("n"), 4);
    /// ```
    pub fn i(&self, k: &str) -> i64 {
        match self.0.get(k) {
            Some(Val::Int(i)) => *i,
            Some(Val::Num(v)) => *v as i64,
            _ => 0,
        }
    }

    /// Integer value as a count (never negative).
    ///
    /// ```
    /// let p = kiln_parts::params::defaults(&[kiln_parts::params::int("n", 4, 1, 9, "")]);
    /// assert_eq!(p.u("n"), 4usize);
    /// ```
    pub fn u(&self, k: &str) -> usize {
        self.i(k).max(0) as usize
    }

    /// Boolean value; false if missing.
    ///
    /// ```
    /// let p = kiln_parts::params::defaults(&[kiln_parts::params::flag("lid", true, "")]);
    /// assert!(p.b("lid"));
    /// ```
    pub fn b(&self, k: &str) -> bool {
        matches!(self.0.get(k), Some(Val::Bool(true)))
    }

    /// Text / choice value; "" if missing.
    ///
    /// ```
    /// let p = kiln_parts::params::defaults(&[kiln_parts::params::text("t", "HI", 8, "")]);
    /// assert_eq!(p.s("t"), "HI");
    /// ```
    pub fn s(&self, k: &str) -> &str {
        match self.0.get(k) {
            Some(Val::Str(s)) => s,
            _ => "",
        }
    }

    /// Canonical `k=v&k=v` form (all keys, sorted, canonical numbers, `%`-escaped text).
    ///
    /// ```
    /// use kiln_parts::params::*;
    /// let p = defaults(&[len("w", 1.2, 0.1, 9.0, ""), len("d", 0.6, 0.1, 9.0, "")]);
    /// assert_eq!(p.canonical(), "d=0.6&w=1.2");
    /// ```
    pub fn canonical(&self) -> String {
        self.0
            .iter()
            .map(|(k, v)| format!("{k}={}", fmt_val(v)))
            .collect::<Vec<_>>()
            .join("&")
    }

    /// Parameters as a JSON object (numbers, booleans, strings).
    ///
    /// ```
    /// let p = kiln_parts::params::defaults(&[kiln_parts::params::len("w", 1.0, 0.1, 9.0, "")]);
    /// assert_eq!(p.to_json()["w"], 1.0);
    /// ```
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        for (k, v) in &self.0 {
            m.insert(
                k.clone(),
                match v {
                    Val::Num(x) => json!(x),
                    Val::Int(i) => json!(i),
                    Val::Bool(b) => json!(b),
                    Val::Str(s) => json!(s),
                },
            );
        }
        Value::Object(m)
    }
}

/// Canonical number text: integers without a fraction, otherwise the shortest round-trip form of the value
/// rounded to 1e-9 (so `0.1+0.2` and `0.3` name the same part). `-0` prints as `0`.
///
/// ```
/// assert_eq!(kiln_parts::params::fmt_num(2.0), "2");
/// assert_eq!(kiln_parts::params::fmt_num(0.1 + 0.2), "0.3");
/// assert_eq!(kiln_parts::params::fmt_num(-0.0), "0");
/// ```
pub fn fmt_num(v: f64) -> String {
    let r = (v * 1e9).round() / 1e9;
    let r = if r == 0.0 { 0.0 } else { r };
    if r.fract() == 0.0 && r.abs() < 1e15 {
        format!("{}", r as i64)
    } else {
        format!("{r}")
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '%' => o.push_str("%25"),
            '&' => o.push_str("%26"),
            '=' => o.push_str("%3D"),
            ' ' => o.push_str("%20"),
            '?' => o.push_str("%3F"),
            '#' => o.push_str("%23"),
            _ => o.push(c),
        }
    }
    o
}

fn fmt_val(v: &Val) -> String {
    match v {
        Val::Num(x) => fmt_num(*x),
        Val::Int(i) => i.to_string(),
        Val::Bool(b) => b.to_string(),
        Val::Str(s) => esc(s),
    }
}

fn default_val(t: &Ty) -> Val {
    match *t {
        Ty::Len { def, .. } | Ty::Deg { def, .. } | Ty::Num { def, .. } => Val::Num(def),
        Ty::Int { def, .. } => Val::Int(def),
        Ty::Bool { def } => Val::Bool(def),
        Ty::Text { def, .. } | Ty::Choice { def, .. } => Val::Str(def.to_string()),
    }
}

/// All defaults.
///
/// ```
/// let p = kiln_parts::params::defaults(&[kiln_parts::params::flag("x", true, "")]);
/// assert_eq!(p.0.len(), 1);
/// ```
pub fn defaults(specs: &[ParamSpec]) -> Params {
    Params(
        specs
            .iter()
            .map(|s| (s.key.to_string(), default_val(&s.ty)))
            .collect(),
    )
}

fn range_text(t: &Ty) -> String {
    match *t {
        Ty::Len { min, max, .. } => format!("{}..{} m", fmt_num(min), fmt_num(max)),
        Ty::Deg { min, max, .. } => format!("{}..{} deg", fmt_num(min), fmt_num(max)),
        Ty::Num { min, max, .. } => format!("{}..{}", fmt_num(min), fmt_num(max)),
        Ty::Int { min, max, .. } => format!("{min}..{max} (integer)"),
        Ty::Bool { .. } => "true|false".into(),
        Ty::Text { max, .. } => format!("text, at most {max} chars"),
        Ty::Choice { opts, .. } => opts.join("|"),
    }
}

/// Parse one value against its spec.
fn parse_val(part: &str, s: &ParamSpec, raw: &str) -> Result<Val, PartError> {
    let bad = || {
        PartError::new(
            "bad_value",
            format!("{part}.{}={raw:?} is not valid", s.key),
            format!("{} expects {}", s.key, range_text(&s.ty)),
        )
    };
    let range = |v: String| {
        PartError::new(
            "out_of_range",
            format!("{part}.{}={v} is out of range", s.key),
            format!("{} range is {}", s.key, range_text(&s.ty)),
        )
    };
    match s.ty {
        Ty::Len { min, max, .. } | Ty::Deg { min, max, .. } | Ty::Num { min, max, .. } => {
            let v: f64 = raw.trim().parse().map_err(|_| bad())?;
            if !v.is_finite() {
                return Err(bad());
            }
            if v < min - 1e-12 || v > max + 1e-12 {
                return Err(range(fmt_num(v)));
            }
            Ok(Val::Num(v))
        }
        Ty::Int { min, max, .. } => {
            let f: f64 = raw.trim().parse().map_err(|_| bad())?;
            if !f.is_finite() || f.fract() != 0.0 {
                return Err(bad());
            }
            let v = f as i64;
            if v < min || v > max {
                return Err(range(v.to_string()));
            }
            Ok(Val::Int(v))
        }
        Ty::Bool { .. } => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(Val::Bool(true)),
            "false" | "0" | "no" | "off" => Ok(Val::Bool(false)),
            _ => Err(bad()),
        },
        Ty::Text { max, .. } => {
            if raw.chars().count() > max {
                return Err(range(format!("{} chars", raw.chars().count())));
            }
            Ok(Val::Str(raw.to_string()))
        }
        Ty::Choice { opts, .. } => {
            let v = raw.trim().to_ascii_lowercase();
            if opts.contains(&v.as_str()) {
                Ok(Val::Str(v))
            } else {
                Err(bad())
            }
        }
    }
}

/// Resolve `k=v` pairs against the specs: unknown keys and bad or out-of-range values are errors with a hint.
///
/// ```
/// use kiln_parts::params::*;
/// let specs = [len("w", 1.2, 0.1, 5.0, "width")];
/// let p = resolve("table", &specs, &[("w".into(), "2".into())]).unwrap();
/// assert_eq!(p.f("w"), 2.0);
/// assert_eq!(resolve("table", &specs, &[("w".into(), "9".into())]).unwrap_err().code, "out_of_range");
/// assert_eq!(resolve("table", &specs, &[("q".into(), "1".into())]).unwrap_err().code, "unknown_param");
/// ```
pub fn resolve(
    part: &str,
    specs: &[ParamSpec],
    kv: &[(String, String)],
) -> Result<Params, PartError> {
    let mut p = defaults(specs);
    for (k, v) in kv {
        let Some(s) = specs.iter().find(|s| s.key == k.as_str()) else {
            return Err(PartError::new(
                "unknown_param",
                format!("{part} has no param '{k}'"),
                format!(
                    "{part} params: {}",
                    specs.iter().map(|s| s.key).collect::<Vec<_>>().join(" ")
                ),
            ));
        };
        p.0.insert(s.key.to_string(), parse_val(part, s, v)?);
    }
    Ok(p)
}

/// Split `k=v` arguments.
///
/// ```
/// let kv = kiln_parts::params::split_kv(&["w=1.2".to_string(), "text=A B".to_string()]).unwrap();
/// assert_eq!(kv[1], ("text".to_string(), "A B".to_string()));
/// ```
pub fn split_kv(args: &[String]) -> Result<Vec<(String, String)>, PartError> {
    args.iter()
        .map(|a| {
            a.split_once('=')
                .map(|(k, v)| (k.trim().to_string(), v.to_string()))
                .ok_or_else(|| {
                    PartError::new(
                        "bad_arg",
                        format!("expected k=v, got {a:?}"),
                        "pass params as key=value, e.g. w=1.2",
                    )
                })
        })
        .collect()
}

/// JSON Schema (draft 2020-12) of a part's params: types, defaults, ranges, units (`x-unit`), descriptions.
///
/// ```
/// let s = kiln_parts::params::schema(&[kiln_parts::params::len("w", 1.2, 0.1, 5.0, "width")]);
/// assert_eq!(s["properties"]["w"]["x-unit"], "m");
/// assert_eq!(s["additionalProperties"], false);
/// ```
pub fn schema(specs: &[ParamSpec]) -> Value {
    let mut props = Map::new();
    for s in specs {
        let v = match s.ty {
            Ty::Len { def, min, max } => {
                json!({"type": "number", "default": def, "minimum": min, "maximum": max, "x-unit": "m"})
            }
            Ty::Deg { def, min, max } => {
                json!({"type": "number", "default": def, "minimum": min, "maximum": max, "x-unit": "deg"})
            }
            Ty::Num { def, min, max } => {
                json!({"type": "number", "default": def, "minimum": min, "maximum": max})
            }
            Ty::Int { def, min, max } => {
                json!({"type": "integer", "default": def, "minimum": min, "maximum": max})
            }
            Ty::Bool { def } => json!({"type": "boolean", "default": def}),
            Ty::Text { def, max } => json!({"type": "string", "default": def, "maxLength": max}),
            Ty::Choice { def, opts } => json!({"type": "string", "default": def, "enum": opts}),
        };
        let mut v = v;
        v["description"] = json!(s.doc);
        props.insert(s.key.to_string(), v);
    }
    json!({"type": "object", "additionalProperties": false, "properties": props})
}

/// Compact one-line summary of the params: `key=default` for each, in spec order.
///
/// ```
/// use kiln_parts::params::*;
/// assert_eq!(summary(&[len("w", 1.2, 0.1, 5.0, ""), flag("lid", true, "")]), "w=1.2 lid=true");
/// ```
pub fn summary(specs: &[ParamSpec]) -> String {
    specs
        .iter()
        .map(|s| format!("{}={}", s.key, fmt_val(&default_val(&s.ty))))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One line per param for `describe`: `key  type default range  doc`.
///
/// ```
/// let l = kiln_parts::params::describe_line(&kiln_parts::params::len("w", 1.2, 0.1, 5.0, "width"));
/// assert!(l.starts_with("w "));
/// ```
pub fn describe_line(s: &ParamSpec) -> String {
    format!(
        "{} = {}  [{}]  {}",
        s.key,
        fmt_val(&default_val(&s.ty)),
        range_text(&s.ty),
        s.doc
    )
}

/// 64-bit FNV-1a, as 16 lowercase hex digits. Deterministic across platforms and runs.
///
/// ```
/// assert_eq!(kiln_parts::params::fnv1a_hex(""), "cbf29ce484222325");
/// ```
pub fn fnv1a_hex(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

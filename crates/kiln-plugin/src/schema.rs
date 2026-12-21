//! The JSON Schema subset operators use for their args, plus the compact args summary.
//!
//! Keywords: `type` (`object array string number integer boolean`), `properties`, `required`,
//! `additionalProperties` (bool, default false), `items`, `minItems`, `maxItems`, `minimum`,
//! `maximum`, `enum`, `default`, `description`/`title` (ignored). Anything else is a manifest
//! error, so typos never silently disable a check.
use serde_json::{Map, Value};

const TYPES: [&str; 6] = ["object", "array", "string", "number", "integer", "boolean"];
const KEYS: [&str; 12] = [
    "type",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "minItems",
    "maxItems",
    "minimum",
    "maximum",
    "enum",
    "default",
    "description",
];

/// Check that a schema only uses the supported subset.
///
/// ```
/// use serde_json::json;
/// assert!(kiln_plugin::schema::check_schema(&json!({"type":"object","properties":{"n":{"type":"integer"}}})).is_ok());
/// assert!(kiln_plugin::schema::check_schema(&json!({"type":"int"})).is_err());
/// ```
pub fn check_schema(s: &Value) -> Result<(), String> {
    let Some(o) = s.as_object() else {
        return Err("schema must be an object".into());
    };
    for k in o.keys() {
        if !KEYS.contains(&k.as_str()) && k != "title" {
            return Err(format!("unsupported keyword '{k}'"));
        }
    }
    if let Some(t) = o.get("type") {
        match t.as_str() {
            Some(t) if TYPES.contains(&t) => {}
            _ => return Err(format!("type must be one of {}", TYPES.join(" "))),
        }
    }
    if let Some(p) = o.get("properties") {
        let Some(p) = p.as_object() else {
            return Err("properties must be an object".into());
        };
        for (k, v) in p {
            check_schema(v).map_err(|e| format!("{k}: {e}"))?;
        }
    }
    if let Some(r) = o.get("required") {
        if !r.as_array().is_some_and(|a| a.iter().all(Value::is_string)) {
            return Err("required must be a list of names".into());
        }
    }
    if let Some(i) = o.get("items") {
        check_schema(i).map_err(|e| format!("items: {e}"))?;
    }
    for k in ["minimum", "maximum"] {
        if o.get(k).is_some_and(|v| !v.is_number()) {
            return Err(format!("{k} must be a number"));
        }
    }
    for k in ["minItems", "maxItems"] {
        if o.get(k).is_some_and(|v| !v.is_u64()) {
            return Err(format!("{k} must be a count"));
        }
    }
    if o.get("additionalProperties")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err("additionalProperties must be true or false".into());
    }
    if o.get("enum").is_some_and(|v| !v.is_array()) {
        return Err("enum must be a list".into());
    }
    Ok(())
}

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "number" => v.as_f64().is_some_and(f64::is_finite),
        "integer" => {
            v.is_i64()
                || v.is_u64()
                || v.as_f64()
                    .is_some_and(|f| f.fract() == 0.0 && f.is_finite())
        }
        "boolean" => v.is_boolean(),
        _ => false,
    }
}

fn walk(s: &Value, v: &mut Value, path: &str, errs: &mut Vec<String>) {
    let Some(o) = s.as_object() else { return };
    if let Some(t) = o.get("type").and_then(Value::as_str) {
        if !type_ok(t, v) {
            errs.push(format!("{path}: expected {t}, got {}", short(v)));
            return;
        }
    }
    if let Some(e) = o.get("enum").and_then(Value::as_array) {
        if !e.contains(v) {
            let opts: Vec<String> = e.iter().map(|x| x.to_string()).collect();
            errs.push(format!("{path}: must be one of {}", opts.join("|")));
        }
    }
    if let Some(x) = v.as_f64() {
        if let Some(m) = o.get("minimum").and_then(Value::as_f64) {
            if x < m {
                errs.push(format!("{path}: must be >= {m}"));
            }
        }
        if let Some(m) = o.get("maximum").and_then(Value::as_f64) {
            if x > m {
                errs.push(format!("{path}: must be <= {m}"));
            }
        }
    }
    if let Some(a) = v.as_array_mut() {
        if let Some(n) = o.get("minItems").and_then(Value::as_u64) {
            if (a.len() as u64) < n {
                errs.push(format!("{path}: needs at least {n} items"));
            }
        }
        if let Some(n) = o.get("maxItems").and_then(Value::as_u64) {
            if (a.len() as u64) > n {
                errs.push(format!("{path}: at most {n} items"));
            }
        }
        if let Some(it) = o.get("items") {
            for (i, x) in a.iter_mut().enumerate() {
                walk(it, x, &format!("{path}[{i}]"), errs);
            }
        }
    }
    if let Some(m) = v.as_object_mut() {
        let props = o.get("properties").and_then(Value::as_object);
        let extra = o
            .get("additionalProperties")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(req) = o.get("required").and_then(Value::as_array) {
            for r in req.iter().filter_map(Value::as_str) {
                if !m.contains_key(r)
                    && !props.is_some_and(|p| p.get(r).is_some_and(|d| d.get("default").is_some()))
                {
                    errs.push(format!("{path}.{r}: required"));
                }
            }
        }
        if let Some(p) = props {
            if !extra {
                for k in m.keys() {
                    if !p.contains_key(k) {
                        let names: Vec<&str> = p.keys().map(String::as_str).collect();
                        errs.push(format!(
                            "{path}.{k}: unknown arg (valid: {})",
                            names.join(" ")
                        ));
                    }
                }
            }
            for (k, ps) in p {
                match m.get_mut(k) {
                    Some(x) => walk(ps, x, &format!("{path}.{k}"), errs),
                    None => {
                        if let Some(d) = ps.get("default") {
                            m.insert(k.clone(), d.clone());
                        }
                    }
                }
            }
        }
    }
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.len() > 24 {
        format!(
            "{}...",
            &s[..s.char_indices().nth(21).map_or(s.len(), |c| c.0)]
        )
    } else {
        s
    }
}

/// Validate `args` against `schema` and fill defaults. Errors are `args.path: problem`.
///
/// ```
/// use serde_json::json;
/// let s = json!({"type":"object","properties":{"n":{"type":"integer","minimum":1,"default":2}}});
/// assert_eq!(kiln_plugin::schema::validate(&s, &json!({})).unwrap(), json!({"n":2}));
/// let e = kiln_plugin::schema::validate(&s, &json!({"n":0})).unwrap_err();
/// assert_eq!(e, vec!["args.n: must be >= 1".to_string()]);
/// ```
pub fn validate(schema: &Value, args: &Value) -> Result<Value, Vec<String>> {
    let mut v = args.clone();
    let mut errs = vec![];
    walk(schema, &mut v, "args", &mut errs);
    if errs.is_empty() {
        Ok(v)
    } else {
        Err(errs)
    }
}

fn type_word(s: &Map<String, Value>) -> String {
    if let Some(e) = s.get("enum").and_then(Value::as_array) {
        let opts: Vec<String> = e
            .iter()
            .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_string))
            .collect();
        return opts.join("|");
    }
    match s.get("type").and_then(Value::as_str) {
        Some("integer") => "int".into(),
        Some("number") => "num".into(),
        Some("string") => "str".into(),
        Some("boolean") => "bool".into(),
        Some("object") => "obj".into(),
        Some("array") => {
            let item = s.get("items").and_then(Value::as_object);
            let num = item.is_some_and(|i| i.get("type").and_then(Value::as_str) == Some("number"));
            let (lo, hi) = (
                s.get("minItems").and_then(Value::as_u64),
                s.get("maxItems").and_then(Value::as_u64),
            );
            match (num, lo, hi) {
                (true, Some(a), Some(b)) if a == b && (2..=4).contains(&a) => format!("vec{a}"),
                _ => "list".into(),
            }
        }
        _ => "any".into(),
    }
}

fn compact(v: &Value) -> String {
    match v {
        Value::Array(a) => {
            let parts: Vec<String> = a.iter().map(compact).collect();
            parts.join(",")
        }
        Value::String(s) => s.clone(),
        x => x.to_string(),
    }
}

/// Compact args summary for listings: `name:type=default`, `name?:type` when optional, required
/// names first. `vecN` is an N-number array.
///
/// ```
/// use serde_json::json;
/// let s = json!({"type":"object","required":["src"],"properties":{
///     "src":{"type":"string"},"count":{"type":"integer","default":2},
///     "offset":{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3,"default":[1,0,0]},
///     "mode":{"enum":["a","b"]}}});
/// assert_eq!(kiln_plugin::schema::summary(&s), "src:str count:int=2 mode?:a|b offset:vec3=1,0,0");
/// ```
pub fn summary(schema: &Value) -> String {
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return String::new();
    };
    let req: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut names: Vec<&String> = props.keys().collect();
    names.sort_by_key(|n| (!req.contains(&n.as_str()), n.as_str()));
    let mut out = vec![];
    for n in names {
        let Some(p) = props[n].as_object() else {
            continue;
        };
        let t = type_word(p);
        out.push(match p.get("default") {
            Some(d) => format!("{n}:{t}={}", compact(d)),
            None if req.contains(&n.as_str()) => format!("{n}:{t}"),
            None => format!("{n}?:{t}"),
        });
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nested_errors_have_paths() {
        let s = json!({"type":"object","properties":{
            "v":{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3}}});
        let e = validate(&s, &json!({"v":[1,"x"], "zz": 1})).unwrap_err();
        assert!(
            e.contains(&"args.v: needs at least 3 items".to_string()),
            "{e:?}"
        );
        assert!(
            e.contains(&"args.v[1]: expected number, got \"x\"".to_string()),
            "{e:?}"
        );
        assert!(
            e.iter().any(|m| m.starts_with("args.zz: unknown arg")),
            "{e:?}"
        );
    }

    #[test]
    fn required_and_types() {
        let s = json!({"type":"object","required":["a"],"properties":{"a":{"type":"integer"},"b":{"type":"boolean"}}});
        assert_eq!(
            validate(&s, &json!({})).unwrap_err(),
            vec!["args.a: required"]
        );
        assert!(validate(&s, &json!({"a": 1.5})).is_err());
        assert!(validate(&s, &json!({"a": 2.0, "b": true})).is_ok());
        assert!(validate(&s, &json!([])).is_err());
    }

    #[test]
    fn schema_check_rejects_typos() {
        assert!(check_schema(&json!({"type":"object","propertes":{}})).is_err());
        assert!(
            check_schema(&json!({"type":"object","properties":{"a":{"minimum":"x"}}})).is_err()
        );
        assert!(check_schema(&json!({"additionalProperties":{}})).is_err());
    }
}

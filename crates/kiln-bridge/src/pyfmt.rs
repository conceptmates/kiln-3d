//! Python literals for the generated bpy script: JSON values printed as Python (`True`, `None`, ...),
//! floats as the shortest decimal that round-trips the `f32` (deterministic and compact).
use serde_json::Value;

/// An `f32` as a JSON number with its shortest round-trip decimal.
///
/// ```
/// assert_eq!(kiln_bridge::pyfmt::f(0.1).to_string(), "0.1");
/// ```
pub fn f(x: f32) -> Value {
    if !x.is_finite() {
        return Value::Null;
    }
    let v: f64 = format!("{x}").parse().unwrap_or(x as f64);
    serde_json::Number::from_f64(v)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// A float slice as a JSON array.
///
/// ```
/// assert_eq!(kiln_bridge::pyfmt::fs(&[1.0, 0.5]).to_string(), "[1.0,0.5]");
/// ```
pub fn fs(x: &[f32]) -> Value {
    Value::Array(x.iter().map(|v| f(*v)).collect())
}

/// Python source for a JSON value.
///
/// ```
/// let v = serde_json::json!({"a": [true, null, 1.5, "x\"y"]});
/// assert_eq!(kiln_bridge::pyfmt::py(&v), r#"{"a":[True,None,1.5,"x\"y"]}"#);
/// ```
pub fn py(v: &Value) -> String {
    let mut s = String::new();
    write(v, &mut s);
    s
}

fn write(v: &Value, s: &mut String) {
    match v {
        Value::Null => s.push_str("None"),
        Value::Bool(b) => s.push_str(if *b { "True" } else { "False" }),
        Value::Number(n) => {
            let t = n.to_string();
            // integers stay integers; trim JSON's exponent form to Python's (same syntax)
            s.push_str(&t);
        }
        Value::String(x) => s.push_str(&Value::String(x.clone()).to_string()),
        Value::Array(a) => {
            s.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                write(x, s);
            }
            s.push(']');
        }
        Value::Object(m) => {
            s.push('{');
            for (i, (k, x)) in m.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str(&Value::String(k.clone()).to_string());
                s.push(':');
                write(x, s);
            }
            s.push('}');
        }
    }
}

/// One call line: `name(arg, arg, ...)`.
///
/// ```
/// use serde_json::json;
/// assert_eq!(kiln_bridge::pyfmt::call("vis", &[json!("Cube"), json!(false)]), "vis(\"Cube\",False)\n");
/// ```
pub fn call(name: &str, args: &[Value]) -> String {
    let mut s = String::from(name);
    s.push('(');
    for (i, a) in args.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        write(a, &mut s);
    }
    s.push_str(")\n");
    s
}

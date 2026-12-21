//! `array`: Blender's Array modifier, applied. Makes `count` linked duplicates of every selected
//! object, each `offset` further along (metres, or bbox sizes with `relative=true`).
//!
//! Kiln plugin ABI 1: JSON in, JSON out over linear memory. The glue below (`kiln_abi`,
//! `kiln_reserve`, `kiln_call`) is the whole ABI; copy it for your own plugin and replace `run`.
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashSet;

// ---- ABI 1 glue -------------------------------------------------------------------------------

thread_local! {
    static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

// Host imports (module "kiln"). Declaring foreign functions is FFI and needs `unsafe extern`;
// marking them `safe` means calls need no unsafe block: the host bounds-checks every pointer.
#[link(wasm_import_module = "kiln")]
unsafe extern "C" {
    safe fn log(ptr: i32, len: i32);
}

fn kiln_log(s: &str) {
    log(s.as_ptr() as usize as i32, s.len() as i32);
}

/// ABI version this plugin speaks.
#[no_mangle]
pub extern "C" fn kiln_abi() -> i32 {
    1
}

/// Make room for `len` input bytes; the host writes the input JSON there.
#[no_mangle]
pub extern "C" fn kiln_reserve(len: i32) -> i32 {
    INPUT.with(|b| {
        let mut b = b.borrow_mut();
        b.clear();
        b.resize(len.max(0) as usize, 0);
        b.as_mut_ptr() as usize as i32
    })
}

/// Run the operator on the input; returns `(out_ptr << 32) | out_len`.
#[no_mangle]
pub extern "C" fn kiln_call(len: i32) -> i64 {
    let out = INPUT.with(|b| {
        let b = b.borrow();
        let input = &b[..(len.max(0) as usize).min(b.len())];
        match serde_json::from_slice::<Value>(input) {
            Ok(v) => match run(&v) {
                Ok(out) => out,
                Err((code, msg, hint)) => json!({"error": {"code": code, "msg": msg, "hint": hint}}),
            },
            Err(e) => json!({"error": {"code": "E_PLUGIN", "msg": format!("bad input: {e}"), "hint": ""}}),
        }
    });
    OUTPUT.with(|o| {
        let mut o = o.borrow_mut();
        *o = out.to_string().into_bytes();
        ((o.as_ptr() as usize as i64) << 32) | o.len() as i64
    })
}

// ---- the operator -----------------------------------------------------------------------------

type Err = (&'static str, String, &'static str);

fn vec3(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
}

/// Blender-style free name: `Bottle` -> `Bottle.001`, `Bottle.001` -> `Bottle.002`.
fn free_name(base: &str, taken: &HashSet<String>) -> String {
    let stem = match base.rsplit_once('.') {
        Some((s, n)) if n.len() == 3 && n.bytes().all(|c| c.is_ascii_digit()) => s,
        _ => base,
    };
    (1..)
        .map(|i| format!("{stem}.{i:03}"))
        .find(|n| !taken.contains(n))
        .unwrap()
}

fn run(v: &Value) -> Result<Value, Err> {
    let args = &v["args"];
    let count = args["count"].as_u64().unwrap_or(2);
    let offset = vec3(&args["offset"]).unwrap_or([1.0, 0.0, 0.0]);
    let relative = args["relative"].as_bool().unwrap_or(false);
    let scene = &v["scene"];
    let objects = scene["objects"].as_array().cloned().unwrap_or_default();
    let mut taken: HashSet<String> = objects
        .iter()
        .filter_map(|o| o["name"].as_str().map(String::from))
        .collect();
    let sel: Vec<&str> = scene["sel"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if sel.is_empty() {
        return Err(("E_SEL", "nothing selected".into(), "pass sel=<names>"));
    }
    let mut edits = vec![];
    for name in &sel {
        let Some(o) = objects.iter().find(|o| o["name"] == *name) else { continue };
        let pos = vec3(&o["pos"]).unwrap_or([0.0; 3]);
        let mut step = offset;
        if relative {
            let b = o["bbox"].as_array().ok_or(("E_ARG", format!("'{name}' has no bbox"), "use relative=false"))?;
            let f = |i: usize| b[i + 3].as_f64().unwrap_or(0.0) - b[i].as_f64().unwrap_or(0.0);
            step = [offset[0] * f(0), offset[1] * f(1), offset[2] * f(2)];
        }
        for i in 1..=count {
            let n = free_name(name, &taken);
            taken.insert(n.clone());
            let k = i as f64;
            let p = [pos[0] + step[0] * k, pos[1] + step[1] * k, pos[2] + step[2] * k];
            edits.push(json!({"op": "add", "name": n, "from": name, "pos": p}));
        }
    }
    let msg = format!("array: {count} copies x {} objects", sel.len());
    kiln_log(&msg);
    Ok(json!({"edits": edits, "log": msg}))
}

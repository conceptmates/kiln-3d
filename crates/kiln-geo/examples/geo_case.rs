//! Parity harness: `geo_case cases.json` evaluates each case and prints one JSON line per case
//! (counts, bounds, positions, ids, instance transforms, ms). `geo_case --catalog` prints the
//! node catalog. The Blender side is `py/parity.py`.
use kiln_geo::eval::{eval, Env};
use kiln_geo::geom::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

fn v3(v: &Value) -> V3 {
    let a = v.as_array().cloned().unwrap_or_default();
    [0, 1, 2].map(|i| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32)
}

fn mesh(o: &Value) -> Mesh {
    let mut m = Mesh::default();
    for p in o["verts"].as_array().into_iter().flatten() {
        m.pos.push(v3(p));
    }
    for f in o["faces"].as_array().into_iter().flatten() {
        let vs: Vec<u32> = f
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap() as u32)
            .collect();
        m.push_face(&vs);
    }
    m.smooth = o["smooth"].as_bool().unwrap_or(false);
    m
}

fn world(o: &Value) -> M4 {
    let loc = if o["loc"].is_null() {
        [0.0; 3]
    } else {
        v3(&o["loc"])
    };
    let rot = if o["rot"].is_null() {
        [0.0; 3]
    } else {
        v3(&o["rot"])
    };
    let sc = if o["scale"].is_null() {
        [1.0; 3]
    } else {
        v3(&o["scale"])
    };
    loc_rot_scale(loc, &euler_m3(rot), sc)
}

fn r6(x: f32) -> f64 {
    (x as f64 * 1e6).round() / 1e6
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.get(1).map(String::as_str) == Some("--catalog") {
        println!("{}", kiln_geo::nodes::catalog_json());
        return;
    }
    if a.get(1).map(String::as_str) == Some("--expand") {
        // recipes -> graphs (for the Blender side)
        let mut cases: Value =
            serde_json::from_str(&std::fs::read_to_string(&a[2]).unwrap()).unwrap();
        for c in cases.as_array_mut().unwrap() {
            if let Some(r) = c.get("recipe").cloned() {
                let args: Vec<(String, String)> = r["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|kv| {
                        (
                            kv[0].as_str().unwrap().to_string(),
                            kv[1].as_str().unwrap().to_string(),
                        )
                    })
                    .collect();
                let g = kiln_geo::recipe::expand(r["kind"].as_str().unwrap(), &args).unwrap();
                c["graph"] = serde_json::to_value(&g).unwrap();
            }
        }
        std::fs::write(&a[3], serde_json::to_string_pretty(&cases).unwrap()).unwrap();
        return;
    }
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(&a[1]).unwrap()).unwrap();
    let reps: usize = a.get(2).and_then(|x| x.parse().ok()).unwrap_or(1);
    for c in cases.as_array().unwrap() {
        let objs: HashMap<String, (Arc<Mesh>, M4)> = c["objects"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, o)| (k.clone(), (Arc::new(mesh(o)), world(o))))
                    .collect()
            })
            .unwrap_or_default();
        let host = &c["host"];
        let host_mesh = host["mesh"]
            .as_str()
            .and_then(|n| objs.get(n))
            .map(|x| x.0.clone());
        let lookup = |n: &str| objs.get(n).cloned();
        let env = Env {
            host: host_mesh,
            host_world: world(host),
            object: &lookup,
            picture: &|f| Err(format!("{f}: no pictures here")),
            eyes: &[],
        };
        let g: kiln_ir::GeoGraph = serde_json::from_value(c["graph"].clone()).unwrap();
        let t0 = Instant::now();
        let mut r = eval(&g, &env);
        for _ in 1..reps {
            r = eval(&g, &env);
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
        let name = c["name"].as_str().unwrap_or("?");
        let geo = match r {
            Ok(x) => x,
            Err(e) => {
                println!("{}", json!({"name": name, "err": e.to_string()}));
                continue;
            }
        };
        let bounds_of = |r: &InstRef| -> Option<[V3; 2]> {
            let g = kiln_geo::eval::resolve(r, &env);
            g.bounds(&|_| None)
        };
        let bb = geo.bounds(&bounds_of);
        let mut out = json!({"name": name, "ms": ms});
        if let Some(m) = &geo.mesh {
            out["verts"] = json!(m.pos.len());
            out["faces"] = json!(m.faces());
            out["mesh_pos"] = json!(m.pos.iter().map(|p| p.map(r6)).collect::<Vec<_>>());
        }
        if let Some(p) = &geo.points {
            out["points"] = json!(p.pos.len());
            out["pt_pos"] = json!(p.pos.iter().map(|p| p.map(r6)).collect::<Vec<_>>());
            if let Some(Col::I(ids)) = p.attrs.get("id") {
                out["pt_id"] = json!(ids);
            }
        }
        if let Some(c) = &geo.curves {
            out["curve_pts"] = json!(c.points());
        }
        if let Some(i) = &geo.inst {
            out["instances"] = json!(i.len());
            out["inst_xf"] = json!(i
                .xf
                .iter()
                .map(|m| {
                    vec![
                        r6(m[0][0]),
                        r6(m[0][1]),
                        r6(m[0][2]),
                        r6(m[1][0]),
                        r6(m[1][1]),
                        r6(m[1][2]),
                        r6(m[2][0]),
                        r6(m[2][1]),
                        r6(m[2][2]),
                        r6(m[3][0]),
                        r6(m[3][1]),
                        r6(m[3][2]),
                    ]
                })
                .collect::<Vec<_>>());
        }
        if let Some([lo, hi]) = bb {
            out["bbox"] = json!([lo.map(r6), hi.map(r6)]);
        }
        println!("{out}");
    }
}

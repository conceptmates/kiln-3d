//! Plugin host timings, medians of 10. `cargo run --release -p kiln-plugin --example bench
//! [-- <scratch dir> [product_pbr dir]]`. Prints one JSON line per measurement.
use kiln_plugin::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Instant;

const SMALL: &str = "kiln 1
scene t
mat red base=1,0,0
mesh box cube size=1 mat=red
mesh slab cube size=1
obj Floor mesh=slab pos=0,0,-0.05 scale=10,10,0.1
obj Table mesh=slab pos=0,0,0.75 scale=2,1,0.1
obj Box mesh=box pos=0,0,1.3
obj Ball mesh=box pos=3,0,2 scale=0.5,0.5,0.5
cam Cam pos=0,-8,2 rot=80,0,0
";

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn report(label: &str, v: Vec<f64>) {
    let (lo, hi) = (
        v.iter().cloned().fold(f64::MAX, f64::min),
        v.iter().cloned().fold(0.0, f64::max),
    );
    println!(
        "{}",
        json!({"label": label, "median_ms": (median(v) * 1000.0).round() / 1000.0, "min_ms": (lo * 1000.0).round() / 1000.0, "max_ms": (hi * 1000.0).round() / 1000.0, "n": 10})
    );
}

fn reg() -> Registry {
    let ex = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/examples");
    let mut r = Registry::discover(&[(ex.clone(), Origin::Dir)]);
    r.insert(Plugin::script(&ex.join("align_to_floor.py")).unwrap());
    r
}

fn host(cache: Option<PathBuf>) -> Host {
    Host::new(
        reg(),
        HostConfig {
            cache_dir: cache,
            ..Default::default()
        },
    )
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let scratch = PathBuf::from(
        argv.first()
            .cloned()
            .unwrap_or_else(|| "target/kp-bench".into()),
    );
    std::fs::create_dir_all(&scratch).unwrap();
    let small = kiln_lang::parse(SMALL).unwrap();
    let here = Path::new(".");

    // WASM cold load: new engine + compile + link + ABI handshake.
    report(
        "wasm.cold_load.nocache",
        (0..10)
            .map(|_| {
                let mut h = host(None);
                let t = Instant::now();
                h.load("array").unwrap();
                ms(t)
            })
            .collect(),
    );
    let cache = scratch.join("wasm-cache");
    let _ = std::fs::remove_dir_all(&cache);
    host(Some(cache.clone())).load("array").unwrap(); // populate
    report(
        "wasm.cold_load.cached",
        (0..10)
            .map(|_| {
                let mut h = host(Some(cache.clone()));
                let t = Instant::now();
                h.load("array").unwrap();
                ms(t)
            })
            .collect(),
    );

    // Per-call overhead on the small scene (array count=1; plugin work is negligible).
    let mut h = host(None);
    let args = json!({"count": 1});
    h.propose(&small, here, "array", &args, Some("Box"))
        .unwrap();
    report(
        "wasm.call.small.propose",
        (0..10)
            .map(|_| {
                let t = Instant::now();
                h.propose(&small, here, "array", &args, Some("Box"))
                    .unwrap();
                ms(t)
            })
            .collect(),
    );
    report(
        "wasm.call.small.run_incl_apply",
        (0..10)
            .map(|_| {
                let mut s = small.clone();
                let t = Instant::now();
                h.run(&mut s, here, "array", &args, Some("Box")).unwrap();
                ms(t)
            })
            .collect(),
    );

    // Python: cold start = spawn + init handshake; warm call = one scatter proposal.
    report(
        "py.cold_start",
        (0..10)
            .map(|_| {
                let mut h = host(None);
                let t = Instant::now();
                h.load("scatter").unwrap();
                ms(t)
            })
            .collect(),
    );
    report(
        "py.cold_start_plus_first_call",
        (0..10)
            .map(|_| {
                let mut h = host(None);
                let t = Instant::now();
                h.propose(
                    &small,
                    here,
                    "scatter",
                    &json!({"source": "Box", "target": "Table", "count": 10}),
                    None,
                )
                .unwrap();
                ms(t)
            })
            .collect(),
    );
    let sargs = json!({"source": "Box", "target": "Table", "count": 10});
    h.propose(&small, here, "scatter", &sargs, None).unwrap();
    report(
        "py.warm_call.small.scatter10",
        (0..10)
            .map(|_| {
                let t = Instant::now();
                h.propose(&small, here, "scatter", &sargs, None).unwrap();
                ms(t)
            })
            .collect(),
    );
    h.propose(&small, here, "align_to_floor", &json!({}), Some("Ball"))
        .unwrap();
    report(
        "py.warm_call.small.align_script",
        (0..10)
            .map(|_| {
                let t = Instant::now();
                h.propose(&small, here, "align_to_floor", &json!({}), Some("Ball"))
                    .unwrap();
                ms(t)
            })
            .collect(),
    );

    // product_pbr (glb meshes), if given.
    if let Some(dir) = argv.get(1).map(PathBuf::from) {
        let s = kiln_lang::parse(&std::fs::read_to_string(dir.join("product_pbr.kiln")).unwrap())
            .unwrap();
        report(
            "bounds.product_pbr.cold",
            (0..10)
                .map(|_| {
                    let t = Instant::now();
                    Bounds::compute(&s, &dir);
                    ms(t)
                })
                .collect(),
        );
        let a = json!({"count": 3, "offset": [0.25, 0, 0]});
        h.propose(&s, &dir, "array", &a, Some("Bottle")).unwrap();
        report(
            "wasm.call.product_pbr.propose",
            (0..10)
                .map(|_| {
                    let t = Instant::now();
                    h.propose(&s, &dir, "array", &a, Some("Bottle")).unwrap();
                    ms(t)
                })
                .collect(),
        );
        let sa = json!({"source": "PlasticBlock", "target": "TableTop", "count": 4, "seed": 7});
        h.propose(&s, &dir, "scatter", &sa, None).unwrap();
        report(
            "py.warm_call.product_pbr.scatter4",
            (0..10)
                .map(|_| {
                    let t = Instant::now();
                    h.propose(&s, &dir, "scatter", &sa, None).unwrap();
                    ms(t)
                })
                .collect(),
        );
    }
}

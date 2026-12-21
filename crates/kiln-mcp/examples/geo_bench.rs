//! `geo_bench`: evaluation and lowering time of `geo` lines at scale (scatter recipe with
//! instances, realized scatter, a long tube). `cargo run --release -p kiln-mcp --example geo_bench`
use std::time::Instant;

const BASE: &str = "kiln 1
scene bench
mesh ground plane size=100
mesh pine cone r1=0.5 r2=0 depth=2 verts=12
mesh box cube size=0.2
obj Ground mesh=ground
obj Pine mesh=pine hide=true
obj Box mesh=box hide=true
";

fn main() {
    let cases = [
        ("scatter 1k", "geo T scatter on=Ground inst=Pine density=0.1 seed=3 scale=0.8..1.2 rot_z=rand"),
        ("scatter 10k", "geo T scatter on=Ground inst=Pine density=1 seed=3 scale=0.8..1.2 rot_z=rand"),
        ("scatter 100k", "geo T scatter on=Ground inst=Pine density=10 seed=3 scale=0.8..1.2 rot_z=rand"),
        ("realize 10k", "geo T g=object obj=Ground\ngeo T p=scatter mesh=g density=1 seed=3\ngeo T b=object obj=Box\ngeo T i=instance points=p inst=b\ngeo T r=realize geo=i"),
        ("tube 2000x16", "geo T tube path=circle r=20 res=2000 thick=0.2 sides=16"),
    ];
    let dir = std::env::temp_dir();
    for (label, line) in cases {
        let s = kiln_lang::parse(&format!("{BASE}{line}\n")).expect("parse");
        // warm (glb/prim caches), then 5 timed runs
        let _ = kiln_mcp::geolower::lowered(&s, &dir);
        let mut best = f64::MAX;
        let mut eval = f64::MAX;
        let mut what = String::new();
        let mut objs = 0;
        for _ in 0..5 {
            let t0 = Instant::now();
            let (low, st) = kiln_mcp::geolower::lowered(&s, &dir);
            let ms = t0.elapsed().as_secs_f64() * 1e3;
            best = best.min(ms);
            eval = eval.min(st[0].ms);
            objs = low.objects.len();
            what = kiln_mcp::geolower::stat_lines(&st).trim().to_string();
        }
        println!(
            "{label:14} eval {eval:8.2} ms  lower total {best:8.2} ms  {objs} IR objects  [{what}]"
        );
    }
}

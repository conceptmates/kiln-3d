//! What a material graph costs: a panel filling 1920x1080 with 0, 8, 32 and 64 nodes, fast and path traced (1 spp).
//! `cargo run --release -p kiln-render --example mat_cost` (through the GPU lock), `-- fast` or `-- pt` for one of the
//! two. Prints median GPU ms per frame.
use kiln_render::{Assets, RenderRequest, Session};

/// `n` nodes: maths only, or one cheap maths node in two swapped for a noise texture (detail 2).
fn mat(n: usize, noise: bool) -> String {
    if n == 0 {
        return "mat m base=0.5,0.3,0.2 rough=0.6".into();
    }
    let mut t = String::from("mat m { a0 = obj*1.3+0.1\n");
    let mut k = 2;
    let mut i = 0;
    while k < n {
        i += 1;
        let p = i - 1;
        if noise && i % 2 == 0 {
            t += &format!("a{i} = noise(a{p}, {}).color\n", 3 + i);
            k += 1;
        } else {
            t += &format!("a{i} = sin(a{p}*{}.7+obj)\n", 1 + i % 5);
            k += 3;
        }
    }
    t + &format!("base = abs(a{i})\n}} rough=0.6")
}

/// The most a graph may ask for: 45 noises of 7 octaves, 7,560 lattice lookups per point.
fn heaviest() -> String {
    "mat m { s = 0; for i in 0..45 { s += noise(obj*(1+i*0.1)+s*0.01, 4, detail=6) }; base = vec3(s/45) } rough=0.6".into()
}

fn main() {
    let mut s = Session::new().expect("gpu");
    println!("{}", s.device_name());
    for (name, req) in [("fast", RenderRequest::fast(1920, 1080)), ("pt 1spp", RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(1920, 1080, 1) })] {
        if std::env::args().nth(1).is_some_and(|a| !name.starts_with(a.as_str())) {
            continue;
        }
        for (n, noise) in [(0, false), (8, false), (8, true), (32, false), (32, true), (64, false), (64, true), (9999, true)] {
            let m = if n == 9999 { heaviest() } else { mat(n, noise) };
            let frames = if n == 9999 { 6 } else { 40 };
            let t = format!("kiln 1\nscene c\ntimeline fps=24 frames=0..99\nworld color=0.5,0.5,0.5\n{m}\nmesh p cube size=1 mat=m\nobj P mesh=p scale=8,0.1,8\ncam Cam lens=50 pos=0,-3,0 rot=90,0,0\nlight K sun strength=2 rot=40,0,20\n");
            let sc = kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{m}"));
            let ops = sc.materials[0].graph.as_ref().map(|g| (g.nodes.len(), kiln_mat::compile(g, &sc.materials[0]).expect("compile").ops));
            let id = s.load(&sc, &mut Assets::new(".")).expect("load");
            let load = sc.materials[0].graph.as_ref().map_or(0, |g| kiln_mat::compile(g, &sc.materials[0]).expect("compile").load);
            let mut v: Vec<f64> = (0..frames)
                .map(|f| {
                    let r = s.render_frame(f, &req).expect("render");
                    r.timing.render_ms
                })
                .skip(frames as usize / 4)
                .collect();
            v.sort_by(f64::total_cmp);
            println!("{name:8} {n:4} {:6} nodes/ops {ops:?} load {load}: {:.2} ms (p95 {:.2})", if noise { "noise" } else { "maths" }, v[v.len() / 2], v[v.len() * 19 / 20]);
            s.unload(id).expect("unload");
        }
    }
}

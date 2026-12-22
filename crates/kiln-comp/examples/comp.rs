//! `comp apply <graph.kiln> <in.f32> <w> <h> <out.f32>`: run a comp graph on a raw top-down RGBA f32 frame.
//! `comp bench <graph.kiln> <in.f32> <w> <h> [reps]`: per-node and whole-graph GPU times (median ms).
//! `comp api <graph.kiln> <in.f32> <w> <h> [reps]`: `Comp::glare_rgb` (bloom) wall time incl. transfers.

use kiln_comp::{Comp, Graph};
use std::time::Instant;

fn read_f32(path: &str) -> Vec<f32> {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 6 {
        eprintln!("usage: comp apply <graph.kiln> <in.f32> <w> <h> <out.f32> | comp bench <graph.kiln> <in.f32> <w> <h> [reps]");
        std::process::exit(2);
    }
    let g = Graph::parse(&std::fs::read_to_string(&a[2])?)?;
    let px = read_f32(&a[3]);
    let (w, h): (u32, u32) = (a[4].parse()?, a[5].parse()?);
    let mut comp = Comp::new()?;
    match a[1].as_str() {
        "apply" => {
            comp.set_shot(kiln_comp::Shot { frame: 1.0, ..Default::default() }); // Blender's parity scene is at frame 1
            let out = comp.run(&g, &px, w, h)?;
            let bytes: Vec<u8> = out.iter().flat_map(|x| x.to_le_bytes()).collect();
            std::fs::write(&a[6], bytes)?;
        }
        "bench" => {
            let reps: usize = a.get(6).map_or(Ok(20), |s| s.parse())?;
            eprintln!("adapter: {}", comp.adapter());
            let input = comp.upload(&px, w, h)?;
            // Warm-up (pipelines, pool).
            for _ in 0..3 {
                let o = comp.run_image(&g, &input)?;
                comp.recycle(o);
            }
            let mut per: Vec<Vec<f64>> = vec![Vec::new(); g.nodes.len()];
            let mut whole = Vec::new();
            for _ in 0..reps {
                let (_, t) = comp.run_timed(&g, &px, w, h)?;
                for (i, n) in t.iter().enumerate() {
                    per[i].push(n.ms);
                }
                let t0 = Instant::now();
                let out = comp.run_image(&g, &input)?;
                whole.push(t0.elapsed().as_secs_f64() * 1e3);
                comp.recycle(out);
            }
            for (n, v) in g.nodes.iter().zip(per.iter_mut()) {
                println!("{:<14} {:<16} {:8.2} ms", n.name, n.op.keyword(), median(v));
            }
            println!(
                "{:<14} {:<16} {:8.2} ms (one submit, {}x{})",
                "graph",
                "",
                median(&mut whole),
                w,
                h
            );
        }
        "api" => {
            // The call kiln-render makes for `bloom`: CPU RGB buffer in, glare applied in place (upload, GPU
            // glare, readback), vs the GPU-only time of the same node.
            let reps: usize = a.get(6).map_or(Ok(20), |s| s.parse())?;
            let gl = kiln_comp::Glare::bloom(1.0, 0.1, 0.8, 0.6);
            let rgb0: Vec<[f32; 3]> = px
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| [p[0], p[1], p[2]])
                .collect();
            let mut v = Vec::new();
            for i in 0..reps + 3 {
                let mut rgb = rgb0.clone();
                let t0 = Instant::now();
                comp.glare_rgb(&mut rgb, w, h, &gl)?;
                if i >= 3 {
                    v.push(t0.elapsed().as_secs_f64() * 1e3);
                }
            }
            println!(
                "glare_rgb (bloom, upload + GPU + readback) {:.2} ms median, {w}x{h}",
                median(&mut v)
            );
        }
        m => {
            eprintln!("unknown mode {m}");
            std::process::exit(2);
        }
    }
    Ok(())
}

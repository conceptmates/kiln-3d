//! Evaluate the graphs of a `.kiln` file on recorded points with the GPU interpreter (tools/mat_parity.py).
//! `mat_eval scene.kiln points.f32 out.f32`: points = materials x K x (position, u, normal, v), out = materials x K x rgba
//! of what each material assigns to `emit`.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let s = kiln_lang::parse(&std::fs::read_to_string(&a[1]).expect("read")).unwrap_or_else(|e| panic!("{e:?}"));
    let raw = std::fs::read(&a[2]).expect("points");
    let f: Vec<f32> = raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let pts: Vec<[[f32; 4]; 2]> = f.as_chunks::<8>().0.iter().map(|p| [[p[0], p[1], p[2], p[3]], [p[4], p[5], p[6], p[7]]]).collect();
    let mats: Vec<_> = s.materials.iter().filter(|m| m.graph.is_some()).collect();
    let all = pts.len() / mats.len();
    // POINTS: only the first n points of each material (a small dispatch for a risky case)
    let k = std::env::var("POINTS").ok().and_then(|n| n.parse().ok()).unwrap_or(all).min(all);
    let ctx = jolteon_gpu::GpuContext::new().expect("gpu");
    let mut out: Vec<u8> = vec![];
    let only = std::env::var("ONLY").ok(); // one material by name
    for (i, m) in mats.iter().enumerate() {
        if only.as_ref().is_some_and(|o| *o != m.name) {
            out.extend(vec![0u8; k * 16]);
            continue;
        }
        if std::env::var_os("VERBOSE").is_some() {
            eprintln!("{}", m.name);
        }
        let mut g = (**m.graph.as_ref().expect("graph")).clone();
        g.outs.retain(|o| o.0 == "emit");
        g.outs[0].0 = "base".into();
        let p = kiln_mat::compile(&g, m).unwrap_or_else(|e| panic!("{}: {e:?}", m.name));
        let r = ctx.kiln_mat_eval(&p.words, p.load, &pts[i * all..i * all + k]).expect("eval");
        out.extend(r.iter().flatten().flat_map(|v| v.to_le_bytes()));
    }
    std::fs::write(&a[3], out).expect("write");
}

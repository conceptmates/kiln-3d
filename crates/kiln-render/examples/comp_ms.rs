//! Cost of a scene's compositor graph in fast mode: `comp_ms scene.kiln [spp]`, at 1080p and 4K.
use kiln_render::{Assets, RenderRequest, Session};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().collect();
    let scene = kiln_lang::parse(&std::fs::read_to_string(&a[1])?).map_err(|e| format!("{e:?}"))?;
    let spp = a.get(2).map_or(Ok(4), |v| v.parse())?;
    let mut s = Session::new()?;
    s.load(&scene, &mut Assets::new("."))?;
    for (w, h) in [(1920, 1080), (3840, 2160)] {
        let req = RenderRequest::fast_final(w, h, spp);
        let mut v = vec![];
        for _ in 0..12 {
            let t = s.render(&req)?.timing;
            let c = s.last_comp_ms().unwrap_or_default();
            v.push([t.render_ms, c]);
        }
        let med = |i: usize| {
            let mut x: Vec<f64> = v[2..].iter().map(|r| r[i]).collect();
            x.sort_by(f64::total_cmp);
            x[x.len() / 2]
        };
        println!("{w}x{h} spp={spp}: frame {:.1} ms (on card {}), graph {:.1}", med(0), s.comp_on_card(), med(1));
    }
    Ok(())
}

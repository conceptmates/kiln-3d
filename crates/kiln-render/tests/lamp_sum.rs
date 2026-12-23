//! Several lamps together give the sum of what each gives alone, however unequal they are. Needs a GPU (skips without one
//! unless `KILN_REQUIRE_GPU=1`); run it alone on the graphics card.

use kiln_render::{Assets, Denoise, RenderRequest, Session};

const N: u32 = 64;

/// Mean linear brightness of a grey floor under `lights`.
fn floor(s: &mut Session, spp: u32, lights: &str) -> f64 {
    let t = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=0,0,0 strength=0\nmesh floor plane size=6\n\
         mat m base=0.5,0.5,0.5 rough=1 specular=0\nobj Floor mesh=floor mat=m\n{lights}\ncam C pos=0,0,4 rot=0,0,0\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
    let f = s.render(&RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, spp) }).unwrap();
    let lin = |v: f64| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    f.rgba.chunks(4).map(|p| lin(f64::from(p[1]) / 255.0)).sum::<f64>() / f64::from(N * N)
}

#[test]
fn lamps_together_give_the_sum_of_each() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let key = "light Key area power=500 size=5,5 pos=-9,9,12 rot=46.7,0,-135";
    let sun = "light Rim sun strength=0.4 rot=-60,50,0";
    let small = "light Small point power=6 pos=0,0,2 radius=0.05";
    let mut bad = vec![];
    for (what, lamps) in [("lamp and sun", &[key, sun][..]), ("lamp, sun and a small one", &[key, sun, small]), ("two alike", &[key, key])] {
        let each: f64 = lamps.iter().map(|l| floor(&mut s, 256, l)).sum();
        let named: Vec<String> = lamps.iter().enumerate().map(|(i, l)| l.replacen("light ", &format!("light L{i}"), 1)).collect();
        for spp in [16, 256] {
            let all = floor(&mut s, spp, &named.join("\n"));
            eprintln!("{what}, {spp} samples: {all:.4}, one by one {each:.4}, {:.3}", all / each);
            if (all / each - 1.0).abs() > 0.03 {
                bad.push(format!("{what} {spp}: {:.3}", all / each));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

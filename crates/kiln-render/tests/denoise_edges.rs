//! Outlines in `mode=pt` with Kiln's own denoiser (what `pt` uses where the OIDN library is missing). Needs a GPU (skips
//! without one unless `KILN_REQUIRE_GPU=1`); run it on an otherwise idle GPU.

use kiln_render::{Assets, Denoise, RenderRequest, Session};

const N: u32 = 96;

fn linear(v: u8) -> f64 {
    let v = f64::from(v) / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// An outline pixel keeps the light of what is behind the object: a slightly turned box and a ball in front of a bright
/// sky and of each other, against the same picture without a denoiser. (The denoiser once kept only what its first
/// sample saw: dark dots along every outline, up to .5 too dark here.)
#[test]
fn outlines_have_no_dark_dots_with_the_built_in_denoiser() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let scene = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=1,1,1 strength=0.8\n\
         mat dark base=0.1,0.1,0.1 rough=0.8\nmat red base=0.7,0.1,0.05 rough=0.6\n\
         mesh box cube size=1\nmesh ball sphere r=0.35 segments=64 rings=32\n\
         obj box mesh=box mat=dark rot=0,4,20\nobj ball mesh=ball mat=red pos=0.3,-1,0.3\n\
         cam C pos=0,-4,0.4 rot=84,0,0 lens=50\n"
    );
    s.load(&kiln_lang::parse(&scene).unwrap(), &mut Assets::new(".")).unwrap();
    let mut shot = |denoise, spp| s.render(&RenderRequest { denoise, ..RenderRequest::pt(N, N, spp) }).unwrap().rgba;
    let (own, reference) = (shot(Denoise::Kiln, 256), shot(Denoise::Off, 1024));
    let (mut worst, mut sum) = (0.0f64, 0.0);
    for (a, b) in own.iter().zip(&reference) {
        let d = linear(*a) - linear(*b);
        worst = worst.min(d);
        sum += d.abs();
    }
    let mean = sum / own.len() as f64;
    eprintln!("darkest difference {worst:.3}, mean {mean:.4}");
    assert!(worst > -0.12 && mean < 0.004, "darkest difference {worst:.3}, mean {mean:.4}");
}

/// A bright sky in water keeps its light and its colour: the denoiser once cut all mirror light at 24 times the albedo, 0.96 on
/// water, in each colour by itself.
#[test]
fn a_bright_sky_in_water_keeps_its_colour() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let scene = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard exposure=-3\nworld color=0.5,0.8,1 strength=12\n\
         mat water base=0.02,0.05,0.06 rough=0.06\nmesh g plane size=400\nobj lake mesh=g mat=water\n\
         cam C pos=0,-6,1.5 rot=78,0,0 lens=32\n"
    );
    s.load(&kiln_lang::parse(&scene).unwrap(), &mut Assets::new(".")).unwrap();
    let mut shot = |denoise, spp| s.render(&RenderRequest { denoise, ..RenderRequest::pt(N, N, spp) }).unwrap().rgba;
    let (own, reference) = (shot(Denoise::Kiln, 64), shot(Denoise::Off, 256));
    // the rows below the horizon, three bands of them, each colour by itself
    for band in 0..3 {
        let from = (N as usize * (50 + 15 * band) / 100) * N as usize * 4;
        let mean = |v: &[u8], c: usize| {
            v[from..from + 8 * N as usize * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| linear(p[c]))
                .sum::<f64>()
        };
        for c in 0..3 {
            let off = mean(&own, c) / mean(&reference, c) - 1.0;
            eprintln!("band {band}, colour {c}: {off:+.3}");
            assert!(off.abs() < 0.03, "band {band}, colour {c}: {off:+.3}");
        }
    }
}

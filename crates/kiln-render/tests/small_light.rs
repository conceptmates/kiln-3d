//! Small bright things keep their light in the path tracer. Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`);
//! run it alone on the graphics card.

use kiln_render::{Assets, Denoise, RenderRequest, Session};

const N: u32 = 192;

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            kiln_skip::skip(format!("{e}"));
            None
        }
    }
}

/// Linear values of the picture of `scene` in a black world.
fn draw(s: &mut Session, spp: u32, ev: f32, scene: &str) -> Vec<f64> {
    let t = format!("kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=0,0,0 strength=0 reflect=0\nmesh S sphere r=1\n{scene}\n");
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
    let f = s.render(&RenderRequest { denoise: Denoise::Off, exposure_ev: Some(ev), ..RenderRequest::pt(N, N, spp) }).unwrap();
    let lin = |v: f64| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    f.rgba.chunks(4).map(|p| lin(f64::from(p[1]) / 255.0)).collect()
}

/// k152: a pixel in the blur disc of a small light that had missed it 8 times stopped, black: 58 % of the light was left
/// at 16 samples, 32 % at 256.
#[test]
fn a_small_glow_keeps_its_light_with_lens_blur() {
    let Some(mut s) = session() else { return };
    let ball = "mat E emit=1,1,1 emit_strength=0.5 base=0,0,0\nobj s mesh=S mat=E scale=0.0045 pos=0,1,0\ncam C lens=100 sensor=36 clip=0.002..500 pos=0,0,0 rot=90,0,0";
    let sharp: f64 = draw(&mut s, 64, 0.0, ball).iter().sum();
    // few samples hit the ball at all: 16 of them alone scatter by 5 %
    for (spp, off) in [(16, 0.12), (256, 0.06)] {
        // the blur disc: 5 times the ball
        let blurred: f64 = draw(&mut s, spp, 0.0, &format!("{ball} focus=0.2 fstop=8.9")).iter().sum();
        eprintln!("{spp} samples: {blurred:.2}, without blur {sharp:.2}");
        assert!((blurred / sharp - 1.0).abs() < off, "{spp} samples: {blurred:.2}, without blur {sharp:.2}");
    }
}

/// k154: light met after the first bounce is direct light to the clamp, as in Cycles: a glint of 128 came out as 10.
#[test]
fn a_mirror_keeps_a_bright_glint() {
    let Some(mut s) = session() else { return };
    let v = draw(&mut s, 64, -8.0, "mat E emit=1,1,1 emit_strength=128 base=0,0,0\nmat M base=1,1,1 metal=1 rough=0\nobj e mesh=S mat=E scale=0.6 pos=0,-3,2\nobj m mesh=S mat=M pos=0,4,0\ncam C lens=50 sensor=36 pos=0,0,0 rot=90,0,0");
    let most = v.iter().copied().fold(0.0, f64::max);
    eprintln!("brightest {most:.3} of 0.5");
    assert!(most > 0.4, "the glint shows {most:.3} of 0.5");
}

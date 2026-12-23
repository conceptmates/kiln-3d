//! Clouds with depth (`world sky=true clouds=`, k125). Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it
//! alone on the card.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const W: u32 = 160;
const H: u32 = 90;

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

fn modes() -> [(&'static str, RenderRequest); 2] {
    [("fast", RenderRequest::fast_final(W, H, 32)), ("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(W, H, 64) })]
}

/// Mean linear green of blocks of `n` x `n` pixels, moved by `dx` pixels.
fn blocks(f: &Frame, n: u32, dx: u32) -> Vec<f64> {
    let one = |x: u32, y: u32| {
        let v = f64::from(f.rgba[((y * W + x) * 4 + 1) as usize]) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let across = (W - 20) / n;
    (0..H / n)
        .flat_map(|j| (0..across).map(move |i| (i, j)))
        .map(|(i, j)| (0..n * n).map(|k| one(i * n + k % n + dx, j * n + k / n)).sum::<f64>() / f64::from(n * n))
        .collect()
}

fn off(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum::<f64>() / b.iter().sum::<f64>()
}

/// What the camera sees is the sky that mirrors, soft light and Blender get as a picture, and it moves with the wind.
#[test]
fn the_camera_sees_the_clouds_of_the_picture() {
    let Some(mut s) = session() else { return };
    let dir = std::env::temp_dir().join(format!("kiln-clouds-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let head = "kiln 1\nscene t\ntimeline fps=24 frames=0..240\nrender res=160x90 view=Standard\n";
    let tail = "light Sun sun rot=50,0,40 sky=true\ncam C pos=0,0,2 rot=112,0,30 lens=24\n";
    let real = kiln_lang::parse(&format!("{head}world sky=true clouds=broken clouds_wind=60,0\n{tail}")).unwrap();
    let file = kiln_io::phys::lowered(&real, &mut Assets::new(&dir)).unwrap().world.hdri.clone().unwrap();
    let flat = kiln_lang::parse(&format!("{head}world hdri=\"{file}\"\n{}", tail.replace(" sky=true", ""))).unwrap();
    for (mode, req) in modes() {
        s.load(&flat, &mut Assets::new(&dir)).unwrap();
        let want = blocks(&s.render(&req).unwrap(), 5, 0);
        s.load(&real, &mut Assets::new(&dir)).unwrap();
        let got = blocks(&s.render(&req).unwrap(), 5, 0);
        let spread = off(&vec![want.iter().sum::<f64>() / want.len() as f64; want.len()], &want);
        s.set_frame(240).unwrap();
        let later = blocks(&s.render(&req).unwrap(), 5, 0);
        let (same, moved) = (off(&got, &want), off(&later, &want));
        eprintln!("{mode}: {same:.4} off the picture, {moved:.4} ten seconds later; the picture varies by {spread:.4}");
        assert!(spread > 0.15, "{mode}: no clouds in the picture");
        assert!(same < 0.06, "{mode}: {same}");
        assert!(moved > 2.0 * same, "{mode}: they do not move");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// Their shadows lie on the land, move with them, and a closed sky leaves no sun.
#[test]
fn clouds_throw_shadows_on_the_land() {
    let Some(mut s) = session() else { return };
    // 4.6 km of ground from 1900 m above, the sun overhead: 28.5 m to a pixel
    let t = "kiln 1\nscene t\ntimeline fps=24 frames=0..240\nrender res=160x90 view=Standard\nworld strength=0 sky=true MORE\n\
             light Sun sun strength=0.15 sky=true\nmat g base=0.5,0.5,0.5 rough=1 specular=0\nmesh g plane size=9000 mat=g\nobj Land mesh=g\n\
             cam C pos=0,0,1900 rot=0,0,0 lens=15 clip=1,10000\n";
    let mut of = |more: &str, req: &RenderRequest, frame: u32, dx: u32| {
        s.load(&kiln_lang::parse(&t.replace("MORE", more)).unwrap(), &mut Assets::new(".")).unwrap();
        s.set_frame(frame as _).unwrap();
        blocks(&s.render(req).unwrap(), 5, dx)
    };
    let mut shades = vec![];
    for (mode, req) in modes() {
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        let sun = mean(&of("", &req, 0, 0));
        let share: Vec<f64> = of("clouds=0.6 clouds_wind=57,0", &req, 0, 0).iter().map(|x| x / sun).collect();
        // five seconds with 57 m/s: ten pixels to the right
        let later: Vec<f64> = of("clouds=0.6 clouds_wind=57,0", &req, 120, 10).iter().map(|x| x / sun).collect();
        let closed = mean(&of("clouds=overcast", &req, 0, 0)) / sun;
        let (dark, light) = (share.iter().filter(|x| **x < 0.3).count(), share.iter().filter(|x| **x > 0.9).count());
        eprintln!("{mode}: {dark} dark and {light} sunny of {}, moved along {:.3} off, not moved {:.3}, closed sky {closed:.3}", share.len(), off(&later, &share), 
            off(&of("clouds=0.6 clouds_wind=57,0", &req, 120, 0).iter().map(|x| x / sun).collect::<Vec<_>>(), &share));
        assert!(sun > 0.02 && dark * 8 > share.len() && light * 8 > share.len(), "{mode}: {dark} {light}");
        assert!(off(&later, &share) < 0.05, "{mode}: {}", off(&later, &share));
        assert!(closed < 0.25, "{mode}: {closed}");
        shades.push(share);
    }
    assert!(off(&shades[0], &shades[1]) < 0.05, "fast against pt: {}", off(&shades[0], &shades[1]));
}

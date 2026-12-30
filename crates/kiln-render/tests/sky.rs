//! Clouds with depth (`world sky=true clouds=`, k125), and what shiny things mirror of the sky of a photo (k215). Needs a GPU
//! (skips without one unless `KILN_REQUIRE_GPU=1`); run it alone on the card.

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
        let v = f64::from(f.rgba[((y * f.width + x) * 4 + 1) as usize]) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let across = (f.width - 20) / n;
    (0..f.height / n)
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

/// See-through things lie in the shadow of a cloud too. In `fast` they had the whole sun (k233).
#[test]
fn a_cloud_shades_see_through_things_too() {
    let Some(mut s) = session() else { return };
    let t = "kiln 1\nscene t\nrender res=160x90 view=Standard\nworld strength=0 sky=true MORE\nlight Sun sun strength=0.15 sky=true\n\
             mat g base=0,0,0 rough=1 specular=0\nmat v base=0.8,0.8,0.8,0.6 alpha=blend rough=1 specular=0\nmesh g plane size=9000\n\
             obj Land mesh=g mat=g\nobj Veil mesh=g mat=v pos=0,0,20\ncam C pos=0,0,1900 rot=0,0,0 lens=15 clip=1,10000\n";
    let shades = modes().map(|(mode, req)| {
        let mut of = |more: &str| {
            s.load(&kiln_lang::parse(&t.replace("MORE", more)).unwrap(), &mut Assets::new(".")).unwrap();
            blocks(&s.render(&req).unwrap(), 5, 0)
        };
        let clear = of("");
        let sun = clear.iter().sum::<f64>() / clear.len() as f64;
        let share: Vec<f64> = of("clouds=0.6").iter().map(|x| x / sun).collect();
        let dark = share.iter().filter(|x| **x < 0.3).count();
        eprintln!("{mode}: {dark} dark of {}, sun {sun:.3}", share.len());
        assert!(sun > 0.02 && dark * 8 > share.len(), "{mode}: {dark} {sun}");
        share
    });
    assert!(off(&shades[0], &shades[1]) < 0.05, "fast against pt: {}", off(&shades[0], &shades[1]));
}

/// `world photo=` in `fast`: a part of its sky is a wide lamp, for soft shadows (k210). Metal has that part in the sky it mirrors,
/// sharp or soft, and glass in what is behind it, and not a second time as the shine of the lamp (k215, k216).
#[test]
fn metal_and_glass_show_the_sky_of_a_photo_once() {
    let Some(mut s) = session() else { return };
    let dir = std::env::temp_dir().join(format!("kiln-photo-sky-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // an evening sky that glows over the sea, and blue foam
    let sky = |y: u32| [80 + y * 17 / 12, 100 + y * 3 / 4, 160 - y * 5 / 12, 255].map(|v| v as u8);
    let px: Vec<u8> = (0..320 * 240).flat_map(|i| if i / 320 < 120 { sky(i / 320) } else { [110, 130, 160, 255] }).collect();
    std::fs::write(dir.join("a.png"), kiln_render::encode_png(320, 240, &px).unwrap()).unwrap();
    // balls of 64 pixels in a row, 3 m above the sand; how far each may be from `pt`, and from the same sky without a lamp.
    // `fast` bends light in glass by a rule of its own, and what is matt gets a part of its light from the lamp
    const ANY: f64 = f64::MAX;
    let balls = [
        ("metal=1 rough=0", 0.03, 0.02),
        ("metal=1 rough=0.1", 0.03, 0.02),
        ("metal=1 rough=0.3", 0.03, 0.02),
        ("metal=1 rough=0.5", 0.04, 0.02),
        ("metal=1 rough=0.65", 0.03, 0.02),
        ("metal=1 rough=0.9", 0.04, ANY),
        ("rough=1 specular=0", 0.04, ANY),
        ("transmission=1 rough=0", ANY, 0.02),
    ];
    let mut t = String::from(
        "kiln 1\nscene t\nrender res=532x64 view=Standard exposure=-2\nworld photo=\"a.png\" horizon=0.5 lens=28 ground=1.6\n\
         cam C pos=0,-20,3 rot=90,0,0 ortho=8.3125\n",
    );
    for (i, (how, ..)) in balls.iter().enumerate() {
        t += &format!("mat m{i} base=0.6,0.6,0.6 {how}\nmesh b{i} sphere r=0.5 mat=m{i}\nobj B{i} mesh=b{i} pos={},0,3\n", i as f32 - 3.65625);
    }
    let scene = kiln_lang::parse(&t).unwrap();
    let plain = kiln_io::phys::lowered(&scene, &mut Assets::new(&dir)).unwrap().into_owned();
    let fast = RenderRequest::fast_final(532, 64, 32);
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(532, 64, 256) };
    let [fast, pt, plain] = [(&scene, &fast), (&scene, &pt), (&plain, &fast)].map(|(scene, req)| {
        s.load(scene, &mut Assets::new(&dir)).unwrap();
        blocks(&s.render(req).unwrap(), 8, 0)
    });
    std::fs::remove_dir_all(&dir).ok();
    let mut bad = vec![];
    for (i, (how, to_pt, to_plain)) in balls.into_iter().enumerate() {
        // the half that shows nothing but sky: the upper one of a mirror, the lower one of glass, which turns the world upside down.
        // What is matt has light from all sides
        let rows = if how.starts_with("trans") { 4..7 } else { 1..if how.starts_with("rough") { 7 } else { 4 } };
        let of = |all: &[f64]| rows.clone().flat_map(|j| (2..6).map(move |x| j * 64 + i * 8 + x)).map(|k| all[k]).collect::<Vec<_>>();
        let [a, b, c] = [&fast, &pt, &plain].map(|p| of(p));
        let (from_pt, from_plain) = (off(&a, &b), off(&a, &c));
        eprintln!("{how}: {from_pt:.3} off pt, {from_plain:.3} off the sky without a lamp");
        if from_pt > to_pt || from_plain > to_plain {
            bad.push(format!("{how}: {from_pt:.3} {from_plain:.3}\n  fast  {a:.3?}\n  pt    {b:.3?}\n  plain {c:.3?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

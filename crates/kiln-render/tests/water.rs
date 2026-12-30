//! Water in `pt`: what light does on its way through it, foam and holes. Needs a GPU (skips without one unless
//! `KILN_REQUIRE_GPU=1`); run it through the GPU lock.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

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

/// The light of a screen value (sRGB), times 100.
fn light(v: u8) -> f64 {
    let v = f64::from(v) / 255.0;
    100.0
        * if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
}

/// Mean linear colour of a box of the picture (shares of its size).
fn mean(f: &Frame, w: u32, h: u32, [x0, y0, x1, y1]: [f32; 4]) -> [f64; 3] {
    let (mut c, mut n) = ([0.0; 3], 0.0);
    for y in (y0 * h as f32) as u32..(y1 * h as f32) as u32 {
        for x in (x0 * w as f32) as u32..(x1 * w as f32) as u32 {
            for (k, c) in c.iter_mut().enumerate() {
                let v = f64::from(f.rgba[((y * w + x) * 4) as usize + k]) / 255.0;
                *c += if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                };
            }
            n += 1.0;
        }
    }
    c.map(|c| c / n)
}

/// A dark floor 1 m under calm water, the sun 40 degrees from overhead (beside the picture's mirror image of it), no sky.
#[test]
fn the_sun_reaches_the_floor_once_and_water_takes_its_share() {
    let Some(mut s) = session() else { return };
    let n = 64;
    let mut floor = |absorb: &str| {
        let t = format!(
            "kiln 1\nscene t\nrender res={n}x{n} view=Standard\nworld color=0,0,0 strength=0\nlight Sun sun strength=12 rot=0,40,0\n\
             mat Dark base=0.1,0.1,0.1 rough=1 specular=0\nmesh box cube size=1\nobj Floor mesh=box mat=Dark scale=60,60,1 pos=0,0,-1.5\n\
             water Sea wind=0.5 fetch=0.05 absorb={absorb} scatter=0,0,0 detail=0.2\ncam Eye pos=0,0,3 rot=0,0,0 lens=100\n"
        );
        s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
            .unwrap();
        let req = RenderRequest {
            denoise: Denoise::Off,
            ..RenderRequest::pt(n, n, 64)
        };
        mean(&s.render(&req).unwrap(), n, n, [0.2, 0.2, 0.8, 0.8])
    };
    // the surface mirrors 4 % on the way in and 2 % on the way out, throws 48 % of the floor's light back down, and spreads what goes out
    // over a cone 1.33^2 as wide
    let want = 12.0 * 0.1 / std::f64::consts::PI * 40f64.to_radians().cos() * 0.96 * 0.98
        / (1.0 - 0.48 * 0.1)
        / (1.33 * 1.33);
    let clear = floor("0,0,0");
    eprintln!("clear {clear:.3?}, expected {want:.3}");
    assert!(
        (clear[1] / want - 1.0).abs() < 0.1,
        "{clear:?} instead of {want}"
    );
    // Beer and Lambert: down along the bent ray (1.142 m), up 1 m
    let got = floor("0.5,0.2,0.05");
    for (k, a) in [0.5f64, 0.2, 0.05].into_iter().enumerate() {
        let (share, want) = (got[k] / clear[k], (-2.142 * a).exp());
        eprintln!("absorb {a}: {share:.3}, expected {want:.3}");
        assert!(
            (share / want - 1.0).abs() < 0.13,
            "absorb {a}: {share} instead of {want}"
        );
    }
}

/// Water makes no light: a white floor under clear water gives back what the sun brings, no more, and all of it if the paths are long enough.
#[test]
fn a_white_floor_gives_back_what_it_gets() {
    let Some(mut s) = session() else { return };
    let n = 64;
    let t = format!(
        "kiln 1\nscene t\nrender res={n}x{n} view=Standard\nworld color=0,0,0 strength=0\nlight Sun sun strength=2 rot=0,40,0\n\
         mat White base=1,1,1 rough=1 specular=0\nmesh box cube size=1\nobj Floor mesh=box mat=White scale=60,60,1 pos=0,0,-1.5\n\
         water Sea wind=0.5 fetch=0.05 absorb=0,0,0 scatter=0,0,0 detail=0.2\ncam Eye pos=0,0,3 rot=0,0,0 lens=100\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
    let req = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(n, n, 256) };
    let got = mean(&s.render(&req).unwrap(), n, n, [0.2, 0.2, 0.8, 0.8])[1];
    let share = got * std::f64::consts::PI / (2.0 * 40f64.to_radians().cos());
    eprintln!("a white floor gives back {share:.3} of the sun's light");
    assert!((0.8..1.1).contains(&share), "{share}");
}

/// The sun straight above comes in unbent: the way down is the depth, 1 m, and so is the way up.
#[test]
fn a_sun_straight_above_goes_straight_down() {
    let Some(mut s) = session() else { return };
    let n = 64;
    let mut floor = |absorb: &str| {
        let t = format!(
            "kiln 1\nscene t\nrender res={n}x{n} view=Standard\nworld color=0,0,0 strength=0\nlight Sun sun strength=8 rot=0,0,0\n\
             mat Dark base=0.1,0.1,0.1 rough=1 specular=0\nmesh box cube size=1\nobj Floor mesh=box mat=Dark scale=60,60,1 pos=0,0,-1.5\n\
             water Sea wind=0.5 fetch=0.05 absorb={absorb} scatter=0,0,0 detail=0.1\ncam Eye pos=0,0,-0.5 rot=0,0,0 lens=100\n"
        );
        s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
            .unwrap();
        let req = RenderRequest {
            denoise: Denoise::Off,
            ..RenderRequest::pt(n, n, 64)
        };
        mean(&s.render(&req).unwrap(), n, n, [0.2, 0.2, 0.8, 0.8])
    };
    let (clear, got) = (floor("0,0,0"), floor("1.5,0.6,0.15"));
    for (k, a) in [1.5f64, 0.6, 0.15].into_iter().enumerate() {
        // 1 m down and half a metre up to the camera
        let (share, want) = (got[k] / clear[k], (-1.5 * a).exp());
        eprintln!("sun above, absorb {a}: {share:.3}, expected {want:.3}");
        assert!(
            (share / want - 1.0).abs() < 0.08,
            "absorb {a}: {share} instead of {want}"
        );
    }
}

/// `fast` shows the inside of the water as `pt` does: a sea without a floor under the sun alone and under an even sky alone, clear and muddy,
/// and a floor one and three metres down.
#[test]
fn fast_draws_the_inside_of_the_water() {
    let Some(mut s) = session() else { return };
    let n = 64;
    let floor = |depth: f32| format!("obj Floor mesh=box mat=Dark scale=60,60,1 pos=0,0,{}\n", -depth - 0.5);
    let (sun, sky) = ("world color=0,0,0 strength=0\nlight Sun sun strength=30 rot=0,40,0\n", "world color=1,1,1 strength=1\n");
    let mut bad = vec![];
    for (name, light, water, floor, far) in [
        ("deep, sun", sun, "color=tropical", String::new(), 0.15),
        ("deep, sky", sky, "color=tropical", String::new(), 0.15),
        ("muddy, sun", sun, "color=muddy", String::new(), 0.15),
        ("muddy, sky", sky, "color=muddy", String::new(), 0.15),
        ("1 m, clear", sun, "absorb=0,0,0 scatter=0,0,0", floor(1.0), 0.12),
        ("1 m", sun, "color=tropical", floor(1.0), 0.15),
        ("3 m", sun, "color=tropical", floor(3.0), 0.2),
        ("3 m, sky", sky, "color=tropical", floor(3.0), 0.2),
    ] {
        let t = format!(
            "kiln 1\nscene t\nrender res={n}x{n} view=Standard\n{light}mat Dark base=0.1,0.1,0.1 rough=1 specular=0\n\
             mesh box cube size=1\n{floor}water Sea wind=0.5 fetch=0.05 {water} detail=0.2\ncam Eye pos=0,0,3 rot=0,0,0 lens=100\n"
        );
        s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
            .unwrap();
        let pt = RenderRequest {
            denoise: Denoise::Off,
            ..RenderRequest::pt(n, n, 256)
        };
        let [fast, pt] = [RenderRequest::fast_final(n, n, 32), pt]
            .map(|r| mean(&s.render(&r).unwrap(), n, n, [0.2, 0.2, 0.8, 0.8]));
        // what is as dark as one step of a screen value says nothing
        let off = (0..3).map(|k| (fast[k] - pt[k]).abs() / pt[k].max(0.004));
        let off = off.fold(0.0, f64::max);
        eprintln!("{name}: fast {fast:.4?}, pt {pt:.4?}, off by {:.0} %", 100.0 * off);
        if off > far {
            bad.push(name);
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// A breaking wave with its foam and spray in both modes: every ninth of the picture has the same light, as far as `fast` can.
/// The wall of the wave (the ninth in the middle) is 20 % darker in `fast` (38 % before k227): the sun's glow in water that is
/// lit from behind is too weak there. docs/WATER.md says so.
#[test]
fn fast_draws_a_breaking_wave() {
    let Some(mut s) = session() else { return };
    let t = format!("{SURF}wave Sea height=6.5 dir=0 peel=-6.5 at=0,0\n{EYE}");
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
        .unwrap();
    let [fast, pt] = [RenderRequest::fast_final(160, 90, 32), RenderRequest::pt(160, 90, 128)].map(|r| s.render(&r).unwrap());
    let mut worst = 0f64;
    for i in 0..9 {
        let (x, y) = ((i % 3) as f32 / 3.0, (i / 3) as f32 / 3.0);
        let b = [x, y, x + 1.0 / 3.0, y + 1.0 / 3.0];
        let (f, p) = (mean(&fast, 160, 90, b), mean(&pt, 160, 90, b));
        let off = (f[1] / p[1] - 1.0).abs();
        eprintln!("ninth {i}: fast {f:.3?}, pt {p:.3?}, green off by {:.0} %", 100.0 * off);
        worst = worst.max(off);
    }
    assert!(worst < 0.24, "{worst}");
    // the veil of spray over the wave is white, as the sun makes it, not as grey as the sky
    let [f, p] = [&fast, &pt].map(|x| mean(x, 160, 90, [0.25, 0.11, 0.42, 0.22]));
    eprintln!("veil: fast {f:.3?}, pt {p:.3?}");
    assert!((f[1] / p[1] - 1.0).abs() < 0.23, "{f:?} {p:?}"); // 19.6 % on NVIDIA
    // thin foam is an even mix of foam and water, no pattern of pixels: how much a pixel differs from the four around it,
    // on the face of the wave
    let [fast, pt] = [&fast, &pt].map(|f| {
        let g = |x: usize, y: usize| light(f.rgba[(y * 160 + x) * 4 + 1]);
        let (mut off, mut all) = (0.0, 0.0);
        for (x, y) in (50..89).flat_map(|y| (1..56).map(move |x| (x, y))) {
            off += (g(x, y) - (g(x - 1, y) + g(x + 1, y) + g(x, y - 1) + g(x, y + 1)) / 4.0).abs();
            all += g(x, y);
        }
        off / all
    });
    eprintln!("a pixel differs from those around it by {:.1} % in fast, {:.1} % in pt", 100.0 * fast, 100.0 * pt);
    // 13.9 %, of which 12.5 % are the wave itself (512 samples have these); with the grain it had before k225 it would be 15.3 %.
    // Before k227 the wave had 10.5 %, for nothing was mirrored in it. `pt` has 14 % to 17 %, by the denoiser that is there
    assert!(fast < 0.145, "{fast} {pt}");
}

/// The mist in a tube under a sky with clouds. In `fast` it was a white ball, 2.5 times as bright as in `pt`: the sky lit it as if no wave stood
/// around it, and the sun as if no cloud stood before that (k233).
#[test]
fn mist_in_a_tube_lies_in_its_shade() {
    let Some(mut s) = session() else { return };
    let t = "kiln 1\nscene tube\ntimeline fps=24 frames=1..97\nrender res=240x135 exposure=1.4 view=Standard\nworld sky=true clouds=few\n\
             light Sun sun rot=0,-50,-25 sky=true\nwater Sea wind=9 dir=195 detail=2\nwave Sea height=6.5 dir=0 peel=-6.5 at=0,0\n\
             cam Eye pos=22.5,-24,2.24 rot=89,0,9 lens=24 clip=0.05..60000\n";
    s.load(&kiln_lang::parse(t).unwrap(), &mut Assets::new(".")).unwrap();
    s.set_frame(40 as _).unwrap();
    let [fast, pt] = [RenderRequest::fast_final(240, 135, 32), RenderRequest::pt(240, 135, 128)].map(|r| s.render(&r).unwrap());
    let [f, p] = [&fast, &pt].map(|x| mean(x, 240, 135, [0.42, 0.34, 0.52, 0.52]));
    eprintln!("mist: fast {f:.3?}, pt {p:.3?}");
    assert!((0.6..1.3).contains(&(f[1] / p[1])), "{f:?} {p:?}");
}

/// Water shows what stands in front of it: a red hull lies in the sea before it, in `fast` as in `pt`.
#[test]
fn calm_water_mirrors_a_red_hull() {
    let Some(mut s) = session() else { return };
    let t = "kiln 1\nscene hull\nrender res=160x90 view=Standard\nworld color=0.35,0.55,0.85 strength=0.6\n\
             light Sun sun strength=5 angle=1 rot=0,-50,-25\nmat Red base=0.8,0.06,0.04 rough=0.5\nmesh Cube cube\n\
             water Sea wind=2.5 dir=195 detail=0.5\nobj Hull mesh=Cube pos=0,14,0.5 scale=3,1.1,0.8 mat=Red\n\
             cam Eye pos=0,0,2 rot=87,0,0 lens=32 clip=0.05..60000\n";
    s.load(&kiln_lang::parse(t).unwrap(), &mut Assets::new(".")).unwrap();
    let [fast, pt] = [RenderRequest::fast_final(160, 90, 32), RenderRequest::pt(160, 90, 128)].map(|r| s.render(&r).unwrap());
    // how much more red than blue comes from the water: under the hull, and beside it
    let red = |f: &Frame, b| { let c = mean(f, 160, 90, b); c[0] - c[2] };
    let [f, p] = [&fast, &pt].map(|x| (red(x, [0.33, 0.67, 0.67, 0.78]), red(x, [0.02, 0.67, 0.25, 0.78])));
    eprintln!("red minus blue under the hull and beside it: fast {f:.4?}, pt {p:.4?}");
    assert!(p.0 - p.1 > 0.05 && (f.1 - p.1).abs() < 0.02, "{f:?} {p:?}");
    assert!((f.0 - p.0).abs() < 0.2 * (p.0 - p.1), "{f:?} {p:?}");
}

/// Ripples gather the sun into bright lines on the floor, and give the floor no more light than calm water does.
#[test]
fn ripples_draw_light_on_the_floor() {
    let Some(mut s) = session() else { return };
    let n = 96;
    let mut floor = |sea: &str| {
        let t = format!(
            "kiln 1\nscene t\nrender res={n}x{n} view=Standard\nworld color=0,0,0 strength=0\nlight Sun sun strength=8 rot=0,25,0\n\
             mat Dark base=0.1,0.1,0.1 rough=1 specular=0\nmesh box cube size=1\nobj Floor mesh=box mat=Dark scale=60,60,1 pos=0,0,-3.5\n\
             water Sea {sea} absorb=0,0,0 scatter=0,0,0\ncam Eye pos=0,0,-0.8 rot=0,0,0 lens=24\n"
        );
        s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
            .unwrap();
        let req = RenderRequest {
            denoise: Denoise::Off,
            ..RenderRequest::pt(n, n, 64)
        };
        let f = s.render(&req).unwrap();
        let of = |a: f32, b: f32, c: f32, d: f32| mean(&f, n, n, [a, b, c, d])[1];
        let all = of(0.0, 0.0, 1.0, 1.0);
        // cells of 4 pixels, so that noise is no pattern
        let cells = (0..24 * 24).map(|i| {
            let (x, y) = ((i % 24) as f32 / 24.0, (i / 24) as f32 / 24.0);
            (of(x, y, x + 1.0 / 24.0, y + 1.0 / 24.0) / all - 1.0).powi(2)
        });
        (all, (cells.sum::<f64>() / 576.0).sqrt())
    };
    let (calm, windy) = (
        floor("wind=0.5 fetch=0.05 detail=0.1"),
        floor("wind=5 detail=1"),
    );
    eprintln!("mean and spread: calm {calm:.3?}, windy {windy:.3?}");
    assert!(windy.1 > 0.2 && windy.1 > 2.0 * calm.1);
    assert!((windy.0 / calm.0 - 1.0).abs() < 0.15);
}

/// The same floor with the camera half a metre above it, in the water: only the way from there counts, not from the surface.
#[test]
fn a_camera_under_water_sees_through_its_water() {
    let Some(mut s) = session() else { return };
    let n = 64;
    let mut floor = |absorb: &str| {
        let t = format!(
            "kiln 1\nscene t\nrender res={n}x{n} view=Standard\nworld color=0,0,0 strength=0\nlight Sun sun strength=12 rot=0,40,0\n\
             mat Dark base=0.1,0.1,0.1 rough=1 specular=0\nmesh box cube size=1\nobj Floor mesh=box mat=Dark scale=60,60,1 pos=0,0,-1.5\n\
             water Sea wind=0.5 fetch=0.05 absorb={absorb} scatter=0,0,0 detail=0.2\ncam Eye pos=0,0,-0.5 rot=0,0,0 lens=100\n"
        );
        s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
            .unwrap();
        let req = RenderRequest {
            denoise: Denoise::Off,
            ..RenderRequest::pt(n, n, 64)
        };
        mean(&s.render(&req).unwrap(), n, n, [0.2, 0.2, 0.8, 0.8])
    };
    let clear = floor("0,0,0");
    let got = floor("1.5,0.6,0.15");
    for (k, a) in [1.5f64, 0.6, 0.15].into_iter().enumerate() {
        // the light bends at the surface: 40 degrees outside are 28.9 inside, so the way down is 1 / cos 28.9 = 1.142 m, not the
        // 1.305 m of a straight line; and half a metre to the camera; from the surface it would be 1 m
        let (share, want) = (got[k] / clear[k], (-1.642 * a).exp());
        eprintln!("under water, absorb {a}: {share:.3}, expected {want:.3}");
        assert!(
            (share / want - 1.0).abs() < 0.13,
            "absorb {a}: {share} instead of {want}"
        );
    }
}

const SURF: &str = "kiln 1\nscene surf\nrender res=160x90 view=Standard\nworld color=0.35,0.55,0.85 strength=0.6\n\
    light Sun sun strength=5 angle=1 rot=0,-50,-25\nwater Sea wind=9 dir=195 detail=0.5\n";
const EYE: &str = "cam Eye pos=5.2,-12.5,2.4 rot=89,0,9 lens=24 clip=0.05..60000\n";

/// Light comes through the lip: the far end of the tube is the brightest water of the picture.
#[test]
fn the_far_end_of_the_tube_is_bright() {
    let Some(mut s) = session() else { return };
    let t = format!("{SURF}wave Sea height=6.5 dir=0 peel=-6.5 at=0,0\n{EYE}");
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
        .unwrap();
    let f = s.render(&RenderRequest::pt(160, 90, 32)).unwrap();
    let sum = |b| mean(&f, 160, 90, b).iter().sum::<f64>();
    let (tube, face) = (sum([0.40, 0.33, 0.52, 0.45]), sum([0.02, 0.62, 0.2, 0.9]));
    eprintln!("tube {tube:.3}, face {face:.3}: {:.3}", tube / face);
    assert!(tube > 2.0 * face, "tube {tube:.3}, face {face:.3}");
}

/// Holes of one moment are closed again at the next: the first frame comes back as it was.
#[test]
fn holes_close_again() {
    let Some(mut s) = session() else { return };
    let t = format!(
        "{SURF}timeline fps=30 frames=0..149\nwave Sea height=6.5 dir=0 peel=-6.5 at=0,0\n{EYE}"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
        .unwrap();
    let req = RenderRequest {
        denoise: Denoise::Off,
        ..RenderRequest::pt(160, 90, 4)
    };
    let mut at = |t: f64| {
        s.set_time(t).unwrap();
        s.render(&req).unwrap().rgba
    };
    let first = at(0.0);
    assert!(first != at(1.5));
    assert!(first == at(0.0));
}

/// Sea, foam and spray move while the shutter is open: a blurred frame is the mean of sharp ones across it.
#[test]
fn water_blurs_like_the_mean_of_sharp_frames() {
    let Some(mut s) = session() else { return };
    let mut bad = false;
    for (name, keys) in [
        ("sea", "foam=0 spray=0"),
        ("foam", "spray=0"),
        ("spray", ""),
    ] {
        let (blurred, sharp) = blur(&mut s, name, keys);
        bad |= blurred >= 0.5 * sharp;
        eprintln!("{name}: off by {blurred:.2} with blur, {sharp:.2} without");
    }
    assert!(!bad);
}

/// How far a blurred and a sharp frame are from the truth, noise taken away.
fn blur(s: &mut Session, name: &str, keys: &str) -> (f64, f64) {
    const W: u32 = 96;
    const H: u32 = 54;
    let t = format!("{SURF}timeline fps=30 frames=0..149\nwave Sea height=6.5 dir=0 peel=-6.5 at=0,0 {keys}\n{EYE}");
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
        .unwrap();
    let mut at = |t: f64, shutter: f64, spp: u32, seed: u32| -> Vec<f64> {
        s.set_shutter(Some(shutter));
        s.set_pt_seed(seed);
        s.set_time(t).unwrap();
        let req = RenderRequest {
            denoise: Denoise::Off,
            ..RenderRequest::pt(W, H, spp)
        };
        s.render(&req)
            .unwrap()
            .rgba
            .iter()
            .map(|v| light(*v))
            .collect()
    };
    let n = 12;
    let mut mean = |seed: u32| {
        let mut sum = vec![0.0; (W * H * 4) as usize];
        for i in 0..n {
            let t = 0.5 + ((f64::from(i) + 0.5) / f64::from(n) - 0.5) / 30.0;
            sum.iter_mut()
                .zip(at(t, 0.0, 32, seed + i))
                .for_each(|(a, b)| *a += b / f64::from(n));
        }
        sum
    };
    let (truth, again) = (mean(100), mean(200));
    let miss = |v: Vec<f64>| {
        (v.iter()
            .zip(&truth)
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f64>()
            / v.len() as f64)
            .sqrt()
    };
    let noise = miss(again);
    let (blurred, sharp) = (miss(at(0.5, 1.0, 384, 1)), miss(at(0.5, 0.0, 384, 1)));
    // what is left when the noise of the truth and of the frame is taken away
    let real = |v: f64| (v * v - noise * noise).max(0.0).sqrt();
    eprintln!("{name}: off by {blurred:.2} with blur, {sharp:.2} without, noise {noise:.2}: {:.2} and {:.2}", real(blurred), real(sharp));
    (real(blurred), real(sharp))
}

//! `liquid` lines on the GPU. Needs one (skips without unless `KILN_REQUIRE_GPU=1`).

use kiln_render::{Assets, Frame, RenderRequest, Session};

const N: u32 = 64;

/// Mean green of the middle 24 x 24 pixels: the inside of the dish is 35 wide.
fn green_of(f: &Frame) -> f64 {
    let mid = N as usize / 2 - 12..N as usize / 2 + 12;
    let all = f.rgba.as_chunks::<4>().0;
    mid.clone().flat_map(|y| mid.clone().map(move |x| f64::from(all[y * N as usize + x][1]))).sum::<f64>() / 576.0
}

/// Honey in a cup of clear glass: `fast` shows it through the glass, and `pt` before and after is the same picture.
#[test]
fn it_is_seen_through_real_glass() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let t = "kiln 1\nscene t\nrender res=64x64 view=Standard\ntimeline fps=24 frames=0..2\nworld color=1,1,1\nmat White base=0.8,0.8,0.8 rough=1\nmat Clear transmission=1 rough=0 ior=1.45\n\
        mesh P plane size=2\nobj Wall mesh=P mat=White pos=0,0.3,0 rot=90,0,0\nobj Cup mat=Clear\ngeo Cup lathe path=\"0,0 0.04,0 0.04,0.08 0.037,0.08 0.037,0.004 0,0.004\" as=poly sides=48\n\
        cam C pos=0,-0.4,0.035 rot=90,0,0 lens=100 clip=0.01,10\nliquid Honey in=Cup fill=0.9 what=honey drops=1500\n";
    let dir = std::env::temp_dir().join(format!("kiln-liquid-glass-{}", std::process::id()));
    let (scene, mut a) = (kiln_lang::parse(t).unwrap(), Assets::new(&dir));
    let shaped = kiln_io::geo::lowered(&scene, &mut a).0;
    s.load(&shaped, &mut a).unwrap();
    s.set_frame(0).unwrap();
    // blue over red in the middle: 1 for the white wall, little for honey
    let blue = |f: &Frame| {
        let all = f.rgba.as_chunks::<4>().0;
        let sum = |c: usize| (28..36).flat_map(|y| (28..36).map(move |x| (x, y))).map(|(x, y)| f64::from(all[y * N as usize + x][c])).sum::<f64>();
        sum(2) / sum(0)
    };
    let (pt, fast) = (RenderRequest::pt(N, N, 16), RenderRequest::fast_final(N, N, 16));
    let first = s.render(&pt).unwrap();
    let seen = blue(&s.render(&fast).unwrap());
    let again = s.render(&pt).unwrap();
    eprintln!("blue over red: pt {:.3}, fast {seen:.3}", blue(&first));
    assert!(blue(&first) < 0.6 && seen < 0.6);
    assert!(first.rgba == again.rgba, "the glass is the same in pt after a picture in fast");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Red milk falls into a white dish: nothing of it in the first frame, much in a later one, and a jump back takes it away.
#[test]
fn it_is_there_when_it_was_poured() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let t = "kiln 1\nscene t\nrender res=64x64 view=Standard\ntimeline fps=24 frames=0..24\nworld color=1,1,1\nmat White base=0.8,0.8,0.8 rough=1\nmat Red base=0.8,0.02,0.02 rough=1\n\
        mesh Side cube size=1\nobj Floor mesh=Side mat=White pos=0,0,-0.01 scale=0.12,0.12,0.02\nobj A mesh=Side mat=White pos=0.055,0,0.02 scale=0.01,0.12,0.04\nobj B mesh=Side mat=White pos=-0.055,0,0.02 scale=0.01,0.12,0.04\n\
        obj C mesh=Side mat=White pos=0,0.055,0.02 scale=0.12,0.01,0.04\nobj D mesh=Side mat=White pos=0,-0.055,0.02 scale=0.12,0.01,0.04\ncam C1 pos=0,0,0.5 rot=0,0,0 lens=100 clip=0.01,10\nliquid Milk pos=0,0,0.05 what=milk mat=Red pour=0.15 time=0,0.7 radius=0.012 drops=1500\n";
    let dir = std::env::temp_dir().join(format!("kiln-liquid-gpu-{}", std::process::id()));
    s.load(&kiln_lang::parse(t).unwrap(), &mut Assets::new(&dir)).unwrap();
    for req in [RenderRequest::pt(N, N, 16), RenderRequest::fast_final(N, N, 16)] {
        let mut green = |f: i64| {
            s.set_frame(f).unwrap();
            green_of(&s.render(&req).unwrap())
        };
        let (first, last, again) = (green(0), green(24), green(0));
        eprintln!("green {first:.1}, poured {last:.1}, back at the start {again:.1}");
        assert!(last < 0.4 * first, "poured: {last} of {first}");
        assert!((again - first).abs() < 0.02 * first, "{again} is not {first}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Water in a red dish, and no other thing of glass in the scene: `fast` too shows the red bottom through it, not the green world.
#[test]
fn the_dish_is_seen_through_the_water() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let t = "kiln 1\nscene t\nrender res=64x64 view=Standard\ntimeline fps=24 frames=0..2\nworld color=0.5,1,0.5\nmat Red base=0.8,0.02,0.02 rough=1\nobj Dish mat=Red\n\
        geo Dish lathe path=\"0,0 0.06,0 0.06,0.04 0.055,0.04 0.055,0.004 0,0.004\" as=poly sides=48\n\
        cam C pos=0,0,0.5 rot=0,0,0 lens=100 clip=0.01,10\nliquid Water in=Dish fill=0.8 drops=1500\n";
    let dir = std::env::temp_dir().join(format!("kiln-liquid-dish-{}", std::process::id()));
    let (scene, mut a) = (kiln_lang::parse(t).unwrap(), Assets::new(&dir));
    let shaped = kiln_io::geo::lowered(&scene, &mut a).0;
    s.load(&shaped, &mut a).unwrap();
    s.set_frame(0).unwrap();
    for req in [RenderRequest::pt(N, N, 16), RenderRequest::fast_final(N, N, 16)] {
        let f = s.render(&req).unwrap();
        let red = f.rgba.as_chunks::<4>().0.iter().skip(64 * 26).take(64 * 12).enumerate().filter(|(i, _)| (26..38).contains(&(i % 64)));
        let (r, g) = red.fold((0.0, 0.0), |x, (_, p)| (x.0 + f64::from(p[0]), x.1 + f64::from(p[1])));
        eprintln!("red over green: {:.2}", r / g);
        assert!(r > 1.5 * g, "{r} {g}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A session with a scene, or `None` without a GPU.
fn session(t: &str, name: &str) -> Option<(Session, std::path::PathBuf)> {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            kiln_skip::skip(format!("{e}"));
            return None;
        }
    };
    let dir = std::env::temp_dir().join(format!("kiln-liquid-{name}-{}", std::process::id()));
    let (scene, mut a) = (kiln_lang::parse(t).unwrap(), Assets::new(&dir));
    let shaped = kiln_io::geo::lowered(&scene, &mut a).0;
    s.load(&shaped, &mut a).unwrap();
    Some((s, dir))
}

/// Milk that falls is drawn out while the shutter is open, and sharp again when it is shut.
#[test]
fn an_open_shutter_draws_it_out() {
    let t = "kiln 1\nscene t\nrender res=64x64 view=Standard\ntimeline fps=24 frames=0..6\nworld color=1,1,1\nmat Red base=0.8,0.02,0.02 rough=1\n\
        cam C pos=0,-0.5,0 rot=90,0,0 lens=50 clip=0.01,10\nliquid Milk pos=0,0,0.12 what=milk mat=Red pour=0.004 time=0,0.05 radius=0.012 drops=1000\n";
    let Some((mut s, dir)) = session(t, "blur") else { return };
    s.set_frame(4).unwrap();
    // rows of the picture with some red in the middle columns
    let rows = |f: &Frame| {
        let all = f.rgba.as_chunks::<4>().0;
        (0..N as usize).filter(|y| (26..38).any(|x| all[y * N as usize + x][1] < 225)).count()
    };
    for req in [RenderRequest::pt(N, N, 64), RenderRequest::fast_final(N, N, 32)] {
        let mut shot = |open: f64| {
            s.set_shutter(Some(open));
            s.render(&req).unwrap()
        };
        let (sharp, long, again) = (shot(0.0), shot(1.0), shot(0.0));
        eprintln!("rows: sharp {}, open {}", rows(&sharp), rows(&long));
        assert!(rows(&long) >= rows(&sharp) + 3, "it falls about 40 mm, 5 rows, in this frame");
        assert_eq!(rows(&sharp), rows(&again));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A red liquid in a white dish, seen from above.
const DISH: &str = "kiln 1\nscene t\nrender res=64x64 view=Standard\ntimeline fps=24 frames=0..4\nworld color=1,1,1\nmat White base=0.8,0.8,0.8 rough=1\nmat Red base=0.8,0.02,0.02 rough=1\nobj Dish mat=White\n\
    geo Dish lathe path=\"0,0 0.06,0 0.06,0.04 0.055,0.04 0.055,0.004 0,0.004\" as=poly sides=48\n\
    cam C pos=0,0,0.5 rot=0,0,0 lens=100 clip=0.01,10\nobj Milk\nliquid Milk in=Dish fill=0.8 what=milk mat=Red drops=1000\n";

/// What an `obj` line says about the liquid counts: hidden, hidden by keys, not for the camera, a hole.
#[test]
fn it_does_what_its_object_says() {
    for (name, more, frame, seen) in [
        ("as it is", "", 4, true),
        ("hide", "set Milk.hide=on", 0, false),
        ("keys", "clip V\ntrack V Milk.vis 0:1 3:0", 4, false),
        ("keys before", "clip V\ntrack V Milk.vis 0:1 3:0", 1, true),
        ("shown by keys", "set Milk.hide=on\nclip V\ntrack V Milk.vis 0:0 3:1", 4, true),
        ("camera", "set Milk.camera=off", 0, false),
    ] {
        let mut t = DISH.to_string();
        for m in more.lines() {
            match m.strip_prefix("set Milk.") {
                Some(k) => t = t.replace("obj Milk\n", &format!("obj Milk {k}\n")),
                None => t += &format!("{m}\n"),
            }
        }
        let Some((mut s, dir)) = session(&t, "says") else { return };
        s.set_frame(frame).unwrap();
        for req in [RenderRequest::fast_final(N, N, 8), RenderRequest::pt(N, N, 8)] {
            let f = s.render(&req).unwrap();
            let red = f.rgba.as_chunks::<4>().0.iter().fold(0.0, |x, p| x + f64::from(p[0]) - f64::from(p[1])) / f64::from(N * N);
            eprintln!("{name}: {red:.1} more red than green");
            assert_eq!(red > 20.0, seen, "{name}: {red}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A glass with water in it is in its own mask, whole, in both modes, and the picture after it is as it was.
#[test]
fn its_glass_keeps_its_mask() {
    let mask = |liquid: &str, req: &RenderRequest| {
        let t = format!("kiln 1\nscene t\nrender res=64x64 view=Standard\ntimeline fps=24 frames=0..1\nworld color=1,1,1\nmat Clear transmission=1 rough=0 ior=1.45\nobj Cup mat=Clear\n\
            geo Cup lathe path=\"0,0 0.04,0 0.04,0.08 0.037,0.08 0.037,0.004 0,0.004\" as=poly sides=48\ncam C pos=0,-0.4,0.035 rot=90,0,0 lens=100 clip=0.01,10\n{liquid}\n");
        let (mut s, dir) = session(&t, "mask")?;
        s.set_frame(0).unwrap();
        let first = s.render(req).unwrap();
        s.set_layers(&["mask:Cup", "depth"]).unwrap();
        let with = s.render(req).unwrap();
        let sum = |n: &str| match &s.layers().iter().find(|l| l.name == n).unwrap().px {
            kiln_render::LayerPx::Color(p) => p.iter().map(|p| f64::from(p[0])).sum::<f64>(),
            kiln_render::LayerPx::Value(p) => p.iter().filter(|d| d.is_finite() && **d < 100.0).map(|d| f64::from(*d)).sum::<f64>(),
            _ => panic!("{n}"),
        };
        let r = (sum("mask:Cup"), sum("depth"));
        let _ = std::fs::remove_dir_all(&dir);
        Some((r, first.rgba == with.rgba))
    };
    for req in [RenderRequest::fast_final(N, N, 8), RenderRequest::pt(N, N, 8)] {
        let Some((dry, _)) = mask("", &req) else { return };
        let (wet, same) = mask("liquid Water in=Cup fill=0.6 drops=1000", &req).unwrap();
        eprintln!("mask and depth: empty {dry:?}, with water {wet:?}");
        assert!(dry.0 > 500.0 && (wet.0 / dry.0 - 1.0).abs() < 0.02 && (wet.1 / dry.1 - 1.0).abs() < 0.02);
        assert!(same, "the picture with layers is the one without");
    }
}

/// Milk is seen through the side of a glass, in `fast` as in `pt`.
#[test]
fn milk_is_seen_in_a_glass() {
    let t = "kiln 1\nscene t\nrender res=64x64 view=Standard\ntimeline fps=24 frames=0..1\nworld color=1,1,1\nmat Green base=0.02,0.5,0.02 rough=1\nmat Clear transmission=1 rough=0 ior=1.45\nmesh P plane size=2\nobj Wall mesh=P mat=Green pos=0,0.3,0 rot=90,0,0\n\
        obj Cup mat=Clear\ngeo Cup lathe path=\"0,0 0.04,0 0.04,0.08 0.037,0.08 0.037,0.004 0,0.004\" as=poly sides=48\ncam C pos=0,-0.4,0.035 rot=90,0,0 lens=100 clip=0.01,10\nliquid Milk in=Cup fill=0.9 what=milk drops=1500\n";
    let Some((mut s, dir)) = session(t, "milk") else { return };
    s.set_frame(0).unwrap();
    for req in [RenderRequest::fast_final(N, N, 8), RenderRequest::pt(N, N, 16)] {
        let f = s.render(&req).unwrap();
        let mid = (28..36).flat_map(|y| (28..36).map(move |x| y * N as usize + x)).map(|i| f.rgba.as_chunks::<4>().0[i]);
        let (r, g) = mid.fold((0.0, 0.0), |x, p| (x.0 + f64::from(p[0]), x.1 + f64::from(p[1])));
        eprintln!("red over green in the middle: {:.2}", r / g);
        assert!(r > 0.8 * g, "the green wall is seen, not the milk: {r} {g}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

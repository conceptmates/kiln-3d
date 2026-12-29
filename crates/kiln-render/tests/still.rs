//! `render still=auto`: a film from a standing camera, traced only where something changes. Needs a GPU (skips without
//! one unless `KILN_REQUIRE_GPU=1`).

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session, Tile};

const W: u32 = 320;
const H: u32 = 180;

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

/// A room with a mirror and a lamp; `more` adds things and tracks.
fn room(more: &str) -> kiln_ir::Scene {
    let t = format!(
        "kiln 1\nscene room\ntimeline fps=30 frames=0..29\nrender res={W}x{H} view=Standard\n\
         world color=0.5,0.6,0.8 strength=0.3\nmat wall base=0.7,0.68,0.62 rough=0.9\nmat floor base=0.35,0.25,0.18 rough=0.5\n\
         mat toy base=0.8,0.1,0.05 rough=0.35\nmat glass base=0.9,0.9,0.9 rough=0.02 metal=1\n\
         mesh box cube size=1\nobj Floor mesh=box pos=0,0,-0.05 scale=5,5,0.1 mat=floor\n\
         obj Back mesh=box pos=0,2.5,1.3 scale=5,0.1,2.6 mat=wall\nobj Left mesh=box pos=-2.5,0,1.3 scale=0.1,5,2.6 mat=wall\n\
         obj Mirror mesh=box pos=0.9,2.42,1.2 scale=1.2,0.04,1.3 mat=glass\nobj Shelf mesh=box pos=-1.6,2.1,0.5 scale=0.9,0.5,1 mat=wall\n\
         light Lamp area size=1,1 power=90 pos=0.5,-0.5,2.8 rot=0,0,0\ncam C pos=0.2,-4.4,1.4 rot=84,0,0 lens=32\n{more}\n"
    );
    kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}"))
}

const TOY: &str = "obj Toy mesh=box pos=-0.9,0.6,0.2 scale=0.4,0.4,0.4 mat=toy\nclip go\n\
                   track go Toy.pos linear 0:-0.9,0.6,0.2 10:-0.9,0.6,0.2 20:0.3,0.6,0.2";

fn pt(spp: u32) -> RenderRequest {
    RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(W, H, spp) }
}

fn load(s: &mut Session, more: &str) {
    s.load(&room(more), &mut Assets::new(".")).unwrap();
}

fn linear(f: &Frame) -> Vec<f64> {
    let light = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    f.rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).map(light).collect()
}

/// Largest difference of the means of 20 x 20 px, and the rms of all pixels.
fn off(a: &Frame, b: &Frame) -> (f64, f64) {
    let (w, h) = (a.width as usize, a.height as usize);
    let (a, b) = (linear(a), linear(b));
    let (mut worst, side) = (0.0f64, 20);
    for (by, bx) in (0..h / side).flat_map(|y| (0..w / side).map(move |x| (y, x))) {
        for c in 0..3 {
            let px = (0..side * side).map(|i| ((by * side + i / side) * w + bx * side + i % side) * 3 + c);
            worst = worst.max((px.map(|i| a[i] - b[i]).sum::<f64>() / (side * side) as f64).abs());
        }
    }
    (worst, (a.iter().zip(&b).map(|(a, b)| (a - b).powi(2)).sum::<f64>() / a.len() as f64).sqrt())
}

#[test]
fn a_moving_toy_is_traced_alone_and_the_picture_stays_the_same() {
    let Some(mut s) = session() else { return };
    for shutter in [0.0, 0.5] {
        load(&mut s, TOY);
        s.set_shutter(Some(shutter));
        s.set_still(true);
        let mut joined = vec![];
        for f in [0, 9, 13, 14, 25, 26, 27, 28, 29] {
            joined.push((f, s.render_frame(f, &pt(32)).unwrap()));
            let how = s.last_still().unwrap();
            eprintln!("shutter {shutter} frame {f}: {how:?}");
            match f {
                0 => assert_eq!(how.whole, Some("the first frame")),
                9 => assert!(how.traced == 0.0 && how.whole.is_none()),
                13 | 14 => assert!(how.traced > 0.01 && how.traced < 0.5 && how.whole.is_none()),
                29 => assert_eq!(how.traced, 0.0, "the toy stands again"),
                _ => {}
            }
        }
        // the film goes on in another part from here: a new clean picture
        s.set_still(false);
        s.set_still(true);
        let cut = s.render_frame(14, &pt(32)).unwrap();
        s.set_still(false);
        for (f, j) in &joined {
            s.set_frame(*f).unwrap();
            s.set_pt_seed(7);
            let truth = s.render(&pt(1024)).unwrap();
            s.set_pt_seed(42);
            let plain = s.render(&pt(32)).unwrap();
            let (e, p) = (off(j, &truth), off(&plain, &truth));
            eprintln!("shutter {shutter} frame {f}: joined {e:.4?}, traced in full {p:.4?} (worst 20 px block, rms)");
            assert!(e.0 < p.0 + 0.006 && e.1 < p.1 * 1.05, "{e:?} {p:?}");
            if *f == 14 {
                let c = off(j, &cut);
                eprintln!("shutter {shutter}: across the cut {c:.4?}");
                assert!(c.0 < 2.0 * p.0 + 0.006, "{c:?}");
            }
        }
    }
    s.set_shutter(None);
}

/// Milk that rises slowly in a glass and a thin thread of it: the liquid keeps its place and only its surface is another one,
/// by less than the tiny picture shows. The parts that are traced hold every pixel that changes.
#[test]
fn a_liquid_is_traced_wherever_it_changes() {
    let Some(mut s) = session() else { return };
    let t = format!(
        "kiln 1\nscene two\ntimeline fps=24 frames=0..23\nrender res={W}x{H} view=Standard\nworld color=0.6,0.65,0.7\nmat Clear transmission=1 rough=0 ior=1.45\n\
         mat Table base=0.42,0.28,0.17 rough=1\nmesh Box cube size=1\nobj Top mesh=Box mat=Table pos=0,0.1,-0.02 scale=1.4,0.9,0.04\nobj B mat=Clear pos=0,0,0.0002\n\
         geo B lathe path=\"0,0 0.033,0 0.036,0.1 0.034,0.1 0.031,0.006 0,0.006\" as=poly sides=48\ncam C pos=0,-0.55,0.2 rot=76,0,0 lens=45 clip=0.01,10\n\
         liquid Milk pos=0,0,0.17 what=milk pour=0.012 time=0,1 radius=0.0015 drops=2000\n"
    );
    let dir = std::env::temp_dir().join(format!("kiln-still-liquid-{}", std::process::id()));
    let mut a = Assets::new(&dir);
    let scene = kiln_io::geo::lowered(&kiln_lang::parse(&t).unwrap(), &mut a).0;
    s.load(&scene, &mut a).unwrap();
    s.set_still(true);
    let joined: Vec<Frame> = (0..24).map(|f| s.render_frame(f, &pt(32)).unwrap()).collect();
    let how = s.last_still().unwrap();
    assert!(how.whole.is_none() && how.traced < 0.5, "{how:?}");
    s.set_still(false);
    for f in (1..24).step_by(2) {
        s.set_frame(f as i64).unwrap();
        let plain = s.render(&pt(32)).unwrap();
        s.set_pt_seed(7);
        let truth = s.render(&pt(1024)).unwrap();
        s.set_pt_seed(42);
        let (e, p) = (off(&joined[f], &truth), off(&plain, &truth));
        // pixels that show milk in one of both and not in the other
        let milk = |p: &Frame| p.rgba.chunks(4).map(|c| c[2] > 150).collect::<Vec<_>>();
        let lost = milk(&joined[f]).iter().zip(milk(&plain)).filter(|(a, b)| **a != *b).count();
        eprintln!("frame {f}: joined {e:.4?}, traced in full {p:.4?} (worst 20 px block, rms), {lost} px differ");
        assert!(lost <= 2 && e.0 < p.0 + 0.003, "frame {f}: {lost} px, {e:?} {p:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A red dot of less than a pixel of the tiny picture walks over the wall.
#[test]
fn a_thing_smaller_than_a_pixel_of_the_tiny_picture_is_not_missed() {
    let Some(mut s) = session() else { return };
    load(&mut s, "mat dot base=1,0,0 rough=1\nobj Dot mesh=box pos=-1,2.4,1.9 scale=0.03,0.03,0.03 mat=dot\nclip go\n\
                  track go Dot.pos linear 0:-1,2.4,1.9 20:-0.2,2.4,1.9");
    s.set_still(true);
    s.render_frame(0, &pt(32)).unwrap();
    for f in [1, 7, 20] {
        let joined = s.render_frame(f, &pt(32)).unwrap();
        let how = s.last_still().unwrap();
        s.set_still(false);
        let full = s.render(&pt(32)).unwrap();
        s.set_still(true);
        s.render_frame(0, &pt(32)).unwrap();
        // red pixels, and where they are
        let red = |p: &Frame| {
            let at: Vec<usize> = (0..(W * H) as usize).filter(|i| i32::from(p.rgba[i * 4]) - i32::from(p.rgba[i * 4 + 1]) > 60).filter(|i| i / (W as usize) < 70).collect();
            (at.len(), at.first().map(|i| i % W as usize))
        };
        eprintln!("frame {f}: {:?} joined, {:?} in full, {how:?}", red(&joined), red(&full));
        assert!(red(&full).0 > 0 && red(&joined) == red(&full) && how.whole.is_none() && how.traced < 0.1);
    }
}

#[test]
fn it_says_why_a_frame_is_traced_in_full() {
    let Some(mut s) = session() else { return };
    let mut run = |more: &str, frames: &[i64], req: RenderRequest| -> Vec<Option<&'static str>> {
        load(&mut s, more);
        s.set_still(true);
        let r = frames.iter().map(|f| s.render_frame(*f, &req).map(|_| s.last_still().unwrap().whole).unwrap()).collect();
        s.set_still(false);
        r
    };
    let cam = "clip c\ntrack c C.pos linear 0:0.2,-4.4,1.4 5:0.4,-4.4,1.4";
    assert_eq!(run(cam, &[0, 1, 5, 6, 7], pt(8)), [Some("the camera moves"), Some("the camera moves"), Some("the first frame"), None, None]);
    let lamp = "clip c\ntrack c Lamp.power linear 0:90 9:20";
    assert_eq!(run(lamp, &[0, 5, 12, 13], pt(8)), [Some("a lamp changes"), Some("a lamp changes"), Some("the first frame"), None]);
    let layer = &format!("{TOY}\ncomp f mix b=0.6,0.7,0.8,1 fac=mask:Toy");
    assert_eq!(run(layer, &[0, 15], pt(8)), [Some("layers need the whole frame"); 2]);
    let own = RenderRequest { denoise: Denoise::Kiln, ..pt(8) };
    assert_eq!(run(TOY, &[0, 15], own), [Some("Kiln's own denoiser needs the whole frame"); 2]);
}

#[test]
fn own_tiles_go_over_the_clean_picture() {
    let Some(mut s) = session() else { return };
    load(&mut s, TOY);
    s.set_frame(0).unwrap();
    let t = [Tile { x: 0, y: 0, w: 160, h: H }];
    assert!(s.render_tiles(&pt(16), &t).is_err());
    s.set_still(true);
    let first = s.render(&pt(16)).unwrap();
    s.set_frame(20).unwrap();
    let joined = s.render_tiles(&pt(16), &t).unwrap();
    s.set_still(false);
    let full = s.render(&pt(16)).unwrap();
    let px = |f: &Frame, right: bool| -> Vec<u8> {
        f.rgba.chunks(4).enumerate().filter(|(i, _)| (i % W as usize >= 160) == right).flat_map(|(_, p)| p.to_vec()).collect()
    };
    assert!(px(&joined, false) == px(&full, false), "the tiles are the full frame's");
    assert!(px(&joined, true) == px(&first, true), "the rest is the clean picture's");
}

/// An edit in the same session: the old clean picture is not used, also when the change is too small for the tiny picture.
#[test]
fn an_edit_makes_the_clean_picture_anew() {
    let Some(mut s) = session() else { return };
    let mut assets = Assets::new(".");
    let mut scene = room(&format!("{TOY}
light Sun sun strength=0.5 rot=40,0,20"));
    s.load(&scene, &mut assets).unwrap();
    s.set_still(true);
    let req = pt(8);
    s.set_frame(13).unwrap();
    s.render(&req).unwrap();
    s.render(&req).unwrap();
    assert_eq!(s.last_still().unwrap().whole, None);
    let mut text = kiln_lang::print(&scene);
    let edits = [("a wall moves", "pos=0,2.5,1.3", "pos=0,2.4,1.3"), ("the sun turns", "rot=40,0,20", "rot=40.2,0,20"), ("the lamp", "power=90", "power=90.2"), ("paint", "base=0.7,0.68,0.62", "base=0.702,0.68,0.62")];
    for (name, from, to) in edits {
        assert!(text.contains(from), "{name}: {text}");
        text = text.replace(from, to);
        let old = std::mem::replace(&mut scene, kiln_lang::parse(&text).unwrap());
        s.apply(&scene, &kiln_ir::diff(&old, &scene), &mut assets).unwrap();
        s.set_frame(13).unwrap();
        let joined = s.render(&req).unwrap();
        assert_eq!(s.last_still().unwrap().whole, Some("the first frame"), "{name}");
        let mut fresh = session().unwrap();
        fresh.load(&scene, &mut Assets::new(".")).unwrap();
        fresh.set_still(true);
        fresh.set_frame(13).unwrap();
        assert!(fresh.render(&req).unwrap().rgba == joined.rgba, "{name}");
        s.render(&req).unwrap();
        assert_eq!(s.last_still().unwrap().whole, None, "{name}");
    }
    // the poses of a film are no edits
    s.posing(true);
    s.reload_ir_with(&scene, &mut assets, &Default::default()).unwrap();
    s.posing(false);
    s.set_frame(13).unwrap();
    s.render(&req).unwrap();
    assert_eq!(s.last_still().unwrap().whole, None);
}

/// The pair for the eye and the clock: `KILN_STILL_SCENE` (its camera stands) into `KILN_STILL_OUT`, frames 0..30 at
/// 960x540, `KILN_STILL_SPP` samples; every frame joined, three also in full.
#[test]
#[ignore = "a measurement"]
fn pair() {
    let var = |n: &str| std::env::var(n).unwrap_or_else(|_| panic!("{n}"));
    let (file, out) = (var("KILN_STILL_SCENE"), var("KILN_STILL_OUT"));
    let spp = std::env::var("KILN_STILL_SPP").ok().and_then(|v| v.parse().ok()).unwrap_or(64);
    let mut s = Session::new().unwrap();
    let scene = kiln_lang::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    s.load(&scene, &mut Assets::new(std::path::Path::new(&file).parent().unwrap())).unwrap();
    let req = RenderRequest::pt(960, 540, spp);
    let save = |f: &Frame, name: String| std::fs::write(format!("{out}/{name}.png"), kiln_render::encode_png(f.width, f.height, &f.rgba).unwrap()).unwrap();
    s.set_frame(0).unwrap();
    s.render(&req).unwrap(); // pipelines and buffers
    s.set_still(true);
    s.render(&req).unwrap();
    s.set_frame(1).unwrap();
    s.render(&req).unwrap();
    // from which share on tiles cost more than the frame: rows of blocks, spread over the picture
    s.set_frame(0).unwrap();
    s.set_still(true);
    s.render(&req).unwrap();
    for of10 in [1u32, 3, 5, 7, 8, 9, 10] {
        let t: Vec<Tile> = (0..540 / 16 + 1).filter(|y| y * 7 % 10 < of10).map(|y| Tile { x: 0, y: y * 16, w: 960, h: 16 }).collect();
        let ms: Vec<f64> = (0..3).map(|_| { let c = std::time::Instant::now(); s.render_tiles(&req, &t).unwrap(); c.elapsed().as_secs_f64() * 1e3 }).collect();
        eprintln!("{:.0} % in tiles: {ms:.0?} ms", t.len() as f64 / 34.0 * 100.0);
    }
    s.set_still(false);
    let ms: Vec<f64> = (0..3).map(|_| { let c = std::time::Instant::now(); s.render(&req).unwrap(); c.elapsed().as_secs_f64() * 1e3 }).collect();
    eprintln!("the whole frame: {ms:.0?} ms");
    let mut full: Vec<(i64, Frame)> = vec![];
    for still in [false, true] {
        s.set_still(still);
        let mut all = 0.0;
        let every = std::env::var("KILN_STILL_EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        for f in if still { (0..30).step_by(every).collect() } else if std::env::var_os("KILN_STILL_ALL").is_some() { (0..30).collect() } else { vec![5, 15, 25] } {
            s.take_stages();
            let t = std::time::Instant::now();
            let p = s.render_frame(f, &req).unwrap();
            let secs = t.elapsed().as_secs_f64();
            all += secs;
            let all_stages = s.take_stages();
            let rest = secs * 1e3 - all_stages.iter().filter(|s| s.0 != "gpu_all").map(|s| s.1).sum::<f64>();
            let stages: Vec<String> = all_stages.iter().chain(&[("other", rest)]).filter(|s| s.1 > 1.0).map(|s| format!("{} {:.0}", s.0, s.1)).collect();
            eprintln!("{} {f}: {secs:.2} s, {:?}; ms: {}", if still { "still" } else { "full" }, s.last_still(), stages.join(", "));
            if let Some((_, q)) = full.iter().find(|q| still && q.0 == f) {
                eprintln!("  against the full frame: {:.4?} (worst 20 px block, rms)", off(&p, q));
            }
            save(&p, format!("{}_{f:02}", if still { "still" } else { "full" }));
            if !still {
                full.push((f, p));
            }
        }
        for (f, q) in full.iter().filter(|q| !still && [5, 15, 25].contains(&q.0)) {
            s.set_pt_seed(7);
            let other = s.render_frame(*f, &req).unwrap();
            s.set_pt_seed(42);
            eprintln!("  full {f} against itself with another seed: {:.4?}", off(&other, q));
        }
        eprintln!("{}: {all:.2} s", if still { "joined" } else { "full" });
    }
}

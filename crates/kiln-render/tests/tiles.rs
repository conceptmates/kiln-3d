//! A piece of a path-traced picture, traced alone, against the same piece of the whole picture. Needs a GPU (skips
//! without one unless `KILN_REQUIRE_GPU=1`).

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const W: u32 = 480;
const H: u32 = 270;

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

/// A box that moves past a mirror, glass and a lamp; `cam` adds to the camera, `mat` is the floor's look.
fn scene(res: [u32; 2], cam: &str, shutter: f32, mat: &str) -> kiln_ir::Scene {
    let t = format!(
        "kiln 1\nscene tiles\ntimeline fps=30 frames=0..10\nrender res={}x{} view=Standard shutter={shutter}\n\
         world color=0.3,0.35,0.4 strength=0.6\nmat floor {mat}\nmat red base=0.7,0.12,0.08 rough=0.4\n\
         mat mirror base=0.9,0.9,0.9 rough=0.02 metal=1\nmesh floor plane size=12\nmesh box cube size=0.6\n\
         obj Floor mesh=floor mat=floor\nobj Box mesh=box pos=0,0,0.3 mat=red\n\
         obj Mirror mesh=box pos=0,1.6,0.8 scale=5,0.05,2.6 mat=mirror\nobj Near mesh=box pos=-0.9,-2.4,0.5 scale=0.4,0.4,1.6 mat=red\n\
         light Sun sun strength=2 rot=40,0,30\ncam C pos=0,-4.2,1.5 rot=78,0,0 {cam}\n\
         clip move\ntrack move Box.pos linear 0:-2,0,0.3 10:2,0,0.3\n",
        res[0], res[1]
    );
    kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}"))
}

fn raw(w: u32, h: u32, spp: u32) -> RenderRequest {
    RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(w, h, spp) }
}

fn load(s: &mut Session, scene: &kiln_ir::Scene) {
    s.load(scene, &mut Assets::new(".")).unwrap();
    s.set_frame(5).unwrap();
}

/// Pixels of `t` in `a` and `b` that are not the same, and pixels in all.
fn differ(a: &Frame, b: &Frame, t: [u32; 4]) -> (usize, usize) {
    let at = |f: &Frame, x: u32, y: u32| {
        let i = ((y * W + x) * 4) as usize;
        [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2], f.rgba[i + 3]]
    };
    let all = (t[1]..t[1] + t[3]).flat_map(|y| (t[0]..t[0] + t[2]).map(move |x| (x, y)));
    all.fold((0, 0), |(d, n), (x, y)| (d + usize::from(at(a, x, y) != at(b, x, y)), n + 1))
}

const PIECES: [[u32; 4]; 6] =
    [[200, 120, 96, 64], [0, 0, 40, 24], [440, 246, 40, 24], [101, 77, 61, 35], [0, 130, 9, 100], [470, 3, 10, 50]];

const PLAIN: &str = "base=0.5,0.5,0.5 rough=0.5";
/// A cloud of fog beside the box (another build of the path tracer: the whole one).
const FOG: &str = "base=0.5,0.5,0.5 rough=0.5\nmat puff volume=2 volume_soft=0.5\nmesh ball sphere r=0.7\n\
                   obj Puff mesh=ball pos=0.7,0.2,0.7 mat=puff";

/// Compiles only, nothing is traced: run it once on a machine before the tests are timed.
#[test]
#[ignore = "takes minutes the first time"]
fn compile_ahead() {
    let Some(s) = session() else { return };
    for (build, name) in [(0, "lean"), (5, "whole")] {
        let t = std::time::Instant::now();
        s.warm_tiles(build).unwrap();
        eprintln!("the path tracer for pieces, {name}: {:.0} s", t.elapsed().as_secs_f64());
    }
}

#[test]
fn pieces_are_the_same_as_in_the_whole_picture() {
    let Some(mut s) = session() else { return };
    let graph = "{ n = noise(obj, 6, detail=4); base = ramp(n, #223344, #dddddd); rough = 0.5 }";
    for (name, cam, shutter, mat, spp) in [
        ("plain", "", 0.0, PLAIN, 16),
        ("focus blur", "fstop=0.8 focus=4.2", 0.0, PLAIN, 16),
        ("motion blur", "", 0.5, PLAIN, 64),
        ("motion blur, few samples", "", 0.5, PLAIN, 8),
        ("both", "fstop=0.8 focus=4.2", 0.5, PLAIN, 16),
        ("graph", "", 0.0, graph, 16),
        ("graph, motion blur", "", 0.5, graph, 16),
        ("many samples", "", 0.0, PLAIN, 160),
        ("fog body, everything", "fstop=0.8 focus=4.2", 0.5, FOG, 16),
    ] {
        load(&mut s, &scene([W, H], cam, shutter, mat));
        let req = raw(W, H, spp);
        s.set_raw_tiles(None);
        let whole = s.render(&req).unwrap();
        let again = s.render(&req).unwrap();
        // the buffers keep the last picture: another seed there, so that an untraced pixel cannot pass
        s.set_pt_seed(7);
        let other = s.render(&req).unwrap();
        s.set_pt_seed(42);
        s.set_raw_tiles(Some(&PIECES));
        let t = std::time::Instant::now();
        s.render(&req).unwrap();
        eprintln!("{name}: first call with pieces {:.1} s", t.elapsed().as_secs_f64());
        s.set_raw_tiles(None);
        s.set_pt_seed(7);
        s.render(&req).unwrap();
        s.set_pt_seed(42);
        s.set_raw_tiles(Some(&PIECES));
        let part = s.render(&req).unwrap();
        s.set_raw_tiles(None);
        eprintln!("{name}: {:?}, whole twice {:?}", s.last_motion(), differ(&whole, &again, [0, 0, W, H]));
        for t in PIECES {
            let ((d, n), (o, _)) = (differ(&whole, &part, t), differ(&whole, &other, t));
            eprintln!("  piece {t:?}: {d} of {n} pixels differ (another seed: {o})");
            assert_eq!(d, 0, "{name} {t:?}");
        }
        // one piece over everything
        s.set_raw_tiles(Some(&[[0, 0, W, H]]));
        let all = s.render(&req).unwrap();
        s.set_raw_tiles(None);
        assert_eq!(differ(&whole, &all, [0, 0, W, H]).0, 0, "{name}: whole");
        let (rest, n) = differ(&other, &part, [0, 0, W, H]);
        eprintln!("  not traced: {} of {n} pixels kept", n - rest);
        // over 128 samples a picture is the mean of several, also where it is not traced
        assert!(spp > 128 || n - rest > n / 2, "{name}: more than the pieces was traced");
    }
}

fn linear(f: &Frame, t: [u32; 4], at: [u32; 2]) -> Vec<f64> {
    let light = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let px = (0..t[3]).flat_map(|y| (0..t[2]).map(move |x| ((y + at[1]) * f.width + x + at[0]) as usize * 4));
    px.flat_map(|i| [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2]]).map(light).collect()
}

fn rms(a: &[f64], b: &[f64]) -> f64 {
    (a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f64>() / a.len() as f64).sqrt()
}

/// The way without tiles: a small picture through a longer lens, moved with `shift=`. It has other random numbers, so
/// it can only be as near as another seed.
#[test]
fn a_shifted_camera_sees_the_piece_up_to_noise() {
    let Some(mut s) = session() else { return };
    for (name, fstop, shutter) in [("plain", 0.0, 0.0), ("focus blur", 0.8, 0.0), ("motion blur", 0.0, 0.5)] {
        let cam = |lens: f64, fstop: f64, x: f64, y: f64| {
            let f = if fstop > 0.0 { format!("fstop={fstop} focus=4.2") } else { String::new() };
            format!("lens={lens} shift={x},{y} {f}")
        };
        load(&mut s, &scene([W, H], &cam(50.0, fstop, 0.0, 0.0), shutter, PLAIN));
        let whole = s.render(&raw(W, H, 512)).unwrap();
        s.set_pt_seed(7);
        let other = s.render(&raw(W, H, 512)).unwrap();
        s.set_pt_seed(42);
        for t in [[200, 120, 96, 64], [0, 0, 40, 24], [440, 246, 40, 24]] {
            let k = f64::from(W) / f64::from(t[2]);
            let x = (f64::from(t[0]) + f64::from(t[2]) / 2.0 - f64::from(W) / 2.0) / f64::from(t[2]);
            let y = (f64::from(H) / 2.0 - f64::from(t[1]) - f64::from(t[3]) / 2.0) / f64::from(t[2]);
            load(&mut s, &scene([t[2], t[3]], &cam(50.0 * k, fstop * k, x, y), shutter, PLAIN));
            let piece = s.render(&raw(t[2], t[3], 512)).unwrap();
            let (a, b, p) = (linear(&whole, t, [t[0], t[1]]), linear(&other, t, [t[0], t[1]]), linear(&piece, t, [0, 0]));
            let (seed, e) = (rms(&a, &b), rms(&a, &p));
            eprintln!("{name} {t:?}: shift= {e:.5}, another seed {seed:.5}");
            assert!(e < seed * 1.3 + 0.001, "{name} {t:?}: {e} against {seed}");
        }
    }
}

/// What the flag for a start anywhere costs a whole picture, 1080p.
#[test]
#[ignore = "a measurement"]
fn cost_of_the_offset() {
    let Some(mut s) = session() else { return };
    let (w, h) = (1920, 1080);
    load(&mut s, &scene([w, h], "", 0.0, PLAIN));
    let req = raw(w, h, 64);
    let mut ms = [vec![], vec![]];
    for i in 0..26 {
        s.set_raw_tiles((i % 2 == 1).then_some(&[[0, 0, w, h]]));
        s.take_stages();
        s.render(&req).unwrap();
        let t: f64 = s.take_stages().iter().filter(|s| s.0 == "trace").map(|s| s.1).sum();
        eprintln!("{} {t:.1} ms{}", ["without", "with"][i % 2], if i < 2 { " (first, not counted)" } else { "" });
        if i > 1 {
            ms[i % 2].push(t);
        }
    }
    ms.iter_mut().for_each(|m| m.sort_by(f64::total_cmp));
    for (name, i) in [("fastest", 0), ("third fastest", 2), ("median", 6)] {
        eprintln!("{name} of 12: without {:.1}, with {:.1}: {:+.2} %", ms[0][i], ms[1][i], (ms[1][i] / ms[0][i] - 1.0) * 100.0);
    }
}

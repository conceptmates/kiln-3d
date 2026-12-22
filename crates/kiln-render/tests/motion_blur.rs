//! Motion blur against the ground truth: the mean of many sharp frames across the shutter. Needs a GPU (skips without
//! one unless `KILN_REQUIRE_GPU=1`). Run it through the GPU lock (`timed.sh`).

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const W: u32 = 192;
const H: u32 = 108;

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

/// A box crossing the view, a morph-free floor and a sun; `extra` adds lines (tracks, a moving camera).
fn scene(extra: &str) -> kiln_ir::Scene {
    let t = format!(
        "kiln 1\nscene mb\ntimeline fps=30 frames=0..10\nrender res={W}x{H} view=Standard shutter=0.5\n\
         world color=0.2,0.22,0.25 strength=1\nmat grey base=0.5,0.5,0.5 rough=0.8\n\
         mat red base=0.7,0.12,0.08 rough=0.6\nmesh floor plane size=12\nmesh box cube size=0.6\n\
         obj Floor mesh=floor mat=grey\nobj Box mesh=box pos=0,0,0.3 mat=red\n\
         obj Post mesh=box pos=-0.8,1.2,0.6 scale=0.3,0.3,2 mat=red\nlight Sun sun strength=2 rot=40,0,30\n\
         cam C pos=0,-4.2,1.5 rot=78,0,0\n{extra}\n"
    );
    kiln_lang::parse(&t).unwrap()
}

const BOX: &str = "clip move\ntrack move Box.pos linear 0:-2,0,0.3 10:2,0,0.3";
const CAM: &str = "clip dolly\ntrack dolly C.pos linear 0:-1.5,-4.2,1.5 10:1.5,-4.2,1.5";

fn load(s: &mut Session, extra: &str) {
    s.load(&scene(extra), &mut Assets::new(".")).unwrap();
}

fn linear(f: &Frame) -> Vec<f64> {
    f.rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .map(|v| {
            let v = f64::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        })
        .collect()
}

/// Mean of `n` sharp frames over the shutter around `frame`.
fn truth(s: &mut Session, req: &RenderRequest, frame: f64, shutter: f64, n: u32) -> Vec<f64> {
    s.set_shutter(Some(0.0));
    let mut sum = vec![0.0; (W * H * 3) as usize];
    for i in 0..n {
        s.set_pt_seed(1000 + i); // independent noise: one seed would leave a single frame's noise in the mean
        s.set_time((frame + shutter * ((f64::from(i) + 0.5) / f64::from(n) - 0.5)) / 30.0).unwrap();
        for (a, b) in sum.iter_mut().zip(linear(&s.render(req).unwrap())) {
            *a += b / f64::from(n);
        }
        assert!(s.last_motion().is_none());
    }
    s.set_shutter(None);
    s.set_pt_seed(42);
    sum
}

fn rms(a: &[f64], b: &[f64]) -> f64 {
    (a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f64>() / a.len() as f64).sqrt()
}

fn raw_pt(spp: u32) -> RenderRequest {
    RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(W, H, spp) }
}

#[test]
fn blurred_frames_match_the_mean_of_sharp_ones() {
    let Some(mut s) = session() else { return };
    for (name, extra) in [("object", BOX), ("camera", CAM)] {
        load(&mut s, extra);
        for (mode, req, sharp, limit) in [
            ("pt", raw_pt(256), raw_pt(16), 0.006),
            ("fast", RenderRequest::fast_final(W, H, 32), RenderRequest::fast_final(W, H, 4), 0.006),
        ] {
            let t = truth(&mut s, &sharp, 5.0, 0.5, 32);
            s.set_frame(5).unwrap();
            let blurred = linear(&s.render(&req).unwrap());
            let m = s.last_motion().expect("blurred");
            assert!(m.poses >= 16 && m.motion_px > 4.0, "{m:?}");
            s.set_shutter(Some(0.0));
            let still = linear(&s.render(&req).unwrap());
            s.set_shutter(None);
            let (e, e0) = (rms(&blurred, &t), rms(&still, &t));
            eprintln!("{name} {mode}: rms to truth {e:.4}, unblurred {e0:.4}, {m:?}");
            assert!(e < limit && e < e0 * 0.35, "{name} {mode}: {e} vs unblurred {e0}");
        }
    }
}

/// Length (px) of a box blur along x that turns `still` into `blurred`, from the spread of their light: the variance of
/// a box of length L is L^2/12.
fn streak(blurred: &[f64], still: &[f64]) -> f64 {
    let var = |a: &[f64]| {
        let (mut m, mut mx, mut mxx) = (0.0, 0.0, 0.0);
        for (i, p) in a.chunks(3).enumerate() {
            let (x, v) = ((i % W as usize) as f64, p.iter().sum::<f64>());
            (m, mx, mxx) = (m + v, mx + x * v, mxx + x * x * v);
        }
        assert!(m > 0.0, "black picture");
        mxx / m - (mx / m).powi(2)
    };
    (12.0 * (var(blurred) - var(still)).max(0.0)).sqrt()
}

/// Particles of `line` in front of a black background, 192 px a metre, passing x = 0 at frame 5.
fn dark(line: &str) -> kiln_ir::Scene {
    let t = format!(
        "kiln 1\nscene mb\ntimeline fps=30 frames=0..10\nrender res={W}x{H} view=Standard shutter=0.5\n\
         world color=0,0,0 strength=0\nmat lamp base=0,0,0 rough=1 emit=0.6,0.6,0.6 emit_strength=1\n\
         mesh ball sphere r=0.5 seg=16 rings=8\nobj Ball mesh=ball mat=lamp pos=0,50,0 hide=true\n\
         cam C ortho=1 pos=0,-4,0 rot=90,0,0\n{line}\n"
    );
    kiln_lang::parse(&t).unwrap()
}

/// 6 m/s, shutter half of 1/30 s: 0.1 m, 19.2 px.
#[test]
fn particles_draw_a_streak_as_long_as_their_way() {
    let Some(mut s) = session() else { return };
    let look = "from=point burst=0:1 vel=6,0,0 gravity=0 life=5 lights=0";
    for (name, line) in [
        ("dot", format!("particles S pos=-1,0,0 {look} draw=dot size=0.03 color=#959595 glow=0.3")),
        ("copy", format!("particles S pos=-1,0,0 {look} draw=inst inst=Ball size=0.06")),
    ] {
        s.load(&dark(&line), &mut Assets::new(".")).unwrap();
        s.set_frame(5).unwrap();
        for (mode, req) in [("pt", raw_pt(256)), ("fast", RenderRequest::fast_final(W, H, 32))] {
            s.set_shutter(Some(0.0));
            let still = linear(&s.render(&req).unwrap());
            s.set_shutter(None);
            let blurred = linear(&s.render(&req).unwrap());
            let l = streak(&blurred, &still);
            let (a, b) = (still.iter().sum::<f64>(), blurred.iter().sum::<f64>());
            eprintln!("{name} {mode}: {l:.2} px, light {:.3} of the still, {:?}", b / a, s.last_motion());
            assert!((l - 19.2).abs() < 0.8, "{name} {mode}: {l} px for 19.2");
            assert!((b / a - 1.0).abs() < 0.05, "{name} {mode}: light {b} for {a}");
            // and it stands still again without a shutter
            s.set_shutter(Some(0.0));
            assert_eq!(linear(&s.render(&req).unwrap()), still, "{name} {mode}: moved for good");
            s.set_shutter(None);
        }
    }
}

/// Many of them, falling and turning, against the mean of sharp frames. The chips all live through the whole shutter:
/// between two frames the bake shows the particles of the frame before, so sharp frames in the first half of the shutter
/// lack those born since. With 300 born a second that alone was 0.30 (pt) and 0.38 (fast) of the unblurred error; without
/// births it is 0.03 and 0.21.
#[test]
fn moving_particles_match_the_mean_of_sharp_frames() {
    let Some(mut s) = session() else { return };
    for (name, line, most) in [
        ("sparks", "particles S pos=0,0,-0.2 from=point rate=1500 warm=1 vel=0,0,3 spread=40 life=1 lights=0 draw=dot size=0.012 color=#bc955a glow=0.2", 0.35),
        ("chips", "particles S pos=-0.2,0,-0.4 from=point burst=0:60 vel=1.5,0,3 spread=40 life=5 lights=0 draw=inst inst=Ball align=tumble spin=700 size=0.04", 0.25),
    ] {
        s.load(&dark(line), &mut Assets::new(".")).unwrap();
        for (mode, req, sharp) in [
            ("pt", raw_pt(256), raw_pt(16)),
            ("fast", RenderRequest::fast_final(W, H, 32), RenderRequest::fast_final(W, H, 4)),
        ] {
            let t = truth(&mut s, &sharp, 5.0, 0.5, 32);
            s.set_frame(5).unwrap();
            let blurred = linear(&s.render(&req).unwrap());
            let m = s.last_motion().expect("blurred");
            s.set_shutter(Some(0.0));
            let still = linear(&s.render(&req).unwrap());
            s.set_shutter(None);
            let (e, e0) = (rms(&blurred, &t), rms(&still, &t));
            eprintln!("{name} {mode}: rms to truth {e:.4}, unblurred {e0:.4}, {m:?}");
            assert!(e < e0 * most, "{name} {mode}: {e} vs unblurred {e0}");
        }
    }
}

#[test]
fn few_samples_still_cover_the_whole_shutter() {
    // 4 samples: 16 or more poses, interleaved between neighbouring pixels; the mean stays right.
    let Some(mut s) = session() else { return };
    load(&mut s, BOX);
    s.set_frame(5).unwrap();
    let few = linear(&s.render(&raw_pt(4)).unwrap());
    let m = s.last_motion().unwrap();
    assert!(m.poses >= 16 && m.poses % 4 == 0, "{m:?}");
    let many = linear(&s.render(&raw_pt(256)).unwrap());
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let (a, b) = (mean(&few), mean(&many));
    assert!((a / b - 1.0).abs() < 0.01, "mean {a} vs {b}");
    // 8 x 8 block means agree: no pixel is missed or counted twice
    let blocks = |v: &[f64]| -> Vec<f64> {
        let mut o = vec![0.0; (W / 8 * (H / 8)) as usize];
        for y in 0..H / 8 * 8 {
            for x in 0..W {
                o[(y / 8 * (W / 8) + x / 8) as usize] += v[((y * W + x) * 3) as usize] / 64.0;
            }
        }
        o
    };
    let e = rms(&blocks(&few), &blocks(&many));
    assert!(e < 0.012, "{e}");
}

#[test]
fn still_things_and_closed_shutters_change_nothing() {
    let Some(mut s) = session() else { return };
    load(&mut s, "");
    for req in [RenderRequest::pt(W, H, 8), RenderRequest::fast_final(W, H, 4)] {
        s.set_frame(5).unwrap();
        s.reset_history();
        let a = s.render(&req).unwrap();
        assert!(s.last_motion().is_none(), "nothing moves");
        s.set_shutter(Some(0.0));
        s.reset_history();
        assert_eq!(a.rgba, s.render(&req).unwrap().rgba);
        s.set_shutter(None);
    }
    // After a blurred frame a sharp one shows the frame's own pose, without a new set_frame.
    load(&mut s, BOX);
    let req = RenderRequest::pt(W, H, 8);
    s.set_shutter(Some(0.0));
    s.set_frame(5).unwrap();
    let sharp = s.render(&req).unwrap();
    s.set_shutter(None);
    s.render(&req).unwrap();
    assert!(s.last_motion().is_some());
    s.set_shutter(Some(0.0));
    assert_eq!(sharp.rgba, s.render(&req).unwrap().rgba);
    // The one-sample preview stays sharp.
    s.set_shutter(None);
    s.render(&RenderRequest::fast(W, H)).unwrap();
    assert!(s.last_motion().is_none());
}

#[test]
fn a_cut_on_a_held_key_does_not_smear() {
    let Some(mut s) = session() else { return };
    load(&mut s, "clip cut\ntrack cut C.pos step 0:-1.5,-4.2,1.5 5:1.5,-4.2,1.5");
    s.set_frame(5).unwrap();
    let a = s.render(&RenderRequest::pt(W, H, 8)).unwrap();
    assert!(s.last_motion().is_none());
    s.set_shutter(Some(0.0));
    assert_eq!(a.rgba, s.render(&RenderRequest::pt(W, H, 8)).unwrap().rgba);
}

/// Two shots of one scene: every frame is seen by the camera of its shot, nothing of the other one is in it (blur,
/// history), and a camera asked for by name wins.
#[test]
fn each_shot_has_its_own_camera() {
    let Some(mut s) = session() else { return };
    let film = scene(&format!(
        "{BOX}\ntrack move D.pos linear 0:3,-3,1.5 10:3.4,-3,1.5\ncam D pos=3,-3,1.5 rot=75,0,45 lens=35\n\
         shot one frames=0..4 cam=C\nshot two frames=5..10 cam=D"
    ));
    let only = |name: &str| {
        let mut f = film.clone();
        assert!(f.look_through(name));
        f
    };
    for (mode, req) in [("pt", RenderRequest::pt(W, H, 8)), ("fast", RenderRequest::fast_final(W, H, 8)), ("preview", RenderRequest::fast(W, H))] {
        // frames 4 and 5 (the cut is between them) and 7
        let mut shoot = |f: &kiln_ir::Scene, frames: &[i64]| -> Vec<Vec<u8>> {
            s.load(f, &mut Assets::new(".")).unwrap();
            frames.iter().map(|k| { s.set_frame(*k).unwrap(); s.render(&req).unwrap().rgba }).collect()
        };
        let all = shoot(&film, &[4, 5, 7]);
        let (c, d) = (shoot(&only("C"), &[4]), shoot(&only("D"), &[5, 7]));
        assert_ne!(all[0], all[1], "{mode}");
        assert!(all[0] == c[0], "{mode}: frame 4 is not C's");
        assert!(all[1] == d[0], "{mode}: frame 5 is not D's alone");
        assert!(all[2] == d[1], "{mode}: frame 7 is not D's");
        // a film that starts with another camera than the first of the scene
        let mut late = film.clone();
        late.timeline.shots.remove(0);
        late.timeline.shots[0].start = 0;
        assert!(shoot(&late, &[5])[0] == all[1], "{mode}: the first camera instead of the shot's");
    }
}

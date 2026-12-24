//! Motion blur against the ground truth: the mean of many sharp frames across the shutter. Needs a GPU (skips without
//! one unless `KILN_REQUIRE_GPU=1`). Run it on an otherwise idle GPU.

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
            assert!(
                m.poses as f32 >= m.motion_px.min(16.0) && m.motion_px > 4.0,
                "{m:?}"
            );
            s.set_shutter(Some(0.0));
            let still = linear(&s.render(&req).unwrap());
            s.set_shutter(None);
            let (e, e0) = (rms(&blurred, &t), rms(&still, &t));
            eprintln!("{name} {mode}: rms to truth {e:.4}, unblurred {e0:.4}, {m:?}");
            assert!(e < limit && e < e0 * 0.35, "{name} {mode}: {e} vs unblurred {e0}");
        }
    }
}

/// A standing plate of 9 rows, skinned to two joints (the second takes over towards the top), as a `.glb`.
fn plate() -> Vec<u8> {
    use serde_json::json;
    let (rows, mut bin) = (9u16, Vec::<u8>::new());
    let mut views = vec![];
    let mut add = |bytes: Vec<u8>| {
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
        bin.extend(bytes);
    };
    let f32s = |v: Vec<f32>| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    let up = |r: u16| f32::from(r) / f32::from(rows - 1);
    add(f32s((0..rows).flat_map(|r| [-0.25, 1.4 * up(r), 0.0, 0.25, 1.4 * up(r), 0.0]).collect()));
    add(f32s((0..rows * 2).flat_map(|_| [0.0, 0.0, 1.0]).collect()));
    add((0..rows * 2).flat_map(|_| [0u8, 1, 0, 0]).collect());
    add(f32s((0..rows * 2).flat_map(|v| [1.0 - up(v / 2), up(v / 2), 0.0, 0.0]).collect()));
    add((0..rows - 1).flat_map(|r| [0, 1, 3, 0, 3, 2].map(|i| 2 * r + i)).flat_map(u16::to_le_bytes).collect());
    let n = rows * 2;
    let mut j = serde_json::to_vec(&json!({
        "asset": {"version": "2.0"}, "buffers": [{"byteLength": bin.len()}], "bufferViews": views,
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": n, "type": "VEC3", "min": [-0.25, 0.0, 0.0], "max": [0.25, 1.4, 0.0]},
            {"bufferView": 1, "componentType": 5126, "count": n, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5121, "count": n, "type": "VEC4"},
            {"bufferView": 3, "componentType": 5126, "count": n, "type": "VEC4"},
            {"bufferView": 4, "componentType": 5123, "count": (rows - 1) * 6, "type": "SCALAR"}],
        "meshes": [{"name": "Plate", "primitives": [{"indices": 4,
            "attributes": {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3}}]}],
        "nodes": [{"mesh": 0, "name": "Plate"}], "scenes": [{"nodes": [0]}], "scene": 0
    }))
    .unwrap();
    j.resize(j.len().next_multiple_of(4), b' ');
    bin.resize(bin.len().next_multiple_of(4), 0);
    let mut out = b"glTF".to_vec();
    for v in [2, (28 + j.len() + bin.len()) as u32, j.len() as u32] {
        out.extend(v.to_le_bytes());
    }
    out.extend(b"JSON".iter().chain(&j).copied().chain((bin.len() as u32).to_le_bytes()));
    out.extend(b"BIN\0".iter().chain(&bin));
    out
}

/// A furred plate with two bones; `name`d channel moves by `track`.
fn furred(file: &str, name: &str, track: &str) -> String {
    format!(
        "kiln 1\nscene mb\ntimeline fps=30 frames=0..10\nrender res={W}x{H} view=Standard shutter=0.5\n\
         world color=0.7,0.7,0.7 strength=1\nmat ground base=0.8,0.8,0.8 rough=0.9\nmat hide base=0.05,0.03,0.02 rough=0.6\n\
         mat fur base=0.06,0.04,0.03 rough=0.4\nmesh floor plane size=12\nobj Floor mesh=floor mat=ground\n\
         mesh plate from \"{file}#Plate\"\nobj Rig pos=0,0,0.3\nobj Hips parent=Rig\nobj Tip parent=Hips\n\
         skin Rig root=Hips joints=Hips,Tip\nobj Plate mesh=plate mat=hide skin=Rig parent=Rig\n\
         strands Plate count=20000 length=0.12 width=0.003 mat=fur\nlight Sun sun strength=2 rot=40,0,30\n\
         cam C pos=0,-4.2,1.5 rot=84,0,0\nclip m\ntrack m {name} linear {track}\n"
    )
}

/// A picture does not show which ones were drawn before it.
#[test]
fn the_pictures_of_one_job_are_like_single_ones() {
    let Some(mut s) = session() else { return };
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("plate_job.glb"), plate()).unwrap();
    let scene =
        kiln_lang::parse(&furred("plate_job.glb", "Tip.rot", "0:0,-70,0 10:0,70,0")).unwrap();
    let req = RenderRequest::pt(W, H, 8);
    // two pictures with an open shutter, one without, and the first again
    let jobs = [(4, None), (5, None), (5, Some(0.0)), (4, None)];
    let one = |s: &mut Session, (frame, shutter): (i64, Option<f64>)| {
        s.set_shutter(shutter);
        s.set_frame(frame).unwrap();
        s.render(&req).unwrap().rgba
    };
    s.load(&scene, &mut Assets::new(dir)).unwrap();
    let job = jobs.map(|j| one(&mut s, j));
    for (j, (picture, at)) in job.iter().zip(jobs).enumerate() {
        s.load(&scene, &mut Assets::new(dir)).unwrap();
        let single = one(&mut s, at);
        // a tree that was bent and one that was built for the pose may name another of two ribbons at one place
        let other = picture
            .as_chunks::<4>()
            .0
            .iter()
            .zip(single.as_chunks::<4>().0)
            .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 3))
            .count();
        eprintln!("picture {j}: {other} pixels differ from the single one");
        assert!(
            other < (W * H / 500) as usize,
            "picture {j}: {other} pixels"
        );
    }
    assert!(job[0] != job[1] && job[1] != job[2], "nothing moves");
}

/// Fur on a skinned body: ribbons are made from the skinned mesh in every pose, and blur with it. A plate of dark fur in
/// front of a light sky and floor: one bone carries it 12 px through the shutter, or another bends its top.
///
/// Only pixels that the blur changes count: those where the sharp picture is more than 0.05 off the mean of 31 sharp
/// frames. The errors are taken against a second mean, of 47 frames, so that the noise which picked a pixel does not
/// count for it. The limit is 40 % of the sharp picture's own error there: a renderer that does not blur the fur stands
/// at 100 %, 2.5 times the limit.
fn fur_blurs_with_its_body(mode: &str, way: &str, req: &RenderRequest, sharp: &RenderRequest) {
    let Some(mut s) = session() else { return };
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(dir).unwrap();
    let (name, track, px, least) = match way {
        "carry" => ("Hips.pos", "0:-2,0,0 10:2,0,0", 10.0, 1000),
        _ => ("Tip.rot", "0:0,-70,0 10:0,70,0", 8.0, 300),
    };
    let file = format!("plate_{mode}_{way}.glb");
    std::fs::write(dir.join(&file), plate()).unwrap();
    let t = furred(&file, name, track);
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(dir)).unwrap();
    let (picks, truth) = (truth(&mut s, sharp, 5.0, 0.5, 31), truth(&mut s, sharp, 5.0, 0.5, 47));
    s.set_frame(5).unwrap();
    let blurred = linear(&s.render(req).unwrap());
    let m = s.last_motion().expect("blurred");
    s.set_shutter(Some(0.0));
    let still = linear(&s.render(req).unwrap());
    let on: Vec<usize> =
        (0..picks.len()).filter(|i| (0..3).any(|k| (still[i / 3 * 3 + k] - picks[i / 3 * 3 + k]).abs() > 0.05)).collect();
    let part = |v: &[f64]| on.iter().map(|i| v[*i]).collect::<Vec<_>>();
    let (e, e0) = (rms(&part(&blurred), &part(&truth)), rms(&part(&still), &part(&truth)));
    eprintln!("fur {mode} {way}: {} pixels, rms to truth {e:.4}, unblurred {e0:.4}, {:.3} of it, {m:?}", on.len() / 3, e / e0);
    assert!(m.motion_px > px && on.len() > 3 * least && e0 > 0.1, "the plate does not move: {m:?} {} {e0}", on.len());
    assert!(e < e0 * 0.4, "fur {mode} {way}: {e} vs unblurred {e0}");
}

#[test]
fn fur_blurs_with_its_body_in_pt() {
    fur_blurs_with_its_body("pt", "carry", &raw_pt(256), &raw_pt(16));
    fur_blurs_with_its_body("pt", "bend", &raw_pt(256), &raw_pt(16));
}

/// The sharp frames need many samples here. Much of the noise of a `fast` picture is the same in every frame (a plate of
/// fur that stands still: 0.020 off with 4 samples, about 0.015 of it every time), so it stays in a mean of 47 frames.
/// With 4 samples a frame the bend stood at 40 % for that reason alone, with 64 it is 22 %.
#[test]
fn fur_blurs_with_its_body_in_fast() {
    for way in ["carry", "bend"] {
        fur_blurs_with_its_body("fast", way, &RenderRequest::fast_final(W, H, 32), &RenderRequest::fast_final(W, H, 64));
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

/// The path tracer takes a moment for every pixel of the longest smear; what it cannot measure gets the usual 16.
#[test]
fn moments_follow_the_longest_smear() {
    let Some(mut s) = session() else { return };
    let draw = |s: &mut Session, extra: &str| {
        load(s, extra);
        s.set_frame(5).unwrap();
        let f = linear(&s.render(&raw_pt(256)).unwrap());
        (f, s.last_motion().expect("it moves"))
    };
    let slow =
        |way: f32| format!("clip move\ntrack move Box.pos linear 0:-{way},0,0.3 10:{way},0,0.3");
    // a crawl: one moment, the middle of the shutter
    let (f, m) = draw(&mut s, &slow(0.05));
    assert!(m.motion_px < 0.5 && m.poses == 1, "{m:?}");
    s.set_shutter(Some(0.0));
    let e = rms(&f, &linear(&s.render(&raw_pt(256)).unwrap()));
    s.set_shutter(None);
    eprintln!("crawl {m:?}, rms to the sharp picture {e:.4}");
    assert!(e < 0.01, "{e}");
    // three pixels or so
    let (f, m) = draw(&mut s, &slow(0.6));
    assert!(
        m.motion_px > 1.5 && m.motion_px < 5.0 && m.poses == m.motion_px.ceil() as u32,
        "{m:?}"
    );
    let mean = truth(&mut s, &raw_pt(32), 5.0, 0.5, 31);
    s.set_shutter(Some(0.0));
    let sharp = linear(&s.render(&raw_pt(256)).unwrap());
    s.set_shutter(None);
    let (e, e0) = (rms(&f, &mean), rms(&sharp, &mean));
    eprintln!("slow {m:?}, rms to truth {e:.4}, unblurred {e0:.4}");
    assert!(e < 0.4 * e0, "{e} {e0}");
    // beside the picture, where only a shadow could tell; and a sun that moves
    let (_, m) = draw(
        &mut s,
        "obj Far mesh=box pos=9,0,1 mat=red\nclip move\ntrack move Far.pos linear 0:9,0,1 10:9,3,1",
    );
    eprintln!("beside {m:?}");
    assert!(m.motion_px < 0.5 && m.poses > 2, "{m:?}");
    let (_, m) = draw(
        &mut s,
        "clip move\ntrack move Sun.rot linear 0:40,0,30 10:40,0,40",
    );
    eprintln!("sun {m:?}");
    assert!(m.poses == 16, "{m:?}");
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

/// On Apple silicon the scene is gone before the denoiser starts, and nothing of the picture may miss it.
#[test]
fn the_last_picture_is_like_any_other_and_unloads_its_scene() {
    let Some(mut s) = session() else { return };
    let req = RenderRequest::pt(W, H, 8);
    let mut draw = |last: bool| {
        load(&mut s, BOX);
        s.set_frame(5).unwrap();
        let f = if last { s.render_last(&req) } else { s.render(&req) }.unwrap();
        (f.rgba, s.render(&req).is_err())
    };
    let (any, last) = (draw(false), draw(true));
    assert!(any.0 == last.0, "another picture");
    assert_eq!((any.1, last.1), (false, true), "the scene is unloaded after the last picture only");
    assert!(draw(false).0 == any.0, "the scene after it");
    assert!(s.last_motion().is_some_and(|m| m.poses > 1), "the shutter was open");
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

//! A scene strip shows the picture its scene shows when it is rendered alone, bit for bit: the reference goes through
//! the same compositor as an `image` strip. GPU.
use kiln_mcp::backend::{NativeMode, RenderBackend};
use kiln_mcp::gpu::{EditScenes, GpuRender};
use kiln_mcp::route::{native, Ask};
use kiln_seq::{Options, SceneRender, Still};
use std::path::{Path, PathBuf};

const SIZE: [u32; 2] = [320, 180];

fn required() -> bool {
    let r = std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1");
    if !r {
        kiln_skip::skip("set KILN_REQUIRE_GPU=1, alone on the graphics card");
    }
    r
}

fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("kiln-seq-scenes").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const STAGE: &str = "mat grey base=0.6,0.6,0.6 rough=0.8\nmat red base=0.8,0.05,0.05 rough=0.4\n\
    mesh slab cube size=1 mat=grey\nmesh box cube size=1 mat=red\nobj Floor mesh=slab pos=0,0,-0.05 scale=6,6,0.1\n\
    cam Cam lens=35 pos=0,-4,1.2 rot=80,0,0\nlight Key area power=300 size=1 pos=-1,-1,3\n";

/// The scenes, each with something that moves and an open shutter.
fn scene(what: &str) -> String {
    let body = match what {
        "slide" => "obj Box mesh=box pos=0,0,0.5 scale=0.5,0.5,0.5\nclip go\ntrack go Box.pos linear 0:-2,0,0.5 24:2,0,0.5\n",
        "rig" => {
            "obj Rig\nbone Rig.a head=0,0,0 tail=0,0,0.8\nbone Rig.b head=0,0,0.8 tail=0,0,1.6 parent=a connect\n\
             pose Rig.b frame=0 rot=0,0,0\npose Rig.b frame=24 rot=90,0,40\n\
             obj Hand mesh=box parent=Rig bone=b pos=0,0,0 scale=0.4,0.4,0.4\n"
        }
        "fall" => {
            "obj Ball mesh=box pos=0,0,1.6 rot=20,30,0 scale=0.4,0.4,0.4\nbody Ball active bounce=0.4\nbody Floor passive\n"
        }
        "verts" => {
            "code Make {\n  obj(Sea, mesh=grid(3, 24, 24), mat=red, pos=[0, 0, 0.4])\n}\n\
             code Wave verts on=Sea {\n  pos.z += 0.3*sin(pos.x*3 + time*9)\n}\n"
        }
        _ => unreachable!(),
    };
    format!("kiln 1\nscene main\ntimeline fps=24 frames=0..24\nrender mode=pt spp=8 res=320x180 shutter=0.5\n{STAGE}{body}")
}

/// `frames` of a one-strip edit.
fn edit(d: &Path, strip: &str, frames: &[i32], opts: &Options, scenes: &mut dyn SceneRender) -> Vec<Still> {
    let doc = kiln_lang::seq::parse_doc(&format!("kiln 1\nseq fps=24 res=320x180\nstrip a {strip}\n")).unwrap();
    kiln_seq::stills(&doc, d, frames, opts, scenes).expect("stills")
}

/// The scene file rendered alone, `frames` one after the other (fast keeps history between them), seen through the
/// compositor.
fn alone(d: &Path, file: &str, frames: &[i32], ask: &Ask) -> Vec<Still> {
    let s = kiln_lang::parse(&std::fs::read_to_string(d.join(file)).unwrap()).unwrap();
    let mut g = GpuRender::new().unwrap();
    g.sync(&s, d).unwrap();
    let show = |f: &i32| {
        let img = g.frame(*f, &native(&s, ask, SIZE)).unwrap();
        let png = format!("{file}_{f}.png");
        std::fs::write(d.join(&png), g.png(&img)).unwrap();
        edit(d, &format!("image={png} frames=0..0"), &[0], &Options::default(), &mut kiln_seq::NoScenes).remove(0)
    };
    frames.iter().map(show).collect()
}

/// Mean and largest difference.
fn diff(a: &Still, b: &Still) -> (f64, u8) {
    assert_eq!(a.rgb.len(), b.rgb.len());
    let d = a.rgb.iter().zip(&b.rgb).map(|(x, y)| x.abs_diff(*y));
    (d.clone().map(f64::from).sum::<f64>() / a.rgb.len() as f64, d.max().unwrap_or(0))
}

fn same_as_alone(what: &str) {
    if !required() {
        return;
    }
    let d = dir(what);
    std::fs::write(d.join("s.kiln"), scene(what)).unwrap();
    for mode in [None, Some(NativeMode::Fast)] {
        let ask = Ask { mode, ..Default::default() };
        let opts = Options {
            mode: mode.map(|_| kiln_ir::Mode::Fast),
            ..Default::default()
        };
        let mut scenes = EditScenes::default();
        let e = edit(&d, "scene=s.kiln frames=0..24", &[7, 8, 9], &opts, &mut scenes);
        let label = scenes.label();
        let want = if mode.is_none() { "pt spp=8; denoise " } else { "fast spp=32" };
        assert!(label.starts_with(want), "{label}");
        for (i, a) in alone(&d, "s.kiln", &[7, 8, 9], &ask).iter().enumerate() {
            assert_eq!(diff(&e[i], a), (0.0, 0), "{what} {label}, picture {i}: the strip is not the scene");
        }
        let (moved, _) = diff(&e[0], &e[1]);
        assert!(moved > 0.1, "{what} {label}: nothing moves ({moved})");
    }
}

#[test]
fn a_moving_scene_is_the_same_in_the_edit() {
    same_as_alone("slide");
}

#[test]
fn a_rig_is_the_same_in_the_edit() {
    same_as_alone("rig");
}

#[test]
fn physics_is_the_same_in_the_edit() {
    same_as_alone("fall");
}

#[test]
fn verts_code_is_the_same_in_the_edit() {
    same_as_alone("verts");
}

/// At half speed every second picture lies between two frames of the scene. It is rendered there, with half the blur:
/// the frame of the same scene written at 48 fps, not a mix of its neighbours.
#[test]
fn slow_motion_renders_the_time_between() {
    if !required() {
        return;
    }
    let d = dir("slow");
    std::fs::write(d.join("s.kiln"), scene("slide")).unwrap();
    let fine = scene("slide").replace("fps=24 frames=0..24", "fps=48 frames=0..48").replace("24:2,0", "48:2,0");
    std::fs::write(d.join("fine.kiln"), fine).unwrap();
    for mode in [None, Some(NativeMode::Fast)] {
        let ask = Ask { mode, ..Default::default() };
        let opts = Options {
            mode: mode.map(|_| kiln_ir::Mode::Fast),
            ..Default::default()
        };
        let slow = edit(&d, "scene=s.kiln frames=0..48 speed=0.5", &[16, 17, 18], &opts, &mut EditScenes::default());
        let (mean, max) = diff(&slow[1], &alone(&d, "fine.kiln", &[16, 17], &ask)[1]);
        let (step, _) = diff(&slow[1], &slow[0]);
        println!("between two frames: {mean:.4} (max {max}) from the 48 fps scene, {step:.3} from the frame before");
        assert!(mean < 0.02 && step > 20.0 * mean, "{mode:?}: {mean} {max}, step {step}");
    }
}

/// Two scenes and one of them twice: each strip keeps its own mode, and coming back to a scene changes nothing.
#[test]
fn every_scene_keeps_its_mode() {
    if !required() {
        return;
    }
    let d = dir("mix");
    std::fs::write(d.join("a.kiln"), scene("slide")).unwrap();
    std::fs::write(d.join("b.kiln"), scene("rig").replace("mode=pt spp=8", "mode=fast")).unwrap();
    let t = "kiln 1\nseq fps=24 res=320x180\nstrip a scene=a.kiln frames=0..9\nstrip b scene=b.kiln frames=10..19 trim=5\n\
             strip c scene=a.kiln frames=20..29 trim=5\n";
    let doc = kiln_lang::seq::parse_doc(t).unwrap();
    let mut scenes = EditScenes::default();
    let st = kiln_seq::stills(&doc, &d, &[8, 13, 23], &Options::default(), &mut scenes).unwrap();
    assert!(scenes.label().starts_with("pt spp=8; denoise ") && scenes.label().ends_with(", fast spp=32"));
    assert_eq!(st[0].rgb, st[2].rgb, "the same scene frame before and after another scene");
    let b = alone(&d, "b.kiln", &[8], &Ask::default()).remove(0);
    assert_eq!(diff(&st[1], &b), (0.0, 0));
    // a quick look renders everything fast with one sample
    let mut scenes = EditScenes::default();
    let o = Options { draft: true, ..Default::default() };
    kiln_seq::stills(&doc, &d, &[8, 13], &o, &mut scenes).unwrap();
    assert_eq!(scenes.label(), "fast spp=1");
}

/// The estimate knows the pt shots before the first of them, and holds at the end. The renderer frees every scene after
/// its last picture, which must not disturb the others.
#[test]
fn the_estimate_counts_the_shots_to_come() {
    if !required() {
        return;
    }
    let d = dir("cost");
    std::fs::write(d.join("a.kiln"), scene("slide").replace("mode=pt spp=8", "mode=fast")).unwrap();
    std::fs::write(d.join("b.kiln"), scene("verts").replace("spp=8", "spp=64")).unwrap();
    let t = "kiln 1\nseq fps=24 res=320x180\nstrip a scene=a.kiln frames=0..11\nstrip b scene=b.kiln frames=12..23\n\
             strip c scene=a.kiln frames=24..29 trim=12\n";
    let doc = kiln_lang::seq::parse_doc(t).unwrap();
    let told = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let log = told.clone();
    let mut scenes = EditScenes::telling(Box::new(move |c| {
        log.borrow_mut().push(*c);
        Ok(())
    }));
    let o = Options { grab: vec![16, 26], ..Default::default() };
    let r = kiln_seq::render(&doc, &d, &d.join("o.mp4"), &o, &mut scenes).unwrap();
    assert!(r.summary().contains("scene strips fast spp=32, pt spp=64; denoise "), "{}", r.summary());
    let told = told.borrow();
    assert_eq!((told.len(), told[29].done), (30, 30));
    println!("told {:?} at first, {:?} at the end", told[1], told[29]);
    assert!(told.iter().all(|c| c.fast.is_some_and(|f| f > 0.0)));
    assert!(told[1].secs > 0.3 * told[29].secs, "{:?} {:?}", told[1], told[29]);
    // the picture is the one in a film of the scene alone. (A still bakes only the frames around it, and `verts` positions
    // are stored against the first one baked: that rounds differently, up to 2 of 255 in a few pixels.)
    let b = kiln_lang::parse(&std::fs::read_to_string(d.join("b.kiln")).unwrap()).unwrap();
    let mut g = GpuRender::new().unwrap();
    g.sync(&b, &d).unwrap();
    let req = native(&b, &Ask::default(), SIZE);
    let png = d.join("b4.png");
    let mut keep = |f: i32, img: &kiln_oracle::Image| {
        if f == 4 {
            std::fs::write(&png, kiln_mcp::backend::png_bytes(img)).unwrap();
        }
        Ok(())
    };
    let all: Vec<i32> = (0..12).collect();
    g.video(&all, 24.0, &|_| req, &d.join("b.mp4"), &mut keep, &mut |_| Ok(false)).unwrap();
    let film = edit(&d, "image=b4.png frames=0..0", &[0], &Options::default(), &mut kiln_seq::NoScenes);
    assert_eq!(diff(&r.stills[0], &film[0]), (0.0, 0));
}

/// What an edit takes of its scenes is known before one of them is loaded: which moments, how long the shutter is open.
#[test]
fn the_pictures_an_edit_takes() {
    let d = dir("shown");
    std::fs::write(d.join("s.kiln"), scene("slide")).unwrap();
    let t = "kiln 1\nscene main\ntimeline fps=24 frames=5..30\nrender shutter=0.2\ncam Cam\ncam Close\nseq fps=24 res=320x180\n\
             strip a scene=main cam=Close frames=1..4\nstrip b scene=s.kiln frames=5..8 speed=0.5\nstrip c color=#ffffff frames=9..9\n\
             strip d scene=main cam=Close frames=10..11 trim=12 speed=2\nstrip e scene=main frames=12..12\n";
    let doc = kiln_lang::seq::parse_doc(t).unwrap();
    let shown = |[a, z]: [i32; 2]| kiln_seq::sources::shown(&doc.seq, doc.scene.as_ref(), &d, a..=z).unwrap();
    let all = shown([1, 12]);
    let who: Vec<_> = all.iter().map(|s| (s.file.clone(), s.cam.as_deref())).collect();
    assert_eq!(who, [(None, Some("Close")), (Some(d.join("s.kiln")), None), (None, None)]);
    let near = |a: &[[f64; 2]], b: &[[f64; 2]]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (0..2).all(|i| (a[i] - b[i]).abs() < 1e-6));
    let close = [[5.0, 0.2], [6.0, 0.2], [7.0, 0.2], [8.0, 0.2], [17.0, 0.4], [19.0, 0.4]];
    assert!(near(&all[0].pictures, &close), "{:?}", all[0].pictures);
    assert!(near(&all[1].pictures, &[[0.0, 0.25], [0.5, 0.25], [1.0, 0.25], [1.5, 0.25]]), "{:?}", all[1].pictures);
    assert!(near(&all[2].pictures, &[[5.0, 0.2]]), "{:?}", all[2].pictures);
    // some frames of the edit
    let some = shown([6, 9]);
    assert_eq!(some.iter().map(|s| s.pictures.len()).collect::<Vec<_>>(), [0, 3, 0]);
}

/// The pictures of a film as the file shows them, 8 bit grey, and the seconds of its sound.
fn watch(d: &Path, file: &str) -> (Vec<Vec<u8>>, f64) {
    let run = |tool: &str, args: &[&str]| {
        let o = std::process::Command::new(tool).current_dir(d).args(args).output().unwrap();
        assert!(o.status.success(), "{tool}: {}", String::from_utf8_lossy(&o.stderr));
        o.stdout
    };
    let grey = ["-v", "error", "-i", file, "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "gray", "-"];
    let raw = run("ffmpeg", &grey);
    let sound = ["-v", "error", "-i", file, "-vn", "-ac", "1", "-ar", "8000", "-f", "s16le", "-"];
    let secs = run("ffmpeg", &sound).len() as f64 / 16000.0;
    (raw.chunks((SIZE[0] * SIZE[1]) as usize).map(<[u8]>::to_vec).collect(), secs)
}

/// A pt scene without samples of its own is tested before the edit shows it, for all its strips at once, and once for all edits.
#[test]
fn a_scene_is_tested_before_its_first_picture() {
    if !required() {
        return;
    }
    let d = dir("tuned");
    // light from all sides, nothing that shines and a slow box: far fewer samples than 64 show all of it
    let calm = "kiln 1\nscene main\ntimeline fps=24 frames=0..24\nrender mode=pt res=640x360 shutter=0.5\n\
        world color=0.6,0.6,0.6 strength=1\nmat grey base=0.6,0.6,0.6 rough=1\nmat clay base=0.7,0.6,0.5 rough=1\n\
        mesh slab cube size=1 mat=grey\nmesh box cube size=1 mat=clay\nobj Floor mesh=slab pos=0,0,-0.05 scale=40,40,0.1\n\
        obj Box mesh=box pos=0,0,0.5 scale=0.5,0.5,0.5\ncam Cam lens=35 pos=0,-4,1.2 rot=80,0,0\n\
        clip go\ntrack go Box.pos linear 0:-0.5,0,0.5 24:0.5,0,0.5\n";
    std::fs::write(d.join("s.kiln"), calm).unwrap();
    std::fs::write(d.join("t.kiln"), scene("rig").replace("spp=8 res=320x180", "res=640x360 spp=24 tune=auto")).unwrap();
    // the second strip shows its part three times as fast: the shutter is open for more of the scene
    let t = "kiln 1\nseq fps=24 res=640x360\nstrip a scene=s.kiln frames=0..11\nstrip b scene=s.kiln frames=12..15 trim=12 speed=3\n\
             strip c scene=t.kiln frames=16..27\n";
    std::fs::write(d.join("e.kiln"), t).unwrap();
    let draw = |out: &str| {
        let told = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let log = told.clone();
        let mut scenes = EditScenes::telling(Box::new(move |c| {
            log.borrow_mut().push(c.done);
            Ok(())
        }));
        let r = kiln_seq::render_file(&d.join("e.kiln"), &d.join(out), &Options::default(), &mut scenes).unwrap();
        assert_eq!(*told.borrow(), (1..=28).collect::<Vec<_>>());
        (r.scenes, scenes.said())
    };
    let (label, said) = draw("a.mp4");
    println!("{label}{said}");
    assert!(label.starts_with("pt spp=") && label.contains(" by tune; denoise ") && label.contains(", pt spp=24; denoise "), "{label}");
    let lines: Vec<&str> = said.lines().collect();
    assert!(lines[1].starts_with("tuned: ") && lines[1].ends_with("; inspect what=tune"), "{said}");
    assert!(lines.last().unwrap().starts_with("t.kiln: not tuned: spp=24 is written in the scene"), "{said}");
    let book = std::fs::read_to_string(d.join("s.tune")).unwrap();
    assert!(book.contains("\nfilm frames=0..21 640x360 24fps ") && book.contains("\ntune A frames=0..21 spp=") && book.contains("| check f"), "{book}");
    assert!(!d.join("t.tune").exists() && !d.join("e.tune").exists());
    // nothing new to find out: the notebook stays as it is
    let again = draw("b.mp4");
    assert_eq!((again.0, std::fs::read_to_string(d.join("s.tune")).unwrap()), (label, book));
}

/// A film that is stopped twice and asked for again is the film rendered in one go: every picture once, in order, with
/// its sound.
#[test]
fn a_stopped_film_goes_on() {
    if !required() {
        return;
    }
    let d = dir("goon");
    std::fs::write(d.join("s.kiln"), scene("slide")).unwrap();
    let tone = ["-v", "error", "-f", "lavfi", "-i", "sine=440:duration=2", "tone.wav"];
    assert!(std::process::Command::new("ffmpeg").current_dir(&d).args(tone).status().unwrap().success());
    let text = "kiln 1\nseq fps=24 res=320x180\nstrip a scene=s.kiln frames=0..24\nsound t file=tone.wav frames=0..24\n";
    let doc = kiln_lang::seq::parse_doc(text).unwrap();
    // pictures to hand back: one of a part that is there when the film goes on, one of the last part
    let opts = Options { grab: vec![2, 20], ..Default::default() };
    let mut scenes = EditScenes::default();
    let whole = kiln_seq::render(&doc, &d, &d.join("whole.mp4"), &opts, &mut scenes).unwrap();
    let out = d.join("film.mp4");
    // stopped after 5 and after 4 more, then to the end
    for (frames, kept) in [(5, 0), (4, 5), (99, 9)] {
        let parts = kiln_seq::kept(&doc, text, &d, &out, &opts, "again").unwrap().expect("a film with parts");
        assert_eq!(parts.done(), kept);
        let n = std::cell::Cell::new(0);
        let stop = || {
            n.set(n.get() + 1);
            n.get() >= frames
        };
        let keep = kiln_seq::Keep { parts, stop: &stop };
        let r = kiln_seq::render_kept(&doc, &d, &out, &opts, &mut scenes, Some(keep));
        match r {
            Err(e) => {
                assert_eq!((e.code, out.exists()), ("E_STOPPED", false), "{e}");
            }
            Ok(r) => {
                assert_eq!((r.kept, r.frames, frames), (9, 25, 99));
                assert_eq!(r.stills.iter().map(|s| s.frame).collect::<Vec<_>>(), [2, 20]);
                assert!(r.stills.iter().zip(&whole.stills).all(|(a, b)| diff(a, b) == (0.0, 0)));
            }
        }
    }
    assert!(!kiln_io::film::folder(&out).exists(), "the parts are gone");
    let ((a, sa), (b, sb)) = (watch(&d, "whole.mp4"), watch(&d, "film.mp4"));
    assert_eq!((a.len(), b.len()), (25, 25));
    assert!((sa - sb).abs() < 0.05 && sb > 0.9, "sound: {sa} s and {sb} s");
    let far = |x: &[u8], y: &[u8]| x.iter().zip(y).map(|(x, y)| f64::from(x.abs_diff(*y))).sum::<f64>() / x.len() as f64;
    for i in 0..25 {
        let same = far(&a[i], &b[i]);
        let next = far(&a[i], &b[if i < 24 { i + 1 } else { 23 }]);
        assert!(same < 1.0 && same < next, "picture {i}: {same:.2} away from its own, {next:.2} from the next");
    }
}

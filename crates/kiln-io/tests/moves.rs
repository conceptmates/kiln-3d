//! Camera moves as keys.
use kiln_io::glb::Assets;
use kiln_ir::math;
use kiln_ir::{Prop, Scene, Track};

const BASE: &str = "kiln 1\nscene s\ntimeline fps=30 frames=0..60\nmesh cube cube size=1\nobj Box mesh=cube pos=0,0,0.5\nobj Car mesh=cube pos=0,0,0.5\nclip drive\ntrack drive Car.pos linear 0:0,0,0.5 60:6,0,0.5\n";

fn keys(cam: &str) -> Vec<Track> {
    let s: Scene = kiln_lang::parse(&format!("{BASE}{cam}\n")).unwrap_or_else(|e| panic!("{cam}: {e:?}"));
    kiln_io::moves::of_scene(&s, &mut Assets::new(".")).unwrap()
}
fn val(t: &[Track], p: Prop, f: f32) -> Vec<f64> {
    let t = t.iter().find(|t| t.prop == p).unwrap_or_else(|| panic!("no {p:?}"));
    kiln_io::extras::sample(t, f).into_iter().map(f64::from).collect()
}
fn pos(t: &[Track], f: f32) -> [f64; 3] {
    val(t, Prop::Pos, f).try_into().unwrap()
}
fn axis(t: &[Track], f: f32, a: [f64; 3]) -> [f64; 3] {
    let m = math::quat_to_mat3(val(t, Prop::Quat, f).try_into().unwrap());
    std::array::from_fn(|i| (0..3).map(|k| m[i][k] * a[k]).sum())
}
fn fwd(t: &[Track], f: f32) -> [f64; 3] {
    axis(t, f, [0.0, 0.0, -1.0])
}
fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}
#[track_caller]
fn near(a: [f64; 3], b: [f64; 3], e: f64) {
    assert!(dist(a, b) < e, "{a:?} is not {b:?}");
}
fn aim(from: [f64; 3], to: [f64; 3]) -> [f64; 3] {
    let d = dist(from, to);
    std::array::from_fn(|i| (to[i] - from[i]) / d)
}
const MID: [f64; 3] = [0.0, 0.0, 0.5];
const CAM: &str = "cam C lens=50 pos=0,-4,0.5 rot=90,0,0\n";

#[test]
fn orbit_keeps_its_distance_and_its_aim() {
    let t = keys(&format!("{CAM}move C orbit of=Box by=90"));
    for f in 0..=60 {
        let p = pos(&t, f as f32);
        assert!((dist(p, MID) - 4.0).abs() < 1e-5);
        near(fwd(&t, f as f32), aim(p, MID), 1e-5);
    }
    near(pos(&t, 0.0), [0.0, -4.0, 0.5], 1e-6);
    near(pos(&t, 60.0), [4.0, 0.0, 0.5], 1e-5);
    // rising, it still looks at the box
    let t = keys(&format!("{CAM}move C orbit of=Box by=-90 rise=2"));
    near(pos(&t, 60.0), [-4.0, 0.0, 2.5], 1e-5);
    near(fwd(&t, 60.0), aim([-4.0, 0.0, 2.5], MID), 1e-5);
}

#[test]
fn moves_along_the_axes() {
    let end = |m: &str| pos(&keys(&format!("{CAM}move C {m}")), 60.0);
    near(end("dolly by=1"), [0.0, -3.0, 0.5], 1e-6);
    near(end("truck by=1"), [1.0, -4.0, 0.5], 1e-6);
    near(end("crane by=1"), [0.0, -4.0, 1.5], 1e-6);
    near(end("push of=Box by=0.5"), [0.0, -2.0, 0.5], 1e-6);
    near(end("pull of=Box by=1"), [0.0, -8.0, 0.5], 1e-6);
    let t = keys(&format!("{CAM}move C crane by=3 of=Box"));
    near(fwd(&t, 60.0), aim([0.0, -4.0, 3.5], MID), 1e-5);
    // only within its frames, and it stays where it got
    let t = keys(&format!("{CAM}move C truck by=1 frames=20..40"));
    near(pos(&t, 20.0), [0.0, -4.0, 0.5], 1e-6);
    near(pos(&t, 30.0), [0.5, -4.0, 0.5], 1e-6);
    near(pos(&t, 60.0), [1.0, -4.0, 0.5], 1e-6);
}

#[test]
fn turns() {
    let t = keys(&format!("{CAM}move C pan by=90"));
    near(fwd(&t, 60.0), [-1.0, 0.0, 0.0], 1e-5);
    let t = keys(&format!("{CAM}move C tilt by=30"));
    near(fwd(&t, 60.0), [0.0, 0.75f64.sqrt(), 0.5], 1e-5);
    let t = keys("obj Door mesh=cube pos=8,-4,2\ncam C lens=50 pos=0,-4,0.5 rot=90,0,0\nmove C whip of=Door frames=30..36");
    near(fwd(&t, 30.0), [0.0, 1.0, 0.0], 1e-5);
    near(fwd(&t, 36.0), aim([0.0, -4.0, 0.5], [8.0, -4.0, 2.0]), 1e-5);
    near(fwd(&t, 60.0), fwd(&t, 36.0), 1e-9);
}

#[test]
fn dollyzoom_keeps_the_size() {
    let t = keys(&format!("{CAM}move C dollyzoom of=Box lens=24"));
    for f in [0.0, 13.0, 30.0, 60.0] {
        let size = val(&t, Prop::Lens, f)[0] / dist(pos(&t, f), MID);
        assert!((size - 12.5).abs() < 1e-4, "frame {f}: {size}");
    }
    assert!((val(&t, Prop::Lens, 60.0)[0] - 24.0).abs() < 1e-5);
}

#[test]
fn focus_goes_to_the_thing() {
    let t = keys("cam C lens=50 pos=0,-4,0.5 rot=90,0,0 fstop=2 focus=9\nmove C focus of=Box frames=10..30");
    assert!((val(&t, Prop::Focus, 10.0)[0] - 9.0).abs() < 1e-6);
    assert!((val(&t, Prop::Focus, 40.0)[0] - 4.0).abs() < 1e-6);
}

#[test]
fn follow_and_chase() {
    let t = keys(&format!("{CAM}move C follow of=Car"));
    near(pos(&t, 45.0), [4.5, -4.0, 0.5], 1e-5);
    // late: at an even speed a critically damped spring of lag L trails by L seconds of way
    let t = keys(&format!("{CAM}move C follow of=Car lag=0.3"));
    assert!((pos(&t, 60.0)[0] - (6.0 - 3.0 * 0.3)).abs() < 0.06, "{:?}", pos(&t, 60.0));
    let t = keys(&format!("{CAM}move C look of=Car"));
    near(fwd(&t, 60.0), aim([0.0, -4.0, 0.5], [6.0, 0.0, 0.5]), 1e-5);
    // chase turns with the car
    let t = keys("track drive Car.rot linear 0:0,0,0 30:0,0,90 60:0,0,90\ncam C lens=50 pos=0,-4,1.5 rot=80,0,0\nmove C chase of=Car lag=0.01");
    near(pos(&t, 60.0), [6.0 + 4.0, 0.0, 1.5], 1e-3);
    near(fwd(&t, 60.0), aim(pos(&t, 60.0), [6.0, 0.0, 0.5]), 1e-5);
}

#[test]
fn eyes_of_a_thing() {
    let t = keys("cam C pos=9,9,9\nmove C pov of=Car at=0,-0.6,0.2");
    near(pos(&t, 60.0), [6.0, -0.6, 0.7], 1e-6);
    near(fwd(&t, 60.0), [0.0, -1.0, 0.0], 1e-6);
    near(axis(&t, 60.0, [0.0, 1.0, 0.0]), [0.0, 0.0, 1.0], 1e-6);
}

#[test]
fn paths() {
    let line = "via=-4,-4,1/0,-5,1.5/4,-4,1/6,0,2";
    let t = keys(&format!("{CAM}move C path {line} ease=linear"));
    near(pos(&t, 0.0), [-4.0, -4.0, 1.0], 1e-6);
    near(pos(&t, 60.0), [6.0, 0.0, 2.0], 1e-5);
    let step: Vec<f64> = (0..60).map(|f| dist(pos(&t, f as f32), pos(&t, f as f32 + 1.0))).collect();
    let (lo, hi) = step.iter().fold((f64::MAX, 0.0f64), |a, v| (a.0.min(*v), a.1.max(*v)));
    assert!(hi / lo < 1.02, "even speed: {lo}..{hi}");
    let closest = (0..=600).map(|f| dist(pos(&t, f as f32 / 10.0), [0.0, -5.0, 1.5])).fold(f64::MAX, f64::min);
    assert!(closest < 0.02, "through its points: {closest}");
    // looks where it goes
    let d = aim(pos(&t, 20.0), pos(&t, 21.0));
    let f = fwd(&t, 20.0);
    assert!((0..3).map(|i| d[i] * f[i]).sum::<f64>() > 0.9);
    // a drone leans into its left turn: its right side goes up
    let t = keys(&format!("{CAM}move C drone {line} ease=linear"));
    let right = axis(&t, 35.0, [1.0, 0.0, 0.0]);
    assert!(right[2] > 0.02, "{right:?}");
    // points that are objects may move
    let t = keys(&format!("{CAM}move C path via=Box/Car ease=linear"));
    near(pos(&t, 60.0), [6.0, 0.0, 0.5], 1e-5);
}

#[test]
fn shakes_are_seeded_and_small() {
    let cam = |seed: u32, lens: u32| keys(&format!("cam C lens={lens} pos=0,-4,0.5 rot=90,0,0\nmove C handheld seed={seed}"));
    let (a, b, c) = (cam(3, 35), cam(3, 35), cam(4, 35));
    assert_eq!(a, b);
    assert_ne!(a, c);
    let off = |t: &[Track], lens: f64| (0..=60).map(|f| fwd(t, f as f32)[0] * lens / 36.0).map(f64::abs).fold(0.0, f64::max);
    let (wide, long) = (off(&a, 35.0), off(&cam(3, 200), 200.0));
    assert!(wide > 0.001 && wide < 0.02, "part of the width: {wide}");
    assert!((wide / long - 1.0).abs() < 0.05, "same in the picture: {wide} {long}");
    // hits die away
    let t = keys(&format!("{CAM}move C shake hits=20 decay=0.1"));
    let at = |f: f32| dist(pos(&t, f), [0.0, -4.0, 0.5]);
    let most = |a: i32, b: i32| (a..=b).map(|f| at(f as f32)).fold(0.0, f64::max);
    assert!(most(0, 19) < 1e-9 && most(20, 24) > 0.003 && most(45, 60) < 1e-4, "{} {} {}", most(0, 19), most(20, 24), most(45, 60));
    let t = keys(&format!("{CAM}move C shake bpm=120 decay=0.05"));
    let at = |f: f32| dist(pos(&t, f), [0.0, -4.0, 0.5]);
    assert!(at(15.0) > 10.0 * at(14.0) && at(30.0) > 10.0 * at(29.0));
}

#[test]
fn moves_combine_and_fit_parents() {
    let t = keys(&format!("{CAM}move C orbit of=Box by=90\nmove C handheld amount=0.5 seed=1"));
    let d = dist(pos(&t, 60.0), [4.0, 0.0, 0.5]);
    assert!(d > 1e-5 && d < 0.05, "{d}");
    // the keys of a camera on a carrier are in the carrier's axes
    let t = keys("obj Rail pos=1,0,0 rot=0,0,90\ncam C lens=50 parent=Rail pos=0,0,0 rot=90,0,0\nmove C crane by=2");
    near(pos(&t, 60.0), [0.0, 0.0, 2.0], 1e-6);
    let t = keys("obj Rail pos=1,0,0 rot=0,0,90\ncam C lens=50 parent=Rail pos=0,0,0 rot=90,0,0\nmove C truck by=2");
    near(pos(&t, 60.0), [2.0, 0.0, 0.0], 1e-6);
}

#[test]
fn the_text_round_trips_and_errors_help() {
    for m in [
        "orbit of=Box by=90 rise=1 frames=0..60",
        "path via=0,0,1/Box/3,4,5 lag=0.2 ahead=0.5",
        "shake hits=10,20.5 bpm=120 decay=0.1 seed=7 ease=linear",
        "dollyzoom of=Box lens=24",
    ] {
        let s = kiln_lang::parse(&format!("{BASE}{CAM}move C {m}\n")).unwrap();
        let out = kiln_lang::print(&s);
        assert!(out.contains(&format!("move C {m}")), "{out}");
        assert_eq!(kiln_lang::parse(&out).unwrap(), s);
    }
    let bad = |m: &str| format!("{:?}", kiln_lang::parse(&format!("{BASE}{CAM}move C {m}\n")).unwrap_err());
    assert!(bad("orbt of=Box").contains("did you mean orbit"), "{}", bad("orbt of=Box"));
    assert!(bad("orbit by=90").contains("needs of="), "{}", bad("orbit by=90"));
    assert!(bad("push of=Nobody").contains("Nobody"));
    let e = kiln_lang::parse(&format!("{BASE}move Box orbit of=Car\n")).unwrap_err();
    assert!(format!("{e:?}").contains("needs a camera"));
}

//! Moves of cameras and things as keys.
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
    // things take the same lines
    let s = kiln_lang::parse(&format!("{BASE}move Box orbit of=Car by=90\n")).unwrap();
    let out = kiln_lang::print(&s);
    assert!(out.contains("move Box orbit of=Car by=90"), "{out}");
    assert_eq!(kiln_lang::parse(&out).unwrap(), s);
}

/// The keys of one object among all that a scene's moves amount to.
fn of(name: &str, text: &str) -> Vec<Track> {
    let s: Scene = kiln_lang::parse(&format!("{BASE}{text}\n")).unwrap_or_else(|e| panic!("{text}: {e:?}"));
    let id = s.objects.iter().find(|o| o.name == name).unwrap().id;
    let raw = kiln_io::moves::of_scene(&s, &mut Assets::new(".")).unwrap();
    // everybody else reads the lowered scene: the same keys, in a clip, and no move lines left
    let low = kiln_io::phys::lowered(&s, &mut Assets::new(".")).unwrap();
    assert!(!low.has_moves());
    let own = |t: &&Track| t.target == id && matches!(t.prop, Prop::Pos | Prop::Quat | Prop::Rot);
    let raw: Vec<Track> = raw.into_iter().filter(|t| own(&t)).collect();
    let low: Vec<Track> = low.clips.iter().flat_map(|c| &c.tracks).filter(own).cloned().collect();
    assert_eq!(raw, low);
    raw
}

const WAY: &str = "via=0,0,0/4,-2,0/6,-8,1 frames=1..50";

/// A thing goes where a camera with ahead=0 goes, its front (-y) where the camera looks and its top where the camera's is.
#[test]
fn a_thing_travels_like_a_camera() {
    for line in [format!("path {WAY}"), format!("drone {WAY}"), format!("path {WAY}\nmove X bank"), format!("path {WAY}\nmove X spring")] {
        let say = |n: &str, ahead: &str| format!("move X {line}").replacen(WAY, &format!("{WAY}{ahead}"), 1).replace('X', n);
        let car = of("Box", &say("Box", ""));
        let cam = of("C", &format!("cam C pos=0,0,0.5 rot=90,0,180\n{}", say("C", " ahead=0")));
        for f in 1..=60 {
            let f = f as f32;
            near(pos(&car, f), pos(&cam, f), 1e-4);
            near(axis(&car, f, [0.0, -1.0, 0.0]), fwd(&cam, f), 1e-4);
            near(axis(&car, f, [0.0, 0.0, 1.0]), axis(&cam, f, [0.0, 1.0, 0.0]), 1e-4);
        }
    }
}

#[test]
fn a_lying_thing_stays_lying() {
    let t = of("Lie", "obj Lie mesh=cube pos=0,0,0 rot=90,0,40\nmove Lie path via=0,0,0/4,0,0/4,4,0 ease=linear");
    for f in 0..=60 {
        let long = axis(&t, f as f32, [0.0, 0.0, 1.0]);
        assert!(long[2].abs() < 1e-6, "frame {f}: {long:?}");
    }
    // its long side points along the way
    near(axis(&t, 60.0, [0.0, 0.0, 1.0]), [0.0, 1.0, 0.0], 0.02);
    // before the first frame of its way it stands as it was put
    let t = of("Lie", "obj Lie mesh=cube pos=7,0,0 rot=90,0,40\nmove Lie path via=0,0,0/4,0,0 frames=30..60");
    let was = math::quat_to_mat3(math::euler_to_quat([90f64.to_radians(), 0.0, 40f64.to_radians()]));
    near(axis(&t, 10.0, [0.0, 0.0, 1.0]), std::array::from_fn(|i| was[i][2]), 1e-6);
    near(pos(&t, 10.0), [7.0, 0.0, 0.0], 1e-6);
}

#[test]
fn things_and_cameras_follow_each_other() {
    // written before what it follows, under a turned parent, and a camera behind both
    let text = "obj Yard pos=1,0,0 rot=0,0,90\nobj Cart mesh=cube parent=Yard pos=0,0,0\nmove Cart follow of=Box\nmove Box path via=0,0,0/6,0,0 ease=linear\ncam C pos=0,-4,0.5 rot=90,0,0\nmove C follow of=Cart";
    let cart = of("Cart", text);
    // six metres along x are minus six along y in the yard
    near(pos(&cart, 60.0), [0.0, -6.0, 0.0], 1e-5);
    near(pos(&of("C", text), 60.0), [6.0, -4.0, 0.5], 1e-5);
    // physics comes after: a box pushed by a thing on a path does not stay
    let s = kiln_lang::parse(&format!("{BASE}obj Ball mesh=cube pos=3,0,0.5\nbody Ball\nobj Floor mesh=cube pos=0,0,-0.5 scale=40,40,1\nbody Floor passive\nbody Box animated\nmove Box path via=0,0,0.5/5,0,0.5 ease=linear\n")).unwrap();
    let low = kiln_io::phys::lowered(&s, &mut Assets::new(".")).unwrap();
    let id = s.objects.iter().find(|o| o.name == "Ball").unwrap().id;
    let t: Vec<Track> = low.clips.iter().flat_map(|c| &c.tracks).filter(|t| t.target == id).cloned().collect();
    assert!(pos(&t, 60.0)[0] > 4.0, "{:?}", pos(&t, 60.0));
}

#[test]
fn moves_of_things_that_cannot_be() {
    let bad = |m: &str| {
        let e = kiln_lang::parse(&format!("{BASE}cam C pos=0,-4,1\n{m}\n")).unwrap_err();
        assert_eq!(e.len(), 1, "{m}: {e:?}");
        e[0].to_string()
    };
    assert!(bad("move Car zoom lens=85").contains("Car has no lens"));
    assert!(bad("move Car focus of=Box").contains("Car has no lens"));
    assert!(bad("body Box\nmove Car follow of=Box").contains("physics moves Box"));
    assert!(bad("body Box soft\nmove Car follow of=Box").contains("physics moves Box"));
    assert!(bad("body Box\nmove Box path via=0,0,0/1,0,0").contains("animated"));
    assert!(bad("move C dolly by=1\nmove Car follow of=C").contains("C is a camera that travels"));
    assert!(bad("move Car follow of=Box\nobj Kid parent=Car\nmove Box look of=Kid\nmove C dolly by=1").contains("waits for its own move") );
    // own keys under a path do nothing, and that is said
    let s = kiln_lang::parse(&format!("{BASE}move Car path via=0,0,0/1,0,0\n")).unwrap();
    let n = kiln_ir::keys::idle(&s);
    assert!(n.len() == 1 && n[0].contains("Car: its pos keys do nothing"), "{n:?}");
}

/// The scene with its water, physics and moves as plain keys, and all tracks of one of its things.
fn baked(rest: &str) -> Scene {
    let t = format!("kiln 1\nscene s\ntimeline fps=30 frames=0..60\nmesh cube cube size=1\n{rest}");
    let s = kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}"));
    kiln_io::phys::lowered(&s, &mut Assets::new(".")).unwrap().into_owned()
}
fn tracks_of(s: &Scene, name: &str) -> Vec<Track> {
    let id = s.objects.iter().find(|o| o.name == name).unwrap().id;
    s.clips.iter().flat_map(|c| &c.tracks).filter(|t| t.target == id).cloned().collect()
}

#[test]
fn a_camera_looks_at_what_the_wave_carries() {
    let s = baked("obj Board mesh=cube\nwater Sea wind=6\nwave Sea height=5 dir=0 peel=-6\nfloat Board on=Sea ahead=9 up=0.4 turn=20\ncam C pos=30,-30,6\nmove C look of=Board\n");
    let (cam, board) = (tracks_of(&s, "C"), tracks_of(&s, "Board"));
    assert!(dist(pos(&board, 0.0), pos(&board, 60.0)) > 15.0);
    for f in [0.0, 20.0, 40.0, 60.0] {
        near(fwd(&cam, f), aim([30.0, -30.0, 6.0], pos(&board, f)), 0.02);
    }
}

#[test]
fn a_ball_lands_on_a_boat() {
    let drop = |boat: &str| {
        let s = baked(&format!("mesh ball ico r=0.2\nobj Boat mesh=cube scale=3,3,0.4\nobj Ball mesh=ball pos=0,0,1.5\nbody Ball active\nwater Sea wind=3\n{boat}cam C pos=30,-30,6\n"));
        pos(&tracks_of(&s, "Ball"), 60.0)[2]
    };
    let (on, off) = (drop("body Boat animated\nfloat Boat on=Sea size=4\n"), drop(""));
    assert!(on > 0.1 && on < 1.5, "on the boat: {on}");
    assert!(off < -5.0, "nothing holds it: {off}");
}

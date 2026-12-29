//! Figures that can stand: knees that bend, a standing foot that is sharp, and checks that see one that slides.
use kiln_ir::{math, Scene};
use kiln_mcp::{rigcheck, riglower};
use kiln_oracle::Anim;
use std::collections::HashMap;
use std::path::Path;

/// `text` with a biped `Hero` as the template gives it.
fn hero(text: &str, more: &[String]) -> Scene {
    let mut s = kiln_lang::parse(&format!("kiln 1\nscene s\ntimeline fps=24 frames=0..48\nobj Hero\n{text}\n")).unwrap_or_else(|e| panic!("{e:?}"));
    let t = kiln_parts::rigs::find_rig("biped_rig").unwrap();
    let at: HashMap<String, [f32; 3]> = t.landmarks(false).into_iter().map(|(n, p)| (n.to_string(), p)).collect();
    let bones = kiln_parts::rigs::fit(t, &at, false).unwrap();
    let lines = kiln_parts::rigs::rig_lines("Hero", t, &bones);
    let o = s.objects.iter_mut().find(|o| o.name == "Hero").unwrap();
    o.rig = lines.lines().map(String::from).chain(more.iter().cloned()).collect();
    s
}
fn anim(s: &Scene) -> Anim {
    Anim::load(s, &mut kiln_io::glb::Assets::new("."))
}
fn checks(s: &Scene) -> String {
    rigcheck::lines(s, &anim(s), Path::new("."), &mut Default::default())
}

#[test]
fn an_ankle_reaches_its_target() {
    let ik = "ik shin_L target=Goal chain=2".to_string();
    // how far the ankle is off, and how far the knee is in front of the line from hip to ankle
    let leg = |goal: &str, more: &[String]| {
        let s = hero(&format!("obj Goal pos={goal}"), &[std::slice::from_ref(&ik), more].concat());
        let (posed, warn) = riglower::pose_all(&s, &s.world_matrices(), 0.0);
        assert!(warn.is_empty(), "{warn:?}");
        let p = posed.values().next().unwrap();
        let (knee, ankle) = p.bone_world(p.rig.arm.find("shin_L").unwrap());
        let g: Vec<f32> = goal.split(',').map(|v| v.parse().unwrap()).collect();
        let off = (0..3).map(|i| (ankle[i] - g[i]).powi(2)).sum::<f32>().sqrt();
        (off, (0.88 - knee[2]) / (0.88 - ankle[2]) * ankle[1] - knee[1], checks(&s))
    };
    let near = leg("0.11,0,0.25", &[]);
    assert!(near.0 < 1e-3 && near.1 > 0.02 && !near.2.contains(": ik "), "{near:?}");
    // Blender's solver, and so this one, gives up on the way to a target far to the side; that is told, and a pose line helps
    let far = "0.11,-0.35,0.2";
    let stuck = leg(far, &[]);
    assert!(stuck.0 > 0.01 && stuck.2.contains("! Hero.shin_L: ik stops on the way"), "{stuck:?}");
    let all: Vec<_> = [-40, -25, 25, 40].iter().map(|a| leg(far, &[format!("pose thigh_L rot={a},0,0")])).collect();
    assert!(all.iter().any(|l| l.0 < 1e-3 && l.1 > 0.02 && !l.2.contains(": ik ")), "{all:?}");
    // a leg fitted dead straight is told too
    let mut s = hero("obj Goal pos=0.11,0,0.25", std::slice::from_ref(&ik));
    s.objects.iter_mut().for_each(|o| o.rig.iter_mut().for_each(|l| *l = l.replace("-0.03,0.46", "0,0.46")));
    assert!(checks(&s).contains("! Hero.shin_L: ik cannot bend a limb that is straight at rest"), "{}", checks(&s));
    // out of reach is no fault of the solver
    assert!(!leg("0.11,-2,0.2", &[]).2.contains(": ik "));
}

/// A figure walks on while the shutter is open; its foot is keyed against that, so it stands.
#[test]
fn what_a_bone_holds_stays_put_while_the_shutter_is_open() {
    let mut s = kiln_lang::parse(
        "kiln 1\nscene s\ntimeline fps=24 frames=0..20\nmesh m cube size=0.1\nobj Rig scale=2,2,2 rot=0,0,30\nbone Rig.foot head=0,0,0 tail=0.1,0,0\n\
         pose Rig.foot frame=0 loc=0,0,0\npose Rig.foot frame=20 loc=0,-0.4,0\nobj Shoe mesh=m parent=Rig bone=foot pos=0,0,0.02\nobj Lace mesh=m parent=Shoe pos=0,0,0.1\n\
         light Rim area power=9 only=Rig\nclip walk\ntrack walk Rig.pos linear 0:0,0,0 20:0.6,0.3,0\n",
    )
    .unwrap();
    let a = anim(&s);
    s.world.fog_over = vec![s.objects[0].id];
    let id = |n: &str| s.objects.iter().find(|o| o.name == n).unwrap().id;
    let mut low = riglower::lowered(&s, Path::new("."), &a, 10.0, &mut Default::default()).0.into_owned();
    let (rig, was) = (a.pose(&low, 10.25)[&id("Rig")], a.pose(&low, 10.0));
    riglower::still(&mut low, &s, &a, 10.0);
    let far = |a: &math::Mat4, b: &math::Mat4| a.iter().flatten().zip(b.iter().flatten()).map(|(x, y)| (x - y).abs()).fold(0.0, f64::max);
    let b = Anim::load(&low, &mut kiln_io::glb::Assets::new("."));
    for f in [9.75, 10.0, 10.25] {
        for n in ["Shoe", "Lace"] {
            assert!(far(&b.pose(&low, f)[&id(n)], &was[&id(n)]) < 1e-4, "{n} at {f}");
        }
    }
    // off the figure, still its own for a lamp and for haze
    assert_eq!(s.lit_only()[0].1, [id("Shoe"), id("Lace")]);
    assert_eq!(low.lit_only(), s.lit_only());
    assert_eq!(low.below(&low.world.fog_over), s.below(&s.world.fog_over));
    // the figure itself goes on, for what follows it
    assert!(far(&b.pose(&low, 10.25)[&id("Rig")], &rig) < 1e-9);
}

/// A rider goes with the board while the shutter is open, and stands where the sea has put the board.
#[test]
fn a_rider_goes_with_the_board() {
    let s = kiln_lang::parse(
        "kiln 1\nscene s\ntimeline fps=24 frames=0..20\nmesh m cube size=0.1\nobj Board mesh=m\nobj Rig parent=Board pos=0,0,0.1\n\
         bone Rig.hand head=0,0,0 tail=0,0,1\nobj Cup mesh=m parent=Rig bone=hand pos=0,0,0.1\nwater Sea\nwave Sea height=5 peel=-6\n\
         float Board on=Sea ahead=9 up=0.4\nclip c\ntrack c Rig.pos linear 0:0,0,0.1 20:0,0,0.5\n",
    )
    .unwrap();
    let on = kiln_io::water::afloat(&s);
    let a = anim(&on);
    let id = |n: &str| s.objects.iter().find(|o| o.name == n).unwrap().id;
    let mut low = riglower::lowered(&on, Path::new("."), &a, 10.0, &mut Default::default()).0.into_owned();
    riglower::still(&mut low, &on, &a, 10.0);
    let low = kiln_io::water::lowered(&low).0;
    let b = Anim::load(&low, &mut kiln_io::glb::Assets::new("."));
    let place = |f: f32, n: &str| { let m = b.pose(&low, f)[&id(n)]; [m[0][3], m[1][3], m[2][3]] };
    let far = |a: [f64; 3], b: [f64; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt();
    // 0.3 up to the figure, 1 up its bone, 0.1 to the side
    for f in [9.75, 10.0, 10.25] {
        assert!((far(place(f, "Cup"), place(f, "Board")) - (1.3f64.powi(2) + 0.01).sqrt()).abs() < 2e-3, "{f}");
    }
    assert!(far(place(9.75, "Cup"), place(10.25, "Cup")) > 0.1);
}

#[test]
fn a_sliding_foot_is_told_and_a_standing_one_is_not() {
    // legs on a sine, as keys are written by hand
    let mut keys = vec![];
    for (leg, side) in [("L", 1.0f32), ("R", -1.0)] {
        for f in (0..=48).step_by(3) {
            let a = side * (f as f32 / 24.0 * std::f32::consts::TAU).sin();
            keys.push(format!("pose thigh_{leg} frame={f} rot={:.2},0,0", 25.0 * a));
            keys.push(format!("pose shin_{leg} frame={f} rot={:.2},0,0", -20.0 * (1.0 - a)));
        }
    }
    let walk = "clip w\ntrack w Hero.pos linear 0:0,0,0 48:0,-2.6,0";
    let t = checks(&hero(walk, &keys));
    assert!(t.contains("! Hero: the carrying foot slides"), "{t}");
    assert!(!t.contains("planted feet stay put"), "{t}");
    // each foot stands while the other swings
    let good = "kiln 1\nscene s\ntimeline fps=24 frames=0..20\nobj Rig\nbone Rig.foot_L head=0,0.1,0 tail=0.1,0.1,0\nbone Rig.foot_R head=0,-0.1,0 tail=0.1,-0.1,0\n\
        pose Rig.foot_L frame=0 loc=0,0,0\npose Rig.foot_L frame=10 loc=0,-0.4,0\npose Rig.foot_L frame=15 loc=0,0,0.1\npose Rig.foot_L frame=20 loc=0,0.4,0\n\
        pose Rig.foot_R frame=0 loc=0,0,0\npose Rig.foot_R frame=5 loc=0,0.2,0.1\npose Rig.foot_R frame=10 loc=0,0.4,0\npose Rig.foot_R frame=20 loc=0,0,0\n\
        clip walk\ntrack walk Rig.pos linear 0:0,0,0 20:0.8,0,0\n";
    let t = checks(&kiln_lang::parse(good).unwrap());
    assert!(t.contains("planted feet stay put") && !t.contains("carrying"), "{t}");
}

/// Read lines are kept between frames; an edit is seen.
#[test]
fn a_changed_pose_is_seen() {
    let at = |rot: u32| {
        let s = hero("", &[format!("pose thigh_L frame=0 rot={rot},0,0")]);
        let (posed, _) = riglower::pose_all(&s, &s.world_matrices(), 0.0);
        let p = posed.values().next().unwrap();
        p.bone_world(p.rig.arm.find("shin_L").unwrap()).1
    };
    let (a, b) = (at(0), at(40));
    assert_eq!(at(0), a);
    assert!((a[1] - b[1]).abs() > 0.3, "{a:?} {b:?}");
}

/// A board on a wave is where the wave takes it, for all who ask: checks, lamps, `aim=`.
#[test]
fn a_board_goes_with_its_wave() {
    let s = kiln_lang::parse(
        "kiln 1\nscene s\ntimeline fps=24 frames=0..12\nmesh m cube size=0.5\nobj Board mesh=m\nobj Rider mesh=m pos=0,0,1 parent=Board\n\
         water Sea wind=5\nwave Sea height=5 peel=-6\nfloat Board on=Sea ahead=9 up=0.4\n",
    )
    .unwrap();
    let id = |n: &str| s.objects.iter().find(|o| o.name == n).unwrap().id;
    let at = |s: &Scene| {
        let m = anim(s).pose(s, 10.0)[&id("Board")];
        [m[0][3], m[1][3], m[2][3]]
    };
    let low = kiln_mcp::geolower::lowered(&s, Path::new(".")).0;
    let far = |p: [f64; 3]| p.iter().map(|x| x * x).sum::<f64>().sqrt();
    assert!(far(at(&s)) == 0.0 && far(at(&low)) > 3.0, "{:?} {:?}", at(&s), at(&low));
    // the rider goes with it
    let (sea, by) = s.floats_on(id("Rider")).unwrap();
    assert!(sea.name == "Sea" && by == id("Board") && s.floats_on(sea.id).is_none());
}

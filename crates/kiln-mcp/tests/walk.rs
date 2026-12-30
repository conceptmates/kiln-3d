//! `move Hero walk|run|idle`: feet that stand where they land, at every speed and size, and what is told about it.
use kiln_ir::{math, Scene};
use kiln_mcp::{rigcheck, riglower};
use kiln_oracle::Anim;
use std::collections::HashMap;
use std::path::Path;

type P = [f64; 3];

/// `text` with a biped `Hero` as the template gives it, `obj` more on its line.
fn hero(obj: &str, text: &str, last: i32) -> Result<Scene, String> {
    figure("biped_rig", obj, text, last)
}
fn figure(rig: &str, obj: &str, text: &str, last: i32) -> Result<Scene, String> {
    let t = kiln_parts::rigs::find_rig(rig).unwrap();
    let at: HashMap<String, [f32; 3]> = t.landmarks(false).into_iter().map(|(n, p)| (n.to_string(), p)).collect();
    let bones = kiln_parts::rigs::rig_lines("Hero", t, &kiln_parts::rigs::fit(t, &at, false).unwrap()).replace("bone ", "bone Hero.");
    kiln_lang::parse(&format!("kiln 1\nscene s\ntimeline fps=24 frames=0..{last}\nobj Hero {obj}\n{bones}\n{text}\n"))
        .map_err(|e| e.iter().map(|e| format!("{e}\n")).collect())
}

/// The figure as it is drawn: its bones' heads and tails at any frame.
struct Drawn {
    s: Scene,
    anim: Anim,
    told: String,
}
fn drawn(s: &Scene) -> Drawn {
    kiln_io::code::lowered(s, &mut kiln_io::glb::Assets::new(".")).unwrap_or_else(|e| panic!("{e:?}"));
    let (low, told) = kiln_io::code::walked(s, &mut kiln_io::glb::Assets::new("."));
    let low = low.into_owned();
    let anim = Anim::load(&low, &mut kiln_io::glb::Assets::new("."));
    Drawn { s: low, anim, told: told.join("\n") }
}
fn far(a: P, b: P) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}
impl Drawn {
    fn bones(&self, frame: f64) -> HashMap<String, (P, P, kiln_rig::bmath::M4)> {
        let worlds = self.anim.pose(&self.s, frame as f32);
        let (posed, warn) = riglower::pose_all(&self.s, &worlds, frame as f32);
        assert!(warn.is_empty(), "{warn:?}");
        let p = posed.into_values().next().unwrap();
        let ends = |i: usize| {
            let (h, t) = p.bone_world(i);
            (h.map(f64::from), t.map(f64::from), p.pose.pose_mat[i])
        };
        p.rig.arm.bones.iter().enumerate().map(|(i, b)| (b.def.name.clone(), ends(i))).collect()
    }
    fn place(&self, frame: f64) -> P {
        let m = self.anim.pose(&self.s, frame as f32)[&self.s.objects.iter().find(|o| o.name == "Hero").unwrap().id];
        math::mat4_decompose(&m).0
    }
    /// Longest slide of a toe while it is on the ground (as high as at rest), the part of the time it is, and the times.
    fn slide(&self, last: i32, ground: f64, k: f64) -> (f64, f64, usize) {
        self.slides(&["foot_L", "foot_R"], 0.04, last, ground, k)
    }
    /// The same for the tips of the bones `feet`, `high` above the ground at rest.
    fn slides(&self, feet: &[&str], high: f64, last: i32, ground: f64, k: f64) -> (f64, f64, usize) {
        let all: Vec<_> = (0..=last).map(|f| self.bones(f64::from(f))).collect();
        let (mut most, mut down, mut times) = (0.0f64, 0, 0);
        for foot in feet {
            let mut at: Option<P> = None;
            for b in &all {
                let toe = b[*foot].1;
                if (toe[2] - ground - high * k).abs() > 5e-4 * k {
                    at = None;
                    continue;
                }
                down += 1;
                times += usize::from(at.is_none());
                most = most.max(far(toe, *at.get_or_insert(toe)));
            }
        }
        (most, f64::from(down) / f64::from(feet.len() as i32 * (last + 1)), times)
    }
}

#[test]
fn a_foot_that_stands_does_not_move() {
    for k in [0.3f64, 1.0, 3.0] {
        for v in [0.3, 0.8, 1.32, 2.2, 3.2, 4.0] {
            let v = v * k.sqrt();
            let last = (120.0 * k.sqrt()) as i32;
            let run = if v > 2.0 * k.sqrt() { "run" } else { "walk" };
            let d = drawn(&hero(&format!("scale={k},{k},{k} pos=1,2,0 rot=0,0,20"), &format!("move Hero {run} speed={v}"), last).unwrap());
            let (slid, down, times) = d.slide(last, 0.0, k);
            assert!(slid < 1e-3 * k.max(1.0), "x{k} {v} m/s: a standing toe moves {slid} m\n{}", d.told);
            assert!(down > 0.3 && times >= 4, "x{k} {v} m/s: down {down} of the time, {times} times\n{}", d.told);
            // it goes straight ahead, to its front
            let (a, b) = (d.place(0.0), d.place(f64::from(last)));
            let yaw = 20f64.to_radians();
            let way = far(a, b);
            assert!(far([(b[0] - a[0]) / way, (b[1] - a[1]) / way, 0.0], [yaw.sin(), -yaw.cos(), 0.0]) < 1e-3, "{a:?} {b:?}");
            assert!(way > 0.6 * v * f64::from(last) / 24.0, "{way} m\n{}", d.told);
        }
    }
}

#[test]
fn it_walks_round_a_bend_and_ends_standing() {
    let d = drawn(&hero("", "move Hero walk via=0,-2,0/2,-4,0/5,-4,0", 200).unwrap());
    let (slid, _, times) = d.slide(200, 0.0, 1.0);
    assert!(slid < 1e-3 && times >= 10, "{slid} {times}");
    // between frames too, where keys are only joined by lines
    let toe = |f: f64| d.bones(f)["foot_L"].1;
    let half = (0..200).map(f64::from).filter(|f| [0.0, 1.0].iter().all(|u| (toe(f + u)[2] - 0.04).abs() < 5e-4));
    let half: Vec<P> = half.map(|f| [0, 1, 2].map(|i| (toe(f + 0.5)[i] - toe(f)[i]).abs())).collect();
    let most = |i: usize| half.iter().map(|d| d[i]).fold(0.0, f64::max);
    assert!(half.len() > 50 && most(0).max(most(1)) < 1e-3 && most(2) < 3e-3, "{:?}", [most(0), most(1), most(2)]);
    // at the last point, both feet flat below the hips, facing along the way
    let (p, b) = (d.place(200.0), d.bones(200.0));
    assert!(far(p, [5.0, -4.0, 0.0]) < 1e-3, "{p:?}");
    for (foot, side) in [("foot_L", 0.11), ("foot_R", -0.11)] {
        let (ankle, toe, _) = b[foot];
        assert!(far(ankle, [5.0, -4.0 + side, 0.05]) < 0.02, "{foot} {ankle:?}");
        assert!((toe[2] - 0.04).abs() < 1e-3 && toe[0] > ankle[0] + 0.1, "{foot} {toe:?}");
    }
    let line = d.told.lines().next().unwrap();
    assert!(line.starts_with("Hero walk: 7.") && line.contains(" m f0..") && line.contains(" 1.3 m/s, 12") && line.contains("; stands from f"), "{}", d.told);
    assert!(!d.told.contains('!'), "{}", d.told);
}

/// A film that begins in the middle of a walk shows the same walk: neither faster nor from its start.
#[test]
fn a_later_start_of_the_film_changes_nothing() {
    let whole = hero("", "move Hero walk frames=0..96 by=3\nmove Hero run frames=96..140 by=5", 150).unwrap();
    let mut late = whole.clone();
    late.timeline.start = 48;
    let (a, b) = (drawn(&whole), drawn(&late));
    for f in [48.0, 60.0, 90.0, 110.0, 150.0] {
        let (p, q) = (a.place(f), b.place(f));
        assert!(far(p, q) < 2e-3, "f{f}: {p:?} {q:?}");
        let (x, y) = (a.bones(f), b.bones(f));
        for foot in ["foot_L", "foot_R", "forearm_L"] {
            assert!(far(x[foot].0, y[foot].0) < 0.01, "f{f} {foot}: {:?} {:?}", x[foot].0, y[foot].0);
        }
    }
    let slow = |d: &Drawn| d.told.lines().next().unwrap().split(" m/s").next().unwrap().rsplit(' ').next().unwrap().to_string();
    assert_eq!(slow(&a), slow(&b), "{}\n{}", a.told, b.told);
}

/// The checks that find a sliding foot by hand-made keys see none here, no limb goes through the body, and nothing jumps.
#[test]
fn the_rig_checks_are_content() {
    for text in ["move Hero walk by=5", "move Hero run by=9", "move Hero idle", "move Hero walk by=3\nmove Hero run by=6"] {
        let s = hero("", text, 120).unwrap();
        let anim = Anim::load(&s, &mut kiln_io::glb::Assets::new("."));
        let t = rigcheck::lines(&s, &anim, Path::new("."), &mut Default::default());
        assert!(t.contains("planted feet stay put") && !t.contains('!'), "{text}: {t}");
        let d = drawn(&s);
        let all: Vec<_> = (0..=120).map(|f| d.bones(f64::from(f))).collect();
        let most = all.windows(2).enumerate().flat_map(|(f, w)| {
            w[0].iter().map(move |(n, a)| {
                let c = &w[1][n].2;
                let tr: f32 = (0..3).flat_map(|i| (0..3).map(move |j| (i, j))).map(|(i, j)| a.2[i][j] * c[i][j]).sum();
                (((tr - 1.0) * 0.5).clamp(-1.0, 1.0).acos().to_degrees(), n.clone(), f)
            })
        });
        let most = most.max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        assert!(most.0 < 60.0, "{text}: {most:?}");
        // knees and elbows bend one way only
        for (f, b) in all.iter().enumerate() {
            for side in ["L", "R"] {
                let [hip, knee, ankle] = [b[&format!("thigh_{side}")].0, b[&format!("shin_{side}")].0, b[&format!("shin_{side}")].1];
                let u = (hip[2] - knee[2]) / (hip[2] - ankle[2]).max(1e-6);
                assert!(knee[1] < hip[1] + u * (ankle[1] - hip[1]) + 1e-3, "{text} f{f} {side}: the knee bends back");
                assert!(b[&format!("forearm_{side}")].1[1] < b[&format!("forearm_{side}")].0[1] + 0.12, "{text} f{f} {side}: the elbow bends back");
            }
        }
    }
}

#[test]
fn lines_that_touch_do_not_stop_between() {
    let d = drawn(&hero("", "move Hero walk via=0,-3,0\nmove Hero run via=0,-9,0", 160).unwrap());
    let v = |f: i32| far(d.place(f64::from(f)), d.place(f64::from(f + 1))) * 24.0;
    let n: Vec<i32> = d.told.lines().map(|l| l.split("..").nth(1).unwrap().split(',').next().unwrap().parse().unwrap()).collect();
    let (between, end) = (n[0], n[1]);
    assert!((20..end - 20).all(|f| v(f) > 1.2) && v(between - 14) < 1.4 && v(between + 14) > 3.0, "{} {:?}", d.told, (0..end).map(v).collect::<Vec<_>>());
    assert!(far(d.place(f64::from(end + 1)), [0.0, -9.0, 0.0]) < 1e-3, "{}", d.told);
    assert!(d.slide(160, 0.0, 1.0).0 < 1e-3);
    // with a pause between it stands, then walks on; frames give the speed
    let d = drawn(&hero("", "move Hero walk via=0,-2,0 frames=0..48\nmove Hero walk via=0,-4,0 frames=80..128", 160).unwrap());
    let v = |f: i32| far(d.place(f64::from(f)), d.place(f64::from(f + 1))) * 24.0;
    assert!((49..79).all(|f| v(f) < 1e-6) && far(d.place(60.0), [0.0, -2.0, 0.0]) < 1e-3 && far(d.place(130.0), [0.0, -4.0, 0.0]) < 1e-3, "{}", d.told);
    assert!(d.slide(160, 0.0, 1.0).0 < 1e-3);
}

/// Something else takes it along: keys of its own, or a path line before.
#[test]
fn feet_follow_a_way_that_is_there() {
    for text in ["clip c\ntrack c Hero.pos linear 0:0,0,0 72:0,-4,0\nmove Hero walk", "move Hero path via=0,0,0/0,-4,0 frames=0..72\nmove Hero walk"] {
        let d = drawn(&hero("", text, 96).unwrap_or_else(|e| panic!("{e}")));
        let (slid, _, times) = d.slide(96, 0.0, 1.0);
        assert!(slid < 1e-3 && times >= 6, "{text}: {slid} {times}\n{}", d.told);
        assert!(far(d.place(96.0), [0.0, -4.0, 0.0]) < 1e-3 && d.place(36.0)[1] < -1.5, "{text}: {:?}", d.place(36.0));
        assert!(d.told.starts_with("Hero walk: 4.0 m f"), "{}", d.told);
    }
}

#[test]
fn its_own_bone_keys_win_while_they_last() {
    let walk = "move Hero walk by=5";
    let own = "pose Hero.head frame=40 rot=0,60,0\npose Hero.head frame=60 rot=0,60,0\npose Hero.upper_arm_L rot=70,0,0\npose Hero.pelvis scale=1.1,1.1,1.1";
    let (a, b) = (drawn(&hero("", walk, 96).unwrap()), drawn(&hero("", &format!("{walk}\n{own}"), 96).unwrap()));
    let lines = |d: &Drawn, bone: &str| -> Vec<String> {
        d.s.objects[0].rig.iter().filter(|l| l.starts_with(&format!("pose {bone} "))).cloned().collect()
    };
    let (ha, hb) = (lines(&a, "head"), lines(&b, "head"));
    assert_eq!((ha.len(), hb.len()), (97, 97));
    assert!(ha[..34] == hb[..34] && ha[66..] == hb[66..] && ha[45] != hb[45]);
    assert!(hb[40..=60].iter().all(|l| l.ends_with(hb[50].split_once(" quat").unwrap().1)), "{:?}", &hb[40..=60]);
    // one line without a frame holds all the time; no bone has two kinds of turn, or Blender drops them
    assert_eq!(lines(&b, "upper_arm_L").len(), 1);
    assert!(lines(&b, "pelvis").iter().all(|l| l.ends_with(" scale=1.1,1.1,1.1")));
    assert!(b.s.objects[0].rig.iter().filter(|l| l.starts_with("pose ")).all(|l| l.contains(" frame=") && l.contains(" quat=") && !l.contains(" rot=")));
    // the same text gives the same keys
    assert_eq!(b.s.objects[0].rig, drawn(&hero("", &format!("{walk}\n{own}"), 96).unwrap()).s.objects[0].rig);
}

#[test]
fn what_cannot_be_done_is_told() {
    let told = |text: &str| drawn(&hero("", text, 96).unwrap()).told;
    let t = told("move Hero walk by=7.7 frames=0..20");
    assert!(t.contains("! Hero walk: 7.7 m in 20 frames is more than these legs can do; give it "), "{t}");
    let t = told("move Hero walk by=9 frames=0..90");
    assert!(t.contains(" m/s is a run for these legs; ") && t.contains(" frames would be a walk"), "{t}");
    let t = told("move Hero walk by=9");
    assert!(t.contains("the film ends at f96"), "{t}");
    let t = told("move Hero walk via=0,-2,0/0.05,0,0");
    assert!(t.contains("over a standing foot"), "{t}");
    let t = drawn(&hero("scale=1,1,1.5", "move Hero walk by=2", 96).unwrap()).told;
    assert!(t.contains("! Hero does not walk: its scale 1.00,1.00,1.50 is not the same all ways"), "{t}");
    let e = |text: &str| kiln_lang::parse(&format!("kiln 1\nscene s\ntimeline fps=24 frames=0..48\n{text}")).unwrap_err()[0].to_string();
    let t = e("mesh m cube\nobj Box mesh=m\nmove Box walk by=2\n");
    assert!(t.contains("Box has no legs") && t.contains("move Box path"), "{t}");
    let bone = "bone R.pelvis head=0,0,1 tail=0,0,1.2\n";
    let t = e(&format!("mesh m cube\nobj R\nobj Body mesh=m armature=R parent=R\n{bone}move Body walk by=2\n"));
    assert!(t.contains("Body hangs on R") && t.contains("move R walk"), "{t}");
    let t = e(&format!("obj R\n{bone}move R walk by=2\n"));
    assert!(t.contains("R has no thigh and shin") && t.contains("its bones are: pelvis"), "{t}");
    // and it stays text
    let src = kiln_lang::print(&hero("", "move Hero walk via=2,-3,0/6,-3,0 speed=1.2 frames=4..90", 96).unwrap());
    assert!(src.contains("move Hero walk via=2,-3,0/6,-3,0 speed=1.2 frames=4..90"), "{src}");
    assert_eq!(kiln_lang::canonical(&src).unwrap(), src);
}

/// A hill and two steps, as the design showed them.
const HILL: &str = "code Hill {
  fn h(y) { t = clamp((-y - 0.8)/2.2, 0, 1); return 0.28*(1 - cos(t*tau)) }
  fn s(u, v) { y = 2 - u*5.7; return [v*3 - 1.5, y, h(y)] }
  obj(HillM, mesh=surface(s, 200, 2))
  box(StepA, pos=[0, -3.975, 0.09], size=[3, 0.55, 0.18]); box(StepB, pos=[0, -6.25, 0.18], size=[3, 4, 0.36])
}
";
fn hill(y: f64) -> f64 {
    let t = ((-y - 0.8) / 2.2).clamp(0.0, 1.0);
    0.28 * (1.0 - (t * std::f64::consts::TAU).cos()) + if y < -3.7 { 0.18 } else { 0.0 } + if y < -4.25 { 0.18 } else { 0.0 }
}

#[test]
fn feet_find_the_ground() {
    let d = drawn(&hero("", &format!("{HILL}move Hero walk by=6 speed=1.1"), 170).unwrap_or_else(|e| panic!("{e}")));
    assert!(d.told.contains("; on HillM, StepA, StepB") && !d.told.contains('!'), "{}", d.told);
    let all: Vec<_> = (0..=170).map(|f| d.bones(f64::from(f))).collect();
    let (mut worst, mut deep, mut flat) = ((0.0f64, 0, 0.0), (0.0f64, 0, 0.0), 0);
    for foot in ["foot_L", "foot_R"] {
        for (f, w) in all.windows(2).enumerate() {
            let ((a, t, _), (a1, t1, _)) = (w[0][foot], w[1][foot]);
            // the sole at rest: 5 cm below the ankle and 4 below the toe, square to the foot, which goes along y
            let tilt = (t[2] - a[2]).atan2(a[1] - t[1]) - (-0.01f64).atan2(0.11);
            let sole = |p: P, d: f64| [p[1] - d * tilt.sin(), p[2] - d * tilt.cos()];
            let (heel, toe) = (sole(a, 0.05), sole(t, 0.04));
            let gaps = (0..=8).map(|i| {
                let [y, z] = [0, 1].map(|k| heel[k] + (toe[k] - heel[k]) * f64::from(i) / 8.0);
                z - hill(y)
            });
            let gap = gaps.fold(f64::MAX, f64::min);
            if far(a, a1) < 3e-4 && far(t, t1) < 3e-4 {
                flat += 1;
                if gap.abs() > worst.0.abs() {
                    worst = (gap, f, a[1]);
                }
            } else if gap < deep.0 {
                deep = (gap, f, a[1]);
            }
        }
    }
    assert!(flat > 60 && worst.0.abs() < 5e-3, "standing soles: {worst:?}, {flat} frames");
    assert!(deep.0 > -0.02, "a foot goes through the ground: {deep:?}");
    assert!((d.place(170.0)[2] - 0.36).abs() < 1e-3, "{:?}", d.place(170.0));
    // the hips do not jump up a step
    // (the hill alone lifts them 3.7 cm a frame where it is steepest, so against the height of the figure)
    let z: Vec<f64> = all.iter().enumerate().map(|(f, b)| b["pelvis"].0[2] - d.place(f as f64)[2]).collect();
    let jump = z.windows(2).enumerate().map(|(f, w)| ((w[1] - w[0]).abs(), f)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
    assert!(jump.0 < 0.03, "the hips jump {jump:?}; soles {worst:?}, deep {deep:?}");
}

#[test]
fn what_is_ground() {
    let told = |text: &str| drawn(&hero("", text, 96).unwrap_or_else(|e| panic!("{e}")));
    let floor = "mesh box cube size=1\nobj Floor mesh=box pos=0,0,-0.5 scale=20,20,1\n";
    // what moves is none, nor a pebble, nor what is worn; `on=` names the only one
    let d = told(&format!("{floor}obj Lift mesh=box pos=0,-2,0.05 scale=2,1,0.1\nclip c\ntrack c Lift.pos linear 0:0,-2,0.05 90:0,-2,3\nobj Pebble mesh=box pos=0.1,-1,0 scale=0.05,0.05,0.05\nobj Shoe mesh=box parent=Hero bone=foot_L scale=0.2,0.3,0.1\nmove Hero walk by=3"));
    assert!(d.told.contains("; on Floor") && !d.told.contains("Lift") && !d.told.contains('!'), "{}", d.told);
    assert!(d.slide(96, 0.0, 1.0).0 < 1e-3 && d.place(96.0)[2].abs() < 1e-6);
    let step = "obj Step mesh=box pos=0,-2.5,0.1 scale=4,1,0.2\n";
    let up = |t: &str| {
        let d = told(&format!("{floor}{step}{t}"));
        (0..=96).map(|f| d.place(f64::from(f))[2]).fold(0.0, f64::max)
    };
    assert!(up("move Hero walk by=3") > 0.15 && up("move Hero walk by=3 on=Floor") < 1e-6);
    // a wall and a cliff are told
    let d = told(&format!("{floor}obj Wall mesh=box pos=0,-2.5,1 scale=4,1,2.2\nmove Hero walk by=3"));
    assert!(d.told.contains("! Hero: walks into Wall at f") && !d.told.contains("no ground"), "{}", d.told);
    let d = told("mesh box cube size=1\nobj Roof mesh=box pos=0,0,2.5 scale=5,3,1\nmove Hero walk by=3");
    assert!(!d.told.contains("; on "), "{}", d.told);
    let d = drawn(&hero("pos=0,0,3", "mesh box cube size=1\nobj Roof mesh=box pos=0,0,2.5 scale=5,3,1\nmove Hero walk by=3", 96).unwrap());
    assert!(d.told.contains("; on Roof") && d.told.contains("! Hero: no ground from f"), "{}", d.told);
}

const TAIL: &str = "bone Hero.tail_1 head=0,0.1,0.95 tail=0,0.3,0.8 parent=pelvis
bone Hero.tail_2 head=0,0.3,0.8 tail=0,0.45,0.6 parent=tail_1 connect
bone Hero.tail_3 head=0,0.45,0.6 tail=0,0.55,0.4 parent=tail_2 connect
";
/// Where a bone points.
fn way(b: &(P, P, kiln_rig::bmath::M4)) -> P {
    let l = far(b.0, b.1);
    [0, 1, 2].map(|i| (b.1[i] - b.0[i]) / l)
}
fn apart(a: P, b: P) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum::<f64>().clamp(-1.0, 1.0).acos().to_degrees()
}

#[test]
fn a_tail_swings_with_the_walk() {
    let with = |fps: f32, last: i32, text: &str| {
        let mut s = hero("", &format!("{TAIL}{text}"), last).unwrap_or_else(|e| panic!("{e}"));
        s.timeline.fps = fps;
        drawn(&s)
    };
    let tails = ["tail_1", "tail_2", "tail_3"];
    // who stands still has a still tail
    let d = with(24.0, 48, "move Hero.tail_1 spring");
    let (rest, mut most) = (d.bones(0.0), 0.0f64);
    for f in 0..=48 {
        let b = d.bones(f64::from(f));
        most = tails.iter().map(|t| apart(way(&b[*t]), way(&rest[*t]))).fold(most, f64::max);
    }
    let bone = (0.2f64.powi(2) + 0.15f64.powi(2)).sqrt();
    assert!(most < 0.05 && (far(rest["tail_1"].0, rest["tail_1"].1) - bone).abs() < 1e-3 && far(rest["tail_1"].1, [0.0, 0.3, 0.8]) < 1e-3, "{most} {:?}", rest["tail_1"]);
    // behind a runner it swings, holds together, and is still again some time after
    let run = "move Hero run by=8";
    let (off, on) = (with(24.0, 144, run), with(24.0, 144, &format!("{run}\nmove Hero.tail_1 spring")));
    assert!(on.told.contains("Hero.tail_1 swings up to ") && on.told.contains("Hero run: 8"), "{}", on.told);
    let (mut most, mut end) = (0.0f64, 0.0f64);
    for f in 0..=144 {
        let (a, b) = (off.bones(f64::from(f)), on.bones(f64::from(f)));
        assert!(far(a["head"].1, b["head"].1) < 1e-6 && far(b["tail_1"].1, b["tail_2"].0) < 1e-4 && far(b["tail_2"].1, b["tail_3"].0) < 1e-4);
        let by = apart(way(&a["tail_1"]), way(&b["tail_1"]));
        most = most.max(by);
        end = if f >= 140 { end.max(by) } else { 0.0 };
        // and not into the leg or the back
        assert!(b["tail_3"].1[1] - b["pelvis"].0[1] > 0.1, "f{f}: {:?} {:?}", b["tail_3"], b["pelvis"]);
    }
    assert!((4.0..=75.5).contains(&most) && end < 1.0, "{most} {end}");
    // the same at 24 and at 60 frames a second
    let fine = with(60.0, 360, &format!("{run}\nmove Hero.tail_1 spring"));
    let worst = (0..=24).map(|i| {
        let (a, b) = (on.bones(f64::from(i) * 6.0), fine.bones(f64::from(i) * 15.0));
        (tails.iter().map(|t| apart(way(&a[*t]), way(&b[*t]))).fold(0.0, f64::max), i)
    });
    let worst = worst.max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
    assert!(worst.0 < 2.0, "{worst:?}");
    // less of it, and none
    let up = |t: &str| {
        let d = with(24.0, 144, &format!("{run}\nmove Hero.tail_1 spring {t}"));
        (0..=144).map(|f| apart(way(&off.bones(f64::from(f))["tail_1"]), way(&d.bones(f64::from(f))["tail_1"]))).fold(0.0, f64::max)
    };
    let (half, none) = (up("amount=0.5"), up("amount=0"));
    assert!(half < 0.8 * most && none < 0.1, "{most} {half} {none}");
}

/// A strap of its own: its first bone hangs on nothing but the thing that travels.
#[test]
fn a_strap_swings_on_what_travels() {
    let text = "kiln 1\nscene s\ntimeline fps=24 frames=0..160\nobj Strap pos=0,0,2 rot=0,0,30\nbone Strap.a head=0,0,0 tail=0,0,-0.4\nbone Strap.b head=0,0,-0.4 tail=0,0,-0.8 parent=a connect\nmove Strap path via=0,0,2/0,-3,2 frames=12..60\nmove Strap.a spring\n";
    let s = kiln_lang::parse(text).unwrap_or_else(|e| panic!("{e:?}"));
    let d = drawn(&s);
    let lean = |f: i32| -way(&d.bones(f64::from(f))["a"])[1];
    let all: Vec<f64> = (0..=160).map(lean).collect();
    // back when it starts, ahead when it stops, then still
    let (lo, hi) = (all[12..36].iter().copied().fold(0.0, f64::min), all[50..90].iter().copied().fold(0.0, f64::max));
    assert!(lo < -0.1 && hi > 0.1 && all[..12].iter().chain(&all[150..]).all(|v| v.abs() < 0.02), "{all:?}");
    assert!(d.told.contains("Strap.a swings up to"), "{}", d.told);
    let src = kiln_lang::print(&s);
    assert!(src.contains("move Strap.a spring"), "{src}");
    assert_eq!(kiln_lang::canonical(&src).unwrap(), src);
}

#[test]
fn what_cannot_swing_is_told() {
    let e = |text: &str| hero("", &format!("{TAIL}{text}"), 48).unwrap_err();
    let t = e("move Hero.tail_l spring");
    assert!(t.contains("no bone 'tail_l' in Hero") && t.contains("tail_1"), "{t}");
    let t = e("move Hero.tail_1 path via=0,0,0/1,0,0");
    assert!(t.contains("path is not for a bone") && t.contains("move Hero.tail_1 spring"), "{t}");
}

const PAWS: [&str; 4] = ["shin_BL", "shin_BR", "shin_FL", "shin_FR"];

#[test]
fn four_legs_walk_and_trot() {
    for k in [0.3f64, 1.0, 3.0] {
        for (v, text) in [(0.4, "walk"), (1.1, "walk"), (2.4, "run")] {
            let (v, last) = (v * k.sqrt(), (110.0 * k.sqrt()) as i32);
            let d = drawn(&figure("quadruped_rig", &format!("scale={k},{k},{k} rot=0,0,-30"), &format!("move Hero {text} speed={v}"), last).unwrap_or_else(|e| panic!("{e}")));
            let (slid, down, times) = d.slides(&PAWS, 0.04, last, 0.0, k);
            assert!(slid < 1e-3 * k.max(1.0) && down > 0.3 && times >= 8, "x{k} {v} m/s: {slid} m, {down}, {times}\n{}", d.told);
            assert!(!d.told.contains('!') || k < 1.0, "x{k} {v}: {}", d.told);
            let all: Vec<_> = (0..=last).map(|f| d.bones(f64::from(f))).collect();
            let on = |b: &HashMap<String, (P, P, kiln_rig::bmath::M4)>, n: &str| (b[n].1[2] - 0.04 * k).abs() < 5e-4 * k;
            let mid = &all[all.len() / 3..all.len() * 2 / 3];
            let pairs = mid.iter().filter(|b| on(b, "shin_BL") == on(b, "shin_FR") && on(b, "shin_BR") == on(b, "shin_FL")).count() as f64 / mid.len() as f64;
            if text == "walk" {
                assert!(mid.iter().all(|b| PAWS.iter().filter(|p| on(b, p)).count() >= 2), "x{k} {v}: on less than two feet");
            } else {
                assert!(pairs > 0.9, "x{k} {v}: feet across from each other are together {pairs} of the time");
            }
            // the knees of the hind legs bend to the front, those of the front legs to the back; nothing jumps
            let (s, c) = (-30f64).to_radians().sin_cos();
            let ahead = |p: P| p[0] * s - p[1] * c;
            for (f, b) in all.iter().enumerate() {
                for (leg, way) in [("BL", 1.0), ("BR", 1.0), ("FL", -1.0), ("FR", -1.0)] {
                    let [hip, knee, paw] = [b[&format!("thigh_{leg}")].0, b[&format!("shin_{leg}")].0, b[&format!("shin_{leg}")].1];
                    let u = (hip[2] - knee[2]) / (hip[2] - paw[2]);
                    assert!(way * (ahead(knee) - ahead(hip) - u * (ahead(paw) - ahead(hip))) > -2e-3 * k, "x{k} {v} f{f}: {leg} bends the wrong way");
                }
            }
            let most = all.windows(2).flat_map(|w| w[0].iter().map(move |(n, b)| (apart(way(b), way(&w[1][n])), n.clone()))).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
            assert!(most.0 < 60.0 / k.sqrt().min(1.0), "x{k} {v}: {most:?}");
        }
    }
}

#[test]
fn four_legs_on_a_hill() {
    let d = drawn(&figure("quadruped_rig", "", &format!("{HILL}move Hero walk by=6.5"), 200).unwrap_or_else(|e| panic!("{e}")));
    assert!(d.told.contains("; on HillM, StepA, StepB") && !d.told.contains('!'), "{}", d.told);
    let all: Vec<_> = (0..=200).map(|f| d.bones(f64::from(f))).collect();
    let (mut flat, mut worst, mut deep) = (0, (0.0f64, 0), (0.0f64, 0));
    for paw in PAWS {
        for (f, w) in all.windows(2).enumerate() {
            let (a, b) = (w[0][paw].1, w[1][paw].1);
            let gap = a[2] - 0.04 - hill(a[1]);
            if far(a, b) < 2e-4 {
                flat += 1;
                if gap.abs() > worst.0.abs() {
                    worst = (gap, f);
                }
            } else if gap < deep.0 {
                deep = (gap, f);
            }
        }
    }
    assert!(flat > 200 && worst.0.abs() < 5e-3 && deep.0 > -0.02, "{flat} {worst:?} {deep:?}");
    // the back lies along the slope where it climbs
    let rise = |b: &HashMap<String, (P, P, kiln_rig::bmath::M4)>| (b["chest"].1[2] - b["pelvis"].0[2]).atan2(b["pelvis"].0[1] - b["chest"].1[1]).to_degrees();
    let rest = rise(&all[0]);
    let most = all.iter().map(|b| rise(b) - rest).fold(0.0, f64::max);
    assert!((12.0..40.0).contains(&most) && (rise(&all[200]) - rest).abs() < 2.0, "{most} {}", rise(&all[200]) - rest);
}

#[test]
fn wings_beat() {
    let bird = |text: &str| drawn(&figure("bird_rig", "pos=0,0,2", text, 96).unwrap_or_else(|e| panic!("{e}")));
    let d = bird("move Hero path via=0,0,2/0,-20,3\nmove Hero flap");
    assert!(d.told.contains("Hero flap: 5.0 beats/s, span 1.00 m"), "{}", d.told);
    let all: Vec<_> = (0..=96).map(|f| d.bones(f64::from(f))).collect();
    let tip = |b: &HashMap<String, (P, P, kiln_rig::bmath::M4)>, s: &str| b[&format!("hand_{s}")].1[2] - b[&format!("upper_arm_{s}")].0[2];
    let z: Vec<f64> = all.iter().map(|b| tip(b, "L")).collect();
    // 4 s at 5 beats a second
    let downs = z.windows(2).filter(|w| w[0] > 0.0 && w[1] <= 0.0).count();
    assert!((18..=22).contains(&downs) && z.iter().copied().fold(0.0, f64::max) > 0.15 && z.iter().copied().fold(0.0, f64::min) < -0.1, "{downs} {z:?}");
    assert!(all.iter().all(|b| (tip(b, "L") - tip(b, "R")).abs() < 0.02), "both sides alike");
    // it goes where its path goes, also without the wings
    let still = bird("move Hero path via=0,0,2/0,-20,3");
    assert!((0..=96).all(|f| far(still.place(f64::from(f)), d.place(f64::from(f))) < 1e-9));
    // in one stretch only, then it glides; a wing alone moves nothing else
    let g = bird("move Hero flap frames=0..48 amount=0.8");
    let z: Vec<f64> = (60..=96).map(|f| tip(&g.bones(f64::from(f)), "L")).collect();
    assert!(z.iter().all(|v| (v - z[0]).abs() < 1e-3) && far(g.place(20.0), [0.0, 0.0, 2.0]) < 1e-9, "{z:?}");
    // the beat begins with its line: a bird that starts 5 frames later is 5 frames behind (a flock that is not one bird)
    let [early, late] = [10, 15].map(|a| bird(&format!("move Hero flap speed=0.4 frames={a}..90")));
    for f in 30..70 {
        let [a, b] = [tip(&early.bones(f64::from(f)), "L"), tip(&late.bones(f64::from(f + 5)), "L")];
        assert!((a - b).abs() < 1e-3, "f{f}: {a} {b}");
    }
    // on its feet its wings are folded
    let w = drawn(&figure("bird_rig", "", "move Hero walk by=1", 96).unwrap());
    let b = w.bones(48.0);
    assert!(b["hand_L"].1[0].abs() < 0.2 && b["hand_R"].1[0].abs() < 0.2 && w.told.contains("Hero walk: 1.0 m"), "{:?} {}", b["hand_L"], w.told);
    let (slid, _, times) = w.slides(&["foot_L", "foot_R"], 0.012, 96, 0.0, 1.0);
    assert!(slid < 1e-3 && times >= 6, "{slid} {times}");
    // small wings beat faster than a film shows
    let d = drawn(&figure("bird_rig", "scale=0.1,0.1,0.1", "move Hero flap", 48).unwrap());
    assert!(d.told.contains("6.0 beats/s") && d.told.contains("would be natural, more than 24 fps can show"), "{}", d.told);
    let e = figure("quadruped_rig", "", "move Hero flap", 48).unwrap_err();
    assert!(e.contains("Hero has no wings") && e.contains("upper_arm_L") && e.contains("thigh_FL"), "{e}");
}

/// `full=on`: with toes, which stay flat while the heel goes up.
#[test]
fn toes_stay_flat() {
    let t = kiln_parts::rigs::find_rig("biped_rig").unwrap();
    let full = t.full.unwrap();
    assert_eq!([t, full].map(|t| (t.bones(false).len(), t.landmarks(false).len())), [(14, 19), (19, 24)]);
    let at: HashMap<String, [f32; 3]> = full.landmarks(false).into_iter().map(|(n, p)| (n.to_string(), p)).collect();
    let bones = kiln_parts::rigs::rig_lines("Hero", full, &kiln_parts::rigs::fit(full, &at, false).unwrap()).replace("bone ", "bone Hero.");
    let s = kiln_lang::parse(&format!("kiln 1\nscene s\ntimeline fps=24 frames=0..96\nobj Hero\n{bones}\nmove Hero walk by=4\n")).unwrap_or_else(|e| panic!("{e:?}"));
    let d = drawn(&s);
    let (slid, _, times) = d.slide(96, 0.0, 1.0);
    let mut up = 0;
    for f in 0..=96 {
        let b = d.bones(f64::from(f));
        for side in ["L", "R"] {
            let (toe, tip) = (b[&format!("toes_{side}")].0, b[&format!("toes_{side}")].1);
            if (toe[2] - 0.04).abs() < 5e-4 && b[&format!("foot_{side}")].0[2] > 0.08 {
                up += 1;
                assert!((tip[2] - 0.03).abs() < 1e-3, "f{f}: {tip:?}");
            }
        }
    }
    assert!(slid < 1e-3 && times >= 6 && up >= 6, "{slid} {times} {up}");
}

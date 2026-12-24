//! `rm move X keep=true`: the moves go, the picture stays, and it can be edited.
use kiln_ir::math::mat4_decompose;
use kiln_mcp::{Config, Server};
use kiln_oracle::Anim;
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

type P = [f64; 3];

fn start(name: &str, text: &str) -> (Server, PathBuf) {
    let dir = std::env::temp_dir().join(format!("kiln-keep-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.kiln"), text).unwrap();
    let mut s = Server::new(Config::stub(dir.clone(), 0));
    let (t, err) = s.call("scene", &json!({"open": "a.kiln"}));
    assert!(!err, "{t}");
    (s, dir)
}
fn edit(s: &mut Server, l: &str) -> String {
    let (t, err) = s.call("edit", &json!({"kiln": l}));
    assert!(!err && t.starts_with("ok rev"), "{l}: {t}");
    t
}
fn far(a: P, b: P) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

type Drawn = (P, HashMap<String, (P, P)>);

/// Where the thing `name` is at every frame, and the ends of its bones, as the file `dir/a.kiln` is drawn.
fn drawn(dir: &Path, name: &str) -> Vec<Drawn> {
    let s = kiln_lang::parse(&std::fs::read_to_string(dir.join("a.kiln")).unwrap()).unwrap_or_else(|e| panic!("{e:?}"));
    let mut a = kiln_io::glb::Assets::new(dir);
    let (low, _) = kiln_io::code::walked(&s, &mut a);
    let anim = Anim::load(&low, &mut a);
    let o = low.objects.iter().find(|o| o.name == name).unwrap();
    let frame = |f: i32| {
        let w = anim.pose(&low, f as f32);
        let bones = if o.rig.is_empty() {
            HashMap::new()
        } else {
            let p = kiln_io::rig::pose_arm(&low, &w, o, f as f32).unwrap();
            let ends = |i: usize| (p.bone_world(i).0.map(f64::from), p.bone_world(i).1.map(f64::from));
            p.rig.arm.bones.iter().enumerate().map(|(i, b)| (b.def.name.clone(), ends(i))).collect()
        };
        (mat4_decompose(&w[&o.id]).0, bones)
    };
    (s.timeline.start..=s.timeline.end).map(frame).collect()
}

fn figure(rig: &str, text: &str) -> String {
    let t = kiln_parts::rigs::find_rig(rig).unwrap();
    let at: HashMap<String, [f32; 3]> = t.landmarks(false).into_iter().map(|(n, p)| (n.to_string(), p)).collect();
    let bones = kiln_parts::rigs::rig_lines("Hero", t, &kiln_parts::rigs::fit(t, &at, false).unwrap()).replace("bone ", "bone Hero.");
    format!("kiln 1\nscene s\ntimeline fps=24 frames=0..72\nobj Hero\n{bones}{text}\n")
}

#[test]
fn a_walk_is_kept_as_keys_and_foot_targets() {
    for (rig, text) in [("biped_rig", "move Hero walk via=0,-1.5,0/1,-2.5,0"), ("quadruped_rig", "move Hero walk by=2.5"), ("biped_rig", "move Hero run by=5")] {
        let (mut s, dir) = start(&format!("{rig}{}", text.len()), &figure(rig, text));
        let before = drawn(&dir, "Hero");
        let t = edit(&mut s, "rm move Hero keep=true");
        assert!(t.contains("kept Hero") && t.contains("footstep moves with the keys of Hero.step_"), "{t}");
        let file = std::fs::read_to_string(dir.join("a.kiln")).unwrap();
        assert!(!file.contains("\nmove ") && file.contains("shutter=0.5"), "{file}");
        let n = file.lines().filter(|l| l.starts_with("pose ")).count();
        assert!(n < 330 && file.len() < 30_000, "{rig}: {n} pose lines, {} bytes", file.len());
        let after = drawn(&dir, "Hero");
        let mut worst: HashMap<String, (f64, usize)> = HashMap::new();
        for (f, (a, b)) in before.iter().zip(&after).enumerate() {
            assert!(far(a.0, b.0) < 2e-3, "{rig} f{f}: {:?} {:?}", a.0, b.0);
            for (bone, ends) in &a.1 {
                let d = far(ends.0, b.1[bone].0).max(far(ends.1, b.1[bone].1));
                let w = worst.entry(bone.clone()).or_default();
                if d > w.0 {
                    *w = (d, f);
                }
            }
        }
        for (bone, (d, f)) in &worst {
            // the end of a leg is where it was; the rest within a degree or so a bone
            let most = if bone.starts_with("foot") { 4e-3 } else { 0.04 };
            assert!(*d < most, "{rig} {text}: {bone} is {d} m off at f{f}; {worst:?}");
        }
        // a standing foot still stands
        let toe = |f: usize, all: &[Drawn]| {
            all[f].1[if rig == "biped_rig" {
                "foot_L"
            } else {
                "shin_BL"
            }]
            .1
        };
        for f in 1..before.len() {
            if far(toe(f, &before), toe(f - 1, &before)) < 1e-5 {
                assert!(far(toe(f, &after), toe(f - 1, &after)) < 2e-3, "{rig} f{f} slides");
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_footstep_can_be_moved() {
    let (mut s, dir) = start("step", &figure("biped_rig", "move Hero walk by=2.5"));
    let before = drawn(&dir, "Hero");
    edit(&mut s, "rm move Hero keep=true");
    let still = (20..50).find(|f| (0..4).all(|i| far(before[f + i].1["foot_L"].0, before[f + i + 1].1["foot_L"].0) < 1e-4)).unwrap() + 2;
    let p = before[still].1["foot_L"].0;
    edit(&mut s, &format!("key Hero.step_L frame={still} pos={},{},{}", p[0] + 0.05, p[1], p[2]));
    let after = drawn(&dir, "Hero");
    let d = after[still].1["foot_L"].0[0] - p[0];
    assert!((d - 0.05).abs() < 5e-3, "{d}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cameras_things_and_tails_too() {
    let text = "kiln 1\nscene s\ntimeline fps=24 frames=0..72\nmesh m cube\nobj Box mesh=m\nobj Car mesh=m pos=5,0,0\ncam Cam pos=0,-8,2 rot=80,0,0\nmove Car path via=5,0,0/5,-4,0/8,-6,1\nmove Cam orbit of=Box by=90\n";
    let (mut s, dir) = start("cam", text);
    for who in ["Car", "Cam"] {
        let before = drawn(&dir, who);
        edit(&mut s, &format!("rm move {who} keep=true"));
        let after = drawn(&dir, who);
        let d = before.iter().zip(&after).map(|(a, b)| far(a.0, b.0)).fold(0.0, f64::max);
        assert!(d < 2e-3 && far(before[0].0, before[72].0) > 1.0, "{who}: {d}");
    }
    let file = std::fs::read_to_string(dir.join("a.kiln")).unwrap();
    assert!(!file.contains("\nmove ") && file.contains("shutter=0.5"), "{file}");
    // nothing left to keep
    let (t, err) = s.call("edit", &json!({"kiln": "rm move Car keep=true"}));
    assert!(err && t.contains("has no move lines"), "{t}");
    let _ = std::fs::remove_dir_all(dir);

    let tail = "bone Hero.braid head=0,0.1,1.5 tail=0,0.15,1.2 parent=head\nmove Hero run by=6\nmove Hero.braid spring";
    let (mut s, dir) = start("tail", &figure("biped_rig", tail));
    let before = drawn(&dir, "Hero");
    edit(&mut s, "rm move Hero keep=true");
    let after = drawn(&dir, "Hero");
    let d = before.iter().zip(&after).map(|(a, b)| far(a.1["braid"].1, b.1["braid"].1)).fold(0.0, f64::max);
    assert!(d < 0.03, "{d}");
    let _ = std::fs::remove_dir_all(dir);
}

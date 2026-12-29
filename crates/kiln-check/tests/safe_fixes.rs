//! A fix must not wreck the scene (review of p2/real1: every test names its finding).
use kiln_check::{apply, check, Finding, Report};
use kiln_ir::{Interp, ObjKind, Scene};

const TOP: &str = "kiln 1
scene good
timeline fps=24 frames=1..96
render mode=pt
world color=0.04,0.05,0.07
mat ground base=0.35,0.3,0.25 rough=0.8 x={\"jolteon_shader\":\"rough=0.7+0.2*noise(pos*2);base=base*(0.8+0.4*noise(pos))\"}
mat paint base=0.5,0.1,0.08 rough=0.4 bevel=0.01 x={\"jolteon_shader\":\"rough=0.3+0.2*noise(pos*5)\"}
mesh floor plane size=12
mesh box cube size=1
mesh ball sphere r=0.4 seg=128 rings=64
obj Floor mesh=floor mat=ground
";
const REST: &str = "light Key sun strength=3 temp=5000 angle=2 rot=50,0,-50
cam Cam lens=50 pos=0.5,-6,2 rot=76,0,0
";

fn parse(t: &str) -> Scene {
    kiln_lang::parse(t).unwrap_or_else(|e| panic!("{e:?}\n{t}"))
}

fn scene(own: &str) -> Scene {
    parse(&format!("{TOP}{REST}{own}"))
}

fn find<'a>(r: &'a Report, rule: &str) -> Option<&'a Finding> {
    r.findings.iter().find(|f| f.rule == rule)
}

/// Every fix that is no swap, twice.
fn fix_named(s: &Scene) -> Scene {
    let mut s = s.clone();
    for _ in 0..2 {
        let r = check(&s, ".");
        let all: Vec<&Finding> = r.findings.iter().filter(|f| !f.swap).collect();
        s = apply(&s, &kiln_check::lines(&all)).unwrap_or_else(|e| panic!("{e}: {}", r.text()));
    }
    s
}

fn keys(s: &Scene, clip: &str, obj: &str) -> Vec<f32> {
    let id = s.objects.iter().find(|o| o.name == obj).unwrap().id;
    let c = s.clips.iter().find(|c| c.name == clip).unwrap();
    let t = c.tracks.iter().find(|t| t.target == id).unwrap();
    t.times.to_vec()
}

/// Finding 6: two clips move the ball. Each keeps its own keys.
#[test]
fn easing_writes_into_the_clip_it_judged() {
    let s = scene(
        "obj Ball mesh=ball mat=paint pos=0,0,0.4
clip Idle
clip Walk
track Idle Ball.pos linear 6:0,0,0.4 20:0.3,0,0.4 60:0,0,0.4
track Walk Ball.pos linear 10:1.1,0,0.4 30:2.4,0,0.4 80:0.3,0,0.4
",
    );
    let r = check(&s, ".");
    assert!(find(&r, "linear-keys").is_some(), "{}", r.text());
    let t = fix_named(&s);
    assert_eq!(keys(&t, "Idle", "Ball"), [6.0, 20.0, 60.0]);
    assert_eq!(keys(&t, "Walk", "Ball"), [10.0, 30.0, 80.0]);
    assert!(find(&check(&t, "."), "linear-keys").is_none());
}

/// Finding 6, second case: easing the keys does not bring a removed glitch back.
#[test]
fn two_fixes_for_one_track_do_not_undo_each_other() {
    let k: Vec<String> = (0..12)
        .map(|i| {
            let z = if i == 6 { 1.6 } else { 0.4 };
            format!("{}:{},-0.3,{z}", 1 + i * 3, 0.3 * (i as f32 * 0.5).sin())
        })
        .collect();
    let s = scene(&format!(
        "obj Ball mesh=ball mat=paint pos=0,0,0.4\nclip Move\ntrack Move Ball.pos linear {}\n",
        k.join(" ")
    ));
    let r = check(&s, ".");
    assert!(
        find(&r, "speed-jump").is_some() && find(&r, "linear-keys").is_some(),
        "{}",
        r.text()
    );
    let t = fix_named(&s);
    let r = check(&t, ".");
    assert!(!keys(&t, "Move", "Ball").contains(&19.0));
    assert!(
        find(&r, "speed-jump").is_none() && find(&r, "linear-keys").is_none(),
        "{}",
        r.text()
    );
}

/// Finding 7: a deck, a wall and a stack are built, not grown.
#[test]
fn laid_and_stacked_things_stay_as_they_are() {
    let row = |n: usize, f: &dyn Fn(usize) -> String| -> String { (0..n).map(f).collect() };
    let deck = row(10, &|i| {
        let x = i as f32 * 0.3 - 1.5;
        format!("obj Plank{i} mesh=box mat=paint pos={x},0,0.025 scale=0.3,3,0.05\n")
    });
    let wall = row(64, &|i| {
        let (x, z) = ((i % 8) as f32 * 0.26 - 1.0, (i / 8) as f32 * 0.09 + 0.04);
        format!("obj Brick{i} mesh=box mat=paint pos={x},0,{z} scale=0.25,0.12,0.08\n")
    });
    let crates = row(4, &|i| {
        let (x, z) = ((i % 2) as f32 * 0.6, (i / 2) as f32 * 0.6 + 0.3);
        format!("obj Crate{i} mesh=box mat=paint pos={x},0,{z} scale=0.6,0.6,0.6\n")
    });
    let stones = row(9, &|i| {
        let (x, z) = ((i % 3) as f32 * 0.5, (i / 3) as f32 * 0.4 + 0.2);
        format!("obj Stone{i} mesh=box mat=paint pos={x},0,{z} scale=0.5,0.4,0.4\n")
    });
    for (what, t) in [
        ("deck", deck),
        ("wall", wall),
        ("crates", crates),
        ("stones", stones),
    ] {
        let s = scene(&t);
        let r = check(&s, ".");
        for rule in ["clones", "even-spacing"] {
            assert!(find(&r, rule).is_none(), "{what}: {}", r.text());
        }
    }
}

/// Finding 7: trees whose origin is in their middle still stand on the ground, and a forest is done in one go.
#[test]
fn copies_keep_standing_on_the_ground() {
    let mut t = String::from("mesh Tree cone r1=0.3 r2=0.02 depth=1.4 verts=64\n");
    for i in 0..144 {
        let (a, b) = ((i % 12) as f32, (i / 12) as f32);
        let j = (i * i * 7 % 10) as f32 / 10.0;
        let (x, y) = (a * 1.1 - 6.0 + j * 0.4, b * 1.1 + j * 0.5);
        t += &format!("obj Tree{i} mesh=Tree mat=paint pos={x},{y},0.7\n");
    }
    let s = scene(&t);
    let r = check(&s, ".");
    let f = find(&r, "clones").unwrap_or_else(|| panic!("{}", r.text()));
    let t = apply(&s, &f.fix).unwrap();
    let mut sizes = std::collections::BTreeSet::new();
    for o in t.objects.iter().filter(|o| o.name.starts_with("Tree")) {
        let foot = o.xf.pos[2] - 0.7 * o.xf.scale[2];
        assert!(foot.abs() < 3e-3, "{}: {foot}", o.name);
        sizes.insert((o.xf.scale[2] * 100.0) as i32);
    }
    assert!(sizes.len() > 10, "{sizes:?}");
    assert!(find(&check(&t, "."), "clones").is_none());
}

/// Finding 18: no fix makes a surface program longer than the renderer takes.
#[test]
fn programs_stay_short_enough_to_render() {
    // `n` additions on the gloss, up to the limit of 64 instructions
    let own = |n: usize| {
        let p = format!("rough=rough{}", "+pos".repeat(n));
        format!("mat planet base=0.3,0.3,0.3 rough=0.6 x={{\"jolteon_shader\":\"{p}\"}}\nobj Floor mesh=floor mat=planet\n")
    };
    let top = TOP.replace("obj Floor mesh=floor mat=ground\n", "");
    let mut fixed = 0;
    for n in 1..60 {
        let text = format!("{top}{REST}{}", own(n));
        let s = parse(&text);
        let prog = |s: &Scene| {
            let m = s.materials.iter().find(|m| m.name == "planet").unwrap();
            m.extras["jolteon_shader"].as_str().unwrap().to_string()
        };
        if jolteon_ir::shader::compile(&prog(&s)).is_err() {
            break;
        }
        let t = fix_named(&s);
        fixed += (prog(&t) != prog(&s)) as i32;
        let r = jolteon_ir::shader::compile(&prog(&t));
        assert!(r.is_ok(), "{n}: {:?} {}", r.err(), prog(&t));
        for f in check(&s, ".").findings {
            assert!(f.fix.iter().all(|l| apply(&s, std::slice::from_ref(l))
                .is_ok_and(|t| jolteon_ir::shader::compile(&prog(&t)).is_ok())));
        }
    }
    assert!(fixed > 5, "short programs still get their colour: {fixed}");
}

/// Finding 19: a new lamp never takes the place of something with its name, shown or hidden.
#[test]
fn a_new_lamp_takes_a_free_name() {
    let dark = |own: &str| {
        let t = TOP.replace("world color=0.04,0.05,0.07", "world color=0.8,0.8,0.8");
        parse(&format!(
            "{t}cam Cam lens=50 pos=0.5,-6,2 rot=76,0,0\n{own}"
        ))
    };
    let s = dark("obj Key mesh=box mat=paint pos=0,0,0.5\n");
    let t = fix_named(&s);
    let key = t.objects.iter().find(|o| o.name == "Key").unwrap();
    assert!(matches!(key.kind, ObjKind::Mesh(_)), "{:?}", key.kind);
    assert!(find(&check(&t, "."), "flat-light").is_none());

    let s = dark("light Key area power=300 size=1 pos=0,0,4 hide=on\nobj Box mesh=box mat=paint pos=0,0,0.5\n");
    let t = fix_named(&s);
    let r = check(&t, ".");
    assert!(find(&r, "flat-light").is_none(), "{}", r.text());
    assert!(t.objects.iter().any(|o| o.name == "Key" && !o.visible));

    // a glowing bulb, and something else called BulbLight
    let s = parse(&format!(
        "{}{REST}mat glow base=1,1,1 emit=1,0.8,0.5 emit_strength=8\nobj Bulb mesh=ball mat=glow pos=0,0,0.5 scale=0.5,0.5,0.5\nobj BulbLight mesh=box mat=paint pos=0.8,0,0.2 scale=0.4,0.4,0.4\n",
        TOP.replace("render mode=pt", "render mode=fast")
    ));
    let r = check(&s, ".");
    let f = find(&r, "dead-lamp").unwrap_or_else(|| panic!("{}", r.text()));
    let t = apply(&s, &f.fix).unwrap();
    let old = t.objects.iter().find(|o| o.name == "BulbLight").unwrap();
    assert!(matches!(old.kind, ObjKind::Mesh(_)), "{:?}", old.kind);
    assert_eq!(t.objects.len(), s.objects.len() + 1);
}

/// Finding 20: only real leaves are offered light through them.
#[test]
fn only_leaves_are_leaves() {
    let offer = |own: &str| -> Vec<String> {
        let r = check(&scene(own), ".");
        find(&r, "dark-leaves")
            .map(|f| f.fix.clone())
            .unwrap_or_default()
    };
    for own in [
        "mat white_paint base=0.7,0.7,0.7 rough=0.5\nobj DoorLeaf mesh=box mat=white_paint pos=0,0,1 scale=0.8,0.04,2\n",
        "mat needle base=0.8,0.05,0.05 rough=0.5\nobj Needle mesh=box mat=needle pos=0,0,1 scale=1,0.02,0.2\n",
        "mat gold_leaf base=0.9,0.7,0.3 rough=0.3 metal=1\nobj Frame mesh=box mat=gold_leaf pos=0,0,1 scale=1,0.02,1\n",
        "mat white_paint base=0.7,0.7,0.7 rough=0.5\nobj LeftLeaf mesh=box mat=white_paint pos=-0.3,0,1 scale=0.55,0.015,1.1\nobj Cupboard mesh=box mat=white_paint pos=0,0.4,1 scale=1.2,0.6,1.2\n",
        "mat leaf_spring base=0.3,0.3,0.3 rough=0.4 metal=0.4\nobj LeafSpring mesh=box mat=leaf_spring pos=0,0,1 scale=1,0.1,0.01\n",
        // one leaf and a pot in the same green
        "mat leaf_green base=0.1,0.3,0.05 rough=0.5\nobj Leaf1 mesh=box mat=leaf_green pos=0,0,1 scale=0.8,0.8,0.01 rot=40,0,0\nobj Pot mesh=ball mat=leaf_green pos=0.8,0,0.4\n",
    ] {
        assert_eq!(offer(own), Vec::<String>::new(), "{own}");
    }
    for own in [
        "mat leaf base=0.1,0.3,0.05 rough=0.5\nobj Leaf1 mesh=box mat=leaf pos=0,0,1 scale=0.8,0.8,0.01 rot=40,0,0\n",
        "mat silver_birch_leaf base=0.1,0.3,0.05 rough=0.5 alpha=mask\nmesh card plane size=1\nobj Twig mesh=card mat=silver_birch_leaf pos=0,0,1 rot=60,0,0\n",
        "mat pine_needles base=0.1,0.3,0.05 rough=0.5 alpha=mask\nmesh card plane size=1\nobj Twig mesh=card mat=pine_needles pos=0,0,1 rot=60,0,0\n",
    ] {
        assert_eq!(offer(own).len(), 1, "{own}");
    }
}

/// Finding 21: an eye that blinks, a hammer that strikes, a baked blink: no glitch.
#[test]
fn quick_actions_are_no_glitch() {
    let baked: Vec<String> = (1..=60)
        .map(|f| {
            let z = match f {
                40 => 0.5,
                41 => 0.1,
                42 => 0.5,
                _ => 1.0,
            };
            format!("{f}:1,1,{z}")
        })
        .collect();
    for keys in [
        "1:1,1,1 20:1,1,1 40:1,1,1 42:1,1,0.1 44:1,1,1 70:1,1,1 96:1,1,1".to_string(),
        "1:1,1,1 24:1.1,1.1,1 40:1,1,1 42:1,1,0.1 44:1,1,1 70:1.1,1.1,1 96:1,1,1".to_string(),
        baked.join(" "),
    ] {
        let s = scene(&format!(
            "obj Ball mesh=ball mat=paint pos=0,0,0.4\nclip Act\ntrack Act Ball.scale linear {keys}\n"
        ));
        let r = check(&s, ".");
        assert!(find(&r, "speed-jump").is_none(), "{keys}: {}", r.text());
    }
}

/// Finding 22: under an overcast HDRI the sky is the light; elsewhere it is not cut to nothing.
#[test]
fn the_sky_is_never_switched_off() {
    let dir = std::env::temp_dir().join(format!("kiln_safe_sky_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // a flat grey sky: 0.8 everywhere
    let (w, h) = (16usize, 8usize);
    let mut hdr = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {h} +X {w}\n").into_bytes();
    hdr.extend([204u8, 204, 204, 128].repeat(w * h));
    std::fs::write(dir.join("grey.hdr"), hdr).unwrap();
    let text = |world: &str, sun: f32| {
        format!("{TOP}cam Cam lens=50 pos=0.5,-6,2 rot=76,0,0\nobj Box mesh=box mat=paint pos=0,0,0.5\nlight Rim sun strength={sun} angle=2 rot=50,0,-50\n")
            .replace("world color=0.04,0.05,0.07", world)
    };
    let s = parse(&text("world hdri=\"grey.hdr\" strength=1", 0.1));
    let r = check(&s, &dir);
    assert!(find(&r, "weak-sun").is_none(), "{}", r.text());
    let s = parse(&text("world color=0.5,0.55,0.6 strength=1", 1.5));
    let r = check(&s, ".");
    let f = find(&r, "weak-sun").unwrap_or_else(|| panic!("{}", r.text()));
    let t = apply(&s, &f.fix).unwrap();
    assert!(t.world.strength >= 0.33, "{:?}", f.fix);
    let r = check(&t, ".");
    assert!(find(&r, "weak-sun").is_none(), "{}", r.text());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 23: u runs along x and v along y of a slab, whichever is longer; and a fix changes something.
#[test]
fn texture_repeats_follow_the_sides() {
    let slab = |xf: &str, scale: &str| {
        let t = format!("{TOP}{REST}mat road base=0.3,0.3,0.3 rough=0.8 base_tex=\"road.png\"{xf} x={{\"jolteon_shader\":\"rough=rough*noise(pos)\"}}\nobj Road mesh=box mat=road pos=0,4,0.05 scale={scale}\n");
        let r = check(&parse(&t), ".");
        find(&r, "tex-scale").map(|f| f.fix[0].clone())
    };
    assert_eq!(slab(" base_tex_xf=0,0,0,2,20", "4,40,0.04"), None);
    let l = slab("", "4,40,0.04").expect("one tile over 40 m");
    assert!(l.ends_with("base_tex_xf=0,0,0,2,20"), "{l}");
    let l = slab("", "40,4,0.04").expect("one tile over 40 m");
    assert!(l.ends_with("base_tex_xf=0,0,0,20,2"), "{l}");
    // a wall: x and z
    let l = slab("", "12,0.2,4").expect("one tile over 12 m");
    assert!(l.ends_with("base_tex_xf=0,0,0,6,2"), "{l}");
    assert_eq!(slab("", "1.8,0.5,0.05"), None, "one repeat is what it has");
}

/// Finding 24: one wave in the middle of a shot moves later, and ends where it began.
#[test]
fn a_single_wave_is_no_loop() {
    let mut t = String::from("mesh seg cylinder r=0.08 depth=0.4 verts=64 mat=paint\nclip Wag\n");
    for i in 0..4 {
        let at = match i {
            0 => "pos=0,0,0.4".to_string(),
            _ => format!("parent=Seg{} pos=0,0,0.4", i - 1),
        };
        t += &format!("obj Seg{i} mesh=seg {at}\n");
    }
    for i in 0..4 {
        t += &format!("track Wag Seg{i}.rot linear 30:0,0,0 36:0,25,0 42:0,0,0\n");
    }
    let s = scene(&t);
    let r = check(&s, ".");
    let f = find(&r, "in-sync").unwrap_or_else(|| panic!("{}", r.text()));
    let t = apply(&s, &f.fix).unwrap();
    for i in 0..4 {
        let id = t
            .objects
            .iter()
            .find(|o| o.name == format!("Seg{i}"))
            .unwrap()
            .id;
        let tr = t.clips[0].tracks.iter().find(|t| t.target == id).unwrap();
        assert_eq!(tr.interp, Interp::Linear);
        let ends = [&tr.values[..3], &tr.values[tr.values.len() - 3..]].concat();
        assert!(
            ends.iter().all(|x| x.abs() < 1e-4),
            "Seg{i} at rest: {ends:?}"
        );
        assert!(
            (tr.values[4].to_degrees() - 25.0).abs() < 0.01,
            "{:?}",
            tr.values
        );
    }
}

/// Finding 25: five chairs side by side are five chairs, two stacked crates two.
#[test]
fn a_row_of_chairs_is_not_one_chair() {
    let mut t = String::from("mat wood base=0.3,0.2,0.1 rough=0.4\n");
    for i in 0..5 {
        let x = i as f32 * 0.47 - 0.94;
        t += &format!("obj Chair{i}_Seat mesh=box mat=wood pos={x},0,0.45 scale=0.45,0.45,0.05\nobj Chair{i}_Back mesh=box mat=wood pos={x},0.2,0.7 scale=0.45,0.05,0.5\nobj Chair{i}_Base mesh=box mat=wood pos={x},0,0.21 scale=0.4,0.4,0.42\n");
    }
    let numbered = check(&scene(&t), ".");
    let one = |f: &Finding| {
        let rm = f.fix.iter().find(|l| l.starts_with("rm ")).unwrap();
        let mut n: Vec<&str> = rm.split_whitespace().skip(1).map(|w| &w[..6]).collect();
        n.dedup();
        n.len()
    };
    let swaps: Vec<&Finding> = numbered
        .findings
        .iter()
        .filter(|f| f.rule == "simple-object")
        .collect();
    assert!(!swaps.is_empty(), "{}", numbered.text());
    for f in swaps {
        assert_eq!(one(f), 1, "one model, one chair: {:?}", f.fix);
    }
    // without numbers nobody can tell them apart: no offer
    let plain = (0..5).fold(t, |t, i| {
        t.replace(
            &format!("Chair{i}_"),
            &format!("Chair_{}_", (b'a' + i as u8) as char),
        )
    });
    let r = check(&scene(&plain), ".");
    assert!(find(&r, "simple-object").is_none(), "{}", r.text());

    let s = scene("mat wood base=0.3,0.2,0.1 rough=0.4\nobj Crate1 mesh=box mat=wood pos=0,-1,0.3 scale=0.6,0.6,0.6\nobj Crate2 mesh=box mat=wood pos=0,-1,0.9 scale=0.6,0.6,0.6\n");
    let r = check(&s, ".");
    for f in r.findings.iter().filter(|f| f.rule == "simple-object") {
        assert!(
            !f.fix.last().unwrap().contains("Crate1 Crate2"),
            "{:?}",
            f.fix
        );
    }
}

/// Finding 26: a tinted pane stays a pane.
#[test]
fn another_colour_keeps_the_opacity() {
    let s = scene("mat smoked base=0,0,0,0.6 rough=0.1 alpha=blend\nmesh pane plane size=1.5\nobj Pane mesh=pane mat=smoked pos=0,-1,1 rot=90,0,0\n");
    let r = check(&s, ".");
    let f = find(&r, "pure-colour").unwrap_or_else(|| panic!("{}", r.text()));
    let t = apply(&s, &f.fix).unwrap();
    let m = t.materials.iter().find(|m| m.name == "smoked").unwrap();
    assert!(
        m.base[0] > 0.02 && (m.base[3] - 0.6).abs() < 1e-3,
        "{:?}",
        m.base
    );
}

/// Finding 47: the time a check takes grows with the number of keyed objects, not with its square.
#[test]
fn many_keyed_objects_are_checked_quickly() {
    let film = |n: usize| {
        let mut t = String::from("clip M\n");
        for i in 0..n {
            t += &format!(
                "obj Bit{i} mesh=box mat=paint pos={},{},0.1 scale=0.02,0.02,0.02\n",
                i % 100,
                i / 100
            );
        }
        for i in 0..n {
            t += &format!("track M Bit{i}.pos linear 1:0,0,0.1 20:0.3,0,0.1 40:0.5,0,0.2 60:0.1,0,0.1 80:0.2,0,0.1 96:0,0,0.1\n");
        }
        let s = scene(&t);
        let at = std::time::Instant::now();
        check(&s, ".");
        at.elapsed().as_secs_f32()
    };
    // The best of three, on films that take a tenth of a second and more: 2000 objects take 7 ms,
    // and on a busy machine one hiccup made that look like the square. Four times as many objects
    // take 4 times as long, or 16 times when it grows with the square.
    let best = |n: usize| (0..3).map(|_| film(n)).fold(f32::MAX, f32::min);
    let (few, many) = (best(7000), best(28_000));
    assert!(many < 8.0 * few, "{few} s for 7000, {many} s for 28,000");
}

//! The look library: every look parses, has a full card, passes the check, and goes onto other people's scenes.
use kiln_check::looks::{card, find, find_text, get, use_look, without, LOOKS};
use kiln_check::{apply, check, tokens};
use kiln_ir::{ObjKind, Scene};
use kiln_oracle::MeshCache;

fn parse(t: &str) -> Scene {
    kiln_lang::parse(t).unwrap_or_else(|e| panic!("{e:?}\n{t}"))
}

fn programs_compile(s: &Scene, what: &str) {
    for m in &s.materials {
        if let Some(p) = m.extras.get("jolteon_shader").and_then(|x| x.as_str()) {
            if let Err(e) = jolteon_ir::shader::compile(p) {
                panic!("{what}: {}: {e}\n{p}", m.name);
            }
        }
    }
}

#[test]
fn cards_are_full_and_short() {
    assert_eq!(LOOKS.len(), 12);
    for l in LOOKS.iter() {
        for t in [l.title, l.find, l.keep, l.change, l.check, l.risk] {
            assert!(!t.is_empty(), "{}: a part of the card is missing", l.name);
        }
        assert!(
            l.check.starts_with('f') && !l.without.is_empty() && !l.technique.is_empty(),
            "{}",
            l.name
        );
        let n = tokens(&card(l.name).unwrap());
        assert!(n <= 200, "{}: card {n} tokens", l.name);
    }
}

#[test]
fn looks_parse_and_pass_the_check() {
    for l in LOOKS.iter() {
        let s = parse(l.scene);
        assert!(
            s.extras.get("style").and_then(|x| x.as_str()).is_some(),
            "{}",
            l.name
        );
        programs_compile(&s, l.name);
        let r = check(&s, ".");
        assert!(r.findings.is_empty(), "{}: {}", l.name, r.text());
        let off = apply(&s, &l.without).unwrap_or_else(|e| panic!("{} without: {e}", l.name));
        assert_ne!(kiln_lang::print(&off), kiln_lang::print(&s), "{}", l.name);
    }
}

#[test]
fn find_gives_three_in_few_tokens() {
    for (ask, want) in [
        ("perfume bottle on steel", "studio-metal"),
        ("glass of water in front of a window", "glass-table"),
        ("cyberpunk street at night, wet", "neon-night"),
        ("sunset over a farm", "golden-hour"),
        ("foggy forest", "misty-morning"),
        ("plasticine animal stop motion", "clay"),
        ("collage of paper layers", "paper-cut"),
        ("anime character", "toon"),
        ("retro comic print", "halftone"),
        ("technical drawing of an engine", "blueprint"),
        ("shadow on the wall shows something else", "shadow-picture"),
        ("warm living room in the evening", "cosy-interior"),
    ] {
        assert_eq!(find(ask)[0].name, want, "{ask}");
        let t = find_text(ask);
        assert_eq!(t.lines().count(), 4);
        assert!(tokens(&t) <= 120, "{} tokens: {t}", tokens(&t));
    }
    assert!(get("cartoon").unwrap_err().contains("toon"));
}

/// Somebody's scene: other size, place and camera side than any look.
const THEIRS: &str = r#"kiln 1
scene theirs
timeline fps=24 frames=1..24
render mode=blender
world color=0.5,0.5,0.5
mat grey base=0.4,0.4,0.42 rough=0.5 x={"note":"mine"}
mat red base=0.7,0.1,0.08 rough=0.4
mat glow base=1,1,1 emit=1,0.8,0.5 emit_strength=5
mesh floor plane size=200
mesh box cube size=4
mesh can cylinder r=1 depth=5 verts=64
mesh ball sphere r=1 seg=64 rings=32
obj Floor mesh=floor mat=grey pos=30,10,0
obj Tower mesh=box mat=red pos=30,10,2 rot=0,0,33
obj "Tilted can" mesh=can mat=red pos=35,9,2.4 rot=20,35,10
obj Lamp mesh=ball mat=glow pos=27,7,1
light Old sun strength=3 rot=40,0,20
cam C lens=50 pos=52,18,9 rot=75,0,110
"#;

#[test]
fn every_look_goes_onto_another_scene() {
    let s = parse(THEIRS);
    for l in LOOKS.iter() {
        let mut cache = MeshCache::new(".");
        let lines =
            use_look(l.name, &s, &mut cache, None).unwrap_or_else(|e| panic!("{}: {e}", l.name));
        let t =
            apply(&s, &lines).unwrap_or_else(|e| panic!("{}: {e}\n{}", l.name, lines.join("\n")));
        programs_compile(&t, l.name);
        // their objects stay theirs: same names, places and meshes; only lamps are added
        for o in &s.objects {
            let n = t
                .objects
                .iter()
                .find(|x| x.name == o.name)
                .unwrap_or_else(|| panic!("{} lost {}", l.name, o.name));
            assert_eq!(n.xf, o.xf, "{}: {} moved", l.name, o.name);
        }
        let new: Vec<&str> = t
            .objects
            .iter()
            .filter(|o| s.objects.iter().all(|x| x.name != o.name))
            .map(|o| o.name.as_str())
            .collect();
        assert!(
            new.iter().all(|n| n.starts_with("Look")),
            "{}: {new:?}",
            l.name
        );
        assert_eq!(t.meshes.len(), s.meshes.len());
        // a lamp of the look stands about as far away as its own scene is larger
        for o in t.objects.iter().filter(|o| o.name.starts_with("Look")) {
            if let ObjKind::Light(k) = &o.kind {
                if k.kind != kiln_ir::LightKind::Sun {
                    let d = ((o.xf.pos[0] - 31.0).powi(2) + (o.xf.pos[1] - 9.5).powi(2)).sqrt();
                    assert!(d < 60.0, "{}: {} is {d} m away", l.name, o.name);
                }
            }
        }
        // twice is the same as once
        let again = use_look(l.name, &t, &mut cache, None).unwrap();
        let u = apply(&t, &again).unwrap();
        assert_eq!(u.objects.len(), t.objects.len(), "{}", l.name);
        assert!(without(l.name, &t).is_ok());
    }
}

/// A look brings its own light: neither a real sky nor a sun of the scene shines on a neon night or into a studio.
#[test]
fn daylight_makes_way_for_a_look() {
    let sky = "world sky=true clouds=few color=0.5,0.5,0.5";
    let s = parse(&THEIRS.replace("world color=0.5,0.5,0.5", sky));
    assert!(s.world.sky.is_some());
    for l in LOOKS.iter() {
        let lines = use_look(l.name, &s, &mut MeshCache::new("."), None).unwrap();
        let t = apply(&s, &lines).unwrap_or_else(|e| panic!("{}: {e}", l.name));
        assert!(t.world.sky.is_none(), "{}: {lines:?}", l.name);
        let old = t.objects.iter().find(|o| o.name == "Old").unwrap();
        assert!(!old.visible, "{}: {lines:?}", l.name);
    }
}

#[test]
fn a_look_needs_a_camera() {
    let s = parse("kiln 1\nscene s\nmesh b cube\nobj B mesh=b\n");
    let e = use_look("toon", &s, &mut MeshCache::new("."), None).unwrap_err();
    assert!(e.contains("camera"), "{e}");
}

/// In a room lamps stay inside the walls, a sun finds the window, night takes the daylight away and keeps the lamps.
#[test]
fn looks_fit_indoors() {
    let wall = |name: &str, p: &str, s: &str| {
        format!("obj {name} mesh=unit mat=paint pos={p} scale={s}\n")
    };
    let room = |window: bool| {
        let mut t = String::from("kiln 1\nscene room\nmat paint base=0.7,0.68,0.62 rough=0.9\nmat red base=0.4,0.08,0.06 rough=0.7\nmesh unit cube size=1\n");
        t += &wall("Floor", "0,0,-0.05", "6,6,0.1");
        t += &wall("Ceiling", "0,0,2.65", "6,6,0.1");
        t += &wall("Left", "-3,0,1.3", "0.1,6,2.8");
        t += &wall("Front", "0,-3,1.3", "6,0.1,2.8");
        t += &wall("Back", "0,3,1.3", "6,0.1,2.8");
        if window {
            t += &wall("Right1", "3,-2,1.3", "0.1,2,2.8");
            t += &wall("Right2", "3,2,1.3", "0.1,2,2.8");
        } else {
            t += &wall("Right", "3,0,1.3", "0.1,6,2.8");
        }
        t += "obj Seat mesh=unit mat=red pos=0,1,0.4 scale=0.9,0.9,0.8 rot=0,0,15\nlight Sun sun strength=5 rot=50,0,70\nlight Lamp point power=30 pos=-1.5,2,1.5\ncam C lens=28 pos=0,-2.7,1.4 rot=82,0,0\n";
        parse(&t)
    };
    let go =
        |name: &str, window: bool| use_look(name, &room(window), &mut MeshCache::new("."), None);
    let nums = |l: &str, k: &str| -> Vec<f32> {
        let t = l.split(' ').find_map(|w| w.strip_prefix(k)).expect("key");
        t.split(',').map(|x| x.parse().unwrap()).collect()
    };
    for l in go("clay", true)
        .unwrap()
        .iter()
        .filter(|l| l.starts_with("light Look"))
    {
        let p = nums(l, "pos=");
        assert!(p[0].abs() < 2.95 && p[1].abs() < 2.95 && p[2] < 2.6, "{l}");
    }
    let sun = go("golden-hour", true).unwrap();
    let sun = sun.iter().find(|l| l.starts_with("light LookSun")).unwrap();
    // from +x: light that travels to -x has rz near 90
    assert!((nums(sun, "rot=")[2] - 90.0).abs() <= 45.0, "{sun}");
    assert!(go("golden-hour", false)
        .unwrap_err()
        .contains("cosy-interior"));
    let night = go("cosy-interior", true).unwrap();
    assert!(
        night.contains(&"light Sun hide=on".to_string()),
        "{night:?}"
    );
    assert!(
        !night
            .iter()
            .any(|l| l == "light Lamp hide=on" || l.starts_with("light LookBulb")),
        "{night:?}"
    );
}

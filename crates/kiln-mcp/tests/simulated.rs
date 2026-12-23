//! An agent that has never seen Kiln finds physics and particles through the help index, uses them and reads what
//! happened: no example here comes from outside the server's own answers.
use kiln_mcp::{topics, Config, Server};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn start(name: &str) -> (Server, PathBuf) {
    let dir = std::env::temp_dir().join(format!("kiln-sim-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Server::new(Config::stub(dir.clone(), 0));
    ask(&mut s, "scene", json!({"open": "new.kiln"}));
    (s, dir)
}

fn ask(s: &mut Server, tool: &str, a: Value) -> String {
    let (t, err) = s.call(tool, &a);
    assert!(!err, "{a}: {t}");
    t
}

fn help(s: &mut Server, sel: &str) -> String {
    ask(s, "inspect", json!({"what": "help", "sel": sel}))
}

/// Tokens, about: words up to 6 letters and every sign count one.
fn tokens(t: &str) -> usize {
    let mut n = 0;
    for w in t.split_whitespace() {
        for p in w.split_inclusive(|c: char| !c.is_alphanumeric()) {
            let l = p.trim_end_matches(|c: char| !c.is_alphanumeric()).len();
            n += l.div_ceil(6) + usize::from(l < p.len());
        }
    }
    n
}

/// Every word a line of the language can start with has a topic, and the index names it.
#[test]
fn every_line_word_has_a_topic() {
    let g = kiln_lang::gbnf_generate();
    let l = g.lines().find(|l| l.starts_with("stmt ::= ")).unwrap();
    let words = l["stmt ::= ".len()..]
        .split(" | ")
        .map(|w| w.trim_start_matches("st-").to_string());
    let edit = ["add", "import", "key", "rm", "undo"];
    let words: Vec<String> = words
        .chain(kiln_lang::seq::SEQ_KEYWORDS.map(String::from))
        .chain(edit.map(String::from))
        .collect();
    assert!(words.len() > 35, "{words:?}");
    let index: BTreeSet<&str> = topics::INDEX.iter().flat_map(|x| x.1.split(' ')).collect();
    let shown = kiln_mcp::tools::help(None);
    for w in &words {
        assert!(index.contains(w.as_str()), "'{w}' is not in topics::INDEX");
        assert!(shown.contains(&format!(" {w}")), "'{w}' is not shown");
    }
    for w in &index {
        let t = kiln_mcp::tools::help(Some(w));
        assert!(!t.starts_with("no help topic"), "'{w}' has no topic");
    }
    // the kinds a word takes are in its topic
    let has = |w: &str, kinds: &[&str]| {
        let t = topics::text(topics::find(w).unwrap());
        for k in kinds {
            assert!(t.contains(k), "{w}: no {k} in {t}");
        }
    };
    has("move", &kiln_ir::moves::MoveKind::NAMES);
    has("body", &kiln_ir::phys::BodyKind::NAMES);
    has("cloth", &kiln_ir::phys::Fabric::NAMES);
    has("joint", &kiln_ir::phys::JointKind::NAMES);
    has("force", &kiln_ir::particles::ForceKind::NAMES);
    let presets: Vec<&str> = kiln_mcp::presets::PRESETS.iter().map(|p| p.name).collect();
    has("presets", &presets);
}

/// The examples run as they are in a new scene, and no topic is long.
#[test]
fn every_example_runs() {
    let long: Vec<String> = topics::TOPICS
        .iter()
        .map(|t| (t.names[0], tokens(t.about) + tokens(t.example)))
        .filter(|t| t.1 > 125)
        .map(|(name, n)| format!("{name}: {n} tokens"))
        .collect();
    assert!(long.is_empty(), "{long:?}");
    for t in topics::TOPICS {
        if t.example.is_empty() {
            continue;
        }
        let (mut s, dir) = start(&format!("ex-{}", t.names[0]));
        let r = ask(&mut s, "edit", json!({"kiln": t.example}));
        // `try` shows and changes nothing
        let good = if t.names[0] == "try" {
            "2 versions"
        } else {
            "ok rev 1"
        };
        assert!(r.starts_with(good), "{}: {r}", t.names[0]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    let mut seen = BTreeSet::new();
    for n in topics::TOPICS.iter().flat_map(|t| t.names) {
        assert!(seen.insert(n), "'{n}' is a name of two topics");
    }
}

/// `f1 pos=0,0,1.5 ..` -> the heights.
fn heights(line: &str) -> Vec<f64> {
    let mut z = 0.0;
    let at = |p: &str| {
        let v = p.split_whitespace().find_map(|w| w.strip_prefix("pos="))?;
        v.split(',').nth(2)?.parse().ok()
    };
    line.split(" | ")
        .map(|p| {
            z = at(p).unwrap_or(z);
            z
        })
        .collect()
}

#[test]
fn physics_is_found_in_the_index_and_read_back() {
    let (mut s, dir) = start("ball");
    let index = ask(&mut s, "inspect", json!({"what": "help"}));
    let l = index
        .lines()
        .find(|l| l.starts_with("simulated: "))
        .unwrap();
    for w in ["physics", "body", "cloth", "joint", "wind", "particles"] {
        assert!(l.split(' ').any(|x| x == w), "{l}");
        assert!(help(&mut s, w).contains(&format!("{w}: ")));
    }
    // the example of the topic, as it is: a ball falls on a floor
    let t = help(&mut s, "body");
    let ex = t.split_once("example:\n").unwrap().1;
    let ex = ex.split("\nmore keys").next().unwrap();
    ask(
        &mut s,
        "edit",
        json!({"kiln": format!("timeline fps=24 frames=1..48\nmesh top cube size=0.5\nobj Table mesh=top pos=0,0,0.25\nbody Table passive\n{ex}")}),
    );
    let a = json!({"frames": "1,8,16,30,48", "sel": "Ball,Floor"});
    let t = ask(&mut s, "inspect", a.clone());
    let ball = t.lines().find(|l| l.contains("Ball")).unwrap();
    let z = heights(ball);
    assert_eq!(z.len(), 5, "{t}");
    assert!((z[0] - 1.5).abs() < 0.01 && z[1] < 1.35, "{t}");
    assert!(z.iter().all(|z| *z > 0.55), "never through the table: {t}");
    assert!(z[4] < 0.9, "{t}");
    assert!(
        t.lines()
            .any(|l| l.contains("Floor") && l.contains("static")),
        "{t}"
    );
    assert_eq!(ask(&mut s, "inspect", a), t, "the same again");
    // where it stands, from the bake too
    let t = ask(
        &mut s,
        "inspect",
        json!({"what": "contacts", "frames": "1,48", "sel": "Ball"}),
    );
    assert!(
        t.contains("f1 floats 0.9") || t.contains("f1 floats"),
        "{t}"
    );
    // without frames it says how to see it, not that it stands still
    let t = ask(&mut s, "inspect", json!({"what": "anim", "sel": "Ball"}));
    assert!(t.contains("simulated: frames="), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cloth_joints_and_particles_are_read_from_the_bake() {
    let (mut s, dir) = start("cloth");
    ask(
        &mut s,
        "edit",
        json!({"kiln": "timeline fps=24 frames=1..24
mesh sheet plane size=1
obj Flag mesh=sheet pos=0,0,1.5 rot=90,0,0
cloth Flag silk pin=top detail=0.1
physics wind=0,6,0 frames=1..24
mesh door cube size=0.4
obj Door mesh=door pos=2,0,1
body Door active
joint Door hinge at=2,0,1.2 axis=1,0,0
particles Spray pos=-2,0,1 rate=100 life=0.5 vel=0,0,2 size=0.01"}),
    );
    let t = ask(&mut s, "inspect", json!({"frames": "1,24"}));
    let l = |n: &str| {
        t.lines()
            .find(|l| l.contains(n))
            .unwrap_or_else(|| panic!("{n}: {t}"))
    };
    let flag = l("Flag ");
    assert!(
        flag.contains("f1 c=0,0,1.5 size=1,0,1 | f24 c=") && !flag.contains("static"),
        "{flag}"
    );
    let far = flag
        .rsplit("size=")
        .next()
        .unwrap()
        .split(',')
        .nth(1)
        .unwrap();
    assert!(far.parse::<f64>().unwrap() > 0.05, "blown: {flag}");
    let door = l("Door ");
    assert!(
        door.contains("hinge to the world at f1 2,0,1.2 | f24 2,0,1.2"),
        "{door}"
    );
    let spray = l("Spray ");
    assert!(
        spray.contains(" alive x=-2") && spray.contains("| f24 50 alive"),
        "{spray}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_preset_comes_in_by_name() {
    let (mut s, dir) = start("rain");
    let l = ask(
        &mut s,
        "inspect",
        json!({"what": "assets", "sel": "particles"}),
    );
    // the effects, and what comes ready with Kiln
    let names: Vec<&str> = kiln_mcp::presets::PRESETS.iter().map(|p| p.name).chain(["campfire"]).collect();
    for w in &names {
        assert!(l.lines().any(|x| x.starts_with(&format!("{w}: "))), "no line for {w}: {l}");
    }
    let n = names.len();
    assert_eq!(
        l.lines().count(),
        n + 1,
        "one line each and how to use them: {l}"
    );
    ask(
        &mut s,
        "edit",
        json!({"kiln": "mesh top cube size=1\nmesh ground plane size=9\nobj Table mesh=top pos=0,0,0.5\nobj Ground mesh=ground\nobj Rain pos=0,0,0"}),
    );
    let t = ask(&mut s, "edit", json!({"kiln": "add preset=rain at=1,0,0"}));
    assert!(
        t.contains("preset rain: Rain2, Splash; solid for it (body): Ground, Table"),
        "{t}"
    );
    let file = std::fs::read_to_string(dir.join("new.kiln")).unwrap();
    for w in [
        "particles Rain2 from=box",
        "from=hit:Rain2",
        "body Table passive",
    ] {
        assert!(file.contains(w), "{w}: {file}");
    }
    assert!(
        !file.contains("Rock") && file.matches("\ncam ").count() == 1,
        "{file}"
    );
    let t = ask(
        &mut s,
        "render",
        json!({"mode": "fast", "frames": "1", "res": "320x180", "out": "a.png"}),
    );
    assert!(t.contains("a.png"), "{t}");
    // again under a name of its own; a wrong name lists them
    let t = ask(
        &mut s,
        "edit",
        json!({"kiln": "add preset=rain name=Shower"}),
    );
    assert!(t.contains("preset rain: Shower, Splash2"), "{t}");
    let (t, err) = s.call("edit", &json!({"kiln": "add preset=hail"}));
    assert!(
        err && t.contains("no preset 'hail'") && t.contains("rain|snow"),
        "{t}"
    );
    // beside a `code` block, and with the right line in an error
    let block = "code Row {\n  // three boxes\n  for i in 0..3 { box(pos=[i, 3, 0.5]) }\n}";
    ask(
        &mut s,
        "edit",
        json!({"kiln": format!("add preset=snow\n{block}\nobj Ground rot=0,0,5")}),
    );
    let (t, err) = s.call(
        "edit",
        &json!({"kiln": "add preset=embers\nobj Ground\nobj Ground wat=1"}),
    );
    assert!(err && t.starts_with("not in yet: 2 of 3 lines are good, held") && t.contains("at 3:"), "{t}");
    // fire is there, and the help leads to it
    for w in ["fire", "flames", "campfire", "vdb"] {
        let t = help(&mut s, w);
        assert!(
            t.contains("\nsmoke Fire ") && t.contains("preset=campfire") && t.contains(".vdb"),
            "{t}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Every effect stands where it was asked for and has particles there.
#[test]
fn every_preset_makes_particles() {
    let one = |p: &str| {
        let (mut s, dir) = start(&format!("p-{p}"));
        ask(
            &mut s,
            "edit",
            json!({"kiln": "timeline fps=30 frames=0..12\nmesh ground plane size=9\nobj Ground mesh=ground pos=100,0,0"}),
        );
        // where they are does not need the picture of a puff, which takes a minute to draw in a debug build
        let puffs = dir.join(".kiln-cache/phys");
        std::fs::create_dir_all(&puffs).unwrap();
        std::fs::write(puffs.join("puffs-1.png"), []).unwrap();
        ask(
            &mut s,
            "edit",
            json!({"kiln": format!("add preset={p} at=100,0,0")}),
        );
        let t = ask(&mut s, "inspect", json!({"frames": "12"}));
        let alive: Vec<&str> = t.lines().filter(|l| l.contains(" alive x=")).collect();
        assert!(!alive.is_empty(), "{p}: {t}");
        for l in alive {
            let x = l
                .split(" alive x=")
                .nth(1)
                .unwrap()
                .split_once("..")
                .unwrap()
                .0;
            assert!(
                (60.0..140.0).contains(&x.parse::<f64>().unwrap()),
                "{p}: {l}"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    };
    std::thread::scope(|s| {
        for p in kiln_mcp::presets::PRESETS {
            s.spawn(|| {
                let t = std::time::Instant::now();
                one(p.name);
                eprintln!("{} {:.1} s", p.name, t.elapsed().as_secs_f64());
            });
        }
    });
}

/// A ball rolls off to the side: numbers for every asked frame, and the edit that lets it go says so.
#[test]
fn a_body_that_rolls_out_of_the_picture_is_named() {
    let (mut s, dir) = start("out");
    let scene = "timeline fps=24 frames=1..72
cam Cam lens=50 pos=0,-6,1 rot=85,0,0
mesh ball sphere r=0.2
mesh ground plane size=40
obj Floor mesh=ground
obj Ball mesh=ball pos=0,0,0.2
body Floor passive
body Ball active vel=2,0,0";
    let t = ask(&mut s, "edit", json!({"kiln": scene}));
    let out = |t: &str| {
        let l = t
            .lines()
            .find(|l| l.contains("! Ball leaves the frame at f"));
        l.map(str::to_string)
    };
    let l = out(&t).unwrap_or_else(|| panic!("{t}"));
    assert!(
        l.contains("at the right") && l.contains("(move Cam look of=Ball)"),
        "{l}"
    );
    // nothing about the floor the camera stands on
    assert!(!t.contains("! Floor"), "{t}");
    let f: i32 = l
        .split("at f")
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!((20..60).contains(&f), "{l}");
    // said once
    let t = ask(
        &mut s,
        "edit",
        json!({"kiln": "mat Red base=0.6,0.05,0.03"}),
    );
    assert_eq!(out(&t), None, "{t}");
    let a = json!({"what": "frame,contacts", "frames": "1,24,72"});
    let t = ask(&mut s, "inspect", a.clone());
    assert_eq!(out(&t), Some(l), "{t}");
    let ball = t.lines().find(|l| l.starts_with("Ball ")).unwrap();
    assert!(
        ball.contains("f1 frame=")
            && ball.contains("| f24 frame=")
            && ball.contains("| f72 out of frame (R)"),
        "{t}"
    );
    let subject = t.lines().find(|l| l.starts_with("subject Ball: ")).unwrap();
    assert!(
        subject.contains("f1 c=50,") && subject.contains("| f72 out of frame"),
        "{t}"
    );
    // the ground needs nothing below it
    assert!(!t.contains("nothing below"), "{t}");
    // the same check under the name the help gives it
    let t = ask(
        &mut s,
        "inspect",
        json!({"what": "subject", "frames": "1,24"}),
    );
    assert!(t.contains("subject Ball: f1 c=50,"), "{t}");
    // a camera that follows keeps it
    let t = ask(&mut s, "edit", json!({"kiln": "move Cam look of=Ball"}));
    assert_eq!(out(&t), None, "{t}");
    let t = ask(&mut s, "inspect", a.clone());
    assert!(out(&t).is_none() && !t.contains("out of frame"), "{t}");
    // so does one that a constraint turns
    ask(&mut s, "edit", json!({"kiln": "rm move Cam"}));
    ask(
        &mut s,
        "edit",
        json!({"kiln": "con Cam track_to target=Ball track=-z up=y"}),
    );
    let t = ask(&mut s, "inspect", a);
    assert!(out(&t).is_none() && !t.contains("out of frame"), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Keys do it too, without a simulation; what the camera leaves behind on purpose is not listed thing by thing.
#[test]
fn framing_follows_keys_and_the_camera() {
    let (mut s, dir) = start("keys");
    let scene = "timeline fps=24 frames=1..48
cam Cam lens=50 pos=0,-6,1 rot=85,0,0
mesh box cube size=0.4
mesh ground plane size=40
obj Floor mesh=ground
obj Car mesh=box pos=0,0,0.2
clip Go
track Go Car.pos linear 1:0,0,0.2 48:9,0,0.2";
    ask(&mut s, "edit", json!({"kiln": scene}));
    let a = json!({"what": "frame", "frames": "1,48"});
    let t = ask(&mut s, "inspect", a.clone());
    assert!(
        t.contains("! Car leaves the frame at f") && t.contains("| f48 out of frame"),
        "{t}"
    );
    ask(&mut s, "edit", json!({"kiln": "rm Go"}));
    let t = ask(&mut s, "inspect", a);
    assert!(!t.contains("leaves the frame"), "{t}");
    let car = t.lines().find(|l| l.starts_with("Car ")).unwrap();
    assert!(!car.contains("f48"), "the same at both, said once: {car}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Every word the help lists as a check answers.
#[test]
fn every_check_in_the_help_answers() {
    let (mut s, dir) = start("words");
    ask(
        &mut s,
        "edit",
        json!({"kiln": "mesh b cube size=1\nobj Box mesh=b\ncam Cam pos=0,-6,1 rot=85,0,0"}),
    );
    let t = help(&mut s, "").replace("(inspect", "\n");
    let l = t
        .split("what= topics: ")
        .nth(1)
        .unwrap()
        .lines()
        .next()
        .unwrap();
    assert!(l.contains("subject") && l.contains("bbox"), "{l}");
    for w in l.split_whitespace() {
        let (t, _) = s.call("inspect", &json!({"what": w}));
        assert!(!t.contains("unknown check"), "{w}: {t}");
    }
    let (t, err) = s.call("inspect", &json!({"what": "blob"}));
    assert!(err && t.contains("unknown check"), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `add preset=` in a scene that has bodies, rigs and constraints: the scene can still be simulated.
#[test]
fn a_preset_leaves_bodies_and_rigs_alone() {
    let (mut s, dir) = start("solid");
    ask(
        &mut s,
        "edit",
        json!({"kiln": "timeline fps=24 frames=1..8
mesh c cube size=0.5
mesh g plane size=9
obj Ground mesh=g
obj Sofa
obj Seat mesh=c parent=Sofa
obj Back mesh=c pos=0,0.4,0.3 parent=Sofa
body Sofa passive
obj Crate mesh=c pos=1.5,0,2
obj Label mesh=c scale=0.2 parent=Crate
body Crate active
obj Rig
bone Rig.arm head=0,0,1 tail=0,0,0.6
obj Hat mesh=c pos=0,0,1 parent=Rig bone=arm
obj Pin mesh=c parent=Hat
obj Mark pos=1,0,1
obj Eye mesh=c pos=-1,0,1
con Eye track_to target=Mark"}),
    );
    let t = ask(&mut s, "edit", json!({"kiln": "add preset=snow"}));
    assert!(t.contains("solid for it (body): Ground;"), "{t}");
    assert!(
        t.contains("wind for the whole scene, cloth too: `physics wind="),
        "{t}"
    );
    let file = std::fs::read_to_string(dir.join("new.kiln")).unwrap();
    assert_eq!(file.matches("\nbody ").count(), 3, "{file}");
    ask(
        &mut s,
        "inspect",
        json!({"frames": "1,8", "sel": "Crate,Label"}),
    );
    // a scene that a body line has broken before stays the user's to correct; one that works is not broken by a preset
    ask(
        &mut s,
        "edit",
        json!({"kiln": "obj Empty\nbody Empty passive"}),
    );
    ask(&mut s, "edit", json!({"kiln": "add preset=dust"}));
    ask(&mut s, "edit", json!({"kiln": "rm body Empty"}));
    let (t, err) = s.call(
        "edit",
        &json!({"kiln": "body Empty passive\nadd preset=embers"}),
    );
    assert!(
        err && t.starts_with("not in yet: 1 of 2 lines are good, held") && t.contains("cannot be simulated") && t.contains("no visible mesh"),
        "{t}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The lines before `add preset=` in the same edit count as if they had been sent before.
#[test]
fn a_preset_sees_its_own_edit() {
    let (mut s, dir) = start("same");
    let t = ask(
        &mut s,
        "edit",
        json!({"kiln": "physics wind=3,0,0
mesh ground plane size=9
obj Ground mesh=ground
obj Floor mesh=ground pos=0,0,-0.1
body Floor passive bounce=0.4
mat Bird base=1,0,0
add preset=leaves
add preset=flock
body Ground passive friction=0.9"}),
    );
    assert!(t.contains("solid for it (body): Ground"), "{t}");
    let file = std::fs::read_to_string(dir.join("new.kiln")).unwrap();
    assert!(file.contains("physics wind=3,0,0\n"), "{file}");
    assert_eq!(file.matches("\nphysics ").count(), 1, "{file}");
    assert_eq!(file.matches("\nbody ").count(), 2, "{file}");
    assert!(file.contains("body Ground passive friction=0.9"), "{file}");
    assert!(
        file.contains("mat Bird base=1,0,0\n") && file.contains("mat Bird2 "),
        "{file}"
    );
    // a wrong line is named, not the preset
    let (t, err) = s.call("edit", &json!({"kiln": "obj Floor wat=1\nadd preset=rain"}));
    assert!(err && t.starts_with("not in yet: 1 of 2 lines are good, held") && t.contains("at 1:"), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

const FALLS: &str = "timeline fps=24 frames=1..48
mesh top cube size=0.5
mesh ball sphere r=0.1
mesh far cube size=0.3
obj Table mesh=top pos=0,0,0.25
obj Ball mesh=ball pos=0,0,1.5
obj Far mesh=far pos=3,0,0.15
body Table passive
body Ball active mass=0.5 bounce=0";

/// Support at the asked frame is after the simulation, for one frame and for several at rest.
#[test]
fn contacts_at_one_frame_are_baked() {
    let (mut s, dir) = start("rest");
    ask(&mut s, "edit", json!({"kiln": FALLS}));
    for f in ["48", "40,44,48"] {
        let a = json!({"what": "contacts", "frames": f, "sel": "Ball"});
        let t = ask(&mut s, "inspect", a);
        assert!(t.contains("on Table") && !t.contains("floats"), "{f}: {t}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A thing on a posed bone stands where the bone is, with or without something simulated in the scene.
#[test]
fn rigs_are_posed_in_a_simulated_scene() {
    let read = |name: &str, more: &str| {
        let (mut s, dir) = start(name);
        let rig = "timeline fps=24 frames=1..24
mesh c cube size=0.2
mesh g plane size=9
obj Ground mesh=g
obj Rig
bone Rig.arm head=0,0,1 tail=0,0.6,1
obj Hat mesh=c pos=0,0,0.2 parent=Rig bone=arm
pose Rig.arm rot=0,0,0 frame=1
pose Rig.arm rot=-60,0,0 frame=24";
        ask(&mut s, "edit", json!({"kiln": format!("{rig}\n{more}")}));
        let a = json!({"what": "contacts", "frames": "1,24", "sel": "Hat"});
        let t = ask(&mut s, "inspect", a);
        std::fs::remove_dir_all(&dir).unwrap();
        t.lines()
            .find(|l| l.starts_with("Hat"))
            .unwrap()
            .to_string()
    };
    let plain = read("rig-a", "");
    assert!(plain.contains(" | f24 "), "{plain}");
    let ball =
        "mesh b sphere r=0.1\nobj Ball mesh=b pos=3,0,2\nbody Ball active\nbody Ground passive";
    assert_eq!(read("rig-b", ball), plain);
}

/// The simulation runs when the answer needs it, and what it does not move is answered without it.
#[test]
fn only_what_is_simulated_waits_for_the_simulation() {
    let dir = std::env::temp_dir().join(format!("kiln-sim-wait-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut c = Config::stub(dir.clone(), 0);
    c.sim_wait = std::time::Duration::from_millis(1);
    let mut s = Server::new(c);
    ask(&mut s, "scene", json!({"open": "new.kiln"}));
    ask(
        &mut s,
        "edit",
        json!({"kiln": "timeline fps=24 frames=1..60
mesh sheet plane size=1
mesh c cube size=0.3
obj Flag mesh=sheet pos=0,0,1.5 rot=90,0,0
cloth Flag silk pin=top detail=0.04
physics wind=0,6,0
obj Box mesh=c pos=2,0,0.15
obj Knob mesh=c pos=0,0,0 parent=Flag"}),
    );
    let far = json!({"what": "anim", "frames": "1,24", "sel": "Box"});
    let t = ask(&mut s, "inspect", far);
    assert!(
        t.contains("Box static") && !t.contains("simulat"),
        "nothing was simulated for it: {t}"
    );
    // too long for this call: the others are answered, and it goes on
    let all = json!({"what": "anim", "frames": "1,24"});
    let t = ask(&mut s, "inspect", all.clone());
    assert!(
        t.contains("not simulated: still simulating")
            && t.contains("Box static")
            && t.contains("Flag not simulated")
            && t.contains("Knob not simulated"),
        "{t}"
    );
    let one = json!({"what": "anim", "frames": "1,24", "sel": "Flag"});
    let (t, err) = s.call("inspect", &one);
    assert!(err && t.contains("E_BUSY"), "{t}");
    let t0 = std::time::Instant::now();
    let t = loop {
        let (t, err) = s.call("inspect", &one);
        if !err {
            break t;
        }
        assert!(t.contains("still simulating"), "{t}");
        assert!(t0.elapsed().as_secs() < 300, "{t}");
        std::thread::park_timeout(std::time::Duration::from_millis(100));
    };
    assert!(t.contains("| f24 c="), "{t}");
    // a mistake in one body does not hide the others
    ask(
        &mut s,
        "edit",
        json!({"kiln": "obj Empty\nbody Empty active"}),
    );
    let t = loop {
        let t = ask(&mut s, "inspect", all.clone());
        if !t.contains("still simulating") {
            break t;
        }
        assert!(t0.elapsed().as_secs() < 300, "{t}");
        std::thread::park_timeout(std::time::Duration::from_millis(50));
    };
    assert!(
        t.contains("no visible mesh") && t.contains("Box static"),
        "{t}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Wind that does nothing is said once, when it starts to do nothing.
#[test]
fn wind_without_drag_is_said() {
    let (mut s, dir) = start("calm");
    let spray = "particles Spray pos=0,0,0.2 rate=300 life=1.5 vel=0,0,4 size=0.01";
    ask(&mut s, "edit", json!({"kiln": spray}));
    let t = ask(&mut s, "edit", json!({"kiln": "physics wind=3,0,0"}));
    assert!(t.contains("! particles Spray: the wind"), "{t}");
    let t = ask(&mut s, "edit", json!({"kiln": "obj A pos=1,0,0"}));
    assert!(!t.contains("the wind"), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Snow is an effect, and maybe a texture too: both are looked for.
#[test]
fn a_name_of_an_effect_asks_the_library_too() {
    let (mut s, dir) = start("lib");
    let t = ask(&mut s, "inspect", json!({"what": "assets", "sel": "snow"}));
    let all = ask(
        &mut s,
        "inspect",
        json!({"what": "assets", "sel": "particles"}),
    );
    assert!(t.starts_with("snow: ") && t.lines().count() > 2, "{t}");
    assert!(all.lines().last().unwrap().starts_with("use: "), "{all}");
    std::fs::remove_dir_all(&dir).unwrap();
}

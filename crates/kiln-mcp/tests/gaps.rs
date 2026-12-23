//! What the study of professional work found missing: names of things that code makes, simulated frames, lamps beside other
//! questions, the start lamp, and lines that do nothing without a word.
use kiln_mcp::{odd, project::new_scene, Config, Server};
use serde_json::{json, Value};

fn ask(s: &mut Server, tool: &str, a: Value) -> String {
    let (t, err) = s.call(tool, &a);
    assert!(!err, "{a}: {t}");
    t
}

fn edit(s: &mut Server, l: &str) -> String {
    ask(s, "edit", json!({"kiln": l}))
}

/// A new scene in a folder of its own.
fn start(name: &str) -> (Server, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("kiln-gaps-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // as an agent has it: with the presets of new things
    let mut s = Server::new(Config { looks: true, ..Config::stub(dir.clone(), 0) });
    ask(&mut s, "scene", json!({"open": "a.kiln"}));
    (s, dir)
}

fn file(dir: &std::path::Path) -> kiln_ir::Scene {
    kiln_lang::parse(&std::fs::read_to_string(dir.join("a.kiln")).unwrap()).unwrap()
}

fn line<'a>(t: &'a str, name: &str) -> &'a str {
    t.lines().find(|l| l.starts_with(&format!("{name} "))).unwrap_or_else(|| panic!("no line of {name}: {t}"))
}

/// The start lamp shines on the place of the first thing, and goes when a sun or a sky comes, unless somebody set it.
#[test]
fn the_start_lamp_makes_room() {
    let (mut s, dir) = start("lamp");
    edit(&mut s, "add part=cube name=Box at=0,0,0");
    let t = ask(&mut s, "inspect", json!({"what": "light"}));
    assert!(line(&t, "Key").contains("-> Box "), "{t}");
    let t = edit(&mut s, "light Sun sun strength=3 rot=50,0,30");
    assert!(t.contains("the start lamp Key is gone"), "{t}\n{}", std::fs::read_to_string(dir.join("a.kiln")).unwrap());
    assert!(file(&dir).objects.iter().all(|o| o.name != "Key"));
    // the line of the reply brings it back, and it stays
    edit(&mut s, odd::START);
    edit(&mut s, "obj Box pos=0,0,0.1");
    assert!(file(&dir).objects.iter().any(|o| o.name == "Key"));
    std::fs::remove_dir_all(&dir).unwrap();

    let (mut s, dir) = start("lamp2");
    let t = edit(&mut s, "light Key temp=4000\nlight Sun sun strength=3 rot=50,0,30");
    assert!(!t.contains("is gone") && file(&dir).objects.iter().any(|o| o.name == "Key"), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();

    let was = kiln_lang::parse(&new_scene("s")).unwrap();
    let mut sky = was.clone();
    sky.world.hdri = Some("sky.hdr".into());
    assert!(odd::start_lamp(&was, &mut sky, true).unwrap().starts_with("the sky picture lights"));
    // something hangs on it: it stays
    let mut held = kiln_lang::parse(&format!("{}obj Card parent=Key\nlight Sun sun strength=3\n", new_scene("s"))).unwrap();
    assert!(odd::start_lamp(&was, &mut held, true).is_none());
}

/// `aim=`, `focus=`, `sharp=` and `inst=` take the names of things that only a `code` block makes.
#[test]
fn what_code_makes_has_names() {
    let (mut s, dir) = start("code");
    edit(&mut s, "code Row { for i in 0..3 { box(pos=[i*2,0,0.5], size=1) } }\nlight Key pos=2,-4,0.5 aim=Row");
    let turned = |d: &std::path::Path, n: &str| file(d).objects.iter().find(|o| o.name == n).unwrap().xf.rot.map(f32::to_degrees);
    let near = |a: [f32; 3], b: [f32; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 0.1);
    let r = turned(&dir, "Key");
    assert!(near(r, [90.0, 0.0, 0.0]), "the middle of the row: {r:?}");
    // the same edit makes the block and names its things
    let t = edit(&mut s, "code Two { box(Left, pos=[-3,0,0.5], size=1); box(Right, pos=[9,0,0.5], size=1) }\n\
        cam Cam pos=9,-5,0.5 aim=Right focus=Right fstop=2");
    let s2 = file(&dir);
    let cam = s2.objects.iter().find_map(|o| if let kiln_ir::ObjKind::Camera(c) = &o.kind { Some(c) } else { None }).unwrap();
    assert!((cam.dof.as_ref().unwrap().focus - 4.5).abs() < 0.01, "{t}\n{:?}", cam.dof);
    assert!(t.contains("focus=4.5 m, the front of Right"), "{t}");
    let t = edit(&mut s, "mesh g plane size=4\nobj Field mesh=g\ngeo Field scatter on=Field inst=Left density=2");
    assert!(t.contains("geo Field: ") && !t.contains("geo Field: 0 "), "{t}");
    for bad in ["light Key aim=Lift", "cam Cam focus=Lift", "geo Field scatter on=Field inst=Lift density=2"] {
        assert!(s.call("edit", &json!({"kiln": bad})).1, "{bad}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `what=frame,contacts,light` answers all three; the lamps come after the things.
#[test]
fn lamps_beside_other_questions() {
    let (mut s, dir) = start("light");
    edit(&mut s, "add part=cube name=Hero at=0,0,0\nadd part=cube name=Other at=2,0,0");
    let one = ask(&mut s, "inspect", json!({"what": "frame,contacts", "sel": "Hero"}));
    let t = ask(&mut s, "inspect", json!({"what": "frame,contacts,light", "sel": "Hero"}));
    assert_eq!(line(&t, "Hero"), line(&one, "Hero"));
    assert!(line(&t, "Key").contains("-> Hero") && !t.contains("\nOther "), "{t}");
    let t = ask(&mut s, "inspect", json!({"what": "bbox,light"}));
    assert!(line(&t, "Other").contains("bb=") && line(&t, "Key").contains("power="), "{t}");
    let t = ask(&mut s, "inspect", json!({"what": "light", "sel": "Hero"}));
    assert!(!t.contains("\nHero ") && t.contains("\nKey "), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `frame=` shows a simulated thing where it is then, as `frames=` does.
#[test]
fn one_frame_is_simulated_too() {
    let (mut s, dir) = start("sim");
    edit(&mut s, "timeline fps=24 frames=1..24\nmesh ball sphere r=0.2 seg=8 rings=6\nobj Ball mesh=ball pos=0,0,3\n\
        body Ball active\nmesh g plane size=8\nobj Floor mesh=g\nbody Floor passive");
    let at = |t: &str| t.split("bb=").nth(1).unwrap_or_else(|| panic!("{t}")).split(' ').next().unwrap().to_string();
    let read = |s: &mut Server, a: Value| {
        let t = ask(s, "inspect", a);
        assert!(t.lines().next().unwrap().contains("fwd="), "a whole first line: {t}");
        line(&t, "Ball").to_string()
    };
    let (file, one) = (read(&mut s, json!({"sel": "Ball", "what": "bbox"})), read(&mut s, json!({"sel": "Ball", "what": "bbox", "frame": 12})));
    assert_ne!(at(&file), at(&one));
    let two = read(&mut s, json!({"sel": "Ball", "what": "bbox", "frames": "1,12"}));
    assert!(two.contains("f1 bb=") && two.contains(&format!("f12 bb={}", at(&one))), "{one}\n{two}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Lines that are allowed and do nothing are named, once.
#[test]
fn silent_nonsense_is_said() {
    let (mut s, dir) = start("odd");
    let mut says = |l: &str, want: &str| {
        let t = edit(&mut s, l);
        assert!(t.contains(want), "{l}\nwants {want}: {t}");
        let t = edit(&mut s, "mat Spare rough=0.5\nrm mat Spare\nextra n 1");
        assert!(!t.contains(want), "once: {t}");
        edit(&mut s, "rm extra n");
    };
    says("particles P from=box rate=10 life=2 hit=bounce", "hit= meets nothing");
    says("mesh cu cube\nobj B mesh=cu pos=0,0,2\nbody B passive\nkey B frame=1 pos=0,0,2\nkey B frame=20 pos=1,0,2", "`body B animated`");
    says("timeline fps=24 frames=1..96\ncam C2 pos=2,-3,1 rot=80,0,30\nshot one frames=1..40 cam=Cam\nshot two frames=30..60 cam=C2", "f30..40 are in the shots one and two: one is shown");
    says("shot two frames=60..96", "f41..59 are in no shot: Cam films them");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The first thing that moves opens the shutter; a drawn look and a scene that says so stay sharp.
#[test]
fn moving_things_have_motion_blur() {
    let ball = "timeline fps=24 frames=1..48\nmesh b sphere r=0.2\nobj B mesh=b pos=0,0,1";
    for (i, go) in [
        "key B frame=1 pos=0,0,1\nkey B frame=20 pos=1,0,1",
        "body B active",
        "particles P from=box rate=10 life=2",
        "code Go frame { B.pos = [sin(time), 0, 1] }",
    ].iter().enumerate() {
        let (mut s, dir) = start(&format!("blur{i}"));
        let t = edit(&mut s, ball);
        assert!(!t.contains("shutter"), "{t}");
        let (t, err) = s.call("edit", &json!({"kiln": go}));
        assert!(!err && t.contains("render shutter=0.5 is set"), "{go}: {t}");
        assert_eq!(file(&dir).render.shutter, 0.5);
        // off is off
        edit(&mut s, "render shutter=0");
        edit(&mut s, "obj B pos=0,0,1.1");
        assert_eq!(file(&dir).shutter(), 0.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    let (mut s, dir) = start("blur-toon");
    edit(&mut s, &format!("render look=toon\n{ball}"));
    let t = edit(&mut s, "key B frame=1 pos=0,0,1\nkey B frame=20 pos=1,0,1");
    assert!(!t.contains("shutter=0.5 is set"), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The ground and what the camera does not see need nothing below them; the horizon of a shifted camera is where it shows.
#[test]
fn helpers_and_the_ground_are_no_fault() {
    let (mut s, dir) = start("ground");
    let t = edit(&mut s, "mesh f plane size=6\nobj Floor mesh=f\nmesh c plane size=0.5\nobj Card mesh=c pos=1,0,2 camera=off\nadd part=cube name=Box at=0,0,1");
    assert!(!t.contains("! Floor") && !t.contains("Card floats") && t.contains("Box floats"), "{t}");
    let horizon = |s: &mut Server, l: &str| {
        edit(s, l);
        let t = ask(s, "inspect", json!({"what": "frame", "sel": "Box"}));
        t.split("horizon=").nth(1).unwrap().split('%').next().unwrap().parse::<f32>().unwrap()
    };
    assert!((horizon(&mut s, "cam Cam pos=0,-6,1 rot=90,0,0 shift=0,0") - 50.0).abs() < 1.0);
    // 0.2 of the width is 0.36 of the height at 16:9
    let h = horizon(&mut s, "cam Cam shift=0,0.2");
    assert!((h - 85.6).abs() < 1.0, "{h}");
    std::fs::remove_dir_all(&dir).unwrap();
}

//! An edit of a camera is answered with what it shows now; `render cam=` looks through any camera.
use kiln_mcp::tools::{Config, Server};
use serde_json::json;

fn server(scene: &str) -> (Server, std::path::PathBuf) {
    looking(scene, false)
}

fn looking(scene: &str, looks: bool) -> (Server, std::path::PathBuf) {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kiln-mcp-cams-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.kiln"), scene).unwrap();
    let mut s = Server::new(Config { looks, ..Config::stub(dir.clone(), 1) });
    let (t, bad) = s.call("scene", &json!({"open": "a.kiln"}));
    assert!(!bad, "{t}");
    (s, dir)
}

const YARD: &str = "kiln 1\nscene s\ntimeline fps=24 frames=0..24\nmesh m cube size=1\nmesh g plane size=30\nobj Ground mesh=g\n\
    obj Man mesh=m pos=0,0,0.9 scale=0.5,0.3,1.8\nobj Wall mesh=m pos=0,3,1 scale=6,0.2,2\nlight Day sun strength=3\ncam A pos=0,-6,1 rot=90,0,0\ncam B pos=5,0,1 rot=90,0,90\n";

#[test]
fn a_camera_edit_says_what_it_shows() {
    let (mut s, dir) = server(YARD);
    let mut edit = |k: &str| {
        let (t, bad) = s.call("edit", &json!({"kiln": k}));
        assert!(!bad, "{k}: {t}");
        t
    };
    let t = edit("cam A shot=portrait of=Man");
    let l = t.lines().find(|l| l.starts_with("A: portrait Man ")).unwrap_or_else(|| panic!("{t}"));
    assert!(["% high", "% seen", "85mm f/", "Man yes", "background blur"].iter().all(|w| l.contains(w)), "{l}");
    // its own keys win, the rest stays
    let t = edit("cam A lens=50 blur=none");
    assert!(t.contains("\nA: portrait Man ") && t.contains("; 50mm ") && !t.contains("f/"), "{t}");
    // the subject moved: the camera goes with it; the other camera is not mentioned
    let t = edit("obj Man pos=1,0,0.9");
    assert!(t.contains("\nA: ") && !t.contains("\nB: "), "{t}");
    // an edit that has nothing to do with cameras costs nothing
    assert!(!edit("obj Wall pos=0,4,1").contains("\nA: "));
    // placed by hand after all: it goes there, and keeps its aim, lens and blur
    let t = edit("cam A pos=2,-5,1.5");
    assert!(t.contains("\nA: Man ") && t.contains("; 50mm ") && !t.contains("keyed by a clip"), "{t}");
    let t = edit("cam A shot=full of=Man pos=0,-9,1");
    assert!(t.contains("A: shot= finds the place, so pos does nothing"), "{t}");
    // what goes wrong on the way
    let t = edit("move B pan by=170");
    assert!(t.lines().any(|l| l.starts_with("B f") && l.contains("is not in the picture")), "{t}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn keys_that_do_nothing_are_named_once() {
    let (mut s, dir) = server(YARD);
    let mut edit = |k: &str| s.call("edit", &json!({"kiln": k})).0;
    let t = edit("key Day frame=0 pos=0,0,3");
    assert!(t.contains("Day: its pos keys do nothing: a sun shines"), "{t}");
    assert!(!edit("obj Wall pos=0,5,1").contains("do nothing"));
    // W/m2 of a sun, degrees of a cone
    let t = edit("key Day frame=0 strength=3; key Day frame=24 strength=1");
    assert!(t.starts_with("ok "), "{t}");
    let t = s.call("scene", &json!({})).0;
    assert!(t.contains("Day.power linear 0:2049 24:683") || t.contains("Day.strength linear 0:3 24:1"), "{t}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn render_looks_through_the_camera_asked_for() {
    let (mut s, dir) = server(YARD);
    let (t, bad) = s.call("render", &json!({"mode": "fast", "cam": "B", "out": "b.png"}));
    assert!(!bad, "{t}");
    let (t, bad) = s.call("render", &json!({"mode": "fast", "cam": "C"}));
    assert!(bad && t.contains("cam=C: no such camera") && t.contains("A, B"), "{t}");
    let _ = std::fs::remove_dir_all(dir);
}

/// `look=realistic` used to focus on the mean of all mesh origins: here somewhere behind the wall.
#[test]
fn the_realistic_look_is_sharp_on_the_subject() {
    let far: String = (0..8).map(|i| format!("obj Tree{i} mesh=m pos={},40,2 scale=1,1,4\n", 3 * i - 10)).collect();
    let (mut s, dir) = looking(&format!("{YARD}{far}cam Mine pos=0,-6,1 rot=90,0,0 fstop=2 focus=3\n"), true);
    let (t, bad) = s.call("edit", &json!({"kiln": "render look=realistic"}));
    let l = t.lines().find(|l| l.starts_with("A: Man ")).unwrap_or_else(|| panic!("{t}"));
    assert!(!bad && l.contains(" f/5.6 ") && l.contains("Man yes"), "{t}");
    // the ids change with every edit; the word goes with the object
    let t = s.call("edit", &json!({"kiln": "mat First base=1,0,0\nobj A0 mesh=m pos=9,9,0"})).0;
    assert!(t.starts_with("ok"), "{t}");
    assert!(std::fs::read_to_string(dir.join("a.kiln")).unwrap().contains("fstop=5.6 focus="));
    // a thing that moves is followed
    let t = s.call("edit", &json!({"kiln": "key Man frame=0 pos=0,0,0.9; key Man frame=24 pos=0,2,0.9; cam E pos=0,-6,1 rot=90,0,0"})).0;
    assert!(t.starts_with("ok"), "{t}");
    let t = s.call("edit", &json!({"kiln": "render look=none"})).0 + &s.call("edit", &json!({"kiln": "render look=realistic"})).0;
    let k = std::fs::read_to_string(dir.join("a.kiln")).unwrap();
    assert!(k.lines().any(|l| l.starts_with("cam E") && l.contains("sharp=Man")), "{t}\n{k}");
    let t = s.call("edit", &json!({"kiln": "rm obj Man"})).0;
    assert!(t.starts_with("ok"), "{t}");
    assert!(!std::fs::read_to_string(dir.join("a.kiln")).unwrap().contains("sharp=Man"));
    // a camera with a blur of its own keeps it
    let k = std::fs::read_to_string(dir.join("a.kiln")).unwrap();
    assert!(k.lines().any(|l| l.starts_with("cam Mine") && l.contains("fstop=2") && l.contains("focus=3") && !l.contains("sharp")), "{k}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A shot of nothing is refused with its reason, a subject that walks out of a still picture is named, and so are the cameras
/// that are left out.
#[test]
fn a_reply_does_not_keep_quiet() {
    let (mut s, dir) = server("kiln 1\nscene s\ntimeline fps=24 frames=0..48\nmesh m cube size=1\nobj Man mesh=m pos=-12,0,0.9 scale=0.5,0.3,1.8\nobj Null pos=3,3,1\n");
    let mut edit = |k: &str| s.call("edit", &serde_json::json!({"kiln": k}));
    let (t, bad) = edit("cam N shot=portrait of=Null");
    assert!(bad && t.contains("cam N: Null has no mesh to film"), "{t}");
    assert!(!std::fs::read_to_string(dir.join("a.kiln")).unwrap_or_default().contains("cam N"), "{t}");
    edit("key Man frame=0 pos=-12,0,0.9; key Man frame=48 pos=12,0,0.9");
    let (t, bad) = edit("cam B shot=full of=Man side=front");
    assert!(!bad && t.contains("Man is not in the picture"), "{t}");
    let (t, _) = edit("cam C shot=full of=Man; cam D shot=wide of=Man; cam E shot=closeup of=Man; cam F shot=top of=Man");
    assert!(t.contains("+1 cameras left out (F)"), "{t}");
}

/// Every word of a camera or a light works, or the reply says why it does not.
#[test]
fn no_word_is_lost() {
    let (mut s, dir) = server(YARD);
    let file = dir.join("a.kiln");
    let line = |n: &str| std::fs::read_to_string(&file).unwrap().lines().find(|l| l.starts_with(n)).unwrap_or_default().to_string();
    let mut edit = |k: &str| s.call("edit", &json!({"kiln": k})).0;
    // the last word on the focus wins, and all of them come off again
    edit("cam A fstop=5.6 sharp=Man");
    let t = edit("cam A focus=2");
    assert!(t.contains(", sharp 1.51 to 2.95 m: Man no") && !line("cam A").contains("sharp="), "{t}");
    edit("cam A sharp=Man");
    assert!(line("cam A").contains("sharp=Man") && !line("cam A").contains("focus="), "{}", line("cam A"));
    edit("cam A focus_obj=Wall");
    assert!(line("cam A").contains("focus_obj=Wall") && !line("cam A").contains("sharp="), "{}", line("cam A"));
    edit("cam A focus_obj=none sharp=Man; key A frame=0 focus=3");
    assert!(edit("cam A sharp=none").starts_with("ok") && !line("cam A").contains("sharp="), "{}", line("cam A"));
    // a place by any name ends the shot
    for (word, z) in [("location=0,-9,1", "pos=0,-9,1"), ("pos+=0,0,1", "pos="), ("rotation=80,0,0", "rot=80,0,0"), ("rot+=0,0,5", "rot=")] {
        edit("cam B shot=full of=Man");
        let t = edit(&format!("cam B {word}"));
        assert!(t.starts_with("ok") && !t.contains("keyed by a clip"), "{word}: {t}");
        assert!(line("cam B").contains(z) && !line("cam B").contains("shot="), "{word}: {}", line("cam B"));
    }
    edit("cam B shot=full of=Man");
    let t = edit("key B frame=0 pos=0,-5,1; key B frame=24 pos=3,-5,1");
    assert!(t.contains("B: its pos keys do nothing: its shot finds the place"), "{t}");
    let t = edit("cam B fov=20");
    assert!(t.contains("; 102.08mm ") || t.contains("; 102mm ") || t.contains("; 102.1mm "), "{t}");
    let t = edit("cam A side=left of=Man");
    assert!(t.contains("does nothing without shot="), "{t}");
    // values that keys override
    edit("light K area power=50 size=1 pos=0,-2,3; key K frame=0 power=10; key K frame=24 power=90; key Man frame=0 vis=1");
    let t = edit("light K power=70");
    assert!(t.contains("! K: power keyed by a clip, which overrides this edit; change the keys"), "{t}");
    assert!(!edit("light K color=1,0,0").contains("overrides"));
    let t = edit("obj Man hide=true");
    assert!(t.contains("! Man: hide (vis) keyed by a clip"), "{t}");
    let _ = std::fs::remove_dir_all(dir);
}

/// `aim=` works with what the whole edit makes and moves, and a shot placed by hand stays where it was: under a parent, and for a
/// subject that travels.
#[test]
fn aimed_and_placed_where_things_are() {
    let (mut s, dir) = server(YARD);
    let file = dir.join("a.kiln");
    let line = |n: &str| std::fs::read_to_string(&file).unwrap().lines().find(|l| l.starts_with(n)).unwrap_or_default().to_string();
    let mut edit = |k: &str| {
        let (t, bad) = s.call("edit", &json!({"kiln": k}));
        assert!(!bad, "{k}: {t}");
        t
    };
    edit("light Key area pos=4,0,0.9 power=200\nlight Key aim=Man");
    assert!(line("light Key").contains("rot=90,0,90"), "{}", line("light Key"));
    edit("light Key pos=0,-4,0.9; light Key aim=Man");
    assert!(line("light Key").contains("rot=90,0,0"), "{}", line("light Key"));
    edit("light L2 area aim=Man parent=Boom pos=0,-4,0; obj Boom pos=0,0,0.9 rot=0,0,90");
    assert!(line("light L2").contains("rot=90,0,0"), "{}", line("light L2"));
    // carried by something turned and scaled
    let metres = |t: &str, n: &str| -> f64 {
        let l = t.lines().find(|l| l.starts_with(n)).unwrap_or_else(|| panic!("{t}"));
        l.split("% high").next().unwrap().rsplit(' ').next().unwrap().parse().unwrap()
    };
    let t = edit("obj Rig pos=5,0,0 rot=0,0,90 scale=2; cam C parent=Rig shot=full of=Man side=front");
    let h = metres(&t, "C: ");
    let t = edit("cam C aim=Man");
    assert!((metres(&t, "C: ") - h).abs() < 3.0, "{t}");
    // a subject that travels, a shot for its last frame
    edit("key Man frame=0 pos=0,0,0.9; key Man frame=24 pos=12,0,0.9; cam D shot=full of=Man side=front when=24");
    edit("cam D aim=Man lens=40");
    let l = line("cam D");
    let x: f64 = l.split("pos=").nth(1).unwrap().split(',').next().unwrap().parse().unwrap();
    assert!(x > 11.0 && (l.contains("rot=8") || l.contains("rot=9")), "{l}");
    let _ = std::fs::remove_dir_all(dir);
}

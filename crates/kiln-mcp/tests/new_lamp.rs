//! What a new lamp gets when its line leaves it open (`kiln_mcp::lamp`), and when the start light leaves.
use kiln_mcp::tools::{Config, Server};
use serde_json::json;
use std::path::{Path, PathBuf};

struct S {
    d: PathBuf,
    s: Server,
}

/// A new scene with a statue two metres high on a floor, its origin at its foot; `file`: written before it is opened.
fn scene(name: &str, file: Option<&str>) -> S {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("new-lamp-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    if let Some(t) = file {
        std::fs::write(d.join("r.kiln"), t).unwrap();
    }
    let mut s = Server::new(Config::stub(d.clone(), 0));
    assert!(!s.call("scene", &json!({"open": "r.kiln"})).1);
    S { d, s }
}
const HERO: &str = "mesh box cube size=1\nmesh sheet plane size=1\nobj Floor mesh=sheet scale=20,20,1\nobj Hero mesh=box pos=0,0,1 scale=0.6,0.6,2";

impl S {
    fn edit(&mut self, t: &str) -> String {
        let (t, e) = self.s.call("edit", &json!({"kiln": t}));
        assert!(!e, "{t}");
        t
    }
    fn refused(&mut self, t: &str) -> String {
        let (t, e) = self.s.call("edit", &json!({"kiln": t}));
        assert!(e, "{t}");
        t
    }
    fn file(&self) -> String {
        std::fs::read_to_string(self.d.join("r.kiln")).unwrap()
    }
    fn line(&self, start: &str) -> String {
        self.file().lines().find(|l| l.starts_with(start)).map(String::from).unwrap_or_default()
    }
}

#[test]
fn a_new_lamp_points_at_the_subject_and_is_as_wide_as_far() {
    let mut s = scene("open", None);
    s.edit(HERO);
    let t = s.edit("light Soft area pos=3,-4,1 power=auto");
    assert!(t.contains("light Soft: aimed at Hero, size=2, power="), "{t}");
    let l = s.line("light Soft");
    // level with the middle of the statue, five metres away
    assert!(l.contains(" rot=90,0,36.87") && l.contains(" size=2"), "{l}");
    let (t, _) = s.s.call("inspect", &json!({"what": "light", "sel": "Soft"}));
    assert!(t.contains("3 W/m2"), "{t}");
    // what the line says stays, and so does a lamp that is there
    s.edit("light Down area pos=0,0,5 rot=0,0,0 size=0.5 power=20\nlight Bulb point pos=2,2,2 power=20");
    assert!(s.line("light Down").contains(" size=0.5") && !s.line("light Down").contains("rot="), "{}", s.line("light Down"));
    let was = s.line("light Soft").replace("pos=3,-4,1", "pos=3,-4,2");
    s.edit("light Soft pos=3,-4,2");
    assert_eq!(s.line("light Soft"), was);
}

#[test]
fn aim_goes_to_the_middle_also_of_what_code_makes() {
    let mut s = scene("aim", None);
    s.edit("mesh box cube size=1\nobj Foot\nobj Body mesh=box pos=0,0,1 scale=0.5,0.5,2 parent=Foot\ncode Tower {\n  box(size=[1, 1, 4], pos=[0, 5, 2])\n}");
    s.edit("cam Cam pos=0,-4,1 aim=Foot");
    assert!(s.line("cam Cam").contains(" rot=90,0,0"), "{}", s.line("cam Cam"));
    s.edit("light Lamp spot power=50 pos=4,5,2 aim=Tower");
    assert!(s.line("light Lamp").contains(" rot=90,0,90"), "{}", s.line("light Lamp"));
    assert!(s.refused("light Lamp aim=Towr").contains("no object"), "a name that is not there");
}

#[test]
fn the_start_light_leaves_with_the_first_own_light() {
    let mut s = scene("start", None);
    s.edit(HERO);
    assert!(s.file().contains("\nlight Key area power=125"));
    let t = s.edit("light Lamp spot power=200 pos=2,-3,3");
    assert!(t.contains("Lamp lights the scene, so the start lamp Key is gone") && !s.file().contains("light Key"), "{t}");
    // undo brings it back
    let (t, e) = s.s.call("edit", &json!({"kiln": "undo"}));
    assert!(!e && s.file().contains("\nlight Key area power=125") && !s.file().contains("light Lamp"), "{t}");
    // an edge light goes by the lamp that is there
    s.edit("add lights=edge of=Hero");
    assert!(s.file().contains("\nlight Key area power=125"));
    // a lamp that was changed is somebody's
    let mut s = scene("changed", None);
    s.edit("light Key power=200");
    s.edit("light Lamp spot power=200 pos=2,-3,3 rot=30,0,0");
    assert!(s.file().contains("\nlight Key area power=200"));
}

#[test]
fn a_file_that_is_opened_stays_as_it_is() {
    let text = format!("{}light Lamp spot power=200 pos=2,-3,3\nworld strength=1 hdri=sky.exr\n{HERO}\n", kiln_mcp::project::new_scene("r"));
    let mut s = scene("old", Some(&text));
    let was = [s.line("light Key"), s.line("light Lamp")];
    assert!(was[0].contains("power=125"));
    s.edit("obj Hero pos=0,0,1.1\nlight Two spot power=100 pos=-2,-3,3");
    assert_eq!([s.line("light Key"), s.line("light Lamp")], was);
}

#[test]
fn lamps_that_do_nothing_or_the_same_are_named() {
    let mut s = scene("wrong", None);
    s.edit(HERO);
    let t = s.edit("light Lost spot power=300 pos=0,-3,3 rot=180,0,0");
    assert!(t.contains("! Lost lights nothing the camera sees: it points past all of it: light Lost aim=Hero"), "{t}");
    let t = s.edit("rm Lost\nlight A area pos=3,-4,1 power=auto\nlight B area pos=-3,-4,1 power=auto");
    assert!(t.contains("gives Hero as much light as") && t.contains("flat: light "), "{t}");
    let fix = t.split("flat: ").nth(1).unwrap().lines().next().unwrap().to_string();
    let t = s.edit(&fix);
    assert!(!t.contains("as much light"), "{t}");
    // an edge lamp from behind may be as strong
    let t = s.edit("light Edge spot pos=1,3,3 power=auto");
    assert!(!t.contains("as much light"), "{t}");
}

//! Simulation lines and camera moves are changed and removed like every other line, by a server and in the file.
use kiln_mcp::{Config, Server};
use serde_json::json;
use std::path::PathBuf;

const SCENE: &str = "mesh b sphere r=0.2; mesh f plane size=4; obj Ball mesh=b pos=0,0,1; obj Ball.001 mesh=b pos=1,0,1; \
obj Floor mesh=f; obj Flag mesh=f pos=0,2,2; particles P rate=100 life=1 vel=0,0,1";

fn start(name: &str) -> (Server, PathBuf) {
    let dir = std::env::temp_dir().join(format!("kiln-simedit-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Server::new(Config::stub(dir.clone(), 0));
    assert!(!s.call("scene", &json!({"open": "a.kiln"})).1);
    edit(&mut s, SCENE);
    (s, dir)
}

fn edit(s: &mut Server, l: &str) {
    let (t, err) = s.call("edit", &json!({"kiln": l}));
    assert!(!err && t.starts_with("ok rev"), "{l}: {t}");
}

/// The lines of the file that start with `w`.
fn lines(dir: &std::path::Path, w: &str) -> Vec<String> {
    let t = std::fs::read_to_string(dir.join("a.kiln")).unwrap();
    let l = t.lines().filter(|l| l.starts_with(w));
    l.map(String::from).collect()
}

/// A second line for the same thing changes the keys it gives and keeps the others.
#[test]
fn a_second_line_changes_the_first() {
    let (mut s, dir) = start("change");
    for (first, second, want) in [
        (
            "body Ball active bounce=0.5",
            "body Ball mass=2",
            "body Ball active mass=2 bounce=0.5",
        ),
        (
            "body Floor active",
            "body Floor passive",
            "body Floor passive",
        ),
        (
            "physics wind=1,0,0",
            "physics gust=0.5",
            "physics wind=1,0,0 gust=0.5",
        ),
        (
            "cloth Flag silk pin=left",
            "cloth Flag cotton",
            "cloth Flag cotton pin=left",
        ),
        (
            "joint Ball hinge at=0,0,0 axis=1,0,0",
            "joint Ball limits=-20..20",
            "joint Ball hinge at=0,0,0 axis=1,0,0 limits=-20..20",
        ),
        (
            "particles P rate=80",
            "particles P rate=50",
            "particles P rate=50 vel=0,0,1",
        ),
        (
            "force P turbulence strength=3",
            "force P turbulence strength=4",
            "force P turbulence strength=4",
        ),
        (
            "rule P size = size*(1-age)",
            "rule P size = size*2",
            "rule P size = size*2",
        ),
        (
            "move Cam orbit of=Ball by=60",
            "move Cam orbit by=90",
            "move Cam orbit of=Ball by=90",
        ),
    ] {
        edit(&mut s, first);
        edit(&mut s, second);
        let w: Vec<&str> = want.split(' ').take(2).collect();
        let have = lines(&dir, &w.join(" "));
        assert_eq!(have.len(), 1, "{second}: {have:?}");
        for k in want.split(' ') {
            assert!(
                have[0].split(' ').any(|x| x == k),
                "{second}: no {k} in {have:?}"
            );
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Several forces, rules and moves on one thing stay possible: another kind, another time, or two in one edit.
#[test]
fn several_lines_stay_several() {
    let (mut s, dir) = start("several");
    edit(
        &mut s,
        "force P turbulence strength=2; force P vortex at=0,0,1 strength=1",
    );
    edit(
        &mut s,
        "force P attract at=1,0,0 strength=1\nforce P attract at=0,1,0 strength=1",
    );
    assert_eq!(lines(&dir, "force P").len(), 4);
    edit(&mut s, "force P attract strength=5");
    let l = lines(&dir, "force P attract");
    assert!(
        l.len() == 2 && l[0].contains("strength=5") && !l[1].contains("strength=5"),
        "{l:?}"
    );
    edit(
        &mut s,
        "timeline fps=24 frames=1..96; move Cam dolly by=1 frames=1..24",
    );
    edit(
        &mut s,
        "move Cam dolly by=-1 frames=48..72; move Cam handheld amount=0.4",
    );
    assert_eq!(lines(&dir, "move Cam").len(), 3);
    edit(&mut s, "move Cam dolly by=2 frames=50..80");
    let l = lines(&dir, "move Cam dolly");
    assert!(
        l.len() == 2 && l[1].contains("by=2") && l[1].contains("50..80"),
        "{l:?}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `rm` takes them out by word and name, and a thing takes its own lines with it, not those of `Ball.001`.
#[test]
fn they_can_be_removed() {
    let (mut s, dir) = start("rm");
    edit(&mut s, "physics wind=1,0,0; body Ball active; body Ball.001 active; joint Ball.001 fixed to=Ball; cloth Flag silk pin=left");
    edit(&mut s, "force P turbulence strength=2; force P vortex at=0,0,1 strength=1; rule P size = 1-age; rule P glow = 3");
    edit(&mut s, "move Cam dolly by=1; move Cam handheld amount=0.4");
    for (rm, w, left) in [
        ("rm physics", "physics", 0),
        ("rm cloth Flag", "cloth", 0),
        ("rm force P vortex", "force", 1),
        ("rm rule P glow", "rule", 1),
        ("rm move Cam handheld", "move Cam", 1),
        ("rm move Cam", "move Cam", 0),
        ("rm Ball", "body", 1),
        ("rm body Ball.001", "body", 0),
        ("rm P", "force", 0),
    ] {
        edit(&mut s, rm);
        assert_eq!(lines(&dir, w).len(), left, "{rm}: {:?}", lines(&dir, w));
    }
    for w in ["joint", "particles", "rule", "obj Ball ", "obj P"] {
        assert!(lines(&dir, w).is_empty(), "{w}: {:?}", lines(&dir, w));
    }
    assert_eq!(lines(&dir, "obj Ball.001").len(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A sea, its waves and what floats on it change line by line; the sea takes the others with it.
#[test]
fn a_sea_is_edited_too() {
    let (mut s, dir) = start("sea");
    edit(&mut s, "water Sea wind=6; wave Sea height=4; float Ball on=Sea size=0.4");
    edit(&mut s, "water Sea color=ocean; wave Sea peel=-6; float Ball lift=0.1");
    for (w, want) in [("water", "wind=6 color=ocean"), ("wave", "height=4 peel=-6"), ("float", "on=Sea size=0.4 lift=0.1")] {
        let l = lines(&dir, w);
        assert!(l.len() == 1 && want.split(' ').all(|k| l[0].split(' ').any(|x| x == k)), "{l:?}");
    }
    // the first line of an edit is the first wave, the next one another
    edit(&mut s, "wave Sea height=3; wave Sea height=2 at=0,-60");
    assert_eq!(lines(&dir, "wave").len(), 2);
    edit(&mut s, "rm wave Sea 2");
    let l = lines(&dir, "wave");
    assert!(l.len() == 1 && l[0].contains("height=3"), "{l:?}");
    let none = |of: &[&str]| of.iter().for_each(|w| assert!(lines(&dir, w).is_empty(), "{w}: {:?}", lines(&dir, w)));
    edit(&mut s, "rm water Sea");
    none(&["water", "wave", "float"]);
    // a line about what the same edit adds waits for it
    edit(&mut s, "water Sea; wave Sea; float Cup on=Sea size=0.4; add part=mug name=Cup at=0,-20,0");
    assert_eq!(lines(&dir, "float Cup").len(), 1);
    edit(&mut s, "rm Sea");
    none(&["water", "wave", "float", "obj Sea"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Water is no mesh, so a boat has nothing below; it is said to be on the sea.
#[test]
fn what_a_sea_carries_does_not_hang_in_the_air() {
    let (mut s, dir) = start("afloat");
    let boat = "mesh hull cube size=1; obj Boat mesh=hull pos=0,-30,0; obj Mast mesh=hull scale=0.1,0.1,2 pos=0,0,1 parent=Boat";
    let (t, err) = s.call("edit", &json!({"kiln": format!("{boat}; water Sea wind=4; float Boat on=Sea size=1")}));
    assert!(!err && !t.contains("nothing below"), "{t}");
    let mut on = |sel: &str| s.call("inspect", &json!({"what": "contacts", "sel": sel})).0;
    let (boat, sea) = (on("Boat"), on("Sea"));
    assert!(boat.contains("Boat on Sea"), "{boat}");
    assert!(sea.contains("Sea a sea to the horizon, level=0, carries Boat"), "{sea}");
    std::fs::remove_dir_all(&dir).unwrap();
}

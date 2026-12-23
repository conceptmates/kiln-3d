//! `try` lines show versions side by side and change nothing; `use N` takes one.
use kiln_mcp::tools::{Config, Server};
use serde_json::json;

const YARD: &str = "kiln 1\nscene s\nmesh m cube size=1\nmesh g plane size=30\nobj Ground mesh=g\nobj Man mesh=m pos=0,0,0.9 scale=0.5,0.3,1.8\n\
    light Day sun strength=3\ncam A pos=0,-6,1 rot=90,0,0\ncam B pos=5,0,1 rot=90,0,90\n";

#[test]
fn versions_are_shown_and_one_is_taken() {
    let dir = std::env::temp_dir().join(format!("kiln-mcp-tries-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.kiln");
    std::fs::write(&file, YARD).unwrap();
    let mut s = Server::new(Config::stub(dir.clone(), 1));
    assert!(!s.call("scene", &json!({"open": "a.kiln"})).1);
    let mut edit = |k: &str| {
        let r = s.call("edit", &json!({"kiln": k}));
        (r.0, r.1, s.take_images().len())
    };
    let (t, bad, _) = edit("use 1");
    assert!(bad && t.contains("no versions to use yet"), "{t}");

    let four = "try night: world color=0.01,0.02,0.05; light Day strength=0.2\ntry obj Man pos=2,0,0.9\ntry broken: obj Nobody mesh=nothing\ntry cam B shot=full of=Man";
    let (t, bad, pictures) = edit(four);
    assert!(!bad && pictures == 1, "{t}");
    assert!(t.starts_with("4 versions") && t.contains("unchanged @rev 0"), "{t}");
    for w in ["\n1 night: ", "\n2: ", "\n3 broken: E_", "\n4: ", "\n   B: Man ", "sheet=.kiln/try_r0.png"] {
        assert!(t.contains(w), "{w}: {t}");
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), YARD);

    let (t, bad, _) = edit("use 2");
    assert!(!bad && t.starts_with("version 2: ok rev 1: "), "{t}");
    assert!(std::fs::read_to_string(&file).unwrap().contains("pos=2,0,0.9"));
    // what does not work leaves the version that was there
    let (t, bad, _) = edit("use 1; obj Extra mesh=nothing");
    assert!(bad && t.contains("nothing"), "{t}");
    let now = edit("obj Man pos+=0,0,0").0;
    assert!(now.starts_with("unchanged"), "{now}");
    assert!(std::fs::read_to_string(&file).unwrap().contains("pos=2,0,0.9"));
    // another one instead, not on top
    let (t, _, _) = edit("use 1; obj Extra mesh=m pos=4,0,0.5");
    assert!(t.starts_with("version 1 (night) instead of 2: ok rev "), "{t}");
    let now = std::fs::read_to_string(&file).unwrap();
    assert!(!now.contains("pos=2,0,0.9") && now.contains("obj Extra") && now.contains("strength=0.2"), "{now}");
    // undo goes back over both steps
    assert!(!edit("undo").1 && !std::fs::read_to_string(&file).unwrap().contains("obj Extra"));
    // the scene went on: it is said
    edit("obj Man pos=1,0,0.9");
    let (t, _, _) = edit("use 4");
    assert!(t.starts_with("version 4 (the scene changed since the sheet was made): ok "), "{t}");
    assert!(edit("use 5").0.contains("1 to 4") && edit("use 3").1);

    // a version that is the scene as it is: a picture to compare with, and the way back
    let was = std::fs::read_to_string(&file).unwrap();
    let (t, bad, pictures) = edit("try now: obj Man pos=1,0,0.9\ntry bright: light Day strength=9");
    assert!(!bad && pictures == 1 && t.contains("\n1 now: as it is now"), "{t}");
    assert!(!edit("use 2").1 && std::fs::read_to_string(&file).unwrap() != was);
    let (t, bad, _) = edit("use 1");
    assert!(!bad && t.contains("as before the sheet"), "{t}");
    let but_rev = |t: &str| t.lines().skip(2).map(String::from).collect::<Vec<_>>();
    assert_eq!(but_rev(&std::fs::read_to_string(&file).unwrap()), but_rev(&was));

    let (t, bad, _) = edit("try cams of=Man n=3");
    assert!(!bad && t.starts_with("3 versions") && t.contains("\n3 closeup: ") && t.contains("A: Man "), "{t}");
    // nothing of it works: the error, as for any edit
    let (t, bad, _) = edit("try a: obj Nobody mesh=nothing");
    assert!(bad && t.contains("nothing"), "{t}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A server on a scene file of its own, and its edits.
struct Desk(Server, std::path::PathBuf);

impl Desk {
    fn new(name: &str) -> Desk {
        let dir = std::env::temp_dir().join(format!("kiln-mcp-tries-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.kiln"), YARD).unwrap();
        std::fs::write(dir.join("b.kiln"), YARD).unwrap();
        let mut s = Server::new(Config::stub(dir.clone(), 1));
        assert!(!s.call("scene", &json!({"open": "a.kiln"})).1);
        Desk(s, dir)
    }
    fn edit(&mut self, k: &str) -> String {
        let r = self.0.call("edit", &json!({"kiln": k}));
        self.0.take_images();
        r.0
    }
    fn text(&self) -> String {
        std::fs::read_to_string(self.1.join("a.kiln")).unwrap()
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

#[test]
fn using_another_version_keeps_the_work_before_and_after_it() {
    let mut d = Desk::new("keep");
    // the edit before the sheet stays, though version 1 is the scene as it is
    d.edit("obj Crate mesh=m pos=3,0,0.5");
    d.edit("try now: light Day strength=3\ntry bright: light Day strength=9");
    d.edit("use 1");
    let t = d.edit("use 2");
    assert!(t.starts_with("version 2 (bright) instead of 1: ok "), "{t}");
    assert!(d.text().contains("obj Crate") && d.text().contains("strength=9"), "{}", d.text());

    // own lines with `use`, and an own edit after it, stay with another version
    let t = d.edit("use 1; obj Extra mesh=m pos=4,0,0.5");
    assert!(t.starts_with("version 1 (now) instead of 2: ok "), "{t}");
    d.edit("obj Man pos+=0,0,0.5");
    let t = d.edit("use 2; world color=0,0,0.1");
    assert!(t.starts_with("version 2 (bright) instead of 1, your later edits kept (obj Extra mesh=m pos=4,0,0.5; obj Man pos+=0,0,0.5): ok "), "{t}");
    for w in ["obj Crate", "obj Extra", "pos=0,0,1.4", "strength=9", "color=0,0,0.1"] {
        assert!(d.text().contains(w), "{w}: {}", d.text());
    }
    // the same once more is no second step up
    d.edit("use 2");
    assert!(d.text().contains("pos=0,0,1.4"), "{}", d.text());

    // edits that need what only the other version has are named
    d.edit("try a: obj Hat mesh=m pos=0,0,3\ntry b: light Day strength=1");
    d.edit("use 1");
    d.edit("obj Hat pos=0,0,4");
    d.edit("obj Pin mesh=m parent=Hat");
    d.edit("obj Tree mesh=m pos=9,9,1");
    let t = d.edit("use 2");
    assert!(t.contains("your later edits kept (obj Tree mesh=m pos=9,9,1)") && d.text().contains("Tree"), "{t}");
    assert!(t.contains("left out as they do not fit it (obj Hat pos=0,0,4; obj Pin mesh=m parent=Hat)"), "{t}");
    assert!(!d.text().contains("Hat") && d.text().contains("strength=1"), "{}", d.text());

    // undo of an own edit is no longer kept
    d.edit("use 1");
    d.edit("obj Pin2 mesh=m");
    d.edit("undo");
    let t = d.edit("use 2");
    assert!(t.starts_with("version 2 (b) instead of 1, your later edits kept (obj Tree mesh=m pos=9,9,1): ok ") && !d.text().contains("Pin2"), "{t}");
}

#[test]
fn versions_belong_to_the_open_scene() {
    let mut d = Desk::new("open");
    d.edit("try a: light Day strength=9");
    assert!(!d.0.call("scene", &json!({"open": "b.kiln"})).1);
    let t = d.edit("use 1");
    assert!(t.contains("no versions to use yet"), "{t}");
    assert_eq!(std::fs::read_to_string(d.1.join("b.kiln")).unwrap(), YARD);
}

/// A shot of a thing whose name holds a comma: the file is still read.
#[test]
fn a_name_with_a_comma_survives_the_file() {
    let mut d = Desk::new("comma");
    let t = d.edit("obj \"Fox, old\" mesh=m pos=3,0,0.5; cam A shot=two_shot of=\"Fox, old\"/Man");
    assert!(t.starts_with("ok "), "{t}");
    assert!(!d.0.call("scene", &json!({"open": "b.kiln"})).1);
    let (t, bad) = d.0.call("scene", &json!({"open": "a.kiln"}));
    assert!(!bad, "{t}");
}

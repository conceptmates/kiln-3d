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

/// Many versions in one call: one sheet, few words, and all of them as files.
#[test]
fn many_versions_become_files_in_one_call() {
    let mut d = Desk::new("files");
    let paint = |k: usize| format!("try c{k}: mat Paint base=0.{k:02},0.2,0.1; obj Man mat=Paint");
    let all: Vec<String> = (1..=20).map(paint).collect();
    let r = d.0.call("edit", &json!({"kiln": all.join("\n") + "\nuse all out=men/man_*.glb game base"}));
    let (t, pictures) = (r.0, d.0.take_images().len());
    eprintln!("{t}\n{} characters", t.len());
    assert!(!r.1 && pictures == 1 && t.starts_with("20 versions"), "{t}");
    for w in ["\n1 c1, 2 c2, ", "\n1..20: ", "\n20 files men/man_*.glb, ", "; the scene is unchanged @rev 0"] {
        assert!(t.contains(w), "{w}: {t}");
    }
    // what a version costs: under 15 tokens
    assert!(t.len() < 20 * 60, "{t}");
    assert_eq!(d.text(), YARD);
    // each has its own colour
    let reds = |f: &str| -> Vec<f64> {
        let b = std::fs::read(d.1.join("men").join(f)).unwrap();
        let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
        let v: serde_json::Value = serde_json::from_slice(&b[20..20 + n]).unwrap();
        v["materials"].as_array().unwrap().iter().filter_map(|m| m["pbrMetallicRoughness"]["baseColorFactor"][0].as_f64()).collect()
    };
    for (f, red) in [("man_c9.glb", 0.09), ("man_c19.glb", 0.19)] {
        assert!(reds(f).iter().any(|r| (r - red).abs() < 1e-3), "{f}: {:?}", reds(f));
    }
    assert!(d.edit(&(1..=25).map(paint).collect::<Vec<_>>().join("\n")).contains("one sheet has room for 24"));

    // some of them later, though the scene holds another one and an edit of its own by now
    d.edit("use 3; obj Hat mesh=m pos=0,0,3");
    let was = d.text();
    let t = d.edit("use 5,7 out=hat.glb game");
    assert!(t.starts_with("2 files hat_*.glb, ") && t.contains("\n5 7: "), "{t}");
    assert_eq!(d.text(), was);
    let two = std::fs::read(d.1.join("hat_c5.glb")).unwrap();
    assert!(two.windows(3).any(|w| w == b"Hat") || two.len() > std::fs::read(d.1.join("men/man_c5.glb")).unwrap().len());
    // pictures, and one alone without a star
    let t = d.edit("use 2 out=two.png");
    assert!(t.starts_with("1 file two.png, ") && d.1.join("two.png").is_file(), "{t}");

    // what cannot be is said before anything is written
    for (k, w) in [
        ("use 1 out=a.fbx", "written as .glb or .png"),
        ("use 1 out=a.glb game tris=many", "tris= takes a number"),
        ("use 77 out=a.glb", "no version 77; the last sheet has 1 to 20"),
        ("use all out=a.glb; obj Man pos=0,0,1", "last line"),
        ("use all", "use all out="),
        ("use 3; use all out=a_*.glb", "in an edit of its own"),
        ("use 3 out=", "written as .glb or .png"),
    ] {
        let t = d.edit(k);
        assert!(t.contains(w), "{k}: {t}");
    }
    assert!(!d.1.join("a.glb").exists() && d.text() == was);
}

/// The scene itself becomes a file, without versions and beside them.
#[test]
fn the_scene_itself_becomes_a_file() {
    let mut d = Desk::new("itself");
    let t = d.edit("use scene out=yard.glb game base");
    assert!(t.starts_with("1 file yard.glb, ") && t.contains("; the scene is unchanged @rev 0\n1 node, "), "{t}");
    assert!(d.1.join("yard.glb").is_file() && d.text() == YARD);
    assert!(d.edit("use all out=a_*.glb game").contains("`use scene out=a.glb game`"));
    assert!(d.edit("use scene").contains("use takes the number"));
    // beside a version, with what was taken of another one
    d.edit("try a: light Day strength=9; obj Man pos=9,9,9\ntry b: light Day strength=1");
    d.edit("use 2; obj Hat mesh=m pos=0,0,3");
    let was = d.text();
    let t = d.edit("use scene 1 out=x_*.glb");
    assert!(t.starts_with("2 files x_*.glb, ") && d.text() == was, "{t}");
    let holds = |n: &str, what: &str| std::fs::read(d.1.join(n)).unwrap().windows(what.len()).any(|w| w == what.as_bytes());
    assert!(holds("x_scene.glb", "\"Hat\"") && holds("x_a.glb", "\"Hat\""), "{t}");
    let sun = |n: &str| holds(n, "\"translation\":[9.0,9.0,-9.0]") || holds(n, "\"translation\":[9,9,-9]");
    assert!(sun("x_a.glb") && !sun("x_scene.glb"), "{t}");
}

/// A file that the scene is made of stays as it is.
#[test]
fn a_version_is_never_written_over_a_file_of_the_scene() {
    let mut d = Desk::new("own");
    d.edit("try a: light Day strength=9");
    // for a game all of it is one mesh, which a scene reads from the file; cubes it would write as `mesh .. cube`
    assert!(d.edit("use 1 out=\"my box.glb\" game").starts_with("1 file my box.glb, "));
    let was = std::fs::read(d.1.join("my box.glb")).unwrap();
    d.edit("import \"my box.glb\"");
    assert!(d.text().contains("my box.glb"), "{}", d.text());
    d.edit("try a: light Day strength=2\ntry b: light Day strength=1");
    let t = d.edit("use 1 out=\"my box.glb\" game");
    assert!(t.contains("the scene is made of my box.glb: nothing written"), "{t}");
    assert_eq!(std::fs::read(d.1.join("my box.glb")).unwrap(), was);
}

/// What only a version is made of stays, too, and each has the picture its own `tex` line draws.
#[test]
fn versions_keep_the_files_they_are_made_of() {
    let mut d = Desk::new("made_of");
    let dir = d.1.clone();
    let file = |n: &str| std::fs::read(dir.join(n)).unwrap();
    d.edit("try a: light Day strength=9");
    d.edit("use 1 out=oak.glb");
    let was = file("oak.glb");
    let t = d.edit("try oak: import \"oak.glb\"\nuse all out=*.glb game");
    assert!(t.contains("the scene is made of oak.glb: nothing written") && file("oak.glb") == was, "{t}");

    d.edit("tex dot disc size=16 fill=#00ff00; mat Dot base_tex=dot; obj Man mat=Dot");
    let own = file("tex/dot.png");
    let t = d.edit("try red: tex dot disc size=16 fill=#ff0000\ntry blue: tex dot disc size=16 fill=#0000ff\nuse all out=*.glb");
    assert!(t.contains("2 files *.glb, "), "{t}");
    let holds = |n: &str, what: &[u8]| file(n).windows(what.len()).any(|w| w == what);
    assert!(!holds("red.glb", &own) && !holds("blue.glb", &own) && file("tex/dot.png") == own, "{t}");
    d.edit("tex dot disc size=16 fill=#ff0000");
    let red = file("tex/dot.png");
    assert!(holds("red.glb", &red) && !holds("blue.glb", &red));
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

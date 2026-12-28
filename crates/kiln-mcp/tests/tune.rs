//! `tune` lines through `edit`: a stretch that Kiln found is named by its letter alone, and the scene gets the whole line.
use kiln_mcp::{Config, Server};
use serde_json::json;

fn start(name: &str) -> (Server, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("kiln-tune-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("s.kiln"), "kiln 1\nscene s\nrender mode=pt res=320x180\ntimeline fps=24 frames=1..90\n").unwrap();
    let mut s = Server::new(Config::stub(dir.clone(), 0));
    ask(&mut s, "scene", json!({"open": "s.kiln"}));
    (s, dir)
}

fn ask(s: &mut Server, tool: &str, args: serde_json::Value) -> String {
    s.call(tool, &args).0
}

fn notebook() -> String {
    use kiln_tune::notebook::{Block, Line, Notebook};
    let line = |name: &str, a, b, spp| Line { name: name.into(), frames: [a, b], set: kiln_tune::Set::plain().with("spp", spp), ..Line::default() };
    let block = |size, lines| Block { frames: [1, 90], size, fps: 24.0, lines, machine: "m".into(), ..Block::default() };
    let wanted = block([320, 180], vec![line("A", 1, 40, 12.0), line("B", 41, 90, 16.0)]);
    let other = block([640, 360], vec![line("A", 1, 30, 12.0), line("B", 31, 90, 16.0)]);
    Notebook { film: "s.kiln".into(), blocks: vec![wanted, other], unread: 0, old: false }.text()
}

/// `kiln tune` is a job without a file, and says why when nothing can be tested.
#[test]
fn tests_are_asked_for_alone() {
    let (mut s, dir) = start("alone");
    let t = ask(&mut s, "render", json!({"tune": "only", "wait": true}));
    assert!(t.contains(" done ") && t.contains("not tuned: only films with denoise=oidn are tested, where it is installed"), "{t}");
    assert!(!t.contains(" -> ") && !dir.join("renders").exists(), "{t}");
    for (args, why) in [
        (json!({"tune": "only", "out": "a.mp4"}), "tests draw nothing: no out="),
        (json!({"tune": "again", "stills": "5"}), "tests draw nothing: no stills="),
        (json!({"tune": "only", "mode": "fast"}), "only films with mode=pt are tested"),
        (json!({"tune": "auto"}), "tune=auto"),
    ] {
        let (t, wrong) = s.call("render", &args);
        assert!(wrong && t.contains(why), "{t}");
    }
    // an edit: the scenes in it, and here is none
    if cfg!(feature = "render") {
        std::fs::write(dir.join("e.kiln"), "kiln 1\nseq fps=24 res=320x180\nstrip a color=#203040 frames=1..20\n").unwrap();
        ask(&mut s, "scene", json!({"open": "e.kiln"}));
        let t = ask(&mut s, "render", json!({"tune": "only", "wait": true}));
        assert!(t.contains(" done ") && t.contains(" tests of edit 20f 320x180"), "{t}");
        assert!(t.contains("\nnot tuned: these frames of the edit show no scene that is drawn with pt"), "{t}");
        let (t, wrong) = s.call("render", &json!({"tune": "only", "cam": "Close"}));
        assert!(wrong && t.contains("its strips name their cameras"), "{t}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// An edit answers for each scene that its strips show, with what its own next film does.
#[test]
fn an_edit_names_its_scenes() {
    if !cfg!(feature = "render") {
        return;
    }
    let (mut s, dir) = start("shown");
    for (name, render) in [("a", "tune=auto"), ("b", "spp=48")] {
        let text = format!("kiln 1\nscene {name}\nrender mode=pt {render}\ntimeline fps=24 frames=1..48\ncam Cam pos=0,-4,1 rot=80,0,0\n");
        std::fs::write(dir.join(format!("{name}.kiln")), text).unwrap();
    }
    let mut told = |last: i32| {
        let strips = format!("strip one scene=a.kiln frames=1..{last}\nstrip two scene=b.kiln frames=31..48\n");
        std::fs::write(dir.join("e.kiln"), format!("kiln 1\nseq fps=24 res=480x270\n{strips}")).unwrap();
        ask(&mut s, "scene", json!({"open": "e.kiln"}));
        ask(&mut s, "inspect", json!({"what": "tune"}))
    };
    let (long, short) = (told(24), told(8));
    assert!(long.contains("a.kiln: nothing tested yet: the next pt film of the edit tests before it draws\n"), "{long}");
    assert!(long.contains("b.kiln: not tuned: spp=48 is written in the scene; `render spp=auto` lets Kiln choose"), "{long}");
    // a film of the scene has 48 frames, the edit shows 8 of them
    assert!(short.contains("a.kiln: not tuned: fewer than 12 frames; drawn with spp=64\n"), "{short}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_letter_is_enough() {
    let (mut s, dir) = start("letter");
    let edit = |s: &mut Server, l: &str| ask(s, "edit", json!({"kiln": l}));
    let lines = || std::fs::read_to_string(dir.join("s.kiln")).unwrap().lines().filter(|l| l.starts_with("tune")).map(str::to_string).collect::<Vec<_>>();

    // nothing found yet
    let t = edit(&mut s, "tune B spp=24");
    assert!(t.contains("no stretch B") && t.contains("tune B frames=a..b"), "{t}");
    std::fs::write(dir.join("s.tune"), notebook()).unwrap();
    let t = edit(&mut s, "tune Z spp=24");
    assert!(t.contains("no stretch Z") && t.contains("A 1..40, B 41..90; or tune Z frames=a..b"), "{t}");
    assert!(lines().is_empty());

    // the frames come from the result of the scene's own size, and stay when the notebook is gone
    let t = edit(&mut s, "tune B spp=24");
    assert_eq!(lines(), ["tune B frames=41..90 spp=24"], "{t}");
    std::fs::remove_file(dir.join("s.tune")).unwrap();
    edit(&mut s, "tune B poses=1.5");
    assert_eq!(lines(), ["tune B frames=41..90 spp=24 poses=1.5"]);
    let t = edit(&mut s, "tune B poses=32");
    assert!(t.contains("poses=32 is no number of poses but a factor, 0.25 to 2"), "{t}");
    edit(&mut s, "rm tune B");
    assert!(lines().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

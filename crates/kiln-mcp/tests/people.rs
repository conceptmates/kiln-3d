//! `add part=person`: who comes, what stays when the line comes again with other words, and what wrong words say.
use kiln_mcp::{Config, Server};
use serde_json::json;
use std::path::PathBuf;

fn start(name: &str) -> (Server, PathBuf) {
    let dir = std::env::temp_dir().join(format!("kiln-people-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Server::new(Config::stub(dir.clone(), 0));
    let (t, err) = s.call("scene", &json!({"open": "a.kiln"}));
    assert!(!err, "{t}");
    (s, dir)
}

/// Runs lines and gives the reply and the scene as a file; a mistake gives the reply alone.
fn edit(s: &mut Server, dir: &std::path::Path, lines: &str) -> Result<(String, String), String> {
    let (t, err) = s.call("edit", &json!({ "kiln": lines }));
    if err { Err(t) } else { Ok((t, std::fs::read_to_string(dir.join("a.kiln")).unwrap())) }
}

fn line<'a>(text: &'a str, starts: &str) -> &'a str {
    text.lines().find(|l| l.starts_with(starts)).unwrap_or_else(|| panic!("no line {starts}\n{text}"))
}

#[test]
fn a_person_comes_and_only_what_is_named_changes() {
    if !kiln_people::get::folder().is_ok_and(|d| d.join("gnm4.people").exists()) {
        kiln_skip::skip("the body model is not here (`kiln/people` in the cache, or the folder in KILN_GNM)");
        return;
    }
    let (mut s, dir) = start("words");
    let (said, one) = edit(&mut s, &dir, "add part=person name=Mia body=woman age=31 hair=bob,brown top=tee,navy pants=jeans detail=far at=1,0,0\nmove Mia walk by=2").unwrap();
    assert!(said.contains("Mia: woman of 31, ") && said.contains("hair=bob,brown") && said.contains("top=tee,navy"), "{said}");
    assert!(line(&one, "obj Mia ").contains("pos=1,0,0"), "{one}");
    for l in ["bone Mia.pelvis ", "mesh Mia_Skin ", "strands Mia_Scalp ", "obj Mia_Pants ", "obj Mia_EyeL ", "move Mia walk "] {
        line(&one, l);
    }
    // another colour: the same files, the same place, and the walk
    let (said, two) = edit(&mut s, &dir, "add part=person name=Mia top=red").unwrap();
    assert!(said.contains("top=tee,red") && said.contains("hair=bob,brown"), "{said}");
    assert_eq!(line(&one, "mesh Mia_Skin "), line(&two, "mesh Mia_Skin "));
    assert_eq!(line(&one, "obj Mia ").split(" x=").next(), line(&two, "obj Mia ").split(" x=").next());
    assert_ne!(line(&one, "mat Mia_Top "), line(&two, "mat Mia_Top "));
    line(&two, "move Mia walk ");
    // what was changed by hand stays when other words come; hair that is gone leaves nothing behind
    edit(&mut s, &dir, "mat Mia_Pants rough=0.33").unwrap();
    let (_, bald) = edit(&mut s, &dir, "add part=person name=Mia hair=bald eyes=blue").unwrap();
    assert!(!bald.contains("Mia_Scalp") && !bald.contains("Mia_Hair ") && bald.contains("strands Mia_Brows "), "{bald}");
    assert!(line(&bald, "mat Mia_Pants ").contains("rough=0.33"), "{bald}");
    assert_eq!(line(&two, "mat Mia_Top "), line(&bald, "mat Mia_Top "));
    assert_eq!(bald.matches("\nobj Mia_EyeL ").count(), 1, "{bald}");
    // everything hangs together: nothing floats, nothing is missing
    let (t, err) = s.call("inspect", &json!({"what": "contacts", "sel": "Mia*", "frame": 1}));
    assert!(!err && !t.contains("floats"), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The first foot swings: no hem gets caught in the shoe, where it would tear open.
#[test]
fn clothes_that_move_stay_whole() {
    if !kiln_people::get::folder().is_ok_and(|d| d.join("gnm4.people").exists()) {
        kiln_skip::skip("the body model is not here (`kiln/people` in the cache, or the folder in KILN_GNM)");
        return;
    }
    let (mut s, dir) = start("hang");
    let lines = "timeline fps=24 frames=1..14\nadd part=person name=Karl body=man height=1.84 top=sweater pants=jeans cloth=true detail=far\nmove Karl walk by=0.7";
    let (_, text) = edit(&mut s, &dir, lines).unwrap();
    let scene = kiln_lang::parse(&text).unwrap();
    let b = kiln_io::phys::bake(&scene, &mut kiln_io::glb::Assets::new(&dir), kiln_io::phys::Cache::Off).unwrap();
    assert_eq!(b.report.cloths.len(), 2);
    for c in &b.report.cloths {
        let ([x, y, z], long) = c.tight;
        assert!(c.stretch[1] < 2.0, "{}: {:.0} mm of it are {:.1} times as long at {x:.2},{y:.2},{z:.2}", c.name, long * 1e3, c.stretch[1] + 1.0);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Nothing is fetched and nothing is made for a line that is wrong.
#[test]
fn wrong_words_say_what_is_right() {
    let (mut s, dir) = start("wrong");
    edit(&mut s, &dir, "mesh Box cube\nobj Table mesh=Box").unwrap();
    for (l, has) in [
        ("add part=person name=Mia top=none", "tee sweater"),
        ("add part=person name=Mia age=9", "grown-ups"),
        ("add part=person name=Mia hat=cap", "keys:"),
        ("add part=person name=Table", "name_taken"),
        ("add part=person name=Mia mat=Red", "words"),
    ] {
        let t = edit(&mut s, &dir, l).unwrap_err();
        assert!(t.contains(has), "{l}: {t}");
    }
    assert!(!std::fs::read_to_string(dir.join("a.kiln")).unwrap().contains("Mia"));
    std::fs::remove_dir_all(&dir).unwrap();
}

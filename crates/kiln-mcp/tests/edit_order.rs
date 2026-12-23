//! Lines of one edit that name a part the same edit adds: any order works.
use kiln_mcp::{Config, Server};
use serde_json::json;

fn open(name: &str) -> (Server, std::path::PathBuf) {
    let d = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("order-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("s.kiln"),
        "kiln 1\nscene order\nmat old base=0.5,0.5,0.5\n",
    )
    .unwrap();
    let mut s = Server::new(Config::stub(d.clone(), 0));
    let (t, e) = s.call("scene", &json!({"open": "s.kiln"}));
    assert!(!e, "{t}");
    (s, d)
}

fn edit(s: &mut Server, k: &str) -> String {
    let (t, e) = s.call("edit", &json!({ "kiln": k }));
    assert!(!e, "{t}");
    t
}

/// The scene line that starts with `head`.
fn line(d: &std::path::Path, head: &str) -> String {
    let t = std::fs::read_to_string(d.join("s.kiln")).unwrap();
    t.lines()
        .find(|l| l.starts_with(head))
        .unwrap_or_else(|| panic!("no {head} in {t}"))
        .to_string()
}

#[test]
fn an_obj_line_reaches_a_part_of_the_same_edit() {
    let (mut s, d) = open("mat");
    // after the add, and before it
    edit(
        &mut s,
        "add part=cube w=6 d=5 h=0.1 at=0,-1,-0.1 name=Floor\nmat FloorM base=0.3,0.2,0.1\nobj Floor mat=FloorM\n\
         obj Wall mat=FloorM rot=0,0,30\nadd part=cube w=2 d=0.1 h=3 at=0,1.5,0 name=Wall",
    );
    assert!(line(&d, "obj Floor ").contains("mat=FloorM"));
    let w = line(&d, "obj Wall ");
    assert!(w.contains("mat=FloorM") && w.contains("rot=0,0,30"), "{w}");
    assert!(w.contains("pos=0,1.5,0"), "the add's place stays: {w}");
    // += counts from where the add put it
    edit(
        &mut s,
        "add part=mug at=1,2,0 name=Mug\nobj Mug pos+=0,0.5,0.25",
    );
    let m = line(&d, "obj Mug ");
    assert!(m.contains("pos=1,2.5,0.25"), "{m}");
    // a part that is there from an earlier edit
    let t = edit(&mut s, "obj Mug mat=old");
    assert!(t.starts_with("ok rev"), "{t}");
    assert!(line(&d, "obj Mug ").contains("mat=old"));
}

#[test]
fn a_mistake_in_such_a_line_names_its_line_and_keeps_the_scene() {
    let (mut s, d) = open("bad");
    let (t, e) = s.call(
        "edit",
        &json!({"kiln": "obj Box mat=nothere\nadd part=cube name=Box mat=nothere"}),
    );
    assert!(e && t.contains(" at 2:") && t.contains("nothere"), "{t}");
    // only that line is wrong, and the list waits for it; the one before is dropped, a second one would not be held
    edit(&mut s, "undo");
    let (t, e) = s.call("edit", &json!({"kiln": "add part=cube name=Block\nobj Block mat=nothere"}));
    assert!(e && t.starts_with("not in yet: 1 of 2 lines are good, held"), "{t}");
    assert!(t.contains(" at 2:") && t.contains("nothere"), "{t}");
    edit(&mut s, "fix 2: obj Block mat=old");
    assert!(line(&d, "obj Block ").contains("mat=old"));
    // an object with its own mesh and a part of the same name stay a clash
    let (t, e) = s.call(
        "edit",
        &json!({"kiln": "mesh m cube size=1\nobj Box mesh=m\nadd part=cube name=Box"}),
    );
    assert!(e && t.starts_with("not in yet: 2 of 3 lines are good, held") && t.contains("name_taken"), "{t}");
    assert!(!std::fs::read_to_string(d.join("s.kiln")).unwrap().contains("obj Box"));
}

#[test]
fn plus_equals_on_a_new_object_counts_from_zero_and_a_wrong_name_is_named() {
    let (mut s, d) = open("plus");
    edit(
        &mut s,
        "mesh m cube size=1\nobj Crate mesh=m pos+=0,0,0.5 scale+=1",
    );
    let c = line(&d, "obj Crate ");
    assert!(
        c.contains("pos=0,0,0.5") && c.contains("scale=2,2,2"),
        "{c}"
    );
    // a name that is not there: which one was meant
    let (t, e) = s.call("edit", &json!({"kiln": "obj Crat pos+=0,0,1"}));
    assert!(e && t.contains("did you mean 'Crate'?"), "{t}");
    let (t, e) = s.call("edit", &json!({"kiln": "obj Crates mat=old"}));
    assert!(
        e && t.contains("no object 'Crates'") && t.contains("did you mean 'Crate'?"),
        "{t}"
    );
}

/// `light Top` over `obj Top` answered ok and the table top was gone.
#[test]
fn a_name_of_another_kind_is_an_error_and_not_a_replacement() {
    let (mut s, d) = open("clash");
    edit(
        &mut s,
        "mesh top cube size=1\nobj Top mesh=top pos=0,0,1\nlight Key area power=100\ncam Main pos=0,-5,1\n\
         strip title text=Hi frames=1..9\nsound hum file=hum.wav frames=1..9",
    );
    let before = std::fs::read_to_string(d.join("s.kiln")).unwrap();
    for (l, is, rm) in [
        ("light Top area power=5", "Top is an object", "rm Top"),
        ("cam Top lens=50", "Top is an object", "rm Top"),
        ("obj Key mesh=top", "Key is a light", "rm Key"),
        ("cam Key lens=50", "Key is a light", "rm Key"),
        ("obj Main mesh=top", "Main is a camera", "rm Main"),
        ("light Main sun", "Main is a camera", "rm Main"),
        (
            "sound title file=hum.wav",
            "title is a strip",
            "rm strip title",
        ),
        ("strip hum text=Hi", "hum is a sound", "rm sound hum"),
    ] {
        let (t, e) = s.call("edit", &json!({ "kiln": l }));
        assert!(e && t.contains(is) && t.contains(rm), "{l}: {t}");
        assert_eq!(
            before,
            std::fs::read_to_string(d.join("s.kiln")).unwrap(),
            "{l}"
        );
    }
    // on purpose: take it away first, in the same edit
    edit(&mut s, "rm Top\nlight Top area power=5");
    assert!(line(&d, "light Top ").contains("power=5"));
    edit(
        &mut s,
        "rm strip title\nsound title file=hum.wav frames=1..9",
    );
    assert!(line(&d, "sound title ").contains("hum.wav"));
    // a material of the same name is something else
    edit(&mut s, "mat Top base=1,0,0");
    line(&d, "light Top ");
}

/// What an edit adds is there for all of its lines, whichever comes first.
#[test]
fn lines_about_a_thing_the_edit_adds_wait_for_it() {
    let (mut s, d) = open("waits");
    edit(&mut s, "cam Cam pos=0,-5,1 rot=80,0,0\nmesh ball sphere r=0.3\nobj Hero mesh=ball pos=0,2,0.3\nlight Lamp area power=50 pos=1,-2,3\nclip Go\nobj Old mesh=ball pos=4,0,0");
    let was = std::fs::read_to_string(d.join("s.kiln")).unwrap();
    for l in [
        "cam Cam focus_obj=Mug fstop=2.8",
        "light Lamp only=Mug",
        "light New area power=5 pos=1,0,2 only=Mug\ntrack Go New.power linear 1:5 9:0",
        "obj Hero parent=Mug",
        "body Mug active",
        "body Hero passive\nbody Mug active\njoint Mug fixed to=Hero",
        "track Go Mug.pos linear 1:0,0,0 9:0,0,1",
        "strands Mug count=10 length=0.02",
        "geo Old scatter on=Old inst=Mug density=2",
        "cloth Mug silk",
        "con Hero track_to target=Mug",
        "obj Hero parent=Mug\nobj Hero parent=Old",
    ] {
        let add = "add part=mug name=Mug at=0,0,0";
        let mut got = vec![];
        for t in [format!("{l}\n{add}"), format!("{add}\n{l}")] {
            let (r, e) = s.call("edit", &json!({ "kiln": t }));
            assert!(!e, "{t}\n{r}");
            got.push(std::fs::read_to_string(d.join("s.kiln")).unwrap());
            edit(&mut s, "undo");
            assert_eq!(std::fs::read_to_string(d.join("s.kiln")).unwrap(), was, "{t}: one edit, one undo");
        }
        assert_eq!(got[0], got[1], "{l}: either order makes the same scene");
    }
    // a mistake in such a line is that line's
    let (r, e) = s.call("edit", &json!({"kiln": "add part=mug name=Mug\nbody Mug active mas=3\ncam Cam focus_obj=Mug"}));
    assert!(e && r.starts_with("not in yet: 2 of 3 lines are good, held") && r.contains(" at 2:"), "{r}");
}

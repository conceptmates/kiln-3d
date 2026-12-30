//! What the camera of a new scene does with the first thing it cuts off (`kiln_mcp::odd`).
use kiln_mcp::tools::{Config, Server};
use serde_json::json;
use std::path::Path;

/// A new scene and these edits, one after the other: the last reply, and the file.
fn after(name: &str, edits: &[&str]) -> (String, String) {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("new-cam-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let mut s = Server::new(Config::stub(d.clone(), 0));
    assert!(!s.call("scene", &json!({"open": "r.kiln"})).1);
    let mut last = String::new();
    for e in edits {
        let (t, bad) = s.call("edit", &json!({"kiln": e}));
        assert!(!bad, "{t}");
        last = t;
    }
    (last, std::fs::read_to_string(d.join("r.kiln")).unwrap())
}

const STATUE: &str = "mesh box cube size=1\nobj Statue mesh=box pos=0,0,1 scale=0.6,0.6,2";
const FLOOR: &str = "mesh sheet plane size=20\nobj Floor mesh=sheet";

#[test]
fn what_it_cuts_off_comes_whole_into_the_picture() {
    let (t, f) = after("statue", &[&format!("{STATUE}\n{FLOOR}")]);
    assert!(t.contains("the start camera cut Statue off and shows all of it now, the start lamp beside it: `cam Cam lens=40 pos="), "{t}");
    assert!(f.contains("\ncam Cam lens=40 pos=") && !f.contains("shot=") && !t.contains("Statue frame="), "{t}\n{f}");
    assert!(!t.contains("-0,") && !t.contains("-0`"), "{t}"); // numbers one can copy
    // the thing can go again: nothing holds it
    after("gone", &[STATUE, "rm Statue"]);
    // two of them, both whole, also in the last frame, when the one that comes nearer is the largest
    let two = format!("{STATUE}\nobj Other mesh=box pos=1.5,0,1 scale=0.6,0.6,2\ntimeline fps=24 frames=1..48\nmove Other path via=1.5,0,1/1.5,-2,1");
    let (t, f) = after("two", &[&two]);
    assert!(t.contains("the start camera cut Statue and Other off"), "{t}\n{f}");
}

#[test]
fn the_start_lamp_comes_along() {
    let house = "mesh box cube size=1\nmesh roof cone r1=4.2 r2=0 depth=2 verts=4\n\
                 obj House mesh=box scale=5,4,3 pos=0,0,1.5\nobj Top mesh=roof pos=0,0,4 rot=0,0,45";
    let sun = "light Sun sun strength=3 rot=50,0,30";
    let at = |f: &str, line: &str| -> Vec<f64> {
        let l = f.lines().find(|l| l.starts_with(line)).unwrap_or_default();
        let pos = l.split(" pos=").nth(1).and_then(|p| p.split(' ').next()).unwrap_or_default();
        pos.split(',').filter_map(|x| x.parse().ok()).collect()
    };
    let (t, f) = after("house", &[house]);
    let (cam, key) = (at(&f, "cam Cam"), at(&f, "light Key"));
    assert!(cam[0].abs() < 0.1 && cam[1] < -10.0, "the house from its front: {t}\n{f}");
    assert!(key[0] < -5.0 && key[1] < -6.0 && key[2] > 8.0, "the lamp is not in the house: {t}\n{f}");
    // it is the start lamp still: a sun takes its place
    let (t, f) = after("house-sun", &[house, sun]);
    assert!(t.contains("the start lamp Key is gone") && !f.contains("light Key"), "{t}\n{f}");
    // set by somebody, before the house or after it: it stays
    for (n, edits) in [("lamp-before", ["light Key power=50", house, sun]), ("lamp-after", [house, "light Key power=50", sun])] {
        let (t, f) = after(n, &edits);
        assert!(!t.contains("is gone") && f.contains("light Key") && f.contains("power=50"), "{n}: {t}\n{f}");
        assert_eq!(at(&f, "light Key") == [-1.5, -2.0, 3.0], n == "lamp-before", "{n}: {f}");
    }
}

#[test]
fn it_stays_where_somebody_put_it_and_where_nothing_is_cut() {
    let own = format!("cam Cam pos=0,-3,1\n{STATUE}");
    let three = format!("{STATUE}\nobj B mesh=box pos=-3,0,1 scale=0.6,0.6,2\nobj C mesh=box pos=3,0,1 scale=0.6,0.6,2");
    let cases = [
        ("small", "mesh ball sphere r=0.2\nobj Ball mesh=ball pos=0,0,0.2", "pos=0,-4,1.2"),
        ("wall", "mesh sheet plane size=1\nobj Wall mesh=sheet rot=90,0,0 pos=0,1,3 scale=6,6,1", "pos=0,-4,1.2"),
        ("own", own.as_str(), "pos=0,-3,1"),
        ("three", three.as_str(), "pos=0,-4,1.2"),
    ];
    for (n, e, pos) in cases {
        let (t, f) = after(n, &[e]);
        let cam = f.lines().find(|l| l.starts_with("cam Cam")).unwrap_or_default();
        assert!(!t.contains("the start camera") && cam.contains(pos), "{n}: {t}\n{f}");
    }
    // the second edit brings something small: the statue was cut before, and that was not said to be wrong
    let (t, f) = after("own-back", &[STATUE, "cam Cam lens=50 pos=0,-4,1.2 rot=80,0,0", "mesh ball sphere r=0.2\nobj Ball mesh=ball pos=1,0,0.2"]);
    assert!(!t.contains("the start camera"), "{t}\n{f}");
}

//! `inspect what=realism` / `what=looks` and the edit lines `fix=`, `ignore=`, `add look=` (stub backends).
use kiln_mcp::{Config, Server};
use serde_json::json;

const BALL: &str = "kiln 1
scene real
timeline fps=24 frames=1..48
render mode=fast res=960x640
world color=0.4,0.45,0.5 strength=0.2
mat paint base=0.5,0.12,0.08 rough=0.45
mat floor base=0.3,0.28,0.25 rough=0.6
mesh ball sphere r=0.4 seg=128 rings=64
mesh plane plane size=12
obj Floor mesh=plane mat=floor
obj Ball mesh=ball mat=paint pos=0,0,0.4
clip Move
track Move Ball.pos linear 6:0,0,0.4 20:0.8,0,0.4 40:0.2,0,0.4
light Sun sun strength=4 rot=40,0,35
cam Cam lens=50 pos=0,-5,1.4 rot=78,0,0
";

fn open(name: &str, text: &str) -> (Server, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("kiln_realism_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("s.kiln"), text).unwrap();
    let mut s = Server::new(Config::stub(dir.clone(), 0));
    let (t, err) = s.call("scene", &json!({"open": "s.kiln"}));
    assert!(!err, "{t}");
    (s, dir)
}

fn ask(s: &mut Server, tool: &str, a: serde_json::Value) -> String {
    let (t, err) = s.call(tool, &a);
    assert!(!err, "{t}");
    t
}

fn number(list: &str, rule: &str) -> usize {
    let l = list
        .lines()
        .find(|l| l.split_whitespace().nth(1).map(|w| w.trim_end_matches(':')) == Some(rule))
        .unwrap_or_else(|| panic!("no {rule} in {list}"));
    l.split_whitespace().next().unwrap().parse().unwrap()
}

#[test]
fn a_listed_fix_is_applied_on_request_only() {
    let (mut s, dir) = open("fix", BALL);
    let (t, err) = s.call("edit", &json!({"kiln": "fix=1"}));
    assert!(err && t.contains("what=realism"), "{t}");
    let list = ask(&mut s, "inspect", json!({"what": "realism"}));
    assert!(kiln_check::tokens(&list) <= 250, "{list}");
    let text = std::fs::read_to_string(dir.join("s.kiln")).unwrap();
    assert!(
        text.contains("linear 6:"),
        "looking changes nothing: {text}"
    );

    let n = number(&list, "linear-keys");
    let t = ask(&mut s, "edit", json!({"kiln": format!("fix={n}")}));
    assert!(
        t.starts_with("ok rev") && t.contains("fixed: linear-keys:Ball"),
        "{t}"
    );
    let text = std::fs::read_to_string(dir.join("s.kiln")).unwrap();
    let tr: Vec<&str> = text.lines().filter(|l| l.starts_with("track ")).collect();
    assert!(
        tr.len() == 1 && tr[0].contains("cubic") && !tr[0].contains("linear"),
        "{tr:?}"
    );

    // the same number again: said, nothing changed; a number the list never had: an error
    let t = ask(&mut s, "edit", json!({"kiln": format!("fix={n}")}));
    assert!(
        t.contains("no longer there") && t.starts_with("unchanged"),
        "{t}"
    );
    let (t, err) = s.call("edit", &json!({"kiln": "fix=99"}));
    assert!(err && t.contains("no finding 99"), "{t}");
    ask(&mut s, "edit", json!({"kiln": "undo"}));
    let text = std::fs::read_to_string(dir.join("s.kiln")).unwrap();
    assert!(text.contains("linear 6:"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn named_fixes_leave_none_of_the_listed_and_ignore_stays_in_the_file() {
    let (mut s, dir) = open("all", BALL);
    let list = ask(&mut s, "inspect", json!({"what": "realism"}));
    let n = number(&list, "linear-keys");
    let t = ask(
        &mut s,
        "edit",
        json!({"kiln": format!("ignore={n}; obj Ball rot=0,0,10")}),
    );
    assert!(t.contains("ignored from now on: linear-keys:Ball"), "{t}");
    let text = std::fs::read_to_string(dir.join("s.kiln")).unwrap();
    assert!(
        text.contains("check_ignore") && text.contains("linear-keys:Ball"),
        "{text}"
    );
    let list = ask(&mut s, "inspect", json!({"what": "realism"}));
    assert!(
        !list.contains("linear-keys") && list.contains("1 ignored"),
        "{list}"
    );
    let rules: Vec<&str> = list
        .lines()
        .skip(1)
        .filter(|l| !l.starts_with([' ', '+']))
        .map(|l| l.split_whitespace().nth(1).unwrap().trim_end_matches(':'))
        .collect();
    ask(
        &mut s,
        "edit",
        json!({"kiln": format!("fix={}", rules.join(","))}),
    );
    let after = ask(&mut s, "inspect", json!({"what": "realism"}));
    for rule in rules {
        assert!(!after.contains(rule), "{rule} still in {after}");
    }
    ask(&mut s, "edit", json!({"kiln": "ignore=none"}));
    let list = ask(&mut s, "inspect", json!({"what": "realism"}));
    assert!(list.contains("linear-keys"), "{list}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_look_is_found_read_and_put_on_the_scene() {
    let (mut s, dir) = open("look", BALL);
    let t = ask(
        &mut s,
        "inspect",
        json!({"what": "looks", "sel": "night city signs"}),
    );
    assert!(
        t.contains("neon-night") && kiln_check::tokens(&t) <= 120,
        "{t}"
    );
    let t = ask(&mut s, "inspect", json!({"what": "looks", "sel": "clay"}));
    assert!(t.contains("KEEP") && t.contains("RISK"), "{t}");
    let t = ask(&mut s, "edit", json!({"kiln": "add look=clay"}));
    assert!(t.contains("look clay"), "{t}");
    let text = std::fs::read_to_string(dir.join("s.kiln")).unwrap();
    assert!(
        text.contains("LookKey") || text.contains("light Look"),
        "{text}"
    );
    assert!(
        text.contains("obj Ball"),
        "the scene's own things stay: {text}"
    );
    // side by side before one is taken
    ask(&mut s, "edit", json!({"kiln": "undo"}));
    let before = std::fs::read_to_string(dir.join("s.kiln")).unwrap();
    let t = ask(
        &mut s,
        "edit",
        json!({"kiln": "try add look=clay\ntry red: mat paint base=1,0,0"}),
    );
    assert!(
        t.starts_with("2 versions") && t.contains("\n1: ") && !t.contains("E_"),
        "{t}"
    );
    assert_eq!(std::fs::read_to_string(dir.join("s.kiln")).unwrap(), before);
    ask(&mut s, "edit", json!({"kiln": "use 1"}));
    assert_eq!(std::fs::read_to_string(dir.join("s.kiln")).unwrap(), text);
    let (t, err) = s.call("edit", &json!({"kiln": "add look=nope"}));
    assert!(err && t.contains("nearest"), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

fn render(s: &mut Server, frame: i32) -> String {
    ask(
        s,
        "render",
        json!({"mode": "fast", "frames": frame.to_string(), "out": "a.png", "wait": true}),
    )
}

/// A render reply names the worst thing left with its fix, each thing once, in at most 30 tokens; the fix works by
/// that name without opening the list.
#[test]
fn a_render_reply_names_the_worst_thing_left() {
    let (mut s, _) = open("hint", BALL);
    let t = render(&mut s, 20);
    let l = t.lines().last().unwrap().to_string();
    let rule = l.split_whitespace().nth(1).unwrap().trim_end_matches(':');
    assert!(l.starts_with("fake: "), "{t}");
    let fix = l.split("(edit ").nth(1).unwrap();
    assert!(
        fix.starts_with(&format!("fix={rule}")) || fix.contains('='),
        "{l}"
    );
    assert!(kiln_check::tokens(&l) <= 30, "{l}");
    assert!(!render(&mut s, 20).contains(&l), "said once");
    let t = ask(&mut s, "edit", json!({"kiln": format!("fix={rule}")}));
    assert!(t.contains("fixed: ") && !t.contains("no longer"), "{t}");
}

const FERN: &str = "kiln 1
scene fern
render mode=pt res=640x360
world color=0.04,0.05,0.07
mat ground base=0.35,0.3,0.25 rough=0.8 x={\"jolteon_shader\":\"rough=0.7+0.2*noise(pos*2);base=base*(0.8+0.4*noise(pos))\"}
mat leaf base=0.1,0.4,0.08 rough=0.8 alpha=mask x={\"jolteon_shader\":\"base=base*(0.8+0.4*noise(pos))\"}
mesh floor plane size=12
mesh blade plane size=1.4
obj Floor mesh=floor mat=ground
obj Leaf1 mesh=blade mat=leaf pos=0,0,0.8 rot=60,0,20
light Key sun strength=3 temp=5000 angle=2 rot=50,0,-50
cam Cam lens=50 pos=0.5,-6,2 rot=76,0,0
";

/// Without Blender every render is native, whatever `render mode=` says: the rules for native renders count.
#[test]
fn without_blender_the_native_rules_count() {
    let flat = FERN
        .replace("render mode=pt", "render mode=blender")
        .replace(
            "rough=0.8 x={\"jolteon_shader\":\"rough=0.7+0.2*noise(pos*2);",
            "rough=0.4 x={\"jolteon_shader\":\"",
        );
    for blender in [true, false] {
        let dir =
            std::env::temp_dir().join(format!("kiln_realism_nb{blender}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("s.kiln"), &flat).unwrap();
        let mut c = Config::stub(dir.clone(), 0);
        if !blender {
            c.blender = Err("not here".into());
        }
        let mut s = Server::new(c);
        ask(&mut s, "scene", json!({"open": "s.kiln"}));
        let l = ask(&mut s, "inspect", json!({"what": "realism"}));
        assert_eq!(l.contains("flat-rough"), !blender, "{l}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

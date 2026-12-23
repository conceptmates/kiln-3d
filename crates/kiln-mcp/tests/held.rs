//! A list with a mistake in it: nothing goes in, Kiln holds it, and the corrected lines alone put all of it in, once.
use kiln_mcp::{Config, Server};
use serde_json::json;
use std::path::{Path, PathBuf};

const SCENE: &str = "kiln 1\nscene part\nmat Red base=0.8,0.1,0.1\nmesh ball sphere r=0.5\nmesh box cube size=1\nobj Old mesh=ball mat=Red\nobj Keep mesh=box pos=3,0,0\n";

fn start(d: &Path) -> Server {
    let mut s = Server::new(Config::stub(d.to_path_buf(), 0));
    let (t, e) = s.call("scene", &json!({"open": "s.kiln"}));
    assert!(!e, "{t}");
    s
}

fn open(name: &str) -> (Server, PathBuf) {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("held-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("s.kiln"), SCENE).unwrap();
    (start(&d), d)
}

fn edit(s: &mut Server, k: &str) -> String {
    let (t, e) = s.call("edit", &json!({ "kiln": k }));
    assert!(!e, "{k}\n{t}");
    t
}

/// An edit that is not in: its reply. The file is what it was.
fn held(s: &mut Server, d: &Path, k: &str, good: &str) -> String {
    let was = text(d);
    let (t, e) = s.call("edit", &json!({ "kiln": k }));
    assert!(e && t.starts_with(&format!("not in yet: {good} lines are good, held. ")), "{k}\n{t}");
    assert_eq!(text(d), was, "{k}");
    t
}

fn text(d: &Path) -> String {
    std::fs::read_to_string(d.join("s.kiln")).unwrap()
}

/// The line of the scene that starts with `head`.
fn line(d: &Path, head: &str) -> String {
    text(d).lines().find(|l| l.starts_with(head)).unwrap_or_default().to_string()
}

/// The scene `k` makes when there is no mistake in it.
fn whole(name: &str, k: &str) -> String {
    let (mut s, d) = open(name);
    edit(&mut s, k);
    text(&d)
}

/// The `fix N: ..` lines of a reply.
fn fixes(t: &str) -> String {
    t.lines().filter(|l| l.starts_with("fix ")).collect::<Vec<_>>().join("\n")
}

#[test]
fn three_bad_lines_of_sixty_and_three_corrected_ones() {
    let mut l: Vec<String> = (0..57).map(|i| format!("obj B{i} mesh=ball pos={i},0,0")).collect();
    l.insert(5, "obj X1 mesh=nothing pos=0,0,1".into());
    l.insert(20, "wobble Y a=1".into());
    l.insert(40, "obj X2 mesh=ball pos=abc".into());
    let (mut s, d) = open("sixty");
    let t = held(&mut s, &d, &l.join("\n"), "57 of 60");
    for at in ["at 6:", "at 21:", "at 41:"] {
        assert!(t.contains(at), "{at} in {t}");
    }
    let t = edit(&mut s, "fix 6: obj X1 mesh=box pos=0,0,1\nfix 21: -\nfix 41: obj X2 mesh=ball pos=0,0,2");
    assert!(t.starts_with("ok rev 1: ") && !t.contains("held"), "{t}");
    // the same scene as the right list at once, in its own order
    l[5] = "obj X1 mesh=box pos=0,0,1".into();
    l[40] = "obj X2 mesh=ball pos=0,0,2".into();
    l.remove(20);
    assert_eq!(text(&d), whole("sixty-whole", &l.join("\n")));
    // one undo takes all of it back
    edit(&mut s, "undo");
    assert_eq!(text(&d), SCENE);
}

#[test]
fn a_new_mistake_is_held_again_and_the_right_ones_stay() {
    let (mut s, d) = open("again");
    held(&mut s, &d, "mat A foo=1\nobj B mesh=nothing\nobj C mesh=ball", "1 of 3");
    let t = held(&mut s, &d, "fix 1: mat A rough=0.4\nfix 2: obj B mesh=nix", "2 of 3");
    assert!(t.contains(" at 2:") && !t.contains(" at 1:") && t.contains("nix"), "{t}");
    let t = edit(&mut s, "fix 2: obj B mesh=box");
    assert!(t.starts_with("ok rev"), "{t}");
    assert!(line(&d, "mat A").contains("rough=0.4") && line(&d, "obj B") == "obj B mesh=box" && !line(&d, "obj C").is_empty());
    // the list is done
    let (t, e) = s.call("edit", &json!({"kiln": "fix 2: -"}));
    assert!(e && t.contains("no list is held"), "{t}");
}

#[test]
fn the_fix_kiln_offers_goes_in_as_it_stands() {
    let (mut s, d) = open("offer");
    let t = held(&mut s, &d, "mat Wall base=0.5,0.5,0.5 ruogh=0.4\nobj Old mat=Wall", "1 of 2");
    assert_eq!(fixes(&t), "fix 1: mat Wall base=0.5,0.5,0.5 rough=0.4", "{t}");
    edit(&mut s, &fixes(&t));
    assert!(line(&d, "mat Wall").contains("rough=0.4") && line(&d, "obj Old").contains("mat=Wall"));
}

#[test]
fn fix_alone_leaves_out_the_wrong_lines_and_says_all_of_it() {
    // what hangs on a wrong line, and a removal that may have been meant with it
    let (mut s, d) = open("rest");
    held(&mut s, &d, "rm Old\nobj Car mesh=nothing\nobj Wheel mesh=ball parent=Car\nobj Nut mesh=ball parent=Wheel\nobj Tree mesh=ball pos=5,0,0", "4 of 5");
    let t = edit(&mut s, "fix");
    let left = t.split("left out").nth(1).unwrap_or_else(|| panic!("{t}"));
    for l in ["1: rm Old", "2: obj Car mesh=nothing", "3: obj Wheel", "4: obj Nut"] {
        assert!(left.contains(l), "{l} in {t}");
    }
    assert!(t.starts_with("ok rev") && !left.contains("Tree"), "{t}");
    assert!(!line(&d, "obj Tree").is_empty() && !line(&d, "obj Old").is_empty() && line(&d, "obj Wheel").is_empty());
    // corrected ones and the rest in one call
    let (mut s, d) = open("rest-too");
    held(&mut s, &d, "mat A foo=1\nmat B foo=1\nmat C rough=0.5", "1 of 3");
    let t = edit(&mut s, "fix 1: mat A rough=0.1\nfix");
    assert!(t.contains("2: mat B foo=1") && !line(&d, "mat A").is_empty() && line(&d, "mat B").is_empty(), "{t}");
    // nothing would be left
    let (mut s, d) = open("rest-none");
    held(&mut s, &d, "mat A foo=1\nobj B mesh=ball mat=A", "1 of 2");
    let (t, e) = s.call("edit", &json!({"kiln": "fix"}));
    assert!(e && t.contains("nothing would be left"), "{t}");
    assert_eq!(text(&d), SCENE);
}

#[test]
fn the_whole_list_sent_again_is_just_an_edit() {
    let (mut s, d) = open("whole");
    let list = "obj Old pos+=0.5,0,0\nadd part=cube w=0.2 at=3,0,0\nadd part=cube w=0.3 at=2,0,0 name=Box\nmat Green base=0,1,0";
    held(&mut s, &d, &format!("{list}\nmat Blue foo=1"), "4 of 5");
    let t = edit(&mut s, &format!("{list}\nmat Blue base=0,0,1"));
    assert!(t.starts_with("ok rev") && t.contains("\nin place of the held list\n") && !t.contains("not in this one"), "{t}");
    assert_eq!(text(&d), whole("whole-once", &format!("{list}\nmat Blue base=0,0,1")));
}

#[test]
fn other_edits_and_pictures_say_that_a_list_waits() {
    let (mut s, d) = open("waits");
    held(&mut s, &d, "mat A foo=1\nobj Tree mesh=ball", "1 of 2");
    let t = edit(&mut s, "obj Keep pos=4,0,0");
    assert!(t.starts_with("ok rev") && t.contains("\nstill held, not in the scene: a list of 2 lines, wrong: 1."), "{t}");
    assert_eq!(line(&d, "obj Keep"), "obj Keep mesh=box pos=4,0,0");
    // a wrong single line is refused as ever and holds nothing
    let (t, e) = s.call("edit", &json!({"kiln": "obj Keep foo=1"}));
    assert!(e && t.starts_with("E_") && t.contains("still held"), "{t}");
    let (t, _) = s.call("render", &json!({}));
    assert!(t.contains("still held"), "{t}");
    // a line of the list sent by itself: it would be done twice
    let t = edit(&mut s, "obj Tree mesh=ball\nobj Keep pos=4,0,0");
    assert!(t.contains("in place of the held list; not in this one:\n1: mat A foo=1") && !t.contains("still held"), "all right lines are in, the list is done: {t}");
    held(&mut s, &d, "mat A foo=1\nobj Tree mesh=ball\nobj Keep pos+=0,0,1", "2 of 3");
    let t = edit(&mut s, "obj Keep pos+=0,0,1");
    assert!(t.contains("in the held list, too: 3; `fix` would do them again") && t.contains("still held"), "{t}");
    edit(&mut s, "obj Keep pos=4,0,0");
    // another server, as the next call from a shell is
    drop(s);
    let mut s = start(&d);
    let t = edit(&mut s, "fix 1: mat A rough=0.4");
    assert!(t.starts_with("ok rev") && !t.contains("held"), "{t}");
    assert!(!line(&d, "obj Tree").is_empty() && line(&d, "obj Keep").contains("pos=4,0,1"));
}

/// A shot of nothing is only seen when the edit is made.
#[test]
fn fix_alone_gets_past_a_shot_of_nothing() {
    let (mut s, d) = open("shot");
    let t = held(&mut s, &d, "obj Nothing pos=0,0,1\ncam Hero shot=closeup of=Nothing\nobj Tree mesh=ball", "2 of 3");
    assert!(t.contains("E_SHOT at 2:") || t.contains("cam Hero"), "{t}");
    let t = edit(&mut s, "fix");
    assert!(t.contains("2: cam Hero") && !line(&d, "obj Tree").is_empty() && line(&d, "cam Hero").is_empty(), "{t}");
}

#[test]
fn undo_drops_the_held_list_and_then_takes_back_the_last_edit() {
    let (mut s, d) = open("undo");
    edit(&mut s, "obj Keep pos=4,0,0");
    let now = text(&d);
    held(&mut s, &d, "mat A foo=1\nobj Tree mesh=ball", "1 of 2");
    let t = edit(&mut s, "undo");
    assert!(t.contains("the held list of 2 lines is gone") && t.contains("nothing of it was in"), "{t}");
    assert_eq!(text(&d), now);
    edit(&mut s, "undo");
    assert_eq!(text(&d), SCENE);
    edit(&mut s, "obj Keep pos=4,0,0\nobj Old pos=4,0,0");
    held(&mut s, &d, "mat A foo=1\nobj Tree mesh=ball", "1 of 2");
    let t = edit(&mut s, "undo 1");
    assert!(t.contains("the held list of 2 lines is gone, too") && !t.contains("still held"), "{t}");
    assert_eq!(text(&d), SCENE);
    // dropped, so another one can be held
    held(&mut s, &d, "mat A foo=1\nobj Tree mesh=ball", "1 of 2");
    edit(&mut s, "undo");
    held(&mut s, &d, "obj Bush mesh=ball\nmat B foo=1\nmat C rough=1", "2 of 3");
    edit(&mut s, "fix 2: -");
    assert!(line(&d, "obj Tree").is_empty() && !line(&d, "obj Bush").is_empty());
}

#[test]
fn numbers_are_lines_or_statements() {
    let (mut s, d) = open("numbers");
    // empty lines and comments count, as in the text that was sent
    let t = held(&mut s, &d, "# plan; rm Old\n\nmat A rough=1\n\nmat B foo=1", "1 of 2");
    assert!(t.contains(" at 5:"), "{t}");
    // statements on one line are counted
    edit(&mut s, "undo");
    let t = held(&mut s, &d, "mat A rough=1; mat B foo=1; obj Tree mesh=ball; mat C foo=2", "2 of 4");
    assert!(t.contains(" at 2:") && t.contains(" at 4:") && t.contains("N counts the statements"), "{t}");
    edit(&mut s, "fix 2: mat B rough=1; fix 4: -");
    assert!(!line(&d, "mat B").is_empty() && line(&d, "mat C").is_empty());
    // a block is one line of the list; where in it the mistake is stands apart from the number
    let (mut s, d) = open("block");
    let t = held(&mut s, &d, "mat Blue base=0,0,1\ncode Bad {\n  let a = 1;\n  nonsense(;\n}\nobj Tree mesh=ball", "2 of 3");
    assert!(t.contains(" at 2 (line 3 inside it"), "{t}");
    edit(&mut s, "fix 2: code Bad {\n  box(size=1)\n}");
    assert!(line(&d, "code Bad").starts_with("code Bad") && !line(&d, "obj Tree").is_empty());
}

#[test]
fn every_wrong_line_has_its_number() {
    let (mut s, d) = open("many");
    let l: Vec<String> = (1..=20).map(|i| if i % 2 == 0 { format!("mat M{i} foo=1") } else { format!("mat M{i} rough=0.5") }).collect();
    let t = held(&mut s, &d, &l.join("\n"), "10 of 20");
    assert!(t.contains("also wrong: 18,20") && !t.contains(" more"), "{t}");
}

#[test]
fn one_statement_is_not_held() {
    let (mut s, d) = open("one");
    for k in ["mat Red foo=1", "wobble Y", "obj A mesh=nothing"] {
        let (t, e) = s.call("edit", &json!({ "kiln": k }));
        assert!(e && t.starts_with("E_") && !t.contains("held"), "{k}: {t}");
        assert_eq!(text(&d), SCENE);
    }
    for k in ["", "   ", "# only a comment", "# old plan; rm Old"] {
        let (t, e) = s.call("edit", &json!({ "kiln": k }));
        assert!(e && t.contains("empty edit"), "{k:?}: {t}");
        assert_eq!(text(&d), SCENE);
    }
}

#[test]
fn fix_says_what_it_cannot_do() {
    let (mut s, d) = open("wrong-fix");
    held(&mut s, &d, "mat A foo=1\nobj Tree mesh=ball", "1 of 2");
    for (k, why) in [("fix 9: -", "no line 9 in the held list"), ("fix 1:", "says nothing"), ("fix 1,2: mat A rough=1", "one line for several numbers")] {
        let (t, e) = s.call("edit", &json!({ "kiln": k }));
        assert!(e && t.contains(why), "{k}: {t}");
        assert_eq!(text(&d), SCENE);
    }
    edit(&mut s, "fix 1: mat A rough=1");
}

/// A skin without joints made a file that nothing could open again, `undo` neither.
#[test]
fn a_skin_without_joints_is_a_mistake() {
    let (mut s, d) = open("skin");
    for k in ["skin S", "skin S\nrewrite", "skin S joints=\nrewrite"] {
        let (t, e) = s.call("edit", &json!({ "kiln": k }));
        assert!(e && t.contains("joints") | t.contains("unknown obj"), "{k}: {t}");
        assert_eq!(text(&d), SCENE);
    }
    s.call("edit", &json!({"kiln": "undo"}));
    edit(&mut s, "obj Old pos=0,0,1");
    edit(&mut s, "undo");
    assert_eq!(text(&d), SCENE);
}

/// What still uses a thing is named, not what the parser misses.
#[test]
fn removing_a_thing_that_is_in_use_says_by_what() {
    let (mut s, d) = open("in-use");
    edit(&mut s, "light Key area power=50 pos=1,-2,3 only=Keep\nobj Hat mesh=ball");
    let was = text(&d);
    let t = held(&mut s, &d, "rm Hat\nrm mesh box", "1 of 2");
    assert!(t.contains(" at 2:") && t.contains("rm box: `obj Keep mesh=box ..` still uses it") && !t.contains("make it first"), "{t}");
    edit(&mut s, "undo");
    let (t, e) = s.call("edit", &json!({"kiln": "rm mesh box"}));
    assert!(e && t.contains("still uses it"), "{t}");
    assert_eq!(text(&d), was);
}

/// A mesh that is there already is never made into another shape by a line that is offered.
#[test]
fn an_offered_line_leaves_other_things_alone() {
    let (mut s, d) = open("offered");
    edit(&mut s, "mesh sphereMesh cube size=3\nobj Rock mesh=sphereMesh");
    let was = text(&d);
    let (t, e) = s.call("edit", &json!({"kiln": "obj Moon mesh=sphere pos=0,0,5"}));
    assert!(e && !t.contains("mesh sphereMesh sphere") && t.contains("`mesh MoonMesh sphere; obj Moon mesh=MoonMesh pos=0,0,5`"), "{t}");
    let (t, e) = s.call("edit", &json!({"kiln": "obj Rock mesh=sphere"}));
    assert!(e && t.contains("`mesh RockMesh sphere; obj Rock mesh=RockMesh`"), "{t}");
    assert_eq!(text(&d), was);
}

/// `rm` of what is not there is done already: it is said, and it holds nothing up.
#[test]
fn removing_what_is_not_there_is_done() {
    let (mut s, d) = open("nothing");
    let t = edit(&mut s, "rm Zebra\nobj Keep pos=1,0,0\nadd part=cube name=Zebra at=0,3,0");
    assert!(t.starts_with("ok rev 1") && t.contains("! rm Zebra: nothing has that name"), "{t}");
    assert!(line(&d, "obj Keep").contains("pos=1,0,0") && !line(&d, "obj Zebra").is_empty());
    let was = text(&d);
    // several words in one line: one that is no name makes it wrong
    let (t, e) = s.call("edit", &json!({"kiln": "rm Giraffe Zebra Mug"}));
    assert!(e && t.contains("nothing named 'Giraffe'"), "{t}");
    assert_eq!(text(&d), was);
    let t = edit(&mut s, "rm Giraffe");
    assert!(t.starts_with("unchanged @rev 1") && t.contains("! rm Giraffe: nothing has that name"), "{t}");
    assert_eq!(text(&d), was);
}

/// A name that is like one in the scene may be a slip: the list is held, the near name is offered and stays.
#[test]
fn removing_nearly_a_name_is_asked_about() {
    let (mut s, d) = open("nearly");
    let t = held(&mut s, &d, "rm Kep\nobj Old pos=1,0,0", "1 of 2");
    assert!(t.contains("nothing named 'Kep'") && t.contains("'Keep'"), "{t}");
    edit(&mut s, "fix 1: rm Keep");
    assert!(line(&d, "obj Keep").is_empty() && line(&d, "obj Old").contains("pos=1,0,0"));
    // the word for a kind is no name: the thing that is called like that stays
    let was = text(&d);
    for l in ["rm mesh Old", "rm objects", "rm lights"] {
        let (t, e) = s.call("edit", &json!({ "kiln": l }));
        assert!(e, "{l}: {t}");
        assert_eq!(text(&d), was, "{l}");
    }
}

/// A refused edit: its reply; the scene stays.
fn no(s: &mut Server, d: &Path, k: &str) -> String {
    let was = text(d);
    let (t, e) = s.call("edit", &json!({ "kiln": k }));
    assert!(e, "{k}: {t}");
    assert_eq!(text(d), was, "{k}");
    t
}

/// The lines a reply offers for a held list, as they stand between the backticks.
fn offered(t: &str) -> Vec<String> {
    let of = |l: &str| if l.starts_with("fix ") { vec![l.to_string()] } else { l.split('`').skip(1).step_by(2).filter(|l| l.starts_with("fix ") && !l.contains('<') && *l != "fix N: -").map(String::from).collect() };
    t.lines().skip(1).flat_map(of).collect()
}

/// One number is one statement: what came in beside a wrong line has a number of its own and stays.
#[test]
fn a_fix_replaces_exactly_one_statement() {
    let (mut s, d) = open("one-number");
    held(&mut s, &d, "obj Keep pos=0,0,1\nobj B mesh=nix\nmat Blue base=0,0,1", "2 of 3");
    let t = held(&mut s, &d, "fix 2: mesh b cube size=0.5\nobj D mesh=box pos=3,0,0\nobj B mesh=b poss=1,0,0", "4 of 5");
    assert!(t.contains(" at 2.2:") && t.contains("new numbers:\n2.1: obj D mesh=box pos=3,0,0\n2.2: obj B"), "{t}");
    // the line it prints, as it stands, and nothing of the others is lost
    assert_eq!(fixes(&t), "fix 2.2: obj B mesh=b pos=1,0,0", "{t}");
    edit(&mut s, &fixes(&t));
    assert!(line(&d, "mesh b ").contains("size=0.5") && !line(&d, "obj D").is_empty() && line(&d, "obj B").contains("pos=1,0,0") && !line(&d, "mat Blue").is_empty(), "{}", text(&d));
    // the first of them is the wrong one
    let (mut s, d) = open("one-number-first");
    held(&mut s, &d, "obj B mesh=box\nobj C mesh=box color=red", "1 of 2");
    let t = held(&mut s, &d, "fix 2: mat CMat base=#ff0000 rouh=0.3; obj C mesh=box mat=CMat", "2 of 3");
    edit(&mut s, &fixes(&t));
    assert!(line(&d, "mat CMat").contains("rough=0.3") && line(&d, "obj C").contains("mat=CMat"));
    // the same number twice: both, in order
    let (mut s, d) = open("one-number-twice");
    held(&mut s, &d, "obj Old pos=1,0,0\nobj Z mesh=nix", "1 of 2");
    edit(&mut s, "fix 2: mat Red base=1,0,0\nfix 2: obj Z mesh=box mat=Red");
    assert!(!line(&d, "mat Red").is_empty() && line(&d, "obj Z").contains("mat=Red"));
    let (mut s, d) = open("one-number-semi");
    held(&mut s, &d, "obj B mesh=box foo=1\nobj C mesh=box", "1 of 2");
    edit(&mut s, "fix 1: obj B mesh=box; fix 1: obj D mesh=box pos=8,0,0");
    assert!(["obj B", "obj C", "obj D"].iter().all(|l| !line(&d, l).is_empty()));
}

/// A number inside a block is said apart from the number that `fix N:` takes.
#[test]
fn a_mistake_in_a_block_has_the_number_of_the_block() {
    let bad = "code Row {\n  for i in 0..3 { bxo(pos=[i,3,0.2], size=0.3) }\n}";
    let good = bad.replace("bxo", "box");
    let (mut s, d) = open("inside");
    let t = held(&mut s, &d, &format!("obj Keep pos=0,0,1; obj B mesh=box pos=2,0,0\n{bad}\nobj D mesh=box pos=4,0,0\nobj E mesh=box pos=6,0,0"), "4 of 5");
    assert!(t.contains("E_CODE at 3 (line 2 inside it, column ") && !t.contains(" at 4"), "{t}");
    let t = no(&mut s, &d, &format!("fix 4: {good}"));
    assert!(t.contains("line 4 is not one of the wrong ones: `obj D mesh=box pos=4,0,0`") && t.contains("wrong: 3"), "{t}");
    edit(&mut s, &format!("fix 3: {good}"));
    assert!(["obj B", "obj D", "obj E", "code Row"].iter().all(|l| !line(&d, l).is_empty()));
    // a correction that is longer than its line
    let (mut s, d) = open("inside-long");
    held(&mut s, &d, "obj P mesh=box\nmat X base=redd\nobj D mesh=box mat=X\nobj E mesh=box\nobj F mesh=box", "4 of 5");
    let t = held(&mut s, &d, "fix 2: mat X {\n  base = #ff0000 // red\n  rough = 0.4\n  metall = 1\n}", "4 of 5");
    assert!(t.contains("E_PARSE at 2 (line 4 inside it"), "{t}");
    assert!(no(&mut s, &d, "fix 5: mat X base=1,0,0").contains("line 5 is not one of the wrong ones"));
    edit(&mut s, "fix 2: mat X base=1,0,0");
    assert!(["obj D", "obj E", "obj F"].iter().all(|l| !line(&d, l).is_empty()));
}

/// Corrections in another form are read when they are clear; else they are refused, and the held list stays.
#[test]
fn a_held_list_is_not_lost_for_a_slip_in_the_form() {
    let list = "obj B mesh=box pos=1,0,0\nobj Z mesh=nix\nobj Y mesh=nix\nobj Keep pos=0,0,1\nmat Red base=1,0,0";
    let right = list.replace("nix", "box");
    for (i, form) in ["fix 2 obj Z mesh=box\nfix 3 obj Y mesh=box", "Fix 2: obj Z mesh=box\nFix 3: obj Y mesh=box", "fix line 2: obj Z mesh=box\nfix line 3: obj Y mesh=box",
        "2: obj Z mesh=box\n3: obj Y mesh=box", "`fix 2: obj Z mesh=box`\n`fix 3: obj Y mesh=box`", "fix #2: obj Z mesh=box\nfix #3: obj Y mesh=box"].iter().enumerate() {
        let (mut s, d) = open(&format!("form{i}"));
        held(&mut s, &d, list, "3 of 5");
        let t = edit(&mut s, form);
        assert!(!t.contains("held"), "{form}: {t}");
        assert_eq!(text(&d), whole("form-right", &right), "{form}");
    }
    let (mut s, d) = open("form-wrong");
    held(&mut s, &d, list, "3 of 5");
    for k in ["obj Q mesh=box\nfix 2: obj Z mesh=box\nfix 3: obj Y mesh=box", "fix the second: obj Z mesh=box", "fix\nobj X mesh=box pos=0,5,0\nmat Red base=1,1,0", "fix; obj X mesh=box", "fix 2 3: obj Z mesh=box"] {
        let t = no(&mut s, &d, k);
        assert!(t.starts_with("E_FIX") && t.contains("a list of 5 lines, wrong: 2,3"), "{k}: {t}");
    }
    edit(&mut s, "fix 2: obj Z mesh=box\nfix 3: obj Y mesh=box");
    assert_eq!(text(&d), whole("form-wrong-right", &right));
}

/// Another list with a mistake is refused, and the one that waits stays; one without goes in.
#[test]
fn a_second_list_does_not_take_the_place_of_the_first() {
    let (mut s, d) = open("second");
    held(&mut s, &d, "obj B mesh=box pos=4,0,0\nobj D mesh=box pos=6,0,0\nmat Gold bar=1\nobj Keep mat=Gold", "3 of 4");
    let t = no(&mut s, &d, "obj X mesh=nix pos=0,5,0\nobj Y mesh=box pos=0,7,0\nobj W mesh=box pos=0,9,0");
    assert!(t.contains("it is not held: another list is") && t.contains("a list of 4 lines, wrong: 3") && t.contains("nix"), "{t}");
    let t = edit(&mut s, "obj Y mesh=box pos=0,7,0\nobj W mesh=box pos=0,9,0");
    assert!(t.starts_with("ok rev 1") && t.contains("still held, not in the scene: a list of 4 lines, wrong: 3"), "{t}");
    edit(&mut s, "fix 3: mat Gold base=1,1,0");
    assert!(["obj B", "obj D", "obj Y", "obj W", "mat Gold"].iter().all(|l| !line(&d, l).is_empty()) && line(&d, "obj Keep").contains("mat=Gold"));
    // the same list with another mistake is held in its place, and what is no longer in it is said
    let (mut s, d) = open("second-same");
    held(&mut s, &d, "obj B mesh=box\nobj D mesh=box\nobj E mesh=box\nmat Gold bar=1", "3 of 4");
    let t = held(&mut s, &d, "obj B mesh=box\nobj D mesh=box\nmat Gold bra=1", "2 of 3");
    assert!(t.contains("in place of the held list; not in this one:\n3: obj E mesh=box"), "{t}");
    edit(&mut s, "fix 3: -");
    assert!(line(&d, "obj E").is_empty() && !line(&d, "obj D").is_empty());
}

/// A list without a right line, sent again put right, is done; a corrected line sent by itself is spoken of.
#[test]
fn a_list_that_is_in_is_not_held_any_more() {
    let (mut s, d) = open("all-wrong");
    held(&mut s, &d, "obj Keep pos+=0,0,1y\nobj N mesh=nix", "0 of 2");
    let t = edit(&mut s, "obj Keep pos+=0,0,1\nobj N mesh=box");
    assert!(t.contains("in place of the held list") && !t.contains("still held"), "{t}");
    assert!(no(&mut s, &d, "fix 1: obj Keep pos+=0,0,1").contains("no list is held"));
    edit(&mut s, "undo");
    assert_eq!(text(&d), SCENE);
    let (mut s, d) = open("one-by-itself");
    held(&mut s, &d, "obj Keep pos+=0,0,1y\nobj B mesh=box", "1 of 2");
    let t = edit(&mut s, "obj Keep pos+=0,0,1");
    assert!(t.contains("line 1 of the held list seems to be in this edit: `fix` alone puts in the rest"), "{t}");
    edit(&mut s, "fix");
    assert!(!line(&d, "obj B").is_empty() && line(&d, "obj Keep").contains(",1"));
}

/// One doubt is one error: what is missing only because the word was taken off is not said.
#[test]
fn a_doubt_brings_no_other_errors() {
    let (mut s, d) = open("one-doubt");
    for (k, l) in [
        ("key Keep frame=24 rotation=0,0,3.14159", "radians: `key Keep frame=24 rot=0,0,3.14159rad`; degrees: `key Keep frame=24 rot=0,0,3.14159`"),
        ("strip Title text=\"Kiln | 3D\" start=1 end=48", "in frames: `strip Title text=\"Kiln | 3D\" frames=1..48`"),
    ] {
        let t = no(&mut s, &d, k);
        assert!(t.lines().count() == 1 && t.ends_with(&format!("; hint: {l}")), "{k}: {t}");
    }
}

/// `rm key Keep` is not `rm Keep`.
#[test]
fn a_word_for_a_part_never_takes_the_whole_thing() {
    let (mut s, d) = open("part");
    edit(&mut s, "mat Red base=1,0,0\nobj Keep mat=Red\nbody Keep active\nobj Kid mesh=box parent=Keep pos=0,0,2\nkey Keep frame=1 pos=0,0,0\nkey Keep frame=20 pos=1,1,1\ncam Cam pos=0,-5,1");
    let was = text(&d);
    for w in ["key", "keys", "keyframe", "animation", "anim", "material", "texture", "parent", "children", "shadow", "outline", "modifier", "constraint", "rigidbody", "collider", "rotation", "glow", "tags", "group", "focus", "aim", "Zebra"] {
        for k in [format!("rm {w} Keep"), format!("delete {w} Keep"), format!("mat Blue base=0,0,1\nrm {w} Keep")] {
            let t = no(&mut s, &d, &k);
            assert!(!t.contains("`rm Keep`") && !t.contains("fix 2: rm Keep`"), "{k}: {t}");
            if t.starts_with("not in yet") {
                edit(&mut s, "undo");
            }
        }
    }
    let t = no(&mut s, &d, "rm material from Keep");
    assert!(t.contains("`obj Keep mat=none`"), "{t}");
    assert!(no(&mut s, &d, "rm outline Keep").contains("Keep has no outline"));
    let t = no(&mut s, &d, "rm mat Redd");
    assert!(t.contains("no mat 'Redd'; hint: did you mean 'Red'?"), "{t}");
    let t = no(&mut s, &d, "cam Cam lnes=50");
    assert!(t.contains("send: cam Cam lens=50"), "{t}");
    // who rides a bone cannot lose the rig alone
    edit(&mut s, "obj Rig\nbone Rig.arm head=0,0,1 tail=0,0,0.6\nobj Hat mesh=box parent=Rig bone=arm");
    assert!(no(&mut s, &d, "rm parent Hat").contains("Hat rides a bone of Rig; another one is parent=<name> on its line"));
    edit(&mut s, "undo");
    // every line goes in; what the thing has not is said
    edit(&mut s, "obj Keep outline=0.01 subsurf=1 scale=2,2,2 rot=0,0,20\ncon Keep track_to target=Kid track=-y");
    let full = text(&d);
    for (w, n) in [("outline", "Keep"), ("subsurf", "Keep"), ("scale", "Keep"), ("rotation", "Keep"), ("constraint", "Keep"), ("shadow", "Keep"), ("keys", "Keep"), ("body", "Keep")] {
        let k = format!("rm {n} {w}");
        let t = no(&mut s, &d, &k);
        let l = t.split("only that away: `").nth(1).and_then(|l| l.split('`').next()).unwrap_or_else(|| panic!("{k}: {t}"));
        edit(&mut s, l);
        assert!(text(&d) != full && !line(&d, "obj Keep").is_empty(), "{k}: {l}");
        edit(&mut s, "undo");
        assert_eq!(text(&d), full, "{k}");
    }
    std::fs::write(d.join("s.kiln"), &was).unwrap();
    for (k, l, now) in [("rm Kid parent", "obj Kid parent=none", "obj Kid mesh=box pos=0,0,2"), ("remove material Keep", "obj Keep mat=none", "obj Keep mesh=box pos=3,0,0")] {
        let t = no(&mut s, &d, k);
        assert!(t.contains(&format!("`{l}`")), "{k}: {t}");
        edit(&mut s, l);
        assert_eq!(line(&d, now), now, "{}", text(&d));
        edit(&mut s, "undo");
        assert_eq!(text(&d), was);
    }
    // the answers take that away and nothing else
    for (k, l, gone) in [("remove animation Keep", "rm track keys Keep.pos", "track"), ("delete rigidbody Keep", "rm body Keep", "body Keep")] {
        let t = no(&mut s, &d, k);
        assert!(t.contains(&format!("`{l}`")), "{k}: {t}");
        edit(&mut s, l);
        assert!(!text(&d).lines().any(|l| l.contains("Keep") && l.contains(gone)) && !line(&d, "obj Keep").is_empty() && line(&d, "obj Kid").contains("parent=Keep"), "{}", text(&d));
        edit(&mut s, "undo");
        assert_eq!(text(&d), was);
    }
}

#[test]
fn rm_reads_names_with_commas_and_asks_about_near_ones() {
    let (mut s, d) = open("commas");
    edit(&mut s, "obj L1 mesh=box\nobj L2 mesh=box\nlight Sun sun strength=3");
    edit(&mut s, "rm L1, L2");
    assert!(line(&d, "obj L1").is_empty() && line(&d, "obj L2").is_empty() && !line(&d, "obj Keep").is_empty());
    let t = held(&mut s, &d, "rm Sum\nobj B mesh=box", "1 of 2");
    assert!(t.contains("'Sun'"), "{t}");
}

/// What a wrong line lacks is offered together with the line, so nothing is lost when it is sent as it stands.
#[test]
fn every_offered_line_makes_the_thing_of_the_wrong_one() {
    for (i, (bad, want)) in [
        ("obj Z mesh=stick pos=0,4,0.5", vec!["mesh stick cube", "obj Z mesh=stick pos=0,4,0.5"]),
        ("obj Z mesh=box mat=Gold pos=0,4,0.5", vec!["mat Gold base", "obj Z mesh=box mat=Gold pos=0,4,0.5"]),
        ("obj Z mesh=cube pos=4,1,0.5 scale=2", vec!["mesh ZMesh cube", "obj Z mesh=ZMesh pos=4,1,0.5 scale=2"]),
        ("obj Z sphere r=0.7 pos=4,1,0.5", vec!["mesh ZMesh sphere r=0.7", "obj Z mesh=ZMesh pos=4,1,0.5"]),
        ("sphere Z r=0.7 pos=4,1,0.5", vec!["mesh ZMesh sphere r=0.7", "obj Z mesh=ZMesh pos=4,1,0.5"]),
        ("obj Z mesh=box color=red roughness=0.3 metallic=1", vec!["mat ZMat base=#ff0000 rough=0.3 metal=1", "obj Z mesh=box mat=ZMat"]),
        ("obj Z mesh=box color=red mass=2", vec!["mat ZMat base=#ff0000", "obj Z mesh=box mat=ZMat", "body Z active mass=2"]),
    ].iter().enumerate() {
        let (mut s, d) = open(&format!("makes{i}"));
        let t = held(&mut s, &d, &format!("obj B mesh=box pos=4,0,0.5\n{bad}"), "1 of 2");
        let all = offered(&t);
        assert!(!all.is_empty(), "{bad}: {t}");
        for l in &all {
            assert!(l.starts_with("fix 2: ") && want.iter().all(|w| l.contains(w)), "{bad}: {l}\n{t}");
        }
        let t = edit(&mut s, &all[0]);
        assert!(!line(&d, "obj Z").is_empty() && !line(&d, "obj B").is_empty() && !t.contains("held"), "{bad}: {t}");
    }
    // taken away before: the thing is made again
    let (mut s, d) = open("makes-again");
    let t = held(&mut s, &d, "rm Keep\nobj Keep mesh=stick pos=2,0,0.35\nobj D mesh=box", "2 of 3");
    edit(&mut s, &offered(&t)[0]);
    assert!(line(&d, "obj Keep").contains("mesh=stick"));
}

/// `key` lines and text with a `|` go through the trial run like all others.
#[test]
fn a_line_that_does_not_go_in_is_not_offered() {
    let (mut s, d) = open("offered-key");
    let mut n = 0;
    for bad in ["key Leg9 frame=10 pos=1,0,0 ease=linear", "key Keep frame=24 easing=linear", "key Keep frame=10 pos=1,0,0 easing=in ease=bounce", "key Keep frame=10 pos=1,0,0 easing=easeInOut",
        "key Keep frame=24 rotation=0,0,3.14159", "key Sun frame=1 color=255,0,0", "strip Title text=\"Kiln | 3D\" start=1 end=48", "obj Keep lookat=0,0,0", "obj Keep lookat=Old",
        "light Key spot pos=0,-2,3 rotation_euler=0.5,0,0 spot_size=0.8 power=100", "mat M emission=2 opacity=0.5"] {
        let t = held(&mut s, &d, &format!("light Sun sun strength=3\n{bad}"), "1 of 2");
        edit(&mut s, "undo");
        for l in offered(&t) {
            n += 1;
            held(&mut s, &d, &format!("light Sun sun strength=3\n{bad}"), "1 of 2");
            let r = edit(&mut s, &l);
            assert!(!r.contains("held") && !r.contains("no object"), "{bad}: {l}\n{r}");
            edit(&mut s, "undo");
            assert_eq!(text(&d), SCENE);
        }
        match bad.split(' ').nth(1).unwrap() {
            "Leg9" => assert!(!t.contains("`fix 2: "), "{t}"),
            "Title" => assert!(t.contains("`fix 2: strip Title text=\"Kiln | 3D\" frames=1..48`"), "{t}"),
            _ if bad.contains("lookat=0") => assert!(t.contains("obj KeepLook pos=0,0,0") && t.contains("target=KeepLook"), "{t}"),
            _ if bad.contains("bounce") => assert!(!t.contains("`fix 2: "), "{t}"),
            _ if bad.contains("InOut") => assert!(t.contains("`fix 2: key Keep frame=10 pos=1,0,0 interp=cubic`"), "{t}"),
            _ => {}
        }
    }
    assert!(n >= 8, "{n}");
}

/// A comment in a code block says nothing about the blocks behind it.
#[test]
fn a_comment_in_a_code_block_leaves_the_next_block_whole() {
    let list = "code Row {\n  // four boxes\n  for i in 0..4 { box(pos=[i,3,0.2], size=0.3) }\n}\nmat N {\n  base = #00ff00\n  rough = 0.2\n}\nobj B mesh=box pos=2,0,0 mat=N\nobj Keep mat=N";
    for (i, l) in [list.to_string(), list.replace("//", "#")].iter().enumerate() {
        let (mut s, d) = open(&format!("comment{i}"));
        edit(&mut s, l);
        assert!(text(&d).contains("#00ff00") && line(&d, "obj Keep").contains("mat=N"), "{}", text(&d));
        // with the block in the scene already, and in a list that is held
        held(&mut s, &d, &format!("{}\nobj C mesh=nix", l.replace("00ff00", "0000ff")), "4 of 5");
        edit(&mut s, "fix 11: -");
        assert!(text(&d).contains("#0000ff"), "{}", text(&d));
    }
}

/// What was read out of the words of others is said when the list goes in, not while it is held.
#[test]
fn what_was_read_is_said_when_the_list_goes_in() {
    let (mut s, d) = open("read");
    let t = held(&mut s, &d, "mat Glow opacity=0.5 base=1,0,0\nobj Keep mat=Glow rotation=0,0,90\nmat Off metalness=1\nobj Z mesh=nix", "3 of 4");
    assert!(!t.contains("\nread "), "{t}");
    drop(s);
    let mut s = start(&d);
    let t = edit(&mut s, "fix 4: obj Z mesh=box castShadow=false");
    for w in ["opacity=0.5 as base=1,0,0,0.5 alpha=blend", "rotation as rot (degrees)", "metalness as metal", "castShadow as shadow"] {
        assert!(t.contains(w), "{w}: {t}");
    }
}

#[test]
fn a_long_reply_spells_out_four_lines() {
    let (mut s, d) = open("long");
    let l: Vec<String> = (1..=11).map(|i| format!("light L{i} point intensity=100 distance=10 decay=2 shadowMapSize=1024 penumbra=0.5 pos={i},0,3")).collect();
    let t = held(&mut s, &d, &l.join("\n"), "0 of 11");
    assert!(t.contains(" at 4:") && !t.contains(" at 5:") && t.contains("also wrong: 5,6,7,8,9,10,11"), "{t}");
    println!("{} characters", t.len());
}

/// The lines of an unknown block go with its head.
#[test]
fn fix_alone_leaves_out_a_whole_unknown_block() {
    let (mut s, d) = open("unknown-block");
    held(&mut s, &d, "group Car pos=5,0,0 {\n  obj Body mesh=box pos=0,0,1\n}\nobj Tree mesh=ball", "2 of 4");
    let t = edit(&mut s, "fix");
    assert!(line(&d, "obj Body").is_empty() && !line(&d, "obj Tree").is_empty() && t.contains("obj Body"), "{t}");
}

/// A line that is offered says what was sent, about the thing it was sent for; everything else is said in words.
#[test]
fn no_line_is_offered_that_means_something_else() {
    let (mut s, d) = open("narrow");
    let lines = "mat Red base=1,0,0 rough=0.6\nbody Keep passive\ncam Cam pos=0,-5,1";
    edit(&mut s, lines);
    // a sign, an axis, a no; another sense; an example of the parser; a shared material
    for l in [
        "key Keep frame=1 pos+=0,0,1", "obj Keep scale_z=0.1", "cam Cam shift_y=0.1", "obj Keep no_shadow=true", "render no_denoise=true", "obj Old transparency=0.9", "obj Old rough=0.3",
        "mat Red transparent=true opacity=0.5", "Keep.pos=1,0,0", "$x=5", "cube = Cube(size=1)",
    ] {
        for k in [l.to_string(), format!("{l}\nobj Z mesh=box")] {
            let t = no(&mut s, &d, &k);
            assert!(fixes(&t).is_empty() && !t.contains("`fix 1: ") && !t.contains("send: ") && !t.contains("all in one"), "{k}\n{t}");
            if k != l {
                edit(&mut s, "undo");
            }
        }
    }
    // what is missing comes with the whole line, a name in quotes, and nothing that is there is made anew
    for (k, line) in [
        ("obj Old mat=Gold", "mat Gold base=0.6,0.6,0.6 rough=0.5; obj Old mat=Gold"),
        ("obj Old mat=\"Dark Gold\"", "mat \"Dark Gold\" base=0.6,0.6,0.6 rough=0.5; obj Old mat=\"Dark Gold\""),
        ("obj Keep friction=0.9", "body Keep friction=0.9"),
    ] {
        let t = held(&mut s, &d, &format!("{k}\nobj Z mesh=box"), "1 of 2");
        assert!(t.contains(&format!("`fix 1: {line}`")), "{t}");
        edit(&mut s, &format!("fix 1: {line}"));
        assert!(!line_is_gone(&d, line), "{}", text(&d));
        edit(&mut s, "undo");
    }
    let t = held(&mut s, &d, "rm Red\nobj B mesh=box mat=Red", "0 of 2");
    assert!(!t.contains("mat Red base"), "{t}");
}

/// Is the last statement of `l` not in the scene, by its last word?
fn line_is_gone(d: &Path, l: &str) -> bool {
    let last = l.rsplit("; ").next().unwrap();
    let (head, end) = (last.split(' ').take(2).collect::<Vec<_>>().join(" "), last.split_once('=').unwrap().1);
    !line(d, &format!("{head} ")).contains(end)
}

/// The numbers are those of the wrong lines, and one line sent by itself is one line.
#[test]
fn one_corrected_line_answers_for_one_held_line() {
    // the mistake is in the first of two lines about a new thing
    for (list, fix, has) in [
        ("obj N mesh=nix pos=0,0,1\nobj N rot=0,0,45", "fix 1: obj N mesh=box pos=0,0,1", "obj N mesh=box pos=0,0,1 rot=0,0,45"),
        ("obj N mesh=box pos=0,0,x\nobj N hide=true", "fix 1: obj N mesh=box pos=0,0,1", "obj N mesh=box pos=0,0,1 hide=true"),
        ("mat Gold base=1,0.8,x\nmat Gold rough=0.2", "fix 1: mat Gold base=1,0.8,0", "mat Gold base=1,0.8,0 rough=0.2"),
    ] {
        let (mut s, d) = open("first");
        let t = held(&mut s, &d, list, "1 of 2");
        assert!(t.contains(" at 1:1: ") && t.contains("hang on 1, not looked at: 2"), "{t}");
        edit(&mut s, fix);
        assert!(line(&d, &has[..5]).starts_with(has), "{}", text(&d));
    }
    // several wrong lines about one thing: the others are still held
    let (mut s, d) = open("others");
    held(&mut s, &d, "obj Keep pos=0,0,3\nobj B mesh=box\nobj Keep pos=1,1,x\nobj Keep scale=big", "2 of 4");
    let t = edit(&mut s, "obj Keep pos=1,1,1");
    assert!(t.contains("line 3 of the held list seems") && t.contains("wrong: 3,4."), "{t}");
    // the offer puts in the rest and does not run an earlier line over the correction
    let t = edit(&mut s, "fix");
    assert!(t.contains("4: obj Keep scale=big") && line(&d, "obj Keep").contains("pos=1,1,1") && !line(&d, "obj B").is_empty(), "{t}");
    // the mistake was the name: the list put right is that list
    let (mut s, d) = open("names");
    held(&mut s, &d, "obj Keep pos+=0,0,1\nadd part=mugg at=1,1,0\nadd part=tabel at=3,3,0\nadd part=char at=5,3,0", "1 of 4");
    let t = edit(&mut s, "obj Keep pos+=0,0,1\nadd part=mug at=1,1,0\nadd part=table at=3,3,0\nadd part=chair at=5,3,0");
    assert!(t.contains("in place of the held list") && !t.contains("not in this one") && !t.contains("still held"), "{t}");
}

/// A block is one statement, behind a `;` and in a `fix`, and what stands behind it is read like in any edit.
#[test]
fn a_block_ends_where_it_ends() {
    let block = "code Row {\n  // off; box(size=9)\n  box(size=0.3)\n}";
    let (mut s, d) = open("block");
    held(&mut s, &d, "obj Keep pos=0,0,1\nobj B mesh=nix", "1 of 2");
    let t = no(&mut s, &d, &format!("fix 2: {block}\nobj B mesh=box rotation=0,0,1.5708"));
    assert!(t.contains("at 2.1:") && t.contains("radians or degrees?"), "{t}");
    edit(&mut s, "fix 2.1: obj B mesh=box rot=0,0,90");
    assert!(text(&d).contains(block) && line(&d, "obj B").contains("rot=0,0,90"), "{}", text(&d));
    let (mut s, d) = open("block-behind");
    edit(&mut s, &format!("obj B mesh=box; {block}"));
    assert!(text(&d).contains(block), "{}", text(&d));
    held(&mut s, &d, "obj X mesh=nix\nobj Y mesh=nux", "0 of 2");
    edit(&mut s, &format!("fix 1: -; fix 2: {}", block.replace("Row", "Two")));
    assert!(text(&d).contains(&block.replace("Row", "Two")), "{}", text(&d));
    // `Undo` drops a held list like `undo`, and a comma in quotes belongs to the name
    edit(&mut s, "obj \"x,y\" mesh=box\nobj \"x y\" mesh=box");
    held(&mut s, &d, "obj X mesh=nix\nobj Y mesh=box", "1 of 2");
    assert!(edit(&mut s, "Undo").contains("the held list of 2 lines is gone"));
    edit(&mut s, "rm B,\"x,y\"");
    assert!(line(&d, "obj B").is_empty() && line(&d, "obj \"x,y\"").is_empty() && !line(&d, "obj \"x y\"").is_empty(), "{}", text(&d));
}

/// What the reply offers behind `seems to be in this edit`, or nothing.
fn rest(t: &str) -> String {
    let l = t.lines().find(|l| l.contains("of the held list seems to be in this edit")).unwrap_or_else(|| panic!("{t}"));
    l.split('`').nth(1).unwrap_or_default().to_string()
}

/// A corrected line came in by itself: what is offered for the rest goes in, and the scene is that of the right list.
#[test]
fn what_is_offered_for_the_rest_goes_in() {
    for (i, (list, wrong, right, offer)) in [
        // the rest hangs on the wrong line
        ("mat Gold base=gold1\nobj N mesh=box mat=Gold", "mat Gold base=gold1", "mat Gold base=1,0.8,0.3", "fix 1: mat Gold base=1,0.8,0.3"),
        ("mesh big sphere r=x\nobj N mesh=big\nobj N pos=0,0,1\nobj Keep scale=2", "mesh big sphere r=x", "mesh big sphere r=0.5", "fix 1: mesh big sphere r=0.5"),
        // all of it is about one thing
        ("obj N mesh=box pos=0,0,1\nobj N rot=0,0,q\nkey N frame=1 pos=0,0,1", "obj N rot=0,0,q", "obj N rot=0,0,45", "fix 2: obj N rot=0,0,45"),
        ("obj Keep pos=0,0,1\nobj Keep scale=big\nkey Keep frame=1 pos=0,0,1", "obj Keep scale=big", "obj Keep scale=2", "fix 2: obj Keep scale=2"),
        // only the wrong line stays out
        ("obj N mesh=box\nobj Keep scale=big", "obj Keep scale=big", "obj Keep scale=2", "fix"),
    ].into_iter().enumerate() {
        let (mut s, d) = open(&format!("rest{i}"));
        let (t, e) = s.call("edit", &json!({ "kiln": list }));
        assert!(e, "{t}");
        assert_eq!(rest(&edit(&mut s, right)), offer, "{list}");
        edit(&mut s, offer);
        // the order of the words in a line is that of the edits
        let sorted = |t: &str| t.lines().map(|l| l.split(' ').map(String::from).collect::<std::collections::BTreeSet<_>>()).collect::<Vec<_>>();
        assert_eq!(sorted(&text(&d)), sorted(&whole(&format!("rest-once{i}"), &list.replace(wrong, right))), "{list}");
    }
    // it would count twice, or another line is still wrong and nothing would be left
    for (i, (list, right)) in [("obj Keep hide=true\nobj Keep pos+=0,0,x", "obj Keep pos+=0,0,1"), ("obj Keep pos=0,0,x\nobj Old mesh=nux", "obj Keep pos=0,0,1")].into_iter().enumerate() {
        let (mut s, _) = open(&format!("rest-words{i}"));
        s.call("edit", &json!({ "kiln": list }));
        assert_eq!(rest(&edit(&mut s, right)), "", "{list}");
    }
}

/// No line of the list was right, and an edit of the same shape is about other things.
#[test]
fn another_edit_of_the_same_shape_leaves_the_list_held() {
    for (i, (list, other)) in [
        ("obj P mesh=nix pos=1,1,1\nobj Q mesh=nux pos=2,2,2", "obj Old pos=0,0,3\nobj Keep pos=0,0,4"),
        ("light Key area power=x pos=1,1,3\nlight Fill area power=y pos=-1,1,3", "light Sun sun strength=2\nlight Rim point power=40 pos=0,3,3"),
        ("mat M1 base=red1\nmat M2 base=red2", "mat Floor base=1,0,0\nmat Wall base=0,1,0"),
        ("add part=mugg\nadd part=tabel", "add part=chair\nadd part=sofa"),
        ("obj Chair1 mesh=nix\nobj Chair2 mesh=nix", "obj Chair3 mesh=box\nobj Chair4 mesh=box"),
        ("obj Arm_L mesh=nix\nobj Leg_L mesh=nix", "obj Arm_R mesh=box\nobj Leg_R mesh=box"),
    ].into_iter().enumerate() {
        let (mut s, d) = open(&format!("shape{i}"));
        held(&mut s, &d, list, "0 of 2");
        let t = edit(&mut s, other);
        assert!(t.contains("still held") && !t.contains("in place of"), "{list}\n{t}");
    }
    // one line against one line
    let (mut s, d) = open("shape-one");
    held(&mut s, &d, "obj P mesh=nix pos=1,1,1\nobj Q mesh=nux pos=2,2,2", "0 of 2");
    held(&mut s, &d, "fix 2: -", "0 of 1");
    assert!(edit(&mut s, "obj Keep pos=0,0,3").contains("still held"));
    edit(&mut s, "fix 1: obj P mesh=box pos=1,1,1");
    assert!(!line(&d, "obj P").is_empty());
}

/// The list ends, and what is not in the new one is named: another thing in the same place is no correction.
#[test]
fn a_line_that_is_lost_is_named() {
    for (i, (list, other, lost)) in [
        ("mat Gold base=1,0.8,0.3\nobj Cup mesh=cupp pos=0,0,1\nobj Keep mat=Gold", "mat Gold base=1,0.8,0.3\nobj Plate mesh=box scale=3 pos=5,5,5\nobj Keep mat=Gold", "2: obj Cup mesh=cupp"),
        ("mat Gold base=1,0.8,0.3\nobj Cup mesh=cupp pos=0,0,1", "mat Gold base=1,0.8,0.3\nobj Keep mesh=ball", "2: obj Cup mesh=cupp"),
        ("obj Keep pos=0,0,x\nobj Old scale=big", "obj Keep hide=true\nobj Old hide=true", "1: obj Keep pos=0,0,x\n2: obj Old scale=big"),
    ].into_iter().enumerate() {
        let (mut s, _) = open(&format!("lost{i}"));
        s.call("edit", &json!({ "kiln": list }));
        let t = edit(&mut s, other);
        assert!(t.contains(&format!("in place of the held list; not in this one:\n{lost}")), "{list}\n{t}");
    }
}

/// `bloom off` is never answered with a line that switches it on.
#[test]
fn bloom_off_does_not_switch_it_on() {
    let (mut s, d) = open("bloom");
    for w in ["off", "none", "false", "disabled", "\"off\"", "low", "strong", "false strength=0.5"] {
        let t = no(&mut s, &d, &format!("bloom {w}"));
        assert!(!t.contains('`'), "{w}: {t}");
    }
    for (w, l) in [("0.5", "bloom threshold=1 strength=0.5"), ("on strength=0.5", "bloom threshold=1 strength=0.5")] {
        assert!(no(&mut s, &d, &format!("bloom {w}")).contains(&format!("`{l}`")), "{w}");
    }
    edit(&mut s, "bloom threshold=2 strength=0.7");
    for w in ["off", "none", "false", "disabled"] {
        assert!(no(&mut s, &d, &format!("bloom {w}")).contains("`rm bloom`"), "{w}");
        assert_eq!(fixes_of(&held(&mut s, &d, &format!("bloom {w}\nobj Z mesh=box"), "1 of 2")), ["fix 1: rm bloom"]);
        edit(&mut s, "undo");
    }
    assert!(!no(&mut s, &d, "bloom low").contains('`'));
    edit(&mut s, "rm bloom");
    assert!(line(&d, "bloom").is_empty());
}

fn fixes_of(t: &str) -> Vec<String> {
    offered(t).into_iter().filter(|l| !l.starts_with("fix N")).filter(|l| l != "fix").collect()
}

/// A size is worked out only from one that is known.
#[test]
fn a_size_is_not_worked_out_from_nothing() {
    let (mut s, d) = open("size");
    edit(&mut s, "obj Keep scale=3");
    for l in ["key Keep frame=24 scale*=2", "key Keep frame=24 scale/=2", "key Keep frame=24 pos*=2"] {
        let t = no(&mut s, &d, l);
        assert!(!t.contains('`') && t.contains("only += changes by an amount"), "{t}");
    }
    let t = held(&mut s, &d, "add part=mug name=Cup scale=3\nobj Cup scale*=2", "1 of 2");
    assert!(fixes_of(&t).is_empty(), "{t}");
    edit(&mut s, "undo");
    assert!(no(&mut s, &d, "obj Keep scale*=2").contains("`obj Keep scale=6,6,6`"));
    assert!(no(&mut s, &d, "obj Old scale*=2").contains("`obj Old scale=2`"));
}

/// The left hand does not hang on the right arm.
#[test]
fn the_other_side_is_no_slip() {
    let (mut s, d) = open("side");
    edit(&mut s, "obj Arm_R mesh=box\nobj Wheel_FR mesh=box\nobj Arm.R mesh=box\nobj HandLeft mesh=box\nmesh leg_L cube\nmat Skin_A base=1,0,0\nmat Panel_top base=1,0,0\nmat Copper base=1,0.5,0.2\ncam Cam pos=0,-5,1");
    for l in ["obj Keep parent=Arm_L", "obj Keep parent=Wheel_FL", "obj Keep parent=Arm.L", "obj Keep parent=HandRight", "obj Keep mesh=leg_R", "obj Keep mat=Skin_B", "obj Keep mat=Panel_bot", "cam Cam focus_obj=Arm_L"] {
        let t = no(&mut s, &d, l);
        assert!(!t.contains("send: "), "{l}: {t}");
        let t = held(&mut s, &d, &format!("{l}\nobj D mesh=box"), "1 of 2");
        assert!(fixes(&t).is_empty(), "{l}: {t}");
        edit(&mut s, "undo");
    }
    // a slip is still one
    assert!(no(&mut s, &d, "obj Keep mat=Coper").contains("send: obj Keep mat=Copper"));
}

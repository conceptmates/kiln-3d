//! `kiln edit` and `kiln inspect`: the MCP tools from a shell, each call a process of its own.
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const FILE: &str = "kiln 1
# my scene
scene demo
timeline fps=24 frames=1..24
mat Red base=0.8,0.1,0.1 # of the brand
mat Spare base=0,1,0 # for later
mesh box cube size=1
obj Box mesh=box mat=Red pos=0,0,0.5 # on the floor
cam Cam lens=35 pos=0,-6,1.5 rot=80,0,0
light Sun sun strength=3 rot=-50,0,30
";

fn scene(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("shell_{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("a.kiln");
    std::fs::write(&f, FILE).unwrap();
    f
}

/// (exit code, stdout, stderr); `input` goes to standard input.
fn kiln_in(args: &[&str], input: &str) -> (i32, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kiln"))
        .args(args)
        .env("KILN_MCP_BACKEND", "stub")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // a call that needs no input may be gone already
    let _ = c.stdin.take().unwrap().write_all(input.as_bytes());
    let o = c.wait_with_output().unwrap();
    let t = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (o.status.code().unwrap_or(-1), t(&o.stdout), t(&o.stderr))
}

/// `kiln edit` that has to work: its reply.
fn edit(f: &Path, lines: &str) -> String {
    let (code, out, err) = kiln_in(&["edit", f.to_str().unwrap(), lines], "");
    assert_eq!((code, err.as_str()), (0, ""), "{lines}: {out}");
    out
}

fn refused(f: &Path, lines: &str) -> String {
    let was = text(f);
    let (code, out, err) = kiln_in(&["edit", f.to_str().unwrap(), lines], "");
    assert_eq!((code, out.as_str()), (1, ""), "{lines}: {err}");
    assert_eq!(text(f), was, "{lines}");
    err
}

fn text(f: &Path) -> String {
    std::fs::read_to_string(f).unwrap()
}

fn server(f: &Path) -> kiln_mcp::Server {
    let mut s = kiln_mcp::Server::new(kiln_mcp::Config::stub(f.parent().unwrap().into(), 0));
    let (t, err) = s.call("scene", &json!({"open": "a.kiln"}));
    assert!(!err, "{t}");
    s
}

#[test]
fn the_reply_and_the_file_are_those_of_the_tool() {
    let (a, b) = (scene("same_a"), scene("same_b"));
    let mut s = server(&b);
    for l in [
        "obj Box pos=1,0,0.5; mat Blue base=0,0,1 rough=0.3",
        "key Box frame=12 pos=2,0,0.5\nlight Sun aim=Box",
        "obj Box pos=1,0,0.5",
        "rm mat Blue",
    ] {
        let (t, err) = s.call("edit", &json!({"kiln": l}));
        assert!(!err, "{t}");
        assert_eq!(edit(&a, l).trim_end(), t, "{l}");
        assert_eq!(text(&a), text(&b), "{l}");
    }
    let (t, _) = s.call("inspect", &json!({"what": "bbox", "sel": "Box"}));
    let f = a.to_str().unwrap();
    for how in [
        &["inspect", f, "what=bbox", "sel=Box"][..],
        &["inspect", f, "bbox", "Box"],
        &["inspect", f, "--what", "bbox", "--sel=Box"],
    ] {
        let (code, out, err) = kiln_in(how, "");
        assert_eq!((code, out.trim_end()), (0, t.as_str()), "{how:?} {err}");
    }
    // the same refusal
    let (t, err) = s.call("edit", &json!({"kiln": "obj Box pos=1,2"}));
    assert!(err);
    assert_eq!(refused(&a, "obj Box pos=1,2").trim_end(), t);
}

#[test]
fn undo_goes_back_through_earlier_calls() {
    let f = scene("undo");
    edit(&f, "obj Box pos=1,0,0.5");
    let one = text(&f);
    edit(&f, "obj Box pos=2,0,0.5");
    edit(&f, "rm mat Spare");
    assert!(!text(&f).contains("for later"));
    // the remark of the line that comes back, too
    edit(&f, "undo 2");
    assert_eq!(text(&f), one);
    // an undo is an edit: taking it back gives what was there
    edit(&f, "undo");
    assert!(!text(&f).contains("Spare"), "{}", text(&f));
    edit(&f, "undo to=0");
    assert_eq!(text(&f), FILE);
}

#[test]
fn undo_leaves_what_others_wrote() {
    let f = scene("others");
    edit(&f, "obj Box pos=1,0,0.5");
    // by hand, between two calls
    std::fs::write(&f, text(&f) + "# mine\nmat Hand base=0,1,0\n").unwrap();
    let t = edit(&f, "undo");
    assert!(t.contains("stays"), "{t}");
    assert_eq!(text(&f), format!("{FILE}# mine\nmat Hand base=0,1,0\n"));

    // by an agent on the MCP server that goes on meanwhile
    let mut s = server(&f);
    let (t, err) = s.call("edit", &json!({"kiln": "light Sun strength=5"}));
    assert!(!err, "{t}");
    edit(&f, "obj Box scale=2");
    let (t, err) = s.call("edit", &json!({"kiln": "undo"}));
    assert!(!err, "{t}");
    assert!(
        text(&f).contains("strength=3") && text(&f).contains("scale=2"),
        "{}",
        text(&f)
    );
    // and the shell takes back its own
    let t = edit(&f, "undo");
    assert!(
        !text(&f).contains("scale=2") && text(&f).contains("strength=3"),
        "{t}\n{}",
        text(&f)
    );

    // the last change is not from here
    let g = scene("others_last");
    let (t, err) = server(&g).call("edit", &json!({"kiln": "light Sun strength=5"}));
    assert!(!err, "{t}");
    let t = refused(&g, "undo");
    assert!(t.contains("not by you") && t.contains("undo to=0"), "{t}");
    edit(&g, "undo to=0");
    assert_eq!(text(&g), FILE);
}

/// A history that is cut off, or of another file, is not used.
#[test]
fn a_broken_history_is_no_history() {
    let f = scene("broken");
    edit(&f, "obj Box pos=1,0,0.5");
    edit(&f, "obj Box pos=2,0,0.5");
    let h = f.with_file_name(".kiln").join("a.kiln.undo");
    let t = text(&h);
    for bad in [
        "",
        "[]",
        "{}",
        &t[..t.len() / 2],
        &t.replace("\"rev\":2", "\"rev\":9"),
    ] {
        std::fs::write(&h, bad).unwrap();
        let e = refused(&f, "undo");
        assert!(e.contains("not kept"), "{bad}: {e}");
    }
    std::fs::write(&h, &t).unwrap();
    edit(&f, "undo");
    assert!(text(&f).contains("pos=1,0,0.5"));
}

#[test]
fn versions_can_be_taken_in_the_next_call() {
    let f = scene("tries");
    let t = edit(
        &f,
        "try night: light Sun strength=0.2\ntry day: light Sun strength=7",
    );
    assert!(t.starts_with("2 versions") && t.contains("sheet="), "{t}");
    assert_eq!(text(&f), FILE);
    edit(&f, "use 2");
    assert!(text(&f).contains("strength=7"));
    edit(&f, "obj Box pos=1,0,0.5");
    let t = edit(&f, "use 1");
    assert!(
        t.contains("instead of 2") && t.contains("later edits kept"),
        "{t}"
    );
    let t = text(&f);
    assert!(
        t.contains("strength=0.2") && t.contains("pos=1,0,0.5"),
        "{t}"
    );
}

#[test]
fn a_call_that_cannot_work_changes_nothing_and_says_so() {
    let f = scene("wrong");
    let p = f.to_str().unwrap();
    // standard input, with or without -
    for how in [&["edit", p][..], &["edit", p, "-"]] {
        let (code, _, err) = kiln_in(
            how,
            "obj Box pos=3,0,0.5\n# a remark\nlight Sun strength=2\n",
        );
        assert_eq!(code, 0, "{err}");
    }
    assert!(text(&f).contains("pos=3,0,0.5") && text(&f).contains("strength=2"));
    for how in [
        &["edit"][..],
        &["edit", p],
        &["edit", p, "--chek=fast", "obj Box pos=0,0,0"],
        &["inspect"],
        &["inspect", "what=bbox"],
    ] {
        let (code, out, err) = kiln_in(how, "");
        assert_eq!((code, out.as_str()), (2, ""), "{how:?}");
        assert!(err.contains("usage: kiln "), "{how:?}: {err}");
    }
    // a wrong name starts no scene
    let no = f.with_file_name("no.kiln");
    let (code, _, err) = kiln_in(&["inspect", no.to_str().unwrap(), "tree"], "");
    assert!(
        code == 1 && err.contains("no such file") && !no.exists(),
        "{err}"
    );
    // `edit` does
    let (code, out, err) = kiln_in(&["edit", no.to_str().unwrap(), "mat New base=1,0,0"], "");
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("new scene") && out.contains("ok rev 1") && text(&no).contains("mat New"),
        "{out}"
    );
    let (code, out, _) = kiln_in(&["inspect", "what=help", "sel=light"], "");
    assert!(code == 0 && out.contains("temp"), "{out}");
}

/// A list with a mistake is held from call to call, and the corrected line alone puts it in.
#[test]
fn a_list_is_held_between_calls() {
    let d = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("shell-held");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("a.kiln");
    let f = f.to_str().unwrap();
    let ok = |k: &str| {
        let (code, out, err) = kiln_in(&["edit", f, k], "");
        assert_eq!(code, 0, "{out}{err}");
        out
    };
    ok("mesh m cube size=1; obj Box mesh=m");
    let was = std::fs::read_to_string(f).unwrap();
    let (code, out, err) = kiln_in(&["edit", f, "rm Box; obj Box mesh=nothing; obj Lid mesh=m pos=0,0,1"], "");
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.is_empty() && err.starts_with("not in yet: 2 of 3 lines are good, held") && err.contains(" at 2:"), "{out}{err}");
    assert_eq!(std::fs::read_to_string(f).unwrap(), was);
    assert!(ok("obj Box pos=1,0,0").contains("still held, not in the scene: a list of 3 lines, wrong: 2"));
    let out = ok("fix 2: obj Box mesh=m pos=0,0,2");
    assert!(out.contains("ok rev") && !out.contains("held"), "{out}");
    let now = std::fs::read_to_string(f).unwrap();
    assert!(now.contains("obj Box mesh=m pos=0,0,2") && now.contains("obj Lid"), "{now}");
    ok("undo 2");
    assert_eq!(std::fs::read_to_string(f).unwrap(), was);
}

/// What is in no picture yet goes from call to call, until a picture is drawn.
#[test]
fn the_shell_says_what_nobody_has_looked_at() {
    let f = scene("unseen");
    assert!(edit(&f, "mat Blue base=0,0,1").trim_end().ends_with("\nnot seen yet"));
    let t = edit(&f, "obj Box pos=1,0,0.5");
    assert!(t.contains("\nnot seen yet: Box ") && t.trim_end().ends_with(", mat Blue"), "{t}");
    kiln_mcp::cli::seen(&f);
    assert!(edit(&f, "obj Box pos=0,0,0.5").trim_end().ends_with("\nnot seen yet"));
}

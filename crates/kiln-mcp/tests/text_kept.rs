//! What a user wrote into a scene file stays there: comments, spelling and order, whatever an edit, an undo, a second
//! program or a stopped one does.
use kiln_mcp::{Config, Server};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Instant;

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
impl Dir {
    fn new(name: &str, file: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("kiln-kept-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let d = Dir(d);
        d.write(file);
        d
    }
    fn file(&self) -> PathBuf {
        self.0.join("s.kiln")
    }
    fn read(&self) -> String {
        std::fs::read_to_string(self.file()).unwrap()
    }
    fn write(&self, t: &str) {
        std::fs::write(self.file(), t).unwrap();
    }
    fn open(&self, name: &str) -> (Server, String) {
        let mut s = Server::new(Config::stub(self.0.clone(), 0));
        let t = ask(&mut s, "scene", json!({ "open": name }));
        (s, t)
    }
}

fn ask(s: &mut Server, tool: &str, a: Value) -> String {
    let (t, err) = s.call(tool, &a);
    assert!(!err, "{a}: {t}");
    t
}

fn edit(s: &mut Server, l: &str) -> String {
    let t = ask(s, "edit", json!({ "kiln": l }));
    assert!(t.starts_with("ok rev"), "{l}: {t}");
    t
}

const CODE: &str = "# top
scene s
mesh box cube size=1
code Sway {
  # inner
  x = 1
  Leaf = box(size=x)
}  # end
# n
obj A mesh=box # a
";

/// Files that an edit used to write anew: (what, file, edit, the piece of the file that becomes another).
#[test]
fn any_way_to_write_a_file_is_kept() {
    let next = CODE.replace("Sway {", "Sway\n{");
    let two = CODE.replace("Sway {", "Sway  {");
    let none = CODE.replace("Sway {", "Sway{");
    let crlf = CODE.replace('\n', "\r\n");
    let pos = ("obj A mesh=box", "obj A mesh=box pos=1,0,0");
    let rain = "# top\nscene s\nmesh box cube size=1\nobj Floor mesh=box pos=0,0,-1 # fl\n# rain\nparticles Rain pos=0,0,3 rate=20 # drops\n# end\n";
    let floor = "pos=0,0,-1 # fl\n";
    let new = format!("{floor}obj New mesh=box pos=0,0,1\n");
    let cases: [(&str, &str, &str, (&str, &str)); 14] = [
        ("brace on the next line", &next, "obj A pos=1,0,0", pos),
        ("two spaces before the brace", &two, "obj A pos=1,0,0", pos),
        ("no space before the brace", &none, "obj A pos=1,0,0", pos),
        ("CRLF", &crlf, "obj A pos=1,0,0", pos),
        ("object made by its particles", rain, "obj New mesh=box pos=0,0,1", (floor, &new)),
        (
            "that object changes",
            rain,
            "obj Rain pos=0,0,4",
            ("particles Rain pos=0,0,3 rate=20", "obj Rain pos=0,0,4\nparticles Rain rate=20"),
        ),
        (
            "only a video edit",
            "# my edit\nstrip A color=1,0,0 frames=0..20 # red\n",
            "obj New pos=0,0,1",
            ("# red\n", "# red\nscene s\nobj New pos=0,0,1\n"),
        ),
        (
            "comment after a tab",
            "scene s\nmesh box cube size=1\nobj A mesh=box\t# a\n",
            "obj A pos=1,0,0",
            pos,
        ),
        (
            "colour as #hex",
            "scene s\nmat R base=#ff6600 rough=0.5 # brand\n",
            "mat R rough=0.2",
            ("rough=0.5", "rough=0.2"),
        ),
        (
            "spaces round =",
            "scene s\nmesh box cube size=1\nObject  A mesh=box pos = 1, 0, 1.00   scale=1.0,1.0,1.0 # a\n",
            "obj A pos=2,0,1",
            ("1, 0, 1.00", "2,0,1"),
        ),
        (
            "child above its parent",
            "scene s\nmesh box cube size=1\n# of the table\nobj Cup mesh=box parent=Table\n# the table\nobj Table mesh=box\n# loose\nobj Pen mesh=box\n",
            "obj Pen parent=Table",
            ("obj Pen mesh=box", "obj Pen mesh=box parent=Table"),
        ),
        (
            "no last line end",
            "scene s\nmesh box cube size=1\nobj A mesh=box # last",
            "obj B mesh=box",
            ("# last", "# last\nobj B mesh=box\n"),
        ),
        (
            "the first of a kind goes",
            "scene s\n# red one\nmat R base=1,0,0 # r\n# blue\nmat B base=0,0,1 # b\n",
            "rm mat R",
            ("mat R base=1,0,0 # r\n", ""),
        ),
        (
            "bones and objects made by geo",
            "scene s\nmesh box cube size=1\nobj Post mesh=box\n# row\ngeo Row array inst=Post count=3 step=1,0,0 # three\n",
            "obj Post pos=0,0,2",
            ("obj Post mesh=box", "obj Post mesh=box pos=0,0,2"),
        ),
    ];
    for (what, file, line, (a, b)) in cases {
        let d = Dir::new("any", file);
        let (mut s, _) = d.open("s.kiln");
        edit(&mut s, line);
        assert_eq!(d.read(), file.replacen(a, b, 1), "{what}");
        edit(&mut s, "undo");
        assert_eq!(d.read(), file, "{what}: undo");
    }
}

const SCENE: &str = "kiln 1
# HERO SHOT
scene s
cam Cam lens=50 pos=0,-4,1.2 rot=80,0,0
light Key area power=300 pos=-1.5,-2,3
# red one
mat red base=1,0,0 # r
mat  leaf base=0.1,0.4,0.1   # Client: keep it dull
mesh blade plane size=1
obj Leaf1 mesh=blade pos=0,0,1 mat=leaf # first
obj Leaf2 mesh=blade pos=1,0,1 mat=leaf
";

/// `undo` takes back what was done, not what somebody wrote next to it meanwhile.
#[test]
fn undo_keeps_what_was_written_since() {
    let d = Dir::new("undo", SCENE);
    let (mut s, _) = d.open("s.kiln");
    edit(&mut s, "obj Leaf2 pos=1,0,2");
    // a value and a comment in one save
    let by_hand = d
        .read()
        .replace(
            "light Key",
            "# Anna: 320 is what they signed off\nlight Key",
        )
        .replace("power=300", "power=320");
    d.write(&by_hand);
    edit(&mut s, "mat leaf rough=0.4");
    let t = edit(&mut s, "undo 2");
    assert!(
        t.contains("undo of rev 1,3; what was changed outside stays"),
        "{t}"
    );
    let f = d.read();
    assert!(
        f.contains("# Anna: 320 is what they signed off\nlight Key area power=320 "),
        "{f}"
    );
    assert!(f.contains("base=0.1,0.4,0.1   # Client"), "{f}");

    // the first material goes, a comment comes, the material comes back with its own words
    edit(&mut s, "rm mat red");
    d.write(&d.read().replace("# HERO SHOT", "# HERO SHOT\n# and mine"));
    edit(&mut s, "undo");
    let f = d.read();
    assert!(
        f.contains("# HERO SHOT\n# and mine\n") && f.contains("mat red base=1,0,0 # r\n"),
        "{f}"
    );

    // lines somebody put in another order stay there when an undo changes nothing
    let (a, b) = (
        "obj Leaf1 mesh=blade pos=0,0,1 mat=leaf # first\n",
        "obj Leaf2 mesh=blade pos=1,0,2 mat=leaf\n",
    );
    let mine = d.read().replace(a, "").replace(b, &format!("{b}{a}"));
    d.write(&mine);
    edit(&mut s, "obj Leaf1 pos=0,0,1.5");
    edit(&mut s, "undo");
    assert_eq!(d.read(), mine);
}

/// A file that a program is just writing, or was stopped while it wrote, is not the user's scene.
#[test]
fn half_a_file_is_not_a_scene() {
    let d = Dir::new("half", SCENE);
    let (mut s, _) = d.open("s.kiln");
    let more = format!("{SCENE}obj Hand mesh=blade pos=5,0,1 # by hand\n");
    d.write("");
    let (f, m) = (d.file(), more.clone());
    let slow = std::thread::spawn(move || {
        for t in [&m[..200], &m] {
            std::thread::sleep(std::time::Duration::from_millis(400));
            std::fs::write(&f, t).unwrap();
        }
    });
    let t = edit(&mut s, "obj Leaf1 pos=0,0,3");
    slow.join().unwrap();
    assert!(t.contains("+obj Hand"), "{t}");
    assert_eq!(d.read(), more.replace("pos=0,0,1 ", "pos=0,0,3 "));
    let now = d.read();
    for cut in ["", &now[..now.len() - 30]] {
        d.write(cut);
        let (t, err) = s.call("edit", &json!({"kiln": "obj Leaf1 pos=0,0,4"}));
        assert!(
            err && t.contains("E_CHANGED") && t.contains("as if a program stopped"),
            "{t}"
        );
        assert_eq!(d.read(), cut);
        // a new session does not take it either
        if cut.is_empty() {
            let mut s = Server::new(Config::stub(d.0.clone(), 0));
            assert!(s.call("scene", &json!({"open": "s.kiln"})).1);
            assert_eq!(d.read(), cut);
        }
    }
    d.write(&now);
    edit(&mut s, "obj Leaf1 pos=0,0,4");
}

/// What another program changed between two sessions is another revision, and no render of before is written over.
#[test]
fn the_revision_goes_on() {
    let d = Dir::new("rev", SCENE);
    std::fs::write(d.0.join("t.kiln"), SCENE).unwrap();
    let (mut s, _) = d.open("s.kiln");
    edit(&mut s, "obj Leaf1 pos=0,0,3");
    edit(&mut s, "obj Leaf1 pos=0,0,4");
    let r = |s: &mut Server| {
        let t = ask(s, "render", json!({"mode": "fast", "res": "64x36"}));
        let w = t.split_whitespace().find(|w| w.contains("renders/r"));
        w.unwrap_or_else(|| panic!("{t}"))
            .trim_end_matches(',')
            .to_string()
    };
    let one = r(&mut s);
    assert!(one.contains("renders/r2_"), "{one}");
    assert_eq!(r(&mut s), one, "the same state again");
    // the other scene of the folder starts by itself, under names of its own
    let (mut t, _) = d.open("t.kiln");
    edit(&mut t, "obj Leaf1 pos=0,0,3");
    edit(&mut t, "obj Leaf1 pos=0,0,4");
    let before = std::fs::metadata(d.0.join(&one))
        .unwrap()
        .modified()
        .unwrap();
    assert_ne!(r(&mut t), one);
    assert_eq!(
        std::fs::metadata(d.0.join(&one))
            .unwrap()
            .modified()
            .unwrap(),
        before
    );
    drop((s, t));
    let (mut s, t) = d.open("s.kiln");
    assert!(
        t.starts_with("@rev 2 ") && t.contains("state restored"),
        "{t}"
    );
    drop(s);
    d.write(&(d.read() + "obj Late mesh=blade\n"));
    (s, _) = d.open("s.kiln");
    let (_, t) = d.open("s.kiln");
    assert!(t.starts_with("@rev 3 "), "{t}");
    edit(&mut s, "obj Leaf1 pos=0,0,5");
    let state = std::fs::read_to_string(d.0.join("PROJECT.kiln.md")).unwrap();
    assert!(
        state.contains("- rev 4: ")
            && state.contains("- rev 3: changed outside")
            && state.contains("- rev 1: "),
        "{state}"
    );
}

/// `rewrite` alone may write the whole file, and only when it must.
#[test]
fn rewrite_is_a_word_of_its_own() {
    let d = Dir::new("anew", SCENE);
    let (mut s, _) = d.open("s.kiln");
    let (t, err) = s.call("edit", &json!({"kiln": "rewrite"}));
    assert!(err && t.contains("E_ARG"), "{t}");
    let t = edit(&mut s, "rewrite\nobj Leaf1 pos=0,0,3");
    assert!(!t.contains("anew"), "{t}");
    assert_eq!(
        d.read(),
        SCENE.replace("pos=0,0,1 mat=leaf # first", "pos=0,0,3 mat=leaf # first")
    );
}

/// Statements without a name are told apart by what they do, also when they go.
#[test]
fn since_tells_what_is_gone() {
    let more = "particles Rain pos=0,0,5 rate=10\nforce Rain vortex strength=1 # v\nforce Rain turbulence strength=2\nmove Cam orbit of=Leaf1 by=20 frames=0..9\n";
    let d = Dir::new("since", &format!("{SCENE}{more}"));
    let (mut s, _) = d.open("s.kiln");
    edit(&mut s, "obj Leaf1 pos=0,0,2");
    let f = d.read();
    let less: Vec<&str> = f
        .lines()
        .filter(|l| !l.contains("vortex") && !l.starts_with("move"))
        .collect();
    d.write(&(less.join("\n") + "\n"));
    let t = ask(&mut s, "scene", json!({"since": 1}));
    assert!(
        t.contains("rm force Rain vortex\n") && t.contains("rm move Cam orbit"),
        "{t}"
    );
    assert!(!t.contains("turbulence"), "{t}");
    // those lines are edits: they do what they say
    d.write(&f);
    edit(&mut s, "rm force Rain vortex\nrm move Cam orbit");
    assert_eq!(d.read(), less.join("\n") + "\n");
}

/// Another program that holds the file and does nothing is waited for, but not for ever.
#[test]
fn a_lock_that_is_never_given_back() {
    let d = Dir::new("lock", SCENE);
    let (mut s, _) = d.open("s.kiln");
    let held = kiln_mcp::filetext::hold(&d.file()).unwrap();
    assert!(held.is_some());
    let t0 = Instant::now();
    let (t, err) = s.call("edit", &json!({"kiln": "obj Leaf1 pos=0,0,4"}));
    assert!(
        err && t.contains("E_BUSY") && t.contains("nothing was changed"),
        "{t}"
    );
    assert!(
        (4..20).contains(&t0.elapsed().as_secs()),
        "{:?}",
        t0.elapsed()
    );
    assert_eq!(d.read(), SCENE);
    // what a stopped program left behind goes with the next edit
    let tmp = d.0.join(".kiln/s.kiln.99999.tmp");
    std::fs::write(&tmp, "half").unwrap();
    drop(held);
    assert!(edit(&mut s, "obj Leaf1 pos=0,0,4").starts_with("ok rev 1"));
    assert!(!Path::new(&tmp).exists());
}

const GRAPHS: &str = "kiln 1
# top
scene s
# from the library
shader wood(scale=1, dark=#2b1a10) {
  n = noise(obj, scale=4*scale)   # grain (fine
  base = ramp(n, dark, #8a6a4a)   // a \" mark
}
mat Floor wood(scale=2) rough=0.4 # of the shed
mat Bark {
  // bark (old
  n = noise(obj, scale=4, detail=5)

  base = ramp(n, #2b1a10, #8a6a4a)   # two browns
  rough = 0.6+0.3*n; bump = n*0.02
} metal=0.1   # tree
mat Red base=#ff0000 # brand
mesh c cube mat=Bark
obj C mesh=c # the trunk
obj D mesh=c mat=Floor pos=3,0,0
";

/// Material blocks over several lines stay as they were written until the block itself is changed.
#[test]
fn material_blocks_keep_their_lines() {
    for (nl, file) in [
        ("LF", GRAPHS.to_string()),
        ("CRLF", GRAPHS.replace('\n', "\r\n")),
    ] {
        let same = [
            ("obj C pos=0,0,1", "obj C mesh=c", "obj C mesh=c pos=0,0,1"),
            (
                "mat Red rough=0.2",
                "base=#ff0000 #",
                "base=#ff0000 rough=0.2 #",
            ),
            ("mat Bark metal=0.3", "metal=0.1", "metal=0.3"),
            ("mat Floor rough=0.7", "rough=0.4", "rough=0.7"),
        ];
        for (line, a, b) in same {
            let d = Dir::new("graphs", &file);
            let (mut s, _) = d.open("s.kiln");
            edit(&mut s, line);
            assert_eq!(d.read(), file.replacen(a, b, 1), "{nl}: {line}");
            edit(&mut s, "undo");
            assert_eq!(d.read(), file, "{nl}: {line}: undo");
        }
    }
    // the block changes: only its own lines do
    let d = Dir::new("graphs", GRAPHS);
    let (mut s, _) = d.open("s.kiln");
    edit(
        &mut s,
        "mat Bark {\n  // now (red\n  n = noise(obj, scale=9)\n  base = ramp(n, #200, #f00)\n}",
    );
    let f = d.read();
    let rest = |t: &str| {
        let (a, b) = (t.find("mat Bark").unwrap(), t.find("mat Red").unwrap());
        format!("{}|{}", &t[..a], &t[b..])
    };
    assert_eq!(rest(&f), rest(GRAPHS));
    assert!(f.contains("scale=9") && f.contains("# tree"), "{f}");
    edit(&mut s, "mat Bark rough=0.2");
    assert!(
        d.read().contains("scale=9") && d.read().contains("rough=0.2"),
        "{}",
        d.read()
    );
    edit(&mut s, "undo 2");
    assert_eq!(rest(&d.read()), rest(GRAPHS));
    assert!(d.read().contains("detail=5"), "{}", d.read());
}

/// A shader is a part of the scene: a new one is a revision, a used one does not go unseen.
#[test]
fn shaders_come_and_go_with_their_users_known() {
    let d = Dir::new("shader", GRAPHS);
    let (mut s, _) = d.open("s.kiln");
    edit(
        &mut s,
        "shader Grain(k=4) {\n  base = noise(obj, scale=k)\n}",
    );
    assert!(d.read().contains("shader Grain"), "{}", d.read());
    edit(&mut s, "undo");
    assert_eq!(d.read(), GRAPHS);
    let (t, err) = s.call("edit", &json!({"kiln": "rm shader wood"}));
    assert!(err && t.contains("Floor"), "{t}");
    assert_eq!(d.read(), GRAPHS);
    edit(&mut s, "rm mat Bark; mesh c mat=Red");
    assert!(
        !d.read().contains("Bark") && d.read().contains("shader wood"),
        "{}",
        d.read()
    );
}

/// Coats of one object are told apart by where they grow, and `paint` lines by their name.
#[test]
fn coats_and_paint_are_lines_of_their_own() {
    let coats = "# fur\nstrands C count=40 length=0.1 # all over\nstrands C count=9 length=0.2 near=0,0,1,0.3 # tuft\npaint Mud dirt on=C # boots\n";
    let file = format!("{GRAPHS}{coats}");
    let d = Dir::new("coats", &file);
    for (line, a, b) in [
        ("strands C count=50 near=0,0,1,0.3", "count=9 ", "count=50 "),
        ("paint Mud amount=0.3", "dirt on=C", "dirt on=C amount=0.3"),
        ("rm paint Mud", "paint Mud dirt on=C # boots\n", ""),
    ] {
        d.write(&file);
        let (mut s, _) = d.open("s.kiln");
        edit(&mut s, line);
        assert_eq!(d.read(), file.replacen(a, b, 1), "{line}");
        edit(&mut s, "undo");
        assert_eq!(d.read(), file, "{line}: undo");
    }
}

/// `use N` takes a version into the file and `undo` takes it out again; the words around it stay.
#[test]
fn taking_a_version_keeps_the_words() {
    let d = Dir::new("use", SCENE);
    let (mut s, _) = d.open("s.kiln");
    ask(
        &mut s,
        "edit",
        json!({"kiln": "try mat leaf rough=0.4\ntry add preset=rain"}),
    );
    assert_eq!(d.read(), SCENE);
    let (t, err) = s.call("edit", &json!({"kiln": "use 1"}));
    assert!(!err, "{t}");
    let one = SCENE.replace("0.4,0.1   #", "0.4,0.1 rough=0.4   #");
    assert_eq!(d.read(), one);
    // somebody writes, then the other version is taken instead
    d.write(&one.replace("# red one", "# red one\n# keep"));
    let (t, err) = s.call("edit", &json!({"kiln": "use 2"}));
    let f = d.read();
    assert!(f.contains("# red one\n# keep\n"), "{t}\n{f}");
    assert_eq!(f.contains("rough=0.4"), err, "{t}\n{f}");
    s.call("edit", &json!({"kiln": "undo"}));
    let f = d.read();
    assert!(
        f.contains("# keep") && f.contains("# Client: keep it dull"),
        "{f}"
    );
}

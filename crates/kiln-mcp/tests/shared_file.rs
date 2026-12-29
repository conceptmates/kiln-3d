//! The scene file belongs to whoever writes it: hand edits, comments and other servers' edits survive everything the
//! server does (review of p2/real1, findings 2, 3, 5, 12, 33, 34).
use kiln_mcp::filetext::{patch, plain, printed};
use kiln_mcp::{Config, Server};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const SCENE: &str = "kiln 1
# HERO SHOT - approved by the client, do not touch
scene s
render   res=320x180
cam Cam lens=50 pos=0,-4,1.2 rot=80,0,0
light Key area power=300 pos=-1.5,-2,3

# the leaf, colour from the photo
mat  leaf base=0.1,0.4,0.1   # Client: keep it dull
mesh blade plane size=1
obj Leaf1 mesh=blade pos=0,0,1 mat=leaf
";

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kiln-shared-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("s.kiln"), SCENE).unwrap();
    dir
}

fn server(dir: &Path) -> Server {
    let mut s = Server::new(Config::stub(dir.to_path_buf(), 0));
    ask(&mut s, "scene", json!({"open": "s.kiln"}));
    s
}

fn ask(s: &mut Server, tool: &str, a: Value) -> String {
    let (t, err) = s.call(tool, &a);
    assert!(!err, "{a}: {t}");
    t
}

fn edit(s: &mut Server, k: &str) -> String {
    ask(s, "edit", json!({ "kiln": k }))
}

fn read(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("s.kiln")).unwrap()
}

fn add(dir: &Path, l: &str) {
    std::fs::write(dir.join("s.kiln"), read(dir) + l).unwrap();
}

#[test]
fn an_edit_changes_its_own_lines_only() {
    let dir = folder("lines");
    let mut s = server(&dir);
    assert_eq!(read(&dir), SCENE, "opening writes nothing");
    edit(
        &mut s,
        "mat leaf rough=0.3\nobj Leaf2 mesh=blade mat=leaf pos=1,0,1",
    );
    let one = read(&dir);
    let want = SCENE.replace(
        "mat  leaf base=0.1,0.4,0.1   # Client",
        "mat  leaf base=0.1,0.4,0.1 rough=0.3   # Client",
    ) + "obj Leaf2 mesh=blade pos=1,0,1 mat=leaf\n";
    assert_eq!(one, want);
    edit(&mut s, "rm Leaf1");
    assert_eq!(
        read(&dir),
        want.replace("obj Leaf1 mesh=blade pos=0,0,1 mat=leaf\n", "")
    );
    // back, byte for byte
    edit(&mut s, "undo");
    assert_eq!(read(&dir), one);
    edit(&mut s, "undo 3");
    assert_eq!(read(&dir), SCENE);
    // a new session knows the revision, though the file does not carry it
    let mut s = Server::new(Config::stub(dir.clone(), 0));
    let t = ask(&mut s, "scene", json!({"open": "s.kiln"}));
    assert!(
        t.starts_with("@rev 4 s.kiln") && t.contains("state restored"),
        "{t}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_change_from_outside_comes_in_first() {
    let dir = folder("outside");
    let mut s = server(&dir);
    edit(&mut s, "obj Leaf1 pos=0,0,2");
    add(&dir, "# mine\nobj MineByHand mesh=blade pos=1,1,1\n");
    let t = edit(&mut s, "obj Leaf1 pos=0,0,3");
    assert!(t.starts_with("ok rev 3: xf Leaf1"), "{t}");
    let l = t.lines().last().unwrap();
    assert!(
        l.starts_with("s.kiln was changed outside: ")
            && l.contains("MineByHand")
            && l.ends_with("(rev 2)"),
        "{t}"
    );
    let f = read(&dir);
    assert!(
        f.contains("# mine\nobj MineByHand mesh=blade pos=1,1,1\n") && f.contains("pos=0,0,3"),
        "{f}"
    );
    // told once
    assert!(!edit(&mut s, "obj Leaf1 pos=0,0,4").contains("outside"));
    // every call that looks at the scene sees it, `open=` of the same file too
    let calls = [
        ("scene", json!({})),
        ("scene", json!({"open": "s.kiln"})),
        ("inspect", json!({"what": "bbox"})),
        ("render", json!({"mode": "fast", "out": "a.png"})),
    ];
    for (i, (tool, a)) in calls.into_iter().enumerate() {
        add(&dir, &format!("obj By{i} mesh=blade pos=2,{i},1\n"));
        let t = ask(&mut s, tool, a);
        assert!(
            t.contains("changed outside") && t.contains(&format!("By{i}")),
            "{tool}: {t}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `undo` means the caller's own edits: what somebody else wrote since stays, whether a reply has named it or not.
#[test]
fn undo_leaves_foreign_changes() {
    for looks in [false, true] {
        let dir = folder(if looks { "undo-told" } else { "undo" });
        let mut s = server(&dir);
        let look = |s: &mut Server| {
            if looks {
                ask(s, "inspect", json!({"what": "bbox"}));
            }
        };
        edit(&mut s, "obj Leaf1 pos=0,0,5");
        add(&dir, "# mine\nobj Late mesh=blade pos=3,0,1\n");
        look(&mut s);
        let t = edit(&mut s, "undo");
        assert!(
            t.contains("undo of rev 1; what was changed outside stays"),
            "{t}"
        );
        let f = read(&dir);
        assert_eq!(f, format!("{SCENE}# mine\nobj Late mesh=blade pos=3,0,1\n"));
        // the undo is an edit of its own
        edit(&mut s, "undo");
        assert_eq!(
            read(&dir),
            f.replace("Leaf1 mesh=blade pos=0,0,1", "Leaf1 mesh=blade pos=0,0,5")
        );

        // other values of the same line; two edits with a foreign one between them
        edit(&mut s, "obj Leaf1 pos=0,0,6");
        std::fs::write(
            dir.join("s.kiln"),
            read(&dir).replace("pos=0,0,6", "pos=0,0,6 rot=0,0,9"),
        )
        .unwrap();
        look(&mut s);
        edit(&mut s, "mat leaf rough=0.4");
        edit(&mut s, "undo 2");
        let f = read(&dir);
        assert!(
            f.contains("pos=0,0,5") && f.contains("rot=0,0,9") && !f.contains("rough=0.4"),
            "{f}"
        );

        // the same value: nobody's is thrown away
        edit(&mut s, "obj Leaf1 pos=0,0,7");
        std::fs::write(
            dir.join("s.kiln"),
            read(&dir).replace("pos=0,0,7", "pos=0,0,8"),
        )
        .unwrap();
        look(&mut s);
        let f = read(&dir);
        let (t, err) = s.call("edit", &json!({"kiln": "undo"}));
        assert!(
            err && t.contains("E_CHANGED") && t.contains("obj Leaf1") && t.contains("undo to="),
            "{t}"
        );
        assert_eq!(read(&dir), f);
        // a line somebody wrote needs what the undo would remove
        edit(&mut s, "mesh leafy plane size=2");
        add(&dir, "obj OnIt mesh=leafy\n");
        look(&mut s);
        let f = read(&dir);
        let (t, err) = s.call("edit", &json!({"kiln": "undo"}));
        assert!(err && t.contains("E_CHANGED"), "{t}");
        assert_eq!(read(&dir), f);
        // asked for by its number everything goes back, and the reply says what went with it
        let t = edit(&mut s, "undo to=1");
        assert!(t.contains("took back what was changed outside"), "{t}");
        assert!(!read(&dir).contains("obj Late"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Two servers: the undo of one leaves what the other wrote.
#[test]
fn undo_leaves_the_edit_of_another_server() {
    let dir = folder("undo-two");
    let (mut a, mut b) = (server(&dir), server(&dir));
    edit(&mut a, "obj ByA mesh=blade pos=1,0,1");
    edit(&mut b, "obj ByB mesh=blade pos=2,0,1");
    ask(&mut a, "scene", json!({}));
    edit(&mut a, "undo");
    let f = read(&dir);
    assert!(f.contains("ByB") && !f.contains("ByA"), "{f}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `out=` names a picture or a film, and what is neither is not written over.
#[test]
fn a_picture_never_replaces_the_scene() {
    let dir = folder("out");
    let mut s = server(&dir);
    std::fs::write(dir.join("notes.png"), "my notes, badly named").unwrap();
    std::fs::write(dir.join("shot_0002.png"), "my notes").unwrap();
    std::fs::create_dir(dir.join("dir.png")).unwrap();
    std::fs::hard_link(dir.join("s.kiln"), dir.join("hard.png")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("s.kiln", dir.join("link.png")).unwrap();
    #[cfg(not(unix))]
    std::fs::hard_link(dir.join("s.kiln"), dir.join("link.png")).unwrap();
    for mode in ["fast", "pt", "blender"] {
        for (frames, out, code) in [
            ("1", "s.kiln", "E_ARG"),
            ("1", "a.txt", "E_ARG"),
            ("1", "a.mp4", "E_ARG"),
            ("1..3", "s.kiln", "E_ARG"),
            ("1", "link.png", "E_KEEP"),
            ("1", "hard.png", "E_KEEP"),
            ("1", "notes.png", "E_KEEP"),
            ("1", "dir.png", "E_KEEP"),
            ("1..3", "shot.png", "E_KEEP"),
        ] {
            let (t, err) = s.call(
                "render",
                &json!({"mode": mode, "frames": frames, "out": out, "wait": true}),
            );
            assert!(err && t.contains(code), "{mode} {frames} {out}: {t}");
        }
        // its own pictures and films are made again
        for _ in 0..2 {
            for (frames, out) in [
                ("1", "a.png"),
                ("1..3", "b.png"),
                ("1..3", "c.mp4"),
                ("1", "new/A.PNG"),
            ] {
                ask(
                    &mut s,
                    "render",
                    json!({"mode": mode, "frames": frames, "out": out, "wait": true}),
                );
            }
        }
    }
    assert_eq!(read(&dir), SCENE);
    assert_eq!(
        std::fs::read_to_string(dir.join("notes.png")).unwrap(),
        "my notes, badly named"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// No frames named: a picture is the first one, a film all of them.
#[test]
fn a_film_is_the_whole_scene() {
    let dir = folder("whole");
    std::fs::write(dir.join("s.kiln"), SCENE.replace("render   res", "timeline fps=24 frames=3..8\nrender   res")).unwrap();
    let mut s = server(&dir);
    let t = ask(&mut s, "render", json!({"mode": "fast", "out": "d.mp4", "wait": true}));
    assert!(t.contains(" 6f ") && dir.join("d.mp4").exists(), "{t}");
    // a name without an ending is a picture
    let t = ask(&mut s, "render", json!({"mode": "fast", "out": "one", "frames": "4", "wait": true}));
    assert!(dir.join("one.png").exists(), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn comments_written_later_survive_undo() {
    let dir = folder("comments");
    let mut s = server(&dir);
    edit(&mut s, "obj Leaf1 pos=0,0,2");
    std::fs::write(
        dir.join("s.kiln"),
        read(&dir).replace("mesh blade", "# one blade\nmesh blade"),
    )
    .unwrap();
    let t = edit(&mut s, "undo");
    assert!(t.contains("comments or spelling only"), "{t}");
    assert_eq!(
        read(&dir),
        SCENE.replace("mesh blade", "# one blade\nmesh blade")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_that_does_not_parse_is_never_written() {
    let dir = folder("broken");
    let mut s = server(&dir);
    add(&dir, "obj Half mesh=\nwat 1\n");
    let bad = read(&dir);
    for (tool, a) in [
        ("edit", json!({"kiln": "obj Leaf1 pos=0,0,3"})),
        ("render", json!({"mode": "fast"})),
        ("scene", json!({"open": "s.kiln"})),
    ] {
        let (t, err) = s.call(tool, &a);
        assert!(
            err && t.contains("E_CHANGED") && t.contains("s.kiln:1"),
            "{tool}: {t}"
        );
        assert_eq!(read(&dir), bad);
    }
    // what does not need the scene still answers
    ask(&mut s, "inspect", json!({"what": "help"}));
    std::fs::write(dir.join("s.kiln"), SCENE).unwrap();
    assert!(edit(&mut s, "obj Leaf1 pos=0,0,3").starts_with("ok rev 1"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn servers_of_one_scene_keep_each_others_edits() {
    let dir = folder("servers");
    let hands: Vec<_> = (0..4)
        .map(|h| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let mut s = server(&dir);
                for i in 0..12 {
                    edit(&mut s, &format!("obj T{h}_{i} mesh=blade pos={h},{i},1"));
                }
            })
        })
        .collect();
    hands.into_iter().for_each(|h| h.join().unwrap());
    let f = read(&dir);
    for (h, i) in (0..4).flat_map(|h| (0..12).map(move |i| (h, i))) {
        assert_eq!(
            f.matches(&format!("obj T{h}_{i} ")).count(),
            1,
            "T{h}_{i}: {f}"
        );
    }
    assert!(SCENE.lines().all(|l| f.contains(l)), "{f}");
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert!(
        !left.iter().any(|n| n.to_string_lossy().ends_with(".tmp")),
        "{left:?}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn write_protection_links_and_modes_are_respected() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = folder("modes");
    let f = dir.join("s.kiln");
    let mode = |m: u32| std::fs::set_permissions(&f, std::fs::Permissions::from_mode(m)).unwrap();
    let mut s = server(&dir);
    mode(0o444);
    let (t, err) = s.call("edit", &json!({"kiln": "obj Leaf1 pos=0,0,3"}));
    assert!(
        err && t.contains("E_READONLY") && t.contains("s.kiln"),
        "{t}"
    );
    assert_eq!(read(&dir), SCENE);
    // nor in memory
    assert!(ask(&mut s, "scene", json!({})).starts_with("@rev 0 "));
    mode(0o640);
    assert!(edit(&mut s, "obj Leaf1 pos=0,0,3").starts_with("ok rev 1"));
    assert_eq!(
        std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
        0o640
    );
    // a folder nobody may write to
    let folder =
        |m: u32| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
    folder(0o555);
    let (t, err) = s.call("edit", &json!({"kiln": "obj Leaf1 pos=0,0,4"}));
    folder(0o755);
    assert!(err && t.contains("E_READONLY"), "{t}");
    assert!(ask(&mut s, "scene", json!({})).contains("pos=0,0,3"));
    // the scene a link stands for
    let real = dir.join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::rename(&f, real.join("r.kiln")).unwrap();
    symlink("real/r.kiln", &f).unwrap();
    edit(&mut s, "obj Leaf1 pos=0,0,5");
    assert!(std::fs::symlink_metadata(&f).unwrap().is_symlink());
    assert!(std::fs::read_to_string(real.join("r.kiln"))
        .unwrap()
        .contains("pos=0,0,5"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Every scene of the repository: one statement less, or one value changed, is one line of the file.
#[test]
fn every_scene_keeps_its_other_lines() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut todo = vec![
        root.join("presets"),
        root.join("crates"),
        root.join("examples"),
        root.join("docs"),
    ];
    let mut files = vec![];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            match p.is_dir() {
                true if p.ends_with("target") => {}
                true => todo.push(p),
                false if p.extension().is_some_and(|x| x == "kiln") => files.push(p),
                false => {}
            }
        }
    }
    assert!(files.len() > 15, "{files:?}");
    let (mut tried, mut whole) = (0, vec![]);
    for p in files {
        let Ok(file) = std::fs::read_to_string(&p) else {
            continue;
        };
        let Some(old) = printed(&file, "x") else {
            continue;
        };
        let lines: Vec<&str> = old.lines().collect();
        let step = (lines.len() / 40).max(1);
        for (i, l) in lines.iter().enumerate().step_by(step) {
            // `rm` of a thing takes its particles along
            let name = l.strip_prefix("obj ").and_then(|l| l.split(' ').next());
            let hers = |x: &str| {
                let mut w = x.split(' ');
                matches!(w.next(), Some("particles" | "force" | "rule"))
                    && name.is_some()
                    && w.next() == name
            };
            let rest = lines
                .iter()
                .enumerate()
                .filter(|(k, x)| *k != i && !hers(x));
            let less: String = rest.map(|(_, x)| format!("{x}\n")).collect();
            let more = old.replacen(l, &format!("{l} pos=1,2,3"), 1);
            for src in [less, more] {
                // what is left must be a scene of its own
                let Some(new) = printed(&src, "x").filter(|n| *n != old) else {
                    continue;
                };
                tried += 1;
                let Ok(got) = patch(&file, "x", &old, &new) else {
                    whole.push(format!("{}: {l}", p.display()));
                    continue;
                };
                assert_eq!(printed(&got, "x").unwrap(), new);
                // a comment inside a code block is a line of its own here: it may go when it is the one taken out
                let gone = file
                    .lines()
                    .filter(|c| c.trim_start().starts_with('#') && c != l)
                    .all(|c| got.contains(c));
                assert!(gone, "{}: {l}", p.display());
                // as many lines of the file changed as printed ones
                let changed = |a: &str, b: &str| {
                    let b: Vec<&str> = b.lines().collect();
                    a.lines().filter(|l| !b.contains(l)).count()
                };
                let f = kiln_lang::code::fold;
                assert!(
                    changed(&f(&file), &f(&got)) <= changed(&old, &new).max(1),
                    "{}: {l}",
                    p.display()
                );
            }
        }
    }
    assert!(tried > 200, "{tried}");
    assert!(
        whole.is_empty(),
        "{} of {tried} written anew: {whole:#?}",
        whole.len()
    );
    assert_eq!(plain("scene a rev=2\n"), "scene a\n");
}

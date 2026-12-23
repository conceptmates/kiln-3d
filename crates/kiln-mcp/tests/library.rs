//! `save lib=`, `add lib=` and the search over MCP (stub backends).
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Run `calls` one after another in `dir`, with the library in `lib`; the replies.
fn run(dir: &Path, lib: &Path, calls: &[(&str, Value)]) -> Vec<String> {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kiln-mcp"))
        .current_dir(dir)
        .env("KILN_HOME", dir.join(".home"))
        .env("KILN_LIB", lib)
        .env("KILN_MCP_BACKEND", "stub")
        .env_remove("KILN_MCP_LOCKS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = c.stdin.take().unwrap();
    let mut from = BufReader::new(c.stdout.take().unwrap());
    let mut rpc = |method: &str, params: Value| -> Value {
        writeln!(to, "{}", json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})).unwrap();
        let mut l = String::new();
        from.read_line(&mut l).unwrap();
        serde_json::from_str(&l).unwrap()
    };
    rpc("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}));
    let out = calls
        .iter()
        .map(|(tool, args)| rpc("tools/call", json!({"name": tool, "arguments": args}))["result"]["content"][0]["text"].as_str().unwrap().to_string())
        .collect();
    let _ = c.kill();
    let _ = c.wait();
    out
}

#[test]
fn from_one_scene_to_another() {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library");
    let _ = std::fs::remove_dir_all(&d);
    let (a, b, lib) = (d.join("a"), d.join("b"), d.join("lib"));
    for x in [&a, &b] {
        std::fs::create_dir_all(x).unwrap();
    }
    let edit = |t: &str| ("edit", json!({ "kiln": t }));
    let r = run(&a, &lib, &[
        ("scene", json!({"open": "a.kiln"})),
        edit("mat Clay base=0.6,0.2,0.1\nobj Vase mat=Clay pos=3,0,0\ngeo Vase lathe path=\"0,0 0.2,0 0.1,0.5\"\nmesh Ball cube size=0.1\nobj Rose mesh=Ball mat=Clay parent=Vase pos=0,0,0.5"),
        edit("save lib=pots/vase obj=Vase about=\"clay vase with a rose\""),
        edit("save lib=pots/vase obj=Vase"),
        edit("save lib=pot obj=Nobody"),
    ]);
    assert!(!r[1].contains("E_"), "{}", r[1]);
    assert!(r[2].contains("saved lib=pots/vase: 2 objects, 0 files"), "{}", r[2]);
    assert!(r[3].contains("E_LIB") && r[3].contains("replace=1"), "{}", r[3]);
    assert!(r[4].contains("no object 'Nobody'"), "{}", r[4]);
    let r = run(&b, &lib, &[
        ("scene", json!({"open": "b.kiln"})),
        ("inspect", json!({"what": "assets", "sel": "lib clay"})),
        edit("add lib=vase at=1,2"),
        edit("add lib=vase at=-1,2 name=Second"),
        edit("add lib=vaze at=1,2"),
        edit("rm Second"),
        ("inspect", json!({"what": "help", "sel": "lib"})),
    ]);
    assert!(r[1].contains("lib=pots/vase clay vase with a rose"), "{}", r[1]);
    assert!(r[2].contains("Vase: lib=pots/vase \"clay vase with a rose\" 0.4x0.4x0.55 m, bottom at 1,2,0") && !r[2].contains("cached"), "{}", r[2]);
    assert!(r[4].contains("nothing called 'vaze'"), "{}", r[4]);
    assert!(r[6].contains("add lib=chair"), "{}", r[6]);
    let t = std::fs::read_to_string(b.join("b.kiln")).unwrap();
    assert!(t.contains("geo Vase_Vase lathe") && t.contains("obj Vase_Rose") && !t.contains("obj Second"), "{t}");
}

/// The library is written when the scene is safe, and only then: an edit that is refused, or only tried, leaves nothing
/// there, and the same edit works later.
#[cfg(unix)]
#[test]
fn the_library_waits_for_the_scene() {
    use std::os::unix::fs::PermissionsExt;
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library_waits");
    if d.exists() {
        let _ = std::fs::set_permissions(d.join("a"), std::fs::Permissions::from_mode(0o755));
        std::fs::remove_dir_all(&d).unwrap();
    }
    let (a, lib) = (d.join("a"), d.join("lib"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&lib).unwrap();
    let edit = |t: &str| ("edit", json!({ "kiln": t }));
    let open = || ("scene", json!({"open": "a.kiln"}));
    let left = || std::fs::read_dir(&lib).unwrap().count();
    let file = || std::fs::read_to_string(a.join("a.kiln")).unwrap();
    let both = "obj Lid mesh=Box parent=Pot pos=0,0,1\nsave lib=pot obj=Pot about=\"a pot\"";

    let r = run(&a, &lib, &[
        open(),
        edit("mesh Box cube size=1\nobj Pot mesh=Box"),
        edit("save lib=pot obj=Pot\nobj Lid mesh=Nothing\nmat Clay rough=0.8"),
        edit("save lib=pot obj=Pot\nsave lib=pot obj=Pot"),
        ("edit", json!({ "try": both })),
    ]);
    assert!(r[2].starts_with("not in yet: 2 of 3 lines are good, held"), "{}", r[2]);
    assert!(!r[1].contains("E_") && r[2].contains("E_") && r[3].contains("twice"), "{r:#?}");
    assert!(!r[4].contains("saved lib="), "{}", r[4]);
    assert_eq!(left(), 0, "{r:#?}");

    // the scene cannot be written
    let was = file();
    let mode = |m: u32| std::fs::set_permissions(&a, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    let r = run(&a, &lib, &[open(), edit(both)]);
    mode(0o755);
    assert!(r[1].contains("E_") && !r[1].contains("saved lib="), "{}", r[1]);
    assert_eq!((left(), file()), (0, was));

    // the library cannot be written: the scene stays too
    let mode = |m: u32| std::fs::set_permissions(&lib, std::fs::Permissions::from_mode(m)).unwrap();
    let was = file();
    mode(0o555);
    let r = run(&a, &lib, &[open(), edit(both)]);
    mode(0o755);
    assert!(r[1].contains("E_LIB") && r[1].contains("writable"), "{}", r[1]);
    assert_eq!((left(), file()), (0, was));

    // the same edit again; `save lib=` alone does not touch the scene file
    let r = run(&a, &lib, &[open(), edit(both)]);
    assert!(r[1].contains("saved lib=pot: 2 objects"), "{}", r[1]);
    assert!(file().contains("obj Lid") && left() == 1);
    let when = || std::fs::metadata(a.join("a.kiln")).unwrap().modified().unwrap();
    let (was, at) = (file(), when());
    let r = run(&a, &lib, &[open(), edit("save lib=lid obj=Lid"), edit("save lib=lid obj=Lid")]);
    assert!(r[1].contains("the scene is as it was") && r[1].contains("saved lib=lid") && r[2].contains("E_LIB"), "{r:#?}");
    assert_eq!((left(), file(), when()), (2, was, at));
}

/// What an object does (smoke, particles, a body, fur) is edited by its name, travels with it and goes with it.
#[test]
fn smoke_and_particles_belong_to_their_object() {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library_smoke");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let edit = |t: &str| ("edit", json!({ "kiln": t }));
    let text = |calls: &[(&str, Value)]| {
        let r = run(&d, &d.join("lib"), calls);
        (r, std::fs::read_to_string(d.join("a.kiln")).unwrap())
    };
    let has = |t: &str, l: &str| t.lines().any(|x| x.starts_with(l));
    let (r, t) = text(&[
        ("scene", json!({"open": "a.kiln"})),
        edit("mesh Box cube size=0.2\nobj Pot mesh=Box\nbody Pot animated\nsmoke Fire pos=0,0,0.2 fire=1 size=1,1,1\nparticles Sparks pos=0,0,0.2 rate=5 life=1\nforce Sparks turbulence strength=2\nrule Sparks size = size*(1-age)\nmove Pot handheld amount=0.1\nmesh Fur sphere r=0.1\nobj Cat mesh=Fur parent=Pot\nstrands Cat count=200 length=0.02"),
        edit("obj Fire parent=Pot\nobj Sparks parent=Pot\nfire Fire soot=0.2\nparticles Sparks rate=9"),
        edit("save lib=stove obj=Pot about=\"a pot on fire\""),
        edit("add lib=stove at=2,0"),
        edit("add preset=campfire at=-2,0"),
        edit("add preset=bonfire at=-2,0"),
    ]);
    assert!(r[1..6].iter().all(|r| !r.contains("E_")), "{r:#?}");
    assert!(r[6].contains("campfire"), "names what there is: {}", r[6]);
    assert!(r[5].contains("its ground at -2,0,0") && !has(&t, "obj Campfire pos=-2,0,0.0"), "{}", r[5]);
    for l in ["smoke Fire fire=1 size=1,1,1 soot=0.2", "particles Sparks rate=9", "body Stove_Pot", "smoke Stove_Fire fire=1 soot=0.2",
        "particles Stove_Sparks rate=9", "force Stove_Sparks turbulence", "rule Stove_Sparks size",
        "move Stove_Pot ", "strands Stove_Cat ", "smoke Campfire_Fire", "particles Campfire_Sparks", "force Campfire_Sparks"] {
        assert!(has(&t, l), "no line '{l}':\n{t}");
    }
    let (r, t) = text(&[
        ("scene", json!({"open": "a.kiln"})),
        edit("rm Stove_Fire Stove_Sparks Stove_Cat Stove_Pot Stove"),
        edit("rm smoke Campfire_Fire"),
    ]);
    assert!(r[1..].iter().all(|r| !r.contains("E_")), "{r:#?}");
    assert!(!t.lines().any(|l| l.contains("Stove_") && !l.starts_with("mesh")) && has(&t, "obj Campfire_Fire") && !has(&t, "smoke Campfire_Fire") && has(&t, "smoke Fire"), "{t}");
}

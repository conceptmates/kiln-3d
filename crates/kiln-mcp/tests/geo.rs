//! `geo` lines over MCP (stub backends): an edit reports what each graph made, inspect sees the
//! instances, edits merge into geo lines, `rm geo` drops them, help lists recipes and nodes.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Srv {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    id: u64,
}

impl Srv {
    fn start(dir: &Path) -> Srv {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kiln-mcp"))
            .current_dir(dir)
            .env("KILN_HOME", dir.join(".kiln-home"))
            .env("KILN_MCP_BACKEND", "stub")
            .env_remove("KILN_ENV_DIRS")
            .env_remove("KILN_MCP_LOCKS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn kiln-mcp");
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut s = Srv {
            child,
            stdin,
            out,
            id: 0,
        };
        s.rpc(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}),
        );
        s.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        s
    }

    fn send(&mut self, line: &str) {
        self.stdin.write_all(line.as_bytes()).unwrap();
        self.stdin.write_all(b"\n").unwrap();
        self.stdin.flush().unwrap();
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(
            &json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
                .to_string(),
        );
        let mut s = String::new();
        self.out.read_line(&mut s).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    fn call(&mut self, tool: &str, args: Value) -> (String, bool) {
        let r = self.rpc("tools/call", json!({"name": tool, "arguments": args}));
        let res = &r["result"];
        (
            res["content"][0]["text"].as_str().unwrap_or("").to_string(),
            res["isError"].as_bool().unwrap_or(false),
        )
    }

    fn ok(&mut self, tool: &str, args: Value) -> String {
        let (t, err) = self.call(tool, args.clone());
        assert!(!err, "{tool} {args}: {t}");
        t
    }
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const SCENE: &str = "kiln 1
scene geo
timeline fps=30 frames=0..10
mat grass base=0.2,0.5,0.1
mat bark base=0.3,0.2,0.1
mesh ground plane size=20 mat=grass
mesh pine cone r1=0.5 r2=0 depth=2 verts=8 mat=bark
cam Cam pos=0,-30,12 rot=70,0,0
obj Ground mesh=ground
obj Pine mesh=pine pos=0,0,-50 hide=true
";

fn count(t: &str, host: &str) -> usize {
    let key = format!("geo {host}: ");
    let i = t.find(&key).unwrap_or_else(|| panic!("no '{key}' in {t}"));
    t[i + key.len()..]
        .split(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn geo_lines_scatter_merge_and_drop() {
    let d = dir("geo");
    std::fs::write(d.join("scene.kiln"), SCENE).unwrap();
    let mut s = Srv::start(&d);
    s.ok("scene", json!({"open": "scene.kiln"}));
    let line = "geo Trees scatter on=Ground inst=Pine density=0.5 seed=3 scale=0.8..1.2 rot_z=rand";
    let t = s.ok("edit", json!({ "kiln": line }));
    assert!(t.contains(" instances") && !t.contains(" ms"), "{t}");
    let n = count(&t, "Trees");
    // 400 m² at 0.5/m²: ~200 points
    assert!((150..250).contains(&n), "{t}");
    let sc = s.ok("scene", json!({}));
    assert!(sc.contains(line), "{sc}");

    // merge: a new density keeps the other inputs
    let t = s.ok("edit", json!({"kiln": "geo Trees scatter density=0.1"}));
    assert!(count(&t, "Trees") < n / 2, "{t}");
    let sc = s.ok("scene", json!({}));
    assert!(
        sc.contains("geo Trees scatter on=Ground inst=Pine density=0.1 seed=3"),
        "{sc}"
    );

    // inspect sees the instances as objects under the host
    let t = s.ok(
        "inspect",
        json!({"what": "bbox,contacts", "sel": "Trees.*"}),
    );
    assert!(
        t.contains("Trees.0 bb=") && t.contains("Trees.10 bb="),
        "{t}"
    );
    let t = s.ok("inspect", json!({"what": "bbox"}));
    assert!(t.contains("Ground") && !t.contains("Trees.0"), "{t}");

    // node lines; a bad link names what exists
    let (t, err) = s.call(
        "edit",
        json!({"kiln": "geo Row g=line count=5 offset=2,0,0\ngeo Row i=instance points=g inst=p"}),
    );
    assert!(err && t.starts_with("not in yet: 1 of 2 lines are good, held") && t.contains("no node 'p'"), "{t}");
    let t = s.ok(
        "edit",
        json!({"kiln": "geo Row g=line count=5 offset=2,0,0\ngeo Row t=object obj=Pine\ngeo Row i=instance points=g inst=t rot=0,0,90"}),
    );
    assert_eq!(count(&t, "Row"), 5, "{t}");
    s.ok("edit", json!({"kiln": "rm geo Row"}));
    let sc = s.ok("scene", json!({}));
    assert!(!sc.contains("geo Row"), "{sc}");
    assert!(sc.contains("geo Trees"), "{sc}");

    // help lists the recipes and the node kinds
    let h = s.ok("inspect", json!({"what": "help", "sel": "geo"}));
    assert!(
        h.contains("scatter on=Ground inst=Pine") && h.contains("curve_to_mesh"),
        "{h}"
    );
}

/// What a `code` block makes is found by name like anything else.
#[test]
fn code_objects_are_seen() {
    let d = dir("code_seen");
    std::fs::write(d.join("scene.kiln"), SCENE).unwrap();
    let mut s = Srv::start(&d);
    s.ok("scene", json!({"open": "scene.kiln"}));
    let t = s.ok("edit", json!({"kiln": "code City {\n  for i in 0..3 { box(pos=[i*4, 0, 0.5], mat=grass) }\n  sphere(Ball, r=0.5, pos=[0, 5, 3])\n}\ncode Up frame { Ball.pos.z += time }"}));
    assert!(
        t.contains("code City: 4 objects") && t.contains("code Up: 11 frames"),
        "{t}"
    );
    let mut see = |a: Value| s.ok("inspect", a);
    let t = see(json!({"what": "bbox", "sel": "Ball,City.2"}));
    assert!(
        t.contains("City.2 bb=3.5,-0.5,0..4.5,0.5,1") && t.contains("Ball bb=-0.5,4.5,2.5"),
        "{t}"
    );
    let t = see(json!({"what": "contacts", "sel": "City.*", "frame": 10}));
    assert_eq!(t.matches("on Ground").count(), 3, "{t}");
    let t = see(json!({"what": "motion", "sel": "Ball"}));
    assert!(t.contains("span=0,0,0.333"), "{t}");
    let t = see(json!({"what": "help", "sel": "code"}));
    assert!(t.contains(kiln_code::CARD.trim_end()), "{t}");
    // a line cannot change it from outside: the answer names the block
    for (e, by) in [
        ("rm Ball", "code City makes 'Ball'"),
        ("obj Hat parent=Ball", "code City makes 'Ball'"),
        ("rm City.2", "code City makes 'City.2'"),
        ("obj Ball pos=0,0,9", "code City: second object 'Ball'"),
        ("key Ball frame=0 pos=0,0,1", "code City makes 'Ball': in that block it is key(Ball, 0, pos=[0, 0, 1], visible=1)"),
    ] {
        let (t, err) = s.call("edit", json!({ "kiln": e }));
        assert!(err && t.contains(by), "{e}: {t}");
    }
    // both ways that the answer names do work
    s.ok("edit", json!({"kiln": "code Blink frame on=City.1 { visible = frame > 5 }"}));
    s.ok("edit", json!({"kiln": "code Two { sphere(Moon, r=0.2, pos=[3, 0, 4]); key(Moon, 0, pos=[3, 0, 4], visible=1); key(Moon, 6, visible=0) }"}));
}

/// How busy the machine is and what was kept does not show: the same edit has the same reply, letter for letter.
#[test]
fn the_same_edit_gives_the_same_reply() {
    let d = dir("code_same");
    // over 100 ms: a bake that is kept
    let block = "code Fly frame {\n  let x = 0;\n  for i in 0..60000 { x += sin(i + time) }\n  Pine.pos.z += time\n  log(\"up\", 1)\n}\ngeo Ground scatter on=Ground inst=Pine density=0.05 seed=2";
    let reply = || {
        std::fs::write(d.join("scene.kiln"), SCENE).unwrap();
        let mut s = Srv::start(&d);
        s.ok("scene", json!({"open": "scene.kiln"}));
        let a = s.ok("edit", json!({"kiln": block}));
        // an edit about something else does not say it again
        let b = s.ok("edit", json!({"kiln": "obj Ground rot=0,0,1"}));
        assert!(!b.contains("code Fly"), "{b}");
        // the folder is the same, and its revisions count on
        let same = |t: &str| t.split_once(": ").map(|t| t.1.to_string()).unwrap();
        (same(&a), same(&b))
    };
    let (cold, warm) = (reply(), reply());
    assert!(cold.0.contains("code Fly: ") && cold.0.contains(" frames") && !cold.0.contains(" ms"), "{}", cold.0);
    assert_eq!(cold, warm);
}

/// Trees that get their colours by chance: the answer names `tint_by=place`, once, and only for plants.
#[test]
fn tinted_plants_hear_about_groves() {
    let say = |part: &str, more: &str| {
        let s = kiln_lang::parse(&format!(
            "mesh g plane size=20\nmesh t cube size=1 x={{\"part\":\"{part}\"}}\nmat Leaf base=0.1,0.4,0.1\nobj Ground mesh=g\nobj Oak mesh=t mat=Leaf hide=true\ngeo Wood place on=Ground inst=Oak count=9 {more}\n"
        ))
        .unwrap();
        kiln_mcp::geolower::grove_lines(&s, &["Wood".to_string()])
    };
    let t = say("tree?kind=oak&seed=3", "tint=0.4");
    assert!(t.lines().filter(|l| l.contains("tint_by=place")).count() == 1, "{t}");
    for (part, more) in [("tree?kind=oak", "tint=0.4 tint_by=place"), ("tree?kind=oak", "tint_by=place"), ("tree?kind=oak", ""), ("stone?size=1", "tint=0.4")] {
        assert_eq!(say(part, more), "", "{part} {more}");
    }
}

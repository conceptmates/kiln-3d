//! `comp` lines over MCP (stub backends): edits add, merge and remove nodes by name; the bloom line
//! is node `bloom`; fast/pt name the nodes they skip; inspect what=comp reviews the graph.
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
scene comp
timeline fps=30 frames=0..10
render exposure=0
bloom strength=0.5
mesh box cube size=1
cam Cam pos=0,-6,2 rot=75,0,0
obj Box mesh=box
";

#[test]
fn comp_lines_edit_render_inspect() {
    let d = dir("comp");
    std::fs::write(d.join("scene.kiln"), SCENE).unwrap();
    let mut s = Srv::start(&d);
    s.ok("scene", json!({"open": "scene.kiln"}));

    // the bloom line is node `bloom`: a comp edit of it stays a bloom line
    s.ok("edit", json!({"kiln": "comp bloom glare size=0.7"}));
    let sc = s.ok("scene", json!({}));
    assert!(sc.contains("\nbloom strength=0.5 size=0.7\n"), "{sc}");
    assert!(!sc.contains("comp bloom"), "{sc}");

    // add, merge by name; fast and pt run every node, so no skip line
    let t = s.ok(
        "edit",
        json!({"kiln": "comp g blur size=4\ncomp e exposure ev=-0.5"}),
    );
    assert!(!t.contains("! comp:"), "{t}");
    s.ok("edit", json!({"kiln": "comp g blur size=8"}));
    let sc = s.ok("scene", json!({}));
    assert!(
        sc.contains("comp g blur size=8,8\ncomp e exposure ev=-0.5"),
        "{sc}"
    );

    let t = s.ok("inspect", json!({"what": "comp"}));
    let want = "fast, pt and mode=blender run the whole graph";
    assert!(
        t.contains("comp g blur size=8,8") && t.contains(want),
        "{t}"
    );
    let t = s.ok(
        "render",
        json!({"mode": "fast", "frames": "0", "wait": true}),
    );
    // said once (the reply digest): the edit above already named g
    assert!(t.starts_with("done fast") && !t.contains("! comp"), "{t}");

    // review: each item has an edit that applies as is
    let t = s.ok("edit", json!({"kiln": "comp l lens dispersion=0.2"}));
    assert!(t.contains("ok rev"), "{t}");
    let t = s.ok("inspect", json!({"what": "comp"}));
    let fix = t
        .split("fix: ")
        .nth(1)
        .expect(&t)
        .lines()
        .next()
        .unwrap()
        .to_string();
    assert_eq!(fix, "comp l lens dispersion=0.02", "{t}");
    s.ok("edit", json!({ "kiln": fix }));
    let t = s.ok("inspect", json!({"what": "comp"}));
    assert!(!t.contains("fix:"), "{t}");

    // Fog Glow: not yet, with the bloom spelling
    let (t, err) = s.call("edit", json!({"kiln": "comp f glare type=fog_glow"}));
    assert!(
        err && t.contains("E_COMP_UNSUPPORTED") && t.contains("type=bloom"),
        "{t}"
    );
    // a bad input names what exists
    let (t, err) = s.call("edit", json!({"kiln": "comp m mix b=nope"}));
    assert!(err && t.contains("nope") && t.contains("render"), "{t}");

    // rm by name; rm comp bloom drops the bloom line
    let (t, err) = s.call("edit", json!({"kiln": "rm comp zz"}));
    assert!(err && t.contains("comp nodes: bloom, e, g, l"), "{t}");
    s.ok("edit", json!({"kiln": "rm comp g\nrm comp bloom"}));
    let sc = s.ok("scene", json!({}));
    assert!(!sc.contains("comp g") && !sc.contains("\nbloom "), "{sc}");
    assert!(sc.contains("comp e exposure ev=-0.5"), "{sc}");

    // a bloom the bloom line cannot hold (medium quality, after other nodes) stays a comp line; bloom edits merge into it
    s.ok(
        "edit",
        json!({"kiln": "comp bloom glare type=bloom quality=medium in=render"}),
    );
    s.ok("edit", json!({"kiln": "bloom strength=0.3"}));
    let sc = s.ok("scene", json!({}));
    assert!(
        sc.contains("comp bloom glare in=render type=bloom strength=0.3"),
        "{sc}"
    );
    assert!(!sc.contains("\nbloom "), "{sc}");

    let h = s.ok("inspect", json!({"what": "help", "sel": "comp"}));
    assert!(h.contains("fog_glow: not yet (use bloom)"), "{h}");
}

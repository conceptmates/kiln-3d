//! Protocol tests: spawn `kiln-mcp` (stub backends) and drive it over stdio JSON-RPC.
//! Goldens live in `tests/golden/`; `KILN_BLESS=1` rewrites them.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

struct Srv {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    id: u64,
}

impl Srv {
    fn start(dir: &Path, env: &[(&str, &str)]) -> Srv {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kiln-mcp"));
        c.current_dir(dir)
            .env("KILN_MCP_BACKEND", "stub")
            .env("KILN_HOME", kiln_home())
            .env_remove("KILN_ENV_DIRS")
            .env_remove("KILN_MCP_LOCKS")
            .env_remove("KILN_MCP_LOCK_WAIT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for (k, v) in env {
            c.env(k, v);
        }
        let mut child = c.spawn().expect("spawn kiln-mcp");
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut s = Srv {
            child,
            stdin,
            out,
            id: 0,
        };
        let r = s.rpc(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
        );
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        s.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        s
    }

    fn send(&mut self, line: &str) {
        self.stdin.write_all(line.as_bytes()).unwrap();
        self.stdin.write_all(b"\n").unwrap();
        self.stdin.flush().unwrap();
    }

    fn raw(&mut self, line: &str) -> String {
        self.send(line);
        let mut s = String::new();
        self.out.read_line(&mut s).unwrap();
        s.trim_end().to_string()
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let line = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
            .to_string();
        let r: Value = serde_json::from_str(&self.raw(&line)).unwrap();
        assert_eq!(r["id"], self.id);
        r
    }

    fn call(&mut self, tool: &str, args: Value) -> (String, bool) {
        let r = self.rpc("tools/call", json!({"name": tool, "arguments": args}));
        let res = &r["result"];
        (
            res["content"][0]["text"].as_str().unwrap().to_string(),
            res["isError"].as_bool().unwrap_or(false),
        )
    }
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// An empty `$KILN_HOME` (no user plugins leak into tests).
fn kiln_home() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("kiln-home");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Copy a file or folder (the example plugins) into a fixture.
fn copy_tree(from: &Path, to: &Path) {
    if from.is_dir() {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            if e.file_name() != "target" {
                copy_tree(&e.path(), &to.join(e.file_name()));
            }
        }
    } else {
        std::fs::copy(from, to).unwrap();
    }
}

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/examples")
}

/// A fixture with the example plugins in `plugins/`.
fn plugin_fixture(name: &str) -> PathBuf {
    let d = fixture(name);
    for p in ["array", "scatter", "align_to_floor.py"] {
        copy_tree(&examples().join(p), &d.join("plugins").join(p));
    }
    d
}

fn fixture(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture/fixture.kiln"),
        d.join("fixture.kiln"),
    )
    .unwrap();
    d
}

/// Mask timings: `12ms` -> `Nms`, `0.7s` -> `N.Ns`.
/// `hdri="/any/dir/x.exr"` -> `hdri=".../x.exr"`: the HDRI resolves to a machine-specific absolute path.
fn hdri_basename(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("hdri=\"") {
        let (head, tail) = rest.split_at(i + 6);
        out += head;
        let end = tail.find('"').unwrap_or(tail.len());
        let path = &tail[..end];
        match path.rsplit_once('/') {
            Some((_, name)) => out += &format!(".../{name}"),
            None => out += path,
        }
        rest = &tail[end..];
    }
    out + rest
}

fn mask(s: &str) -> String {
    s.split('\n')
        .map(|l| {
            l.split(' ')
                .map(|w| {
                    let num = |x: &str| {
                        !x.is_empty() && x.chars().all(|c| c.is_ascii_digit() || c == '.')
                    };
                    if let Some(n) = w.strip_suffix("ms") {
                        if num(n) {
                            return "Nms".to_string();
                        }
                    }
                    if let Some(n) = w.strip_suffix('s') {
                        if num(n) && n.contains('.') {
                            return "N.Ns".to_string();
                        }
                    }
                    w.to_string()
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn golden(name: &str, got: &str) {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    if std::env::var("KILN_BLESS").is_ok() || !p.exists() {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&p).unwrap();
    if want != got {
        for (i, (a, b)) in want.lines().zip(got.lines()).enumerate() {
            if a != b {
                panic!(
                    "golden {name} differs at line {}:\nwant: {a}\n got: {b}",
                    i + 1
                );
            }
        }
        panic!(
            "golden {name} differs in length ({} vs {} lines)",
            want.lines().count(),
            got.lines().count()
        );
    }
}

/// A scripted session over every tool; returns the transcript.
fn session(dir: &Path) -> String {
    let mut s = Srv::start(dir, &[]);
    let steps: Vec<(&str, Value)> = vec![
        ("scene", json!({})),
        ("scene", json!({"open": "fixture.kiln"})),
        ("inspect", json!({})),
        (
            "inspect",
            json!({"what": "all", "sel": "Box,Cam,Key", "frame": 47}),
        ),
        (
            "edit",
            json!({"kiln": "obj Box pos+=0.1,0,0\nmat red base=0.1,0.2,0.9"}),
        ),
        ("scene", json!({"since": 0})),
        ("scene", json!({"since": 1})),
        ("edit", json!({"kiln": "obj Box pos+=0,0,0.2"})),
        ("edit", json!({"kiln": "obj Box location=0,0,0.2"})),
        ("edit", json!({"kiln": "obj Ball pos=0.1,0,0.25"})),
        (
            "edit",
            json!({"kiln": "mesh rod cylinder r=0.05 depth=1 mat=red; obj Rod mesh=rod pos=-1,0,0.5", "check": "fast"}),
        ),
        ("edit", json!({"kiln": "obj Box colour=1"})),
        ("edit", json!({"kiln": "obj Nope pos+=1,0,0"})),
        ("edit", json!({"kiln": "rm Rodd"})),
        ("edit", json!({"kiln": "rm Rod rod"})),
        ("edit", json!({"kiln": "cam Cam lens=200"})),
        ("edit", json!({"kiln": "undo"})),
        ("edit", json!({"kiln": "obj Box pos=0,0,0.25"})),
        ("edit", json!({"kiln": "undo 99"})),
        ("scene", json!({"sel": "Box"})),
        ("scene", json!({"since": 99})),
        ("render", json!({"mode": "fast"})),
        (
            "render",
            json!({"mode": "pt", "frames": "0..3", "res": "50%"}),
        ),
        (
            "render",
            json!({"mode": "blender", "frames": "0,12", "engine": "eevee", "out": "renders/x.png"}),
        ),
        ("wait", json!({"jobs": "1,2"})),
        ("wait", json!({})),
        (
            "run",
            json!({"code": "import bpy\nprint(len(bpy.data.objects))"}),
        ),
        ("render", json!({"frames": "3..1"})),
        ("inspect", json!({"what": "texture"})),
        ("inspect", json!({"sel": "type=light"})),
        ("wait", json!({"jobs": "9"})),
        ("edit", json!({"bogus": 1})),
        ("edit", json!({"kiln": "obj Far mesh=box pos=6,0,0.25"})),
        ("inspect", json!({"what": "exposure", "sel": "Far,Box,Key"})),
    ];
    let mut t = String::new();
    for (tool, a) in steps {
        let (text, err) = s.call(tool, a.clone());
        t += &format!(
            ">>> {tool} {a}\n{}{}\n",
            if err { "[error] " } else { "" },
            mask(&text)
        );
    }
    t
}

#[test]
fn golden_session_and_deterministic() {
    let a = session(&fixture("session_a"));
    golden("session.txt", &a);
    let b = session(&fixture("session_b"));
    assert_eq!(a, b, "same calls, same output");
}

#[test]
fn state_file_written_and_restored() {
    let d = fixture("state");
    {
        let mut s = Srv::start(&d, &[]);
        s.call("scene", json!({"open": "fixture.kiln"}));
        let (t, _) = s.call("edit", json!({"kiln": "obj Box pos+=0,0,0.3"}));
        assert!(
            t.starts_with("ok rev 1: xf Box\n! Box floats 0.3 above Floor"),
            "{t}"
        );
        s.call("edit", json!({"kiln": "obj Box pos+=0,0,-0.3"}));
    }
    let st = std::fs::read_to_string(d.join("PROJECT.kiln.md")).unwrap();
    golden("state.md", &st);
    // the revision is in the state file: every edit would change the scene line otherwise
    let f = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(f.contains("scene fixture") && !f.contains("rev="), "{f}");
    let mut s = Srv::start(&d, &[]);
    let (t, _) = s.call("scene", json!({"open": "fixture.kiln", "since": 2}));
    assert_eq!(t, "unchanged @rev 2");
    let (t, _) = s.call("scene", json!({"cursor": 99}));
    assert!(t.starts_with("@rev 2 fixture.kiln"), "{t}");
}

#[test]
fn tools_list_frozen_and_byte_identical() {
    let d = fixture("list");
    let mut a = Srv::start(&d, &[]);
    let mut b = Srv::start(&d, &[]);
    let la = a.raw(r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#);
    let lb = b.raw(r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#);
    assert_eq!(la, lb);
    let again = a.raw(r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#);
    assert_eq!(la, again);
    let v: Value = serde_json::from_str(&la).unwrap();
    let names: Vec<&str> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, kiln_mcp::tools::NAMES);
    for t in v["result"]["tools"].as_array().unwrap() {
        assert_eq!(t["inputSchema"]["type"], "object");
        let d = t["description"].as_str().unwrap();
        assert!(
            !d.chars().any(|c| c.is_ascii_digit() && d.contains("rev 1")),
            "no ids in descriptions"
        );
    }
    assert_eq!(
        serde_json::to_string(&v["result"]).unwrap().len(),
        kiln_mcp::tools::TOOLS_JSON.len()
    );
}

#[test]
fn protocol_errors_and_versions() {
    let d = fixture("proto");
    let mut s = Srv::start(&d, &[]);
    let r = s.rpc("tools/call", json!({"name": "nope", "arguments": {}}));
    assert_eq!(r["error"]["code"], -32602);
    let r = s.rpc("nope/method", json!({}));
    assert_eq!(r["error"]["code"], -32601);
    let r: Value = serde_json::from_str(&s.raw("{not json")).unwrap();
    assert_eq!(r["error"]["code"], -32700);
    let r = s.rpc("ping", json!({}));
    assert!(r["result"].as_object().unwrap().is_empty());
    for (asked, got) in [
        ("2025-11-25", "2025-11-25"),
        ("2024-11-05", "2024-11-05"),
        ("1999-01-01", "2025-11-25"),
    ] {
        let r = s.rpc("initialize", json!({"protocolVersion": asked, "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}));
        assert_eq!(r["result"]["protocolVersion"], got);
        assert_eq!(r["result"]["capabilities"]["tools"]["listChanged"], false);
    }
}

#[test]
fn startup_under_50ms() {
    let d = fixture("startup");
    let mut best = Duration::MAX;
    for _ in 0..5 {
        let t0 = Instant::now();
        let s = Srv::start(&d, &[]);
        best = best.min(t0.elapsed());
        drop(s);
    }
    eprintln!("startup (spawn + initialize round trip), best of 5: {best:?}");
    assert!(best < Duration::from_millis(50), "{best:?}");
}

#[test]
fn wait_blocks_and_times_out() {
    let d = fixture("wait");
    let mut s = Srv::start(&d, &[("KILN_MCP_STUB_MS", "100")]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let (t, _) = s.call("render", json!({"mode": "pt", "frames": "0..9"}));
    assert!(t.starts_with("job 1 pt stub (stub) 10f 1280x720"), "{t}");
    let (t, _) = s.call("wait", json!({"jobs": "1", "timeout": 0}));
    assert!(
        t.starts_with("job 1 running") || t.starts_with("job 1 queued"),
        "{t}"
    );
    let t0 = Instant::now();
    let (t, _) = s.call("wait", json!({}));
    assert!(t.starts_with("job 1 done"), "{t}");
    assert!(t0.elapsed() >= Duration::from_millis(300));
    let (t, _) = s.call("wait", json!({}));
    assert!(t.starts_with("no unfinished jobs\njob 1 done"), "{t}");
}

#[test]
fn paging_with_cursor() {
    let d = fixture("paging");
    let mut src = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    for i in 0..300 {
        src += &format!(
            "obj Item{i:03} mesh=box pos={},{},0.25 scale=0.1,0.1,0.1 tags=props\n",
            i % 20,
            i / 20
        );
    }
    std::fs::write(d.join("fixture.kiln"), src).unwrap();
    let mut s = Srv::start(&d, &[]);
    let (t, _) = s.call("scene", json!({"open": "fixture.kiln"}));
    // the cap is on the scene body; open notes (plugins, drops, look) come on top
    assert!(t.len() <= kiln_mcp::out::SCENE_CAP + 400, "{}", t.len());
    let cur: usize = t
        .rsplit("cursor=")
        .next()
        .unwrap()
        .split(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let (t2, _) = s.call("scene", json!({"cursor": cur}));
    assert!(t2.lines().nth(1).unwrap().starts_with("obj Item"), "{t2}");
    let (t3, _) = s.call("inspect", json!({"sel": "tag=props", "what": "bbox"}));
    assert!(
        t3.len() <= kiln_mcp::out::CAP + 300 && t3.contains("more: cursor="),
        "{}",
        t3.len()
    );
}

/// A Python with `tiktoken` (`KILN_TIKTOKEN_PY`) and its cache (`TIKTOKEN_CACHE_DIR`, else tiktoken's default).
fn tokenizer() -> Option<(PathBuf, PathBuf)> {
    let py = PathBuf::from(std::env::var_os("KILN_TIKTOKEN_PY")?);
    let cache = std::env::var_os("TIKTOKEN_CACHE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("data-gym-cache"));
    py.exists().then_some((py, cache))
}

fn count_tokens(py: &Path, cache: &Path, texts: &[String]) -> Vec<usize> {
    let mut c = Command::new(py)
        .args(["-I", "-c", "import sys,json,tiktoken\ne=tiktoken.get_encoding('o200k_base')\nprint(json.dumps([len(e.encode(t)) for t in json.load(sys.stdin)]))"])
        .env("TIKTOKEN_CACHE_DIR", cache)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(serde_json::to_string(texts).unwrap().as_bytes())
        .unwrap();
    let o = c.wait_with_output().unwrap();
    serde_json::from_slice(&o.stdout).expect("tiktoken output")
}

#[test]
fn token_budget() {
    let Some((py, cache)) = tokenizer() else {
        kiln_skip::skip("KILN_TIKTOKEN_PY (a Python with tiktoken) not set or missing");
        return;
    };
    let d = fixture("tokens");
    let mut s = Srv::start(&d, &[]);
    let list = s.raw(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
    let v: Value = serde_json::from_str(&list).unwrap();
    let mut texts = vec![
        kiln_mcp::tools::TOOLS_JSON.to_string(),
        kiln_mcp::tools::INSTRUCTIONS.to_string(),
        kiln_mcp::guide::card(),
    ];
    let mut labels = vec![
        "tools/list result".to_string(),
        "instructions".to_string(),
        "kiln guide".to_string(),
    ];
    for t in v["result"]["tools"].as_array().unwrap() {
        texts.push(t.to_string());
        labels.push(format!("tool {}", t["name"].as_str().unwrap()));
    }
    let calls: Vec<(&str, Value)> = vec![
        ("scene", json!({"open": "fixture.kiln"})),
        ("inspect", json!({})),
        ("edit", json!({"kiln": "obj Box pos+=0.1,0,0"})),
        ("edit", json!({"kiln": "obj Box pos+=0,0,0.1"})),
        (
            "edit",
            json!({"kiln": "obj Box pos+=0,0,-0.1", "check": "fast"}),
        ),
        ("scene", json!({"since": 1})),
        ("scene", json!({"since": 3})),
        ("render", json!({"mode": "pt", "frames": "0..3"})),
        ("wait", json!({})),
        ("edit", json!({"kiln": "obj Box colour=1"})),
    ];
    for (tool, a) in calls {
        let (t, _) = s.call(tool, a.clone());
        texts.push(t);
        labels.push(format!("{tool} {a}"));
    }
    // with the 3 example plugins present (tools/list is the same; scene open grows one line)
    let dp = plugin_fixture("tokens_pl");
    let mut sp = Srv::start(&dp, &[]);
    let pcalls: Vec<(&str, Value)> = vec![
        ("scene", json!({"open": "fixture.kiln"})),
        (
            "run",
            json!({"code": r#"plugin:array {"count":3,"offset":[0.15,0,0],"sel":"Ball"}"#}),
        ),
    ];
    for (tool, a) in pcalls {
        let (t, _) = sp.call(tool, a.clone());
        if tool == "scene" {
            let l = t.lines().find(|l| l.starts_with("plugins: ")).unwrap();
            texts.push(l.to_string());
            labels.push("plugins line (3 example plugins)".into());
        }
        texts.push(t);
        labels.push(format!("plugins: {tool} {a}"));
    }
    // what an artist sets, per topic, and the first-use lines
    let said = texts.len();
    let mut most = vec![];
    for w in kiln_mcp::guide::artist_words() {
        texts.push(kiln_mcp::guide::artist(w).unwrap());
        labels.push(format!("artist {w}"));
        most.push(90);
    }
    for (kind, line) in kiln_mcp::guide::first() {
        texts.push(line.to_string());
        labels.push(format!("first use of {kind}"));
        most.push(25);
    }
    let n = count_tokens(&py, &cache, &texts);
    for (i, most) in most.iter().enumerate() {
        let i = said + i;
        assert!(
            n[i] <= *most,
            "{}: {} tokens (budget {most})",
            labels[i],
            n[i]
        );
    }
    let mut report = String::new();
    for (l, k) in labels.iter().zip(&n) {
        report += &format!("{k:5}  {l}\n");
    }
    eprintln!("o200k tokens:\n{report}");
    std::fs::write(
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("tokens.txt"),
        &report,
    )
    .unwrap();
    assert!(
        n[0] <= 1000,
        "tools/list is {} o200k tokens (budget 1000)",
        n[0]
    );
    assert!(n[2] <= 1200, "the guide is {} tokens (budget 1200)", n[2]);
    assert!(
        n[labels
            .iter()
            .position(|l| l.starts_with("edit {\"kiln\":\"obj Box pos+=0.1"))
            .unwrap()]
            <= 12,
        "clean edit stays tiny"
    );
}

/// Phase 0 product_pbr (glb + extras.json), when available: import, inspect, edit, goldens.
#[test]
fn product_pbr_goldens() {
    let Some(root) = std::env::var_os("KILN_SCENES").map(PathBuf::from) else {
        kiln_skip::skip("KILN_SCENES (test scenes root) not set");
        return;
    };
    let src = root.join("baseline/scenes/product_pbr");
    if !src.join("scene.glb").exists() {
        kiln_skip::skip(format!("{} missing (set KILN_SCENES)", src.display()));
        return;
    }
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("product_pbr");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for f in ["scene.glb", "extras.json"] {
        std::fs::copy(src.join(f), d.join(f)).unwrap();
    }
    let mut s = Srv::start(&d, &[]);
    let mut t = String::new();
    for (tool, a) in [
        ("scene", json!({"open": "scene.glb"})),
        ("inspect", json!({})),
        ("inspect", json!({"sel": "Camera", "what": "anim"})),
        (
            "edit",
            json!({"kiln": "obj Bottle pos+=-0.1,0,0\nmat red_plastic base=0.05,0.15,0.8"}),
        ),
        ("inspect", json!({"sel": "Bottle,PlasticBlock"})),
        ("edit", json!({"kiln": "obj Bottle pos+=0,0,-0.02"})),
        ("edit", json!({"kiln": "import \"scene.glb\" at=0,0,3"})),
        ("scene", json!({"since": 3})),
    ] {
        let (text, err) = s.call(tool, a.clone());
        t += &format!(
            ">>> {tool} {a}\n{}{}\n",
            if err { "[error] " } else { "" },
            mask(&text)
        );
    }
    golden("product_pbr.txt", &hdri_basename(&t));
}

/// `render inline=true` adds one JPEG image content item (fast: with the result; jobs: with
/// their wait, once); the default reply stays text-only.
#[test]
fn inline_images() {
    let d = fixture("inline");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let content = |r: &Value| r["result"]["content"].as_array().unwrap().clone();
    let r = s.rpc(
        "tools/call",
        json!({"name": "render", "arguments": {"mode": "fast"}}),
    );
    assert_eq!(content(&r).len(), 1, "default is text only");
    let r = s.rpc(
        "tools/call",
        json!({"name": "render", "arguments": {"mode": "fast", "inline": true}}),
    );
    let c = content(&r);
    assert_eq!(c.len(), 2, "{r}");
    assert_eq!(c[1]["type"], "image");
    assert_eq!(c[1]["mimeType"], "image/jpeg");
    let b64 = c[1]["data"].as_str().unwrap();
    assert!(
        b64.starts_with("/9j/") && b64.len() < 100_000,
        "{}",
        b64.len()
    );
    assert!(c[0]["text"].as_str().unwrap().contains("+jpeg"));
    let (t, _) = s.call(
        "render",
        json!({"mode": "blender", "frames": "0", "inline": true}),
    );
    assert!(t.starts_with("job "), "{t}");
    let r = s.rpc("tools/call", json!({"name": "wait", "arguments": {}}));
    assert_eq!(content(&r).len(), 2, "{r}");
    let r = s.rpc(
        "tools/call",
        json!({"name": "wait", "arguments": {"jobs": "1"}}),
    );
    assert_eq!(content(&r).len(), 1, "an image is delivered once");
}

/// The same scene with and without `reflect=0` gives two pictures: every render tells that Kiln added light by itself.
#[test]
fn a_render_tells_of_light_the_scene_does_not_ask_for() {
    let d = fixture("studio");
    let scene = |world: &str| {
        format!("kiln 1\nscene s\ntimeline fps=24 frames=0..1\nworld color=0.03,0.012,0.008{world}\nmat wire base=0.6,0.5,0.4 metal=1 rough=0.25\nmesh ball sphere r=0.5\nobj ball mesh=ball mat=wire\nlight key area power=80 size=1,1 pos=2,-2,3 rot=45,0,45\ncam c fov=40 pos=0,-4,0 rot=90,0,0\n")
    };
    for (i, (world, told)) in [("", true), (" reflect=0", false), (" reflect=1", false)].into_iter().enumerate() {
        let name = format!("studio{i}.kiln");
        std::fs::write(d.join(&name), scene(world)).unwrap();
        // a session of its own for each: what was said once is not said again
        for mode in ["fast", "pt", "blender"] {
            let mut s = Srv::start(&d, &[]);
            let (t, e) = s.call("scene", json!({"open": name}));
            assert!(!e, "{t}");
            let (t, e) = s.call("render", json!({"mode": mode, "frames": "0", "wait": true}));
            assert!(!e && t.contains("done"), "{t}");
            assert_eq!(t.contains("\n! studio light added: dark world, polished metal wire"), told, "{mode}{world}: {t}");
        }
    }
}

/// Agent-test v2 changes: stills from the video pass, render wait=true, check=image,
/// inspect image/color/frames, mode drop lines, Blender missing said once at open.
#[test]
fn agent_test_v2_changes() {
    let d = fixture("v2");
    let mut s = Srv::start(&d, &[]);
    let (t, e) = s.call("scene", json!({"open": "fixture.kiln"}));
    assert!(
        !e && t.contains(
            "\n! pt drops: glass on 1 mat a bit darker than Cycles; mode=blender keeps it\n"
        ),
        "{t}"
    );
    let content = |r: &Value| r["result"]["content"].as_array().unwrap().clone();
    // (f) stills + wait
    let (t, e) = s.call(
        "render",
        json!({"mode": "pt", "frames": "0..3", "stills": "0,3", "wait": true}),
    );
    assert!(!e && t.starts_with("job 1 done"), "{t}");
    assert!(
        t.contains("+2 stills frames/frame_0000.png frames/frame_0003.png"),
        "{t}"
    );
    assert!(d.join("frames/frame_0000.png").is_file() && d.join("frames/frame_0003.png").is_file());
    assert!(!d.join("frames/frame_0001.png").exists());
    let (t, e) = s.call(
        "render",
        json!({"mode": "blender", "frames": "0..47", "stills": "0,30,47", "wait": true, "inline": true}),
    );
    assert!(!e && t.contains("done") && t.contains("+3 stills"), "{t}");
    assert!(d.join("frames/frame_0030.png").is_file());
    let (t, e) = s.call(
        "render",
        json!({"mode": "pt", "frames": "0..3", "stills": "9"}),
    );
    assert!(e && t.starts_with("E_ARG"), "{t}");
    // pt denoiser: oidn | kiln | off (else E_ARG)
    let (t, e) = s.call(
        "render",
        json!({"mode": "pt", "frames": "2", "denoise": "optix"}),
    );
    assert!(
        e && t.starts_with("E_ARG") && t.contains("oidn, kiln or off"),
        "{t}"
    );
    let (t, e) = s.call(
        "render",
        json!({"mode": "pt", "frames": "2", "denoise": "off", "wait": true}),
    );
    assert!(!e && t.contains("done"), "{t}");
    let (t, e) = s.call(
        "render",
        json!({"mode": "pt", "frames": "2", "stills": "2"}),
    );
    assert!(e && t.contains("needs a video"), "{t}");
    let r = s.rpc(
        "tools/call",
        json!({"name": "render", "arguments": {"mode": "fast", "frames": "0..2", "inline": true, "stills": "1"}}),
    );
    assert_eq!(
        content(&r).len(),
        2,
        "video inline gives the first frame: {r}"
    );
    // (c) inline previews on checks
    let r = s.rpc(
        "tools/call",
        json!({"name": "edit", "arguments": {"kiln": "obj Box pos+=0.1,0,0", "check": "image"}}),
    );
    let c = content(&r);
    assert_eq!(c.len(), 2, "{r}");
    assert!(c[0]["text"].as_str().unwrap().contains("+jpeg"));
    let r = s.rpc(
        "tools/call",
        json!({"name": "edit", "arguments": {"kiln": "obj Box pos+=-0.1,0,0", "check": "fast"}}),
    );
    assert_eq!(content(&r).len(), 1, "check=fast stays text only");
    let r = s.rpc(
        "tools/call",
        json!({"name": "inspect", "arguments": {"what": "exposure", "image": true}}),
    );
    assert_eq!(content(&r).len(), 2, "{r}");
    // (b) colour
    let (t, e) = s.call("inspect", json!({"what": "color"}));
    assert!(
        !e && t.contains("\ncolor: blender eevee 448x252 16spp"),
        "{t}"
    );
    let bx = t.lines().find(|l| l.starts_with("Box ")).unwrap();
    assert!(
        bx.contains("col base=#e73f3f rendered=#") && bx.contains("! washed out"),
        "{bx}"
    );
    assert!(
        t.lines()
            .any(|l| l.starts_with("Ball ") && l.contains(" glass")),
        "{t}"
    );
    // (e) evaluated poses
    let (t, e) = s.call("inspect", json!({"frames": "0,47", "sel": "Box"}));
    assert!(!e, "{t}");
    assert!(
        t.contains("Box f0 pos=0,0,0.25 rot=0,0,0 scale=0.5 | f47 rot=0,0,90"),
        "{t}"
    );
    let (t, _) = s.call("inspect", json!({"frames": "0,47"}));
    assert!(
        t.contains("Cam (cam) static pos=0,-4,1.2 rot=80,0,0"),
        "{t}"
    );
    // (a) drop lines
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "render view=Filmic look=\"Filmic - High Contrast\""}),
    );
    assert!(!e, "{t}");
    let (t, _) = s.call("render", json!({"mode": "pt", "frames": "0"}));
    assert!(
        t.ends_with(
            "\n! pt drops: glass on 1 mat a bit darker than Cycles; look Filmic - High Contrast; mode=blender keeps it"
        ),
        "{t}"
    );
    let (t, _) = s.call("render", json!({"mode": "fast"}));
    assert!(
        t.contains("! fast drops: look Filmic - High Contrast"),
        "{t}"
    );
    let (t, _) = s.call("render", json!({"mode": "blender", "engine": "eevee"}));
    assert!(!t.contains("! "), "{t}");
    // no mode: the scene engine picks the native target; drops send the final to Blender
    let (t, _) = s.call("render", json!({"frames": "0", "engine": "cycles"}));
    assert!(t.contains("
route: blender cycles (pt drops: glass on 1 mat a bit darker than Cycles; look Filmic - High Contrast)"), "{t}");
    s.call("edit", json!({"kiln": "render view=AgX look=None"}));
    let (t, _) = s.call("render", json!({"frames": "0"}));
    assert!(
        t.starts_with("done fast ")
            && t.contains(
                "
route: native fast (eevee scene, nothing dropped)"
            ),
        "{t}"
    );
    // an explicit `render mode=pt` wins over the eevee engine guess (P2 room: `kiln render`
    // without --mode made fast harness stills of two pt scenes); an engine arg still routes
    s.call("edit", json!({"kiln": "render mode=pt"}));
    let (t, _) = s.call("render", json!({"frames": "0"}));
    assert!(
        t.contains("\nroute: native pt (scene render mode=pt)"),
        "{t}"
    );
    s.call("edit", json!({"kiln": "render mode=blender"}));
    // (d) no Blender: said once at open, pt is the default, run refuses
    let d2 = fixture("v2_noblender");
    let mut s2 = Srv::start(&d2, &[("KILN_MCP_STUB_BLENDER", "0")]);
    let (t, _) = s2.call("scene", json!({"open": "fixture.kiln"}));
    assert!(
        t.contains("\n! no Blender (stub without Blender): mode=blender and bpy run are off"),
        "{t}"
    );
    // no mode: the scene engine (eevee) picks fast, which keeps this scene
    let (t, e) = s2.call("render", json!({"frames": "0"}));
    assert!(!e && t.starts_with("done fast "), "{t}");
    assert!(
        t.contains(
            "
route: native fast (eevee scene, nothing dropped)"
        ),
        "{t}"
    );
    let (t, e) = s2.call("run", json!({"code": "print(1)"}));
    assert!(e && t.starts_with("E_NO_BLENDER"), "{t}");
    // the standalone Cycles build needs no Blender, and is never swapped for Kiln pt
    let (t, e) = s2.call("render", json!({"engine": "kiln-cycles", "wait": true}));
    assert!(!e && t.contains("kiln-cycles (standalone Cycles"), "{t}");
    // a final asked of Blender goes to Kiln pt with the same review (p2: native finals)
    let (t, e) = s2.call("render", json!({"mode": "blender"}));
    assert!(
        !e && t.starts_with("job 2 pt ") && t.contains("no Blender here"),
        "{t}"
    );
}

/// Plugins: listed at open, run as one transaction replied like edit (check too), errors pass
/// through, drop-in folders found without a restart, no Blender needed.
#[test]
#[cfg(feature = "plugins")]
fn plugins_run_like_edit() {
    let d = plugin_fixture("plugins");
    let mut s = Srv::start(&d, &[("KILN_MCP_STUB_BLENDER", "0")]);
    let (t, e) = s.call("scene", json!({"open": "fixture.kiln"}));
    eprintln!("OPEN:\n{t}");
    assert!(!e, "{t}");
    let pl = t
        .lines()
        .find(|l| l.starts_with("plugins: "))
        .expect("plugins line");
    assert!(
        pl.contains("align_to_floor(sel z:num=0) Drop the selected objects onto the floor"),
        "{pl}"
    );
    assert!(pl.contains("; array(sel count:int=2 offset:vec3=1,0,0 relative:bool=false) duplicate the selection N times along an offset;"), "{pl}");
    assert!(pl.contains("scatter(source:str target:str "), "{pl}");
    // wasm: array, committed like an edit
    let (t, e) = s.call(
        "run",
        json!({"code": r#"plugin:array {"count":3,"offset":[0.15,0,0],"sel":"Box"}"#}),
    );
    eprintln!("ARRAY:\n{t}");
    assert!(!e && t.starts_with("ok rev 1: "), "{t}");
    let (t, _) = s.call("scene", json!({"sel": "Box*"}));
    eprintln!("SCENE:\n{t}");
    for (n, x) in [("Box.001", "0.15"), ("Box.002", "0.3"), ("Box.003", "0.45")] {
        assert!(
            t.contains(&format!("obj {n} mesh=box pos={x},0,0.25")),
            "{n}: {t}"
        );
    }
    assert!(std::fs::read_to_string(d.join("fixture.kiln"))
        .unwrap()
        .contains("obj Box.003"));
    // check=fast as in edit
    let (t, e) = s.call(
        "run",
        json!({"code": r#"plugin:array.array {"count":1,"offset":[0,0.6,0],"sel":"Ball"}"#, "check": "fast"}),
    );
    eprintln!("CHECK:\n{t}");
    assert!(
        !e && t.starts_with("ok rev 2: ") && t.contains("\nfast f23 "),
        "{t}"
    );
    assert!(t.contains("\nBall.001 "), "{t}");
    // python plugin + script
    let (t, e) = s.call(
        "run",
        json!({"code": r#"plugin:scatter {"source":"Ball","target":"Floor","count":2,"seed":7}"#}),
    );
    eprintln!("SCATTER:\n{t}");
    assert!(!e && t.starts_with("ok rev 3: "), "{t}");
    let (t, e) = s.call("edit", json!({"kiln": "obj Box pos+=0,0,0.3"}));
    assert!(!e && t.starts_with("ok rev 4: xf Box"), "{t}");
    let (t, e) = s.call(
        "run",
        json!({"code": r#"plugin:align_to_floor {"sel":"Box"}"#}),
    );
    eprintln!("ALIGN:\n{t}");
    assert!(!e && t.starts_with("ok rev 5: "), "{t}");
    let (t, _) = s.call("scene", json!({"sel": "Box"}));
    assert!(t.contains("obj Box mesh=box pos=0,0,0.25"), "{t}");
    // undo covers plugin commits
    let (t, e) = s.call("edit", json!({"kiln": "undo"}));
    assert!(!e && t.starts_with("ok rev 6: undo to rev 4"), "{t}");
    // structured errors pass through unchanged
    for (code, want) in [
        (r#"plugin:array {"sel":"Box","count":0}"#, "E_ARG: "),
        (
            r#"plugin:array {"count":2}"#,
            "E_SEL: array.array needs a selection; hint: pass sel=",
        ),
        (r#"plugin:array {"sel":"Nope*"}"#, "E_SEL: "),
        (
            "plugin:nope",
            "E_NOT_FOUND: no plugin 'nope'; hint: installed: align_to_floor array scatter",
        ),
        (r#"plugin:scatter {"source":"Ball","target":"Key"}"#, "E_"),
        (
            "plugin:array [1]",
            "E_ARG: plugin args must be one JSON object",
        ),
    ] {
        let (t, e) = s.call("run", json!({"code": code}));
        eprintln!("ERR {code}: {t}");
        assert!(e && t.starts_with(want), "{code}: {t}");
    }
    // full listing
    let (t, e) = s.call("run", json!({"code": "plugin:"}));
    assert!(
        !e && t.contains("array sel count:int=2") && t.contains("[wasm read,edit]"),
        "{t}"
    );
    // drop-in after open: found on the next call
    std::fs::write(
        d.join("plugins/lift.py"),
        "\"\"\"Lift the selection by dz.\n\nkiln: selection=true args={\"type\":\"object\",\"properties\":{\"dz\":{\"type\":\"number\",\"default\":1}}}\n\"\"\"\nfrom kiln_plugin import Edits\n\ndef run(scene, args):\n    e = Edits(scene)\n    for o in scene.selected:\n        e.set(o, pos=(o.pos[0], o.pos[1], o.pos[2] + args[\"dz\"]))\n    return e\n",
    )
    .unwrap();
    let (t, e) = s.call(
        "run",
        json!({"code": r#"plugin:lift {"sel":"Ball","dz":0.5}"#}),
    );
    eprintln!("LIFT:\n{t}");
    assert!(!e && t.starts_with("ok rev 7: "), "{t}");
    // bpy still says no Blender; check is for plugin calls only
    let (t, e) = s.call("run", json!({"code": "print(1)"}));
    assert!(e && t.starts_with("E_NO_BLENDER"), "{t}");
    // check= on bpy no longer refuses the snippet (v7 toon r2 resent it); no Blender here
    let (t, e) = s.call("run", json!({"code": "print(1)", "check": "fast"}));
    assert!(e && t.starts_with("E_NO_BLENDER"), "{t}");
    // no plugins: no line
    let d2 = fixture("noplugins");
    let mut s2 = Srv::start(&d2, &[]);
    let (t, _) = s2.call("scene", json!({"open": "fixture.kiln"}));
    assert!(!t.contains("plugins:"), "{t}");
    let (t, e) = s2.call("run", json!({"code": "plugin:array {}"}));
    assert!(
        e && t.starts_with("E_NOT_FOUND: no plugin 'array'; hint: no plugins installed"),
        "{t}"
    );
}

/// The inspect help path (detail kept out of tools/list).
#[test]
fn inspect_help() {
    let d = fixture("help");
    let mut s = Srv::start(&d, &[]);
    // the index: topics and the keys of the common statements, short
    let (t, e) = s.call("inspect", json!({"what": "help"}));
    assert!(
        !e && t.len() < 3500 && t.contains("\nmat: base ") && t.contains("\nworld: "),
        "{t}"
    );
    let (t, e) = s.call("inspect", json!({"what": "help", "sel": "all"}));
    assert!(
        !e && t.contains("\ncontacts: ") && t.contains("\ncolor: "),
        "{t}"
    );
}

/// Parts: catalog on request, `add part=` in the edit transaction (slot materials, shared mesh,
/// bbox line), structured errors, undo.
#[test]
fn parts_add_and_lookup() {
    let d = fixture("parts");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let (t, e) = s.call("inspect", json!({"what": "parts"}));
    assert!(
        !e && t.contains("\ntable: ") && t.contains("\nadd: edit `add part="),
        "{t}"
    );
    let (t, e) = s.call("inspect", json!({"what": "parts", "sel": "table"}));
    assert!(
        !e && t.starts_with("table: ") && t.contains("\nslots: top legs"),
        "{t}"
    );
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "mat oak base=0.5,0.3,0.1\nadd part=table w=1.4 name=Desk at=1.5,0,0 mat.top=oak"}),
    );
    eprintln!("ADD:\n{t}");
    assert!(
        !e && t.starts_with("ok rev 1: ") && t.contains("+obj Desk"),
        "{t}"
    );
    let bb = t
        .lines()
        .find(|l| l.starts_with("Desk bb="))
        .expect("bbox line");
    assert!(bb.contains(" size=1.4,"), "{bb}");
    let top: f64 = bb
        .split("..")
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap()
        .rsplit(',')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let (t, _) = s.call("scene", json!({}));
    assert!(
        t.contains("\nmat oak ") && t.contains("\nmat table_legs "),
        "{t}"
    );
    assert!(
        t.contains("\nmesh part_table_") && t.contains("\nobj Desk mesh=part_table_"),
        "{t}"
    );
    let glbs = std::fs::read_dir(d.join("assets/parts")).unwrap().count();
    assert_eq!(glbs, 1);
    // a lamp on the desk, same transaction style; then a second table shares the mesh
    let (t, e) = s.call(
        "edit",
        json!({"kiln": format!("add part=desk_lamp at=1.5,0,{top}")}),
    );
    eprintln!("LAMP:\n{t}");
    assert!(
        !e && t.starts_with("ok rev 2: ") && t.contains("+obj desk_lamp"),
        "{t}"
    );
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "add part=table w=1.4 at=-1.5,0,0 mat.top=oak"}),
    );
    assert!(
        !e && t.contains("+obj table") && !t.contains("+mesh"),
        "{t}"
    );
    // errors keep the kiln-parts code
    for (src, want) in [
        ("add part=bolt", "E_PART at 1:1: unknown_part: "),
        ("add part=table zz=1", "E_PART at 1:1: unknown_param: "),
        (
            "add part=table mat.top=nope",
            "E_PART at 1:1: unknown_material: ",
        ),
        ("add bolt", "E_EDIT at 1:5: 'bolt' in add"),
        ("add w=1", "E_EDIT at 1:1: add needs part=<name>"),
        ("add part=cube at=1,2", "E_EDIT at 1:1: bad at=1,2"),
    ] {
        let (t, e) = s.call("edit", json!({"kiln": src}));
        eprintln!("ERR {src}: {t}");
        assert!(e && t.starts_with(want), "{src}: {t}");
    }
    // in a list: held, and `undo` lets go of it first
    let (t, e) = s.call("edit", json!({"kiln": "obj Box pos=0,0,0.3\nadd part=table name=Box"}));
    assert!(e && t.starts_with("not in yet: 1 of 2 lines are good, held") && t.contains("E_PART at 2:1: name_taken: "), "{t}");
    assert!(!t.contains("hang on"), "Box is there: {t}");
    let (t, e) = s.call("edit", json!({"kiln": "undo"}));
    assert!(!e && t.starts_with("the held list of 2 lines is gone"), "{t}");
    let (t, e) = s.call("edit", json!({"kiln": "undo"}));
    assert!(!e && t.starts_with("ok rev 4: undo to rev 2"), "{t}");
}

/// A new .kiln name starts a scene with a camera and a key light.
#[test]
fn open_new_scene() {
    let d = fixture("newscene");
    let mut s = Srv::start(&d, &[]);
    let (t, e) = s.call("scene", json!({"open": "shot.kiln"}));
    assert!(
        !e && t.starts_with("@rev 0 shot.kiln (new scene: cam + light"),
        "{t}"
    );
    assert!(
        t.contains("\ncam Cam lens=50 ") && t.contains("\nlight Key area "),
        "{t}"
    );
    assert!(d.join("shot.kiln").is_file());
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "add part=podium\nadd part=bottle at=0,0,0.3"}),
    );
    assert!(
        !e && t.starts_with("ok rev 1: ")
            && t.contains("\npodium bb=")
            && t.contains("\nbottle bb="),
        "{t}"
    );
    let (t, e) = s.call("render", json!({"mode": "fast"}));
    assert!(!e && t.contains("renders/"), "{t}");
}

/// A new scene is fast and asks nothing; its first finished picture says once how to get best quality. A file that exists
/// keeps its route and hears nothing.
#[test]
fn new_scenes_are_fast_and_ask_nothing() {
    let d = fixture("quality_new");
    let mut s = Srv::start(&d, &[]);
    let (t, e) = s.call("scene", json!({"open": "shot.kiln"}));
    assert!(!e && t.contains("\nrender mode=fast res=1280x720"), "{t}");
    assert!(!t.contains("quality") && !t.contains("Ask"), "{t}");
    s.call("edit", json!({"kiln": "mat Red base=0.6,0.1,0.1\nmesh b cube\nobj Box mesh=b mat=Red pos=0,0,0.5"}));
    // a small look at work in progress is no finished picture
    let (t, _) = s.call("render", json!({"res": "50%"}));
    assert!(t.starts_with("done fast ") && !t.contains("best quality"), "{t}");
    // the next session still knows
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "shot.kiln"}));
    let (t, _) = s.call("render", json!({}));
    assert!(t.starts_with("done fast ") && t.contains("(scene render mode=fast)"), "{t}");
    let best = "\nbest quality: render mode=pt, slower";
    assert!(t.contains(best), "{t}");
    let (t, _) = s.call("render", json!({}));
    assert!(!t.contains("best quality"), "{t}");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "shot.kiln"}));
    let (t, _) = s.call("render", json!({}));
    assert!(!t.contains("best quality"), "once, in a later session too: {t}");
    // the user wants best quality: one line in the scene, and it stays
    s.call("edit", json!({"kiln": "render mode=pt"}));
    let (t, _) = s.call("render", json!({"wait": true}));
    assert!(t.contains(" pt stub") && t.contains("\nroute: native pt (scene render mode=pt)"), "{t}");
    let mut s = Srv::start(&d, &[]);
    let (t, _) = s.call("scene", json!({"open": "shot.kiln"}));
    assert!(t.contains("\nrender mode=pt"), "{t}");
    let (t, _) = s.call("render", json!({"mode": "fast"}));
    assert!(t.starts_with("done fast ") && !t.contains("best quality"), "the call wins: {t}");

    std::fs::write(
        d.join("old.kiln"),
        "kiln 1\nscene old\nmesh b cube\nobj Box mesh=b\ncam Cam pos=0,-4,1 rot=80,0,0\n",
    )
    .unwrap();
    let (t, _) = s.call("scene", json!({"open": "old.kiln"}));
    assert!(!t.contains("quality") && !t.contains("mode=pt"), "{t}");
    let (t, _) = s.call("render", json!({}));
    assert!(
        t.starts_with("done fast ") && t.contains("route: native fast (eevee scene") && !t.contains("best quality"),
        "{t}"
    );
}

/// Toon, ink and flat looks, checks and small stills stay quick in a pt scene; `mode=` wins.
#[test]
fn quick_work_stays_fast_in_a_pt_scene() {
    let d = fixture("quality_quick");
    let mut s = Srv::start(&d, &[("KILN_LOOKS", "1")]);
    s.call("scene", json!({"open": "shot.kiln"}));
    s.call("edit", json!({"kiln": "render mode=pt"}));
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "mat Red base=0.6,0.1,0.1\nmesh b cube\nobj Box mesh=b mat=Red pos=0,0,0.5", "check": "fast"}),
    );
    assert!(!e && t.contains("fast"), "{t}");
    // a look at work in progress: half size or less
    let (t, _) = s.call("render", json!({"res": "50%"}));
    assert!(
        t.starts_with("done fast ")
            && t.contains("route: native fast (small still; full size renders pt)")
            && t.contains(" 8spp ")
            && t.contains("\na quick look (8 samples), not the finished picture"),
        "{t}"
    );
    // asked for by name it is what was asked for
    let (t, _) = s.call("render", json!({"res": "50%", "mode": "fast", "spp": 32}));
    assert!(t.contains(" 32spp ") && !t.contains("quick look"), "{t}");
    for a in [
        json!({"res": "80%", "wait": true}),
        json!({"res": "50%", "spp": 32, "wait": true}),
        json!({"res": "50%", "mode": "pt", "wait": true}),
        json!({"res": "50%", "frames": "1..4", "wait": true}),
        json!({"res": "50%", "frames": "1..4", "out": "renders/run.png", "wait": true}),
    ] {
        let (t, _) = s.call("render", a.clone());
        assert!(t.contains(" pt stub"), "{a}: {t}");
    }
    // a run of frames is a film, as PNGs too
    let (t, _) = s.call("render", json!({"res": "50%", "frames": "1..4", "mode": "fast", "out": "renders/quick.png", "wait": true}));
    assert!(t.contains(" 32spp ") && !t.contains("quick look"), "{t}");
    let (t, _) = s.call("edit", json!({"kiln": "render look=toon"}));
    assert!(t.contains("quality: finals render fast (toon look)"), "{t}");
    let (t, _) = s.call("render", json!({}));
    assert!(
        t.starts_with("done fast ")
            && t.contains("route: native fast (toon look; mode=pt forces pt)"),
        "{t}"
    );
    let (t, _) = s.call("render", json!({"mode": "pt", "wait": true}));
    assert!(t.contains(" pt stub"), "{t}");
    // unlit cards only: motion graphics
    s.call("scene", json!({"open": "motion.kiln"}));
    s.call("edit", json!({"kiln": "render mode=pt"}));
    s.call("edit", json!({"kiln": "mat Card base=1,0.2,0.1 unlit=on\nmesh p plane\nobj A mesh=p mat=Card pos=0,0,1"}));
    let (t, _) = s.call("render", json!({}));
    assert!(t.contains("route: native fast (flat look; "), "{t}");
}

/// `render look=realistic|cinematic` means pt, unless the scene or the edit chose a route.
#[test]
fn realistic_looks_mean_pt() {
    let d = fixture("quality_look");
    let mut s = Srv::start(&d, &[("KILN_LOOKS", "1")]);
    let head = "kiln 1\nscene s\nmesh b cube\nobj Box mesh=b\ncam Cam pos=0,-4,1 rot=80,0,0\n";
    let cases = [
        ("", "render look=realistic", "pt"),
        ("", "render look=cinematic", "pt"),
        ("", "render look=realistic mode=fast", "fast"),
        ("render mode=fast\n", "render look=realistic", "fast"),
        ("", "render look=toon", "blender"),
        ("", "render look=none", "blender"),
    ];
    for (i, (own, edit, want)) in cases.iter().enumerate() {
        let f = format!("s{i}.kiln");
        std::fs::write(d.join(&f), format!("{head}{own}")).unwrap();
        s.call("scene", json!({"open": f}));
        let (t, e) = s.call("edit", json!({"kiln": edit}));
        assert!(!e, "{own}{edit}: {t}");
        let t = std::fs::read_to_string(d.join(&f)).unwrap();
        let mode = kiln_lang::parse(&t).unwrap().render.mode;
        assert_eq!(
            format!("{mode:?}").to_lowercase(),
            *want,
            "{own}{edit}: {t}"
        );
    }
}

/// A pt film tells its time first, does not block past the limit, and a fast render of the same
/// frames stops it.
#[test]
fn a_pt_film_tells_its_time_first() {
    let d = fixture("quality_film");
    let mut s = Srv::start(&d, &[("KILN_MCP_STUB_MS", "60")]);
    s.call("scene", json!({"open": "shot.kiln"}));
    s.call(
        "edit",
        json!({"kiln": "render mode=pt\nmesh b cube\nobj Box mesh=b pos=0,0,0.5"}),
    );
    // short: the time comes with the job, the film finishes
    let (t, e) = s.call("render", json!({"frames": "1..12", "res": "64x36"}));
    assert!(!e && t.starts_with("job 1 pt stub"), "{t}");
    assert!(
        t.contains("\npt, 12 frames, about 1 s; fast about 1 s."),
        "{t}"
    );
    let (t, _) = s.call("wait", json!({}));
    assert!(t.contains("job 1 done"), "{t}");
    // other frames leave a film alone, the same ones with mode=fast take its place
    s.call("render", json!({"frames": "1..40", "res": "64x36"}));
    let (t, _) = s.call(
        "render",
        json!({"frames": "1..4", "res": "64x36", "mode": "fast"}),
    );
    assert!(t.starts_with("done fast ") && !t.contains("stopped"), "{t}");
    s.call("render", json!({"frames": "1..41", "res": "64x36"}));
    let (t, _) = s.call(
        "render",
        json!({"frames": "1..41", "res": "64x36", "mode": "fast"}),
    );
    assert!(
        t.starts_with("done fast ") && t.contains("\nstopped job 3, the pt film of these frames"),
        "{t}"
    );
    let (t, _) = s.call("wait", json!({"jobs": "2,3"}));
    assert!(
        t.contains("job 2 done") && t.contains("job 3 failed") && t.contains("E_STOPPED"),
        "{t}"
    );
    assert!(!d.join("renders/r1_pt_f1-41.mp4").exists());
    // 12000 frames of 60 ms: 12 minutes, more than wait=true waits
    let (t, _) = s.call(
        "render",
        json!({"frames": "1..12000", "res": "64x36", "wait": true}),
    );
    assert!(t.starts_with("job 4 running "), "{t}");
    // how much more on a busy machine nobody knows
    assert!(
        t.contains("\npt, 12000 frames, about ") && t.contains(" min; fast about "),
        "{t}"
    );
    let (t, _) = s.call("wait", json!({"jobs": "4", "timeout": 0}));
    assert!(
        t.contains("job 4 running") && t.contains("; left: pt, "),
        "{t}"
    );
}

/// Another process holds the GPU lock: inline checks give up after `KILN_MCP_LOCK_WAIT` with
/// `E_BUSY` (the edit is committed, geometry lines still come), queued renders wait for it.
#[test]
fn busy_gpu_lock_is_bounded() {
    let d = fixture("busylock");
    let lock = d.join("gpu.lock");
    let other = std::fs::File::create(&lock).unwrap();
    other.lock().unwrap();
    let mut s = Srv::start(
        &d,
        &[
            ("KILN_MCP_LOCKS", lock.to_str().unwrap()),
            ("KILN_MCP_LOCK_WAIT", "0.5"),
        ],
    );
    s.call("scene", json!({"open": "fixture.kiln"}));
    let t0 = std::time::Instant::now();
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "obj Box pos+=0.1,0,0", "check": "fast"}),
    );
    assert!(t0.elapsed().as_secs() < 20, "{:?}", t0.elapsed());
    assert!(!e && t.starts_with("ok rev 1: xf Box"), "{t}");
    assert!(
        t.contains("E_BUSY: GPU busy: another process holds gpu.lock (waited 0.5 s); hint: scene saved; retry later, or queue render mode=pt/blender"),
        "{t}"
    );
    assert!(t.contains("\nBox "), "geometry lines still come: {t}");
    let (t, _) = s.call("inspect", json!({"what": "color"}));
    assert!(t.contains("E_BUSY"), "{t}");
    let (t, _) = s.call("render", json!({"mode": "fast"}));
    assert!(t.contains("E_BUSY"), "fast renders answer inline: {t}");
    // a queued render waits instead
    let (t, e) = s.call("render", json!({"mode": "pt"}));
    assert!(!e && !t.contains("E_BUSY"), "{t}");
    other.unlock().unwrap();
    let (t, e) = s.call("wait", json!({}));
    assert!(!e && t.contains("renders/"), "{t}");
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "obj Box pos+=-0.1,0,0", "check": "fast"}),
    );
    assert!(!e && t.contains("\nfast f") && !t.contains("E_BUSY"), "{t}");
}

/// Per-object material override through edit: printed, used by inspect color, renders.
#[test]
fn object_material_override() {
    let d = fixture("override");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "obj Box.2 mesh=box pos=1.2,0,0.25 scale=0.5,0.5,0.5 mat=glass"}),
    );
    assert!(!e && t.starts_with("ok rev 1: +obj Box.2"), "{t}");
    let (t, _) = s.call("scene", json!({"sel": "Box.2"}));
    assert!(
        t.ends_with("\nobj Box.2 mesh=box pos=1.2,0,0.25 scale=0.5,0.5,0.5 mat=glass"),
        "{t}"
    );
    assert!(t.contains("\nmat glass "), "{t}");
    let (t, e) = s.call("edit", json!({"kiln": "obj Box.2 mat=nope"}));
    assert!(e && t.contains("nope"), "{t}");
    let (t, e) = s.call("render", json!({"mode": "fast"}));
    assert!(!e && t.contains("renders/"), "{t}");
}

/// `key` lines: into an existing inline track, into a new `keys` clip, visibility hides the part
/// from the per-frame checks; an unknown statement lists every statement including `key`.
#[test]
fn key_statement() {
    let d = fixture("keys");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "key Box frame=20 rot=0,0,10\nkey Ball frame=0 pos=0.6,0,0.25\nkey Ball frame=47 pos=0.6,0,1 interp=cubic\nkey Ball frame=10 vis=off"}),
    );
    assert!(!e && t.starts_with("ok rev 1"), "{t}");
    let (t, _) = s.call("scene", json!({"sel": "Box,Ball"}));
    assert!(
        t.contains("track spin Box.rot linear 0:0,0,0 20:0,0,10 47:0,0,90"),
        "{t}"
    );
    assert!(t.contains("track keys Ball.pos cubic"), "{t}");
    assert!(t.contains("track keys Ball.vis step 10:0"), "{t}");
    let (t, _) = s.call("inspect", json!({"frames": "0,47", "sel": "Ball"}));
    assert!(t.contains("f47 pos=0.6,0,1"), "{t}");
    let (t, _) = s.call(
        "inspect",
        json!({"what": "bbox", "sel": "Ball", "frame": 20}),
    );
    assert!(t.contains("Ball (hidden)") || !t.contains("bb="), "{t}");
    let (t, e) = s.call("edit", json!({"kiln": "key Box rot=1,2,3"}));
    assert!(e && t.contains("needs frame=N"), "{t}");
    let (t, e) = s.call("edit", json!({"kiln": "keyz Box"}));
    assert!(e && t.contains(" key ") && t.contains(" add "), "{t}");
}

/// `scene sel=<name>` shows every line that is about the object, not only its own.
#[test]
fn scene_sel_shows_the_lines_about_an_object() {
    let d = fixture("about");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let src =
        "mesh sheet plane size=2\nobj Flag mesh=sheet pos=0,0,4\nobj Sea mesh=sheet pos=0,0,-1\n\
        body Box active mass=2\ncloth Flag silk\n\
        particles Rain pos=0,0,5 from=box area=1,1,0.2 rate=20 life=1\n\
        force Rain turbulence strength=0.5\nrule Rain opacity = 1-age\n\
        code Waves verts on=Sea { pos.z += 0.1*sin(pos.x*3) }\n\
        code Row { sphere(Dot, r=0.2, pos=[3, 0, 1]) }";
    let (t, e) = s.call("edit", json!({"kiln": src}));
    assert!(!e, "{t}");
    let mut sel = |n: &str| {
        let (t, e) = s.call("scene", json!({"sel": n}));
        assert!(!e, "{n}: {t}");
        t
    };
    let rain = sel("Rain");
    for want in [
        "particles Rain ",
        "force Rain turbulence",
        "rule Rain opacity",
    ] {
        assert!(rain.contains(want), "{want}: {rain}");
    }
    assert!(!rain.contains("body ") && !rain.contains("code "), "{rain}");
    assert!(sel("Box").contains("\nbody Box active mass=2"));
    assert!(sel("Flag").contains("\ncloth Flag silk"));
    // the block that bends it; a block by name; the block that makes it
    let sea = sel("Sea");
    assert!(
        sea.contains("\nobj Sea ") && sea.contains("\ncode Waves verts on=Sea"),
        "{sea}"
    );
    assert!(!sea.contains("code Row"), "{sea}");
    assert!(sel("Row").contains("sel Row: 1 lines\ncode Row "));
    let dot = sel("Dot");
    assert!(dot.contains("sel Dot: 1 lines\ncode Row "), "{dot}");
    let both = sel("Dot,Box");
    assert!(
        both.contains("code Row ") && both.contains("obj Box "),
        "{both}"
    );
    let (t, e) = s.call("scene", json!({"sel": "Nope"}));
    assert!(!e && t.contains("sel Nope: 0 lines"), "{t}");
}

/// `scene sel=render` (or `type=render,world`) shows the one-per-scene lines.
#[test]
fn scene_sel_singles() {
    let d = fixture("singles");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let (t, e) = s.call("scene", json!({"sel": "render"}));
    assert!(!e && t.contains("render mode=blender res=1280x720"), "{t}");
    assert!(!t.contains("obj Box"), "{t}");
    let (t, e) = s.call("scene", json!({"sel": "type=render,timeline"}));
    assert!(
        !e && t.contains("timeline fps=24") && t.contains("sel type=render,timeline: 2 lines"),
        "{t}"
    );
}

/// Moving a part a clip keys warns that the keys win; moving an unkeyed channel does not.
#[test]
fn keyed_move_warns() {
    let d = fixture("keyed");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let (t, e) = s.call("edit", json!({"kiln": "obj Box rot=0,0,45"}));
    assert!(
        !e && t.contains("! Box: rot keyed by a clip, which overrides this edit"),
        "{t}"
    );
    let (t, e) = s.call("edit", json!({"kiln": "obj Box pos=0.1,0,0.25"}));
    assert!(!e && !t.contains("keyed by a clip"), "{t}");
}

/// A part touching a wall (nothing under it) hangs: no `floats` lint, `hangs on Wall (+y)` in
/// contacts; 5 cm off the wall it floats again.
#[test]
fn wall_hung_part_hangs() {
    let d = fixture("hangs");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "obj Wall mesh=slab pos=0,1,1 scale=4,0.1,2"}),
    );
    assert!(!e && t.starts_with("ok rev 1: +obj Wall"), "{t}");
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "obj Frame mesh=slab pos=0,0.93,1.2 scale=0.6,0.04,0.4"}),
    );
    assert!(
        !e && t.starts_with("ok rev 2: +obj Frame") && !t.contains("floats"),
        "no floats lint: {t}"
    );
    let (t, _) = s.call("inspect", json!({"sel": "Frame", "what": "contacts"}));
    assert!(t.contains("Frame hangs on Wall (+y)"), "{t}");
    let (t, _) = s.call("edit", json!({"kiln": "obj Frame pos+=0,-0.05,0"}));
    assert!(t.contains("! Frame floats 1 above Floor"), "{t}");
}

/// Agent test v3 product: 8 calls of bpy probing for where the sun and key light point. inspect
/// now says it; `hdri=none` clears, `scale=N` is uniform.
#[test]
fn light_aim_hdri_none_uniform_scale() {
    let d = fixture("aim");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "light Key area power=100 pos=0,0,3\nlight Sun sun rot=-45,0,0\nworld hdri=none\nobj Box scale=2"}),
    );
    assert!(!e, "{t}");
    let (t, _) = s.call("inspect", json!({"sel": "Key,Sun", "what": "bbox"}));
    assert!(
        t.contains("Key (light) pos=0,0,3 | aim=0,0,-1 from above -> Box"),
        "{t}"
    );
    assert!(
        t.contains("Sun (light)") && t.contains("from back 45° up"),
        "{t}"
    );
    let (t, _) = s.call("scene", json!({"sel": "world,Box"}));
    assert!(!t.contains("hdri") && t.contains("scale=2,2,2"), "{t}");
    // part slots by index, or `default` for a one-slot part
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "mat red base=1,0,0\nadd part=plane name=P1 mat.0=red at=3,0,0\nadd part=plane name=P2 mat.default=red at=5,0,0"}),
    );
    assert!(!e && t.contains("+obj P1") && t.contains("+obj P2"), "{t}");
}

/// Agent test v4: a black line-art frame and an implausible stroke width are said at the edit,
/// and checks report where the subject sits (offset, fill, cut, camera pitch).
#[test]
fn lineart_width_and_subject_framing() {
    let d = fixture("lineart");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "lineart Ink source=scene thickness=3"}),
    );
    assert!(!e && t.contains("! lineart Ink: radius=3 m draws ~"), "{t}");
    assert!(
        t.contains("floods the frame") && t.contains("radius=0.0"),
        "{t}"
    );
    let (t, _) = s.call("edit", json!({"kiln": "lineart Ink radius=0.003"}));
    assert!(!t.contains("! lineart"), "{t}");
    let (t, _) = s.call(
        "edit",
        json!({"kiln": "cam Cam pos=0,-2,3 rot=50,0,0", "check": "fast"}),
    );
    assert!(t.contains("\nsubject ") && t.contains("pitch=-40°"), "{t}");
    // framing `!` lines: inspect only (no v7 agent acted on them in edit checks)
    assert!(!t.contains("! horizon above the frame"), "{t}");
    let (t, _) = s.call("inspect", json!({"what": "frame"}));
    assert!(t.contains("\nsubject ") && t.contains(" fill="), "{t}");
    assert!(t.contains("! horizon above the frame"), "{t}");
    // where a light lands, and kelvin temperature
    let (t, e) = s.call("edit", json!({"kiln": "light K sun rot=-30,0,0 temp=3200"}));
    assert!(!e, "{t}");
    let (t, _) = s.call("inspect", json!({"sel": "K", "what": "frame"}));
    assert!(t.contains("lands: ") && t.contains("% of view lit"), "{t}");
    let (t, _) = s.call("inspect", json!({"what": "frame"}));
    assert!(t.contains("\nlight K lands: "), "{t}");
    let k = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(k.contains("temp=3200"), "{k}");
    // toon preset: one line makes a ramp fitted to the lights, rim a silhouette band
    let (t, e) = s.call("edit", json!({"kiln": "mat T base=1,0.2,0 toon=3 rim=0.3"}));
    assert!(
        !e && t.contains("ramp toon3") && t.contains("\ntoon toon3: lit "),
        "{t}"
    );
    assert!(!t.contains("! toon"), "{t}");
    let k = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(k.contains("ramp toon3 constant 0:0.3,0.3,0.3 "), "{k}");
    assert!(k.contains("toon=toon3 rim=0.3"), "{k}");
    // a second mat reuses the ramp
    let (t, _) = s.call("edit", json!({"kiln": "mat U toon=3"}));
    assert!(!t.contains("ramp toon3,") && !t.contains("+ramp"), "{t}");
    // and off again
    let (t, e) = s.call("edit", json!({"kiln": "mat U toon=none"}));
    let k = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(!e && k.contains("\nmat U base=0.8,0.8,0.8\n") && k.contains("toon=toon3 rim=0.3"), "{t}\n{k}");
    // depth of field in one line: focus on an object, distance set from the view
    let (t, e) = s.call("edit", json!({"kiln": "cam Cam focus=Box fstop=2"}));
    assert!(!e, "{t}");
    let k = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(
        k.contains("fstop=2 focus=3.3") && k.contains("focus_obj=Box"),
        "{k}"
    );
    s.call("edit", json!({"kiln": "cam Cam focus=2"}));
    let k = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(k.contains("focus=2") && !k.contains("focus_obj"), "{k}");
}

/// Agent test v7: reviews repeated on every check, agents rendered every final with open items,
/// and 35 bpy runs redid what review lines described. An edit check now says each item once,
/// gathers the fixes into one block that applies, and says only the count when nothing changed.
/// v8: motion the stills alias (a cycle repeating between them, a coin's half turns) is a note,
/// not an item: every fix for it changed the brief's motion. The item here is the v8 toon wave,
/// a swing into the figure's own head.
#[test]
fn fix_block_once_and_applies() {
    let d = fixture("fixblock");
    let mut src = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    src += "mesh head sphere r=0.26\nmesh arm cylinder r=0.07 depth=0.55\nobj Fig pos=1,1,0\nobj Head mesh=head parent=Fig pos=0,0,1.62\nobj Pivot parent=Fig pos=0,0.33,1.2 rot=-175,0,0\nobj Arm mesh=arm parent=Pivot pos=0,0,-0.27\nobj Coin mesh=box pos=-2,0,0.5\nclip coin\ntrack coin Coin.rot linear 0:0,0,0 30:0,0,180 60:0,0,360\n";
    std::fs::write(d.join("fixture.kiln"), src).unwrap();
    let mut s = Srv::start(&d, &[]);
    let (t0, e0) = s.call("scene", json!({"open": "fixture.kiln"}));
    assert!(!e0, "{t0}");
    let keys: Vec<String> = (0..60)
        .step_by(10)
        .map(|f| {
            format!(
                "key Pivot frame={f} rot={},0,0",
                if f % 20 == 10 { -125 } else { -175 }
            )
        })
        .collect();
    let (t, e) = s.call(
        "edit",
        json!({"kiln": format!("timeline frames=0..60\n{}", keys.join("\n")), "check": "fast"}),
    );
    eprintln!("FIRST:\n{t}");
    assert!(
        !e && t.contains("! Pivot swings 50° into Head") && !t.contains("⟨fix"),
        "{t}"
    );
    assert!(
        t.contains("note: the stills f0,f30,f60 catch Coin 360°") && !t.contains("! Coin"),
        "{t}"
    );
    let block = t.split("this edit fixes ").nth(1).expect("a fix block");
    let lines: Vec<&str> = block.lines().skip(1).collect();
    assert!(lines.contains(&"amp Pivot x=-1"), "{t}");
    // the same check again: no item repeated, only the count
    let (t2, _) = s.call(
        "edit",
        json!({"kiln": "obj Floor pos=0,0,0", "check": "fast"}),
    );
    eprintln!("AGAIN:\n{t2}");
    assert!(
        !t2.contains("! Pivot") && t2.contains("unchanged, said before"),
        "{t2}"
    );
    // the block applies in one edit and clears its items
    let (t3, e3) = s.call("edit", json!({"kiln": lines.join("\n"), "check": "fast"}));
    eprintln!("FIXED:\n{t3}");
    assert!(!e3 && t3.starts_with("ok rev "), "{t3}");
    assert!(!t3.contains("into Head"), "{t3}");
    // `rm` of a clip takes its tracks (v7 product r1: E_PARSE on a dangling track)
    let (t4, e4) = s.call("edit", json!({"kiln": "rm coin"}));
    assert!(!e4, "{t4}");
}

#[test]
fn look_presets() {
    let d = fixture("look_presets");
    let mut s = Srv::start(&d, &[("KILN_LOOKS", "1")]);
    let (t, e) = s.call("scene", json!({"open": "fixture.kiln"}));
    assert!(
        !e && t.contains("\nlook: realistic preset on new things (default)"),
        "{t}"
    );
    // new things get the realistic steps; the agent's own keys stay
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "light Sun2 sun strength=3\nlight Warm sun temp=3000\nmat Pond base=0.1,0.3,0.4\nmat Stone base=0.5,0.5,0.5\nmat Fern base_tex=\"fern.png\""}),
    );
    assert!(!e, "{t}");
    let k = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(
        k.contains("light Sun2 sun") && k.contains("temp=5000"),
        "{k}"
    );
    assert!(
        k.contains("temp=3000") && !k.contains("temp=3000 temp"),
        "{k}"
    );
    assert!(
        k.contains("ior=1.333") && k.contains("transmission=0.985"),
        "{k}"
    );
    assert!(k.contains("vary=1"), "{k}");
    assert!(k.contains("alpha=mask"), "{k}");
    // the realistic preset on what exists: cool sky fill, f/5.6 sharp on what the camera shows
    let (t, e) = s.call("edit", json!({"kiln": "render look=realistic"}));
    assert!(
        !e && t.contains("\nlook: realistic preset on new things:"),
        "{t}"
    );
    let k = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(
        k.lines()
            .any(|l| l.starts_with("cam Cam") && l.contains("fstop=5.6") && l.contains("sharp=")),
        "{k}"
    );
    assert!(
        k.lines()
            .any(|l| l.starts_with("world color=") && !l.starts_with("world color=0.0508,0.0508")),
        "{k}"
    );
    // switch to toon: stored, applied to what exists, hint in the reply
    let (t, e) = s.call("edit", json!({"kiln": "render look=toon"}));
    assert!(
        !e && t.contains("\nlook: toon preset on new things:"),
        "{t}"
    );
    let k = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(k.contains("extra look \"toon\""), "{k}");
    assert!(
        k.contains("view=Standard") && k.contains("ramp looktoon linear 0:0.44,0.398,0.493"),
        "{k}"
    );
    assert!(
        k.contains("ink=lookink") && k.contains("mat lookink base="),
        "{k}"
    );
    // the floor slab gets no outline; rim stays off until the native renderer draws it
    assert!(
        k.lines()
            .any(|l| l.starts_with("obj Floor") && !l.contains("outline")),
        "{k}"
    );
    assert_eq!(k.contains("rim=0.2"), kiln_mcp::look::rim_native(), "{k}");
    // new mats join the ramp; look=none stops the presets
    let (t, e) = s.call("edit", json!({"kiln": "mat Cloth base=0.9,0.2,0.1"}));
    assert!(!e, "{t}");
    let k = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(
        k.contains("mat Cloth base=0.9,0.2,0.1")
            && k.lines()
                .any(|l| l.starts_with("mat Cloth") && l.contains("toon=looktoon")),
        "{k}"
    );
    let (t, _) = s.call(
        "edit",
        json!({"kiln": "render look=none\nmat Plain base=1,1,1"}),
    );
    assert!(t.contains("look: no preset"), "{t}");
    let k = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(
        k.lines()
            .any(|l| l.starts_with("mat Plain") && !l.contains("toon=")),
        "{k}"
    );
    // off by default in the stub (tests), so other tests see their own lines only
    let mut s2 = Srv::start(&d, &[]);
    let (t, _) = s2.call("scene", json!({"open": "fixture.kiln"}));
    assert!(!t.contains("\nlook: "), "{t}");
}

#[test]
fn open_blend_without_blender() {
    let d = fixture("open_blend");
    std::fs::write(d.join("shot.blend"), b"BLENDER-v300").unwrap();
    let mut s = Srv::start(&d, &[("KILN_MCP_STUB_BLENDER", "0")]);
    let (t, e) = s.call("scene", json!({"open": "shot.blend"}));
    assert!(
        e && t.contains("E_NO_BLENDER") && t.contains("open the .glb"),
        "{t}"
    );
    // an earlier import is opened as is (it may hold edits)
    std::fs::copy(d.join("fixture.kiln"), d.join("shot.kiln")).unwrap();
    let (t, e) = s.call("scene", json!({"open": "shot.blend"}));
    assert!(
        !e && t.contains("(from shot.blend, imported before: rm shot.kiln to import again)"),
        "{t}"
    );
}

#[test]
fn aim_and_check_frame() {
    let d = fixture("aim_check");
    let mut s = Srv::start(&d, &[]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    // aim= points a light at an object: the rot= that does it, no error round trip
    let (t, e) = s.call("edit", json!({"kiln": "light Key aim=Box"}));
    assert!(!e, "{t}");
    let k = std::fs::read_to_string(d.join("fixture.kiln")).unwrap();
    assert!(
        k.lines()
            .any(|l| l.starts_with("light Key") && l.contains("rot=")),
        "{k}"
    );
    let (t, e) = s.call("edit", json!({"kiln": "cam Cam target=Nope"}));
    assert!(
        e && (t.contains("aim=Nope") || t.contains("target=Nope")),
        "{t}"
    );
    // an animated scene is checked mid-timeline; frames= picks the frame
    let (t, e) = s.call(
        "edit",
        json!({"kiln": "obj Box pos=0,0,0.26", "check": "fast"}),
    );
    assert!(!e && t.contains("\nfast f23 "), "{t}");
    let (t, _) = s.call(
        "edit",
        json!({"kiln": "obj Box pos=0,0,0.25", "check": "fast", "frames": "40"}),
    );
    assert!(t.contains("\nfast f40 "), "{t}");
}

/// `engine=cycles` is Blender Cycles whether `KILN_CYCLES` is set or not; the standalone build runs
/// only as `engine=kiln-cycles`, and the job line and file name say which one rendered.
#[test]
fn cycles_engines_are_named() {
    let d = fixture("cycles_engines");
    let exe = std::env::current_exe().unwrap();
    let mut s = Srv::start(&d, &[("KILN_CYCLES", exe.to_str().unwrap())]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let (t, e) = s.call(
        "render",
        json!({"mode": "blender", "engine": "cycles", "wait": true}),
    );
    assert!(!e && t.contains("blender cycles (stub)"), "{t}");
    assert!(!t.contains("standalone"), "{t}");
    let (t, e) = s.call("render", json!({"engine": "kiln-cycles", "wait": true}));
    assert!(
        !e && t.contains("kiln-cycles (standalone Cycles, not Blender)")
            && t.contains("_kiln-cycles_"),
        "{t}"
    );
    assert!(!t.contains("blender cycles"), "{t}");
    let (t, e) = s.call("render", json!({"engine": "kiln-cycles", "mode": "pt"}));
    assert!(e && t.contains("blender-mode engine"), "{t}");
    let (t, e) = s.call("render", json!({"engine": "luxcore"}));
    assert!(e && t.contains("kiln-cycles (standalone Cycles)"), "{t}");
}

/// A long film can be asked how far it is, stopped, and goes on after the frames it had: in the same server, and after
/// a restart, where `scene open` names it. Another scene starts at the first frame.
#[test]
fn a_film_stops_and_goes_on() {
    let d = fixture("film_on");
    let env = [("KILN_MCP_STUB_MS", "40")];
    let film =
        json!({"mode": "pt", "frames": "0..49", "res": "64x36", "spp": 8, "out": "renders/f.mp4"});
    let kept = |t: &str| -> usize {
        let n = t
            .split("; ")
            .find_map(|x| x.split(" of 50 frames are kept").next().filter(|y| *y != x));
        n.unwrap_or_else(|| panic!("{t}")).parse().unwrap()
    };
    std::fs::create_dir_all(d.join("renders")).unwrap();
    std::fs::write(d.join("renders/f.mp4"), "stub video, older").unwrap();
    let old = |d: &Path| std::fs::read_to_string(d.join("renders/f.mp4")).unwrap();
    let mut s = Srv::start(&d, &env);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let (t, e) = s.call("render", film.clone());
    assert!(
        !e && t.contains("\npt, 50 frames, about ") && !t.contains("goes on"),
        "{t}"
    );
    let (t, _) = s.call("wait", json!({"jobs": "1", "timeout": 0}));
    assert!(
        t.contains("job 1 running ") && t.contains("left: pt, "),
        "{t}"
    );
    let (t, _) = s.call("wait", json!({"jobs": "1", "stop": true}));
    assert!(
        t.contains("job 1 failed ") && t.contains("E_STOPPED: stopped; "),
        "{t}"
    );
    let a = kept(&t);
    assert!(a > 0 && a < 50, "{t}");
    assert_eq!(old(&d), "stub video, older");
    // the same server
    let (t, _) = s.call("render", film.clone());
    assert!(
        t.contains(&format!("\ngoes on after {a} of 50 frames")),
        "{t}"
    );
    let (t, _) = s.call("wait", json!({"stop": true}));
    let b = kept(&t);
    assert!(b > a && b < 50, "{t}");
    drop(s);
    // a new one
    let mut s = Srv::start(&d, &env);
    let (t, _) = s.call("scene", json!({"open": "fixture.kiln"}));
    let call = "`render mode=pt frames=0..49 res=64x36 spp=8 out=renders/f.mp4`";
    assert!(
        t.contains(&format!(
            "\n! unfinished film, {b} of 50 frames kept: {call} goes on"
        )),
        "{t}"
    );
    let (t, _) = s.call("render", film.clone());
    assert!(
        t.contains(&format!("\ngoes on after {b} of 50 frames")),
        "{t}"
    );
    let (t, _) = s.call("wait", json!({}));
    assert!(t.contains("job 1 done"), "{t}");
    assert_eq!(old(&d), "stub video\n".repeat(3));
    assert!(!d.join("renders/.f.mp4.parts").exists());
    // the scene changed: nothing of the old pictures is used
    s.call("render", film.clone());
    let (t, _) = s.call("wait", json!({"stop": true}));
    kept(&t);
    s.call("edit", json!({"kiln": "render exposure=1"}));
    let (t, _) = s.call("render", film);
    assert!(
        t.contains("\npt, 50 frames, about") && !t.contains("goes on"),
        "{t}"
    );
    // one that did not begin ends at once
    s.call(
        "render",
        json!({"mode": "pt", "frames": "0..3", "res": "64x36"}),
    );
    let (t, _) = s.call("wait", json!({"jobs": "4", "stop": true, "timeout": 0}));
    assert!(
        t.contains("job 4 failed ") && t.contains("stopped before it began"),
        "{t}"
    );
}

/// A call that waits for a job holds up nothing: the calls after it are answered first, it reports progress when the
/// client asked for it, and it can be taken back.
#[test]
fn a_waiting_call_holds_up_nothing() {
    let d = fixture("wait_async");
    let mut s = Srv::start(&d, &[("KILN_MCP_STUB_MS", "150")]);
    s.call("scene", json!({"open": "fixture.kiln"}));
    let call = |id: u32, tool: &str, a: Value, token: Option<&str>| {
        let mut p = json!({"name": tool, "arguments": a});
        if let Some(t) = token {
            p["_meta"] = json!({"progressToken": t});
        }
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": p}).to_string()
    };
    let film = json!({"mode": "pt", "frames": "0..29", "res": "64x36", "wait": true});
    s.send(&call(100, "render", film, Some("p")));
    s.send(&call(101, "wait", json!({"jobs": "1"}), None));
    s.send(&call(102, "inspect", json!({"what": "bbox"}), None));
    s.send(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":101}}"#);
    s.send(r#"{"jsonrpc":"2.0","id":103,"method":"ping"}"#);
    let (mut ids, mut done) = (vec![], vec![]);
    while !ids.contains(&100) {
        let mut l = String::new();
        s.out.read_line(&mut l).unwrap();
        let v: Value = serde_json::from_str(&l).unwrap();
        if v["method"] == "notifications/progress" {
            let p = &v["params"];
            assert!(p["progressToken"] == "p" && p["total"] == 30, "{l}");
            assert!(p["message"].as_str().unwrap().starts_with("job 1 "), "{l}");
            done.push(p["progress"].as_u64().unwrap());
            continue;
        }
        ids.push(v["id"].as_u64().unwrap());
        if v["id"] == 100 {
            assert!(
                v["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .starts_with("job 1 done"),
                "{l}"
            );
        }
    }
    assert_eq!(ids, [102, 103, 100]);
    assert!(
        !done.is_empty() && done.windows(2).all(|w| w[0] < w[1]),
        "{done:?}"
    );
}

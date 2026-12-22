//! Room-scale building over MCP (P2 room test follow-ups): `add ... on=Obj` drop placement,
//! findings that skip a batch's own assemblies, compact replies for big batches (stub backend),
//! and full scene reloads in the resident native renderer (GPU: `#[ignore]`, run with
//! `--include-ignored` through the GPU lock).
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
    fn start(dir: &Path, stub: bool) -> Srv {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kiln-mcp"));
        c.current_dir(dir)
            .env("KILN_HOME", dir.join(".kiln-home"))
            .env_remove("KILN_ENV_DIRS")
            .env_remove("KILN_MCP_LOCKS")
            .env("KILN_LOOKS", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if stub {
            c.env("KILN_MCP_BACKEND", "stub");
        } else {
            c.env_remove("KILN_MCP_BACKEND");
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

    fn edit(&mut self, kiln: &str) -> String {
        self.ok("edit", json!({ "kiln": kiln }))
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

/// `pos=x,y,z` of `obj <name>` in the scene text.
fn pos(s: &mut Srv, name: &str) -> [f32; 3] {
    let t = s.ok("scene", json!({ "sel": name }));
    let l = t
        .lines()
        .find(|l| l.starts_with(&format!("obj {name} ")))
        .unwrap_or_else(|| panic!("no obj {name}: {t}"));
    let p = l
        .split("pos=")
        .nth(1)
        .expect("pos=")
        .split(' ')
        .next()
        .unwrap();
    let v: Vec<f32> = p.split(',').map(|x| x.parse().unwrap()).collect();
    [v[0], v[1], v[2]]
}

/// on=: on a table top (at=x,y), on the shelf board below at's z, on a part of the same edit;
/// errors name the object and its box.
#[test]
fn add_on_drops_onto_surfaces() {
    let d = dir("native_on");
    let mut s = Srv::start(&d, true);
    s.ok("scene", json!({"open": "room.kiln"}));
    s.edit(
        "add part=table w=1 d=0.6 h=0.75 at=0,0,0 name=T\n\
         add part=mug on=T at=0.2,0.1 name=Mug\n\
         add part=shelf w=0.8 d=0.3 h=1.8 n=5 t=0.018 at=2,0,0 name=S",
    );
    let m = pos(&mut s, "Mug");
    assert!(
        (m[0] - 0.2).abs() < 1e-4 && (m[1] - 0.1).abs() < 1e-4,
        "{m:?}"
    );
    assert!((m[2] - 0.75).abs() < 0.002, "mug on the top: {m:?}");
    // boards: plinth 0.06, step (1.8 - 0.018 - 0.06) / 4, tops +0.018 -> 0.939 below z=1
    s.edit("add part=cube w=0.04 d=0.2 h=0.25 on=S at=2,0,1.0 name=Book");
    let b = pos(&mut s, "Book");
    assert!(
        (b[2] - 0.939).abs() < 0.002,
        "book on the third board: {b:?}"
    );
    // no at=: the centre of the object's box, from the top
    s.edit("add part=cube w=0.1 d=0.1 h=0.1 on=T name=Box");
    let x = pos(&mut s, "Box");
    assert!(x[0].abs() < 1e-3 && (x[2] - 0.75).abs() < 0.002, "{x:?}");
    let (t, e) = s.call("edit", json!({"kiln": "add part=cube on=Nope at=0,0"}));
    assert!(e && t.contains("on=Nope: no such object"), "{t}");
    let (t, e) = s.call("edit", json!({"kiln": "add part=cube on=T at=5,5"}));
    assert!(
        e && t.contains("no surface of T below 5,5,") && t.contains("bb="),
        "{t}"
    );
}

/// A batch's own overlaps (a neck sunk in its base) are no findings; overlaps with objects from
/// earlier edits still are. More than 6 parts: one `top z:` line instead of a bbox each.
#[test]
fn batch_findings_and_compact_reply() {
    let d = dir("native_batch");
    let mut s = Srv::start(&d, true);
    s.ok("scene", json!({"open": "room.kiln"}));
    let t = s.edit(
        "add part=cylinder r=0.1 h=0.3 at=0,0,0 name=Base\n\
         add part=cylinder r=0.02 h=0.4 at=0,0,0.25 name=Neck",
    );
    assert!(!t.contains("sunk") && !t.contains("hits"), "{t}");
    assert!(t.contains("\nBase bb=") && t.contains("\nNeck bb="), "{t}");
    let t = s.edit("add part=cube w=0.1 d=0.1 h=0.1 at=0,0,0.05 name=Probe");
    assert!(
        t.contains("! Probe"),
        "an overlap with an older object: {t}"
    );
    let lines: Vec<String> = (0..8)
        .map(|i| {
            format!(
                "add part=cube w=0.1 d=0.1 h=0.2 at={},2,0 name=B{i}",
                i as f32 * 0.3
            )
        })
        .collect();
    let t = s.edit(&lines.join("\n"));
    assert!(t.contains("\ntop z: B0 0.2, B1 0.2"), "{t}");
    assert!(!t.contains("B0 bb="), "{t}");
}

/// Mean luma of the `inspect what=exposure` frame.
fn luma(s: &mut Srv) -> f32 {
    luma_at(s, 0)
}

fn luma_at(s: &mut Srv, frame: i32) -> f32 {
    let t = s.ok("inspect", json!({"what": "exposure", "frame": frame}));
    let m = t
        .split("luma mean=")
        .nth(1)
        .unwrap_or_else(|| panic!("{t}"));
    m.split(' ').next().unwrap().parse().unwrap()
}

/// Full reloads (material overrides load in full) must reach the frame: kiln-render keeps the
/// first loaded shot active, so the room test's renders stayed on an old revision. Five
/// reloads also cross the session replacement (3 shots per session).
#[test]
#[ignore = "GPU: cargo test -- --include-ignored (through the GPU lock)"]
#[cfg(feature = "render")]
fn full_reloads_reach_the_frame() {
    let d = dir("native_reload");
    let mut s = Srv::start(&d, false);
    s.ok("scene", json!({"open": "room.kiln"}));
    s.edit("cam Camera pos=0,-4,1 rot=90,0,0\nmat Grey base=0.5,0.5,0.5\nmat Black base=0,0,0 rough=1\nmat White base=1,1,1 emit=1,1,1 emit_strength=4");
    s.edit("add part=cube w=8 d=0.1 h=6 at=0,2,-2 name=Back mat=Grey");
    s.edit("add part=cube w=6 d=0.1 h=4 at=0,0,-1 name=Card mat=Grey");
    let mut last = luma(&mut s);
    for (i, m) in ["White", "Black", "White", "Black", "White"]
        .iter()
        .enumerate()
    {
        // obj mat= is an override: a full load every time
        s.edit(&format!("obj Card mat={m}"));
        let l = luma(&mut s);
        if *m == "White" {
            assert!(l > last + 0.05, "reload {i} ({m}): luma {l} after {last}");
        } else {
            assert!(l + 0.05 < last, "reload {i} ({m}): luma {l} after {last}");
        }
        last = l;
    }
}

/// A `code=` particle line, edited in over MCP, runs its plugin and its particles are in the frame.
#[test]
#[ignore = "GPU: cargo test -- --include-ignored (through the GPU lock)"]
#[cfg(all(feature = "render", feature = "plugins"))]
fn particles_from_a_plugin_reach_the_frame() {
    let d = dir("native_particles");
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/examples/logo");
    let to = d.join("plugins/logo");
    std::fs::create_dir_all(&to).unwrap();
    for f in ["kiln-plugin.toml", "logo.wasm"] {
        std::fs::copy(from.join(f), to.join(f)).unwrap();
    }
    let mut s = Srv::start(&d, false);
    s.ok("scene", json!({"open": "title.kiln"}));
    s.edit("timeline fps=24 frames=0..48\nworld color=0,0,0 strength=0\ncam Camera pos=0,-4,0.5 rot=90,0,0\nadd part=cube w=0.1 d=0.1 h=0.1 at=0,0,-9 name=Box");
    let dark = luma_at(&mut s, 24);
    s.edit("particles Title code=logo args={\"text\":\"KILN\",\"count\":3000,\"gather\":0.1,\"size\":0.05,\"glow\":20} gravity=0 lights=0");
    let t = s.ok("scene", json!({}));
    assert!(t.contains("particles Title") && t.contains("code=logo"), "{t}");
    // the word stands from 0.1 s on
    let l = luma_at(&mut s, 24);
    assert!(l > dark + 0.02, "luma {l} with the word, {dark} without");
}

/// `scene open=<file.blend>` with an older .kiln next to it: the reply says the .blend changed.
#[test]
fn blend_newer_than_its_import_warns() {
    let d = dir("native_blend_newer");
    std::fs::write(d.join("set.kiln"), "scene set\n").unwrap();
    std::fs::write(d.join("set.blend"), b"BLENDER-v500").unwrap();
    let f = std::fs::File::options()
        .write(true)
        .open(d.join("set.blend"))
        .unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(600))
        .unwrap();
    let mut s = Srv::start(&d, true);
    let t = s.ok("scene", json!({"open": "set.blend"}));
    assert!(t.contains("imported before"), "{t}");
    assert!(
        t.contains("\n! set.blend is 10 min newer than set.kiln: this is the earlier import"),
        "{t}"
    );
    // not newer: no warning
    let f = std::fs::File::options()
        .write(true)
        .open(d.join("set.blend"))
        .unwrap();
    f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(600))
        .unwrap();
    let t = s.ok("scene", json!({"open": "set.blend"}));
    assert!(!t.contains("newer than"), "{t}");
}

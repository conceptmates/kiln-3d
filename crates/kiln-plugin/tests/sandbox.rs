//! Sandbox bars: no file access without the capability, timeouts stop infinite loops (WASM and
//! Python), memory blowups are capped, edits outside the capability or malformed are rejected,
//! and a Python crash gives a structured error instead of a hung host.
mod common;
use common::*;
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};

const OK_EDIT: &str = r#"{"edits":[{"op":"set","name":"Box","pos":[0,0,5]}]}"#;

fn run1(
    root: &Path,
    args: serde_json::Value,
    sel: Option<&str>,
) -> Result<kiln_plugin::Outcome, Vec<kiln_plugin::PluginError>> {
    let mut h = host(root);
    let mut s = scene();
    h.run(&mut s, root, "p", &args, sel)
}

// ---- WASM -------------------------------------------------------------------------------------

#[test]
fn wasm_infinite_loop_hits_timeout() {
    let d = dir("w-loop");
    plugin(
        &d,
        "p",
        "wasm",
        "p.wat",
        &wat(OK_EDIT, "(loop $l (br $l))", ""),
        &["scene.edit"],
        "[limits]\ntimeout_ms = 100",
    );
    let t0 = Instant::now();
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_TIMEOUT"], "{e:?}");
    assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
}

#[test]
fn wasm_memory_blowup_is_capped() {
    let d = dir("w-mem");
    let grow = "(block $b (loop $l (br_if $b (i32.eq (memory.grow (i32.const 16)) (i32.const -1))) (br $l))) unreachable";
    plugin(
        &d,
        "p",
        "wasm",
        "p.wat",
        &wat(OK_EDIT, grow, ""),
        &["scene.edit"],
        "[limits]\nmemory_mb = 16",
    );
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_MEMORY"], "{e:?}");
    assert!(e[0].msg.contains("16 MB"));
}

#[test]
fn wasm_initial_memory_over_cap_is_rejected() {
    let d = dir("w-mem0");
    let m = wat(OK_EDIT, "", "").replace(
        "(memory (export \"memory\") 4)",
        "(memory (export \"memory\") 1024)",
    );
    plugin(
        &d,
        "p",
        "wasm",
        "p.wat",
        &m,
        &["scene.edit"],
        "[limits]\nmemory_mb = 16",
    );
    assert_eq!(codes(&run1(&d, json!({}), None).unwrap_err()), ["E_MEMORY"]);
}

fn asset_probe(d: &Path, caps: &[&str], extra: &str) -> String {
    std::fs::write(d.join("secret.txt"), "top secret").unwrap();
    let imports = r#"(import "kiln" "read_asset" (func $ra (param i32 i32 i32 i32) (result i64)))"#;
    let m = format!(
        r#"(module
  {imports}
  (memory (export "memory") 4)
  (data (i32.const 1024) "{{\"log\":\"denied\"}}")
  (data (i32.const 1536) "{{\"log\":\"read\"}}")
  (data (i32.const 2048) "secret.txt")
  (func (export "kiln_abi") (result i32) i32.const 1)
  (func (export "kiln_reserve") (param i32) (result i32) i32.const 65536)
  (func (export "kiln_call") (param i32) (result i64)
    (if (result i64) (i64.lt_s (call $ra (i32.const 2048) (i32.const 10) (i32.const 8192) (i32.const 4096)) (i64.const 0))
      (then (i64.or (i64.shl (i64.const 1024) (i64.const 32)) (i64.const 16)))
      (else (i64.or (i64.shl (i64.const 1536) (i64.const 32)) (i64.const 14))))))"#
    );
    plugin(d, "p", "wasm", "p.wat", &m, caps, extra);
    run1(d, json!({}), None).unwrap().log
}

#[test]
fn wasm_cannot_read_files_without_capability() {
    let d = dir("w-fs");
    assert_eq!(asset_probe(&d, &[], ""), "denied");
    let d = dir("w-fs2");
    // Capability but the file is not listed.
    assert_eq!(
        asset_probe(&d, &["assets.read"], "assets = [\"other.txt\"]"),
        "denied"
    );
    let d = dir("w-fs3");
    assert_eq!(
        asset_probe(&d, &["assets.read"], "assets = [\"secret.txt\"]"),
        "read"
    );
}

#[test]
fn wasm_wasi_imports_are_rejected_at_load() {
    let d = dir("w-wasi");
    let imp = r#"(import "wasi_snapshot_preview1" "path_open" (func (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))"#;
    plugin(
        &d,
        "p",
        "wasm",
        "p.wat",
        &wat(OK_EDIT, "", imp),
        &["scene.edit"],
        "",
    );
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_ABI"]);
    assert!(e[0].hint.contains("no WASI"), "{}", e[0]);
}

#[test]
fn wasm_missing_exports_and_trap_are_structured() {
    let d = dir("w-abi");
    let m = wat(OK_EDIT, "", "").replace("(export \"kiln_reserve\")", "");
    plugin(&d, "p", "wasm", "p.wat", &m, &["scene.edit"], "");
    assert!(run1(&d, json!({}), None).unwrap_err()[0]
        .msg
        .contains("kiln_reserve"));
    let d = dir("w-trap");
    plugin(
        &d,
        "p",
        "wasm",
        "p.wat",
        &wat(OK_EDIT, "unreachable", ""),
        &["scene.edit"],
        "",
    );
    assert_eq!(codes(&run1(&d, json!({}), None).unwrap_err()), ["E_TRAP"]);
    let d = dir("w-oob");
    let m = wat(OK_EDIT, "", "").replace(
        "(i64.const 1024) (i64.const 32)",
        "(i64.const 9999999) (i64.const 32)",
    );
    plugin(&d, "p", "wasm", "p.wat", &m, &["scene.edit"], "");
    assert!(run1(&d, json!({}), None).unwrap_err()[0]
        .msg
        .contains("outside memory"));
}

#[test]
fn wasm_edit_outside_capability_is_rejected() {
    // No scene.edit at all.
    let d = dir("w-cap");
    plugin(
        &d,
        "p",
        "wasm",
        "p.wat",
        &wat(OK_EDIT, "", ""),
        &["scene.read"],
        "",
    );
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_CAP"]);
    assert!(e[0].msg.contains("without scene.edit"));
    // scene.edit but no scene.read: only the selection is visible.
    let d = dir("w-cap2");
    plugin(
        &d,
        "p",
        "wasm",
        "p.wat",
        &wat(OK_EDIT, "", ""),
        &["scene.edit"],
        "",
    );
    let e = run1(&d, json!({}), Some("Ball")).unwrap_err();
    assert_eq!(codes(&e), ["E_CAP"]);
    assert!(
        e[0].msg.contains("'Box' is outside the plugin's view"),
        "{}",
        e[0]
    );
    let out = run1(&d, json!({}), Some("Box")).unwrap();
    assert_eq!((out.changes.from, out.changes.to), (0, 1));
    // Render request without render.request.
    let d = dir("w-cap3");
    plugin(
        &d,
        "p",
        "wasm",
        "p.wat",
        &wat(r#"{"render":[{"mode":"fast"}]}"#, "", ""),
        &["scene.edit"],
        "",
    );
    assert!(run1(&d, json!({}), None).unwrap_err()[0]
        .msg
        .contains("render.request"));
}

#[test]
fn wasm_malformed_edits_are_rejected_and_scene_untouched() {
    let bad = [
        (
            r#"{"edits":[{"op":"set","name":"Box","pos":[1,2]}]}"#,
            "E_OUTPUT",
        ),
        (r#"{"edits":[{"op":"fly","name":"Box"}]}"#, "E_OUTPUT"),
        ("{not json", "E_OUTPUT"),
        (
            r#"{"edits":[{"op":"add","name":"Box","from":"Ball"}]}"#,
            "E_EDIT",
        ),
        (
            r#"{"edits":[{"op":"set","name":"Nope","pos":[0,0,0]}]}"#,
            "E_CAP",
        ),
    ];
    for (i, (out, code)) in bad.iter().enumerate() {
        let d = dir(&format!("w-bad{i}"));
        plugin(
            &d,
            "p",
            "wasm",
            "p.wat",
            &wat(out, "", ""),
            &["scene.read", "scene.edit"],
            "",
        );
        let mut h = host(&d);
        let mut s = scene();
        let before = s.clone();
        let e = h.run(&mut s, &d, "p", &json!({}), None).unwrap_err();
        assert_eq!(e[0].code, *code, "{out}: {e:?}");
        assert_eq!(s, before, "scene changed by a rejected edit");
    }
}

#[test]
fn wasm_state_does_not_leak_between_calls() {
    // Each call bumps a global and fails if it was already set: passes only with fresh instances.
    let d = dir("w-fresh");
    let body = "(if (i32.ne (global.get $calls) (i32.const 0)) (then unreachable)) (global.set $calls (i32.const 1))";
    plugin(
        &d,
        "p",
        "wasm",
        "p.wat",
        &wat(OK_EDIT, body, ""),
        &["scene.read", "scene.edit"],
        "",
    );
    let mut h = host(&d);
    let mut s = scene();
    for _ in 0..3 {
        h.propose(&s, &d, "p", &json!({}), None).unwrap();
    }
    assert_eq!(
        h.run(&mut s, &d, "p", &json!({}), None).unwrap().changes.to,
        1
    );
}

// ---- Python -----------------------------------------------------------------------------------

fn py(tag: &str, body: &str, caps: &[&str], extra: &str) -> std::path::PathBuf {
    let d = dir(tag);
    plugin(&d, "p", "python", "p.py", body, caps, extra);
    d
}

#[test]
fn python_infinite_loop_is_killed_and_next_call_recovers() {
    let d = py(
        "p-loop",
        "import os\ndef go(scene, args):\n    if args.get('spin'):\n        while True:\n            pass\n    return []\n",
        &["scene.edit"],
        "[limits]\ntimeout_ms = 300",
    );
    let mut h = host(&d);
    let s = scene();
    // Free-form args: the test op declares no schema, so allow extras via a schema-less op.
    let t0 = Instant::now();
    let e = h
        .propose(&s, &d, "p", &json!({"spin": true}), None)
        .unwrap_err();
    assert_eq!(codes(&e), ["E_TIMEOUT"], "{e:?}");
    assert!(t0.elapsed() < Duration::from_secs(5));
    assert!(h
        .propose(&s, &d, "p", &json!({}), None)
        .unwrap()
        .edits
        .is_empty());
}

#[test]
fn python_crash_is_structured_not_hung() {
    let d = py(
        "p-exit",
        "import os\ndef go(scene, args):\n    os._exit(3)\n",
        &[],
        "",
    );
    let t0 = Instant::now();
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_CRASH"], "{e:?}");
    assert!(e[0].msg.contains("exit 3"), "{}", e[0]);
    assert!(t0.elapsed() < Duration::from_secs(5));

    let d = py(
        "p-raise",
        "def go(scene, args):\n    return 1 / 0\n",
        &[],
        "",
    );
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_PLUGIN"]);
    assert!(e[0].msg.contains("ZeroDivisionError"), "{}", e[0]);
    assert_eq!(e[0].hint, "p.py:2 in go");

    let d = py("p-syntax", "def go(scene, args)\n    return []\n", &[], "");
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_LOAD"]);
    assert!(e[0].hint.starts_with("p.py:1"), "{}", e[0]);

    let d = py(
        "p-sigsegv",
        "import faulthandler\ndef go(scene, args):\n    faulthandler._sigsegv()\n",
        &[],
        // A crash reporter (apport, systemd-coredump) keeps the dying process alive while it writes
        // the core; on a loaded machine that took over the default 2 s and read as E_TIMEOUT.
        "[limits]\ntimeout_ms = 10000",
    );
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_CRASH"], "{e:?}");

    let d = py(
        "p-segv",
        "import signal, os\ndef go(scene, args):\n    os.kill(os.getpid(), signal.SIGSEGV)\n",
        &[],
        "",
    );
    // os.kill is blocked by the guard, so this is a structured E_CAP, not a dead host.
    assert_eq!(codes(&run1(&d, json!({}), None).unwrap_err()), ["E_CAP"]);
}

/// What lies below `subprocess` and `open` on Windows is no way around.
#[cfg(windows)]
#[test]
fn python_has_no_way_around_on_windows() {
    let calls = [
        "import _winapi\ndef go(scene, args):\n    _winapi.CreateProcess(None, 'cmd /c exit', None, None, False, 0, None, None, None)\n",
        "import _winapi\ndef go(scene, args):\n    _winapi.CreateFile('secret.txt', 0x80000000, 3, 0, 3, 0, 0)\n",
        "import winreg\ndef go(scene, args):\n    winreg.OpenKey(winreg.HKEY_CURRENT_USER, 'Environment')\n",
        "import os\ndef go(scene, args):\n    os.startfile('secret.txt')\n",
    ];
    for (i, code) in calls.iter().enumerate() {
        let d = py(&format!("p-win{i}"), code, &[], "");
        std::fs::write(d.join("secret.txt"), "x").unwrap();
        assert_eq!(codes(&run1(&d, json!({}), None).unwrap_err()), ["E_CAP"], "{code}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn python_memory_blowup_is_capped() {
    let d = py(
        "p-mem",
        "def go(scene, args):\n    hog = []\n    while True:\n        hog.append(bytearray(16 << 20))\n",
        &[],
        "[limits]\nmemory_mb = 300\ntimeout_ms = 10000",
    );
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_MEMORY"], "{e:?}");
    assert!(e[0].msg.contains("300 MB"));
}

#[test]
fn python_cannot_read_write_or_connect_without_capability() {
    let d = py(
        "p-fs",
        "def go(scene, args):\n    open('secret.txt').read()\n    return []\n",
        &["scene.edit"],
        "",
    );
    std::fs::write(d.join("secret.txt"), "x").unwrap();
    // cwd is the project dir (`d`), the plugin folder is d/p: secret.txt is a project file.
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_CAP"], "{e:?}");
    assert!(e[0].msg.contains("assets.read"));

    let d = py(
        "p-fs2",
        "def go(scene, args):\n    open('secret.txt').read()\n    return []\n",
        &["assets.read"],
        "assets = [\"secret.txt\"]",
    );
    std::fs::write(d.join("secret.txt"), "x").unwrap();
    assert!(run1(&d, json!({}), None).is_ok());

    let d = py(
        "p-w",
        "def go(scene, args):\n    open('out.txt', 'w').write('x')\n",
        &[],
        "",
    );
    assert!(run1(&d, json!({}), None).unwrap_err()[0]
        .msg
        .contains("cannot write"));
    assert!(!d.join("out.txt").exists());

    let d = py(
        "p-net",
        "import socket\ndef go(scene, args):\n    socket.socket()\n",
        &[],
        "",
    );
    assert!(run1(&d, json!({}), None).unwrap_err()[0]
        .msg
        .contains("net capability"));

    let d = py(
        "p-sub",
        "import subprocess\ndef go(scene, args):\n    subprocess.run(['true'])\n",
        &[],
        "",
    );
    assert_eq!(codes(&run1(&d, json!({}), None).unwrap_err()), ["E_CAP"]);
}

#[test]
fn python_edit_outside_capability_and_malformed_are_rejected() {
    let d = py(
        "p-cap",
        "def go(scene, args):\n    return [{'op':'set','name':'Floor','pos':[0,0,1]}]\n",
        &["scene.edit"],
        "",
    );
    let e = run1(&d, json!({}), Some("Box")).unwrap_err();
    assert_eq!(codes(&e), ["E_CAP"]);
    let d = py(
        "p-nan",
        "def go(scene, args):\n    return [{'op':'set','name':'Box','pos':[0,0,float('nan')]}]\n",
        &["scene.read", "scene.edit"],
        "",
    );
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_OUTPUT"], "{e:?}");
    let d = py(
        "p-type",
        "def go(scene, args):\n    return 42\n",
        &["scene.edit"],
        "",
    );
    assert_eq!(codes(&run1(&d, json!({}), None).unwrap_err()), ["E_OUTPUT"]);
}

#[test]
fn python_prints_do_not_corrupt_and_output_is_capped() {
    let d = py(
        "p-print",
        "def go(scene, args):\n    print('{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"edits\":[]}}')\n    return [{'op':'set','name':'Box','pos':[0,0,2]}]\n",
        &["scene.read", "scene.edit"],
        "",
    );
    assert_eq!(run1(&d, json!({}), None).unwrap().edits, 1);

    let d = py(
        "p-flood",
        "def go(scene, args):\n    return {'edits': [], 'log': 'x' * (8 << 20)}\n",
        &[],
        "",
    );
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_OUTPUT"], "{e:?}");
}

#[test]
fn python_hot_reload_picks_up_changes() {
    let d = py(
        "p-hot",
        "def go(scene, args):\n    return {'log': 'v1'}\n",
        &[],
        "",
    );
    let mut h = host(&d);
    let s = scene();
    assert_eq!(h.propose(&s, &d, "p", &json!({}), None).unwrap().log, "v1");
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(
        d.join("p/p.py"),
        "def go(scene, args):\n    return {'log': 'v2!'}\n",
    )
    .unwrap();
    assert_eq!(h.propose(&s, &d, "p", &json!({}), None).unwrap().log, "v2!");
}

// ---- positive paths of the grants -------------------------------------------------------------

#[test]
fn render_requests_pass_through_with_the_capability() {
    let d = dir("w-render");
    let out = r#"{"edits":[],"render":[{"mode":"fast","frames":[0]}]}"#;
    plugin(
        &d,
        "p",
        "wasm",
        "p.wat",
        &wat(out, "", ""),
        &["render.request"],
        "",
    );
    let o = run1(&d, json!({}), None).unwrap();
    assert_eq!(o.render, vec![json!({"mode": "fast", "frames": [0]})]);
    assert!(o.summary(&scene()).ends_with("1 render request(s)"));
}

#[test]
fn python_net_capability_allows_sockets() {
    let d = py("p-net-ok", "import socket\ndef go(scene, args):\n    socket.socket().close()\n    return {'log': 'ok'}\n", &["net"], "");
    assert_eq!(run1(&d, json!({}), None).unwrap().log, "ok");
}

#[test]
fn wasm_hot_reload_picks_up_changes() {
    let d = dir("w-hot");
    plugin(
        &d,
        "p",
        "wasm",
        "p.wat",
        &wat(r#"{"log":"v1"}"#, "", ""),
        &[],
        "",
    );
    let mut h = host(&d);
    let s = scene();
    assert_eq!(h.propose(&s, &d, "p", &json!({}), None).unwrap().log, "v1");
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(d.join("p/p.wat"), wat(r#"{"log":"v2!"}"#, "", "")).unwrap();
    assert_eq!(h.propose(&s, &d, "p", &json!({}), None).unwrap().log, "v2!");
}

#[test]
fn wasm_looping_start_function_cannot_hang_load() {
    let d = dir("w-start");
    let m = wat(OK_EDIT, "", "").replace(
        "(global $calls",
        "(func $spin (loop $l (br $l))) (start $spin) (global $calls",
    );
    plugin(&d, "p", "wasm", "p.wat", &m, &["scene.edit"], "");
    let t0 = Instant::now();
    let e = run1(&d, json!({}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_TIMEOUT"], "{e:?}");
    assert!(t0.elapsed() < Duration::from_secs(5));
}

/// The host can live behind a Mutex in a multi-threaded server (kiln-mcp).
#[test]
fn host_is_send() {
    fn send<T: Send>() {}
    send::<kiln_plugin::Host>();
}

// ---- assets.write -----------------------------------------------------------------------------

const WRITER: &str = "import kiln_plugin\ndef go(scene, args):\n    e = kiln_plugin.Edits(scene)\n    for p in args['paths']:\n        e.write(p, b'\\x00\\xffhi' * args['n'])\n    if args['bad']:\n        e.edits.append({'op': 'set', 'name': 'Nope', 'pos': [0, 0, 1]})\n    return e\n";
const WRITER_ARGS: &str = "args = '{\"type\":\"object\",\"properties\":{\"paths\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"n\":{\"type\":\"integer\",\"default\":1},\"bad\":{\"type\":\"boolean\",\"default\":false}}}'";

fn writer(tag: &str, caps: &[&str]) -> std::path::PathBuf {
    let d = py(tag, WRITER, caps, "");
    let m = d.join("p/kiln-plugin.toml");
    let t = std::fs::read_to_string(&m).unwrap();
    let t: Vec<&str> = t.lines().filter(|l| !l.starts_with("args")).collect();
    std::fs::write(&m, t.join("\n") + "\n" + WRITER_ARGS + "\n").unwrap();
    d
}

#[test]
fn assets_write_makes_new_files_only_under_the_scene_folder() {
    let caps = ["scene.read", "scene.edit", "assets.write"];
    let d = writer("p-aw", &caps);
    run1(&d, json!({"paths": ["tex/new/a.png", "b.csv"]}), None).unwrap();
    assert_eq!(
        std::fs::read(d.join("tex/new/a.png")).unwrap(),
        b"\x00\xffhi"
    );
    assert!(d.join("b.csv").is_file());
    // never over an existing file, and nothing of a failed call stays (all or nothing)
    let e = run1(&d, json!({"paths": ["other/c.png", "b.csv"], "n": 2}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_CAP"], "{e:?}");
    assert!(e[0].msg.contains("already exists"), "{e:?}");
    assert!(!d.join("other").exists());
    assert_eq!(std::fs::read(d.join("b.csv")).unwrap(), b"\x00\xffhi");
    // rejected edits write nothing
    run1(&d, json!({"paths": ["d.png"], "bad": true}), None).unwrap_err();
    assert!(!d.join("d.png").exists());
    for p in [
        "../out.png",
        "/tmp/kiln-out.png",
        ".git/a.txt",
        "plugins/q/a.json",
        "run.py",
        "x.kiln",
    ] {
        let e = run1(&d, json!({"paths": [p]}), None).unwrap_err();
        assert_eq!(codes(&e), ["E_CAP"], "{p}: {e:?}");
    }
    assert!(!d.parent().unwrap().join("out.png").exists());
    // 5 M x 4 bytes: over the per-call cap
    let e = run1(&d, json!({"paths": ["big.bin"], "n": 5_000_000}), None).unwrap_err();
    assert!(!e.is_empty() && !d.join("big.bin").exists(), "{e:?}");
}

#[cfg(unix)]
#[test]
fn assets_write_does_not_follow_symlinks() {
    let d = writer("p-aw-ln", &["scene.edit", "assets.write"]);
    let out = d.join("../p-aw-outside");
    std::fs::create_dir_all(&out).unwrap();
    let _ = std::fs::remove_file(d.join("ln"));
    std::os::unix::fs::symlink(&out, d.join("ln")).unwrap();
    let e = run1(&d, json!({"paths": ["ln/a.png"]}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_CAP"], "{e:?}");
    assert!(!out.join("a.png").exists());
}

#[test]
fn files_without_assets_write_are_rejected() {
    let d = writer("p-aw-no", &["scene.edit"]);
    let e = run1(&d, json!({"paths": ["a.png"]}), None).unwrap_err();
    assert_eq!(codes(&e), ["E_CAP"], "{e:?}");
    assert!(e[0].msg.contains("without assets.write") && !d.join("a.png").exists());
}

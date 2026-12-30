//! End-to-end tests of the `kiln` binary.
use std::path::{Path, PathBuf};
use std::process::Command;

const DEMO: &str = "kiln 1
scene demo
timeline fps=24 frames=0..47
render mode=fast res=1280x720
world color=0.05,0.05,0.06 strength=1
mat red base=0.8,0.1,0.1 rough=0.4
mesh box cube size=1 mat=red
obj Pivot pos=0,0,1
obj Box mesh=box parent=Pivot tags=hero
cam Cam lens=35 pos=0,-6,1.5 rot=80,0,0
light Sun sun strength=3 rot=-50,0,30
clip spin
track spin Pivot.rot linear 0:0,0,0 47:0,0,360
";

fn dir(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn kiln(args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_kiln"))
        .args(args)
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into(),
        String::from_utf8_lossy(&o.stderr).into(),
    )
}

fn p(x: &Path) -> &str {
    x.to_str().unwrap()
}

#[test]
fn check_reports_file_line_col_and_hint() {
    let d = dir("cli_check");
    let f = d.join("bad.kiln");
    std::fs::write(&f, "kiln 1\nobj A pos=1,2\nobj B parent=Nope roughnes=1\n").unwrap();
    let (code, out, _) = kiln(&["check", p(&f)]);
    assert_eq!(code, 1);
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines.len() >= 2, "{out}");
    for l in &lines {
        assert!(l.starts_with(&format!("{}:", f.display())), "{l}");
        assert!(l.ends_with(')'), "missing hint: {l}");
    }
    assert!(lines[0].contains(":2:"), "{out}");
    let ok = d.join("ok.kiln");
    std::fs::write(&ok, DEMO).unwrap();
    let (code, out, _) = kiln(&["check", p(&ok)]);
    assert_eq!((code, out.starts_with("ok: 4 obj")), (0, true), "{out}");
}

#[test]
fn a_mistyped_file_name_draws_nothing() {
    let d = dir("mistyped");
    std::fs::write(d.join("film.kiln"), "kiln 1\nscene a\n").unwrap();
    let wrong = d.join("flim.kiln");
    for what in ["render", "inspect"] {
        let (code, _, err) = kiln(&[what, p(&wrong)]);
        assert!(code > 0 && err.contains("there is no such file; here: film.kiln"), "{what}: {code} {err}");
    }
    let left: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["film.kiln"], "nothing new beside it");
}

#[test]
fn print_info_sel_and_usage() {
    let d = dir("cli_print");
    let f = d.join("demo.kiln");
    std::fs::write(&f, DEMO).unwrap();
    let (code, out, _) = kiln(&["print", p(&f)]);
    assert_eq!(code, 0);
    assert_eq!(out, DEMO, "demo is canonical");
    let (_, info, _) = kiln(&["info", p(&f)]);
    assert!(info.contains("frames 0..47 (48 @ 24 fps)"), "{info}");
    let (code, sel, _) = kiln(&["sel", p(&f), "tag=hero, type=cam"]);
    assert_eq!((code, sel.trim()), (0, "2 match: obj Box, obj Cam"));
    assert_eq!(kiln(&["frobnicate"]).0, 2);
    assert_eq!(kiln(&[]).0, 2);
}

#[test]
fn export_then_import_roundtrips() {
    let d = dir("cli_export");
    let f = d.join("demo.kiln");
    std::fs::write(&f, DEMO).unwrap();
    let glb = d.join("scene.glb");
    let (code, out, err) = kiln(&["export", p(&f), "-o", p(&glb)]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(d.join("extras.json").exists());
    let back = d.join("back.kiln");
    let (code, out, err) = kiln(&[
        "import",
        p(&glb),
        "--extras",
        p(&d.join("extras.json")),
        "-o",
        p(&back),
    ]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("4 obj"), "{out}");
    let text = std::fs::read_to_string(&back).unwrap();
    assert!(text.contains("mesh box cube size=1 mat=red"), "{text}");
    assert!(
        text.contains("clip spin from \"scene.glb#anim:spin\""),
        "{text}"
    );
    let (code, out, _) = kiln(&["check", p(&back), "--deep"]);
    assert_eq!(code, 0, "{out}");
}

// ---- the subcommands of the single binary (one smoke test or more each) ----

fn kiln_env(args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kiln"));
    c.args(args)
        .env_remove("KILN_MCP_LOCKS")
        .env_remove("KILN_MCP_BACKEND");
    for (k, v) in env {
        c.env(k, v);
    }
    let o = c.output().unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into(),
        String::from_utf8_lossy(&o.stderr).into(),
    )
}

const STUB: &[(&str, &str)] = &[("KILN_MCP_BACKEND", "stub")];

/// The GPU (or the whole renderer) is missing here: skip a real-render test.
#[cfg(any(feature = "render", feature = "viewer"))]
fn no_gpu(out: &str) -> bool {
    let skip = out.contains("E_NO_GPU") || out.contains("E_NO_RENDER");
    if skip {
        kiln_skip::skip(format!("no GPU: {out}"));
    }
    skip
}

fn demo(name: &str) -> (PathBuf, PathBuf) {
    let d = dir(name);
    let f = d.join("demo.kiln");
    std::fs::write(&f, DEMO).unwrap();
    (d, f)
}

#[test]
fn version_and_help_list_every_command() {
    let (code, out, _) = kiln(&["--version"]);
    assert_eq!(code, 0);
    assert!(
        out.starts_with(&format!("kiln {} (features: ", env!("CARGO_PKG_VERSION"))),
        "{out}"
    );
    #[cfg(all(
        feature = "render",
        feature = "oidn",
        feature = "bridge",
        feature = "viewer",
        feature = "plugins"
    ))]
    assert!(out.contains("render oidn bridge viewer plugins"), "{out}");
    let (code, out, _) = kiln(&["--help"]);
    assert_eq!(code, 0);
    for c in [
        "import", "check", "print", "info", "export", "sel", "render", "view", "parts", "plugin",
        "blender", "mcp", "doctor", "guide", "edit", "inspect",
    ] {
        assert!(out.contains(&format!("kiln {c}")), "{c} missing: {out}");
    }
}

/// `kiln guide` alone teaches an agent with a shell: the commands on the card run, a word is explained, a wrong one is said.
#[test]
fn guide_prints_the_card_and_its_commands_run() {
    let (code, card, _) = kiln(&["guide"]);
    assert_eq!(code, 0);
    let d = dir("cli_guide");
    let _ = std::fs::remove_file(d.join("a.kiln"));
    // the words of a command on the card, and what the reader fills in there
    for (says, a) in [
        (
            "kiln edit a.kiln '<lines>'",
            &[
                "edit",
                "a.kiln",
                "add part=mug name=Hero; light Key aim=Hero",
            ][..],
        ),
        (
            "kiln inspect a.kiln what=<..>",
            &["inspect", "a.kiln", "what=frame,contacts", "sel=Hero"],
        ),
        (
            "kiln render a.kiln --frames 1 -o a.png",
            &["render", "a.kiln", "--frames", "1", "-o", "a.png"],
        ),
    ] {
        assert!(card.contains(says), "{says}: {card}");
        let o = Command::new(env!("CARGO_BIN_EXE_kiln"))
            .args(a)
            .envs(STUB.iter().copied())
            .current_dir(&d)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{says}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    assert!(d.join("a.png").is_file());
    let (_, seq, err) = kiln(&["seq", "help"]);
    assert!((seq + &err).contains("kiln seq render <file.kiln"));
    let (code, t, _) = kiln(&["guide", "slow", "motion"]);
    assert!(code == 0 && t.starts_with("time: "), "{t}");
    let (code, _, err) = kiln(&["guide", "blob"]);
    assert!(code == 2 && err.contains("nothing about 'blob'"), "{err}");
}

#[test]
fn doctor_text_and_json() {
    let home = dir("cli_doctor_home");
    let h = home.to_str().unwrap();
    let (code, out, err) = kiln_env(&["doctor"], &[("KILN_HOME", h)]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 10, "{out}{err}");
    let names = [
        "kiln", "gpu", "oidn", "blender", "cycles", "ffmpeg", "python", "ref", "home", "display",
    ];
    for (l, n) in lines.iter().zip(names) {
        let mut w = l.split_whitespace();
        let st = w.next().unwrap();
        assert!(["ok", "warn", "fail"].contains(&st), "{l}");
        assert_eq!(w.next(), Some(n), "{l}");
        assert_eq!(
            st != "ok",
            l.contains("; fix: "),
            "a fix with every warn/fail: {l}"
        );
    }
    assert!(
        out.contains(&format!("ok   home     {h} writable (KILN_HOME)")),
        "{out}"
    );
    assert_eq!(
        code == 0,
        !out.lines().any(|l| l.starts_with("fail")),
        "{out}"
    );
    let (jcode, j, _) = kiln_env(&["doctor", "--json"], &[("KILN_HOME", h)]);
    let v: serde_json::Value = serde_json::from_str(&j).expect("doctor --json is JSON");
    let checks = v["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 10);
    assert_eq!(checks[1]["name"], "gpu");
    assert_eq!(v["ok"].as_bool().unwrap(), jcode == 0);
    assert_eq!(kiln(&["doctor", "--bogus"]).0, 2);
}

#[test]
fn render_writes_png_and_mp4_stub() {
    let (d, f) = demo("cli_render_stub");
    // of an earlier run
    for old in ["renders", ".kiln"] {
        let _ = std::fs::remove_dir_all(d.join(old));
    }
    let png = d.join("out/x.png");
    std::fs::create_dir_all(d.join("out")).unwrap();
    let (code, out, err) = kiln_env(&["render", p(&f), "--mode", "fast", "-o", p(&png)], STUB);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.starts_with("done fast"), "{out}");
    // a CLI final in fast mode is the fast final (32 samples), not the 1-sample preview
    assert!(out.contains(" 32spp "), "{out}");
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
    let (code, out, err) = kiln_env(
        &[
            "render",
            p(&f),
            "--mode",
            "fast",
            "--spp",
            "8",
            "-o",
            p(&png),
        ],
        STUB,
    );
    assert!(code == 0 && out.contains(" 8spp "), "{out}{err}");
    // several frames: an MP4 through a waited job
    let mp4 = d.join("v.mp4");
    let (code, out, err) = kiln_env(
        &[
            "render",
            p(&f),
            "--mode",
            "pt",
            "--frames",
            "0..3",
            "-o",
            p(&mp4),
        ],
        STUB,
    );
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains(" done ") && mp4.is_file(), "{out}");
    // default output: renders/ next to the scene
    let (code, out, _) = kiln_env(&["render", p(&f), "--mode", "fast"], STUB);
    assert!(code == 0 && out.contains("renders/r0_fast_f0.png"), "{out}");
    assert!(d.join("renders/r0_fast_f0.png").is_file());
    // the same state again: the same name; a changed file: another one
    let again = |want: &str| {
        let (_, out, _) = kiln_env(&["render", p(&f), "--mode", "fast"], STUB);
        assert!(out.contains(want), "{out}");
    };
    again("renders/r0_fast_f0.png");
    let t = std::fs::read_to_string(&f).unwrap();
    std::fs::write(&f, t.clone() + "obj Later\n").unwrap();
    again("renders/r1_fast_f0.png");
    std::fs::write(&f, t).unwrap();
    assert_eq!(kiln_env(&["render", p(&f), "--bogus", "1"], STUB).0, 2);
    assert_eq!(kiln_env(&["render", "/nonexistent/x.kiln"], STUB).0, 2);
    assert_eq!(kiln(&["render", "--help"]).0, 0);
}

/// A render ends its program; this is two of them and an answer.
#[cfg(feature = "render")]
#[test]
fn warm_makes_a_scene_ready_in_both_modes() {
    let (d, f) = demo("cli_warm");
    let tmp = d.join("tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (code, out, err) = kiln_env(&["warm", p(&f)], &[STUB[0], ("TMPDIR", p(&tmp)), ("TMP", p(&tmp))]);
    assert_eq!(code, 0, "{out}{err}");
    let said = |w: &str| out.lines().any(|l| l.contains(w));
    assert!(said("done fast stub") && said("s pt stub") && said(&format!("ready for {} in ", p(&f))), "{out}{err}");
    let left: Vec<_> = std::fs::read_dir(&tmp).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "png")).collect();
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(kiln_env(&["warm", "/nonexistent/x.kiln"], STUB).0, 2);
}

#[cfg(feature = "render")]
#[test]
fn render_fast_on_the_gpu() {
    let (d, f) = demo("cli_render_gpu");
    let png = d.join("gpu.png");
    let (code, out, err) = kiln(&["render", p(&f), "--mode", "fast", "-o", p(&png)]);
    if no_gpu(&format!("{out}{err}")) {
        return;
    }
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.starts_with("done fast jolteon-"), "{out}");
    assert!(std::fs::metadata(&png).unwrap().len() > 1000);
}

#[cfg(feature = "viewer")]
#[test]
fn view_help_and_headless_still() {
    let (code, out, _) = kiln(&["view", "--help"]);
    assert!(code == 0 && out.contains("--once"), "{out}");
    assert_eq!(kiln(&["view", "--bogus"]).0, 2);
    let (d, f) = demo("cli_view");
    let png = d.join("v.png");
    let (code, out, err) = kiln(&[
        "view",
        p(&f),
        "--once",
        "--out",
        p(&png),
        "--res",
        "320x180",
    ]);
    if no_gpu(&format!("{out}{err}")) || err.contains("no usable Vulkan") {
        return;
    }
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
}

#[test]
fn parts_list_describe_add() {
    let (code, out, _) = kiln(&["parts", "list"]);
    assert!(
        code == 0 && out.contains("table") && out.contains("bottle"),
        "{out}"
    );
    let (code, out, _) = kiln(&["parts", "describe", "mug"]);
    assert!(code == 0 && out.contains("\"name\":\"mug\""), "{out}");
    let (_, f) = demo("cli_parts");
    let (code, out, err) = kiln(&[
        "parts",
        "add",
        p(&f),
        "mug",
        "--name",
        "Mug",
        "--at",
        "2,0,0",
    ]);
    assert_eq!(code, 0, "{out}{err}");
    let text = std::fs::read_to_string(&f).unwrap();
    assert!(text.contains("obj Mug "), "{text}");
    assert_eq!(kiln(&["check", p(&f)]).0, 0);
    assert_eq!(kiln(&["parts", "nope"]).0, 2);
}

#[cfg(feature = "plugins")]
#[test]
fn plugin_list_and_dry_run() {
    let (d, f) = demo("cli_plugin");
    let ex = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/examples");
    let pl = d.join("plugins");
    std::fs::create_dir_all(&pl).unwrap();
    std::fs::copy(ex.join("align_to_floor.py"), pl.join("align_to_floor.py")).unwrap();
    let (code, out, err) = kiln_env(
        &["plugin", "list", "--project", p(&d)],
        &[("KILN_HOME", p(&dir("cli_plugin_home")))],
    );
    assert!(code == 0 && out.contains("align_to_floor"), "{out}{err}");
    let before = std::fs::read_to_string(&f).unwrap();
    let (code, out, err) = kiln_env(
        &[
            "plugin",
            "run",
            "align_to_floor",
            p(&f),
            "--sel",
            "Box",
            "--dry-run",
            "--project",
            p(&d),
        ],
        &[("KILN_HOME", p(&dir("cli_plugin_home")))],
    );
    assert!(code == 0 && out.starts_with("dry-run: "), "{out}{err}");
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        before,
        "--dry-run writes nothing"
    );
    assert_eq!(kiln(&["plugin", "nope"]).0, 2);
}

#[cfg(feature = "bridge")]
#[test]
fn blender_check_and_usage_json() {
    let (_, f) = demo("cli_blender");
    let (code, out, _) = kiln(&["blender", "check", p(&f)]);
    let v: serde_json::Value = serde_json::from_str(&out).expect("JSON");
    assert_eq!((code, v["scene"].as_str()), (0, Some("demo")), "{out}");
    let (code, out, _) = kiln(&["blender"]);
    let v: serde_json::Value = serde_json::from_str(&out).expect("JSON");
    assert_eq!((code, v["error"]["kind"].as_str()), (1, Some("usage")));
}

#[test]
fn mcp_serves_stdio() {
    use std::io::{BufRead, BufReader, Write};
    let (d, _) = demo("cli_mcp");
    let mut c = Command::new(env!("CARGO_BIN_EXE_kiln"))
        .args(["mcp", "--project", "demo.kiln"])
        .current_dir(&d)
        .env("KILN_MCP_BACKEND", "stub")
        .env("KILN_HOME", dir("cli_mcp_home"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut w = c.stdin.take().unwrap();
    let mut r = BufReader::new(c.stdout.take().unwrap());
    writeln!(w, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-06-18","capabilities":{{}},"clientInfo":{{"name":"t","version":"0"}}}}}}"#).unwrap();
    writeln!(w, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list"}}"#).unwrap();
    writeln!(w, r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"scene","arguments":{{}}}}}}"#).unwrap();
    let mut lines = vec![];
    for _ in 0..3 {
        let mut l = String::new();
        r.read_line(&mut l).unwrap();
        lines.push(l);
    }
    drop(w);
    assert!(c.wait().unwrap().success());
    assert!(lines[0].contains("\"serverInfo\""), "{}", lines[0]);
    for t in ["scene", "edit", "inspect", "render", "wait", "run"] {
        assert!(
            lines[1].contains(&format!("\"name\":\"{t}\"")),
            "{t}: {}",
            lines[1]
        );
    }
    assert!(
        lines[2].contains("@rev 0 demo.kiln"),
        "--project opened it: {}",
        lines[2]
    );
    assert_eq!(kiln(&["mcp", "--bogus"]).0, 2);
}

#[cfg(not(feature = "viewer"))]
#[test]
fn view_without_feature() {
    let (code, _, err) = kiln(&["view", "x.kiln"]);
    assert!(code == 2 && err.starts_with("E_FEATURE: "), "{err}");
}

#[cfg(not(feature = "plugins"))]
#[test]
fn plugin_without_feature() {
    let (code, _, err) = kiln(&["plugin", "list"]);
    assert!(code == 2 && err.contains("--features plugins"), "{err}");
}

#[cfg(not(feature = "bridge"))]
#[test]
fn blender_without_feature() {
    let (code, _, err) = kiln(&["blender", "check", "x.kiln"]);
    assert!(code == 2 && err.contains("--features bridge"), "{err}");
}

/// The quick starts of the front page and of docs/START.md (stub render): the scene, parts on it, what stands on the table.
#[test]
fn readme_quickstart_runs() {
    quickstart_runs("README.md", &["Mug"]);
    quickstart_runs("docs/START.md", &["Bottle", "Mug"]);
}

/// The scene block of a page, its `kiln parts add` lines, check and render; `on_table` stand on the table.
fn quickstart_runs(page: &str, on_table: &[&str]) {
    let readme = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(page),
    )
    .unwrap();
    let start = readme
        .find("cat > demo.kiln <<'EOF'\n")
        .expect("scene block")
        + 24;
    let len = readme[start..].find("\nEOF\n").unwrap() + 1;
    let d = dir(&format!("cli_{}", page.replace(['/', '.'], "_")));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("demo.kiln");
    std::fs::write(&f, &readme[start..start + len]).unwrap();
    for cmd in readme
        .lines()
        .filter(|l| l.starts_with("kiln parts add demo.kiln"))
    {
        let words: Vec<&str> = cmd.split('#').next().unwrap().split_whitespace().collect();
        let mut args: Vec<&str> = words[1..].to_vec();
        args[2] = p(&f);
        let (code, out, err) = kiln(&args);
        assert_eq!(code, 0, "{cmd}: {out}{err}");
    }
    let (code, out, _) = kiln(&["check", p(&f)]);
    assert_eq!(code, 0, "{out}");
    let (code, out, err) = kiln_env(
        &[
            "render",
            p(&f),
            "--mode",
            "fast",
            "-o",
            p(&d.join("demo.png")),
        ],
        STUB,
    );
    assert_eq!(code, 0, "{out}{err}");
    // the page puts these on the table, and the table on the floor
    let s = kiln_lang::parse(&std::fs::read_to_string(&f).unwrap()).unwrap();
    let g = kiln_oracle::Geo::build(
        &s,
        &kiln_oracle::Anim::default(),
        &mut kiln_oracle::MeshCache::new(&d),
        0,
    );
    let idx = |n: &str| g.insts.iter().position(|i| i.name == n).unwrap();
    for x in on_table {
        assert_eq!(
            kiln_oracle::support(&g, idx(x)),
            kiln_oracle::Support::On(vec![idx("Table")]),
            "{page}: {x}"
        );
    }
    assert_eq!(
        kiln_oracle::support(&g, idx("Table")),
        kiln_oracle::Support::On(vec![idx("Floor")])
    );
}

/// A file that also holds a video edit (strip/sound lines): the scene tools read its scene and
/// writers keep the edit.
#[test]
fn scene_tools_accept_and_keep_a_video_edit() {
    let d = dir("with-edit");
    let f = d.join("e.kiln");
    let src = format!("{DEMO}strip shot scene=demo cam=Cam frames=0..47\n");
    std::fs::write(&f, &src).unwrap();
    let (c, out, err) = kiln(&["check", p(&f)]);
    assert_eq!(c, 0, "{out}{err}");
    let (c, out, _) = kiln(&["print", p(&f), "--all"]);
    assert_eq!(c, 0);
    assert!(
        out.contains("obj Box") && out.contains("strip shot scene=demo cam=Cam frames=0..47"),
        "{out}"
    );
    let (c, out, err) = kiln(&["parts", "add", p(&f), "plane", "--name", "Back"]);
    assert_eq!(c, 0, "{out}{err}");
    let after = std::fs::read_to_string(&f).unwrap();
    assert!(
        after.contains("Back") && after.contains("strip shot scene=demo"),
        "{after}"
    );
    // only an edit: the scene tools say where it renders
    let g = d.join("only.kiln");
    std::fs::write(&g, "kiln 1\nstrip a color=#000000 frames=1..10\n").unwrap();
    let (c, out, _) = kiln(&["check", p(&g)]);
    assert_eq!(c, 1);
    assert!(
        out.contains("only a video edit") && out.contains("kiln seq"),
        "{out}"
    );
}

const DROP: &str = "kiln 1
scene drop
timeline fps=24 frames=0..47
mesh cube cube size=0.4
mesh floor plane size=10
obj Floor mesh=floor
obj Box mesh=cube pos=0,0,1
body Floor passive
body Box active
";

#[test]
fn sim_bakes_reports_and_reuses() {
    let d = dir("cli_sim");
    let _ = std::fs::remove_dir_all(d.join(".kiln-cache"));
    let f = d.join("drop.kiln");
    std::fs::write(&f, DROP).unwrap();
    let (code, out, err) = kiln(&["sim", p(&f)]);
    assert_eq!(code, 0, "{err}");
    let first = out.lines().next().unwrap();
    assert!(
        first.starts_with("sim 0..47: 1 active bodies, 1 at rest, 1 contacts"),
        "{out}"
    );
    assert!(
        out.contains("body Box box 32.000 kg: first contact 10, at rest from"),
        "{out}"
    );
    let bins = std::fs::read_dir(d.join(".kiln-cache/phys"))
        .unwrap()
        .count();
    assert_eq!(bins, 1);
    let (_, again, _) = kiln(&["sim", p(&f)]);
    assert!(
        again.lines().next().unwrap().contains("from the cache"),
        "{again}"
    );
    // the exporter uses the same bake: no second file, and the glb holds the motion
    let glb = d.join("drop.glb");
    let (code, _, err) = kiln(&["export", p(&f), "-o", p(&glb)]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        std::fs::read_dir(d.join(".kiln-cache/phys"))
            .unwrap()
            .count(),
        1
    );
    let raw = std::fs::read(&glb).unwrap();
    assert!(raw.windows(9).any(|w| w == b"\"physics\""));
    let (_, j, _) = kiln(&["sim", p(&f), "--json", "--fresh"]);
    let v: serde_json::Value = serde_json::from_str(&j).unwrap();
    assert_eq!(v["cached"], false);
    assert_eq!(v["report"]["bodies"][1]["name"], "Box");
}

#[test]
fn sim_says_when_there_is_nothing_to_do() {
    let d = dir("cli_sim_none");
    let f = d.join("demo.kiln");
    std::fs::write(&f, DEMO).unwrap();
    let (code, out, _) = kiln(&["sim", p(&f)]);
    assert_eq!((code, out.starts_with("no physics")), (0, true), "{out}");
    assert!(!d.join(".kiln-cache").exists());
    let (code, _, err) = kiln(&["sim", p(&f), "--bogus"]);
    assert_eq!(code, 2);
    assert!(err.contains("unknown option --bogus"), "{err}");
}

#[test]
fn deep_check_names_the_line_of_a_missing_file() {
    let d = dir("cli_deep");
    let f = d.join("fur.kiln");
    std::fs::write(
        &f,
        "kiln 1\nscene s\nmat fur base_tex=\"no.png\"\nmesh b sphere mat=fur\nobj \"A cat\" mesh=b\nstrands \"A cat\" count=9\n\
         strands \"A cat\" count=9 map=\"gone.png\"\n",
    )
    .unwrap();
    assert_eq!(kiln(&["check", p(&f)]).0, 0);
    let (code, out, _) = kiln(&["check", "--deep", p(&f)]);
    assert_eq!(code, 1);
    let l: Vec<&str> = out
        .lines()
        .map(|l| l.strip_prefix(p(&f)).unwrap())
        .collect();
    assert!(
        l.len() == 2 && l[0].starts_with(":3:1: mat fur: texture no.png not found"),
        "{out}"
    );
    assert!(
        l[1].starts_with(":7:1: strands A cat: map ") && l[1].contains("gone.png"),
        "{out}"
    );
    let (_, out, _) = kiln(&["info", p(&f)]);
    assert!(out.contains("gone.png"), "{out}");
}

#[test]
fn check_says_what_the_renderer_leaves_out() {
    let d = dir("cli_limits");
    let f = d.join("fog.kiln");
    let fogs: String = (1..=9).map(|i| format!("obj F{i} mesh=c\n")).collect();
    let text = format!("kiln 1\nscene s\nrender mode=pt spp=2000\nmat fog volume=1\nmesh c cube mat=fog\nmesh b sphere\n{fogs}obj B mesh=b\n");
    let bald = "strands B count=9\nstrands B count=900 near=0,0,9,0.1\n";
    std::fs::write(&f, format!("{text}{bald}")).unwrap();
    let (code, out, _) = kiln(&["check", "--deep", p(&f)]);
    assert_eq!(code, 0, "{out}");
    let l: Vec<&str> = out.lines().map(|l| l.strip_prefix(p(&f)).unwrap_or(l)).collect();
    assert!(l[0].starts_with(":3:16: note: render: ") && l[0].contains("1..1024"), "{out}");
    assert!(l[1].starts_with(":15:1: note: obj F9: fog body 9"), "{out}");
    assert!(l[2].starts_with(":18:21: note: strands B: no strand grows"), "{out}");
    assert!(l[3].starts_with("ok: "), "{out}");
    std::fs::write(&f, format!("{text}strands B map=fur.tif count=9\n")).unwrap();
    let (code, out, _) = kiln(&["check", p(&f)]);
    assert!(code == 1 && out.contains(":17:11: strands B: fur.tif: "), "{out}");
}

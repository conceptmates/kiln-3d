//! The `kiln-plugin` binary: list, install, run (writes the scene back with a bumped rev),
//! run-script, dry-run and structured errors.
mod common;
use common::*;
use std::path::Path;
use std::process::{Command, Output};

fn cli(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kiln-plugin"))
        .args(args)
        .current_dir(cwd)
        .env("KILN_HOME", home)
        .output()
        .unwrap()
}

fn text(o: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn install_list_run_and_script() {
    let d = dir("cli");
    let home = d.join("home");
    let proj = d.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    // the user's notes, and a line spelt their way
    let mine = format!("# do not touch\n{SCENE}# spare\nmat   Mine base=#ff6600\t# brand\n");
    std::fs::write(proj.join("scene.kiln"), &mine).unwrap();
    let ex = examples();

    // Install array (user) and the script (project); scatter stays out.
    let o = cli(
        &home,
        &proj,
        &["install", ex.join("array").to_str().unwrap()],
    );
    assert!(o.status.success(), "{:?}", text(&o));
    assert!(
        text(&o).0.starts_with("installed array 0.1.0 (1 ops)"),
        "{:?}",
        text(&o)
    );
    assert!(home.join("plugins/array/array.wasm").is_file());
    let o = cli(
        &home,
        &proj,
        &[
            "install",
            ex.join("align_to_floor.py").to_str().unwrap(),
            "--project",
            ".",
        ],
    );
    assert!(o.status.success(), "{:?}", text(&o));
    assert!(proj.join("plugins/align_to_floor.py").is_file());
    let o = cli(
        &home,
        &proj,
        &["install", ex.join("array").to_str().unwrap()],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o)
            .1
            .starts_with("E_INSTALL: plugin 'array' 0.1.0 is already installed"),
        "{:?}",
        text(&o)
    );

    let (list, _) = text(&cli(&home, &proj, &["list"]));
    assert_eq!(list.lines().count(), 2, "{list}");
    assert!(list.starts_with("align_to_floor sel z:num=0 |"), "{list}");

    // run writes in place: rev 0 -> 1, three new objects, and not a byte else.
    let o = cli(
        &home,
        &proj,
        &[
            "run",
            "array",
            "scene.kiln",
            "--sel",
            "Box",
            "--args",
            r#"{"count":3}"#,
        ],
    );
    assert!(o.status.success(), "{:?}", text(&o));
    assert!(
        text(&o)
            .0
            .starts_with("ok rev 0->1: +obj Box.001, +obj Box.002, +obj Box.003"),
        "{:?}",
        text(&o)
    );
    let s = kiln_lang::parse(&std::fs::read_to_string(proj.join("scene.kiln")).unwrap()).unwrap();
    assert_eq!(s.objects.len(), 8);
    let now = std::fs::read_to_string(proj.join("scene.kiln")).unwrap();
    let old: Vec<&str> = now.lines().filter(|l| !l.contains("Box.00")).collect();
    assert_eq!(old, mine.lines().collect::<Vec<_>>(), "{now}");

    // The installed project script by name, then -o leaves the input alone.
    let o = cli(
        &home,
        &proj,
        &[
            "run",
            "align_to_floor",
            "scene.kiln",
            "--sel",
            "Ball",
            "-o",
            "out.kiln",
        ],
    );
    assert!(o.status.success(), "{:?}", text(&o));
    let out = std::fs::read_to_string(proj.join("out.kiln")).unwrap();
    assert!(out != now && out.contains("# do not touch\n") && out.contains("#ff6600\t# brand\n"));
    assert_eq!(
        std::fs::read_to_string(proj.join("scene.kiln")).unwrap(),
        now
    );

    // run-script straight from a file; dry-run writes nothing.
    let script = ex.join("align_to_floor.py");
    let o = cli(
        &home,
        &proj,
        &[
            "run-script",
            script.to_str().unwrap(),
            "scene.kiln",
            "--sel",
            "Box*",
            "--dry-run",
        ],
    );
    assert!(text(&o).0.starts_with("dry-run: 4 edits"), "{:?}", text(&o));
    assert_eq!(
        std::fs::read_to_string(proj.join("scene.kiln")).unwrap(),
        now
    );

    // Structured errors, exit 1.
    let o = cli(&home, &proj, &["run", "scatter", "scene.kiln"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o)
            .1
            .starts_with("E_NOT_FOUND: no plugin 'scatter'; hint: installed: align_to_floor array"),
        "{:?}",
        text(&o)
    );
    let o = cli(
        &home,
        &proj,
        &[
            "run",
            "array",
            "scene.kiln",
            "--sel",
            "Box",
            "--args",
            "{bad",
        ],
    );
    assert!(
        text(&o).1.starts_with("E_ARG: --args is not JSON"),
        "{:?}",
        text(&o)
    );
    let o = cli(&home, &proj, &["frobnicate"]);
    assert_eq!(o.status.code(), Some(2));
}

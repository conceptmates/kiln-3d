//! The `kiln-plugin` command line (also `kiln plugin ...`): list, install and run plugins and scripts.
use crate::*;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "kiln-plugin: drop-in Kiln plugins (WASM, Python) and scripts
usage:
  kiln-plugin list [--project DIR] [--dir DIR]...
  kiln-plugin install <dir|file.zip|script.py> [--project DIR] [--force]
  kiln-plugin run <plugin[.op]> <scene.kiln> [--args JSON] [--sel SEL] [-o OUT] [--dry-run] [--project DIR] [--dir DIR]...
  kiln-plugin run-script <file.py> <scene.kiln> [--args JSON] [--sel SEL] [-o OUT] [--dry-run]
roots: --dir DIRs, then <project>/plugins (default ./plugins), then $KILN_HOME/plugins (~/.kiln/plugins).
install goes to $KILN_HOME/plugins, or <project>/plugins with --project.
run writes the scene back in place unless -o or --dry-run; prints `ok rev N: ...` or errors.";

#[derive(Default)]
struct Opts {
    pos: Vec<String>,
    project: Option<PathBuf>,
    dirs: Vec<PathBuf>,
    args: Option<String>,
    sel: Option<String>,
    out: Option<PathBuf>,
    dry: bool,
    force: bool,
}

fn parse(argv: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match a.as_str() {
            "--project" => o.project = Some(val("--project")?.into()),
            "--dir" => o.dirs.push(val("--dir")?.into()),
            "--args" => o.args = Some(val("--args")?),
            "--sel" => o.sel = Some(val("--sel")?),
            "-o" | "--out" => o.out = Some(val("-o")?.into()),
            "--dry-run" => o.dry = true,
            "--force" => o.force = true,
            "-h" | "--help" => return Err(String::new()),
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s => o.pos.push(s.to_string()),
        }
    }
    Ok(o)
}

fn registry(o: &Opts) -> Registry {
    let project = o.project.clone().unwrap_or_else(|| PathBuf::from("."));
    let mut roots: Vec<(PathBuf, Origin)> =
        o.dirs.iter().map(|d| (d.clone(), Origin::Dir)).collect();
    roots.extend(Registry::default_roots(&project));
    Registry::discover(&roots)
}

fn config() -> HostConfig {
    HostConfig {
        cache_dir: Some(kiln_home().join("cache").join("wasm")),
        ..Default::default()
    }
}

fn fail(errs: &[PluginError]) -> ExitCode {
    eprintln!("{}", render_errors(errs));
    ExitCode::from(1)
}

fn run_cmd(o: &Opts, host: &mut Host, target: &str, scene_path: &Path) -> ExitCode {
    let text = match std::fs::read_to_string(scene_path) {
        Ok(t) => t,
        Err(e) => {
            return fail(&[PluginError::new(
                "E_IO",
                format!("read {}: {e}", scene_path.display()),
                "",
            )])
        }
    };
    let mut scene = match kiln_lang::parse(&text) {
        Ok(s) => s,
        Err(errs) => {
            let e: Vec<PluginError> = errs
                .iter()
                .map(|e| {
                    PluginError::new(
                        "E_PARSE",
                        format!("{}:{}: {}", e.line, e.col, e.msg),
                        e.hint.clone(),
                    )
                })
                .collect();
            return fail(&e);
        }
    };
    let args: serde_json::Value = match o.args.as_deref().map(serde_json::from_str).transpose() {
        Ok(a) => a.unwrap_or(serde_json::json!({})),
        Err(e) => {
            return fail(&[PluginError::new(
                "E_ARG",
                format!("--args is not JSON: {e}"),
                "--args '{\"count\":3}'",
            )])
        }
    };
    let dir = scene_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if o.dry {
        return match host.propose(&scene, dir, target, &args, o.sel.as_deref()) {
            Ok(p) => {
                println!(
                    "dry-run: {} edits{}",
                    p.edits.len(),
                    if p.log.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", p.log)
                    }
                );
                ExitCode::SUCCESS
            }
            Err(e) => fail(&e),
        };
    }
    let out = match host.run(&mut scene, dir, target, &args, o.sel.as_deref()) {
        Ok(out) => out,
        Err(e) => return fail(&e),
    };
    let dest = o.out.clone().unwrap_or_else(|| scene_path.to_path_buf());
    if !out.changes.is_empty() || o.out.is_some() {
        let tmp = dest.with_extension("kiln.tmp");
        let text = kiln_lang::print(&scene);
        if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &dest)) {
            return fail(&[PluginError::new(
                "E_IO",
                format!("write {}: {e}", dest.display()),
                "",
            )]);
        }
    }
    println!("{} -> {}", out.summary(&scene), dest.display());
    ExitCode::SUCCESS
}

/// Run the CLI on `argv` (without the program name); prints to stdout/stderr, returns the exit code.
///
/// ```
/// use std::process::ExitCode;
/// assert_eq!(kiln_plugin::cli::run(vec!["nope".into()]), ExitCode::from(2));
/// ```
pub fn run(argv: Vec<String>) -> ExitCode {
    let o = match parse(&argv) {
        Ok(o) => o,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("E_ARG: {e}");
            }
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let cmd = o.pos.first().map(String::as_str).unwrap_or("");
    match (cmd, o.pos.len()) {
        ("list", 1) => {
            print!("{}", registry(&o).describe());
            ExitCode::SUCCESS
        }
        ("install", 2) => {
            let root = match &o.project {
                Some(p) => p.join("plugins"),
                None => kiln_home().join("plugins"),
            };
            match install(Path::new(&o.pos[1]), &root, o.force) {
                Ok(p) => {
                    let m = &p.manifest;
                    println!(
                        "installed {} {} ({} ops) -> {}",
                        m.name,
                        m.version,
                        m.ops.len(),
                        p.dir.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => fail(&[e]),
            }
        }
        ("run", 3) => {
            let mut host = Host::new(registry(&o), config());
            run_cmd(&o, &mut host, &o.pos[1].clone(), Path::new(&o.pos[2]))
        }
        ("run-script", 3) => {
            let script = match Plugin::script(Path::new(&o.pos[1])) {
                Ok(s) => s,
                Err(e) => return fail(&[e]),
            };
            let name = script.manifest.name.clone();
            let mut host = Host::new(Registry::default(), config());
            host.add(script);
            run_cmd(&o, &mut host, &name, Path::new(&o.pos[2]))
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

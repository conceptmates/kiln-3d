//! `kiln render <scene.kiln> [--mode fast|pt|blender] [--engine cycles|eevee] [--frames 0..59]
//! [--res WxH|N%] [-o out.png|out.mp4] [--stills 0,30,59]`: the same renders as the MCP `render`
//! tool (kiln-mcp's backends: kiln-render for fast/pt, kiln-bridge + kiln-cycles for blender), one
//! PNG per still or an MP4 for several frames. Waits for the result and prints its line(s);
//! exit 1 when the render fails. `KILN_MCP_BACKEND=stub` gives the test backends.
use serde_json::{Map, Value};
use std::path::PathBuf;
use std::process::ExitCode;

/// Usage line.
pub const USAGE: &str = "usage: kiln render <scene.kiln> [--mode fast|pt|blender] [--engine cycles|eevee] [--frames 0..59|0,30] [--res WxH|N%] [-o out.png|out.mp4] [--stills 0,30]
  default mode: fast (eevee scene) or pt (cycles) when they keep the whole scene, else blender; default out: renders/ next to the scene";

/// Parsed `kiln render` arguments: the scene and the MCP `render` arguments.
#[derive(Debug, PartialEq)]
pub struct Args {
    pub scene: String,
    pub tool: Map<String, Value>,
}

/// Parse `kiln render` arguments (`-o` resolves against `cwd`).
///
/// Unit-tested in this module (the binary has no doc tests).
pub fn parse(raw: &[String], cwd: &std::path::Path) -> Result<Args, String> {
    let mut scene = None;
    let mut tool = Map::new();
    let mut it = raw.iter();
    while let Some(x) = it.next() {
        let key = match x.as_str() {
            "--mode" | "-m" => "mode",
            "--engine" => "engine",
            "--frames" | "-f" => "frames",
            "--res" => "res",
            "-o" | "--out" => "out",
            "--stills" => "stills",
            f if f.starts_with('-') => return Err(format!("unknown flag {f}")),
            _ => {
                if scene.replace(x.clone()).is_some() {
                    return Err(format!("one scene only (got {x} too)"));
                }
                continue;
            }
        };
        let v = it.next().ok_or(format!("{x} needs a value"))?;
        let v = if key == "out" {
            cwd.join(v).to_string_lossy().into_owned()
        } else {
            v.clone()
        };
        tool.insert(key.into(), Value::String(v));
    }
    let scene = scene.ok_or("render needs a scene file")?;
    tool.insert("wait".into(), Value::Bool(true));
    Ok(Args { scene, tool })
}

/// Job states in a reply (`job N <state> ...` lines).
fn states(t: &str) -> impl Iterator<Item = &str> {
    t.lines().filter_map(|l| {
        let mut w = l.split_whitespace();
        (w.next() == Some("job") && w.next().is_some_and(|n| n.parse::<u32>().is_ok()))
            .then(|| w.next())
            .flatten()
    })
}

/// A job in the reply is still queued or running.
fn running(t: &str) -> bool {
    states(t).any(|s| s == "queued" || s == "running")
}

/// `kiln render ...`.
pub fn run(raw: &[String]) -> ExitCode {
    if raw.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let a = match parse(raw, &cwd) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("kiln render: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let mut srv = kiln_mcp::Server::new(kiln_mcp::Config::from_env());
    if let Err(e) = srv.open(&a.scene) {
        eprintln!("{}", kiln_mcp::out::errors(&e));
        return ExitCode::from(2);
    }
    let (mut t, err) = srv.call("render", &Value::Object(a.tool));
    if err {
        eprintln!("{t}");
        return ExitCode::FAILURE;
    }
    // The route line comes with the first reply only; the job reply replaces it.
    for l in t.lines().filter(|l| l.starts_with("route:")) {
        eprintln!("{l}");
    }
    while running(&t) {
        eprintln!("{}", t.lines().next().unwrap_or(""));
        t = srv.call("wait", &serde_json::json!({"timeout": 3600})).0;
    }
    println!("{t}");
    if states(&t).any(|s| s == "failed") {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_flags_into_tool_args() {
        let a = parse(
            &s(&[
                "a.kiln", "--mode", "pt", "-f", "0..3", "-o", "x.mp4", "--res", "50%",
            ]),
            Path::new("/w"),
        )
        .unwrap();
        assert_eq!(a.scene, "a.kiln");
        assert_eq!(a.tool["mode"], "pt");
        assert_eq!(a.tool["frames"], "0..3");
        assert_eq!(a.tool["out"], "/w/x.mp4");
        assert_eq!(a.tool["res"], "50%");
        assert_eq!(a.tool["wait"], true);
        let a = parse(&s(&["a.kiln", "-o", "/abs/o.png"]), Path::new("/w")).unwrap();
        assert_eq!(a.tool["out"], "/abs/o.png");
    }

    #[test]
    fn rejects_bad_args() {
        assert!(parse(&s(&[]), Path::new(".")).is_err());
        assert!(parse(&s(&["a.kiln", "--bogus"]), Path::new(".")).is_err());
        assert!(parse(&s(&["a.kiln", "--mode"]), Path::new(".")).is_err());
        assert!(parse(&s(&["a.kiln", "b.kiln"]), Path::new(".")).is_err());
    }

    #[test]
    fn running_lines() {
        assert!(running("job 2 running 3/60f 1.2s pt"));
        assert!(running("job 3 queued blender cycles"));
        assert!(!running("job 2 done 4.1s pt -> renders/x.png"));
        assert_eq!(
            states("job 2 failed pt: E_NO_GPU").collect::<Vec<_>>(),
            ["failed"]
        );
        assert_eq!(states("done fast 1f -> x.png").count(), 0);
    }
}

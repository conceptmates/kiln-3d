//! `kiln render <scene.kiln> [--mode fast|pt|blender] [--engine cycles|eevee|kiln-cycles] [--frames 0..59]
//! [--res WxH|N%] [-o out.png|out.mp4] [--stills 0,30,59] [--denoise oidn|kiln|off]`: the same renders as the MCP `render`
//! tool (kiln-mcp's backends: kiln-render for fast/pt, kiln-bridge + kiln-cycles for blender), one
//! PNG per still or an MP4 for several frames. Waits for the result and prints its line(s);
//! exit 1 when the render fails. `KILN_MCP_BACKEND=stub` gives the test backends.
//!
//! Engine names are explicit: Cycles in blender mode (`--engine cycles`, or a Cycles scene) is
//! Blender's Cycles, always, even with `KILN_CYCLES` set; the standalone Cycles build
//! (`KILN_CYCLES`, Cycles XML, not Blender) renders only with `--engine kiln-cycles`, and a job that
//! did not run on it fails. A blender-mode render prints `engine: <renderer>` on stderr.
use kiln_mcp::tools::Kept;
use serde_json::{Map, Value};
use std::path::PathBuf;
use std::process::ExitCode;

/// Usage line.
pub const USAGE: &str = "usage: kiln render <scene.kiln> [--mode fast|pt|blender] [--engine cycles|eevee|kiln-cycles] [--frames 0..59|0,30] [--res WxH|N%] [-o out.png|out.mp4] [--stills 0,30] [--spp N] [--denoise oidn|kiln|off] [--cam Name] [--parts 2]
  default mode: fast (eevee scene) or pt (cycles) when they keep the whole scene, else blender; default out: renders/ next to the scene
  --engine: eevee / cycles = Blender EEVEE / Blender Cycles in blender mode (always Blender); kiln-cycles = the standalone Cycles build in KILN_CYCLES (Cycles XML, not Blender; implies --mode blender)
  --spp: samples per pixel of this render (default: fast 32, a still at half size or less 8; pt/blender the scene's render spp)
  --parts 2 (3, ...): a large pt picture in 2 x 2 parts, for sizes that need too much memory at once: --res 3840x2160 --parts 2
  --layers all|depth,object,...: the picture taken apart, as passes in <out>.exr beside it; --layers-as png: as pictures (docs/LAYERS.md)
  --keep, --keep=10m: the scene stays loaded for the next render --keep, until 5 minutes pass, `kiln keep stop`, or another
    Kiln program needs the card; KILN_KEEP=5m asks for it every time (macOS, Linux)
  --hosts local,mini: the frames of an .mp4 on several machines; hosts: $KILN_HOME/hosts or ssh names (docs/CLI.md)";

/// Usage of `kiln tune`.
const TUNE: &str = "usage: kiln tune <scene.kiln> [--frames 0..299] [--res WxH|N%] [--cam Name] [--again]
  finds out with how few samples people hardly tell a pt film of the scene from one with 64, and draws no film
  a video edit: every pt scene in it, the frames the edit shows
  a film of 12 frames or more makes these tests itself; it begins with what stands in <scene>.tune beside the scene
  --again: test it anew";

/// Parsed `kiln render` arguments: the scene and the MCP `render` arguments.
#[derive(Debug, PartialEq)]
pub struct Args {
    pub scene: String,
    pub tool: Map<String, Value>,
    /// `--engine kiln-cycles`: standalone Cycles only (the MCP tool gets `engine=kiln-cycles mode=blender`).
    pub kiln_cycles: bool,
}

/// Parse `kiln render` arguments (`-o` resolves against `cwd`).
///
/// Unit-tested in this module (the binary has no doc tests).
pub fn parse(raw: &[String], cwd: &std::path::Path) -> Result<Args, String> {
    let mut scene = None;
    let mut tool = Map::new();
    let mut kiln_cycles = false;
    let mut it = raw.iter();
    while let Some(x) = it.next() {
        let key = match x.as_str() {
            "--mode" | "-m" => "mode",
            "--engine" => "engine",
            "--frames" | "-f" => "frames",
            "--res" => "res",
            "-o" | "--out" => "out",
            "--stills" => "stills",
            "--spp" | "--samples" => "spp",
            "--denoise" => "denoise",
            "--cam" | "--camera" => "cam",
            "--layers" => "layers",
            "--layers-as" => "layers_as",
            "--parts" => "parts",
            // not in the usage: `kiln tune` says it
            "--tests" => {
                tool.entry("tune").or_insert(Value::String("only".into()));
                continue;
            }
            "--again" if raw.iter().any(|a| a == "--tests") => {
                tool.insert("tune".into(), Value::String("again".into()));
                continue;
            }
            f if f.starts_with('-') => return Err(format!("unknown flag {f}")),
            _ => {
                if scene.replace(x.clone()).is_some() {
                    return Err(format!("one scene only (got {x} too)"));
                }
                continue;
            }
        };
        let v = it.next().ok_or(format!("{x} needs a value"))?;
        if key == "engine" {
            let e = match v.as_str() {
                "cycles" | "eevee" => v.as_str(),
                "kiln-cycles" => {
                    kiln_cycles = true;
                    v.as_str()
                }
                _ => {
                    return Err(format!(
                        "--engine {v}: eevee, cycles (Blender Cycles) or kiln-cycles (standalone Cycles)"
                    ))
                }
            };
            tool.insert(key.into(), Value::String(e.into()));
            continue;
        }
        if key == "parts" {
            let n: u32 = v.parse().ok().filter(|n| (1..=8).contains(n)).ok_or(format!("--parts needs a number from 1 to 8, got {v}"))?;
            std::env::set_var("KILN_PARTS", n.to_string());
            continue;
        }
        if key == "spp" {
            let n: u32 = v
                .parse()
                .ok()
                .filter(|n| *n >= 1)
                .ok_or(format!("--spp needs a whole number >= 1, got {v}"))?;
            tool.insert(key.into(), Value::from(n));
            continue;
        }
        let v = if key == "out" {
            kiln_io::glb::slashes(&cwd.join(v))
        } else {
            v.clone()
        };
        tool.insert(key.into(), Value::String(v));
    }
    let scene = scene.ok_or("a scene file is missing")?;
    if kiln_cycles {
        match tool.get("mode").and_then(Value::as_str) {
            None => {
                tool.insert("mode".into(), Value::String("blender".into()));
            }
            Some("blender") => {}
            Some(m) => {
                return Err(format!(
                    "--engine kiln-cycles is a blender-mode engine (got --mode {m})"
                ))
            }
        }
    }
    tool.insert("wait".into(), Value::Bool(true));
    Ok(Args {
        scene,
        tool,
        kiln_cycles,
    })
}

/// The renderer a finished blender-mode job reply names, from the backend label kiln-mcp puts in
/// it (`cycles-standalone` / `blender-bridge`) and its `blender <engine>` words.
fn renderer(t: &str) -> Option<&'static str> {
    if t.contains("cycles-standalone") {
        return Some("kiln-cycles (standalone Cycles, not Blender)");
    }
    if !t.contains("blender-bridge") {
        return None;
    }
    Some(if t.contains("blender cycles") {
        "Blender Cycles"
    } else if t.contains("blender eevee") {
        "Blender EEVEE"
    } else {
        "Blender"
    })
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

/// `kiln tune ...`: the tests before a film, without the film.
pub fn tune(raw: &[String]) -> ExitCode {
    run(&std::iter::once("--tests".to_string()).chain(raw.iter().cloned()).collect::<Vec<_>>())
}

/// `kiln render ...`: does not come back when it drew here, see [`kiln_mcp::jobs::end`].
pub fn run(raw: &[String]) -> ExitCode {
    match once(raw, None) {
        Ok((held, code)) => kiln_mcp::jobs::end(held, code),
        Err(code) => code,
    }
}

/// `--keep` needs sockets that carry the outputs of a program: there are none here, so the render is one without it.
#[cfg(not(unix))]
fn without_keep(raw: &[String]) -> Vec<String> {
    let (keep, rest): (Vec<_>, Vec<_>) = raw.iter().cloned().partition(|a| a == "--keep" || a.starts_with("--keep="));
    if !keep.is_empty() {
        eprintln!("--keep does not work on this system yet: rendering without it (kiln mcp keeps a scene loaded)");
    }
    rest
}

/// `kiln render ...` with the renderer of the one before it, if any: the renderer and the exit code. `Err`: nothing was
/// drawn in this program (a wrong argument, `--help`, or a program that keeps its scene drew it).
pub fn once(raw: &[String], kept: Option<Kept>) -> Result<(Option<Kept>, u8), ExitCode> {
    let (name, usage) = if raw.iter().any(|a| a == "--tests") { ("tune", TUNE) } else { ("render", USAGE) };
    if raw.iter().any(|a| a == "-h" || a == "--help") {
        println!("{usage}");
        return Err(ExitCode::SUCCESS);
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    #[cfg(unix)]
    let (rest, keep) = match crate::keep::asked(raw, std::env::var("KILN_KEEP").ok().as_deref()) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("kiln {name}: {e}\n{usage}");
            return Err(ExitCode::from(2));
        }
    };
    #[cfg(not(unix))]
    let rest = without_keep(raw);
    let raw = &rest[..];
    let a = match parse(raw, &cwd) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("kiln {name}: {e}\n{usage}");
            return Err(ExitCode::from(2));
        }
    };
    if a.kiln_cycles {
        let standalone = std::env::var_os("KILN_CYCLES").map(PathBuf::from);
        if !standalone.as_ref().is_some_and(|p| p.is_file()) {
            eprintln!(
                "kiln render: --engine kiln-cycles needs KILN_CYCLES=<standalone cycles binary> (got {})",
                standalone.map_or("nothing".into(), |p| p.display().to_string())
            );
            return Err(ExitCode::from(2));
        }
    }
    #[cfg(unix)]
    if let Some(idle) = keep.filter(|_| a.tool.get("mode").and_then(Value::as_str) != Some("blender")) {
        if let Some(code) = crate::keep::ask(raw, a.scene.as_ref(), &cwd, idle) {
            return Err(ExitCode::from(code));
        }
    }
    #[cfg(all(unix, feature = "render"))]
    let scene = a.scene.clone();
    let c = kiln_mcp::Config::from_env();
    let mut srv = match kept {
        Some(k) => kiln_mcp::Server::with(c, k),
        None => kiln_mcp::Server::new(c),
    };
    srv.jobs.once.store(true, std::sync::atomic::Ordering::Relaxed);
    let code = here(a, &mut srv);
    #[cfg(all(unix, feature = "render"))]
    if code == 0 && keep.is_none() {
        crate::keep::hint(scene.as_ref(), kiln_mcp::gpu::load_secs());
    }
    Ok((srv.leave(), code))
}

/// The render `a` in this program, with a server that has nothing open: the exit code.
pub fn here(a: Args, srv: &mut kiln_mcp::Server) -> u8 {
    if let Err(e) = srv.open(&a.scene) {
        eprintln!("{}", kiln_mcp::out::errors(&e));
        return 2;
    }
    // the errors were caught above; a file that holds only an edit has no scene
    let doc = crate::read(&a.scene).ok().and_then(|t| kiln_lang::seq::parse_doc(&t).ok());
    doc.and_then(|d| d.scene).iter().for_each(crate::warn);
    let tests = a.tool.contains_key("tune");
    #[cfg(feature = "oidn")]
    let default_denoiser = !a.tool.contains_key("denoise");
    // the renderer itself says when it has to be prepared first
    let every = std::time::Duration::from_secs(10);
    let mut say = |l: &str| {
        if !l.contains("preparing") {
            eprintln!("{l}");
        }
    };
    let (mut t, err) = srv.call_telling("render", &Value::Object(a.tool), every, &mut say);
    if err {
        eprintln!("{t}");
        return 1;
    }
    // The route line comes with the first reply only; the job reply replaces it.
    for l in t.lines().filter(|l| l.starts_with("route:")) {
        eprintln!("{l}");
    }
    while running(&t) {
        t = srv.call_telling("wait", &serde_json::json!({}), every, &mut say).0;
    }
    println!("{t}");
    if states(&t).any(|s| s == "failed") {
        return 1;
    }
    // tests show nobody a picture
    if !tests {
        kiln_mcp::cli::seen(std::path::Path::new(&a.scene));
    }
    if let Some(l) = kiln_mcp::cli::held(std::path::Path::new(&a.scene)) {
        println!("{l}");
    }
    // Without the library `pt` falls back to Kiln's own denoiser: say so, the pictures differ.
    #[cfg(feature = "oidn")]
    if default_denoiser && t.contains(" pt jolteon") {
        if let Err(e) = kiln_render::oidn_status() {
            eprintln!(
                "denoiser: Kiln's own, Open Image Denoise is not available ({e}); see kiln doctor"
            );
        }
    }
    let r = renderer(&t);
    if let Some(r) = r {
        eprintln!("engine: {r}");
    }
    if a.kiln_cycles != r.is_some_and(|r| r.starts_with("kiln-cycles")) {
        eprintln!(
            "kiln render: the job ran on {} but --engine {} was asked for",
            r.unwrap_or("an unnamed renderer"),
            if a.kiln_cycles {
                "kiln-cycles"
            } else {
                "cycles"
            }
        );
        1
    } else {
        0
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
        let a = parse(&s(&["a.kiln", "--spp", "64"]), Path::new("/w")).unwrap();
        assert_eq!(a.tool["spp"], 64);
    }

    #[test]
    fn engine_names_are_explicit() {
        let a = parse(&s(&["a.kiln", "--engine", "cycles"]), Path::new("/w")).unwrap();
        assert_eq!(
            (a.tool["engine"].as_str(), a.kiln_cycles),
            (Some("cycles"), false)
        );
        assert!(a.tool.get("mode").is_none());
        let k = parse(&s(&["a.kiln", "--engine", "kiln-cycles"]), Path::new("/w")).unwrap();
        assert_eq!(k.tool["engine"], "kiln-cycles");
        assert_eq!(k.tool["mode"], "blender");
        assert!(k.kiln_cycles);
        let k = parse(
            &s(&["a.kiln", "--mode", "blender", "--engine", "kiln-cycles"]),
            Path::new("/w"),
        )
        .unwrap();
        assert!(k.kiln_cycles);
        assert!(parse(
            &s(&["a.kiln", "--engine", "kiln-cycles", "--mode", "pt"]),
            Path::new(".")
        )
        .is_err());
        assert!(parse(&s(&["a.kiln", "--engine", "blender"]), Path::new(".")).is_err());
        let j = "job 1 done 1.9s kiln-cycles (standalone Cycles, not Blender) 1f 960x540 -> x.png; cycles-standalone spp=128; 1.81s/f";
        assert_eq!(
            renderer(j),
            Some("kiln-cycles (standalone Cycles, not Blender)")
        );
        let j = "job 1 done 212s blender cycles (kiln-bridge) 1f -> x.png; blender-bridge spp=128; warm; 212s/f";
        assert_eq!(renderer(j), Some("Blender Cycles"));
        let j = "job 1 done 9s blender eevee (kiln-bridge) 1f -> x.png; blender-bridge spp=64; warm; 9s/f";
        assert_eq!(renderer(j), Some("Blender EEVEE"));
        assert_eq!(renderer("job 2 done 4.1s pt -> renders/x.png"), None);
    }

    #[test]
    fn tests_are_a_render_without_a_file() {
        let tune = |v: &[&str]| parse(&s(v), Path::new("/w")).map(|a| a.tool["tune"].as_str().unwrap().to_string());
        assert_eq!(tune(&["--tests", "a.kiln", "--frames", "0..299"]), Ok("only".into()));
        for v in [["--tests", "a.kiln", "--again"], ["--tests", "--again", "a.kiln"]] {
            assert_eq!(tune(&v), Ok("again".into()));
        }
        // a film is never drawn as if nothing was known
        assert_eq!(tune(&["a.kiln", "--again"]), Err("unknown flag --again".into()));
        assert!(!parse(&s(&["a.kiln"]), Path::new("/w")).unwrap().tool.contains_key("tune"));
    }

    #[test]
    fn rejects_bad_args() {
        assert!(parse(&s(&[]), Path::new(".")).is_err());
        assert!(parse(&s(&["a.kiln", "--bogus"]), Path::new(".")).is_err());
        assert!(parse(&s(&["a.kiln", "--mode"]), Path::new(".")).is_err());
        assert!(parse(&s(&["a.kiln", "b.kiln"]), Path::new(".")).is_err());
        assert!(parse(&s(&["a.kiln", "--spp", "0"]), Path::new(".")).is_err());
        assert!(parse(&s(&["a.kiln", "--spp", "x"]), Path::new(".")).is_err());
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

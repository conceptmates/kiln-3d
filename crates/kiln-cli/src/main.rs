//! `kiln`: one command for Kiln. Scene files: import, check, print, info, export, sel. Plus
//! render (fast/pt/blender), view, parts, plugin, blender, mcp and doctor, each the library entry
//! of its crate. Features `render`, `bridge`, `viewer`, `plugins` (all default) allow a lean build.
//! Output is compact and capped.
mod doctor;
mod render;
mod sim;

use kiln_io::glb::{self, Assets};
use kiln_ir::*;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage:
  kiln import <scene.glb|sequence.json> [--extras extras.json] [-o scene.kiln]
  kiln check <scene.kiln> [--deep]      errors as file:line:col: msg (hint); exit 1 on error
  kiln print <scene.kiln> [--all] [-o out.kiln]
  kiln info <scene.kiln>
  kiln export <scene.kiln> -o <out.glb|sequence.json>   (+ extras.json next to the glb)
  kiln sel <scene.kiln> <selector>
  kiln render <scene.kiln> [--mode fast|pt|blender] [--frames 0..59] [-o out.png|out.mp4] ...
  kiln sim <scene.kiln> [--json]        bake rigid bodies and cloth, report contacts, rest and overlap
  kiln seq render <edit.kiln> <out.mp4>  video sequencer + audio mix (kiln seq help)
  kiln view <scene.kiln> [--mode fast|pt] [--once --out f.png]   live viewer (kiln view --help)
  kiln parts list|describe|make|add|bench ...   standard parts library
  kiln plugin list|install|run|run-script ...   plugins and scripts
  kiln blender render|script|bench|check ...    Blender-identical mode, JSON out
  kiln blender import <f.blend> -o <s.kiln>     a .blend as .kiln (+ .glb), drops listed
  kiln mcp [--project scene.kiln]       stdio MCP server for agents (docs/MCP setup in README)
  kiln doctor [--json]                  what works here: GPU, Blender, Cycles, ffmpeg, Python, KILN_HOME
  kiln --version";

/// `kiln <cmd>` for a subcommand whose feature is off.
#[allow(dead_code)]
fn not_built(feature: &str, cmd: &str) -> ExitCode {
    eprintln!(
        "E_FEATURE: this kiln was built without the {feature} feature (kiln {cmd}); hint: cargo install --path crates/kiln-cli --features {feature}"
    );
    ExitCode::from(2)
}

/// The subcommands that hand their raw arguments to a crate's CLI entry.
fn delegate(cmd: &str, rest: &[String]) -> Option<ExitCode> {
    let rest = rest.to_vec();
    Some(match cmd {
        "render" => render::run(&rest),
        "doctor" => doctor::run(&rest),
        "sim" => sim::run(&rest),
        "mcp" => kiln_mcp::cli::run(rest),
        "parts" => kiln_parts::cli::run(rest),
        #[cfg(feature = "viewer")]
        "view" => kiln_viewer::cli::run(rest),
        #[cfg(not(feature = "viewer"))]
        "view" => not_built("viewer", cmd),
        #[cfg(feature = "seq")]
        "seq" => kiln_seq::cli::run(rest),
        #[cfg(not(feature = "seq"))]
        "seq" => not_built("seq", cmd),
        #[cfg(feature = "plugins")]
        "plugin" => kiln_plugin::cli::run(rest),
        #[cfg(not(feature = "plugins"))]
        "plugin" => not_built("plugins", cmd),
        #[cfg(feature = "bridge")]
        "blender" => kiln_bridge::cli::run(rest),
        #[cfg(not(feature = "bridge"))]
        "blender" => not_built("bridge", cmd),
        "-V" | "--version" | "version" => {
            let f = doctor::features();
            println!(
                "kiln {} (features: {})",
                env!("CARGO_PKG_VERSION"),
                if f.is_empty() {
                    "none".into()
                } else {
                    f.join(" ")
                }
            );
            ExitCode::SUCCESS
        }
        _ => return None,
    })
}

const PRINT_CAP: usize = 200;
const ERR_CAP: usize = 20;

struct Args {
    pos: Vec<String>,
    out: Option<String>,
    extras: Option<String>,
    flags: Vec<String>,
}

fn args(raw: &[String]) -> Result<Args, String> {
    let mut a = Args {
        pos: vec![],
        out: None,
        extras: None,
        flags: vec![],
    };
    let mut it = raw.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "-o" | "--out" => a.out = Some(it.next().ok_or("-o needs a path")?.clone()),
            "--extras" => a.extras = Some(it.next().ok_or("--extras needs a path")?.clone()),
            f if f.starts_with("--") => a.flags.push(f.to_string()),
            _ => a.pos.push(x.clone()),
        }
    }
    Ok(a)
}

fn read(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
}

fn write(path: &str, data: &[u8]) -> Result<(), String> {
    std::fs::write(path, data).map_err(|e| format!("{path}: {e}"))
}

fn dir_of(path: &str) -> PathBuf {
    match Path::new(path).parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

fn capped(items: &[String], cap: usize) -> String {
    let mut s = items
        .iter()
        .take(cap)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > cap {
        s += &format!(", +{} more", items.len() - cap);
    }
    s
}

/// Parse a `.kiln` file, printing `file:line:col: msg (hint)` errors (capped).
fn load(path: &str) -> Result<Scene, ExitCode> {
    let src = read(path).map_err(|e| {
        eprintln!("{e}");
        ExitCode::from(2)
    })?;
    // a file may also hold a video edit (strip/sound lines): those are checked, the scene is used
    let s = kiln_lang::seq::parse_scene(&src).map_err(|errs| {
        for e in errs.iter().take(ERR_CAP) {
            println!("{path}:{e}");
        }
        if errs.len() > ERR_CAP {
            println!("{path}: +{} more errors", errs.len() - ERR_CAP);
        }
        ExitCode::from(1)
    })?;
    for n in kiln_ir::camera::idle_keys(&s) {
        eprintln!("warning: {n}");
    }
    Ok(s)
}

fn counts(s: &Scene) -> String {
    let (mut mesh, mut light, mut cam, mut empty) = (0, 0, 0, 0);
    for o in &s.objects {
        match o.kind {
            ObjKind::Mesh(_) => mesh += 1,
            ObjKind::Light(_) => light += 1,
            ObjKind::Camera(_) => cam += 1,
            ObjKind::Empty => empty += 1,
        }
    }
    let tracks: usize = s.clips.iter().map(|c| c.tracks.len()).sum();
    let mut parts = vec![format!(
        "{} obj ({mesh} mesh, {light} light, {cam} cam, {empty} empty)",
        s.objects.len()
    )];
    for (n, k) in [
        (s.meshes.len(), "meshes"),
        (s.materials.len(), "mats"),
        (s.ramps.len(), "ramps"),
        (s.skins.len(), "skins"),
        (s.clips.len(), "clips"),
        (tracks, "inline tracks"),
        (s.timeline.shots.len(), "shots"),
        (s.lineart.len(), "lineart"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {k}"));
        }
    }
    parts.join(", ")
}

fn cmd_import(a: &Args) -> Result<ExitCode, String> {
    let input = a.pos.first().ok_or("import: missing input")?;
    let t0 = Instant::now();
    let out_dir = a
        .out
        .as_deref()
        .map(dir_of)
        .unwrap_or_else(|| PathBuf::from("."));
    let r = if input.ends_with(".json") {
        let v: serde_json::Value =
            serde_json::from_str(&read(input)?).map_err(|e| format!("{input}: {e}"))?;
        let name = dir_of(input)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "sequence".into());
        kiln_io::sequence::import_sequence(&v, &name).map_err(|e| e.to_string())?
    } else {
        let extras = match &a.extras {
            Some(p) => Some(serde_json::from_str(&read(p)?).map_err(|e| format!("{p}: {e}"))?),
            None => {
                let guess = dir_of(input).join("extras.json");
                if guess.exists() {
                    eprintln!("note: {} not used (pass --extras)", guess.display());
                }
                None
            }
        };
        let opts = kiln_io::import::ImportOpts {
            asset_ref: glb::relative(input, &out_dir.to_string_lossy()),
            extras,
            base: Some(out_dir.clone()),
            name: None,
        };
        let mut o = opts;
        if o.name.is_none() {
            o.name = dir_of(input)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned());
        }
        kiln_io::import::import_gltf(Path::new(input), &o).map_err(|e| format!("{input}: {e}"))?
    };
    let ms = t0.elapsed().as_secs_f64() * 1e3;
    let text = kiln_lang::print(&r.scene);
    match &a.out {
        Some(o) => {
            write(o, text.as_bytes())?;
            println!(
                "{o}: {} ({} B, {} lines), import {ms:.1} ms",
                counts(&r.scene),
                text.len(),
                text.lines().count()
            );
        }
        None => print!("{text}"),
    }
    if !r.dropped.is_empty() {
        eprintln!("dropped: {}", capped(&r.dropped, 12));
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_check(a: &Args) -> Result<ExitCode, String> {
    let path = a.pos.first().ok_or("check: missing file")?;
    let s = match load(path) {
        Ok(s) => s,
        Err(c) => return Ok(c),
    };
    if a.flags.iter().any(|f| f == "--deep") {
        let mut assets = Assets::new(dir_of(path));
        let mut errs = vec![];
        for m in &s.meshes {
            if let MeshSrc::Ref(r) = &m.src {
                if let Err(e) = kiln_io::load::mesh_data(&mut assets, r) {
                    errs.push(format!("mesh {}: {e}", m.name));
                }
            }
        }
        for c in &s.clips {
            if let Err(e) = kiln_io::load::clip_tracks(&s, c, &mut assets) {
                errs.push(format!("clip {}: {e}", c.name));
            }
        }
        for k in &s.skins {
            if let Err(e) = kiln_io::load::skin_ibm(&s, k, &mut assets) {
                errs.push(format!("skin {}: {e}", k.name));
            }
        }
        for m in &s.materials {
            for t in &m.tex {
                let ok = if t.src.frag.is_empty() {
                    assets.path(&t.src.file).exists()
                } else {
                    assets
                        .get(&t.src.file)
                        .and_then(|x| glb::resolve(&x.doc, &t.src.frag))
                        .is_ok()
                };
                if !ok {
                    errs.push(format!(
                        "mat {}: texture {}#{} not found",
                        m.name, t.src.file, t.src.frag
                    ));
                }
            }
        }
        if !errs.is_empty() {
            for e in errs.iter().take(ERR_CAP) {
                println!("{path}:0:0: {e} (fix the asset path or fragment)");
            }
            return Ok(ExitCode::from(1));
        }
    }
    match run_code(&s, path) {
        Ok(st) => {
            println!("ok: {}", counts(&s));
            st.iter().for_each(|x| println!("{x}"));
            Ok(ExitCode::SUCCESS)
        }
        Err(c) => Ok(c),
    }
}

/// Run the `code` blocks of a scene file; mistakes are printed like those of the format.
fn run_code(s: &Scene, path: &str) -> Result<Vec<kiln_code::Stat>, ExitCode> {
    match kiln_io::code::lowered(s, &mut Assets::new(dir_of(path))) {
        Ok((_, st)) => Ok(st),
        Err(errs) => {
            errs.iter()
                .take(ERR_CAP)
                .for_each(|e| println!("{path}:{e}"));
            Err(ExitCode::from(1))
        }
    }
}

fn cmd_print(a: &Args) -> Result<ExitCode, String> {
    let path = a.pos.first().ok_or("print: missing file")?;
    let s = match load(path) {
        Ok(s) => s,
        Err(c) => return Ok(c),
    };
    // a video edit in the file stays (strip/sound lines after the scene)
    let text = read(path)
        .map(|src| kiln_lang::seq::with_scene(&src, &s))
        .unwrap_or_else(|_| kiln_lang::print(&s));
    if let Some(o) = &a.out {
        write(o, text.as_bytes())?;
        println!("{o}: {} lines", text.lines().count());
    } else if a.flags.iter().any(|f| f == "--all") {
        print!("{text}");
    } else {
        let n = text.lines().count();
        for l in text.lines().take(PRINT_CAP) {
            println!("{l}");
        }
        if n > PRINT_CAP {
            println!("# ... {} more lines (--all)", n - PRINT_CAP);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_info(a: &Args) -> Result<ExitCode, String> {
    let path = a.pos.first().ok_or("info: missing file")?;
    let s = match load(path) {
        Ok(s) => s,
        Err(c) => return Ok(c),
    };
    let t = &s.timeline;
    let r = &s.render;
    println!("scene {} rev {}", s.name, s.rev);
    println!("{}", counts(&s));
    println!(
        "frames {}..{} ({} @ {} fps), render {:?}/{:?} {}x{} spp {}",
        t.start,
        t.end,
        t.end - t.start + 1,
        t.fps,
        r.mode,
        r.engine,
        r.res[0],
        r.res[1],
        r.spp
    );
    let mut files: Vec<String> = s
        .meshes
        .iter()
        .filter_map(|m| {
            if let MeshSrc::Ref(r) = &m.src {
                Some(r.file.clone())
            } else {
                None
            }
        })
        .chain(
            s.clips
                .iter()
                .filter_map(|c| c.src.as_ref().map(|r| r.file.clone())),
        )
        .chain(
            s.materials
                .iter()
                .flat_map(|m| m.tex.iter().map(|t| t.src.file.clone())),
        )
        .collect();
    files.sort();
    files.dedup();
    if !files.is_empty() {
        println!("assets: {}", capped(&files, 6));
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_export(a: &Args) -> Result<ExitCode, String> {
    let path = a.pos.first().ok_or("export: missing file")?;
    let out = a.out.as_ref().ok_or("export: missing -o <out.glb>")?;
    let s = match load(path) {
        Ok(s) => s,
        Err(c) => return Ok(c),
    };
    let t0 = Instant::now();
    if out.ends_with(".json") {
        let v = kiln_io::sequence::export_sequence(&s);
        write(out, serde_json::to_string_pretty(&v).unwrap().as_bytes())?;
        println!(
            "{out}: {} strips",
            v["strips"].as_array().map_or(0, |x| x.len())
        );
        return Ok(ExitCode::SUCCESS);
    }
    let mut assets = Assets::new(dir_of(path));
    let r = kiln_io::export::export_glb(&s, &mut assets, Path::new(out))
        .map_err(|e| format!("{path}: {e}"))?;
    println!(
        "{out}: {} KB + {} in {:.1} ms",
        r.glb.len() / 1024,
        kiln_io::export::extras_path(Path::new(out)).display(),
        t0.elapsed().as_secs_f64() * 1e3
    );
    if !r.dropped.is_empty() {
        eprintln!("dropped: {}", capped(&r.dropped, 12));
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_sel(a: &Args) -> Result<ExitCode, String> {
    let (path, q) = match &a.pos[..] {
        [p, q, ..] => (p, q),
        _ => return Err("sel: usage kiln sel <scene.kiln> <selector>".into()),
    };
    let s = match load(path) {
        Ok(s) => s,
        Err(c) => return Ok(c),
    };
    match select(&s, q) {
        Ok(ids) => {
            let names: Vec<String> = ids
                .iter()
                .filter_map(|id| s.name_of(*id).map(|(k, n)| format!("{} {n}", k.keyword())))
                .collect();
            println!("{} match: {}", names.len(), capped(&names, 50));
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => {
            println!("selector: {e}");
            Ok(ExitCode::from(1))
        }
    }
}

fn main() -> ExitCode {
    #[cfg(feature = "plugins")]
    kiln_plugin::particles::register();
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some((cmd, rest)) = raw.split_first() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if let Some(c) = delegate(cmd, rest) {
        return c;
    }
    let a = match args(rest) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let r = match cmd.as_str() {
        "import" => cmd_import(&a),
        "check" => cmd_check(&a),
        "print" => cmd_print(&a),
        "info" => cmd_info(&a),
        "export" => cmd_export(&a),
        "sel" => cmd_sel(&a),
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        _ => Err(format!("unknown command {cmd}")),
    };
    match r {
        Ok(c) => c,
        Err(e) => {
            eprintln!("kiln: {e}");
            ExitCode::from(2)
        }
    }
}

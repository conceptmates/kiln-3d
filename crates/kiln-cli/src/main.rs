//! `kiln`: one command for Kiln. Scene files: import, check, print, info, export, sel. Plus
//! render (fast/pt/blender), view, parts, plugin, blender, mcp and doctor, each the library entry
//! of its crate. Features `render`, `bridge`, `viewer`, `plugins` (all default) allow a lean build.
//! Output is compact and capped.
mod cam;
mod doctor;
#[cfg(all(feature = "render", feature = "seq"))]
mod farm;
#[cfg(all(feature = "render", feature = "seq"))]
#[cfg(all(feature = "render", feature = "seq"))]
mod farm_plan;
#[cfg(unix)]
mod keep;
mod limits;
mod render;
mod warm;
mod sim;

use kiln_io::glb::{self, Assets};
use kiln_ir::*;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

/// Large blocks go back to the system when they are let go.
#[cfg(target_os = "macos")]
#[global_allocator]
static ALLOC: kiln_io::alloc::Direct = kiln_io::alloc::Direct;

const USAGE: &str = "usage:
  kiln import <file.glb|gltf|obj|stl|ply|fbx|bvh|spz|dna|sequence.json> [--scale N] [--up y|z] [--face smile,0.6] [--extras extras.json] [-o scene.kiln]
  kiln check <scene.kiln> [--deep]      errors as file:line:col: msg (hint); exit 1 on error
  kiln print <scene.kiln> [--all] [-o out.kiln]
  kiln info <scene.kiln>
  kiln edit <scene.kiln> '<lines>'      change it as the MCP tool `edit` does: add, import, key, aim=, undo; replies the same
  kiln inspect <scene.kiln> what=..     measure it as the MCP tool `inspect` does (what=help lists what)
  kiln export <scene.kiln> -o <out.glb|obj|stl|ply|sequence.json>   (+ extras.json next to the glb)
  kiln export <scene.kiln> -o <out.glb> --game [tris=N lod=N card solid=box|hull base ..]   one light file for a game engine
  kiln sel <scene.kiln> <selector>
  kiln render <scene.kiln> [--mode fast|pt|blender] [--frames 0..59] [-o out.png|out.mp4] ...
  kiln render <film.kiln> --hosts local,mini [-o out.mp4]   one film on several machines (ssh + rsync)
  kiln render <scene.kiln> --keep ...    keep the scene loaded for the next render; kiln keep [stop]: what is held
  kiln tune <scene.kiln> [--frames a..b]   how few samples a pt film of it needs before people see it; draws no film
  kiln sim <scene.kiln> [--json]        bake rigid bodies and cloth, report contacts, rest and overlap
  kiln cam <scene.kiln> [Cam] [check|places|sheet|use N]   what a camera shows, what goes wrong, better places
  kiln ref <real.mp4|jpg> [vs=mine.mp4]   a reference to follow: depth, camera and colours of every shot; then every frame of yours against it
  kiln look <real.jpg|mp4> [at=s] [vs=mine.png] [depth=f]   what a real picture shows, what yours does otherwise (kiln look --help)
  kiln track <clip.mp4> [-o clip.kiln]   the camera and the lens of a real clip (kiln track --help)
  kiln seq render <edit.kiln> <out.mp4>  video sequencer + audio mix (kiln seq help)
  kiln view <scene.kiln> [--mode fast|pt] [--once --out f.png]   live viewer (kiln view --help)
  kiln parts list|describe|make|add|bench ...   standard parts library
  kiln plugin list|install|run|run-script ...   plugins and scripts
  kiln blender render|script|bench|check ...    Blender-identical mode, JSON out
  kiln blender import <f.blend> -o <s.kiln>     a .blend as .kiln (+ .glb), drops listed
  kiln guide [word]                     start here: what you want and the line that does it; a word explained
  kiln mcp [--project scene.kiln]       stdio MCP server for agents (docs/MCP setup in README)
  kiln warm [scene.kiln | --graphs]     compile the GPU kernels now (once per machine and driver, takes minutes; a scene: only its own)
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
        #[cfg(all(feature = "render", feature = "seq"))]
        "render" if rest.iter().any(|a| a == "--hosts") => farm::run_film(&rest),
        #[cfg(all(feature = "render", feature = "seq"))]
        "farm-part" => farm::run_part(&rest),
        "render" => render::run(&rest),
        "tune" => render::tune(&rest),
        #[cfg(unix)]
        "keep" => keep::run(&rest),
        "doctor" => doctor::run(&rest),
        "warm" => warm::run(&rest),
        "sim" => sim::run(&rest),
        "cam" => cam::run(&rest),
        "look" => look(&rest),
        "ref" => reference(&rest),
        "track" => kiln_track::cli::run(&rest),
        "mcp" => kiln_mcp::cli::run(rest),
        "guide" => guide(&rest),
        "edit" => kiln_mcp::cli::edit(rest),
        "inspect" => kiln_mcp::cli::inspect(rest),
        "parts" => kiln_parts::cli::run(rest),
        #[cfg(feature = "viewer")]
        "view" => kiln_viewer::cli::run(rest),
        #[cfg(not(feature = "viewer"))]
        "view" => not_built("viewer", cmd),
        #[cfg(feature = "seq")]
        "seq" => {
            let mut scenes = kiln_mcp::gpu::EditScenes::printing();
            let code = kiln_seq::cli::run(rest, &mut scenes);
            kiln_mcp::jobs::end(scenes, (0..=u8::MAX).find(|&n| ExitCode::from(n) == code).unwrap_or(1))
        }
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

/// `kiln look real.jpg [vs=mine.png]`: what a real picture or film shows, and what a render does otherwise.
fn look(words: &[String]) -> ExitCode {
    use kiln_mcp::likeness::{run, Ask, USAGE};
    if words.is_empty() || words.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return if words.is_empty() { ExitCode::from(2) } else { ExitCode::SUCCESS };
    }
    match Ask::parse(words).and_then(|a| Ok(a.more(true).into_iter().fold(run(&a, Path::new("."), None)?, |t, m| format!("{t}\n{m}")))) {
        Ok(t) => {
            println!("{t}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("kiln look: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `kiln ref real.mp4 [vs=mine.mp4]`: a real film taken apart, and a render held against it.
fn reference(words: &[String]) -> ExitCode {
    if words.is_empty() || words.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", kiln_ref::USAGE);
        return if words.is_empty() { ExitCode::from(2) } else { ExitCode::SUCCESS };
    }
    // what takes long says now and then how far it is
    let last = std::sync::Mutex::new(std::time::Instant::now());
    let say = |t: &str| {
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if last.elapsed().as_secs() >= 10 || t.starts_with("first use") || t.starts_with("done") {
            *last = std::time::Instant::now();
            eprintln!("{t}");
        }
    };
    match kiln_ref::Ask::parse(words).and_then(|a| kiln_ref::run(&a, Path::new("."), &say)) {
        Ok(a) => {
            println!("{}", a.text);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("kiln ref: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `kiln guide [word ..]`: the text of the MCP call `inspect what=help sel=<word>`; without a word the card.
fn guide(words: &[String]) -> ExitCode {
    let q = match words {
        [] => "guide".to_string(),
        w => w.join(" "),
    };
    let t = kiln_mcp::tools::help(Some(&q));
    if t.starts_with("no help topic") {
        eprintln!("kiln guide: nothing about '{q}'; `kiln guide` lists all words at its end");
        return ExitCode::from(2);
    }
    println!("{t}");
    ExitCode::SUCCESS
}

const PRINT_CAP: usize = 200;
const ERR_CAP: usize = 20;

struct Args {
    pos: Vec<String>,
    out: Option<String>,
    extras: Option<String>,
    how: kiln_io::convert::How,
    flags: Vec<String>,
}

fn args(raw: &[String]) -> Result<Args, String> {
    let mut a = Args {
        pos: vec![],
        out: None,
        extras: None,
        how: Default::default(),
        flags: vec![],
    };
    let mut it = raw.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "-o" | "--out" => a.out = Some(it.next().ok_or("-o needs a path")?.clone()),
            "--extras" => a.extras = Some(it.next().ok_or("--extras needs a path")?.clone()),
            "--scale" => {
                let v = it.next().and_then(|v| v.parse().ok()).filter(|s: &f64| *s > 0.0);
                a.how.scale = Some(v.ok_or("--scale needs metres per unit, e.g. 0.01")?);
            }
            "--up" => {
                a.how.up = Some(match it.next().map(String::as_str) {
                    Some("y") => kiln_io::convert::Up::Y,
                    Some("z") => kiln_io::convert::Up::Z,
                    _ => return Err("--up y or --up z".into()),
                })
            }
            "--face" => a.how.face = it.next().ok_or("--face needs an expression, e.g. smile,0.6 or \"0:rest 12:smile\"")?.clone(),
            "--bones" => a.how.bones = true,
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
    warn(&s);
    Ok(s)
}

/// What is written in the scene and does nothing.
fn warn(s: &Scene) {
    for n in kiln_ir::keys::idle(s).iter().chain(&kiln_ir::matgraph::idle_channels(s)) {
        eprintln!("warning: {n}");
    }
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
    let mut r = if input.ends_with(".json") {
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
        kiln_io::convert::import_file(Path::new(input), &o, a.how.clone()).map_err(|e| format!("{input}: {e}"))?
    };
    let gloss = kiln_io::gloss::after_import(&mut r);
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
    if let Some(g) = gloss {
        eprintln!("{g}");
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
                    errs.push(("mesh", &m.name, 0, e.to_string()));
                }
            }
        }
        for c in &s.clips {
            if let Err(e) = kiln_io::load::clip_tracks(&s, c, &mut assets) {
                errs.push(("clip", &c.name, 0, e.to_string()));
            }
        }
        for k in &s.skins {
            if let Err(e) = kiln_io::load::skin_ibm(&s, k, &mut assets) {
                errs.push(("skin", &k.name, 0, e.to_string()));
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
                    errs.push(("mat", &m.name, 0, format!("texture {} not found", t.src)));
                }
            }
        }
        for o in &s.objects {
            for (i, x) in o.strands.iter().enumerate() {
                if let Err(e) = kiln_io::hair::ready(&mut assets, x) {
                    errs.push(("strands", &o.name, i, e));
                }
            }
        }
        if !errs.is_empty() {
            let src = read(path).unwrap_or_default();
            for (kw, name, nth, e) in errs.iter().take(ERR_CAP) {
                let at = line_of(&src, kw, name, *nth);
                println!("{path}:{at}: {kw} {name}: {e} (fix the asset path or fragment)");
            }
            return Ok(ExitCode::from(1));
        }
    }
    match run_code(&s, path) {
        Ok(st) => {
            let film = kiln_io::stage::Film::new(&s, &mut Assets::quick(dir_of(path)));
            let bad = film.map(|f| f.bad).unwrap_or_default();
            if !bad.is_empty() {
                let name = |i| s.object(i).map_or("?", |o| o.name.as_str());
                bad.iter().for_each(|(i, why)| println!("{path}:0:0: cam {}: {why}", name(*i)));
                return Ok(ExitCode::from(1));
            }
            let mut l = limits::of(&s);
            if a.flags.iter().any(|f| f == "--deep") {
                l.extend(limits::bald(&s, &mut Assets::new(dir_of(path))));
            }
            let src = read(path).unwrap_or_default();
            for x in l.iter().take(ERR_CAP) {
                let at = key_of(&src, x);
                let kind = if x.fails { "" } else { "note: " };
                let name = if x.name.is_empty() { String::new() } else { format!(" {}", x.name) };
                println!("{path}:{at}: {kind}{}{name}: {}", x.kw, x.say);
            }
            if l.iter().any(|x| x.fails) {
                return Ok(ExitCode::from(1));
            }
            // what a near limit takes out of the picture goes without a trace otherwise
            for (id, say) in kiln_io::views::cuts(&s, &mut Assets::quick(dir_of(path))).unwrap_or_default() {
                let name = s.object(id).map_or("", |o| o.name.as_str());
                println!("{path}:{}: note: cam {say}", line_of(&src, "cam", name, 0));
            }
            println!("ok: {}", counts(&s));
            st.iter().for_each(|x| println!("{x}"));
            Ok(ExitCode::SUCCESS)
        }
        Err(c) => Ok(c),
    }
}

/// `line:col` of the `nth` statement `kw name ...` in a scene file (`0:0` when code or an import made it).
fn line_of(src: &str, kw: &str, name: &str, nth: usize) -> String {
    let is = |l: &str| {
        let rest = l.trim_start().strip_prefix(kw).filter(|r| r.starts_with([' ', '\t']));
        rest.map(str::trim_start).is_some_and(|r| {
            let (quoted, plain) = (format!("\"{name}\""), r.split_whitespace().next());
            name.is_empty() || r.starts_with(&quoted) || plain == Some(name)
        })
    };
    let found = src.lines().enumerate().filter(|(_, l)| is(l)).nth(nth);
    found.map_or("0:0".into(), |(i, l)| format!("{}:{}", i + 1, l.len() - l.trim_start().len() + 1))
}

/// `line:col` of the `key=` a limit is about, else of its line.
fn key_of(src: &str, l: &limits::Limit) -> String {
    let at = line_of(src, l.kw, &l.name, l.nth);
    let line = at.split(':').next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
    let text = src.lines().nth(line.wrapping_sub(1)).unwrap_or("");
    match text.find(&format!(" {}=", l.key)).filter(|_| !l.key.is_empty()) {
        Some(c) => format!("{line}:{}", text[..c].chars().count() + 2),
        None => at,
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
        .chain(s.objects.iter().flat_map(|o| &o.strands).flat_map(|x| [&x.map, &x.guides].into_iter().flatten().map(|r| r.file.clone())))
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
    if [".obj", ".stl", ".ply"].iter().any(|e| out.to_lowercase().ends_with(e)) {
        // `geo` graphs run in kiln-mcp; glTF export leaves them to the renderer
        let (s, _) = kiln_mcp::geolower::lowered(&s, &dir_of(path));
        let f = kiln_io::convert::export_mesh(&s, &mut assets, Path::new(out)).map_err(|e| format!("{path}: {e}"))?;
        println!("{} in {:.1} ms", f.join(" "), t0.elapsed().as_secs_f64() * 1e3);
        let left = |what: &str, has: fn(&kiln_ir::phys::Phys) -> bool| {
            let all = s.objects.iter().filter(|o| o.phys.as_ref().is_some_and(|p| has(p)));
            let all: Vec<String> = all.map(|o| o.name.clone()).collect();
            if !all.is_empty() {
                eprintln!("dropped: {what} ({}): only fast and pt draw them", capped(&all, 12));
            }
        };
        left("liquid and smoke", |p| p.liquid.is_some() || p.smoke.is_some());
        left("water", |p| p.water.is_some());
        return Ok(ExitCode::SUCCESS);
    }
    if a.flags.iter().any(|f| f == "--game") {
        if !out.to_lowercase().ends_with(".glb") {
            return Err("export --game writes a .glb".into());
        }
        let how = kiln_io::game::How::parse(&a.pos[1..]).map_err(|e| format!("export --game: {e}"))?;
        let name = Path::new(out).file_stem().map_or("scene".into(), |n| n.to_string_lossy().into_owned());
        let g = kiln_io::game::export_with(&s, &name, &how, &mut assets, kiln_mcp::light::tracer().as_deref_mut()).map_err(|e| format!("{path}: {e}"))?;
        write(out, &g.glb)?;
        println!("{out}: {}", g.says.join("\n"));
        return Ok(ExitCode::SUCCESS);
    }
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

/// On a new computer the graphics driver first builds the drawing programs, for minutes on some cards: said once.
#[cfg(feature = "render")]
fn say_what_it_waits_for() {
    std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if let Some((_, why)) = kiln_render::preparing().filter(|p| p.0.as_secs() >= 3) {
            eprintln!("{why}");
            return;
        }
    });
}

fn main() -> ExitCode {
    #[cfg(feature = "plugins")]
    kiln_plugin::particles::register();
    kiln_mcp::first::search_path();
    #[cfg(feature = "render")]
    say_what_it_waits_for();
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

//! The `kiln-parts` command line (also `kiln parts ...`): list, describe, make, add, bench.
use crate::params::{self, split_kv};
use crate::{catalog, find, AddOpts, Kind, PartError};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage:
  kiln-parts list
  kiln-parts describe <part>            params (JSON Schema), slots, conventions
  kiln-parts make <part> [k=v..] -o x.glb [--check]
  kiln-parts add <scene.kiln> <part> [k=v..] [--name N] [--at x,y,z] [--rot rx,ry,rz] [--scale s|x,y,z]
                 [--mat slot=material,..] [--parent P] [--rewrite]
                 creates the scene file if missing; changes only its own lines in one that is there
                 cover=<object> [density=..]: covers it with three seeds of the part (keys of `geo place`)
  kiln-parts bench [--reps 10] [--out DIR] [--json PATH]
  kiln-parts rig <scene.kiln> <Rig> [--bind <MeshObj> --weights w.json]
                 bone/ik lines from the rig landmarks; --bind: automatic weights (JSON)";

/// Run the CLI on `args` (without the program name); prints to stdout/stderr, returns the exit code.
///
/// ```
/// use std::process::ExitCode;
/// assert_eq!(kiln_parts::cli::run(vec!["list".into()]), ExitCode::SUCCESS);
/// assert_eq!(kiln_parts::cli::run(vec!["nope".into()]), ExitCode::from(2));
/// ```
pub fn run(args: Vec<String>) -> ExitCode {
    match dispatch(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {}: {}", e.code, e.msg);
            if !e.hint.is_empty() {
                eprintln!("hint: {}", e.hint);
            }
            ExitCode::from(2)
        }
    }
}

fn usage_err(msg: &str) -> PartError {
    PartError::new("usage", msg, USAGE)
}

fn dispatch(args: &[String]) -> Result<(), PartError> {
    let Some(cmd) = args.first() else {
        println!("{USAGE}");
        return Ok(());
    };
    let rest = &args[1..];
    match cmd.as_str() {
        "list" | "ls" => {
            print!("{}", crate::list_text());
            Ok(())
        }
        "describe" | "desc" => {
            let name = rest
                .first()
                .ok_or_else(|| usage_err("describe needs a part"))?;
            println!("{}", describe(name)?);
            Ok(())
        }
        "make" => cmd_make(rest),
        "add" => cmd_add(rest),
        "bench" => cmd_bench(rest),
        "rig" => cmd_rig(rest),
        "help" | "-h" | "--help" => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(usage_err(&format!("unknown command '{cmd}'"))),
    }
}

fn describe(name: &str) -> Result<String, PartError> {
    if let Some(t) = crate::rigs::find_rig(name) {
        let lms: Vec<serde_json::Value> = t
            .landmarks
            .iter()
            .map(|(n, p)| json!({"name": n, "at": p}))
            .collect();
        let bones: Vec<serde_json::Value> = t
            .bones
            .iter()
            .map(|b| json!({"name": b.name, "parent": b.parent, "head": b.head, "tail": b.tail}))
            .collect();
        let v = json!({
            "name": t.name, "description": t.desc, "kind": "rig",
            "conventions": "metres, Z-up, front faces -Y; landmarks are child empties <Rig>.<landmark>",
            "landmarks": lms, "bones": bones,
            "controls": t.controls.iter().map(|c| c.0).collect::<Vec<_>>(),
            "params": (!t.switches().is_empty()).then(|| t.switches().into_iter().map(|p| (p.to_string(), json!("on|off (default off)"))).collect::<serde_json::Map<_, _>>()),
            "next": "move landmarks onto the mesh, then `kiln-parts rig <scene> <Rig> --bind <Mesh>`",
        });
        return Ok(serde_json::to_string(&v).unwrap_or_default());
    }
    let d = find(name)?;
    let slots: Vec<serde_json::Value> = d
        .slots
        .iter()
        .map(|s| json!({"name": s.name, "uv": format!("{:?}", s.uv).to_lowercase()}))
        .collect();
    let v = json!({
        "name": d.name,
        "description": d.desc,
        "kind": if d.kind == Kind::Primitive { "primitive" } else { "part" },
        "conventions": "metres, Z-up, front faces -Y, origin at bottom centre (sits on z=0)",
        "slots": slots,
        "solid": d.solid,
        "params": params::schema(d.params),
    });
    Ok(serde_json::to_string(&v).unwrap_or_default())
}

struct Parsed {
    pos: Vec<String>,
    kv: Vec<String>,
    flags: Vec<(String, Option<String>)>,
}

fn parse(rest: &[String], with_value: &[&str], bare: &[&str]) -> Result<Parsed, PartError> {
    let mut p = Parsed {
        pos: vec![],
        kv: vec![],
        flags: vec![],
    };
    let mut i = 0;
    while i < rest.len() {
        let a = &rest[i];
        if a.starts_with('-') && a.len() > 1 && a.parse::<f64>().is_err() {
            if with_value.contains(&a.as_str()) {
                let v = rest
                    .get(i + 1)
                    .ok_or_else(|| usage_err(&format!("{a} needs a value")))?;
                p.flags.push((a.clone(), Some(v.clone())));
                i += 2;
                continue;
            }
            if bare.contains(&a.as_str()) {
                p.flags.push((a.clone(), None));
                i += 1;
                continue;
            }
            return Err(usage_err(&format!("unknown option {a}")));
        }
        if a.contains('=') {
            p.kv.push(a.clone());
        } else {
            p.pos.push(a.clone());
        }
        i += 1;
    }
    Ok(p)
}

impl Parsed {
    fn get(&self, k: &str) -> Option<&str> {
        self.flags
            .iter()
            .rev()
            .find(|(f, _)| f == k)
            .and_then(|(_, v)| v.as_deref())
    }
    fn has(&self, k: &str) -> bool {
        self.flags.iter().any(|(f, _)| f == k)
    }
}

fn vec3(s: &str, what: &str) -> Result<[f32; 3], PartError> {
    let v: Vec<f32> = s
        .split(',')
        .map(|x| x.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| usage_err(&format!("{what}: expected x,y,z numbers, got {s:?}")))?;
    match v.len() {
        1 => Ok([v[0]; 3]),
        3 => Ok([v[0], v[1], v[2]]),
        _ => Err(usage_err(&format!("{what}: expected 3 numbers, got {s:?}"))),
    }
}

fn cmd_make(rest: &[String]) -> Result<(), PartError> {
    let a = parse(rest, &["-o", "--out"], &["--check"])?;
    let name = a
        .pos
        .first()
        .ok_or_else(|| usage_err("make needs a part"))?;
    let out = a
        .get("-o")
        .or(a.get("--out"))
        .ok_or_else(|| usage_err("make needs -o out.glb"))?;
    let t0 = Instant::now();
    let made = crate::make(name, &split_kv(&a.kv)?)?;
    let mut glb = made.glb()?;
    // a plant on its own has its bark and leaves with it
    let bark = crate::bark::Kind::of(name, &made.params);
    let leaf = crate::sprig::of(name, &made.params);
    let mut pics = vec![];
    for (i, s) in made.slots.iter().enumerate() {
        match (*s, bark, leaf) {
            ("bark", Some(b), _) => pics.push((i, b.files()?, false)),
            ("leaf", _, Some(l)) => pics.push((i, crate::sprig::files(l)?, true)),
            _ => {}
        }
    }
    if !pics.is_empty() {
        glb =
            crate::build::add_pictures(&glb, &pics).map_err(|e| PartError::new("export", e, ""))?;
    }
    crate::write_atomic(Path::new(out), &glb)?;
    let ms = t0.elapsed().as_secs_f64() * 1e3;
    let bb = made.mesh.aabb();
    println!(
        "wrote {out} {} B tris={} size={:.4}x{:.4}x{:.4} slots={} hash={} {ms:.2}ms",
        glb.len(),
        made.mesh.triangulated().faces.len(),
        bb.max.x - bb.min.x,
        bb.max.y - bb.min.y,
        bb.max.z - bb.min.z,
        made.slots.join(","),
        made.hash()
    );
    if a.has("--check") {
        let inv = made.invariants();
        println!(
            "check watertight={} manifold={} components={} volume={:.6} valid_solid={}",
            inv.watertight,
            inv.non_manifold_edges == 0 && inv.non_manifold_verts == 0,
            inv.components,
            inv.volume,
            inv.is_valid_solid()
        );
    }
    for w in &made.warnings {
        eprintln!("warning: {w}");
    }
    Ok(())
}

fn cmd_add(rest: &[String]) -> Result<(), PartError> {
    let a = parse(
        rest,
        &["--name", "--at", "--rot", "--scale", "--mat", "--parent"],
        &["--rewrite"],
    )?;
    let (Some(scene_path), Some(part)) = (a.pos.first(), a.pos.get(1)) else {
        return Err(usage_err("add needs <scene.kiln> <part>"));
    };
    let scene_path = PathBuf::from(scene_path);
    let mut opts = AddOpts {
        name: a.get("--name").map(str::to_string),
        parent: a.get("--parent").map(str::to_string),
        ..Default::default()
    };
    if let Some(s) = a.get("--at") {
        opts.pos = vec3(s, "--at")?;
    }
    if let Some(s) = a.get("--rot") {
        opts.rot_deg = vec3(s, "--rot")?;
    }
    if let Some(s) = a.get("--scale") {
        opts.scale = vec3(s, "--scale")?;
    }
    if let Some(s) = a.get("--mat") {
        for pair in s.split(',') {
            let (k, v) = pair
                .split_once('=')
                .ok_or_else(|| usage_err("--mat expects slot=material[,slot=material]"))?;
            opts.mats.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let mut src = String::new();
    let mut scene = if scene_path.exists() {
        src = std::fs::read_to_string(&scene_path)
            .map_err(|e| PartError::new("io", format!("{}: {e}", scene_path.display()), ""))?;
        kiln_lang::seq::parse_scene(&src).map_err(|errs| {
            PartError::new(
                "scene_parse",
                errs.iter()
                    .take(3)
                    .map(|e| e.to_string())
                    .collect::<Vec<_>>()
                    .join("; "),
                "fix the .kiln file first (`kiln check`)",
            )
        })?
    } else {
        let stem = scene_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "scene".into());
        kiln_ir::Scene::new(&stem)
    };
    let project = scene_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let kv = split_kv(&a.kv)?;
    let cover = kv.iter().any(|(k, _)| k == "cover");
    let mut said = String::new();
    let mut geo = String::new();
    if cover {
        geo = format!(
            "geo {} ",
            crate::cover(&mut scene, &project, part, &kv, &opts)?
        );
    } else {
        said = crate::add_part(&mut scene, &project, part, &kv, &opts)?.summary(scene.rev);
    }
    let anew = a.flags.iter().any(|f| f.0 == "--rewrite");
    let note = kiln_lang::filetext::update(&scene_path, &src, &scene, &scene_path, anew)
        .map_err(|(code, msg, hint)| PartError::new(code, msg, hint))?;
    if cover {
        let text = kiln_lang::print(&scene);
        said = text
            .lines()
            .find(|l| l.starts_with(&geo))
            .unwrap_or(&geo)
            .to_string();
    }
    println!("{said}");
    note.iter().for_each(|n| println!("! {n}"));
    Ok(())
}

fn load_scene(scene_path: &Path) -> Result<kiln_ir::Scene, PartError> {
    let src = std::fs::read_to_string(scene_path)
        .map_err(|e| PartError::new("io", format!("{}: {e}", scene_path.display()), ""))?;
    kiln_lang::seq::parse_scene(&src).map_err(|errs| {
        PartError::new(
            "scene_parse",
            errs.iter()
                .take(3)
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("; "),
            "fix the .kiln file first (`kiln check`)",
        )
    })
}

fn cmd_rig(rest: &[String]) -> Result<(), PartError> {
    let a = parse(rest, &["--bind", "--weights"], &[])?;
    let (Some(scene_path), Some(rig)) = (a.pos.first(), a.pos.get(1)) else {
        return Err(usage_err("rig needs <scene.kiln> <Rig>"));
    };
    let scene_path = PathBuf::from(scene_path);
    let scene = load_scene(&scene_path)?;
    let r = crate::rigs::scene_rig(&scene, rig)?;
    let bones = crate::rigs::fit(r.template, &r.landmarks, r.with_optional)?;
    print!("{}", crate::rigs::rig_lines(rig, r.template, &bones));
    if let Some(mesh) = a.get("--bind") {
        let out = a
            .get("--weights")
            .ok_or_else(|| usage_err("--bind needs --weights <out.json>"))?;
        let project = scene_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let m = crate::rigs::scene_mesh(&scene, &project, mesh)?;
        let t0 = Instant::now();
        let (arm, w) = crate::rigs::bind(&bones, &r.world, &m.verts, &m.polys)?;
        let ms = t0.elapsed().as_secs_f64() * 1e3;
        let names: Vec<&str> = arm.bones.iter().map(|b| b.def.name.as_str()).collect();
        let v = json!({
            "rig": rig, "mesh": mesh, "bones": names,
            "weights": w.iter().map(|vw| vw.iter().map(|(b, x)| json!([b, x])).collect::<Vec<_>>()).collect::<Vec<_>>(),
            "remap": m.remap,
        });
        std::fs::write(out, v.to_string()).map_err(|e| PartError::new("io", e.to_string(), ""))?;
        println!(
            "# bound {mesh}: {} verts (welded), {} bones, {ms:.1} ms -> {out}",
            m.verts.len(),
            names.len()
        );
    }
    Ok(())
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) * 0.5
    }
}

fn cmd_bench(rest: &[String]) -> Result<(), PartError> {
    let a = parse(rest, &["--reps", "--out", "--json"], &[])?;
    let reps: usize = a
        .get("--reps")
        .unwrap_or("10")
        .parse()
        .map_err(|_| usage_err("--reps N"))?;
    let out = PathBuf::from(a.get("--out").unwrap_or("bench-out"));
    std::fs::create_dir_all(&out)
        .map_err(|e| PartError::new("io", format!("{}: {e}", out.display()), ""))?;
    let mut rows = Vec::new();
    for d in catalog() {
        let p = params::defaults(d.params);
        let mut gen = Vec::new();
        let mut total = Vec::new();
        let mut tris = 0;
        let mut bytes = 0;
        for _ in 0..reps.max(1) {
            let t0 = Instant::now();
            let made = crate::make_with(d, p.clone())?;
            let t1 = Instant::now();
            let glb = made.glb()?;
            std::fs::write(out.join(format!("{}.glb", d.name)), &glb)
                .map_err(|e| PartError::new("io", e.to_string(), ""))?;
            let t2 = Instant::now();
            gen.push((t1 - t0).as_secs_f64() * 1e3);
            total.push((t2 - t0).as_secs_f64() * 1e3);
            tris = made.mesh.triangulated().faces.len();
            bytes = glb.len();
        }
        let (g, t) = (median(&mut gen), median(&mut total));
        let bar = if d.kind == Kind::Primitive { 2.0 } else { 20.0 };
        rows.push((d.name, d.kind, g, t, bar, tris, bytes));
    }
    let mut lines = Vec::new();
    println!("part kind gen_ms total_ms bar_ms ok tris bytes   (median of {reps})");
    for (name, kind, g, t, bar, tris, bytes) in &rows {
        let k = if *kind == Kind::Primitive {
            "prim"
        } else {
            "part"
        };
        println!(
            "{name} {k} {g:.3} {t:.3} {bar} {} {tris} {bytes}",
            if t <= bar { "ok" } else { "SLOW" }
        );
        lines.push(
            json!({"part": name, "kind": k, "gen_ms": g, "total_ms": t, "bar_ms": bar,
            "ok": t <= bar, "tris": tris, "bytes": bytes, "reps": reps}),
        );
    }
    let mut sorted: Vec<_> = rows.iter().collect();
    sorted.sort_by(|a, b| b.3.total_cmp(&a.3));
    println!(
        "slowest: {}",
        sorted
            .iter()
            .take(3)
            .map(|r| format!("{} {:.2}ms", r.0, r.3))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let fails = rows.iter().filter(|r| r.3 > r.4).count();
    println!("bars: {} of {} within bar", rows.len() - fails, rows.len());
    if let Some(j) = a.get("--json") {
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(j, text).map_err(|e| PartError::new("io", e.to_string(), ""))?;
    }
    Ok(())
}

//! `kiln sim`: simulate a scene's rigid bodies and cloth, keep the bake, and say what happened. The first line is
//! the summary an agent needs; the rest is one line per body or cloth (capped), then notes.
use kiln_io::glb::Assets;
use kiln_io::phys::Cache;
use kiln_phys::{particles::ParticleReport, Report};
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage: kiln sim <scene.kiln> [--json] [--fresh] [--all]
  bakes physics into <scene dir>/.kiln-cache/phys (render, view, export and blender then reuse it)
  --fresh  simulate even when a bake exists   --all  every body, not the first 20   --json  the full report";

pub fn run(rest: &[String]) -> ExitCode {
    match go(rest) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("kiln sim: {e}");
            ExitCode::from(2)
        }
    }
}

fn go(rest: &[String]) -> Result<ExitCode, String> {
    let (mut path, mut json, mut fresh, mut all) = (None, false, false, false);
    for a in rest {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            "--json" => json = true,
            "--fresh" => fresh = true,
            "--all" => all = true,
            f if f.starts_with('-') => return Err(format!("unknown option {f}\n{USAGE}")),
            p => path = Some(p.to_string()),
        }
    }
    let path = path.ok_or(USAGE)?;
    let s = match crate::load(&path) {
        Ok(s) => s,
        Err(c) => return Ok(c),
    };
    let dir = crate::dir_of(&path);
    if let Err(c) = crate::run_code(&s, &path) {
        return Ok(c);
    }
    // geo graphs first, as every renderer does: they can make the colliders
    let s = kiln_mcp::geolower::lowered(&s, &dir).0.into_owned();
    let s = kiln_io::water::without(&s).into_owned();
    if !s.has_phys() {
        println!("no physics: the scene has no body, cloth or particles line (kiln guide physics)");
        return Ok(ExitCode::SUCCESS);
    }
    let t0 = Instant::now();
    let mut assets = Assets::new(&dir);
    let cache = if fresh { Cache::Fresh } else { Cache::Use };
    let b = kiln_io::phys::bake(&s, &mut assets, cache).map_err(|e| format!("{path}: {e}"))?;
    let secs = t0.elapsed().as_secs_f64();
    if json {
        let v = serde_json::json!({"key": b.key, "cached": b.cached, "seconds": secs,
            "rigid_ms": b.ms[0], "cloth_ms": b.ms[1], "particle_ms": b.particle_ms, "report": b.report});
        println!("{}", serde_json::to_string_pretty(&v).unwrap());
        return Ok(ExitCode::SUCCESS);
    }
    println!(
        "{}",
        summary(&b.report, b.cached, secs, b.ms, b.particle_ms)
    );
    lines(&b.report, if all { usize::MAX } else { 20 });
    let dir = kiln_io::phys::cache_dir(&dir);
    let bin = dir.join(format!("{}.bin", b.key));
    if bin.is_file() {
        println!("bake {}", bin.display());
    }
    if !b.clouds.is_empty() {
        let mb = b.clouds.iter().map(|c| c.data.bytes()).sum::<u64>() as f64 / 1e6;
        println!("particle bakes {mb:.1} MB in {}", dir.display());
    }
    Ok(ExitCode::SUCCESS)
}

/// One line: what moved, whether it settled, how clean the contacts are, and the time.
fn summary(r: &Report, cached: bool, secs: f64, ms: [f64; 2], particles: f64) -> String {
    let active: Vec<_> = r.bodies.iter().filter(|b| b.kind == "active").collect();
    let asleep = active.iter().filter(|b| b.rest.is_some()).count();
    let mut t = format!("sim {}..{}:", r.frames[0], r.frames[1]);
    if !active.is_empty() {
        t += &format!(
            " {} active bodies, {asleep} at rest, {} contacts, worst overlap {:.2} mm",
            active.len(),
            r.contacts,
            r.depth * 1e3
        );
        if let Some((f, a, b)) = &r.depth_at {
            t += &format!(" ({a} / {b}, frame {f})");
        }
        t += &format!(", {:.2} mm at the end", r.rest_depth * 1e3);
    }
    if !r.cloths.is_empty() {
        let deep = r.cloths.iter().map(|c| c.depth).fold(0.0, f64::max);
        let max = r.cloths.iter().map(|c| c.stretch[1]).fold(0.0, f64::max);
        t += &format!(
            "{} {} cloth, stretch max {:.1}%, worst overlap {:.2} mm",
            if active.is_empty() { "" } else { ";" },
            r.cloths.len(),
            max * 100.0,
            deep * 1e3
        );
    }
    if !r.softs.is_empty() {
        let least = r.softs.iter().map(|s| s.volume[0]).fold(1.0, f64::min);
        t += &format!(
            "{} {} soft, volume at least {:.1}%",
            if active.is_empty() && r.cloths.is_empty() { "" } else { ";" },
            r.softs.len(),
            least * 100.0
        );
    }
    if !r.particles.is_empty() {
        let sum = |f: fn(&ParticleReport) -> usize| r.particles.iter().map(f).sum::<usize>();
        t += &format!(
            "{} {} particle systems, {} born, {} alive at the end",
            if active.is_empty() && r.cloths.is_empty() && r.softs.is_empty() {
                ""
            } else {
                ";"
            },
            r.particles.len(),
            sum(|p| p.born),
            sum(|p| p.alive)
        );
    }
    let n = (r.frames[1] - r.frames[0] + 1).max(1) as f64;
    if cached {
        t + &format!("; from the cache in {:.0} ms", secs * 1e3)
    } else {
        t + &format!(
            "; {secs:.1} s ({:.1} ms/frame)",
            (ms[0] + ms[1] + particles) / n
        )
    }
}

fn lines(r: &Report, cap: usize) {
    let moving = |b: &&kiln_phys::BodyReport| b.kind == "active";
    for b in r.bodies.iter().filter(moving).take(cap) {
        let hit = b
            .contact
            .map_or("touches nothing".into(), |f| format!("first contact {f}"));
        let rest = match b.rest {
            Some(f) => format!("at rest from {f}"),
            None => format!("still moving, {:.3} m/s", b.speed),
        };
        println!(
            "  body {} {} {:.3} kg: {hit}, {rest}",
            b.name, b.shape, b.mass
        );
    }
    let n = r.bodies.iter().filter(moving).count();
    if n > cap {
        println!("  +{} more bodies (--all)", n - cap);
    }
    for c in &r.cloths {
        // a thread of a millimetre may be ten times as long and nobody sees it, one of a centimetre may not
        let ([x, y, z], l) = c.tight;
        let far = if c.stretch[1] > 0.5 { format!(" (an edge of {:.1} mm at {x:.2},{y:.2},{z:.2})", l * 1e3) } else { String::new() };
        println!(
            "  cloth {}: {} points, {} substeps, {} pinned, stretch mean {:.2}% max {:.2}%{}, {} touching, {} self crossings, {:.3} m/s",
            c.name, c.verts, c.substeps, c.pinned, c.stretch[0] * 100.0, c.stretch[1] * 100.0, far, c.touching, c.crossings, c.speed
        );
    }
    for s in r.softs.iter().take(cap) {
        println!(
            "  soft {}: {:.3} kg, {} cells, {} substeps, first contact {}, volume at least {:.1}%, {:.1}% at the end, worst overlap {:.2} mm, {:.3} m/s",
            s.name, s.mass, s.boxes, s.substeps, s.contact.map_or("never".into(), |f| f.to_string()),
            s.volume[0] * 100.0, s.volume[1] * 100.0, s.depth * 1e3, s.speed
        );
    }
    for p in r.particles.iter().take(cap) {
        println!(
            "  particles {}: {} born, {} alive at the end, {} at most, {} hits, {:.2} m/s",
            p.name, p.born, p.alive, p.peak, p.hits, p.speed
        );
    }
    for x in r.notes.iter().take(8) {
        println!("  note: {x}");
    }
}

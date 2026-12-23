//! kiln-render-bench: resident-session playback benchmark.
//!
//! Loads one or more scenes into ONE session (uploaded once), plays their animation with incremental updates
//! and prints per-frame timing (first / warm median / p95 / max, with the update / render / readback split),
//! upload time, peak VRAM and the device. Optional: PNGs of chosen frames, an MP4 of the range, a
//! `sequence.json` played as cuts across resident shots.

use kiln_render::{
    Cut, Frame, GltfOptions, GltfScene, Mode, RenderRequest, Session, ShotId, VideoOptions,
};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage: kiln-render-bench [options] <scene-dir|scene.glb|scene.kiln|sequence.json>...
  --res WxH          output size (1920x1080)
  --mode fast|pt     render mode (fast)
  --spp N            pt samples per pixel (16)
  --samples N        fast samples per frame: 1 = preview (default), N > 1 = final quality (accumulated)
  --denoise D        pt denoiser: oidn (default; Kiln's own when the library is missing), kiln, off
  --shutter F        motion blur, frames the shutter is open (0 = off; default: the scene's)
  --seed N           pt seed (default: the renderer's)
  --seeds N          pt: play N loops with seeds N0, N0+1, ... (N0 = --seed or 1000) and save the mean of the
                     saved frames over all loops (a reference made of N independent renders)
  --frames A..B      source frames, inclusive (default: each timeline)
  --loops N          play the range N times (1)
  --env-dir DIR      converted world HDRIs (repeatable)
  --no-glare         ignore the compositor Glare (Bloom) node (mapped by default)
  --tonemap NAME     override the view transform (agx, standard, filmic, ...)
  --audit            opt-in CPU post + audit path (slow)
  --ir               import with kiln-io and load as a kiln-ir scene (Session::load path)
  --save DIR         write PNGs of --save-frames to DIR/<scene>/frame_NNNN.png
  --save-frames L    comma list (default 0,30,59)
  --mp4 PATH         encode the range (or the sequence) to MP4 in one render_sequence call
  --no-play          skip the playback loop (with --mp4: end-to-end MP4 timing only)
  --json PATH        append one JSON line per run
  --frame-list       add every played frame to the JSON as play.frame_list [[loop, frame, wall_ms], ...]";

struct Args {
    inputs: Vec<PathBuf>,
    w: u32,
    h: u32,
    mode: Mode,
    spp: u32,
    samples: u32,
    denoise: kiln_render::Denoise,
    shutter: Option<f64>,
    seed: Option<u32>,
    seeds: usize,
    frames: Option<(i64, i64)>,
    loops: usize,
    env_dirs: Vec<PathBuf>,
    glare: bool,
    tonemap: Option<jolteon_ir::ToneMapper>,
    audit: bool,
    ir: bool,
    save: Option<PathBuf>,
    save_frames: Vec<i64>,
    mp4: Option<PathBuf>,
    play: bool,
    json: Option<PathBuf>,
    frame_list: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        inputs: vec![],
        w: 1920,
        h: 1080,
        mode: Mode::Fast,
        spp: 16,
        samples: 1,
        denoise: kiln_render::Denoise::Oidn,
        shutter: None,
        seed: None,
        seeds: 0,
        frames: None,
        loops: 1,
        env_dirs: vec![],
        glare: true,
        tonemap: None,
        audit: false,
        ir: false,
        save: None,
        save_frames: vec![0, 30, 59],
        mp4: None,
        play: true,
        json: None,
        frame_list: false,
    };
    let mut it = std::env::args().skip(1);
    let need = |it: &mut dyn Iterator<Item = String>, f: &str| {
        it.next().ok_or(format!("{f} needs a value"))
    };
    while let Some(s) = it.next() {
        match s.as_str() {
            "--res" => {
                let v = need(&mut it, &s)?;
                let (w, h) = v.split_once('x').ok_or("--res WxH")?;
                a.w = w.parse().map_err(|_| "--res width")?;
                a.h = h.parse().map_err(|_| "--res height")?;
            }
            "--mode" => a.mode = Mode::parse(&need(&mut it, &s)?).ok_or("--mode fast|pt")?,
            "--spp" => a.spp = need(&mut it, &s)?.parse().map_err(|_| "--spp N")?,
            "--samples" => a.samples = need(&mut it, &s)?.parse().map_err(|_| "--samples N")?,
            "--denoise" => {
                a.denoise = kiln_render::Denoise::parse(&need(&mut it, &s)?).ok_or("--denoise oidn|kiln|off")?
            }
            "--shutter" => a.shutter = Some(need(&mut it, &s)?.parse().map_err(|_| "--shutter F")?),
            "--seed" => a.seed = Some(need(&mut it, &s)?.parse().map_err(|_| "--seed N")?),
            "--seeds" => a.seeds = need(&mut it, &s)?.parse().map_err(|_| "--seeds N")?,
            "--frames" => {
                let v = need(&mut it, &s)?;
                let (x, y) = v.split_once("..").ok_or("--frames A..B")?;
                a.frames = Some((
                    x.parse().map_err(|_| "--frames A")?,
                    y.parse().map_err(|_| "--frames B")?,
                ));
            }
            "--loops" => a.loops = need(&mut it, &s)?.parse().map_err(|_| "--loops N")?,
            "--env-dir" => a.env_dirs.push(need(&mut it, &s)?.into()),
            "--glare" => a.glare = true,
            "--no-glare" => a.glare = false,
            "--tonemap" => {
                let v = need(&mut it, &s)?;
                a.tonemap = Some(
                    jolteon_ir::ToneMapper::from_str_opt(&v)
                        .ok_or("--tonemap: unknown view transform")?,
                )
            }
            "--audit" => a.audit = true,
            "--ir" => a.ir = true,
            "--save" => a.save = Some(need(&mut it, &s)?.into()),
            "--save-frames" => {
                a.save_frames = need(&mut it, &s)?
                    .split(',')
                    .map(|x| {
                        x.trim()
                            .parse::<i64>()
                            .map_err(|_| "--save-frames list".to_string())
                    })
                    .collect::<Result<_, _>>()?
            }
            "--mp4" => a.mp4 = Some(need(&mut it, &s)?.into()),
            "--no-play" => a.play = false,
            "--json" => a.json = Some(need(&mut it, &s)?.into()),
            "--frame-list" => a.frame_list = true,
            "-h" | "--help" => return Err(USAGE.into()),
            x if x.starts_with("--") => return Err(format!("unknown option {x}\n{USAGE}")),
            _ => a.inputs.push(s.into()),
        }
    }
    if a.inputs.is_empty() {
        return Err(USAGE.into());
    }
    if a.seeds > 0 {
        a.loops = a.seeds;
    }
    Ok(a)
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[i.min(sorted.len() - 1)]
}

fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    pct(&s, 0.5)
}

fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// A scene to load: path, name, source frame range (from a sequence strip).
type PlannedScene = (PathBuf, String, Option<(i64, i64)>);

/// Import a glTF scene dir / file into kiln-ir with kiln-io and load it through `Session::load_ir_with`
/// (the kiln-ir input path). Returns the shot and the import + export ms.
fn load_ir(s: &mut Session, path: &Path, opts: &GltfOptions) -> Result<(ShotId, f64), String> {
    let t0 = Instant::now();
    let (glb, ex) = kiln_render::scene_files(path, None);
    let extras = match ex {
        Some(p) => Some(
            serde_json::from_str(
                &std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?,
            )
            .map_err(|e| format!("{}: {e}", p.display()))?,
        ),
        None => None,
    };
    let base = glb.parent().map(Path::to_path_buf).unwrap_or_default();
    let imp = kiln_io::import::import_gltf(
        &glb,
        &kiln_io::import::ImportOpts {
            extras,
            base: Some(base.clone()),
            ..Default::default()
        },
    )
    .map_err(|e| format!("kiln-io import: {e}"))?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let mut assets = kiln_render::Assets::new(base);
    let ir_opts = kiln_render::IrOptions {
        gltf: opts.clone(),
        ..Default::default()
    };
    let shot = s
        .load_ir_with(&imp.scene, &mut assets, &ir_opts)
        .map_err(|e| e.to_string())?;
    Ok((shot, ms))
}

/// Parse a `.kiln` scene with kiln-lang and load it as kiln-mcp's native backend does (`Session::load_ir_with`,
/// assets next to the scene). Returns the shot and the parse ms.
fn load_kiln(s: &mut Session, path: &Path, opts: &GltfOptions) -> Result<(ShotId, f64), String> {
    let t0 = Instant::now();
    let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let scene = kiln_lang::parse(&src).map_err(|e| {
        let msgs: Vec<String> = e.iter().map(|x| x.to_string()).collect();
        format!("{}: {}", path.display(), msgs.join("; "))
    })?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let mut assets = kiln_render::Assets::new(path.parent().unwrap_or(Path::new(".")));
    // `code` blocks and graphs first, as `kiln render` does
    let scene = kiln_io::code::lowered(&scene, &mut assets)
        .map_err(|e| format!("{}: {}", path.display(), e[0]))?
        .0
        .into_owned();
    let mut low = kiln_io::geo::lowered(&scene, &mut assets).0;
    let t1 = Instant::now();
    for r in kiln_io::geo::raised(&scene, &mut low, &mut assets) {
        eprintln!("relief {}: {:.3} m, {:.1} px at {:.1} m, {} triangles, {:.0} ms {}", r.obj, r.deep, r.px, r.dist, r.tris, r.ms, r.why.unwrap_or(""));
    }
    eprintln!("relief in all {:.0} ms", t1.elapsed().as_secs_f64() * 1000.0);
    let scene = low;
    let ir_opts = kiln_render::IrOptions {
        gltf: opts.clone(),
        ..Default::default()
    };
    let shot = s
        .load_ir_with(&scene, &mut assets, &ir_opts)
        .map_err(|e| e.to_string())?;
    Ok((shot, ms))
}

/// A planned clip: shot + source range + name.
struct Clip {
    name: String,
    shot: ShotId,
    start: i64,
    frames: usize,
}

fn save_png(dir: &Path, scene: &str, frame: i64, f: &Frame) -> Result<(), String> {
    let d = dir.join(scene);
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    f.save_png(&d.join(format!("frame_{frame:04}.png")))
        .map_err(|e| e.to_string())
}

fn run(a: &Args, t_main: Instant) -> Result<(), String> {
    let mut s = Session::new().map_err(|e| e.to_string())?;
    let req = RenderRequest {
        mode: a.mode,
        spp: if a.mode == Mode::Pt { a.spp } else { a.samples },
        audit: a.audit,
        tonemap: a.tonemap,
        denoise: a.denoise,
        ..RenderRequest::fast(a.w, a.h)
    };
    if let Some(seed) = a.seed {
        s.set_pt_seed(seed);
    }
    s.set_shutter(a.shutter);
    let opts = GltfOptions {
        extras: kiln_render::extras::ExtrasOptions {
            env_dirs: a.env_dirs.clone(),
            glare: a.glare,
        },
        aspect: Some(a.w as f32 / a.h as f32),
        ..GltfOptions::default()
    };
    // Plan clips (a sequence.json expands into its strips).
    let mut plan: Vec<PlannedScene> = vec![];
    let mut is_sequence = false;
    for p in &a.inputs {
        if p.extension().and_then(|e| e.to_str()) == Some("json") {
            is_sequence = true;
            let v: Value = serde_json::from_str(
                &std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?,
            )
            .map_err(|e| format!("{}: {e}", p.display()))?;
            let base = p.parent().unwrap_or(Path::new("."));
            for st in v["strips"].as_array().ok_or("sequence.json: no strips")? {
                let src = st["source"].as_str().ok_or("strip without source")?;
                let dir = base
                    .join(src)
                    .parent()
                    .map(Path::to_path_buf)
                    .ok_or("strip source")?;
                let r = &st["source_frames"];
                let range = (r[0].as_i64().unwrap_or(0), r[1].as_i64().unwrap_or(0));
                plan.push((
                    dir,
                    st["strip"].as_str().unwrap_or("strip").to_string(),
                    Some(range),
                ));
            }
        } else {
            let name = if p.is_dir() {
                p.file_name()
            } else {
                p.file_stem()
            };
            plan.push((
                p.clone(),
                name.and_then(|n| n.to_str()).unwrap_or("scene").to_string(),
                None,
            ));
        }
    }
    let mut clips = vec![];
    let mut loads = vec![];
    for (path, name, range) in &plan {
        let t0 = Instant::now();
        let (shot, parse_ms, moving, channels) = if path.extension().and_then(|e| e.to_str())
            == Some("kiln")
        {
            let (shot, ms) = load_kiln(&mut s, path, &opts).map_err(|e| format!("{name}: {e}"))?;
            (shot, ms, 0, 0)
        } else if a.ir {
            let (shot, ms) = load_ir(&mut s, path, &opts).map_err(|e| format!("{name}: {e}"))?;
            (shot, ms, 0, 0)
        } else {
            let src = GltfScene::load(path, &opts).map_err(|e| format!("{name}: {e}"))?;
            let parse_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let (moving, channels) = (src.moving_objects(), src.channel_count());
            let shot = s
                .load_source(Box::new(src))
                .map_err(|e| format!("{name}: {e}"))?;
            (shot, parse_ms, moving, channels)
        };
        let info = s.shot_info(shot).map_err(|e| e.to_string())?.clone();
        let (a0, b0) = range
            .or(a.frames)
            .unwrap_or((info.timeline.start, info.timeline.end));
        println!(
            "load {name}: parse_ms={:.1} upload_ms={:.1} upload_mib={:.1} objects={} dynamic={} moving={} channels={} deform_verts={} lights={} frames={}..{} fps={}{}",
            parse_ms, info.upload_ms, info.upload_bytes as f64 / 1048576.0, info.objects, info.dynamic_objects, moving,
            channels, info.deform_vertices, info.lights, a0, b0, info.timeline.fps,
            if info.warnings.is_empty() { String::new() } else { format!(" warnings={}", info.warnings.len()) }
        );
        for w in info.warnings.iter().take(3) {
            println!("  warn: {}", w.chars().take(160).collect::<String>());
        }
        loads.push(json!({"scene": name, "parse_ms": r2(parse_ms), "upload_ms": r2(info.upload_ms),
            "upload_mib": r2(info.upload_bytes as f64 / 1048576.0), "objects": info.objects,
            "dynamic": info.dynamic_objects, "deform_verts": info.deform_vertices, "channels": channels}));
        clips.push(Clip {
            name: name.clone(),
            shot,
            start: a0,
            frames: (b0 - a0 + 1).max(0) as usize,
        });
    }
    let load_total_ms = t_main.elapsed().as_secs_f64() * 1000.0;
    let warm_ms = s.warm(&req).map_err(|e| e.to_string())?;
    let label = s.label(&req);
    println!(
        "device=\"{}\" {label} res={}x{} warm_ms={warm_ms:.1}",
        s.device_name(),
        a.w,
        a.h
    );
    let mut out = json!({"device": s.device_name(), "mode": a.mode.as_str(), "engine": kiln_render::ENGINE,
        "res": format!("{}x{}", a.w, a.h), "spp": label.spp, "loads": loads, "warm_ms": r2(warm_ms),
        "load_total_ms": r2(load_total_ms), "sequence": is_sequence});

    // Playback: every clip in order (cuts reset history), `loops` times.
    if a.play {
        let mut walls = vec![];
        let (mut up, mut rd, mut rb) = (vec![], vec![], vec![]);
        let mut cut_ms = vec![];
        let mut per_clip = vec![];
        let mut frame_list = vec![];
        let mut first = None;
        let mut den: Vec<f64> = vec![];
        let mut den_name = "none";
        let mut blur: Vec<kiln_render::MotionStats> = vec![];
        // per stage: its ms in every warm frame
        let mut stages: Vec<(&'static str, Vec<f64>)> = vec![];
        // --seeds: per saved frame, the sum of every loop's pixels and the last frame (for its label).
        let mut acc: Vec<(String, i64, Vec<u32>, Frame)> = vec![];
        for lp in 0..a.loops {
            if a.seeds > 0 {
                s.set_pt_seed(a.seed.unwrap_or(1000) + lp as u32);
            }
            for c in &clips {
                s.activate(c.shot).map_err(|e| e.to_string())?;
                s.reset_history();
                let mut cw = vec![];
                for k in 0..c.frames {
                    let f = c.start + k as i64;
                    let t0 = Instant::now();
                    let fr = s
                        .render_frame(f, &req)
                        .map_err(|e| format!("{} frame {f}: {e}", c.name))?;
                    let wall = t0.elapsed().as_secs_f64() * 1000.0;
                    let st = s.take_stages();
                    if first.is_some() {
                        for (n, ms) in st {
                            match stages.iter_mut().find(|e| e.0 == n) {
                                Some(e) => e.1.push(ms),
                                None => stages.push((n, vec![ms])),
                            }
                        }
                    }
                    if first.is_none() {
                        first = Some(wall);
                        println!(
                            "first_frame update={:.2} render={:.2} readback={:.2}",
                            fr.timing.update_ms, fr.timing.render_ms, fr.timing.readback_ms
                        );
                    } else {
                        if a.mode == Mode::Pt {
                            let (n, ms) = s.last_denoise();
                            den_name = n;
                            den.push(ms);
                        }
                        blur.extend(s.last_motion());
                        walls.push(wall);
                        up.push(fr.timing.update_ms);
                        rd.push(fr.timing.render_ms);
                        rb.push(fr.timing.readback_ms);
                    }
                    if k == 0 {
                        cut_ms.push(wall);
                    }
                    cw.push(wall);
                    if a.frame_list {
                        frame_list.push(json!([lp, f, r2(wall)]));
                    }
                    if a.seeds > 0 && a.save.is_some() && a.save_frames.contains(&f) {
                        match acc.iter_mut().find(|e| e.0 == c.name && e.1 == f) {
                            Some(e) => e.2.iter_mut().zip(&fr.rgba).for_each(|(x, y)| *x += u32::from(*y)),
                            None => acc.push((c.name.clone(), f, fr.rgba.iter().map(|&y| u32::from(y)).collect(), fr.clone())),
                        }
                    } else if lp == 0 {
                        if let Some(dir) = &a.save {
                            if a.save_frames.contains(&f) {
                                save_png(dir, &c.name, f, &fr)?;
                            }
                        }
                    }
                }
                if lp == 0 {
                    let mut sc = cw[1.min(cw.len())..].to_vec();
                    sc.sort_by(f64::total_cmp);
                    per_clip.push(json!({"scene": c.name, "frames": c.frames, "median_ms": r2(pct(&sc, 0.5)),
                        "p95_ms": r2(pct(&sc, 0.95)), "max_ms": r2(sc.last().copied().unwrap_or(0.0))}));
                }
            }
        }
        if let Some(dir) = &a.save {
            for (name, f, sum, mut fr) in acc {
                let n = a.loops.max(1) as u32;
                fr.rgba = sum.iter().map(|&x| ((x + n / 2) / n).min(255) as u8).collect();
                save_png(dir, &name, f, &fr)?;
            }
        }
        if !den.is_empty() {
            println!("denoise={den_name} denoise_ms={:.2} (median)", median(&den));
            out["denoise"] = json!(den_name);
            out["denoise_ms"] = json!(r2(median(&den)));
        }
        if a.mode == Mode::Pt && !stages.is_empty() {
            let line: Vec<String> = stages.iter().map(|(n, v)| format!("{n}={:.1}", median(v))).collect();
            println!("stages_ms {} (medians)", line.join(" "));
            out["stages_ms"] = stages.iter().map(|(n, v)| (n.to_string(), json!(r2(median(v))))).collect::<serde_json::Map<_, _>>().into();
        }
        if !blur.is_empty() {
            let of = |f: fn(&kiln_render::MotionStats) -> f64| median(&blur.iter().map(f).collect::<Vec<_>>());
            println!(
                "motion blur: {} of {} frames, poses={} motion_px={:.0} pose_ms={:.2} trace_ms={:.2} (medians)",
                blur.len(), walls.len(), of(|m| m.poses as f64), of(|m| m.motion_px as f64), of(|m| m.pose_ms), of(|m| m.trace_ms)
            );
        }
        let mut sw = walls.clone();
        sw.sort_by(f64::total_cmp);
        let first = first.unwrap_or(0.0);
        let (med, p95, max) = (
            pct(&sw, 0.5),
            pct(&sw, 0.95),
            sw.last().copied().unwrap_or(0.0),
        );
        println!(
            "frame_ms first={first:.2} median={med:.2} p95={p95:.2} max={max:.2} n={} | update={:.2} render={:.2} readback={:.2} (medians)",
            sw.len() + 1, median(&up), median(&rd), median(&rb)
        );
        if is_sequence || clips.len() > 1 {
            let cuts: Vec<String> = cut_ms.iter().map(|x| format!("{x:.2}")).collect();
            println!(
                "cut_frame_ms {} (max {:.2})",
                cuts.join(" "),
                cut_ms.iter().skip(1).copied().fold(0.0, f64::max)
            );
        }
        let mem = s.memory();
        println!(
            "vram_peak_mib={:.1} vram_now_mib={:.1}",
            mem.peak_bytes as f64 / 1048576.0,
            mem.allocated_bytes as f64 / 1048576.0
        );
        out["play"] = json!({"first_ms": r2(first), "median_ms": r2(med), "p95_ms": r2(p95), "max_ms": r2(max),
            "n": sw.len() + 1, "update_ms": r2(median(&up)), "render_ms": r2(median(&rd)),
            "readback_ms": r2(median(&rb)), "cut_ms": cut_ms.iter().map(|x| r2(*x)).collect::<Vec<_>>(),
            "clips": per_clip});
        if a.frame_list {
            out["play"]["frame_list"] = json!(frame_list);
        }
    }

    if let Some(mp4) = &a.mp4 {
        let cuts: Vec<Cut> = clips
            .iter()
            .map(|c| Cut {
                shot: c.shot,
                start: c.start,
                frames: c.frames,
            })
            .collect();
        let fps = s
            .shot_info(clips[0].shot)
            .map_err(|e| e.to_string())?
            .timeline
            .fps;
        let rep = s
            .render_sequence(
                &cuts,
                &req,
                mp4,
                &VideoOptions {
                    fps,
                    ..VideoOptions::default()
                },
            )
            .map_err(|e| e.to_string())?;
        let n = rep.timings.len();
        let e2e = t_main.elapsed().as_secs_f64() * 1000.0;
        let mut tt: Vec<f64> = rep.timings.iter().map(|t| t.total_ms()).collect();
        tt.sort_by(f64::total_cmp);
        let cut_t: Vec<String> = rep
            .cut_frames
            .iter()
            .map(|&i| format!("{:.2}", rep.timings[i].total_ms()))
            .collect();
        println!(
            "mp4 {}: frames={n} seq_wall_ms={:.1} ({:.2} ms/frame) frame_median={:.2} cut_frames=[{}] encode_blocked_ms={:.1} finish_ms={:.1} bytes={} e2e_ms={e2e:.1}",
            mp4.display(), rep.wall_ms, rep.wall_ms / n.max(1) as f64, pct(&tt, 0.5), cut_t.join(" "),
            rep.video.blocked_ms, rep.video.finish_ms, rep.video.bytes
        );
        let mem = s.memory();
        out["mp4"] = json!({"path": mp4, "frames": n, "seq_wall_ms": r2(rep.wall_ms),
            "ms_per_frame": r2(rep.wall_ms / n.max(1) as f64), "frame_median_ms": r2(pct(&tt, 0.5)),
            "cut_frame_ms": rep.cut_frames.iter().map(|&i| r2(rep.timings[i].total_ms())).collect::<Vec<_>>(),
            "encode_blocked_ms": r2(rep.video.blocked_ms), "finish_ms": r2(rep.video.finish_ms),
            "bytes": rep.video.bytes, "e2e_ms": r2(e2e), "label": rep.label.to_string()});
        out["vram_peak_mib"] = json!(r2(mem.peak_bytes as f64 / 1048576.0));
    }
    let mem = s.memory();
    out["vram_peak_mib"] = json!(r2(mem.peak_bytes as f64 / 1048576.0));
    out["total_ms"] = json!(r2(t_main.elapsed().as_secs_f64() * 1000.0));
    if let Some(j) = &a.json {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(j)
            .map_err(|e| format!("{}: {e}", j.display()))?;
        writeln!(f, "{out}").map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let t_main = Instant::now();
    let a = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    match run(&a, t_main) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ERR {e}");
            ExitCode::from(1)
        }
    }
}

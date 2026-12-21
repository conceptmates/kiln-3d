//! `kiln-parts-sheet`: GPU contact sheets of the parts catalog and fast frames of `.kiln` scenes, rendered
//! with kiln-render in fast mode (one resident session, one shot per cell). Build with `--features render`.
//! Every run touches the GPU: wrap it in `timed.sh <worker> <label> 1 -- ...`.
use kiln_ir::{Camera, Id, Light, LightKind, Material, ObjKind, Object, Scene, Transform};
use kiln_parts::params::split_kv;
use kiln_parts::{add_part, catalog, make, AddOpts};
use kiln_render::{encode_png, Assets, RenderRequest, Session};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage:
  kiln-parts-sheet sheet --out PNG [--project DIR] [--cell 360] [--cols 6]
  kiln-parts-sheet variants --out PNG [--project DIR] [--cell 360]
  kiln-parts-sheet scene <scene.kiln> --out PNG [--res 1280x720]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

fn flag<'a>(args: &'a [String], k: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == k)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn run(args: &[String]) -> Result<(), String> {
    let cmd = args.first().ok_or(USAGE)?;
    let out = PathBuf::from(flag(args, "--out").ok_or("--out PNG is required")?);
    let cell: u32 = flag(args, "--cell")
        .unwrap_or("360")
        .parse()
        .map_err(|_| "--cell N")?;
    let project = PathBuf::from(flag(args, "--project").unwrap_or("sheet-project"));
    match cmd.as_str() {
        "sheet" => {
            let cols: u32 = flag(args, "--cols")
                .unwrap_or("6")
                .parse()
                .map_err(|_| "--cols N")?;
            let cells: Vec<Cell> = catalog()
                .iter()
                .map(|d| Cell {
                    label: d.name.to_string(),
                    part: d.name.to_string(),
                    kv: vec![],
                })
                .collect();
            sheet(&cells, cols, cell, &project, &out)
        }
        "variants" => {
            let spec: &[(&str, &[&str])] = &[
                ("table", &["w=0.8", "d=0.8", "h=0.75"]),
                ("table", &["shape=round", "w=1.0", "leg=0.04"]),
                (
                    "table",
                    &["w=2.0", "d=0.9", "leg=0.09", "round=0.06", "top=0.06"],
                ),
                ("chair", &["h=0.45"]),
                ("chair", &["w=0.6", "d=0.55", "h=1.15", "seat=0.48"]),
                ("chair", &["leg=0.06", "t=0.08", "h=0.75"]),
                ("podium", &["shape=square", "tiers=3"]),
                ("podium", &["shape=hex", "tiers=2", "h=0.4"]),
                ("podium", &["w=1.2", "h=0.12"]),
                ("laptop", &["open=0"]),
                ("laptop", &["open=60"]),
                ("laptop", &["open=130", "w=0.38"]),
                ("pipe_elbow", &["bend=45"]),
                ("pipe_elbow", &["bend=180", "leg=0.05"]),
                ("pipe_elbow", &["bend=0", "leg=0.25", "r=0.03"]),
            ];
            let cells: Vec<Cell> = spec
                .iter()
                .map(|(p, kv)| Cell {
                    label: format!("{p} {}", kv.join(" ")),
                    part: p.to_string(),
                    kv: split_kv(&kv.iter().map(|s| s.to_string()).collect::<Vec<_>>())
                        .unwrap_or_default(),
                })
                .collect();
            sheet(&cells, 3, cell, &project, &out)
        }
        "scene" => {
            let path = PathBuf::from(args.get(1).ok_or(USAGE)?);
            let res = flag(args, "--res").unwrap_or("1280x720");
            let (w, h) = res
                .split_once('x')
                .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
                .ok_or("--res WxH")?;
            scene_frame(&path, w, h, &out)
        }
        _ => Err(USAGE.into()),
    }
}

struct Cell {
    label: String,
    part: String,
    kv: Vec<(String, String)>,
}

fn rad(d: f32) -> f32 {
    d.to_radians()
}

/// Euler XYZ (Blender) that points a camera / light (looking down local -Z) along `d`.
fn look_rot(d: [f64; 3]) -> [f32; 3] {
    let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-12);
    let (x, y, z) = (d[0] / l, d[1] / l, d[2] / l);
    [
        (-z).clamp(-1.0, 1.0).acos() as f32,
        0.0,
        (-x).atan2(y) as f32,
    ]
}

/// A neutral studio: grey floor, soft key + fill suns, grey world, camera framing the part's bbox.
fn studio(project: &Path, c: &Cell, px: u32) -> Result<Scene, String> {
    let made = make(&c.part, &c.kv).map_err(|e| e.to_string())?;
    let bb = made.mesh.aabb();
    let mut s = Scene::new("sheet");
    s.render.res = [px, px];
    s.world.color = [0.34, 0.36, 0.4];
    s.world.strength = 1.0;
    {
        let mut tx = s.begin();
        let mut floor = Material::new(Id(0), "floor");
        floor.base = [0.42, 0.42, 0.43, 1.0];
        floor.rough = 0.85;
        tx.add_material(floor).map_err(|e| e.to_string())?;
        let mut key = Light::new(LightKind::Sun);
        key.power = 3.2 * kiln_ir::LUX_PER_W_M2;
        key.angle = rad(12.0);
        let mut o = Object::new(Id(0), "Key");
        o.xf.rot = [rad(48.0), 0.0, rad(-32.0)];
        o.kind = ObjKind::Light(key);
        tx.add_object(o).map_err(|e| e.to_string())?;
        let mut fill = Light::new(LightKind::Sun);
        fill.power = 1.1 * kiln_ir::LUX_PER_W_M2;
        fill.angle = rad(30.0);
        fill.shadow = false;
        let mut o = Object::new(Id(0), "Fill");
        o.xf.rot = [rad(62.0), 0.0, rad(70.0)];
        o.kind = ObjKind::Light(fill);
        tx.add_object(o).map_err(|e| e.to_string())?;
        // Camera: front-right, slightly above, fitting the bbox's bounding sphere.
        let ctr = [
            (bb.min.x + bb.max.x) * 0.5,
            (bb.min.y + bb.max.y) * 0.5,
            (bb.min.z + bb.max.z) * 0.5,
        ];
        let ext = [
            bb.max.x - bb.min.x,
            bb.max.y - bb.min.y,
            bb.max.z - bb.min.z,
        ];
        let r = 0.5 * (ext[0] * ext[0] + ext[1] * ext[1] + ext[2] * ext[2]).sqrt();
        let cam = Camera {
            lens: 50.0,
            clip: [(r * 0.01).max(0.001) as f32, (r * 200.0 + 50.0) as f32],
            ..Camera::default()
        };
        let half = (18.0f64 / 50.0).atan();
        let dist = r / half.sin() * 1.08;
        let (az, el) = (32f64.to_radians(), 20f64.to_radians());
        let pos = [
            ctr[0] + dist * az.sin() * el.cos(),
            ctr[1] - dist * az.cos() * el.cos(),
            ctr[2] + dist * el.sin(),
        ];
        let mut o = Object::new(Id(0), "Cam");
        o.xf = Transform {
            pos: pos.map(|v| v as f32),
            rot: look_rot([ctr[0] - pos[0], ctr[1] - pos[1], ctr[2] - pos[2]]),
            scale: [1.0; 3],
        };
        o.kind = ObjKind::Camera(cam);
        tx.add_object(o).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| format!("{e:?}"))?;
    }
    let floor_size = ((bb.max.x - bb.min.x).max(bb.max.y - bb.min.y) * 60.0).clamp(20.0, 100.0);
    let fs = format!("{floor_size}");
    add_part(
        &mut s,
        project,
        "plane",
        &[("w".into(), fs.clone()), ("d".into(), fs)],
        &AddOpts {
            name: Some("Floor".into()),
            // 2 mm below z=0 so a `plane` part does not z-fight with the floor.
            pos: [0.0, 0.0, -0.002],
            mats: vec![("body".into(), "floor".into())],
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    add_part(
        &mut s,
        project,
        &c.part,
        &c.kv,
        &AddOpts {
            name: Some("Part".into()),
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(s)
}

fn sheet(cells: &[Cell], cols: u32, px: u32, project: &Path, out: &Path) -> Result<(), String> {
    let rows = (cells.len() as u32).div_ceil(cols);
    let (w, h) = (cols * px, rows * px);
    let mut img = vec![0u8; (w * h * 4) as usize];
    for p in img.chunks_mut(4) {
        p.copy_from_slice(&[40, 40, 44, 255]);
    }
    let t0 = Instant::now();
    let mut session = Session::new().map_err(|e| e.to_string())?;
    let mut assets = Assets::new(project);
    let req = RenderRequest::fast(px, px);
    let mut times = Vec::new();
    for (i, c) in cells.iter().enumerate() {
        let s = studio(project, c, px)?;
        let t = Instant::now();
        let shot = session.load(&s, &mut assets).map_err(|e| e.to_string())?;
        session.activate(shot).map_err(|e| e.to_string())?;
        let f = session.render(&req).map_err(|e| e.to_string())?;
        times.push(t.elapsed().as_secs_f64() * 1e3);
        let (cx, cy) = ((i as u32 % cols) * px, (i as u32 / cols) * px);
        for y in 0..f.height.min(px) {
            let src = (y * f.width * 4) as usize;
            let dst = (((cy + y) * w + cx) * 4) as usize;
            let n = (f.width.min(px) * 4) as usize;
            img[dst..dst + n].copy_from_slice(&f.rgba[src..src + n]);
        }
        label(&mut img, w, cx, cy + px, px, &c.label);
    }
    if (cells.len() as u32) < rows * cols {
        let i = cells.len() as u32;
        let (cx, cy) = ((i % cols) * px, (i / cols) * px);
        let caption = format!("kiln-parts {} cells", cells.len());
        label(&mut img, w, cx, cy + px / 2, px, &caption);
    }
    let png = encode_png(w, h, &img).map_err(|e| e.to_string())?;
    kiln_parts::write_atomic(out, &png).map_err(|e| e.to_string())?;
    let mut sorted = times.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    println!(
        "wrote {} {w}x{h} cells={} device={} load+render median={:.1}ms max={:.1}ms total={:.2}s",
        out.display(),
        cells.len(),
        session.device_name(),
        sorted[sorted.len() / 2],
        sorted[sorted.len() - 1],
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}

fn scene_frame(path: &Path, w: u32, h: u32, out: &Path) -> Result<(), String> {
    let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let scene = kiln_lang::seq::parse_scene(&src).map_err(|e| {
        e.iter()
            .map(|x| x.to_string())
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    let base = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let t0 = Instant::now();
    let mut session = Session::new().map_err(|e| e.to_string())?;
    let mut assets = Assets::new(base);
    session
        .load(&scene, &mut assets)
        .map_err(|e| e.to_string())?;
    let t1 = Instant::now();
    let f = session
        .render(&RenderRequest::fast(w, h))
        .map_err(|e| e.to_string())?;
    let t2 = Instant::now();
    f.save_png(out).map_err(|e| e.to_string())?;
    println!(
        "wrote {} {w}x{h} device={} objects={} load={:.1}ms render={:.1}ms",
        out.display(),
        session.device_name(),
        scene.objects.len(),
        (t1 - t0).as_secs_f64() * 1e3,
        (t2 - t1).as_secs_f64() * 1e3
    );
    Ok(())
}

// ------------------------------------------------------------------ labels (5x7 bitmap font)

fn glyph(c: char) -> [u8; 7] {
    match c.to_ascii_uppercase() {
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [15, 16, 16, 16, 16, 16, 15],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'G' => [15, 16, 16, 23, 17, 17, 14],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'J' => [7, 2, 2, 2, 18, 18, 12],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 25, 21, 19, 17, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'Q' => [14, 17, 17, 17, 21, 18, 13],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'W' => [17, 17, 17, 21, 21, 21, 10],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        'Z' => [31, 1, 2, 4, 8, 16, 31],
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [30, 1, 1, 14, 1, 1, 30],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 30, 1, 1, 17, 14],
        '6' => [6, 8, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 2, 12],
        '_' => [0, 0, 0, 0, 0, 0, 31],
        '-' => [0, 0, 0, 31, 0, 0, 0],
        '.' => [0, 0, 0, 0, 0, 12, 12],
        '=' => [0, 0, 31, 0, 31, 0, 0],
        ',' => [0, 0, 0, 0, 12, 4, 8],
        ':' => [0, 12, 12, 0, 12, 12, 0],
        _ => [0; 7],
    }
}

/// Dark band along the bottom of a cell with the label in white: one line at up to 3x, else words wrapped
/// into lines at 2x.
fn label(img: &mut [u8], w: u32, x0: u32, y_bottom: u32, cell: u32, text: &str) {
    let room = (cell - 16) / 6;
    let n = text.chars().count().max(1) as u32;
    let (scale, lines) = if n * 2 <= room {
        ((room / n).clamp(2, 3), vec![text.to_string()])
    } else {
        let per = (room / 2) as usize;
        let mut lines: Vec<String> = vec![String::new()];
        for word in text.split(' ') {
            let cur = lines.last_mut().unwrap_or_else(|| unreachable!());
            if !cur.is_empty() && cur.len() + 1 + word.len() > per {
                lines.push(word.to_string());
            } else {
                if !cur.is_empty() {
                    cur.push(' ');
                }
                cur.push_str(word);
            }
        }
        (2, lines)
    };
    let line_h = 7 * scale + 4;
    let band = line_h * lines.len() as u32 + 6;
    for y in y_bottom - band..y_bottom {
        for x in x0..x0 + cell {
            let i = ((y * w + x) * 4) as usize;
            for k in 0..3 {
                img[i + k] = (img[i + k] as u32 * 2 / 5) as u8;
            }
        }
    }
    for (li, line) in lines.iter().enumerate() {
        let cy = y_bottom - band + 4 + li as u32 * line_h;
        let mut cx = x0 + 8;
        for ch in line.chars() {
            let g = glyph(ch);
            for (row, bits) in g.iter().enumerate() {
                for col in 0..5u32 {
                    if bits & (16 >> col) == 0 {
                        continue;
                    }
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let (x, y) = (cx + col * scale + dx, cy + row as u32 * scale + dy);
                            if x < x0 + cell && x < w {
                                let i = ((y * w + x) * 4) as usize;
                                img[i..i + 3].copy_from_slice(&[250, 250, 250]);
                            }
                        }
                    }
                }
            }
            cx += 6 * scale;
        }
    }
}

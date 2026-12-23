//! `kiln track <clip>`.

use crate::ba::Lens;
use crate::klt::{Follow, Img};
use crate::solve::{solve, Solved};
use crate::video::Video;
use crate::world::{level, text, About, Ask, Placed};
use crate::Error;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

/// Usage text.
pub const USAGE: &str = "\
kiln track <clip.mp4> [-o clip.kiln]   the camera and the lens of a real clip, as `cam Real` with keys
  --floor x0,y0,x1,y1[@frame]    this part of the picture is floor (0..1 from the top left)
  --size x0,y0,x1,y1,m[@frame]   these two places on the floor are m metres apart
  --height m                     the camera's height in the first frame (instead of --size)
  --lens mm                      the lens is known (full frame mm, as phones write it)
  --frames a..b                  only this part of the clip
  --look look.png                three frames with the found floor (1 m squares) and points drawn in
  --force                        write over an existing file
Best clips: sharp, with texture, and the camera walks instead of only turning.";

/// Longest part solved in one go.
const MOST: usize = 1200;

/// Parsed command line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Args {
    pub clip: PathBuf,
    pub out: Option<PathBuf>,
    pub ask: Ask,
    pub lens: Option<f64>,
    pub frames: Option<[usize; 2]>,
    pub look: Option<PathBuf>,
    pub force: bool,
}

fn numbers<const N: usize>(name: &str, v: &str) -> Result<([f64; N], Option<usize>), String> {
    let bad = || format!("bad {name} '{v}'");
    let (list, at) = match v.split_once('@') {
        Some((l, f)) => (l, Some(f.parse().map_err(|_| bad())?)),
        None => (v, None),
    };
    let n: Vec<f64> = list.split(',').map(|x| x.trim().parse().map_err(|_| bad())).collect::<Result<_, _>>()?;
    let n: [f64; N] = n.try_into().map_err(|_| format!("{name} needs {N} numbers, got '{v}'"))?;
    if n.iter().any(|x| !x.is_finite()) || n.iter().take(4).any(|x| N > 3 && !(0.0..=1.0).contains(x)) {
        return Err(format!("{name}: places in the picture are 0..1 from the top left, got '{v}'"));
    }
    Ok((n, at))
}

/// Parse the words after `kiln track`.
///
/// ```
/// let p = |s: &str| kiln_track::cli::parse(s.split(' ').map(String::from));
/// let a = p("walk.mp4 --floor 0,0.6,1,1@12 --height 1.6 --frames 10..90").unwrap();
/// assert_eq!((a.ask.floor, a.ask.height, a.frames), (Some(([0.0, 0.6, 1.0, 1.0], 12)), Some(1.6), Some([10, 90])));
/// assert!(p("walk.mp4 --floor 0,600,1000,1000").is_err());
/// assert!(p("--height 2").is_err());
/// ```
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = args.into_iter();
    while let Some(w) = it.next() {
        let mut val = || it.next().ok_or_else(|| format!("{w} needs a value"));
        let plus = |name: &str, v: String| match v.parse::<f64>() {
            Ok(x) if x > 0.0 && x.is_finite() => Ok(x),
            _ => Err(format!("bad {name} '{v}'")),
        };
        match w.as_str() {
            "-o" | "--out" => a.out = Some(val()?.into()),
            "--floor" => a.ask.floor = Some(numbers::<4>("--floor", &val()?).map(|(n, f)| (n, f.unwrap_or(0)))?),
            "--size" => {
                let ([x0, y0, x1, y1, m], f) = numbers::<5>("--size", &val()?)?;
                a.ask.size = Some(([x0, y0, x1, y1], m, f.unwrap_or(0)));
            }
            "--height" => a.ask.height = Some(plus("--height", val()?)?),
            "--lens" => a.lens = Some(plus("--lens", val()?)?),
            "--frames" => {
                let v = val()?;
                let r = v.split_once("..").and_then(|(a, b)| Some([a.parse().ok()?, b.parse().ok()?]));
                a.frames = Some(r.filter(|[a, b]: &[usize; 2]| a < b).ok_or(format!("bad --frames '{v}' (a..b)"))?);
            }
            "--look" => a.look = Some(val()?.into()),
            "--force" => a.force = true,
            "-h" | "--help" => return Err("help".into()),
            o if o.starts_with('-') => return Err(format!("unknown option {o}")),
            _ if a.clip.as_os_str().is_empty() => a.clip = w.into(),
            _ => return Err(format!("one clip at a time, got also '{w}'")),
        }
    }
    match a.clip.as_os_str().is_empty() {
        true => Err("which clip?".into()),
        false => Ok(a),
    }
}

/// A clip that was tracked: its text and the lines to print.
pub struct Tracked {
    pub text: String,
    pub said: Vec<String>,
    pub solved: Solved,
    pub placed: Placed,
}

/// Track a clip; writes nothing.
pub fn track(a: &Args) -> Result<Tracked, Error> {
    let from = a.frames.map_or(0, |f| f[0]);
    let mut v = Video::open(&a.clip, a.frames)?;
    let mut f = Follow::default();
    while let Some(px) = v.frame() {
        if f.alive.len() == MOST {
            let m = format!("the clip has more than {MOST} frames");
            return Err(Error::new("E_LONG", m, "track a part: --frames a..b"));
        }
        f.add(Img { w: v.w, h: v.h, px });
    }
    let (w, h, long) = (v.w, v.h, v.w.max(v.h) as f64);
    let s = solve(&f.tracks, &f.alive, w, h, a.lens.map(|mm| mm / 36.0 * long))?;
    // frames are counted from the start of the clip
    let mut ask = a.ask.clone();
    let shift = |n: &mut usize| *n = n.checked_sub(from).unwrap_or(if *n == 0 { 0 } else { usize::MAX });
    if let Some((_, n)) = &mut ask.floor {
        shift(n);
    }
    if let Some((_, _, n)) = &mut ask.size {
        shift(n);
    }
    let p = level(&s, &f.tracks, w, h, &ask)?;
    let way: f64 = p.pos.windows(2).map(|x| (0..3).map(|k| (x[1][k] - x[0][k]).powi(2)).sum::<f64>().sqrt()).sum();
    let px = v.full[0] as f64 / w as f64;
    let line = format!(
        "kiln track: {} frames, lens {:.1} mm (+-{:.1} %), {} points, error {:.2} px mean",
        s.cams.len(),
        p.lens,
        s.lens_off * 100.0,
        s.pts.len(),
        s.mean * px
    );
    let name = a.clip.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = a.clip.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let plain: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let about = About {
        file: format!("camera of {}", name.replace(['\n', '\r'], " ")),
        scene: format!("s_{plain}"),
        fps: v.fps,
        res: v.full,
        first: from,
        line: line.clone(),
    };
    let text = text(&p, &about);
    if let Err(e) = kiln_lang::parse(&text) {
        return Err(Error::new("E_BUG", format!("the written camera does not parse: {}", e[0]), "report this"));
    }
    let mut said = vec![line, format!("path {way:.2} m, points seen under {:.1} degrees", s.angle)];
    let (k, bend) = bend(&s.lens, w, h);
    if bend * px > 1.0 {
        said.push(format!(
            "the lens bends lines, {:.1} px in the corners; Kiln's camera does not. Straighten the clip before you lay a \
             picture over it: ffmpeg -i {name} -vf lenscorrection=k1={k:.5}:k2=0:i=bilinear straight.mp4",
            bend * px
        ));
    }
    said.extend(p.notes.iter().map(|n| format!("! {n}")));
    Ok(Tracked { text, said, solved: s, placed: p })
}

/// The distortion for ffmpeg's `lenscorrection` (radius 1 = the corner), and how far it moves the corner in pixels.
fn bend(l: &Lens, w: usize, h: usize) -> (f64, f64) {
    let corner = (w as f64).hypot(h as f64) * 0.5;
    let k = l.k * (corner / l.f).powi(2);
    (k, k.abs() * corner)
}

/// Three frames with the floor's squares and the points drawn in.
fn look(a: &Args, t: &Tracked, out: &Path) -> Result<(), Error> {
    let mut v = Video::open(&a.clip, a.frames)?;
    let (w, h, n) = (v.w, v.h, t.solved.cams.len());
    let want = [0, n / 2, n - 1];
    let mut rgb: Vec<u8> = vec![];
    let mut i = 0;
    while let Some(px) = v.frame() {
        if want.contains(&i) {
            let mut b: Vec<u8> = px.iter().flat_map(|g| [(g * 0.7) as u8; 3]).collect();
            draw(&mut b, w, h, t, i);
            rgb.extend(b);
        }
        i += 1;
    }
    let size = format!("{w}x{}", rgb.len() / 3 / w);
    let e = |e: std::io::Error| Error::new("E_IO", format!("{}: {e}", out.display()), "");
    let mut c = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &size, "-i", "-", "-frames:v", "1"])
        .arg(out)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(e)?;
    if let Some(mut s) = c.stdin.take() {
        s.write_all(&rgb).map_err(e)?;
    }
    match c.wait().map_err(e)?.success() {
        true => Ok(()),
        false => Err(Error::new("E_IO", format!("{} was not written", out.display()), "")),
    }
}

fn draw(b: &mut [u8], w: usize, h: usize, t: &Tracked, f: usize) {
    let (p, r) = (t.placed.pos[f], t.placed.rot[f]);
    let m = kiln_ir::math::quat_to_mat3(kiln_ir::math::euler_to_quat(r));
    let show = |x: [f64; 3]| {
        let d = [x[0] - p[0], x[1] - p[1], x[2] - p[2]];
        // the turn back: columns instead of rows
        let v = [0, 1, 2].map(|k| m[0][k] * d[0] + m[1][k] * d[1] + m[2][k] * d[2]);
        let s = t.solved.lens.show(nalgebra::Vector3::new(v[0], -v[1], -v[2]))?;
        (-v[2] > 0.05).then_some([s.x + w as f64 * 0.5, s.y + h as f64 * 0.5])
    };
    let mut dot = |x: [f64; 3], c: [u8; 3], big: i64| {
        let Some(s) = show(x) else { return };
        for (i, j) in (-big..=big).flat_map(|j| (-big..=big).map(move |i| (i, j))) {
            let (x, y) = (s[0] as i64 + i, s[1] as i64 + j);
            if x >= 0 && y >= 0 && x < w as i64 && y < h as i64 {
                let k = (y as usize * w + x as usize) * 3;
                b[k..k + 3].copy_from_slice(&c);
            }
        }
    };
    for i in -6..=6 {
        for k in -600..=600 {
            let (i, k) = (f64::from(i), f64::from(k) * 0.01);
            dot([i, k, 0.0], [255, 176, 0], 0);
            dot([k, i, 0.0], [255, 176, 0], 0);
        }
    }
    t.placed.marks.iter().for_each(|m| dot(*m, [90, 200, 255], 4));
    t.placed.ground.iter().for_each(|m| dot(*m, [120, 255, 90], 4));
}

fn go(a: &Args) -> Result<(), Error> {
    let out = a.out.clone().unwrap_or_else(|| a.clip.with_extension("kiln"));
    let taken = || {
        let hint = "another name with -o, or --force to write over it";
        Error::new("E_EXISTS", format!("{} is already there", out.display()), hint)
    };
    if out.exists() && !a.force {
        return Err(taken());
    }
    if let Some(p) = a.look.as_ref().filter(|p| p.exists() && !a.force) {
        return Err(Error::new("E_EXISTS", format!("{} is already there", p.display()), "another name, or --force"));
    }
    let t = track(a)?;
    let mut open = std::fs::OpenOptions::new();
    let open = if a.force { open.write(true).create(true).truncate(true) } else { open.write(true).create_new(true) };
    let io = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::AlreadyExists => taken(),
        _ => Error::new("E_IO", format!("{}: {e}", out.display()), ""),
    };
    open.open(&out).and_then(|mut f| f.write_all(t.text.as_bytes())).map_err(io)?;
    println!("{}: cam Real, {} points as empties", out.display(), t.placed.ground.len() + t.placed.marks.len());
    t.said.iter().for_each(|l| println!("{l}"));
    if let Some(p) = &a.look {
        look(a, &t, p)?;
        println!("{}: first, middle and last frame with the floor", p.display());
    }
    Ok(())
}

/// Run with the words after `kiln track`.
pub fn run(args: &[String]) -> ExitCode {
    let a = match parse(args.iter().cloned()) {
        Ok(a) => a,
        Err(e) if e == "help" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("E_ARG: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match go(&a) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

//! Strip sources: what each strip uploads to its GPU texture per frame.
//! - scene: rendered at the output size by the caller's [`SceneRender`];
//! - image / text: uploaded once (text rasterized once with ab_glyph: a small texture);
//! - image sequence: the image for the source frame, decoded when it changes;
//! - movie: ffmpeg decodes (hardware decoder when there is one) to NV12 at the sequence rate;
//!   the GPU converts NV12 to RGB and scales.
use crate::gpu::{Gpu, Op, Src, Tex, TexKind};
use crate::scenes::SceneRender;
use crate::timeline::Layer;
use crate::{Error, Options, Result};
use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use kiln_ir::seq::{Sequence, Strip, StripKind};
use kiln_ir::{ObjKind, Scene};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Instant;

/// Per-frame source timings (ms).
#[derive(Clone, Copy, Debug, Default)]
pub struct SourceTiming {
    /// Scene renders (incl. their readback).
    pub scene_ms: f64,
    /// ... of which the renderer's own readback of the RGBA8 image to host memory.
    pub scene_readback_ms: f64,
    /// Decodes (images, movies).
    pub decode_ms: f64,
    /// Texture uploads.
    pub upload_ms: f64,
}

enum Source {
    Solid,
    Adjust,
    Static(Tex),
    Images {
        files: Vec<PathBuf>,
        tex: Option<Tex>,
        cur: Option<usize>,
    },
    Movie {
        dec: Movie,
        tex: Tex,
        cur: Option<i64>,
    },
    Scene {
        shot: usize,
        tex: Tex,
        /// Scene frame and shutter it holds.
        cur: Option<(f64, f64)>,
    },
}

/// A movie decoder: ffmpeg streaming NV12 frames at the sequence rate.
struct Movie {
    ffmpeg: PathBuf,
    file: PathBuf,
    w: u32,
    h: u32,
    fps: f32,
    /// Decode on the graphics card where it can (ffmpeg goes on in software where it can't).
    card: bool,
    child: Option<(Child, ChildStdout)>,
    /// Index of the next frame the pipe yields.
    next: i64,
    buf: Vec<u8>,
    /// Frames the movie has, once its end was seen.
    len: Option<i64>,
    /// Playing backwards: the frames `back_from..`, decoded forwards in one go.
    back: Vec<Vec<u8>>,
    back_from: i64,
    /// Last frame asked for.
    last: i64,
}

/// What a movie file says about itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovieInfo {
    /// Size as it is shown: a phone films upright with a wide picture and a note to turn it, and ffmpeg turns it.
    pub w: u32,
    pub h: u32,
    /// Length in seconds, when the file says it.
    pub secs: Option<f64>,
}

/// Size and length of a movie file.
pub fn movie_info(ffprobe: &Path, file: &Path) -> Result<MovieInfo> {
    let out = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,duration:stream_side_data=rotation:format=duration",
            "-of",
            "default=nw=1",
        ])
        .arg(file)
        .output()
        .map_err(|e| Error::new("E_MOVIE", format!("spawn ffprobe: {e}"), "install ffmpeg"))?;
    let s = String::from_utf8_lossy(&out.stdout);
    // the length of the pictures comes before that of the file
    let num = |k: &str| {
        s.lines()
            .filter_map(|l| l.trim().strip_prefix(k)?.strip_prefix('=')?.parse::<f64>().ok())
            .next()
    };
    let (Some(w), Some(h)) = (num("width"), num("height")) else {
        return Err(Error::new(
            "E_MOVIE",
            format!("{}: no video stream", file.display()),
            "movie= needs a file with video (use sound for audio)",
        ));
    };
    let turned = (num("rotation").unwrap_or(0.0).rem_euclid(180.0) - 90.0).abs() < 1.0;
    let (w, h) = if turned { (h, w) } else { (w, h) };
    Ok(MovieInfo {
        w: w as u32,
        h: h as u32,
        secs: num("duration").filter(|s| *s > 0.0),
    })
}

/// Memory for the frames of a movie played backwards.
const BACK_BYTES: usize = 256 << 20;

impl Movie {
    fn open(ffmpeg: &Path, ffprobe: &Path, file: &Path, fps: f32) -> Result<Movie> {
        let MovieInfo { w, h, .. } = movie_info(ffprobe, file)?;
        if w % 2 != 0 || h % 2 != 0 {
            return Err(Error::new(
                "E_MOVIE",
                format!("{}: odd size {w}x{h}", file.display()),
                "re-encode it at an even size",
            ));
        }
        Ok(Movie {
            ffmpeg: ffmpeg.into(),
            file: file.into(),
            w,
            h,
            fps,
            card: true,
            child: None,
            next: 0,
            buf: vec![0; (w * h * 3 / 2) as usize],
            len: None,
            back: vec![],
            back_from: 0,
            last: -1,
        })
    }

    fn start(&mut self, from: i64) -> Result<()> {
        self.stop();
        let hw: &[&str] = if !self.card {
            &[]
        } else if cfg!(target_os = "macos") {
            &["-hwaccel", "videotoolbox"]
        } else {
            &["-hwaccel", "cuda"]
        };
        // it jumps half a frame early, so that frame `from` itself is still there whatever the rate of the film is, and `fps` gets the
        // time without that half
        let half = 0.5 / self.fps as f64;
        let (at, rate) = if from > 0 {
            (from as f64 / self.fps as f64 - half, format!("setpts=PTS-{half:.6}/TB,fps={}:start_time=0", self.fps))
        } else {
            (0.0, format!("fps={}", self.fps))
        };
        let mut c = Command::new(&self.ffmpeg)
            .args(["-hide_banner", "-loglevel", "error"])
            .args(hw)
            .args(["-ss", &format!("{at:.6}"), "-i"])
            .arg(&self.file)
            .args([
                "-an",
                "-vf",
                &rate,
                "-f",
                "rawvideo",
                "-pix_fmt",
                "nv12",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| Error::new("E_MOVIE", format!("spawn ffmpeg: {e}"), "install ffmpeg"))?;
        let out = c
            .stdout
            .take()
            .ok_or_else(|| Error::new("E_MOVIE", "ffmpeg stdout", ""))?;
        self.child = Some((c, out));
        self.next = from;
        Ok(())
    }

    fn stop(&mut self) {
        if let Some((mut c, _)) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Read the next frame into `buf`; `false` at the end of the movie.
    fn read(&mut self) -> bool {
        let Some((_, out)) = self.child.as_mut() else {
            return false;
        };
        if out.read_exact(&mut self.buf).is_ok() {
            self.next += 1;
            return true;
        }
        self.stop();
        self.len = Some(self.next);
        false
    }

    /// Frame `k` (sequence-rate frames from the start); holds the last frame past the end.
    fn frame(&mut self, k: i64) -> Result<&[u8]> {
        let k = self.inside(k);
        let backwards = k < self.last && k >= self.last - 60;
        self.last = k;
        let i = usize::try_from(k - self.back_from).unwrap_or(usize::MAX);
        if i < self.back.len() {
            return Ok(&self.back[i]);
        }
        if backwards {
            return self.chunk(k);
        }
        self.back.clear();
        if self.next != k + 1 {
            if self.child.is_none() || k < self.next || k > self.next + 60 {
                self.start(k)?;
            }
            let from = self.next;
            while self.next <= k && self.read() {}
            if self.next == from {
                self.find_end(from)?;
            }
            self.last = self.inside(k);
        }
        Ok(&self.buf)
    }

    /// `k` within the movie, as far as its length is known.
    fn inside(&self, k: i64) -> i64 {
        k.min(self.len.map_or(i64::MAX, |n| n - 1)).max(0)
    }

    /// There is no frame `k`: go back until there is one, and read on to the last.
    fn find_end(&mut self, mut k: i64) -> Result<()> {
        let mut step = 32;
        while k > 0 {
            k = (k - step).max(0);
            step *= 4;
            self.start(k)?;
            while self.read() {}
            if self.next > k {
                break;
            }
        }
        Ok(())
    }

    /// Decode the frames up to `k` in one go, for playing backwards: one start of the decoder for many frames.
    fn chunk(&mut self, mut k: i64) -> Result<&[u8]> {
        let n = (BACK_BYTES / self.buf.len().max(1)).clamp(4, 64) as i64;
        self.back.clear();
        for _ in 0..2 {
            self.back_from = (k + 1 - n).max(0);
            self.start(self.back_from)?;
            while self.next <= k && self.read() {
                self.back.push(self.buf.clone());
            }
            if !self.back.is_empty() {
                break;
            }
            self.find_end(self.back_from)?;
            k = self.inside(k);
        }
        self.stop();
        Ok(self.back.last().unwrap_or(&self.buf))
    }
}

impl Drop for Movie {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A scene ready to render.
struct Shot {
    /// Its number in the renderer.
    id: usize,
    /// first frame of the scene's timeline
    start: i32,
    /// The scene's shutter, frames.
    shutter: f64,
}

impl Shot {
    /// The scene frame a layer shows, and how many scene frames the shutter is open for: it is open for a part of the
    /// edit's frame, so at a quarter of the speed the scene moves a quarter as far in it, and a held frame is sharp.
    fn time(&self, l: &Layer) -> (f64, f64) {
        (f64::from(self.start) + l.src, self.shutter * l.rate.abs())
    }
}

/// What `frames` of an edit take of its scenes, for each of the `shots`. `of`: the one a strip shows.
fn taken(q: &Sequence, frames: impl Iterator<Item = i32>, of: &[Option<usize>], shots: &[Shot]) -> Vec<Vec<[f64; 2]>> {
    let mut cur = vec![None; of.len()];
    let mut need = vec![vec![]; shots.len()];
    for l in frames.flat_map(|f| crate::timeline::layers(q, f)) {
        let Some(shot) = of[l.strip] else { continue };
        let (at, open) = shots[shot].time(&l);
        if cur[l.strip].replace([at, open]) != Some([at, open]) {
            need[shot].push([at, open]);
        }
    }
    need
}

/// What an edit does to the pictures of `shot` that brings their noise out: it shows them larger, or brighter.
fn louder(q: &Sequence, of: &[Option<usize>], shot: usize) -> Option<String> {
    let bright = |a: &Strip| matches!(a.kind, StripKind::Adjust { gain, lift, sat } if gain > 1.2 || lift > 0.05 || sat > 1.5);
    let mine = q.strips.iter().zip(of).filter(|(_, o)| **o == Some(shot)).map(|(s, _)| s);
    mine.into_iter().find_map(|s| {
        if s.scale > 1.2 {
            return Some(format!("strip {} shows it {} times as large", s.name, s.scale));
        }
        let over = |a: &&Strip| a.ch > s.ch && a.frames[0] <= s.frames[1] && s.frames[0] <= a.frames[1];
        q.strips.iter().filter(over).find(|a| bright(a)).map(|a| format!("strip {} brightens it", a.name))
    })
}

/// Tells the renderer what the frames `a` to `z` of an edit show of each of its scenes, and what of that is left to draw: the
/// frames from `from` on and, once more, `back`. An earlier render made those before `from`.
fn tell(
    q: &Sequence,
    [a, z]: [i32; 2],
    from: i32,
    back: &[i32],
    of: &[Option<usize>],
    shots: &[Shot],
    scenes: &mut dyn SceneRender,
) {
    let (all, made) = (taken(q, a..=z, of, shots), taken(q, a..from, of, shots));
    let left = taken(q, back.iter().copied().chain(from..=z), of, shots);
    for (i, s) in shots.iter().enumerate().filter(|(i, _)| !left[*i].is_empty()) {
        // one alone is the plain picture of an edit that was stopped while it was tested: nothing to go on with
        scenes.shows(s.id, &all[i], made[i].len() > 1, louder(q, of, i).as_deref());
        scenes.expect(s.id, &left[i]);
    }
}

/// A scene as the strips of an edit show it.
#[derive(Clone, Debug)]
pub struct Shown {
    pub scene: Scene,
    /// Where its paths start from.
    pub dir: PathBuf,
    /// Its file; `None`: it stands in the edit.
    pub file: Option<PathBuf>,
    /// The camera the strips name.
    pub cam: Option<String>,
    /// As in [`SceneRender::expect`].
    pub pictures: Vec<[f64; 2]>,
    /// As in [`SceneRender::shows`].
    pub louder: Option<String>,
}

/// The scenes in an edit, in the order they are loaded, and what `frames` of the edit take of each. Only their files are read.
pub fn shown(q: &Sequence, own: Option<&Scene>, dir: &Path, frames: impl Iterator<Item = i32>) -> Result<Vec<Shown>> {
    let mut keys = vec![];
    let (mut of, mut shots, mut all) = (vec![], vec![], vec![]);
    for st in &q.strips {
        let StripKind::Scene { scene: name, cam } = &st.kind else {
            of.push(None);
            continue;
        };
        let known = keys.iter().position(|k| *k == (name, cam));
        of.push(Some(known.unwrap_or(keys.len())));
        if known.is_none() {
            let (scene, sdir) = strip_scene(st, own, dir)?;
            shots.push(Shot { id: keys.len(), start: scene.timeline.start, shutter: f64::from(scene.shutter()) });
            let file = name.ends_with(".kiln").then(|| dir.join(name));
            all.push(Shown { scene, dir: sdir, file, cam: cam.clone(), pictures: vec![], louder: None });
            keys.push((name, cam));
        }
    }
    for (i, (s, pictures)) in all.iter_mut().zip(taken(q, frames, &of, &shots)).enumerate() {
        (s.pictures, s.louder) = (pictures, louder(q, &of, i));
    }
    Ok(all)
}

/// All strip sources of a sequence.
pub struct Sources {
    srcs: Vec<Source>,
    shots: Vec<Shot>,
    last_shot: Option<(usize, f64)>,
    pub timing: SourceTiming,
}

/// Font search: a file path, else a family/file name in the system font dirs.
pub fn find_font(name: Option<&str>, dir: &Path) -> Result<PathBuf> {
    if let Some(n) = name {
        let p = dir.join(n);
        if p.is_file() {
            return Ok(p);
        }
    }
    let home = std::env::home_dir().unwrap_or_default();
    let home = home.display();
    let roots = [
        "/usr/share/fonts".to_string(),
        "/usr/local/share/fonts".to_string(),
        format!("{home}/.local/share/fonts"),
        format!("{home}/.fonts"),
        "/System/Library/Fonts".to_string(),
        "/Library/Fonts".to_string(),
        format!("{home}/Library/Fonts"),
        "C:/Windows/Fonts".to_string(),
        format!("{home}/AppData/Local/Microsoft/Windows/Fonts"),
    ];
    let mut files = vec![];
    for r in &roots {
        walk(Path::new(r), &mut files, 0);
    }
    let stem = |p: &PathBuf| {
        p.file_stem()
            .map(|s| {
                s.to_string_lossy()
                    .to_lowercase()
                    .replace([' ', '-', '_'], "")
            })
            .unwrap_or_default()
    };
    let wanted: Vec<String> = match name {
        Some(n) => vec![n.to_lowercase().replace([' ', '-', '_'], "")],
        None => [
            "DejaVuSans-Bold",
            "LiberationSans-Bold",
            "Arial Bold",
            "arialbd",
            "Helvetica",
            "DejaVuSans",
            "FreeSansBold",
        ]
        .iter()
        .map(|n| n.to_lowercase().replace([' ', '-', '_'], ""))
        .collect(),
    };
    for w in &wanted {
        let w = w.trim_end_matches(".ttf").trim_end_matches(".otf");
        if let Some(f) = files.iter().find(|f| stem(f) == w) {
            return Ok(f.clone());
        }
    }
    Err(Error::new(
        "E_FONT",
        format!("font '{}' not found", name.unwrap_or("(default sans)")),
        "font= takes a .ttf/.otf path (relative to the .kiln file) or a font file name like DejaVuSans",
    ))
}

fn walk(d: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() && depth < 6 {
            walk(&p, out, depth + 1);
        } else if p
            .extension()
            .is_some_and(|x| matches!(x.to_str(), Some("ttf" | "otf" | "ttc")))
        {
            out.push(p);
        }
    }
}

/// Rasterize `text` (lines centred) as straight-alpha RGBA8: (w, h, pixels).
pub fn raster_text(
    font_file: &Path,
    text: &str,
    px: f32,
    color: [f32; 4],
) -> Result<(u32, u32, Vec<u8>)> {
    let data = std::fs::read(font_file)
        .map_err(|e| Error::new("E_FONT", format!("{}: {e}", font_file.display()), ""))?;
    let font = FontVec::try_from_vec(data).map_err(|_| {
        Error::new(
            "E_FONT",
            format!("{}: not a font", font_file.display()),
            "use a .ttf or .otf",
        )
    })?;
    let sf = font.as_scaled(PxScale::from(px.max(1.0)));
    let lines: Vec<&str> = text.split('\n').collect();
    let lh = sf.height() + sf.line_gap();
    let widths: Vec<f32> = lines
        .iter()
        .map(|l| {
            let mut x = 0.0;
            let mut prev = None;
            for ch in l.chars() {
                let g = sf.glyph_id(ch);
                if let Some(p) = prev {
                    x += sf.kern(p, g);
                }
                x += sf.h_advance(g);
                prev = Some(g);
            }
            x
        })
        .collect();
    let pad = 2.0;
    let w = (widths.iter().cloned().fold(1.0f32, f32::max) + 2.0 * pad).ceil() as u32;
    let h = (lh * lines.len() as f32 + 2.0 * pad).ceil() as u32;
    let mut cov = vec![0f32; (w * h) as usize];
    for (li, l) in lines.iter().enumerate() {
        let mut x = pad + (widths.iter().cloned().fold(0.0f32, f32::max) - widths[li]) / 2.0;
        let base = pad + sf.ascent() + lh * li as f32;
        let mut prev = None;
        for ch in l.chars() {
            let gid = sf.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, gid);
            }
            let g = gid.with_scale_and_position(sf.scale(), ab_glyph::point(x, base));
            x += sf.h_advance(gid);
            prev = Some(gid);
            if let Some(o) = font.outline_glyph(g) {
                let b = o.px_bounds();
                o.draw(|gx, gy, c| {
                    let px = b.min.x as i32 + gx as i32;
                    let py = b.min.y as i32 + gy as i32;
                    if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                        let i = (py as u32 * w + px as u32) as usize;
                        cov[i] = (cov[i] + c).min(1.0);
                    }
                });
            }
        }
    }
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let rgb = [to8(color[0]), to8(color[1]), to8(color[2])];
    let mut px8 = Vec::with_capacity(cov.len() * 4);
    for c in cov {
        px8.extend_from_slice(&[rgb[0], rgb[1], rgb[2], to8(c * color[3])]);
    }
    Ok((w, h, px8))
}

/// Files of an image sequence: `#` runs are the frame number (files sorted by number), or a
/// directory of images (sorted by name).
pub fn sequence_files(pattern: &str, dir: &Path) -> Result<Vec<PathBuf>> {
    let p = dir.join(pattern);
    let is_img = |p: &Path| {
        p.extension().is_some_and(|x| {
            matches!(
                x.to_string_lossy().to_lowercase().as_str(),
                "png" | "jpg" | "jpeg"
            )
        })
    };
    let mut files: Vec<PathBuf>;
    if p.is_dir() {
        files = std::fs::read_dir(&p)
            .map_err(|e| Error::new("E_FILE", format!("{}: {e}", p.display()), ""))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| is_img(p))
            .collect();
        files.sort();
    } else {
        let name = p
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let parent = p.parent().unwrap_or(dir);
        let Some(i) = name.find('#') else {
            return Err(Error::new(
                "E_FILE",
                format!("images={pattern}: not a directory and no #### in the name"),
                "images=\"shots/f_####.png\" or images=shots_dir",
            ));
        };
        let j = i + name[i..].chars().take_while(|c| *c == '#').count();
        let (pre, post) = (&name[..i], &name[j..]);
        let mut num: Vec<(u64, PathBuf)> = std::fs::read_dir(parent)
            .map_err(|e| Error::new("E_FILE", format!("{}: {e}", parent.display()), ""))?
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                let mid = n.strip_prefix(pre)?.strip_suffix(post)?;
                if mid.is_empty() || !mid.chars().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                Some((mid.parse().ok()?, e.path()))
            })
            .collect();
        num.sort();
        files = num.into_iter().map(|(_, p)| p).collect();
    }
    if files.is_empty() {
        return Err(Error::new(
            "E_FILE",
            format!("images={pattern}: no images found"),
            "paths are relative to the .kiln file",
        ));
    }
    Ok(files)
}

fn load_image(p: &Path) -> Result<image::RgbaImage> {
    image::open(p)
        .map(|i| i.to_rgba8())
        .map_err(|e| Error::new("E_IMAGE", format!("{}: {e}", p.display()), "png or jpeg"))
}

fn need_file(dir: &Path, f: &str, strip: &str) -> Result<PathBuf> {
    let p = dir.join(f);
    if p.exists() {
        Ok(p)
    } else {
        Err(Error::new(
            "E_FILE",
            format!("strip {strip}: no file {}", p.display()),
            "paths are relative to the .kiln file",
        ))
    }
}

/// A scene with `cam` as its only camera choice (shots cleared, the camera first).
pub fn with_camera(scene: &Scene, cam: Option<&str>) -> Result<Scene> {
    let mut s = scene.clone();
    if let Some(c) = cam {
        let i = s
            .objects
            .iter()
            .position(|o| o.name == c && matches!(o.kind, ObjKind::Camera(_)))
            .ok_or_else(|| {
                Error::new(
                    "E_REF",
                    format!("no camera '{c}' in scene {}", s.name),
                    "cam= names a cam in that scene",
                )
            })?;
        let o = s.objects.remove(i);
        s.objects.insert(0, o);
        for sh in &mut s.timeline.shots {
            sh.camera = None;
        }
    }
    Ok(s)
}

/// The scene a scene strip shows, with its camera chosen, and the folder its paths start from.
pub fn strip_scene(st: &Strip, own: Option<&Scene>, dir: &Path) -> Result<(Scene, PathBuf)> {
    let StripKind::Scene { scene: sname, cam } = &st.kind else {
        return Err(Error::new(
            "E_REF",
            format!("strip {} shows no scene", st.name),
            "",
        ));
    };
    let (scene, sdir) = if sname.ends_with(".kiln") {
        let p = need_file(dir, sname, &st.name)?;
        let text = std::fs::read_to_string(&p)
            .map_err(|e| Error::new("E_FILE", format!("{}: {e}", p.display()), ""))?;
        let d = kiln_lang::seq::parse_doc(&text).map_err(|e| {
            Error::new(
                "E_PARSE",
                format!("{}: {}", p.display(), e[0]),
                "fix the scene file",
            )
        })?;
        let s = d.scene.ok_or_else(|| {
            Error::new(
                "E_REF",
                format!("{} has no scene", p.display()),
                "scene= needs a file with a 3D scene",
            )
        })?;
        (s, p.parent().map(Path::to_path_buf).unwrap_or_default())
    } else {
        match own {
            Some(s) if s.name == *sname => (s.clone(), dir.to_path_buf()),
            _ => {
                return Err(Error::new(
                    "E_REF",
                    format!("strip {}: unknown scene '{sname}'", st.name),
                    "scene= is the scene name in this file or a .kiln path",
                ))
            }
        }
    };
    Ok((with_camera(&scene, cam.as_deref())?, sdir))
}

impl Sources {
    /// Prepare every strip's source. `scene` is the file's own scene; `dir` resolves paths.
    pub fn new(
        gpu: &Gpu,
        q: &Sequence,
        scene: Option<&Scene>,
        dir: &Path,
        fps: f32,
        opts: &Options,
        scenes: &mut dyn SceneRender,
    ) -> Result<Sources> {
        let tools = &opts.tools;
        let mut me = Sources {
            srcs: vec![],
            shots: vec![],
            last_shot: None,
            timing: SourceTiming::default(),
        };
        let mut shot_keys: HashMap<(String, Option<String>), usize> = HashMap::new();
        for st in &q.strips {
            let src = match &st.kind {
                StripKind::Color { .. } => Source::Solid,
                StripKind::Adjust { .. } => Source::Adjust,
                StripKind::Image { file } => {
                    let img = load_image(&need_file(dir, file, &st.name)?)?;
                    let t = gpu.texture(TexKind::Rgba, img.width(), img.height());
                    gpu.upload_rgba(&t, img.as_raw());
                    Source::Static(t)
                }
                StripKind::Text {
                    text,
                    font,
                    size,
                    color,
                    ..
                } => {
                    let f = find_font(font.as_deref(), dir)?;
                    let (w, h, px) = raster_text(&f, text, *size, *color)?;
                    let t = gpu.texture(TexKind::Rgba, w, h);
                    gpu.upload_rgba(&t, &px);
                    Source::Static(t)
                }
                StripKind::Images { pattern } => Source::Images {
                    files: sequence_files(pattern, dir)?,
                    tex: None,
                    cur: None,
                },
                StripKind::Movie { file } => {
                    let p = need_file(dir, file, &st.name)?;
                    let dec = Movie::open(&tools.ffmpeg, &tools.ffprobe, &p, fps)?;
                    let tex = gpu.texture(TexKind::Nv12, dec.w, dec.h);
                    Source::Movie {
                        dec,
                        tex,
                        cur: None,
                    }
                }
                StripKind::Scene { scene: sname, cam } => {
                    let key = (sname.clone(), cam.clone());
                    let shot = match shot_keys.get(&key) {
                        Some(i) => *i,
                        None => {
                            let (s, sdir) = strip_scene(st, scene, dir)?;
                            let id = scenes.load(&s, &sdir, [gpu.w, gpu.h], opts)?;
                            let other = sname.ends_with(".kiln").then(|| dir.join(sname));
                            scenes.comes_from(id, other.as_deref().or(opts.file.as_deref()), cam.as_deref());
                            me.shots.push(Shot {
                                id,
                                start: s.timeline.start,
                                shutter: f64::from(s.shutter()),
                            });
                            let i = me.shots.len() - 1;
                            shot_keys.insert(key, i);
                            i
                        }
                    };
                    Source::Scene {
                        shot,
                        tex: gpu.texture(TexKind::Rgba, gpu.w, gpu.h),
                        cur: None,
                    }
                }
            };
            me.srcs.push(src);
        }
        Ok(me)
    }

    /// Tell the renderer which pictures the frames `range` of the edit take, before the first one. An earlier render made those
    /// before `from`; `back` are the ones among them that are drawn once more.
    pub fn expect(&self, q: &Sequence, range: [i32; 2], from: i32, back: &[i32], scenes: &mut dyn SceneRender) {
        let of = |s: &Source| if let Source::Scene { shot, .. } = s { Some(*shot) } else { None };
        let of: Vec<_> = self.srcs.iter().map(of).collect();
        tell(q, range, from, back, &of, &self.shots, scenes);
    }

    /// Update the textures the frame's layers need (render, decode, upload).
    pub fn prepare(&mut self, gpu: &Gpu, layers: &[Layer], scenes: &mut dyn SceneRender) -> Result<()> {
        for l in layers {
            let Sources {
                srcs,
                shots,
                last_shot,
                timing,
                ..
            } = self;
            match &mut srcs[l.strip] {
                Source::Images { files, tex, cur } => {
                    let k = (l.src.floor().max(0.0) as usize).min(files.len() - 1);
                    if *cur != Some(k) {
                        let t0 = Instant::now();
                        let img = load_image(&files[k])?;
                        timing.decode_ms += ms(t0);
                        if tex
                            .as_ref()
                            .is_none_or(|t| (t.w, t.h) != (img.width(), img.height()))
                        {
                            *tex = Some(gpu.texture(TexKind::Rgba, img.width(), img.height()));
                        }
                        let t1 = Instant::now();
                        if let Some(t) = tex {
                            gpu.upload_rgba(t, img.as_raw());
                        }
                        timing.upload_ms += ms(t1);
                        *cur = Some(k);
                    }
                }
                Source::Movie { dec, tex, cur } => {
                    let k = l.src.floor() as i64;
                    if *cur != Some(k) {
                        let t0 = Instant::now();
                        let data = dec.frame(k)?;
                        timing.decode_ms += ms(t0);
                        let t1 = Instant::now();
                        gpu.upload_nv12(tex, data);
                        timing.upload_ms += ms(t1);
                        *cur = Some(k);
                    }
                }
                Source::Scene { shot, tex, cur } => {
                    let sh = &shots[*shot];
                    let now = sh.time(l);
                    if *cur == Some(now) {
                        continue;
                    }
                    let cut = match *last_shot {
                        Some((s, f)) => s != *shot || (l.src - f).abs() > 1.5,
                        None => true,
                    };
                    let t0 = Instant::now();
                    let pic = scenes.picture(sh.id, now.0, now.1, cut)?;
                    timing.scene_ms += ms(t0);
                    timing.scene_readback_ms += pic.readback_ms;
                    let t1 = Instant::now();
                    gpu.upload_rgba(tex, &pic.rgba);
                    timing.upload_ms += ms(t1);
                    *cur = Some(now);
                    *last_shot = Some((*shot, l.src));
                }
                Source::Solid | Source::Adjust | Source::Static(_) => {}
            }
        }
        Ok(())
    }

    /// The next picture is made as if it were the first.
    pub fn afresh(&mut self) {
        self.last_shot = None;
        for s in &mut self.srcs {
            if let Source::Scene { cur, .. } = s {
                *cur = None;
            }
        }
    }

    /// Drawing operations for the frame's layers (after [`Sources::prepare`]).
    pub fn ops<'a>(&'a self, gpu: &Gpu, q: &Sequence, layers: &[Layer]) -> Vec<Op<'a>> {
        let (fw, fh) = (gpu.w as f32, gpu.h as f32);
        layers
            .iter()
            .filter_map(|l| {
                let st = &q.strips[l.strip];
                let (src, nat, fit, centre, tint) = match (&self.srcs[l.strip], &st.kind) {
                    (Source::Adjust, StripKind::Adjust { gain, lift, sat }) => {
                        return Some(Op::Adjust {
                            gain: *gain,
                            lift: *lift,
                            sat: *sat,
                            alpha: l.alpha,
                            black: l.black,
                            wipe: l.wipe,
                        })
                    }
                    (Source::Solid, StripKind::Color { color }) => {
                        (Src::Solid, (fw, fh), false, None, *color)
                    }
                    (Source::Static(t), StripKind::Text { pos, .. }) => (
                        Src::Tex(t),
                        (t.w as f32, t.h as f32),
                        false,
                        Some((pos[0] * fw, pos[1] * fh)),
                        [1.0; 4],
                    ),
                    (Source::Static(t), _) => {
                        (Src::Tex(t), (t.w as f32, t.h as f32), true, None, [1.0; 4])
                    }
                    (Source::Images { tex: Some(t), .. }, _)
                    | (Source::Movie { tex: t, .. }, _)
                    | (Source::Scene { tex: t, .. }, _) => {
                        (Src::Tex(t), (t.w as f32, t.h as f32), true, None, [1.0; 4])
                    }
                    _ => return None,
                };
                let f = if fit {
                    (fw / nat.0).min(fh / nat.1)
                } else {
                    1.0
                } * st.scale;
                let (cx, cy) = centre.unwrap_or((fw / 2.0, fh / 2.0));
                let (cx, cy) = (cx + st.offset[0], cy + st.offset[1]);
                let (dw, dh) = (nat.0 * f / 2.0, nat.1 * f / 2.0);
                Some(Op::Draw {
                    src,
                    rect: [cx - dw, cy - dh, cx + dw, cy + dh],
                    tint,
                    alpha: l.alpha,
                    black: l.black,
                    wipe: l.wipe,
                    blend: st.blend,
                })
            })
            .collect()
    }
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Of an edit that goes on the renderer hears all pictures of a scene, then those that are left.
    #[test]
    fn an_edit_that_goes_on_names_all_its_pictures() {
        #[derive(Default)]
        struct Hears(Vec<String>);
        fn frames(p: &[[f64; 2]]) -> Vec<i32> {
            p.iter().map(|p| p[0] as i32).collect()
        }
        impl SceneRender for Hears {
            fn load(&mut self, _: &Scene, _: &Path, _: [u32; 2], _: &Options) -> Result<usize> {
                Ok(0)
            }
            fn shows(&mut self, shot: usize, all: &[[f64; 2]], begun: bool, _: Option<&str>) {
                self.0.push(format!("{shot} shows {:?} {begun}", frames(all)));
            }
            fn expect(&mut self, shot: usize, left: &[[f64; 2]]) {
                self.0.push(format!("{shot} draws {:?}", frames(left)));
            }
            fn picture(&mut self, _: usize, _: f64, _: f64, _: bool) -> Result<crate::scenes::Picture> {
                Ok(Default::default())
            }
        }
        let t = "kiln 1\nstrip a scene=a.kiln frames=1..4\nstrip b scene=b.kiln frames=5..6\n\
                 strip c scene=a.kiln frames=7..8 trim=10\n";
        let q = kiln_lang::seq::parse_doc(t).unwrap().seq;
        let shots = [3, 7].map(|id| Shot { id, start: 0, shutter: 0.5 });
        let heard = |from, back: &[i32]| {
            let mut h = Hears::default();
            tell(&q, [1, 8], from, back, &[Some(0), Some(1), Some(0)], &shots, &mut h);
            h.0
        };
        let b = ["7 shows [0, 1] false", "7 draws [0, 1]"];
        assert_eq!(heard(1, &[]), ["3 shows [0, 1, 2, 3, 10, 11] false", "3 draws [0, 1, 2, 3, 10, 11]", b[0], b[1]]);
        // two frames are there, the second one is handed back once more
        assert_eq!(heard(3, &[2]), ["3 shows [0, 1, 2, 3, 10, 11] true", "3 draws [1, 2, 3, 10, 11]", b[0], b[1]]);
        // nothing is left of the second scene
        assert_eq!(heard(7, &[]), ["3 shows [0, 1, 2, 3, 10, 11] true", "3 draws [10, 11]"]);
        assert!(heard(9, &[]).is_empty());
    }

    #[test]
    fn what_brings_noise_out() {
        let says = |line: &str| {
            let t = format!("kiln 1\nstrip a scene=a.kiln frames=1..100\nstrip b scene=b.kiln frames=101..200\n{line}\n");
            let q = kiln_lang::seq::parse_doc(&t).unwrap().seq;
            let of: Vec<_> = (0..q.strips.len()).map(|i| (i < 2).then_some(i)).collect();
            [louder(&q, &of, 0), louder(&q, &of, 1)].map(Option::unwrap_or_default)
        };
        assert_eq!(says("strip Lift adjust gain=2.5 frames=90..100 ch=3"), ["strip Lift brightens it", ""]);
        assert_eq!(says("strip Lift adjust lift=0.1 frames=1..200 ch=3"), ["strip Lift brightens it"; 2]);
        assert_eq!(says("strip Lift adjust gain=0.8 sat=0 frames=1..200 ch=3"), [""; 2]);
        let of = "strip c color=#000000 frames=1..200 ch=2 scale=3";
        assert_eq!(says(of), [""; 2]);
        let q = kiln_lang::seq::parse_doc("kiln 1\nstrip a scene=a.kiln frames=1..100 scale=2\n").unwrap().seq;
        assert_eq!(louder(&q, &[Some(0)], 0).as_deref(), Some("strip a shows it 2 times as large"));
    }

    /// Films with a note to turn or mirror them, as phones write it: the size and the first row of what is decoded.
    fn turned(card: bool) {
        let d = std::env::temp_dir().join(format!("kiln_turned_{card}_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let ff = |args: &[&str], out: &str| {
            let mut c = Command::new("ffmpeg");
            c.args(["-v", "error", "-y"]).args(args).arg(d.join(out));
            assert!(c.status().unwrap().success(), "{out}");
        };
        // 40 100 over 160 220
        let four = "color=black:s=256x128:r=30:d=0.2,format=yuv420p,\
                    geq=lum='40+60*gte(X,128)+120*gte(Y,64)':cb=128:cr=128";
        ff(&["-f", "lavfi", "-i", four, "-c:v", "libx264", "-qp", "4"], "0.mp4");
        let film = d.join("0.mp4").display().to_string();
        for (name, note, size, row) in [
            ("0", &[][..], (256, 128), [40, 100]),
            // against the clock
            ("90", &["-display_rotation", "90"], (128, 256), [100, 220]),
            ("180", &["-display_rotation", "180"], (256, 128), [220, 160]),
            ("270", &["-display_rotation", "270"], (128, 256), [160, 40]),
            ("mirror", &["-display_hflip"], (256, 128), [100, 40]),
        ] {
            let file = format!("{name}.mp4");
            if !note.is_empty() {
                ff(&[note, &["-i", film.as_str(), "-c", "copy"][..]].concat(), &file);
            }
            let mut m = Movie::open("ffmpeg".as_ref(), "ffprobe".as_ref(), &d.join(&file), 30.0).unwrap();
            m.card = card;
            assert_eq!((m.w, m.h), size, "{name}");
            let w = m.w as usize;
            let got = m.frame(2).unwrap()[..w].to_vec();
            for (x, y) in got.iter().enumerate() {
                let want = row[x / (w / 2)];
                // the step in the middle may ring
                let edge = x.abs_diff(w / 2) < 3;
                assert!(edge || i32::from(*y).abs_diff(want) < 6, "{name} x={x}: {y} instead of {want}");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Whatever its own rate is, a film shows the same picture to an edit that comes from its start and to one that jumps into its middle.
    #[test]
    fn a_film_is_the_same_from_its_middle() {
        let d = std::env::temp_dir().join(format!("kiln_middle_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for (i, rate) in ["24", "30", "60000/1001", "25"].iter().enumerate() {
            let film = d.join(format!("{i}.mp4"));
            // every frame is lighter than the one before it
            let from = format!("color=black:s=64x64:r={rate}:d=2.2,format=yuv420p,geq=lum='20+80*T':cb=128:cr=128");
            let made = Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", &from, "-c:v", "libx264", "-qp", "4"]).arg(&film).status().unwrap();
            assert!(made.success(), "{rate}");
            let open = || {
                let mut m = Movie::open("ffmpeg".as_ref(), "ffprobe".as_ref(), &film, 24.0).unwrap();
                m.card = false;
                m
            };
            let light = |m: &mut Movie, k: i64| m.frame(k).unwrap()[..64 * 64].iter().map(|v| f32::from(*v)).sum::<f32>() / 4096.0;
            let mut m = open();
            let all: Vec<f32> = (0..48).map(|k| light(&mut m, k)).collect();
            assert!(all.windows(2).all(|w| w[1] > w[0] + 1.0), "{rate}: {all:?}");
            for k in [1, 2, 7, 30, 31] {
                let one = light(&mut open(), k);
                assert!((one - all[k as usize]).abs() < 0.8, "{rate}: frame {k} is {one}, from the start {}", all[k as usize]);
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn turned_films_in_software() {
        turned(false);
    }

    #[test]
    fn turned_films_on_the_card() {
        if std::env::var_os("KILN_REQUIRE_GPU").is_some() {
            turned(true);
        }
    }
}

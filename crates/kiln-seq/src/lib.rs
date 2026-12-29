//! # kiln-seq
//!
//! Kiln's video sequencer and audio mix: strips on channels (scene shots, images, image
//! sequences, movies, colours, text, adjustment layers) with offset, trim, speed, opacity and
//! blend; cut, crossfade, wipe and fade-to/from-black transitions; sound strips with volume keys,
//! fades and pan mixed to 48 kHz stereo; GPU compositing (wgpu) and GPU encoding (NVENC /
//! VideoToolbox) to MP4 with AAC or Opus audio.
//!
//! The strips live in the `.kiln` file next to the scene (`strip`, `sound`, `seq` lines, see
//! [`kiln_lang::seq`]); [`render_file`] turns one into an MP4.
//!
//! ```no_run
//! let scenes = &mut kiln_seq::NoScenes; // with scene strips: kiln_mcp::gpu::EditScenes
//! let r = kiln_seq::render_file("edit.kiln".as_ref(), "out.mp4".as_ref(), &Default::default(), scenes)?;
//! println!("{}", r.summary());
//! # Ok::<(), kiln_seq::Error>(())
//! ```
//!
//! Pixels are never composited on the CPU: per frame the CPU only evaluates the timeline (a few
//! numbers per strip, [`timeline`]) and uploads what changed; the GPU composites, converts to
//! `yuv420p` and the encoder reads that. Audio is mixed on the CPU (48 kHz stereo is tiny).
pub mod audio;
pub mod cli;
pub mod encode;
pub mod gpu;
pub mod hits;
pub mod master;
pub mod motion;
pub mod retime;
pub mod scenes;
pub mod sources;
pub mod timeline;

pub use scenes::{NoScenes, SceneRender};

use encode::{AudioCodec, EncodeOptions, Encoder};
use kiln_io::film::{self, Parts};
use kiln_ir::seq::Sequence;
use kiln_lang::seq::Doc;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// An error with a stable code and a fix hint.
#[derive(Clone, Debug, PartialEq)]
pub struct Error {
    pub code: &'static str,
    pub msg: String,
    pub hint: String,
}

impl Error {
    pub fn new(code: &'static str, msg: impl Into<String>, hint: impl Into<String>) -> Error {
        Error {
            code,
            msg: msg.into(),
            hint: hint.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.msg)?;
        if !self.hint.is_empty() {
            write!(f, " ({})", self.hint)?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// External tools.
#[derive(Clone, Debug, PartialEq)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl Default for Tools {
    fn default() -> Tools {
        Tools {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
        }
    }
}

/// Frames encoded so far, shared with a caller that reports progress (kiln-mcp `wait`).
///
/// ```
/// let p = kiln_seq::Progress::default();
/// let q = p.clone();
/// q.add();
/// assert_eq!(p.get(), 1);
/// ```
#[derive(Clone, Debug, Default)]
pub struct Progress(Arc<AtomicUsize>);

impl Progress {
    /// Frames done.
    pub fn get(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }

    /// One more frame done.
    pub fn add(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// Counters are not part of what a render is.
impl PartialEq for Progress {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Render settings (all optional overrides of the file's `seq` line).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    /// Video encoder (default: [`encode::default_codec`]); GPU encoders only.
    pub codec: Option<String>,
    pub cq: Option<u32>,
    pub audio: AudioCodec,
    pub frames: Option<[i32; 2]>,
    pub res: Option<[u32; 2]>,
    /// How scene strips render (`fast` or `pt`; default: as each scene does on its own), their samples and denoiser.
    pub mode: Option<kiln_ir::Mode>,
    pub spp: Option<u32>,
    pub denoise: Option<kiln_ir::Denoise>,
    /// A quick look: scenes render fast with one sample unless `mode` and `spp` say something else.
    pub draft: bool,
    pub tools: Tools,
    /// Timeline frames to also return as RGB stills ([`Report::stills`]), read from the frames
    /// the encoder gets (no second pass).
    pub grab: Vec<i32>,
    /// Counts frames as they reach the encoder.
    pub progress: Progress,
    /// Finishing graph (kiln-comp `comp` lines, `render` = the composited frame) run on every
    /// frame on the GPU before encoding: glow, grade, blur over the whole edit.
    pub comp: Option<kiln_comp::Graph>,
    /// Run `comp` on the light the frame's values stand for (sRGB decoded), as a renderer does, not on the values.
    pub comp_linear: bool,
    /// The scene the finished frames show (`.kiln`): places a lens flare's light and hides it behind geometry.
    pub comp_scene: Option<PathBuf>,
    /// Frame rate (default: the `seq` line, the scene, or 30).
    pub fps: Option<f32>,
    /// The file of the edit, for what belongs beside a scene that stands in it ([`SceneRender::comes_from`]).
    pub file: Option<PathBuf>,
}

impl Options {
    /// Run the `comp` lines of `file` on every frame, in linear light (`kiln seq render --finish`, MCP `finish=`). When
    /// `file` is the shot's own scene, a flare finds its light there and the geometry hides it.
    pub fn finish(mut self, file: &Path) -> Result<Options> {
        let at = file.display();
        let t = std::fs::read_to_string(file)
            .map_err(|e| Error::new("E_FILE", format!("{at}: {e}"), "a .kiln with comp lines"))?;
        let g = kiln_comp::Graph::parse(&t).map_err(|e| Error::new(e.code, format!("{at}: {}", e.msg), e.hint))?;
        if g.nodes.is_empty() {
            return Err(Error::new("E_COMP", format!("{at}: no comp lines"), "e.g. comp film grain amount=0.1"));
        }
        self.comp = Some(g);
        self.comp_linear = true;
        self.comp_scene = Some(file.into());
        Ok(self)
    }
}

/// The finishing graph's view of each frame: its number, and the lights of its flares from [`Options::comp_scene`].
struct Finish {
    graph: kiln_comp::Graph,
    /// The first frame of the whole sequence is the scene's first frame.
    first: i32,
    fps: f64,
    start: f64,
    shot: Option<kiln_render::Session>,
}

impl Finish {
    fn new(gpu: &mut gpu::Gpu, opts: &Options, first: i32, fps: f32) -> Result<Option<Finish>> {
        let Some(graph) = opts.comp.clone() else {
            return Ok(None);
        };
        gpu.set_post(graph.clone(), opts.comp_linear)?;
        let mut f = Finish { graph, first, fps: f64::from(fps), start: 0.0, shot: None };
        let lit = |n: &kiln_comp::Node| matches!(&n.op, kiln_comp::Op::Flare { flare, .. } if flare.at.is_none());
        let Some(n) = f.graph.nodes.iter().find(|n| lit(n)) else {
            return Ok(Some(f));
        };
        let no_scene = || {
            Error::new(
                "E_COMP",
                format!("comp {}: a flare on finished frames needs its light", n.name),
                "put the comp lines in the shot's own .kiln and pass that to --finish, or fix the place: at=0.7,0.8",
            )
        };
        let path = opts.comp_scene.as_ref().ok_or_else(no_scene)?;
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::new("E_FILE", format!("{}: {e}", path.display()), ""))?;
        let scene = kiln_lang::seq::parse_doc(&text)
            .map_err(|es| Error::new("E_PARSE", format!("{}:{}", path.display(), es[0]), "kiln check <file>"))?
            .scene
            .ok_or_else(no_scene)?;
        let err = |e: kiln_render::RenderError| Error::new("E_RENDER", e.to_string(), "");
        let mut s = kiln_render::Session::new().map_err(err)?;
        let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        s.load(&scene, &mut kiln_render::Assets::new(dir)).map_err(err)?;
        f.start = f64::from(scene.timeline.start) / f64::from(scene.timeline.fps.max(1e-3));
        f.shot = Some(s);
        Ok(Some(f))
    }

    fn frame(&mut self, gpu: &mut gpu::Gpu, frame: i32) -> Result<()> {
        let mut shot = kiln_comp::Shot { frame: frame as f32, ..Default::default() };
        if let Some(s) = self.shot.as_mut() {
            let err = |e: kiln_render::RenderError| Error::new("E_RENDER", e.to_string(), "");
            s.set_time(self.start + f64::from(frame - self.first) / self.fps.max(1e-3)).map_err(err)?;
            shot.flares = s.comp_shot(&self.graph, gpu.w, gpu.h).map_err(err)?.flares;
        }
        gpu.set_post_shot(shot);
        Ok(())
    }
}

/// The document of finished frames, for `kiln seq render <frames>`: `path` is a directory of images or a
/// `f_####.png` pattern. One image is one frame, from frame 1, at the size of the first image.
pub fn frames_doc(path: &Path) -> Result<Doc> {
    let files = sources::sequence_files(&path.to_string_lossy(), Path::new("."))?;
    let (w, h) = image::image_dimensions(&files[0])
        .map_err(|e| Error::new("E_IMAGE", format!("{}: {e}", files[0].display()), "png or jpeg"))?;
    let text = format!(
        "kiln 1\nseq res={}x{}\nstrip frames images={:?} frames=1..{} ch=1\n",
        w & !1,
        h & !1,
        path.to_string_lossy(),
        files.len()
    );
    kiln_lang::seq::parse_doc(&text).map_err(|es| Error::new("E_PARSE", es[0].to_string(), "a plain path without quotes"))
}

/// What a render did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub out: PathBuf,
    pub frames: usize,
    /// How many of them an earlier render of the same film had finished.
    pub kept: usize,
    pub w: u32,
    pub h: u32,
    pub fps: f32,
    pub codec: String,
    pub audio: Option<String>,
    pub sounds: usize,
    pub bytes: u64,
    pub wall_ms: f64,
    /// Output frames per wall-clock second (whole render: sources, composite, encode).
    pub encode_fps: f64,
    /// Per-frame averages (ms).
    pub scene_ms: f64,
    pub scene_readback_ms: f64,
    pub decode_ms: f64,
    pub upload_ms: f64,
    /// CPU time to build and submit the composite.
    pub submit_ms: f64,
    /// Time waiting for a composited frame (ring lag 2).
    pub wait_ms: f64,
    pub blocked_ms: f64,
    pub audio_ms: f64,
    pub finish_ms: f64,
    /// Loudness and true peak of the mix, when `seq loudness=` or `peak=` is set, and the loudness asked for.
    pub loudness: Option<master::Loudness>,
    pub loudness_target: Option<f32>,
    pub peak: f32,
    pub clipped: usize,
    pub gpu: String,
    pub scene_gpu: Option<String>,
    /// How the scene strips were rendered ([`SceneRender::label`]).
    pub scenes: String,
    /// The [`Options::grab`] frames, as encoded (before compression).
    pub stills: Vec<Still>,
}

impl Report {
    /// One compact line.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "ok {} {}x{} {} frames @{}fps {} {}{} {:.1} MB in {:.0} ms ({:.0} fps, {:.2}x realtime)",
            self.out.display(),
            self.w,
            self.h,
            self.frames,
            self.fps,
            self.codec,
            self.audio.as_deref().unwrap_or("no audio"),
            if self.sounds > 0 {
                format!(" ({} sounds)", self.sounds)
            } else {
                String::new()
            },
            self.bytes as f64 / 1e6,
            self.wall_ms,
            self.encode_fps,
            self.encode_fps / self.fps as f64,
        );
        s.push_str(&format!(
            "\nper frame ms: scene {:.2} (readback {:.2}) decode {:.2} upload {:.2} submit {:.2} wait {:.2} enc-block {:.2}; audio {:.0} ms; gpu {}",
            self.scene_ms, self.scene_readback_ms, self.decode_ms, self.upload_ms, self.submit_ms, self.wait_ms, self.blocked_ms, self.audio_ms, self.gpu
        ));
        if self.kept > 0 {
            s.push_str(&format!("\nwent on after {} frames of an earlier render", self.kept));
        }
        if !self.scenes.is_empty() {
            s.push_str(&format!("\nscene strips {}", self.scenes));
        }
        if let Some(l) = self.loudness {
            s.push_str(&format!("\nmix {:.1} LUFS, true peak {:.1} dBTP", l.lufs, l.peak));
            if let Some(t) = self.loudness_target.filter(|t| l.lufs < *t as f64 - 0.5) {
                s.push_str(&format!(
                    "\nwarn: {t} LUFS not reached: the limiter would have to flatten it (lower loudness=, or even out the levels)"
                ));
            }
        }
        if self.clipped > 0 {
            s.push_str(&format!(
                "\nwarn: audio peak {:.2}, {} samples clipped (lower vol=)",
                self.peak, self.clipped
            ));
        }
        s
    }
}

/// Frame rate, size and range for a doc.
pub fn settings(doc: &Doc, opts: &Options) -> Result<(f32, [u32; 2], [i32; 2])> {
    let q = &doc.seq;
    let fps = opts
        .fps
        .or(q.fps)
        .or(doc.scene.as_ref().map(|s| s.timeline.fps))
        .unwrap_or(30.0);
    let res = opts.res.or(q.res).unwrap_or_else(|| match &doc.scene {
        Some(s) => {
            let p = s.render.pct.max(1);
            let even = |v: u32, m: u32| (v * p / 100 / m * m).max(m);
            [even(s.render.res[0], 8), even(s.render.res[1], 2)]
        }
        None => [1920, 1080],
    });
    let range = opts.frames.or(q.range()).ok_or_else(|| {
        Error::new(
            "E_EMPTY",
            "the sequence has no strips or sounds",
            "add e.g. `strip s1 scene=main frames=1..60 ch=1`",
        )
    })?;
    Ok((fps, res, range))
}

/// One composited frame: sRGB 8-bit RGB at the output size.
#[derive(Clone, Debug, PartialEq)]
pub struct Still {
    pub frame: i32,
    pub w: u32,
    pub h: u32,
    pub rgb: Vec<u8>,
}

/// Composite single timeline frames without encoding (previews, checks): the same sources and
/// compositor as [`render`], read back as RGB.
pub fn stills(
    doc: &Doc,
    dir: &Path,
    frames: &[i32],
    opts: &Options,
    scenes: &mut dyn SceneRender,
) -> Result<Vec<Still>> {
    let mut out = Vec::with_capacity(frames.len());
    each_still(doc, dir, frames, opts, scenes, &mut |s| {
        out.push(s);
        Ok(Next::On)
    })?;
    Ok(out)
}

/// What comes after a picture of [`each_still`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    On,
    /// The next one, with nothing left in it of those before, as if it were the first.
    Afresh,
    Stop,
}

/// [`stills`], handed over one by one: many frames need the room of one, and their scenes are loaded once.
pub fn each_still(
    doc: &Doc,
    dir: &Path,
    frames: &[i32],
    opts: &Options,
    scenes: &mut dyn SceneRender,
    take: &mut dyn FnMut(Still) -> Result<Next>,
) -> Result<()> {
    let (fps, [w, h], _) = settings(doc, opts)?;
    let q: &Sequence = &doc.seq;
    let mut gpu = gpu::Gpu::new(w, h)?;
    let mut finish = Finish::new(&mut gpu, opts, q.range().map_or(1, |r| r[0]), fps)?;
    let mut srcs =
        sources::Sources::new(&gpu, q, doc.scene.as_ref(), dir, fps, opts, scenes)?;
    let bg = q.bg.unwrap_or([0.0, 0.0, 0.0, 1.0]);
    for &f in frames {
        let layers = timeline::layers(q, f);
        srcs.prepare(&gpu, &layers, scenes)?;
        if let Some(p) = finish.as_mut() {
            p.frame(&mut gpu, f)?;
        }
        let ops = srcs.ops(&gpu, q, &layers);
        let yuv = gpu.compose_now(bg, &ops)?;
        match take(Still { frame: f, w, h, rgb: rgb_of(&yuv, w, h) })? {
            Next::On => {}
            Next::Afresh => srcs.afresh(),
            Next::Stop => break,
        }
    }
    Ok(())
}

/// Parse a `.kiln` file and render its sequence to `out`. A directory of images or a `f_####.png` pattern is rendered
/// as it is ([`frames_doc`]).
pub fn render_file(path: &Path, out: &Path, opts: &Options, scenes: &mut dyn SceneRender) -> Result<Report> {
    if path.is_dir() || path.to_string_lossy().contains('#') {
        return render(&frames_doc(path)?, Path::new("."), out, opts, scenes);
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::new("E_FILE", format!("{}: {e}", path.display()), ""))?;
    let doc = kiln_lang::seq::parse_doc(&text).map_err(|es| {
        let first = &es[0];
        Error::new(
            "E_PARSE",
            format!("{}:{} ({} errors)", path.display(), first, es.len()),
            "kiln seq check <file> lists them all",
        )
    })?;
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let call = format!("kiln seq render {} {}", path.display(), out.display());
    let parts = kept(&doc, &text, &dir, out, opts, &call)?;
    let keep = parts.map(|parts| Keep { parts, stop: &|| false });
    let opts = Options { file: Some(path.into()), ..opts.clone() };
    render_kept(&doc, &dir, out, &opts, scenes, keep)
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// sRGB 8-bit RGB of a `yuv420p` frame.
fn rgb_of(yuv: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let p = gpu::yuv_pixel(yuv, w, h, x, y);
            rgb.extend(p.map(|v| v.round().clamp(0.0, 255.0) as u8));
        }
    }
    rgb
}

fn drain(
    gpu: &gpu::Gpu,
    enc: &mut Encoder,
    (f, p): (i32, gpu::Pending),
    wait_ms: &mut f64,
    grab: &[i32],
    stills: &mut Vec<Still>,
    progress: &Progress,
) -> Result<()> {
    let t = Instant::now();
    let mut buf = enc.buffer();
    gpu.fetch(p, &mut buf)?;
    *wait_ms += ms(t);
    if grab.contains(&f) {
        stills.push(Still {
            frame: f,
            w: gpu.w,
            h: gpu.h,
            rgb: rgb_of(&buf, gpu.w, gpu.h),
        });
    }
    progress.add();
    enc.push(buf)
}

/// A finer setting for film grain, of the finish or of a scene in the edit, and for a drawing ([`kiln_ir::Scene::is_drawn`]).
fn fine_cq(doc: &Doc, dir: &Path, opts: &Options, codec: &str) -> Option<u32> {
    let has = |t: &str| kiln_comp::Graph::parse(t).is_ok_and(|g| g.grains());
    let drawn = |t: &str| t.lines().any(|l| l.starts_with("mat ") && ["unlit=true", "vcol=true"].iter().all(|w| l.split_whitespace().any(|x| x == *w)));
    let strip = |s: &kiln_ir::seq::Strip| match &s.kind {
        kiln_ir::seq::StripKind::Scene { scene, .. } if scene.ends_with(".kiln") => std::fs::read_to_string(dir.join(scene)).is_ok_and(|t| has(&t) || drawn(&t)),
        kiln_ir::seq::StripKind::Scene { .. } => doc.scene.as_ref().is_some_and(|s| s.is_drawn() || has(&s.render.comp.join("\n"))),
        _ => false,
    };
    let any = opts.comp.as_ref().is_some_and(|g| g.grains()) || doc.seq.strips.iter().any(strip);
    any.then(|| kiln_render::VideoOptions::fine(codec))
}

/// A long render that keeps its finished frames ([`film`]) and may be stopped between two of them.
pub struct Keep<'a> {
    pub parts: Parts,
    /// Asked after every frame; `true` ends the render with `E_STOPPED`, all its frames kept.
    pub stop: &'a dyn Fn() -> bool,
}

fn keep_err(e: std::io::Error) -> Error {
    let code = if e.kind() == std::io::ErrorKind::WouldBlock { "E_BUSY" } else { "E_FILE" };
    Error::new(code, e.to_string(), "")
}

/// The parts of the film `out`, when it has a scene strip among `frames` frames: what takes long. `text` and `opts` say
/// what is rendered, `call` how to go on with it.
///
/// ```
/// use kiln_seq::{kept, Options};
/// let doc = kiln_lang::seq::parse_doc("kiln 1\nstrip c color=1,0,0 frames=1..90\n").unwrap();
/// assert!(kept(&doc, "", ".".as_ref(), "a.mp4".as_ref(), &Options::default(), "").unwrap().is_none());
/// ```
pub fn kept(doc: &Doc, text: &str, dir: &Path, out: &Path, opts: &Options, call: &str) -> Result<Option<Parts>> {
    let (_, _, [a, b]) = settings(doc, opts)?;
    let n = (b - a + 1).max(0) as usize;
    let shot = |s: &kiln_ir::seq::Strip| {
        matches!(s.kind, kiln_ir::seq::StripKind::Scene { .. }) && s.frames[0] <= b && s.frames[1] >= a
    };
    if n < film::PART_FRAMES || !doc.seq.strips.iter().any(shot) {
        return Ok(None);
    }
    // the counter, the stills to hand back and the name of the edit change nothing in the film
    let o = Options { progress: Progress::default(), grab: vec![], file: None, ..opts.clone() };
    let key = film::key(&format!("{text}\n{o:?}"), dir);
    // the scene files are in the key, with the `tune` lines their frames are drawn by
    Parts::open(out, key, call, n, &|_, _| 0).map(Some).map_err(keep_err)
}

/// Render a doc's sequence to `out` (paths in the doc resolve against `dir`).
pub fn render(doc: &Doc, dir: &Path, out: &Path, opts: &Options, scenes: &mut dyn SceneRender) -> Result<Report> {
    render_kept(doc, dir, out, opts, scenes, None)
}

/// [`render`] that keeps its finished frames in `keep` and goes on after the ones that are there.
pub fn render_kept(
    doc: &Doc,
    dir: &Path,
    out: &Path,
    opts: &Options,
    scenes: &mut dyn SceneRender,
    mut keep: Option<Keep>,
) -> Result<Report> {
    let t_all = Instant::now();
    let (fps, [w, h], range) = settings(doc, opts)?;
    let q: &Sequence = &doc.seq;
    let codec = opts
        .codec
        .clone()
        .unwrap_or_else(|| encode::default_codec().to_string());
    encode::check_codec(&codec)?;

    // audio first: a float WAV next to the output, removed afterwards
    let t_audio = Instant::now();
    let mut wav: Option<PathBuf> = None;
    let mut mix = audio::Mix::default();
    if !q.sounds.is_empty() {
        let links = motion::links(q, doc.scene.as_ref(), dir, fps)?;
        mix = audio::mix_files(&opts.tools.ffmpeg, dir, doc.scene.as_ref(), q, range, fps, &links)?;
        let name = out
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "out".into());
        let p = out.with_file_name(format!(".{name}.kiln-mix.wav"));
        audio::write_wav(&p, &mix)?;
        // the ceiling is for the file people hear: give back what the codec puts on top
        if let Some(top) = mix.loudness.map(|_| q.peak.map_or(-1.0, f64::from)) {
            let mut ceiling = top;
            for _ in 0..3 {
                let over = opts.audio.true_peak(&opts.tools.ffmpeg, &p)? - top;
                if over <= 0.0 {
                    break;
                }
                ceiling -= over + 0.05;
                master::limit(&mut mix.samples, ceiling);
                audio::write_wav(&p, &mix)?;
            }
            mix.loudness = Some(master::measure(&mix.samples));
        }
        wav = Some(p);
    }
    let audio_ms = ms(t_audio);
    let result = (|| {
        let mut gpu = gpu::Gpu::new(w, h)?;
        let mut finish = Finish::new(&mut gpu, opts, q.range().map_or(range[0], |r| r[0]), fps)?;
        let mut srcs =
            sources::Sources::new(&gpu, q, doc.scene.as_ref(), dir, fps, opts, scenes)?;
        let eo = EncodeOptions {
            w,
            h,
            fps,
            codec: codec.clone(),
            cq: opts.cq.or_else(|| fine_cq(doc, dir, opts, &codec)),
            // a film in parts gets its sound when they are put together
            audio: wav.clone().filter(|_| keep.is_none()).map(|p| (p, opts.audio)),
        };
        let from = range[0] + keep.as_ref().map_or(0, |k| k.parts.done() as i32);
        // frames to hand back that an earlier render made
        let back: Vec<i32> = opts.grab.iter().copied().filter(|f| (range[0]..from).contains(f)).collect();
        srcs.expect(q, range, from, &back, scenes);
        // a film without parts gets its name when it is whole: the program may end in the middle
        let name = out.file_name().unwrap_or_default().to_string_lossy();
        let whole = out.with_file_name(format!(".part.{name}"));
        let start = |keep: &Option<Keep>| {
            let next = keep.as_ref().map(|k| k.parts.next());
            Encoder::start(&opts.tools.ffmpeg, &eo, next.as_deref().unwrap_or(&whole))
        };
        let mut enc = if from <= range[1] { Some(start(&keep)?) } else { None };
        let bg = q.bg.unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let mut inflight: std::collections::VecDeque<(i32, gpu::Pending)> = Default::default();
        let mut stills = vec![];
        let (mut submit_ms, mut wait_ms) = (0.0, 0.0);
        let n = (range[1] - range[0] + 1) as usize;
        let made = (range[1] - from + 1).max(0) as usize;
        for &f in &back {
            let layers = timeline::layers(q, f);
            srcs.prepare(&gpu, &layers, scenes)?;
            if let Some(p) = finish.as_mut() {
                p.frame(&mut gpu, f)?;
            }
            let ops = srcs.ops(&gpu, q, &layers);
            let yuv = gpu.compose_now(bg, &ops)?;
            stills.push(Still { frame: f, w, h, rgb: rgb_of(&yuv, w, h) });
        }
        let (mut part, mut t_part, mut blocked) = (0, Instant::now(), 0.0);
        let mut run = |enc: &mut Option<Encoder>| -> Result<()> {
            let ended = || Error::new("E_ENCODE", "no encoder", "");
            for (i, f) in (from..=range[1]).enumerate() {
                let layers = timeline::layers(q, f);
                srcs.prepare(&gpu, &layers, scenes)?;
                let t = Instant::now();
                if let Some(p) = finish.as_mut() {
                    p.frame(&mut gpu, f)?;
                }
                let ops = srcs.ops(&gpu, q, &layers);
                let p = gpu.compose(bg, &ops, i % gpu::RING)?;
                submit_ms += ms(t);
                inflight.push_back((f, p));
                part += 1;
                let stop = keep.as_ref().is_some_and(|k| (k.stop)());
                let cut = f < range[1] && keep.is_some() && (stop || Parts::full(part, t_part.elapsed()));
                while inflight.len() >= gpu::RING || (cut && !inflight.is_empty()) {
                    if let Some(p) = inflight.pop_front() {
                        drain(
                            &gpu,
                            enc.as_mut().ok_or_else(ended)?,
                            p,
                            &mut wait_ms,
                            &opts.grab,
                            &mut stills,
                            &opts.progress,
                        )?;
                    }
                }
                if let Some(k) = keep.as_mut().filter(|_| cut) {
                    let e = enc.take().ok_or_else(ended)?;
                    blocked += e.blocked_ms;
                    e.finish()?;
                    k.parts.add(part, 0).map_err(keep_err)?;
                    if stop {
                        let m = format!("{} of {n} frames are kept: the same render goes on there", k.parts.done());
                        return Err(Error::new("E_STOPPED", m, ""));
                    }
                    *enc = Some(Encoder::start(&opts.tools.ffmpeg, &eo, &k.parts.next())?);
                    (part, t_part) = (0, Instant::now());
                }
            }
            while let Some(p) = inflight.pop_front() {
                drain(
                    &gpu,
                    enc.as_mut().ok_or_else(ended)?,
                    p,
                    &mut wait_ms,
                    &opts.grab,
                    &mut stills,
                    &opts.progress,
                )?;
            }
            Ok(())
        };
        let r = run(&mut enc);
        blocked += enc.as_ref().map_or(0.0, |e| e.blocked_ms);
        let t_fin = Instant::now();
        let mut bytes = match (r, enc.map_or(Ok(0), Encoder::finish)) {
            (Ok(()), Ok(b)) => b,
            // the ffmpeg error explains a broken pipe better
            (Err(_), Err(e)) | (Ok(()), Err(e)) | (Err(e), Ok(_)) => {
                let _ = std::fs::remove_file(&whole);
                return Err(e);
            }
        };
        if let Some(mut k) = keep.take() {
            k.parts.add(part, 0).map_err(keep_err)?;
            let args = eo.join_args(wav.as_deref().map(|p| (p, opts.audio)));
            let join = |p: &[_], to: &Path| film::join(&opts.tools.ffmpeg, p, f64::from(fps), &args, to);
            k.parts.finish(out, join).map_err(keep_err)?;
            bytes = std::fs::metadata(out).map_or(0, |m| m.len());
        } else {
            std::fs::rename(&whole, out).map_err(|e| {
                let m = format!("{}: {e}; the film is in {}", out.display(), whole.display());
                Error::new("E_FILE", m, "")
            })?;
        }
        let finish_ms = ms(t_fin);
        let nf = made.max(1) as f64;
        let tm = srcs.timing;
        Ok(Report {
            out: out.to_path_buf(),
            frames: n,
            kept: n - made,
            w,
            h,
            fps,
            codec: codec.clone(),
            audio: wav.as_ref().map(|_| opts.audio.name().to_string()),
            sounds: q.sounds.len(),
            bytes,
            wall_ms: 0.0,
            encode_fps: made as f64,
            scene_ms: tm.scene_ms / nf,
            scene_readback_ms: tm.scene_readback_ms / nf,
            decode_ms: tm.decode_ms / nf,
            upload_ms: tm.upload_ms / nf,
            submit_ms: submit_ms / nf,
            wait_ms: wait_ms / nf,
            blocked_ms: blocked / nf,
            audio_ms,
            finish_ms,
            loudness: mix.loudness,
            loudness_target: q.loudness,
            peak: mix.peak,
            clipped: mix.clipped,
            gpu: gpu.name.clone(),
            scene_gpu: scenes.device(),
            scenes: scenes.label(),
            stills,
        })
    })();
    if let Some(p) = &wav {
        let _ = std::fs::remove_file(p);
    }
    let mut r = result?;
    r.wall_ms = ms(t_all);
    r.encode_fps /= (r.wall_ms / 1000.0).max(1e-9);
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grain_is_encoded_finer() {
        let dir = std::env::temp_dir().join(format!("kiln-seq-grain-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.kiln"), "kiln 1\nscene old\ncomp Film grain amount=0.2\n").unwrap();
        std::fs::write(dir.join("clean.kiln"), "kiln 1\nscene clean\nmat Lamp unlit=true\ncomp Corners vignette\n").unwrap();
        std::fs::write(dir.join("drawn.kiln"), "kiln 1\nscene drawn\nmat Drawn base=1,1,1 vcol=true unlit=true\n").unwrap();
        let of = |finish: &str, strip: &str, codec: &str| {
            let mut doc = Doc::default();
            doc.seq.strips = vec![kiln_ir::seq::Strip::new("A", kiln_ir::seq::StripKind::Scene { scene: strip.into(), cam: None }, [0, 9])];
            fine_cq(&doc, &dir, &Options { comp: Some(kiln_comp::Graph::parse(finish).unwrap()), ..Default::default() }, codec)
        };
        assert_eq!(of("comp g grain", "clean.kiln", "hevc_videotoolbox"), Some(90));
        assert_eq!(of("comp g grain", "clean.kiln", "h264_nvenc"), Some(10));
        assert_eq!(of("comp v vignette", "clean.kiln", "h264_nvenc"), None);
        assert_eq!(of("comp v vignette", "old.kiln", "h264_nvenc"), Some(10), "the grain of a scene in the edit");
        assert_eq!(of("comp v vignette", "drawn.kiln", "hevc_videotoolbox"), Some(90), "the faint lines of a drawing in the edit");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

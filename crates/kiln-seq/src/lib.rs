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
//! let r = kiln_seq::render_file("edit.kiln".as_ref(), "out.mp4".as_ref(), &Default::default())?;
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
pub mod sources;
pub mod timeline;

use encode::{AudioCodec, EncodeOptions, Encoder};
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
    /// Scene strip samples per frame (1 = fast preview quality).
    pub spp: u32,
    pub tools: Tools,
    /// Timeline frames to also return as RGB stills ([`Report::stills`]), read from the frames
    /// the encoder gets (no second pass).
    pub grab: Vec<i32>,
    /// Counts frames as they reach the encoder.
    pub progress: Progress,
    /// Finishing graph (kiln-comp `comp` lines, `render` = the composited frame) run on every
    /// frame on the GPU before encoding: glow, grade, blur over the whole edit.
    pub comp: Option<kiln_comp::Graph>,
}

/// What a render did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub out: PathBuf,
    pub frames: usize,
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
    pub peak: f32,
    pub clipped: usize,
    pub gpu: String,
    pub scene_gpu: Option<String>,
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
    let fps = q
        .fps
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
pub fn stills(doc: &Doc, dir: &Path, frames: &[i32], opts: &Options) -> Result<Vec<Still>> {
    let (fps, [w, h], _) = settings(doc, opts)?;
    let q: &Sequence = &doc.seq;
    let mut gpu = gpu::Gpu::new(w, h)?;
    if let Some(g) = &opts.comp {
        gpu.set_post(g.clone())?;
    }
    let mut srcs =
        sources::Sources::new(&gpu, q, doc.scene.as_ref(), dir, fps, &opts.tools, opts.spp)?;
    let bg = q.bg.unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let mut out = Vec::with_capacity(frames.len());
    for &f in frames {
        let layers = timeline::layers(q, f);
        srcs.prepare(&gpu, &layers)?;
        let ops = srcs.ops(&gpu, q, &layers);
        let yuv = gpu.compose_now(bg, &ops)?;
        out.push(Still {
            frame: f,
            w,
            h,
            rgb: rgb_of(&yuv, w, h),
        });
    }
    Ok(out)
}

/// Parse a `.kiln` file and render its sequence to `out`.
pub fn render_file(path: &Path, out: &Path, opts: &Options) -> Result<Report> {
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
    render(&doc, &dir, out, opts)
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

/// Render a doc's sequence to `out` (paths in the doc resolve against `dir`).
pub fn render(doc: &Doc, dir: &Path, out: &Path, opts: &Options) -> Result<Report> {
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
        mix = audio::mix_files(&opts.tools.ffmpeg, dir, q, range, fps)?;
        let name = out
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "out".into());
        let p = out.with_file_name(format!(".{name}.kiln-mix.wav"));
        audio::write_wav(&p, &mix)?;
        wav = Some(p);
    }
    let audio_ms = ms(t_audio);
    let result = (|| {
        let mut gpu = gpu::Gpu::new(w, h)?;
        if let Some(g) = &opts.comp {
            gpu.set_post(g.clone())?;
        }
        let mut srcs =
            sources::Sources::new(&gpu, q, doc.scene.as_ref(), dir, fps, &opts.tools, opts.spp)?;
        let eo = EncodeOptions {
            w,
            h,
            fps,
            codec: codec.clone(),
            cq: opts.cq,
            audio: wav.clone().map(|p| (p, opts.audio)),
        };
        let mut enc = Encoder::start(&opts.tools.ffmpeg, &eo, out)?;
        let bg = q.bg.unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let mut inflight: std::collections::VecDeque<(i32, gpu::Pending)> = Default::default();
        let mut stills = vec![];
        let (mut submit_ms, mut wait_ms) = (0.0, 0.0);
        let n = (range[1] - range[0] + 1) as usize;
        let mut run = || -> Result<()> {
            for (i, f) in (range[0]..=range[1]).enumerate() {
                let layers = timeline::layers(q, f);
                srcs.prepare(&gpu, &layers)?;
                let t = Instant::now();
                let ops = srcs.ops(&gpu, q, &layers);
                let p = gpu.compose(bg, &ops, i % gpu::RING)?;
                submit_ms += ms(t);
                inflight.push_back((f, p));
                if inflight.len() >= gpu::RING {
                    if let Some(p) = inflight.pop_front() {
                        drain(
                            &gpu,
                            &mut enc,
                            p,
                            &mut wait_ms,
                            &opts.grab,
                            &mut stills,
                            &opts.progress,
                        )?;
                    }
                }
            }
            while let Some(p) = inflight.pop_front() {
                drain(
                    &gpu,
                    &mut enc,
                    p,
                    &mut wait_ms,
                    &opts.grab,
                    &mut stills,
                    &opts.progress,
                )?;
            }
            Ok(())
        };
        let r = run();
        let blocked = enc.blocked_ms;
        let t_fin = Instant::now();
        let bytes = match (r, enc.finish()) {
            (Ok(()), Ok(b)) => b,
            // the ffmpeg error explains a broken pipe better
            (Err(_), Err(e)) | (Ok(()), Err(e)) => return Err(e),
            (Err(e), Ok(_)) => return Err(e),
        };
        let finish_ms = ms(t_fin);
        let nf = n.max(1) as f64;
        let tm = srcs.timing;
        Ok(Report {
            out: out.to_path_buf(),
            frames: n,
            w,
            h,
            fps,
            codec: codec.clone(),
            audio: wav.as_ref().map(|_| opts.audio.name().to_string()),
            sounds: q.sounds.len(),
            bytes,
            wall_ms: 0.0,
            encode_fps: 0.0,
            scene_ms: tm.scene_ms / nf,
            scene_readback_ms: tm.scene_readback_ms / nf,
            decode_ms: tm.decode_ms / nf,
            upload_ms: tm.upload_ms / nf,
            submit_ms: submit_ms / nf,
            wait_ms: wait_ms / nf,
            blocked_ms: blocked / nf,
            audio_ms,
            finish_ms,
            peak: mix.peak,
            clipped: mix.clipped,
            gpu: gpu.name.clone(),
            scene_gpu: srcs.scene_device.clone(),
            stills,
        })
    })();
    if let Some(p) = &wav {
        let _ = std::fs::remove_file(p);
    }
    let mut r = result?;
    r.wall_ms = ms(t_all);
    r.encode_fps = r.frames as f64 / (r.wall_ms / 1000.0).max(1e-9);
    Ok(r)
}

//! MP4 output: RGBA8 frames piped straight into ffmpeg's hardware encoder (NVENC, or VideoToolbox on macOS;
//! no per-frame files). A writer thread feeds the pipe so the next frame renders while the previous one is
//! being written.

use crate::error::{ErrorKind, RenderError, Result};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::thread::JoinHandle;
use std::time::Instant;

/// Encoder settings.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoOptions {
    pub fps: f64,
    /// ffmpeg encoder (`h264_nvenc`, `hevc_nvenc`; `h264_videotoolbox`, `hevc_videotoolbox` on macOS).
    pub codec: String,
    /// Quality level. NVENC: `-cq` (lower is better, default 19). VideoToolbox: `-q:v` (1-100, higher is
    /// better, default 65).
    pub cq: u32,
    pub ffmpeg: PathBuf,
}

impl Default for VideoOptions {
    fn default() -> Self {
        Self {
            fps: 30.0,
            codec: if cfg!(target_os = "macos") {
                "h264_videotoolbox"
            } else {
                "h264_nvenc"
            }
            .into(),
            cq: if cfg!(target_os = "macos") { 65 } else { 19 },
            ffmpeg: PathBuf::from("ffmpeg"),
        }
    }
}

impl VideoOptions {
    /// The `cq` that keeps film grain and the faint lines of a drawing, the first things an encoder drops: at the defaults VideoToolbox
    /// keeps an eighth of the grain at most and NVENC 40 %, with these both keep it (about 16 Mbit/s at 1080p).
    ///
    /// ```
    /// assert_eq!(kiln_render::VideoOptions::fine("hevc_videotoolbox"), 90);
    /// assert_eq!(kiln_render::VideoOptions::fine("h264_nvenc"), 10);
    /// ```
    pub fn fine(codec: &str) -> u32 {
        if codec.ends_with("_videotoolbox") { 90 } else { 10 }
    }

    /// The defaults at this rate, `fine` enough for film grain or a drawing.
    pub fn film(fps: f64, fine: bool) -> VideoOptions {
        let o = VideoOptions { fps, ..Default::default() };
        VideoOptions { cq: if fine { Self::fine(&o.codec) } else { o.cq }, ..o }
    }

    /// The same for a film of this scene.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let plain = kiln_render::VideoOptions::of(&s, 24.0);
    /// s.render.comp = vec!["comp Film grain amount=0.2".into()];
    /// assert_ne!(kiln_render::VideoOptions::of(&s, 24.0).cq, plain.cq);
    /// ```
    pub fn of(scene: &kiln_ir::Scene, fps: f64) -> VideoOptions {
        Self::film(fps, scene.is_drawn() || kiln_comp::Graph::parse(&scene.render.comp.join("\n")).is_ok_and(|g| g.grains()))
    }

    /// ffmpeg arguments for a `width` x `height` RGBA stream on stdin into `out`.
    ///
    /// ```
    /// let o = kiln_render::VideoOptions::default();
    /// let a = o.ffmpeg_args(1920, 1080, std::path::Path::new("o.mp4"));
    /// assert!(a.windows(2).any(|w| w[0] == "-c:v" && w[1] == o.codec));
    /// assert!(a.windows(2).any(|w| w[0] == "-s" && w[1] == "1920x1080"));
    /// let vt = kiln_render::VideoOptions { codec: "h264_videotoolbox".into(), cq: 65, ..o };
    /// let a = vt.ffmpeg_args(64, 64, std::path::Path::new("o.mp4"));
    /// assert!(a.windows(2).any(|w| w[0] == "-q:v" && w[1] == "65"));
    /// assert!(!a.iter().any(|s| s == "-cq"));
    /// ```
    pub fn ffmpeg_args(&self, width: u32, height: u32, out: &Path) -> Vec<String> {
        let q = self.cq.to_string();
        let rate: &[&str] = if self.codec.contains("videotoolbox") {
            &["-q:v", &q]
        } else {
            &["-preset", "p4", "-rc", "vbr", "-cq", &q, "-b:v", "0"]
        };
        let size = format!("{width}x{height}");
        let fps = format!("{}", self.fps);
        let out = out.to_string_lossy();
        let head = [
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &size,
            "-framerate",
            &fps,
            "-i",
            "pipe:0",
            "-vf",
            kiln_io::film::TO_VIDEO,
            "-c:v",
            &self.codec,
        ];
        let tail = ["-movflags", "+faststart", &out];
        head.iter()
            .chain(rate)
            .chain(tail.iter())
            .map(|s| s.to_string())
            .collect()
    }
}

/// Result of an encode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoReport {
    pub frames: usize,
    pub bytes: u64,
    /// Time the render loop spent blocked handing frames to the writer (encoder back-pressure).
    pub blocked_ms: f64,
    /// Time from `finish()` to the MP4 being complete.
    pub finish_ms: f64,
}

/// A running ffmpeg encode.
pub struct Mp4Writer {
    child: Child,
    tx: Option<SyncSender<Vec<u8>>>,
    writer: Option<JoinHandle<std::io::Result<()>>>,
    frame_bytes: usize,
    frames: usize,
    blocked_ms: f64,
    out: PathBuf,
}

fn enc_err(msg: impl Into<String>) -> RenderError {
    RenderError::new(ErrorKind::Encode, msg)
}

fn failed(status: ExitStatus, errors: &[u8]) -> RenderError {
    let errors = String::from_utf8_lossy(errors);
    enc_err(format!("ffmpeg exit {status}: {}", kiln_io::film::ffmpeg_said(&errors)))
}

impl Mp4Writer {
    /// Start ffmpeg writing `out`.
    pub fn start(out: &Path, width: u32, height: u32, opts: &VideoOptions) -> Result<Self> {
        let mut child = Command::new(&opts.ffmpeg)
            .args(opts.ffmpeg_args(width, height, out))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| enc_err(format!("spawn {}: {e}", opts.ffmpeg.display())))?;
        let mut stdin: ChildStdin = child.stdin.take().ok_or_else(|| enc_err("ffmpeg stdin"))?;
        let (tx, rx) = sync_channel::<Vec<u8>>(2);
        let writer = std::thread::spawn(move || -> std::io::Result<()> {
            for f in rx {
                stdin.write_all(&f)?;
            }
            stdin.flush()
        });
        Ok(Self {
            child,
            tx: Some(tx),
            writer: Some(writer),
            frame_bytes: width as usize * height as usize * 4,
            frames: 0,
            blocked_ms: 0.0,
            out: out.to_path_buf(),
        })
    }

    /// Queue one RGBA8 frame (blocks only when the encoder is 2 frames behind). Where it is transparent it goes on black.
    pub fn push(&mut self, mut rgba: Vec<u8>) -> Result<()> {
        for p in rgba.as_chunks_mut::<4>().0.iter_mut().filter(|p| p[3] < 255) {
            let a = u32::from(p[3]);
            (0..3).for_each(|c| p[c] = ((u32::from(p[c]) * a + 127) / 255) as u8);
            p[3] = 255;
        }
        if rgba.len() != self.frame_bytes {
            return Err(enc_err(format!(
                "frame has {} bytes, expected {}",
                rgba.len(),
                self.frame_bytes
            )));
        }
        let t = Instant::now();
        let tx = self.tx.as_ref().ok_or_else(|| enc_err("writer closed"))?;
        if tx.send(rgba).is_err() {
            return Err(self.ended());
        }
        self.blocked_ms += t.elapsed().as_secs_f64() * 1000.0;
        self.frames += 1;
        Ok(())
    }

    /// Why ffmpeg takes no more frames. An encoder that does not start (a full card) ends it at the first one.
    fn ended(&mut self) -> RenderError {
        let mut errors = vec![];
        if let Some(mut e) = self.child.stderr.take() {
            let _ = e.read_to_end(&mut errors);
        }
        match self.child.wait() {
            Ok(s) => failed(s, &errors),
            Err(e) => enc_err(format!("ffmpeg wait: {e}")),
        }
    }

    /// Close the stream and wait for the MP4.
    pub fn finish(mut self) -> Result<VideoReport> {
        let t = Instant::now();
        drop(self.tx.take());
        let wres = self.writer.take().map(|h| h.join());
        let out = self
            .child
            .wait_with_output()
            .map_err(|e| enc_err(format!("ffmpeg wait: {e}")))?;
        if !out.status.success() {
            return Err(failed(out.status, &out.stderr));
        }
        match wres {
            Some(Ok(Ok(()))) | None => {}
            Some(Ok(Err(e))) => return Err(enc_err(format!("pipe: {e}"))),
            Some(Err(_)) => return Err(enc_err("writer thread panicked")),
        }
        let bytes = std::fs::metadata(&self.out).map(|m| m.len()).unwrap_or(0);
        Ok(VideoReport {
            frames: self.frames,
            bytes,
            blocked_ms: self.blocked_ms,
            finish_ms: t.elapsed().as_secs_f64() * 1000.0,
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// `false` stands for an ffmpeg whose encoder does not start: the frame that finds it gone says how it ended.
    #[test]
    fn a_frame_says_why_ffmpeg_ended() {
        let o = VideoOptions { ffmpeg: "false".into(), ..Default::default() };
        let mut w = Mp4Writer::start(Path::new("unused.mp4"), 64, 64, &o).unwrap();
        let e = (0..1000).find_map(|_| w.push(vec![0; 64 * 64 * 4]).err()).unwrap();
        assert!(e.message.starts_with("ffmpeg exit "), "{e}");
    }
}

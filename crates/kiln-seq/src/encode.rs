//! MP4 out: `yuv420p` frames from the GPU piped into ffmpeg's hardware encoder (NVENC, or
//! VideoToolbox on macOS), muxed with the audio mix as AAC or Opus. GPU encoders only: there is
//! no libx264/libx265 path and no CPU fallback.
use crate::{Error, Result};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::Instant;

/// The hardware video encoders Kiln drives.
pub const GPU_CODECS: [&str; 5] = [
    "h264_nvenc",
    "hevc_nvenc",
    "av1_nvenc",
    "h264_videotoolbox",
    "hevc_videotoolbox",
];

/// The platform's default GPU encoder.
pub fn default_codec() -> &'static str {
    if cfg!(target_os = "macos") {
        "h264_videotoolbox"
    } else {
        "h264_nvenc"
    }
}

/// Audio codec in the MP4.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioCodec {
    #[default]
    Aac,
    Opus,
}

impl AudioCodec {
    fn args(self) -> Vec<String> {
        let a = match self {
            AudioCodec::Aac => ["-c:a", "aac", "-b:a", "192k"],
            AudioCodec::Opus => ["-c:a", "libopus", "-b:a", "160k"],
        };
        a.map(String::from).to_vec()
    }

    /// True peak (dBTP) of `wav` once this codec has been over it: lossy codecs add a little.
    pub fn true_peak(self, ffmpeg: &Path, wav: &Path) -> Result<f64> {
        let tmp = wav.with_extension("mka");
        let run = Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(wav)
            .args(self.args())
            .arg(&tmp)
            .stdin(Stdio::null())
            .output();
        let peak = match run {
            Ok(o) if o.status.success() => {
                crate::audio::decode(ffmpeg, &tmp).map(|x| crate::master::true_peak(&x))
            }
            Ok(o) => Err(Error::new(
                "E_AUDIO",
                format!(
                    "encode {}: {}",
                    self.name(),
                    String::from_utf8_lossy(&o.stderr).trim()
                ),
                "",
            )),
            Err(e) => Err(Error::new(
                "E_AUDIO",
                format!("spawn ffmpeg: {e}"),
                "install ffmpeg",
            )),
        };
        let _ = std::fs::remove_file(&tmp);
        peak
    }

    pub fn parse(s: &str) -> Option<AudioCodec> {
        match s {
            "aac" => Some(AudioCodec::Aac),
            "opus" => Some(AudioCodec::Opus),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            AudioCodec::Aac => "aac",
            AudioCodec::Opus => "opus",
        }
    }
}

/// Encoder settings.
#[derive(Clone, Debug, PartialEq)]
pub struct EncodeOptions {
    pub w: u32,
    pub h: u32,
    pub fps: f32,
    pub codec: String,
    /// NVENC `-cq` (lower is better, default 19) or VideoToolbox `-q:v` (1-100, default 65).
    pub cq: Option<u32>,
    /// Float WAV with the mix, and its codec in the MP4.
    pub audio: Option<(PathBuf, AudioCodec)>,
}

impl EncodeOptions {
    /// ffmpeg arguments that put the parts of a film together, pictures untouched, with its sound.
    ///
    /// ```
    /// use kiln_seq::encode::*;
    /// let o = EncodeOptions { w: 64, h: 32, fps: 30.0, codec: "hevc_nvenc".into(), cq: None, audio: None };
    /// assert_eq!(o.join_args(None).join(" "), "-c:v copy -tag:v hvc1");
    /// let a = o.join_args(Some(("m.wav".as_ref(), AudioCodec::Aac))).join(" ");
    /// assert!(a.starts_with("-i m.wav -map 0:v:0 -map 1:a:0 -c:v copy") && a.contains("-c:a aac"));
    /// ```
    pub fn join_args(&self, audio: Option<(&Path, AudioCodec)>) -> Vec<String> {
        let mut a: Vec<String> = vec![];
        if let Some((wav, _)) = audio {
            a.extend(["-i".to_string(), wav.to_string_lossy().to_string()]);
            a.extend(["-map", "0:v:0", "-map", "1:a:0"].map(String::from));
        }
        a.extend(["-c:v", "copy"].map(String::from));
        if self.codec.starts_with("hevc") {
            a.extend(["-tag:v", "hvc1"].map(String::from));
        }
        if let Some((_, c)) = audio {
            a.extend(c.args());
            a.extend(["-ar", "48000"].map(String::from));
        }
        a
    }
}

/// Check that `codec` is a GPU encoder.
///
/// ```
/// assert!(kiln_seq::encode::check_codec("h264_nvenc").is_ok());
/// let e = kiln_seq::encode::check_codec("libx264").unwrap_err();
/// assert_eq!(e.code, "E_CODEC");
/// ```
pub fn check_codec(codec: &str) -> Result<()> {
    if GPU_CODECS.contains(&codec) {
        Ok(())
    } else {
        Err(Error::new(
            "E_CODEC",
            format!("'{codec}' is not a GPU encoder"),
            format!(
                "Kiln encodes on the GPU only: {} (default here {})",
                GPU_CODECS.join(" "),
                default_codec()
            ),
        ))
    }
}

/// ffmpeg arguments for `yuv420p` frames on stdin (+ the audio WAV) into `out`.
///
/// ```
/// use kiln_seq::encode::*;
/// let o = EncodeOptions { w: 64, h: 32, fps: 30.0, codec: "h264_nvenc".into(), cq: None,
///     audio: Some(("m.wav".into(), AudioCodec::Aac)) };
/// let a = args(&o, std::path::Path::new("o.mp4"));
/// let has = |k: &str, v: &str| a.windows(2).any(|w| w[0] == k && w[1] == v);
/// assert!(has("-c:v", "h264_nvenc") && has("-c:a", "aac") && has("-pix_fmt", "yuv420p"));
/// assert!(has("-s", "64x32") && has("-cq", "19") && a.iter().any(|x| x.contains("colorspace=bt709")));
/// assert!(!a.iter().any(|s| s.contains("x264") || s.contains("x265")));
/// ```
pub fn args(o: &EncodeOptions, out: &Path) -> Vec<String> {
    let mut a: Vec<String> = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "yuv420p",
        "-s",
        &format!("{}x{}", o.w, o.h),
        "-framerate",
        &format!("{}", o.fps),
        "-i",
        "pipe:0",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if let Some((wav, _)) = &o.audio {
        a.extend(["-i".to_string(), wav.to_string_lossy().to_string()]);
        a.extend(["-map", "0:v:0", "-map", "1:a:0"].map(String::from));
    }
    a.extend(["-c:v".to_string(), o.codec.clone()]);
    if o.codec.contains("videotoolbox") {
        a.extend(["-q:v".to_string(), o.cq.unwrap_or(65).to_string()]);
    } else {
        a.extend(
            [
                "-preset",
                "p4",
                "-rc",
                "vbr",
                "-cq",
                &o.cq.unwrap_or(19).to_string(),
                "-b:v",
                "0",
            ]
            .map(String::from),
        );
    }
    if o.codec.starts_with("hevc") {
        a.extend(["-tag:v", "hvc1"].map(String::from));
    }
    // the frames are BT.709 already: only say so
    a.extend(["-vf", "setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709"].map(String::from));
    if let Some((_, c)) = &o.audio {
        a.extend(c.args());
        a.extend(["-ar", "48000"].map(String::from));
    }
    a.extend(["-movflags", "+faststart"].map(String::from));
    a.push(out.to_string_lossy().to_string());
    a
}

/// A running encode. A writer thread feeds the pipe; spent buffers come back for reuse.
pub struct Encoder {
    child: Child,
    tx: Option<SyncSender<Vec<u8>>>,
    back: Receiver<Vec<u8>>,
    writer: Option<JoinHandle<std::io::Result<()>>>,
    frame_bytes: usize,
    pub frames: usize,
    /// Time spent blocked on encoder back-pressure.
    pub blocked_ms: f64,
    out: PathBuf,
}

fn enc_err(msg: impl Into<String>) -> Error {
    let msg = msg.into();
    let hint = match kiln_io::film::card_full(&msg) {
        Some(h) => h.to_string(),
        None => format!("check `ffmpeg -encoders` lists {}", default_codec()),
    };
    Error::new("E_ENCODE", msg, hint)
}

impl Encoder {
    pub fn start(ffmpeg: &Path, o: &EncodeOptions, out: &Path) -> Result<Encoder> {
        check_codec(&o.codec)?;
        let mut child = Command::new(ffmpeg)
            .args(args(o, out))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| enc_err(format!("spawn {}: {e}", ffmpeg.display())))?;
        let mut stdin = child.stdin.take().ok_or_else(|| enc_err("ffmpeg stdin"))?;
        let (tx, rx) = sync_channel::<Vec<u8>>(3);
        let (btx, back) = sync_channel::<Vec<u8>>(4);
        let writer = std::thread::spawn(move || -> std::io::Result<()> {
            for f in rx {
                stdin.write_all(&f)?;
                let _ = btx.try_send(f);
            }
            stdin.flush()
        });
        Ok(Encoder {
            child,
            tx: Some(tx),
            back,
            writer: Some(writer),
            frame_bytes: o.w as usize * o.h as usize * 3 / 2,
            frames: 0,
            blocked_ms: 0.0,
            out: out.to_path_buf(),
        })
    }

    /// A buffer for the next frame (recycled when one is free).
    pub fn buffer(&self) -> Vec<u8> {
        self.back
            .try_recv()
            .unwrap_or_else(|_| Vec::with_capacity(self.frame_bytes))
    }

    /// Queue one `yuv420p` frame.
    pub fn push(&mut self, frame: Vec<u8>) -> Result<()> {
        if frame.len() != self.frame_bytes {
            return Err(enc_err(format!(
                "frame has {} bytes, expected {}",
                frame.len(),
                self.frame_bytes
            )));
        }
        let t = Instant::now();
        self.tx
            .as_ref()
            .ok_or_else(|| enc_err("writer closed"))?
            .send(frame)
            .map_err(|_| enc_err("ffmpeg stopped reading (see ffmpeg error)"))?;
        self.blocked_ms += t.elapsed().as_secs_f64() * 1000.0;
        self.frames += 1;
        Ok(())
    }

    /// Close the pipe and wait for the MP4; returns its size in bytes.
    pub fn finish(mut self) -> Result<u64> {
        drop(self.tx.take());
        let w = self.writer.take().map(|h| h.join());
        let out = self
            .child
            .wait_with_output()
            .map_err(|e| enc_err(format!("ffmpeg wait: {e}")))?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr);
            return Err(enc_err(format!(
                "ffmpeg exit {}: {}",
                out.status,
                kiln_io::film::ffmpeg_said(&msg)
            )));
        }
        match w {
            Some(Ok(Ok(()))) | None => {}
            Some(Ok(Err(e))) => return Err(enc_err(format!("pipe: {e}"))),
            Some(Err(_)) => return Err(enc_err("writer thread panicked")),
        }
        Ok(std::fs::metadata(&self.out).map(|m| m.len()).unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_encoder_without_memory_is_told_from_a_missing_one() {
        let hint = |m: &str| super::enc_err(m).hint;
        assert!(hint("ffmpeg exit 1: OpenEncodeSessionEx failed: out of memory (10)").contains("memory is full"));
        assert!(hint("ffmpeg exit 1: No capable devices found").starts_with("check `ffmpeg -encoders`"));
    }
}

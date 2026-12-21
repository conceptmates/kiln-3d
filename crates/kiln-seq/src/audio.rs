//! Audio: sound strips decoded with ffmpeg to 48 kHz stereo f32, mixed here (volume keys,
//! fades, pan, speed) and written as a float WAV for the muxer.
use crate::{Error, Result};
use kiln_ir::seq::{Sequence, Sound};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Output sample rate.
pub const RATE: u32 = 48_000;

/// A stereo mix.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mix {
    /// Interleaved L R samples.
    pub samples: Vec<f32>,
    /// Peak |sample| before clamping.
    pub peak: f32,
    /// Samples clamped to ±1.
    pub clipped: usize,
}

impl Mix {
    /// Stereo frames (sample pairs).
    pub fn frames(&self) -> usize {
        self.samples.len() / 2
    }
}

/// Decode any audio file ffmpeg reads to 48 kHz interleaved stereo f32.
pub fn decode(ffmpeg: &Path, file: &Path) -> Result<Vec<f32>> {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(file)
        .args([
            "-vn",
            "-f",
            "f32le",
            "-ac",
            "2",
            "-ar",
            &RATE.to_string(),
            "-",
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Error::new("E_AUDIO", format!("spawn ffmpeg: {e}"), "install ffmpeg"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(Error::new(
            "E_AUDIO",
            format!(
                "decode {}: {}",
                file.display(),
                msg.lines().last().unwrap_or("ffmpeg failed")
            ),
            "wav flac mp3 ogg (anything ffmpeg reads)",
        ));
    }
    Ok(out
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect())
}

/// Number of stereo frames for `frames` video frames at `fps`.
///
/// ```
/// assert_eq!(kiln_seq::audio::samples_for(60, 30.0), 96_000);
/// ```
pub fn samples_for(frames: usize, fps: f32) -> usize {
    (frames as f64 * RATE as f64 / fps as f64).round() as usize
}

/// Linear-interpolated stereo sample at fractional position `p` (in stereo frames).
fn sample_at(src: &[f32], p: f64) -> (f32, f32) {
    let n = src.len() / 2;
    if p < 0.0 || n == 0 {
        return (0.0, 0.0);
    }
    let i = p.floor() as usize;
    if i >= n {
        return (0.0, 0.0);
    }
    let t = (p - i as f64) as f32;
    let (l0, r0) = (src[2 * i], src[2 * i + 1]);
    let (l1, r1) = if i + 1 < n {
        (src[2 * i + 2], src[2 * i + 3])
    } else {
        (0.0, 0.0)
    };
    (l0 + (l1 - l0) * t, r0 + (r1 - r0) * t)
}

/// Gain (volume × fades) of `s` at fractional timeline frame `tau`; 0 outside the strip.
///
/// ```
/// use kiln_ir::seq::Sound;
/// let mut s = Sound::new("m", "m.wav", [0, 99]);
/// s.fade_in = 10;
/// s.fade_out = 20;
/// assert_eq!(kiln_seq::audio::gain(&s, 5.0), 0.5);
/// assert_eq!(kiln_seq::audio::gain(&s, 50.0), 1.0);
/// assert_eq!(kiln_seq::audio::gain(&s, 90.0), 0.5);
/// assert_eq!(kiln_seq::audio::gain(&s, 100.0), 0.0);
/// ```
pub fn gain(s: &Sound, tau: f64) -> f32 {
    let (a, b) = (s.frames[0] as f64, s.frames[1] as f64 + 1.0);
    if tau < a || tau >= b {
        return 0.0;
    }
    let mut g = s.vol.at(tau).max(0.0);
    if s.fade_in > 0 {
        g *= ((tau - a) / s.fade_in as f64).min(1.0) as f32;
    }
    if s.fade_out > 0 {
        g *= ((b - tau) / s.fade_out as f64).min(1.0) as f32;
    }
    g
}

/// Balance pan: centre is unity on both sides; -1 mutes the right, 1 the left.
///
/// ```
/// assert_eq!(kiln_seq::audio::pan_gains(0.0), (1.0, 1.0));
/// assert_eq!(kiln_seq::audio::pan_gains(-0.5), (1.0, 0.5));
/// ```
pub fn pan_gains(p: f32) -> (f32, f32) {
    let p = p.clamp(-1.0, 1.0);
    ((1.0 - p).min(1.0), (1.0 + p).min(1.0))
}

/// Mix decoded sounds over the timeline range `range` (inclusive) at `fps`.
/// `sources[i]` is the decoded audio of `sounds[i]` (48 kHz stereo).
pub fn mix(sounds: &[Sound], sources: &[Vec<f32>], range: [i32; 2], fps: f32) -> Mix {
    let frames = (range[1] - range[0] + 1).max(0) as usize;
    let n = samples_for(frames, fps);
    let mut out = vec![0f32; n * 2];
    let per_frame = RATE as f64 / fps as f64;
    for (s, src) in sounds.iter().zip(sources) {
        // only the samples the strip covers
        let first = (((s.frames[0] - range[0]) as f64) * per_frame)
            .ceil()
            .max(0.0) as usize;
        let last = ((((s.frames[1] + 1 - range[0]) as f64) * per_frame).ceil() as usize).min(n);
        let keyed = !matches!(s.vol, kiln_ir::seq::Keyed::Const(_))
            || !matches!(s.pan, kiln_ir::seq::Keyed::Const(_));
        let (mut pl, mut pr) = pan_gains(s.pan.at(0.0));
        for i in first..last {
            let tau = range[0] as f64 + i as f64 / per_frame;
            let g = gain(s, tau);
            if g == 0.0 {
                continue;
            }
            if keyed {
                (pl, pr) = pan_gains(s.pan.at(tau));
            }
            let p = (s.trim as f64 + (tau - s.frames[0] as f64) * s.speed as f64) * per_frame;
            let (l, r) = sample_at(src, p);
            out[2 * i] += l * g * pl;
            out[2 * i + 1] += r * g * pr;
        }
    }
    let mut peak = 0f32;
    let mut clipped = 0;
    for v in &mut out {
        peak = peak.max(v.abs());
        if v.abs() > 1.0 {
            clipped += 1;
            *v = v.clamp(-1.0, 1.0);
        }
    }
    Mix {
        samples: out,
        peak,
        clipped,
    }
}

/// Decode every sound (paths relative to `dir`) and mix.
pub fn mix_files(
    ffmpeg: &Path,
    dir: &Path,
    q: &Sequence,
    range: [i32; 2],
    fps: f32,
) -> Result<Mix> {
    let mut srcs = Vec::with_capacity(q.sounds.len());
    for s in &q.sounds {
        let p = dir.join(&s.file);
        if !p.exists() {
            return Err(Error::new(
                "E_FILE",
                format!("sound {}: no file {}", s.name, p.display()),
                "file= is relative to the .kiln file",
            ));
        }
        srcs.push(decode(ffmpeg, &p)?);
    }
    Ok(mix(&q.sounds, &srcs, range, fps))
}

/// Write an IEEE-float stereo WAV.
pub fn write_wav(path: &Path, m: &Mix) -> Result<()> {
    let data = (m.samples.len() * 4) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 8).to_le_bytes());
    b.extend_from_slice(&8u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for v in &m.samples {
        b.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::File::create(path)
        .and_then(|mut f| f.write_all(&b))
        .map_err(|e| Error::new("E_AUDIO", format!("{}: {e}", path.display()), ""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_ir::seq::Keyed;

    /// Constant stereo source of `secs` seconds.
    fn dc(l: f32, r: f32, secs: f32) -> Vec<f32> {
        (0..(secs * RATE as f32) as usize)
            .flat_map(|_| [l, r])
            .collect()
    }

    fn at(m: &Mix, frame: f64, fps: f32) -> (f32, f32) {
        let i = (frame * RATE as f64 / fps as f64) as usize;
        (m.samples[2 * i], m.samples[2 * i + 1])
    }

    #[test]
    fn length_and_placement() {
        let s = Sound::new("a", "a.wav", [10, 19]);
        let m = mix(&[s], &[dc(0.5, 0.25, 5.0)], [0, 29], 30.0);
        assert_eq!(m.frames(), 48_000);
        assert_eq!(at(&m, 5.0, 30.0), (0.0, 0.0));
        assert_eq!(at(&m, 12.0, 30.0), (0.5, 0.25));
        assert_eq!(at(&m, 20.0, 30.0), (0.0, 0.0));
        // exactly 10 frames of samples
        let nz = m.samples.chunks(2).filter(|c| c[0] != 0.0).count();
        assert_eq!(nz, 16_000);
    }

    #[test]
    fn volume_keys_fades_pan() {
        let mut s = Sound::new("a", "a.wav", [0, 99]);
        s.vol = Keyed::Keys(vec![(0, 0.0), (50, 1.0)]);
        s.fade_out = 10;
        s.pan = Keyed::Const(0.5);
        let m = mix(&[s], &[dc(1.0, 1.0, 5.0)], [0, 99], 25.0);
        let (l, r) = at(&m, 25.0, 25.0);
        assert!((l - 0.25).abs() < 1e-3 && (r - 0.5).abs() < 1e-3, "{l} {r}");
        let (l, r) = at(&m, 95.0, 25.0);
        assert!((r - 0.5).abs() < 1e-3 && (l - 0.25).abs() < 1e-3, "{l} {r}");
    }

    #[test]
    fn sum_clamps_and_reports() {
        let a = Sound::new("a", "a.wav", [0, 9]);
        let b = Sound::new("b", "b.wav", [0, 9]);
        let m = mix(
            &[a, b],
            &[dc(0.7, 0.2, 1.0), dc(0.6, 0.2, 1.0)],
            [0, 9],
            10.0,
        );
        assert_eq!(at(&m, 1.0, 10.0).0, 1.0);
        assert!((at(&m, 1.0, 10.0).1 - 0.4).abs() < 1e-6);
        assert!((m.peak - 1.3).abs() < 1e-6);
        assert_eq!(m.clipped, m.frames());
    }

    #[test]
    fn trim_and_speed_read_the_right_source_samples() {
        // ramp source: value = sample index / RATE (seconds)
        let src: Vec<f32> = (0..RATE * 4)
            .flat_map(|i| {
                let v = i as f32 / RATE as f32 / 10.0;
                [v, v]
            })
            .collect();
        let mut s = Sound::new("a", "a.wav", [0, 29]);
        s.trim = 30; // 1 s in at 30 fps
        s.speed = 2.0;
        let m = mix(&[s], &[src], [0, 29], 30.0);
        // timeline 0.5 s -> source 1 + 0.5*2 = 2 s (ramp value 0.2)
        let (l, _) = at(&m, 15.0, 30.0);
        assert!((l - 0.2).abs() < 1e-4, "{l}");
    }

    #[test]
    fn wav_header() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/kiln-seq-test")
            .join(format!("wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("m.wav");
        let m = Mix {
            samples: vec![0.0, 0.5, -0.5, 1.0],
            ..Default::default()
        };
        write_wav(&p, &m).unwrap();
        let b = std::fs::read(&p).unwrap();
        assert_eq!(&b[..4], b"RIFF");
        assert_eq!(b.len(), 44 + 16);
        assert_eq!(u16::from_le_bytes([b[20], b[21]]), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

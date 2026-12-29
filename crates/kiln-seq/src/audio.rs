//! Audio: sound strips decoded with ffmpeg to 48 kHz stereo f32, mixed here (volume keys,
//! fades, pan, speed) and written as a float WAV for the muxer.
use crate::motion::Links;
use crate::{Error, Result};
use kiln_ir::seq::{Clock, Sequence, Sound};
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
    /// Loudness and true peak, when `seq loudness=` or `peak=` asked for them.
    pub loudness: Option<crate::master::Loudness>,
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
        if msg.contains("does not contain any stream") {
            return Err(Error::new("E_AUDIO", format!("{} has no sound in it", file.display()), ""));
        }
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

/// Which part of its file a sound plays when: the clip's clock, the rate of the scene it follows and its pitch in one.
/// The mix and the checks both read it.
pub struct Position<'a> {
    clock: Clock<'a>,
    /// Edit frames per source frame of the clock: a followed scene has its own frame rate.
    scale: f64,
    /// Position at every 1/32 frame from the sound's first frame, when its pitch moves it.
    table: Vec<f64>,
}

/// Steps per frame of [`Position`]'s table: about 1 ms.
const FINE: f64 = 32.0;

impl<'a> Position<'a> {
    pub fn new(q: &'a Sequence, s: &'a Sound, fps: f32, links: &Links) -> Position<'a> {
        let scale = s
            .follow
            .as_ref()
            .and_then(|n| links.scene_fps.get(n))
            .map_or(1.0, |f| fps as f64 / f.max(1e-3) as f64);
        let mut me = Position {
            clock: q.sound_clock(s),
            scale,
            table: vec![],
        };
        if !s.keep_pitch && (s.pitch.is_some() || s.pitch_from.is_some()) {
            let from = s.frames[0] as f64;
            let mut x = me.at(from);
            let mut table = vec![x];
            for k in 0..(s.len() as f64 * FINE) as usize + 1 {
                let (a, b) = (from + k as f64 / FINE, from + (k + 1) as f64 / FINE);
                x += (me.at(b) - me.at(a)) * pitch(s, (a + b) * 0.5, links) as f64;
                table.push(x);
            }
            me.table = table;
            me.clock.from = from;
        }
        me
    }

    /// Place in the file, in edit frames, at a (fractional) timeline frame.
    pub fn at(&self, tau: f64) -> f64 {
        if self.table.is_empty() {
            return self.clock.at(tau) * self.scale;
        }
        let x = ((tau - self.clock.from) * FINE).max(0.0);
        let i = (x as usize).min(self.table.len() - 2);
        self.table[i] + (self.table[i + 1] - self.table[i]) * (x - i as f64)
    }

    /// `true` if the file is just read at one speed.
    fn is_plain(&self) -> bool {
        self.table.is_empty() && self.scale == 1.0 && self.clock.is_plain()
    }
}

/// Pitch factor of `s` at timeline frame `tau`.
fn pitch(s: &Sound, tau: f64, links: &Links) -> f32 {
    s.pitch.as_ref().map_or(1.0, |k| k.at(tau)) * driven(&s.pitch_from, tau, links).unwrap_or(1.0)
}

fn driven(d: &Option<kiln_ir::seq::Drive>, tau: f64, links: &Links) -> Option<f32> {
    let d = d.as_ref()?;
    Some(d.at(links.curve(d)?.at(tau)))
}

/// Low-pass cutoff of `s` at `tau`, Hz: the lower of `lowpass` and `lowpass_from`.
fn cutoff(s: &Sound, tau: f64, links: &Links) -> Option<f32> {
    let k = s.lowpass.as_ref().map(|k| k.at(tau));
    match (k, driven(&s.lowpass_from, tau, links)) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// 12 dB per octave low-pass whose cutoff may move at any time (a trapezoidal state variable filter); `hz` gives the
/// cutoff at a stereo sample.
fn lowpass(x: &mut [f32], hz: &dyn Fn(usize) -> f32) {
    let mut z = [[0f64; 2]; 2];
    let (mut g, mut open) = (0.0, false);
    for (i, s) in x.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        if i % 32 == 0 {
            let f = hz(i) as f64;
            open = f >= 20_000.0;
            g = (std::f64::consts::PI * f.clamp(10.0, 20_000.0) / RATE as f64).tan();
        }
        let k = std::f64::consts::SQRT_2;
        let a = 1.0 / (1.0 + g * (g + k));
        for (v, z) in s.iter_mut().zip(&mut z) {
            let v3 = *v as f64 - z[1];
            let v1 = a * (z[0] + g * v3);
            let v2 = z[1] + g * v1;
            z[0] = 2.0 * v1 - z[0];
            z[1] = 2.0 * v2 - z[1];
            // above hearing the filter runs on but is not heard
            if !open {
                *v = v2 as f32;
            }
        }
    }
}

/// A file made to repeat without a click: its last 20 ms are faded over its first.
fn seamless(src: &[f32]) -> Vec<f32> {
    let n = src.len() / 2;
    let x = 960.min(n / 4);
    let mut out = src[..2 * (n - x)].to_vec();
    for i in 0..x {
        let t = (i as f32 + 0.5) / x as f32 * std::f32::consts::FRAC_PI_2;
        for c in 0..2 {
            out[2 * i + c] = src[2 * i + c] * t.sin() + src[2 * (n - x + i) + c] * t.cos();
        }
    }
    out
}

/// Mix the sounds of `q` over the timeline range `range` (inclusive) at `fps`. `sources[i]` is the decoded audio of
/// sound `i` (48 kHz stereo), `links` what the sounds take from the picture ([`crate::motion::links`]).
pub fn mix(q: &Sequence, sources: &[Vec<f32>], range: [i32; 2], fps: f32, links: &Links) -> Mix {
    let frames = (range[1] - range[0] + 1).max(0) as usize;
    let n = samples_for(frames, fps);
    let mut out = vec![0f32; n * 2];
    let per_frame = RATE as f64 / fps as f64;
    for (s, src) in q.sounds.iter().zip(sources) {
        let clock = Position::new(q, s, fps, links);
        // only the samples the strip covers
        let first = (((s.frames[0] - range[0]) as f64) * per_frame)
            .ceil()
            .max(0.0) as usize;
        let last = ((((s.frames[1] + 1 - range[0]) as f64) * per_frame).ceil() as usize).min(n);
        let keyed = !matches!(s.vol, kiln_ir::seq::Keyed::Const(_))
            || !matches!(s.pan, kiln_ir::seq::Keyed::Const(_));
        let tau_of = |i: f64| range[0] as f64 + i / per_frame;
        let filter = s.lowpass.is_some() || s.lowpass_from.is_some();
        // a clip that just runs at one speed is read sample by sample; the rest goes through `retime`
        let warped = (s.keep_pitch || s.looped || filter || !clock.is_plain()).then(|| {
            let how = crate::retime::How {
                keep_pitch: s.keep_pitch,
                pitch: &|i| pitch(s, tau_of(i), links) as f64,
                looped: s.looped,
            };
            let file = if s.looped { seamless(src) } else { vec![] };
            let src = if s.looped { &file } else { src };
            let at = |i: f64| clock.at(tau_of(i)) * per_frame;
            let mut w = crate::retime::render(src, &at, first, last, &how);
            if filter {
                lowpass(&mut w, &|i| {
                    cutoff(s, tau_of((first + i) as f64), links).unwrap_or(f32::MAX)
                });
            }
            w
        });
        let (mut pl, mut pr) = pan_gains(s.pan.at(0.0));
        let place = s.at.as_ref().and_then(|at| links.place(at));
        let near = s.near.max(0.01);
        for i in first..last {
            let tau = range[0] as f64 + i as f64 / per_frame;
            let g = gain(s, tau) * driven(&s.vol_from, tau, links).unwrap_or(1.0);
            if g == 0.0 {
                continue;
            }
            if keyed {
                (pl, pr) = pan_gains(s.pan.at(tau));
            }
            let (mut l, mut r) = match &warped {
                Some(w) => (w[2 * (i - first)], w[2 * (i - first) + 1]),
                None => sample_at(src, clock.at(tau) * per_frame),
            };
            if let Some([dist, side]) = place {
                // one source in space: both channels of the file come from it
                let d = dist.at(tau);
                let g = near / near.max(d);
                (l, r) = ((l + r) * 0.5 * g, (l + r) * 0.5 * g);
                // close by it is all around
                (pl, pr) = pan_gains(
                    (s.pan.at(tau) + side.at(tau) * (d / near).min(1.0)).clamp(-1.0, 1.0),
                );
            }
            out[2 * i] += l * g * pl;
            out[2 * i + 1] += r * g * pr;
        }
    }
    let loudness = (q.loudness.is_some() || q.peak.is_some()).then(|| {
        let ceiling = q.peak.map_or(-1.0, f64::from);
        crate::master::finish(&mut out, q.loudness.map(f64::from), ceiling)
    });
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
        loudness,
    }
}

/// Decode or build every sound (paths relative to `dir`, `own` the scene of the same file) and mix.
pub fn mix_files(
    ffmpeg: &Path,
    dir: &Path,
    own: Option<&kiln_ir::Scene>,
    q: &Sequence,
    range: [i32; 2],
    fps: f32,
    links: &Links,
) -> Result<Mix> {
    let mut srcs = Vec::with_capacity(q.sounds.len());
    for s in &q.sounds {
        let p = dir.join(&s.file);
        if s.hits.is_some() && s.file.is_empty() {
            srcs.push(crate::hits::sound(q, s, own, dir, fps, None)?);
            continue;
        }
        if !p.exists() {
            return Err(Error::new(
                "E_FILE",
                format!("sound {}: no file {}", s.name, p.display()),
                "file= is relative to the .kiln file",
            ));
        }
        let x = decode(ffmpeg, &p)?;
        srcs.push(match &s.hits {
            Some(_) => crate::hits::sound(q, s, own, dir, fps, Some(&x))?,
            None => x,
        });
    }
    // a loudness target is for the whole edit: a part of it must not come out at another level
    let whole = match (q.loudness.or(q.peak), q.range()) {
        (Some(_), Some(r)) => [r[0].min(range[0]), r[1].max(range[1])],
        _ => range,
    };
    let mut m = mix(q, &srcs, whole, fps, links);
    if whole != range {
        let at = |f: i32| samples_for((f - whole[0]) as usize, fps);
        let n = samples_for((range[1] - range[0] + 1).max(0) as usize, fps);
        let from = at(range[0]).min(m.frames());
        m.samples = m.samples[2 * from..2 * (from + n).min(m.frames())].to_vec();
    }
    Ok(m)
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

    fn run(sounds: &[Sound], sources: &[Vec<f32>], range: [i32; 2], fps: f32) -> Mix {
        let q = Sequence {
            sounds: sounds.to_vec(),
            ..Default::default()
        };
        mix(&q, sources, range, fps, &Links::default())
    }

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
    fn a_film_without_sound_is_named() {
        let to = std::env::temp_dir().join(format!("kiln-seq-mute-{}.mp4", std::process::id()));
        let made = Command::new("ffmpeg").args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "color=red:s=16x16:r=5:d=1"]).arg(&to).status().unwrap();
        assert!(made.success());
        let e = decode(Path::new("ffmpeg"), &to).unwrap_err();
        let _ = std::fs::remove_file(&to);
        assert!(e.msg.ends_with(".mp4 has no sound in it"), "{}", e.msg);
    }

    #[test]
    fn length_and_placement() {
        let s = Sound::new("a", "a.wav", [10, 19]);
        let m = run(&[s], &[dc(0.5, 0.25, 5.0)], [0, 29], 30.0);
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
        let m = run(&[s], &[dc(1.0, 1.0, 5.0)], [0, 99], 25.0);
        let (l, r) = at(&m, 25.0, 25.0);
        assert!((l - 0.25).abs() < 1e-3 && (r - 0.5).abs() < 1e-3, "{l} {r}");
        let (l, r) = at(&m, 95.0, 25.0);
        assert!((r - 0.5).abs() < 1e-3 && (l - 0.25).abs() < 1e-3, "{l} {r}");
    }

    #[test]
    fn sum_clamps_and_reports() {
        let a = Sound::new("a", "a.wav", [0, 9]);
        let b = Sound::new("b", "b.wav", [0, 9]);
        let m = run(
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
        let m = run(&[s], &[src], [0, 29], 30.0);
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

    #[test]
    fn a_followed_clip_keeps_its_place() {
        use kiln_ir::seq::{Remap, Strip, StripKind};
        // source: a click at every second (30 frames); the strip slows to half speed after one second
        let mut src = vec![0f32; 48_000 * 2 * 5];
        for k in 1..5 {
            src[48_000 * 2 * k] = 1.0;
        }
        let mut q = Sequence::default();
        let mut t = Strip::new(
            "c",
            StripKind::Movie {
                file: "a.mp4".into(),
            },
            [1, 121],
        );
        t.remap = Some(Remap::Speed(vec![(31, 1.0), (32, 0.5)]));
        q.strips.push(t);
        let mut s = Sound::new("a", "a.mp4", [1, 121]);
        s.follow = Some("c".into());
        q.sounds.push(s);
        let m = mix(&q, &[src.clone()], [1, 121], 30.0, &Links::default());
        // the second click: 30 more source frames at half speed = 60 timeline frames, less the ramp's quarter
        let at = |lo: usize| {
            let k = (lo..lo + 20_000)
                .max_by(|a, b| m.samples[2 * a].total_cmp(&m.samples[2 * b]))
                .unwrap_or(0);
            k as f64 / 1600.0
        };
        assert!((at(40_000) - 30.0).abs() < 0.01, "{}", at(40_000));
        assert!((at(130_000) - 89.5).abs() < 0.01, "{}", at(130_000));
        // a scene at 24 fps in a 30 fps edit: source frame 24 is one second
        q.strips[0].remap = None;
        q.strips[0].speed = 0.8;
        let m = mix(
            &q,
            &[src],
            [1, 121],
            30.0,
            &Links {
                scene_fps: [("c".to_string(), 24.0)].into(),
                ..Default::default()
            },
        );
        let k = (20_000..60_000)
            .max_by(|a, b| m.samples[2 * a].total_cmp(&m.samples[2 * b]))
            .unwrap_or(0);
        assert!((k as i64 - 48_000).abs() <= 1, "{k}");
    }
}

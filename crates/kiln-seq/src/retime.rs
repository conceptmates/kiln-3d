//! Sound that runs at a changing speed, backwards or at a kept pitch.
//!
//! Without `keep_pitch` the source is resampled along the clip's clock (a windowed sinc that also removes what would
//! alias above speed 1), like a tape. With it the sound is rebuilt from 50 ms grains taken where the clock points and
//! laid where they continue the previous grain best (WSOLA), so the pitch stays. A held clip is silent in both.

/// Grain length and step, samples at 48 kHz.
const GRAIN: usize = 2400;
const HOP: usize = GRAIN / 2;
/// How far a grain may move to fit the one before it.
const SEARCH: i64 = 720;
/// Half width of the sinc, in zero crossings.
const LOBES: f64 = 12.0;

/// How [`render`] reads the file.
pub struct How<'a> {
    /// Change the speed without the pitch.
    pub keep_pitch: bool,
    /// Pitch factor at an output sample, used with `keep_pitch` (without it the pitch is in `at` already).
    pub pitch: &'a dyn Fn(f64) -> f64,
    /// The file repeats for ever.
    pub looped: bool,
}

impl How<'static> {
    /// Tape speed, or the pitch as recorded; the file plays once.
    pub fn plain(keep_pitch: bool) -> How<'static> {
        How {
            keep_pitch,
            pitch: &|_| 1.0,
            looped: false,
        }
    }
}

/// Output samples `first..last` (stereo, interleaved) of `src`; `at` maps an output sample to a source sample.
///
/// ```
/// let src: Vec<f32> = (0..9600).flat_map(|i| [i as f32, -(i as f32)]).collect();
/// // backwards from sample 4000
/// let out = kiln_seq::retime::render(&src, &|i| 4000.0 - i, 0, 100, &kiln_seq::retime::How::plain(false));
/// assert!((out[2 * 50] - 3950.0).abs() < 0.1 && (out[2 * 50 + 1] + 3950.0).abs() < 0.1);
/// ```
pub fn render(
    src: &[f32],
    at: &dyn Fn(f64) -> f64,
    first: usize,
    last: usize,
    how: &How,
) -> Vec<f32> {
    let keep_pitch = how.keep_pitch;
    let src = File {
        data: src,
        looped: how.looped,
    };
    let n = last.saturating_sub(first);
    // speed over 10 ms, so that a hard stop fades instead of clicking
    let rate = |i: usize| (at(i as f64 + 240.0) - at(i as f64 - 240.0)) / 480.0;
    let mut out = if keep_pitch {
        grains(src, at, &rate, how.pitch, first, n)
    } else {
        let mut out = Vec::with_capacity(n * 2);
        for i in first..last {
            let (l, r) = sinc(src, at(i as f64), rate(i).abs());
            out.extend([l, r]);
        }
        out
    };
    // a held clip is one sample (or one grain) for ever: silence
    let full = if keep_pitch { 0.1 } else { 0.02 };
    for (i, s) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let x = (rate(first + i).abs() / full).min(1.0);
        if x < 1.0 {
            let g = (x * x * (3.0 - 2.0 * x)) as f32;
            s[0] *= g;
            s[1] *= g;
        }
    }
    out
}

/// Interleaved stereo that may repeat.
#[derive(Clone, Copy)]
struct File<'a> {
    data: &'a [f32],
    looped: bool,
}

/// Index of place `i` in a list of `n`.
fn index(i: i64, n: usize, looped: bool) -> Option<usize> {
    if looped && n > 0 {
        return Some(i.rem_euclid(n as i64) as usize);
    }
    usize::try_from(i).ok().filter(|i| *i < n)
}

fn stereo(src: File, i: i64) -> (f32, f32) {
    match index(i, src.data.len() / 2, src.looped) {
        Some(i) => (src.data[2 * i], src.data[2 * i + 1]),
        None => (0.0, 0.0),
    }
}

/// Band-limited sample at `p`, read at `rate` source samples per output sample.
fn sinc(src: File, p: f64, rate: f64) -> (f32, f32) {
    let past = 16.0 * LOBES;
    if !src.looped && (p < -past || p > src.data.len() as f64 / 2.0 + past) {
        return (0.0, 0.0);
    }
    let cut = 1.0 / rate.clamp(1.0, 16.0);
    let i0 = p.round();
    if cut == 1.0 && (p - i0).abs() < 1e-6 {
        return stereo(src, i0 as i64);
    }
    let half = LOBES / cut;
    let (mut l, mut r, mut sum) = (0.0, 0.0, 0.0);
    for i in (p - half).ceil() as i64..=(p + half).floor() as i64 {
        let x = (i as f64 - p) * cut;
        let w = if x.abs() < 1e-9 {
            1.0
        } else {
            let a = std::f64::consts::PI * x;
            a.sin() / a * (0.5 + 0.5 * (a / LOBES).cos())
        };
        let s = stereo(src, i);
        l += w * s.0 as f64;
        r += w * s.1 as f64;
        sum += w;
    }
    ((l / sum) as f32, (r / sum) as f32)
}

/// WSOLA: grains at a fixed step in the output, each read near `at` at the source's own speed (times `pitch`).
fn grains(
    src: File,
    at: &dyn Fn(f64) -> f64,
    rate: &dyn Fn(usize) -> f64,
    pitch: &dyn Fn(f64) -> f64,
    first: usize,
    n: usize,
) -> Vec<f32> {
    let half = HOP as i64;
    // sums of 4 samples for the coarse search
    let mono: Vec<f32> = src
        .data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| s[0] + s[1])
        .collect();
    let low: Vec<f32> = mono.chunks(4).map(|c| c.iter().sum()).collect();
    let find = Search {
        mono: &mono,
        low: &low,
        looped: src.looped,
    };
    let win: Vec<f32> = (0..GRAIN)
        .map(|i| {
            let a = std::f64::consts::TAU * (i as f64 + 0.5) / GRAIN as f64;
            (0.5 - 0.5 * a.cos()) as f32
        })
        .collect();
    let mut out = vec![0f32; n * 2];
    // where the previous grain would go on, and its direction
    let mut prev: Option<(f64, f64)> = None;
    for g in 0..=n / HOP + 1 {
        let mid = g * HOP;
        let want = at((first + mid) as f64);
        let dir = if rate(first + mid) < 0.0 { -1.0 } else { 1.0 };
        let step = dir * pitch((first + mid) as f64);
        let c = match prev {
            Some((next, d)) if d == dir => {
                if (next - want).abs() <= SEARCH as f64 / 2.0 {
                    next // close enough: no splice at all
                } else {
                    find.best(next, want.round() as i64, step)
                }
            }
            _ => want.round(),
        };
        for (j, w) in win.iter().enumerate() {
            let j = j as i64 - half;
            let o = mid as i64 + j;
            if o < 0 || o >= n as i64 {
                continue;
            }
            let s = sinc(src, c + step * j as f64, step.abs());
            out[2 * o as usize] += s.0 * w;
            out[2 * o as usize + 1] += s.1 * w;
        }
        prev = Some((c + step * half as f64, dir));
    }
    out
}

struct Search<'a> {
    mono: &'a [f32],
    /// Sums of 4 samples.
    low: &'a [f32],
    looped: bool,
}

impl Search<'_> {
    /// The place near `want` whose first half continues the sound that would go on at `next`, read at `step`.
    fn best(&self, next: f64, want: i64, step: f64) -> f64 {
        let half = HOP as i64;
        let score = |sig: &[f32], next: f64, c: f64, half: i64| {
            let get =
                |i: f64| index(i.round() as i64, sig.len(), self.looped).map_or(0.0, |i| sig[i]);
            let (mut ab, mut bb) = (0f32, 1e-9f32);
            for j in -half..0 {
                let (a, b) = (get(next + step * j as f64), get(c + step * j as f64));
                ab += a * b;
                bb += b * b;
            }
            ab / bb.sqrt()
        };
        let pick = |r: &mut dyn Iterator<Item = f64>, f: &dyn Fn(f64) -> f32, start: f64| {
            r.fold((start, f(start)), |m, c| {
                let v = f(c);
                if v > m.1 {
                    (c, v)
                } else {
                    m
                }
            })
            .0
        };
        let frac = next - next.floor();
        let from = (want / 4) as f64 + (next / 4.0).fract();
        let coarse = pick(
            &mut (-SEARCH / 4..=SEARCH / 4).map(|d| from + d as f64),
            &|c| score(self.low, next / 4.0, c, half / 4),
            from,
        );
        let near = (coarse * 4.0).floor() + frac;
        pick(
            &mut (-4..=4).map(|d| near + d as f64),
            &|c| score(self.mono, next, c, half),
            near,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    fn tone(hz: f64, secs: f64) -> Vec<f32> {
        (0..(RATE * secs) as usize)
            .flat_map(|i| {
                let v = (std::f64::consts::TAU * hz * i as f64 / RATE).sin() as f32 * 0.5;
                [v, v]
            })
            .collect()
    }

    /// Level of `hz` in the left channel (1 = all of a 0.5 sine).
    fn level(x: &[f32], hz: f64) -> f64 {
        let n = x.len() / 2;
        let (mut c, mut s) = (0.0, 0.0);
        for i in 0..n {
            let a = std::f64::consts::TAU * hz * i as f64 / RATE;
            c += x[2 * i] as f64 * a.cos();
            s += x[2 * i] as f64 * a.sin();
        }
        (c * c + s * s).sqrt() * 2.0 / n as f64 / 0.5
    }

    fn jump(x: &[f32]) -> f32 {
        x.as_chunks::<2>()
            .0
            .iter()
            .zip(x[2..].as_chunks::<2>().0)
            .map(|(a, b)| (b[0] - a[0]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn pitch_follows_or_stays() {
        let src = tone(440.0, 4.0);
        for speed in [0.25, 0.5, 0.8, 1.5, 2.0] {
            let at = move |i: f64| 4800.0 + i * speed;
            let tape = render(&src, &at, 0, 48_000, &How::plain(false));
            assert!(level(&tape, 440.0 * speed) > 0.99, "{speed}");
            let kept = render(&src, &at, 0, 48_000, &How::plain(true));
            assert!(
                level(&kept, 440.0) > 0.97,
                "{speed}: {}",
                level(&kept, 440.0)
            );
            // no clicks: a 440 Hz sine of 0.5 moves at most 0.029 per sample
            assert!(jump(&kept) < 0.04, "{speed}: {}", jump(&kept));
        }
    }

    #[test]
    fn speed_one_is_the_source() {
        let src: Vec<f32> = (0..96_000)
            .map(|i| ((i * 7919) % 1000) as f32 / 1000.0 - 0.5)
            .collect();
        for keep in [false, true] {
            let out = render(&src, &|i| i + 1000.0, 0, 20_000, &How::plain(keep));
            let d = out
                .iter()
                .zip(&src[2000..])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(d < 1e-5, "{keep}: {d}");
        }
    }

    #[test]
    fn fast_sound_does_not_alias() {
        // 15 kHz at three times the speed is 45 kHz: above what the output holds, it would fold to 3 kHz
        let out = render(
            &tone(15_000.0, 2.0),
            &|i| i * 3.0,
            4800,
            28_800,
            &How::plain(false),
        );
        assert!(level(&out, 3_000.0) < 0.003, "{}", level(&out, 3_000.0));
    }

    #[test]
    fn a_hold_is_silent_without_a_click() {
        let src = tone(300.0, 2.0);
        // runs, holds from sample 20000 on
        for keep in [false, true] {
            let out = render(&src, &|i| i.min(20_000.0), 0, 48_000, &How::plain(keep));
            assert!(out[2 * 20_300..].iter().all(|v| *v == 0.0), "{keep}");
            assert!(jump(&out) < 0.03, "{keep}: {}", jump(&out));
        }
    }

    #[test]
    fn backwards_is_mirrored() {
        // a click at source sample 10000 comes out at 30000 - 10000
        let mut src = vec![0f32; 96_000];
        src[20_000] = 1.0;
        for keep in [false, true] {
            let out = render(&src, &|i| 30_000.0 - i, 0, 30_000, &How::plain(keep));
            let k = (0..30_000)
                .max_by(|a, b| out[2 * a].total_cmp(&out[2 * b]))
                .unwrap();
            assert_eq!(k, 20_000, "{keep}");
        }
    }

    #[test]
    fn pitch_moves_without_the_speed() {
        let src = tone(440.0, 4.0);
        for p in [0.5, 1.5] {
            let how = How {
                keep_pitch: true,
                pitch: &|_| p,
                looped: false,
            };
            let out = render(&src, &|i| 20_000.0 + i, 0, 48_000, &how);
            assert!(
                level(&out, 440.0 * p) > 0.97,
                "{p}: {}",
                level(&out, 440.0 * p)
            );
        }
    }

    #[test]
    fn a_loop_goes_on() {
        // 100 whole periods: the loop is one endless tone
        let src = tone(400.0, 0.25);
        for keep in [false, true] {
            let how = How {
                looped: true,
                ..How::plain(keep)
            };
            let out = render(&src, &|i| i * 1.25, 0, 96_000, &how);
            let hz = if keep { 400.0 } else { 500.0 };
            assert!(level(&out, hz) > 0.97, "{keep}: {}", level(&out, hz));
        }
    }
}

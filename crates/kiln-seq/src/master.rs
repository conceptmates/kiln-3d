//! Loudness and peaks of the finished mix: integrated loudness (EBU R128 / ITU-R BS.1770-4), true peak, and a
//! look-ahead limiter that brings a mix to a loudness target under a true-peak ceiling.
use crate::audio::RATE;

/// Limiter look-ahead (and attack), samples: 5 ms.
const AHEAD: usize = 240;
/// Limiter release, seconds.
const RELEASE: f64 = 0.08;
/// Points between two samples that the true peak looks at (4 x oversampling).
const PHASES: usize = 4;
const TAPS: usize = 24;

/// What the mix measures at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loudness {
    /// Integrated loudness, LUFS; -infinity for silence.
    pub lufs: f64,
    /// True peak, dBTP.
    pub peak: f64,
}

/// Second-order filter, direct form 2 transposed.
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// BS.1770 K-weighting at 48 kHz: a high shelf (the head) and a high pass.
fn weighting() -> [Biquad; 2] {
    [
        Biquad {
            b: [1.53512485958697, -2.69169618940638, 1.19839281085285],
            a: [-1.69065929318241, 0.73248077421585],
            z: [0.0; 2],
        },
        Biquad {
            b: [1.0, -2.0, 1.0],
            a: [-1.99004745483398, 0.99007225036621],
            z: [0.0; 2],
        },
    ]
}

/// Integrated loudness of interleaved 48 kHz stereo, LUFS.
///
/// ```
/// // BS.1770: a 997 Hz sine at 0 dBFS in one channel reads -3.01 LUFS
/// let x: Vec<f32> = (0..96_000)
///     .flat_map(|i| [(std::f64::consts::TAU * 997.0 * i as f64 / 48_000.0).sin() as f32, 0.0])
///     .collect();
/// assert!((kiln_seq::master::lufs(&x) + 3.01).abs() < 0.02);
/// ```
pub fn lufs(x: &[f32]) -> f64 {
    // energy of 100 ms steps; a block is four of them (400 ms, 75 % overlap)
    let step = RATE as usize / 10;
    let mut e = vec![0f64; x.len() / 2 / step + 1];
    for ch in 0..2 {
        let mut f = weighting();
        for (i, s) in x.iter().skip(ch).step_by(2).enumerate() {
            let shelf = f[0].run(*s as f64);
            let y = f[1].run(shelf);
            e[i / step] += y * y;
        }
    }
    let n = x.len() / 2;
    let blocks: Vec<f64> = if n < 4 * step {
        vec![e.iter().sum::<f64>() / n.max(1) as f64]
    } else {
        e[..n / step]
            .windows(4)
            .map(|w| w.iter().sum::<f64>() / (4 * step) as f64)
            .collect()
    };
    let db = |z: f64| -0.691 + 10.0 * z.log10();
    let mean = |floor: f64| {
        let (s, k) = blocks
            .iter()
            .filter(|z| db(**z) > floor)
            .fold((0.0, 0usize), |(s, k), z| (s + z, k + 1));
        if k == 0 {
            0.0
        } else {
            s / k as f64
        }
    };
    let open = mean(-70.0);
    if open <= 0.0 {
        return f64::NEG_INFINITY;
    }
    db(mean((db(open) - 10.0).max(-70.0)))
}

/// Interpolation filters for the points 1/4, 2/4, 3/4 between two samples.
fn phases() -> [[f32; TAPS]; PHASES - 1] {
    std::array::from_fn(|p| {
        let t = (p + 1) as f64 / PHASES as f64;
        let mut h: [f64; TAPS] = std::array::from_fn(|k| {
            let x = k as f64 - (TAPS / 2 - 1) as f64 - t;
            let a = std::f64::consts::PI * x;
            a.sin() / a * (0.5 + 0.5 * (a / (TAPS / 2) as f64).cos())
        });
        let sum: f64 = h.iter().sum();
        h.iter_mut().for_each(|v| *v /= sum);
        h.map(|v| v as f32)
    })
}

/// Highest level at and right after every sample, of both channels, between the samples too.
fn peaks(x: &[f32]) -> Vec<f32> {
    let h = phases();
    let n = x.len() / 2;
    let mut out = vec![0f32; n];
    let mut line = vec![0f32; n + TAPS];
    for ch in 0..2 {
        for (d, s) in line[TAPS / 2 - 1..]
            .iter_mut()
            .zip(x.iter().skip(ch).step_by(2))
        {
            *d = *s;
        }
        for (i, o) in out.iter_mut().enumerate() {
            let w = &line[i..i + TAPS];
            *o = o.max(w[TAPS / 2 - 1].abs());
            for f in &h {
                let v: f32 = w.iter().zip(f).map(|(a, b)| a * b).sum();
                *o = o.max(v.abs());
            }
        }
    }
    out
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1e-10).log10()
}

/// True peak of interleaved 48 kHz stereo, dBTP.
pub fn true_peak(x: &[f32]) -> f64 {
    db(peaks(x).iter().copied().fold(0.0, f32::max) as f64)
}

/// Loudness and true peak of a mix.
pub fn measure(x: &[f32]) -> Loudness {
    Loudness {
        lufs: lufs(x),
        peak: true_peak(x),
    }
}

/// Turn down what would rise above `ceiling` (dBTP): 5 ms look-ahead, 80 ms release, both channels alike.
///
/// ```
/// let mut x: Vec<f32> = (0..48_000).map(|i| 2.0 * (i as f32 * 0.05).sin()).collect();
/// kiln_seq::master::limit(&mut x, -1.0);
/// assert!(kiln_seq::master::true_peak(&x) <= -0.99);
/// ```
pub fn limit(x: &mut [f32], ceiling: f64) {
    // the gain moves within an oversampled interval: a second pass catches the last hundredths of a dB
    for _ in 0..3 {
        let p = peaks(x);
        if !duck(x, &p, 1.0, ceiling) {
            return;
        }
    }
}

/// One pass of the limiter; `level[i] * gain` is the peak at sample `i`. `false` if nothing is above the ceiling.
fn duck(x: &mut [f32], level: &[f32], gain: f32, ceiling: f64) -> bool {
    let top = 10f64.powf(ceiling / 20.0) as f32;
    if level.iter().all(|v| *v * gain <= top) {
        return false;
    }
    let n = level.len();
    let need = |i: usize| (top * 0.9995 / (level[i] * gain).max(1e-9)).min(1.0);
    // lowest gain needed within the look-ahead on both sides (a queue of falling minima)
    let mut low = vec![1f32; n + AHEAD];
    let mut q: std::collections::VecDeque<usize> = Default::default();
    for (i, l) in low.iter_mut().enumerate() {
        if i < n {
            while q.back().is_some_and(|b| need(*b) >= need(i)) {
                q.pop_back();
            }
            q.push_back(i);
        }
        while q.front().is_some_and(|f| f + 2 * AHEAD < i) {
            q.pop_front();
        }
        *l = q.front().map_or(1.0, |f| need(*f));
    }
    // low[i + AHEAD] now covers i - AHEAD ..= i + AHEAD
    let k = 1.0 - (-1.0 / (RELEASE * RATE as f64)).exp();
    let mut g = 1f64;
    let slow: Vec<f64> = (0..n)
        .map(|i| {
            g = (g + (1.0 - g) * k).min(low[i + AHEAD] as f64);
            g
        })
        .collect();
    // the mean over the same window: a ramp into every peak that is down in time
    let win = 2 * AHEAD + 1;
    let at = |i: i64| slow[i.clamp(0, n as i64 - 1) as usize];
    let mut sum: f64 = (0..win as i64).map(|j| at(j - AHEAD as i64)).sum();
    for i in 0..n {
        let g = (sum / win as f64) as f32;
        x[2 * i] *= g;
        x[2 * i + 1] *= g;
        sum += at(i as i64 + AHEAD as i64 + 1) - at(i as i64 - AHEAD as i64);
    }
    true
}

/// Bring a mix to `target` LUFS (`None`: leave its level) with nothing above `ceiling` dBTP. The result says how
/// close it got: a mix that is all peaks cannot be made as loud as one likes.
pub fn finish(x: &mut Vec<f32>, target: Option<f64>, ceiling: f64) -> Loudness {
    let Some(target) = target else {
        limit(x, ceiling);
        return measure(x);
    };
    let from = lufs(x);
    if !from.is_finite() {
        return measure(x);
    }
    let dry = x.clone();
    let level = peaks(&dry);
    let mut gain = target - from;
    for _ in 0..6 {
        let g = 10f64.powf(gain / 20.0) as f32;
        x.clear();
        x.extend(dry.iter().map(|v| v * g));
        duck(x, &level, g, ceiling);
        // limiting takes loudness away: push a little harder, but not into a brick
        let short = target - lufs(x);
        if short.abs() < 0.05 || gain + short > target - from + 9.0 {
            break;
        }
        gain += short;
    }
    limit(x, ceiling);
    measure(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, amp: f64, secs: f64) -> Vec<f32> {
        (0..(48_000.0 * secs) as usize)
            .flat_map(|i| {
                let v = (std::f64::consts::TAU * hz * i as f64 / 48_000.0).sin() * amp;
                [v as f32; 2]
            })
            .collect()
    }

    #[test]
    fn gates_like_r128() {
        // EBU Tech 3341 case 3: -36, -23, -36 dBFS stereo sines read -23 LUFS
        let a = |db: f64| 10f64.powf(db / 20.0);
        let mut x = sine(1000.0, a(-36.0), 10.0);
        x.extend(sine(1000.0, a(-23.0), 60.0));
        x.extend(sine(1000.0, a(-36.0), 10.0));
        assert!((lufs(&x) + 23.0).abs() < 0.1, "{}", lufs(&x));
        assert_eq!(lufs(&vec![0.0; 96_000]), f64::NEG_INFINITY);
    }

    #[test]
    fn true_peak_sees_between_samples() {
        // a quarter-rate sine at 45 degrees: the samples stop at -3 dB, the wave does not
        let x: Vec<f32> = (0..9600)
            .flat_map(|i| {
                let v = (std::f64::consts::TAU * (i as f64 + 0.5) / 4.0).sin() as f32;
                [v; 2]
            })
            .collect();
        let samples = x.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((samples - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3);
        assert!(
            true_peak(&x[2000..12_000]).abs() < 0.2,
            "{}",
            true_peak(&x[2000..12_000])
        );
    }

    #[test]
    fn target_and_ceiling_hold() {
        // a quiet bed with loud hits
        let mut x = sine(220.0, 0.03, 6.0);
        for k in 0..6 {
            for i in 0..2400 {
                let v = (0.9 * (-(i as f64) / 400.0).exp() * (i as f64 * 0.3).sin()) as f32;
                x[2 * (k * 48_000 + 9000 + i)] += v;
                x[2 * (k * 48_000 + 9000 + i) + 1] += v;
            }
        }
        let m = finish(&mut x, Some(-16.0), -1.0);
        assert!((m.lufs + 16.0).abs() < 0.1, "{m:?}");
        assert!(m.peak <= -0.99, "{m:?}");
        // no steps: the gain glides
        let quiet = sine(220.0, 0.1, 1.0);
        let mut same = quiet.clone();
        limit(&mut same, -1.0);
        assert_eq!(quiet, same, "below the ceiling nothing is touched");
    }
}

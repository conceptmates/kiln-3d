//! Would a person see the difference between a film frame made the cheap way and the plain one?
//!
//! Each way is drawn twice, with random numbers of its own ("two sides"). [`crate::people`] tells how much worse people find a
//! cheap side than the plain one with other numbers. The two plain sides are not the same either, so only what the cheap way
//! loses more than plain itself counts. Every number is 1 at the limit of what is allowed.
//!
//! ```
//! use kiln_tune::see::{Numbers, Picture, View};
//! let grey = |v: u8| View::of(&[Picture { width: 384, rgb: vec![v; 384 * 384 * 3] }], 1920);
//! let (plain, same, darker) = (grey(120), grey(120), grey(116));
//! assert!(Numbers::of(&[&same, &same], &[&plain, &plain], &[1.0]).seen().seen < 0.01);
//! let seen = Numbers::of(&[&darker, &darker], &[&plain, &plain], &[1.0]).seen();
//! assert!(seen.seen > 1.0 && seen.by.word() == "bright");
//! ```
use crate::people::{lost, turn, Waves};

/// The limits.
pub mod limit {
    /// JOD that a film may lose: with both beside each other 58 of 100 people would find the plain one better, where 50 is no
    /// difference at all.
    pub const LOST: f64 = 0.3;
    /// The same for its worst place alone: 63 of 100.
    pub const WORST: f64 = 0.5;
    /// So many times what its frames lose one by one: noise that is another one in each frame flickers, and noise that stands
    /// still is looked at for longer. By the film part of the original, 24 samples against 64: a running squirrel 1.2 to 1.4,
    /// a diving falcon 1.6 to 1.9, a camera that stands 1.67 everywhere.
    pub const MOVING: f64 = 1.7;
    /// Mean brightness of a piece, L. More shows where one setting follows another.
    pub const BRIGHT: f64 = 0.5;
    /// More own fine pattern than softness explains: steps of too few poses.
    pub const STEPS: f64 = 0.03;
}
use limit::*;

/// Lengths in px, all in proportion to the longer side of the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sizes {
    /// Places are looked for in steps of this.
    pub unit: usize,
    /// Side of the judged middle of a piece.
    pub judged: usize,
    /// What a piece has around it, for the denoiser's sake. The whole piece is a multiple of 32 px.
    pub border: usize,
}

impl Sizes {
    /// 32, 192 and 96 px at 1920.
    pub fn of(long: usize) -> Sizes {
        let unit = 8 * ((long as f64 / 480.0 + 0.5) as usize).max(1);
        Sizes { unit, judged: 6 * unit, border: 3 * unit }
    }

    pub fn piece(&self) -> usize {
        self.judged + 2 * self.border
    }
}

/// A picture as it is shown (sRGB, 3 bytes a px), or a square cut out of one. Of a square the middle [`Sizes::judged`] px are
/// judged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub rgb: Vec<u8>,
}

/// Linear RGB to XYZ.
pub(crate) const XYZ: [[f64; 3]; 3] = [[0.4124564, 0.3575761, 0.1804375], [0.2126729, 0.7151522, 0.0721750], [0.0193339, 0.1191920, 0.9503041]];

/// Light of an sRGB value.
pub(crate) fn linear(v: u8) -> f64 {
    let t = f64::from(v) / 255.0;
    if t <= 0.04045 { t / 12.92 } else { ((t + 0.055) / 1.055).powf(2.4) }
}

pub(crate) fn times(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

/// The judged middle of one piece of one side.
#[derive(Clone, Debug)]
struct Look {
    waves: Waves,
    /// L (0 black, 100 white) without the mean of the 5x5 px around.
    fine: Vec<f32>,
    /// Mean L.
    light: f64,
    /// Not black or white nearly everywhere: there is something to see.
    shows: bool,
}

impl Look {
    fn of(rgb: &[u8], side: usize, long: usize) -> Look {
        let light: Vec<f64> = (0..=255).map(linear).collect();
        let l: Vec<f32> = rgb.as_chunks::<3>().0.iter().map(|p| {
            let y = times(&XYZ, p.map(|v| light[usize::from(v)]))[1];
            (if y > 0.008856 { 116.0 * y.cbrt() - 16.0 } else { 903.3 * y }) as f32
        }).collect();
        let mean = |row: &[f32], x: usize| {
            let near = &row[x.saturating_sub(2)..(x + 3).min(side)];
            near.iter().sum::<f32>() / near.len() as f32
        };
        let around = turn(&turn(&l, side, side, mean), side, side, mean);
        Look {
            waves: Waves::of(rgb, side, long),
            fine: l.iter().zip(around).map(|(v, m)| v - m).collect(),
            light: l.iter().map(|v| f64::from(*v)).sum::<f64>() / l.len() as f64,
            shows: 4 * l.iter().filter(|v| (1.0..=99.0).contains(*v)).count() >= l.len(),
        }
    }
}

/// One side: all pieces of one picture.
#[derive(Clone, Debug)]
pub struct View(Vec<Look>);

impl View {
    /// `long` is the longer side of the whole picture.
    pub fn of(pieces: &[Picture], long: usize) -> View {
        let n = Sizes::of(long).judged;
        View(pieces.iter().map(|p| {
            assert!(p.width >= n && p.rgb.len() == p.width * p.width * 3, "a square of {} px with {} bytes", p.width, p.rgb.len());
            let e = (p.width - n) / 2;
            let middle: Vec<u8> = (e..e + n).flat_map(|y| &p.rgb[(y * p.width + e) * 3..][..n * 3]).copied().collect();
            Look::of(&middle, n, long)
        }).collect())
    }

    /// From made-up squares of L without borders.
    #[cfg(test)]
    pub(crate) fn made(squares: &[Vec<f64>], long: usize) -> View {
        let n = Sizes::of(long).judged;
        let grey = |l: f64| {
            let y = if l > 8.0 { ((l + 16.0) / 116.0).powi(3) } else { l / 903.3 }.clamp(0.0, 1.0);
            let v = if y <= 0.0031308 { 12.92 * y } else { 1.055 * y.powf(1.0 / 2.4) - 0.055 };
            [(255.0 * v + 0.5) as u8; 3]
        };
        View(squares.iter().map(|s| Look::of(&s.iter().flat_map(|l| grey(*l)).collect::<Vec<u8>>(), n, long)).collect())
    }

    pub fn pieces(&self) -> usize {
        self.0.len()
    }
}

/// Fine contrast of one piece, squared L: what the plain sides share, what a cheap side shares with a plain one, two cheap
/// ones with each other, and how much more noise the cheap ones have.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Fine {
    own: f64,
    both: f64,
    two: f64,
    noise: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Part {
    /// JOD against plain, less what plain loses against itself.
    lost: f64,
    /// How many times what the whole picture loses that is, see [`crate::places::shares`].
    share: f64,
    fine: Fine,
    /// Mean L against plain.
    light: f64,
    shows: bool,
}

/// What is measured, before it is weighed. Lies nearly on a straight line over `1 / sqrt(samples)`, so the numbers of a count
/// between two measured ones can be told ([`Numbers::at`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Numbers(Vec<Part>);

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

impl Numbers {
    /// Two or three sides each of the cheap way and the plain one, and the share of each piece ([`crate::places::shares`]).
    pub fn of(cheap: &[&View], plain: &[&View], shares: &[f64]) -> Numbers {
        let n = shares.len();
        assert!(cheap.len() == plain.len() && cheap.len() > 1, "two sides of each, or three");
        assert!(cheap.iter().chain(plain).all(|v| v.0.len() == n), "the same pieces on each side");
        Numbers(shares.iter().enumerate().map(|(i, share)| {
            let [c, p] = [cheap, plain].map(|v| v.iter().map(|v| &v.0[i]).collect::<Vec<&Look>>());
            Part { share: *share, ..Part::of(&c, &p) }
        }).collect())
    }

    /// The plain way against itself.
    pub fn plain(&self) -> Numbers {
        Numbers(self.0.iter().map(|p| Part { lost: 0.0, light: 0.0, fine: Fine { both: p.fine.own, two: p.fine.own, noise: 0.0, ..p.fine }, ..*p }).collect())
    }

    /// What `n` samples would show, between `self` with `a` samples and `other` with `b`, both against the same plain pictures.
    pub fn at(&self, a: u32, other: &Numbers, b: u32, n: u32) -> Numbers {
        let s = |n: u32| f64::from(n).powf(-0.5);
        let t = (s(n) - s(a)) / (s(b) - s(a));
        Numbers(self.0.iter().zip(&other.0).map(|(p, q)| Part {
            lost: mix(p.lost, q.lost, t),
            light: mix(p.light, q.light, t),
            fine: Fine { both: mix(p.fine.both, q.fine.both, t), two: mix(p.fine.two, q.fine.two, t), noise: mix(p.fine.noise, q.fine.noise, t), ..p.fine },
            ..*p
        }).collect())
    }

    /// Mean brightness against plain, L.
    pub fn light(&self) -> f64 {
        self.0.iter().map(|p| p.light).sum::<f64>() / self.0.len().max(1) as f64
    }

    /// Weigh it.
    pub fn seen(&self) -> Seen {
        let shown: Vec<&Part> = self.0.iter().filter(|p| p.shows).collect();
        let worst = shown.iter().copied().max_by(|a, b| a.lost.total_cmp(&b.lost)).copied().unwrap_or_default();
        let sum = |f: fn(&Part) -> f64| shown.iter().map(|p| f(p)).sum::<f64>();
        let [whole, worst_lost] = [sum(|p| p.lost) / sum(|p| p.share).max(0.1), worst.lost].map(|v| MOVING * v);
        let seen = (whole / LOST).max(worst_lost / WORST).max(0.0);
        let bright = shown.iter().map(|p| p.light.abs()).fold(0.0, f64::max) / BRIGHT;
        Seen {
            seen: seen.max(bright),
            by: if bright > seen { Harm::Bright } else { worst.fine.harm() },
            lost: whole,
            worst: worst_lost,
            bright,
            // a lit thing before black: the noisiest place shows it, and that is enough
            known: !shown.is_empty() && (self.0[0].shows || 2 * shown.len() >= self.0.len()),
        }
    }
}

impl Part {
    fn of(cheap: &[&Look], plain: &[&Look]) -> Part {
        let pairs: Vec<(usize, usize)> = (0..plain.len()).flat_map(|b| (0..b).map(move |a| (a, b))).collect();
        let mean = |v: &[&Look]| v.iter().map(|l| l.light).sum::<f64>() / v.len() as f64;
        let mut p = Part { light: mean(cheap) - mean(plain), shows: plain.iter().all(|l| l.shows), ..Part::default() };
        let dot = |a: &Look, b: &Look| a.fine.iter().zip(&b.fine).map(|(a, b)| f64::from(a * b)).sum::<f64>() / a.fine.len() as f64;
        let k = 1.0 / pairs.len() as f64;
        for (a, b) in pairs {
            let [ca, cb, pa, pb] = [cheap[a], cheap[b], plain[a], plain[b]];
            p.lost += k * ((lost(&ca.waves, &pb.waves) + lost(&cb.waves, &pa.waves)) / 2.0 - lost(&pa.waves, &pb.waves));
            let [own, two] = [dot(pa, pb), dot(ca, cb)];
            let noise = (dot(ca, ca) + dot(cb, cb) - dot(pa, pa) - dot(pb, pb)) / 2.0 - two + own;
            let f = &mut p.fine;
            *f = Fine { own: f.own + k * own, two: f.two + k * two, both: f.both + k * (dot(ca, pb) + dot(cb, pa)) / 2.0, noise: f.noise + k * noise };
        }
        p
    }
}

impl Fine {
    /// What it is that one sees.
    fn harm(&self) -> Harm {
        let (k, q) = (self.both / self.own.max(1e-3), self.two / self.own.max(1e-3));
        // a softer picture has q = k * k, a little more the softer it is; one with a false pattern of its own has much more
        if q - k * k > STEPS + 0.1 * (1.0 - k) {
            Harm::Steps
        } else if self.own - 2.0 * self.both + self.two > self.noise {
            Harm::Detail
        } else {
            Harm::Grain
        }
    }
}

/// What a person sees first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Harm {
    Grain,
    Detail,
    /// Fine things stand several times beside each other: too few poses.
    Steps,
    Bright,
}

impl Harm {
    pub fn word(self) -> &'static str {
        match self {
            Harm::Grain => "grain",
            Harm::Detail => "detail",
            Harm::Steps => "steps",
            Harm::Bright => "bright",
        }
    }
}

/// The answer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    /// 1 = at the limit.
    pub seen: f64,
    pub by: Harm,
    /// JOD that the film loses, and its worst place.
    pub lost: f64,
    pub worst: f64,
    /// The place whose brightness is furthest from plain, 1 = at the limit.
    pub bright: f64,
    /// There was enough to look at. Otherwise it says nothing, neither good nor bad.
    pub known: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    const N: usize = 192;

    /// Even dice to normal noise.
    struct Dice(u64);
    impl Dice {
        fn even(&mut self) -> f64 {
            self.0 += 1;
            (crate::dice(7, self.0) >> 11) as f64 / (1u64 << 53) as f64
        }
        /// Blotchy noise with a deviation of 1.
        fn noise(&mut self, sigma: f64) -> Vec<f64> {
            let mut v = Vec::with_capacity(N * N);
            while v.len() < N * N {
                let (r, a) = ((-2.0 * (1.0 - self.even()).ln()).sqrt(), std::f64::consts::TAU * self.even());
                v.extend([r * a.cos(), r * a.sin()]);
            }
            let v = soft(&v, sigma);
            let s = (v.iter().map(|x| x * x).sum::<f64>() / v.len() as f64).sqrt();
            v.iter().map(|x| x / s).collect()
        }
    }

    /// Blurred, round the edges.
    fn soft(v: &[f64], sigma: f64) -> Vec<f64> {
        let r = (4.0 * sigma).ceil() as usize;
        let k: Vec<f64> = (0..=2 * r).map(|i| (-0.5 * ((i as f64 - r as f64) / sigma).powi(2)).exp()).collect();
        let sum: f64 = k.iter().sum();
        let pass = |v: &[f64]| -> Vec<f64> {
            // along a row, and turned over, so that twice does both
            (0..N * N).map(|i| k.iter().enumerate().map(|(j, k)| k / sum * v[i % N * N + (i / N + N + j - r) % N]).sum()).collect()
        };
        pass(&pass(v))
    }

    fn view(pieces: &[Vec<f64>]) -> View {
        View::made(&pieces.iter().map(|p| p.iter().map(|v| 50.0 + v).collect()).collect::<Vec<_>>(), 1920)
    }

    /// Four pieces with more and less fine contrast; `noise` for the cheap sides and the plain ones, and how soft the first
    /// piece of the cheap ones is.
    fn made_up(dice: &mut Dice, noise: [f64; 2], blur: f64) -> Numbers {
        let truth = [3.0, 8.0, 20.0, 5.0].map(|t| dice.noise(1.2).iter().map(|v| v * t).collect::<Vec<f64>>());
        let mut side = |noise: f64, blur: f64| view(&[0, 1, 2, 3].map(|i| {
            let p = if i == 0 && blur > 0.0 { soft(&truth[i], blur) } else { truth[i].clone() };
            p.iter().zip(dice.noise(1.5)).map(|(v, n)| v + noise * n).collect()
        }));
        let v = [side(noise[0], blur), side(noise[0], blur), side(noise[1], 0.0), side(noise[1], 0.0)];
        Numbers::of(&[&v[0], &v[1]], &[&v[2], &v[3]], &[1.0; 4])
    }

    #[test]
    fn noise_and_softness() {
        let mut dice = Dice(1);
        for plain in [0.5, 1.5, 4.0] {
            let s = [1.0, 1.3, 2.0].map(|k| made_up(&mut dice, [plain * k, plain], 0.0).seen());
            assert!(s[0].seen < 0.4 && s[1].seen > s[0].seen + 0.3 && s[2].seen > 2.0 && s[2].by == Harm::Grain && s[2].known, "{s:.3?}");
        }
        // one piece of four is softer
        let s = [0.4, 0.8, 1.2].map(|b| made_up(&mut dice, [0.5; 2], b).seen());
        assert!(s[0].seen < 0.3 && s[1].seen > 0.6 && s[2].seen > 2.0 && s[2].worst > 3.0 * s[2].lost && s[2].by == Harm::Detail, "{s:.3?}");
    }

    #[test]
    fn a_place_stands_for_more_or_less_than_itself() {
        let mut dice = Dice(6);
        let n = made_up(&mut dice, [2.0, 1.5], 0.0);
        let noisy = Numbers(n.0.iter().map(|p| Part { share: 4.0, ..*p }).collect());
        let (a, b) = (n.seen(), noisy.seen());
        assert!((a.lost - 4.0 * b.lost).abs() < 1e-9 && a.worst == b.worst && a.seen > b.seen, "{a:?} {b:?}");
    }

    #[test]
    fn a_false_pattern_is_steps() {
        let mut dice = Dice(3);
        let sharp = [3.0, 8.0, 20.0, 5.0].map(|t| dice.noise(1.2).iter().map(|v| t * v).collect::<Vec<f64>>());
        let double = sharp.each_ref().map(|p| (0..N * N).map(|i| (p[i] + p[i / N * N + (i % N + 4) % N]) / 2.0).collect());
        let (plain, double, soft) = (view(&sharp), view(&double), view(&sharp.each_ref().map(|p| soft(p, 0.7))));
        let by = |v: &View| Numbers::of(&[v, v], &[&plain, &plain], &[1.0; 4]).seen().by;
        assert_eq!((by(&double), by(&soft)), (Harm::Steps, Harm::Detail));
    }

    #[test]
    fn numbers_between_two_counts() {
        let mut dice = Dice(5);
        let (few, many) = (made_up(&mut dice, [3.0, 1.0], 0.5), made_up(&mut dice, [1.5, 1.0], 0.0));
        assert_eq!(few.at(8, &many, 24, 8), few);
        assert!((few.at(8, &few, 24, 13).seen().seen - few.seen().seen).abs() < 1e-9);
        let g = [8, 12, 16, 24].map(|n| few.at(8, &few.plain(), 24, n).seen().seen);
        assert!(g.windows(2).all(|g| g[0] > g[1]) && g[3] == 0.0, "{g:?}");
        assert_eq!(many.plain().seen(), Seen { seen: 0.0, by: Harm::Grain, lost: 0.0, worst: 0.0, bright: 0.0, known: true });
    }

    #[test]
    fn black_is_not_known_and_a_third_side_counts() {
        let of = |v: u8| View::of(&[Picture { width: 384, rgb: vec![v; 384 * 384 * 3] }], 1920);
        let (black, grey) = (of(0), of(100));
        assert!(!Numbers::of(&[&black, &black], &[&black, &black], &[1.0]).seen().known);
        assert!(Numbers::of(&[&grey, &grey, &grey], &[&grey, &grey, &grey], &[1.0]).seen().known);
        // a lit thing before black: the first place is the noisiest one
        let of = |v: [u8; 4]| View::of(&v.map(|v| Picture { width: 384, rgb: vec![v; 384 * 384 * 3] }), 1920);
        let known = |v: &View| Numbers::of(&[v, v], &[v, v], &[1.0; 4]).seen().known;
        assert!(known(&of([90, 0, 0, 0])) && !known(&of([0, 0, 0, 90])) && known(&of([0, 90, 90, 0])));
        let mut dice = Dice(4);
        let mut side = |amp: f64| view(&[dice.noise(2.5).iter().map(|v| amp * v).collect()]);
        let v = [side(1.0), side(1.0), side(3.0), side(1.0), side(1.0), side(1.0)];
        let two = Numbers::of(&[&v[0], &v[1]], &[&v[3], &v[4]], &[1.0]).seen().seen;
        let three = Numbers::of(&[&v[0], &v[1], &v[2]], &[&v[3], &v[4], &v[5]], &[1.0]).seen().seen;
        assert!(three > two + 0.3, "{two} {three}");
    }

    #[test]
    fn sizes_fit() {
        assert_eq!(Sizes::of(1920), Sizes { unit: 32, judged: 192, border: 96 });
        for w in [320, 960, 1280, 1920, 2560, 3840] {
            assert_eq!(Sizes::of(w).piece() % 32, 0);
        }
    }
}

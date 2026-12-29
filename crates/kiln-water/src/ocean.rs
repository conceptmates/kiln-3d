//! The open sea: a wind-sea spectrum in four bands of wavelengths, each an inverse FFT on a tile of its own size and
//! angle, so their repeats never line up. Any time is computed directly; nothing is remembered between frames.
//!
//! Sources: Hasselmann et al. 1973 (JONSWAP), Bouws et al. 1985 (TMA, finite depth), Donelan, Hamilton and Hui 1985
//! with Banner 1990 (directional spread), Tessendorf 2001 (FFT and horizontal displacement).

use crate::fft::{inverse, C};
use rayon::prelude::*;

/// Gravity, m/s^2.
pub const G: f32 = 9.81;
/// Surface tension over density of sea water, m^3/s^2.
const TENSION: f32 = 7.2e-5;
/// Texels along a tile.
pub const N: usize = 256;
/// Tile sizes in metres and their angles in degrees.
pub const TILES: [(f32, f32); 4] = [(433.0, 0.0), (61.3, 31.0), (9.17, -47.0), (1.73, 17.0)];

/// Wind and basin of a sea.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wind {
    /// Wind speed 10 m up, m/s.
    pub speed: f32,
    /// Where the waves go, radians from +x towards +y.
    pub dir: f32,
    /// Length of water the wind has blown over, metres.
    pub fetch: f32,
    /// Water depth, metres.
    pub depth: f32,
    /// Sharpness of the crests: how much of the horizontal motion is kept (1 = as in deep water).
    pub chop: f32,
    pub seed: u32,
}

impl Default for Wind {
    fn default() -> Self {
        Wind {
            speed: 8.0,
            dir: 0.0,
            fetch: 100_000.0,
            depth: 100.0,
            chop: 1.0,
            seed: 0,
        }
    }
}

impl Wind {
    /// Angular frequency of the highest waves; no lower than in a sea that has stopped growing.
    fn peak(&self) -> f32 {
        let u = self.speed.max(0.1);
        (22.0 * (G * G / (u * self.fetch.max(1.0))).cbrt()).max(0.88 * G / u)
    }

    /// Variance of the surface in deep water, m^2: the measured growth with fetch (JONSWAP), up to the full sea
    /// (Pierson and Moskowitz 1964: height 0.21 u^2/g). JONSWAP's own fit for the spectrum's level is 40 % higher
    /// in height than the growth it was measured with, so the level is taken from the growth.
    fn variance(&self) -> f32 {
        let u = self.speed.max(0.1);
        let grown = 1.6e-7 * G * self.fetch.max(1.0) / (u * u);
        grown.min((0.21f32 / 4.0).powi(2)) * u.powi(4) / (G * G)
    }

    /// Energy per angular frequency, m^2 s (JONSWAP with the depth factor of TMA).
    pub fn energy(&self, w: f32) -> f32 {
        if w <= 1e-4 {
            return 0.0;
        }
        let wp = self.peak();
        // the integral of the shape below is 0.305 / wp^4
        let level = self.variance() * wp.powi(4) / 0.305;
        let sigma = if w <= wp { 0.07 } else { 0.09 };
        let r = (-((w - wp) / (sigma * wp)).powi(2) * 0.5).exp();
        let wh = w * (self.depth / G).sqrt();
        let tma = match wh {
            x if x <= 1.0 => 0.5 * x * x,
            x if x < 2.0 => 1.0 - 0.5 * (2.0 - x).powi(2),
            _ => 1.0,
        };
        level / w.powi(5) * (-1.25 * (wp / w).powi(4)).exp() * 3.3f32.powf(r) * tma
    }

    /// Share of the energy at `w` that travels `a` radians off the wind; its integral over the circle is 1.
    pub fn spread(&self, w: f32, a: f32) -> f32 {
        let r = w / self.peak();
        let b = match r {
            r if r < 0.95 => 2.61 * r.max(0.56).powf(1.3),
            r if r < 1.6 => 2.28 * r.powf(-1.3),
            _ => 10f32.powf(-0.4 + 0.8393 * (-0.567 * (r * r).ln()).exp()),
        };
        let a = (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        b / (2.0 * (b * std::f32::consts::PI).tanh()) / (b * a).cosh().powi(2)
    }

    /// Angular frequency of waves with wave number `k` in this depth. Under 2 cm surface tension drives them.
    ///
    /// ```
    /// let w = kiln_water::ocean::Wind::default();
    /// let speed = |len: f32| { let k = std::f32::consts::TAU / len; w.omega(k) / k };
    /// assert!((speed(0.017) - 0.23).abs() < 0.01); // the slowest waves of water
    /// ```
    pub fn omega(&self, k: f32) -> f32 {
        ((G * k + TENSION * k * k * k) * (k * self.depth).min(20.0).tanh()).sqrt()
    }

    /// Energy per area of the wave number plane, m^4.
    pub fn energy_k(&self, kx: f32, ky: f32) -> f32 {
        let k = kx.hypot(ky);
        if k < 1e-6 {
            return 0.0;
        }
        let kd = (k * self.depth).min(20.0);
        let w = (G * k * kd.tanh()).sqrt();
        let slope = G * (kd.tanh() + kd / kd.cosh().powi(2)) / (2.0 * w);
        self.energy(w) * self.spread(w, ky.atan2(kx) - self.dir) * slope / k
    }

    /// Significant wave height (4 x the standard deviation of the surface), from the spectrum.
    pub fn height(&self) -> f32 {
        let n = 4000;
        let top = self.peak() * 12.0;
        let dw = top / n as f32;
        4.0 * (0..n)
            .map(|i| self.energy((i as f32 + 0.5) * dw) * dw)
            .sum::<f32>()
            .sqrt()
    }
}

/// Two normal random numbers for a wave number.
fn gauss(seed: u32, band: u32, x: i32, y: i32) -> C {
    let mut h = seed.wrapping_mul(0x9E37_79B9) ^ band.wrapping_mul(0x85EB_CA6B);
    let mut next = |v: u32| {
        h = (h ^ v).wrapping_mul(0xCC9E_2D51);
        h = (h ^ (h >> 15)).wrapping_mul(0x1B87_3593);
        h ^= h >> 13;
        (h as f32 + 0.5) / 4_294_967_296.0
    };
    let (a, b) = (next(x as u32), next(y as u32 ^ 0x5BD1_E995));
    let (a, b) = (next((a * 1e9) as u32).max(1e-9), next((b * 1e9) as u32));
    let r = (-2.0 * a.ln()).sqrt();
    let t = std::f32::consts::TAU * b;
    C(r * t.cos(), r * t.sin())
}

struct Band {
    tile: f32,
    turn: [f32; 2],
    /// Amplitude at time 0, and the frequency.
    h0: Vec<C>,
    omega: Vec<f32>,
}

/// Values at one texel: displacement x, y, z; slope of z along x and y; change of the x and y displacement
/// (dx/dx, dy/dy, dx/dy). In world axes.
pub type Texel = [f32; 8];

/// One band at one time: the texels and their averages over 2 x 2, 4 x 4 ... texels.
pub struct Tile {
    pub tile: f32,
    pub turn: [f32; 2],
    pub mips: Vec<Vec<Texel>>,
    /// Variance of the slope that is lost at each level.
    pub lost: Vec<f32>,
}

/// A sea, ready for any time.
pub struct Ocean {
    pub wind: Wind,
    bands: Vec<Band>,
}

/// Signed wave number of index `i`.
fn wave(i: usize) -> i32 {
    if i < N / 2 {
        i as i32
    } else {
        i as i32 - N as i32
    }
}

impl Ocean {
    /// ```
    /// let sea = kiln_water::ocean::Ocean::new(Default::default());
    /// let a = sea.at(3.0);
    /// assert_eq!(a.len(), 4);
    /// assert_eq!(a[0].mips[0], sea.at(3.0)[0].mips[0]); // the same time is the same sea
    /// ```
    pub fn new(wind: Wind) -> Ocean {
        let tau = std::f32::consts::TAU;
        // a band ends where the next tile holds 5 waves, and the last at its own texels
        let cut = |b: usize| TILES.get(b + 1).map_or(f32::MAX, |t| 5.0 * tau / t.0);
        let bands = (0..TILES.len())
            .map(|b| {
                let (tile, deg) = TILES[b];
                let turn = [deg.to_radians().cos(), deg.to_radians().sin()];
                let dk = tau / tile;
                let lo = if b == 0 { 0.0 } else { cut(b - 1) };
                let hi = cut(b).min(dk * (N as f32 * 0.5 - 1.0));
                let mut h0 = vec![C::default(); N * N];
                let mut omega = vec![0.0; N * N];
                for y in 0..N {
                    for x in 0..N {
                        let (i, j) = (wave(x), wave(y));
                        let (kx, ky) = (i as f32 * dk, j as f32 * dk);
                        let k = kx.hypot(ky);
                        if k <= lo || k > hi {
                            continue;
                        }
                        // the tile's axes are turned; the waves are not
                        let (wx, wy) = (turn[0] * kx - turn[1] * ky, turn[1] * kx + turn[0] * ky);
                        let a = 0.5 * (wind.energy_k(wx, wy) * dk * dk).sqrt();
                        let g = gauss(wind.seed, b as u32, i, j);
                        h0[y * N + x] = C(a * g.0, a * g.1);
                        omega[y * N + x] = wind.omega(k);
                    }
                }
                Band {
                    tile,
                    turn,
                    h0,
                    omega,
                }
            })
            .collect();
        Ocean { wind, bands }
    }

    /// The three bands at `t` seconds.
    pub fn at(&self, t: f64) -> Vec<Tile> {
        self.bands
            .par_iter()
            .map(|b| b.at(t, self.wind.chop))
            .collect()
    }
}

impl Band {
    fn at(&self, t: f64, chop: f32) -> Tile {
        let dk = std::f32::consts::TAU / self.tile;
        // four complex grids hold the eight real ones
        let mut f: Vec<Vec<C>> = vec![vec![C::default(); N * N]; 4];
        for y in 0..N {
            for x in 0..N {
                let at = y * N + x;
                let back = ((N - y) % N) * N + (N - x) % N;
                let (a, b) = (self.h0[at], self.h0[back]);
                if a == C::default() && b == C::default() {
                    continue;
                }
                let w = self.omega[at].max(self.omega[back]);
                let p = (f64::from(w) * t).rem_euclid(std::f64::consts::TAU);
                let (s, c) = (p.sin() as f32, p.cos() as f32);
                let h = a.mul(C(c, -s)).add(C(b.0, -b.1).mul(C(c, s)));
                let (lx, ly) = (wave(x) as f32 * dk, wave(y) as f32 * dk);
                let k = lx.hypot(ly);
                let (kx, ky) = (
                    self.turn[0] * lx - self.turn[1] * ly,
                    self.turn[1] * lx + self.turn[0] * ly,
                );
                let ih = C(-h.1, h.0);
                let sc = |v: C, s: f32| C(v.0 * s, v.1 * s);
                // displacement towards the crests: i k/|k| h; its change: -k k/|k| h
                let real = [
                    sc(ih, chop * kx / k),
                    sc(ih, chop * ky / k),
                    h,
                    sc(ih, kx),
                    sc(ih, ky),
                    sc(h, -chop * kx * kx / k),
                    sc(h, -chop * ky * ky / k),
                    sc(h, -chop * kx * ky / k),
                ];
                for (g, r) in f.iter_mut().zip(real.as_chunks::<2>().0) {
                    g[at] = C(r[0].0 - r[1].1, r[0].1 + r[1].0);
                }
            }
        }
        f.par_iter_mut().for_each(|g| inverse(g, N));
        let mut mips = vec![(0..N * N)
            .map(|i| {
                [
                    f[0][i].0, f[0][i].1, f[1][i].0, f[1][i].1, f[2][i].0, f[2][i].1, f[3][i].0,
                    f[3][i].1,
                ]
            })
            .collect::<Vec<Texel>>()];
        let mut n = N;
        while n > 1 {
            let up = &mips[mips.len() - 1];
            let m = n / 2;
            let next = (0..m * m)
                .map(|i| {
                    let (x, y) = (i % m * 2, i / m * 2);
                    let q = [
                        up[y * n + x],
                        up[y * n + x + 1],
                        up[(y + 1) * n + x],
                        up[(y + 1) * n + x + 1],
                    ];
                    std::array::from_fn(|c| 0.25 * (q[0][c] + q[1][c] + q[2][c] + q[3][c]))
                })
                .collect();
            mips.push(next);
            n = m;
        }
        let var = |m: &Vec<Texel>| {
            m.iter().map(|t| t[3] * t[3] + t[4] * t[4]).sum::<f32>() / m.len() as f32
        };
        let all = var(&mips[0]);
        let lost = mips.iter().map(|m| (all - var(m)).max(0.0)).collect();
        Tile {
            tile: self.tile,
            turn: self.turn,
            mips,
            lost,
        }
    }
}

impl Tile {
    /// The band at a place, averaged over `foot` metres, and the slope variance that average hides.
    pub fn sample(&self, x: f32, y: f32, foot: f32) -> (Texel, f32) {
        let top = (self.mips.len() - 1) as f32;
        let l = (foot * N as f32 / self.tile).max(1.0).log2().min(top);
        let (a, f) = (l as usize, l.fract());
        // into the tile's own axes
        let u = (self.turn[0] * x + self.turn[1] * y) / self.tile;
        let v = (self.turn[0] * y - self.turn[1] * x) / self.tile;
        let mut out = self.bilinear(a, u, v);
        let mut lost = self.lost[a];
        if f > 1e-3 && a + 1 < self.mips.len() {
            let b = self.bilinear(a + 1, u, v);
            for (o, b) in out.iter_mut().zip(b) {
                *o += f * (b - *o);
            }
            lost += f * (self.lost[a + 1] - lost);
        }
        (out, lost)
    }

    fn bilinear(&self, level: usize, u: f32, v: f32) -> Texel {
        let m = &self.mips[level];
        let n = N >> level;
        // texel i of level l covers the texels of level 0 from i 2^l, whose middle is half a step (l > 0) further
        let off = 0.5 * (1.0 - 1.0 / (1 << level) as f32);
        let at = |c: f32| {
            let p = (c - c.floor()) * n as f32 - off;
            let i = p.floor();
            let k = (i as i32).rem_euclid(n as i32) as usize;
            (k, (k + 1) % n, p - i)
        };
        let ((x0, x1, fx), (y0, y1, fy)) = (at(u), at(v));
        let (a, b, c, d) = (
            &m[y0 * n + x0],
            &m[y0 * n + x1],
            &m[y1 * n + x0],
            &m[y1 * n + x1],
        );
        std::array::from_fn(|i| {
            let t = a[i] + fx * (b[i] - a[i]);
            t + fy * (c[i] + fx * (d[i] - c[i]) - t)
        })
    }
}

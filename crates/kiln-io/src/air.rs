// SPDX-FileCopyrightText: 2022 Fernando García Liñán
// SPDX-FileCopyrightText: 2011-2025 Blender Authors
//
// SPDX-License-Identifier: MIT
//
// A port of Blender's `intern/sky/source/sky_multiple_scattering.cpp`, itself a version of the ShaderToy by Fernando García
// Liñán (https://fgarlin.com/posts/2024-12-06-spectral_sky/). Changed for Kiln: f64, the ground under the horizon, the sun's
// light at any height, the loss per kilometre as a colour.
//! The clear air of the Earth, worked out at four wavelengths as Blender's Sky Texture does it.

use crate::clouds::each;
use kiln_ir::Sky;

pub(crate) type S4 = [f64; 4];

const GROUND: f64 = 0.3;
const EARTH: f64 = 6371.0;
const THICK: f64 = 100.0;
const TOP: f64 = EARTH + THICK;
const STEPS: usize = 64;
const LUT: [usize; 2] = [256, 64];
/// What the sun sends at 630, 560, 490 and 430 nm.
pub(crate) const SUN: S4 = [1.679, 1.828, 1.986, 1.307];
const MOLECULES: S4 = [6.605e-3, 1.067e-2, 1.842e-2, 3.156e-2];
const OZONE: S4 = [3.472e-25, 3.914e-25, 1.349e-25, 11.03e-27];
const DOBSON: f64 = 334.5;
const DUST_TAKES: S4 = [2.8722e-24, 4.6168e-24, 7.9706e-24, 1.3578e-23];
const DUST_SCATTERS: S4 = [1.5908e-22, 1.7711e-22, 2.0942e-22, 2.4033e-22];
const DUST: f64 = 1.3681e20;
const DUST_FAR: f64 = 2e6;
const DUST_HEIGHT: f64 = 0.73;
const G: f64 = 0.8;
/// How wide the sun is seen, degrees.
const DISC: f64 = 0.53;
const XYZ: [[f64; 3]; 4] = [
    [53.386917738564668023, 22.981337506691024754, 0.0],
    [43.904844466369358263, 71.347795700053393866, 0.102506867965741307],
    [1.6137278251608962005, 18.422960591455485011, 31.742921188390805758],
    [20.762668673810577145, 2.3614213523314368527, 110.48009643252140334],
];

fn four(f: impl Fn(usize) -> f64) -> S4 {
    std::array::from_fn(f)
}

/// The colour, linear Rec. 709, of light at the four wavelengths.
pub(crate) fn rgb(l: S4) -> [f64; 3] {
    let c: [f64; 3] = std::array::from_fn(|k| (0..4).map(|i| XYZ[i][k] * l[i]).sum());
    // CIE XYZ to linear Rec. 709
    [
        3.2404542 * c[0] - 1.5371385 * c[1] - 0.4985314 * c[2],
        -0.9692660 * c[0] + 1.8760108 * c[1] + 0.0415560 * c[2],
        0.0556434 * c[0] - 0.2040259 * c[1] + 1.0572252 * c[2],
    ]
}

/// Far from a point `r` km from the middle of the Earth, along a ray that rises by `mu`, to a ball round that middle.
fn ball(r: f64, mu: f64, radius: f64) -> Option<f64> {
    let (b, c) = (r * mu, r * r - radius * radius);
    let d = b * b - c;
    if (c > 0.0 && b > 0.0) || d < 0.0 {
        return None;
    }
    Some(if c <= 0.0 { -b + d.sqrt() } else { -b - d.sqrt() })
}

/// Scattering at a height, by dust and by molecules, and everything that dims. `sky`: how much there is of each against the
/// real Earth.
fn matter(sky: &Sky, h: f64) -> (S4, S4, S4) {
    let dust = f64::from(sky.dust) * DUST * ((-h / DUST_HEIGHT).exp() + DUST_FAR / DUST);
    let log = h.max(1e-4).ln();
    let ozone = f64::from(sky.ozone) * DOBSON * 3.78547397e20 * (-(log - 3.22261).powi(2) * 5.55555555 - log).exp();
    let thin = f64::from(sky.air) * (-0.07771971 * h.powf(1.16364243)).exp();
    let (d, m) = (four(|i| DUST_SCATTERS[i] * dust), four(|i| MOLECULES[i] * thin));
    (d, m, four(|i| d[i] + m[i] + DUST_TAKES[i] * dust + OZONE[i] * ozone))
}

/// What passes from outside, along a ray whose height has the sine `mu`, to `h` km above the ground.
fn through(sky: &Sky, mu: f64, h: f64) -> S4 {
    let r = EARTH + h;
    let step = ball(r, mu, TOP).unwrap_or(0.0) / STEPS as f64;
    let mut sum = [0.0; 4];
    for i in 0..STEPS {
        let t = (i as f64 + 0.5) * step;
        let all = matter(sky, ((r * r + t * t + 2.0 * r * mu * t).sqrt() - EARTH).max(0.0)).2;
        sum = four(|k| sum[k] + all[k] * step);
    }
    sum.map(|x| (-x).exp())
}

/// The air over a place.
pub(crate) struct Air {
    sky: Sky,
    /// What is left of light from outside: by the sun's height and the height above the ground.
    left: Vec<S4>,
}

impl Air {
    pub fn new(sky: Sky) -> Air {
        let at = |i: usize, n: usize| i as f64 / (n - 1) as f64;
        let left = each(LUT[0] * LUT[1], LUT[0], |k| through(&sky, 2.0 * at(k % LUT[0], LUT[0]) - 1.0, THICK * at(k / LUT[0], LUT[1])));
        Air { sky, left }
    }

    /// The sun, whose height has the sine `mu`, seen from `h` km above the ground: its light on a face turned to it. The disc in
    /// slices: the horizon hides what is under it, and the low ones are redder.
    pub fn sun(&self, h: f64, mu: f64) -> S4 {
        let (mid, r) = (mu.clamp(-1.0, 1.0).asin(), EARTH + h);
        let (mut sum, mut all) = ([0.0; 4], 0.0);
        for i in 0..9 {
            let x = (f64::from(i) - 4.0) / 4.5;
            let (w, mu) = ((1.0 - x * x).sqrt(), (mid + 0.5 * DISC.to_radians() * x).sin());
            all += w;
            if ball(r, mu, EARTH).is_none() {
                let t = through(&self.sky, mu, h);
                sum = four(|k| sum[k] + w * SUN[k] * t[k]);
            }
        }
        sum.map(|x| x / all)
    }

    /// Light lost per kilometre at the height `h` km, for a colour.
    pub fn loss(&self, h: f64) -> [f64; 3] {
        let all = matter(&self.sky, h).2;
        let (before, after) = (rgb(SUN), rgb(four(|k| SUN[k] * (-all[k]).exp())));
        std::array::from_fn(|c| (before[c] / after[c]).ln())
    }

    fn look(&self, mu: f64, high: f64) -> S4 {
        let x = (LUT[0] - 1) as f64 * (0.5 * mu + 0.5).clamp(0.0, 1.0);
        let y = (LUT[1] - 1) as f64 * high.clamp(0.0, 1.0);
        let (x1, y1) = (x as usize, y as usize);
        let (x2, y2) = ((x1 + 1).min(LUT[0] - 1), (y1 + 1).min(LUT[1] - 1));
        let (fx, fy) = (x - x1 as f64, y - y1 as f64);
        let c = |x: usize, y: usize| &self.left[y * LUT[0] + x];
        four(|k| (c(x1, y1)[k] * (1.0 - fx) + c(x2, y1)[k] * fx) * (1.0 - fy) + (c(x1, y2)[k] * (1.0 - fx) + c(x2, y2)[k] * fx) * fy)
    }
    /// Light that was scattered more than once.
    fn more(&self, mu: f64, high: f64, r: f64) -> S4 {
        let omega = std::f64::consts::TAU * (1.0 - (1.0 - (EARTH / r).powi(2)).max(0.0).sqrt());
        let (ground, a, b) = (self.look(mu, 0.0), self.look(1.0, 0.0), self.look(1.0, high));
        let fit = 0.02 / (1.0 + 5.0 * (-17.92 * mu).exp());
        let far = [0.217, 0.347, 0.594, 1.0];
        let iso = 0.25 * std::f64::consts::FRAC_1_PI;
        four(|k| fit * far[k] + iso * omega * GROUND * std::f64::consts::FRAC_1_PI * ground[k] * a[k] / b[k] * mu)
    }
    /// The light that comes from the height `up` and `side` beside the sun (radians), for the sun at the height `sun`.
    /// `ground`: the light on flat ground, which a ray that ends there brings back.
    pub fn sky(&self, sun: f64, up: f64, side: f64, ground: S4) -> S4 {
        let r0 = EARTH + 0.1;
        let mu = up.sin();
        let near = mu * sun.sin() + up.cos() * sun.cos() * side.cos();
        let rayleigh = 3.0 / 16.0 * std::f64::consts::FRAC_1_PI * (1.0 + near * near);
        let den = 1.0 + G * G - 2.0 * G * near;
        let mie = 0.25 * std::f64::consts::FRAC_1_PI * (1.0 - G * G) / (den * den.sqrt());
        let down = ball(r0, mu, EARTH);
        let far = down.or_else(|| ball(r0, mu, TOP)).unwrap_or(0.0);
        let dt = far / STEPS as f64;
        let (mut out, mut left) = ([0.0; 4], [1.0; 4]);
        for i in 0..STEPS {
            let t = (i as f64 + 0.5) * dt;
            let r = (r0 * r0 + t * t + 2.0 * r0 * mu * t).sqrt();
            let h = (r - EARTH).max(0.0);
            let sun_mu = (r0 * sun.sin() + t * near) / r;
            let (dust, thin, all) = matter(&self.sky, h);
            let (lit, more) = (self.look(sun_mu, h / THICK), self.more(sun_mu, h / THICK, r));
            for k in 0..4 {
                let s = SUN[k] * (thin[k] * (rayleigh * lit[k] + more[k]) + dust[k] * (mie * lit[k] + more[k]));
                let pass = (-dt * all[k]).exp();
                out[k] += left[k] * s * (1.0 - pass) / all[k].max(1e-7);
                left[k] *= pass;
            }
        }
        if down.is_some() { four(|k| out[k] + left[k] * ground[k] * GROUND * std::f64::consts::FRAC_1_PI) } else { out }
    }

    /// The light of the sky on flat ground, the sun at the height `sun`; `n * n` rays.
    pub fn flat(&self, sun: f64, n: usize) -> S4 {
        use std::f64::consts::{FRAC_PI_2, PI};
        let up = |j: f64| (j / n as f64).powi(2) * FRAC_PI_2;
        let rays = each(n * n, n, |k| {
            let j = (k / n) as f64;
            // the ring between two heights, seen from flat ground
            let w = (up(j + 1.0).sin().powi(2) - up(j).sin().powi(2)) * PI / n as f64;
            self.sky(sun, up(j + 0.5), ((k % n) as f64 + 0.5) / n as f64 * PI, [0.0; 4]).map(|x| x * w)
        });
        rays.iter().fold([0.0; 4], |a, x| four(|k| a[k] + x[k]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against the pixels of Blender 5.3.1's Sky Texture (multiple scattering, disc off), summed over flat ground.
    #[test]
    fn as_bright_as_in_blender() {
        let air = Air::new(Sky::default());
        for (height, want) in [(51.0f64, [8.1218, 14.0488, 24.8213]), (3.0, [2.6022, 3.4204, 4.8074]), (-5.0, [0.0149, 0.0455, 0.1813])] {
            let flat = rgb(air.flat(height.to_radians(), 96));
            for k in 0..3 {
                assert!((flat[k] / want[k] - 1.0).abs() < 0.012, "{height}: {flat:?}, not {want:?}");
            }
        }
    }
}

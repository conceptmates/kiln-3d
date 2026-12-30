//! The colour of skin from what is in it: pigment in the upper skin, blood with more or less oxygen below. Two layers
//! after Kubelka and Munk over 31 wavelengths, seen in daylight.
//!
//! This and the table of the regions are ported from "nobody" (github.com/EddizEge/nobody, MIT, copyright 2026 Ediz Ege
//! Mercan). Absorption of blood: Scott Prahl; of melanin and bare skin: Steven Jacques (omlc.org).
use crate::geo::{mix, smooth, V};

const HBO2: [f32; 31] = [
    266232.0, 466840.0, 480360.0, 246072.0, 102580.0, 62816.0, 44480.0, 33209.2, 26629.2, 23684.4, 20932.8, 20035.2, 24202.4, 39956.8, 53236.0, 43016.0, 32613.2, 44496.0, 50104.0, 14400.8, 3200.0, 1506.0, 942.0, 610.0, 442.0, 368.0, 319.6, 294.0, 277.6, 276.0, 290.0,
];
const HB: [f32; 31] = [
    223296.0, 303956.0, 407560.0, 528600.0, 413280.0, 103292.0, 23388.8, 16156.4, 14550.0, 16684.0, 20862.0, 25773.6, 31589.6, 39036.4, 46592.0, 53412.0, 53788.0, 45072.0, 37020.0, 28324.4, 14677.2, 9443.6, 6509.6, 5148.8, 4345.2, 3750.12, 3226.56, 2795.12, 2407.92, 2051.96, 1794.28,
];
const X: [f32; 31] = [
    0.01431, 0.04351, 0.13438, 0.2839, 0.34828, 0.3362, 0.2908, 0.19536, 0.09564, 0.03201, 0.0049, 0.0093, 0.06327, 0.1655, 0.2904, 0.43345, 0.5945, 0.7621, 0.9163, 1.0263, 1.0622, 1.0026, 0.85445, 0.6424, 0.4479, 0.2835, 0.1649, 0.0874, 0.04677, 0.0227, 0.01136,
];
const Y: [f32; 31] = [
    0.000396, 0.00121, 0.004, 0.0116, 0.023, 0.038, 0.06, 0.09098, 0.13902, 0.20802, 0.323, 0.503, 0.71, 0.862, 0.954, 0.99495, 0.995, 0.952, 0.87, 0.757, 0.631, 0.503, 0.381, 0.265, 0.175, 0.107, 0.061, 0.032, 0.017, 0.00821, 0.0041,
];
const Z: [f32; 31] = [
    0.06785, 0.2074, 0.6456, 1.3856, 1.74706, 1.77211, 1.6692, 1.28764, 0.81295, 0.46518, 0.272, 0.1582, 0.07825, 0.04216, 0.0203, 0.00875, 0.0039, 0.0021, 0.00165, 0.0011, 0.0008, 0.00034, 0.00019, 0.00005, 0.00002, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
];
const D65: [f32; 31] = [
    82.7549, 91.486, 93.4318, 86.6823, 104.865, 117.008, 117.812, 114.861, 115.923, 108.811, 109.354, 107.802, 104.79, 107.689, 104.405, 104.046, 100.0, 96.3342, 95.788, 88.6856, 90.0062, 89.5991, 87.6987, 83.2886, 83.6992, 80.0268, 80.2146, 82.2778, 78.2842, 69.7213, 71.6091,
];

/// Light of a spectrum as red, green and blue; white is not yet 1.
fn rgb(s: impl Fn(usize) -> f32) -> V {
    let (mut c, mut k) = ([0.0f32; 3], 0.0);
    for i in 0..31 {
        let v = s(i) * D65[i];
        c = [c[0] + v * X[i], c[1] + v * Y[i], c[2] + v * Z[i]];
        k += D65[i] * Y[i];
    }
    let [x, y, z] = c.map(|v| v / k);
    [3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z, -0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z, 0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z]
}

/// Skin with this share of pigment and of blood, and this much of the blood's oxygen.
fn skin(mel: f32, blood: f32, oxygen: f32) -> V {
    rgb(|i| {
        let l = 400.0 + 10.0 * i as f32;
        let (pigment, bare, s) = (6.6e10 * l.powf(-3.33), 7.84e7 * l.powf(-3.255), 0.5 * 4.6 * (l / 500.0).powf(-1.421));
        let up = 1.6 * (mel * pigment + (1.0 - mel) * bare);
        let low = 1.6 * (blood * 5.356e-4 * (oxygen * HBO2[i] + (1.0 - oxygen) * HB[i]) + (1.0 - blood) * bare);
        let f = 1.0 + low / s;
        let below = f - (f * f - 1.0).sqrt();
        let a = 1.0 + up / s;
        let q = (a * a - 1.0).sqrt();
        let x = q * s * 0.06;
        let p = a * x.sinh() + q * x.cosh();
        let (r, t) = (x.sinh() / p, q / p);
        let r = r + t * t * below / (1.0 - r * below);
        // what the surface throws back inside
        0.47 * r / (1.0 - 0.53 * r)
    })
}

const N: [usize; 3] = [72, 48, 4];
const MEL: [f32; 2] = [0.002, 0.60];
const BLOOD: [f32; 2] = [0.001, 0.30];
const OXYGEN: [f32; 2] = [0.3, 0.95];

/// The colours of all skins, to be looked up.
pub struct Tones(Vec<V>);

impl Tones {
    pub fn new() -> Tones {
        let white = rgb(|_| 1.0);
        let at = |a: [f32; 2], i: usize, n: usize| a[0] * (a[1] / a[0]).powf(i as f32 / (n - 1) as f32);
        let mut t = Vec::with_capacity(N[0] * N[1] * N[2]);
        for o in 0..N[2] {
            for b in 0..N[1] {
                for m in 0..N[0] {
                    let mel = at(MEL, m, N[0]);
                    let c = skin(mel, at(BLOOD, b, N[1]), OXYGEN[0] + (OXYGEN[1] - OXYGEN[0]) * o as f32 / (N[2] - 1) as f32);
                    let c: V = std::array::from_fn(|k| (c[k] / white[k]).max(0.0));
                    // dark skins are greyer than two clean layers make them: most of their light comes back before it has gone deep
                    t.push(mix(c, [0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]; 3], 0.32 * smooth(0.01, 0.16, mel)));
                }
            }
        }
        Tones(t)
    }

    /// `mel` and `blood` as natural logarithms of their shares.
    pub fn at(&self, mel: f32, blood: f32, oxygen: f32) -> V {
        let place = |v: f32, a: f32, b: f32, n: usize| {
            let x = ((v - a) / (b - a)).clamp(0.0, 1.0) * (n - 1) as f32;
            let i = (x as usize).min(n - 2);
            (i, x - i as f32)
        };
        let (m, a) = place(mel, MEL[0].ln(), MEL[1].ln(), N[0]);
        let (b, c) = place(blood, BLOOD[0].ln(), BLOOD[1].ln(), N[1]);
        let (o, d) = place(oxygen, OXYGEN[0], OXYGEN[1], N[2]);
        let mut r = [0.0; 3];
        for i in 0..8 {
            let (x, y, z) = (i & 1, i >> 1 & 1, i >> 2);
            let w = (if x == 1 { a } else { 1.0 - a }) * (if y == 1 { c } else { 1.0 - c }) * (if z == 1 { d } else { 1.0 - d });
            let v = self.0[((o + z) * N[1] + b + y) * N[0] + m + x];
            r = std::array::from_fn(|k| r[k] + w * v[k]);
        }
        r
    }
}

impl Default for Tones {
    fn default() -> Self {
        Self::new()
    }
}

/// Skins by name: share of pigment and of blood at the cheek.
pub const TONES: [(&str, [f32; 2]); 8] = [
    ("porcelain", [0.003, 0.015]),
    ("fair", [0.006, 0.020]),
    ("light", [0.013, 0.023]),
    ("olive", [0.028, 0.017]),
    ("tan", [0.042, 0.020]),
    ("brown", [0.075, 0.022]),
    ("dark", [0.14, 0.024]),
    ("deep", [0.25, 0.024]),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn lab(c: V) -> V {
        let f = |t: f32| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
        let [r, g, b] = c;
        let x = f((0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47);
        let y = f(0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b);
        let z = f((0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b) / 1.088_83);
        [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
    }

    #[test]
    fn named_skins_have_colours_that_skins_have() {
        let t = Tones::new();
        let mut last = 100.0;
        for (name, [mel, blood]) in TONES {
            let c = t.at(mel.ln(), blood.ln(), 0.75);
            let [l, a, b] = lab(c);
            println!("{name}: {:.3?} L {l:.1} a {a:.1} b {b:.1}, hue {:.0}", c, b.atan2(a).to_degrees());
            assert!(l < last, "{name} is no darker than the one before: {l}");
            assert!((4.0..19.0).contains(&a) && (5.0..27.0).contains(&b), "{name}: {a} {b}");
            last = l;
        }
        assert!(last < 35.0, "the darkest is still L {last}");
    }

    #[test]
    fn more_blood_is_redder_and_more_pigment_darker() {
        let t = Tones::new();
        let a = lab(t.at(0.02f32.ln(), 0.02f32.ln(), 0.75));
        let red = lab(t.at(0.02f32.ln(), 0.06f32.ln(), 0.75));
        let brown = lab(t.at(0.06f32.ln(), 0.02f32.ln(), 0.75));
        assert!(red[1] > a[1] + 3.0, "{red:?} after {a:?}");
        assert!(brown[0] < a[0] - 6.0, "{brown:?} after {a:?}");
        // the table says what the formula says
        let (c, d) = (t.at(0.033f32.ln(), 0.027f32.ln(), 0.71), skin(0.033, 0.027, 0.71));
        assert!((0..3).all(|k| (c[k] - d[k]).abs() < 0.01), "{c:?} {d:?}");
    }
}

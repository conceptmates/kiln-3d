//! The lines a face gets: a relief on the flat face ([`crate::zones::plane`]), in metres. Where they run, how wide and how
//! deep they are at 58 years, and what is left of them at other ages follows "nobody" (see [`crate::tone`]); every seed
//! bends, breaks and leaves out its own.
use crate::geo::{normal, rnd, smooth};
use crate::zones::line;

/// From where, to where, and how fine: millimetres.
const FROM: [f32; 2] = [-86.0, -190.0];
const TO: [f32; 2] = [86.0, 116.0];
const STEP: f32 = 0.12;

pub struct Creases {
    w: usize,
    h: usize,
    /// Metres; lines are below 0, the folds beside them above.
    v: Vec<f32>,
}

/// How deep lines are at an age, against 58 years.
fn deep(age: f32) -> f32 {
    line(age, &[(8.0, 0.0), (18.0, 0.03), (25.0, 0.07), (40.0, 0.30), (58.0, 1.0), (75.0, 1.6), (90.0, 1.9)])
}

struct Pen<'a> {
    c: &'a mut Creases,
    seed: u32,
    n: u32,
}

impl Pen<'_> {
    fn rnd(&mut self) -> f32 {
        self.n += 1;
        rnd(self.n, self.seed, 401)
    }
    fn normal(&mut self) -> f32 {
        self.n += 1;
        normal(self.n, self.seed, 402).clamp(-2.0, 2.0)
    }

    /// A line through points, `wide` and `depth` in millimetres; thinner and flatter to its ends.
    fn draw(&mut self, p: &[[f32; 2]], wide: f32, depth: f32) {
        if depth < 0.004 {
            return;
        }
        // soft through the points
        let n = (p.len() - 1) * 12;
        let at = |t: f32| -> [f32; 2] {
            let x = t * (p.len() - 1) as f32;
            let i = (x as usize).min(p.len() - 2);
            let u = x - i as f32;
            let g = |k: isize| p[(i as isize + k).clamp(0, p.len() as isize - 1) as usize];
            let (a, b, c, d) = (g(-1), g(0), g(1), g(2));
            std::array::from_fn(|k| 0.5 * (2.0 * b[k] + (c[k] - a[k]) * u + (2.0 * a[k] - 5.0 * b[k] + 4.0 * c[k] - d[k]) * u * u + (3.0 * b[k] - 3.0 * c[k] + d[k] - a[k]) * u * u * u))
        };
        let (s1, s2, s3) = (self.rnd() * 60.0, self.rnd() * 60.0, 0.10 + 0.25 * self.rnd());
        let wave = |x: f32, s: f32| crate::noise::noise([x, s, 0.0], 1.0, 5);
        let mut q: Vec<([f32; 2], f32)> = (0..=n)
            .map(|i| {
                let t = i as f32 / n as f32;
                let mut a = at(t);
                let along = t * n as f32 * 0.7;
                a[1] += 0.55 * wave(along * 0.35, s1) + 0.22 * wave(along * 1.1, s2);
                a[0] += 0.30 * wave(along * 0.5, s2 + 9.0);
                // the ends run out, and here and there it almost stops
                let k = smooth(0.0, 0.16, t) * smooth(1.0, 0.84, t) * (1.0 - s3 * smooth(0.1, 0.7, wave(along * 0.45, s1 + 30.0))) * (1.0 + 0.25 * wave(along * 0.8, s2 + 40.0));
                (a, k)
            })
            .collect();
        q.dedup_by(|a, b| (a.0[0] - b.0[0]).hypot(a.0[1] - b.0[1]) < 0.02);
        let reach = 3.4 * wide;
        let lo = |k: usize| q.iter().fold(f32::MAX, |a, p| a.min(p.0[k])) - reach;
        let hi = |k: usize| q.iter().fold(f32::MIN, |a, p| a.max(p.0[k])) + reach;
        let to = |v: f32, k: usize, n: usize| (((v - FROM[k]) / STEP).max(0.0) as usize).min(n);
        let (w, h) = (self.c.w, self.c.h);
        for y in to(lo(1), 1, h)..to(hi(1), 1, h) {
            for x in to(lo(0), 0, w)..to(hi(0), 0, w) {
                let c = [FROM[0] + STEP * x as f32, FROM[1] + STEP * y as f32];
                let (mut best, mut k) = (f32::MAX, 0.0);
                for s in q.windows(2) {
                    let (a, b) = (s[0].0, s[1].0);
                    let (d, e) = ([b[0] - a[0], b[1] - a[1]], [c[0] - a[0], c[1] - a[1]]);
                    let t = ((d[0] * e[0] + d[1] * e[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0.0, 1.0);
                    let far = (e[0] - d[0] * t).powi(2) + (e[1] - d[1] * t).powi(2);
                    if far < best {
                        (best, k) = (far, s[0].1 + (s[1].1 - s[0].1) * t);
                    }
                }
                let far = best.sqrt() / wide;
                if far < 3.4 {
                    // a wide soft valley, narrow only at its bottom, and a soft fold on each side
                    let z = -0.62 * (-(far / 0.95).powi(2)).exp() - 0.38 * (-(far / 0.32).powf(1.3)).exp() + 0.24 * (-((far - 1.9) / 0.8).powi(2)).exp();
                    self.c.v[y * w + x] += 1e-3 * depth * k * z;
                }
            }
        }
    }
}

impl Creases {
    pub fn new(age: f32, man: bool, seed: u32) -> Creases {
        let n = |k: usize| ((TO[k] - FROM[k]) / STEP) as usize + 1;
        let mut c = Creases { w: n(0), h: n(1), v: vec![0.0; n(0) * n(1)] };
        let k = deep(age);
        let mut pen = Pen { c: &mut c, seed, n: 0 };
        let sex = if man { 1.0 } else { 0.7 };
        // the forehead: a few long ones, fine ones between them
        let shift = 2.5 * pen.normal();
        for (p, d) in [
            (&[[-44.0f32, 58.0], [-22.0, 54.0], [0.0, 57.0], [25.0, 53.0], [47.0, 59.0]][..], 0.40f32), (&[[-52.0, 69.0], [-25.0, 66.0], [-8.0, 68.4]][..], 0.50), (&[[-3.0, 70.6], [28.0, 65.0], [54.0, 69.0]][..], 0.48),
            (&[[-48.0, 80.0], [-20.0, 79.0], [6.0, 81.0], [15.0, 81.6]][..], 0.45), (&[[19.0, 83.0], [34.0, 81.4], [50.0, 82.0]][..], 0.42), (&[[-30.0, 91.0], [-5.0, 90.0], [22.0, 92.0]][..], 0.30),
        ] {
            let own = 0.45 + 0.75 * pen.rnd();
            let (a, b) = (1.6 * pen.normal(), 1.4 * pen.normal());
            let q: Vec<[f32; 2]> = p.iter().map(|q| [q[0] + 2.0 * a, q[1] + shift + b]).collect();
            pen.draw(&q, 1.8, d * k * sex * own);
        }
        for _ in 0..46 {
            let (x, y, l) = (-50.0 + 92.0 * pen.rnd(), 54.0 + 42.0 * pen.rnd(), 5.0 + 15.0 * pen.rnd() * pen.rnd() + 3.0 * pen.rnd());
            let (e, f) = (1.6 * (pen.rnd() - 0.5), 3.0 * (pen.rnd() - 0.5));
            let (w, d) = (0.4 + 0.5 * pen.rnd(), 0.035 + 0.075 * pen.rnd());
            pen.draw(&[[x, y], [x + l / 2.0, y + e], [x + l, y + f]], w, d * (0.4 + 0.6 * k));
        }
        // between the brows, and across the root of the nose
        let frown = 0.3 + 1.0 * pen.rnd();
        pen.draw(&[[8.0, 27.0], [10.0, 36.0], [9.0, 46.0], [12.0, 52.0]], 2.1, 0.42 * k * sex * frown);
        pen.draw(&[[-9.0, 30.0], [-10.0, 38.0], [-8.0, 45.0]], 2.1, 0.36 * k * sex * frown);
        for y in [24.0, 28.0] {
            pen.draw(&[[-9.0, y], [0.0, y - 0.7], [9.0, y + 0.4]], 1.2, 0.15 * k);
        }
        for s in [1.0f32, -1.0] {
            // from the outer corner of the eye
            let laugh = 0.5 + 0.8 * pen.rnd();
            for a in if s > 0.0 { &[35.0f32, 15.0, -5.0, -22.0, -38.0][..] } else { &[31.0, 9.0, -12.0, -31.0][..] } {
                let a = (a + 7.0 * (pen.rnd() - 0.5)).to_radians();
                let (b, l, e) = (4.0 + 3.0 * pen.rnd(), 12.0 + 13.0 * pen.rnd(), -(0.05 + 0.13 * pen.rnd()));
                let q: Vec<[f32; 2]> = [0.0f32, 0.33, 0.66, 1.0].iter().map(|t| { let r = b + l * t; [s * (47.0 + r * a.cos()), 18.0 + r * a.sin() + e * l * t * t] }).collect();
                let own = 0.5 + 0.6 * pen.rnd();
                pen.draw(&q, 1.0, 0.30 * k * laugh * own);
            }
            for _ in 0..20 {
                let (a, b, l) = (-0.95 + 1.75 * pen.rnd(), 4.0 + 17.0 * pen.rnd(), 3.5 + 8.0 * pen.rnd());
                let y = a + 0.7 * (pen.rnd() - 0.5);
                let p = [47.0 + b * a.cos(), 18.0 + b * a.sin()];
                let d = 0.03 + 0.06 * pen.rnd();
                pen.draw(&[[s * p[0], p[1]], [s * (p[0] + 0.5 * l * y.cos()), p[1] + 0.5 * l * y.sin()], [s * (p[0] + l * y.cos()), p[1] + l * y.sin() - 0.4]], 0.45, d * (0.3 + 0.7 * k));
            }
            // under the eye
            for i in 0..6 {
                let (i, y) = (i as f32, 10.0 - 1.25 * i as f32);
                let own = 0.6 + 0.8 * pen.rnd();
                pen.draw(&[[s * (20.0 + i), y + 5.2 - 0.2 * i], [s * 30.0, y - 0.6], [s * 40.0, y + 1.5], [s * (47.0 + 0.6 * i), y + 4.4]], 0.5, 0.07 * (0.22 + 1.0 * k) * own);
            }
            // from the nose past the mouth, and down from its corner
            let own = 0.7 + 0.6 * pen.rnd();
            pen.draw(&[[s * 21.0, -23.0], [s * 28.0, -34.0], [s * 34.0, -46.0], [s * 35.5, -57.0]], 1.7, (0.10 + 0.75 * k) * own);
            pen.draw(&[[s * 28.5, -58.0], [s * 32.0, -66.0], [s * 31.0, -77.0]], 1.2, 0.40 * k * own);
        }
        // up from the upper lip
        let mut x = -17.0;
        for _ in 0..8 {
            let l = 5.0 + 4.0 * pen.rnd();
            let y = -56.0 + 7.4 * (1.0f32 - (x / 27.0f32).powi(2)).max(0.0).sqrt();
            let own = 0.5 + 0.9 * pen.rnd();
            pen.draw(&[[x, y - 0.6], [x * 1.03, y + l / 2.0], [x * 1.07, y + l]], 0.55, if man { 0.05 } else { 0.10 } * k * own);
            x += 3.4 + 2.2 * pen.rnd();
        }
        // under the lower lip, and round the neck
        pen.draw(&[[-15.0, -71.0], [0.0, -69.5], [15.0, -71.0]], 2.2, 0.10 + 0.16 * k);
        for (i, y) in [-128.0f32, -146.0, -165.0].into_iter().enumerate() {
            let y = y + 3.0 * pen.normal();
            let own = 0.5 + 0.7 * pen.rnd();
            pen.draw(&[[-55.0, y + 4.0], [-28.0, y + 1.0 + i as f32], [0.0, y], [28.0, y + 1.5], [55.0, y + 4.0]], 2.0, (0.10 + 0.50 * k) * own);
        }
        c
    }

    /// Height there in metres; 0 off the face.
    pub fn at(&self, q: [f32; 2]) -> f32 {
        let (x, y) = ((q[0] - FROM[0]) / STEP, (q[1] - FROM[1]) / STEP);
        if x < 0.0 || y < 0.0 || x >= (self.w - 1) as f32 || y >= (self.h - 1) as f32 {
            return 0.0;
        }
        let (i, j) = (x as usize, y as usize);
        let (a, b) = (x - i as f32, y - j as f32);
        let g = |i: usize, j: usize| self.v[j * self.w + i];
        (g(i, j) * (1.0 - a) + g(i + 1, j) * a) * (1.0 - b) + (g(i, j + 1) * (1.0 - a) + g(i + 1, j + 1) * a) * b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_come_with_the_years() {
        let most = |age: f32| Creases::new(age, true, 3).v.iter().fold(0.0f32, |a, v| a.min(*v));
        let (young, old) = (most(20.0), most(70.0));
        assert!(young > -0.45e-3, "a line of {young} m at 20");
        assert!((-2.2e-3..-0.6e-3).contains(&old), "the deepest line at 70 is {old} m");
    }
}

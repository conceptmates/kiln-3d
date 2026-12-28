//! `world photo=`: an ordinary photo as a place. It is a small part of a 360 picture ([`crate::pano`]): its lens and the height
//! of its horizon say which part, and dome and ground take their colours from there, so the photo keeps all its pixels.
//!
//! What the photo does not show is made up from it, for light, mirrors and a camera that turns a little too far: mirrored at
//! its edge, soon soft, and further round only the mean colour of each height, so that the horizon goes on level.
use crate::backdrop::{horizon, skyline};
use crate::deep::Deep;
use crate::photo::{self, Photo};
use crate::stand::Floor;
use kiln_ir::Taken;
use rayon::prelude::*;
use std::f64::consts::PI;

type P = [f32; 3];
type D3 = [f64; 3];

/// Millimetres when the photo does not say: a phone, and what most views are taken with.
pub const LENS: f32 = 28.0;
/// Widest photo that is used whole.
const MOST: usize = 4096;
/// How much wider than the photo with its frame the picture with all the rest is.
const REST: f64 = 0.25;

/// Which directions a photo shows. The camera looks along +y, x is to its right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    /// Half of the photo, and half of it with its frame, for a metre ahead.
    half: [f64; 2],
    frame: [f64; 2],
    /// Its right, its up and ahead.
    axes: [D3; 3],
    /// How far the camera looked up, radians.
    pub pitch: f64,
}

fn dot(a: D3, b: D3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn mix(a: P, b: P, t: f32) -> P {
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

fn soft(x: f64) -> f32 {
    let x = x.clamp(0.0, 1.0) as f32;
    x * x * (3.0 - 2.0 * x)
}

impl Lens {
    /// Of a photo of `w` x `h` pixels taken with `mm` (as on a 35 mm camera), its horizon at `horizon` (0 top, 1 bottom, in
    /// the middle column) and `roll` degrees lower on the right than on the left.
    ///
    /// ```
    /// let l = kiln_io::snap::Lens::new([4000, 3000], 28.0, 0.6, 0.0);
    /// // the horizon is under the middle: the camera looked up
    /// assert!((l.pitch.to_degrees() - 5.5).abs() < 0.1);
    /// assert!(l.inside([0.0, 1.0, 0.0]) && l.inside([0.6, 1.0, 0.0]) && !l.inside([0.7, 1.0, 0.0]) && !l.inside([0.0, -1.0, 0.0]));
    /// ```
    pub fn new([w, h]: [usize; 2], mm: f32, horizon: f32, roll: f32) -> Lens {
        let f = f64::from(mm) / 36.0 * w.max(h) as f64;
        let (sr, cr) = f64::from(roll).to_radians().sin_cos();
        let pitch = ((f64::from(horizon) - 0.5) * h as f64 / f * cr).atan();
        let (sp, cp) = pitch.sin_cos();
        let axes = [[cr, -sr * sp, sr * cp], [-sr, -cr * sp, cr * cp], [0.0, cp, sp]];
        // a frame at the scale of the photo: triangles over its edge are then still right inside
        let half = [w, h].map(|n| n as f64 / 2.0 / f);
        let px = 1.0 / f;
        let frame = half.map(|x| x + ((0.06 * x).max(0.035 * (1.0 + x * x)) / px).ceil() * px);
        Lens { half, frame, axes, pitch }
    }

    /// Half of its width and height, a metre ahead.
    pub fn half(&self) -> [f64; 2] {
        self.half
    }

    /// The direction that is so far to its right, up and ahead.
    pub fn ray(&self, c: D3) -> D3 {
        std::array::from_fn(|i| c[0] * self.axes[0][i] + c[1] * self.axes[1][i] + c[2] * self.axes[2][i])
    }

    fn cam(&self, d: D3) -> D3 {
        self.axes.map(|a| dot(a, d))
    }

    /// Is this direction in the photo?
    pub fn inside(&self, d: D3) -> bool {
        let [x, y, z] = self.cam(d);
        z > 0.0 && x.abs() <= self.half[0] * z && y.abs() <= self.half[1] * z
    }

    /// Where a direction is in the picture with all the rest, as texture coordinates.
    pub fn uv(&self, d: D3) -> [f64; 2] {
        let [x, y, z] = self.cam(d);
        let q = [x / self.frame[0], y / self.frame[1]];
        let n = q[0].abs().max(q[1].abs());
        let b = if z > 0.0 && n <= z {
            q.map(|q| q / z)
        } else {
            let e = if n > 1e-12 { q.map(|q| q / n) } else { [0.0, 1.0] };
            let edge = (e[0] * self.frame[0]).hypot(e[1] * self.frame[1]).atan();
            let off = x.hypot(y).atan2(z);
            let t = ((off - edge) / (PI - edge)).clamp(0.0, 1.0).sqrt();
            e.map(|e| e * (1.0 + REST * t))
        };
        [0.5 + b[0] / (2.0 * (1.0 + REST)), 0.5 - b[1] / (2.0 * (1.0 + REST))]
    }

    /// The direction of a place in that picture.
    fn dir(&self, [u, v]: [f64; 2]) -> D3 {
        let b = [(u - 0.5) * 2.0 * (1.0 + REST), (0.5 - v) * 2.0 * (1.0 + REST)];
        let n = b[0].abs().max(b[1].abs());
        let [x, y, z] = if n <= 1.0 {
            [b[0] * self.frame[0], b[1] * self.frame[1], 1.0]
        } else {
            let e = [b[0] / n * self.frame[0], b[1] / n * self.frame[1]];
            let far = e[0].hypot(e[1]);
            let edge = far.atan();
            let off = edge + (PI - edge) * ((n - 1.0) / REST).min(1.0).powi(2);
            let k = off.sin() / far;
            [e[0] * k, e[1] * k, off.cos()]
        };
        let d = self.ray([x, y, z]);
        let len = dot(d, d).sqrt();
        d.map(|x| x / len)
    }

    /// How many degrees a direction is past the edge of the photo, and the place in the photo it is mirrored to.
    fn past(&self, d: D3) -> (f64, [f64; 2]) {
        let [x, y, z] = self.cam(d);
        let q = [x / self.half[0], y / self.half[1]];
        let n = q[0].abs().max(q[1].abs());
        if z > 0.0 && n <= z {
            return (0.0, q.map(|q| q / z));
        }
        let e = if n > 1e-12 { q.map(|q| q / n) } else { [0.0, 1.0] };
        let far = (e[0] * self.half[0]).hypot(e[1] * self.half[1]);
        let over = x.hypot(y).atan2(z) - far.atan();
        let back = (far.atan() - over).max(0.3 * far.atan()).tan() / far;
        (over.to_degrees(), e.map(|e| e * back))
    }

    /// The camera that sees as much of the photo as a film of `res` pixels can: its lens for a sensor 36 mm wide, and how far it
    /// looks up, degrees.
    pub fn camera(&self, res: [u32; 2]) -> [f64; 2] {
        let [rw, rh] = res.map(|x| f64::from(x.max(1)));
        let k = (2.0 * self.half[0] / rw).min(2.0 * self.half[1] / rh);
        [36.0 / (k * rw.max(rh)), self.pitch.to_degrees()]
    }
}

/// What was read out of a photo, or guessed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
    pub size: [usize; 2],
    /// Millimetres, and whether anything says so.
    pub mm: f32,
    pub known: bool,
    /// Where eye level is, 0 to 1 from the top; and, where the sky ends in one straight line there, how many degrees
    /// it falls to the right and the part of the width it has.
    pub horizon: f32,
    pub edge: Option<[f32; 2]>,
    pub roll: f32,
    /// The flat ground in its depth picture: where eye level is by it, how many degrees that falls to the right, its part.
    pub ground: Option<[f32; 3]>,
}

impl Eye {
    pub fn lens(&self) -> Lens {
        Lens::new(self.size, self.mm, self.horizon, self.roll)
    }
}

/// A picture with colours as in the photo, 0 to 1: `w`, `h`, pixels.
pub(crate) type Seen = (usize, usize, Vec<P>);

/// The photo in the file `b` as a place: what it is, the picture for dome and ground, and one all round of `wide` pixels for
/// its light, with whether each of its pixels is in the photo. `film`: its focal length in pixels. A photo with more is made
/// smaller here, as a viewer would: the renderer takes the mean of light, and twigs before a white sky would fade in that.
pub(crate) fn place(b: &[u8], said: &Taken, deep: Option<&Deep>, beside: Option<f32>, film: Option<u32>, wide: usize) -> Result<(Eye, Seen, Seen, Vec<bool>), String> {
    let p = photo::open(b)?;
    if p.w < 64 || p.h < 64 {
        return Err(format!("{}x{} is too small", p.w, p.h));
    }
    let size = [p.w, p.h];
    let own = said.lens.or(beside).or_else(|| photo::lens(b)).or_else(|| {
        let half = (deep?.fov?.to_radians() / 2.0).tan();
        Some(18.0 / half * p.w as f32 / p.w.max(p.h) as f32)
    });
    let mm = own.unwrap_or(LENS);
    let ground = match deep {
        Some(d) if (d.w as f64 * p.h as f64 / (d.h as f64 * p.w as f64) - 1.0).abs() > 0.03 => {
            return Err(format!("its depth picture is {}x{}, that is another shape than the photo's {}x{}", d.w, d.h, p.w, p.h));
        }
        Some(d) => Floor::find(d, Lens::new(size, mm, 0.5, 0.0).half()).map(|f| [f.horizon, f.roll, f.share]),
        None => None,
    };
    let long = film.map_or(MOST, |f| MOST.min((f as f32 * 36.0 / mm) as usize)).max(256);
    let p = photo::smaller(&p, long).unwrap_or(p);
    let edge = if said.horizon.is_none() { skyline(&p).and_then(|l| horizon(&p, &l)) } else { None };
    let eye = Eye {
        size,
        mm,
        known: own.is_some(),
        horizon: said.horizon.or(edge.map(|e| e[0])).or(ground.map(|g| g[0].clamp(-0.5, 1.5))).unwrap_or(0.5),
        edge: edge.map(|e| [e[1], e[2]]),
        roll: said.roll,
        ground,
    };
    let lens = Lens::new([p.w, p.h], eye.mm, eye.horizon, eye.roll);
    let round = Round::new(&p, lens);
    // whole pixels round the photo, so that its own stay as they are
    let f = p.w as f64 / 2.0 / lens.half[0];
    let [w, h] = lens.frame.map(|x| (2.0 * x * f * (1.0 + REST)).round() as usize);
    let shown = (0..w * h).into_par_iter().map(|i| round.at(lens.dir([((i % w) as f64 + 0.5) / w as f64, ((i / w) as f64 + 0.5) / h as f64]))).collect();
    let tall = wide / 2;
    let (all, own) = (0..wide * tall)
        .into_par_iter()
        .map(|i| {
            let d = crate::pano::dir(((i % wide) as f64 + 0.5) / wide as f64, ((i / wide) as f64 + 0.5) / tall as f64);
            (round.at(d), lens.inside(d))
        })
        .unzip();
    Ok((eye, (w, h, shown), (wide, tall, all), own))
}

/// The colour in every direction.
struct Round<'a> {
    p: &'a Photo,
    lens: Lens,
    /// The photo without its detail.
    small: Seen,
    /// The mean colour of each height, degrees from -90 up.
    rows: Vec<P>,
}

impl<'a> Round<'a> {
    fn new(p: &'a Photo, lens: Lens) -> Round<'a> {
        let (w, h) = (48, (48 * p.h).div_ceil(p.w).max(8));
        let cells: Vec<P> = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let span = |i: usize, n: usize, of: usize| i * of / n..((i + 1) * of).div_ceil(n).min(of);
                let (xs, ys) = (span(i % w, w, p.w), span(i / w, h, p.h));
                let n = (xs.len() * ys.len()) as f32;
                let mut s = [0.0f32; 3];
                for y in ys {
                    p.px[y * p.w..][xs.clone()].iter().for_each(|c| (0..3).for_each(|k| s[k] += f32::from(c[k]) / 255.0));
                }
                s.map(|s| s / n)
            })
            .collect();
        let mut r = Round { p, lens, small: (w, h, cells), rows: vec![] };
        let row = |up: i32| -> Option<P> {
            let (s, c) = f64::from(up).to_radians().sin_cos();
            let (mut sum, mut n) = ([0.0f32; 3], 0.0);
            for a in -80..=80 {
                let a = f64::from(a).to_radians();
                let d = [a.sin() * c, a.cos() * c, s];
                if r.lens.inside(d) {
                    let q = r.lens.past(d).1;
                    let col = r.calm(q);
                    (0..3).for_each(|k| sum[k] += col[k]);
                    n += 1.0;
                }
            }
            (n > 0.0).then(|| sum.map(|s| s / n))
        };
        let own: Vec<Option<P>> = (-90..=90).map(row).collect();
        let (lo, hi) = (own.iter().position(Option::is_some).unwrap_or(0), own.iter().rposition(Option::is_some).unwrap_or(0));
        // past its edge a height has the colour of the last few in the photo
        let ends = |from: usize| -> P {
            let v: Vec<P> = (from..from + 5).filter_map(|i| *own.get(i)?).collect();
            std::array::from_fn(|k| v.iter().map(|c| c[k]).sum::<f32>() / v.len().max(1) as f32)
        };
        let (low, high) = (ends(lo), ends(hi.saturating_sub(4)));
        r.rows = (0..own.len()).map(|i| own[i].unwrap_or(if i < lo { low } else { high })).collect();
        r
    }

    /// The photo at `q` (-1 to 1 from its middle to the right and up).
    fn sharp(&self, q: [f64; 2]) -> P {
        let (w, h) = (self.p.w, self.p.h);
        let (x, y) = ((q[0] + 1.0) / 2.0 * w as f64 - 0.5, (1.0 - q[1]) / 2.0 * h as f64 - 0.5);
        let at = |x: usize, y: usize| -> P { std::array::from_fn(|k| f32::from(self.p.px[y * w + x][k]) / 255.0) };
        blend(x, y, w, h, at)
    }

    fn calm(&self, q: [f64; 2]) -> P {
        let (w, h, px) = &self.small;
        blend((q[0] + 1.0) / 2.0 * *w as f64 - 0.5, (1.0 - q[1]) / 2.0 * *h as f64 - 0.5, *w, *h, |x, y| px[y * w + x])
    }

    fn at(&self, d: D3) -> P {
        let (over, q) = self.lens.past(d);
        if over <= 0.0 {
            return self.sharp(q);
        }
        let up = d[2].clamp(-1.0, 1.0).asin().to_degrees() + 90.0;
        let i = (up as usize).min(179);
        let row = mix(self.rows[i], self.rows[i + 1], (up - i as f64) as f32);
        let near = if over < 8.0 { mix(self.sharp(q), self.calm(q), soft(over / 8.0)) } else { self.calm(q) };
        mix(near, row, soft(over / 45.0))
    }
}

/// Between four pixels.
fn blend(x: f64, y: f64, w: usize, h: usize, at: impl Fn(usize, usize) -> P) -> P {
    let (x, y) = (x.clamp(0.0, (w - 1) as f64), y.clamp(0.0, (h - 1) as f64));
    let (a, b) = (x as usize, y as usize);
    let (c, d) = ((a + 1).min(w - 1), (b + 1).min(h - 1));
    let (s, t) = ((x - a as f64) as f32, (y - b as f64) as f32);
    mix(mix(at(a, b), at(c, b), s), mix(at(a, d), at(c, d), s), t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_direction_has_its_place() {
        for (size, mm, horizon, roll) in [([4000, 3000], 26.0, 0.42, 0.0), ([3000, 4000], 13.0, 0.7, 2.0), ([4000, 2250], 200.0, 0.5, -1.5)] {
            let l = Lens::new(size, mm, horizon, roll);
            for i in 0..2000 {
                let (a, b) = (i as f64 * 2.399963, 1.0 - 2.0 * (i as f64 + 0.5) / 2000.0);
                let r = (1.0 - b * b).sqrt();
                let d = [r * a.cos(), r * a.sin(), b];
                let uv = l.uv(d);
                assert!(uv.iter().all(|x| (0.0..=1.0).contains(x)));
                let e = l.dir(uv);
                assert!(dot(d, e) > 1.0 - 1e-6, "{d:?} {uv:?} {e:?}");
            }
            // the horizon is where it was said to be, and falls to the right
            let y = |x: f64| {
                let [u, v] = l.uv([x, 1.0, 0.0]);
                [(u - 0.5) * 2.0 * (1.0 + REST) * l.frame[0], (0.5 - v) * 2.0 * (1.0 + REST) * l.frame[1]]
            };
            let ([a, b], [c, d]) = (y(-0.02), y(0.02));
            assert!((((b - d) / (c - a)).atan().to_degrees() - f64::from(roll)).abs() < 0.05);
            let mid = (b + d) / 2.0 + (a + c) / 2.0 * f64::from(roll).to_radians().tan();
            assert!((0.5 - mid / (2.0 * l.half[1]) - f64::from(horizon)).abs() < 1e-3, "{mid}");
        }
    }

    #[test]
    fn a_film_of_another_shape_stays_in_the_photo() {
        let l = Lens::new([4000, 3000], 27.0, 0.55, 0.0);
        for res in [[1280, 720], [720, 1280], [1000, 1000], [4000, 3000]] {
            let [mm, up] = l.camera(res);
            let k = 18.0 / mm / f64::from(res[0].max(res[1]));
            let [x, y] = res.map(|r| f64::from(r) * k * 0.9999);
            let (s, c) = up.to_radians().sin_cos();
            assert!([[x, y], [-x, -y]].iter().all(|[x, y]| l.inside([*x, c - y * s, s + y * c])), "{res:?}");
            let [x, y] = [x * 1.01, y * 1.01];
            assert!(!l.inside([x, c - y * s, s + y * c]), "{res:?}");
        }
        assert!((l.camera([4000, 3000])[0] - 27.0).abs() < 1e-3);
    }

    #[test]
    fn the_rest_goes_on_level() {
        // sky over grass, the horizon at 0.4
        let (w, h) = (400, 300);
        let px = (0..w * h).map(|i| if i / w < 120 { [120, 170, 230, 255] } else { [80, 110, 50, 255] }).collect();
        let p = Photo { w, h, px, cut: false, plain: true };
        let r = Round::new(&p, Lens::new([w, h], 28.0, 0.4, 0.0));
        for a in 0..36 {
            let (s, c) = (f64::from(a) * 10.0).to_radians().sin_cos();
            let at = |up: f64| r.at([s * up.to_radians().cos(), c * up.to_radians().cos(), up.to_radians().sin()]);
            let (sky, land) = (at(12.0), at(-12.0));
            assert!(sky[2] > 1.5 * sky[0] && land[1] > 1.5 * land[2], "{a}: {sky:?} {land:?}");
            let (sky, land) = (at(89.0), at(-89.0));
            assert!(sky[2] > 1.5 * sky[0] && land[1] > 1.5 * land[2], "{a}: {sky:?} {land:?}");
        }
    }
}

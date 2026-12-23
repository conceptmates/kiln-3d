// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `comp <name> grade like=<picture>`: the ordinary grade (lift, gamma, gain, saturation) that brings the dark, the middle and
//! the light parts of a render to the brightness and the tint they have in a real picture.
//!
//! `comp` works on light, the picture is seen through the view (AgX): each pixel of the render goes back to light, through the
//! grade, and through the view again, and the numbers are fitted to what is seen then. Same formulas as `kiln-comp`. The grade
//! may go only so far, so that skin, sky and white do not break; the rest is a matter of light.
use crate::pano::{agx_back, agx_seen, srgb_to, to_srgb};
use crate::seen::{lab_of, Shown};

type P = [f32; 3];

/// How the render was shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shows {
    /// AgX with one of its looks; `None`: plain sRGB (`view=Standard`).
    agx: Option<Option<u8>>,
    /// Stops of `render exposure=`: they come after the grade.
    pub stops: f32,
}

impl Shows {
    /// ```
    /// use kiln_io::like::Shows;
    /// assert!(Shows::of("AgX", "None", 0.0).is_ok() && Shows::of("Standard", "", 1.0).is_ok());
    /// assert!(Shows::of("Filmic", "", 0.0).is_err());
    /// ```
    pub fn of(view: &str, look: &str, stops: f32) -> Result<Shows, String> {
        let agx = match view {
            "Standard" | "Raw" => None,
            "AgX" | "" => Some(jolteon_cpu::agx_exact::look_index(look)),
            v => return Err(format!("a grade is fitted for view=AgX and view=Standard, not for {v}")),
        };
        Ok(Shows { agx, stops })
    }

    /// Light before the grade as the picture shows it, 0..1.
    pub fn seen(&self, light: P) -> P {
        let l = light.map(|x| x * self.stops.exp2());
        match self.agx {
            Some(look) => agx_seen(l, look),
            None => l.map(|x| to_srgb(x.clamp(0.0, 1.0))),
        }
    }

    /// The light that is shown as `seen`.
    pub fn light(&self, seen: P) -> P {
        let l = match self.agx {
            Some(look) => agx_back(seen, look),
            None => seen.map(srgb_to),
        };
        l.map(|x| x * (-self.stops).exp2())
    }

    /// Stops of light between two greys of a picture (0..1).
    pub fn stops_between(&self, from: f32, to: f32) -> f32 {
        let l = |x: f32| self.light([x.clamp(0.004, 0.98); 3])[1].max(1e-6);
        (l(to) / l(from)).log2()
    }
}

/// `color_balance mode=lgg` with colours, then `hsv sat=`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grade {
    pub lift: P,
    pub gamma: P,
    pub gain: P,
    pub sat: f32,
}

impl Default for Grade {
    fn default() -> Self {
        Grade { lift: [1.0; 3], gamma: [1.0; 3], gain: [1.0; 3], sat: 1.0 }
    }
}

/// Unknowns: three each of lift, gamma and gain, and the saturation.
const N: usize = 10;
/// What one step of an unknown is worth: lift counts in light, where black is about 0.001.
const LIFT: f32 = 0.004;
/// How far each may go: lift, gamma and gain, saturation (the last ones as natural logarithms).
const MOST: [f32; 3] = [4.0, 0.69, 0.3];
/// How far a colour may go from the other two, in the same units.
const APART: [f32; 2] = [1.5, 0.16];

impl Grade {
    fn at(x: &[f32; N]) -> Grade {
        let of = |i: usize| -> P { std::array::from_fn(|k| x[i + k]) };
        Grade { lift: of(0).map(|v| 1.0 + LIFT * v), gamma: of(3).map(f32::exp), gain: of(6).map(f32::exp), sat: x[9].exp() }.rounded()
    }

    /// With the digits it is written with.
    fn rounded(self) -> Grade {
        let r = |x: f32, n: f32| (x * n).round() / n;
        Grade { lift: self.lift.map(|x| r(x, 1e4)), gamma: self.gamma.map(|x| r(x, 1e3)), gain: self.gain.map(|x| r(x, 1e3)), sat: r(self.sat, 1e2) }
    }

    /// Light through it, as the compositor does it.
    ///
    /// ```
    /// use kiln_io::like::Grade;
    /// let g = Grade { gain: [2.0, 1.0, 1.0], ..Grade::default() };
    /// let p = g.of([0.1, 0.2, 0.3]);
    /// assert!((p[0] - 0.2).abs() < 1e-6 && (p[1] - 0.2).abs() < 1e-6 && (p[2] - 0.3).abs() < 1e-6);
    /// let grey = Grade { sat: 0.0, ..Grade::default() }.of([0.1, 0.2, 0.3]);
    /// assert!(grey.iter().all(|x| (x - 0.3).abs() < 1e-6));
    /// ```
    pub fn of(&self, p: P) -> P {
        let c: P = std::array::from_fn(|k| {
            let b = (p[k] - 1.0) * (2.0 - self.lift[k]) + 1.0;
            (b * self.gain[k]).max(0.0).powf(1.0 / self.gamma[k].max(1e-6))
        });
        let top = c[0].max(c[1]).max(c[2]);
        c.map(|x| (top - (top - x) * self.sat).max(0.0))
    }

    /// The `comp` lines that make it, named `name` and `name_sat`. Empty: it does nothing that shows.
    pub fn lines(&self, name: &str) -> Vec<String> {
        let mut out = vec![];
        let mut keys = String::new();
        for (key, v, digits, least) in [("lift_color", self.lift, 4, 1e-4), ("gamma_color", self.gamma, 3, 0.004), ("gain_color", self.gain, 3, 0.004)] {
            if v.iter().any(|x| (x - 1.0).abs() > least) {
                keys += &format!(" {key}={}", v.map(|x| format!("{x:.digits$}").trim_end_matches('0').trim_end_matches('.').to_string()).join(","));
            }
        }
        if !keys.is_empty() {
            out.push(format!("comp {name} color_balance mode=lgg{keys}"));
        }
        if (self.sat - 1.0).abs() >= 0.02 {
            out.push(format!("comp {name}_sat hsv sat={}", self.sat));
        }
        out
    }
}

/// What came of a fit.
#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    pub grade: Grade,
    /// How far the dark, the middle and the light parts are off (Lab distance), before and after.
    pub off: [[f32; 3]; 2],
    /// It ended at what a grade may do.
    pub held: bool,
}

/// Shares of the pixels, by brightness, that stand for dark, middle and light.
const BANDS: [[f32; 2]; 3] = [[0.03, 0.15], [0.4, 0.6], [0.85, 0.97]];

/// Pixels that stand for the bands (0..1), 400 each with the greyest first, and 480 for the whole with the strongest colours
/// first; the mean of each band, the colour strength and the share of burnt out pixels.
struct Tones {
    mean: [P; 3],
    strength: f32,
    burnt: f32,
    px: Vec<P>,
}

const EACH: usize = 400;
const ALL: usize = 480;

fn strength(p: P) -> f32 {
    let l = lab_of(p.map(srgb_to));
    l[1].hypot(l[2])
}

fn mean(v: &[P]) -> P {
    std::array::from_fn(|k| v.iter().map(|p| p[k]).sum::<f32>() / v.len().max(1) as f32)
}

/// Brightness from the whole of a band, tint from its greyest tenth: a green hill does not say that greys are green, but a warm
/// film has warm greys.
fn band(v: &[P]) -> P {
    let grey = |p: P| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    let (all, least) = (mean(v), mean(&v[..v.len() / 10]));
    let by = grey(all) - grey(least);
    least.map(|x| x + by)
}

/// How far the strongest quarter stands from the mean colour: a studio's grey wall does not count, and a tint over all makes no
/// picture more colourful.
fn strongest(v: &[P]) -> f32 {
    let ab: Vec<[f32; 2]> = v.iter().map(|p| lab_of(p.map(srgb_to))).map(|l| [l[1], l[2]]).collect();
    let mid = [0, 1].map(|k| ab.iter().map(|c| c[k]).sum::<f32>() / ab.len().max(1) as f32);
    ab[..ab.len() / 4].iter().map(|c| (c[0] - mid[0]).hypot(c[1] - mid[1])).sum::<f32>() / (ab.len() / 4).max(1) as f32
}

fn burnt(v: &[P]) -> f32 {
    v.iter().filter(|p| p.iter().any(|x| *x > 0.985)).count() as f32 / v.len().max(1) as f32
}

fn tones(all: &[Shown]) -> Tones {
    let total: usize = all.iter().map(|s| s.px.len()).sum();
    let mut v: Vec<P> = all.iter().flat_map(|s| &s.px).step_by((total / 40_000).max(1)).map(|c| c.map(|x| f32::from(x) / 255.0)).collect();
    let luma = |p: &P| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    v.sort_by(|a, b| luma(a).total_cmp(&luma(b)));
    let n = v.len();
    let part = |b: [f32; 2]| &v[(b[0] * n as f32) as usize..((b[1] * n as f32) as usize).max(1).min(n)];
    let some = |v: &[P], n: usize, sign: f32| {
        let mut o: Vec<P> = (0..n).map(|i| v[(2 * i + 1) * v.len() / (2 * n)]).collect();
        o.sort_by(|a, b| (sign * strength(*a)).total_cmp(&(sign * strength(*b))));
        o
    };
    let mut px: Vec<P> = BANDS.iter().flat_map(|b| some(part(*b), EACH, 1.0)).collect();
    px.extend(some(&v, ALL, -1.0));
    let (mean, strength) = stand(&px);
    Tones { mean, strength, burnt: burnt(&px[3 * EACH..]), px }
}

/// The three bands and the colour strength of such pixels.
fn stand(v: &[P]) -> ([P; 3], f32) {
    (std::array::from_fn(|b| band(&v[b * EACH..(b + 1) * EACH])), strongest(&v[3 * EACH..]))
}

/// The grade that brings `mine` to the tones of `real`. The same pictures give the same numbers, and one that is like the other
/// already gets none.
pub fn fit(real: &[Shown], mine: &[Shown], shows: &Shows) -> Fit {
    let (r, m) = (tones(real), tones(mine));
    let light: Vec<P> = m.px.iter().map(|p| shows.light(*p)).collect();
    // what the way back and forth loses is not to be graded away
    let still: Vec<P> = light.iter().map(|l| shows.seen(*l)).collect();
    let zero = stand(&still);
    // no more than a saturation may do: other things have other colours
    let stronger = (r.strength - m.strength).clamp(-0.25 * m.strength, 0.35 * m.strength);
    let shown = |g: &Grade| light.iter().map(|l| shows.seen(g.of(*l))).collect::<Vec<P>>();
    // what is off, and a little for every step away from doing nothing
    let off = |x: &[f32; N]| -> Vec<f32> {
        let now = stand(&shown(&Grade::at(x)));
        let mut o = vec![];
        for b in 0..3 {
            for k in 0..3 {
                o.push((now.0[b][k] - zero.0[b][k]) - (r.mean[b][k] - m.mean[b][k]));
            }
        }
        o.push((now.1 - zero.1 - stronger) / 200.0);
        o.extend(x.iter().enumerate().map(|(i, x)| x * [0.002, 0.01, 0.04][usize::from(i > 2) + usize::from(i > 8)]));
        for i in [0, 3, 6] {
            let mid = (x[i] + x[i + 1] + x[i + 2]) / 3.0;
            o.extend((0..3).map(|k| (x[i + k] - mid) * if i == 0 { 0.004 } else { 0.03 }));
        }
        o
    };
    let cost = |o: &[f32]| o.iter().map(|x| x * x).sum::<f32>();
    let mut x = [0.0f32; N];
    let mut o = off(&x);
    let mut soft = 1e-4;
    for _ in 0..24 {
        let by: Vec<Vec<f32>> = (0..N)
            .map(|i| {
                let d = if i < 3 { 0.25 } else { 0.02 };
                let (mut a, mut b) = (x, x);
                (a[i], b[i]) = (a[i] + d, b[i] - d);
                off(&a).iter().zip(off(&b)).map(|(a, b)| (a - b) / (2.0 * d)).collect()
            })
            .collect();
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
        let a: [[f32; N]; N] = std::array::from_fn(|i| std::array::from_fn(|k| dot(&by[i], &by[k]) + if i == k { soft } else { 0.0 }));
        let g: [f32; N] = std::array::from_fn(|i| -dot(&by[i], &o));
        let Some(step) = solve(a, g) else { break };
        let to = within(std::array::from_fn(|i| x[i] + step[i]));
        let new = off(&to);
        if cost(&new) < cost(&o) {
            let done = cost(&o) - cost(&new) < 1e-9;
            (x, o, soft) = (to, new, (soft * 0.3).max(1e-7));
            if done {
                break;
            }
        } else {
            soft *= 6.0;
            if soft > 100.0 {
                break;
            }
        }
    }
    // white stays drawn: no more of it burns out than in the real picture or before
    let most = r.burnt.max(m.burnt) + 0.01;
    let mut held = x.iter().enumerate().any(|(i, v)| v.abs() > 0.98 * MOST[if i < 3 { 0 } else if i < 9 { 1 } else { 2 }]);
    for _ in 0..12 {
        if burnt(&shown(&Grade::at(&x))[3 * EACH..]) <= most {
            break;
        }
        held = true;
        x = x.map(|v| v * 0.85);
    }
    let grade = Grade::at(&x);
    let now = stand(&shown(&grade));
    let far = |a: P, b: P| {
        let (a, b) = (lab_of(a.map(srgb_to)), lab_of(b.map(srgb_to)));
        (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt()
    };
    let after = std::array::from_fn(|b| far(std::array::from_fn(|k| now.0[b][k] - zero.0[b][k] + m.mean[b][k]), r.mean[b]));
    held |= apart(&x);
    Fit { grade, off: [std::array::from_fn(|b| far(m.mean[b], r.mean[b])), after], held }
}

/// Some colour stands as far from the others as it may.
fn apart(x: &[f32; N]) -> bool {
    [0, 3, 6].iter().any(|i| {
        let mid = (x[*i] + x[i + 1] + x[i + 2]) / 3.0;
        (0..3).any(|k| (x[i + k] - mid).abs() > 0.98 * APART[usize::from(*i > 0)])
    })
}

fn within(mut x: [f32; N]) -> [f32; N] {
    for i in [0, 3, 6] {
        let (most, apart) = (MOST[usize::from(i > 0)], APART[usize::from(i > 0)]);
        let mid = ((x[i] + x[i + 1] + x[i + 2]) / 3.0).clamp(-most, most);
        (0..3).for_each(|k| x[i + k] = x[i + k].clamp(mid - apart, mid + apart).clamp(-most, most));
    }
    x[9] = x[9].clamp(-MOST[2], MOST[2]);
    x
}

/// Gauss, with the largest number of each column first.
fn solve(mut a: [[f32; N]; N], mut b: [f32; N]) -> Option<[f32; N]> {
    for i in 0..N {
        let p = (i..N).max_by(|x, y| a[*x][i].abs().total_cmp(&a[*y][i].abs()))?;
        a.swap(i, p);
        b.swap(i, p);
        if a[i][i].abs() < 1e-12 {
            return None;
        }
        for r in i + 1..N {
            let f = a[r][i] / a[i][i];
            let row = a[i];
            (i..N).for_each(|k| a[r][k] -= f * row[k]);
            b[r] -= f * b[i];
        }
    }
    let mut x = [0.0; N];
    for i in (0..N).rev() {
        x[i] = (b[i] - (i + 1..N).map(|k| a[i][k] * x[k]).sum::<f32>()) / a[i][i];
    }
    Some(x)
}

impl Fit {
    /// How near it comes, in one line.
    pub fn text(&self) -> String {
        let l = |v: [f32; 3]| v.map(|x| format!("{x:.0}")).join("/");
        let rest = if self.held { "; it goes as far as skin, sky and white allow, the rest is light" } else { "" };
        format!("dark/middle/light were {} off, now {} (2 is hardly seen){rest}", l(self.off[0]), l(self.off[1]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture with sky, skin, leaves and shade.
    fn scene(shows: &Shows, g: &Grade) -> Shown {
        let (w, h) = (320, 180);
        let base: [P; 6] = [[0.35, 0.5, 0.9], [0.5, 0.28, 0.2], [0.06, 0.12, 0.03], [0.02, 0.018, 0.015], [0.7, 0.68, 0.6], [0.2, 0.2, 0.21]];
        let px = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let k = 0.25 + 1.2 * (y % 60) as f32 / 60.0;
                shows.seen(g.of(base[x * 3 / w + 3 * (y * 2 / h)].map(|c| c * k))).map(|c| (c * 255.0).round() as u8)
            })
            .collect();
        Shown { w, h, px }
    }

    #[test]
    fn a_picture_graded_like_itself_does_not_change() {
        for (view, look, stops) in [("AgX", "None", 0.0), ("AgX", "AgX - Medium High Contrast", 0.7), ("Standard", "", -0.5)] {
            let s = Shows::of(view, look, stops).unwrap();
            let p = [scene(&s, &Grade::default())];
            let f = fit(&p, &p, &s);
            assert!(f.grade.lines("g").is_empty(), "{view}: {:?}", f.grade);
        }
    }

    #[test]
    fn a_grade_is_found_again() {
        let g = Grade { lift: [1.002, 1.002, 1.004], gamma: [1.1, 1.05, 1.0], gain: [1.25, 1.15, 1.0], sat: 1.2 };
        for (view, stops) in [("AgX", 0.0), ("AgX", 1.0), ("Standard", 0.0)] {
            let s = Shows::of(view, "None", stops).unwrap();
            let f = fit(&[scene(&s, &g)], &[scene(&s, &Grade::default())], &s);
            assert!(f.off[0].iter().any(|x| *x > 5.0) && f.off[1].iter().all(|x| *x < 2.0), "{view}: {f:?}");
        }
    }

    #[test]
    fn a_grey_room_is_not_painted_like_a_coast() {
        let s = Shows::of("AgX", "None", 0.0).unwrap();
        let coast = scene(&s, &Grade::default());
        let room = Shown { px: coast.px.iter().map(|c| [((u16::from(c[0]) + u16::from(c[1]) + u16::from(c[2])) / 3) as u8; 3]).collect(), ..coast.clone() };
        let f = fit(&[coast], &[room], &s);
        let wide = |v: P| v.iter().fold(0.0f32, |a, x| a.max(*x)) / v.iter().fold(9.0f32, |a, x| a.min(*x));
        assert!(wide(f.grade.gamma) < 1.2 && wide(f.grade.gain) < 1.2 && f.grade.sat < 1.15, "{f:?}");
        assert!((0..3).all(|k| f.off[1][k] <= f.off[0][k] + 1.0), "{f:?}");
    }

    #[test]
    fn a_night_is_not_made_a_day() {
        let s = Shows::of("AgX", "None", 0.0).unwrap();
        let day = scene(&s, &Grade::default());
        let night = Shown { px: day.px.iter().map(|c| [c[0] / 9, c[1] / 8, c[2] / 5]).collect(), ..day.clone() };
        let f = fit(&[day], &[night], &s);
        assert!(f.held && f.text().contains("the rest is light"), "{f:?}");
        let g = f.grade;
        assert!(g.gain.iter().chain(&g.gamma).all(|x| (0.49..=2.01).contains(x)) && (0.65..=1.52).contains(&g.sat), "{g:?}");
    }
}

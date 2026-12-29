// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! What one picture says about its camera and the distances in it, from the two networks of `kiln-depth`: lens, tilt, ground, sky.
use crate::frames::Labs;
use crate::way::V3;
use kiln_depth::{get, Depth, Nets, Rgb, Sight};
use kiln_io::deep::Deep;
use kiln_io::seen::Shown;
use kiln_io::stand::Floor;

/// How high a camera is held when nothing says it, metres.
pub const HELD: f32 = 1.5;
/// How far away the middle of a picture without ground is taken to be, metres.
const GUESS: f32 = 3.0;

/// What the networks said of one picture: kept, so that another lens or height asks nobody again.
#[derive(Clone, Debug, PartialEq)]
pub struct Raw {
    pub depth: Depth,
    pub sight: Sight,
}

/// One picture and the camera that took it.
#[derive(Clone, Debug)]
pub struct Eye {
    /// Distances in the numbers of the network, sky as nothing, with lens and up.
    pub deep: Deep,
    /// Half of the picture's width and height, a metre ahead.
    pub half: [f64; 2],
    /// Up, in the camera's right, up and ahead.
    pub up: V3,
    pub floor: Option<Floor>,
    /// Metres of one of its numbers.
    pub metres: f32,
    /// Nothing says how many: no ground, no known length, no part beside it.
    pub guess: bool,
}

/// Millimetres (longer side of the film 36) of a picture this many degrees wide, and back.
pub fn mm(fov: f32, w: usize, h: usize) -> f32 {
    18.0 * w as f32 / w.max(h) as f32 / (fov.to_radians() / 2.0).tan()
}

pub fn fov(mm: f32, w: usize, h: usize) -> f32 {
    2.0 * (18.0 * w as f32 / w.max(h) as f32 / mm).atan().to_degrees()
}

/// Whether the networks are here, in words.
pub fn ready() -> Result<String, String> {
    let need = get::missing(&[get::What::Depth, get::What::Stance])?;
    let at = get::folder()?;
    Ok(if need.is_empty() {
        format!("depth and camera networks in {}", at.display())
    } else {
        format!("the first `kiln ref` fetches {} MB into {} (with depth=off: nothing)", get::megabytes(&need), at.display())
    })
}

/// Both networks, fetched if they are not here yet. `say`: a line about how far that is.
pub fn nets(say: &(dyn Fn(&str) + Sync)) -> Result<Nets, String> {
    let need = get::missing(&[get::What::Depth, get::What::Stance])?;
    if !need.is_empty() {
        let all = get::megabytes(&need);
        say(&format!(
            "first use: fetching {all} MB once: Depth Anything 3 base (ByteDance, Apache-2.0), GeoCalib (ETH Zurich, CC BY 4.0), ONNX Runtime (MIT)"
        ));
        let mut had = 0;
        for f in need {
            let mut last = u64::MAX;
            get::fetch(f, &mut |n| {
                let at = (had + n) / 1_000_000;
                if last == u64::MAX || at >= last + 25 {
                    last = at;
                    say(&format!("fetched {at} of {all} MB"));
                }
            })?;
            had += f.bytes;
        }
    }
    Nets::open()
}

impl Raw {
    /// What the networks say about each picture. `say`: called with how many are done.
    pub fn of(nets: &Nets, all: &[&Shown], say: &(dyn Fn(usize) + Sync)) -> Result<Vec<Raw>, String> {
        let all: Vec<Rgb> = all.iter().map(|p| Rgb { w: p.w, h: p.h, px: &p.px }).collect();
        Ok(nets.both(&all, say)?.into_iter().map(|(depth, sight)| Raw { depth, sight }).collect())
    }

    /// The millimetres of a picture of `w` x `h`, and which part of them they may be off.
    pub fn lens(&self, w: usize, h: usize) -> [f32; 2] {
        let deep = mm(self.depth.fov, w, h);
        let Some(own) = self.sight.stance(None) else { return [deep, 0.3] };
        let own = mm(own.fov, w, h);
        // the further the two are apart, the further off their mean; 43 of 54 pictures of known lenses lie within it
        [(own * deep).sqrt(), (0.15 + 0.6 * (own / deep).ln().abs()).min(0.5)]
    }
}

impl Eye {
    /// The camera of picture `p` with a lens of so many millimetres.
    pub fn of(raw: &Raw, p: &Shown, mm: f32) -> Result<Eye, String> {
        // nothing says where up is: it stands level
        let up = raw.sight.stance(Some(fov(mm, p.w, p.h))).map_or([0.0, 1.0, 0.0], |s| s.up);
        Eye::with(&raw.depth, p, mm, up)
    }

    fn with(d: &Depth, p: &Shown, mm: f32, up: V3) -> Result<Eye, String> {
        let wide = fov(mm, p.w, p.h);
        let half = f64::from(wide / 2.0).to_radians().tan();
        let half = [half, half * p.h as f64 / p.w as f64];
        let mut deep = Deep { up: Some(up), ..Deep::new(d.w, d.h, d.z.clone(), Some(wide))? };
        let floor = Floor::find(&deep, half);
        // the ground in the distances and the lines of the picture tell the same thing twice; a little ground tells it badly
        let up = floor.map_or(up, |f| {
            let s = (f64::from(f.share) / 0.2).min(1.0);
            let v: V3 = std::array::from_fn(|k| s * f.up[k] + up[k]);
            let n = v.iter().map(|x| x * x).sum::<f64>().sqrt();
            v.map(|x| x / n)
        });
        deep.up = Some(up);
        let floor = floor.map(|f| f.along(&deep, half, up));
        let high = floor.map(|f| f.high as f32);
        let sky = sky(&deep, &d.sure, p, half, up, high);
        deep.z.iter_mut().zip(&sky).filter(|s| *s.1).for_each(|(z, _)| *z = f32::NAN);
        let metres = high.map_or_else(|| GUESS / middle(deep.z.clone()).unwrap_or(1.0), |h| HELD / h);
        Ok(Eye { deep, half, up, floor, metres, guess: high.is_none() })
    }

    /// How high the camera is, metres.
    pub fn high(&self) -> f32 {
        self.floor.map_or(HELD, |f| f.high as f32 * self.metres)
    }

    /// Takes the distance between two places as known: `[x0, y0, x1, y1]` from 0 to 1, and metres.
    pub fn size(&mut self, at: [f32; 4], metres: f32) -> Result<(), String> {
        self.metres = self.deep.factor([at[0], at[1]], [at[2], at[3]], metres, None)?;
        self.guess = false;
        Ok(())
    }

    /// Metres to the nearest, to the middle of the picture, and to the farthest that is no sky.
    pub fn reach(&self) -> [f32; 3] {
        let mut v: Vec<f32> = self.deep.z.iter().copied().filter(|z| z.is_finite()).collect();
        v.sort_unstable_by(f32::total_cmp);
        let rank = |q: f32| v.get(((v.len().max(1) - 1) as f32 * q) as usize).copied().unwrap_or(f32::NAN);
        let (w, h) = (self.deep.w, self.deep.h);
        let mid = (h * 2 / 5..h * 3 / 5).flat_map(|y| (w * 2 / 5..w * 3 / 5).map(move |x| y * w + x)).map(|i| self.deep.z[i]).collect();
        [rank(0.02), middle(mid).unwrap_or(f32::NAN), rank(0.98)].map(|z| z * self.metres)
    }

    /// Metres to the middle of each of the 3 x 4 fields; none where it is sky.
    pub fn fields(&self) -> [Option<f32>; 12] {
        self.deep.fields().map(|z| z.map(|z| z * self.metres))
    }

    /// Where eye level is in the picture, 0 its upper edge and 1 its lower one, and how many degrees that falls to the right.
    pub fn horizon(&self) -> [f64; 2] {
        let [r, u, a] = self.up;
        [0.5 + a / u / (2.0 * self.half[1]), (r / u).atan().to_degrees()]
    }

    /// Part of the picture that is sky.
    pub fn sky(&self) -> f32 {
        self.deep.z.iter().filter(|z| !z.is_finite()).count() as f32 / self.deep.z.len() as f32
    }
}

pub fn middle(mut v: Vec<f32>) -> Option<f32> {
    v.retain(|x| x.is_finite());
    let k = v.len().checked_sub(1)? / 2;
    Some(*v.select_nth_unstable_by(k, f32::total_cmp).1)
}

/// The network gives sky a distance as any other thing, only that it is not sure of it at all. Sky is what is over eye level, far away,
/// unsure and smooth, hangs together, and is blue, or light and over a ground that is seen. Walls and windows out of focus are all of
/// that but light: in 54 photos every sky had a lightness of 64 and more, in 40 pictures of a dark film they had 51 at most. A black
/// night looks like a dark wall and keeps its distance.
fn sky(d: &Deep, sure: &[f32], p: &Shown, half: [f64; 2], up: V3, high: Option<f32>) -> Vec<bool> {
    let (w, h) = (d.w, d.h);
    let labs = Labs::default();
    let small = p.clone().fit(w);
    let lab: Vec<[f32; 3]> = (0..w * h).map(|i| labs.of(small.px[(i / w * small.h / h).min(small.h - 1) * small.w + (i % w * small.w / w).min(small.w - 1)])).collect();
    let apart = |a: usize, b: usize| (0..3).map(|k| (lab[a][k] - lab[b][k]).powi(2)).sum::<f32>().sqrt();
    // nothing nearer is sky; without ground it is told from what is near
    let far = high.map_or_else(
        || {
            let mut z = d.z.clone();
            let k = z.len() / 10;
            1.6 * *z.select_nth_unstable_by(k, f32::total_cmp).1
        },
        |h| 6.0 * h,
    );
    // how high a pixel looks, as a sine
    let rise = |x: usize, y: usize| {
        let c = [((2 * x + 1) as f64 / w as f64 - 1.0) * half[0], (1.0 - (2 * y + 1) as f64 / h as f64) * half[1], 1.0];
        (0..3).map(|k| c[k] * up[k]).sum::<f64>() / (c[0] * c[0] + c[1] * c[1] + 1.0).sqrt()
    };
    let open: Vec<bool> = (0..w * h).map(|i| d.z[i] > far && sure.get(i).is_none_or(|s| *s < 1.1) && rise(i % w, i / w) > 0.01).collect();
    // smooth: near neighbours have its colour
    let smooth = |i: usize| {
        let (x, y) = (i % w, i / w);
        let near = [(x.saturating_sub(2), y), ((x + 2).min(w - 1), y), (x, y.saturating_sub(2)), (x, (y + 2).min(h - 1))];
        near.iter().filter(|(a, b)| apart(i, b * w + a) < 4.0).count() >= 3
    };
    let can: Vec<bool> = (0..w * h).map(|i| open[i] && smooth(i)).collect();
    let rest = middle((0..w * h).filter(|i| !can[*i]).map(|i| lab[i][0]).collect()).unwrap_or(0.0);
    let blue = |l: [f32; 3]| l[0] > 40.0 && l[1] < 3.0 && l[2] < -15.0;
    let beside = |i: usize| {
        let (x, y) = (i % w, i / w);
        [(x > 0, i.wrapping_sub(1)), (x + 1 < w, i + 1), (y > 0, i.wrapping_sub(w)), (y + 1 < h, i + w)].into_iter().filter(|b| b.0).map(|b| b.1)
    };
    let (mut on, mut seen) = (vec![false; w * h], vec![false; w * h]);
    let mut todo = vec![];
    for i in 0..w * h {
        if !can[i] || seen[i] {
            continue;
        }
        // all that hangs together with it
        seen[i] = true;
        let mut all = vec![i];
        let mut k = 0;
        while k < all.len() {
            let i = all[k];
            for j in beside(i) {
                if can[j] && !seen[j] && apart(i, j) < 3.0 {
                    seen[j] = true;
                    all.push(j);
                }
            }
            k += 1;
        }
        let mean = |f: &dyn Fn(usize) -> f32| all.iter().map(|i| f(*i)).sum::<f32>() / all.len() as f32;
        let own = std::array::from_fn(|k| mean(&|i| lab[i][k]));
        let day = blue(own) || (high.is_some() && own[0] > (rest + 3.0).max(60.0));
        if day && all.len() * 300 > w * h && mean(&|i| sure.get(i).copied().unwrap_or(1.0)) < 1.02 {
            all.iter().for_each(|i| on[*i] = true);
            todo.extend(all);
        }
    }
    // the edges of clouds are not smooth
    while let Some(i) = todo.pop() {
        for j in beside(i) {
            if open[j] && !on[j] && apart(i, j) < 6.0 && (blue(lab[j]) || lab[j][0] > (rest + 3.0).max(45.0)) {
                on[j] = true;
                todo.push(j);
            }
        }
    }
    // single dots in it are noise
    let whole: Vec<bool> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let mut n = 0;
            for b in y.saturating_sub(2)..(y + 3).min(h) {
                n += on[b * w + x.saturating_sub(2)..b * w + (x + 3).min(w)].iter().filter(|o| **o).count();
            }
            n >= 13
        })
        .collect();
    let share = whole.iter().filter(|o| **o).count() as f32 / (w * h) as f32;
    if share < 0.02 { vec![false; w * h] } else { whole }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A street: ground 1.4 under the camera (in some number), a dark house on the left 6 away, blue sky, seen by a 28 mm lens that
    /// looks up 4 degrees.
    fn street() -> (Depth, Shown, V3) {
        let (w, h) = (504, 280);
        let half = f64::from(fov(28.0, w, h) / 2.0).to_radians().tan();
        let half = [half, half * h as f64 / w as f64];
        let up = [0.0, 4f64.to_radians().cos(), 4f64.to_radians().sin()];
        let (mut z, mut px, mut sure) = (vec![], vec![], vec![]);
        for i in 0..w * h {
            let c = [((2 * (i % w) + 1) as f64 / w as f64 - 1.0) * half[0], (1.0 - (2 * (i / w) + 1) as f64 / h as f64) * half[1], 1.0];
            let down = -(0..3).map(|k| c[k] * up[k]).sum::<f64>();
            let ground = if down > 0.01 { 1.4 / down } else { 1e3 };
            let stripes = (i % w / 9 + i / w / 7) % 2 == 0;
            let (d, p) = if i % w < 150 && ground > 6.0 { (6.0, if stripes { [60, 40, 30] } else { [90, 70, 50] }) } else if down > 0.01 { (ground.min(15.0), if stripes { [110, 105, 100] } else { [130, 126, 120] }) } else { (15.0, [120, 170, 230]) };
            z.push(d as f32);
            px.push(p);
            sure.push(if d < 15.0 { 2.0 } else { 1.0 });
        }
        (Depth { w, h, sure, z, fov: 60.0 }, Shown { w, h, px }, up)
    }

    #[test]
    fn a_street_has_its_ground_its_sky_and_its_metres() {
        let (d, p, up) = street();
        let mut e = Eye::with(&d, &p, 28.0, up).unwrap();
        let f = e.floor.unwrap();
        assert!((f.high - 1.4).abs() < 0.03 && (e.high() - HELD).abs() < 1e-3, "{f:?}");
        // eye level is under the middle: the camera looks up
        let [y, roll] = e.horizon();
        assert!((y - 0.597).abs() < 0.01 && roll.abs() < 0.3, "{y} {roll}");
        assert!((0.3..0.45).contains(&e.sky()), "{}", e.sky());
        let v = e.fields();
        assert!(v[3].is_none() && v[2].is_none() && (v[0].unwrap() - 6.0 * HELD / 1.4).abs() < 0.2, "{v:?}");
        // the house is said to be 12 m away
        e.size([0.1, 0.1, 0.1, 0.4], 0.3 * 280.0 / 504.0 * 2.0 * 12.0 * e.half[0] as f32).unwrap();
        assert!((e.fields()[0].unwrap() - 12.0).abs() < 0.1 && (e.high() - 2.8).abs() < 0.1, "{:?} {}", e.fields()[0], e.high());
    }

    #[test]
    fn a_smooth_ceiling_is_no_sky() {
        let (mut d, p, up) = street();
        // the blue is a ceiling 2.5 away
        d.z.iter_mut().zip(&p.px).filter(|x| *x.1 == [120, 170, 230]).for_each(|(z, _)| *z = 2.5);
        assert_eq!(Eye::with(&d, &p, 28.0, up).unwrap().sky(), 0.0);
        // far away, but the network knows it well: a painted wall
        let (mut d, _, _) = street();
        d.sure.fill(1.3);
        assert_eq!(Eye::with(&d, &p, 28.0, up).unwrap().sky(), 0.0);
    }

    #[test]
    fn a_wall_out_of_focus_is_no_sky() {
        let (d, p, up) = street();
        // over the same street, and in a picture that shows no ground
        let both = |c: [u8; 3]| {
            let px = (0..p.px.len()).map(|i| if d.z[i] == 15.0 && d.sure[i] == 1.0 { c } else { p.px[i] }).collect();
            let p = Shown { px, ..p };
            let e = Eye::with(&d, &p, 28.0, up).unwrap();
            let all = sky(&Deep::new(d.w, d.h, d.z.clone(), None).unwrap(), &d.sure, &p, e.half, up, None);
            [e.sky() > 0.3, all.iter().any(|s| *s)]
        };
        assert_eq!(both([120, 170, 230]), [true, true]);
        // clouds, or a white wall
        assert_eq!(both([200, 202, 205]), [true, false]);
        // a wood, a brown wall, a window in the evening, black
        for c in [[34, 39, 30], [101, 62, 41], [66, 58, 150], [9, 10, 16]] {
            assert_eq!(both(c), [false, false], "{c:?}");
        }
    }

    #[test]
    fn millimetres_and_degrees() {
        assert!((fov(50.0, 1920, 1080) - 39.6).abs() < 0.1 && (mm(39.6, 1920, 1080) - 50.0).abs() < 0.1);
        // upright: the long side has the 36 mm
        assert!((fov(50.0, 1080, 1920) - 22.9).abs() < 0.2 && (mm(fov(35.0, 1080, 1920), 1080, 1920) - 35.0).abs() < 1e-3);
    }
}

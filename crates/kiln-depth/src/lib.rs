// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! What one real picture says about the camera that took it: how far everything stands, which lens it was, and how it was tilted.
//!
//! Two free networks answer that on the processor. Depth: Depth Anything 3, the base size (ByteDance, Apache-2.0; its large sizes are
//! not free for all uses and are not used). Lens and tilt: GeoCalib (ETH Zurich; weights CC BY 4.0), which says for every pixel where up
//! is and how high it looks; the lens and the tilt that explain this best are fitted here ([`lens`]).
//!
//! Nothing of it comes with Kiln. The first use fetches the files once, each checked by its sha256 ([`get`]); ONNX Runtime (MIT) is
//! loaded while Kiln runs ([`ort`]).
pub mod get;
pub mod lens;
pub mod ort;

use rayon::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

/// A picture, sRGB as it is shown, row by row from the top.
#[derive(Clone, Copy, Debug)]
pub struct Rgb<'a> {
    pub w: usize,
    pub h: usize,
    pub px: &'a [[u8; 3]],
}

/// Distances along the view, row by row from the top. Their proportions are good, their size is only a guess.
#[derive(Clone, Debug, PartialEq)]
pub struct Depth {
    pub w: usize,
    pub h: usize,
    pub z: Vec<f32>,
    /// How sure the network is of each: from 1, not at all, upwards.
    pub sure: Vec<f32>,
    /// How wide it takes the picture to be, degrees.
    pub fov: f32,
}

impl Depth {
    /// All of it as numbers, to be kept in a file, and back.
    pub fn numbers(&self) -> Vec<f32> {
        [self.w as f32, self.h as f32, self.fov].iter().chain(&self.z).chain(&self.sure).copied().collect()
    }

    pub fn of(v: &[f32]) -> Option<Depth> {
        let (head, v) = v.split_first_chunk::<3>()?;
        let (w, h) = (head[0] as usize, head[1] as usize);
        let (z, sure) = v.split_at_checked(w * h).filter(|v| v.0.len() == v.1.len())?;
        Some(Depth { w, h, z: z.to_vec(), sure: sure.to_vec(), fov: head[2] })
    }
}

/// What GeoCalib saw in a picture: lens and tilt are fitted to it, as often as wanted.
#[derive(Clone, Debug, PartialEq)]
pub struct Sight {
    field: lens::Field,
    /// Half the width of the whole picture in samples of the field.
    wide: f32,
}

impl Sight {
    /// All of it as numbers, to be kept in a file, and back.
    pub fn numbers(&self) -> Vec<f32> {
        let f = &self.field;
        [f.w as f32, f.h as f32, self.wide].iter().chain(f.up.as_flattened()).chain(&f.upc).chain(&f.lat).chain(&f.latc).copied().collect()
    }

    pub fn of(v: &[f32]) -> Option<Sight> {
        let (head, v) = v.split_first_chunk::<3>()?;
        let (w, h) = (head[0] as usize, head[1] as usize);
        let n = w * h;
        if n == 0 || v.len() != 5 * n {
            return None;
        }
        let part = |k: usize| v[k * n..(k + 1) * n].to_vec();
        Some(Sight { field: lens::Field { w, h, up: v[..2 * n].as_chunks::<2>().0.to_vec(), upc: part(2), lat: part(3), latc: part(4) }, wide: head[2] })
    }

    /// Lens and tilt; with `fov` (degrees wide) only the tilt.
    pub fn stance(&self, fov: Option<f32>) -> Option<Stance> {
        let wide = f64::from(self.wide);
        let f = fov.map(|a| wide / (f64::from(a) / 2.0).to_radians().tan());
        let s = lens::fit(&self.field, f)?;
        Some(Stance { fov: (2.0 * (wide / s.f).atan().to_degrees()) as f32, up: s.up() })
    }
}

/// How the camera stood.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stance {
    /// Degrees the picture is wide.
    pub fov: f32,
    /// Up, in the camera's right, up and ahead.
    pub up: [f64; 3],
}

/// Both networks, ready to be asked.
pub struct Nets {
    depth: ort::Net,
    stance: ort::Net,
}

/// Longer side of the picture the depth network sees, and the size of its patches.
const SIDE: usize = 504;
const PATCH: usize = 14;
/// Shorter side of what GeoCalib sees, and what both sides are a multiple of.
const SHORT: usize = 320;
const STEP: usize = 32;
/// So many pixels both ways of what it says become one sample.
const CELL: usize = 8;

/// `job(0)` to `job(n - 1)`, `many` at a time; what they give in this order, or the first error.
fn abreast<T: Send>(n: usize, many: usize, job: &(dyn Fn(usize) -> Result<T, String> + Sync)) -> Result<Vec<T>, String> {
    let (next, got) = (AtomicUsize::new(0), Mutex::new(Vec::with_capacity(n)));
    let work = || loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        if i >= n {
            return Ok(());
        }
        match job(i) {
            Ok(x) => got.lock().unwrap_or_else(PoisonError::into_inner).push((i, x)),
            Err(e) => {
                next.store(n, Ordering::Relaxed);
                return Err(e);
            }
        }
    };
    std::thread::scope(|s| {
        let all: Vec<_> = (0..many.min(n)).map(|_| s.spawn(work)).collect();
        all.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("a thread of the networks stopped".into()))).collect::<Result<Vec<()>, String>>()
    })?;
    let mut got = got.into_inner().unwrap_or_else(PoisonError::into_inner);
    got.sort_unstable_by_key(|x| x.0);
    Ok(got.into_iter().map(|x| x.1).collect())
}

impl Nets {
    /// Opens both; their files are there ([`get::fetch`]).
    pub fn open() -> Result<Nets, String> {
        let one = |what| get::here(what).and_then(|(lib, model)| ort::Net::open(&lib, &model));
        let (depth, stance) = rayon::join(|| one(get::What::Depth), || one(get::What::Stance));
        Ok(Nets { depth: depth?, stance: stance? })
    }

    /// What both say about each picture. Some are asked at a time: that is much faster than one after the other with all threads, and
    /// takes some 200 MB more for each. `say`: called with how many pictures are done.
    pub fn both(&self, all: &[Rgb], say: &(dyn Fn(usize) + Sync)) -> Result<Vec<(Depth, Sight)>, String> {
        enum One {
            Depth(Depth),
            Sight(Sight),
        }
        let done = AtomicUsize::new(0);
        let many = std::thread::available_parallelism().map_or(2, |n| n.get() / 3).clamp(2, 4);
        let mut said = abreast(2 * all.len(), many, &|i| {
            let p = all[i / 2];
            let one = if i % 2 == 0 { One::Depth(self.depth(p)?) } else { One::Sight(self.sight(p)?) };
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            if n.is_multiple_of(2) {
                say(n / 2);
            }
            Ok(one)
        })?
        .into_iter();
        let mut out = Vec::with_capacity(all.len());
        while let (Some(One::Depth(d)), Some(One::Sight(s))) = (said.next(), said.next()) {
            out.push((d, s));
        }
        Ok(out)
    }

    pub fn depth(&self, p: Rgb) -> Result<Depth, String> {
        let k = SIDE as f64 / p.w.max(p.h) as f64;
        let [w, h] = [p.w, p.h].map(|n| ((n as f64 * k / PATCH as f64).round() as usize).max(1) * PATCH);
        let small = resize(p, w, h);
        let mut x = vec![0.0f32; 3 * w * h];
        for (c, plane) in x.chunks_exact_mut(w * h).enumerate() {
            let (mean, wide) = ([0.485, 0.456, 0.406][c], [0.229, 0.224, 0.225][c]);
            plane.iter_mut().zip(&small).for_each(|(v, s)| *v = (s[c] - mean) / wide);
        }
        let r = self.depth.run("pixel_values", &[1, 1, 3, h as i64, w as i64], &mut x, &["predicted_depth", "confidence", "intrinsics"])?;
        let [z, sure, lens] = <[ort::Tensor; 3]>::try_from(r).map_err(|_| "the depth network gave no answer")?;
        let fov = 2.0 * (w as f32 / 2.0 / lens.v.first().copied().unwrap_or(1.0).max(1.0)).atan().to_degrees();
        if z.v.len() != w * h || sure.v.len() != w * h {
            return Err(format!("the depth network answered with {:?}", z.shape));
        }
        Ok(Depth { w, h, z: z.v, sure: sure.v, fov })
    }

    /// Where up is and how high each pixel looks.
    pub fn sight(&self, p: Rgb) -> Result<Sight, String> {
        let k = SHORT as f64 / p.w.min(p.h) as f64;
        let [full, high] = [p.w, p.h].map(|n| ((n as f64 * k).round() as usize).max(STEP));
        let all = resize(p, full, high);
        let (w, h) = (full / STEP * STEP, high / STEP * STEP);
        let (x0, y0) = ((full - w) / 2, (high - h) / 2);
        let mut x = Vec::with_capacity(3 * w * h);
        for c in 0..3 {
            for y in y0..y0 + h {
                x.extend(all[y * full + x0..][..w].iter().map(|s| s[c]));
            }
        }
        let r = self.stance.run("image", &[1, 3, h as i64, w as i64], &mut x, &["up", "upc", "lat", "latc"])?;
        let [up, upc, lat, latc] = <[ort::Tensor; 4]>::try_from(r).map_err(|_| "GeoCalib gave no answer")?;
        let n = w * h;
        if up.v.len() != 2 * n || upc.v.len() != n || lat.v.len() != n || latc.v.len() != n {
            return Err(format!("GeoCalib answered with {:?}", up.shape));
        }
        // the mean of each cell, what is sure counts most
        let (cw, ch) = (w / CELL, h / CELL);
        let mean = |of: &dyn Fn(usize) -> f32, sure: &[f32], i: usize| {
            let (mut s, mut all) = (0.0, 0.0);
            for k in 0..CELL * CELL {
                let p = (i / cw * CELL + k / CELL) * w + i % cw * CELL + k % CELL;
                s += of(p) * sure[p].max(0.0);
                all += sure[p].max(0.0);
            }
            (s / all.max(1e-6), all / (CELL * CELL) as f32)
        };
        let cells = 0..cw * ch;
        let (lat, latc) = cells.clone().map(|i| mean(&|p| lat.v[p], &latc.v, i)).unzip();
        let (up, upc) = cells
            .map(|i| {
                let (a, sure) = mean(&|p| up.v[p], &upc.v, i);
                let b = mean(&|p| up.v[n + p], &upc.v, i).0;
                let long = a.hypot(b).max(1e-6);
                ([a / long, b / long], sure)
            })
            .unzip();
        Ok(Sight { field: lens::Field { w: cw, h: ch, up, upc, lat, latc }, wide: full as f32 / 2.0 / CELL as f32 })
    }
}

/// What each of `to` pixels is made of: the first pixel of the `from` ones, and their weights.
fn parts(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let s = from as f32 / to as f32;
    (0..to)
        .map(|i| {
            if s <= 1.0 {
                // larger: between the two nearest
                let x = ((i as f32 + 0.5) * s - 0.5).clamp(0.0, from as f32 - 1.0);
                let k = (x as usize).min(from.saturating_sub(2));
                return (k, if from > 1 { vec![1.0 - (x - k as f32), x - k as f32] } else { vec![1.0] });
            }
            let (a, b) = (i as f32 * s, ((i + 1) as f32 * s).min(from as f32));
            let (first, last) = (a as usize, (b.ceil() as usize).min(from));
            let v: Vec<f32> = (first..last).map(|k| (b.min(k as f32 + 1.0) - a.max(k as f32)).max(0.0)).collect();
            let sum: f32 = v.iter().sum();
            (first, v.into_iter().map(|x| x / sum).collect())
        })
        .collect()
}

/// At exactly this size, 0..1: each pixel the mean of those it stands for.
fn resize(p: Rgb, w: usize, h: usize) -> Vec<[f32; 3]> {
    let (xs, ys) = (parts(p.w, w), parts(p.h, h));
    let rows: Vec<Vec<[f32; 3]>> = (0..p.h)
        .into_par_iter()
        .map(|y| {
            let row = &p.px[y * p.w..(y + 1) * p.w];
            let one = |(a, v): &(usize, Vec<f32>)| {
                let mut s = [0.0f32; 3];
                v.iter().zip(&row[*a..]).for_each(|(t, c)| (0..3).for_each(|k| s[k] += t * f32::from(c[k])));
                s.map(|x| x / 255.0)
            };
            xs.iter().map(one).collect()
        })
        .collect();
    let mut out = vec![[0.0f32; 3]; w * h];
    out.par_chunks_mut(w).zip(&ys).for_each(|(to, (a, v))| {
        for (t, row) in v.iter().zip(&rows[*a..]) {
            to.iter_mut().zip(row).for_each(|(s, c)| (0..3).for_each(|k| s[k] += t * c[k]));
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_networks_said_comes_back_from_its_numbers() {
        let d = Depth { w: 3, h: 2, z: vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.5], sure: vec![1.1; 6], fov: 61.5 };
        assert_eq!(Depth::of(&d.numbers()), Some(d.clone()));
        assert!(Depth::of(&d.numbers()[..9]).is_none());
        let field = lens::Field { w: 2, h: 2, up: vec![[0.0, -1.0]; 4], upc: vec![0.5; 4], lat: vec![0.1, 0.1, -0.1, -0.1], latc: vec![0.4; 4] };
        let s = Sight { field, wide: 1.25 };
        assert_eq!(Sight::of(&s.numbers()), Some(s.clone()));
        assert!(Sight::of(&s.numbers()[..20]).is_none() && Sight::of(&[]).is_none());
    }

    #[test]
    fn jobs_side_by_side_answer_in_their_order_and_an_error_ends_them() {
        let most = AtomicUsize::new(0);
        let now = AtomicUsize::new(0);
        let v = abreast(20, 3, &|i| {
            most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis((20 - i as u64) % 5));
            now.fetch_sub(1, Ordering::SeqCst);
            Ok(i * i)
        });
        assert_eq!(v, Ok((0..20).map(|i| i * i).collect()));
        assert!(most.into_inner() <= 3);
        let asked = AtomicUsize::new(0);
        let v: Result<Vec<usize>, String> = abreast(1000, 2, &|i| {
            asked.fetch_add(1, Ordering::SeqCst);
            if i == 3 { Err("no".into()) } else { Ok(i) }
        });
        assert!(v == Err("no".into()) && asked.into_inner() < 1000);
        assert_eq!(abreast(0, 4, &|_| Ok(0)), Ok(vec![]));
    }

    #[test]
    fn a_picture_keeps_its_mean_and_its_places_at_any_size() {
        let (w, h) = (37, 23);
        let px: Vec<[u8; 3]> = (0..w * h).map(|i| [(i % w * 6) as u8, (i / w * 11) as u8, 200]).collect();
        let p = Rgb { w, h, px: &px };
        let mean = |v: &[[f32; 3]], k: usize| v.iter().map(|c| c[k]).sum::<f32>() / v.len() as f32;
        for (a, b) in [(14, 14), (28, 14), (70, 56)] {
            let s = resize(p, a, b);
            assert_eq!(s.len(), a * b);
            assert!((mean(&s, 0) - 108.0 / 255.0).abs() < 0.003 && (mean(&s, 1) - 121.0 / 255.0).abs() < 0.004, "{a}x{b}: {} {}", mean(&s, 0), mean(&s, 1));
            assert!((s[0][2] - 200.0 / 255.0).abs() < 1e-5 && s[0][0] < s[a - 1][0] && s[0][1] < s[a * b - 1][1]);
        }
    }
}

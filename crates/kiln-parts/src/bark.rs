//! Bark as a picture: colour and slopes of one height, by species. The picture repeats without a seam both ways and
//! covers [`METRES`] of trunk, grain up. All from our own rules; how light the bark is on average is measured.
use crate::feather::{mix, mix3, ss, P3};
use crate::params::{fnv1a_hex, Params};
use crate::PartError;
use std::path::Path;

/// Metres of trunk that one bark picture covers, across and up.
pub const METRES: f64 = 1.5;
/// Texels across the colours, and across the slopes.
const SIZE: usize = 1024;
const SLOPES: usize = 512;

/// Whose bark.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Oak,
    Birch,
    Fir,
}

impl Kind {
    /// The bark picture a part has on its slot `bark`.
    pub(crate) fn of(part: &str, p: &Params) -> Option<Kind> {
        match part {
            "tree" | "trunk" => Some(match p.s("kind") {
                "birch" => Kind::Birch,
                "fir" => Kind::Fir,
                _ => Kind::Oak,
            }),
            "bush" => Some(Kind::Oak),
            _ => None,
        }
    }

    /// Name of its material.
    pub(crate) fn mat(self) -> &'static str {
        match self {
            Kind::Oak => "oak_bark",
            Kind::Birch => "birch_bark",
            Kind::Fir => "fir_bark",
        }
    }

    /// Mean colour, linear, thrown back by the whole trunk. Oak: *Quercus crispula* in fig. 4 of the metadata of
    /// ERDP-2013-02 (Noda and others 2014, Ecological Research 29, 111). Birch and spruce: fig. 3 of Juola, Hovi and
    /// Rautiainen 2020, Silva Fennica 54(4) 10331. Only the numbers are used.
    pub(crate) fn mean(self) -> P3 {
        match self {
            Kind::Oak => [0.201, 0.178, 0.117],
            Kind::Birch => [0.423, 0.350, 0.234],
            Kind::Fir => [0.177, 0.115, 0.073],
        }
    }

    /// Metres from the lowest to the highest place.
    pub(crate) fn depth(self) -> f64 {
        match self {
            Kind::Oak => 0.017,
            Kind::Birch => 0.0035,
            Kind::Fir => 0.007,
        }
    }

    /// Height 0 to 1 at a place of the picture, `v` down.
    pub(crate) fn height(self, u: f64, v: f64) -> f64 {
        self.at(u, v).0
    }

    /// Height 0 to 1 and linear colour at a place of the picture, `v` down.
    fn at(self, u: f64, v: f64) -> (f64, P3) {
        let n = |nx: u32, ny: u32, s: u64| noise(u * f64::from(nx), v * f64::from(ny), nx, ny, s);
        let scale = |c: P3, k: f64| c.map(|x| x * k);
        match self {
            Kind::Oak => {
                // long ridges that run together, furrows between them, finer ones along them and short breaks across
                let w = n(12, 4, 1) * 0.8 + n(30, 12, 2) * 0.35 + n(90, 60, 14) * 0.13;
                let c = cell(u * 34.0 + w, v * 7.0 + 0.6 * n(24, 7, 3), 34, 7, 4);
                let f = ss(0.03, 0.46 + 0.20 * n(18, 8, 5), c.next - c.near);
                // where one ridge ends above another there is only a notch
                let f = 1.0 - (1.0 - f) * mix(1.0, 0.45, ss(0.45, 0.85, c.end));
                let y = v * 10.0 + 0.3 * n(30, 15, 6);
                let along = ss(0.0, 0.20, noise(u * 51.0 + w * 1.7, y, 51, 10, 7).abs());
                let y = v * 38.0 + 2.0 * n(30, 15, 9);
                let across = ss(0.0, 0.13, noise(u * 39.0 + w, y, 39, 38, 8).abs());
                let g = n(180, 38, 10) * 0.5 + n(375, 112, 11) * 0.5;
                let h = f * (0.62 + 0.38 * along) * (0.84 + 0.16 * across) * (0.8 + 0.2 * c.id);
                let h = (h + 0.08 * g * h).clamp(0.0, 1.0);
                let c = mix3([0.050, 0.038, 0.028], [0.26, 0.225, 0.17], h.powf(1.2));
                let lichen = ss(0.1, 0.6, n(9, 4, 12) * 0.6 + n(21, 9, 13) * 0.4);
                let c = mix3(c, [0.27, 0.275, 0.20], 0.30 * lichen * h);
                (h, scale(c, 1.0 + 0.16 * g))
            }
            Kind::Fir => {
                // scales of two sizes, each at its own height, their lower edge standing off
                let w = 0.5 * n(21, 15, 1) + 0.2 * n(60, 45, 8);
                let a = cell(u * 39.0 + w, v * 30.0 + 0.5 * n(21, 15, 2), 39, 30, 3);
                let b = cell(u * 72.0 + 1.4 * w, v * 58.0, 72, 58, 7);
                let edge = 0.10 + 0.10 * ss(-0.5, 0.5, n(30, 22, 4));
                let big = ss(0.0, edge, a.next - a.near);
                let small = ss(0.0, 0.12, b.next - b.near);
                let lift = (0.5 + a.dy * 0.8 + 0.25 * a.dx).clamp(0.0, 1.0);
                let lift_b = (0.5 + b.dy * 0.8).clamp(0.0, 1.0);
                let g = n(195, 98, 9) * 0.6 + n(375, 225, 14) * 0.4;
                let h = (0.10 + 0.46 * a.id + 0.30 * lift) * (0.55 + 0.45 * big)
                    + 0.16 * b.id * small * lift_b;
                let h = (h + 0.05 * g).clamp(0.0, 1.0);
                let c = mix3([0.05, 0.03, 0.02], [0.25, 0.18, 0.13], (h * 1.15).min(1.0));
                let grey = ss(-0.1, 0.6, n(9, 5, 11) * 0.6 + n(22, 14, 12) * 0.4);
                let c = mix3(c, [0.25, 0.225, 0.19], 0.6 * grey * ss(0.2, 0.6, h));
                (
                    h,
                    scale(c, (0.75 + 0.35 * b.id + 0.15 * a.id) * (1.0 + 0.14 * g)),
                )
            }
            Kind::Birch => {
                // dark pores that lie across, black scars where branches were
                let x = u * 10.0 + 0.6 * n(14, 30, 1);
                let long = ss(0.52, 0.70, noise(x, v * 112.0, 10, 112, 2));
                let y = v * 195.0 + 0.5 * n(22, 45, 3);
                let short = 0.8 * ss(0.66, 0.84, noise(u * 22.0, y, 22, 195, 4));
                let bar = long.max(short);
                let c = cell(u * 5.0, v * 5.0, 5, 5, 21);
                let has = if c.id > 0.68 { 1.0 } else { 0.0 };
                // none like another
                let size = mix(0.55, 1.5, (c.id * 37.0).fract());
                let r =
                    c.dx.hypot(c.dy * mix(1.2, 2.4, (c.id * 91.0).fract()) + 0.5 * c.dx.abs());
                let r = r / size + 0.09 * n(45, 45, 22) + 0.05 * n(120, 120, 25);
                let scar = (1.0 - ss(0.10, 0.20, r)) * has;
                let x = u * 24.0 + 0.6 * n(30, 30, 24);
                let crack = 1.0 - ss(0.02, 0.10, noise(x, v * 15.0, 24, 15, 23).abs());
                let crack = crack * (1.0 - ss(0.20, 0.35, r)) * has;
                let dark = (bar * 0.85).max(scar).max(crack * 0.9);
                let band = n(4, 12, 5) * 0.5 + n(8, 34, 6) * 0.5;
                let g = n(255, 90, 9);
                let c = mix3(
                    [0.62, 0.565, 0.485],
                    [0.50, 0.41, 0.31],
                    0.8 * ss(-0.1, 0.7, band),
                );
                let c = mix3(c, [0.07, 0.058, 0.05], dark);
                let h = 0.75 - 0.35 * bar - 0.4 * scar.max(crack) + 0.05 * g + 0.08 * band;
                (h.clamp(0.0, 1.0), scale(c, 1.0 + 0.05 * g))
            }
        }
    }

    /// Its colours (sRGB) and slopes, 8 bits, three values a texel.
    pub(crate) fn pictures(self) -> [(usize, Vec<u8>); 2] {
        let at = |i: usize| (i as f64 + 0.5) / SIZE as f64;
        let rows =
            SIZE.div_ceil(std::thread::available_parallelism().map_or(1, |n| n.get().min(8)));
        let mut all = vec![(0.0, [0.0; 3]); SIZE * SIZE];
        std::thread::scope(|s| {
            for (k, part) in all.chunks_mut(rows * SIZE).enumerate() {
                s.spawn(move || {
                    for (i, t) in part.iter_mut().enumerate() {
                        *t = self.at(at(i % SIZE), at(k * rows + i / SIZE));
                    }
                });
            }
        });
        let mut k = [1.0; 3];
        if self != Kind::Birch {
            // birch: the mean holds for a trunk with its dark foot, and that is in the shape
            let sum = all
                .iter()
                .fold([0.0; 3], |s, t| [0, 1, 2].map(|i| s[i] + t.1[i]));
            k = [0, 1, 2].map(|i| self.mean()[i] * all.len() as f64 / sum[i]);
        }
        let byte = |x: f64| (x * 255.0).round().clamp(0.0, 255.0) as u8;
        let colour = all
            .iter()
            .flat_map(|t| [0, 1, 2].map(|i| byte(srgb(t.1[i] * k[i]))))
            .collect();
        let step = SIZE / SLOPES;
        let low = |x: usize, y: usize| {
            let (x, y) = (x % SLOPES * step, y % SLOPES * step);
            let sum: f64 = (0..step * step)
                .map(|i| all[(y + i / step) * SIZE + x + i % step].0)
                .sum();
            sum / (step * step) as f64
        };
        let rise = self.depth() * SLOPES as f64 / METRES / 2.0;
        let mut slopes = Vec::with_capacity(SLOPES * SLOPES * 3);
        for y in 0..SLOPES {
            for x in 0..SLOPES {
                let d = [
                    (low(x + SLOPES - 1, y) - low(x + 1, y)) * rise,
                    (low(x, y + 1) - low(x, y + SLOPES - 1)) * rise,
                ];
                let l = (d[0] * d[0] + d[1] * d[1] + 1.0).sqrt();
                slopes.extend([d[0] / l, d[1] / l, 1.0 / l].map(|x| byte(x * 0.5 + 0.5)));
            }
        }
        [(SIZE, colour), (SLOPES, slopes)]
    }

    /// Its colours and slopes as png files.
    pub(crate) fn files(self) -> Result<[Vec<u8>; 2], PartError> {
        let [a, b] = self.pictures();
        Ok([
            png(a.0, png::ColorType::Rgb, &a.1)?,
            png(b.0, png::ColorType::Rgb, &b.1)?,
        ])
    }

    /// The files of its colours and slopes in the project, written when they are not there.
    pub(crate) fn ensure(self, project: &Path) -> Result<[String; 2], PartError> {
        let name = self.mat().trim_end_matches("_bark");
        let base = format!(
            "{}/bark-{name}-{}",
            crate::PARTS_DIR,
            fnv1a_hex(&format!("{} {name}", crate::GEN_VERSION))
        );
        let rel = [format!("{base}.png"), format!("{base}-n.png")];
        let there = |r: &String| std::fs::metadata(project.join(r)).is_ok_and(|m| m.len() > 0);
        if !rel.iter().all(there) {
            for (r, (n, px)) in rel.iter().zip(self.pictures()) {
                crate::write_atomic(&project.join(r), &png(n, png::ColorType::Rgb, &px)?)?;
            }
        }
        Ok(rel)
    }
}

/// A square picture with 8 bits a channel.
pub(crate) fn png(n: usize, kind: png::ColorType, px: &[u8]) -> Result<Vec<u8>, PartError> {
    let e = |e: png::EncodingError| PartError::new("export", e.to_string(), "");
    let mut out = vec![];
    let mut p = png::Encoder::new(&mut out, n as u32, n as u32);
    p.set_color(kind);
    p.set_depth(png::BitDepth::Eight);
    let mut w = p.write_header().map_err(e)?;
    w.write_image_data(px).map_err(e)?;
    w.finish().map_err(e)?;
    Ok(out)
}

pub(crate) fn srgb(x: f64) -> f64 {
    if x < 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// 0 to 1 for a corner of a net that is `nx` by `ny` and begins again.
fn draw(x: i64, y: i64, nx: u32, ny: u32, seed: u64) -> f64 {
    let (x, y) = (
        x.rem_euclid(nx.into()) as u64,
        y.rem_euclid(ny.into()) as u64,
    );
    let h = x
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .wrapping_add(y.wrapping_mul(0xc2b2_ae3d_27d4_eb4f))
        ^ (seed * 7919 + 13);
    let h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((h ^ (h >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

/// Smooth noise, -1 to 1, that begins again after `nx` and `ny`.
fn noise(x: f64, y: f64, nx: u32, ny: u32, seed: u64) -> f64 {
    let (i, j) = (x.floor(), y.floor());
    let [s, t] = [x - i, y - j].map(|t| t * t * (3.0 - 2.0 * t));
    let at = |a, b| draw(i as i64 + a, j as i64 + b, nx, ny, seed) * 2.0 - 1.0;
    mix(mix(at(0, 0), at(1, 0), s), mix(at(0, 1), at(1, 1), s), t)
}

/// The cell a place is in: how far its point is and the next one, its own number, and the way from its point.
struct Cell {
    near: f64,
    next: f64,
    id: f64,
    dx: f64,
    dy: f64,
    /// 1 where the next cell lies above or below, 0 where it lies beside.
    end: f64,
}

fn cell(x: f64, y: f64, nx: u32, ny: u32, seed: u64) -> Cell {
    let (i, j) = (x.floor(), y.floor());
    let mut c = Cell {
        near: 9.0,
        next: 9.0,
        id: 0.0,
        dx: 0.0,
        dy: 0.0,
        end: 0.0,
    };
    let mut other = [0.0; 2];
    for a in -1..=1 {
        for b in -1..=1 {
            let (p, q) = (i as i64 + a, j as i64 + b);
            let own = |k| draw(p, q, nx, ny, seed + k);
            let dx = x - (p as f64 + 0.5 + 0.95 * (own(0) - 0.5));
            let dy = y - (q as f64 + 0.5 + 0.95 * (own(1) - 0.5));
            let d = dx.hypot(dy);
            if d < c.near {
                other = [c.dx, c.dy];
                (c.next, c.near, c.id, c.dx, c.dy) = (c.near, d, own(2), dx, dy);
            } else if d < c.next {
                other = [dx, dy];
                c.next = d;
            }
        }
    }
    let to = [c.dx - other[0], c.dy - other[1]];
    c.end = to[1].abs() / to[0].hypot(to[1]).max(1e-9);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bark_repeats_and_is_as_light_as_measured() {
        for kind in [Kind::Oak, Kind::Birch, Kind::Fir] {
            let [(n, c), (m, s)] = kind.pictures();
            assert_eq!((c.len(), s.len()), (n * n * 3, m * m * 3));
            // the step from one copy to the next is no larger than one inside
            let step = |i: usize, j: usize| -> f64 {
                (0..n * 3)
                    .map(|k| {
                        let (a, b) = (c[i * n * 3 + k], c[j * n * 3 + k]);
                        f64::from(a.abs_diff(b))
                    })
                    .sum()
            };
            let across = |i: usize, j: usize| -> f64 {
                (0..n)
                    .map(|y| f64::from(c[(y * n + i) * 3].abs_diff(c[(y * n + j) * 3])))
                    .sum()
            };
            let inside = |f: &dyn Fn(usize, usize) -> f64| {
                (1..n / 8).map(|k| f(k * 8 - 1, k * 8)).fold(0.0, f64::max)
            };
            assert!(step(n - 1, 0) <= inside(&step) * 1.1, "{kind:?}");
            assert!(across(n - 1, 0) <= inside(&across) * 1.1, "{kind:?}");
            let lin = |k: usize| {
                let v = c.iter().skip(k).step_by(3);
                v.map(|x| f64::from(crate::build::srgb_to_linear(f32::from(*x) / 255.0)))
                    .sum::<f64>()
                    / (n * n) as f64
            };
            let mean = [0, 1, 2].map(lin);
            for (a, b) in mean.iter().zip(kind.mean()) {
                let most = if kind == Kind::Birch { 2.0 } else { 1.03 };
                assert!((0.97..most).contains(&(a / b)), "{kind:?} {mean:?}");
            }
        }
    }
}

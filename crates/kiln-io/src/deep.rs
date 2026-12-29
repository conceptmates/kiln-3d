// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! How far away things stand in a real picture, from a depth picture that `kiln ref` or another program made (MoGe, Depth Pro, a phone,
//! ..), and what a render does otherwise.
//!
//! Such depth has the right proportions and often the wrong size: a squirrel's view comes out several times too large. So
//! [`Deep::text`] gives proportions, and a comparison first takes the one factor out that fits best.
use crate::seen::place;
use std::path::Path;

/// Distances along the view, row by row from the top; `NaN` where there is nothing, as sky.
#[derive(Clone, Debug)]
pub struct Deep {
    pub w: usize,
    pub h: usize,
    pub z: Vec<f32>,
    /// Degrees the picture is wide, if the file says it.
    pub fov: Option<f32>,
    /// Up in the camera's right, up and ahead, if the file says it (`kiln ref` writes it).
    pub up: Option<[f64; 3]>,
}

/// A distance over this is sky: the renderer writes 1e10 where nothing is.
const SKY: f32 = 1e9;

impl Deep {
    pub fn new(w: usize, h: usize, z: Vec<f32>, fov: Option<f32>) -> Result<Deep, String> {
        if w < 16 || h < 9 || z.len() != w * h {
            return Err(format!("{w}x{h} is no depth picture"));
        }
        let z = z.into_iter().map(|x| if x.is_finite() && x > 0.0 && x < SKY { x } else { f32::NAN }).collect();
        Ok(Deep { w, h, z, fov, up: None })
    }

    /// Reads `.npz` or `.npy` (an array `depth`, and `fovx` in degrees), a `Depth` layer of an `.exr`, or a grey PNG of 16 bits whose black
    /// and white stand for the metres `ends`; `inverse`: it holds one divided by the distance, as many programs write it.
    pub fn read(path: &Path, ends: Option<[f32; 2]>, inverse: bool) -> Result<Deep, String> {
        let name = path.display();
        let b = std::fs::read(path).map_err(|e| format!("{name}: {e}"))?;
        let said = |e: String| format!("{name}: {e}");
        match path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase().as_str() {
            "npz" => {
                let z = unzip(&b, "depth.npy").and_then(|b| npy(&b)).map_err(said)?;
                let fov = unzip(&b, "fovx.npy").and_then(|b| npy(&b)).ok().and_then(|f| f.1.first().copied()).filter(|f| (1.0..179.0).contains(f));
                let up = unzip(&b, "up.npy").and_then(|b| npy(&b)).ok().and_then(|u| <[f32; 3]>::try_from(u.1).ok()).map(|u| u.map(f64::from));
                let up = up.filter(|u| (u.iter().map(|x| x * x).sum::<f64>() - 1.0).abs() < 0.01);
                let (w, h) = size(&z.0).map_err(said)?;
                Ok(Deep { up, ..Deep::new(w, h, z.1, fov).map_err(said)? })
            }
            "npy" => {
                let z = npy(&b).map_err(said)?;
                let (w, h) = size(&z.0).map_err(said)?;
                Deep::new(w, h, z.1, None).map_err(said)
            }
            "exr" => {
                let (w, h, z) = kiln_files::layers::depth(&b).map_err(said)?;
                Deep::new(w, h, z, None).map_err(said)
            }
            _ => {
                let Some([a, z]) = ends.filter(|e| e.iter().all(|x| *x > 0.0) && e[0] != e[1]) else {
                    return Err(format!("{name}: a grey picture needs near= and far=, the metres that black and white stand for"));
                };
                let i = image::load_from_memory(&b).map_err(|e| said(e.to_string()))?;
                if !matches!(i.color(), image::ColorType::L16 | image::ColorType::La16 | image::ColorType::Rgb16 | image::ColorType::Rgba16) {
                    return Err(said("depth needs 16 bits, 8 are too coarse".into()));
                }
                let i = i.into_luma16();
                let (w, h) = (i.width() as usize, i.height() as usize);
                let of = |x: u16| {
                    let t = f32::from(x) / 65535.0;
                    if inverse { 1.0 / (1.0 / a + (1.0 / z - 1.0 / a) * t) } else { a + (z - a) * t }
                };
                Deep::new(w, h, i.into_raw().into_iter().map(of).collect(), None).map_err(said)
            }
        }
    }

    /// As an `.npz` that [`Deep::read`] takes, and numpy too: `depth`, `fovx` and `up`.
    ///
    /// ```
    /// use kiln_io::deep::Deep;
    /// let z = (0..160 * 90).map(|i| if i < 320 { f32::NAN } else { i as f32 }).collect();
    /// let d = Deep { up: Some([0.0, 0.6, 0.8]), ..Deep::new(160, 90, z, Some(54.4)).unwrap() };
    /// let f = std::env::temp_dir().join(format!("kiln-npz-{}.npz", std::process::id()));
    /// std::fs::write(&f, d.npz()).unwrap();
    /// let b = Deep::read(&f, None, false).unwrap();
    /// std::fs::remove_file(&f).unwrap();
    /// assert!(b.w == 160 && b.z[319].is_nan() && b.z[320..] == d.z[320..] && b.fov == d.fov);
    /// assert!(b.up.unwrap().iter().zip([0.0, 0.6, 0.8]).all(|(a, b)| (a - b).abs() < 1e-6));
    /// ```
    pub fn npz(&self) -> Vec<u8> {
        use std::io::Write;
        let array = |shape: String, v: &[f32]| {
            let mut head = format!("{{'descr': '<f4', 'fortran_order': False, 'shape': ({shape}), }}");
            // numpy lets the numbers begin at a multiple of 64
            head += &" ".repeat(63 - (10 + head.len()) % 64);
            head.push('\n');
            let mut b = b"\x93NUMPY\x01\x00".to_vec();
            b.extend((head.len() as u16).to_le_bytes());
            b.extend(head.as_bytes());
            b.extend(v.iter().flat_map(|x| x.to_le_bytes()));
            b
        };
        let mut files = vec![("depth.npy", array(format!("{}, {}", self.h, self.w), &self.z))];
        if let Some(f) = self.fov {
            files.push(("fovx.npy", array(String::new(), &[f])));
        }
        if let Some(u) = self.up {
            files.push(("up.npy", array("3,".into(), &u.map(|x| x as f32))));
        }
        let (mut out, mut list) = (vec![], vec![]);
        for (name, b) in &files {
            let mut crc = flate2::Crc::new();
            crc.update(b);
            let mut z = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::fast());
            // writing to memory does not fail
            let packed = z.write_all(b).and_then(|()| z.finish()).unwrap_or_default();
            let at = out.len() as u32;
            // what both lists of a zip say of a file: version, flags, deflated, 1 January 1980, sums and sizes
            let mut same = vec![20, 0, 0, 0, 8, 0, 0, 0, 33, 0];
            for n in [crc.sum(), packed.len() as u32, b.len() as u32] {
                same.extend(n.to_le_bytes());
            }
            same.extend((name.len() as u16).to_le_bytes());
            same.extend([0, 0]);
            out.extend(b"PK\x03\x04");
            out.extend(&same);
            out.extend(name.as_bytes());
            out.extend(&packed);
            list.extend(b"PK\x01\x02\x14\x00");
            list.extend(&same);
            list.extend([0u8; 10]);
            list.extend(at.to_le_bytes());
            list.extend(name.as_bytes());
        }
        let (n, at, long) = (files.len() as u16, out.len() as u32, list.len() as u32);
        out.extend(list);
        out.extend(b"PK\x05\x06\x00\x00\x00\x00");
        out.extend([n.to_le_bytes(), n.to_le_bytes()].concat());
        out.extend([long.to_le_bytes(), at.to_le_bytes()].concat());
        out.extend([0, 0]);
        out
    }

    fn at(&self, x: f32, y: f32) -> f32 {
        let i = |x: f32, n: usize| ((x * n as f32) as usize).min(n - 1);
        self.z[i(y, self.h) * self.w + i(x, self.w)]
    }

    /// In the middle of each of the 3 x 4 fields, `None` where most of it is sky.
    pub fn fields(&self) -> [Option<f32>; 12] {
        self.over(|_, z| z)
    }

    fn over(&self, f: impl Fn((f32, f32), f32) -> f32) -> [Option<f32>; 12] {
        std::array::from_fn(|k| {
            let mut v = vec![];
            let mut all = 0;
            for y in k / 4 * self.h / 3..(k / 4 + 1) * self.h / 3 {
                for x in k % 4 * self.w / 4..(k % 4 + 1) * self.w / 4 {
                    all += 1;
                    v.push(f(((x as f32 + 0.5) / self.w as f32, (y as f32 + 0.5) / self.h as f32), self.z[y * self.w + x]));
                }
            }
            v.retain(|x| x.is_finite());
            if v.len() * 2 < all { None } else { middle(v) }
        })
    }

    /// The factor that gives two places of the picture (0..1 from the top left) the true distance `metres`.
    pub fn factor(&self, a: [f32; 2], b: [f32; 2], metres: f32, fov: Option<f32>) -> Result<f32, String> {
        let fov = fov.or(self.fov).ok_or("size= needs the lens too: lens=<mm for 36 mm wide film>")?;
        let half = (fov.to_radians() / 2.0).tan();
        let p = |q: [f32; 2]| {
            let z = self.at(q[0], q[1]);
            [(2.0 * q[0] - 1.0) * half * z, (1.0 - 2.0 * q[1]) * half * z * self.h as f32 / self.w as f32, z]
        };
        let (a, b) = (p(a), p(b));
        let d = (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt();
        if d.is_finite() && d > 0.0 { Ok(metres / d) } else { Err("size=: one of the two places is sky, or both are one".into()) }
    }

    /// What stands how far, in a few lines. `metres`: the factor that makes its numbers metres; without it the nearest is 1.
    pub fn text(&self, metres: Option<f32>) -> Option<String> {
        let mut v: Vec<f32> = self.z.iter().copied().filter(|x| x.is_finite()).collect();
        v.sort_by(f32::total_cmp);
        let near = *v.get(v.len() / 50)?;
        let k = metres.unwrap_or(1.0 / near);
        let n = self.z.len() as f32;
        let share = |lo: f32, hi: f32| v.iter().filter(|x| **x >= lo * near && **x < hi * near).count() as f32 / n * 100.0;
        let unit = if metres.is_some() { " m" } else { "x" };
        let mut out = vec![format!(
            "depth: near (up to {}{unit}) {:.0}% of the picture, middle (up to {}{unit}) {:.0}%, far (to {}{unit}) {:.0}%, sky or nothing {:.0}%",
            num(3.0 * near * k), share(0.0, 3.0), num(10.0 * near * k), share(3.0, 10.0), num(v[(v.len() - 1) * 98 / 100] * k), share(10.0, f32::INFINITY),
            100.0 - v.len() as f32 / n * 100.0
        )];
        let f = self.fields().map(|x| x.map_or("sky".into(), |x| num(x * k)));
        let what = if metres.is_some() { "metres" } else { "times the nearest" };
        out.push(format!("in {what}, 3 rows from the top: {}", f.chunks(4).map(|r| r.join(" ")).collect::<Vec<_>>().join(" / ")));
        if metres.is_none() {
            out.push("only proportions are sure; size=x0,y0,x1,y1,<metres> of one thing you know makes them metres".into());
        }
        Some(out.join("\n"))
    }

    /// What `mine` does otherwise, after the one factor that fits best. `sure`: both are in true metres, no factor.
    pub fn against(&self, mine: &Deep, sure: bool) -> Vec<String> {
        // both by places in the picture: they may have different sizes
        let ratio = self.over(|(x, y), z| mine.at(x, y) / z);
        let mut all: Vec<f32> = vec![];
        let (mut sky, mut n) = (0, 0);
        for i in 0..self.z.len() {
            let (x, y) = (((i % self.w) as f32 + 0.5) / self.w as f32, ((i / self.w) as f32 + 0.5) / self.h as f32);
            let (a, b) = (self.z[i], mine.at(x, y));
            n += 1;
            sky += usize::from(a.is_finite() != b.is_finite());
            if a.is_finite() && b.is_finite() {
                all.push((b / a).ln());
            }
        }
        let Some(k) = middle(all.clone()).filter(|_| all.len() * 10 > n) else {
            return vec!["depth: hardly anything stands where the real picture has something".into()];
        };
        let k = if sure { 0.0 } else { k };
        let fits = all.iter().filter(|x| (*x - k).abs() < 1.25f32.ln()).count() as f32 / n as f32 * 100.0;
        let by = if sure { String::new() } else { format!(" (after one factor, ours are {} times its numbers)", num(k.exp())) };
        let mut out = vec![format!("depth: {fits:.0}% of the picture within 25% of the real one{by}")];
        let mut wrong: Vec<(f32, String)> = vec![];
        for (i, r) in ratio.iter().enumerate() {
            let real = self.fields()[i];
            match (r, real) {
                (Some(r), _) => {
                    let r = r / k.exp();
                    if !(0.75..=1.33).contains(&r) {
                        let t = if r > 1.0 { format!("{} {}x too far", place(i), num(r)) } else { format!("{} {}x too near", place(i), num(1.0 / r)) };
                        wrong.push((r.ln().abs(), t));
                    }
                }
                (None, Some(_)) => wrong.push((9.0, format!("{} open sky, the real one has something at {}", place(i), num(real.unwrap_or(0.0) * k.exp())))),
                (None, None) if mine.fields()[i].is_some() => wrong.push((9.0, format!("{} closed, the real one is open sky", place(i)))),
                _ => {}
            }
        }
        wrong.sort_by(|a, b| b.0.total_cmp(&a.0));
        let more = wrong.len().saturating_sub(5);
        let mut w: Vec<String> = wrong.into_iter().take(5).map(|w| w.1).collect();
        if more > 0 {
            w.push(format!("{more} more"));
        }
        if !w.is_empty() {
            out.push(format!("ours: {}", w.join(", ")));
        }
        if sky * 10 > n {
            out.push(format!("in {}% of the picture one has sky and the other not", sky * 100 / n));
        }
        out
    }
}

fn middle(mut v: Vec<f32>) -> Option<f32> {
    v.retain(|x| x.is_finite());
    let k = v.len().checked_sub(1)? / 2;
    Some(*v.select_nth_unstable_by(k, f32::total_cmp).1)
}

fn num(x: f32) -> String {
    let t = if x >= 10.0 { format!("{x:.0}") } else if x >= 1.0 { format!("{x:.1}") } else { format!("{x:.2}") };
    if t.contains('.') { t.trim_end_matches('0').trim_end_matches('.').to_string() } else { t }
}

fn size(s: &[usize]) -> Result<(usize, usize), String> {
    match s.iter().copied().filter(|n| *n != 1).collect::<Vec<_>>()[..] {
        [h, w] => Ok((w, h)),
        _ => Err(format!("an array of {s:?} is no depth picture")),
    }
}

/// Most numbers an array may have.
const MOST: usize = 64_000_000;

/// Shape and numbers of a numpy file.
fn npy(b: &[u8]) -> Result<(Vec<usize>, Vec<f32>), String> {
    let bad = || "not a numpy file that can be read".to_string();
    let b = b.strip_prefix(b"\x93NUMPY").ok_or_else(bad)?;
    let (n, at) = match b.first() {
        Some(1) => (usize::from(u16::from_le_bytes([*b.get(2).ok_or_else(bad)?, *b.get(3).ok_or_else(bad)?])), 4),
        Some(2 | 3) => (u32::from_le_bytes(*b.get(2..6).and_then(|x| x.first_chunk::<4>()).ok_or_else(bad)?) as usize, 6),
        _ => return Err(bad()),
    };
    let head = std::str::from_utf8(b.get(at..at + n).ok_or_else(bad)?).map_err(|_| bad())?;
    let b = &b[at + n..];
    let after = |k: &str| head.split_once(k).map(|x| x.1.trim_start());
    let kind = after("'descr':").and_then(|t| t.split('\'').nth(1)).ok_or_else(bad)?;
    if after("'fortran_order':").is_some_and(|t| t.starts_with("True")) {
        return Err("its columns come first (fortran order): save it row by row".into());
    }
    let shape = after("'shape':").and_then(|t| t.strip_prefix('(')).and_then(|t| t.split(')').next()).ok_or_else(bad)?;
    let shape: Vec<usize> = shape.split(',').map(str::trim).filter(|t| !t.is_empty()).map(|t| t.parse().map_err(|_| bad())).collect::<Result<_, _>>()?;
    let n = shape.iter().try_fold(1usize, |a, b| a.checked_mul(*b)).filter(|n| *n <= MOST).ok_or("too large")?;
    let read = |k: usize, f: &dyn Fn(&[u8]) -> f32| b.get(..n * k).map(|b| b.chunks_exact(k).map(f).collect::<Vec<f32>>()).ok_or_else(|| "the file ends too early".to_string());
    let v = match kind {
        "<f2" => read(2, &|b| half(u16::from_le_bytes([b[0], b[1]])))?,
        "<f4" => read(4, &|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))?,
        "<f8" => read(8, &|b| f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32)?,
        k => return Err(format!("numbers of kind {k}: save them as float32")),
    };
    Ok((shape, v))
}

/// A number of 16 bits (IEEE 754).
fn half(x: u16) -> f32 {
    let (e, m) = (x >> 10 & 31, f32::from(x & 1023));
    let v = match e {
        0 => m * 2f32.powi(-24),
        31 => if m == 0.0 { f32::INFINITY } else { f32::NAN },
        _ => (1.0 + m / 1024.0) * 2f32.powi(i32::from(e) - 15),
    };
    if x >> 15 == 1 { -v } else { v }
}

/// One file of a zip archive, by the list at its end.
fn unzip(b: &[u8], name: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let bad = || "not a zip archive that can be read".to_string();
    let n2 = |at: usize| b.get(at..at + 2).map(|x| usize::from(u16::from_le_bytes([x[0], x[1]]))).ok_or_else(bad);
    let n4 = |at: usize| b.get(at..at + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]) as usize).ok_or_else(bad);
    let end = b.windows(4).rposition(|w| w == b"PK\x05\x06").ok_or_else(bad)?;
    let (count, mut at) = (n2(end + 10)?, n4(end + 16)?);
    for _ in 0..count {
        if b.get(at..at + 4) != Some(b"PK\x01\x02") {
            return Err(bad());
        }
        let (way, packed, long) = (n2(at + 10)?, n4(at + 20)?, n4(at + 24)?);
        let (ln, lx, lc, from) = (n2(at + 28)?, n2(at + 30)?, n2(at + 32)?, n4(at + 42)?);
        if b.get(at + 46..at + 46 + ln) == Some(name.as_bytes()) {
            let start = from + 30 + n2(from + 26)? + n2(from + 28)?;
            let data = b.get(start..start.checked_add(packed).ok_or_else(bad)?).ok_or_else(bad)?;
            let mut out = vec![];
            match way {
                0 => out.extend_from_slice(data),
                8 => {
                    flate2::read::DeflateDecoder::new(data).take(8 * MOST as u64).read_to_end(&mut out).map_err(|e| e.to_string())?;
                }
                _ => return Err(bad()),
            }
            return if out.len() == long { Ok(out) } else { Err(bad()) };
        }
        at += 46 + ln + lx + lc;
    }
    Err(format!("there is no array `{}` in it", name.trim_end_matches(".npy")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Floor from 1 m to 6 m in the lower two thirds, sky above, a block at 2 m on the left.
    fn room(k: f32, block: f32) -> Deep {
        let (w, h) = (160, 90);
        let z = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                k * if y < 30 { f32::NAN } else if x < 40 && y < 60 { block } else { 6.0 / (1.0 + 5.0 * (y - 30) as f32 / 59.0) }
            })
            .collect();
        Deep::new(w, h, z, Some(60.0)).unwrap()
    }

    #[test]
    fn the_factor_goes_out_and_the_wrong_field_is_named() {
        let real = room(4.0, 2.0);
        let t = real.against(&room(1.0, 2.0), false);
        assert!(t.len() == 1 && t[0].contains("67% of the picture within 25%") && t[0].contains("0.25 times"), "{t:?}");
        let t = real.against(&room(1.0, 6.0), false).join("\n");
        assert!(t.contains("ours: middle far left 3x too far"), "{t}");
        let t = real.against(&room(1.0, 2.0), true).join("\n");
        assert!(t.contains("0% of the picture") && t.contains("4x too near"), "{t}");
    }

    #[test]
    fn it_says_proportions_until_one_size_is_known() {
        let real = room(4.0, 2.0);
        let t = real.text(None).unwrap();
        assert!(t.contains("sky or nothing 33%") && t.contains("sky sky sky sky / ") && t.contains("only proportions"), "{t}");
        // the lower edge is 4 "metres" away and the picture 60 degrees wide: 2 * 4 * tan(30) from side to side
        let k = real.factor([0.0, 0.999], [0.999, 0.999], 1.0, None).unwrap();
        assert!((k * 8.0 * 30f32.to_radians().tan() - 1.0).abs() < 0.01, "{k}");
        assert!(real.text(Some(k)).unwrap().contains("in metres"));
        assert!(real.factor([0.5, 0.1], [0.5, 0.9], 1.0, None).is_err(), "sky");
    }

    #[test]
    fn numpy_files_are_read_and_broken_ones_refused() {
        let head = |t: &str| {
            let mut b = b"\x93NUMPY\x01\x00".to_vec();
            b.extend((t.len() as u16).to_le_bytes());
            b.extend(t.as_bytes());
            b
        };
        let mut f = head("{'descr': '<f2', 'fortran_order': False, 'shape': (1, 4), }\n");
        for x in [0x3c00u16, 0x4200, 0x7e00, 0xc000] {
            f.extend(x.to_le_bytes());
        }
        let (s, v) = npy(&f).unwrap();
        assert!(s == [1, 4] && v[0] == 1.0 && v[1] == 3.0 && v[2].is_nan() && v[3] == -2.0, "{s:?} {v:?}");
        assert!(npy(&f[..f.len() - 1]).is_err());
        assert!(npy(&head("{'descr': '<f4', 'fortran_order': False, 'shape': (99999999999, 99999999999), }")).is_err());
        assert!(unzip(b"PK\x05\x06", "depth.npy").is_err() && unzip(b"", "depth.npy").is_err());
    }
}

//! `world pano=place.exr`: a whole place from one 360 degree picture. [`lit`] turns it into plain things every renderer
//! draws: a dome the camera alone sees, flat ground that is really lit and shadowed (`ground=`), and a picture that lights
//! the scene (`hdri`). A picture with 8 bits per colour (a photo) has lost its sun and the brightness of its sky; both are
//! worked out from what is left ([`facts`] says how it was done and what was measured).
//!
//! A film (`pano=drive.mp4`, or numbered pictures `drive_####.jpg`) goes on with the scene: dome and ground show its picture of
//! the frame ([`Reel`]). Its light is the mean of a few of its pictures and stays: light measured anew for each would flicker.

use crate::{deep::Deep, snap::Eye, stand::Stands};
use crate::{glb::Assets, load, Error};
use kiln_ir::{AssetRef, Filter, Id, LightKind, Material, Mesh, MeshData, MeshInst, MeshSrc, ObjKind, Object, Pano, PrimData, Prop, Scene, Tex, TexSlot, Timeline, Wrap};
use rayon::prelude::*;
use std::borrow::Cow;
use std::collections::HashSet;
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::path::{Path, PathBuf};

type P = [f32; 3];
type D3 = [f64; 3];

/// Widest picture on the dome, and the size of the one that gives light.
const WIDE: usize = 8192;
const LIGHT: usize = 2048;
/// Widest picture of a film: each has to be read for its frame.
const FILM: usize = 4096;
/// How many pictures of a film give its light.
const LOOKS: usize = 8;
/// Renderers take what is over 10 in a picture for a sun and make a lamp of it.
const SUN: f32 = 10.0;
/// The part of the light that usual ground (grass, soil, a road) gives back, and the least it does.
const GROUND: f64 = 0.12;
const DARK: f64 = 0.08;
/// The light on flat ground where a photo was taken, W/m2: cameras choose their exposure so that it comes out about the same. In
/// photos taken inside eight 360 pictures whose light is known it was 2.9 to 9.2, however dark the ground was.
const DAY: f64 = 4.4;
/// The bright parts of a photo (all but 5% are darker) of a dark place, and the part of the light that the whitest ground gives back.
const DIM: f64 = 0.2;
const SNOW: f64 = 0.8;
/// How much of its light is still there when a sun lamp of the scene takes over: that of the sky beside a real sun.
const SHADE: f64 = 0.35;
/// The brightest a photo's sky gets as light: under a white sky the ground has a fifth of its brightness, not a hundredth.
const WHITE: f32 = 6.0;
/// Half the width of the sun that is put back into a photo, radians.
const DISC: f64 = 0.0105;

/// Linear colours, rows from the zenith down; the middle column is +x and the left side turns towards +y.
struct Map {
    w: usize,
    h: usize,
    px: Vec<P>,
}

fn lum(p: P) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

fn luma(c: D3) -> f64 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

pub(crate) fn srgb_to(x: f32) -> f32 {
    if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
}

pub(crate) fn to_srgb(x: f32) -> f32 {
    if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

/// The direction of a place in the picture.
pub(crate) fn dir(u: f64, v: f64) -> D3 {
    let (phi, up) = (PI - u * TAU, (0.5 - v) * PI);
    [up.cos() * phi.cos(), up.cos() * phi.sin(), up.sin()]
}

impl Map {
    fn read(path: &std::path::Path) -> Result<(Map, bool), String> {
        let r = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?;
        let hdr = matches!(r.format(), Some(image::ImageFormat::OpenExr | image::ImageFormat::Hdr));
        let mut r = r;
        r.no_limits();
        let i = r.decode().map_err(|e| e.to_string())?.into_rgb32f();
        let (w, h) = (i.width() as usize, i.height() as usize);
        if w < 64 || h < 32 {
            return Err(format!("{w}x{h} is too small for a 360 picture"));
        }
        let fit = |x: f32| if x.is_finite() { x.clamp(0.0, 1e6) } else { 0.0 };
        let px = i.into_raw().par_chunks_exact(3).map(|p| [fit(p[0]), fit(p[1]), fit(p[2])]).collect();
        Ok((Map { w, h, px }, hdr))
    }

    /// The mean of what each new pixel covers.
    fn sized(&self, w: usize, h: usize) -> Map {
        let part = |i: usize, n: usize, of: usize| (i * of / n, ((i + 1) * of).div_ceil(n).min(of));
        let px = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let ((x0, x1), (y0, y1)) = (part(i % w, w, self.w), part(i / w, h, self.h));
                let mut s = [0.0f32; 3];
                for y in y0..y1 {
                    for p in &self.px[y * self.w + x0..y * self.w + x1] {
                        (0..3).for_each(|k| s[k] += p[k]);
                    }
                }
                s.map(|v| v / ((x1 - x0) * (y1 - y0)) as f32)
            })
            .collect();
        Map { w, h, px }
    }

    fn each(&self, f: impl Fn(P) -> P + Sync) -> Map {
        Map { w: self.w, h: self.h, px: self.px.par_iter().map(|p| f(*p)).collect() }
    }

    /// Height over the horizon of a row, radians, and what part of the sphere one of its pixels is.
    fn row(&self, y: usize) -> (f64, f64) {
        let up = (0.5 - (y as f64 + 0.5) / self.h as f64) * PI;
        (up, up.cos() * TAU / self.w as f64 * PI / self.h as f64)
    }

    fn dir(&self, i: usize) -> D3 {
        dir(((i % self.w) as f64 + 0.5) / self.w as f64, ((i / self.w) as f64 + 0.5) / self.h as f64)
    }

    /// The light on flat ground from the upper half, each pixel as `f` sees it.
    fn flat(&self, f: impl Fn(P) -> P + Sync) -> D3 {
        let mut e = [0.0; 3];
        for y in 0..self.h / 2 {
            let (up, part) = self.row(y);
            for p in &self.px[y * self.w..(y + 1) * self.w] {
                let p = f(*p);
                (0..3).for_each(|k| e[k] += f64::from(p[k]) * part * up.sin());
            }
        }
        e
    }

    /// The mean colour between two heights, degrees.
    fn mean(&self, lo: f64, hi: f64) -> P {
        let (mut s, mut n) = ([0.0f64; 3], 0.0);
        for y in 0..self.h {
            let (up, part) = self.row(y);
            if (lo..hi).contains(&up.to_degrees()) {
                for p in &self.px[y * self.w..(y + 1) * self.w] {
                    (0..3).for_each(|k| s[k] += f64::from(p[k]) * part);
                }
                n += part * self.w as f64;
            }
        }
        s.map(|x| (x / f64::max(n, 1e-12)) as f32)
    }

    /// The value that the share `q` of the pixels from row `from` on stay under, by their brightest colour.
    fn under(&self, q: f64, from: usize) -> f32 {
        let mut v: Vec<f32> = self.px[from * self.w..].iter().step_by(7).map(|p| p[0].max(p[1]).max(p[2])).collect();
        let k = ((v.len() - 1) as f64 * q) as usize;
        *v.select_nth_unstable_by(k, f32::total_cmp).1
    }

    /// The picture divided by `k`, from row `from` on: 8 bits, `N` numbers a pixel (a fourth one is opaque).
    fn bytes<const N: usize>(&self, k: f32, from: usize) -> Vec<u8> {
        let mut out = vec![255; (self.h - from) * self.w * N];
        out.par_chunks_exact_mut(N).zip(&self.px[from * self.w..]).enumerate().for_each(|(i, (to, p))| {
            // a little noise instead of steps in a smooth sky
            let n = ((i as u32).wrapping_mul(0x9e37_79b9) ^ (i as u32 >> 7).wrapping_mul(0x85eb_ca6b)) >> 16;
            let n = n as f32 / 65536.0;
            to.iter_mut().zip(p).for_each(|(t, x)| *t = (to_srgb((x / k).min(1.0)) * 255.0 + n) as u8);
        });
        out
    }

    /// The same as a JPEG.
    fn jpeg(&self, k: f32, from: usize, quality: u8) -> Vec<u8> {
        let b = self.bytes::<3>(k, from);
        let mut out = vec![];
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
        let done = image::ImageEncoder::write_image(enc, &b, self.w as u32, (self.h - from) as u32, image::ExtendedColorType::Rgb8);
        done.map(|()| out).unwrap_or_default()
    }
}

/// The scene colours that a view shows as the colours of a photo, so that the film shows the photo as it was.
enum Undo {
    /// The photo's colours are the scene's (`view=Standard`).
    Plain,
    /// AgX backwards.
    Agx,
}

/// Steps from 0 to 1 of a displayed colour in [`lights`], in each of its three numbers.
const EDGE: usize = 33;

/// Scene light (linear sRGB) as the renderer's AgX shows it, with one of its looks or none: sRGB numbers from 0 to 1.
pub(crate) fn agx_seen(p: P, look: Option<u8>) -> P {
    let c = jolteon_cpu::agx_exact::agx(jolteon_ir::Vec3::new(p[0], p[1], p[2]), look);
    [c.x, c.y, c.z].map(|x| to_srgb(x.min(1.0)))
}

/// The light that AgX shows as `seen`, or as near to it as it can: least squares on the stops of light, from grey on.
pub(crate) fn agx_back(seen: P, look: Option<u8>) -> P {
    let light = |x: P| x.map(f32::exp2);
    let off = |x: P| -> P {
        let s = agx_seen(light(x), look);
        std::array::from_fn(|k| s[k] - seen[k])
    };
    let dot = |a: P, b: P| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: P, b: P| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let mut x = [seen.map(srgb_to).iter().sum::<f32>().max(1e-3).log2() - 1.6; 3];
    let mut r = off(x);
    let mut soft = 1e-3;
    for _ in 0..12 {
        // how the picture changes with the light of each colour
        let by: [P; 3] = std::array::from_fn(|k| {
            let at = |d: f32| off(std::array::from_fn(|i| x[i] + if i == k { d } else { 0.0 }));
            let (a, b) = (at(0.05), at(-0.05));
            std::array::from_fn(|i| 10.0 * (a[i] - b[i]))
        });
        let a: [P; 3] = std::array::from_fn(|i| std::array::from_fn(|k| dot(by[i], by[k]) + if i == k { soft } else { 0.0 }));
        let g: P = std::array::from_fn(|k| -dot(by[k], r));
        let det = dot(a[0], cross(a[1], a[2]));
        let step = [dot(g, cross(a[1], a[2])), dot(a[0], cross(g, a[2])), dot(a[0], cross(a[1], g))].map(|d| (d / det).clamp(-2.0, 2.0));
        let to: P = std::array::from_fn(|k| (x[k] + step[k]).clamp(-14.0, 7.0));
        let s = off(to);
        if dot(s, s) < dot(r, r) {
            (x, r, soft) = (to, s, (0.3 * soft).max(1e-7));
        } else {
            soft = (4.0 * soft).min(10.0);
        }
    }
    light(x)
}

/// [`agx_back`] for [`EDGE`]^3 colours, red fastest, as light^0.4: a straight line between two of them is near enough.
fn lights() -> &'static [P] {
    static ALL: std::sync::OnceLock<Vec<P>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let of = |i: usize| [i % EDGE, i / EDGE % EDGE, i / EDGE / EDGE].map(|k| k as f32 / (EDGE - 1) as f32);
        (0..EDGE.pow(3)).into_par_iter().map(|i| agx_back(of(i), None).map(|x| x.powf(0.4))).collect()
    })
}

impl Undo {
    fn of(view: &str) -> Undo {
        if matches!(view, "Standard" | "Raw" | "Khronos PBR Neutral") { Undo::Plain } else { Undo::Agx }
    }

    fn map(&self, m: &Map) -> Map {
        if let Undo::Plain = self {
            return m.each(|p| p.map(srgb_to));
        }
        let all = lights();
        m.each(|p| {
            let at = p.map(|x| x.clamp(0.0, 1.0) * (EDGE - 1) as f32);
            let low = at.map(|x| (x as usize).min(EDGE - 2));
            let mut sum = [0.0f32; 3];
            for corner in 0..8usize {
                let up: [usize; 3] = std::array::from_fn(|k| corner >> k & 1);
                let part: f32 = (0..3).map(|k| if up[k] == 1 { at[k] - low[k] as f32 } else { 1.0 - at[k] + low[k] as f32 }).product();
                let l = all[((low[2] + up[2]) * EDGE + low[1] + up[1]) * EDGE + low[0] + up[0]];
                (0..3).for_each(|k| sum[k] += part * l[k]);
            }
            sum.map(|x| x * x * x.sqrt())
        })
    }
}

/// The light that a film with this `view` shows as the colour `seen` of a photo (sRGB numbers, 0 to 1).
///
/// ```
/// let grey = kiln_io::pano::light_of([0.46; 3], "AgX");
/// assert!(grey.iter().all(|x| (x - 0.18).abs() < 0.01), "{grey:?}");
/// assert_eq!(kiln_io::pano::light_of([1.0; 3], "Standard"), [1.0; 3]);
/// ```
pub fn light_of(seen: [f32; 3], view: &str) -> [f32; 3] {
    Undo::of(view).map(&Map { w: 1, h: 1, px: vec![seen] }).px[0]
}

/// [`light_of`] for a whole picture.
pub fn lights_of(w: usize, h: usize, px: Vec<[f32; 3]>, view: &str) -> Vec<[f32; 3]> {
    Undo::of(view).map(&Map { w, h, px }).px
}

/// The sun in a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SunAt {
    /// Towards it, as the picture lies with `rot=0`.
    pub dir: D3,
    /// Its light on a face turned to it, W/m2 (what a sun lamp's `strength` says), and the colour (its largest part 1).
    pub power: f32,
    pub color: P,
}

impl SunAt {
    /// Its height over the horizon, degrees.
    pub fn height(&self) -> f64 {
        self.dir[2].clamp(-1.0, 1.0).asin().to_degrees()
    }
}

/// What a 360 picture is and what was measured in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub size: [u32; 2],
    /// Its numbers are light (`.exr`, `.hdr`); otherwise it is a photo and its light was worked out.
    pub hdr: bool,
    /// How much its left edge differs from its right edge, against the usual step from one column to the next (about 1).
    pub seam: f32,
    /// How far the top row is from being one point, 0 to about 1.
    pub pole: f32,
    /// How high the skyline is, degrees: where it is lowest, which is the horizon (near 0 in a level picture), and in the middle.
    pub horizon: [f32; 2],
    /// Where the ground seems to end, degrees under the horizon (a quarter, half and three quarters of the way round are
    /// nearer to it): the strongest edge under it, if it goes round. Trees or walls start there, or only a path does.
    pub foot: Option<[f32; 3]>,
    pub sun: Option<SunAt>,
    /// How much of the light on flat ground is the sun's, 0 to 1.
    pub sunny: f32,
    /// How many stops the place under the camera differs from the ground around it: a tripod, a patch, a shadow.
    pub under: f32,
    /// The colour of the air at the horizon, and the mean of the ground, linear.
    pub haze: P,
    pub ground: P,
    /// Light on flat ground without the sun.
    flat: D3,
    /// What the pictures of the dome and of the ground were divided by.
    parts: [f32; 2],
    /// The light, the light without its sun, the dome and the ground: files from the scene's folder.
    files: [String; 4],
    /// Of a film: how many pictures it has for the scene, and how many stops its light changes.
    pub film: Option<(usize, f32)>,
    /// Of an ordinary photo: how it was taken.
    pub photo: Option<Eye>,
}

fn put(f: &Facts) -> String {
    let sun = f.sun.map(|s| serde_json::json!({"dir": s.dir, "power": s.power, "color": s.color}));
    serde_json::json!({"size": f.size, "hdr": f.hdr, "seam": f.seam, "pole": f.pole, "horizon": f.horizon, "foot": f.foot, "sun": sun, "sunny": f.sunny,
        "under": f.under, "haze": f.haze, "ground": f.ground, "flat": f.flat, "parts": f.parts, "files": f.files, "film": f.film,
        "photo": f.photo.map(|e| (e.size, e.mm, e.known, e.horizon, e.edge, e.roll, e.ground))})
    .to_string()
}

fn got(t: &str) -> Option<Facts> {
    let j: serde_json::Value = serde_json::from_str(t).ok()?;
    fn all<const N: usize>(v: &serde_json::Value) -> Option<[f64; N]> {
        v.as_array()?.iter().map(|x| x.as_f64()).collect::<Option<Vec<_>>>()?.try_into().ok()
    }
    let one = |k: &str| j[k].as_f64().map(|x| x as f32);
    let three = |v: &serde_json::Value| all::<3>(v).map(|a| a.map(|x| x as f32));
    let two = |k: &str| all::<2>(&j[k]).map(|a| a.map(|x| x as f32));
    let sun = if j["sun"].is_null() {
        None
    } else {
        Some(SunAt { dir: all(&j["sun"]["dir"])?, power: j["sun"]["power"].as_f64()? as f32, color: three(&j["sun"]["color"])? })
    };
    let files: Vec<String> = j["files"].as_array()?.iter().map(|x| x.as_str().map(String::from)).collect::<Option<_>>()?;
    Some(Facts {
        size: all::<2>(&j["size"])?.map(|x| x as u32),
        hdr: j["hdr"].as_bool()?,
        seam: one("seam")?,
        pole: one("pole")?,
        horizon: two("horizon")?,
        foot: three(&j["foot"]),
        sun,
        sunny: one("sunny")?,
        under: one("under")?,
        haze: three(&j["haze"])?,
        ground: three(&j["ground"])?,
        flat: all(&j["flat"])?,
        parts: two("parts")?,
        files: files.try_into().ok()?,
        film: all::<2>(&j["film"]).map(|[n, stops]| (n as usize, stops as f32)),
        photo: serde_json::from_value::<Option<([usize; 2], f32, bool, f32, Option<[f32; 2]>, f32, Option<[f32; 3]>)>>(j["photo"].clone())
            .ok()?
            .map(|(size, mm, known, horizon, edge, roll, ground)| Eye { size, mm, known, horizon, edge, roll, ground }),
    })
}

/// Mean step between columns `a` and `b` of the picture as it is seen.
fn step(m: &Map, a: usize, b: usize) -> f32 {
    let see = |x: f32| x.min(1.0).sqrt();
    (0..m.h).map(|y| lum(m.px[y * m.w + a].map(see)) - lum(m.px[y * m.w + b].map(see))).map(f32::abs).sum::<f32>() / m.h as f32
}

fn seam(m: &Map) -> f32 {
    let usual = (0..32).map(|i| i * (m.w - 1) / 32).map(|x| step(m, x, x + 1)).sum::<f32>() / 32.0;
    step(m, 0, m.w - 1) / usual.max(1e-3)
}

/// Spread of a row against that of the picture.
fn pole(m: &Map) -> f32 {
    let spread = |px: &[P]| {
        let v: Vec<f32> = px.iter().map(|p| lum(*p).min(1.0).sqrt()).collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
    };
    spread(&m.px[..m.w]) / spread(&m.px).max(1e-3)
}

/// How high the skyline is, degrees: each column's strongest edge from light to dark within 25 degrees of the middle. First
/// where it is lowest (trees and houses only raise it, so that is the horizon), then the usual height.
fn horizon(m: &Map) -> [f32; 2] {
    let s = m.sized(256, 360);
    let half = |x: usize, y: std::ops::Range<usize>| y.map(|y| (lum(s.px[y * 256 + x]) + 0.01).log2()).sum::<f32>() / 6.0;
    let mut at: Vec<f32> = (0..256)
        .map(|x| {
            let edge = |y: &usize| half(x, y - 6..*y) - half(x, *y..y + 6);
            let y = (130..=230).max_by(|a, b| edge(a).total_cmp(&edge(b))).unwrap_or(180);
            (180.0 - y as f32) * 0.5
        })
        .collect();
    at.sort_by(f32::total_cmp);
    [at[at.len() / 8], at[at.len() / 2]]
}

/// [`Facts::foot`]: in each of 128 directions the row down to 25 degrees where what is over it differs most from what is under
/// it, against how much both change in themselves. Only where at least half of them go on beside each other and stand out: tried
/// on 13 places, that leaves out sky, water, woods and rooms, and keeps meadows, parks, streets and paths.
fn foot(m: &Map) -> Option<[f32; 3]> {
    const AROUND: usize = 128;
    const HALF: usize = 6;
    let s = m.sized(8 * AROUND, 512);
    let dim = 0.03 * lum(m.mean(-90.0, 0.0)) + 1e-6;
    let at = |c: usize, y: usize| -> P {
        let row = &s.px[(y * AROUND + c) * 8..][..8];
        std::array::from_fn(|k| row.iter().map(|p| (p[k].max(0.0) + dim).log2()).sum::<f32>() / 8.0)
    };
    let best: Vec<(usize, f32)> = (0..AROUND)
        .into_par_iter()
        .map(|c| {
            let col: Vec<P> = (250..333).map(|y| at(c, y)).collect();
            let part = |v: &[P], k: usize| {
                let mean = v.iter().map(|p| p[k]).sum::<f32>() / HALF as f32;
                (mean, (v.iter().map(|p| (p[k] - mean).powi(2)).sum::<f32>() / HALF as f32).sqrt())
            };
            let edge = |i: usize| {
                let (mut step, mut own) = (0.0, 0.15);
                for k in 0..3 {
                    let (a, b) = (part(&col[i..i + HALF], k), part(&col[i + HALF..i + 2 * HALF], k));
                    (step, own) = (step + (a.0 - b.0).abs(), own + a.1 + b.1);
                }
                step / own
            };
            (0..71).map(|i| (i, edge(i))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or_default()
        })
        .collect();
    let goes_on = |c: &usize| [AROUND - 2, AROUND - 1, 1, 2].iter().filter(|o| best[(c + **o) % AROUND].0.abs_diff(best[*c].0) <= 3).count() >= 2;
    let mut on: Vec<(usize, f32)> = (0..AROUND).filter(goes_on).map(|c| best[c]).collect();
    let n = on.len();
    on.sort_by(|a, b| a.1.total_cmp(&b.1));
    if 2 * n < AROUND || on[n / 2].1 < 2.0 {
        return None;
    }
    on.sort_by_key(|x| x.0);
    Some([n / 4, n / 2, 3 * n / 4].map(|i| on[i].0 as f32 * 180.0 / 512.0))
}

/// Is the burnt-out spot around `mid`, `part` steradians large, a sun with its glare? Then it is bright all round it and darker
/// everywhere further out. White cloud, sky between leaves, a window and snow are not so (45 photos, one with a sun).
fn glares(s: &Map, mid: D3, part: f64, most: f32) -> bool {
    let r = (part / PI).sqrt().to_degrees();
    let (mut near, mut out) = ([0.0f64; 2], [0.0f64; 2]);
    for (i, p) in s.px.iter().enumerate() {
        let c = s.dir(i).iter().zip(mid).map(|(a, b)| a * b).sum::<f64>().clamp(-1.0, 1.0).acos().to_degrees() - r;
        let (to, lit) = if (0.15 * r..3.0).contains(&c) {
            (&mut near, lum(*p) > 0.7 * most)
        } else if (8.0..14.0).contains(&c) {
            (&mut out, lum(*p) > 0.85 * most)
        } else {
            continue;
        };
        let k = s.row(i / s.w).1;
        *to = [to[0] + k, to[1] + if lit { k } else { 0.0 }];
    }
    r > 2.0 && mid[2] > 0.05 && near[1] > 0.9 * near[0] && out[1] < 0.05 * out[0]
}

/// The sun in a photo: the middle of a small bright spot in the upper half that burnt out. `most_sky`: how large it may be,
/// steradians, and in a photo of one side only one that [`glares`].
fn burnt(seen: &Map, most_sky: f64) -> Option<D3> {
    let s = seen.sized(1024, 512);
    let least = |p: &P| p[0].min(p[1]).min(p[2]);
    let most = s.px[..s.w * 260].iter().map(least).fold(0.0, f32::max);
    if most < 0.9 {
        return None;
    }
    // the sun has the brightest surroundings: what is burnt is alike, so look wide around it too
    let wide = s.sized(128, 64);
    let glow = |i: usize| -> f32 {
        let (x, y) = ((i % s.w) / 8, (i / s.w) / 8);
        let around = (-2i32..=2).flat_map(|a| (-2i32..=2).map(move |b| (a, b)));
        around.map(|(a, b)| lum(wide.px[(y as i32 + b).clamp(0, 63) as usize * 128 + (x as i32 + a).rem_euclid(128) as usize])).sum::<f32>() / 25.0
    };
    let mut group = vec![0u32; s.w * 260];
    let hot = |i: usize| least(&s.px[i]) >= most - 0.02;
    let mut best: Option<(f32, D3)> = None;
    for start in 0..group.len() {
        if group[start] != 0 || !hot(start) {
            continue;
        }
        let (mut todo, mut sum, mut part, mut light) = (vec![start], [0.0; 3], 0.0, 0.0f32);
        group[start] = 1;
        while let Some(i) = todo.pop() {
            let (x, y) = (i % s.w, i / s.w);
            let (d, p) = (s.dir(i), s.row(y).1);
            (0..3).for_each(|k| sum[k] += d[k] * p);
            part += p;
            light = light.max(glow(i));
            let next = [(x + 1, y), (x + s.w - 1, y), (x, y + 1), (x, y.wrapping_sub(1))];
            for (x, y) in next {
                let j = y.wrapping_mul(s.w).wrapping_add(x % s.w);
                if y < 260 && group[j] == 0 && hot(j) {
                    group[j] = 1;
                    todo.push(j);
                }
            }
        }
        // too wide for a sun with its glare: a white sky
        let len = sum.iter().map(|x| x * x).sum::<f64>().sqrt();
        if part > most_sky || len < 1e-9 {
            continue;
        }
        if most_sky < WHOLE && !glares(&s, sum.map(|x| x / len), part, most) {
            continue;
        }
        // a glint is smaller than the sun with its glare
        let score = light * (part as f32 / 2e-3).min(1.0).powf(0.25);
        if best.is_none_or(|b| score > b.0) {
            best = Some((score, sum.map(|x| x / len)));
        }
    }
    best.map(|b| b.1)
}

/// The widest burnt-out spot that is a sun, steradians: 25 degrees around in a picture of everything, 9 in a photo.
const WHOLE: f64 = 0.6;
const PART: f64 = 0.08;

/// Everything [`Facts`] says, and the pictures: `src` is seen, `mean` gives the light, `top` how bright they get.
fn work(src: &Map, mean: &Map, top: &Map, hdr: bool, view: &str, dir_of: &Path, key: &str) -> Result<Facts, String> {
    of_part(src, mean, top, hdr, view, dir_of, key, None)
}

/// [`work`], or for a photo: the picture dome and ground take their colours from, and which pixels of `src` it shows.
#[allow(clippy::too_many_arguments)]
fn of_part(src: &Map, mean: &Map, top: &Map, hdr: bool, view: &str, dir_of: &Path, key: &str, part: Option<(&Map, &[bool])>) -> Result<Facts, String> {
    let undo = Undo::of(view);
    let wide = src.w.min(WIDE);
    let full = if let Some((p, _)) = part { Map { w: p.w, h: p.h, px: p.px.clone() } } else if wide < src.w { src.sized(wide, wide / 2) } else { Map { w: src.w, h: src.h, px: src.px.clone() } };
    let small = mean.sized(mean.w.min(LIGHT), mean.w.min(LIGHT) / 2);
    let (seen, full, mut light) = if hdr { (None, full, small) } else { (Some(small.each(|p| p)), undo.map(&full), undo.map(&small)) };
    let look = seen.as_ref().unwrap_or(&light);
    let (seam, pole, horizon, foot) = (seam(look), pole(look), self::horizon(look), self::foot(look));
    let (haze, ground) = (light.mean(0.5, 5.0), light.mean(-60.0, -10.0));
    let under = {
        let (a, b) = (lum(light.mean(-90.0, -78.0)), lum(light.mean(-70.0, -55.0)));
        ((a + 1e-3) / (b + 1e-3)).log2()
    };
    // a bright thing on dark ground keeps its colour, up to where the steps in the dark would show
    let top = top.sized(top.w.min(LIGHT), top.w.min(LIGHT) / 2);
    let top = if hdr { top } else { undo.map(&top) };
    let low = top.h / 2;
    let glint = if part.is_some() { 16.0 } else { 4.0 }; // a photo's file has finer steps
    let parts = [top.under(0.998, 0).clamp(1.0, 8.0), top.under(0.9995, low).min((glint * top.under(0.995, low)).max(1.0)).clamp(0.02, 8.0)];
    let keep = |what: &str, ext: &str, f: &mut dyn FnMut() -> Vec<u8>| crate::code::kept(dir_of, &format!("{key}-{what}"), ext, f);
    // a photo is all there is to see: its dark parts beside a bright sky are only a few steps, and what a smaller file loses shows
    let fine = if part.is_some() { 100 } else { 95 };
    let dome = keep("dome", "jpg", &mut || full.jpeg(parts[0], 0, fine))?;
    let floor = keep("ground", "jpg", &mut || full.jpeg(parts[1], if part.is_some() { 0 } else { full.h / 2 }, fine))?;
    let cut = |max: f32| {
        move |p: P| {
            let m = p[0].max(p[1]).max(p[2]);
            if m > max { p.map(|x| x * max / m) } else { p }
        }
    };
    let mut sun = None;
    if hdr {
        let (mut e, mut to) = ([0.0f64; 3], [0.0f64; 3]);
        for i in 0..light.w * light.h * 33 / 64 {
            let (p, c) = (light.px[i], cut(SUN)(light.px[i]));
            let part = light.row(i / light.w).1;
            let more: D3 = std::array::from_fn(|k| f64::from(p[k] - c[k]) * part);
            let (m, d) = (more[0].max(more[1]).max(more[2]), light.dir(i));
            (0..3).for_each(|k| (e[k], to[k]) = (e[k] + more[k], to[k] + d[k] * m));
        }
        let (most, len) = (e[0].max(e[1]).max(e[2]), to.iter().map(|x| x * x).sum::<f64>().sqrt());
        if most > 0.05 {
            sun = Some(SunAt { dir: to.map(|x| x / len), power: most as f32, color: e.map(|x| (x / most) as f32) });
        }
    } else {
        light = light.each(cut(WHITE));
        let sky = light.flat(|p| p);
        let sky = 0.2126 * sky[0] + 0.7152 * sky[1] + 0.0722 * sky[2];
        // which part of the light is in the photo, and not made up around it
        let real: Option<Vec<f32>> = part.map(|(_, on)| Map { w: src.w, h: src.h, px: on.iter().map(|on| [f32::from(u8::from(*on)); 3]).collect() }.sized(light.w, light.h).px.iter().map(|p| p[0]).collect());
        let want = if let Some(real) = &real {
            let mut l: Vec<f32> = light.px.iter().zip(real).filter(|x| *x.1 > 0.99).map(|x| lum(*x.0)).collect();
            l.sort_by(f32::total_cmp);
            let bright = l.get(l.len() * 95 / 100).map_or(DIM, |x| f64::from(*x));
            (DAY * (bright / DIM).min(1.0)).max(PI * f64::from(lum(ground)) / SNOW)
        } else {
            PI * f64::from(lum(ground)) / GROUND
        };
        let mut all = want;
        // a sun is only where the photo has one, not in what was made up around it
        let own = part.map(|(_, on)| Map { w: src.w, h: src.h, px: src.px.iter().zip(on).map(|(p, on)| if *on { *p } else { [0.0; 3] }).collect() });
        let found = own.as_ref().map_or_else(|| seen.as_ref().and_then(|s| burnt(s, WHOLE)), |m| burnt(m, PART));
        if let Some(d) = found.filter(|d| d[2] > 0.0) {
            let flat = (want - sky).clamp(sky, 8.0 * sky);
            let color = crate::sky::sunlight(&kiln_ir::Sky::default(), d).0;
            let power = (flat / d[2].max(0.15)).min(12.0 * sky) / f64::from(lum(color)).max(0.1);
            sun = Some(SunAt { dir: d, power: power as f32, color });
            all = (sky + flat).min(want * GROUND / DARK) * sky / (sky + flat);
        } else if let Some(real) = real.filter(|_| want > sky) {
            // what the photo does not show lights it too: the rest comes from above, from where there is no photo, nearly white
            all = sky;
            let has = light.flat(|p| p);
            let tint = has.map(|c| (c / sky.max(1e-9)).max(1e-3).powf(0.4));
            let even = 0.2126 * tint[0] + 0.7152 * tint[1] + 0.0722 * tint[2];
            let up = |i: usize| light.dir(i)[2].max(0.0) * f64::from(1.0 - real[i]);
            let room: f64 = (0..light.px.len()).map(|i| up(i) * light.dir(i)[2] * light.row(i / light.w).1).sum();
            let more: P = std::array::from_fn(|k| ((want * tint[k] / even - has[k]).max(0.0) / room.max(1e-3)) as f32);
            let add: Vec<f32> = (0..light.px.len()).map(|i| up(i) as f32).collect();
            light.px.iter_mut().zip(add).for_each(|(p, u)| (0..3).for_each(|k| p[k] += more[k] * u));
        }
        // a camera shows the sky darker or brighter against the ground than it is: as much light as the ground says
        let k = (all / sky.max(1e-6)).clamp(0.1, 4.0) as f32;
        let half = light.w * light.h / 2;
        light.px[..half].par_iter_mut().for_each(|p| *p = p.map(|x| x * k));
        if let Some(s) = &mut sun {
            s.power *= k;
        }
    }
    let size = (light.w, light.h);
    let calm = light.each(cut(SUN * 0.95));
    let flat = calm.flat(|p| p);
    if let Some(s) = sun.filter(|_| !hdr) {
        let near = |i: &usize| light.dir(*i).iter().zip(s.dir).map(|(a, b)| a * b).sum::<f64>() > DISC.cos();
        let on: Vec<usize> = (0..light.px.len()).filter(near).collect();
        let part: f64 = on.iter().map(|i| light.row(i / light.w).1).sum();
        for i in &on {
            light.px[*i] = s.color.map(|c| c * s.power / part as f32 + SUN * 0.9);
        }
    }
    let lights = keep("light", "hdr", &mut || crate::code::hdr(size.0, size.1, &light.px))?;
    let calm = keep("calm", "hdr", &mut || crate::code::hdr(size.0, size.1, &calm.px))?;
    let direct = sun.map_or(0.0, |s| luma(s.color.map(f64::from)) * f64::from(s.power) * s.dir[2].max(0.0));
    let sunny = (direct / (direct + luma(flat)).max(1e-9)) as f32;
    let size = [src.w as u32, src.h as u32];
    Ok(Facts { size, hdr, seam, pole, horizon, foot, sun, sunny, under, haze, ground, flat, parts, files: [lights, calm, dome, floor], film: None, photo: None })
}

/// Is it a film, and not one picture?
///
/// ```
/// use kiln_io::pano::film;
/// assert!(film("drive.mp4") && film("drive/p_####.jpg") && !film("place.jpg"));
/// ```
pub fn film(file: &str) -> bool {
    let ext = file.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    file.contains('#') || ["mp4", "mov", "m4v", "webm", "mkv"].contains(&ext.as_str())
}

/// The YUV matrix to read a film with that names none, as players do: BT.709 from 720 lines on, BT.601 below. ffmpeg takes BT.601 for
/// all of them, and red comes out orange. `None`: the film says it, or its pictures are RGB.
pub fn unsaid(path: &Path) -> Option<&'static str> {
    let ask = ["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=height,pix_fmt,color_space", "-of", "default=nw=1"];
    let o = std::process::Command::new("ffprobe").args(ask).arg(path).output().ok()?;
    let o = String::from_utf8_lossy(&o.stdout);
    let of = |k: &str| o.lines().find_map(|l| l.strip_prefix(k)).map_or("", str::trim);
    let yuv = ["yuv", "nv", "p0"].iter().any(|x| of("pix_fmt=").starts_with(x));
    let lines: u32 = of("height=").parse().ok()?;
    let told = !["unknown", "reserved", "N/A", ""].contains(&of("color_space="));
    (yuv && !told).then_some(if lines >= 720 { "bt709" } else { "bt601" })
}

/// The pictures of a film, one for each frame of the scene; fewer when it is shorter.
fn pictures(file: &str, t: &Timeline, dir: &Path) -> Result<Vec<PathBuf>, String> {
    let most = (t.end - t.start).max(0) as usize + 1;
    if file.contains('#') {
        let all: Vec<PathBuf> = (t.start..=t.end).map(|f| dir.join(crate::gas::of_frame(file, f))).take_while(|p| p.exists()).collect();
        let first = crate::gas::of_frame(file, t.start);
        return if all.is_empty() { Err(format!("{first} is not there: the scene starts at f{}", t.start)) } else { Ok(all) };
    }
    if file.contains("://") {
        return Err("a film is not loaded from a link: save it in the project, then pano=<file>".into());
    }
    let path = dir.join(file);
    let id = stamp(&path, file)? + &format!("-{}-{most}", t.fps);
    let id = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |id, b| (id ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    let to = dir.join(format!(".kiln-cache/pano/{id:016x}"));
    if !to.exists() {
        // made aside: another process may look, and a stopped one leaves nothing half done
        let tmp = to.with_extension(std::process::id().to_string());
        std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        let from = unsaid(&path).map_or(String::new(), |m| format!("in_color_matrix={m}:"));
        let scale = format!("fps={},scale='min({FILM},iw)':-2:flags=area:{from}out_color_matrix=bt601:out_range=full", t.fps);
        let o = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-i"])
            .arg(&path)
            .args(["-an", "-vf", &scale, "-frames:v", &most.to_string(), "-pix_fmt", "yuvj444p", "-q:v", "2"])
            .arg(tmp.join("%05d.jpg"))
            .output()
            .map_err(|e| format!("ffmpeg reads the film, and it does not start: {e}"));
        let bad = match &o {
            Ok(o) if o.status.success() => None,
            Ok(o) => Some(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("ffmpeg cannot read it").to_string()),
            Err(e) => Some(e.clone()),
        };
        if let Some(e) = bad {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
        if std::fs::rename(&tmp, &to).is_err() {
            let _ = std::fs::remove_dir_all(&tmp); // another one was first
        }
    }
    let mut all: Vec<PathBuf> = std::fs::read_dir(&to).map_err(|e| format!("{}: {e}", to.display()))?.filter_map(|e| Some(e.ok()?.path())).collect();
    all.sort();
    if all.is_empty() { Err("there is no picture in it".into()) } else { Ok(all) }
}

/// The pictures of a film for the frames of the scene, as dome and ground show them.
#[derive(Clone, Debug)]
pub struct Reel {
    files: Vec<PathBuf>,
    first: i32,
    view: String,
    parts: [f32; 2],
}

/// Names of the materials whose picture changes.
pub const SCREENS: [&str; 2] = ["pano dome", "pano ground"];

// a reel has a picture at least
#[allow(clippy::len_without_is_empty)]
impl Reel {
    /// How many pictures it has.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Which picture belongs to a frame: the last one stays.
    pub fn index(&self, frame: f64) -> usize {
        (frame.round() - f64::from(self.first)).clamp(0.0, self.files.len() as f64 - 1.0) as usize
    }

    /// Width, height and the RGBA numbers of the pictures of [`SCREENS`].
    pub fn screens(&self, i: usize) -> Result<[(usize, usize, Vec<u8>); 2], String> {
        let (m, hdr) = Map::read(&self.files[i])?;
        let m = if m.w > FILM { m.sized(FILM, FILM / 2) } else { m };
        let m = if hdr { m } else { Undo::of(&self.view).map(&m) };
        Ok([(m.w, m.h, m.bytes::<4>(self.parts[0], 0)), (m.w, m.h - m.h / 2, m.bytes::<4>(self.parts[1], m.h / 2))])
    }
}

/// The mean of a few pictures, the most each place shows in them, and how many stops the light changes between them.
fn mean(files: &[PathBuf], view: &str) -> Result<(Map, Map, f32), String> {
    let n = files.len().min(LOOKS);
    let mut sum: Option<(Map, Map)> = None;
    let (mut least, mut most) = (f32::MAX, 0.0f32);
    for i in 0..n {
        let (m, hdr) = Map::read(&files[if n > 1 { i * (files.len() - 1) / (n - 1) } else { 0 }])?;
        let m = m.sized(m.w.min(LIGHT), m.w.min(LIGHT) / 2);
        let l = lum(if hdr { m.sized(64, 32) } else { Undo::of(view).map(&m.sized(64, 32)) }.mean(-90.0, 90.0));
        (least, most) = (least.min(l), most.max(l));
        match &mut sum {
            Some((s, top)) if s.px.len() == m.px.len() => {
                s.px.par_iter_mut().zip(&m.px).for_each(|(a, b)| (0..3).for_each(|k| a[k] += b[k]));
                top.px.par_iter_mut().zip(&m.px).for_each(|(a, b)| (0..3).for_each(|k| a[k] = a[k].max(b[k])));
            }
            Some(_) => return Err("its pictures are not all of one size".into()),
            None => sum = Some((m.each(|p| p), m)),
        }
    }
    let (sum, top) = sum.ok_or("there is no picture in it")?;
    Ok((sum.each(|p| p.map(|x| x / n as f32)), top, (most.max(1e-6) / least.max(1e-6)).log2()))
}

/// What tells this version of a file from another.
fn stamp(path: &Path, name: &str) -> Result<String, String> {
    let m = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let when = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |t| t.as_nanos());
    Ok(format!("{name}-{}-{when}-c", m.len())) // another letter when the same file gives other pictures
}

/// What the picture of `p` is and what is in it, for a film with this `view`. Worked out once and kept.
pub fn facts(s: &Scene, p: &Pano, assets: &Assets) -> Result<Facts, Error> {
    let view = s.render.view.as_str();
    if film(&p.file) {
        return facts_of_film(s, p, assets).map(|f| f.0);
    }
    let path = assets.base.join(&p.file);
    let err = |e: String| Error::Io(format!("world pano={}", p.file), e);
    let stamp = stamp(&path, &p.file).map_err(err)?;
    let plain = matches!(Undo::of(view), Undo::Plain);
    if let Some(shot) = &p.photo {
        let film = film_px(s);
        let mut key = format!("shot-12-{stamp}-{plain}-{:?}-{:?}-{}-{film:?}", shot.lens, shot.horizon, shot.roll);
        if let Some(d) = &p.depth {
            let stamp = self::stamp(&assets.path(&d.file), &d.file).map_err(|e| Error::Io(format!("world depth={}", d.file), e))?;
            key += &format!("-{stamp}-{:?}", d.ends);
        }
        return once(&key, &assets.base, || of_photo(&path, shot, deep(p, assets)?.as_ref(), film, view, &assets.base, &key)).map_err(|e| Error::Io(format!("world photo={}", p.file), e));
    }
    let key = format!("pano-5-{stamp}-{plain}");
    once(&key, &assets.base, || {
        let (map, hdr) = Map::read(&path)?;
        work(&map, &map, &map, hdr, view, &assets.base, &key)
    })
    .map_err(err)
}

/// The focal length of the film in pixels, for its longest lens, in steps of a fifth; `None` when a camera may zoom further.
fn film_px(s: &Scene) -> Option<u32> {
    if s.has_shots() || s.has_moves() {
        return None;
    }
    let zoom = s.clips.iter().flat_map(|c| &c.tracks).filter(|t| t.prop == Prop::Lens).flat_map(|t| &t.values).copied().fold(0.0, f32::max);
    let cams = s.objects.iter().filter_map(|o| if let ObjKind::Camera(c) = &o.kind { Some(c.lens.max(zoom) / c.sensor) } else { None });
    let px = cams.fold(0.0, f32::max) * s.render.res[0].max(s.render.res[1]) as f32;
    (px > 0.0).then(|| 1.2f32.powf(px.ln().div_euclid(1.2f32.ln()) + 1.0).ceil() as u32)
}

/// How far away what is in the photo of `p` stands, if it has a file for that.
fn deep(p: &Pano, assets: &Assets) -> Result<Option<Deep>, String> {
    let read = |d: &kiln_ir::PhotoDepth| Deep::read(&assets.path(&d.file), d.ends, false);
    // near= and far= are the words of the tool that compares pictures
    p.depth.as_ref().map(|d| read(d).map_err(|e| e.replace("near= and far=", "depth_ends=0.5,40"))).transpose()
}

/// What stands in the photo of `p`, which was taken as `eye` says, up to `far` metres away.
pub fn stands(p: &Pano, eye: &Eye, far: f64, assets: &Assets) -> Result<Option<Stands>, Error> {
    let d = deep(p, assets).map_err(|e| Error::Io("world depth=".into(), e))?;
    Ok(d.zip(p.ground).map(|(d, h)| crate::stand::stands(&d, &eye.lens(), h.into(), far)))
}

fn of_photo(path: &Path, shot: &kiln_ir::Taken, deep: Option<&Deep>, film: Option<u32>, view: &str, dir: &Path, key: &str) -> Result<Facts, String> {
    let b = std::fs::read(path).map_err(|e| e.to_string())?;
    // the lens of a photo from the web is written down beside it
    let beside = std::fs::read_to_string(path.with_file_name("lens.txt")).ok().and_then(|t| t.trim().parse().ok());
    let (eye, shown, all, own) = crate::snap::place(&b, shot, deep, beside, film, LIGHT)?;
    let map = |(w, h, px): crate::snap::Seen| Map { w, h, px };
    let (shown, all) = (map(shown), map(all));
    let f = of_part(&all, &all, &all, false, view, dir, key, Some((&shown, &own)))?;
    Ok(Facts { size: eye.size.map(|x| x as u32), foot: None, photo: Some(eye), ..f })
}

fn facts_of_film(s: &Scene, p: &Pano, assets: &Assets) -> Result<(Facts, Vec<PathBuf>), Error> {
    let (view, dir) = (s.render.view.as_str(), &assets.base);
    let make = || {
        let files = pictures(&p.file, &s.timeline, dir)?;
        let ends = [&files[0], &files[files.len() - 1]].map(|f| stamp(f, &f.to_string_lossy()));
        let [a, b] = ends;
        let key = format!("film-2-{}-{}-{}-{}", a?, b?, files.len(), matches!(Undo::of(view), Undo::Plain));
        let f = once(&key, dir, || {
            let (first, hdr) = Map::read(&files[0])?;
            let first = if first.w > FILM { first.sized(FILM, FILM / 2) } else { first };
            let (mean, top, stops) = mean(&files, view)?;
            Ok(Facts { film: Some((files.len(), stops)), ..work(&first, &mean, &top, hdr, view, dir, &key)? })
        })?;
        Ok((f, files))
    };
    make().map_err(|e: String| Error::Io(format!("world pano={}", p.file), e))
}

/// `make` once for `key`; what it said is kept beside its files.
fn once(key: &str, dir_of: &Path, make: impl FnOnce() -> Result<Facts, String>) -> Result<Facts, String> {
    let there = |f: &Facts| f.files.iter().all(|x| dir_of.join(x).exists());
    let id = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |id, b| (id ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    let side = dir_of.join(format!(".kiln-cache/code/{id:016x}.json"));
    if let Some(f) = std::fs::read_to_string(&side).ok().and_then(|t| got(&t)).filter(there) {
        return Ok(f);
    }
    let f = make()?;
    crate::code::kept(dir_of, key, "json", || put(&f).into_bytes())?;
    Ok(f)
}

/// `m`, seen from `eye` metres up, with its colours from a photo instead of a picture of everything.
fn from_photo(mut m: MeshData, eye: f64, lens: &crate::snap::Lens) -> MeshData {
    for p in &mut m.prims {
        let uv: Vec<[f32; 2]> = p.positions.iter().map(|q| lens.uv([q[0].into(), q[1].into(), f64::from(q[2]) - eye]).map(|x| x as f32)).collect();
        p.uv0 = uv;
        // behind the camera the picture ends: a triangle over that line must not take what lies between its two sides
        for t in p.indices.as_chunks_mut::<3>().0 {
            let q = t.map(|i| p.uv0[i as usize]);
            let wide = |k: usize| q.iter().map(|q| q[k]).fold(f32::MIN, f32::max) - q.iter().map(|q| q[k]).fold(f32::MAX, f32::min);
            if wide(0).max(wide(1)) > 0.4 {
                for i in &mut *t {
                    let old = *i as usize;
                    *i = p.positions.len() as u32;
                    p.positions.push(p.positions[old]);
                    p.normals.push(p.normals[old]);
                    p.uv0.push(q[0]);
                }
            }
        }
    }
    m
}

/// Triangles between rings of `n` steps around, each given by its corner (radius, height) and where it is in the picture.
fn rings(n: u32, rings: &[([f64; 2], f64)], inside: bool, up: bool) -> MeshData {
    let mut p = PrimData::default();
    for ([r, z], v) in rings {
        for i in 0..=n {
            let u = f64::from(i) / f64::from(n);
            // a ring that is one point: its triangles have their tip in the middle of what they show
            let at = if *r < 1e-6 { (u + 0.5 / f64::from(n)).min(1.0) } else { u };
            let phi = PI - u * TAU;
            let pos = [r * phi.cos(), r * phi.sin(), *z];
            let len = pos.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-9);
            p.positions.push(pos.map(|x| x as f32));
            p.normals.push(if up { [0.0, 0.0, 1.0] } else { pos.map(|x| (-x / len) as f32) });
            p.uv0.push([at as f32, *v as f32]);
        }
    }
    for j in 0..rings.len() as u32 - 1 {
        for i in 0..n {
            let (a, b, c, d) = (j * (n + 1) + i, j * (n + 1) + i + 1, (j + 1) * (n + 1) + i, (j + 1) * (n + 1) + i + 1);
            for t in [[a, c, b], [b, c, d]] {
                let q = t.map(|k| p.positions[k as usize]);
                if q[0] != q[1] && q[1] != q[2] && q[0] != q[2] {
                    p.indices.extend(if inside { t } else { [t[0], t[2], t[1]] });
                }
            }
        }
    }
    MeshData { prims: vec![p] }
}

fn dome(far: f64, eye: Option<f64>) -> MeshData {
    let low = eye.map_or(-FRAC_PI_2, |h| -(h / far).atan());
    let r = eye.map_or(far, |h| far.hypot(h));
    let all: Vec<_> = (0..=128)
        .map(|i| {
            let up = FRAC_PI_2 + (low - FRAC_PI_2) * f64::from(i) / 128.0;
            let round = if i == 0 || (i == 128 && eye.is_none()) { 0.0 } else { r * up.cos() };
            ([round, r * up.sin() + eye.unwrap_or(0.0)], 0.5 - up / PI)
        })
        .collect();
    rings(256, &all, true, false)
}

/// Flat ground out to `far`, seen from `eye` metres above it as the lower half of the picture.
fn floor(far: f64, eye: f64) -> MeshData {
    let low = (far / eye).atan();
    let n = 180;
    let all: Vec<_> = (0..=n)
        .map(|i| {
            // from the angle under the camera: closer to the horizon each degree covers more ground
            let t = f64::from(i) / f64::from(n);
            let a = low * (1.0 - (1.0 - t) * (1.0 - t));
            ([eye * a.tan(), 0.0], 1.0 - a / FRAC_PI_2)
        })
        .collect();
    rings(256, &all, false, true)
}

/// The ground without what lies hidden under surfaces with real relief: these go down where they are low, and flat ground at
/// z = 0 would show there.
///
/// The floor stands at `at`, turned by `-turn` radians.
fn bared(mut floor: MeshData, s: &Scene, at: D3, turn: f64) -> MeshData {
    let world = s.world_matrices();
    // a surface from above, as squares it covers
    let mut under: Vec<(f64, HashSet<[i64; 2]>)> = vec![];
    for o in s.objects.iter().filter(|o| o.visible) {
        let ObjKind::Mesh(mi) = &o.kind else { continue };
        let Some(m) = s.mesh(mi.mesh).filter(|m| m.extras.contains_key(kiln_geo::relief::RAISED)) else { continue };
        let (MeshSrc::Inline(d), Some(w)) = (&m.src, world.get(&o.id)) else { continue };
        // a normal is not turned like a point: a thing 16 wide and 1 high would tip it over
        let o = kiln_ir::math::mat4_point(w, [0.0; 3]);
        let [a, b, c] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|k| {
            let q = kiln_ir::math::mat4_point(w, k);
            [q[0] - o[0], q[1] - o[1], q[2] - o[2]]
        });
        let cross = |a: D3, b: D3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let sides = [cross(b, c), cross(c, a), cross(a, b)];
        for p in &d.prims {
            let v: Vec<D3> = p.positions.iter().map(|p| kiln_ir::math::mat4_point(w, p.map(f64::from))).collect();
            // the raised mesh keeps the normals of the surface it was: a steep side of a stone is still ground
            let lies = |t: &[u32; 3]| {
                let i = t[0] as usize;
                let Some(n) = p.normals.get(i) else { return false };
                let n: D3 = std::array::from_fn(|k| (0..3).map(|j| sides[j][k] * f64::from(n[j])).sum());
                v[i][2].abs() < 0.5 && n[2].abs() > 0.5 * n[0].hypot(n[1]).hypot(n[2])
            };
            let flat: Vec<[u32; 3]> = p.indices.as_chunks::<3>().0.iter().filter(|t| lies(t)).copied().collect();
            let (lo, hi) = flat.iter().flatten().fold(([f64::MAX; 2], [f64::MIN; 2]), |(l, h), i| {
                let q = v[*i as usize];
                ([l[0].min(q[0]), l[1].min(q[1])], [h[0].max(q[0]), h[1].max(q[1])])
            });
            let cell = ((hi[0] - lo[0]).max(hi[1] - lo[1]) / 1024.0).max(0.04);
            let mut on = HashSet::new();
            for t in &flat {
                let q = t.map(|i| [v[i as usize][0] / cell, v[i as usize][1] / cell]);
                let side = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
                let r = |k: usize| (q.iter().map(|q| q[k]).fold(f64::MAX, f64::min).floor() as i64, q.iter().map(|q| q[k]).fold(f64::MIN, f64::max).floor() as i64);
                let ((x0, x1), (y0, y1)) = (r(0), r(1));
                for (x, y) in (x0..=x1).flat_map(|x| (y0..=y1).map(move |y| (x, y))) {
                    let p = [x as f64 + 0.5, y as f64 + 0.5];
                    let k = [side(q[0], q[1], p), side(q[1], q[2], p), side(q[2], q[0], p)];
                    if k.iter().all(|k| *k >= 0.0) || k.iter().all(|k| *k <= 0.0) {
                        on.insert([x, y]);
                    }
                }
            }
            under.push((cell, on));
        }
    }
    if under.is_empty() {
        return floor;
    }
    let (sin, cos) = (-turn).sin_cos();
    let p = &mut floor.prims[0];
    let place = |i: u32| {
        let q = p.positions[i as usize].map(f64::from);
        [q[0] * cos - q[1] * sin + at[0], q[0] * sin + q[1] * cos + at[1]]
    };
    let covered = |q: [f64; 2]| under.iter().any(|(c, on)| on.contains(&q.map(|x| (x / c).floor() as i64)));
    let left = p.indices.as_chunks::<3>().0.iter().filter(|t| {
        let q = t.map(place);
        let mix = |k: [f64; 3]| [0, 1].map(|i| q[0][i] * k[0] + q[1][i] * k[1] + q[2][i] * k[2]);
        let third = 1.0 / 3.0;
        ![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.5, 0.5, 0.0], [0.0, 0.5, 0.5], [0.5, 0.0, 0.5], [third; 3]].into_iter().all(|k| covered(mix(k)))
    });
    p.indices = left.flatten().copied().collect();
    floor
}

/// Every key of the scene, those of the cameras' shots and of the moves too.
pub(crate) fn tracks(s: &Scene, assets: &mut Assets) -> Vec<kiln_ir::Track> {
    let film = (s.has_shots() || s.has_moves()).then(|| crate::stage::Film::new(s, assets).ok()).flatten();
    film.map(|f| f.all).unwrap_or_else(|| {
        let mut t = vec![];
        for c in &s.clips {
            t.extend(load::clip_tracks(s, c, assets).map(|t| t.0).unwrap_or_default());
        }
        t
    })
}

/// The camera of the film at each of `frames` (`None` = without one), its place and lens (parts of the sensor), every shot and move of it done.
fn eyes(s: &Scene, frames: &[i32], assets: &mut Assets) -> Vec<Option<(Id, D3, f64)>> {
    let tracks = tracks(s, assets);
    let sample = |t: &kiln_ir::Track, f: f32| crate::extras::sample_at(t, f, s.timeline.fps);
    let hier = kiln_phys::setup::Hier::new(s, &tracks, &sample);
    let at = |f: &i32| {
        let c = s.active_camera(*f)?;
        let m = hier.world(c, f64::from(*f), &|_| None);
        let Some(ObjKind::Camera(k)) = s.object(c).map(|o| &o.kind) else { return None };
        let zoom = tracks.iter().rev().find(|t| t.target == c && t.prop == Prop::Lens && !t.times.is_empty());
        let lens = zoom.map_or(k.lens, |t| sample(t, *f as f32)[0]);
        Some((c, [m[0][3], m[1][3], m[2][3]], f64::from(lens / k.sensor)))
    };
    frames.iter().map(at).collect()
}

/// Where the picture of `s` was taken: `pano_at=`, else below the film's first camera.
pub fn stand(s: &Scene, p: &Pano, assets: &mut Assets) -> D3 {
    if let Some([x, y]) = p.at {
        return [f64::from(x), f64::from(y), 0.0];
    }
    eyes(s, &[s.timeline.start], assets)[0].map_or([0.0; 3], |c| c.1)
}

/// Place, lens (mm) and turn (degrees) of the camera that sees the photo of `s` as it was taken, over the ground at `at`; or so far
/// before the middle of the scene that what stands there is well in view. `None` without `world photo=`.
pub fn taken(s: &Scene, at: Option<[f32; 2]>, sensor: f32, assets: &Assets) -> Option<(D3, f64, [f64; 2])> {
    let p = s.world.pano.as_ref().filter(|p| p.photo.is_some())?;
    let e = facts(s, p, assets).ok()?.photo?;
    let [mm, up] = e.lens().camera(s.render.res);
    let high = f64::from(p.ground.unwrap_or(1.6));
    let turn = f64::from(s.world.rot[2]);
    let [w, h] = s.render.res.map(|x| f64::from(x.max(1)));
    let low = (0.6 * 18.0 / mm * h / w.max(h)).atan() - up.to_radians();
    let away = (high / low.max(0.03).tan()).max(0.5 * high);
    // a round number: of metres, or of the height it was held at for a table
    let step = if away >= 4.0 { 1.0 } else { 0.05 };
    let away = (away / step).ceil() * step;
    let [x, y] = p.at.or(at).map_or([-away * turn.sin(), -away * turn.cos()], |a| a.map(f64::from));
    Some(([x, y, high], mm * f64::from(sensor) / 36.0, [90.0 + up, -turn.to_degrees()]))
}

/// How the cameras of a film go through the place of its 360 picture.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ride {
    /// How far the dome is, metres.
    pub far: f64,
    /// How many pixels the far view slides in the frame in which it slides most, though a real one stands still; and that frame.
    pub slide: f64,
    pub frame: i32,
    /// And how many over the shot in which that is most.
    pub over: f64,
    /// How far the dome has to be for 2 pixels, metres.
    pub right: f64,
    /// The farthest a camera goes from where the picture was taken, over the ground, metres.
    pub away: f64,
    /// Pixels of the film for a degree in the middle of the picture, for the longest lens.
    pub sharp: f64,
}

/// [`Ride`] of `s`, which has a 360 picture.
///
/// ```
/// use kiln_io::{glb::Assets, pano::ride};
/// let s = kiln_lang::parse("kiln 1\nscene s\ntimeline fps=24 frames=0..10\nrender res=960x540\nworld pano=a.jpg ground=1.6 dome=30\n\
///     cam C lens=36 pos=0,0,1.6 rot=90,0,0\nclip c\ntrack c C.pos linear 0:0,0,1.6 10:1,0,1.6\n").unwrap();
/// let r = ride(&s, &mut Assets::new(".")).unwrap();
/// // 0.1 m a frame, 960 pixels focal length, 30 m away: 3.2 pixels; 48 m would be right
/// assert!((r.slide - 3.2).abs() < 0.01 && (r.over - 32.0).abs() < 0.1 && (r.right - 48.0).abs() < 0.1 && (r.away - 1.0).abs() < 1e-6, "{r:?}");
/// ```
pub fn ride(s: &Scene, assets: &mut Assets) -> Option<Ride> {
    let p = s.world.pano.as_ref()?;
    let frames: Vec<i32> = (s.timeline.start..=s.timeline.end.max(s.timeline.start)).collect();
    let eyes = eyes(s, &frames, assets);
    let at = p.at.map_or(eyes[0].map_or([0.0; 3], |c| c.1), |[x, y]| [f64::from(x), f64::from(y), 0.0]);
    let mut r = Ride { far: reach(s, p, at, assets), frame: frames[0], ..Ride::default() };
    let long = f64::from(s.render.res[0].max(s.render.res[1]));
    let len = |v: D3| v.iter().map(|x| x * x).sum::<f64>().sqrt();
    let mut from = eyes[0];
    for (i, e) in eyes.iter().enumerate() {
        let Some((c, q, lens)) = e else { continue };
        let f = lens * long;
        r.sharp = r.sharp.max(f * PI / 180.0);
        r.away = r.away.max((q[0] - at[0]).hypot(q[1] - at[1]));
        // the first frame of a shot: nothing slid
        let before = i.checked_sub(1).and_then(|i| eyes[i]).filter(|w| w.0 == *c);
        if before.is_none() {
            from = *e;
        }
        let gone = |was: D3| len(std::array::from_fn(|k| q[k] - was[k])) * f;
        r.over = r.over.max(from.map_or(0.0, |w| gone(w.1)) / r.far);
        if let Some((_, was, _)) = before {
            let px = gone(was);
            if px / r.far > r.slide {
                (r.slide, r.frame, r.right) = (px / r.far, frames[i], px / 2.0);
            }
        }
    }
    Some(r)
}

/// In which frame the camera sees most beside the photo of `world photo=`, and the share of the view that is.
pub fn beside(s: &Scene, lens: &crate::snap::Lens, assets: &mut Assets) -> Option<(i32, f64)> {
    let m = crate::far::Moves::new(s, assets);
    let sample = |t: &kiln_ir::Track, f: f32| crate::extras::sample_at(t, f, s.timeline.fps);
    let hier = kiln_phys::setup::Hier::new(s, &m.tracks, &sample);
    let (from, to) = (s.timeline.start, s.timeline.end.max(s.timeline.start));
    let (sin, cos) = f64::from(s.world.rot[2]).sin_cos();
    let share = |f: i32| -> Option<f64> {
        let id = s.active_camera(f)?;
        let ObjKind::Camera(k) = &s.object(id)?.kind else { return None };
        let v = crate::far::view(s, &m, &hier.world(id, f64::from(f), &|_| None), k, id, f, s.render.res).ok()?;
        let [lo, _, hi, _] = v.corners;
        const N: usize = 10;
        let out = (0..N * N).filter(|i| {
            let part = |k: usize, i: usize| lo[k] + (hi[k] - lo[k]) * (i as f64 + 0.5) / N as f64;
            let (x, y) = (part(0, i % N), part(1, i / N));
            let d: D3 = std::array::from_fn(|k| v.axes[2][k] + x * v.axes[0][k] + y * v.axes[1][k]);
            !lens.inside([d[0] * cos - d[1] * sin, d[0] * sin + d[1] * cos, d[2]])
        });
        Some(out.count() as f64 / (N * N) as f64)
    };
    let step = ((to - from) / 100 + 1) as usize;
    (from..=to).step_by(step).chain([to]).filter_map(|f| Some((f, share(f)?))).max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
}

/// How far the dome of `s` is from [`stand`], metres: `dome=`, else 30 with ground (more from high up), 400 without, and past
/// everything there is.
pub fn reach(s: &Scene, p: &Pano, at: D3, assets: &mut Assets) -> f64 {
    if let Some(d) = p.dome {
        return f64::from(d);
    }
    let mut far: f64 = 0.0;
    for b in crate::bounds::bounds_with(s, assets, &s.world_matrices()).values() {
        let [x, y] = [0, 1].map(|k| (b[0][k] - at[k]).abs().max((b[1][k] - at[k]).abs()));
        far = far.max(x.hypot(y));
    }
    (far * 1.2).max(p.ground.map_or(400.0, |h| f64::from(h * 12.0).max(30.0)))
}

/// The lamps of `s` that are suns: the light of each on flat ground.
fn suns(s: &Scene) -> Vec<D3> {
    let at = s.world_matrices();
    let one = |o: &Object| match &o.kind {
        ObjKind::Light(l) if l.kind == LightKind::Sun && o.visible => {
            let m = at.get(&o.id)?;
            let z = [m[0][2], m[1][2], m[2][2]].map(f64::from);
            let up = z[2] / z.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
            Some(l.rgb().map(|c| f64::from(c) * crate::sun_w_m2(l.power) * up.max(0.0)))
        }
        _ => None,
    };
    s.objects.iter().filter_map(one).collect()
}

impl Facts {
    /// What `suns` of a scene leave of `strength`. A photo has one light for all: beside a sun that of its sky is the smaller part.
    fn left(&self, strength: f64, suns: &[D3]) -> f64 {
        if self.photo.is_none() || suns.is_empty() {
            return strength;
        }
        let all = strength * luma(self.flat);
        strength * (1.0 - suns.iter().map(|c| luma(*c)).sum::<f64>() / all.max(1e-9)).max(SHADE)
    }
}

/// The light of the picture a scene stands in (`world photo=` or `pano=`), for whoever judges the lamps beside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gives {
    /// On flat ground without the sun in it, W/m2 (luminance), as `world strength=` and the suns of the scene leave it.
    pub soft: f64,
    /// Towards the sun in it, as it lies with `rot=0`, and the light of that at `strength=1` on a face turned to it.
    pub sun: Option<(D3, f64)>,
}

/// [`Gives`]; `None` for a scene that stands in no picture, or in one that cannot be read.
pub fn gives(s: &Scene, assets: &Assets) -> Option<Gives> {
    let f = facts(s, s.world.pano.as_ref()?, assets).ok()?;
    let soft = luma(f.flat) * f.left(s.world.strength.into(), &suns(s));
    Some(Gives { soft, sun: f.sun.map(|x| (x.dir, luma(x.color.map(f64::from)) * f64::from(x.power))) })
}

/// `s` with its 360 picture as a dome, ground and light; as it is without one.
pub(crate) fn lit<'a>(s: Cow<'a, Scene>, assets: &mut Assets) -> Result<Cow<'a, Scene>, Error> {
    let Some(p) = s.world.pano.clone() else { return Ok(s) };
    let f = if film(&p.file) {
        let (f, files) = facts_of_film(&s, &p, assets)?;
        if p.file.contains('#') {
            // each counts for [`Assets::unchanged`], and the first one that is not there: it may come
            (0..=files.len() as i32).for_each(|i| drop(assets.path(&crate::gas::of_frame(&p.file, s.timeline.start + i))));
        }
        assets.reel = Some(Reel { files, first: s.timeline.start, view: s.render.view.clone(), parts: f.parts });
        f
    } else {
        facts(&s, &p, assets)?
    };
    let mut s = s.into_owned();
    if !s.objects.iter().any(|o| matches!(o.kind, ObjKind::Camera(_))) {
        // a file written by hand: it is seen as the photo was taken, as after an edit
        if let Some((pos, mm, [x, z])) = taken(&s, None, 36.0, assets) {
            let mut o = Object::new(Id(0), "photo camera");
            o.kind = ObjKind::Camera(kiln_ir::Camera { lens: mm as f32, ..Default::default() });
            o.xf.pos = pos.map(|v| v as f32);
            o.xf.rot = [x, 0.0, z].map(|v| v.to_radians() as f32);
            s.add_object(o);
        }
    }
    let at = stand(&s, &p, assets);
    let far = reach(&s, &p, at, assets);
    let (strength, turn) = (f64::from(s.world.strength), s.world.rot[2]);
    // a scene with a sun of its own: that of the picture goes
    let suns = suns(&s);
    let own = !suns.is_empty();
    s.world.hdri = Some(f.files[usize::from(own)].clone());
    // `strength` is for the things in a photo: it was taken as bright as it is
    let strength_seen = if f.photo.is_some() { 1.0 } else { strength };
    s.world.strength = f.left(strength, &suns) as f32;
    s.world.rot = [0.0, 0.0, turn];
    s.world.pano = None;
    let lens = f.photo.map(|e| e.lens());
    let as_seen = |m: MeshData, eye: f64| match &lens {
        // it looks along +y, a picture of everything has its middle at +x
        Some(l) => from_photo(m, eye, l),
        None => m,
    };
    let ground = p.ground.map(|h| bared(as_seen(floor(far, f64::from(h)), h.into()), &s, at, f64::from(turn)));
    let mut add = |name: &str, data: MeshData, file: &str, tint: D3, seen: bool, z: f64| {
        let (mat, mesh) = (s.alloc_id(), s.alloc_id());
        let mut m = Material::new(mat, name);
        m.base = [tint[0] as f32, tint[1] as f32, tint[2] as f32, 1.0];
        (m.unlit, m.rough, m.specular) = (seen, 1.0, 0.0);
        m.extras.insert("kiln_full".into(), true.into());
        m.tex.push(Tex { slot: TexSlot::Base, src: AssetRef::parse(file), uv: 0, xf: None, wrap: Wrap::Clamp, filter: Filter::Linear });
        s.materials.push(m);
        s.meshes.push(Mesh { id: mesh, name: name.into(), src: MeshSrc::Inline(Box::new(data)), mats: vec![mat], targets: vec![], extras: Default::default() });
        let mut o = Object::new(Id(0), name);
        o.kind = ObjKind::Mesh(MeshInst { mesh, skin: None, morph: vec![], outline: None });
        o.xf.pos = [at[0] as f32, at[1] as f32, z as f32];
        o.xf.rot = [0.0, 0.0, -turn];
        o.shadow = false;
        s.add_object(o);
    };
    let eye = p.ground.map(f64::from);
    let k = f64::from(f.parts[0]) * strength_seen;
    add(SCREENS[0], as_seen(dome(far, eye), eye.unwrap_or(0.0)), &f.files[2], [k; 3], true, if eye.is_some() { 0.0 } else { at[2] });
    if let Some(t) = f.photo.as_ref().map(|e| stands(&p, e, 0.98 * far, assets)).transpose()?.flatten() {
        add("photo stands", t.mesh, &f.files[2], [k; 3], true, 0.0);
    }
    if eye.is_some() {
        // as bright in this light as in the picture
        let k = f64::from(f.parts[1]) * strength_seen * PI;
        let sun = f.sun.filter(|_| !own).map_or([0.0; 3], |s| s.color.map(|c| f64::from(c * s.power) * s.dir[2].max(0.0)));
        let light: D3 = std::array::from_fn(|c| (f.flat[c] + sun[c]) * strength + suns.iter().map(|s| s[c]).sum::<f64>());
        add(SCREENS[1], ground.unwrap_or_default(), &f.files[3], light.map(|e| k / e.max(1e-6)), false, 0.0);
    }
    for o in &mut s.objects {
        if let ObjKind::Camera(c) = &mut o.kind {
            c.clip[1] = c.clip[1].max(3.0 * far as f32);
        }
    }
    Ok(Cow::Owned(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agx(p: P) -> P {
        agx_seen(p, None)
    }

    /// A clear sky with its sun over dull ground.
    fn place(sun: D3) -> Map {
        let (w, h) = (1024, 512);
        let l = sun.iter().map(|x| x * x).sum::<f64>().sqrt();
        let sun = sun.map(|x| x / l);
        let mut m = Map { w, h, px: vec![[0.0; 3]; w * h] };
        for i in 0..w * h {
            let d = m.dir(i);
            let c = d.iter().zip(sun).map(|(a, b)| a * b).sum::<f64>().clamp(-1.0, 1.0);
            let glare = 1.5 * (-(c.acos().to_degrees()) / 6.0).exp() as f32;
            m.px[i] = if c > 0.7f64.to_radians().cos() {
                [9000.0, 8500.0, 8000.0]
            } else if d[2] > 0.0 {
                [0.25 + glare, 0.4 + glare, 0.8 + glare]
            } else {
                [0.2, 0.18, 0.12]
            };
        }
        m
    }

    fn photo(m: &Map) -> Map {
        m.each(|p| agx(p).map(|x| (x * 255.0).round() / 255.0))
    }

    #[test]
    fn a_photo_goes_back_to_the_colours_the_view_shows_it_with() {
        for p in [[0.02, 0.02, 0.02], [0.18, 0.18, 0.18], [0.5, 0.3, 0.1], [0.2, 0.5, 1.5], [2.0, 2.0, 2.0], [0.53, 0.03, 0.03], [0.03, 0.2, 0.02]] {
            let seen = Map { w: 1, h: 1, px: vec![agx(p)] };
            let again = agx(Undo::of("AgX").map(&seen).px[0]);
            assert!(seen.px[0].iter().zip(again).all(|(a, b)| (a - b).abs() < 0.01), "{p:?}: {:?} {again:?}", seen.px[0]);
        }
        // Blender shows middle grey as 0.5 or so
        assert!((agx([0.18; 3])[1] - 0.46).abs() < 0.05, "{:?}", agx([0.18; 3]));
    }

    #[test]
    fn finds_the_sun_that_burnt_out_in_a_photo() {
        let dir_of = std::env::temp_dir().join(format!("kiln-pano-{}", std::process::id()));
        for (i, to) in [[0.6, 0.3, 0.5], [-0.9, 0.02, 0.2], [0.1, -0.5, 0.9], [-0.5, -0.7, 0.1]].into_iter().enumerate() {
            let real = place(to);
            let f = work(&photo(&real), &photo(&real), &photo(&real), false, "AgX", &dir_of, &format!("a{i}")).unwrap();
            let r = work(&real, &real, &real, true, "AgX", &dir_of, &format!("b{i}")).unwrap();
            let (a, b) = (f.sun.expect("a sun"), r.sun.expect("a sun"));
            let off = a.dir.iter().zip(b.dir).map(|(x, y)| x * y).sum::<f64>().clamp(-1.0, 1.0).acos().to_degrees();
            assert!(off < 3.0, "{to:?}: {off} degrees");
            // a sunny day stays one
            assert!(f.sunny > 0.4 && a.color[0] >= a.color[2], "{to:?}: {} {:?}", f.sunny, a.color);
            assert!(f.horizon[0].abs() < 2.0 && f.seam < 3.0, "{:?} {}", f.horizon, f.seam);
            let g = got(&put(&f)).unwrap();
            assert!(g.files == f.files && (g.sun.unwrap().height() - a.height()).abs() < 1e-6 && (g.parts[1] - f.parts[1]).abs() < 1e-6);
        }
        // a white sky has none
        let mut white = place([0.0, 0.0, 1.0]);
        let half = white.px.len() / 2;
        white.px[..half].fill([20.0; 3]);
        let f = work(&photo(&white), &photo(&white), &photo(&white), false, "AgX", &dir_of, "white").unwrap();
        assert!(f.sun.is_none() && f.sunny == 0.0);
        std::fs::remove_dir_all(dir_of).ok();
    }

    /// How strong the light was cannot be seen in a photo, but it is about the same in all: more over snow, less in a dark place.
    #[test]
    fn a_photo_gives_the_light_that_photos_are_taken_in() {
        let dir_of = std::env::temp_dir().join(format!("kiln-shot-{}", std::process::id()));
        let of = |n: &str, ground: f32, sky: f32| {
            let mut m = Map { w: 512, h: 256, px: vec![[0.0; 3]; 512 * 256] };
            for i in 0..m.px.len() {
                m.px[i] = if m.dir(i)[2] > 0.0 { [sky * 0.8, sky, sky * 1.2] } else { [ground; 3] };
            }
            let on: Vec<bool> = (0..m.px.len()).map(|i| m.dir(i)[0] > 0.8).collect();
            let seen = photo(&m);
            let f = of_part(&seen, &seen, &seen, false, "AgX", &dir_of, n, Some((&seen, &on))).unwrap();
            f64::from(lum(f.flat.map(|x| x as f32)))
        };
        for (n, ground) in [("soil", 0.03), ("grass", 0.1), ("road", 0.3)] {
            let e = of(n, ground, 0.5);
            assert!((e / DAY - 1.0).abs() < 0.1, "{n}: {e}");
        }
        let snow = of("snow", 2.0, 2.0);
        assert!((snow / (PI * 2.0 / SNOW) - 1.0).abs() < 0.1, "{snow}");
        assert!(of("night", 0.005, 0.02) < 0.2 * DAY);
        std::fs::remove_dir_all(dir_of).ok();
    }

    #[test]
    fn strength_changes_the_things_and_not_the_photo() {
        let dir = std::env::temp_dir().join(format!("kiln-shot-strength-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_fn(320, 240, |_, y| image::Rgb(if y < 120 { [120, 150, 190] } else { [90, 80, 70] })).save(dir.join("a.png")).unwrap();
        let mut a = Assets::new(&dir);
        let mut at = |strength: f32| {
            let mut s = Scene::new("s");
            s.world.pano = Some(Pano { file: "a.png".into(), ground: Some(1.6), dome: None, at: None, photo: Some(Default::default()), depth: None });
            s.world.strength = strength;
            let t = lit(Cow::Owned(s), &mut a).unwrap().into_owned();
            let base = |n: &str| t.materials.iter().find(|m| m.name == n).unwrap().base;
            (t.world.strength, base(SCREENS[0]), base(SCREENS[1]))
        };
        let (all, some) = (at(1.0), at(0.25));
        assert_eq!((all.0, some.0, all.1), (1.0, 0.25, some.1));
        // the ground takes a quarter of the light and shows the same
        assert!((0..3).all(|k| (some.2[k] / all.2[k] - 4.0).abs() < 0.01), "{all:?} {some:?}");
        std::fs::remove_dir_all(dir).ok();
    }

    /// Who judges the lamps beside a photo hears of the light it is drawn with.
    #[test]
    fn the_light_of_a_photo_is_told_as_it_is_drawn() {
        let dir = std::env::temp_dir().join(format!("kiln-shot-gives-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_fn(320, 240, |_, y| image::Rgb(if y < 120 { [120, 150, 190] } else { [90, 80, 70] })).save(dir.join("a.png")).unwrap();
        let mut a = Assets::new(&dir);
        assert_eq!(gives(&Scene::new("s"), &a), None);
        let mut of = |more: &str| {
            let s = kiln_lang::parse(&format!("kiln 1\nscene s\nworld photo=\"a.png\"{more}\n")).unwrap();
            let soft = gives(&s, &a).unwrap().soft;
            (soft, f64::from(lit(Cow::Owned(s), &mut a).unwrap().world.strength))
        };
        let (day, all) = of("");
        assert!((0.5 * DAY..2.0 * DAY).contains(&day) && all == 1.0, "{day} {all}");
        for more in [" strength=0.5", "\nlight Sun sun strength=2 rot=40,0,0", "\nlight Sun sun strength=50 rot=40,0,0"] {
            let (soft, left) = of(more);
            assert!(left < 0.9 && (soft / day - left).abs() < 1e-3, "{more}: {soft} of {day}, drawn with {left}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    /// A file written by hand has no line for the camera of its photo: it is seen as the photo was taken all the same.
    #[test]
    fn a_photo_brings_its_camera_into_a_file_without_one() {
        let dir = std::env::temp_dir().join(format!("kiln-shot-camera-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_fn(320, 240, |_, y| image::Rgb(if y < 96 { [120, 150, 190] } else { [90, 80, 70] })).save(dir.join("a.png")).unwrap();
        let mut a = Assets::new(&dir);
        let mut of = |more: &str| {
            let t = format!("kiln 1\nscene s\nrender res=640x480\nworld photo=\"a.png\" ground=1.5 lens=28 horizon=0.4 rot=0,0,90\n{more}");
            let t = lit(Cow::Owned(kiln_lang::parse(&t).unwrap()), &mut a).unwrap().into_owned();
            let cams: Vec<_> = t.objects.iter().filter_map(|o| if let ObjKind::Camera(c) = &o.kind { Some((o.name.clone(), o.xf.pos, o.xf.rot[0].to_degrees(), c.lens)) } else { None }).collect();
            let ground = t.objects.iter().find(|o| o.name == SCREENS[1]).unwrap().xf.pos;
            assert_eq!(cams.len(), 1, "{cams:?}");
            (cams[0].clone(), ground)
        };
        let ((name, pos, tilt, lens), ground) = of("");
        // eye level is over the middle: it looks down, from the west to the middle, as the photo was turned; the ground is laid out from there
        assert!(name == "photo camera" && pos[0] < -1.0 && pos[1].abs() < 1e-3 && pos[2] == 1.5 && tilt < 89.0, "{pos:?} {tilt}");
        assert!((lens - 28.0).abs() < 0.5 && ground[0] == pos[0], "{lens} {ground:?}");
        // a camera of its own stays alone
        assert_eq!(of("cam Mine pos=1,2,3\n").0 .0, "Mine");
        std::fs::remove_dir_all(dir).ok();
    }

    /// What the ground shows at a distance is what the picture has at the angle it is seen under.
    #[test]
    fn the_ground_ends_where_the_trees_start() {
        // a meadow with trees that start 11 degrees under the horizon on one side and 8 on the other
        let rough = |i: usize| 0.9 + 0.2 * ((i * 7919 % 101) as f32 / 101.0);
        let place = |foot: &dyn Fn(usize) -> f64| Map {
            w: 1024,
            h: 512,
            px: (0..1024 * 512)
                .map(|i| {
                    let up = (256.0 - (i / 1024) as f64) * 180.0 / 512.0;
                    let c = if up > 20.0 { [0.5, 0.7, 1.0] } else if up > -foot(i % 1024) { [0.02, 0.03, 0.01] } else { [0.1, 0.2, 0.05] };
                    c.map(|x| x * rough(i))
                })
                .collect(),
        };
        let [far, mid, near] = foot(&place(&|x| if x < 512 { 11.0 } else { 8.0 })).unwrap();
        assert!((far - 8.0).abs() < 0.5 && (mid - 9.5).abs() < 2.0 && (near - 11.0).abs() < 0.5, "{far} {mid} {near}");
        // trunks at every distance are no edge that goes round, and a bare place has none
        assert_eq!(foot(&place(&|x| 2.0 + (x / 8 * 37 % 23) as f64)), None);
        assert_eq!(foot(&place(&|_| -20.0)), None);
    }

    #[test]
    fn ground_is_as_far_as_the_height_of_the_camera_says() {
        for eye in [0.5, 1.6, 8.0] {
            let d = floor(30.0, eye);
            let p = &d.prims[0];
            for (q, uv) in p.positions.iter().zip(&p.uv0) {
                let r = f64::from(q[0]).hypot(f64::from(q[1]));
                let under = f64::from(1.0 - uv[1]) * FRAC_PI_2;
                assert!((r - eye * under.tan()).abs() < 1e-3 * r.max(1.0), "{eye}: {r} {under}");
            }
            let far = p.positions.iter().map(|q| q[0].hypot(q[1])).fold(0.0, f32::max);
            assert!((far - 30.0).abs() < 1e-3 && p.normals.iter().all(|n| n[2] == 1.0));
            // the dome goes on where it ends
            let low = dome(30.0, Some(eye)).prims[0].positions.iter().filter(|q| q[2].abs() < 1e-3).map(|q| q[0].hypot(q[1])).fold(0.0, f32::max);
            assert!((low - 30.0).abs() < 1e-3, "{low}");
        }
        // faces look at the camera
        for (d, to) in [(floor(30.0, 1.6), 1.0), (dome(400.0, None), -1.0)] {
            let p = &d.prims[0];
            for t in p.indices.chunks(3) {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| p.positions[i as usize]);
                let (u, v): (P, P) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let out = if to > 0.0 { n[2] } else { n[0] * a[0] + n[1] * a[1] + n[2] * a[2] };
                assert!(out * to >= 0.0, "{a:?} {b:?} {c:?}");
            }
        }
    }

    #[test]
    fn a_film_shows_the_picture_of_the_frame_and_keeps_its_light() {
        let dir = std::env::temp_dir().join(format!("kiln-pano-film-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 5..9u32 {
            let px = image::RgbImage::from_fn(128, 64, |_, y| if y < 32 { image::Rgb([40 * (f - 4) as u8; 3]) } else { image::Rgb([90, 80, 70]) });
            px.save(dir.join(format!("p_{f:04}.png"))).unwrap();
        }
        let mut s = Scene::new("s");
        s.world.pano = Some(Pano { file: "p_####.png".into(), ground: Some(1.6), dome: None, at: None, photo: None, depth: None });
        (s.timeline.start, s.timeline.end) = (5, 20);
        s.render.view = "Standard".into();
        let mut a = Assets::new(&dir);
        let light = |s: &Scene| s.world.hdri.clone();
        let one = light(&lit(Cow::Borrowed(&s), &mut a).unwrap());
        let r = a.reel.take().unwrap();
        assert_eq!([0.0, 5.0, 6.4, 8.0, 20.0].map(|f| r.index(f)), [0, 0, 1, 3, 3]);
        let sky = |i: usize| r.screens(i).unwrap()[0].2[0];
        // the numbers of the picture itself, a brighter sky from frame to frame, and the noise of at most one step
        assert!((0..4).all(|i| sky(i).abs_diff(40 * (i as u8 + 1)) <= 1), "{:?}", [sky(0), sky(1), sky(3)]);
        assert_eq!(one, light(&lit(Cow::Borrowed(&s), &mut a).unwrap()));
        let f = facts(&s, s.world.pano.as_ref().unwrap(), &a).unwrap();
        assert!(f.film.is_some_and(|(n, stops)| n == 4 && stops > 0.5), "{f:?}");
        s.timeline.start = 1;
        assert!(facts(&s, s.world.pano.as_ref().unwrap(), &a).unwrap_err().to_string().contains("p_0001.png is not there"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// A small red thing that goes over dark ground is as bright on the screen as in the film.
    #[test]
    fn a_bright_thing_on_dark_ground_is_not_cut() {
        let dir = std::env::temp_dir().join(format!("kiln-pano-bright-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..4u32 {
            let on = |x: u32, y: u32| (40 + 100 * f..52 + 100 * f).contains(&x) && (150..156).contains(&y);
            let px = image::RgbImage::from_fn(512, 256, |x, y| image::Rgb(if y < 128 { [120, 150, 200] } else if on(x, y) { [183, 54, 41] } else { [70, 80, 40] }));
            px.save(dir.join(format!("p_{f:04}.png"))).unwrap();
        }
        let mut s = Scene::new("s");
        s.world.pano = Some(Pano { file: "p_####.png".into(), ground: Some(1.6), dome: None, at: None, photo: None, depth: None });
        (s.timeline.start, s.timeline.end) = (0, 3);
        s.render.view = "AgX".into();
        let mut a = Assets::new(&dir);
        lit(Cow::Borrowed(&s), &mut a).unwrap();
        let r = a.reel.take().unwrap();
        let want = light_of([183.0 / 255.0, 54.0 / 255.0, 41.0 / 255.0], "AgX");
        for f in 0..4 {
            let (w, _, px) = &r.screens(f).unwrap()[1];
            let i = 4 * ((153 - 128) * w + 46 + 100 * f);
            let red = srgb_to(f32::from(px[i]) / 255.0) * r.parts[1];
            assert!((red / want[0] - 1.0).abs() < 0.03, "f{f}: {red} instead of {}", want[0]);
        }
        std::fs::remove_dir_all(dir).ok();
    }

    /// A film keeps its red, with its colours named and without.
    #[test]
    fn a_film_is_read_with_the_colours_players_take() {
        let dir = std::env::temp_dir().join(format!("kiln-pano-red-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = Timeline { start: 0, end: 0, ..Scene::new("s").timeline };
        for (i, (size, made, says)) in
            [("1440x720", "bt709", "unknown"), ("640x320", "bt601", "unknown"), ("1440x720", "bt601", "smpte170m"), ("640x320", "bt709", "bt709")].into_iter().enumerate()
        {
            let vf = format!("color=c=0xC03020:s={size}:d=0.1,format=rgb24,scale=out_color_matrix={made}:out_range=tv,format=yuv444p,setparams=range=tv:colorspace={says}");
            let film = format!("f{i}.mkv");
            let made = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", &vf, "-frames:v", "1", "-c:v", "ffv1"])
                .arg(dir.join(&film))
                .output()
                .unwrap();
            assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
            let px = image::open(&pictures(&film, &t, &dir).unwrap()[0]).unwrap().to_rgb8();
            let px = px.get_pixel(px.width() / 2, px.height() / 2).0;
            assert!(px.iter().zip([0xC0u8, 0x30, 0x20]).all(|(a, b)| a.abs_diff(b) <= 3), "{size} {says}: {px:?}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_ground_leaves_room_for_relief() {
        let mut s = kiln_lang::parse("kiln 1\nscene s\nmesh p plane size=4\nobj A mesh=p pos=1,0,0.01 rot=0,0,30\n").unwrap();
        let all = floor(30.0, 1.6);
        let area = |d: &MeshData| {
            let p = &d.prims[0];
            let of = |t: &[u32; 3]| {
                let [a, b, c] = t.map(|i| p.positions[i as usize].map(f64::from));
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0
            };
            p.indices.as_chunks::<3>().0.iter().map(of).sum::<f64>()
        };
        let whole = area(&all);
        assert!(area(&bared(all.clone(), &s, [0.0; 3], 0.0)) == whole, "a flat thing on it hides nothing");
        // furrows with sides of 76 degrees, as between stones
        let n = 80u32;
        let mut d = crate::prim::build(&kiln_ir::Prim::Plane { size: 4.0 });
        let p = &mut d.prims[0];
        let at = |i: u32| f64::from(i) / f64::from(n) * 4.0 - 2.0;
        p.positions = (0..=n).flat_map(|x| [-2.0, 2.0].map(|y| [at(x) as f32, y, if x % 2 == 0 { 0.0 } else { -0.2 }])).collect();
        p.normals = vec![[0.0, 0.0, 1.0]; p.positions.len()];
        p.uv0 = vec![[0.0; 2]; p.positions.len()];
        p.tangents.clear();
        p.indices = (0..n).map(|x| 2 * x).flat_map(|a| [a, a + 2, a + 3, a, a + 3, a + 1]).collect();
        s.meshes[0].src = MeshSrc::Inline(Box::new(d));
        s.meshes[0].extras.insert(kiln_geo::relief::RAISED.into(), true.into());
        // 16 square metres less a rim, and those under the surface, also when the place is turned and stands elsewhere
        for (at, turn) in [([0.0; 3], 0.0f64), ([0.7, -0.4, 0.0], 1.4)] {
            let left = bared(all.clone(), &s, at, turn);
            let gone = whole - area(&left);
            assert!((14.0..=16.1).contains(&gone), "{gone}");
            let (p, back) = (&left.prims[0], 30f64.to_radians());
            let turned = |[x, y]: [f64; 2], a: f64| [x * a.cos() - y * a.sin(), x * a.sin() + y * a.cos()];
            for t in p.indices.as_chunks::<3>().0 {
                let q = t.map(|i| p.positions[i as usize].map(f64::from));
                let c = turned([0, 1].map(|k| (q[0][k] + q[1][k] + q[2][k]) / 3.0), -turn);
                let c = turned([c[0] + at[0] - 1.0, c[1] + at[1]], -back);
                assert!(c[0].abs().max(c[1].abs()) > 1.8, "ground is left under it at {c:?}");
            }
        }
        // a small mesh made 16 times as wide, with heaps that lean by 27 degrees
        let gone = whole - area(&bared(all.clone(), &s, [0.0; 3], 0.0));
        let mut wide = s.clone();
        let MeshSrc::Inline(d) = &mut wide.meshes[0].src else { panic!() };
        d.prims[0].positions.iter_mut().for_each(|p| *p = [p[0] / 16.0, p[1] / 16.0, p[2]]);
        d.prims[0].normals.iter_mut().for_each(|n| *n = [0.5 * 16.0 / 8.0623, 0.0, 1.0 / 8.0623]);
        wide.objects[0].xf.scale = [16.0, 16.0, 1.0];
        assert!((whole - area(&bared(all.clone(), &wide, [0.0; 3], 0.0)) - gone).abs() < 0.01);
        // up in the air it covers nothing
        s.objects[0].xf.pos[2] = 0.8;
        assert!(area(&bared(all, &s, [0.0; 3], 0.0)) == whole);
    }
}

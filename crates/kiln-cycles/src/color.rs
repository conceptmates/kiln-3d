//! Scene-linear render -> display PNG, the way Blender 5.3.1 does it for an sRGB display:
//! compositor Glare (Bloom) in linear, exposure, view transform (AgX through Blender's own
//! `AgX_Base_sRGB.cube`, or Standard), display gamma, 8-bit.
use kiln_ir::Bloom;
use std::path::Path;

/// A linear RGB float image, row-major, top row first.
#[derive(Clone, Debug, PartialEq)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 3]>,
}

/// Read the first RGBA layer of an EXR (alpha dropped).
pub fn read_exr(p: &Path) -> Result<Img, String> {
    use exr::prelude::*;
    let im = read_first_rgba_layer_from_file(
        p,
        |res, _| {
            (
                res.width(),
                res.height(),
                vec![[0f32; 3]; res.width() * res.height()],
            )
        },
        |(w, _, buf), pos, (r, g, b, _a): (f32, f32, f32, f32)| {
            buf[pos.y() * *w + pos.x()] = [r, g, b]
        },
    )
    .map_err(|e| format!("{}: {e}", p.display()))?;
    let (w, h, px) = im.layer_data.channel_data.pixels;
    Ok(Img { w, h, px })
}

/// Linear Rec.709 -> Linear FilmLight E-Gamut (Blender config.ocio, through ACES2065-1; measured
/// with PyOpenColorIO 2.6).
pub const REC709_TO_EGAMUT: [[f32; 3]; 3] = [
    [0.559_371_1, 0.304_783_34, 0.135_845_56],
    [0.076_220_706, 0.787_971_8, 0.135_807_47],
    [0.065_526_71, 0.164_546_76, 0.769_926_5],
];
const LG2_MIN: f32 = -12.47393;
const LG2_MAX: f32 = 12.526_069;

/// A 3D LUT (`.cube`, red fastest), sampled tetrahedrally.
#[derive(Clone, Debug)]
pub struct Lut3 {
    pub n: usize,
    pub data: Vec<[f32; 3]>,
}

impl Lut3 {
    /// Parse a `.cube` file (`LUT_3D_SIZE`, domain 0..1).
    ///
    /// ```
    /// let l = kiln_cycles::color::Lut3::parse("LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n").unwrap();
    /// assert_eq!(l.apply([0.25, 0.5, 0.75]), [0.25, 0.5, 0.75]);
    /// ```
    pub fn parse(src: &str) -> Result<Lut3, String> {
        let mut n = 0;
        let mut data = Vec::new();
        for l in src.lines() {
            let l = l.trim();
            if l.is_empty()
                || l.starts_with('#')
                || l.starts_with("TITLE")
                || l.starts_with("DOMAIN")
            {
                continue;
            }
            if let Some(x) = l.strip_prefix("LUT_3D_SIZE") {
                n = x.trim().parse().map_err(|_| "bad LUT_3D_SIZE")?;
                continue;
            }
            if l.starts_with("LUT_") {
                return Err(format!("unsupported cube line {l}"));
            }
            let v: Vec<f32> = l
                .split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect();
            if v.len() == 3 {
                data.push([v[0], v[1], v[2]]);
            }
        }
        if n < 2 || data.len() != n * n * n {
            return Err(format!("cube: size {n}, {} entries", data.len()));
        }
        Ok(Lut3 { n, data })
    }

    fn at(&self, r: usize, g: usize, b: usize) -> [f32; 3] {
        self.data[r + self.n * (g + self.n * b)]
    }

    /// Tetrahedral interpolation (OCIO's `interpolation: tetrahedral`), input clamped to 0..1.
    pub fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        let m = (self.n - 1) as f32;
        let mut i0 = [0usize; 3];
        let mut f = [0f32; 3];
        for k in 0..3 {
            let x = c[k].clamp(0.0, 1.0) * m;
            let i = (x.floor() as usize).min(self.n - 2);
            i0[k] = i;
            f[k] = x - i as f32;
        }
        let (r, g, b) = (i0[0], i0[1], i0[2]);
        let (fr, fg, fb) = (f[0], f[1], f[2]);
        let c000 = self.at(r, g, b);
        let c111 = self.at(r + 1, g + 1, b + 1);
        let mix = |w: [(f32, [f32; 3]); 4]| -> [f32; 3] {
            let mut o = [0f32; 3];
            for (wt, v) in w {
                for k in 0..3 {
                    o[k] += wt * v[k];
                }
            }
            o
        };
        if fr > fg {
            if fg > fb {
                mix([
                    (1.0 - fr, c000),
                    (fr - fg, self.at(r + 1, g, b)),
                    (fg - fb, self.at(r + 1, g + 1, b)),
                    (fb, c111),
                ])
            } else if fr > fb {
                mix([
                    (1.0 - fr, c000),
                    (fr - fb, self.at(r + 1, g, b)),
                    (fb - fg, self.at(r + 1, g, b + 1)),
                    (fg, c111),
                ])
            } else {
                mix([
                    (1.0 - fb, c000),
                    (fb - fr, self.at(r, g, b + 1)),
                    (fr - fg, self.at(r + 1, g, b + 1)),
                    (fg, c111),
                ])
            }
        } else if fb > fg {
            mix([
                (1.0 - fb, c000),
                (fb - fg, self.at(r, g, b + 1)),
                (fg - fr, self.at(r, g + 1, b + 1)),
                (fr, c111),
            ])
        } else if fb > fr {
            mix([
                (1.0 - fg, c000),
                (fg - fb, self.at(r, g + 1, b)),
                (fb - fr, self.at(r, g + 1, b + 1)),
                (fr, c111),
            ])
        } else {
            mix([
                (1.0 - fg, c000),
                (fg - fr, self.at(r, g + 1, b)),
                (fr - fb, self.at(r + 1, g + 1, b)),
                (fb, c111),
            ])
        }
    }
}

/// sRGB piecewise encoding.
///
/// ```
/// assert!((kiln_cycles::color::srgb_oetf(0.18) - 0.4613).abs() < 1e-3);
/// ```
pub fn srgb_oetf(x: f32) -> f32 {
    if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// View transforms this module implements.
#[derive(Clone, Debug)]
pub enum ViewTf {
    /// AgX Base, sRGB display.
    Agx(Lut3),
    /// sRGB piecewise.
    Standard,
}

/// Display settings: view transform, exposure (stops), gamma.
#[derive(Clone, Debug)]
pub struct View {
    pub tf: ViewTf,
    pub exposure: f32,
    pub gamma: f32,
}

/// The colour-management dir of a Blender `config.ocio`.
fn lut_path(ocio: &Path) -> std::path::PathBuf {
    ocio.parent()
        .unwrap_or(Path::new("."))
        .join("luts/AgX_Base_sRGB.cube")
}

impl View {
    /// `view` = "AgX" | "Standard"; `look` must be "None". `ocio` = Blender's `config.ocio`.
    pub fn new(
        view: &str,
        look: &str,
        exposure: f32,
        gamma: f32,
        ocio: &Path,
    ) -> Result<View, String> {
        if !(look.is_empty() || look == "None") {
            return Err(format!("look {look}"));
        }
        let tf = match view {
            "AgX" => {
                let p = lut_path(ocio);
                let src =
                    std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                ViewTf::Agx(Lut3::parse(&src)?)
            }
            "Standard" => ViewTf::Standard,
            v => return Err(format!("view transform {v}")),
        };
        Ok(View {
            tf,
            exposure,
            gamma,
        })
    }

    /// Display-referred value (0..1, unclamped above for Standard) of one scene-linear pixel.
    pub fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        let k = self.exposure.exp2();
        let c = [c[0] * k, c[1] * k, c[2] * k];
        let mut o = match &self.tf {
            ViewTf::Standard => [srgb_oetf(c[0]), srgb_oetf(c[1]), srgb_oetf(c[2])],
            ViewTf::Agx(lut) => {
                let m = &REC709_TO_EGAMUT;
                let mut e = [0f32; 3];
                for i in 0..3 {
                    let x = m[i][0] * c[0] + m[i][1] * c[1] + m[i][2] * c[2];
                    e[i] = (x.max(f32::MIN_POSITIVE).log2() - LG2_MIN) / (LG2_MAX - LG2_MIN);
                }
                let r = lut.apply(e);
                // Rec.1886 (2.4) -> linear -> sRGB display encoding
                [
                    srgb_oetf(r[0].max(0.0).powf(2.4)),
                    srgb_oetf(r[1].max(0.0).powf(2.4)),
                    srgb_oetf(r[2].max(0.0).powf(2.4)),
                ]
            }
        };
        if self.gamma != 1.0 && self.gamma > 0.0 {
            for v in &mut o {
                *v = v.max(0.0).powf(1.0 / self.gamma);
            }
        }
        o
    }

    /// 8-bit RGB bytes (Blender rounding: `x * 255 + 0.5`, clamped).
    pub fn to_rgb8(&self, im: &Img) -> Vec<u8> {
        let mut out = Vec::with_capacity(im.w * im.h * 3);
        for p in &im.px {
            for v in self.apply(*p) {
                out.push((v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            }
        }
        out
    }
}

/// Write 8-bit RGB PNG.
pub fn write_png(p: &Path, w: usize, h: usize, rgb: &[u8]) -> Result<(), String> {
    let f = std::fs::File::create(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(rgb).map_err(|e| e.to_string())
}

fn sample(b: &Img, u: f32, v: f32) -> [f32; 3] {
    let x = u * b.w as f32 - 0.5;
    let y = v * b.h as f32 - 0.5;
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let cx = |x: f32| (x.max(0.0) as usize).min(b.w - 1);
    let cy = |y: f32| (y.max(0.0) as usize).min(b.h - 1);
    let (xa, xb, ya, yb) = (cx(x0), cx(x0 + 1.0), cy(y0), cy(y0 + 1.0));
    let g = |x: usize, y: usize| b.px[y * b.w + x];
    std::array::from_fn(|k| {
        let top = g(xa, ya)[k] * (1.0 - fx) + g(xb, ya)[k] * fx;
        let bot = g(xa, yb)[k] * (1.0 - fx) + g(xb, yb)[k] * fx;
        top * (1.0 - fy) + bot * fy
    })
}

fn down(s: &Img, karis: bool) -> Img {
    let (ow, oh) = ((s.w / 2).max(1), (s.h / 2).max(1));
    let (px, py) = (1.0 / s.w as f32, 1.0 / s.h as f32);
    let mut out = Vec::with_capacity(ow * oh);
    for j in 0..oh {
        for i in 0..ow {
            let (u, v) = ((i as f32 + 0.5) / ow as f32, (j as f32 + 0.5) / oh as f32);
            let sm = |dx: f32, dy: f32| sample(s, u + dx * px, v + dy * py);
            let c = sm(0.0, 0.0);
            let (uln, urn, lln, lrn) = (sm(-1.0, 1.0), sm(1.0, 1.0), sm(-1.0, -1.0), sm(1.0, -1.0));
            let (lf, rf, uf, df) = (sm(-2.0, 0.0), sm(2.0, 0.0), sm(0.0, 2.0), sm(0.0, -2.0));
            let (ulf, urf, llf, lrf) = (sm(-2.0, 2.0), sm(2.0, 2.0), sm(-2.0, -2.0), sm(2.0, -2.0));
            let avg = |a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]| {
                [
                    (a[0] + b[0] + c[0] + d[0]) / 4.0,
                    (a[1] + b[1] + c[1] + d[1]) / 4.0,
                    (a[2] + b[2] + c[2] + d[2]) / 4.0,
                ]
            };
            let groups = [
                (avg(uln, urn, lln, lrn), 0.5),
                (avg(ulf, uf, lf, c), 0.125),
                (avg(urf, uf, rf, c), 0.125),
                (avg(llf, df, lf, c), 0.125),
                (avg(lrf, df, rf, c), 0.125),
            ];
            let (mut acc, mut ws) = ([0f32; 3], 0f32);
            for (g, w) in groups {
                let k = if karis {
                    w / (1.0 + g[0].max(g[1]).max(g[2]))
                } else {
                    w
                };
                for q in 0..3 {
                    acc[q] += g[q] * k;
                }
                ws += k;
            }
            out.push([acc[0] / ws, acc[1] / ws, acc[2] / ws]);
        }
    }
    Img {
        w: ow,
        h: oh,
        px: out,
    }
}

fn up_add(sm: &Img, big: &mut Img) {
    let (px, py) = (1.0 / sm.w as f32, 1.0 / sm.h as f32);
    const K: [(f32, f32, f32); 9] = [
        (-1.0, -1.0, 1.0),
        (0.0, -1.0, 2.0),
        (1.0, -1.0, 1.0),
        (-1.0, 0.0, 2.0),
        (0.0, 0.0, 4.0),
        (1.0, 0.0, 2.0),
        (-1.0, 1.0, 1.0),
        (0.0, 1.0, 2.0),
        (1.0, 1.0, 1.0),
    ];
    for j in 0..big.h {
        for i in 0..big.w {
            let (u, v) = (
                (i as f32 + 0.5) / big.w as f32,
                (j as f32 + 0.5) / big.h as f32,
            );
            let p = &mut big.px[j * big.w + i];
            for (dx, dy, wt) in K {
                let s = sample(sm, u + dx * px, v + dy * py);
                for q in 0..3 {
                    p[q] += s[q] * wt / 16.0;
                }
            }
        }
    }
}

/// Blender 5.3.1 compositor Glare, type Bloom (port of Phase 0's probe-matched numpy version):
/// soft-threshold highlights, Karis-weighted downsample chain of `floor(log2(min(w,h) * size))`
/// levels, tent upsample-add, `out = in + strength * tint * glare / levels`.
///
/// ```
/// use kiln_cycles::color::{bloom, Img};
/// let mut im = Img { w: 64, h: 64, px: vec![[0.0; 3]; 64 * 64] };
/// im.px[32 * 64 + 32] = [50.0; 3];
/// let b = kiln_ir::Bloom::default();
/// let out = bloom(&im, &b);
/// assert!(out.px[32 * 64 + 36][0] > 0.0);
/// ```
pub fn bloom(im: &Img, b: &Bloom) -> Img {
    let k = b.smooth.max(1e-6);
    let mut hl = im.clone();
    for p in &mut hl.px {
        let v = p[0].max(p[1]).max(p[2]);
        let a = v - b.threshold;
        let hh = (k - a.abs()).max(0.0) / k;
        let mut nv = a.max(0.0) + hh * hh * k / 4.0;
        if b.max > 0.0 {
            nv = nv.min(b.max);
        }
        let s = if v > 0.0 { nv / v.max(1e-12) } else { 0.0 };
        *p = [p[0] * s, p[1] * s, p[2] * s];
    }
    let n = ((im.w.min(im.h) as f32 * b.size).max(1.0).log2().floor() as usize).max(1);
    let mut levels = vec![hl];
    for i in 1..n {
        let d = down(&levels[i - 1], i == 1);
        levels.push(d);
    }
    for i in (0..n.saturating_sub(1)).rev() {
        let (lo, hi) = levels.split_at_mut(i + 1);
        up_add(&hi[0], &mut lo[i]);
    }
    let g = &levels[0];
    let mut out = im.clone();
    for (o, q) in out.px.iter_mut().zip(&g.px) {
        let mut c = [q[0] / n as f32, q[1] / n as f32, q[2] / n as f32];
        if b.sat != 1.0 {
            let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            for v in &mut c {
                *v = l + (*v - l) * b.sat;
            }
        }
        for k in 0..3 {
            o[k] += b.strength * b.tint[k] * c[k];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AgX vs PyOpenColorIO 2.6 on Blender's config, from a PyOpenColorIO probe's samples
    /// (`KILN_AGX_SAMPLES`), when present.
    #[test]
    fn agx_matches_ocio() {
        let home = std::env::var("HOME").unwrap_or_default();
        let ocio = Path::new(&home)
            .join("sdk/blender-5.3.1-linux-x64/5.3/datafiles/colormanagement/config.ocio");
        let Some(samples) = std::env::var_os("KILN_AGX_SAMPLES") else {
            eprintln!("agx_matches_ocio skipped: KILN_AGX_SAMPLES (PyOpenColorIO samples) not set");
            return;
        };
        let (Ok(v), Ok(src)) = (
            View::new("AgX", "None", 0.0, 1.0, &ocio),
            std::fs::read_to_string(&samples),
        ) else {
            eprintln!(
                "agx_matches_ocio skipped: no Blender config.ocio at {} or no samples at {}",
                ocio.display(),
                Path::new(&samples).display()
            );
            return;
        };
        let st = View::new("Standard", "None", 0.0, 1.0, &ocio).unwrap();
        let mut worst = (0f32, 0f32);
        for l in src.lines() {
            let x: Vec<f32> = l.split_whitespace().map(|s| s.parse().unwrap()).collect();
            let a = v.apply([x[0], x[1], x[2]]);
            let b = st.apply([x[0], x[1], x[2]]);
            for k in 0..3 {
                worst.0 = worst.0.max((a[k] - x[3 + k]).abs());
                if x[k] >= 0.0 {
                    worst.1 = worst.1.max((b[k] - x[6 + k]).abs());
                }
            }
        }
        assert!(worst.0 < 2e-3, "agx max err {}", worst.0);
        assert!(worst.1 < 1e-4, "standard max err {}", worst.1);
    }
}

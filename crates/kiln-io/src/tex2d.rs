//! Generated images for `tex` lines ([`kiln_ir::Texture`]): a [`Shape2`] mask, 4x4 supersampled,
//! filled with one colour or a top-to-bottom gradient over a background, written as an 8-bit
//! sRGB PNG at [`Texture::file`] next to the scene. Every consumer (Blender bridge, glTF export,
//! the native renderer) then sees an ordinary image file.
use kiln_ir::{Scene, Shape2, Texture};
use std::path::{Path, PathBuf};

/// Outline of a star or polygon in image units (y down, first tip straight up).
fn outline(s: &Shape2) -> Vec<[f32; 2]> {
    let (r, inner, n) = match *s {
        Shape2::Star { r, inner, points } => (r, inner, points.max(2) * 2),
        Shape2::Poly { r, sides } => (r, 1.0, sides.max(3)),
        _ => return vec![],
    };
    (0..n)
        .map(|i| {
            let a = std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * i as f32 / n as f32;
            let rr = if matches!(s, Shape2::Star { .. }) && i % 2 == 1 {
                r * inner
            } else {
                r
            };
            [0.5 + rr * a.cos(), 0.5 - rr * a.sin()]
        })
        .collect()
}

fn in_poly(p: &[[f32; 2]], x: f32, y: f32) -> bool {
    let mut inside = false;
    let mut j = p.len() - 1;
    for i in 0..p.len() {
        let (a, b) = (p[i], p[j]);
        if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Whether image point `x, y` (0..1, y down) is inside the shape.
///
/// ```
/// use kiln_ir::Shape2;
/// let star = Shape2::default_of("star").unwrap();
/// assert!(kiln_io::tex2d::inside(&star, 0.5, 0.5));
/// assert!(kiln_io::tex2d::inside(&star, 0.5, 0.07)); // the top tip
/// assert!(!kiln_io::tex2d::inside(&star, 0.5, 0.93)); // between the two lower tips
/// let ring = Shape2::Ring { r: 0.45, inner: 0.6 };
/// assert!(!kiln_io::tex2d::inside(&ring, 0.5, 0.5) && kiln_io::tex2d::inside(&ring, 0.5, 0.1));
/// ```
pub fn inside(s: &Shape2, x: f32, y: f32) -> bool {
    let (dx, dy) = (x - 0.5, y - 0.5);
    let d = (dx * dx + dy * dy).sqrt();
    match *s {
        Shape2::Rect { w, h, round } => {
            let r = round.clamp(0.0, w.min(h) / 2.0);
            let ex = (dx.abs() - (w / 2.0 - r)).max(0.0);
            let ey = (dy.abs() - (h / 2.0 - r)).max(0.0);
            dx.abs() <= w / 2.0 && dy.abs() <= h / 2.0 && ex * ex + ey * ey <= r * r + 1e-9
        }
        Shape2::Disc { r } => d <= r,
        Shape2::Ring { r, inner } => d <= r && d >= r * inner,
        Shape2::Star { .. } | Shape2::Poly { .. } => in_poly(&outline(s), x, y),
    }
}

/// Vertical extent of the shape (top, bottom) in image units: the gradient runs across it.
fn extent(s: &Shape2) -> (f32, f32) {
    match *s {
        Shape2::Rect { h, .. } => (0.5 - h / 2.0, 0.5 + h / 2.0),
        Shape2::Disc { r } | Shape2::Ring { r, .. } => (0.5 - r, 0.5 + r),
        _ => {
            let o = outline(s);
            let lo = o.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
            let hi = o.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
            (lo, hi)
        }
    }
}

pub(crate) fn srgb8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5) as u8
}

/// RGBA8 pixels (sRGB colour, straight alpha), rows top to bottom.
///
/// ```
/// let mut t = kiln_ir::Texture::new(kiln_ir::Id(1), "d");
/// t.size = 16;
/// t.fill = [1.0, 0.0, 0.0, 1.0];
/// let px = kiln_io::tex2d::raster(&t);
/// assert_eq!(px.len(), 16 * 16 * 4);
/// let at = |x: usize, y: usize| &px[(y * 16 + x) * 4..(y * 16 + x) * 4 + 4];
/// assert_eq!(at(8, 8), &[255, 0, 0, 255]); // inside the disc
/// assert_eq!(at(0, 0)[3], 0); // transparent corner
/// ```
pub fn raster(t: &Texture) -> Vec<u8> {
    const SS: usize = 4;
    let n = t.size.max(1) as usize;
    let (top, bot) = extent(&t.shape);
    let mut out = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let mut cov = 0usize;
            for sy in 0..SS {
                for sx in 0..SS {
                    let u = (x as f32 + (sx as f32 + 0.5) / SS as f32) / n as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / SS as f32) / n as f32;
                    cov += inside(&t.shape, u, v) as usize;
                }
            }
            let cov = cov as f32 / (SS * SS) as f32;
            let v = (y as f32 + 0.5) / n as f32;
            let k = ((v - top) / (bot - top).max(1e-6)).clamp(0.0, 1.0);
            let f = match t.fill2 {
                Some(f2) => {
                    std::array::from_fn::<f32, 4, _>(|i| t.fill[i] + (f2[i] - t.fill[i]) * k)
                }
                None => t.fill,
            };
            // fill over background
            let fa = f[3] * cov;
            let a = fa + t.bg[3] * (1.0 - fa);
            let i = (y * n + x) * 4;
            for c in 0..3 {
                let p = f[c] * fa + t.bg[c] * t.bg[3] * (1.0 - fa);
                out[i + c] = srgb8(if a > 0.0 { p / a } else { f[c] });
            }
            out[i + 3] = (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    out
}

/// PNG bytes of a texture.
pub fn png(t: &Texture) -> Result<Vec<u8>, String> {
    let px = raster(t);
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, t.size, t.size);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut w = e.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&px).map_err(|e| e.to_string())?;
    w.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

fn key(t: &Texture) -> String {
    format!(
        "{:?} {} {:?} {:?} {:?}",
        t.shape, t.size, t.fill, t.fill2, t.bg
    )
}

/// Write every texture of `s` whose definition changed since it was last written (a
/// `tex/.<name>.key` file beside the image holds the definition); returns the written files.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\ntex dot disc size=8\n").unwrap();
/// let dir = std::env::temp_dir().join(format!("kiln-tex2d-{}", std::process::id()));
/// assert_eq!(kiln_io::tex2d::write_all(&s, &dir).unwrap().len(), 1);
/// assert!(dir.join("tex/dot.png").exists());
/// assert!(kiln_io::tex2d::write_all(&s, &dir).unwrap().is_empty()); // unchanged: kept
/// std::fs::remove_dir_all(&dir).ok();
/// ```
pub fn write_all(s: &Scene, dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut done = vec![];
    for t in &s.textures {
        let path = dir.join(t.file());
        let kf = dir.join(format!("tex/.{}.key", t.name));
        let k = key(t);
        if path.exists() && std::fs::read_to_string(&kf).ok().as_deref() == Some(k.as_str()) {
            continue;
        }
        let bytes = png(t)?;
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::write(&kf, k).map_err(|e| format!("{}: {e}", kf.display()))?;
        done.push(path);
    }
    Ok(done)
}

/// Smoke puffs for particle cards: [`kiln_phys::cloud::PUFFS`] squared of them, `px` wide each, lumpy inside and clear
/// well before their edge.
pub fn puffs(px: u32) -> Result<Vec<u8>, String> {
    use kiln_ir::noise::fbm_n;
    let n = kiln_phys::cloud::PUFFS;
    let size = px * n;
    let mut data = vec![0u8; (size * size * 4) as usize];
    let ease = |a: f32, b: f32, x: f32| {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    for y in 0..size {
        for x0 in (0..size).step_by(16) {
            // the place in the puff, -1..1, and in the noise
            let at: [[f32; 2]; 16] = std::array::from_fn(|l| {
                [x0 + l as u32, y].map(|v| ((v % px) as f32 + 0.5) / px as f32 * 2.0 - 1.0)
            });
            let which = (y / px * n + x0 / px) as f32;
            let look = |scale: f32, z: f32| {
                let p = [
                    std::array::from_fn(|l| at[l][0] * scale + which * 7.3),
                    std::array::from_fn(|l| at[l][1] * scale - which * 3.1),
                    [z; 16],
                ];
                let mut out = [0.0f32; 16];
                fbm_n(&p, 5, &mut out);
                out
            };
            let (lumps, shade) = (look(1.7, 0.5), look(2.6, 9.5));
            for l in 0..16 {
                let rim = 1.0 - at[l][0].hypot(at[l][1]);
                let a = ease(0.0, 1.0, rim * 1.5 + lumps[l] * 0.9 - 0.12) * ease(0.02, 0.3, rim);
                let v = (0.86 + 0.3 * shade[l]).clamp(0.55, 1.0);
                let o = ((y * size + x0 + l as u32) * 4) as usize;
                data[o..o + 3].fill((v * 255.0) as u8);
                data[o + 3] = (a * 255.0) as u8;
            }
        }
    }
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, size, size);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut w = e.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&data).map_err(|e| e.to_string())?;
    w.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

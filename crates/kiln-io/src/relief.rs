//! How deep the height picture of a scanned surface is. The libraries leave the number out, but their normal picture knows:
//! its slopes are those of the height, so one factor brings the two together.
use image::GenericImageView;

/// Pictures are compared at most this wide.
const SIDE: usize = 1024;
/// Below this the two pictures do not show the same relief.
const SURE: f64 = 0.6;

/// Metres from black to white of a height picture (`height`: PNG) as a share of the picture's width, from the normal picture
/// (`normal`: PNG or JPEG, +y up) of the same surface; `None` when they do not fit together. Both repeat.
///
/// ```
/// use image::{ImageBuffer, ImageFormat, Luma, Rgb};
/// let (n, tau) = (64, std::f64::consts::TAU);
/// // a wave, 0.02 of the width from its lowest to its highest place, and its slopes
/// let wave = |x: u32| (tau * 2.0 * (f64::from(x) + 0.5) / 64.0).sin();
/// let slope = |x: u32| 0.01 * tau * 2.0 * (tau * 2.0 * (f64::from(x) + 0.5) / 64.0).cos();
/// let h = ImageBuffer::from_fn(n, n, |x, _| Luma([((wave(x) * 0.5 + 0.5) * 65535.0) as u16]));
/// let up = ImageBuffer::from_fn(n, n, |x, _| {
///     let l = (1.0 + slope(x).powi(2)).sqrt();
///     Rgb([(-slope(x) / l * 127.5 + 127.5) as u8, 128, (127.5 / l + 127.5) as u8])
/// });
/// let (mut a, mut b) = (std::io::Cursor::new(vec![]), std::io::Cursor::new(vec![]));
/// h.write_to(&mut a, ImageFormat::Png).unwrap();
/// up.write_to(&mut b, ImageFormat::Png).unwrap();
/// let deep = kiln_io::relief::fit(a.get_ref(), b.get_ref()).unwrap();
/// assert!((deep - 0.02).abs() < 0.0005, "{deep}");
/// // the slopes of something else
/// assert_eq!(kiln_io::relief::fit(b.get_ref(), a.get_ref()), None);
/// ```
pub fn fit(height: &[u8], normal: &[u8]) -> Option<f32> {
    let g = crate::geo::grey(height).ok()?;
    let n = image::load_from_memory(normal).ok()?;
    let (w, h) = n.dimensions();
    let side = g.w.min(g.h).min(w as usize).min(h as usize).min(SIDE);
    if side < 16 {
        return None;
    }
    let up = n.to_rgb8();
    // slopes to the right and down, and the height, as means over the pixels of a smaller picture
    let small = |w: usize, h: usize, at: &dyn Fn(usize, usize) -> [f64; 2]| -> Vec<[f64; 2]> {
        let mut o = vec![[0.0; 2]; side * side];
        for (j, o) in o.chunks_exact_mut(side).enumerate() {
            let (y0, y1) = (j * h / side, ((j + 1) * h / side).max(j * h / side + 1));
            for (i, o) in o.iter_mut().enumerate() {
                let (x0, x1) = (i * w / side, ((i + 1) * w / side).max(i * w / side + 1));
                for (y, x) in (y0..y1).flat_map(|y| (x0..x1).map(move |x| (y, x))) {
                    let v = at(x, y);
                    *o = [o[0] + v[0], o[1] + v[1]];
                }
                let n = ((y1 - y0) * (x1 - x0)) as f64;
                *o = o.map(|v| v / n);
            }
        }
        o
    };
    let high = small(g.w, g.h, &|x, y| [f64::from(g.px[y * g.w + x]), 0.0]);
    let slope = small(w as usize, h as usize, &|x, y| {
        let [r, g, b] = up.get_pixel(x as u32, y as u32).0.map(|v| f64::from(v) / 127.5 - 1.0);
        let b = b.max(0.2);
        [-r / b, g / b]
    });
    // the step of a central difference, in picture widths
    let step = 2.0 / side as f64;
    let at = |x: usize, y: usize| high[(y % side) * side + x % side][0];
    let (mut hh, mut hs, mut ss) = (0.0, 0.0, 0.0);
    for y in 0..side {
        for x in 0..side {
            let d = [at(x + 1, y) - at(x + side - 1, y), at(x, y + 1) - at(x, y + side - 1)].map(|d| d / step);
            let s = slope[y * side + x];
            hh += d[0] * d[0] + d[1] * d[1];
            hs += d[0] * s[0] + d[1] * s[1];
            ss += s[0] * s[0] + s[1] * s[1];
        }
    }
    let sure = hs / (hh * ss).sqrt().max(1e-30);
    let deep = (hs / hh.max(1e-30)) as f32;
    (sure > SURE && (1e-4..0.3).contains(&deep)).then_some(deep)
}

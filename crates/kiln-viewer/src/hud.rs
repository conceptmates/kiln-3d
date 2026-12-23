//! Present helpers on 0RGB `u32` pixels (softbuffer's format): RGBA blit, an 8x8 bitmap-font HUD and the scrub
//! bar. Pure CPU, no allocation per frame.

use font8x8::UnicodeFonts;

/// Copy sRGB RGBA8 `src` (`sw` x `sh`) into 0RGB `dst` (`dw` x `dh`) at the top-left; the uncovered part of
/// `dst` turns black.
///
/// ```
/// let mut dst = vec![7u32; 4];
/// kiln_viewer::hud::blit_rgba(&[1, 2, 3, 255], 1, 1, &mut dst, 2, 2);
/// assert_eq!(dst, [0x010203, 0, 0, 0]);
/// ```
pub fn blit_rgba(src: &[u8], sw: usize, sh: usize, dst: &mut [u32], dw: usize, dh: usize) {
    if sw == dw && sh == dh && src.len() == dst.len() * 4 {
        let (px, _) = src.as_chunks::<4>();
        for (d, s) in dst.iter_mut().zip(px) {
            *d = (u32::from(s[0]) << 16) | (u32::from(s[1]) << 8) | u32::from(s[2]);
        }
        return;
    }
    for y in 0..dh {
        let row = &mut dst[y * dw..(y + 1) * dw];
        if y >= sh {
            row.fill(0);
            continue;
        }
        let w = sw.min(dw);
        let s = &src[y * sw * 4..(y * sw + w) * 4];
        let (px, _) = s.as_chunks::<4>();
        for (d, p) in row[..w].iter_mut().zip(px) {
            *d = (u32::from(p[0]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[2]);
        }
        row[w..].fill(0);
    }
}

/// 0RGB pixels back to RGBA8 (alpha 255).
///
/// ```
/// assert_eq!(kiln_viewer::hud::to_rgba(&[0x010203]), [1, 2, 3, 255]);
/// ```
pub fn to_rgba(px: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(px.len() * 4);
    for p in px {
        out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]);
    }
    out
}

/// Darken the rectangle to `keep`/256 of its brightness (a translucent panel).
///
/// ```
/// let mut px = vec![0x808080u32; 4];
/// kiln_viewer::hud::shade(&mut px, 2, 2, 0, 0, 1, 1, 128);
/// assert_eq!(px, [0x404040, 0x808080, 0x808080, 0x808080]);
/// ```
#[allow(clippy::too_many_arguments)]
pub fn shade(
    dst: &mut [u32],
    dw: usize,
    dh: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    keep: u32,
) {
    for yy in y..(y + h).min(dh) {
        for p in &mut dst[yy * dw + x.min(dw)..yy * dw + (x + w).min(dw)] {
            let c = *p;
            let r = ((c >> 16) & 0xff) * keep / 256;
            let g = ((c >> 8) & 0xff) * keep / 256;
            let b = (c & 0xff) * keep / 256;
            *p = (r << 16) | (g << 8) | b;
        }
    }
}

/// Fill a rectangle with `color` (clipped).
///
/// ```
/// let mut px = vec![0u32; 4];
/// kiln_viewer::hud::fill(&mut px, 2, 2, 1, 1, 5, 5, 9);
/// assert_eq!(px, [0, 0, 0, 9]);
/// ```
#[allow(clippy::too_many_arguments)]
pub fn fill(
    dst: &mut [u32],
    dw: usize,
    dh: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    color: u32,
) {
    for yy in y..(y + h).min(dh) {
        dst[yy * dw + x.min(dw)..yy * dw + (x + w).min(dw)].fill(color);
    }
}

/// Width in pixels of `text` at `scale` (8 px per character per scale step).
///
/// ```
/// assert_eq!(kiln_viewer::hud::text_width("abc", 2), 48);
/// ```
pub fn text_width(text: &str, scale: usize) -> usize {
    text.chars().count() * 8 * scale
}

/// Draw `text` with its top-left at (`x`, `y`) in `color`; characters outside ASCII draw as `?`.
///
/// ```
/// let mut px = vec![0u32; 16 * 8];
/// kiln_viewer::hud::text(&mut px, 16, 8, 0, 0, 1, 0xffffff, "|");
/// assert!(px.iter().any(|&p| p == 0xffffff));
/// ```
#[allow(clippy::too_many_arguments)]
pub fn text(
    dst: &mut [u32],
    dw: usize,
    dh: usize,
    x: usize,
    y: usize,
    scale: usize,
    color: u32,
    s: &str,
) {
    let scale = scale.max(1);
    for (i, ch) in s.chars().enumerate() {
        let g = font8x8::BASIC_FONTS
            .get(ch)
            .or_else(|| font8x8::BASIC_FONTS.get('?'))
            .unwrap_or([0; 8]);
        let gx = x + i * 8 * scale;
        if gx >= dw {
            break;
        }
        for (row, bits) in g.iter().enumerate() {
            for col in 0..8 {
                if bits >> col & 1 == 0 {
                    continue;
                }
                for sy in 0..scale {
                    let py = y + row * scale + sy;
                    if py >= dh {
                        continue;
                    }
                    for sx in 0..scale {
                        let px = gx + col * scale + sx;
                        if px < dw {
                            dst[py * dw + px] = color;
                        }
                    }
                }
            }
        }
    }
}

/// HUD scale for a view of height `h` (1 below 600 px, 2 up to 1400 px, else 3).
///
/// ```
/// assert_eq!(kiln_viewer::hud::scale_for(1080), 2);
/// ```
pub fn scale_for(h: usize) -> usize {
    if h < 600 {
        1
    } else if h <= 1400 {
        2
    } else {
        3
    }
}

/// Draw HUD lines on a shaded panel at the top-left.
///
/// ```
/// let mut px = vec![0x808080u32; 200 * 40];
/// kiln_viewer::hud::panel(&mut px, 200, 40, 1, &["fast 12.0 ms".into()]);
/// assert_ne!(px[0], 0x808080);
/// ```
pub fn panel(dst: &mut [u32], dw: usize, dh: usize, scale: usize, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    let pad = 4 * scale;
    let lh = 10 * scale;
    let w = lines
        .iter()
        .map(|l| text_width(l, scale))
        .max()
        .unwrap_or(0)
        + 2 * pad;
    let h = lines.len() * lh + 2 * pad - 2 * scale;
    shade(dst, dw, dh, 0, 0, w, h, 90);
    for (i, l) in lines.iter().enumerate() {
        text(dst, dw, dh, pad, pad + i * lh, scale, 0xf0f0f0, l);
    }
}

/// Draw lines given in parts of the picture (0..1 from the top left), `scale` pixels wide.
///
/// ```
/// let mut px = vec![0u32; 100];
/// kiln_viewer::hud::lines(&mut px, 10, 10, 1, &[[[-3.0, 0.5], [4.0, 0.5]]], 7);
/// assert_eq!(px.iter().filter(|p| **p == 7).count(), 10);
/// ```
pub fn lines(dst: &mut [u32], dw: usize, dh: usize, scale: usize, l: &[[[f64; 2]; 2]], color: u32) {
    let size = [dw as f64, dh as f64];
    for [a, b] in l {
        let d = [b[0] - a[0], b[1] - a[1]];
        // the part inside the picture (Liang-Barsky)
        let (mut t0, mut t1) = (0f64, 1f64);
        for k in 0..2 {
            if d[k] == 0.0 {
                t1 = if (0.0..=1.0).contains(&a[k]) {
                    t1
                } else {
                    -1.0
                };
                continue;
            }
            let (p, q) = (-a[k] / d[k], (1.0 - a[k]) / d[k]);
            t0 = t0.max(p.min(q));
            t1 = t1.min(p.max(q));
        }
        if t0.is_nan() || t1.is_nan() || t0 > t1 {
            continue;
        }
        let n = ((t1 - t0) * (d[0] * size[0]).abs().max((d[1] * size[1]).abs()))
            .ceil()
            .max(1.0);
        for i in 0..n as usize {
            // the middle of each step: rounding then leaves no gaps
            let t = t0 + (t1 - t0) * (i as f64 + 0.5) / n;
            let at = |k: usize| ((a[k] + d[k] * t) * size[k]) as usize;
            fill(dst, dw, dh, at(0), at(1), scale, scale, color);
        }
    }
}

/// Colour of the selection.
pub const PICKED: u32 = 0xffb000;

/// Height of the scrub bar at `scale`.
///
/// ```
/// assert_eq!(kiln_viewer::hud::bar_height(2), 16);
/// ```
pub fn bar_height(scale: usize) -> usize {
    8 * scale
}

/// Draw the scrub bar along the bottom with the playhead at `frac` (0..=1).
///
/// ```
/// let mut px = vec![0u32; 100 * 20];
/// kiln_viewer::hud::scrub_bar(&mut px, 100, 20, 1, 0.5);
/// assert_eq!(px[19 * 100 + 50], 0xffb000);
/// ```
pub fn scrub_bar(dst: &mut [u32], dw: usize, dh: usize, scale: usize, frac: f64) {
    let bh = bar_height(scale);
    if dh < bh {
        return;
    }
    let y = dh - bh;
    shade(dst, dw, dh, 0, y, dw, bh, 70);
    let filled = ((dw as f64) * frac.clamp(0.0, 1.0)) as usize;
    fill(
        dst,
        dw,
        dh,
        0,
        y + bh / 2 - scale / 2,
        filled,
        scale.max(1),
        0x909090,
    );
    let head = filled.min(dw.saturating_sub(1));
    let hw = (2 * scale).max(2);
    fill(
        dst,
        dw,
        dh,
        head.saturating_sub(hw / 2),
        y,
        hw,
        bh,
        0xffb000,
    );
}

/// Timeline fraction for a click at `x` on a `w` wide bar.
///
/// ```
/// assert_eq!(kiln_viewer::hud::bar_frac(50.0, 100), 0.5);
/// ```
pub fn bar_frac(x: f64, w: usize) -> f64 {
    (x / (w.max(1) as f64)).clamp(0.0, 1.0)
}

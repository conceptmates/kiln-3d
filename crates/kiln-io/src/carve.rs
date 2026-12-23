//! Relief for a photo of a surface. The height is guessed from the brightness and made as steep as real scans of the same
//! material are; the edges are cut so that the picture repeats, the higher side winning, with one mask for colour and height;
//! the normal picture comes from that height, so all three belong together.
use crate::photo::Photo;

/// What 65 measured CC0 scans say about a material, 3 to 6 for each word.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kind {
    /// Words in a name that mean it.
    pub words: &'static [&'static str],
    /// Mean slope in degrees, metres from the lowest to the highest place, and roughness.
    pub slope: f32,
    pub range: f32,
    pub rough: f32,
    /// How much of the slope a guess from brightness gets; 0: brightness says nothing, take the relief of a scan.
    pub guess: f32,
    /// It has no rows: its edges may be cut anywhere.
    pub cuts: bool,
}

const fn kind(words: &'static [&'static str], slope: f32, range: f32, rough: f32, guess: f32, cuts: bool) -> Kind {
    Kind { words, slope, range, rough, guess, cuts }
}

const STONES: &[&str] = &["stone", "stones", "rubble", "fieldstone", "drystone"];
/// Stones in rows: nothing is known about these.
const ROWS: &[&str] = &["tile", "tiles", "slab", "slabs", "paving", "pavers", "ashlar", "block", "blocks", "floor"];

/// The table, first match first.
pub const KINDS: &[Kind] = &[
    kind(&["cobble", "cobbles", "cobblestone", "pebbles"], 12.0, 0.025, 0.83, 1.0, false),
    kind(&["bark", "trunk"], 22.0, 0.038, 0.83, 0.7, true),
    kind(&["wood", "oak", "pine", "planks", "parquet", "timber"], 8.0, 0.010, 0.49, 0.6, false),
    kind(&["leaves", "leaf", "litter"], 21.0, 0.065, 0.80, 1.0, true),
    kind(&["rock", "cliff", "boulder"], 14.0, 0.116, 0.80, 1.0, true),
    kind(&["brick", "bricks"], 15.0, 0.028, 0.92, 0.5, false),
    // a wall of stones as they were found: the numbers of rock, no scans of its own were measured
    kind(STONES, 14.0, 0.116, 0.80, 1.0, true),
    kind(&["sand", "mud", "soil", "dirt", "earth"], 20.0, 0.037, 0.91, 0.5, true),
    kind(&["gravel", "grit"], 4.0, 0.015, 0.79, 0.0, true),
    kind(&["asphalt", "tarmac"], 2.0, 0.028, 0.80, 0.0, true),
    kind(&["concrete", "cement"], 2.0, 0.016, 0.58, 0.0, true),
    kind(&["plaster", "stucco"], 1.0, 0.007, 0.83, 0.0, true),
    kind(&["grass", "lawn", "meadow", "moss"], 8.0, 0.017, 0.91, 0.0, true),
];

/// The material that one of `words` names.
///
/// ```
/// let k = kiln_io::carve::known(["old", "bricks"].into_iter()).unwrap();
/// assert!(k.slope == 15.0 && !k.cuts);
/// assert!(kiln_io::carve::known(["poster"].into_iter()).is_none());
/// // a wall of found stones may be cut anywhere, one of bricks or tiles not
/// let cuts = |name: &str| kiln_io::carve::known(name.split('_')).map(|k| k.cuts);
/// assert_eq!(["stone_wall", "oak_bark", "stone_brick_wall", "stone_tiles"].map(cuts), [Some(true), Some(true), Some(false), None]);
/// ```
pub fn known<'a>(words: impl Iterator<Item = &'a str> + Clone) -> Option<&'static Kind> {
    let rows = words.clone().any(|w| ROWS.contains(&w));
    KINDS.iter().find(|k| words.clone().any(|w| k.words.contains(&w)) && !(rows && k.words == STONES))
}

/// A height for every pixel of a picture, 0 to 1.
#[derive(Clone, Debug, PartialEq)]
pub struct Height {
    pub w: usize,
    pub h: usize,
    pub px: Vec<f32>,
}

/// Three passes of a mean over `2r + 1` pixels, along rows and columns; the edge goes on outside.
fn blur(px: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let line = |a: &[f32], o: &mut [f32]| {
        let n = a.len();
        let at = |i: isize| f64::from(a[i.clamp(0, n as isize - 1) as usize]);
        let r = r as isize;
        let mut s: f64 = (-r..=r).map(at).sum();
        for (i, o) in o.iter_mut().enumerate() {
            *o = (s / (2 * r + 1) as f64) as f32;
            let i = i as isize;
            s += at(i + r + 1) - at(i - r);
        }
    };
    let turn = |a: &[f32], w: usize, h: usize| -> Vec<f32> { (0..w * h).map(|i| a[(i % h) * w + i / h]).collect() };
    let mut a = px.to_vec();
    for (w, h) in [(w, h), (h, w)] {
        let mut b = vec![0.0; a.len()];
        for _ in 0..3 {
            a.chunks(w).zip(b.chunks_mut(w)).for_each(|(a, b)| line(a, b));
            std::mem::swap(&mut a, &mut b);
        }
        a = turn(&a, w, h);
    }
    a
}

/// The height a photo suggests: what is brighter than its surroundings is higher, in three sizes, the coarse counts most.
/// Even light over the whole picture says nothing and stays out.
pub fn guess(p: &Photo) -> Height {
    let lin = |v: u8| {
        let c = f32::from(v) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let table: Vec<f32> = (0..=255).map(lin).collect();
    let light = |c: &[u8; 4]| (0.2126 * table[c[0] as usize] + 0.7152 * table[c[1] as usize] + 0.0722 * table[c[2] as usize]).sqrt();
    let (w, h) = (p.w, p.h);
    let mut last: Vec<f32> = p.px.iter().map(light).collect();
    let mut px = vec![0.0f32; w * h];
    for (part, much) in [(128, 0.3), (32, 0.6), (8, 1.0)] {
        // three means over 2r + 1 are close to a bell of width r
        let next = blur(&last, w, h, (w.min(h) / part).max(1));
        let spread = (last.iter().zip(&next).map(|(a, b)| f64::from(a - b).powi(2)).sum::<f64>() / px.len() as f64).sqrt() as f32;
        let k = much / spread.max(1e-4);
        px.iter_mut().zip(last.iter().zip(&next)).for_each(|(o, (a, b))| *o += (a - b) * k);
        last = next;
    }
    let mut o = Height { w, h, px };
    level(&mut o);
    o
}

/// Stretch to 0..1; one pixel in five hundred at each end is cut off, so that a glint is no needle.
fn level(h: &mut Height) {
    let step = (h.px.len() / 65536).max(1);
    let mut s: Vec<f32> = h.px.iter().step_by(step).copied().collect();
    s.sort_by(f32::total_cmp);
    let (a, b) = (s[s.len() / 500], s[s.len() - 1 - s.len() / 500]);
    let k = 1.0 / (b - a).max(1e-9);
    h.px.iter_mut().for_each(|x| *x = ((*x - a) * k).clamp(0.0, 1.0));
}

/// Cut a photo and its height so that both repeat: a fifth of the picture lies over its other end, and at every place the
/// higher one of the two is seen. The result is a sixth smaller each way.
pub fn repeat(p: &Photo, h: &Height) -> (Photo, Height) {
    let (p, h) = across(p, h);
    let (p, h) = across(&turned(&p), &turned_height(&h));
    (turned(&p), turned_height(&h))
}

fn turned(p: &Photo) -> Photo {
    let px = (0..p.w * p.h).map(|i| p.px[(i % p.h) * p.w + i / p.h]).collect();
    Photo { w: p.h, h: p.w, px, ..*p }
}

fn turned_height(p: &Height) -> Height {
    Height { w: p.h, h: p.w, px: (0..p.w * p.h).map(|i| p.px[(i % p.h) * p.w + i / p.h]).collect() }
}

fn across(p: &Photo, h: &Height) -> (Photo, Height) {
    let over = (p.w / 6).max(1);
    let w = p.w - over;
    let mut o = Photo { w, h: p.h, px: Vec::with_capacity(w * p.h), ..*p };
    let mut oh = Height { w, h: p.h, px: Vec::with_capacity(w * p.h) };
    for y in 0..p.h {
        let (row, high) = (&p.px[y * p.w..(y + 1) * p.w], &h.px[y * p.w..(y + 1) * p.w]);
        for x in 0..w {
            if x >= over {
                o.px.push(row[x]);
                oh.px.push(high[x]);
                continue;
            }
            // at the left end the picture goes on from its right end, at the end of the strip it is itself
            let t = (x as f32 + 0.5) / over as f32;
            let d = high[w + x] - high[x] + (1.0 - 2.0 * t);
            let k = (0.5 + d * 25.0).clamp(0.0, 1.0);
            let k = if x == 0 { 1.0 } else { k };
            o.px.push(std::array::from_fn(|c| (f32::from(row[x][c]) * (1.0 - k) + f32::from(row[w + x][c]) * k).round() as u8));
            oh.px.push(high[x] * (1.0 - k) + high[w + x] * k);
        }
    }
    (o, oh)
}

/// Slopes to the right and down for a height of `deep` picture widths from 0 to 1; it repeats.
fn slope(h: &Height, x: usize, y: usize, deep: f32) -> [f32; 2] {
    let (w, n) = (h.w, h.h);
    let row = y * w;
    let k = deep * 0.5 * w as f32;
    [
        (h.px[row + (x + 1) % w] - h.px[row + (x + w - 1) % w]) * k,
        (h.px[(y + 1) % n * w + x] - h.px[(y + n - 1) % n * w + x]) * k,
    ]
}

/// How deep the height must be, as a share of its width, for a mean slope of `degrees`; at most `most`.
///
/// ```
/// use kiln_io::carve::{depth, Height};
/// // a saw: up and down by 1 over 32 pixels of 64
/// let px = (0..64 * 64).map(|i| (i % 64) as f32 / 32.0).map(|x| if x < 1.0 { x } else { 2.0 - x }).collect();
/// let d = depth(&Height { w: 64, h: 64, px }, 10.0, 1.0);
/// // half a width there, half a width back
/// assert!((d - 0.5 * 10f32.to_radians().tan()).abs() < 0.01, "{d}");
/// ```
pub fn depth(h: &Height, degrees: f32, most: f32) -> f32 {
    let step = (h.px.len() / 40_000).max(1);
    let one: Vec<f32> = (0..h.px.len()).step_by(step).map(|i| slope(h, i % h.w, i / h.w, 1.0)).map(|s| s[0].hypot(s[1])).collect();
    let (mut lo, mut hi) = (0.0f32, most);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        let mean = one.iter().map(|s| (s * mid).atan()).sum::<f32>() / one.len().max(1) as f32;
        if mean.to_degrees() < degrees { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

/// The normal picture (+y up) of a height that is `deep` picture widths from 0 to 1.
pub fn normals(h: &Height, deep: f32) -> Photo {
    let px = (0..h.w * h.h).map(|i| {
        let [x, y] = slope(h, i % h.w, i / h.w, deep);
        let l = 1.0 / (1.0 + x * x + y * y).sqrt();
        let c = |v: f32| (v * l * 127.5 + 127.5).round() as u8;
        [c(-x), c(y), c(1.0), 255]
    });
    Photo { w: h.w, h: h.h, px: px.collect(), cut: false, plain: true }
}

/// 16-bit grey PNG of a height, `most` pixels wide at most.
pub fn png(h: &Height, most: usize) -> Result<Vec<u8>, String> {
    let k = h.w.max(h.h).div_ceil(most.max(1)).max(1);
    let (w, n) = (h.w / k, h.h / k);
    let px: Vec<u16> = (0..w * n)
        .map(|i| {
            let (x, y) = (i % w * k, i / w * k);
            let s: f32 = (0..k * k).map(|j| h.px[(y + j / k) * h.w + x + j % k]).sum();
            (s / (k * k) as f32 * 65535.0).round() as u16
        })
        .collect();
    let img = image::ImageBuffer::<image::Luma<u16>, _>::from_raw(w as u32, n as u32, px).ok_or("an empty picture")?;
    let mut o = std::io::Cursor::new(vec![]);
    img.write_to(&mut o, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(o.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round stones, brighter in the middle, dark gaps; the light falls off to the right.
    fn stones(w: usize, h: usize) -> (Photo, Vec<f32>) {
        let high: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32 / 23.0, (i / w) as f32 / 23.0);
                (x.sin() * y.sin()).abs()
            })
            .collect();
        let px = high.iter().enumerate().map(|(i, z)| {
            let fall = 1.0 - 0.4 * (i % w) as f32 / w as f32;
            let v = ((40.0 + 150.0 * z) * fall) as u8;
            [v, v, v, 255]
        });
        (Photo { w, h, px: px.collect(), cut: false, plain: true }, high)
    }

    #[test]
    fn the_guess_follows_the_stones_and_not_the_light() {
        let (p, z) = stones(300, 200);
        let g = guess(&p);
        let mean = |a: &[f32]| a.iter().sum::<f32>() / a.len() as f32;
        let (ma, mb) = (mean(&g.px), mean(&z));
        let sum = |f: &dyn Fn(usize) -> f32| (0..z.len()).map(f).sum::<f32>();
        let r = sum(&|i| (g.px[i] - ma) * (z[i] - mb)) / (sum(&|i| (g.px[i] - ma).powi(2)) * sum(&|i| (z[i] - mb).powi(2))).sqrt();
        assert!(r > 0.9, "{r}");
        let half = |left: bool| mean(&(0..z.len()).filter(|i| (i % 300 < 150) == left).map(|i| g.px[i]).collect::<Vec<_>>());
        assert!((half(true) - half(false)).abs() < 0.05, "{} {}", half(true), half(false));
    }

    #[test]
    fn the_cut_repeats_and_keeps_colour_and_height_together() {
        let (p, z) = stones(300, 200);
        let (q, h) = repeat(&p, &Height { w: 300, h: 200, px: z });
        assert_eq!((q.w, q.h, h.w, h.h), (250, 167, 250, 167));
        // the step over the edge is one that also happens inside
        let row = |x: usize| (0..q.h).map(|y| (f32::from(q.px[y * q.w + x][0]) - f32::from(q.px[y * q.w + (x + 1) % q.w][0])).abs()).sum::<f32>() / q.h as f32;
        let inside = (100..200).map(row).fold(0.0, f32::max);
        assert!(row(q.w - 1) < 1.5 * inside, "{} {inside}", row(q.w - 1));
        // colour still tells the height: the same mask cut both (the light falls off by 0.4 at most)
        for i in 0..q.px.len() {
            let v = f32::from(q.px[i][0]);
            let full = 40.0 + 150.0 * h.px[i];
            assert!(v < full + 2.0 && v > full * 0.58, "{i}: {v} {full}");
        }
    }

    #[test]
    fn normals_have_the_slope_that_was_asked_for() {
        let (_, z) = stones(289, 289);
        let h = Height { w: 289, h: 289, px: z };
        let n = normals(&h, depth(&h, 12.0, 1.0));
        let tilt = n.px.iter().map(|c| ((f32::from(c[2]) / 127.5 - 1.0).clamp(-1.0, 1.0)).acos().to_degrees()).sum::<f32>() / n.px.len() as f32;
        assert!((tilt - 12.0).abs() < 0.8, "{tilt}");
        let png = png(&h, 256).unwrap();
        // and the fit finds the same depth in the two pictures again
        let back = crate::relief::fit(&png, &crate::photo::png(&n).unwrap()).unwrap();
        assert!((back / depth(&h, 12.0, 1.0) - 1.0).abs() < 0.1, "{back}");
    }
}

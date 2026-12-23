//! A photo that is to become a surface: read with limits, and measured. Is it sharp, seen straight on, evenly lit, do its
//! edges meet, is there a spot that shows when it repeats? Everything here runs on the processor.
use std::io::Cursor;

/// Most pixels a picture may have.
pub const MAX_PIXELS: u64 = 64_000_000;

/// An opened picture, upright.
#[derive(Clone, Debug, PartialEq)]
pub struct Photo {
    pub w: usize,
    pub h: usize,
    /// sRGB and alpha, as in the file.
    pub px: Vec<[u8; 4]>,
    /// Some of it is see-through.
    pub cut: bool,
    /// The renderers can read the file as it is: not turned by a note of the camera, no WebP, no print
    /// colours, no wider colours than sRGB.
    pub plain: bool,
}

/// The kind of a picture by its first bytes: `jpg`, `png`, `webp`.
///
/// ```
/// use kiln_io::photo::kind;
/// assert_eq!(kind(&[0xff, 0xd8, 0xff, 0xe0]), Some("jpg"));
/// assert_eq!(kind(b"<!doctype html>"), None);
/// ```
pub fn kind(b: &[u8]) -> Option<&'static str> {
    match b {
        _ if b.starts_with(&[0xff, 0xd8, 0xff]) => Some("jpg"),
        _ if b.starts_with(b"\x89PNG\r\n\x1a\n") => Some("png"),
        _ if crate::webp::is_webp(b) => Some("webp"),
        _ => None,
    }
}

fn fits(w: u32, h: u32) -> Result<(), String> {
    match u64::from(w) * u64::from(h) {
        0 => Err("an empty picture".into()),
        n if n > MAX_PIXELS => Err(format!("{w}x{h} is more than {} megapixels", MAX_PIXELS / 1_000_000)),
        _ => Ok(()),
    }
}

/// Open JPEG, PNG or WebP bytes; the size is checked before a pixel is read.
///
/// ```
/// let mut b = vec![];
/// let i = image::RgbImage::from_pixel(3, 2, image::Rgb([200, 10, 10]));
/// i.write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png).unwrap();
/// let p = kiln_io::photo::open(&b).unwrap();
/// assert_eq!((p.w, p.h, p.px[0], p.cut, p.plain), (3, 2, [200, 10, 10, 255], false, true));
/// assert!(kiln_io::photo::open(b"<html>").is_err());
/// ```
pub fn open(b: &[u8]) -> Result<Photo, String> {
    use image::ImageDecoder;
    let bad = |e: &dyn std::fmt::Display| format!("cannot be read: {e}");
    let (w, h, raw, plain) = match kind(b) {
        None => return Err("not a JPEG, PNG or WebP picture".into()),
        Some("webp") => {
            let d = image_webp::WebPDecoder::new(Cursor::new(b)).map_err(|e| bad(&e))?;
            let (w, h) = d.dimensions();
            fits(w, h)?;
            let (w, h, px) = crate::webp::decode(b)?;
            (w, h, px, false)
        }
        _ => {
            let r = image::ImageReader::new(Cursor::new(b)).with_guessed_format().map_err(|e| bad(&e))?;
            let mut d = r.into_decoder().map_err(|e| bad(&e))?;
            let (w, h) = d.dimensions();
            fits(w, h)?;
            let turned = d.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
            let icc = d.icc_profile().ok().flatten();
            let print = matches!(d.original_color_type(), image::ExtendedColorType::Cmyk8);
            let mut i = image::DynamicImage::from_decoder(d).map_err(|e| bad(&e))?;
            i.apply_orientation(turned);
            let mut i = i.into_rgba8();
            let other = !print && icc.is_some_and(|p| to_srgb(&p, &mut i));
            let plain = turned == image::metadata::Orientation::NoTransforms && !print && !other;
            (i.width(), i.height(), i.into_raw(), plain)
        }
    };
    let px: Vec<[u8; 4]> = raw.as_chunks::<4>().0.to_vec();
    let cut = px.iter().any(|p| p[3] < 250);
    Ok(Photo { w: w as usize, h: h as usize, px, cut, plain })
}

/// The pixels of a JPEG as they are in the file, with size and alpha: what the renderer reads its pictures with. Also
/// progressive ones, and coarse colour is smoothed over the pixels between.
pub fn read_jpeg(b: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    pixels(b, image::ImageFormat::Jpeg).map_err(|e| format!("jpeg: {e}"))
}

/// The same for a PNG: also 16 bits a channel, interlaced ones, and palettes that are partly see-through.
pub fn read_png(b: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    pixels(b, image::ImageFormat::Png).map_err(|e| format!("png: {e}"))
}

fn pixels(b: &[u8], format: image::ImageFormat) -> Result<(u32, u32, Vec<u8>), image::ImageError> {
    let mut r = image::ImageReader::with_format(std::io::Cursor::new(b), format);
    r.no_limits(); // a panorama of 16384 x 8192 is over the usual one
    let i = r.decode()?.into_rgba8();
    Ok((i.width(), i.height(), i.into_raw()))
}

/// Colours of the profile `icc` (phones: Display P3) as sRGB. False when they are that already, or nobody can read it.
fn to_srgb(icc: &[u8], i: &mut [u8]) -> bool {
    use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
    let Some(from) = ColorProfile::new_from_slice(icc).ok().filter(|p| p.color_space == DataColorSpace::Rgb) else { return false };
    let Ok(t) = from.create_transform_8bit(Layout::Rgba, &ColorProfile::new_srgb(), Layout::Rgba, TransformOptions::default()) else {
        return false;
    };
    let steps = [0u8, 40, 90, 140, 190, 255];
    let try_it: Vec<u8> = (0..216).flat_map(|k| [steps[k % 6], steps[k / 6 % 6], steps[k / 36], 255]).collect();
    let mut out = vec![0; try_it.len()];
    if t.transform(&try_it, &mut out).is_err() || try_it.iter().zip(&out).all(|(a, b)| a.abs_diff(*b) <= 3) {
        return false;
    }
    let mut row = vec![0; 1 << 16];
    for c in i.chunks_mut(1 << 16) {
        let o = &mut row[..c.len()];
        if t.transform(c, o).is_ok() {
            c.copy_from_slice(o);
        }
    }
    true
}

/// The lens a camera wrote into its JPEG, as that of a camera with a 36 mm wide film: what `lens=` of a scene's camera means.
/// From its note about just that, or from the lens and how close the pixels are.
///
/// ```
/// let e = |tag: u16, kind: u16, v: [u8; 4]| [&tag.to_be_bytes()[..], &kind.to_be_bytes(), &1u32.to_be_bytes(), &v].concat();
/// let mut tiff = b"MM\0\x2a\0\0\0\x08\0\x01".to_vec();
/// tiff.extend(e(0x8769, 4, [0, 0, 0, 26]));
/// tiff.extend([0, 0, 0, 0, 0, 1]);
/// tiff.extend(e(0xa405, 3, [0, 92, 0, 0]));
/// let mut b = vec![0xff, 0xd8, 0xff, 0xe1, 0, (tiff.len() + 8) as u8];
/// b.extend(b"Exif\0\0");
/// b.extend(tiff);
/// assert_eq!(kiln_io::photo::lens(&b), Some(92.0));
/// assert_eq!(kiln_io::photo::lens(&b[..30]), None);
/// ```
pub fn lens(b: &[u8]) -> Option<f32> {
    if kind(b) != Some("jpg") {
        return None;
    }
    let mut i = 2;
    let t = loop {
        let m = b.get(i..i + 4)?;
        let n = usize::from(u16::from_be_bytes([m[2], m[3]]));
        if m[0] != 0xff || m[1] == 0xda {
            return None;
        }
        let part = b.get(i + 4..i + 2 + n.max(2))?;
        if m[1] == 0xe1 && part.starts_with(b"Exif\0\0") {
            break &part[6..];
        }
        i += 2 + n.max(2);
    };
    let big = t.starts_with(b"MM");
    let word = |i: usize, n: usize| -> Option<u32> {
        let v = t.get(i..i.checked_add(n)?)?;
        let sum = |a: u32, x: &u8| a << 8 | u32::from(*x);
        Some(if big { v.iter().fold(0, sum) } else { v.iter().rev().fold(0, sum) })
    };
    // a number of the list at `at`: whole, or one part of another
    let find = |at: u32, tag: u32| -> Option<f32> {
        let at = at as usize;
        let e = (0..word(at, 2)?.min(200) as usize).map(|k| at + 2 + 12 * k).find(|e| word(*e, 2) == Some(tag))?;
        match word(e + 2, 2)? {
            3 => Some(word(e + 8, 2)? as f32),
            4 => Some(word(e + 8, 4)? as f32),
            5 => {
                let v = word(e + 8, 4)? as usize;
                Some(word(v, 4)? as f32 / word(v.checked_add(4)?, 4)? as f32)
            }
            _ => None,
        }
    };
    let more = find(word(4, 4)?, 0x8769)? as u32;
    let fits = |x: &f32| (8.0..=2000.0).contains(x);
    find(more, 0xa405).filter(fits).or_else(|| {
        let unit = match find(more, 0xa210)? as u32 {
            3 => 10.0,
            _ => 25.4,
        };
        Some(find(more, 0x920a)? * 36.0 / (find(more, 0xa002)? / find(more, 0xa20e)? * unit)).filter(fits)
    })
}

/// The bytes of a JPEG, PNG, `.hdr` or `.exr` with the picture only, not a pixel changed: no place, time, camera, owner,
/// small preview, text or film behind it. `None` when the file is not built as it should be, or is of another kind.
///
/// ```
/// let mut b = vec![];
/// image::RgbImage::new(9, 9).write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Jpeg).unwrap();
/// let mut told = b[..2].to_vec();
/// told.extend(b"\xff\xe1\x00\x0fExif\0\0a place");
/// told.extend(&b[2..]);
/// told.extend(b"a film");
/// let clean = kiln_io::photo::strip(&told).unwrap();
/// assert!(!clean.windows(5).any(|w| w == b"place" || w == b"a fil"));
/// assert_eq!(kiln_io::photo::open(&clean), kiln_io::photo::open(&b));
/// ```
pub fn strip(b: &[u8]) -> Option<Vec<u8>> {
    match kind(b) {
        Some("jpg") => strip_jpg(b),
        Some("png") => strip_png(b),
        None if b.starts_with(b"#?") => strip_hdr(b),
        None if b.starts_with(&[0x76, 0x2f, 0x31, 0x01]) => strip_exr(b),
        _ => None,
    }
}

/// The lines before the picture: only those that say how to read it.
fn strip_hdr(b: &[u8]) -> Option<Vec<u8>> {
    let end = b.windows(2).take(1 << 16).position(|w| w == b"\n\n")?;
    let mut out = vec![];
    for (i, l) in b[..end].split(|c| *c == b'\n').enumerate() {
        let how = ["FORMAT=", "EXPOSURE=", "COLORCORR=", "PIXASPECT=", "PRIMARIES=", "GAMMA="].iter().any(|k| l.starts_with(k.as_bytes()));
        if i == 0 {
            out.extend(if l.starts_with(b"#?RGBE") { &b"#?RGBE"[..] } else { b"#?RADIANCE" });
            out.push(b'\n');
        } else if how {
            out.extend(l);
            out.push(b'\n');
        }
    }
    out.extend(&b[end + 1..]);
    Some(out)
}

/// What a header says beyond how to read the picture is made zero where it stands: the places of the lines further down
/// are counted from the start of the file.
fn strip_exr(b: &[u8]) -> Option<Vec<u8>> {
    const HOW: &[&[u8]] = &[
        b"channels", b"compression", b"dataWindow", b"displayWindow", b"lineOrder", b"pixelAspectRatio", b"screenWindowCenter", b"screenWindowWidth",
        b"tiles", b"name", b"type", b"version", b"chunkCount", b"view", b"multiView", b"chromaticities", b"whiteLuminance", b"maxSamplesPerPixel",
        b"dwaCompressionLevel", b"envmap",
    ];
    let mut out = b.to_vec();
    let parts = b.get(5)? & 0x10 != 0;
    let mut i = 8;
    let word = |i: &mut usize| -> Option<&[u8]> {
        let n = b.get(*i..)?.iter().take(256).position(|c| *c == 0)?;
        *i += n + 1;
        Some(&b[*i - n - 1..*i - 1])
    };
    loop {
        let name = word(&mut i)?;
        if name.is_empty() {
            // one more header follows when there are several, up to an empty one
            if !parts || *b.get(i)? == 0 {
                return Some(out);
            }
            continue;
        }
        word(&mut i)?;
        let n = u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize;
        let to = i.checked_add(4)?.checked_add(n)?;
        let v = out.get_mut(i + 4..to)?;
        if !HOW.contains(&name) {
            v.fill(0);
        }
        i = to;
    }
}

fn strip_jpg(b: &[u8]) -> Option<Vec<u8>> {
    let mut out = b.get(..2)?.to_vec();
    let mut i = 2;
    loop {
        // a mark is ff and a number, more ff before it are allowed
        if *b.get(i)? != 0xff {
            return None;
        }
        while *b.get(i + 1)? == 0xff {
            i += 1;
        }
        let m = b[i + 1];
        if m == 0xd9 {
            out.extend([0xff, 0xd9]);
            return Some(out);
        }
        let n = usize::from(u16::from_be_bytes([*b.get(i + 2)?, *b.get(i + 3)?]));
        let part = b.get(i + 4..i + 2 + n.max(2))?;
        i += 2 + n.max(2);
        match m {
            // how the colours are stored: without the small preview that may follow
            0xe0 if part.starts_with(b"JFIF\0") && part.len() >= 12 => {
                out.extend([0xff, 0xe0, 0, 16]);
                out.extend(&part[..12]);
                out.extend([0, 0]);
            }
            0xee if part.starts_with(b"Adobe") => {
                out.extend([0xff, m]);
                out.extend((n as u16).to_be_bytes());
                out.extend(part);
            }
            0xe0..=0xef | 0xfe => {}
            _ => {
                out.extend([0xff, m]);
                out.extend((n as u16).to_be_bytes());
                out.extend(part);
            }
        }
        if m == 0xda {
            // the picture itself, up to the next mark that is none of its own
            let from = i;
            while !(*b.get(i)? == 0xff && !matches!(*b.get(i + 1)?, 0 | 0xd0..=0xd7 | 0xff)) {
                i += 1;
            }
            out.extend(&b[from..i]);
        }
    }
}

fn strip_png(b: &[u8]) -> Option<Vec<u8>> {
    let mut out = b.get(..8)?.to_vec();
    let mut i = 8;
    loop {
        let n = u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize;
        let part = b.get(i..i.checked_add(n)?.checked_add(12)?)?;
        i += part.len();
        let k = &part[4..8];
        if matches!(k, b"IHDR" | b"PLTE" | b"tRNS" | b"IDAT" | b"IEND") {
            out.extend(part);
        }
        if k == b"IEND" {
            return Some(out);
        }
    }
}

/// JPEG bytes of a picture, for one that had to be changed; what is see-through is lost.
///
/// ```
/// let p = kiln_io::photo::Photo { w: 8, h: 8, px: vec![[90, 80, 70, 255]; 64], cut: false, plain: true };
/// let q = kiln_io::photo::open(&kiln_io::photo::jpg(&p).unwrap()).unwrap();
/// assert!((q.w, q.h) == (8, 8) && q.px[9][0].abs_diff(90) < 3);
/// ```
pub fn jpg(p: &Photo) -> Result<Vec<u8>, String> {
    let rgb: Vec<u8> = p.px.iter().flat_map(|c| [c[0], c[1], c[2]]).collect();
    let mut b = vec![];
    let e = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, 95);
    image::ImageEncoder::write_image(e, &rgb, p.w as u32, p.h as u32, image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())?;
    Ok(b)
}

/// The picture with at most `most` pixels on its longer side, or `None` when it has no more.
///
/// ```
/// let p = kiln_io::photo::Photo { w: 80, h: 40, px: vec![[9, 9, 9, 255]; 3200], cut: false, plain: true };
/// let q = kiln_io::photo::smaller(&p, 20).unwrap();
/// assert_eq!((q.w, q.h, q.px[0]), (20, 10, [9, 9, 9, 255]));
/// assert!(kiln_io::photo::smaller(&p, 80).is_none());
/// ```
pub fn smaller(p: &Photo, most: usize) -> Option<Photo> {
    let long = p.w.max(p.h);
    if long <= most {
        return None;
    }
    let size = |n: usize| ((n * most + long / 2) / long).max(1) as u32;
    let i = image::RgbaImage::from_raw(p.w as u32, p.h as u32, p.px.as_flattened().to_vec())?;
    let i = image::imageops::thumbnail(&i, size(p.w), size(p.h));
    let (w, h) = (i.width() as usize, i.height() as usize);
    Some(Photo { w, h, px: i.into_raw().as_chunks::<4>().0.to_vec(), cut: p.cut, plain: false })
}

/// PNG bytes of a picture.
///
/// ```
/// use kiln_io::photo::{open, png, Photo};
/// let p = Photo { w: 1, h: 2, px: vec![[1, 2, 3, 255], [9, 8, 7, 0]], cut: true, plain: true };
/// assert_eq!(open(&png(&p).unwrap()).unwrap(), p);
/// ```
pub fn png(p: &Photo) -> Result<Vec<u8>, String> {
    crate::webp::encode_png(p.w as u32, p.h as u32, p.px.as_flattened())
}

/// How straight the lines of a picture run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lines {
    /// Leaves, sand, bark: nothing to tell it by.
    None,
    /// Degrees it is turned, and by how many degrees lines part that should run side by side (seen at an angle).
    Some { turned: f32, part: f32 },
}

/// What a photo is like as a surface.
#[derive(Clone, Debug, PartialEq)]
pub struct Measured {
    pub w: usize,
    pub h: usize,
    /// Its width in pixels as far as there is detail: a picture made bigger has less than its size says.
    pub sharp: usize,
    pub lines: Lines,
    /// Stops between its dark and its bright side.
    pub light: f32,
    /// The step where a copy meets the next one, against the usual step inside: about 1 when they meet. Sideways, up and down.
    pub seam: [f32; 2],
    /// How uneven it is from far away, the spread against the mean: the higher, the sooner one sees that it repeats.
    pub blotch: f32,
    /// Share of the picture that is burnt to white.
    pub burnt: f32,
    /// Mean brightness, linear 0..1, and that of its brightest hundredth.
    pub mean: f32,
    pub high: f32,
    /// The part that differs most from the rest: where (0..1 from the top left) and by how many stops.
    pub spot: Option<([f32; 2], f32)>,
}

/// Brightness as the eye has it, 0..1.
struct Grey {
    w: usize,
    h: usize,
    v: Vec<f32>,
}

impl Grey {
    fn at(&self, x: usize, y: usize) -> f32 {
        self.v[y * self.w + x]
    }
    fn half(&self) -> Grey {
        let (w, h) = ((self.w / 2).max(1), (self.h / 2).max(1));
        let v = (0..w * h).map(|i| {
            let (x, y) = (i % w * 2, i / w * 2);
            let (x1, y1) = ((x + 1).min(self.w - 1), (y + 1).min(self.h - 1));
            0.25 * (self.at(x, y) + self.at(x1, y) + self.at(x, y1) + self.at(x1, y1))
        });
        Grey { w, h, v: v.collect() }
    }
    /// Softened: steps between pixels are no direction.
    fn soft(&self) -> Grey {
        let one = |g: &[f32], (w, h): (usize, usize), (dx, dy): (usize, usize)| -> Vec<f32> {
            (0..w * h)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    let a = g[y.saturating_sub(dy) * w + x.saturating_sub(dx)];
                    let b = g[(y + dy).min(h - 1) * w + (x + dx).min(w - 1)];
                    0.5 * g[i] + 0.25 * (a + b)
                })
                .collect()
        };
        let mut v = self.v.clone();
        for _ in 0..3 {
            v = one(&v, (self.w, self.h), (1, 0));
            v = one(&v, (self.w, self.h), (0, 1));
        }
        Grey { w: self.w, h: self.h, v }
    }
    /// Halved until its longer side is at most `most`.
    fn small(mut self, most: usize) -> Grey {
        while self.w.max(self.h) > most {
            self = self.half();
        }
        self
    }
    /// Mean brightness of `n` x `n` fields in stops.
    fn fields(&self, n: usize) -> Vec<f32> {
        let (nx, ny) = (n.min(self.w), n.min(self.h));
        let mut out = vec![0.0; n * n];
        for (i, o) in out.iter_mut().enumerate() {
            let (cx, cy) = ((i % n) * nx / n, (i / n) * ny / n);
            let (x0, x1) = (cx * self.w / nx, ((cx + 1) * self.w / nx).max(cx * self.w / nx + 1));
            let (y0, y1) = (cy * self.h / ny, ((cy + 1) * self.h / ny).max(cy * self.h / ny + 1));
            let mut s = 0.0;
            for y in y0..y1 {
                for x in x0..x1 {
                    s += self.at(x, y).powf(2.2);
                }
            }
            *o = (s / ((x1 - x0) * (y1 - y0)) as f32 + 0.004).log2();
        }
        out
    }
}

fn grey(p: &Photo) -> Grey {
    let v = p.px.iter().map(|c| (0.2126 * f32::from(c[0]) + 0.7152 * f32::from(c[1]) + 0.0722 * f32::from(c[2])) / 255.0);
    Grey { w: p.w, h: p.h, v: v.collect() }
}

/// Mean strength of the finest detail in the middle of a picture.
fn detail(g: &Grey) -> f32 {
    let n = 1024;
    let (x0, y0) = (g.w.saturating_sub(n) / 2, g.h.saturating_sub(n) / 2);
    let (x1, y1) = ((x0 + n).min(g.w), (y0 + n).min(g.h));
    let (mut s, mut k) = (0.0f64, 0u32);
    for y in y0 + 1..y1.saturating_sub(1) {
        for x in x0 + 1..x1.saturating_sub(1) {
            let l = 4.0 * g.at(x, y) - g.at(x - 1, y) - g.at(x + 1, y) - g.at(x, y - 1) - g.at(x, y + 1);
            s += f64::from(l.abs());
            k += 1;
        }
    }
    (s / f64::from(k.max(1))) as f32
}

/// The width at which the detail of the picture starts.
fn sharp(g: Grey) -> usize {
    let full = g.w;
    let mut g = g;
    let (mut now, mut times) = (detail(&g), 1);
    while g.w.min(g.h) >= 256 {
        let next = g.half();
        let below = detail(&next);
        // a step finer there is hardly anything: made bigger, or out of focus. Eight scans of cloth, wood, stone and
        // grass have 0.54 or more, the same made twice as big 0.46 or less
        if now > 0.5 * below || below < 0.004 {
            break;
        }
        (g, now, times) = (next, below, times * 2);
    }
    full / times
}

/// Directions of the edges in a part of a picture, one field around each full degree of a half turn, by their strength.
fn turns(g: &Grey, xs: std::ops::Range<usize>, ys: std::ops::Range<usize>) -> [f64; 180] {
    let mut out = [0.0; 180];
    for y in ys.start.max(1)..ys.end.min(g.h.saturating_sub(1)) {
        for x in xs.start.max(1)..xs.end.min(g.w.saturating_sub(1)) {
            let d = |a: [(usize, usize); 3], b: [(usize, usize); 3]| {
                let s = |p: [(usize, usize); 3]| g.at(p[0].0, p[0].1) + 2.0 * g.at(p[1].0, p[1].1) + g.at(p[2].0, p[2].1);
                s(a) - s(b)
            };
            let (l, r, t, b) = (x - 1, x + 1, y - 1, y + 1);
            let gx = d([(r, t), (r, y), (r, b)], [(l, t), (l, y), (l, b)]);
            let gy = d([(l, b), (x, b), (r, b)], [(l, t), (x, t), (r, t)]);
            let m = f64::from(gx * gx + gy * gy);
            if m > 0.002 {
                let a = f64::from(gy.atan2(gx).to_degrees()).rem_euclid(180.0);
                out[a.round() as usize % 180] += m;
            }
        }
    }
    out
}

/// The main direction near `at` degrees (within 20), and the share of all edges that run along it.
fn main_turn(t: &[f64; 180], at: i32) -> Option<(f32, f64)> {
    let all: f64 = t.iter().sum();
    let f = |a: i32| t[a.rem_euclid(180) as usize];
    let near = |a: i32| (-2..=2).map(|k| f(a + k)).sum::<f64>();
    let best = (at - 20..=at + 20).max_by(|a, b| near(*a).total_cmp(&near(*b)))?;
    let n = near(best);
    if all <= 0.0 || n <= 0.0 {
        return None;
    }
    let mean: f64 = (-2..=2).map(|k| f64::from(best + k - at) * f(best + k)).sum::<f64>() / n;
    Some((mean as f32, n / all))
}

fn lines(g: &Grey) -> Lines {
    let g = &g.soft();
    let (w, h) = (g.w, g.h);
    let all = turns(g, 0..w, 0..h);
    // edges that stand (their brightness changes sideways) and edges that lie
    let found = [0, 90].map(|a| main_turn(&all, a).filter(|x| x.1 > 0.16));
    let Some(best) = found.iter().flatten().max_by(|a, b| a.1.total_cmp(&b.1)) else {
        return Lines::None;
    };
    // seen at an angle, lines lean more the further they are from the middle: the mean lean on one side and on the other
    let part = |at: i32, a: [f64; 180], b: [f64; 180]| {
        let mean = |t: &[f64; 180]| {
            let near = || (-25..=25).map(|k: i32| (f64::from(k), t[(at + k).rem_euclid(180) as usize]));
            let (n, all) = (near().map(|x| x.1).sum::<f64>(), t.iter().sum::<f64>());
            (n > 0.4 * all).then(|| near().map(|x| x.0 * x.1).sum::<f64>() / n)
        };
        Some((mean(&a)? - mean(&b)?).abs() as f32)
    };
    let stand = part(0, turns(g, 0..w / 3, 0..h), turns(g, w - w / 3..w, 0..h));
    let lie = part(90, turns(g, 0..w, 0..h / 3), turns(g, 0..w, h - h / 3..h));
    Lines::Some { turned: best.0, part: stand.unwrap_or(0.0).max(lie.unwrap_or(0.0)) }
}

/// `g` in light, not as the eye has it.
fn seam(g: &Grey) -> [f32; 2] {
    let (w, h) = (g.w, g.h);
    if w < 8 || h < 8 {
        return [1.0; 2];
    }
    let v: Vec<f32> = g.v.iter().map(|x| x.powf(2.2)).collect();
    let at = |x: usize, y: usize| v[y * w + x];
    let cols = |a: usize, b: usize| (0..h).map(|y| (at(a, y) - at(b, y)).abs()).sum::<f32>() / h as f32;
    let rows = |a: usize, b: usize| (0..w).map(|x| (at(x, a) - at(x, b)).abs()).sum::<f32>() / w as f32;
    let inside = |n: usize, d: &dyn Fn(usize, usize) -> f32| (0..n - 1).map(|i| d(i, i + 1)).sum::<f32>() / (n - 1) as f32;
    // a step of one in 255 is seen by nobody
    let low = 1.0 / 255.0;
    [cols(0, w - 1) / inside(w, &cols).max(low), rows(0, h - 1) / inside(h, &rows).max(low)]
}

/// The spread of a picture softened by a sixteenth of its width, against its mean; it goes on at the edges.
fn blotch(g: &Grey) -> f32 {
    let n = 64usize;
    let mut v: Vec<f32> = g.fields(n).iter().map(|x| x.exp2()).collect();
    let k: Vec<f32> = (-12i32..=12).map(|i| (-(i * i) as f32 / 32.0).exp()).collect();
    let all: f32 = k.iter().sum();
    for (dx, dy) in [(1, 0), (0, 1)] {
        v = (0..(n * n) as i32)
            .map(|i| {
                let (x, y) = (i % n as i32, i / n as i32);
                let at = |j: i32| v[((y + j * dy).rem_euclid(n as i32) * n as i32 + (x + j * dx).rem_euclid(n as i32)) as usize];
                k.iter().zip(-12..).map(|(k, j)| k * at(j)).sum::<f32>() / all
            })
            .collect();
    }
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt() / mean
}

/// Burnt share, mean and high brightness of what can be seen of a picture.
fn bright(p: &Photo) -> (f32, f32, f32) {
    let light: Vec<f64> = (0..256).map(|c| (f64::from(c) / 255.0).powf(2.2)).collect();
    let (mut n, mut burnt, mut sum, mut steps) = (0u64, 0u64, 0.0, [0u64; 256]);
    for c in p.px.iter().filter(|c| c[3] > 127) {
        let l = 0.2126 * light[usize::from(c[0])] + 0.7152 * light[usize::from(c[1])] + 0.0722 * light[usize::from(c[2])];
        n += 1;
        burnt += u64::from(c[0].min(c[1]).min(c[2]) >= 252);
        sum += l;
        steps[(l * 255.0) as usize] += 1;
    }
    let n = n.max(1);
    let mut over = 0;
    let high = (0..256).rev().find(|i| {
        over += steps[*i];
        over * 100 >= n
    });
    (burnt as f32 / n as f32, (sum / n as f64) as f32, (high.unwrap_or(0) + 1) as f32 / 256.0)
}

fn sorted(mut v: Vec<f32>) -> Vec<f32> {
    v.sort_by(f32::total_cmp);
    v
}

/// The slow change of 8 x 8 fields: each with its neighbours.
fn slow(f: &[f32]) -> Vec<f32> {
    let at = |x: i32, y: i32| f[(y.clamp(0, 7) * 8 + x.clamp(0, 7)) as usize];
    (0..64)
        .map(|i| {
            let (x, y) = (i % 8, i / 8);
            let mut v: Vec<f32> = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy))).map(|(dx, dy)| at(x + dx, y + dy)).collect();
            v = sorted(v);
            v[2..7].iter().sum::<f32>() / 5.0
        })
        .collect()
}

/// Measure a photo.
///
/// ```
/// use kiln_io::photo::{measure, Photo};
/// let px = (0..256 * 256).map(|i| [if (i / 16 + i / 256 / 16) % 2 == 0 { 90 } else { 160 }; 3]).map(|c| [c[0], c[1], c[2], 255]);
/// let m = measure(&Photo { w: 256, h: 256, px: px.collect(), cut: false, plain: true });
/// assert!(m.light < 0.2 && m.spot.is_none(), "{m:?}");
/// ```
pub fn measure(p: &Photo) -> Measured {
    let g = grey(p);
    let seam = {
        let small = Grey { w: g.w, h: g.h, v: g.v.clone() }.small(512);
        seam(&small)
    };
    let small = Grey { w: g.w, h: g.h, v: g.v.clone() }.small(640);
    let f = small.fields(8);
    let low = slow(&f);
    let s = sorted(low.clone());
    let light = s[61] - s[2];
    // what sticks out once the light is even
    let rest: Vec<f32> = f.iter().zip(&low).map(|(a, b)| a - b).collect();
    let r = sorted(rest.iter().map(|x| x.abs()).collect());
    let usual = r[32].max(0.02);
    let i = (0..64).max_by(|a, b| rest[*a].abs().total_cmp(&rest[*b].abs())).unwrap_or(0);
    let spot = (rest[i].abs() > 0.3 && rest[i].abs() > 5.0 * usual).then(|| ([(i % 8) as f32 / 8.0 + 0.0625, (i / 8) as f32 / 8.0 + 0.0625], rest[i]));
    let lines = lines(&small);
    let blotch = blotch(&small);
    let (burnt, mean, high) = bright(p);
    Measured { w: p.w, h: p.h, sharp: sharp(g), lines, light, seam, blotch, burnt, mean, high, spot }
}

/// Fields on a side for the light that lies over a picture.
const FIELDS: usize = 16;
/// Less fall-off than this, in stops, is the material itself: 25 of 28 even scans of ground, stone, bark and wood have less.
const EVEN: f32 = 0.5;
/// Most that is taken out, and from where on nothing helps.
const MOST: f32 = 1.5;
const LOST: f32 = 3.0;

/// The light over a picture, as one curve that bends once: it has no waves shorter than the picture, so dirt, moss and the
/// shade between stones are not in it.
struct Fall {
    c: [f64; 6],
    /// Stops between its dark and its bright side.
    stops: f32,
    /// How much of the unevenness it is, 0..1.
    is: f32,
    /// A large part is far from the curve: the edge of a sun shadow, a glare, or something else in the picture.
    hard: bool,
}

fn bends(x: f64, y: f64) -> [f64; 6] {
    [1.0, x, y, x * x, x * y, y * y]
}

/// The curve through `f` with the weights `w`.
fn curve(at: &[[f64; 6]], f: &[f64], w: &[f64]) -> Option<[f64; 6]> {
    let mut m = [[0.0f64; 7]; 6];
    for ((p, f), w) in at.iter().zip(f).zip(w) {
        for (a, row) in m.iter_mut().enumerate() {
            (0..6).for_each(|b| row[b] += w * p[a] * p[b]);
            row[6] += w * p[a] * f;
        }
    }
    for i in 0..6 {
        let top = (i..6).max_by(|a, b| m[*a][i].abs().total_cmp(&m[*b][i].abs()))?;
        m.swap(i, top);
        let first = m[i];
        if first[i].abs() < 1e-9 {
            return None;
        }
        for (_, row) in m.iter_mut().enumerate().filter(|r| r.0 != i) {
            let k = row[i] / first[i];
            row.iter_mut().zip(first).for_each(|(a, b)| *a -= k * b);
        }
    }
    let mut c = [0.0; 6];
    (0..6).for_each(|i| c[i] = m[i][6] / m[i][i]);
    Some(c)
}

fn fall(p: &Photo) -> Option<Fall> {
    let n = FIELDS;
    if p.w.min(p.h) < 4 * n {
        return None;
    }
    let g = grey(p).small(640);
    if g.w.min(g.h) < 2 * n {
        return None;
    }
    // the middle of each field: neither its cracks nor its glints
    let field = |i: usize| -> f64 {
        let (x, y) = (i % n, i / n);
        let (xs, ys) = (x * g.w / n..(x + 1) * g.w / n, y * g.h / n..(y + 1) * g.h / n);
        let v = sorted(ys.flat_map(|y| xs.clone().map(move |x| (x, y))).map(|(x, y)| g.at(x, y).powf(2.2)).collect());
        let mid = &v[v.len() / 5..(v.len() * 4 / 5).max(v.len() / 5 + 1)];
        (f64::from(mid.iter().sum::<f32>() / mid.len() as f32) + 0.004).log2()
    };
    let f: Vec<f64> = (0..n * n).map(field).collect();
    let mid = |i: usize| (i as f64 + 0.5) / n as f64 * 2.0 - 1.0;
    let at: Vec<[f64; 6]> = (0..n * n).map(|i| bends(mid(i % n), mid(i / n))).collect();
    let on = |c: &[f64; 6]| -> Vec<f64> { at.iter().map(|p| p.iter().zip(c).map(|(a, b)| a * b).sum()).collect() };
    let mut w = vec![1.0; n * n];
    let mut c = curve(&at, &f, &w)?;
    // what lies far off the curve (moss, a hole) does not pull it
    for _ in 0..12 {
        let r: Vec<f64> = f.iter().zip(on(&c)).map(|(a, b)| a - b).collect();
        let mut d: Vec<f64> = r.iter().map(|x| x.abs()).collect();
        d.sort_by(f64::total_cmp);
        let far = 4.0 * (1.48 * d[n * n / 2] + 0.02);
        w = r.iter().map(|x| (1.0 - (x / far).powi(2)).max(0.0).powi(2)).collect();
        c = curve(&at, &f, &w)?;
    }
    let fit = on(&c);
    let r: Vec<f64> = f.iter().zip(&fit).map(|(a, b)| a - b).collect();
    let mut s = fit.clone();
    s.sort_by(f64::total_cmp);
    let stops = (s[n * n * 97 / 100] - s[n * n * 3 / 100]) as f32;
    let mean = f.iter().sum::<f64>() / f.len() as f64;
    let all = f.iter().map(|x| (x - mean).powi(2)).sum::<f64>();
    let is = (1.0 - r.iter().map(|x| x * x).sum::<f64>() / all.max(1e-9)) as f32;
    let patch = |off: &dyn Fn(f64) -> bool| patch(&r.iter().map(|x| off(*x)).collect::<Vec<_>>(), n);
    let hard = patch(&|x| x > 0.8) >= 0.06 || patch(&|x| x > 0.5) >= 0.12 || patch(&|x| x < -1.0) >= 0.08;
    Some(Fall { c, stops, is, hard })
}

/// The largest connected part of `on`, a field `n` wide, as a share of it.
fn patch(on: &[bool], n: usize) -> f32 {
    let mut left = on.to_vec();
    let mut best = 0;
    for i in 0..on.len() {
        let (mut open, mut size) = (vec![i], 0);
        while let Some(k) = open.pop() {
            if !std::mem::take(&mut left[k]) {
                continue;
            }
            size += 1;
            let (x, y) = (k % n, k / n);
            let next = [(x > 0, k.wrapping_sub(1)), (x + 1 < n, k + 1), (y > 0, k.wrapping_sub(n)), (y + 1 < n, k + n)];
            open.extend(next.iter().filter(|a| a.0).map(|a| a.1));
        }
        best = best.max(size);
    }
    best as f32 / on.len().max(1) as f32
}

/// What [`even`] did.
#[derive(Clone, Debug, PartialEq)]
pub enum Evened {
    /// Its light is even: nothing was changed.
    Already,
    /// The picture without the fall-off, and how many stops of how many were taken out.
    Done { photo: Photo, by: f32, of: f32 },
    /// A sun shadow, a glare or something else covers part of it: no repair, another photo.
    Hard,
}

/// Take out the soft fall-off of the light over a photo of a surface: darker corners, one side in the shade. Only changes as
/// wide as the picture go, at most 1.5 stops, the mean brightness stays, and nothing gets burnt that was not.
///
/// ```
/// use kiln_io::photo::{even, Evened, Photo};
/// let side = |by: f32| {
///     let px = (0..128 * 128).map(|i| (120.0 * (1.0 - by * (i % 128) as f32 / 127.0)) as u8).map(|c| [c, c, c, 255]);
///     Photo { w: 128, h: 128, px: px.collect(), cut: false, plain: true }
/// };
/// assert_eq!(even(&side(0.0)), Evened::Already);
/// let Evened::Done { photo, by, .. } = even(&side(0.3)) else { panic!() };
/// assert!((0.9..1.3).contains(&by) && photo.px[0][0].abs_diff(photo.px[127][0]) <= 6, "{by} {:?}", (photo.px[0], photo.px[127]));
/// ```
pub fn even(p: &Photo) -> Evened {
    let Some(f) = fall(p) else { return Evened::Already };
    if f.hard || f.stops > LOST {
        return Evened::Hard;
    }
    if f.stops < EVEN || f.is < 0.15 {
        return Evened::Already;
    }
    let by = f.stops.min(MOST);
    let part = f64::from(by / f.stops);
    let line = |x: f64, y: f64| -part * bends(x, y).iter().zip(f.c).map(|(a, b)| a * b).sum::<f64>();
    let light: Vec<f64> = (0..256).map(|c| (f64::from(c) / 255.0).powf(2.2)).collect();
    let mid = |i: usize, n: usize| (i as f64 + 0.5) / n as f64 * 2.0 - 1.0;
    // the curve is wide: every 16th pixel has its own number, a straight line goes between them
    let step = 16;
    let (nx, ny) = (p.w / step + 2, p.h / step + 2);
    let gain: Vec<f64> = (0..nx * ny).map(|i| line(mid(i % nx * step, p.w), mid(i / nx * step, p.h)).exp2()).collect();
    let at = |x: usize, y: usize| {
        let (i, j) = (x / step, y / step);
        let (u, v) = ((x % step) as f64 / step as f64, (y % step) as f64 / step as f64);
        let g = |a: usize, b: usize| gain[(j + b) * nx + i + a];
        (g(0, 0) * (1.0 - u) + g(1, 0) * u) * (1.0 - v) + (g(0, 1) * (1.0 - u) + g(1, 1) * u) * v
    };
    let lum = |c: &[u8; 4]| 0.2126 * light[usize::from(c[0])] + 0.7152 * light[usize::from(c[1])] + 0.0722 * light[usize::from(c[2])];
    // a brighter place must not burn: what goes over the knee is bent so that white stays white
    let lift = |l: f64, k: f64| {
        let (t, knee) = (l * k, 0.6);
        if k <= 1.0 || t <= knee {
            return t;
        }
        let (u, top) = ((t - knee) / (1.0 - knee), (k - knee) / (1.0 - knee));
        knee + (1.0 - knee) * u * (1.0 + u / (top * top)) / (1.0 + u)
    };
    // the mean stays: found on every seventh pixel
    let some: Vec<(f64, f64)> = p.px.iter().enumerate().step_by(7).map(|(i, c)| (lum(c), at(i % p.w, i / p.w))).collect();
    let was: f64 = some.iter().map(|x| x.0).sum();
    let mut same = 1.0;
    for _ in 0..4 {
        let now: f64 = some.iter().map(|x| lift(x.0, same * x.1)).sum();
        same *= was / now.max(1e-9);
    }
    // back to bytes over a table: 4096 steps of the square root are finer than a byte
    let back: Vec<u8> = (0..=4096u32).map(|i| (255.0 * (f64::from(i) / 4096.0).powf(2.0 / 2.2)).round() as u8).collect();
    let px = p.px.iter().enumerate().map(|(i, c)| {
        let k = same * at(i % p.w, i / p.w);
        let one = |c: u8| back[(lift(light[usize::from(c)], k).clamp(0.0, 1.0).sqrt() * 4096.0).round() as usize];
        [one(c[0]), one(c[1]), one(c[2]), c[3]]
    });
    Evened::Done { photo: Photo { px: px.collect(), plain: false, ..*p }, by, of: f.stops }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(x: i32, y: i32, k: u32) -> f32 {
        let mut h = (x as u32).wrapping_mul(0x9e37_79b1) ^ (y as u32).wrapping_mul(0x85eb_ca77) ^ k.wrapping_mul(0xc2b2_ae3d);
        h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
        h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
        (h ^ (h >> 15)) as f32 / u32::MAX as f32
    }

    /// Smooth noise that repeats after `n` cells.
    fn noise(x: f32, y: f32, n: i32, k: u32) -> f32 {
        let (i, j) = (x.floor() as i32, y.floor() as i32);
        let s = |t: f32| t * t * (3.0 - 2.0 * t);
        let (u, v) = (s(x - x.floor()), s(y - y.floor()));
        let at = |a: i32, b: i32| hash((i + a).rem_euclid(n), (j + b).rem_euclid(n), k);
        let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
        l(l(at(0, 0), at(1, 0), u), l(at(0, 1), at(1, 1), u), v)
    }

    /// Rough stone: noise in every size down to a pixel. It meets itself at the edges.
    fn stone(x: usize, y: usize, w: usize) -> f32 {
        let (mut v, mut n, mut a) = (0.0, 24, 0.5);
        while n <= w {
            v += a * (noise(x as f32 * n as f32 / w as f32, y as f32 * n as f32 / w as f32, n as i32, n as u32) - 0.5);
            (n, a) = (n * 2, a * 0.8);
        }
        (0.5 + 0.5 * v).clamp(0.02, 0.98)
    }

    fn photo(w: usize, h: usize, f: impl Fn(usize, usize) -> f32) -> Photo {
        let px = (0..w * h).map(|i| (f(i % w, i / w).clamp(0.0, 1.0) * 255.0) as u8).map(|c| [c, c, c, 255]);
        Photo { w, h, px: px.collect(), cut: false, plain: true }
    }

    /// Bricks, the picture turned by `a` degrees and looked at from the side by `far` (0: straight on).
    fn bricks(w: usize, a: f32, far: f32) -> Photo {
        let (s, c) = a.to_radians().sin_cos();
        let one = |x: f32, y: f32| {
            let (u, v) = (x / w as f32 - 0.5, y / w as f32 - 0.5);
            let (u, v) = (c * u + s * v, c * v - s * u);
            let k = 1.0 + far * u;
            let (u, v) = (u / k * 8.0 + 40.0, v / k * 16.0 + 40.0);
            let u = u + 0.5 * (v.floor() % 2.0);
            let gap = u.fract() < 0.05 || v.fract() < 0.1;
            if gap { 0.75 } else { 0.35 + 0.1 * hash(u as i32, v as i32, 5) }
        };
        // a camera sees the mean of what lies in a pixel
        photo(w, w, |x, y| {
            let s: f32 = (0..16).map(|i| one(x as f32 + (i % 4) as f32 / 4.0, y as f32 + (i / 4) as f32 / 4.0)).sum();
            s / 16.0 + 0.06 * (hash(x as i32, y as i32, 3) - 0.5)
        })
    }

    #[test]
    fn a_good_picture_has_nothing_to_say() {
        let m = measure(&photo(512, 512, |x, y| stone(x, y, 512)));
        assert_eq!((m.w, m.h, m.sharp, m.lines), (512, 512, 512, Lines::None));
        assert!(m.light < 0.5 && m.seam[0] < 1.5 && m.seam[1] < 1.5 && m.spot.is_none(), "{m:?}");
    }

    /// Mean light of a square part, in stops.
    fn stops(p: &Photo, x: usize, y: usize, n: usize) -> f32 {
        let one = |i: usize| (f32::from(p.px[(y + i / n) * p.w + x + i % n][0]) / 255.0).powf(2.2);
        ((0..n * n).map(one).sum::<f32>() / (n * n) as f32).log2()
    }

    fn mean(p: &Photo) -> f32 {
        measure(p).mean
    }

    #[test]
    fn soft_light_is_evened_and_the_material_stays() {
        let n = 512usize;
        // stone with a patch of dirt, a patch of moss and dark joints
        let stone = |x: usize, y: usize| {
            let there = |u: usize, v: usize, r: usize| x.abs_diff(u).pow(2) + y.abs_diff(v).pow(2) < r * r;
            let k = if there(130, 300, 30) { 0.6 } else if there(380, 180, 36) { 0.75 } else { 1.0 };
            let joint = if x % 96 < 3 || y % 96 < 3 { 0.6 } else { 1.0 };
            0.6 * k * joint * (0.7 + 0.6 * stone(x, y, n))
        };
        // a lens: corners one stop and a bit darker
        let lens = |x: usize, y: usize| {
            let r = ((x as f32 / n as f32 - 0.5).powi(2) + (y as f32 / n as f32 - 0.5).powi(2)) / 0.5;
            (1.0 + 0.6 * r).powi(-2).powf(1.0 / 2.2)
        };
        let good = photo(n, n, stone);
        let dark = photo(n, n, |x, y| stone(x, y) * lens(x, y));
        assert_eq!(even(&good), Evened::Already);
        let Evened::Done { photo: p, by, of } = even(&dark) else { panic!("{:?}", measure(&dark)) };
        assert!((0.6..1.5).contains(&by) && by == of, "{by} of {of}");
        assert!((mean(&p) / mean(&dark) - 1.0).abs() < 0.02, "{} {}", mean(&p), mean(&dark));
        let far = |q: &Photo, a: (usize, usize), b: (usize, usize)| stops(q, a.0, a.1, 40) - stops(q, b.0, b.1, 40);
        // corners against the middle as in the good picture; dirt and moss against what is beside them too
        for (a, b, was) in [((4, 4), (236, 236), 0.7), ((468, 468), (236, 236), 0.7), ((110, 280), (60, 280), 0.0), ((360, 160), (300, 160), 0.0)] {
            assert!((far(&p, a, b) - far(&good, a, b)).abs() < 0.2, "{a:?} {b:?}: {} for {}", far(&p, a, b), far(&good, a, b));
            assert!((far(&dark, a, b) - far(&good, a, b)).abs() >= was);
        }
        // and a joint is as deep as it was
        let deep = |q: &Photo| stops(q, 192, 230, 3) - stops(q, 205, 230, 3);
        assert!((deep(&p) - deep(&good)).abs() < 0.15, "{} {}", deep(&p), deep(&good));
        assert_eq!(even(&p), Evened::Already);
    }

    #[test]
    fn a_sun_shadow_and_a_glare_are_not_evened() {
        let n = 384usize;
        let with = |f: &dyn Fn(f32, f32) -> f32| photo(n, n, |x, y| (0.45 + 0.3 * stone(x, y, n)) * f(x as f32 / n as f32, y as f32 / n as f32));
        assert_eq!(even(&with(&|_, _| 1.0)), Evened::Already);
        for (what, p) in [
            ("half in the shade", with(&|x, y| if x + 0.4 * y < 0.7 { 1.0 } else { 0.45 })),
            ("a corner in the shade", with(&|x, y| if x + y < 1.3 { 1.0 } else { 0.4 })),
            ("a glare", with(&|x, y| 1.0 + 0.9 * (-((x - 0.6).powi(2) + (y - 0.4).powi(2)) / 0.02).exp())),
        ] {
            assert_eq!(even(&p), Evened::Hard, "{what}");
        }
    }

    /// A real one: pine bark, the right side in the shade (CC0, `pine_bark.txt`).
    #[test]
    fn a_photo_of_bark_is_evened() {
        let p = open(include_bytes!("../tests/fixtures/pine_bark.jpg")).unwrap();
        let Evened::Done { photo: q, by, .. } = even(&p) else { panic!("{:?}", measure(&p)) };
        let (a, b) = (measure(&p), measure(&q));
        assert!((0.6..=1.5).contains(&by) && b.light < 0.6 * a.light, "{by}: {} -> {}", a.light, b.light);
        assert!((b.mean / a.mean - 1.0).abs() < 0.03 && b.blotch < a.blotch, "{a:?} {b:?}");
    }

    #[test]
    fn evening_burns_nothing() {
        // pale grains in a dark corner: lifted they would all be white
        let p = photo(256, 256, |x, y| {
            let fall = 1.0 - 0.55 * ((x as f32 / 128.0 - 1.0).powi(2) + (y as f32 / 128.0 - 1.0).powi(2)) / 2.0;
            fall * if hash(x as i32, y as i32, 5) > 0.9 { 0.98 } else { 0.4 + 0.1 * hash(x as i32, y as i32, 6) }
        });
        let Evened::Done { photo: q, .. } = even(&p) else { panic!() };
        let (a, b) = (measure(&p), measure(&q));
        assert!(b.burnt <= a.burnt + 0.005 && b.light < 0.5 * a.light, "{a:?} {b:?}");
        assert!((b.mean / a.mean - 1.0).abs() < 0.02, "{} {}", a.mean, b.mean);
    }

    #[test]
    fn a_picture_made_bigger_is_found_out() {
        let small = photo(256, 256, |x, y| stone(x, y, 256));
        for by in [2usize, 4] {
            let at = |x: usize, y: usize| f32::from(small.px[y.min(255) * 256 + x.min(255)][0]) / 255.0;
            let big = photo(256 * by, 256 * by, |x, y| {
                let (u, v) = (x as f32 / by as f32, y as f32 / by as f32);
                let (i, j, fu, fv) = (u as usize, v as usize, u.fract(), v.fract());
                let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
                l(l(at(i, j), at(i + 1, j), fu), l(at(i, j + 1), at(i + 1, j + 1), fu), fv)
            });
            assert_eq!(measure(&big).sharp, 256, "x{by}");
        }
    }

    #[test]
    fn lines_say_how_it_was_taken() {
        for a in [0.0, 6.0, -9.0f32] {
            let Lines::Some { turned, part } = measure(&bricks(512, a, 0.0)).lines else { panic!("{a}: no lines") };
            assert!((turned.abs() - a.abs()).abs() < 1.0 && part < 2.0, "{a}: {turned} {part}");
        }
        let Lines::Some { part, .. } = measure(&bricks(512, 0.0, 0.5)).lines else { panic!("no lines") };
        assert!(part > 6.0, "{part}");
    }

    #[test]
    fn a_shadow_and_a_spot_are_told_apart() {
        let dark = measure(&photo(512, 512, |x, y| stone(x, y, 512) * (1.0 - 0.6 * x as f32 / 512.0)));
        assert!(dark.light > 1.5 && dark.spot.is_none(), "{dark:?}");
        assert!(dark.seam[0] > 1.5 && dark.seam[1] < 1.5, "{dark:?}");
        let spot = measure(&photo(512, 512, |x, y| {
            let d = (x as f32 - 360.0).hypot(y as f32 - 150.0);
            stone(x, y, 512) * if d < 36.0 { 0.3 } else { 1.0 }
        }));
        let (at, by) = spot.spot.unwrap();
        assert!((at[0] - 0.7).abs() < 0.1 && (at[1] - 0.3).abs() < 0.1 && by < -0.5 && spot.light < 0.7, "{spot:?}");
    }

    #[test]
    fn burnt_blotches_and_brightness() {
        let good = measure(&photo(512, 512, |x, y| stone(x, y, 512)));
        assert!(good.burnt == 0.0 && good.blotch < 0.15 && (0.1..0.4).contains(&good.mean) && good.high > good.mean, "{good:?}");
        let sun = measure(&photo(512, 512, |x, y| if y < 26 { 1.0 } else { stone(x, y, 512) }));
        assert!((sun.burnt - 0.05).abs() < 0.01, "{sun:?}");
        let patch = measure(&photo(512, 512, |x, y| stone(x, y, 512) * if (x / 256 + y / 256) % 2 == 0 { 0.5 } else { 1.0 }));
        assert!(patch.blotch > 0.3, "{patch:?}");
    }

    /// What phones write: other colours, which side is up, where it was.
    #[test]
    fn phone_colours_become_plain_ones() {
        let p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();
        let srgb = moxcms::ColorProfile::new_srgb().encode().unwrap();
        let save = |icc: Vec<u8>| {
            let mut b = vec![];
            let mut e = image::codecs::png::PngEncoder::new(&mut b);
            image::ImageEncoder::set_icc_profile(&mut e, icc).unwrap();
            image::ImageEncoder::write_image(e, &[200, 60, 40], 1, 1, image::ExtendedColorType::Rgb8).unwrap();
            b
        };
        let (p, q) = (open(&save(p3)).unwrap(), open(&save(srgb)).unwrap());
        // the same red is further out in the smaller range
        assert!(!p.plain && p.px[0][0] > 212 && p.px[0][1] < 55, "{p:?}");
        assert!(q.plain && q.px[0] == [200, 60, 40, 255], "{q:?}");
        let clean = strip(&save(vec![1; 40])).unwrap();
        assert!(!clean.windows(4).any(|w| w == b"iCCP") && open(&clean).unwrap().px == q.px);
    }

    /// Files that hold light have a header with room for the place and the owner.
    #[test]
    fn places_that_hold_light_are_cleaned() {
        let read = |b: &[u8]| image::load_from_memory(b).map(|i| i.into_rgb32f()).unwrap();
        let i = image::Rgb32FImage::from_fn(40, 20, |x, y| image::Rgb([x as f32, y as f32 * 0.1, 3.0]));
        let save = |k| {
            let mut b = Cursor::new(vec![]);
            image::DynamicImage::ImageRgb32F(i.clone()).write_to(&mut b, k).unwrap();
            b.into_inner()
        };
        let exr = save(image::ImageFormat::OpenExr);
        let mut told = exr[..8].to_vec();
        told.extend(b"owner\0string\0\x07\0\0\0Ann Lee");
        told.extend(b"latitude\0float\0\x04\0\0\0\x66\x66\x52\x42");
        // the lines are found by their place in the file: moved on by what was put in
        let more = (told.len() - 8) as u64;
        let mut at = 8;
        let word = |at: &mut usize| {
            let n = exr[*at..].iter().position(|c| *c == 0).unwrap();
            *at += n + 1;
            n
        };
        while word(&mut at) > 0 {
            word(&mut at);
            at += 4 + u32::from_le_bytes(exr[at..at + 4].try_into().unwrap()) as usize;
        }
        told.extend(&exr[8..at]);
        let first = u64::from_le_bytes(exr[at..at + 8].try_into().unwrap()) as usize;
        for c in exr[at..first].as_chunks::<8>().0 {
            told.extend((u64::from_le_bytes(*c) + more).to_le_bytes());
        }
        told.extend(&exr[first..]);
        assert_eq!(read(&told), i);
        let clean = strip(&told).unwrap();
        let has = |b: &[u8], w: &[u8]| b.windows(w.len()).any(|x| x == w);
        assert!(has(&told, b"Ann Lee") && !has(&clean, b"Ann Lee") && !has(&clean, &[0x66, 0x66, 0x52, 0x42]));
        assert_eq!(read(&clean), i);
        assert_eq!(strip(&clean), Some(clean.clone()));
        assert_eq!(strip(&told[..60]), None);

        let hdr = save(image::ImageFormat::Hdr);
        let at = hdr.windows(2).position(|w| w == b"\n\n").unwrap();
        let told = [&hdr[..at], b"\n# made by Ann Lee\nGPS=52.52 13.40", &hdr[at..]].concat();
        let clean = strip(&told).unwrap();
        assert!(!has(&clean, b"Ann") && !has(&clean, b"GPS") && has(&clean, b"FORMAT="));
        assert_eq!(read(&clean), read(&hdr));
    }

    #[test]
    fn broken_files_are_not_stripped() {
        let mut b = vec![];
        image::RgbImage::from_fn(40, 40, |x, y| image::Rgb([x as u8 * 6, y as u8 * 6, 9])).write_to(&mut Cursor::new(&mut b), image::ImageFormat::Jpeg).unwrap();
        assert_eq!(strip(&strip(&b).unwrap()), strip(&b));
        for n in [2, 3, 10, 200, b.len() - 2] {
            assert_eq!(strip(&b[..n]), None, "{n}");
        }
        assert_eq!(strip(b"\x89PNG\r\n\x1a\n\xff\xff\xff\xffIDAT"), None);
    }

    #[test]
    fn limits_hold_before_a_pixel_is_read() {
        // a PNG that says it has 100000 x 100000 pixels
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend(100_000u32.to_be_bytes());
        b.extend(100_000u32.to_be_bytes());
        b.extend([8, 2, 0, 0, 0]);
        let crc = b[12..].iter().fold(!0u32, |c, x| (0..8).fold(c ^ u32::from(*x), |c, _| if c & 1 == 1 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 }));
        b.extend((!crc).to_be_bytes());
        b.extend(b"\0\0\0\0IDAT\x35\xaf\x06\x1e");
        let e = open(&b).unwrap_err();
        assert!(e.contains("megapixels") || e.contains("limit"), "{e}");
        assert!(open(&[0xff, 0xd8, 0xff, 0xe0, 1, 2, 3]).is_err());
    }
}

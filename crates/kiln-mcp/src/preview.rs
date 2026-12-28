//! Inline previews for remote clients (`render inline=true`): when the server runs on another
//! machine the agent cannot open the PNG path it gets back, so the first frame also comes back as
//! a small JPEG in MCP image content. Box-filtered to at most [`MAX_SIDE`] px, quality lowered
//! until it fits [`MAX_BYTES`] (base64 adds a third, so the content stays well under 100 KB).
use kiln_oracle::Image;
use std::path::Path;

/// Longest side of an inline preview, px.
pub const MAX_SIDE: u32 = 512;
/// JPEG byte budget.
pub const MAX_BYTES: usize = 60 * 1024;

/// Area-average downscale so the longest side is at most `max` (never upscales).
///
/// ```
/// let i = kiln_mcp::preview::downscale(&kiln_mcp::backend::ramp(1024, 4), 512);
/// assert_eq!((i.w, i.h), (512, 2));
/// ```
pub fn downscale(img: &Image, max: u32) -> Image {
    let (w, h) = (img.w.max(1), img.h.max(1));
    let s = (max as f64 / w.max(h) as f64).min(1.0);
    let nw = ((w as f64 * s).round() as u32).max(1);
    let nh = ((h as f64 * s).round() as u32).max(1);
    if (nw, nh) == (w, h) {
        return img.clone();
    }
    let mut rgba = Vec::with_capacity((nw * nh * 4) as usize);
    for y in 0..nh {
        let (y0, y1) = (y * h / nh, ((y + 1) * h / nh).max(y * h / nh + 1));
        for x in 0..nw {
            let (x0, x1) = (x * w / nw, ((x + 1) * w / nw).max(x * w / nw + 1));
            let mut acc = [0u32; 4];
            for yy in y0..y1.min(h) {
                for xx in x0..x1.min(w) {
                    let i = ((yy * w + xx) * 4) as usize;
                    for (a, v) in acc.iter_mut().zip(&img.rgba[i..i + 4]) {
                        *a += *v as u32;
                    }
                }
            }
            let n = (y1.min(h) - y0) * (x1.min(w) - x0);
            for a in acc {
                rgba.push((a / n.max(1)) as u8);
            }
        }
    }
    Image { w: nw, h: nh, rgba }
}

/// Downscaled JPEG of `img` (RGB, alpha dropped), within [`MAX_BYTES`].
///
/// ```
/// let j = kiln_mcp::preview::jpeg(&kiln_mcp::backend::ramp(1920, 1080)).unwrap();
/// assert_eq!(&j[..2], &[0xFF, 0xD8]);
/// assert!(j.len() < kiln_mcp::preview::MAX_BYTES);
/// ```
pub fn jpeg(img: &Image) -> Result<Vec<u8>, String> {
    jpeg_max(img, MAX_SIDE)
}

/// Widest side of a contact sheet ([`sheet`]): three 16:9 frames side by side at 320 px.
pub const SHEET_SIDE: u32 = 960;

/// At most this many frames go on a sheet (evenly picked when more were rendered).
pub const SHEET_MAX: usize = 6;

/// Contact sheet: frames tiled left to right, three per row, each `tile` px wide, with a 4 px
/// dark gap, so one inline image shows the start, middle and end of a shot.
///
/// ```
/// let f = kiln_mcp::backend::ramp(160, 90);
/// let s = kiln_mcp::preview::sheet(&[f.clone(), f.clone(), f], 100);
/// assert_eq!((s.w, s.h), (3 * 100 + 2 * 4, 56));
/// let s = kiln_mcp::preview::sheet(&vec![kiln_mcp::backend::ramp(160, 90); 4], 100);
/// assert_eq!((s.w, s.h), (308, 2 * 56 + 4));
/// ```
pub fn sheet(frames: &[Image], tile: u32) -> Image {
    grid(frames, tile, 3)
}

/// [`sheet`] with at most `cols` per row.
pub fn grid(frames: &[Image], tile: u32, cols: usize) -> Image {
    const GAP: u32 = 4;
    let tiles: Vec<Image> = frames.iter().map(|f| downscale_w(f, tile)).collect();
    let cols = tiles.len().clamp(1, cols.max(1)) as u32;
    let rows = (tiles.len() as u32).div_ceil(cols).max(1);
    let th = tiles.iter().map(|t| t.h).max().unwrap_or(1);
    let (w, h) = (cols * tile + (cols - 1) * GAP, rows * th + (rows - 1) * GAP);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for px in rgba.chunks_mut(4) {
        px.copy_from_slice(&[24, 24, 24, 255]);
    }
    for (i, t) in tiles.iter().enumerate() {
        let (cx, cy) = (
            (i as u32 % cols) * (tile + GAP),
            (i as u32 / cols) * (th + GAP),
        );
        for y in 0..t.h {
            let src = &t.rgba[(y * t.w * 4) as usize..((y + 1) * t.w * 4) as usize];
            let o = (((cy + y) * w + cx) * 4) as usize;
            rgba[o..o + src.len()].copy_from_slice(src);
        }
    }
    Image { w, h, rgba }
}

/// The picture with a number from 1 to 99 on a dark square in its upper left corner.
///
/// ```
/// let mut f = kiln_mcp::backend::ramp(320, 180);
/// kiln_mcp::preview::number(&mut f, 3);
/// let at = |x: usize, y: usize| f.rgba[(y * 320 + x) * 4];
/// assert!(at(1, 1) == 16 && (0..32).any(|x| at(x, 16) == 255));
/// // two digits are as wide as two
/// let [mut one, mut two] = [kiln_mcp::backend::ramp(188, 106), kiln_mcp::backend::ramp(188, 106)];
/// kiln_mcp::preview::number(&mut one, 2);
/// kiln_mcp::preview::number(&mut two, 12);
/// let dark = |f: &kiln_oracle::Image| (0..188).filter(|x| f.rgba[(3 * 188 + x) * 4..][..3] == [16; 3]).count();
/// assert_eq!([dark(&one), dark(&two)], [18, 30]);
/// ```
pub fn number(img: &mut Image, n: usize) {
    // 5 x 7 dots, a row a byte
    const DIGITS: [[u8; 7]; 10] = [
        [14, 17, 19, 21, 25, 17, 14],
        [4, 12, 4, 4, 4, 4, 14],
        [14, 17, 1, 2, 4, 8, 31],
        [31, 2, 4, 2, 1, 17, 14],
        [2, 6, 10, 18, 31, 2, 2],
        [31, 16, 30, 1, 1, 17, 14],
        [6, 8, 16, 30, 17, 17, 14],
        [31, 1, 2, 4, 8, 8, 8],
        [14, 17, 17, 14, 17, 17, 14],
        [14, 17, 17, 15, 1, 2, 12],
    ];
    let k = (img.w.min(img.h) / 60).max(2);
    let all: Vec<usize> = if n > 9 { vec![n / 10 % 10, n % 10] } else { vec![n] };
    for y in 0..(11 * k).min(img.h) {
        for x in 0..((3 + 6 * all.len() as u32) * k).min(img.w) {
            let (c, r) = ((x / k).wrapping_sub(2), (y / k).wrapping_sub(2));
            let digit = all.get(c as usize / 6).filter(|_| c % 6 < 5 && r < 7);
            let on = digit.is_some_and(|d| DIGITS[*d][r as usize] >> (4 - c % 6) & 1 == 1);
            let i = ((y * img.w + x) * 4) as usize;
            img.rgba[i..i + 4].copy_from_slice(&if on { [255; 4] } else { [16, 16, 16, 255] });
        }
    }
}

/// Inline JPEG of a finished [`sheet`].
pub fn sheet_image(sheet: &Image) -> Result<Vec<u8>, String> {
    jpeg_max(sheet, SHEET_SIDE)
}

/// Inline JPEG of rendered frames: one as [`jpeg`], several as a [`sheet`] (at most [`SHEET_MAX`]).
pub fn sheet_jpeg(frames: &[Image]) -> Result<Vec<u8>, String> {
    match frames {
        [one] => jpeg(one),
        many => jpeg_max(&sheet(&many[..many.len().min(SHEET_MAX)], 320), SHEET_SIDE),
    }
}

/// Downscale to `w` px wide (never up), keeping the aspect.
fn downscale_w(img: &Image, w: u32) -> Image {
    let max = (w as f64 * img.w.max(img.h) as f64 / img.w.max(1) as f64).round() as u32;
    downscale(img, max.max(1))
}

/// The frames an inline image shows: the stills if any, else up to [`SHEET_MAX`] evenly picked.
///
/// ```
/// let fr: Vec<i32> = (0..60).collect();
/// assert_eq!(kiln_mcp::preview::sheet_pick(&fr, &[]), vec![0, 12, 24, 35, 47, 59]);
/// assert_eq!(kiln_mcp::preview::sheet_pick(&fr, &[0, 30, 59]), vec![0, 30, 59]);
/// assert_eq!(kiln_mcp::preview::sheet_pick(&[4], &[]), vec![4]);
/// ```
pub fn sheet_pick(frames: &[i32], stills: &[i32]) -> Vec<i32> {
    if !stills.is_empty() {
        return stills.iter().take(SHEET_MAX).copied().collect();
    }
    let n = frames.len();
    if n <= SHEET_MAX {
        return frames.to_vec();
    }
    (0..SHEET_MAX)
        .map(|i| frames[(i * (n - 1) + (SHEET_MAX - 1) / 2) / (SHEET_MAX - 1)])
        .collect()
}

/// JPEG of PNG frames: one frame as [`jpeg_file`], several as a [`sheet`].
///
/// ```
/// let d = std::env::temp_dir().join(format!("kiln-sheet-{}", std::process::id()));
/// std::fs::create_dir_all(&d).unwrap();
/// let ps: Vec<_> = (0..3).map(|i| d.join(format!("f{i}.png"))).collect();
/// for p in &ps {
///     std::fs::write(p, kiln_mcp::backend::png_stored(&kiln_mcp::backend::ramp(64, 36))).unwrap();
/// }
/// assert_eq!(&kiln_mcp::preview::sheet_files(&ps).unwrap()[..2], &[0xFF, 0xD8]);
/// std::fs::remove_dir_all(&d).unwrap();
/// ```
pub fn sheet_files(paths: &[std::path::PathBuf]) -> Result<Vec<u8>, String> {
    if paths.len() <= 1 {
        return jpeg_file(paths.first().ok_or("no frames")?);
    }
    let mut imgs = vec![];
    for p in paths {
        let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        imgs.push(decode_png(&b)?);
    }
    let tile = SHEET_SIDE.min(3 * MAX_SIDE) / (paths.len().min(3) as u32);
    jpeg_max(&sheet(&imgs, tile.min(MAX_SIDE)), SHEET_SIDE)
}

/// [`jpeg`] with a custom longest side.
fn jpeg_max(img: &Image, max: u32) -> Result<Vec<u8>, String> {
    let small = downscale(img, max);
    let rgb: Vec<u8> = small
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut last = Vec::new();
    for q in [80u8, 65, 50, 35] {
        let mut out = Vec::new();
        jpeg_encoder::Encoder::new(&mut out, q)
            .encode(
                &rgb,
                small.w as u16,
                small.h as u16,
                jpeg_encoder::ColorType::Rgb,
            )
            .map_err(|e| format!("jpeg: {e}"))?;
        if out.len() <= MAX_BYTES {
            return Ok(out);
        }
        last = out;
    }
    Ok(last)
}

/// Decode an 8/16-bit PNG (any colour type) to RGBA8.
///
/// ```
/// let p = kiln_mcp::backend::png_stored(&kiln_mcp::backend::ramp(3, 2));
/// let i = kiln_mcp::preview::decode_png(&p).unwrap();
/// assert_eq!((i.w, i.h, i.rgba[3 * 4]), (3, 2, 255));
/// ```
pub fn decode_png(bytes: &[u8]) -> Result<Image, String> {
    let mut d = png::Decoder::new(std::io::Cursor::new(bytes));
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().map_err(|e| format!("png: {e}"))?;
    let mut buf = vec![0; r.output_buffer_size().ok_or("png: too large")?];
    let info = r.next_frame(&mut buf).map_err(|e| format!("png: {e}"))?;
    let px = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
        png::ColorType::GrayscaleAlpha => px
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Indexed => return Err("png: palette not expanded".into()),
    };
    Ok(Image {
        w: info.width,
        h: info.height,
        rgba,
    })
}

/// JPEG preview of a PNG file.
///
/// ```
/// let p = std::env::temp_dir().join(format!("kiln-prev-{}.png", std::process::id()));
/// std::fs::write(&p, kiln_mcp::backend::png_stored(&kiln_mcp::backend::ramp(64, 32))).unwrap();
/// assert_eq!(&kiln_mcp::preview::jpeg_file(&p).unwrap()[..2], &[0xFF, 0xD8]);
/// std::fs::remove_file(&p).unwrap();
/// ```
pub fn jpeg_file(p: &Path) -> Result<Vec<u8>, String> {
    let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    jpeg(&decode_png(&b)?)
}

/// Standard base64 (with padding).
///
/// ```
/// assert_eq!(kiln_mcp::preview::base64(b"Man"), "TWFu");
/// assert_eq!(kiln_mcp::preview::base64(b"Ma"), "TWE=");
/// assert_eq!(kiln_mcp::preview::base64(b"M"), "TQ==");
/// ```
pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

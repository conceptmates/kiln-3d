//! `inspect what=tex`: the images materials use, read from their files: size, opaque share, the
//! shape the alpha draws and the colour at its top and bottom. Agent test v8 motion: 4 `run`
//! calls read card textures with numpy (alpha profiles, pixel colours) to find a ten-spike star
//! the brief wanted five-pointed.

use crate::look::hex;
use kiln_io::glb;
use kiln_ir::Scene;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What the alpha of an RGBA8 image draws: `(opaque share, shape words, top hex, bottom hex)`.
///
/// ```
/// let mut t = kiln_ir::Texture::new(kiln_ir::Id(1), "s");
/// t.shape = kiln_ir::Shape2::default_of("star").unwrap();
/// t.size = 128;
/// let px = kiln_io::tex2d::raster(&t);
/// let (_, shape, _, _) = kiln_mcp::texinfo::read(128, 128, &px).unwrap();
/// assert!(shape.starts_with("5-point star"), "{shape}");
/// t.shape = kiln_ir::Shape2::default_of("disc").unwrap();
/// let (_, shape, _, _) = kiln_mcp::texinfo::read(128, 128, &kiln_io::tex2d::raster(&t)).unwrap();
/// assert_eq!(shape, "disc");
/// ```
pub fn read(w: u32, h: u32, px: &[u8]) -> Option<(f64, String, String, String)> {
    let (w, h) = (w as usize, h as usize);
    let a = |x: usize, y: usize| px[(y * w + x) * 4 + 3] > 127;
    let mut n = 0usize;
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if a(x, y) {
                n += 1;
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
    }
    if n == 0 {
        return None;
    }
    let share = n as f64 / (w * h) as f64;
    let mean = |ys: std::ops::Range<usize>| {
        let mut s = [0.0f64; 3];
        let mut k = 0.0f64;
        for y in ys {
            for x in x0..=x1 {
                if a(x, y) {
                    let i = (y * w + x) * 4;
                    for c in 0..3 {
                        s[c] += crate::look::lin(px[i + c] as f64 / 255.0);
                    }
                    k += 1.0;
                }
            }
        }
        hex(s.map(|v| v / k.max(1.0)))
    };
    let band = ((y1 - y0) / 5).max(1);
    let (top, bot) = (mean(y0..y0 + band), mean(y1 + 1 - band..y1 + 1));
    if share > 0.995 {
        return Some((share, "opaque".into(), top, bot));
    }
    let (cx, cy) = ((x0 + x1) as f64 / 2.0, (y0 + y1) as f64 / 2.0);
    let bbox = ((x1 - x0 + 1) * (y1 - y0 + 1)) as f64;
    // radius of the outer edge per direction
    let rad: Vec<f64> = (0..180)
        .map(|i| {
            let t = std::f64::consts::TAU * i as f64 / 180.0;
            let mut r = 0.0;
            let mut d = 0.0;
            while d < (w.max(h)) as f64 {
                let (x, y) = (cx + d * t.cos(), cy - d * t.sin());
                if x < 0.0 || y < 0.0 || x >= w as f64 || y >= h as f64 {
                    break;
                }
                if a(x as usize, y as usize) {
                    r = d;
                }
                d += 0.5;
            }
            r
        })
        .collect();
    let hi = rad.iter().copied().fold(0.0, f64::max);
    let lo = rad.iter().copied().fold(f64::MAX, f64::min);
    let hole = !a(cx as usize, cy as usize);
    let fill = n as f64 / bbox;
    let shape = if fill > 0.97 {
        "rect".to_string()
    } else if lo > 0.93 * hi && fill > 0.88 {
        "rounded rect".to_string()
    } else if lo > 0.93 * hi {
        if hole { "ring" } else { "disc" }.to_string()
    } else {
        // tips: local maxima of the edge radius standing out from the notches
        let m = rad.len();
        let cut = lo + 0.5 * (hi - lo);
        let mut tips = 0;
        let mut up = rad[m - 1] > cut;
        for r in &rad {
            let now = *r > cut;
            if now && !up {
                tips += 1;
            }
            up = now;
        }
        let tips = tips.max(1);
        if lo < 0.75 * hi {
            format!(
                "{tips}-point star (tips {}, notches {} of the width)",
                kiln_oracle::report::num(hi / w as f64, 2),
                kiln_oracle::report::num(lo / w as f64, 2)
            )
        } else if fill > 0.88 {
            "rounded rect".to_string()
        } else {
            format!("{tips}-gon")
        }
    };
    let shape = if hole && !shape.starts_with("ring") {
        format!("{shape} with a hole")
    } else {
        shape
    };
    Some((share, shape, top, bot))
}

/// The glTF files whose pictures are asked for. Each is opened once and only its document is read: a street of 70 MB with 34
/// materials was read 34 times, 2.4 GB for a word on what its cards show.
#[derive(Default)]
struct Files(HashMap<PathBuf, Result<glb::Head, String>>);

impl Files {
    /// Bytes of image `frag` (`img:<name>`) inside glTF `file`.
    fn embedded(&mut self, dir: &Path, file: &str, frag: &str) -> Result<Vec<u8>, String> {
        let p = dir.join(file);
        let h = self.0.entry(p).or_insert_with_key(|p| glb::Head::open(p).map_err(|e| e.to_string()));
        let h = h.as_ref().map_err(|e| e.clone())?;
        match glb::resolve(&h.doc, frag).map_err(|e| e.to_string())? {
            glb::Frag::Img(i) => h.image(i).map(|x| x.0).map_err(|e| e.to_string()),
            _ => Err(format!("{frag} is not an image")),
        }
    }
}

/// What an image file's header says: format, bits per channel, alpha channel.
///
/// ```
/// assert_eq!(kiln_mcp::texinfo::header(&[0xff, 0xd8, 0xff]), ("JPEG", 8, false));
/// ```
pub fn header(b: &[u8]) -> (&'static str, u8, bool) {
    if b.starts_with(b"\x89PNG") && b.len() > 26 {
        let (depth, ct) = (b[24], b[25]);
        let alpha = ct == 4 || ct == 6 || (ct == 3 && b.windows(4).any(|w| w == b"tRNS"));
        ("PNG", depth, alpha)
    } else if b.starts_with(&[0xff, 0xd8]) {
        ("JPEG", 8, false)
    } else {
        ("image", 8, true)
    }
}

/// RGBA8 pixels of a PNG or JPEG.
fn decode(b: &[u8]) -> Result<kiln_oracle::Image, String> {
    if b.starts_with(b"\x89PNG") {
        return crate::preview::decode_png(b);
    }
    let i = image::load_from_memory(b)
        .map_err(|e| format!("decode: {e}"))?
        .to_rgba8();
    Ok(kiln_oracle::Image {
        w: i.width(),
        h: i.height(),
        rgba: i.into_raw(),
    })
}

/// Size of an OpenEXR (`dataWindow`) or Radiance HDR image from its header.
///
/// ```
/// let mut b = vec![0x76, 0x2f, 0x31, 0x01, 2, 0, 0, 0];
/// b.extend(b"dataWindow\0box2i\0");
/// b.extend(16i32.to_le_bytes());
/// for v in [0i32, 0, 1023, 511] { b.extend(v.to_le_bytes()); }
/// assert_eq!(kiln_mcp::texinfo::hdr_size(&b), Some(("EXR", 1024, 512)));
/// assert_eq!(kiln_mcp::texinfo::hdr_size(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 256 +X 512\n"), Some(("HDR", 512, 256)));
/// ```
pub fn hdr_size(b: &[u8]) -> Option<(&'static str, u32, u32)> {
    if b.starts_with(&[0x76, 0x2f, 0x31, 0x01]) {
        let mut i = 8;
        loop {
            let n = b.get(i..)?.iter().position(|c| *c == 0)?;
            if n == 0 {
                return None;
            }
            let name = &b[i..i + n];
            i += n + 1;
            i += b.get(i..)?.iter().position(|c| *c == 0)? + 1;
            let size = i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize;
            i += 4;
            if name == b"dataWindow" {
                let r = |k: usize| -> Option<i32> {
                    Some(i32::from_le_bytes(
                        b.get(i + 4 * k..i + 4 * k + 4)?.try_into().ok()?,
                    ))
                };
                return Some((
                    "EXR",
                    (r(2)? - r(0)? + 1) as u32,
                    (r(3)? - r(1)? + 1) as u32,
                ));
            }
            i += size;
        }
    }
    if b.starts_with(b"#?") {
        let text = String::from_utf8_lossy(&b[..b.len().min(4096)]);
        let line = text
            .lines()
            .find(|l| l.starts_with("-Y ") || l.starts_with("+Y "))?;
        let w: Vec<&str> = line.split_whitespace().collect();
        return Some(("HDR", w.get(3)?.parse().ok()?, w.get(1)?.parse().ok()?));
    }
    None
}

/// The alpha in numbers: mean, soft share (neither clear nor opaque), the colour at the centre,
/// and two rings of 36 samples (`#` opaque, `.` clear) at 0.2 and 0.35 of the width from the
/// centre, counter-clockwise from +x: the profile agents sampled with numpy.
///
/// ```
/// let mut t = kiln_ir::Texture::new(kiln_ir::Id(1), "s");
/// t.size = 64;
/// let p = kiln_mcp::texinfo::profile(64, 64, &kiln_io::tex2d::raster(&t));
/// assert!(p.contains("r0.2 ####################################"), "{p}");
/// ```
pub fn profile(w: u32, h: u32, px: &[u8]) -> String {
    let (w, h) = (w as usize, h as usize);
    let n = (w * h).max(1);
    let (mut soft, mut sum) = (0usize, 0u64);
    for i in 0..w * h {
        let a = px[i * 4 + 3];
        sum += a as u64;
        if a > 8 && a < 247 {
            soft += 1;
        }
    }
    let at = |x: f64, y: f64| {
        let (x, y) = (
            (x as usize).min(w.saturating_sub(1)),
            (y as usize).min(h.saturating_sub(1)),
        );
        (y * w + x) * 4
    };
    let ring = |r: f64| -> String {
        (0..36)
            .map(|k| {
                let t = std::f64::consts::TAU * k as f64 / 36.0;
                let i = at(
                    w as f64 / 2.0 + r * w as f64 * t.cos(),
                    h as f64 / 2.0 - r * h as f64 * t.sin(),
                );
                if px[i + 3] > 127 {
                    '#'
                } else {
                    '.'
                }
            })
            .collect()
    };
    let c = at(w as f64 / 2.0, h as f64 / 2.0);
    format!(
        "alpha mean {} soft {}%, centre {} a={}; ring r0.2 {} r0.35 {}",
        kiln_oracle::report::num(sum as f64 / n as f64 / 255.0, 2),
        kiln_oracle::report::num(soft as f64 * 100.0 / n as f64, 1),
        hex([0, 1, 2].map(|k| crate::look::lin(px[c + k] as f64 / 255.0))),
        kiln_oracle::report::num(px[c + 3] as f64 / 255.0, 2),
        ring(0.2),
        ring(0.35)
    )
}

/// Colour space Blender gives an image in this slot: colour slots sRGB, data slots Non-Color.
fn space(slot: kiln_ir::TexSlot) -> &'static str {
    use kiln_ir::TexSlot::*;
    match slot {
        Base | Emit | SpecularColor => "sRGB",
        _ => "Non-Color",
    }
}

/// One line per material image (`sel`: material or object names; base and emit of one file
/// share a line): file, size, format, bits, colour space, how the material uses its alpha, the
/// opaque share and shape, colours, and the alpha profile. Then the world HDRI and the scene's
/// `tex` lines.
pub fn info(s: &Scene, dir: &Path, sel: Option<&str>) -> String {
    let want: Vec<&str> = sel
        .map(|q| q.split(',').map(str::trim).collect())
        .unwrap_or_default();
    // materials of the named objects too
    let mut via: Vec<kiln_ir::Id> = vec![];
    for o in &s.objects {
        if !want.contains(&o.name.as_str()) {
            continue;
        }
        if let kiln_ir::ObjKind::Mesh(mi) = &o.kind {
            if let Some(me) = s.mesh(mi.mesh) {
                for (i, m) in me.mats.iter().enumerate() {
                    via.push(o.mats.get(i).copied().unwrap_or(*m));
                }
            }
        }
    }
    let mut t = String::new();
    let mut files = Files::default();
    for m in &s.materials {
        if !want.is_empty() && !want.contains(&m.name.as_str()) && !via.contains(&m.id) {
            continue;
        }
        let mut done: Vec<String> = vec![];
        for x in &m.tex {
            let f = &x.src.file;
            let key = format!("{f}#{}", x.src.frag);
            if done.contains(&key) {
                continue;
            }
            done.push(key);
            let slots: Vec<&str> = m
                .tex
                .iter()
                .filter(|y| y.src == x.src)
                .map(|y| y.slot.key())
                .collect();
            t += &format!("\nmat {} {}_tex {f}", m.name, slots.join("_tex,"));
            let bytes = if x.src.frag.is_empty() {
                std::fs::read(dir.join(f)).map_err(|e| e.to_string())
            } else {
                t += &format!("#{}", x.src.frag);
                files.embedded(dir, f, &x.src.frag)
            };
            let bytes = match bytes {
                Ok(b) => b,
                Err(e) => {
                    t += &format!(": {e}");
                    continue;
                }
            };
            let (fmt, bits, has_alpha) = header(&bytes);
            match decode(&bytes) {
                Ok(i) => {
                    let use_alpha = match m.alpha {
                        kiln_ir::AlphaMode::Opaque => "mat alpha=opaque (alpha unused)",
                        kiln_ir::AlphaMode::Mask => "mat alpha=clip, straight",
                        kiln_ir::AlphaMode::Blend => "mat alpha=blend, straight",
                    };
                    t += &format!(
                        " {}x{} {fmt} {bits}-bit {} {}, {use_alpha}",
                        i.w,
                        i.h,
                        if has_alpha { "RGBA" } else { "RGB" },
                        space(x.slot)
                    );
                    if let Some((share, shape, top, bot)) = read(i.w, i.h, &i.rgba) {
                        t += &format!(
                            ": {}% opaque, {shape}, top {top} bottom {bot}",
                            kiln_oracle::report::num(share * 100.0, 0)
                        );
                        if has_alpha && share <= 0.995 {
                            t += "\n  ";
                            t += &profile(i.w, i.h, &i.rgba);
                        }
                    } else {
                        t += ": fully clear (alpha 0 everywhere)";
                    }
                }
                Err(e) => t += &format!(" {fmt}: {e}"),
            }
        }
    }
    if let Some(h) = s.world.hdri.as_ref().or(s.world.pano.as_ref().map(|p| &p.file)) {
        if want.is_empty() || want.contains(&"world") {
            let p = dir.join(h);
            let head = std::fs::File::open(&p).and_then(|f| {
                use std::io::Read;
                let mut b = vec![];
                f.take(1 << 16).read_to_end(&mut b)?;
                Ok(b)
            });
            let name = Path::new(h)
                .file_name()
                .map(|x| x.to_string_lossy().into_owned())
                .unwrap_or_else(|| h.clone());
            t += &match head.as_deref().map(hdr_size) {
                Ok(Some((fmt, w, ht))) => format!("\nworld hdri {name} {w}x{ht} {fmt} Linear"),
                Ok(None) => format!("\nworld hdri {name}: not an EXR or HDR header"),
                Err(e) => format!("\nworld hdri {name}: {e}"),
            };
        }
    }
    for x in &s.textures {
        t += &format!(
            "\n{} -> {}",
            kiln_lang::print(&{
                let mut one = Scene::new("t");
                one.textures.push(x.clone());
                one
            })
            .lines()
            .find(|l| l.starts_with("tex "))
            .unwrap_or_default(),
            x.file()
        );
    }
    if t.is_empty() {
        return "no material images and no tex lines; `tex <name> star points=5 fill=#ff4fa0 fill2=#9e2f5f` makes one (rect disc ring star poly), `mat X base_tex=<name>` uses it".into();
    }
    t.trim_start().to_string()
}

/// `scene open` lines for card images (base / emit with alpha): the shape their alpha draws, so
/// an agent sees what a card shows without rendering it. Agent test P2 motion: a "star" card whose
/// image drew a 10-spike blob cost 10-19 calls to find out and rebuild. At most 4 lines.
///
/// ```
/// let d = std::env::temp_dir().join(format!("kiln-texshape-{}", std::process::id()));
/// std::fs::create_dir_all(&d).unwrap();
/// let s = kiln_lang::parse("kiln 1\nscene s\ntex star star points=5 size=128\nmat card base_tex=\"tex/star.png\" alpha=blend\n").unwrap();
/// kiln_io::tex2d::write_all(&s, &d).unwrap();
/// let t = kiln_mcp::texinfo::shape_lines(&s, &d);
/// assert!(t.starts_with("\ntex: mat card star.png draws a 5-point star"), "{t}");
/// std::fs::remove_dir_all(&d).unwrap();
/// ```
pub fn shape_lines(s: &Scene, dir: &Path) -> String {
    let mut t = String::new();
    let mut n = 0;
    let mut files = Files::default();
    // what a picture draws, by file and name in it: many materials take the same one
    let mut known: HashMap<(&str, &str), Option<String>> = HashMap::new();
    for m in &s.materials {
        let Some(x) = m
            .tex
            .iter()
            .find(|x| matches!(x.slot, kiln_ir::TexSlot::Base | kiln_ir::TexSlot::Emit))
        else {
            continue;
        };
        let (f, frag) = (&x.src.file, &x.src.frag);
        let mut draws = || {
            let bytes = if frag.is_empty() {
                let p = dir.join(f);
                if std::fs::metadata(&p).ok()?.len() > 8 << 20 {
                    return None;
                }
                std::fs::read(p).ok()?
            } else {
                files.embedded(dir, f, frag).ok()?
            };
            if !header(&bytes).2 {
                return None;
            }
            let i = decode(&bytes).ok()?;
            let (share, shape, _, _) = read(i.w, i.h, &i.rgba)?;
            (share <= 0.995).then_some(shape)
        };
        let Some(shape) = known.entry((f, frag)).or_insert_with(&mut draws) else {
            continue;
        };
        let name = Path::new(f)
            .file_name()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_else(|| f.clone());
        let a = if shape.starts_with(|c: char| c.is_ascii_digit()) {
            "a "
        } else {
            ""
        };
        t += &format!(
            "\ntex: mat {} {name} draws {a}{shape} (inspect what=tex sel={}; a `tex` line redraws it)",
            m.name, m.name
        );
        n += 1;
        if n == 4 {
            break;
        }
    }
    t
}

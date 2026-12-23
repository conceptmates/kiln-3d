//! Textures of a file: found on the disk, and turned into what glTF holds.
use crate::model::{Image, Mat, Model};
use std::path::{Path, PathBuf};

/// sRGB to linear.
pub fn linear(c: f32) -> f32 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// A file named in another file. The path may come from another machine, so its last part is also looked for next to
/// the file and in the usual texture folders. Upper and lower case do not matter.
pub fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    let name = name.trim().trim_matches('"').replace('\\', "/");
    if name.is_empty() {
        return None;
    }
    let p = dir.join(&name);
    if p.is_file() {
        return Some(p);
    }
    let last = name.rsplit('/').next()?.to_lowercase();
    let mut dirs = vec![dir.to_path_buf()];
    let subs = |d: &Path| -> Vec<PathBuf> {
        let Ok(r) = std::fs::read_dir(d) else { return vec![] };
        let mut v: Vec<PathBuf> = r
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_lowercase();
                n.ends_with(".fbm") || ["textures", "texture", "tex", "maps", "images", "materials"].contains(&n.as_str())
            })
            .map(|e| e.path())
            .collect();
        v.sort();
        v
    };
    dirs.extend(subs(dir));
    // `model/source/x.fbx` with `model/textures/`
    if let Some(up) = dir.parent() {
        dirs.extend(subs(up));
    }
    dirs.iter().find_map(|d| {
        std::fs::read_dir(d)
            .ok()?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().to_lowercase() == last)
            .map(|e| e.path())
            .filter(|p| p.is_file())
    })
}

/// Texture `name` from the disk; a note when that fails.
pub fn file(m: &mut Model, dir: &Path, name: &str) -> Option<usize> {
    let Some(p) = find(dir, name) else {
        m.notes.push(format!("texture {} not found", name.rsplit(['/', '\\']).next().unwrap_or(name)));
        return None;
    };
    let b = std::fs::read(&p).ok()?;
    add(m, &p.file_name().unwrap_or_default().to_string_lossy(), &b)
}

/// Texture from bytes; the same picture is kept once.
pub fn add(m: &mut Model, name: &str, b: &[u8]) -> Option<usize> {
    let stem = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let mime = match b {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, ..] => Some("image/jpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    };
    let (mime, bytes) = match mime {
        Some(k) => (k, b.to_vec()),
        None => match decode(name, b) {
            Ok(i) => ("image/png", png(&i)),
            Err(e) => {
                m.notes.push(format!("texture {stem}: {e}"));
                return None;
            }
        },
    };
    let old = m.images.iter().position(|i| i.bytes == bytes);
    old.or_else(|| {
        let name = stem.rsplit_once('.').map_or(stem, |s| s.0).to_string();
        m.images.push(Image { name, mime, bytes });
        Some(m.images.len() - 1)
    })
}

fn decode(name: &str, b: &[u8]) -> Result<image::RgbaImage, String> {
    let f = image::guess_format(b)
        .or_else(|_| image::ImageFormat::from_path(name))
        .map_err(|_| "not a picture Kiln reads (png, jpg, webp, tga, bmp, tif)".to_string())?;
    let mut r = image::ImageReader::with_format(std::io::Cursor::new(b), f);
    let mut l = image::Limits::default();
    (l.max_image_width, l.max_image_height, l.max_alloc) = (Some(16384), Some(16384), Some(2 << 30));
    r.limits(l);
    r.decode().map(|i| i.to_rgba8()).map_err(|e| e.to_string())
}

fn png(i: &image::RgbaImage) -> Vec<u8> {
    let mut o = std::io::Cursor::new(vec![]);
    let _ = i.write_to(&mut o, image::ImageFormat::Png);
    o.into_inner()
}

/// Does it look like a tangent-space normal map (mostly blue)?
pub fn is_normal_map(i: &Image) -> bool {
    let Ok(p) = decode(&i.name, &i.bytes) else { return false };
    let step = (p.len() / 4 / 4096).max(1);
    let (mut n, mut blue) = (0, 0);
    for q in p.pixels().step_by(step) {
        n += 1;
        blue += usize::from(q[2] > 150 && q[2] as i32 > q[0] as i32 + 20 && (q[0] as i32 - 128).abs() < 100);
    }
    blue * 2 > n
}

/// One glTF roughness/metalness texture from two grey ones; `x` keeps the value of the one that is missing.
pub fn pack(m: &mut Model, rough: Option<usize>, metal: Option<usize>, x: &mut Mat) -> Option<usize> {
    let get = |i: Option<usize>| i.and_then(|i| decode(&m.images[i].name, &m.images[i].bytes).ok());
    let (r, b) = (get(rough), get(metal));
    let (w, h) = r.as_ref().or(b.as_ref())?.dimensions();
    let at = |i: &Option<image::RgbaImage>, u: u32, v: u32| {
        i.as_ref().map_or(255, |i| i.get_pixel(u * i.width() / w, v * i.height() / h)[0])
    };
    let o = image::RgbaImage::from_fn(w, h, |u, v| image::Rgba([255, at(&r, u, v), at(&b, u, v), 255]));
    if r.is_some() {
        x.rough = 1.0;
    }
    if b.is_some() {
        x.metal = 1.0;
    }
    let name = format!("{}_mr", x.name);
    add(m, &name, &png(&o))
}

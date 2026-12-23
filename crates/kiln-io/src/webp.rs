//! WebP images (`EXT_texture_webp`, Blender's WebP export): decoded with the pure-Rust `image-webp`
//! crate and handed to the renderer as PNG, the format its texture loader reads.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// True for a RIFF/WEBP container.
///
/// ```
/// assert!(kiln_io::webp::is_webp(b"RIFF\0\0\0\0WEBPVP8 "));
/// assert!(!kiln_io::webp::is_webp(b"\x89PNG\r\n\x1a\n"));
/// ```
pub fn is_webp(b: &[u8]) -> bool {
    b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP"
}

/// Width and height, without decoding the picture.
pub(crate) fn size(bytes: &[u8]) -> Option<[u32; 2]> {
    let (w, h) = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?.dimensions();
    Some([w, h])
}

/// Decode WebP bytes to `(width, height, rgba8)` (animated: the first frame).
pub fn decode(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("webp: {e}"))?;
    let (w, h) = d.dimensions();
    let n = d
        .output_buffer_size()
        .ok_or_else(|| format!("webp: {w}x{h} too large"))?;
    let mut buf = vec![0u8; n];
    d.read_image(&mut buf).map_err(|e| format!("webp: {e}"))?;
    if !d.has_alpha() {
        buf = buf
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
    }
    Ok((w, h, buf))
}

pub(crate) fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.set_compression(png::Compression::Fast);
    let mut wr = e.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(rgba).map_err(|e| e.to_string())?;
    wr.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

/// PNG bytes for WebP bytes. Cached per process by content, so re-exports during an edit loop
/// decode each image once.
///
/// ```
/// let px = [255u8, 0, 0, 255, 0, 0, 255, 128]; // 2x1: opaque red, half-transparent blue
/// let mut w = vec![];
/// image_webp::WebPEncoder::new(&mut w).encode(&px, 2, 1, image_webp::ColorType::Rgba8).unwrap();
/// assert!(kiln_io::webp::is_webp(&w));
/// assert_eq!(kiln_io::webp::decode(&w).unwrap(), (2, 1, px.to_vec()));
/// assert!(kiln_io::webp::to_png(&w).unwrap().starts_with(b"\x89PNG"));
/// ```
pub fn to_png(bytes: &[u8]) -> Result<Arc<Vec<u8>>, String> {
    type Cache = Mutex<HashMap<(u64, usize), Arc<Vec<u8>>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let key = (fnv64(bytes), bytes.len());
    let cache = CACHE.get_or_init(Default::default);
    if let Some(p) = cache.lock().unwrap().get(&key) {
        return Ok(p.clone());
    }
    let (w, h, px) = decode(bytes)?;
    let p = Arc::new(encode_png(w, h, &px)?);
    cache.lock().unwrap().insert(key, p.clone());
    Ok(p)
}

fn fnv64(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, x| {
        (h ^ *x as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

//! Grey masks read from image files (`strands ... map=fur.png`).
use crate::glb::{resolve, Assets, Frag};
use kiln_ir::AssetRef;

/// One grey value 0..1 per pixel, first row on top (v = 0), as textures are read.
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub w: usize,
    pub h: usize,
    pub px: Vec<f32>,
}

impl Mask {
    /// The image `r` names: a PNG or WebP file, or an image inside a glTF.
    ///
    /// ```no_run
    /// let mut a = kiln_io::glb::Assets::new(".");
    /// let m = kiln_io::mask::Mask::load(&mut a, &kiln_ir::AssetRef::parse("fur.png")).unwrap();
    /// println!("{}", m.at([0.5, 0.5]));
    /// ```
    pub fn load(assets: &mut Assets, r: &AssetRef) -> Result<Mask, String> {
        let b = bytes(assets, r).map_err(|e| format!("map {e}"))?;
        Mask::decode(&b).map_err(|e| format!("map {r}: {e}"))
    }

    /// From PNG or WebP bytes; colour images give the mean of red, green and blue.
    pub fn decode(bytes: &[u8]) -> Result<Mask, String> {
        if crate::webp::is_webp(bytes) {
            let (w, h, rgba) = crate::webp::decode(bytes)?;
            return Ok(Mask::new(w as usize, h as usize, 4, &rgba));
        }
        if !bytes.starts_with(b"\x89PNG") {
            return Err("only PNG and WebP images work as a map; save it as PNG".into());
        }
        let mut d = png::Decoder::new(std::io::Cursor::new(bytes));
        d.set_transformations(png::Transformations::normalize_to_color8());
        let mut rd = d.read_info().map_err(|e| e.to_string())?;
        let mut buf = vec![0; rd.output_buffer_size().ok_or("image too large")?];
        let i = rd.next_frame(&mut buf).map_err(|e| e.to_string())?;
        Ok(Mask::new(i.width as usize, i.height as usize, i.color_type.samples(), &buf[..i.buffer_size()]))
    }

    fn new(w: usize, h: usize, n: usize, px: &[u8]) -> Mask {
        let c = if n >= 3 { 3 } else { 1 };
        let px = px.chunks_exact(n).map(|p| p[..c].iter().map(|&v| f32::from(v)).sum::<f32>() / (255.0 * c as f32)).collect();
        Mask { w, h, px }
    }

    /// Value at `uv`, blended between pixels; the image repeats.
    ///
    /// ```
    /// let m = kiln_io::mask::Mask { w: 2, h: 1, px: vec![0.0, 1.0] };
    /// assert_eq!((m.at([0.25, 0.5]), m.at([0.75, 0.5]), m.at([0.5, 0.5]), m.at([1.25, 0.5])), (0.0, 1.0, 0.5, 0.0));
    /// ```
    pub fn at(&self, uv: [f32; 2]) -> f32 {
        if self.px.is_empty() {
            return 1.0;
        }
        let (x, y) = (uv[0] * self.w as f32 - 0.5, uv[1] * self.h as f32 - 0.5);
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let g = |i: f32, j: f32| {
            let (i, j) = ((i as i64).rem_euclid(self.w as i64) as usize, (j as i64).rem_euclid(self.h as i64) as usize);
            self.px[j * self.w + i]
        };
        let (i, j) = (x.floor(), y.floor());
        let row = |j: f32| g(i, j) * (1.0 - fx) + g(i + 1.0, j) * fx;
        row(j) * (1.0 - fy) + row(j + 1.0) * fy
    }
}

/// The file of an image, or of one inside a glTF.
pub(crate) fn bytes(assets: &mut Assets, r: &AssetRef) -> Result<Vec<u8>, String> {
    if r.frag.is_empty() {
        let p = assets.path(&r.file);
        return std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()));
    }
    let a = assets.get(&r.file).map_err(|e| e.to_string())?;
    match resolve(&a.doc, &r.frag).map_err(|e| e.to_string())? {
        Frag::Img(i) => Ok(a.image(i).map_err(|e| e.to_string())?.0),
        _ => Err(format!("{r} is not an image")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_one_bit_png_is_read() {
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, 8, 1);
        e.set_color(png::ColorType::Grayscale);
        e.set_depth(png::BitDepth::One);
        e.write_header().unwrap().write_image_data(&[0b1010_0000]).unwrap();
        let m = Mask::decode(&out).unwrap();
        assert_eq!((m.w, m.h, m.px), (8, 1, vec![1., 0., 1., 0., 0., 0., 0., 0.]));
    }
}

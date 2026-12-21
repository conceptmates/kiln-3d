//! kiln patch k47: Blender 5.3.1's AgX view (display sRGB) and its AgX looks, exactly, for the CPU resolve (`pt`
//! frames) and as data for the GPU tonemap (`jolteon_gpu::kiln_agx`).
//!
//! The view is scene-linear Rec.709 -> Linear FilmLight E-Gamut (matrix), lg2 allocation [-12.47393, 12.5260688],
//! then the config's `luts/AgX_Base_sRGB.cube` (57^3, tetrahedral like OCIO) and a Rec.1886 2.4 decode (k09).
//!
//! A look ("AgX - Punchy", "AgX - Medium High Contrast", ...) is Blender's chain `LookTransform(scene_linear ->
//! AgX Log)` then the AgX view with looks bypassed (`libocio_display_processor.cc`): the "AgX Log" colorspace adds a
//! luminance-compensation cube, so a look is not a curve on the base cube's input. Each look is baked with Blender's
//! own PyOpenColorIO into a 57^3 cube on the base cube's domain (E-Gamut lg2), stored like the base cube
//! (`kiln_agx_looks/*.u16.z`, zlib, `kiln_agx_looks/bake_looks.py`). Against OCIO on 40k random colours (1e-4 ..
//! 200, some zero channels): mean 0.2-0.4/255, p99.9 5-10/255 (saturated colours on the luminance-compensation
//! edge); the base cube rebakes to the shipped one within 1 u16 LSB.
//!
//! Data: AgX by Troy Sobotka, Blender version by Eary Chow; Blender's colour management data, GPL-2.0-or-later.

use jolteon_ir::Vec3;
use std::sync::OnceLock;

/// Edge length of the AgX cubes.
pub const SIZE: usize = 57;
/// The base AgX cube (`AgX_Base_sRGB.cube`): 57^3 RGB, red fastest, u16 little-endian (value / 65535).
pub static CUBE_U16: &[u8] = include_bytes!("kiln_agx_srgb.u16");
/// Scene-linear Rec.709 -> Linear FilmLight E-Gamut, row-major.
pub const TO_E_GAMUT: [f32; 9] = [
    0.559_371_1, 0.304_783_34, 0.135_845_56, 0.076_220_706, 0.787_971_8, 0.135_807_47, 0.065_526_71, 0.164_546_76,
    0.769_926_5,
];

/// Blender's AgX looks, without the "AgX - " prefix, in [`look_index`] order.
pub const LOOKS: [&str; 9] = [
    "Punchy",
    "Greyscale",
    "Very High Contrast",
    "High Contrast",
    "Medium High Contrast",
    "Base Contrast",
    "Medium Low Contrast",
    "Low Contrast",
    "Very Low Contrast",
];
static LOOK_Z: [&[u8]; 9] = [
    include_bytes!("kiln_agx_looks/punchy.u16.z"),
    include_bytes!("kiln_agx_looks/greyscale.u16.z"),
    include_bytes!("kiln_agx_looks/very_high_contrast.u16.z"),
    include_bytes!("kiln_agx_looks/high_contrast.u16.z"),
    include_bytes!("kiln_agx_looks/medium_high_contrast.u16.z"),
    include_bytes!("kiln_agx_looks/base_contrast.u16.z"),
    include_bytes!("kiln_agx_looks/medium_low_contrast.u16.z"),
    include_bytes!("kiln_agx_looks/low_contrast.u16.z"),
    include_bytes!("kiln_agx_looks/very_low_contrast.u16.z"),
];

/// Index of a Blender AgX look name ("AgX - Punchy" or "Punchy", any case); `None` for "None", "" and unknown names.
///
/// ```
/// use jolteon_cpu::agx_exact::look_index;
/// assert_eq!(look_index("AgX - Punchy"), Some(0));
/// assert_eq!(look_index("agx - medium high contrast"), Some(4));
/// assert_eq!(look_index("Greyscale"), Some(1));
/// assert_eq!(look_index("None"), None);
/// assert_eq!(look_index("Filmic - Punchy"), None);
/// ```
pub fn look_index(name: &str) -> Option<u8> {
    let n = name.trim();
    let n = n
        .get(..6)
        .filter(|p| p.eq_ignore_ascii_case("agx - "))
        .map_or(n, |_| &n[6..])
        .trim();
    LOOKS.iter().position(|l| l.eq_ignore_ascii_case(n)).map(|i| i as u8)
}

/// The u16 cube of `look` (`None` = the base view): 57^3 RGB, red fastest, little-endian.
pub fn cube_u16(look: Option<u8>) -> Result<std::borrow::Cow<'static, [u8]>, String> {
    let Some(i) = look else {
        return Ok(std::borrow::Cow::Borrowed(CUBE_U16));
    };
    let z = LOOK_Z.get(i as usize).ok_or_else(|| format!("agx: no look {i}"))?;
    let v = crate::encode::zlib_decompress_with_capacity(z, CUBE_U16.len())?;
    if v.len() != CUBE_U16.len() {
        return Err(format!("agx: look {i} cube has {} bytes", v.len()));
    }
    Ok(std::borrow::Cow::Owned(v))
}

/// The f32 cube of `look`, decoded once per process.
fn cube(look: Option<u8>) -> &'static [f32] {
    static CUBES: [OnceLock<Vec<f32>>; 10] = [const { OnceLock::new() }; 10];
    let slot = look.map_or(9, |i| (i as usize).min(8));
    CUBES[slot].get_or_init(|| {
        let b = cube_u16(look).unwrap_or(std::borrow::Cow::Borrowed(CUBE_U16));
        b.chunks_exact(2).map(|p| f32::from(u16::from_le_bytes([p[0], p[1]])) / 65535.0).collect()
    })
}

/// Blender's AgX view (with `look`) of scene-linear Rec.709 `c`: display-linear sRGB primaries (encode with the
/// sRGB curve), the same maths as the GPU's `kiln_agx_exact`.
///
/// ```
/// use jolteon_cpu::agx_exact::agx;
/// use jolteon_ir::Vec3;
/// // 18% grey -> sRGB 0.4613 in Blender 5.3.1 (OCIO), i.e. display-linear ~0.180.
/// let g = agx(Vec3::splat(0.18), None);
/// assert!((g.x - 0.18).abs() < 0.003 && (g.x - g.z).abs() < 1e-3, "{g:?}");
/// // Punchy darkens the mid grey.
/// assert!(agx(Vec3::splat(0.18), Some(0)).x < g.x - 0.01);
/// ```
pub fn agx(c: Vec3, look: Option<u8>) -> Vec3 {
    let m = &TO_E_GAMUT;
    let c = c.max(Vec3::ZERO);
    let e = [
        m[0] * c.x + m[1] * c.y + m[2] * c.z,
        m[3] * c.x + m[4] * c.y + m[5] * c.z,
        m[6] * c.x + m[7] * c.y + m[8] * c.z,
    ];
    let n1 = (SIZE - 1) as f32;
    let p = e.map(|v| ((v.max(1e-10).log2() + 12.47393) / 24.999_998_8).clamp(0.0, 1.0) * n1);
    let i0 = p.map(|v| (v as usize).min(SIZE - 2));
    let f = [p[0] - i0[0] as f32, p[1] - i0[1] as f32, p[2] - i0[2] as f32];
    let t = cube(look);
    let at = |dr: usize, dg: usize, db: usize| -> [f32; 3] {
        let i = (((i0[2] + db) * SIZE + i0[1] + dg) * SIZE + i0[0] + dr) * 3;
        [t[i], t[i + 1], t[i + 2]]
    };
    // OCIO's tetrahedral interpolation (same branches as `kiln_agx_exact` in shaders.metal).
    let (fx, fy, fz) = (f[0], f[1], f[2]);
    let (c000, c111) = (at(0, 0, 0), at(1, 1, 1));
    let w = |a: [f32; 3], wa: f32, b: [f32; 3], wb: f32, cc: [f32; 3], wc: f32, d: [f32; 3], wd: f32| {
        [0, 1, 2].map(|k| wa * a[k] + wb * b[k] + wc * cc[k] + wd * d[k])
    };
    let o = if fx > fy {
        if fy > fz {
            w(c000, 1.0 - fx, at(1, 0, 0), fx - fy, at(1, 1, 0), fy - fz, c111, fz)
        } else if fx > fz {
            w(c000, 1.0 - fx, at(1, 0, 0), fx - fz, at(1, 0, 1), fz - fy, c111, fy)
        } else {
            w(c000, 1.0 - fz, at(0, 0, 1), fz - fx, at(1, 0, 1), fx - fy, c111, fy)
        }
    } else if fz > fy {
        w(c000, 1.0 - fz, at(0, 0, 1), fz - fy, at(0, 1, 1), fy - fx, c111, fx)
    } else if fz > fx {
        w(c000, 1.0 - fy, at(0, 1, 0), fy - fz, at(0, 1, 1), fz - fx, c111, fx)
    } else {
        w(c000, 1.0 - fy, at(0, 1, 0), fy - fx, at(1, 1, 0), fx - fz, c111, fz)
    };
    Vec3::new(o[0].max(0.0).powf(2.4), o[1].max(0.0).powf(2.4), o[2].max(0.0).powf(2.4))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_look_cube_decodes_and_spans_black_to_white() {
        for i in 0..LOOKS.len() as u8 {
            let c = cube_u16(Some(i)).unwrap();
            assert_eq!(c.len(), SIZE * SIZE * SIZE * 6);
            let lo = agx(Vec3::ZERO, Some(i));
            let hi = agx(Vec3::splat(1e4), Some(i));
            assert!(lo.max_elem() < 0.01 && hi.min_elem() > 0.9, "{} {lo:?} {hi:?}", LOOKS[i as usize]);
        }
    }

    #[test]
    fn greyscale_is_grey() {
        let g = agx(Vec3::new(0.8, 0.1, 0.05), Some(1));
        assert!((g.x - g.y).abs() < 2e-3 && (g.y - g.z).abs() < 2e-3, "{g:?}");
    }
}

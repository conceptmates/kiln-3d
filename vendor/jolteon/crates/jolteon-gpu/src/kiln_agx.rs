//! kiln patch k09: Blender's AgX view transform (display sRGB) as data for the GPU tonemap, so fast frames use the
//! exact AgX instead of an analytic fit. The matrix is scene-linear Rec.709 -> Linear FilmLight E-Gamut from
//! Blender 5.3.1's OCIO config; the table is that config's `luts/AgX_Base_sRGB.cube` (57^3, AgX by Troy Sobotka,
//! Blender version by Eary Chow; Blender data, GPL-2.0-or-later) quantised to u16. A numpy model of the GPU path
//! matched OCIO's own processor within 0.005/255.

/// Where the AgX data starts in the tonemap table: right after the 1602-entry Filmic LUT. `shaders.metal`
/// (`kiln_agx_exact`) hard-codes this offset.
pub const KILN_AGX_OFFSET: usize = 1602;
/// Edge length of the AgX cube.
pub const KILN_AGX_SIZE: usize = 57;

// kiln patch k47: the matrix and cube live in `jolteon_cpu::agx_exact` (the CPU resolve uses them too).
use jolteon_cpu::agx_exact::TO_E_GAMUT;

/// The GPU tonemap table: the Filmic LUT widened to u32, then the AgX matrix (9 f32, row-major) and the AgX cube
/// (57^3 RGB, red fastest) as f32 bits.
///
/// ```
/// let t = jolteon_gpu::kiln_agx::tonemap_table(&[0u16; jolteon_gpu::kiln_agx::KILN_AGX_OFFSET]);
/// assert_eq!(t.len(), 1602 + 9 + 57 * 57 * 57 * 3 + 1);
/// assert_eq!(t.last(), Some(&0)); // no colour table (kiln patch s02)
/// ```
pub fn tonemap_table(filmic: &[u16]) -> Vec<u32> {
    tonemap_table_look(filmic, None).expect("base AgX cube")
}

/// kiln patch k47: [`tonemap_table`] with the cube of a Blender AgX look (`jolteon_cpu::agx_exact::LOOKS` index)
/// in place of the base cube, so the GPU's `kiln_agx_exact` applies the look with no shader change.
///
/// ```
/// let f = [0u16; jolteon_gpu::kiln_agx::KILN_AGX_OFFSET];
/// let base = jolteon_gpu::kiln_agx::tonemap_table(&f);
/// let punchy = jolteon_gpu::kiln_agx::tonemap_table_look(&f, Some(0)).unwrap();
/// assert_eq!(base.len(), punchy.len());
/// assert_ne!(base, punchy);
/// ```
pub fn tonemap_table_look(filmic: &[u16], look: Option<u8>) -> Result<Vec<u32>, String> {
    assert_eq!(filmic.len(), KILN_AGX_OFFSET, "the AgX offset is baked into shaders.metal");
    let cube = jolteon_cpu::agx_exact::cube_u16(look)?;
    let mut t = Vec::with_capacity(KILN_AGX_OFFSET + 9 + cube.len() / 2);
    t.extend(filmic.iter().map(|&v| u32::from(v)));
    t.extend(TO_E_GAMUT.iter().map(|v| v.to_bits()));
    t.extend(cube.chunks_exact(2).map(|b| (f32::from(u16::from_le_bytes([b[0], b[1]])) / 65535.0).to_bits()));
    t.push(0); // kiln patch s02: no colour table
    Ok(t)
}

/// kiln patch s02: [`tonemap_table_look`] with a colour table behind it, which `kiln_lut` in `shaders.metal` puts on the
/// display colours.
///
/// ```
/// let lut = jolteon_ir::KilnLut { size: 2, rgb: vec![[0.5; 3]; 8] };
/// let t = jolteon_gpu::kiln_agx::tonemap_table_lut(&[0u16; jolteon_gpu::kiln_agx::KILN_AGX_OFFSET], None, &lut).unwrap();
/// assert_eq!((t[557_190], f32::from_bits(t[557_191]), t.len()), (2, 0.5, 557_191 + 24));
/// ```
pub fn tonemap_table_lut(filmic: &[u16], look: Option<u8>, lut: &jolteon_ir::KilnLut) -> Result<Vec<u32>, String> {
    let mut t = tonemap_table_look(filmic, look)?;
    t.pop();
    t.push(lut.size as u32);
    t.extend(lut.rgb.iter().flatten().map(|v| v.to_bits()));
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolteon_cpu::agx_exact::CUBE_U16;

    #[test]
    fn cube_is_complete_and_spans_black_to_white() {
        assert_eq!(CUBE_U16.len(), KILN_AGX_SIZE.pow(3) * 3 * 2);
        let t = tonemap_table(&[0u16; KILN_AGX_OFFSET]);
        let f = |i: usize| f32::from_bits(t[KILN_AGX_OFFSET + 9 + i]);
        assert!(f(0) < 1e-4 && f(1) < 1e-4 && f(2) < 1e-4);
        let last = KILN_AGX_SIZE.pow(3) * 3 - 3;
        assert!((f(last) - 1.0).abs() < 1e-6 && (f(last + 2) - 1.0).abs() < 1e-6);
        // matrix rows sum to ~1 (white stays white in E-Gamut)
        for r in 0..3 {
            let s: f32 = (0..3).map(|c| f32::from_bits(t[KILN_AGX_OFFSET + r * 3 + c])).sum();
            assert!((s - 1.0).abs() < 1e-3, "row {r} sums to {s}");
        }
    }
}

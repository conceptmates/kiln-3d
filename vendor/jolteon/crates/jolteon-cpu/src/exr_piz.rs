//! OpenEXR PIZ scanline decoder (kiln patch k64).
//!
//! A decode-only Rust port of `internal_exr_undo_piz`, `reverseLutFromBitmap`, `applyLut`,
//! `wdec14`, `wdec14_4`, `wdec16` and `wav_2D_decode` from OpenEXR 3.4's
//! `src/lib/OpenEXRCore/internal_piz.c`; the Huffman stage is [`crate::exr_dwa::huf_decompress`]
//! (`internal_huf.c`, k45). PIZ is OpenEXR's default lossless codec for many HDRI libraries
//! (Poly Haven's `studio_small_03_4k.exr`, for one), so without it a scene naming such an HDRI
//! lost all world light in the native modes.
//!
//! Licence of the ported code (BSD-3-Clause):
//!
//! > Copyright (c) Contributors to the OpenEXR Project.
//! > All rights reserved. Redistribution and use in source and binary forms, with or without
//! > modification, are permitted provided that the following conditions are met:
//! > 1. Redistributions of source code must retain the above copyright notice, this list of
//! >    conditions and the following disclaimer.
//! > 2. Redistributions in binary form must reproduce the above copyright notice, this list of
//! >    conditions and the following disclaimer in the documentation and/or other materials
//! >    provided with the distribution.
//! > 3. Neither the name of the copyright holder nor the names of its contributors may be used
//! >    to endorse or promote products derived from this software without specific prior
//! >    written permission.
//! > THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS
//! > OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF
//! > MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE
//! > COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
//! > EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
//! > SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION)
//! > HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR
//! > TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
//! > SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

use crate::exr_dwa::huf_decompress;

/// Scanlines per PIZ chunk.
pub const PIZ_LINES: usize = 32;
const USHORT_RANGE: usize = 1 << 16;
const BITMAP_SIZE: usize = USHORT_RANGE >> 3;
const A_OFFSET: i32 = 1 << 15;
const MOD_MASK: i32 = (1 << 16) - 1;

/// `reverseLutFromBitmap`: dense index -> original 16-bit value; returns the largest index.
fn reverse_lut_from_bitmap(bitmap: &[u8], lut: &mut [u16]) -> u16 {
    let mut k = 0usize;
    for i in 0..USHORT_RANGE {
        if i == 0 || bitmap[i >> 3] & (1 << (i & 7)) != 0 {
            lut[k] = i as u16;
            k += 1;
        }
    }
    let n = k - 1;
    lut[k..].fill(0);
    n as u16
}

/// `wdec14`: 14-bit wavelet basis, no modulo arithmetic.
#[inline]
fn wdec14(l: u16, h: u16) -> (u16, u16) {
    let li = l as i16 as i32;
    let hi = h as i16 as i32;
    let ai = li + (hi & 1) + (hi >> 1);
    (ai as i16 as u16, (ai - hi) as i16 as u16)
}

/// `wdec14_4`: the 2D 14-bit step on one 2x2 block (`px`, `p01`, `p10`, `p11`).
#[inline]
fn wdec14_4(buf: &mut [u16], px: usize, p01: usize, p10: usize, p11: usize) {
    let a = buf[px] as i16 as i32;
    let b = buf[p10] as i16 as i32;
    let c = buf[p01] as i16 as i32;
    let d = buf[p11] as i16 as i32;
    let i00 = a + (b & 1) + (b >> 1);
    let i10 = i00 - b;
    let i01 = c + (d & 1) + (d >> 1);
    let i11 = i01 - d;
    let ai = i00 + (i01 & 1) + (i01 >> 1);
    let bi = ai - i01;
    let ci = i10 + (i11 & 1) + (i11 >> 1);
    let di = ci - i11;
    buf[px] = ai as u16;
    buf[p01] = bi as u16;
    buf[p10] = ci as u16;
    buf[p11] = di as u16;
}

/// `wdec16`: 16-bit wavelet basis with modulo arithmetic.
#[inline]
fn wdec16(l: u16, h: u16) -> (u16, u16) {
    let m = l as i32;
    let d = h as i32;
    let bb = (m - (d >> 1)) & MOD_MASK;
    let aa = (d + bb - A_OFFSET) & MOD_MASK;
    (aa as u16, bb as u16)
}

/// `wav_2D_decode`, in place on `buf[start..]` with x stride `ox` and y stride `oy` (in u16s).
fn wav_2d_decode(buf: &mut [u16], start: usize, nx: usize, ox: usize, ny: usize, oy: usize, mx: u16) {
    let w14 = mx < (1 << 14);
    let dec = |l: u16, h: u16| if w14 { wdec14(l, h) } else { wdec16(l, h) };
    let n = nx.min(ny);
    let mut p = 1usize;
    while p <= n {
        p <<= 1;
    }
    p >>= 1;
    let mut p2 = p;
    p >>= 1;
    while p >= 1 {
        let ey = start + oy * (ny - p2);
        let (oy1, oy2, ox1, ox2) = (oy * p, oy * p2, ox * p, ox * p2);
        let mut py = start;
        while py <= ey {
            let mut px = py;
            let ex = py + ox * (nx - p2);
            while px <= ex {
                let p01 = px + ox1;
                let p10 = px + oy1;
                let p11 = p10 + ox1;
                if w14 {
                    wdec14_4(buf, px, p01, p10, p11);
                } else {
                    let (i00, i10) = wdec16(buf[px], buf[p10]);
                    let (i01, i11) = wdec16(buf[p01], buf[p11]);
                    (buf[px], buf[p01]) = wdec16(i00, i01);
                    (buf[p10], buf[p11]) = wdec16(i10, i11);
                }
                px += ox2;
            }
            // odd column
            if nx & p != 0 {
                let p10 = px + oy1;
                (buf[px], buf[p10]) = dec(buf[px], buf[p10]);
            }
            py += oy2;
        }
        // odd line
        if ny & p != 0 {
            let mut px = py;
            let ex = py + ox * (nx - p2);
            while px <= ex {
                let p01 = px + ox1;
                (buf[px], buf[p01]) = dec(buf[px], buf[p01]);
                px += ox2;
            }
        }
        p2 = p;
        p >>= 1;
    }
}

/// Decompress one PIZ chunk of `n_rows` scanlines (`internal_exr_undo_piz`) into the plain EXR
/// scanline layout: per line, every channel's `width` samples in header order, little-endian.
/// `pixel_types` are the chlist types in header order (0 = UINT, 1 = HALF, 2 = FLOAT); every
/// channel is sampled 1 x 1.
pub fn piz_decompress(src: &[u8], pixel_types: &[i32], width: usize, n_rows: usize) -> Result<Vec<u8>, String> {
    let words: Vec<usize> = pixel_types.iter().map(|&t| if t == 1 { 1 } else { 2 }).collect();
    let n16: usize = words.iter().map(|w| w * width * n_rows).sum();
    if src.len() < 4 {
        return Err("exr piz: chunk truncated".into());
    }
    let min_nz = u16::from_le_bytes([src[0], src[1]]) as usize;
    let max_nz = u16::from_le_bytes([src[2], src[3]]) as usize;
    if max_nz >= BITMAP_SIZE {
        return Err("exr piz: bad bitmap range".into());
    }
    let mut bitmap = vec![0u8; BITMAP_SIZE];
    let mut pos = 4usize;
    if min_nz <= max_nz {
        let n = max_nz - min_nz + 1;
        if pos + n > src.len() {
            return Err("exr piz: bitmap truncated".into());
        }
        bitmap[min_nz..=max_nz].copy_from_slice(&src[pos..pos + n]);
        pos += n;
    }
    let mut lut = vec![0u16; USHORT_RANGE];
    let max_value = reverse_lut_from_bitmap(&bitmap, &mut lut);
    if pos + 4 > src.len() {
        return Err("exr piz: huffman length truncated".into());
    }
    let huf_bytes = u32::from_le_bytes(src[pos..pos + 4].try_into().unwrap()) as usize;
    pos += 4;
    if pos + huf_bytes > src.len() {
        return Err("exr piz: huffman data truncated".into());
    }
    let mut buf = huf_decompress(&src[pos..pos + huf_bytes], n16)?;
    let mut start = 0usize;
    for &w in &words {
        for j in 0..w {
            wav_2d_decode(&mut buf, start + j, width, w, n_rows, w * width, max_value);
        }
        start += width * n_rows * w;
    }
    for v in buf.iter_mut() {
        *v = lut[*v as usize];
    }
    let mut out = Vec::with_capacity(n16 * 2);
    for y in 0..n_rows {
        let mut c0 = 0usize;
        for &w in &words {
            let line = &buf[c0 + y * width * w..c0 + (y + 1) * width * w];
            for v in line {
                out.extend_from_slice(&v.to_le_bytes());
            }
            c0 += width * n_rows * w;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `wenc14` / `wenc16` from `internal_piz.c`, test-only, to round-trip the decoder.
    fn wenc14(a: u16, b: u16) -> (u16, u16) {
        let (ai, bi) = (a as i16 as i32, b as i16 as i32);
        let ms = (ai + bi) >> 1;
        let ds = ai - bi;
        (ms as i16 as u16, ds as i16 as u16)
    }
    fn wenc16(a: u16, b: u16) -> (u16, u16) {
        let ao = (a as i32 + A_OFFSET) & MOD_MASK;
        let mut m = (ao + b as i32) >> 1;
        let d = ao - b as i32;
        if d < 0 {
            m = (m + A_OFFSET) & MOD_MASK;
        }
        (m as u16, (d & MOD_MASK) as u16)
    }

    /// `wav_2D_encode` from `internal_piz.c`, test-only.
    fn wav_2d_encode(buf: &mut [u16], start: usize, nx: usize, ox: usize, ny: usize, oy: usize, mx: u16) {
        let w14 = mx < (1 << 14);
        let enc = |a: u16, b: u16| if w14 { wenc14(a, b) } else { wenc16(a, b) };
        let n = nx.min(ny);
        let (mut p, mut p2) = (1usize, 2usize);
        while p2 <= n {
            let ey = start + oy * (ny - p2);
            let (oy1, oy2, ox1, ox2) = (oy * p, oy * p2, ox * p, ox * p2);
            let mut py = start;
            while py <= ey {
                let mut px = py;
                let ex = py + ox * (nx - p2);
                while px <= ex {
                    let (p01, p10) = (px + ox1, px + oy1);
                    let p11 = p10 + ox1;
                    let (i00, i01) = enc(buf[px], buf[p01]);
                    let (i10, i11) = enc(buf[p10], buf[p11]);
                    (buf[px], buf[p10]) = enc(i00, i10);
                    (buf[p01], buf[p11]) = enc(i01, i11);
                    px += ox2;
                }
                if nx & p != 0 {
                    let p10 = px + oy1;
                    (buf[px], buf[p10]) = enc(buf[px], buf[p10]);
                }
                py += oy2;
            }
            if ny & p != 0 {
                let mut px = py;
                let ex = py + ox * (nx - p2);
                while px <= ex {
                    let p01 = px + ox1;
                    (buf[px], buf[p01]) = enc(buf[px], buf[p01]);
                    px += ox2;
                }
            }
            p = p2;
            p2 <<= 1;
        }
    }

    #[test]
    fn wavelet_2d_round_trips_odd_sizes_both_bases() {
        // (nx, ny, words per sample, max value): 14-bit and 16-bit bases, odd and 1-wide sizes,
        // interleaved FLOAT-style words (ox = 2).
        for &(nx, ny, w, mx) in &[(37usize, 45usize, 1usize, 16000u16), (64, 33, 2, 65535), (5, 3, 1, 3), (1, 9, 2, 40000), (16, 16, 1, 65535)] {
            let n = nx * ny * w;
            let orig: Vec<u16> = (0..n).map(|i| (((i as u32).wrapping_mul(2_654_435_761) >> 16) % (mx as u32 + 1)) as u16).collect();
            let mut buf = orig.clone();
            for j in 0..w {
                wav_2d_encode(&mut buf, j, nx, w, ny, w * nx, mx);
            }
            if nx.min(ny) > 1 {
                assert_ne!(buf, orig);
            }
            for j in 0..w {
                wav_2d_decode(&mut buf, j, nx, w, ny, w * nx, mx);
            }
            assert_eq!(buf, orig, "{nx}x{ny} w{w} mx{mx}");
        }
    }

    #[test]
    fn wavelet_bases_invert_their_encoders() {
        for (a, b) in [(0u16, 0u16), (1, 2), (16383, 0), (0, 16383), (9000, 12345), (7, 7)] {
            let (l, h) = wenc14(a, b);
            assert_eq!(wdec14(l, h), (a, b), "14-bit {a} {b}");
        }
        for (a, b) in [(0u16, 0u16), (65535, 0), (0, 65535), (40000, 1234), (65535, 65535), (32768, 32767)] {
            let (l, h) = wenc16(a, b);
            assert_eq!(wdec16(l, h), (a, b), "16-bit {a} {b}");
        }
    }

    #[test]
    fn lut_keeps_zero_and_the_set_values() {
        let mut bitmap = vec![0u8; BITMAP_SIZE];
        for v in [5usize, 300, 65535] {
            bitmap[v >> 3] |= 1 << (v & 7);
        }
        let mut lut = vec![0u16; USHORT_RANGE];
        assert_eq!(reverse_lut_from_bitmap(&bitmap, &mut lut), 3);
        assert_eq!(&lut[..4], &[0, 5, 300, 65535]);
    }
}

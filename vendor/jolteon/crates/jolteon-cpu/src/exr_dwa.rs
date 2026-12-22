//! OpenEXR DWAA / DWAB scanline decoder (kiln patch k45).
//!
//! A decode-only Rust port of OpenEXR's `internal_dwa_*.h`, `internal_dwa_table_init.c` and the
//! classic Huffman decoder in `internal_huf.c` (OpenEXR 3.4 core library). Blender's bundled world
//! HDRIs (`datafiles/studiolights/world/*.exr`) are DWAB, so without this the native modes lose
//! the world light on any scene that names one.
//!
//! Licence of the ported code (BSD-3-Clause):
//!
//! > Copyright (c) Contributors to the OpenEXR Project.
//! > Copyright (c) DreamWorks Animation LLC and Contributors of the OpenEXR Project.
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

use std::sync::OnceLock;

/// One EXR channel as the DWA decoder needs it.
#[derive(Clone, Debug)]
pub struct DwaChannel {
    pub name: String,
    /// 0 = UINT, 1 = HALF, 2 = FLOAT.
    pub pixel_type: i32,
    /// The chlist `pLinear` flag: single LOSSY_DCT channels skip the toLinear curve.
    pub p_linear: bool,
}

const UNKNOWN: u8 = 0;
const LOSSY_DCT: u8 = 1;
const RLE: u8 = 2;

#[derive(Clone)]
struct Rule {
    suffix: String,
    scheme: u8,
    ty: i32,
    csc: i32,
    nocase: bool,
}

fn legacy_rules() -> Vec<Rule> {
    let mut v = vec![];
    for (s, sch, csc) in [
        ("r", LOSSY_DCT, 0), ("red", LOSSY_DCT, 0), ("g", LOSSY_DCT, 1), ("grn", LOSSY_DCT, 1),
        ("green", LOSSY_DCT, 1), ("b", LOSSY_DCT, 2), ("blu", LOSSY_DCT, 2), ("blue", LOSSY_DCT, 2),
        ("y", LOSSY_DCT, -1), ("by", LOSSY_DCT, -1), ("ry", LOSSY_DCT, -1),
    ] {
        for ty in [1, 2] {
            v.push(Rule { suffix: s.into(), scheme: sch, ty, csc, nocase: true });
        }
    }
    for ty in [0, 1, 2] {
        v.push(Rule { suffix: "a".into(), scheme: RLE, ty, csc: -1, nocase: true });
    }
    v
}

fn rule_match(r: &Rule, suffix: &str, ty: i32) -> bool {
    r.ty == ty && if r.nocase { r.suffix.eq_ignore_ascii_case(suffix) } else { r.suffix == suffix }
}

fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

/// Imath / OpenEXR `float_to_half` (round to nearest even, overflow to infinity).
pub fn f32_to_f16(f: f32) -> u16 {
    let bits = f.to_bits();
    let mut ui = bits & !0x8000_0000;
    let mut ret = ((bits >> 16) & 0x8000) as u16;
    if ui >= 0x3880_0000 {
        if ui >= 0x7f80_0000 {
            ret |= 0x7c00;
            if ui == 0x7f80_0000 {
                return ret;
            }
            let m = ((ui & 0x7f_ffff) >> 13) as u16;
            return ret | m | (m == 0) as u16;
        }
        if ui > 0x477f_efff {
            return ret | 0x7c00;
        }
        ui -= 0x3800_0000;
        ui = (ui + 0x0000_0fff + ((ui >> 13) & 1)) >> 13;
        return ret | ui as u16;
    }
    if ui < 0x3300_0001 {
        return ret;
    }
    let e = ui >> 23;
    let shift = 0x7e - e;
    let m = 0x80_0000 | (ui & 0x7f_ffff);
    let r = m << (32 - shift);
    ret |= (m >> shift) as u16;
    if r > 0x8000_0000 || (r == 0x8000_0000 && (ret & 1) != 0) {
        ret += 1;
    }
    ret
}

/// Half to float with inf / NaN kept (the DCT path needs the raw value).
fn h2f(h: u16) -> f32 {
    let sign = ((h >> 15) as u32) << 31;
    let exp = ((h >> 10) & 0x1f) as u32;
    let mant = (h & 0x3ff) as u32;
    if exp == 0 {
        if mant == 0 {
            return f32::from_bits(sign);
        }
        let mut m = mant;
        let mut e = -14i32;
        while m & 0x400 == 0 {
            m <<= 1;
            e -= 1;
        }
        return f32::from_bits(sign | (((e + 127) as u32) << 23) | ((m & 0x3ff) << 13));
    }
    if exp == 31 {
        return f32::from_bits(sign | 0x7f80_0000 | (mant << 13));
    }
    f32::from_bits(sign | ((exp + 112) << 23) | (mant << 13))
}

/// `dwa_convertToLinear` for every half value.
fn to_linear_table() -> &'static [u16] {
    static T: OnceLock<Vec<u16>> = OnceLock::new();
    T.get_or_init(|| {
        (0..=u16::MAX)
            .map(|x| {
                if x == 0 || (x & 0x7c00) == 0x7c00 {
                    return 0;
                }
                let f = h2f(x);
                let sign = if f < 0.0 { -1.0f32 } else { 1.0 };
                let f = f.abs();
                let z = if f <= 1.0 { f.powf(2.2) } else { 9.025_013_3_f32.powf(f - 1.0) };
                f32_to_f16(sign * z)
            })
            .collect()
    })
}

/// MSB-first bit reader (OpenEXR `getBits` / `getChar`).
struct Bits<'a> {
    b: &'a [u8],
    p: usize,
    c: u64,
    lc: u32,
}

impl<'a> Bits<'a> {
    fn get(&mut self, n: u32) -> Result<u64, String> {
        while self.lc < n {
            let byte = *self.b.get(self.p).ok_or("exr dwa: huffman stream truncated")?;
            self.c = (self.c << 8) | byte as u64;
            self.p += 1;
            self.lc += 8;
        }
        self.lc -= n;
        Ok((self.c >> self.lc) & ((1u64 << n) - 1))
    }
}

/// MSB-first bit reader that peeks up to 56 bits, reading zeros past the end (the caller checks
/// the stream's bit count).
struct Peek<'a> {
    b: &'a [u8],
    p: usize,
    c: u64,
    lc: u32,
}

impl Peek<'_> {
    #[inline]
    fn peek(&mut self, n: u32) -> u64 {
        while self.lc < n {
            let byte = self.b.get(self.p).copied().unwrap_or(0);
            self.c = (self.c << 8) | byte as u64;
            self.p += 1;
            self.lc += 8;
        }
        (self.c >> (self.lc - n)) & ((1u64 << n) - 1)
    }
    #[inline]
    fn skip(&mut self, n: u32) {
        self.lc -= n;
    }
}

/// Lookup bits of the table-driven Huffman decode (OpenEXR's `HUF_DECBITS`).
const HUF_DECBITS: u32 = 14;
const HUF_ENCSIZE: usize = (1 << 16) + 1;
const SHORT_ZEROCODE_RUN: u64 = 59;
const LONG_ZEROCODE_RUN: u64 = 63;
const SHORTEST_LONG_RUN: u64 = 2 + LONG_ZEROCODE_RUN - SHORT_ZEROCODE_RUN;

/// OpenEXR static Huffman (`internal_huf_decompress`) into `n_raw` u16 values.
pub fn huf_decompress(src: &[u8], n_raw: usize) -> Result<Vec<u16>, String> {
    if src.len() < 20 {
        return if n_raw == 0 { Ok(vec![]) } else { Err("exr dwa: huffman header truncated".into()) };
    }
    let im = u32le(src, 0) as usize;
    let i_max = u32le(src, 4) as usize;
    let n_bits = u32le(src, 12) as u64;
    if im >= HUF_ENCSIZE || i_max >= HUF_ENCSIZE || im > i_max {
        return Err("exr dwa: bad huffman symbol range".into());
    }
    // Code lengths (hufUnpackEncTable).
    let mut len = vec![0u8; HUF_ENCSIZE];
    let mut br = Bits { b: &src[20..], p: 0, c: 0, lc: 0 };
    let mut i = im;
    while i <= i_max {
        let l = br.get(6)?;
        if l == LONG_ZEROCODE_RUN {
            let run = (br.get(8)? + SHORTEST_LONG_RUN) as usize;
            if i + run > i_max + 1 {
                return Err("exr dwa: huffman zero run overflows".into());
            }
            i += run;
        } else if l >= SHORT_ZEROCODE_RUN {
            let run = (l - SHORT_ZEROCODE_RUN + 2) as usize;
            if i + run > i_max + 1 {
                return Err("exr dwa: huffman zero run overflows".into());
            }
            i += run;
        } else {
            len[i] = l as u8;
            i += 1;
        }
    }
    let data = &src[20 + br.p..];
    if n_bits > 8 * data.len() as u64 {
        return Err("exr dwa: huffman data truncated".into());
    }
    // Canonical codes (hufCanonicalCodeTable): longer codes take the lower values.
    let mut count = [0u64; 59];
    for &l in &len {
        count[l as usize] += 1;
    }
    let mut first = [0u64; 59];
    let mut c = 0u64;
    for l in (1..=58).rev() {
        let nc = (c + count[l]) >> 1;
        first[l] = c;
        c = nc;
    }
    // Symbols of each length in symbol order: code first[l] + k is syms[l][k].
    let mut syms: Vec<Vec<u32>> = vec![vec![]; 59];
    for (s, &l) in len.iter().enumerate() {
        if l > 0 {
            syms[l as usize].push(s as u32);
        }
    }
    // Codes up to HUF_DECBITS long decode with one table lookup (kiln patch k64: PIZ sends every
    // sample through here); longer ones go on bit by bit: a prefix code matches at length l iff
    // the value is in that length's range.
    let mut table = vec![0u32; 1 << HUF_DECBITS];
    for (l, ls) in syms.iter().enumerate().take(HUF_DECBITS as usize + 1).skip(1) {
        for (k, &s) in ls.iter().enumerate() {
            let code = first[l] + k as u64;
            if code >> l != 0 {
                return Err("exr dwa: bad huffman code table".into());
            }
            let base = (code << (HUF_DECBITS as usize - l)) as usize;
            table[base..base + (1 << (HUF_DECBITS as usize - l))].fill(s | ((l as u32) << 17));
        }
    }
    let mut out: Vec<u16> = Vec::with_capacity(n_raw);
    let mut br = Peek { b: data, p: 0, c: 0, lc: 0 };
    let mut used = 0u64;
    while used < n_bits {
        let e = table[br.peek(HUF_DECBITS) as usize];
        let sym = if e != 0 {
            let l = (e >> 17) as u64;
            if used + l > n_bits {
                return Err("exr dwa: bad huffman code".into());
            }
            br.skip(l as u32);
            used += l;
            e & 0x1_ffff
        } else {
            let mut v = br.peek(HUF_DECBITS);
            br.skip(HUF_DECBITS);
            used += HUF_DECBITS as u64;
            let mut l = HUF_DECBITS as usize;
            loop {
                if used >= n_bits || l >= 58 {
                    return Err("exr dwa: bad huffman code".into());
                }
                v = (v << 1) | br.peek(1);
                br.skip(1);
                used += 1;
                l += 1;
                let n = syms[l].len() as u64;
                if n > 0 && v >= first[l] && v - first[l] < n {
                    break syms[l][(v - first[l]) as usize];
                }
            }
        };
        if sym as usize == i_max {
            if used + 8 > n_bits {
                return Err("exr dwa: huffman run truncated".into());
            }
            let cs = br.peek(8) as usize;
            br.skip(8);
            used += 8;
            let last = *out.last().ok_or("exr dwa: huffman run with no value")?;
            if out.len() + cs > n_raw {
                return Err("exr dwa: huffman run overflows".into());
            }
            out.resize(out.len() + cs, last);
        } else {
            if out.len() >= n_raw {
                return Err("exr dwa: huffman output overflows".into());
            }
            out.push(sym as u16);
        }
    }
    if out.len() != n_raw {
        return Err(format!("exr dwa: huffman produced {} of {n_raw} values", out.len()));
    }
    Ok(out)
}

/// Normal-layout index -> zig-zag index (JPEG order, as in `fromHalfZigZag_scalar`).
const UNZIG: [usize; 64] = [
    0, 1, 5, 6, 14, 15, 27, 28, 2, 4, 7, 13, 16, 26, 29, 42, 3, 8, 12, 17, 25, 30, 41, 43, 9, 11,
    18, 24, 31, 40, 44, 53, 10, 19, 23, 32, 39, 45, 52, 54, 20, 22, 33, 38, 46, 51, 55, 60, 21, 34,
    37, 47, 50, 56, 59, 61, 35, 36, 48, 49, 57, 58, 62, 63,
];

/// `dctInverse8x8_scalar` (row pass then column pass, OpenEXR's constants).
fn idct8x8(d: &mut [f32; 64]) {
    let pi = 3.14159f32;
    let a = 0.5 * (pi / 4.0).cos();
    let b = 0.5 * (pi / 16.0).cos();
    let c = 0.5 * (pi / 8.0).cos();
    let dd = 0.5 * (3.0 * pi / 16.0).cos();
    let e = 0.5 * (5.0 * pi / 16.0).cos();
    let f = 0.5 * (3.0 * pi / 8.0).cos();
    let g = 0.5 * (7.0 * pi / 16.0).cos();
    let pass = |x: [f32; 8]| -> [f32; 8] {
        let al = [c * x[2], f * x[2], c * x[6], f * x[6]];
        let be = [
            b * x[1] + dd * x[3] + e * x[5] + g * x[7],
            dd * x[1] - g * x[3] - b * x[5] - e * x[7],
            e * x[1] - b * x[3] + g * x[5] + dd * x[7],
            g * x[1] - e * x[3] + dd * x[5] - b * x[7],
        ];
        let th = [a * (x[0] + x[4]), al[0] + al[3], al[1] - al[2], a * (x[0] - x[4])];
        let ga = [th[0] + th[1], th[3] + th[2], th[3] - th[2], th[0] - th[1]];
        [
            ga[0] + be[0], ga[1] + be[1], ga[2] + be[2], ga[3] + be[3],
            ga[3] - be[3], ga[2] - be[2], ga[1] - be[1], ga[0] - be[0],
        ]
    };
    for r in 0..8 {
        let x: [f32; 8] = d[r * 8..r * 8 + 8].try_into().unwrap();
        d[r * 8..r * 8 + 8].copy_from_slice(&pass(x));
    }
    for col in 0..8 {
        let x: [f32; 8] = std::array::from_fn(|k| d[k * 8 + col]);
        let y = pass(x);
        for k in 0..8 {
            d[k * 8 + col] = y[k];
        }
    }
}

/// Where one channel's decoded rows go in the scanline block.
struct ChanOut {
    /// Byte offset of this channel inside one scanline.
    off: usize,
    pixel_type: i32,
}

/// `LossyDctDecoder_execute` for 1 or 3 (CSC) channels. Returns (ac used, dc used).
#[allow(clippy::too_many_arguments)]
fn lossy_dct(
    outs: &[&ChanOut],
    ac: &[u16],
    dc: &[u16],
    to_linear: bool,
    width: usize,
    height: usize,
    scanline: usize,
    out: &mut [u8],
) -> Result<(usize, usize), String> {
    let n = outs.len();
    let nbx = width.div_ceil(8);
    let nby = height.div_ceil(8);
    if dc.len() < n * nbx * nby {
        return Err("exr dwa: DC data short".into());
    }
    let lut = to_linear_table();
    let mut ac_pos = 0usize;
    let mut blocks = vec![[0f32; 64]; n];
    for by in 0..nby {
        let max_y = if by == nby - 1 { height - (nby - 1) * 8 } else { 8 };
        for bx in 0..nbx {
            let max_x = if bx == nbx - 1 { width - (nbx - 1) * 8 } else { 8 };
            for (k, blk) in blocks.iter_mut().enumerate() {
                let mut zig = [0u16; 64];
                zig[0] = dc[k * nbx * nby + by * nbx + bx];
                // LossyDctDecoder_unRleAc
                let mut comp = 1usize;
                let mut lnz = 0usize;
                while comp < 64 {
                    let v = *ac.get(ac_pos).ok_or("exr dwa: AC data short")?;
                    ac_pos += 1;
                    if v & 0xff00 == 0xff00 {
                        let run = (v & 0xff) as usize;
                        comp += if run == 0 { 64 } else { run };
                    } else {
                        zig[comp] = v;
                        lnz = comp;
                        comp += 1;
                    }
                }
                if lnz == 0 {
                    blk.fill(h2f(zig[0]) * 3.535536e-01 * 3.535536e-01);
                } else {
                    for (i, x) in blk.iter_mut().enumerate() {
                        *x = h2f(zig[UNZIG[i]]);
                    }
                    idct8x8(blk);
                }
            }
            if n == 3 {
                // csc709Inverse: Y'CbCr -> R'G'B'
                for i in 0..64 {
                    let (y, cb, cr) = (blocks[0][i], blocks[1][i], blocks[2][i]);
                    blocks[0][i] = y + 1.5747 * cr;
                    blocks[1][i] = y - 0.1873 * cb - 0.4682 * cr;
                    blocks[2][i] = y + 1.8556 * cb;
                }
            }
            for (k, blk) in blocks.iter().enumerate() {
                let co = outs[k];
                for yy in 0..max_y {
                    let row = (by * 8 + yy) * scanline + co.off;
                    for xx in 0..max_x {
                        let mut h = f32_to_f16(blk[yy * 8 + xx]);
                        if to_linear {
                            h = lut[h as usize];
                        }
                        let x = bx * 8 + xx;
                        if co.pixel_type == 2 {
                            let o = row + x * 4;
                            out[o..o + 4].copy_from_slice(&h2f(h).to_le_bytes());
                        } else {
                            let o = row + x * 2;
                            out[o..o + 2].copy_from_slice(&h.to_le_bytes());
                        }
                    }
                }
            }
        }
    }
    Ok((ac_pos, n * nbx * nby))
}

/// Decompress one DWAA / DWAB chunk of `n_rows` scanlines into the plain EXR scanline layout
/// (per row, each channel's `width` samples in channel order, little-endian).
pub fn dwa_decompress(src: &[u8], chans: &[DwaChannel], width: usize, n_rows: usize) -> Result<Vec<u8>, String> {
    const NSIZES: usize = 11;
    let bps = |t: i32| if t == 1 { 2usize } else { 4 };
    let scanline: usize = chans.iter().map(|c| width * bps(c.pixel_type)).sum();
    let mut out = vec![0u8; scanline * n_rows];
    if src.len() < NSIZES * 8 {
        return Err("exr dwa: chunk header truncated".into());
    }
    let ctr: Vec<u64> = (0..NSIZES).map(|i| u64le(src, i * 8)).collect();
    let (version, unk_unc, unk_comp, ac_comp, dc_comp) = (ctr[0], ctr[1], ctr[2], ctr[3], ctr[4]);
    let (rle_comp, rle_unc, rle_raw, ac_count, dc_count, ac_mode) =
        (ctr[5], ctr[6], ctr[7], ctr[8] as usize, ctr[9] as usize, ctr[10]);
    if version > 2 {
        return Err(format!("exr dwa: unknown version {version}"));
    }
    let mut p = NSIZES * 8;
    let rules = if version < 2 {
        legacy_rules()
    } else {
        // DwaCompressor_readChannelRules
        if src.len() < p + 2 {
            return Err("exr dwa: rules truncated".into());
        }
        let size = u16::from_le_bytes([src[p], src[p + 1]]) as usize;
        if size < 2 || src.len() < p + size {
            return Err("exr dwa: bad rules size".into());
        }
        let rb = &src[p + 2..p + size];
        p += size;
        let mut rules = vec![];
        let mut q = 0usize;
        while q < rb.len() {
            let z = rb[q..].iter().position(|&b| b == 0).ok_or("exr dwa: bad rule name")?;
            let suffix = String::from_utf8_lossy(&rb[q..q + z]).into_owned();
            q += z + 1;
            if q + 2 > rb.len() {
                return Err("exr dwa: rule truncated".into());
            }
            let (value, ty) = (rb[q], rb[q + 1]);
            q += 2;
            rules.push(Rule {
                suffix,
                scheme: (value >> 2) & 3,
                ty: ty as i32,
                csc: (value >> 4) as i32 - 1,
                nocase: value & 1 != 0,
            });
        }
        rules
    };
    // DwaCompressor_classifyChannels
    let mut scheme = vec![UNKNOWN; chans.len()];
    let mut prefixes: Vec<(String, [i32; 3])> = vec![];
    for (ci, ch) in chans.iter().enumerate() {
        let (prefix, suffix) = match ch.name.rfind('.') {
            Some(d) => (&ch.name[..d + 1], &ch.name[d + 1..]),
            None => ("", ch.name.as_str()),
        };
        let pi = match prefixes.iter().position(|(n, _)| n == prefix) {
            Some(i) => i,
            None => {
                prefixes.push((prefix.to_string(), [-1; 3]));
                prefixes.len() - 1
            }
        };
        for r in &rules {
            if rule_match(r, suffix, ch.pixel_type) {
                scheme[ci] = r.scheme;
                if (0..3).contains(&r.csc) {
                    prefixes[pi].1[r.csc as usize] = ci as i32;
                }
            }
        }
    }
    let csc_sets: Vec<[usize; 3]> = prefixes
        .iter()
        .filter(|(_, ix)| ix.iter().all(|&i| i >= 0))
        .map(|(_, ix)| [ix[0] as usize, ix[1] as usize, ix[2] as usize])
        .collect();
    // Compressed sections: UNKNOWN (zlib), AC, DC (zlib + predictor), RLE (zlib + RLE).
    let total = unk_comp + ac_comp + dc_comp + rle_comp;
    if (src.len() as u64) < p as u64 + total {
        return Err("exr dwa: chunk sections truncated".into());
    }
    let sec = |p: usize, n: u64| &src[p..p + n as usize];
    let unk_src = sec(p, unk_comp);
    p += unk_comp as usize;
    let ac_src = sec(p, ac_comp);
    p += ac_comp as usize;
    let dc_src = sec(p, dc_comp);
    p += dc_comp as usize;
    let rle_src = sec(p, rle_comp);
    let unknown = if unk_comp > 0 {
        let v = crate::encode::zlib_decompress_with_capacity(unk_src, unk_unc as usize)?;
        if v.len() as u64 != unk_unc {
            return Err("exr dwa: UNKNOWN size mismatch".into());
        }
        v
    } else {
        vec![]
    };
    let ac: Vec<u16> = if ac_comp > 0 {
        match ac_mode {
            0 => huf_decompress(ac_src, ac_count)?,
            1 => {
                let v = crate::encode::zlib_decompress_with_capacity(ac_src, ac_count * 2)?;
                if v.len() != ac_count * 2 {
                    return Err("exr dwa: AC size mismatch".into());
                }
                v.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect()
            }
            m => return Err(format!("exr dwa: unknown AC compression {m}")),
        }
    } else {
        vec![]
    };
    let dc: Vec<u16> = if dc_comp > 0 {
        let mut v = crate::encode::zlib_decompress_with_capacity(dc_src, dc_count * 2)?;
        if v.len() != dc_count * 2 {
            return Err("exr dwa: DC size mismatch".into());
        }
        let v = crate::env::exr_unpredict_and_deinterleave(&mut v);
        v.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect()
    } else if dc_count != 0 {
        return Err("exr dwa: DC count without data".into());
    } else {
        vec![]
    };
    let rle = if rle_raw > 0 {
        let v = crate::encode::zlib_decompress_with_capacity(rle_src, rle_unc as usize)?;
        if v.len() as u64 != rle_unc {
            return Err("exr dwa: RLE size mismatch".into());
        }
        crate::env::exr_rle_decompress(&v, rle_raw as usize)?
    } else {
        vec![]
    };
    // Channel byte offsets in a scanline; planar UNKNOWN / RLE buffers in channel order.
    let mut outs = vec![];
    let mut o = 0usize;
    let (mut unk_at, mut rle_at) = (vec![0usize; chans.len()], vec![0usize; chans.len()]);
    let (mut unk_p, mut rle_p) = (0usize, 0usize);
    for (ci, ch) in chans.iter().enumerate() {
        outs.push(ChanOut { off: o, pixel_type: ch.pixel_type });
        o += width * bps(ch.pixel_type);
        let unc = width * n_rows * bps(ch.pixel_type);
        match scheme[ci] {
            UNKNOWN => {
                unk_at[ci] = unk_p;
                unk_p += unc;
            }
            RLE => {
                rle_at[ci] = rle_p;
                rle_p += unc;
            }
            _ => {}
        }
    }
    let (mut ac_p, mut dc_p) = (0usize, 0usize);
    let mut done = vec![false; chans.len()];
    for set in &csc_sets {
        if set.iter().any(|&c| scheme[c] != LOSSY_DCT) {
            return Err("exr dwa: CSC set is not LOSSY_DCT".into());
        }
        let o3 = [&outs[set[0]], &outs[set[1]], &outs[set[2]]];
        let (a, d) = lossy_dct(&o3, &ac[ac_p..], &dc[dc_p..], true, width, n_rows, scanline, &mut out)?;
        ac_p += a;
        dc_p += d;
        for &c in set {
            done[c] = true;
        }
    }
    for (ci, ch) in chans.iter().enumerate() {
        if done[ci] {
            continue;
        }
        let b = bps(ch.pixel_type);
        match scheme[ci] {
            LOSSY_DCT => {
                let (a, d) =
                    lossy_dct(&[&outs[ci]], &ac[ac_p..], &dc[dc_p..], !ch.p_linear, width, n_rows, scanline, &mut out)?;
                ac_p += a;
                dc_p += d;
            }
            RLE => {
                // un-RLE'd bytes are split into planes: byte k of every sample, then byte k+1.
                let plane = width * n_rows;
                if rle.len() < rle_at[ci] + plane * b {
                    return Err("exr dwa: RLE data short".into());
                }
                for y in 0..n_rows {
                    for x in 0..width {
                        for k in 0..b {
                            out[y * scanline + outs[ci].off + x * b + k] = rle[rle_at[ci] + k * plane + y * width + x];
                        }
                    }
                }
            }
            _ => {
                let row = width * b;
                if unknown.len() < unk_at[ci] + row * n_rows {
                    return Err("exr dwa: UNKNOWN data short".into());
                }
                for y in 0..n_rows {
                    let s = unk_at[ci] + y * row;
                    let d = y * scanline + outs[ci].off;
                    out[d..d + row].copy_from_slice(&unknown[s..s + row]);
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_round_trip_and_rounding() {
        for v in [0.0f32, 1.0, -2.5, 0.1, 65504.0, 6.1e-5, 3.0e-7] {
            let h = f32_to_f16(v);
            assert!((h2f(h) - v).abs() <= v.abs() * 1e-3 + 6e-8, "{v} -> {}", h2f(h));
        }
        assert_eq!(f32_to_f16(1.0), 0x3c00);
        assert_eq!(f32_to_f16(1e6), 0x7c00);
        // 1 + 2^-11 is exactly between 1 and the next half: rounds to even (1.0).
        assert_eq!(f32_to_f16(1.0 + 2f32.powi(-11)), 0x3c00);
    }

    #[test]
    fn to_linear_matches_formula() {
        let t = to_linear_table();
        assert_eq!(t[0x3c00], 0x3c00); // 1 -> 1
        let half = f32_to_f16(0.5);
        assert!((h2f(t[half as usize]) - 0.5f32.powf(2.2)).abs() < 1e-3);
        let two = f32_to_f16(2.0);
        assert!((h2f(t[two as usize]) - 9.025_013).abs() < 1e-2);
    }

    #[test]
    fn idct_dc_only_matches_shortcut() {
        let mut d = [0f32; 64];
        d[0] = 8.0;
        idct8x8(&mut d);
        let want = 8.0 * 3.535536e-01 * 3.535536e-01;
        for v in d {
            assert!((v - want).abs() < 1e-4, "{v} vs {want}");
        }
    }

    /// Hand-packed Huffman stream: symbols 0 (len 1) and 1 (len 1), run code 2 (len 1 is not
    /// possible with three symbols), so use lengths 1, 2, 2: canonical codes 1 -> sym0, 00 -> sym1,
    /// 01 -> sym2 (the run code, iM = 2).
    #[test]
    fn huffman_decodes_canonical_codes_and_runs() {
        // Table: lengths for symbols 0..=2 as 6-bit fields: 1, 2, 2 -> 000001 000010 000010.
        let table_bits = "000001000010000010";
        // Data: sym0 (1), sym1 (00), run (01) + count 3 (00000011), sym0 (1).
        let data_bits = "10001000000111";
        let pack = |s: &str| -> Vec<u8> {
            let mut v = vec![];
            for chunk in s.as_bytes().chunks(8) {
                let mut b = 0u8;
                for (i, ch) in chunk.iter().enumerate() {
                    if *ch == b'1' {
                        b |= 0x80 >> i;
                    }
                }
                v.push(b);
            }
            v
        };
        let mut src = vec![];
        src.extend_from_slice(&0u32.to_le_bytes()); // im
        src.extend_from_slice(&2u32.to_le_bytes()); // iM (run-length code)
        src.extend_from_slice(&0u32.to_le_bytes()); // table length (unused)
        src.extend_from_slice(&(data_bits.len() as u32).to_le_bytes());
        src.extend_from_slice(&0u32.to_le_bytes());
        src.extend(pack(table_bits));
        src.extend(pack(data_bits));
        assert_eq!(huf_decompress(&src, 6).unwrap(), vec![0, 1, 1, 1, 1, 0]);
    }
}

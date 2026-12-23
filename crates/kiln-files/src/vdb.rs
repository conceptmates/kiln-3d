//! `.vdb` files (OpenVDB, format 222 and later: every version since 2013): the numbers of their float grids.
//!
//! Written from the format as OpenVDB's `io/Archive.cc`, `io/Compression.h` and `tree/*.h` describe it; none of its code
//! is used. A tree of three levels (a table, blocks of 32³ and 16³ children, leaves of 8³ values) comes in two passes:
//! first which places are set, then the values of the leaves, packed with Blosc (LZ4), zlib or not at all.
use std::io::Read;

/// A grid of numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    pub name: String,
    /// The value everywhere else.
    pub background: f32,
    /// Index to world: three columns and the place of index 0, 0, 0.
    pub map: [[f64; 3]; 4],
    /// Leaves with something set: their first index and 8³ values, z fastest.
    pub leaves: Vec<([i32; 3], Vec<f32>)>,
    /// Cubes of one value: first index, side, value.
    pub tiles: Vec<([i32; 3], i32, f32)>,
}

struct Rd<'a> {
    b: &'a [u8],
    at: usize,
}

type R<T> = Result<T, String>;

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self.at.checked_add(n).filter(|e| *e <= self.b.len()).ok_or("the file ends too early")?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn array<const N: usize>(&mut self) -> R<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| "the file ends too early".into())
    }
    fn u8(&mut self) -> R<u8> {
        Ok(self.array::<1>()?[0])
    }
    fn u32(&mut self) -> R<u32> {
        self.array().map(u32::from_le_bytes)
    }
    fn i32(&mut self) -> R<i32> {
        self.array().map(i32::from_le_bytes)
    }
    fn i64(&mut self) -> R<i64> {
        self.array().map(i64::from_le_bytes)
    }
    fn f32(&mut self) -> R<f32> {
        self.array().map(f32::from_le_bytes)
    }
    fn f64s<const N: usize>(&mut self) -> R<[f64; N]> {
        let mut o = [0.0; N];
        for v in &mut o {
            *v = f64::from_le_bytes(self.array()?);
        }
        Ok(o)
    }
    fn text(&mut self) -> R<String> {
        let n = self.u32()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn xyz(&mut self) -> R<[i32; 3]> {
        Ok([self.i32()?, self.i32()?, self.i32()?])
    }
    fn meta(&mut self) -> R<()> {
        for _ in 0..self.u32()? {
            let _ = (self.text()?, self.text()?);
            let n = self.u32()? as usize;
            self.take(n)?;
        }
        Ok(())
    }
}

/// Bits of a node, first index first.
struct Mask<'a>(&'a [u8]);

impl Mask<'_> {
    fn on(&self, i: usize) -> bool {
        self.0[i / 8] >> (i % 8) & 1 == 1
    }
    fn count(&self) -> usize {
        self.0.iter().map(|b| b.count_ones() as usize).sum()
    }
}

struct Form {
    pack: u32,
    half: bool,
    background: f32,
}

impl Form {
    /// `n` numbers as they lie in the file.
    fn numbers(&self, r: &mut Rd, n: usize) -> R<Vec<f32>> {
        let wide = if self.half { 2 } else { 4 };
        // no values: whole floats still have a length, half floats have nothing
        let bytes = if self.pack & 5 != 0 && (n > 0 || !self.half) {
            let len = r.i64()?;
            if len <= 0 {
                r.take(len.unsigned_abs() as usize)?.to_vec()
            } else {
                let raw = r.take(len as usize)?;
                if self.pack & 4 != 0 { blosc(raw)? } else { inflate(raw, n * wide)? }
            }
        } else {
            r.take(n * wide)?.to_vec()
        };
        if bytes.len() != n * wide {
            return Err(format!("{} bytes of numbers where {} should be", bytes.len(), n * wide));
        }
        Ok(if self.half {
            bytes.as_chunks::<2>().0.iter().map(|b| half(u16::from_le_bytes(*b))).collect()
        } else {
            bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
        })
    }

    /// The `n` values of a node. Unset ones may be left out: then they are one of two numbers.
    fn values(&self, r: &mut Rd, n: usize, set: &Mask) -> R<Vec<f32>> {
        let kind = r.u8()?;
        let mut rest = [self.background, -self.background];
        match kind {
            0 | 3 | 6 => {}
            1 => rest[0] = -self.background,
            2 | 4 => rest[0] = r.f32()?,
            5 => rest = [r.f32()?, r.f32()?],
            k => return Err(format!("unknown packing {k} of a node")),
        }
        let pick = if matches!(kind, 3..=5) { Some(Mask(r.take(n / 8)?)) } else { None };
        let few = self.pack & 2 != 0 && kind != 6;
        let v = self.numbers(r, if few { set.count() } else { n })?;
        if !few {
            return Ok(v);
        }
        let mut next = v.into_iter();
        Ok((0..n)
            .map(|i| match (set.on(i), &pick) {
                (true, _) => next.next().unwrap_or(0.0),
                (_, Some(m)) if m.on(i) => rest[1],
                _ => rest[0],
            })
            .collect())
    }
}

fn half(h: u16) -> f32 {
    let (sign, exp, man) = (u32::from(h >> 15) << 31, u32::from(h >> 10 & 31), u32::from(h & 1023));
    match exp {
        0 => f32::from_bits(sign) + (man as f32 * 2f32.powi(-24)).copysign(if sign != 0 { -1.0 } else { 1.0 }),
        31 => f32::from_bits(sign | 0x7f80_0000 | man << 13),
        _ => f32::from_bits(sign | (exp + 112) << 23 | man << 13),
    }
}

fn inflate(raw: &[u8], n: usize) -> R<Vec<u8>> {
    let mut o = Vec::with_capacity(n);
    flate2::read::ZlibDecoder::new(raw).take(n as u64 + 1).read_to_end(&mut o).map_err(|e| format!("zlib: {e}"))?;
    Ok(o)
}

/// One LZ4 block.
fn lz4(b: &[u8], n: usize) -> R<Vec<u8>> {
    let bad = || "damaged LZ4 data".to_string();
    let mut o: Vec<u8> = Vec::with_capacity(n);
    let mut i = 0;
    while i < b.len() {
        let token = b[i] as usize;
        i += 1;
        let more = |i: &mut usize, mut l: usize| -> R<usize> {
            if l == 15 {
                loop {
                    let x = *b.get(*i).ok_or_else(bad)? as usize;
                    *i += 1;
                    l += x;
                    if x != 255 {
                        break;
                    }
                }
            }
            Ok(l)
        };
        let l = more(&mut i, token >> 4)?;
        o.extend_from_slice(b.get(i..i.checked_add(l).ok_or_else(bad)?).ok_or_else(bad)?);
        i += l;
        if i >= b.len() {
            break;
        }
        let back = usize::from(*b.get(i).ok_or_else(bad)?) | usize::from(*b.get(i + 1).ok_or_else(bad)?) << 8;
        i += 2;
        let l = more(&mut i, token & 15)? + 4;
        if back == 0 || back > o.len() || o.len() + l > n {
            return Err(bad());
        }
        for _ in 0..l {
            o.push(o[o.len() - back]);
        }
    }
    if o.len() == n { Ok(o) } else { Err(bad()) }
}

/// A Blosc 1 chunk: blocks, each cut into one stream per byte of a number.
fn blosc(b: &[u8]) -> R<Vec<u8>> {
    let mut r = Rd { b, at: 0 };
    let [_, _, flags, wide] = r.array()?;
    let (n, block, _) = (r.u32()? as usize, r.u32()? as usize, r.u32()?);
    if n > 1 << 28 {
        return Err("a Blosc chunk of over 256 MB".into());
    }
    if flags & 2 != 0 {
        return Ok(r.take(n)?.to_vec());
    }
    if flags & 4 != 0 {
        return Err("Blosc with bit shuffle is not read".into());
    }
    let (wide, block) = ((wide as usize).max(1), block.max(1));
    let starts = (0..n.div_ceil(block)).map(|_| r.u32()).collect::<R<Vec<_>>>()?;
    let mut o = Vec::with_capacity(n);
    for (k, s) in starts.into_iter().enumerate() {
        r.at = s as usize;
        let len = block.min(n - k * block);
        let split = flags & 16 == 0 && wide <= 16 && len == block && block / wide >= 128;
        let parts = if split { wide } else { 1 };
        let mut raw = Vec::with_capacity(len);
        for _ in 0..parts {
            let c = r.u32()? as usize;
            let d = r.take(c)?;
            let each = len / parts;
            match flags >> 5 {
                _ if c == each => raw.extend_from_slice(d),
                1 => raw.extend(lz4(d, each)?),
                3 => raw.extend(inflate(d, each)?),
                x => return Err(format!("Blosc codec {x} is not read; write the file with zip or LZ4 packing")),
            }
        }
        if flags & 1 != 0 && wide > 1 {
            let m = len / wide;
            let mut t = raw.clone();
            for i in 0..m {
                for w in 0..wide {
                    t[i * wide + w] = raw[w * m + i];
                }
            }
            raw = t;
        }
        o.extend(raw);
    }
    Ok(o)
}

/// A place in a node of side `1 << log2`: x counts slowest.
fn place(i: usize, log2: u32) -> [i32; 3] {
    let m = (1 << log2) - 1;
    [(i >> (2 * log2)) as i32, (i >> log2) as i32 & m, i as i32 & m]
}

fn add(a: [i32; 3], b: [i32; 3], by: i32) -> R<[i32; 3]> {
    let mut o = a;
    for k in 0..3 {
        o[k] = b[k].checked_mul(by).and_then(|v| v.checked_add(a[k])).ok_or("a place outside of all bounds")?;
    }
    Ok(o)
}

/// A node with children `side` wide: its tiles go to `g`, the places of its leaves to `leaves`.
fn node(r: &mut Rd, f: &Form, g: &mut Grid, leaves: &mut Vec<[i32; 3]>, at: [i32; 3], log2: u32) -> R<()> {
    let n = 1usize << (3 * log2);
    let side = if log2 == 5 { 128 } else { 8 };
    let child = Mask(r.take(n / 8)?);
    let set = Mask(r.take(n / 8)?);
    let v = f.values(r, n, &set)?;
    for i in (0..n).filter(|i| set.on(*i) && !child.on(*i) && v[*i] != f.background) {
        g.tiles.push((add(at, place(i, log2), side)?, side, v[i]));
    }
    for i in (0..n).filter(|i| child.on(*i)) {
        let c = add(at, place(i, log2), side)?;
        if log2 == 5 {
            node(r, f, g, leaves, c, 4)?;
        } else {
            r.take(64)?; // which values are set comes again with them
            leaves.push(c);
        }
    }
    Ok(())
}

fn map(r: &mut Rd) -> R<[[f64; 3]; 4]> {
    let kind = r.text()?;
    let diag = |s: [f64; 3], t: [f64; 3]| [[s[0], 0.0, 0.0], [0.0, s[1], 0.0], [0.0, 0.0, s[2]], t];
    // the file repeats sizes and inverses of the scale after it
    Ok(match kind.as_str() {
        "UniformScaleMap" | "ScaleMap" => {
            let v = r.f64s::<15>()?;
            diag([v[0], v[1], v[2]], [0.0; 3])
        }
        "UniformScaleTranslateMap" | "ScaleTranslateMap" => {
            let v = r.f64s::<18>()?;
            diag([v[3], v[4], v[5]], [v[0], v[1], v[2]])
        }
        "TranslationMap" => diag([1.0; 3], r.f64s::<3>()?),
        "AffineMap" => {
            let v = r.f64s::<16>()?;
            [[v[0], v[1], v[2]], [v[4], v[5], v[6]], [v[8], v[9], v[10]], [v[12], v[13], v[14]]]
        }
        k => return Err(format!("its place is a {k}, which is not read")),
    })
}

/// The float grids of a file; others (vectors, whole numbers) are left out.
pub fn read(b: &[u8]) -> R<Vec<Grid>> {
    let mut r = Rd { b, at: 0 };
    if r.i64()? != 0x5644_4220 {
        return Err("not a .vdb file".into());
    }
    let version = r.u32()?;
    if version < 222 {
        return Err(format!("format {version} of before 2013; save it again with a newer OpenVDB"));
    }
    let _ = (r.u32()?, r.u32()?);
    if r.u8()? == 0 {
        return Err("a stream without a table of its grids".into());
    }
    r.take(36)?; // its own id
    r.meta()?;
    let mut out = vec![];
    for _ in 0..r.i32()? {
        let (name, kind) = (r.text()?, r.text()?);
        let parent = r.text()?;
        let (at, _, end) = (r.i64()?, r.i64()?, r.i64()?);
        let half = kind.ends_with("_HalfFloat");
        let name = name.split('\u{1e}').next().unwrap_or("").to_string();
        if kind.trim_end_matches("_HalfFloat") == "Tree_float_5_4_3" && parent.is_empty() {
            let g = grid(&mut Rd { b, at: usize::try_from(at).map_err(|_| "a grid before the file")? }, name.clone(), half);
            out.push(g.map_err(|e| format!("grid '{name}': {e}"))?);
        }
        r.at = usize::try_from(end).map_err(|_| "a grid that ends before the file")?;
    }
    Ok(out)
}

fn grid(r: &mut Rd, name: String, half: bool) -> R<Grid> {
    let pack = r.u32()?;
    r.meta()?;
    let map = map(r)?;
    if r.u32()? != 1 {
        return Err("more than one buffer".into());
    }
    let background = r.f32()?;
    let f = Form { pack, half, background };
    let mut g = Grid { name, background, map, leaves: vec![], tiles: vec![] };
    let (tiles, children) = (r.u32()?, r.u32()?);
    for _ in 0..tiles {
        let (at, v, on) = (r.xyz()?, r.f32()?, r.u8()? != 0);
        if on && v != background {
            g.tiles.push((at, 4096, v));
        }
    }
    let mut leaves = vec![];
    for _ in 0..children {
        let at = r.xyz()?;
        node(r, &f, &mut g, &mut leaves, at, 5)?;
    }
    for at in leaves {
        let set = Mask(r.take(64)?);
        let v = f.values(r, 512, &set)?;
        g.leaves.push((at, v));
    }
    Ok(g)
}

impl Grid {
    /// First index and one past the last of all that is not the background.
    pub fn bounds(&self) -> Option<([i32; 3], [i32; 3])> {
        let (mut lo, mut hi) = ([i32::MAX; 3], [i32::MIN; 3]);
        let mut grow = |a: [i32; 3], b: [i32; 3]| {
            for k in 0..3 {
                lo[k] = lo[k].min(a[k]);
                hi[k] = hi[k].max(b[k]);
            }
        };
        for (at, side, _) in &self.tiles {
            grow(*at, at.map(|v| v.saturating_add(*side)));
        }
        for (at, v) in &self.leaves {
            for i in (0..512).filter(|i| v[*i] != self.background) {
                let p = place(i, 3);
                let x: [i32; 3] = std::array::from_fn(|k| at[k] + p[k]);
                grow(x, x.map(|v| v + 1));
            }
        }
        (lo[0] < hi[0]).then_some((lo, hi))
    }

    /// The box from `lo` in `n` cells of `step` values a side each (their mean), x fastest.
    pub fn cells(&self, lo: [i32; 3], n: [usize; 3], step: i32) -> Vec<f32> {
        let mut o = vec![0.0f32; n[0] * n[1] * n[2]];
        let w = 1.0 / f64::from(step).powi(3) as f32;
        let mut put = |x: [i32; 3], v: f32| {
            let c: [i64; 3] = std::array::from_fn(|k| (i64::from(x[k]) - i64::from(lo[k])).div_euclid(i64::from(step)));
            if (0..3).all(|k| c[k] >= 0 && c[k] < n[k] as i64) {
                o[(c[2] as usize * n[1] + c[1] as usize) * n[0] + c[0] as usize] += v * w;
            }
        };
        for (at, side, v) in &self.tiles {
            let end = |k: usize| (i64::from(at[k]) + i64::from(*side)).min(i64::from(lo[k]) + n[k] as i64 * i64::from(step)) as i32;
            for x in at[0].max(lo[0])..end(0) {
                for y in at[1].max(lo[1])..end(1) {
                    for z in at[2].max(lo[2])..end(2) {
                        put([x, y, z], *v);
                    }
                }
            }
        }
        for (at, v) in &self.leaves {
            for (i, v) in v.iter().enumerate().filter(|(_, v)| **v != 0.0) {
                let p = place(i, 3);
                put(std::array::from_fn(|k| at[k] + p[k]), *v);
            }
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_parts() {
        assert_eq!([half(0x3c00), half(0xc000), half(0x0001), half(0x7bff)], [1.0, -2.0, 2f32.powi(-24), 65504.0]);
        // "abcd" once, then eight bytes back by four, then a last literal
        assert_eq!(lz4(&[0x44, b'a', b'b', b'c', b'd', 4, 0, 0x10, b'e'], 13).unwrap(), b"abcdabcdabcde");
        assert!(lz4(&[0x44, b'a'], 13).is_err());
        assert!(read(b"hello, this is no vdb").unwrap_err().contains("not a .vdb"));
    }

    /// Files written by OpenVDB itself (`tests/data/vdb.py`): a ball of density with a full middle, a ramp of heat.
    #[test]
    fn reads_what_openvdb_writes() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/");
        for f in ["blosc.vdb", "half.vdb"] {
            let g = read(&std::fs::read(format!("{dir}{f}")).unwrap()).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert_eq!(g.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["density", "temperature"], "{f}");
            let (d, t) = (&g[0], &g[1]);
            // OpenVDB itself wrote 0.10000000000000009 for the 0.1
            let place = [[0.1, 0.0, 0.0], [0.0, 0.1, 0.0], [0.0, 0.0, 0.1], [1.0, 2.0, 3.0]];
            assert!(d.map.iter().flatten().zip(place.iter().flatten()).all(|(a, b): (&f64, &f64)| (a - b).abs() < 1e-12), "{f}: {:?}", d.map);
            let (lo, hi) = d.bounds().unwrap();
            assert_eq!((lo, hi), ([-11; 3], [12; 3]), "{f}");
            let c = d.cells(lo, [23; 3], 1);
            let at = |x: i32, y: i32, z: i32| c[(((z + 11) * 23 + y + 11) * 23 + x + 11) as usize];
            for p in [[0, 0, 0], [5, -3, 2], [11, 0, 0], [-7, 7, 1], [9, 9, 9]] {
                let r = (p.iter().map(|v| v * v).sum::<i32>() as f32).sqrt();
                let want = (1.2 - r / 10.0).clamp(0.0, 1.0);
                assert!((at(p[0], p[1], p[2]) - want).abs() < 1e-3, "{f} {p:?}: {} not {want}", at(p[0], p[1], p[2]));
            }
            // x + 100 y + 10000 z in the leaf from 0, 0, 0
            let c = t.cells([0; 3], [8; 3], 1);
            assert_eq!((c[1], c[8], c[64 * 2 + 3]), (1.0, 100.0, if f == "half.vdb" { 20000.0 } else { 20003.0 }), "{f}");
        }
    }
}

//! Reads the arrays of an `.npz` file (a zip of `.npy`).
use std::io::Read;

/// Name, method, place of the entry's own head, packed and full size.
type Entry = (String, u16, usize, usize, usize);

pub struct Npz<'a> {
    b: &'a [u8],
    list: Vec<Entry>,
}

pub struct Array {
    pub shape: Vec<usize>,
    kind: String,
    data: Vec<u8>,
}

fn u16_at(b: &[u8], i: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?)))
}
fn u32_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize)
}

impl<'a> Npz<'a> {
    pub fn new(b: &'a [u8]) -> Result<Npz<'a>, String> {
        let list = Self::entries(b).ok_or("not a zip file that can be read")?;
        Ok(Npz { b, list })
    }
    fn entries(b: &[u8]) -> Option<Vec<Entry>> {
        let end = (0..=b.len().checked_sub(22)?).rev().take(66_000).find(|&i| b[i..].starts_with(b"PK\x05\x06"))?;
        let (n, mut at) = (u16_at(b, end + 10)?, u32_at(b, end + 16)?);
        let mut list = vec![];
        for _ in 0..n {
            if !b.get(at..)?.starts_with(b"PK\x01\x02") {
                return None;
            }
            let (name, more, note) = (u16_at(b, at + 28)?, u16_at(b, at + 30)?, u16_at(b, at + 32)?);
            let s = String::from_utf8_lossy(b.get(at + 46..at + 46 + name)?).into_owned();
            list.push((s, u16_at(b, at + 10)? as u16, u32_at(b, at + 42)?, u32_at(b, at + 20)?, u32_at(b, at + 24)?));
            at += 46 + name + more + note;
        }
        Some(list)
    }
    pub fn get(&self, name: &str) -> Result<Array, String> {
        let bad = |w: &str| format!("{name}: {w}");
        let file = format!("{name}.npy");
        let (_, method, at, packed, full) = self.list.iter().find(|e| e.0 == file).ok_or_else(|| bad("not in the file"))?;
        let from = u16_at(self.b, at + 26).zip(u16_at(self.b, at + 28)).map(|(n, m)| at + 30 + n + m).ok_or_else(|| bad("broken"))?;
        let raw = self.b.get(from..from + packed).ok_or_else(|| bad("cut off"))?;
        let mut d = Vec::with_capacity(*full);
        match method {
            0 => d.extend(raw),
            8 => {
                flate2::read::DeflateDecoder::new(raw).read_to_end(&mut d).map_err(|e| bad(&e.to_string()))?;
            }
            m => return Err(bad(&format!("packed in way {m}"))),
        }
        Array::new(d).ok_or_else(|| bad("no array that can be read"))
    }
}

impl Array {
    fn new(d: Vec<u8>) -> Option<Array> {
        if !d.starts_with(b"\x93NUMPY") {
            return None;
        }
        let (n, from) = if d[6] == 1 { (u16_at(&d, 8)?, 10) } else { (u32_at(&d, 8)?, 12) };
        let head = String::from_utf8_lossy(d.get(from..from + n)?).into_owned();
        let after = |k: &str| head.split_once(k).map(|p| p.1);
        let kind = after("'descr':")?.split('\'').nth(1)?.to_string();
        if after("'fortran_order':")?.trim_start().starts_with("True") {
            return None;
        }
        let shape = after("'shape':")?.split_once('(')?.1.split_once(')')?.0;
        let shape = shape.split(',').filter_map(|v| v.trim().parse().ok()).collect();
        Some(Array { shape, kind, data: d[from + n..].to_vec() })
    }
    pub fn f32s(&self) -> Result<Vec<f32>, String> {
        match self.kind.as_str() {
            "<f4" => Ok(self.data.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect()),
            k => Err(format!("numbers of kind {k}")),
        }
    }
    pub fn whole(&self) -> Result<Vec<u32>, String> {
        match self.kind.as_str() {
            "<i4" => Ok(self.data.as_chunks::<4>().0.iter().map(|c| i32::from_le_bytes(*c) as u32).collect()),
            k => Err(format!("numbers of kind {k}")),
        }
    }
    pub fn words(&self) -> Result<Vec<String>, String> {
        let n: usize = self.kind.strip_prefix("<U").and_then(|n| n.parse().ok()).ok_or("no words")?;
        let one = |c: &[u8]| c.as_chunks::<4>().0.iter().filter_map(|c| char::from_u32(u32::from_le_bytes(*c))).take_while(|c| *c != '\0').collect();
        Ok(self.data.chunks_exact(4 * n).map(one).collect())
    }
}

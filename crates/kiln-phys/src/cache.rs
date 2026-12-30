//! Bakes on disk: `<cache>/<key>.bin`. The key hashes everything the simulation reads.
use crate::setup::Setup;
use crate::{Motion, Report};
use std::path::Path;

const MAGIC: &[u8; 8] = b"KILNPHY1";
/// Bakes kept per project; older ones are removed when a new one is written.
pub const KEEP: usize = 12;

/// 128-bit FNV-1a.
pub struct Hash(u128);

impl Default for Hash {
    fn default() -> Self {
        Hash(0x6c62272e07bb014262b821756295c58d)
    }
}

impl Hash {
    pub fn bytes(&mut self, b: &[u8]) {
        for x in b {
            self.0 = (self.0 ^ *x as u128).wrapping_mul(0x0000000001000000000000000000013B);
        }
    }
    pub fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
    pub fn f64s<'a>(&mut self, v: impl IntoIterator<Item = &'a f64>) {
        // -0.0 and 0.0 are the same input
        v.into_iter().for_each(|x| self.u64((x + 0.0).to_bits()));
    }
    /// Length-prefixed text.
    pub fn text(&mut self, s: &str) {
        self.u64(s.len() as u64);
        self.bytes(s.as_bytes());
    }
    pub fn hex(&self) -> String {
        format!("{:032x}", self.0)
    }
}

/// Cache key of prepared inputs.
pub fn key(s: &Setup) -> String {
    let mut h = Hash::default();
    h.u64(crate::VERSION as u64);
    s.digest(&mut h);
    h.hex()
}

/// Write a bake (atomically), then drop the oldest ones beyond [`KEEP`].
pub fn write(path: &Path, m: &Motion, r: &Report) -> std::io::Result<()> {
    let mut b = MAGIC.to_vec();
    let rep = serde_json::to_vec(r)?;
    let put = |b: &mut Vec<u8>, n: usize| b.extend((n as u64).to_le_bytes());
    put(&mut b, rep.len());
    b.extend(&rep);
    put(&mut b, m.bodies.len());
    for x in &m.bodies {
        put(&mut b, x.len());
        x.iter().flatten().for_each(|v| b.extend(v.to_le_bytes()));
    }
    put(&mut b, m.cloths.len());
    for x in &m.cloths {
        put(&mut b, x.len());
        put(&mut b, x.first().map_or(0, Vec::len));
        x.iter()
            .flatten()
            .flatten()
            .for_each(|v| b.extend(v.to_le_bytes()));
    }
    let mut h = Hash::default();
    h.bytes(&b);
    b.extend(h.0.to_le_bytes());
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, &b)?;
    std::fs::rename(&tmp, path)?;
    prune(dir, path);
    Ok(())
}

fn prune(dir: &Path, keep: &Path) {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        // only files this module names: 32 hex digits + .bin
        .filter(|p| {
            p != keep
                && p.extension().is_some_and(|e| e == "bin")
                && p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        })
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .collect();
    all.sort();
    let n = all.len().saturating_sub(KEEP - 1);
    for (_, p) in all.into_iter().take(n) {
        let _ = std::fs::remove_file(p);
    }
}

struct Rd<'a>(&'a [u8]);

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn n(&mut self) -> Option<usize> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?) as usize)
    }
}

/// Read a bake; `None` when it is missing, damaged or does not fit `set`.
pub fn read(path: &Path, set: &Setup) -> Option<(Motion, Report)> {
    let all = std::fs::read(path).ok()?;
    let (body, sum) = all.split_at_checked(all.len().checked_sub(16)?)?;
    let mut h = Hash::default();
    h.bytes(body);
    if h.0.to_le_bytes() != sum {
        return None;
    }
    let mut r = Rd(body);
    if r.take(8)? != MAGIC {
        return None;
    }
    let n = r.n()?;
    let rep: Report = serde_json::from_slice(r.take(n)?).ok()?;
    let mut m = Motion::default();
    for _ in 0..r.n()? {
        let n = r.n()?;
        let raw = r.take(n.checked_mul(56)?)?;
        let v = raw.as_chunks::<56>().0;
        m.bodies.push(
            v.iter()
                .map(|c| std::array::from_fn(|i| f64::from_le_bytes(c.as_chunks::<8>().0[i])))
                .collect(),
        );
    }
    for _ in 0..r.n()? {
        let (nf, nv) = (r.n()?, r.n()?);
        let mut fr = Vec::with_capacity(nf.min(1 << 20));
        for _ in 0..nf {
            let raw = r.take(nv.checked_mul(12)?)?;
            fr.push(
                raw.as_chunks::<12>()
                    .0
                    .iter()
                    .map(|c| std::array::from_fn(|i| f32::from_le_bytes(c.as_chunks::<4>().0[i])))
                    .collect(),
            );
        }
        m.cloths.push(fr);
    }
    let nf = set.frames();
    let ok = m.bodies.len() == set.actives().count()
        && m.cloths.len() == set.cloths.len() + set.softs.len() + set.worn.len()
        && m.bodies.iter().all(|b| b.len() == nf)
        && m.cloths.iter().all(|c| c.len() == nf);
    ok.then_some((m, rep))
}

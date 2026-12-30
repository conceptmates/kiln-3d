//! Meshes that take long to make, kept as files beside the scene: the next program that draws it has them at once.
use kiln_ir::{MeshData, PrimData};
use std::path::{Path, PathBuf};

const MARK: u32 = u32::from_le_bytes(*b"KGE1");
/// The files of one folder together; those nobody used for the longest time go first.
const MOST: u64 = 512 << 20;

/// The lists of a primitive that a file has; `None` when there are others.
fn lists(p: &PrimData) -> Option<([&[f32]; 5], &[u32])> {
    let PrimData { mode: _, positions, normals, tangents, uv0, uv1, uv_extra, colors, pivot, sway, joints, weights, indices, targets, faces } = p;
    let more = tangents.len() + uv_extra.len() + pivot.len() + sway.len() + joints.len() + weights.len() + targets.len() + faces.len();
    (more == 0).then_some((
        [positions.as_flattened(), normals.as_flattened(), uv0.as_flattened(), uv1.as_flattened(), colors.as_flattened()],
        indices,
    ))
}

fn name(dir: &Path, key: u64) -> PathBuf {
    dir.join(format!("{key:016x}.geo"))
}

fn sum(words: &[u32]) -> [u32; 2] {
    let mut h = words.len() as u64;
    for w in words.chunks(2) {
        crate::subsurf::bits(&mut h, u64::from(w[0]) | u64::from(w.get(1).copied().unwrap_or(0)) << 32);
    }
    [h as u32, (h >> 32) as u32]
}

/// The mesh kept for `key`; `None` when there is none, or the file is damaged.
pub(crate) fn read(dir: &Path, key: u64) -> Option<MeshData> {
    let p = name(dir, key);
    let bytes = std::fs::read(&p).ok()?;
    let (words, rest) = bytes.as_chunks::<4>();
    let words: Vec<u32> = words.iter().map(|w| u32::from_le_bytes(*w)).collect();
    let (body, end) = words.split_last_chunk::<2>()?;
    if !rest.is_empty() || *end != sum(body) {
        return None;
    }
    let mut at = 0usize;
    let mut take = |n: usize| {
        let r = body.get(at..at.checked_add(n)?)?;
        at += n;
        Some(r)
    };
    let head = take(4)?;
    if head[..3] != [MARK, key as u32, (key >> 32) as u32] {
        return None;
    }
    let mut d = MeshData::default();
    for _ in 0..head[3] {
        let mode = take(1)?[0];
        let n: Vec<usize> = take(6)?.iter().map(|n| *n as usize).collect();
        fn rows<const N: usize>(w: &[u32]) -> Vec<[f32; N]> {
            w.as_chunks::<N>().0.iter().map(|r| r.map(f32::from_bits)).collect()
        }
        d.prims.push(PrimData {
            mode,
            positions: rows(take(n[0])?),
            normals: rows(take(n[1])?),
            uv0: rows(take(n[2])?),
            uv1: rows(take(n[3])?),
            colors: rows(take(n[4])?),
            indices: take(n[5])?.to_vec(),
            ..Default::default()
        });
    }
    // used now: it stays longer than others (Windows dates only a file that is open for writing)
    let _ = std::fs::File::options().append(true).open(&p).and_then(|f| f.set_modified(std::time::SystemTime::now()));
    tidy(dir, "geo", MOST);
    Some(d)
}

/// Keep `d` for `key`. A folder that cannot be written only means that it is made again.
pub(crate) fn write(dir: &Path, key: u64, d: &MeshData) {
    let mut words = vec![MARK, key as u32, (key >> 32) as u32, d.prims.len() as u32];
    for p in &d.prims {
        let Some((f, i)) = lists(p) else { return };
        words.push(p.mode);
        words.extend(f.iter().map(|f| f.len() as u32).chain([i.len() as u32]));
        f.iter().for_each(|f| words.extend(f.iter().map(|x| x.to_bits())));
        words.extend(i);
    }
    words.extend(sum(&words));
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let (to, part) = (name(dir, key), dir.join(format!("{key:016x}.{}.tmp", std::process::id())));
    let _ = std::fs::create_dir_all(dir);
    if std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, &to)).is_err() {
        let _ = std::fs::remove_file(&part);
        return;
    }
    tidy(dir, "geo", MOST);
}

/// Take the files of a cache (`<16 hex digits>.<ext>`) that were not used for the longest time away until the rest is no more
/// than `most` bytes; also what a program that was killed while it wrote one has left behind (`<16 hex digits>.<number>.tmp`).
pub fn tidy(dir: &Path, ext: &str, most: u64) {
    let mut all = vec![];
    for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
        let name = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.split_once('.'));
        let Some((_, rest)) = name.filter(|(word, _)| word.len() == 16 && word.bytes().all(|c| c.is_ascii_hexdigit())) else { continue };
        let Ok(m) = p.metadata() else { continue };
        let Ok(used) = m.modified() else { continue };
        if rest == ext {
            all.push((used, m.len(), p));
        } else if rest.ends_with(".tmp") && used.elapsed().is_ok_and(|t| t.as_secs() > 3600) {
            let _ = std::fs::remove_file(&p);
        }
    }
    all.sort();
    let mut left: u64 = all.iter().map(|f| f.1).sum();
    // the newest one stays
    for (_, size, p) in &all[..all.len().saturating_sub(1)] {
        if left <= most {
            break;
        }
        let _ = std::fs::remove_file(p);
        left -= size;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh(n: usize) -> MeshData {
        let positions: Vec<_> = (0..n).map(|i| [i as f32, -0.0, 1e-40]).collect();
        let tri = PrimData { normals: vec![[0.0, 0.6, 0.8]; n], uv0: vec![[0.25, 7.0]; n], positions, indices: (0..n as u32).rev().collect(), ..Default::default() };
        let line = PrimData { mode: 1, positions: vec![[1.0; 3]; 2], colors: vec![[0.5; 4]; 2], ..Default::default() };
        MeshData { prims: vec![tri, line] }
    }

    #[test]
    fn a_mesh_comes_back_as_it_was_or_not_at_all() {
        let d = std::env::temp_dir().join(format!("kiln-geo-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert!(read(&d, 7).is_none());
        write(&d, 7, &mesh(300));
        let back = read(&d, 7).unwrap();
        assert_eq!(back, mesh(300));
        assert!(back.prims[0].positions[5][1].is_sign_negative());
        assert!(read(&d, 8).is_none());
        // a file of another key, a cut one, one with a changed letter
        let whole = std::fs::read(name(&d, 7)).unwrap();
        std::fs::write(name(&d, 8), &whole).unwrap();
        assert!(read(&d, 8).is_none());
        for n in [0, 3, 8, 16, whole.len() - 4, whole.len() - 1] {
            std::fs::write(name(&d, 7), &whole[..n]).unwrap();
            assert!(read(&d, 7).is_none(), "{n}");
        }
        for i in [0, 13, 16, 20, 400, whole.len() - 1] {
            let mut w = whole.clone();
            w[i] ^= 4;
            std::fs::write(name(&d, 7), w).unwrap();
            assert!(read(&d, 7).is_none(), "{i}");
        }
        // what a file has no place for is not kept
        let mut m = mesh(3);
        m.prims[0].joints = vec![[0; 4]; 3];
        write(&d, 9, &m);
        assert!(!name(&d, 9).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_files_nobody_used_go_first() {
        let d = std::env::temp_dir().join(format!("kiln-geo-tidy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
        for k in 0..5 {
            write(&d, k, &mesh(100));
            std::fs::File::options().append(true).open(name(&d, k)).unwrap().set_modified(old + std::time::Duration::from_secs(k)).unwrap();
        }
        std::fs::write(d.join("notes.geo"), vec![0; 9000]).unwrap();
        // one was killed while it wrote, another one writes now
        let part = |k: u64, hours: u64| {
            let p = d.join(format!("{k:016x}.77.tmp"));
            std::fs::write(&p, "half").unwrap();
            std::fs::File::options().append(true).open(&p).unwrap().set_modified(old - std::time::Duration::from_secs(hours * 3600)).unwrap();
            p
        };
        let (left, now) = (part(8, 1), part(9, 0));
        let one = std::fs::metadata(name(&d, 0)).unwrap().len();
        assert!(read(&d, 0).is_some(), "and is the newest now");
        tidy(&d, "geo", 3 * one);
        assert_eq!([0, 1, 2, 3, 4].map(|k| name(&d, k).exists()), [true, false, false, true, true]);
        assert!(!left.exists() && now.exists());
        tidy(&d, "geo", 0);
        assert!(name(&d, 0).exists() && !name(&d, 4).exists() && d.join("notes.geo").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}

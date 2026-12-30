//! Pictures of a scene once decoded, found again by what is in their file: at once while a loaded scene still has them, and
//! beside the scene for the next program.
use jolteon_cpu::loaders::{KilnPictures, KilnPixels};
use rayon::prelude::*;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// Another decoder or another way to make them smaller: another word.
const MARK: &[u8; 8] = b"KPX2\0\0\0\0";
const HEAD: usize = 48;
/// A smaller file is decoded in a few milliseconds.
const WORTH: usize = 256 << 10;
/// The files of one folder together; those nobody used for the longest time go first.
const MOST: u64 = 1 << 30;
/// The `way` of a picture that is as large as its file has it; the loader's ways are a longest side and a small number above it.
pub(crate) const FULL: u64 = 1 << 40;

type Pixels = Vec<u8>;
type Key = [u64; 2];
type Live = HashMap<Key, (u32, u32, Weak<Pixels>)>;

/// The pictures of the scenes that are loaded.
static LIVE: Mutex<Option<Live>> = Mutex::new(None);

/// The pictures one scene asks for while it is loaded. What it had to decode is kept when this goes: only then it is known how
/// much of what was there the scene needs, and a scene over [`MOST`] would else push out its own at every start.
pub(crate) struct Pictures {
    dir: PathBuf,
    most: u64,
    /// Bytes of the files it has read.
    used: AtomicU64,
    new: Mutex<Vec<(Key, KilnPixels)>>,
}

impl Pictures {
    /// Kept in `dir`, which is made when the first one is.
    pub(crate) fn new(dir: PathBuf) -> Arc<Pictures> {
        Pictures::at_most(dir, MOST)
    }

    fn at_most(dir: PathBuf, most: u64) -> Arc<Pictures> {
        Arc::new(Pictures { dir, most, used: AtomicU64::new(0), new: Mutex::default() })
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        let mut new = std::mem::take(self.new.get_mut().unwrap_or_else(|e| e.into_inner()));
        let used = *self.used.get_mut();
        if new.is_empty() && used == 0 {
            return;
        }
        let mut left = self.most.saturating_sub(used);
        new.retain(|(_, (_, _, px))| {
            let size = (HEAD + px.len()) as u64;
            let fits = size <= left;
            left -= if fits { size } else { 0 };
            fits
        });
        new.par_iter().for_each(|(key, (w, h, px))| write(&self.dir, *key, *w, *h, px));
        kiln_geo::tidy(&self.dir, "rgba", self.most);
    }
}

/// 128 bits of what `b` holds.
fn sum(seed: u64, b: &[u8]) -> Key {
    let (words, rest) = b.as_chunks::<8>();
    let mut last = [0u8; 8];
    last[..rest.len()].copy_from_slice(rest);
    let (mut h, mut k) = (seed ^ b.len() as u64, !seed);
    for w in words.iter().chain([&last]) {
        let x = u64::from_le_bytes(*w);
        h = (h ^ x).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        h ^= h >> 29;
        k = (k.rotate_left(23) ^ x).wrapping_mul(0xd6e8_feb8_6659_fd93);
        k ^= k >> 32;
    }
    [h, k]
}

fn name(dir: &Path, key: Key) -> PathBuf {
    dir.join(format!("{:016x}.rgba", key[0]))
}

/// What is in a file before the pixels.
fn head(key: Key, w: u32, h: u32, px: &[u8]) -> [u8; HEAD] {
    let mut b = [0u8; HEAD];
    b[..8].copy_from_slice(MARK);
    let size = u64::from(w) | u64::from(h) << 32;
    let end = sum(size, px);
    for (to, x) in b[8..].as_chunks_mut::<8>().0.iter_mut().zip([key[0], key[1], size, end[0], end[1]]) {
        *to = x.to_le_bytes();
    }
    b
}

/// The picture kept for `key`; `None` when there is none, or the file is damaged.
fn read(dir: &Path, key: Key) -> Option<(u32, u32, Pixels)> {
    let p = name(dir, key);
    let mut b = std::fs::read(&p).ok()?;
    let h: [u8; HEAD] = *b.first_chunk()?;
    let at = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
    let (wide, high) = (at(24), at(28));
    if (b.len() - HEAD) as u64 != u64::from(wide) * u64::from(high) * 4 || head(key, wide, high, &b[HEAD..]) != h {
        return None;
    }
    b.drain(..HEAD);
    // used now: it stays longer than others
    let _ = std::fs::File::options().append(true).open(&p).and_then(|f| f.set_modified(std::time::SystemTime::now()));
    Some((wide, high, b))
}

/// Keep a picture. A folder that cannot be written only means that it is decoded again.
fn write(dir: &Path, key: Key, w: u32, h: u32, px: &[u8]) {
    let to = name(dir, key);
    let part = to.with_extension(format!("{}.tmp", std::process::id()));
    let _ = std::fs::create_dir_all(dir);
    let all = std::fs::File::create(&part).and_then(|mut f| {
        f.write_all(&head(key, w, h, px))?;
        f.write_all(px)
    });
    if all.and_then(|()| std::fs::rename(&part, &to)).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

impl KilnPictures for Pictures {
    fn picture(&self, file: &[u8], way: u64, make: &dyn Fn() -> Result<(u32, u32, Pixels), String>) -> Result<KilnPixels, String> {
        if file.len() < WORTH {
            return make().map(|(w, h, p)| (w, h, Arc::new(p)));
        }
        let key = sum(way, file);
        let live = |f: &mut dyn FnMut(&mut Live)| f(LIVE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default());
        let mut had = None;
        live(&mut |m| had = m.get(&key).and_then(|(w, h, p)| Some((*w, *h, p.upgrade()?))));
        if let Some(had) = had {
            return Ok(had);
        }
        let kept = read(&self.dir, key);
        let new = kept.is_none();
        let (w, h, p) = kept.map_or_else(make, Ok)?;
        let p = Arc::new(p);
        live(&mut |m| {
            m.retain(|_, x| x.2.strong_count() > 0);
            m.insert(key, (w, h, Arc::downgrade(&p)));
        });
        if new {
            self.new.lock().unwrap_or_else(|e| e.into_inner()).push((key, (w, h, p.clone())));
        } else {
            self.used.fetch_add((HEAD + p.len()) as u64, Ordering::Relaxed);
        }
        Ok((w, h, p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_picture_is_decoded_once_and_comes_back_as_it_was() {
        let d = std::env::temp_dir().join(format!("kiln-pictures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let dir = d.join("pictures");
        let s = Pictures::new(dir.clone());
        let file: Vec<u8> = (0..WORTH as u32 + 5).map(|i| ((i * 7) >> 3) as u8).collect();
        let px: Pixels = (0..5 * 3 * 4).collect();
        let made = Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            Ok((5, 3, px.clone()))
        };
        // each time a program of its own
        let get = |f: &[u8], way| Pictures::new(dir.clone()).picture(f, way, &make).ok().map(|(w, h, p)| (w, h, p.to_vec()));
        let want = Some((5, 3, px.clone()));
        // while it is held it is the same one, without the disk
        let one = s.picture(&file, 1024, &make).unwrap();
        let two = s.picture(&file, 1024, &make).unwrap();
        assert!(Arc::ptr_eq(&one.2, &two.2) && made.get() == 1);
        drop((one, two, s));
        // then from the disk
        assert_eq!((get(&file, 1024), made.get()), (want.clone(), 1));
        // made in another way, another file: another picture
        let mut other = file.clone();
        other[WORTH + 4] ^= 1;
        assert_eq!((get(&file, 16384), get(&other, 1024), made.get()), (want.clone(), want.clone(), 3));
        // cut, changed, or the file of another one: decoded again, and whole on the disk after it
        let (p, q) = (name(&dir, sum(1024, &file)), name(&dir, sum(1024, &other)));
        let whole = std::fs::read(&p).unwrap();
        let mut n = 3;
        let mut bad: Vec<Vec<u8>> = [0, 7, HEAD, whole.len() - 1].map(|n| whole[..n].to_vec()).into();
        bad.extend([0, 9, 20, 24, 28, 33, HEAD, whole.len() - 1].map(|i| {
            let mut w = whole.clone();
            w[i] ^= 4;
            w
        }));
        bad.push(std::fs::read(&q).unwrap());
        for b in bad {
            std::fs::write(&p, b).unwrap();
            n += 1;
            assert_eq!((get(&file, 1024), made.get()), (want.clone(), n));
            assert_eq!(std::fs::read(&p).unwrap(), whole);
        }
        // a small file is not worth it, and what cannot be decoded is not kept
        assert_eq!((get(&file[..90], 1024), made.get()), (want, n + 1));
        assert_eq!(Pictures::new(dir.clone()).picture(&file[1..], 1024, &|| Err("no".into())), Err("no".into()));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A scene with more pictures than the folder may hold decodes the rest each time, and writes nothing again.
    #[test]
    fn a_scene_over_the_limit_does_not_push_out_its_own() {
        let d = std::env::temp_dir().join(format!("kiln-pictures-most-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let files: Vec<Vec<u8>> = (0..5u8).map(|i| vec![i; WORTH]).collect();
        let one = (HEAD + 400) as u64;
        // which ones it decodes when they are asked for in this order; as the loader does it, all are held until the end
        let load = |order: [usize; 5]| {
            let made = Mutex::new(vec![]);
            let s = Pictures::at_most(d.clone(), 3 * one + 7);
            let held = order.map(|i| {
                s.picture(&files[i], 1024, &|| {
                    made.lock().unwrap().push(i);
                    Ok((10, 10, vec![i as u8; 400]))
                })
            });
            assert!(held.iter().zip(order).all(|(p, i)| p.as_ref().is_ok_and(|p| p.2[..] == [i as u8; 400])));
            drop((s, held));
            let mut made = made.into_inner().unwrap();
            made.sort();
            made
        };
        assert_eq!(load([0, 1, 2, 3, 4]), [0, 1, 2, 3, 4]);
        for order in [[0, 1, 2, 3, 4], [4, 3, 2, 1, 0], [3, 0, 4, 1, 2]] {
            assert_eq!(load(order), [3, 4]);
        }
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The same scene with and without the folder: the same pictures.
    #[test]
    fn a_scene_reads_the_same_with_kept_pictures() {
        use crate::{GltfOptions, GltfScene, SceneSource};
        let d = std::env::temp_dir().join(format!("kiln-pictures-scene-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // noise does not get small
        let mut x = 7u32;
        let noise: Vec<u8> = (0..1500 * 300 * 4)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8 | 1
            })
            .collect();
        std::fs::write(d.join("n.png"), crate::encode_png(1500, 300, &noise).unwrap()).unwrap();
        let text = "kiln 1\nscene a\nmat M base_tex=\"n.png\"\nmesh p plane size=1\nobj P mesh=p mat=M\ncam C pos=0,-3,1 rot=70,0,0\n";
        let scene = kiln_lang::parse(text).unwrap();
        let ex = kiln_io::export::export(&scene, &mut kiln_io::glb::Assets::new(&d)).unwrap();
        let load = |pictures: Option<PathBuf>| {
            let g = GltfScene::from_bytes("a", &ex.glb, &ex.extras, &GltfOptions { pictures, ..Default::default() }).unwrap();
            g.snapshot().scene.textures.iter().map(|t| format!("{t:?}")).collect::<Vec<_>>()
        };
        let plain = load(None);
        assert!(!plain.is_empty());
        let dir = d.join("kept");
        assert_eq!((load(Some(dir.clone())), std::fs::read_dir(&dir).unwrap().count()), (plain.clone(), 1));
        assert_eq!(load(Some(dir)), plain);
        std::fs::remove_dir_all(&d).unwrap();
    }
}

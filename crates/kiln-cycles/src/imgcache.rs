//! Asset images on disk: `file.glb#img:Name` is extracted once into a cache directory so renderers
//! that load images by path (standalone Cycles, the bridge for images no glTF material uses) can read it.
use kiln_io::glb::{resolve, Assets, Frag};
use kiln_ir::AssetRef;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Extracted-image cache.
pub struct ImageCache {
    pub dir: PathBuf,
    done: HashMap<(PathBuf, usize), PathBuf>,
}

impl ImageCache {
    /// Cache writing into `dir` (created on first use).
    ///
    /// ```
    /// let c = kiln_cycles::imgcache::ImageCache::new("/tmp/x");
    /// assert_eq!(c.dir, std::path::PathBuf::from("/tmp/x"));
    /// ```
    pub fn new(dir: impl Into<PathBuf>) -> ImageCache {
        ImageCache {
            dir: dir.into(),
            done: HashMap::new(),
        }
    }

    /// glTF image index of an `img:` reference.
    pub fn index(assets: &mut Assets, r: &AssetRef) -> Result<usize, String> {
        let a = assets.get(&r.file).map_err(|e| e.to_string())?;
        match resolve(&a.doc, &r.frag).map_err(|e| e.to_string())? {
            Frag::Img(i) => Ok(i),
            _ => Err(format!("{r} is not an image")),
        }
    }

    /// Path of the image file for `r` (plain image files are used in place).
    pub fn path(&mut self, assets: &mut Assets, r: &AssetRef) -> Result<PathBuf, String> {
        let lower = r.file.to_ascii_lowercase();
        if r.frag.is_empty() && !(lower.ends_with(".glb") || lower.ends_with(".gltf")) {
            return Ok(assets.path(&r.file));
        }
        let src = assets.path(&r.file);
        let i = Self::index(assets, r)?;
        if let Some(p) = self.done.get(&(src.clone(), i)) {
            return Ok(p.clone());
        }
        let a = assets.get(&r.file).map_err(|e| e.to_string())?;
        let (bytes, mime) = a.image(i).map_err(|e| e.to_string())?;
        let ext = match mime.as_str() {
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            _ => "png",
        };
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let stem = src
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let h = fnv(src.to_string_lossy().as_bytes());
        let p = self.dir.join(format!("{stem}-{h:08x}-img{i}.{ext}"));
        if std::fs::metadata(&p).map(|m| m.len() as usize).ok() != Some(bytes.len()) {
            write_atomic(&p, &bytes)?;
        }
        self.done.insert((src, i), p.clone());
        Ok(p)
    }
}

/// FNV-1a 32-bit (stable cache names).
///
/// ```
/// assert_eq!(kiln_cycles::imgcache::fnv(b""), 0x811c9dc5);
/// ```
pub fn fnv(b: &[u8]) -> u32 {
    b.iter().fold(0x811c9dc5u32, |h, x| {
        (h ^ *x as u32).wrapping_mul(0x01000193)
    })
}

/// Write a file via a temp name + rename (parallel renders never see half a file).
pub fn write_atomic(p: &Path, bytes: &[u8]) -> Result<(), String> {
    // two threads may write the same file at once
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = p.with_extension(format!("tmp{}_{n}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, p).map_err(|e| format!("{}: {e}", p.display()))
}

//! GLB/glTF reading: JSON-only fast path for import, full load (buffers) for mesh/clip/image data,
//! and `#fragment` resolution for asset references.
use crate::Error;
use gltf::Document;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::SystemTime;

const MAGIC: &[u8; 4] = b"glTF";
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// Split GLB bytes into (JSON chunk, optional BIN chunk). Plain `.gltf` JSON is returned as is.
///
/// ```
/// let (json, bin) = kiln_io::glb::split(br#"{"asset":{"version":"2.0"}}"#).unwrap();
/// assert!(json.starts_with(b"{") && bin.is_none());
/// ```
pub fn split(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>), Error> {
    if bytes.len() < 4 || &bytes[..4] != MAGIC {
        return Ok((bytes, None));
    }
    let bad = |m: &str| Error::Gltf(format!("bad GLB: {m}"));
    if bytes.len() < 20 {
        return Err(bad("truncated header"));
    }
    let total = (u32_at(bytes, 8) as usize).min(bytes.len());
    let (mut json, mut bin) = (None, None);
    let mut i = 12;
    while i + 8 <= total {
        let (len, ty) = (u32_at(bytes, i) as usize, u32_at(bytes, i + 4));
        let end = i + 8 + len;
        if end > total {
            return Err(bad("chunk past end"));
        }
        match ty {
            CHUNK_JSON if json.is_none() => json = Some(&bytes[i + 8..end]),
            CHUNK_BIN if bin.is_none() => bin = Some(&bytes[i + 8..end]),
            _ => {}
        }
        i = end;
    }
    Ok((json.ok_or_else(|| bad("no JSON chunk"))?, bin))
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> Error + '_ {
    move |e| Error::Io(path.display().to_string(), e.to_string())
}

/// Parse glTF JSON into a validated document.
///
/// ```
/// let d = kiln_io::glb::parse_json(br#"{"asset":{"version":"2.0"},"nodes":[{"name":"A"}]}"#).unwrap();
/// assert_eq!(d.nodes().count(), 1);
/// ```
pub fn parse_json(json: &[u8]) -> Result<Document, Error> {
    let fixed = sanitize(json)?;
    let root =
        gltf::json::deserialize::from_slice::<gltf::json::Root>(fixed.as_deref().unwrap_or(json))
            .map_err(|e| Error::Gltf(e.to_string()))?;
    Document::from_json(root).map_err(|e| Error::Gltf(format!("invalid glTF: {e:?}")))
}

/// Key in a material's `extras` where [`sanitize`] records the texture infos whose `texCoord` was
/// negative: `{ "<glTF key, e.g. baseColorTexture>": <original texCoord> }`.
pub const NEG_TEXCOORD: &str = "KILN_negative_texCoord";

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn has_neg_texcoord(j: &[u8]) -> bool {
    let k = b"\"texCoord\"";
    let mut i = 0;
    while let Some(p) = find(&j[i..], k) {
        i += p + k.len();
        let q = j[i..]
            .iter()
            .position(|c| !matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b':'))
            .map(|q| i + q);
        if q.is_some_and(|q| j[q] == b'-') {
            return true;
        }
    }
    false
}

fn fix_texcoords(
    v: &mut serde_json::Value,
    key: &str,
    neg: &mut serde_json::Map<String, serde_json::Value>,
) {
    match v {
        serde_json::Value::Object(o) => {
            if o.contains_key("index") {
                if let Some(tc) = o
                    .get("texCoord")
                    .and_then(|t| t.as_i64())
                    .filter(|t| *t < 0)
                {
                    o.insert("texCoord".into(), 0.into());
                    neg.insert(key.into(), tc.into());
                }
            }
            for (k, c) in o.iter_mut().filter(|(k, _)| k.as_str() != "extras") {
                fix_texcoords(c, k, neg);
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(|c| fix_texcoords(c, key, neg)),
        _ => {}
    }
}

/// Rewrite glTF JSON the `gltf` crate rejects but Kiln reads; `None` when nothing needs it.
/// - `EXT_texture_webp` textures without a core `source` (Blender's WebP export) take the WebP image
///   as their source, and the extension is no longer listed as required.
/// - A negative `texCoord` (Blender exports `-1` for Generated / Object texture coordinates) becomes
///   0; the original is kept in the material's extras under [`NEG_TEXCOORD`] and import reports it.
///
/// ```
/// let j = br#"{"asset":{"version":"2.0"},"extensionsRequired":["EXT_texture_webp"],"images":[{"uri":"a.webp"}],
///   "textures":[{"extensions":{"EXT_texture_webp":{"source":0}}}],
///   "materials":[{"name":"m","pbrMetallicRoughness":{"baseColorTexture":{"index":0,"texCoord":-1}}}]}"#;
/// let doc = kiln_io::glb::parse_json(j).unwrap();
/// assert_eq!(doc.textures().next().unwrap().source().index(), 0);
/// let m = doc.materials().next().unwrap();
/// assert_eq!(m.pbr_metallic_roughness().base_color_texture().unwrap().tex_coord(), 0);
/// assert!(m.extras().as_ref().unwrap().get().contains(r#""KILN_negative_texCoord":{"baseColorTexture":-1}"#));
/// assert!(kiln_io::glb::sanitize(br#"{"asset":{"version":"2.0"}}"#).unwrap().is_none());
/// ```
pub fn sanitize(json: &[u8]) -> Result<Option<Vec<u8>>, Error> {
    use serde_json::Value;
    if find(json, b"EXT_texture_webp").is_none() && !has_neg_texcoord(json) {
        return Ok(None);
    }
    let mut v: Value = serde_json::from_slice(json).map_err(|e| Error::Gltf(e.to_string()))?;
    let mut changed = false;
    // Kiln decodes WebP itself; the `gltf` crate refuses any required extension it does not know
    if let Some(r) = v
        .get_mut("extensionsRequired")
        .and_then(Value::as_array_mut)
    {
        let n = r.len();
        r.retain(|e| e != "EXT_texture_webp");
        changed |= r.len() != n;
    }
    if let Some(ts) = v.get_mut("textures").and_then(Value::as_array_mut) {
        for t in ts.iter_mut().filter_map(Value::as_object_mut) {
            if t.contains_key("source") {
                continue;
            }
            let src = t
                .get("extensions")
                .and_then(|e| e.get("EXT_texture_webp"))
                .and_then(|e| e.get("source"))
                .cloned();
            if let Some(s) = src {
                t.insert("source".into(), s);
                changed = true;
            }
        }
    }
    if let Some(ms) = v.get_mut("materials").and_then(Value::as_array_mut) {
        for m in ms {
            let mut neg = serde_json::Map::new();
            fix_texcoords(m, "", &mut neg);
            if neg.is_empty() {
                continue;
            }
            changed = true;
            let Some(o) = m.as_object_mut() else { continue };
            let ex = o
                .entry("extras")
                .or_insert_with(|| Value::Object(Default::default()));
            if let Some(ex) = ex.as_object_mut() {
                ex.insert(NEG_TEXCOORD.into(), Value::Object(neg));
            }
        }
    }
    Ok(changed.then(|| serde_json::to_vec(&v).expect("json")))
}

/// Read only the JSON part of a `.glb`/`.gltf` (no buffer data): the fast path used by import.
///
/// ```no_run
/// let doc = kiln_io::glb::read_doc(std::path::Path::new("scene.glb")).unwrap();
/// println!("{} nodes", doc.nodes().count());
/// ```
pub fn read_doc(path: &Path) -> Result<Document, Error> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(io(path))?;
    let mut head = [0u8; 20];
    let n = f.read(&mut head).map_err(io(path))?;
    if n == 20 && &head[..4] == MAGIC && u32_at(&head, 16) == CHUNK_JSON {
        let mut json = vec![0u8; u32_at(&head, 12) as usize];
        f.read_exact(&mut json).map_err(io(path))?;
        return parse_json(&json);
    }
    let mut all = head[..n].to_vec();
    f.read_to_end(&mut all).map_err(io(path))?;
    parse_json(split(&all)?.0)
}

/// A fully loaded glTF asset: document plus buffer bytes.
pub struct Asset {
    pub path: PathBuf,
    pub doc: Document,
    pub buffers: Vec<Vec<u8>>,
}

/// The file at `path`: who asks while another still has it open gets the same one, so that a big scene is in memory once
/// though several steps look at it, each with its own [`Assets`]. A file that has changed is read again.
fn shared(path: &Path) -> Result<Arc<Asset>, Error> {
    type Open = HashMap<PathBuf, (SystemTime, u64, Weak<Asset>)>;
    static OPEN: LazyLock<Mutex<Open>> = LazyLock::new(Mutex::default);
    let is = std::fs::metadata(path).and_then(|m| Ok((m.modified()?, m.len()))).ok();
    // a `.gltf` has its meshes in files of their own, which may change alone
    let is = is.filter(|_| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb")));
    let open = || OPEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, len)) = is {
        let has = open().get(path).filter(|f| (f.0, f.1) == (at, len)).and_then(|f| f.2.upgrade());
        if let Some(a) = has {
            return Ok(a);
        }
    }
    let a = Arc::new(Asset::open(path)?);
    if let Some((at, len)) = is {
        let mut o = open();
        o.retain(|_, f| f.2.strong_count() > 0);
        o.insert(path.to_path_buf(), (at, len, Arc::downgrade(&a)));
    }
    Ok(a)
}

impl Asset {
    /// Load a `.glb`/`.gltf` and its buffers (GLB BIN chunk, external files, base64 data URIs).
    ///
    /// ```no_run
    /// let a = kiln_io::glb::Asset::open(std::path::Path::new("scene.glb")).unwrap();
    /// assert_eq!(a.buffers.len(), a.doc.buffers().count());
    /// ```
    pub fn open(path: &Path) -> Result<Asset, Error> {
        let bytes = std::fs::read(path).map_err(io(path))?;
        let (json, bin) = split(&bytes)?;
        let doc = parse_json(json)?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let mut buffers = Vec::new();
        for b in doc.buffers() {
            let data = match b.source() {
                gltf::buffer::Source::Bin => bin
                    .ok_or_else(|| Error::Gltf("GLB has no BIN chunk".into()))?
                    .to_vec(),
                gltf::buffer::Source::Uri(uri) => read_uri(dir, uri)?,
            };
            if data.len() < b.length() {
                return Err(Error::Gltf(format!(
                    "buffer {} is {} bytes, needs {}",
                    b.index(),
                    data.len(),
                    b.length()
                )));
            }
            buffers.push(data);
        }
        Ok(Asset {
            path: path.to_path_buf(),
            doc,
            buffers,
        })
    }

    /// Raw bytes and MIME type of image `i` (embedded or external).
    ///
    /// ```no_run
    /// let a = kiln_io::glb::Asset::open(std::path::Path::new("scene.glb")).unwrap();
    /// let (bytes, mime) = a.image(0).unwrap();
    /// assert!(!bytes.is_empty() && mime.starts_with("image/"));
    /// ```
    pub fn image(&self, i: usize) -> Result<(Vec<u8>, String), Error> {
        let img = self
            .doc
            .images()
            .nth(i)
            .ok_or_else(|| Error::Ref(format!("no image {i}")))?;
        match img.source() {
            gltf::image::Source::View { view, mime_type } => {
                let b = &self.buffers[view.buffer().index()];
                Ok((
                    b[view.offset()..view.offset() + view.length()].to_vec(),
                    mime_type.to_string(),
                ))
            }
            gltf::image::Source::Uri { uri, mime_type } => {
                let dir = self.path.parent().unwrap_or(Path::new("."));
                let mime = mime_type
                    .map(str::to_string)
                    .unwrap_or_else(|| mime_of(uri).to_string());
                Ok((read_uri(dir, uri)?, mime))
            }
        }
    }
}

/// MIME type from a file extension (`image/png` unless `.jpg`/`.jpeg`/`.webp`/`.ktx2`).
///
/// ```
/// assert_eq!(kiln_io::glb::mime_of("a/b.JPG"), "image/jpeg");
/// ```
pub fn mime_of(path: &str) -> &'static str {
    let l = path.to_ascii_lowercase();
    if l.ends_with(".jpg") || l.ends_with(".jpeg") {
        "image/jpeg"
    } else if l.ends_with(".webp") {
        "image/webp"
    } else if l.ends_with(".ktx2") {
        "image/ktx2"
    } else {
        "image/png"
    }
}

fn read_uri(dir: &Path, uri: &str) -> Result<Vec<u8>, Error> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (_, data) = rest
            .split_once(";base64,")
            .ok_or_else(|| Error::Gltf("unsupported data URI".into()))?;
        return base64(data).ok_or_else(|| Error::Gltf("bad base64 data URI".into()));
    }
    let p = dir.join(percent_decode(uri));
    std::fs::read(&p).map_err(io(&p))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Standard base64 decoder (padding optional).
///
/// ```
/// assert_eq!(kiln_io::glb::base64("aGk=").unwrap(), b"hi");
/// ```
pub fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Standard base64 encoder.
///
/// ```
/// assert_eq!(kiln_io::glb::base64_encode(b"hi"), "aGk=");
/// ```
pub fn base64_encode(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= c.len() {
                s.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// What an asset `#fragment` points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frag {
    Node(usize),
    Mesh(usize),
    Anim(usize),
    Skin(usize),
    Img(usize),
}

/// Resolve a fragment: `Node`, `@3` (node index), `mesh:Name`, `mesh:@0`, `anim:..`, `skin:..`, `img:..`.
///
/// ```
/// use kiln_io::glb::*;
/// let d = parse_json(br#"{"asset":{"version":"2.0"},"nodes":[{"name":"A"},{"name":"B"}]}"#).unwrap();
/// assert_eq!(resolve(&d, "B").unwrap(), Frag::Node(1));
/// assert_eq!(resolve(&d, "node:@0").unwrap(), Frag::Node(0));
/// assert!(resolve(&d, "mesh:X").is_err());
/// ```
pub fn resolve(doc: &Document, frag: &str) -> Result<Frag, Error> {
    let (kind, key) = match frag.split_once(':') {
        Some((k @ ("node" | "mesh" | "anim" | "skin" | "img"), rest)) => (k, rest),
        _ => ("node", frag),
    };
    let names: Vec<Option<&str>> = match kind {
        "node" => doc.nodes().map(|n| n.name()).collect(),
        "mesh" => doc.meshes().map(|n| n.name()).collect(),
        "anim" => doc.animations().map(|n| n.name()).collect(),
        "skin" => doc.skins().map(|n| n.name()).collect(),
        _ => doc.images().map(|n| n.name()).collect(),
    };
    let idx = match key.strip_prefix('@').and_then(|s| s.parse::<usize>().ok()) {
        Some(i) if i < names.len() => Some(i),
        Some(_) => None,
        None => names.iter().position(|n| *n == Some(key)),
    };
    let i = idx.ok_or_else(|| Error::Ref(format!("no {kind} '{key}' in asset")))?;
    Ok(match kind {
        "node" => Frag::Node(i),
        "mesh" => Frag::Mesh(i),
        "anim" => Frag::Anim(i),
        "skin" => Frag::Skin(i),
        _ => Frag::Img(i),
    })
}

fn has_kind_prefix(n: &str) -> bool {
    matches!(
        n.split_once(':'),
        Some(("node" | "mesh" | "anim" | "skin" | "img", _))
    )
}

/// Fragment for item `i` with an optional name: the name when it is unique among `names`, else `@i`.
pub(crate) fn frag_for(prefix: &str, i: usize, names: &[Option<&str>]) -> String {
    let p = if prefix.is_empty() {
        String::new()
    } else {
        format!("{prefix}:")
    };
    match names[i] {
        Some(n)
            if !n.is_empty()
                && !n.starts_with('@')
                && !(prefix.is_empty() && has_kind_prefix(n))
                && names.iter().filter(|x| **x == Some(n)).count() == 1 =>
        {
            format!("{p}{n}")
        }
        _ => format!("{p}@{i}"),
    }
}

/// Lexically normalise a path (`a/b/../c` -> `a/c`), keeping leading `..` of relative paths.
///
/// ```
/// assert_eq!(kiln_io::glb::normalize("/x/a/b/../../c/./d"), "/x/c/d");
/// assert_eq!(kiln_io::glb::normalize("../a/../../b"), "../../b");
/// ```
pub fn normalize(p: &str) -> String {
    let path = Path::new(p);
    let mut out: Vec<Component> = Vec::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.last() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir) => {}
                _ => out.push(c),
            },
            _ => out.push(c),
        }
    }
    let pb: PathBuf = out.iter().collect();
    let s = pb.to_string_lossy().into_owned();
    if s.is_empty() {
        ".".into()
    } else {
        s
    }
}

/// Path of `target` relative to directory `base` (both made absolute against the cwd and normalised).
///
/// ```
/// assert_eq!(kiln_io::glb::relative("/a/b/c.glb", "/a/d"), "../b/c.glb");
/// assert_eq!(kiln_io::glb::relative("/a/b/c.glb", "/a/b"), "c.glb");
/// ```
pub fn relative(target: &str, base: &str) -> String {
    let abs = |p: &str| {
        let pb = Path::new(p);
        if pb.is_absolute() {
            normalize(p)
        } else {
            let cwd = std::env::current_dir().unwrap_or_default();
            normalize(&cwd.join(pb).to_string_lossy())
        }
    };
    let (t, b) = (abs(target), abs(base));
    let tc: Vec<&str> = t.split('/').filter(|s| !s.is_empty()).collect();
    let bc: Vec<&str> = b.split('/').filter(|s| !s.is_empty()).collect();
    let common = tc.iter().zip(&bc).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<&str> = vec![".."; bc.len() - common];
    parts.extend(&tc[common..]);
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}

/// Cache of fully loaded assets, keyed by resolved path.
#[derive(Default)]
pub struct Assets {
    /// Directory that relative `AssetRef::file` paths are resolved against (the `.kiln` file's dir).
    pub base: PathBuf,
    /// First and last frame the scene is lowered for; `None` = its whole timeline ([`crate::code::lowered`]).
    pub frames: Option<(i32, i32)>,
    /// What looks at the scene does not wait for a long simulation ([`crate::stage::Stage::waits`]).
    pub quick: bool,
    /// [`crate::export::export`] for a renderer: draw with detail levels that err at most this many pixels (0 = as it
    /// is), if the scene draws at least so many triangles.
    pub levels: Option<(f32, usize)>,
    /// What they saved, after the export.
    pub leveled: Option<kiln_geo::lod::Report>,
    /// The cells of the scene's `smoke` lines, after [`crate::phys::lowered_all`] and [`crate::export::export`].
    pub gas: Vec<crate::gas::Gas>,
    /// The surfaces of its `liquid` lines, likewise.
    pub liquid: Vec<crate::liquid::Flow>,
    /// Liquids that are poured already: a scene posed for one frame at a time gets these and none is simulated.
    pub poured: Vec<crate::liquid::Flow>,
    /// Where the things that bones hold and constraints move are in the world on every frame of the timeline, for the walls of
    /// a liquid: this crate only knows keys and parents.
    pub places: std::sync::Arc<HashMap<kiln_ir::Id, Vec<kiln_ir::math::Mat4>>>,
    /// The film of `world pano=`, after [`crate::export::export`].
    pub reel: Option<crate::pano::Reel>,
    /// Meshes of files as [`crate::fit`] held them against the cameras, by reference.
    pub(crate) measured: HashMap<String, Arc<Vec<crate::fit::Part>>>,
    /// And as they were read for it: the export takes them.
    pub(crate) meshes: HashMap<String, kiln_ir::MeshData>,
    /// For a first load: a renderer lets the files go ([`Assets::keep`]) as soon as the scene is made from them.
    pub once: bool,
    map: HashMap<PathBuf, Arc<Asset>>,
    /// Every file asked for, as it was when it was first asked for.
    seen: Mutex<HashMap<PathBuf, Option<Stamp>>>,
}

/// Size and time of change of a file.
type Stamp = (u64, Option<SystemTime>);

fn stamp(p: &Path) -> Option<Stamp> {
    std::fs::metadata(p).ok().map(|m| (m.len(), m.modified().ok()))
}

/// Remember what `p` is, the first time it is asked for.
fn see(seen: &Mutex<HashMap<PathBuf, Option<Stamp>>>, p: &Path) {
    let held = || seen.lock().unwrap_or_else(|e| e.into_inner());
    if !held().contains_key(p) {
        let now = stamp(p);
        held().entry(p.to_path_buf()).or_insert(now);
    }
}

/// Read an asset; the files a `.gltf` names are remembered too.
fn read_in(seen: &Mutex<HashMap<PathBuf, Option<Stamp>>>, p: &Path) -> Result<Arc<Asset>, Error> {
    see(seen, p);
    let a = shared(p)?;
    let buffers = a.doc.buffers().filter_map(|b| match b.source() {
        gltf::buffer::Source::Uri(u) => Some(u),
        gltf::buffer::Source::Bin => None,
    });
    let images = a.doc.images().filter_map(|i| match i.source() {
        gltf::image::Source::Uri { uri, .. } => Some(uri),
        gltf::image::Source::View { .. } => None,
    });
    for uri in buffers.chain(images).filter(|u| !u.starts_with("data:")) {
        see(seen, &p.with_file_name("").join(percent_decode(uri)));
    }
    Ok(a)
}

impl Assets {
    /// New cache resolving relative paths against `base`.
    ///
    /// ```
    /// let a = kiln_io::glb::Assets::new("scenes");
    /// assert_eq!(a.path("x.glb"), std::path::PathBuf::from("scenes/x.glb"));
    /// ```
    pub fn new(base: impl Into<PathBuf>) -> Assets {
        Assets {
            base: base.into(),
            frames: None,
            quick: false,
            levels: None,
            leveled: None,
            gas: vec![],
            liquid: vec![],
            poured: vec![],
            places: Default::default(),
            reel: None,
            measured: HashMap::new(),
            meshes: HashMap::new(),
            once: false,
            map: HashMap::new(),
            seen: Mutex::default(),
        }
    }

    /// [`Assets::new`] for a look at the scene that does not wait for a long simulation.
    pub fn quick(base: impl Into<PathBuf>) -> Assets {
        Assets { quick: true, ..Assets::new(base) }
    }

    /// Resolved filesystem path of an asset file reference.
    pub fn path(&self, file: &str) -> PathBuf {
        let p = self.base.join(file); // an absolute one stays as it is
        see(&self.seen, &p);
        p
    }

    /// Whether every file asked for so far ([`Assets::path`], [`Assets::get`]) is still the same one on the disk: then
    /// what was made of them holds.
    ///
    /// ```
    /// let d = std::env::temp_dir().join(format!("kiln-same-{}", std::process::id()));
    /// std::fs::create_dir_all(&d).unwrap();
    /// std::fs::write(d.join("a.png"), "1").unwrap();
    /// let a = kiln_io::glb::Assets::new(&d);
    /// a.path("a.png");
    /// a.path("b.png"); // not there yet
    /// assert!(a.unchanged());
    /// std::fs::write(d.join("b.png"), "1").unwrap();
    /// assert!(!a.unchanged());
    /// # std::fs::remove_dir_all(&d).unwrap();
    /// ```
    pub fn unchanged(&self) -> bool {
        let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        seen.iter().all(|(p, was)| stamp(p) == *was)
    }

    /// Load (once) and return an asset.
    ///
    /// ```no_run
    /// let mut a = kiln_io::glb::Assets::new(".");
    /// let n = a.get("scene.glb").unwrap().doc.meshes().count();
    /// ```
    pub fn get(&mut self, file: &str) -> Result<&Asset, Error> {
        let p = self.path(file);
        if !self.map.contains_key(&p) {
            let a = read_in(&self.seen, &p)?;
            self.map.insert(p.clone(), a);
        }
        Ok(&self.map[&p])
    }

    /// Open these files at the same time, so that [`Assets::get`] has them. One that cannot be read is left to `get`,
    /// which says why.
    ///
    /// ```
    /// let mut a = kiln_io::glb::Assets::new(".");
    /// a.open(&["none.glb", "none2.glb"]);
    /// assert!(a.held("none.glb").is_none() && a.get("none.glb").is_err());
    /// ```
    pub fn open(&mut self, files: &[&str]) {
        let mut todo: Vec<PathBuf> = files.iter().map(|f| self.base.join(f)).filter(|p| !self.map.contains_key(p)).collect();
        todo.sort_unstable();
        todo.dedup();
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(todo.len());
        if cores < 2 {
            return;
        }
        let (seen, next) = (&self.seen, Mutex::new(todo.into_iter()));
        let one = || {
            let mut got = vec![];
            loop {
                let Some(p) = next.lock().unwrap_or_else(|e| e.into_inner()).next() else { break got };
                if let Ok(a) = read_in(seen, &p) {
                    got.push((p, a));
                }
            }
        };
        let got: Vec<_> = std::thread::scope(|s| {
            let all: Vec<_> = (0..cores).map(|_| s.spawn(one)).collect();
            all.into_iter().flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
        });
        self.map.extend(got);
    }

    /// The asset, if it is loaded already.
    pub fn held(&self, file: &str) -> Option<&Asset> {
        self.map.get(&self.base.join(file)).map(|a| &**a)
    }

    /// Let every file go but `files`, once what is in them has been taken over; [`Assets::get`] opens one again when it is
    /// asked for.
    ///
    /// ```
    /// let mut a = kiln_io::glb::Assets::new(".");
    /// a.keep(["walk.glb"]);
    /// assert!(a.get("no.glb").is_err());
    /// ```
    pub fn keep<'a>(&mut self, files: impl IntoIterator<Item = &'a str>) {
        let paths: Vec<PathBuf> = files.into_iter().map(|f| self.path(f)).collect();
        self.map.retain(|p, _| paths.contains(p));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two who look at a file at once have one copy of it; when nobody has it any more, or it has changed, it is read again.
    #[test]
    fn a_file_is_in_memory_once() {
        let dir = std::env::temp_dir().join(format!("kiln-shared-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str| {
            let json = format!(r#"{{"asset":{{"version":"2.0"}},"meshes":[],"nodes":[{{"name":"{name}"}}]}}"#);
            let json = format!("{json:<width$}", width = json.len().next_multiple_of(4));
            let head = [0x4654_6C67, 2, 20 + json.len() as u32, json.len() as u32, 0x4E4F_534A];
            let mut b: Vec<u8> = head.iter().flat_map(|x| x.to_le_bytes()).collect();
            b.extend(json.as_bytes());
            std::fs::write(dir.join("a.glb"), b).unwrap();
        };
        file("One");
        let (mut a, mut b) = (Assets::new(&dir), Assets::new(&dir));
        let at = |a: &mut Assets| a.get("a.glb").unwrap() as *const Asset;
        assert_eq!(at(&mut a), at(&mut b));
        file("Another");
        let name = |a: &mut Assets| a.get("a.glb").unwrap().doc.nodes().next().unwrap().name().unwrap().to_string();
        assert_eq!((name(&mut a), name(&mut Assets::new(&dir))), ("One".into(), "Another".into()));
        a.keep(["a.glb"]);
        assert_eq!(name(&mut a), "One");
        a.keep([]);
        assert_eq!(name(&mut a), "Another");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn glb_split_roundtrip() {
        let json = br#"{"asset":{"version":"2.0"}}  "#;
        let mut g = b"glTF".to_vec();
        g.extend(2u32.to_le_bytes());
        g.extend((12 + 8 + json.len() as u32 + 8 + 4).to_le_bytes());
        g.extend((json.len() as u32).to_le_bytes());
        g.extend(CHUNK_JSON.to_le_bytes());
        g.extend(json);
        g.extend(4u32.to_le_bytes());
        g.extend(CHUNK_BIN.to_le_bytes());
        g.extend([1, 2, 3, 4]);
        let (j, b) = split(&g).unwrap();
        assert_eq!(j, json);
        assert_eq!(b.unwrap(), &[1, 2, 3, 4]);
        assert!(parse_json(j).is_ok());
        assert_eq!(base64(&base64_encode(b"kiln!")).unwrap(), b"kiln!");
        assert_eq!(percent_decode("a%20b.png"), "a b.png");
        assert_eq!(frag_for("mesh", 1, &[Some("A"), Some("A")]), "mesh:@1");
        assert_eq!(frag_for("", 0, &[Some("A"), Some("B")]), "A");
        assert_eq!(frag_for("", 0, &[Some("rig:Hips")]), "rig:Hips");
        assert_eq!(frag_for("", 0, &[Some("mesh:X")]), "@0");
    }
}

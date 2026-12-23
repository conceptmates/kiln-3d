//! CC0 asset library: Poly Haven models (glTF), PBR textures (diff/arm/nor_gl and the height) and HDRIs (EXR).
//!
//! - `inspect what=assets sel=sofa` searches the catalog (`sel=hdri sunset`, `sel=sofa,rug,lamp`).
//! - edit `add asset=polyhaven:<id> at=x,y on=Obj rot=0,0,90` brings a model in at real-world
//!   scale, its bottom on the floor (z=0), on `at`'s z, or on `on=`'s surface, under one parent
//!   object; `mat M tex=polyhaven:<id> [tex_repeat=N]` sets the PBR maps; `world
//!   hdri=polyhaven:<id>` the environment. `@2k` after the id picks a size.
//! - Files land once in a shared cache (`KILN_ASSETS_DIR`, else `$XDG_CACHE_HOME|~/.cache/kiln/assets`)
//!   and are hard-linked (copied across file systems) into the project's
//!   `assets/polyhaven/<id>_<res>/` with a `CREDIT.txt`; `PROJECT.kiln.md` lists the credits of the
//!   assets the scene uses.
//! - Safety: only https URLs on Poly Haven's API/CDN hosts, only image / EXR / HDR / glTF / bin
//!   files, size checked against the API's size and a cap, magic bytes checked, nothing executed.
//!   `curl` with connect and total timeouts does the transfer, so offline fails in seconds.
//!   `KILN_ASSETS_NET=off` turns downloads off (cached assets still work).
use crate::out::ToolError;
use crate::web::{curl_said, lost, tries, Miss, TRIES, WAIT};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Hosts files may come from.
pub const HOSTS: &[&str] = &["api.polyhaven.com", "dl.polyhaven.org", "cdn.polyhaven.com"];
const API: &str = "https://api.polyhaven.com";
/// Largest single file (a 4k EXR is ~25-90 MB).
const MAX_FILE: u64 = 160 << 20;
/// Largest model (all its files).
const MAX_MODEL: u64 = 200 << 20;
const PREFIX: &str = "polyhaven:";

/// How files are fetched.
#[derive(Clone, Debug)]
pub enum Net {
    /// `curl` over https.
    Curl,
    /// Tests: `https://<host>/<path>` is read from `<dir>/<host>/<path>` (no network).
    Fixture(PathBuf),
    /// Tests: links (`crate::web`) go to a server on this computer, and `names` says where each name leads.
    Local {
        at: std::net::SocketAddr,
        names: Vec<(String, std::net::IpAddr)>,
    },
    /// Downloads off: cached files only.
    Off,
}

/// The library: a shared cache and a way to fetch.
#[derive(Clone, Debug)]
pub struct Lib {
    pub cache: PathBuf,
    pub net: Net,
}

/// Asset kinds, as the API names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Model,
    Texture,
    Hdri,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Model, Kind::Texture, Kind::Hdri];
    fn api(self) -> &'static str {
        match self {
            Kind::Model => "models",
            Kind::Texture => "textures",
            Kind::Hdri => "hdris",
        }
    }
    fn word(self) -> &'static str {
        match self {
            Kind::Model => "model",
            Kind::Texture => "texture",
            Kind::Hdri => "hdri",
        }
    }
    fn sizes(self) -> (&'static [&'static str], &'static str) {
        match self {
            Kind::Model => (&["1k", "2k", "4k"], "1k"),
            Kind::Texture => (&["1k", "2k", "4k"], "2k"),
            Kind::Hdri => (&["1k", "2k", "4k", "8k"], "2k"),
        }
    }
}

/// What a fetch put into the project.
#[derive(Clone, Debug, Default)]
pub struct Fetched {
    pub id: String,
    pub res: String,
    /// Main file (model glTF, HDRI EXR), relative to the project dir.
    pub main: String,
    /// Texture maps by slot (`base`, `mr`, `normal`, `height`), relative to the project dir.
    pub maps: Vec<(&'static str, String)>,
    /// Bytes downloaded now (0: all cached).
    pub new_bytes: u64,
    pub name: String,
    /// Real-world size in metres (models: x,y,z; textures: tile w,h).
    pub dims: Vec<f32>,
    /// The texture has a metal map.
    pub metal: bool,
    /// How deep the `height` map is, as a share of its width (fitted to the normal map).
    pub relief: f32,
    /// It came with a height map that shows something else than its normal map: left out.
    pub misfit: bool,
    /// So rough that its hollows swallow the shine ([`crate::relief::DULL`]).
    pub dull: bool,
    /// The colour map is one of several dyes of the same cloth or leather.
    pub dyed: bool,
    /// Poly Haven's categories (`plants`, `books`, ..).
    pub cats: Vec<String>,
}

fn err(msg: impl Into<String>, hint: impl Into<String>) -> ToolError {
    ToolError::new("E_ASSET", msg, hint)
}

/// `polyhaven:<id>[@res]` -> (id, res).
///
/// ```
/// use kiln_mcp::assets::parse_ref;
/// assert_eq!(parse_ref("polyhaven:sofa_02@2k").unwrap(), ("sofa_02".into(), Some("2k".into())));
/// assert_eq!(parse_ref("\"polyhaven:wood_floor\"").unwrap(), ("wood_floor".into(), None));
/// assert!(parse_ref("sketchfab:x").is_err() && parse_ref("polyhaven:../x").is_err());
/// ```
pub fn parse_ref(v: &str) -> Result<(String, Option<String>), ToolError> {
    let v = v.trim_matches('"');
    let Some(r) = v.strip_prefix(PREFIX) else {
        return Err(err(
            format!("'{v}' is not a library asset"),
            "polyhaven:<id> (inspect what=assets sel=<words> finds ids)",
        ));
    };
    let (id, res) = match r.split_once(['@', ':']) {
        Some((i, s)) => (i, Some(s.to_ascii_lowercase())),
        None => (r, None),
    };
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(err(format!("bad asset id '{id}'"), "ids are like sofa_02"));
    }
    Ok((id.to_string(), res))
}

impl Lib {
    /// From the environment (see the module doc).
    pub fn from_env() -> Lib {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let cache = match std::env::var_os("KILN_ASSETS_DIR") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ => std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| home.map(|h| h.join(".cache")))
                .unwrap_or_else(std::env::temp_dir)
                .join("kiln/assets"),
        };
        let net = match (
            std::env::var_os("KILN_ASSETS_FIXTURE"),
            std::env::var("KILN_ASSETS_NET").as_deref(),
        ) {
            (Some(f), _) if !f.is_empty() => Net::Fixture(PathBuf::from(f)),
            (_, Ok("off" | "0")) => Net::Off,
            _ => Net::Curl,
        };
        Lib { cache, net }
    }

    /// Tests: files from `fixture/<host>/<path>`, cache in `cache`.
    pub fn fixture(fixture: &Path, cache: &Path) -> Lib {
        Lib {
            cache: cache.to_path_buf(),
            net: Net::Fixture(fixture.to_path_buf()),
        }
    }

    fn root(&self) -> PathBuf {
        self.cache.join("polyhaven")
    }

    /// Download `url` to `dest` (atomic rename), at most `max` bytes, checked by extension.
    fn get(&self, url: &str, dest: &Path, max: u64) -> Result<u64, ToolError> {
        host_ok(url)?;
        let ext = ext_of(url)?;
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d)
                .map_err(|e| err(format!("{}: {e}", d.display()), "check KILN_ASSETS_DIR"))?;
        }
        let part = dest.with_extension(format!("{ext}.part"));
        match &self.net {
            Net::Off | Net::Local { .. } => {
                return Err(err(
                    format!("{url} is not cached and downloads are off"),
                    "unset KILN_ASSETS_NET=off, or pick a cached asset",
                ))
            }
            Net::Fixture(dir) => {
                let (host, path) = url
                    .trim_start_matches("https://")
                    .split_once('/')
                    .unwrap_or((url, ""));
                let src = dir.join(host).join(decode(path));
                let b = std::fs::read(&src)
                    .map_err(|_| err(format!("offline: {url} not reachable"), "fixture miss"))?;
                if b.len() as u64 > max {
                    return Err(err(format!("{url}: larger than {} MB", max >> 20), ""));
                }
                std::fs::write(&part, b).map_err(|e| err(e.to_string(), ""))?;
            }
            Net::Curl => {
                let host = url[8..].split(['/', '?']).next().unwrap_or("");
                // an older copy of it does: no waiting
                let most = if dest.is_file() { 1 } else { TRIES };
                let o = tries(host, most, WAIT, "assets that are here already still work", |_| {
                    let o = std::process::Command::new("curl")
                        .args(["-sS", "-f", "-L", "--max-redirs", "3"])
                        .args(["--proto", "=https", "--proto-redir", "=https"])
                        .args(["--connect-timeout", "8", "--max-time", "300"])
                        .args(["--max-filesize", &max.to_string()])
                        .args(["-A", "kiln-mcp", "-w", "%{content_type}\n%{url_effective}"])
                        .arg("-o")
                        .arg(&part)
                        .arg(url)
                        .output()
                        .map_err(|e| err(format!("curl: {e}"), "asset downloads need curl on PATH"))?;
                    if o.status.success() {
                        return Ok(o);
                    }
                    let _ = std::fs::remove_file(&part);
                    let why = curl_said(&String::from_utf8_lossy(&o.stderr));
                    if lost(o.status.code()) {
                        return Err(Miss::Lost(why));
                    }
                    Err(err(format!("{url}: {why}"), "the file is missing or too large").into())
                })?;
                let w = String::from_utf8_lossy(&o.stdout).to_string();
                let mut l = w.lines();
                let ct = l.next().unwrap_or("").to_ascii_lowercase();
                let eff = l.next().unwrap_or(url);
                if let Err(e) = host_ok(eff).and_then(|_| ctype_ok(&ct, &ext, url)) {
                    let _ = std::fs::remove_file(&part);
                    return Err(e);
                }
            }
        }
        let n = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        let head = std::fs::read(&part)
            .map(|b| b[..b.len().min(64)].to_vec())
            .unwrap_or_default();
        if n > max || !magic_ok(&ext, &head) {
            let _ = std::fs::remove_file(&part);
            return Err(err(
                format!("{url}: not a .{ext} file ({n} bytes)"),
                "refused; nothing was kept",
            ));
        }
        std::fs::rename(&part, dest).map_err(|e| err(e.to_string(), ""))?;
        Ok(n)
    }

    /// A JSON document from the API, cached `ttl` (a stale copy is used when offline).
    fn json(&self, url: &str, at: &Path, ttl: Duration) -> Result<Value, ToolError> {
        let fresh = std::fs::metadata(at)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age < ttl);
        if !fresh {
            if let Err(e) = self.get(url, at, 16 << 20) {
                if !at.is_file() {
                    return Err(e);
                }
            }
        }
        let b = std::fs::read(at).map_err(|e| err(e.to_string(), ""))?;
        serde_json::from_slice(&b).map_err(|e| err(format!("{url}: bad JSON {e}"), ""))
    }

    /// The catalog of one kind (`/assets?t=...`, cached 7 days).
    pub fn catalog(&self, k: Kind) -> Result<Map<String, Value>, ToolError> {
        let v = self.json(
            &format!("{API}/assets?t={}", k.api()),
            &self.root().join(format!("assets_{}.json", k.api())),
            Duration::from_secs(7 * 86400),
        )?;
        match v {
            Value::Object(m) => Ok(m),
            _ => Err(err("catalog is not an object", "")),
        }
    }

    /// Can Kiln load this model? A few Poly Haven sets come only as .blend/.fbx/.usd (their shader
    /// has no glTF form); the catalogue does not say which, so they are named here, and a model
    /// whose file list was read once is judged by it.
    fn loads(&self, id: &str) -> bool {
        const NO_GLTF: [&str; 1] = ["decorative_book_set_01"];
        if NO_GLTF.contains(&id) {
            return false;
        }
        std::fs::read(self.root().join(id).join("files.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_none_or(|f| f.get("gltf").is_some())
    }

    /// Up to three other models of the same shelf (Poly Haven's `category`), the most used first.
    fn siblings(&self, id: &str, cat: &Map<String, Value>) -> Vec<String> {
        let of = |a: &Value| {
            a.get("category")
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        let Some(c) = cat.get(id).and_then(of) else {
            return vec![];
        };
        let mut v: Vec<(i64, &String)> = cat
            .iter()
            .filter(|(i, a)| *i != id && of(a).as_ref() == Some(&c) && self.loads(i))
            .map(|(i, a)| {
                let n = a.get("download_count").and_then(Value::as_i64);
                (-n.unwrap_or(0), i)
            })
            .collect();
        v.sort();
        v.into_iter().take(3).map(|x| x.1.clone()).collect()
    }

    /// `inspect what=assets sel=...`.
    pub fn search(&self, q: &str) -> String {
        let q = q.trim();
        let usage = "use: edit `add asset=<id> at=x,y on=Obj rot=0,0,90` (real size, bottom on the floor/on=), `mat M tex=<id> [tex_repeat=N]`, `world hdri=<id>`; <id>@4k picks a size. CC0; credits go to PROJECT.kiln.md";
        if q.is_empty() {
            return format!("Poly Haven CC0 library: inspect what=assets sel=<words> (sel=hdri sunset; sel=sofa,rug,lamp)\n{usage}");
        }
        let qs: Vec<&str> = q
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let top = if qs.len() > 1 { 3 } else { 8 };
        let mut cats: Vec<(Kind, Map<String, Value>)> = vec![];
        for k in Kind::ALL {
            match self.catalog(k) {
                Ok(m) => cats.push((k, m)),
                Err(e) => return e.to_string(),
            }
        }
        let mut out = vec![];
        for q in qs {
            let words: Vec<String> = q
                .split(|c: char| c.is_whitespace() || c == '_')
                .filter(|w| !w.is_empty())
                .map(|w| w.to_ascii_lowercase())
                .collect();
            let want = |k: Kind| {
                let kw: Vec<&String> = words.iter().filter(|w| kind_word(w).is_some()).collect();
                kw.is_empty() || kw.iter().any(|w| kind_word(w) == Some(k))
            };
            let terms: Vec<&String> = words.iter().filter(|w| kind_word(w).is_none()).collect();
            let mut hits: Vec<(i64, i64, Kind, &String, &Value)> = vec![];
            for (k, m) in &cats {
                if !want(*k) {
                    continue;
                }
                for (id, a) in m {
                    let Some(sc) = score(id, a, &terms) else {
                        continue;
                    };
                    let dl = a.get("download_count").and_then(Value::as_i64).unwrap_or(0);
                    hits.push((sc, dl, *k, id, a));
                }
            }
            hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.3.cmp(b.3)));
            if hits.is_empty() {
                let here = crate::parts::named(q);
                let hint = here.unwrap_or("try a broader word".into());
                out.push(format!("{q}: no match in the CC0 library; {hint}"));
            }
            let ok = |h: &(i64, i64, Kind, &String, &Value)| h.2 != Kind::Model || self.loads(h.3);
            for (_, _, k, id, a) in hits.into_iter().filter(ok).take(top) {
                out.push(line(id, k, a));
            }
        }
        out.push(usage.into());
        out.join("\n")
    }

    /// Fetch one asset into the project (`dir/assets/polyhaven/<id>_<res>/`).
    pub fn fetch(&self, k: Kind, rf: &str, dir: &Path) -> Result<Fetched, ToolError> {
        let (id, res) = parse_ref(rf)?;
        let (sizes, def) = k.sizes();
        let res = res.unwrap_or_else(|| def.to_string());
        if !sizes.contains(&res.as_str()) {
            return Err(err(
                format!("{id}@{res}: size not offered for a {}", k.word()),
                format!("sizes: {}", sizes.join(" ")),
            ));
        }
        let cat = self.catalog(k)?;
        let Some(a) = cat.get(&id) else {
            let other = Kind::ALL
                .into_iter()
                .filter(|o| *o != k)
                .find(|o| self.catalog(*o).is_ok_and(|c| c.contains_key(&id)));
            let near: Vec<&String> = {
                let mut v: Vec<(usize, &String)> = cat
                    .keys()
                    .map(|c| (crate::project::lev(c, &id), c))
                    .collect();
                v.sort();
                v.into_iter().take(3).map(|x| x.1).collect()
            };
            return Err(err(
                match other {
                    Some(o) => format!("{id} is a {}, not a {}", o.word(), k.word()),
                    None => format!("no {} '{id}' on Poly Haven", k.word()),
                },
                format!(
                    "close: {} (inspect what=assets sel=<words>)",
                    near.iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
            ));
        };
        let files = self.json(
            &format!("{API}/files/{id}"),
            &self.root().join(&id).join("files.json"),
            Duration::from_secs(30 * 86400),
        )?;
        let pick = |p: &[&str]| -> Option<&Value> {
            let mut v = &files;
            for s in p {
                v = v.get(*s)?;
            }
            Some(v)
        };
        // (relative path inside the asset folder, url, size)
        let mut want: Vec<(String, String, u64)> = vec![];
        let mut cuts: Vec<String> = vec![];
        let mut f = Fetched {
            id: id.clone(),
            res: res.clone(),
            name: a
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string(),
            ..Default::default()
        };
        let dims: Vec<f32> = a
            .get("dimensions")
            .and_then(Value::as_array)
            .map(|d| {
                d.iter()
                    .filter_map(Value::as_f64)
                    .map(|x| (x / 1000.0) as f32)
                    .collect()
            })
            .unwrap_or_default();
        f.dims = dims;
        f.cats = a
            .get("categories")
            .and_then(Value::as_array)
            .map(|c| {
                let c = c.iter().filter_map(Value::as_str);
                c.map(str::to_lowercase).collect()
            })
            .unwrap_or_default();
        let ent = |v: &Value| -> Option<(String, u64)> {
            Some((
                v.get("url")?.as_str()?.to_string(),
                v.get("size").and_then(Value::as_u64).unwrap_or(0),
            ))
        };
        let base_of = |u: &str| u.rsplit('/').next().unwrap_or(u).to_string();
        match k {
            Kind::Model => {
                if files.get("gltf").is_none() {
                    let others = self.siblings(&id, &cat);
                    return Err(err(
                        format!("{id} has no glTF at any size, Kiln cannot load it"),
                        match others.is_empty() {
                            true => "inspect what=assets sel=<words>".to_string(),
                            false => format!("same kind: {}", others.join(" ")),
                        },
                    ));
                }
                let g = pick(&["gltf", &res, "gltf"])
                    .ok_or_else(|| err(format!("{id}: no glTF at {res}"), "try @1k"))?;
                let (u, n) = ent(g).ok_or_else(|| err(format!("{id}: bad file list"), ""))?;
                f.main = base_of(&u);
                want.push((f.main.clone(), u, n));
                if let Some(Value::Object(inc)) = g.get("include") {
                    for (rel, v) in inc {
                        let (u, n) =
                            ent(v).ok_or_else(|| err(format!("{id}: bad file list"), ""))?;
                        want.push((rel.clone(), u, n));
                    }
                }
                // where the glTF is see-through, which it does not say itself
                for (_, v) in files.as_object().into_iter().flatten().filter(|(k, _)| crate::seethrough::is_opacity(k)) {
                    let at = v.get(&res).and_then(|v| v.get("jpg").or_else(|| v.get("png")));
                    if let Some((u, n)) = at.and_then(ent) {
                        let rel = format!("textures/{}", base_of(&u));
                        if !want.iter().any(|w| w.0 == rel) {
                            cuts.push(rel.clone());
                            want.push((rel, u, n));
                        }
                    }
                }
                let total: u64 = want.iter().map(|w| w.2).sum();
                if total > MAX_MODEL {
                    return Err(err(
                        format!("{id}@{res} is {} MB", total >> 20),
                        "too large; try @1k",
                    ));
                }
            }
            Kind::Texture => {
                // cloth and leather in several colours: `col_1`, `col_02`, `coll1`; the first one (their colour
                // is a choice, not the stuff itself: [`rewrite`] leaves it out for a colour of the agent's own)
                let col = files
                    .as_object()
                    .and_then(|m| m.keys().filter(|k| k.starts_with("col")).min())
                    .map_or("diff", |k| k.as_str());
                for (slot, keys) in [
                    ("base", &["Diffuse", "diff", col, "diff_png"][..]),
                    ("mr", &["arm", "Rough"][..]),
                    ("normal", &["nor_gl"][..]),
                ] {
                    let hit = keys
                        .iter()
                        .find_map(|key| pick(&[key, &res, "jpg"]).and_then(ent));
                    if let Some((u, n)) = hit {
                        let rel = base_of(&u);
                        f.maps.push((slot, rel.clone()));
                        want.push((rel, u, n));
                    }
                }
                // for real relief; meshes are not finer than 1k
                if let Some((u, n)) = pick(&["Displacement", "1k", "png"]).and_then(ent) {
                    let rel = base_of(&u);
                    f.maps.push(("height", rel.clone()));
                    want.push((rel, u, n));
                }
                f.dyed = col != "diff" && pick(&["Diffuse"]).or(pick(&["diff"])).is_none();
                if f.maps.is_empty() {
                    return Err(err(format!("{id}: no maps at {res}"), "try @1k"));
                }
                f.metal = pick(&["Metal"]).is_some();
            }
            Kind::Hdri => {
                // a large .hdr is a third of the .exr
                let kind = if matches!(res.as_str(), "4k" | "8k") { "hdr" } else { "exr" };
                let (u, n) = pick(&["hdri", &res, kind])
                    .and_then(ent)
                    .ok_or_else(|| err(format!("{id}: no EXR at {res}"), "try @2k"))?;
                f.main = base_of(&u);
                want.push((f.main.clone(), u, n));
            }
        }
        let cdir = self.root().join(&id).join(&res);
        let pdir_rel = format!("assets/polyhaven/{id}_{res}");
        let pdir = dir.join(&pdir_rel);
        for (rel, url, size) in &want {
            let rel = safe_rel(rel).ok_or_else(|| err(format!("{id}: unsafe path {rel}"), ""))?;
            if *size > MAX_FILE {
                return Err(err(
                    format!("{rel} is {} MB", size >> 20),
                    "pick a smaller size",
                ));
            }
            let c = cdir.join(&rel);
            let have = std::fs::metadata(&c).map(|m| m.len()).ok();
            if have.is_none() || (*size > 0 && have != Some(*size)) {
                let n = match self.get(url, &c, if *size > 0 { *size } else { MAX_FILE }) {
                    // it works without: a surface kept before this one had it, and no network now
                    Err(_) if f.maps.iter().any(|m| m.0 == "height" && m.1 == rel) => {
                        f.maps.retain(|m| m.0 != "height");
                        continue;
                    }
                    Err(_) if cuts.contains(&rel) => {
                        cuts.retain(|c| *c != rel);
                        continue;
                    }
                    r => r?,
                };
                if *size > 0 && n != *size {
                    let _ = std::fs::remove_file(&c);
                    return Err(err(format!("{url}: {n} bytes, API says {size}"), "refused"));
                }
                f.new_bytes += n;
            }
            if !cuts.contains(&rel) {
                link(&c, &pdir.join(&rel))?;
            }
        }
        let text = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        let whole = cdir.join(&f.main);
        if let Some((t, made)) = (!cuts.is_empty()).then(|| crate::seethrough::join(&cdir, &text(&whole), &cuts)).flatten() {
            let cut = f.main.replace(".gltf", "_cut.gltf");
            if text(&cdir.join(&cut)) != t {
                std::fs::write(cdir.join(&cut), t).map_err(|e| err(e.to_string(), ""))?;
            }
            for rel in made.iter().chain([&cut]) {
                link(&cdir.join(rel), &pdir.join(rel))?;
            }
            f.main = cut;
        }
        let authors: Vec<&String> = a
            .get("authors")
            .and_then(Value::as_object)
            .map(|m| m.keys().collect())
            .unwrap_or_default();
        let credit = format!(
            "{PREFIX}{id} \"{}\" by {}, CC0 1.0 (Poly Haven), https://polyhaven.com/a/{id}\n",
            f.name,
            if authors.is_empty() {
                "Poly Haven".to_string()
            } else {
                authors
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        std::fs::create_dir_all(&pdir).map_err(|e| err(e.to_string(), ""))?;
        std::fs::write(pdir.join("CREDIT.txt"), credit).map_err(|e| err(e.to_string(), ""))?;
        if !f.main.is_empty() {
            f.main = format!("{pdir_rel}/{}", f.main);
        }
        for m in f.maps.iter_mut() {
            m.1 = format!("{pdir_rel}/{}", m.1);
        }
        crate::relief::measure(&mut f, dir);
        Ok(f)
    }
}

/// The credit lines of the library assets `text` refers to (`PROJECT.kiln.md`).
pub fn credits(dir: &Path, text: &str) -> Vec<String> {
    let mut seen = vec![];
    let mut out = vec![];
    for (i, _) in text.match_indices("assets/polyhaven/") {
        let rest = &text[i + 17..];
        let d: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if d.is_empty() || seen.contains(&d) {
            continue;
        }
        if let Ok(c) =
            std::fs::read_to_string(dir.join("assets/polyhaven").join(&d).join("CREDIT.txt"))
        {
            let l = c.trim().to_string();
            if !out.contains(&l) {
                out.push(l);
            }
        }
        seen.push(d);
    }
    out
}

/// `c` of the cache at `p` in the project, unless a file of that size is there.
fn link(c: &Path, p: &Path) -> Result<(), ToolError> {
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();
    if size(p) == size(c) {
        return Ok(());
    }
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| err(e.to_string(), ""))?;
    }
    let _ = std::fs::remove_file(p);
    if std::fs::hard_link(c, p).is_err() {
        std::fs::copy(c, p).map_err(|e| err(e.to_string(), ""))?;
    }
    Ok(())
}

fn kind_word(w: &str) -> Option<Kind> {
    match w {
        "model" | "models" | "mesh" | "prop" | "props" => Some(Kind::Model),
        "texture" | "textures" | "tex" | "material" | "pbr" => Some(Kind::Texture),
        "hdri" | "hdris" | "hdr" | "sky" | "env" | "environment" => Some(Kind::Hdri),
        _ => None,
    }
}

/// Score of an asset for all `terms` (None: some term matched nothing).
fn score(id: &str, a: &Value, terms: &[&String]) -> Option<i64> {
    let list = |k: &str| -> Vec<String> {
        a.get(k)
            .and_then(Value::as_array)
            .map(|v| {
                v.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_ascii_lowercase)
                    .collect()
            })
            .unwrap_or_default()
    };
    let name = a
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let tags = list("tags");
    let cats = list("categories");
    let mut total = 0;
    for t in terms {
        let t = t.as_str();
        let stem = t.strip_suffix('s').filter(|s| s.len() > 2).unwrap_or(t);
        let has = |s: &str| s.contains(t) || s.contains(stem);
        let sc = if id.split('_').any(|p| p == t || p == stem) {
            8
        } else if has(id) || has(&name) {
            5
        } else if tags.iter().any(|g| g == t || g == stem) {
            4
        } else if cats.iter().any(|g| g == t || g == stem) || tags.iter().any(|g| has(g)) {
            2
        } else {
            0
        };
        if sc == 0 {
            return None;
        }
        total += sc;
    }
    Some(total)
}

fn line(id: &str, k: Kind, a: &Value) -> String {
    let name = a.get("name").and_then(Value::as_str).unwrap_or(id);
    let d: Vec<f64> = a
        .get("dimensions")
        .and_then(Value::as_array)
        .map(|v| {
            v.iter()
                .filter_map(Value::as_f64)
                .map(|x| x / 1000.0)
                .collect()
        })
        .unwrap_or_default();
    let n = |x: f64| kiln_oracle::report::num(x, 2);
    let extra = match (k, d.as_slice()) {
        (Kind::Model, [x, y, z]) => format!(" {}x{}x{} m", n(*x), n(*y), n(*z)),
        (Kind::Texture, [w, h, ..]) => format!(" tile {}x{} m", n(*w), n(*h)),
        (Kind::Hdri, _) => {
            let at = a.get("attributes");
            let g = |k: &str| at.and_then(|x| x.get(k)).and_then(Value::as_str);
            let w: Vec<&str> = [g("environment"), g("time_of_day"), g("weather")]
                .into_iter()
                .flatten()
                .collect();
            if w.is_empty() {
                let c = a
                    .get("categories")
                    .and_then(Value::as_array)
                    .map(|v| {
                        v.iter()
                            .take(3)
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                format!(" {c}")
            } else {
                format!(" {}", w.join(" "))
            }
        }
        _ => String::new(),
    };
    format!("{PREFIX}{id} {} \"{name}\"{extra}", k.word())
}

fn host_ok(url: &str) -> Result<(), ToolError> {
    let host = url
        .strip_prefix("https://")
        .and_then(|r| r.split(['/', '?']).next())
        .unwrap_or("");
    if HOSTS.contains(&host) {
        Ok(())
    } else {
        Err(err(
            format!("refused {url}: only https from {}", HOSTS.join(", ")),
            "",
        ))
    }
}

fn ext_of(url: &str) -> Result<String, ToolError> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    if path.contains("/assets?") || url.contains("/assets?") || path.contains("/files/") {
        return Ok("json".into());
    }
    let file = path.rsplit('/').next().unwrap_or("");
    let e = file
        .rsplit_once('.')
        .map(|x| x.1.to_ascii_lowercase())
        .unwrap_or_default();
    match e.as_str() {
        "jpg" | "jpeg" | "png" | "exr" | "hdr" | "gltf" | "bin" => Ok(e),
        _ => Err(err(
            format!("refused {url}: not an image, EXR or glTF file"),
            "",
        )),
    }
}

fn ctype_ok(ct: &str, ext: &str, url: &str) -> Result<(), ToolError> {
    let ok = ct.is_empty()
        || ct.starts_with("image/")
        || ct.starts_with("model/")
        || ct.starts_with("application/octet-stream")
        || ct.starts_with("binary/octet-stream")
        || ct.starts_with("application/json")
        || (ext == "exr" && ct.starts_with("application/x-exr"));
    if ok {
        Ok(())
    } else {
        Err(err(format!("refused {url}: content type {ct}"), ""))
    }
}

/// Magic bytes per extension (`bin` buffers have none; they are only read as vertex data).
///
/// ```
/// use kiln_mcp::assets::magic_ok;
/// assert!(magic_ok("jpg", &[0xFF, 0xD8, 0xFF, 0xE0]) && !magic_ok("jpg", b"<html>"));
/// assert!(magic_ok("gltf", b" {\"asset\":{}}") && !magic_ok("exr", b"#!/bin/sh"));
/// ```
pub fn magic_ok(ext: &str, b: &[u8]) -> bool {
    let first = b.iter().find(|c| !c.is_ascii_whitespace()).copied();
    match ext {
        "jpg" | "jpeg" => b.starts_with(&[0xFF, 0xD8, 0xFF]),
        "png" => b.starts_with(b"\x89PNG\r\n\x1a\n"),
        "exr" => b.starts_with(&[0x76, 0x2F, 0x31, 0x01]),
        "hdr" => b.starts_with(b"#?"),
        "gltf" | "json" => matches!(first, Some(b'{') | Some(b'[')),
        "bin" => !b.starts_with(b"<") && !b.starts_with(b"#!"),
        _ => false,
    }
}

fn safe_rel(rel: &str) -> Option<String> {
    let ok = !rel.is_empty()
        && !rel.starts_with('/')
        && rel.split('/').all(|p| {
            !p.is_empty()
                && p != ".."
                && p != "."
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
        });
    ok.then(|| rel.to_string())
}

fn decode(p: &str) -> String {
    let b = p.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(x) = u8::from_str_radix(&p[i + 1..i + 3], 16) {
                out.push(x);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'?' { b'_' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A CamelCase object name for an asset id (`sofa_02` -> `Sofa02`).
///
/// ```
/// assert_eq!(kiln_mcp::assets::obj_name("modern_arm_chair_01"), "ModernArmChair01");
/// ```
pub fn obj_name(id: &str) -> String {
    id.split(['_', '-'])
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

/// A rewritten statement, the pending default repeat (material, tile metres) and a reply note.
pub type Rewritten = (String, Option<(String, f32)>, String);

/// `mat` / `world` statements with `tex=polyhaven:..` / `hdri=polyhaven:..`: fetched and
/// rewritten to plain keys. Returns the new statement and, for `tex=` without `tex_repeat=`, the
/// pending default repeat (material name, tile metres).
pub fn rewrite(st: &str, lib: &Lib, dir: &Path) -> Result<Rewritten, ToolError> {
    let toks = crate::text::tokens(st);
    let kw = toks
        .first()
        .map(|t| crate::text::keyword(&t.text))
        .unwrap_or_default();
    let mut out: Vec<String> = vec![];
    let mut pending = None;
    let mut note = String::new();
    let mut repeat: Option<f32> = None;
    let mut tex: Option<Fetched> = None;
    let given = |k: &str| {
        toks.iter()
            .any(|t| crate::text::kv(&t.text).is_some_and(|(a, _)| a == k))
    };
    for t in &toks {
        match crate::text::kv(&t.text) {
            Some(("tex_repeat" | "repeat", v)) if kw == "mat" => {
                repeat = Some(
                    v.parse()
                        .map_err(|_| err(format!("bad tex_repeat={v}"), "tex_repeat=2"))?,
                );
            }
            Some((k, v)) if crate::text::unquote(v).starts_with(PREFIX) => {
                let v = crate::text::unquote(v);
                match (kw.as_str(), k) {
                    ("mat", "tex" | "texture" | "base_tex") => {
                        let mut f = lib.fetch(Kind::Texture, &v, dir)?;
                        if f.dyed && (given("base") || given("color")) {
                            f.maps.retain(|m| m.0 != "base");
                        }
                        let zero = |t: &crate::text::Tok| crate::text::kv(&t.text).is_some_and(|x| x.0 == "relief" && x.1.parse() == Ok(0.0f32));
                        if toks.iter().any(zero) {
                            f.misfit = false;
                            f.maps.retain(|m| m.0 != "height");
                        }
                        for (slot, rel) in &f.maps {
                            out.push(format!("{slot}_tex={}", crate::text::quote(rel)));
                        }
                        if !given("base") && !given("color") {
                            out.push("base=1,1,1".into());
                        }
                        if !given("rough") && !given("roughness") {
                            out.push("rough=1".into());
                        }
                        if f.metal && !given("metal") {
                            out.push("metal=1".into());
                        }
                        if f.dull && !f.metal && !given("specular") {
                            out.push(crate::relief::SHINE.into());
                        }
                        if f.relief > 0.0 && !given("relief") {
                            out.push(format!("relief={}", kiln_oracle::report::num(f.relief.into(), 4)));
                        }
                        note = format!(
                            "{}: {} {}{}{}",
                            toks.get(1).map(|t| t.text.as_str()).unwrap_or(""),
                            v,
                            f.maps.iter().map(|m| m.0).collect::<Vec<_>>().join("+"),
                            size_note(f.new_bytes),
                            if f.misfit { "; no real relief: its height picture does not fit its normal picture" } else { "" }
                        );
                        tex = Some(f);
                    }
                    ("world", "hdri" | "env" | "hdr" | "pano") => {
                        // seen around the camera, not only light: finer
                        let v = if k == "pano" && !v.contains('@') { format!("{v}@4k") } else { v };
                        let f = lib.fetch(Kind::Hdri, &v, dir)?;
                        let k = if k == "pano" { k } else { "hdri" };
                        out.push(format!("{k}={}", crate::text::quote(&f.main)));
                        note = format!("world: {v} \"{}\"{}", f.name, size_note(f.new_bytes));
                    }
                    _ => {
                        return Err(err(
                            format!("{k}={v}: library assets go in `mat M tex=`, `world hdri=` or `add asset=`"),
                            "e.g. mat Floor tex=polyhaven:wood_floor",
                        ))
                    }
                }
            }
            _ => out.push(t.text.clone()),
        }
    }
    if let Some(f) = &tex {
        match repeat {
            Some(r) => {
                for (slot, _) in &f.maps {
                    out.push(format!("{slot}_tex_xf=0,0,0,{r},{r}"));
                }
            }
            None => {
                let tile = f.dims.first().copied().filter(|d| *d > 0.0).unwrap_or(1.0);
                if let Some(n) = toks.get(1) {
                    pending = Some((crate::text::unquote(&n.text), tile));
                }
            }
        }
    }
    Ok((out.join(" "), pending, note))
}

/// The material line `old` before the library surface of `new` goes on: the colour map of the one before leaves with it
/// when the new one brings none (cloth in the agent's own colour), and so do its `metal=1` and its low shine. A picture of
/// the agent's own stays.
///
/// ```
/// use kiln_mcp::assets::undress;
/// let old = "mat Rug base=1,1,1 metal=1 base_tex=assets/polyhaven/a_2k/c.jpg base_tex_xf=0,0,0,2,2 mr_tex=assets/polyhaven/a_2k/m.jpg";
/// assert_eq!(undress("mat Rug normal_tex=n.jpg base=0.4,0.1,0.1", old), "mat Rug base=1,1,1 mr_tex=assets/polyhaven/a_2k/m.jpg");
/// assert_eq!(undress("mat Rug normal_tex=n.jpg base_tex=b.jpg metal=1", old), old);
/// assert_eq!(undress("mat Rug rough=1", old), old);
/// let dull = "mat Rug rough=1 specular=0.25 mr_tex=assets/polyhaven/a_2k/m.jpg";
/// assert_eq!(undress("mat Rug normal_tex=n.jpg base_tex=b.jpg", dull), "mat Rug rough=1 mr_tex=assets/polyhaven/a_2k/m.jpg");
/// let deep = "mat Rug height_tex=assets/polyhaven/a_2k/h.png relief=0.01 rough=1";
/// assert_eq!(undress("mat Rug normal_tex=n.jpg", deep), "mat Rug rough=1");
/// let own = "mat Rug base=1,1,1 base_tex=tex/logo.jpg";
/// assert_eq!(undress("mat Rug normal_tex=n.jpg", own), own);
/// ```
pub fn undress(new: &str, old: &str) -> String {
    let get = |l: &str, key: &str| -> Option<String> {
        crate::text::tokens(l)
            .iter()
            .find_map(|t| crate::text::kv(&t.text).filter(|(k, _)| *k == key))
            .map(|(_, v)| v.to_string())
    };
    let maps = ["normal_tex", "mr_tex"];
    let mut l = old.to_string();
    // the relief of the surface before
    let other = ["base_tex", "normal_tex"].iter().any(|k| get(new, k).is_some());
    if other && get(new, "height_tex").is_none() && get(old, "height_tex").is_some_and(|v| v.contains("assets/polyhaven/")) {
        for k in ["height_tex", "height_tex_xf", "height_tex_uv", "height_tex_wrap", "height_tex_filter", "relief"] {
            l = crate::text::drop_key(&l, k, 1);
        }
    }
    if !maps.iter().any(|k| get(new, k).is_some()) {
        return l;
    }
    let theirs = |v: String| v.contains("assets/polyhaven/");
    if get(new, "base_tex").is_none() && get(old, "base_tex").is_some_and(theirs) {
        for k in ["", "_xf", "_uv", "_wrap", "_filter"] {
            l = crate::text::drop_key(&l, &format!("base_tex{k}"), 1);
        }
    }
    let lib = get(old, "mr_tex").is_some_and(|v| v.contains("assets/polyhaven/"));
    if lib && get(old, "metal").as_deref() == Some("1") && get(new, "metal").is_none() {
        l = crate::text::drop_key(&l, "metal", 1);
    }
    if get(old, "specular").is_some_and(|v| v == crate::relief::SHINE["specular=".len()..]) && get(new, "specular").is_none() {
        l = crate::text::drop_key(&l, "specular", 1);
    }
    l
}

/// A colour that is uneven by a fifth, in patches of a hand and of a thumb: cloth and leather are never one value.
const UNEVEN: &str = "base=base*(0.8+0.22*noise(pos*3)+0.18*noise(pos*45))";

/// `mat` line `st` just got relief maps but no colour map: its one colour becomes uneven, unless its program (here
/// or in `old`, the line it changes) sets a colour already. `None`: nothing to do.
///
/// ```
/// use kiln_mcp::assets::uneven;
/// let l = uneven("mat Rug base=0.4,0.1,0.1 normal_tex=n.jpg", None).unwrap();
/// assert!(l.starts_with("mat Rug base=0.4,0.1,0.1 normal_tex=n.jpg x={\"jolteon_shader\":\"base=base*(0.8+"));
/// assert!(uneven(&l, None).is_none());
/// assert!(uneven("mat Rug normal_tex=n.jpg base_tex=c.jpg", None).is_none());
/// assert!(uneven("mat Rug normal_tex=n.jpg", Some("mat Rug base_tex=c.jpg")).is_none());
/// let own = "mat Rug x={\"note\":1,\"jolteon_shader\":\"rough=0.5\"}";
/// assert!(uneven("mat Rug normal_tex=n.jpg", Some(own)).unwrap().contains("rough=0.5;base=base*"));
/// ```
pub fn uneven(st: &str, old: Option<&str>) -> Option<String> {
    let has = |l: &str, key: &str| {
        crate::text::tokens(l)
            .iter()
            .any(|t| crate::text::kv(&t.text).is_some_and(|(k, _)| k == key))
    };
    if !has(st, "normal_tex") || has(st, "base_tex") || old.is_some_and(|o| has(o, "base_tex")) {
        return None;
    }
    let x_of = |l: &str| -> Option<Map<String, Value>> {
        crate::text::tokens(l)
            .iter()
            .find_map(|t| match crate::text::kv(&t.text) {
                Some(("x", v)) => serde_json::from_str(v).ok(),
                _ => None,
            })
    };
    let mut x = x_of(st).or_else(|| old.and_then(x_of)).unwrap_or_default();
    let p = x
        .get("jolteon_shader")
        .and_then(Value::as_str)
        .unwrap_or("");
    if p.split(';').any(|s| s.trim_start().starts_with("base")) {
        return None;
    }
    let p = match p.trim().trim_end_matches(';') {
        "" => UNEVEN.to_string(),
        p => format!("{p};{UNEVEN}"),
    };
    x.insert("jolteon_shader".into(), p.into());
    let rest: Vec<String> = crate::text::tokens(st)
        .into_iter()
        .map(|t| t.text)
        .filter(|t| crate::text::kv(t).is_none_or(|(k, _)| k != "x"))
        .collect();
    Some(format!("{} x={}", rest.join(" "), Value::Object(x)))
}

pub fn size_note(n: u64) -> String {
    if n == 0 {
        " (cached)".into()
    } else {
        format!(" ({:.1} MB fetched)", n as f64 / 1048576.0)
    }
}

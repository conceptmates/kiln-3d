//! New files a plugin returns (`assets.write`): the plugin never opens anything itself. It returns
//! `"files":[{"path":"tex/a.png","base64":".."}|{"path":"data/a.csv","text":".."}]` and the host
//! checks all of them, then writes them under the scene folder.
//!
//! Rules: relative paths of plain names (no `..`, no hidden or `plugins` folder), data file types
//! only ([`EXTS`]: nothing that Kiln, a shell or Python would run), no symlink on the way, never
//! over an existing file, at most [`MAX_FILES`] files and `Limits::write_bytes` per call. If any
//! file fails, or the edits do not apply, the files already written are removed.
use crate::error::{e1, PluginError};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};

/// File types a plugin may write.
pub const EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "exr", "hdr", "glb", "gltf", "bin", "obj", "wav", "json", "csv",
    "txt",
];
/// Files per call.
pub const MAX_FILES: usize = 64;

/// One file to write.
#[derive(Clone, Debug, PartialEq)]
pub struct NewFile {
    /// Relative to the scene folder, `/` separated.
    pub path: String,
    pub data: Vec<u8>,
}

/// Standard base64 (padding optional).
///
/// ```
/// assert_eq!(kiln_plugin::files::b64("aGk=").unwrap(), b"hi");
/// assert!(kiln_plugin::files::b64("a*b=").is_none() && kiln_plugin::files::b64("a").is_none());
/// ```
pub fn b64(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=').as_bytes();
    if s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The `files` list of an operator's output.
pub(crate) fn parse(v: &Value) -> Result<Vec<NewFile>, Vec<PluginError>> {
    let bad = |m: String| {
        e1(
            "E_OUTPUT",
            m,
            "\"files\":[{\"path\":\"tex/a.png\",\"base64\":\"..\"}] or {\"path\":..,\"text\":..}",
        )
    };
    let a = v
        .as_array()
        .ok_or_else(|| bad("files must be a list".into()))?;
    a.iter()
        .enumerate()
        .map(|(i, f)| {
            let s = |k: &str| f.get(k).and_then(Value::as_str);
            let path = s("path").ok_or_else(|| bad(format!("files[{i}] has no path")))?;
            let data = match (s("text"), s("base64")) {
                (Some(t), None) => t.as_bytes().to_vec(),
                (None, Some(b)) => {
                    b64(b).ok_or_else(|| bad(format!("files[{i}] ({path}): bad base64")))?
                }
                _ => return Err(bad(format!("files[{i}] ({path}) needs text or base64"))),
            };
            Ok(NewFile {
                path: path.to_string(),
                data,
            })
        })
        .collect()
}

/// `Err(why)` when a path breaks the rules (see the module doc); the disk is not touched.
///
/// ```
/// use kiln_plugin::files::path_ok;
/// assert!(path_ok("tex/noise_01.png").is_ok());
/// for p in ["../a.png", "/etc/a.png", "a/../../b.png", ".git/a.txt", "plugins/x/a.json", "x.py", "s.kiln", "C:\\a.png", "a//b.png", "a"] {
///     assert!(path_ok(p).is_err(), "{p}");
/// }
/// ```
pub fn path_ok(p: &str) -> Result<(), String> {
    if p.is_empty() || p.len() > 200 {
        return Err("empty or longer than 200 characters".into());
    }
    let parts: Vec<&str> = p.split('/').collect();
    for c in &parts {
        if c.is_empty()
            || c.starts_with('.')
            || !c
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-. ".contains(c))
        {
            return Err(format!(
                "'{c}' is not a plain name (relative path, no .., no hidden names)"
            ));
        }
    }
    if parts.len() > 1 && parts[0].eq_ignore_ascii_case("plugins") {
        return Err("plugins cannot write into plugins/".into());
    }
    let ext = parts[parts.len() - 1]
        .rsplit_once('.')
        .map(|x| x.1.to_ascii_lowercase())
        .unwrap_or_default();
    if !EXTS.contains(&ext.as_str()) {
        return Err(format!("type '.{ext}' (allowed: {})", EXTS.join(" ")));
    }
    Ok(())
}

/// Files and folders written by one call; removed again by [`Written::undo`].
#[derive(Debug, Default)]
#[must_use]
pub struct Written {
    pub files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
}

impl Written {
    /// Remove what this call created (folders only when empty).
    pub fn undo(&self) {
        for f in &self.files {
            let _ = std::fs::remove_file(f);
        }
        for d in self.dirs.iter().rev() {
            let _ = std::fs::remove_dir(d);
        }
    }
}

/// Check every file, then write them all under `dir` (the scene folder). All or nothing.
pub fn write(dir: &Path, files: &[NewFile], max: u64) -> Result<Written, Vec<PluginError>> {
    let mut done = Written::default();
    if files.is_empty() {
        return Ok(done);
    }
    let cap = |m: String, h: &str| e1("E_CAP", m, h);
    let total: u64 = files.iter().map(|f| f.data.len() as u64).sum();
    if files.len() > MAX_FILES || total > max {
        return Err(cap(
            format!(
                "{} files, {total} bytes (limit {MAX_FILES} files, {max} bytes per call)",
                files.len()
            ),
            "write less per call",
        ));
    }
    let root = dir
        .canonicalize()
        .map_err(|e| e1("E_IO", format!("{}: {e}", dir.display()), ""))?;
    for f in files {
        path_ok(&f.path).map_err(|why| {
            cap(
                format!("cannot write {}: {why}", f.path),
                "paths are relative to the scene folder, e.g. tex/a.png",
            )
        })?;
    }
    for f in files {
        if let Err(e) = one(&root, f, &mut done) {
            done.undo();
            return Err(e);
        }
    }
    Ok(done)
}

fn one(root: &Path, f: &NewFile, done: &mut Written) -> Result<(), Vec<PluginError>> {
    let io = |e: std::io::Error| e1("E_IO", format!("{}: {e}", f.path), "");
    let (dirs, name) = f.path.rsplit_once('/').unwrap_or(("", &f.path));
    let mut at = root.to_path_buf();
    for d in dirs.split('/').filter(|d| !d.is_empty()) {
        at.push(d);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.is_dir() => {}
            // a symlink could lead out of the scene folder
            Ok(_) => {
                return Err(e1(
                    "E_CAP",
                    format!("cannot write {}: '{d}' is not a plain folder", f.path),
                    "pick another folder",
                ))
            }
            Err(_) => {
                std::fs::create_dir(&at).map_err(io)?;
                done.dirs.push(at.clone());
            }
        }
    }
    at.push(name);
    // create_new: fails on any existing entry, a symlink included
    let mut h = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&at)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => e1(
                "E_CAP",
                format!("{} already exists", f.path),
                "assets.write makes new files only: pick another name",
            ),
            _ => io(e),
        })?;
    done.files.push(at);
    h.write_all(&f.data).map_err(io)
}

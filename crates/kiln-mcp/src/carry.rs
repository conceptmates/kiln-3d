//! The files a `.kiln` file uses: what `kiln render --hosts` copies to another machine, and the library to a project.
//!
//! Found by looking, not by knowing the language: every word of the text that is the name of an existing file is one.
//! So a new kind of line (a colour table, a volume) needs nothing here. Scenes inside a scene, image sequences and the
//! buffers and pictures of a glTF file are followed.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

/// Folder in the copy for files named by an absolute path.
const ABS: &str = "kiln-files";

/// A scene and its files.
#[derive(Debug, Default)]
pub struct Set {
    /// Where the copy's root is in the original tree.
    root: PathBuf,
    main: PathBuf,
    /// Text files (the scene, and scenes in it) with absolute paths replaced.
    texts: BTreeMap<PathBuf, String>,
    files: BTreeSet<PathBuf>,
    /// Folder of a file named by an absolute path -> its folder in the copy.
    abs: BTreeMap<PathBuf, String>,
    /// A `../file` lies above the root.
    above: bool,
}

/// `a/b/../c` -> `a/c`, without asking the disk.
fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// Words that may name a file: `"..."` as a whole, else cut at spaces and at `= , ; ( ) :`; with the word before.
fn words(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    let mut prev = String::new();
    let mut push = |w: &mut String| {
        if !w.is_empty() {
            out.push((std::mem::take(&mut prev), w.clone()));
            prev = std::mem::take(w);
        }
    };
    let (mut cur, mut quoted) = (String::new(), false);
    for c in text.chars() {
        match c {
            '"' | '\n' => {
                push(&mut cur);
                quoted = c == '"' && !quoted;
            }
            c if !quoted && (c.is_whitespace() || "=,;():".contains(c)) => push(&mut cur),
            c => cur.push(c),
        }
    }
    push(&mut cur);
    out
}

/// `text` with other names for the files it uses: `new(name)` for every word that names an existing file next to it in
/// `dir` (without the part after `#`), or `None` to keep it.
///
/// ```
/// let d = std::env::temp_dir().join(format!("kiln-carry-{}", std::process::id()));
/// std::fs::create_dir_all(&d).unwrap();
/// std::fs::write(d.join("a.glb"), "").unwrap();
/// let t = kiln_mcp::carry::rename("mesh M from \"a.glb#Seat\" # aa.glb\n", &d, |f| Some(format!("lib/{f}")));
/// assert_eq!(t, "mesh M from \"lib/a.glb#Seat\" # aa.glb\n");
/// ```
pub fn rename(text: &str, dir: &Path, new: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    for (_, w) in words(text) {
        let Some(i) = rest.find(&w) else { continue };
        out += &rest[..i];
        rest = &rest[i + w.len()..];
        let is = |n: &str| n.contains(['.', '/']) && !Path::new(n).is_absolute() && (dir.join(n).is_file() || !sequence(&dir.join(n)).is_empty());
        let n = [w.as_str(), w.split('#').next().unwrap_or("")].into_iter().find(|n| is(n));
        match n.and_then(|n| Some((n, new(n)?))) {
            Some((n, x)) => out += &(x + &w[n.len()..]),
            None => out += &w,
        }
    }
    out + rest
}

/// Files of a `f_####.png` pattern.
fn sequence(p: &Path) -> Vec<PathBuf> {
    let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let Some((pre, post)) = name.split_once('#') else { return vec![] };
    let post = post.trim_start_matches('#');
    let Some(rd) = p.parent().and_then(|d| std::fs::read_dir(d).ok()) else { return vec![] };
    rd.flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.strip_prefix(pre)
                .and_then(|n| n.strip_suffix(post))
                .is_some_and(|m| !m.is_empty() && m.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|e| e.path())
        .collect()
}

fn children(d: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(d) else { return vec![] };
    rd.flatten()
        .flat_map(|e| if e.path().is_dir() { children(&e.path()) } else { vec![e.path()] })
        .collect()
}

/// `uri`s of a `.gltf` or `.glb` file.
fn uris(p: &Path) -> Vec<String> {
    let Ok(b) = std::fs::read(p) else { return vec![] };
    let json = match b.get(12..20) {
        Some(h) if b.starts_with(b"glTF") => {
            let n = u32::from_le_bytes([h[0], h[1], h[2], h[3]]) as usize;
            b.get(20..20usize.saturating_add(n)).unwrap_or_default()
        }
        _ => &b[..],
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(json) else { return vec![] };
    ["buffers", "images"]
        .iter()
        .flat_map(|k| v[k].as_array().cloned().unwrap_or_default())
        .filter_map(|x| x["uri"].as_str().map(String::from))
        .filter(|u| !u.starts_with("data:"))
        .map(|u| unescape(&u))
        .collect()
}

fn unescape(u: &str) -> String {
    let b = u.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        let hex = |r: std::ops::Range<usize>| u.get(r).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b[i], hex(i + 1..i + 3)) {
            (b'%', Some(x)) => {
                out.push(x);
                i += 3;
            }
            (x, _) => {
                out.push(x);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Set {
    fn add(&mut self, p: PathBuf) {
        let p = clean(&p);
        if p.extension().is_some_and(|e| e == "kiln") {
            if !self.texts.contains_key(&p) {
                if let Ok(t) = std::fs::read_to_string(&p) {
                    self.scan(&p, t);
                }
            }
            return;
        }
        if !self.files.insert(p.clone()) {
            return;
        }
        if p.extension().is_some_and(|e| e == "gltf" || e == "glb") {
            let d = p.parent().unwrap_or(Path::new("/")).to_path_buf();
            for u in uris(&p) {
                let f = clean(&d.join(&u));
                if f.is_file() {
                    self.add(f);
                }
            }
        }
    }

    /// The files named in `text` (the content of `at`).
    fn scan(&mut self, at: &Path, text: String) {
        let dir = at.parent().unwrap_or(Path::new("/")).to_path_buf();
        self.texts.insert(at.to_path_buf(), String::new());
        let mut new = text.clone();
        for (before, w) in words(&text) {
            let names = [w.as_str(), w.split('#').next().unwrap_or("")];
            let mut hit = None;
            for n in names.iter().filter(|n| n.contains(['.', '/'])) {
                let p = clean(&dir.join(n));
                let found = if p.is_file() { vec![p] } else { sequence(&p) };
                if !found.is_empty() {
                    hit = Some((*n, found));
                    break;
                }
            }
            if hit.is_none() && before == "images" && dir.join(&w).is_dir() {
                hit = Some((w.as_str(), children(&clean(&dir.join(&w)))));
            }
            let Some((n, found)) = hit else { continue };
            let p = clean(&dir.join(n));
            if Path::new(n).is_absolute() {
                if !p.starts_with(&self.root) {
                    let k = self.abs.len();
                    let d = p.parent().unwrap_or(Path::new("/")).to_path_buf();
                    self.abs.entry(d).or_insert_with(|| format!("{ABS}/{k}"));
                }
                let up = "../".repeat(self.place(at).map_or(0, |r| r.components().count() - 1));
                let to = self.place(&p).unwrap_or_default();
                new = new.replace(n, &format!("{up}{}", to.display()));
            } else if at.starts_with(&self.root) && !p.starts_with(&self.root) {
                self.above = true;
            }
            for f in found {
                self.add(f);
            }
        }
        // code that a plugin runs
        if text.contains("plugin") {
            for f in children(&dir.join("plugins")) {
                self.add(f);
            }
        }
        self.texts.insert(at.to_path_buf(), new);
    }

    /// Where `p` goes in the copy.
    fn place(&self, p: &Path) -> Option<PathBuf> {
        if let Ok(r) = p.strip_prefix(&self.root) {
            return Some(r.to_path_buf());
        }
        let in_abs = |(d, to): (&PathBuf, &String)| Some(Path::new(to).join(p.strip_prefix(d).ok()?));
        self.abs.iter().rev().find_map(in_abs)
    }

    /// Files, the scene included.
    pub fn count(&self) -> usize {
        self.files.len() + self.texts.len()
    }

    /// Changes with the scene, with a file it uses (size and date), and with `look`.
    pub fn hash(&self, look: &str) -> u64 {
        let mut s = format!("{look}\n{}\n", self.main.display());
        for (p, t) in &self.texts {
            s += &format!("{}\n{t}\n", p.display());
        }
        for p in &self.files {
            let m = std::fs::metadata(p).ok();
            let t = m.as_ref().and_then(|m| m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok());
            s += &format!("{} {} {:?}\n", p.display(), m.map_or(0, |m| m.len()), t);
        }
        s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
    }

    /// The folder of the scene in the copy, and its text there.
    pub fn main(&self) -> (PathBuf, String) {
        let at = self.place(&self.main).unwrap_or_default();
        (at.parent().unwrap_or(Path::new("")).to_path_buf(), self.texts.get(&self.main).cloned().unwrap_or_default())
    }

    /// Write the copy into the new folder `to`, all but the scene itself.
    pub fn write_files(&self, to: &Path) -> Result<(), String> {
        for p in self.files.iter().chain(self.texts.keys()).filter(|p| **p != self.main) {
            let t = to.join(self.place(p).ok_or(format!("{}: outside the scene's folders", p.display()))?);
            let e = |e: std::io::Error| format!("{}: {e}", t.display());
            std::fs::create_dir_all(t.parent().unwrap_or(to)).map_err(e)?;
            match self.texts.get(p) {
                Some(x) => std::fs::write(&t, x).map_err(e)?,
                None => std::fs::copy(p, &t).map(|_| ()).map_err(e)?,
            }
        }
        Ok(())
    }

    /// Write the copy into `to`; the scene's place in it.
    pub fn write(&self, to: &Path) -> Result<String, String> {
        let _ = std::fs::remove_dir_all(to);
        let place = |p: &Path| {
            let r = self.place(p).ok_or(format!("{}: outside the scene's folders", p.display()))?;
            let t = to.join(&r);
            std::fs::create_dir_all(t.parent().unwrap_or(to)).map_err(|e| format!("{}: {e}", t.display()))?;
            Ok::<_, String>((r, t))
        };
        for p in &self.files {
            link(p, &place(p)?.1)?;
        }
        let mut main = String::new();
        for (p, text) in &self.texts {
            let (r, t) = place(p)?;
            std::fs::write(&t, text).map_err(|e| format!("{}: {e}", t.display()))?;
            if *p == self.main {
                main = r.to_string_lossy().into_owned();
            }
        }
        Ok(main)
    }
}

/// A hard link, or a copy where that does not work.
pub fn link(from: &Path, to: &Path) -> Result<(), String> {
    if to.exists() || std::fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to).map(|_| ()).map_err(|e| format!("{}: {e}", from.display()))
}

/// The files `scene` (absolute path, content `text`) uses.
pub fn collect(scene: &Path, text: &str) -> Result<Set, String> {
    let main = clean(scene);
    let mut root = main.parent().unwrap_or(Path::new("/")).to_path_buf();
    // `../textures/a.png` moves the root of the copy up
    loop {
        let mut s = Set { root: root.clone(), main: main.clone(), ..Default::default() };
        s.scan(&main, text.to_string());
        if !s.above && s.files.iter().chain(s.texts.keys()).all(|p| s.place(p).is_some()) {
            return Ok(s);
        }
        if !root.pop() {
            return Err("the scene's files have no common folder".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_the_scene_names_and_nothing_else() {
        let d = std::env::temp_dir().join(format!("kiln-farm-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for f in ["p/a.png", "p/other.png", "tex/up.png", "p/seq/f_0001.png", "p/seq/f_0002.png", "p/seq/x.txt", "p/m.bin", "p/dir/1.png"] {
            let f = d.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "x").unwrap();
        }
        std::fs::write(d.join("p/m.gltf"), r#"{"buffers":[{"uri":"m.bin"},{"uri":"data:,x"}]}"#).unwrap();
        std::fs::write(d.join("p/in.kiln"), "mat m tex=base:\"a.png\"\n").unwrap();
        let away = std::env::temp_dir().join(format!("kiln-farm-away-{}", std::process::id()));
        std::fs::create_dir_all(&away).unwrap();
        let far = away.join("w.exr");
        std::fs::write(&far, "x").unwrap();
        let t = format!(
            "strip s scene=in.kiln\nmesh M src=\"m.gltf#/meshes/0\"\nmat x tex=\"../tex/up.png\"\nstrip i images=seq/f_####.png\nstrip j images=dir\nworld hdri=\"{}\"\nobj dir pos=1.5,0,0\n",
            far.display()
        );
        let s = collect(&d.join("p/main.kiln"), &t).unwrap();
        let to = d.join("copy");
        assert_eq!(s.write(&to).unwrap(), "p/main.kiln");
        for f in ["p/a.png", "tex/up.png", "p/seq/f_0002.png", "p/m.bin", "p/m.gltf", "p/in.kiln", "p/dir/1.png", "kiln-files/0/w.exr"] {
            assert!(to.join(f).is_file(), "{f}");
        }
        assert!(!to.join("p/other.png").exists() && !to.join("p/seq/x.txt").exists());
        let m = std::fs::read_to_string(to.join("p/main.kiln")).unwrap();
        assert!(m.contains("hdri=\"../kiln-files/0/w.exr\""), "{m}");
        // the key follows the files
        let k = s.hash("");
        std::fs::write(d.join("p/a.png"), "longer").unwrap();
        assert_ne!(k, collect(&d.join("p/main.kiln"), &t).unwrap().hash(""));
        assert_ne!(k, s.hash("pt"));
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&away).unwrap();
    }
}

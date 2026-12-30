// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! Where the networks and the library that runs them are, and fetching them once.
//!
//! They lie in `KILN_NETS_DIR`, else `kiln/nets` of the user's cache. Each is asked for at one fixed address, over https, and is used only
//! when its size and its sha256 are the ones written here. A fetch that breaks off goes on where it was. `KILN_ASSETS_NET=off` forbids
//! fetching; `KILN_ORT` names an ONNX Runtime of your own (the library, or the folder it is in).
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// A file that is fetched.
#[derive(Debug, PartialEq, Eq)]
pub struct File {
    /// Its name under [`folder`].
    pub name: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha: &'static str,
    /// The one file of an archive that is kept.
    pub inside: Option<&'static str>,
}

/// What is asked of a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Depth,
    Stance,
}

macro_rules! hf {
    ($repo:literal, $file:literal) => {
        concat!("https://huggingface.co/", $repo, "/", $file)
    };
}

/// Depth Anything 3, base size (Apache-2.0): its two files belong together.
const DEPTH: [File; 2] = [
    File {
        name: "depth-anything-3-base/model.onnx",
        url: hf!("onnx-community/depth-anything-v3-base", "resolve/c56b234c94b459a116d5dc782edf4f2db5889276/onnx/model.onnx"),
        bytes: 646_912,
        sha: "d9e7775d8b0340ce9416cfdb4356651ef72abab75eb1485f0aeefa352d78255c",
        inside: None,
    },
    File {
        name: "depth-anything-3-base/model.onnx_data",
        url: hf!("onnx-community/depth-anything-v3-base", "resolve/c56b234c94b459a116d5dc782edf4f2db5889276/onnx/model.onnx_data"),
        bytes: 412_068_352,
        sha: "09de4dcff3fefe48b04fedbf146151f3339e6115416a72bf9b36dee3aafd03bd",
        inside: None,
    },
];

/// GeoCalib for lenses without distortion (weights CC BY 4.0: Veicht, Sarlin, Lindenberger, Pollefeys, ECCV 2024).
const STANCE: [File; 1] = [File {
    name: "geocalib/pinhole.onnx",
    url: hf!("ivamic/geocalib-pinhole-onnx", "resolve/f35538f9f568ea3ed35fea6aa052f5b729f7ffd0/geocalib_net.onnx"),
    bytes: 116_376_948,
    sha: "20c7af96783aa5422f2b10a04b0a4516ca3dc49b66f3547ec07642c8a8e86279",
    inside: None,
}];

/// ONNX Runtime 1.32.0 (MIT) for this computer, if there is one.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const RUNTIME: Option<File> = Some(File {
    name: "onnxruntime-1.32.0/libonnxruntime.1.32.0.dylib",
    url: "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-osx-arm64-1.32.0.tgz",
    bytes: 38_721_388,
    sha: "8ddca23f532b9d4fbb279ba9b08dab6c0ac94fdc9aec2eb44a1db7049216c043",
    inside: Some("onnxruntime-osx-arm64-1.32.0/lib/libonnxruntime.1.32.0.dylib"),
});
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const RUNTIME: Option<File> = Some(File {
    name: "onnxruntime-1.32.0/libonnxruntime.so.1.32.0",
    url: "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-linux-x64-1.32.0.tgz",
    bytes: 13_425_244,
    sha: "bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503",
    inside: Some("onnxruntime-linux-x64-1.32.0/lib/libonnxruntime.so.1.32.0"),
});
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const RUNTIME: Option<File> = Some(File {
    name: "onnxruntime-1.32.0/libonnxruntime.so.1.32.0",
    url: "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-linux-aarch64-1.32.0.tgz",
    bytes: 11_167_120,
    sha: "81a46251dd90da4122f4b9ceb4433f836fbc79ee1eddffca7c09033af81a1939",
    inside: Some("onnxruntime-linux-aarch64-1.32.0/lib/libonnxruntime.so.1.32.0"),
});
#[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))))]
const RUNTIME: Option<File> = None;

#[cfg(target_os = "macos")]
const LIB: &str = "libonnxruntime.dylib";
#[cfg(not(target_os = "macos"))]
const LIB: &str = "libonnxruntime.so";

static ALL: [File; 3] = {
    let [a, b] = DEPTH;
    let [c] = STANCE;
    [a, b, c]
};
static LIBRARY: Option<File> = RUNTIME;

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

impl What {
    fn files(self) -> &'static [File] {
        match self {
            What::Depth => &ALL[..2],
            What::Stance => &ALL[2..],
        }
    }
}

/// Where fetched files lie.
pub fn folder() -> Result<PathBuf, String> {
    if let Some(d) = env("KILN_NETS_DIR") {
        return Ok(d.into());
    }
    let base = env("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| env("HOME").map(|h| Path::new(&h).join(".cache")));
    base.map(|b| b.join("kiln/nets")).ok_or_else(|| "no home folder to keep the networks in: set KILN_NETS_DIR".into())
}

/// The library of `KILN_ORT`, the fetched one, or one that is installed.
fn runtime() -> Option<PathBuf> {
    if let Some(p) = env("KILN_ORT").map(PathBuf::from) {
        let inside = [p.join("lib").join(LIB), p.join(LIB)];
        return Some(if p.is_dir() { inside.into_iter().find(|p| p.is_file()).unwrap_or(p) } else { p });
    }
    let own = LIBRARY.as_ref().and_then(|f| Some(folder().ok()?.join(f.name)));
    let usual = ["/opt/homebrew/lib", "/usr/local/lib", "/usr/lib", "/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu"];
    own.into_iter().chain(usual.iter().map(|d| Path::new(d).join(LIB))).find(|p| p.is_file())
}

/// What is not on this computer yet.
pub fn missing(what: &[What]) -> Result<Vec<&'static File>, String> {
    let dir = folder()?;
    let mut v: Vec<&File> = what.iter().flat_map(|w| w.files()).filter(|f| !dir.join(f.name).is_file()).collect();
    if runtime().is_none() {
        v.push(LIBRARY.as_ref().ok_or("there is no ONNX Runtime to fetch for this computer: install one and set KILN_ORT to its library")?);
    }
    Ok(v)
}

/// The library and the network for this question.
pub fn here(what: What) -> Result<(PathBuf, PathBuf), String> {
    let lib = runtime().ok_or("ONNX Runtime is not here")?;
    let dir = folder()?;
    match what.files().iter().find(|f| !dir.join(f.name).is_file()) {
        Some(f) => Err(format!("{} is not here", dir.join(f.name).display())),
        None => Ok((lib, dir.join(what.files()[0].name))),
    }
}

/// Whole megabytes of these files.
pub fn megabytes(v: &[&File]) -> u64 {
    v.iter().map(|f| f.bytes).sum::<u64>().div_ceil(1_000_000)
}

fn long(p: &Path) -> u64 {
    std::fs::metadata(p).map_or(0, |m| m.len())
}

/// The sha256 of a file.
fn sum(p: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut h = Sha256::new();
    let mut b = vec![0u8; 1 << 20];
    loop {
        match f.read(&mut b) {
            Ok(0) => break,
            Ok(n) => h.update(&b[..n]),
            Err(e) => return Err(format!("{}: {e}", p.display())),
        }
    }
    Ok(h.finalize().iter().map(|x| format!("{x:02x}")).collect())
}

/// Fetches one file, if it is not there. `say`: called with the bytes that are here, a few times a second.
pub fn fetch(f: &File, say: &mut dyn FnMut(u64)) -> Result<(), String> {
    fetch_to(f, &folder()?, say)
}

/// [`fetch`] into a folder of your own.
pub fn fetch_to(f: &File, dir: &Path, say: &mut dyn FnMut(u64)) -> Result<(), String> {
    let to = dir.join(f.name);
    if to.is_file() {
        return Ok(());
    }
    let short = f.name.rsplit('/').next().unwrap_or(f.name);
    if env("KILN_ASSETS_NET").is_some_and(|v| v == "off") {
        return Err(format!("{short} is not here and downloads are off (KILN_ASSETS_NET=off)"));
    }
    let io = |e: std::io::Error| format!("{}: {e}", to.display());
    std::fs::create_dir_all(to.parent().unwrap_or(dir)).map_err(io)?;
    let part = PathBuf::from(format!("{}.part", to.display()));
    // two at once: the second waits for the first
    let lock = std::fs::OpenOptions::new().create(true).append(true).open(&part).map_err(io)?;
    while matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
        say(long(&part));
        std::thread::sleep(Duration::from_millis(500));
    }
    if to.is_file() {
        return Ok(());
    }
    if long(&part) > f.bytes {
        lock.set_len(0).map_err(io)?;
    }
    let (mut had, mut tries) = (long(&part), 0);
    while long(&part) < f.bytes {
        let mut c = Command::new("curl")
            .args(["-sS", "-f", "-L", "--max-redirs", "5", "--proto", "=https", "--proto-redir", "=https"])
            .args(["--connect-timeout", "10", "--speed-limit", "2000", "--speed-time", "60"])
            .args(["--max-filesize", &f.bytes.to_string(), "-A", "kiln", "-C", "-", "-o"])
            .arg(&part)
            .arg(f.url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("curl fetches {short}, and it does not start: {e}"))?;
        let ok = loop {
            match c.try_wait() {
                Ok(Some(s)) => break s.success(),
                Ok(None) => {
                    say(long(&part));
                    std::thread::sleep(Duration::from_millis(250));
                }
                Err(e) => return Err(io(e)),
            }
        };
        if ok {
            break;
        }
        // what came stays, the next try goes on from there
        let now = long(&part);
        tries = if now > had { 1 } else { tries + 1 };
        if tries > 3 {
            let mut t = String::new();
            let _ = c.stderr.take().map(|mut e| e.read_to_string(&mut t));
            return Err(format!("{short} did not come: {}", t.lines().last().unwrap_or("no answer").trim_start_matches("curl: ")));
        }
        had = now;
        std::thread::sleep(Duration::from_secs(1));
    }
    say(f.bytes);
    let is = sum(&part)?;
    if long(&part) != f.bytes || is != f.sha {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{short} is not the file it should be (sha256 {is}): thrown away"));
    }
    let Some(inside) = f.inside else { return std::fs::rename(&part, &to).map_err(io) };
    let out = PathBuf::from(format!("{}.out", to.display()));
    let file = std::fs::File::create(&out).map_err(io)?;
    let o = Command::new("tar").args(["-xzOf"]).arg(&part).arg(inside).stdin(Stdio::null()).stdout(file).stderr(Stdio::piped()).output();
    let o = o.map_err(|e| format!("tar unpacks {short}, and it does not start: {e}"))?;
    if !o.status.success() || long(&out) == 0 {
        let _ = std::fs::remove_file(&out);
        return Err(format!("{short} was not in its archive: {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("")));
    }
    std::fs::rename(&out, &to).map_err(io)?;
    let _ = std::fs::remove_file(&part);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file whose address leads nowhere: only what is on the disk already can make it whole.
    fn dud(name: &'static str, sha: &'static str) -> File {
        File { name, url: "https://127.0.0.1:9/none", bytes: 5, sha, inside: None }
    }

    #[test]
    fn a_finished_part_is_checked_and_a_wrong_one_thrown_away() {
        let dir = std::env::temp_dir().join(format!("kiln-nets-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("n")).unwrap();
        let hello = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        std::fs::write(dir.join("n/good.part"), "hello").unwrap();
        let mut seen = 0;
        fetch_to(&dud("n/good", hello), &dir, &mut |n| seen = n).unwrap();
        assert!(seen == 5 && std::fs::read(dir.join("n/good")).unwrap() == b"hello" && !dir.join("n/good.part").exists());
        std::fs::write(dir.join("n/bad.part"), "hullo").unwrap();
        let e = fetch_to(&dud("n/bad", hello), &dir, &mut |_| {}).unwrap_err();
        assert!(e.contains("not the file it should be") && !dir.join("n/bad").exists() && !dir.join("n/bad.part").exists(), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_address_is_fixed_and_safe() {
        for f in ALL.iter().chain(&LIBRARY) {
            assert!(f.url.starts_with("https://") && f.sha.len() == 64 && f.bytes > 0 && !f.name.starts_with('/'), "{f:?}");
            let fixed = f.url.contains("/releases/download/v1.32.0/") || f.url.split("/resolve/").nth(1).is_some_and(|t| t.find('/') == Some(40));
            assert!(fixed, "{}: a branch may change", f.url);
        }
    }
}

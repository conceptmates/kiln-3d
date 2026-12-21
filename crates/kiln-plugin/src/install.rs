//! `kiln-plugin install <dir|.zip|script.py>`: validate, then copy into a plugins root.
//! Installing never builds anything: the folder must already hold its entry file.
use crate::error::PluginError;
use crate::manifest::MANIFEST;
use crate::registry::{Origin, Plugin};
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 200 << 20;
const MAX_FILES: usize = 10_000;
const SKIP: [&str; 4] = ["target", ".git", "__pycache__", "node_modules"];

fn io(msg: impl Into<String>) -> PluginError {
    PluginError::new("E_INSTALL", msg, "")
}

struct Budget {
    bytes: u64,
    files: usize,
}

impl Budget {
    fn take(&mut self, n: u64) -> Result<(), PluginError> {
        self.bytes += n;
        self.files += 1;
        if self.bytes > MAX_BYTES || self.files > MAX_FILES {
            return Err(PluginError::new(
                "E_INSTALL",
                "plugin is too big (over 200 MB or 10k files)",
                "ship only the manifest, entry and data",
            ));
        }
        Ok(())
    }
}

fn copy_tree(src: &Path, dst: &Path, b: &mut Budget) -> Result<(), PluginError> {
    std::fs::create_dir_all(dst).map_err(|e| io(format!("mkdir {}: {e}", dst.display())))?;
    let rd = std::fs::read_dir(src).map_err(|e| io(format!("read {}: {e}", src.display())))?;
    for ent in rd.flatten() {
        let name = ent.file_name();
        if SKIP.iter().any(|s| name == *s) {
            continue;
        }
        let ft = ent.file_type().map_err(|e| io(e.to_string()))?;
        let (s, d) = (ent.path(), dst.join(&name));
        if ft.is_symlink() {
            continue; // never follow links out of the plugin folder
        } else if ft.is_dir() {
            copy_tree(&s, &d, b)?;
        } else if ft.is_file() {
            b.take(ent.metadata().map(|m| m.len()).unwrap_or(0))?;
            std::fs::copy(&s, &d).map_err(|e| io(format!("copy {}: {e}", s.display())))?;
        }
    }
    Ok(())
}

fn unzip(src: &Path, dst: &Path) -> Result<(), PluginError> {
    let f = std::fs::File::open(src).map_err(|e| io(format!("open {}: {e}", src.display())))?;
    let mut z =
        zip::ZipArchive::new(f).map_err(|e| io(format!("{} is not a zip: {e}", src.display())))?;
    let mut b = Budget { bytes: 0, files: 0 };
    for i in 0..z.len() {
        let mut e = z
            .by_index(i)
            .map_err(|e| io(format!("zip entry {i}: {e}")))?;
        let Some(rel) = e.enclosed_name() else {
            return Err(PluginError::new(
                "E_INSTALL",
                format!(
                    "zip entry {i} ({}) escapes the folder",
                    e.name().unwrap_or_default()
                ),
                "rebuild the zip with relative paths",
            ));
        };
        if rel
            .components()
            .any(|c| SKIP.iter().any(|s| c.as_os_str() == *s))
            || e.is_symlink()
        {
            continue;
        }
        let out = dst.join(&rel);
        if e.is_dir() {
            std::fs::create_dir_all(&out).map_err(|er| io(er.to_string()))?;
            continue;
        }
        b.take(e.size())?;
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|er| io(er.to_string()))?;
        }
        let mut w = std::fs::File::create(&out)
            .map_err(|er| io(format!("write {}: {er}", out.display())))?;
        let n = std::io::copy(&mut (&mut e).take(MAX_BYTES), &mut w)
            .map_err(|er| io(er.to_string()))?;
        if n > e.size() {
            return Err(io("zip entry larger than declared"));
        }
    }
    Ok(())
}

use std::io::Read;

/// The plugin folder inside an unpacked tree: the root, or its single subfolder.
fn find_plugin_dir(root: &Path) -> Option<PathBuf> {
    if root.join(MANIFEST).is_file() {
        return Some(root.to_path_buf());
    }
    let dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    match dirs.as_slice() {
        [one] if one.join(MANIFEST).is_file() => Some(one.clone()),
        _ => None,
    }
}

fn place(staged: &Path, dest: &Path, force: bool, what: &str) -> Result<(), PluginError> {
    if dest.exists() {
        if !force {
            return Err(PluginError::new(
                "E_INSTALL",
                format!("{what} is already installed at {}", dest.display()),
                "pass --force to replace it",
            ));
        }
        let old = dest.with_file_name(format!(
            ".old-{}-{}",
            std::process::id(),
            dest.file_name().unwrap().to_string_lossy()
        ));
        std::fs::rename(dest, &old).map_err(|e| io(format!("move old: {e}")))?;
        let r = std::fs::rename(staged, dest);
        if r.is_err() {
            let _ = std::fs::rename(&old, dest);
        } else if old.is_dir() {
            let _ = std::fs::remove_dir_all(&old);
        } else {
            let _ = std::fs::remove_file(&old);
        }
        return r.map_err(|e| io(format!("install: {e}")));
    }
    std::fs::rename(staged, dest).map_err(|e| io(format!("install: {e}")))
}

/// Install a plugin folder, a `.zip` of one, or a single `.py` script into `root`
/// (e.g. `~/.kiln/plugins`). Validates the manifest and entry first; refuses to replace an
/// installed plugin unless `force`.
///
/// ```no_run
/// let base = std::path::PathBuf::from("demo");
/// let src = base.join("src/hello");
/// std::fs::create_dir_all(&src).unwrap();
/// std::fs::write(src.join("hello.py"), "def hi(scene, args):\n    return []\n").unwrap();
/// std::fs::write(src.join("kiln-plugin.toml"), "name=\"hello\"\nversion=\"1\"\nkind=\"python\"\nentry=\"hello.py\"\n[[op]]\nname=\"hi\"\ndesc=\"hi\"\n").unwrap();
/// let p = kiln_plugin::install(&src, &base.join("plugins"), false).unwrap();
/// assert!(base.join("plugins/hello/hello.py").is_file());
/// assert_eq!(kiln_plugin::install(&src, &base.join("plugins"), false).unwrap_err().code, "E_INSTALL");
/// std::fs::remove_dir_all(&base).unwrap();
/// ```
pub fn install(src: &Path, root: &Path, force: bool) -> Result<Plugin, PluginError> {
    std::fs::create_dir_all(root).map_err(|e| io(format!("mkdir {}: {e}", root.display())))?;
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("");
    if src.is_file() && ext == "py" {
        let p = Plugin::script(src)?;
        let dest = root.join(format!("{}.py", p.manifest.name));
        let staged = root.join(format!(
            ".staging-{}-{}.py",
            std::process::id(),
            p.manifest.name
        ));
        std::fs::copy(src, &staged).map_err(|e| io(format!("copy: {e}")))?;
        place(
            &staged,
            &dest,
            force,
            &format!("script '{}'", p.manifest.name),
        )?;
        return Plugin::script(&dest).map(|mut s| {
            s.origin = Origin::User;
            s
        });
    }
    let staging = root.join(format!(".staging-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let result = (|| {
        let plugin_dir = if src.is_file() && ext == "zip" {
            let unpacked = staging.join("unzip");
            unzip(src, &unpacked)?;
            find_plugin_dir(&unpacked).ok_or_else(|| {
                PluginError::new(
                    "E_INSTALL",
                    "no kiln-plugin.toml in the zip",
                    "zip the plugin folder itself",
                )
            })?
        } else if src.is_dir() {
            src.to_path_buf()
        } else {
            return Err(PluginError::new(
                "E_INSTALL",
                format!("{} is not a folder, .zip or .py", src.display()),
                "kiln-plugin install <dir|file.zip|script.py>",
            ));
        };
        let p = Plugin::load_dir(&plugin_dir, Origin::User)?;
        let staged = staging.join("tree");
        copy_tree(&plugin_dir, &staged, &mut Budget { bytes: 0, files: 0 })?;
        let dest = root.join(&p.manifest.name);
        place(
            &staged,
            &dest,
            force,
            &format!("plugin '{}' {}", p.manifest.name, p.manifest.version),
        )?;
        Plugin::load_dir(&dest, Origin::User)
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn base(tag: &str) -> PathBuf {
        let d = crate::test_dir(&format!("inst-{tag}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const TOML: &str = "name=\"zipped\"\nversion=\"1\"\nkind=\"python\"\nentry=\"z.py\"\n[[op]]\nname=\"go\"\ndesc=\"d\"\n";

    fn zip_with(path: &Path, files: &[(&str, &str)]) {
        let f = std::fs::File::create(path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let o = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (n, body) in files {
            z.start_file(*n, o).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn zip_install_nested_folder_and_force() {
        let b = base("zip");
        let zp = b.join("p.zip");
        zip_with(
            &zp,
            &[
                ("zipped/kiln-plugin.toml", TOML),
                ("zipped/z.py", "def go(s,a): return []\n"),
                ("zipped/__pycache__/x.pyc", "x"),
            ],
        );
        let p = install(&zp, &b.join("plugins"), false).unwrap();
        assert_eq!(p.manifest.name, "zipped");
        assert!(!b.join("plugins/zipped/__pycache__").exists());
        assert!(install(&zp, &b.join("plugins"), false).is_err());
        assert!(install(&zp, &b.join("plugins"), true).is_ok());
        let left: Vec<_> = std::fs::read_dir(b.join("plugins"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
        let _ = std::fs::remove_dir_all(b);
    }

    #[test]
    fn zip_slip_and_missing_manifest_are_rejected() {
        let b = base("slip");
        let zp = b.join("evil.zip");
        zip_with(&zp, &[("../evil.py", "x"), ("kiln-plugin.toml", TOML)]);
        assert!(install(&zp, &b.join("plugins"), false)
            .unwrap_err()
            .msg
            .contains("escapes"));
        let zp2 = b.join("empty.zip");
        zip_with(&zp2, &[("readme.txt", "x")]);
        assert!(install(&zp2, &b.join("plugins"), false)
            .unwrap_err()
            .msg
            .contains("no kiln-plugin.toml"));
        assert!(!b.join("evil.py").exists());
        let _ = std::fs::remove_dir_all(b);
    }

    #[test]
    fn script_install() {
        let b = base("script");
        let s = b.join("Lift Up.py");
        std::fs::write(
            &s,
            "\"\"\"Lift.\"\"\"\ndef run(scene, args):\n    return []\n",
        )
        .unwrap();
        let p = install(&s, &b.join("plugins"), false).unwrap();
        assert_eq!(p.manifest.name, "lift_up");
        assert!(b.join("plugins/lift_up.py").is_file());
        let _ = std::fs::remove_dir_all(b);
    }
}

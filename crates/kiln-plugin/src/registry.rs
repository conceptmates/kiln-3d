//! Discovery: plugin folders (`<root>/<name>/kiln-plugin.toml`) and plain scripts
//! (`<root>/<name>.py` with `def run(scene, args)`). Roots are searched in order; the first root
//! that has a name wins (project `./plugins` before user `~/.kiln/plugins`).
use crate::error::PluginError;
use crate::manifest::{Capability, Manifest, OpSpec, PluginKind, MANIFEST};
use crate::schema;
use std::path::{Path, PathBuf};

/// Where a plugin was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// An extra root given on the command line (`--dir`).
    Dir,
    /// `<project>/plugins`.
    Project,
    /// `$KILN_HOME/plugins` (default `~/.kiln/plugins`).
    User,
    /// A script passed directly (`run-script file.py`).
    Adhoc,
}

/// A discovered plugin.
#[derive(Clone, Debug, PartialEq)]
pub struct Plugin {
    pub manifest: Manifest,
    /// Plugin folder (for scripts: the folder holding the script).
    pub dir: PathBuf,
    pub origin: Origin,
    /// A plain script without a manifest.
    pub script: bool,
}

impl Plugin {
    /// Absolute path of the entry file.
    ///
    /// ```
    /// let p = kiln_plugin::Plugin::script(std::path::Path::new("/x/lift.py")).unwrap();
    /// assert_eq!(p.entry(), std::path::PathBuf::from("/x/lift.py"));
    /// ```
    pub fn entry(&self) -> PathBuf {
        self.dir.join(&self.manifest.entry)
    }

    /// Load a plugin folder.
    pub fn load_dir(dir: &Path, origin: Origin) -> Result<Plugin, PluginError> {
        let text = std::fs::read_to_string(dir.join(MANIFEST)).map_err(|e| {
            PluginError::new(
                "E_MANIFEST",
                format!("read {}: {e}", dir.join(MANIFEST).display()),
                "",
            )
        })?;
        let manifest = Manifest::parse(&text)?;
        let entry = dir.join(&manifest.entry);
        if !entry.is_file() {
            return Err(PluginError::new(
                "E_MANIFEST",
                format!("{}: entry '{}' not found", manifest.name, manifest.entry),
                match manifest.kind {
                    PluginKind::Wasm => {
                        "build the .wasm into the plugin folder (see its build script)"
                    }
                    PluginKind::Python => "put the .py file next to kiln-plugin.toml",
                },
            ));
        }
        Ok(Plugin {
            manifest,
            dir: dir.to_path_buf(),
            origin,
            script: false,
        })
    }

    /// A plain Python script as a one-op plugin (`run`), granted `scene.read` + `scene.edit`.
    /// The docstring's first line is the description; a docstring line
    /// `kiln: selection=true args={json schema}` declares a selection and args.
    ///
    /// ```no_run
    /// let dir = std::path::PathBuf::from("scripts").join(format!("kp-doc-{}", std::process::id()));
    /// std::fs::create_dir_all(&dir).unwrap();
    /// let f = dir.join("lift.py");
    /// std::fs::write(&f, "\"\"\"Lift things up.\n\nkiln: selection=true args={\"type\":\"object\",\"properties\":{\"dz\":{\"type\":\"number\",\"default\":1}}}\n\"\"\"\ndef run(scene, args):\n    return []\n").unwrap();
    /// let p = kiln_plugin::Plugin::script(&f).unwrap();
    /// assert_eq!(p.manifest.ops[0].desc, "Lift things up.");
    /// assert!(p.manifest.ops[0].selection);
    /// std::fs::remove_dir_all(&dir).unwrap();
    /// ```
    pub fn script(path: &Path) -> Result<Plugin, PluginError> {
        if path.extension().is_none_or(|e| e != "py") {
            return Err(PluginError::new(
                "E_NOT_FOUND",
                format!("{} is not a .py script", path.display()),
                "scripts are .py files with def run(scene, args)",
            ));
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let name = stem.to_ascii_lowercase().replace([' ', '.'], "_");
        if !crate::valid_name(&name) {
            return Err(PluginError::new(
                "E_MANIFEST",
                format!("bad script name '{stem}'"),
                "name scripts like align_to_floor.py",
            ));
        }
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let (desc, selection, args) = script_header(&text)?;
        let file = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let manifest = Manifest {
            name,
            version: "script".into(),
            kind: PluginKind::Python,
            entry: file,
            abi: crate::ABI_VERSION,
            description: desc.clone(),
            caps: vec![Capability::SceneRead, Capability::SceneEdit],
            assets: vec![],
            limits: Default::default(),
            ops: vec![OpSpec {
                name: "run".into(),
                desc,
                selection,
                args,
            }],
        };
        let dir = path
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        Ok(Plugin {
            manifest,
            dir,
            origin: Origin::Adhoc,
            script: true,
        })
    }
}

fn script_header(text: &str) -> Result<(String, bool, serde_json::Value), PluginError> {
    let mut desc = String::new();
    let mut selection = false;
    let mut args = serde_json::json!({"type": "object", "additionalProperties": true});
    let body = text
        .lines()
        .skip_while(|l| l.trim().is_empty() || l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let q = if body.starts_with("\"\"\"") {
        "\"\"\""
    } else if body.starts_with("'''") {
        "'''"
    } else {
        ""
    };
    if !q.is_empty() {
        let rest = &body[3..];
        let doc = &rest[..rest.find(q).unwrap_or(rest.len())];
        desc = doc
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
            .to_string();
        for l in doc.lines().map(str::trim) {
            let Some(kv) = l.strip_prefix("kiln:") else {
                continue;
            };
            let kv = kv.trim();
            let (head, json) = match kv.find("args=") {
                Some(i) => (&kv[..i], Some(&kv[i + 5..])),
                None => (kv, None),
            };
            selection = head.split_whitespace().any(|w| w == "selection=true");
            if let Some(j) = json {
                args = serde_json::from_str(j.trim()).map_err(|e| {
                    PluginError::new(
                        "E_MANIFEST",
                        format!("script args is not JSON: {e}"),
                        "kiln: args={\"type\":\"object\",...}",
                    )
                })?;
                schema::check_schema(&args).map_err(|m| {
                    PluginError::new("E_MANIFEST", format!("script args schema: {m}"), "")
                })?;
            }
        }
    }
    if desc.is_empty() {
        desc = "custom script".into();
    }
    Ok((desc, selection, args))
}

/// All plugins found in the search roots.
#[derive(Clone, Debug, Default)]
pub struct Registry {
    pub plugins: Vec<Plugin>,
    /// Folders that look like plugins but failed to load.
    pub broken: Vec<(PathBuf, PluginError)>,
}

/// `$KILN_HOME` or `~/.kiln`.
///
/// ```
/// assert!(kiln_plugin::kiln_home().ends_with(".kiln") || std::env::var_os("KILN_HOME").is_some());
/// ```
pub fn kiln_home() -> PathBuf {
    if let Some(h) = std::env::var_os("KILN_HOME") {
        return PathBuf::from(h);
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".kiln")
}

impl Registry {
    /// Default roots: `<project>/plugins` then `kiln_home()/plugins`.
    ///
    /// ```
    /// let r = kiln_plugin::Registry::default_roots(std::path::Path::new("/p"));
    /// assert_eq!(r[0].0, std::path::PathBuf::from("/p/plugins"));
    /// ```
    pub fn default_roots(project: &Path) -> Vec<(PathBuf, Origin)> {
        vec![
            (project.join("plugins"), Origin::Project),
            (kiln_home().join("plugins"), Origin::User),
        ]
    }

    /// Scan roots in order; the first root with a given name wins. Missing roots are skipped.
    ///
    /// ```
    /// let r = kiln_plugin::Registry::discover(&[(std::path::PathBuf::from("/nonexistent"), kiln_plugin::Origin::Project)]);
    /// assert!(r.plugins.is_empty());
    /// ```
    pub fn discover(roots: &[(PathBuf, Origin)]) -> Registry {
        let mut reg = Registry::default();
        for (root, origin) in roots {
            let root = root.canonicalize().unwrap_or_else(|_| root.clone());
            let Ok(rd) = std::fs::read_dir(&root) else {
                continue;
            };
            let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
            entries.sort();
            for p in entries {
                let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if fname.starts_with('.') || fname.starts_with('_') {
                    continue;
                }
                let loaded = if p.is_dir() && p.join(MANIFEST).is_file() {
                    Plugin::load_dir(&p, *origin)
                } else if p.is_file() && p.extension().is_some_and(|e| e == "py") {
                    Plugin::script(&p).map(|mut s| {
                        s.origin = *origin;
                        s
                    })
                } else {
                    continue;
                };
                match loaded {
                    Ok(pl) => {
                        if !reg
                            .plugins
                            .iter()
                            .any(|q| q.manifest.name == pl.manifest.name)
                        {
                            reg.plugins.push(pl);
                        }
                    }
                    Err(e) => reg.broken.push((p, e)),
                }
            }
        }
        reg
    }

    /// Plugin by name.
    pub fn get(&self, name: &str) -> Option<&Plugin> {
        self.plugins.iter().find(|p| p.manifest.name == name)
    }

    /// Add (or replace) a plugin, e.g. an ad-hoc script.
    pub fn insert(&mut self, p: Plugin) {
        self.plugins.retain(|q| q.manifest.name != p.manifest.name);
        self.plugins.push(p);
    }

    /// Resolve `plugin.op`, or `plugin` when it has exactly one op.
    ///
    /// ```
    /// let r = kiln_plugin::Registry::default();
    /// assert_eq!(r.resolve("nope.x").unwrap_err().code, "E_NOT_FOUND");
    /// ```
    pub fn resolve(&self, target: &str) -> Result<(&Plugin, &OpSpec), PluginError> {
        let target = target.strip_prefix("plugin:").unwrap_or(target);
        let (pn, on) = match target.split_once('.') {
            Some((p, o)) => (p, Some(o)),
            None => (target, None),
        };
        let names = || {
            let n: Vec<&str> = self
                .plugins
                .iter()
                .map(|p| p.manifest.name.as_str())
                .collect();
            if n.is_empty() {
                "no plugins installed (kiln-plugin install <dir>)".to_string()
            } else {
                format!("installed: {}", n.join(" "))
            }
        };
        let p = self
            .get(pn)
            .ok_or_else(|| PluginError::new("E_NOT_FOUND", format!("no plugin '{pn}'"), names()))?;
        let ops = &p.manifest.ops;
        let op = match on {
            Some(o) => p.manifest.op(o),
            None if ops.len() == 1 => ops.first(),
            None => None,
        };
        let op = op.ok_or_else(|| {
            let all: Vec<String> = ops.iter().map(|o| format!("{pn}.{}", o.name)).collect();
            PluginError::new(
                "E_NOT_FOUND",
                format!("plugin '{pn}' has no op '{}'", on.unwrap_or("")),
                format!("ops: {}", all.join(" ")),
            )
        })?;
        Ok((p, op))
    }

    /// Compact, token-cheap listing: one line per operator
    /// (`plugin` alone when it has one op), `call args | desc [kind caps]`; broken plugins as `! path: error`.
    ///
    /// ```
    /// assert_eq!(kiln_plugin::Registry::default().describe(), "plugins: none\n");
    /// ```
    pub fn describe(&self) -> String {
        if self.plugins.is_empty() && self.broken.is_empty() {
            return "plugins: none\n".into();
        }
        let mut out = String::new();
        for p in &self.plugins {
            let m = &p.manifest;
            let kind = if p.script { "script" } else { m.kind.keyword() };
            let caps: Vec<&str> = if p.script {
                vec![]
            } else {
                m.caps.iter().map(|c| c.short()).collect()
            };
            let tail = if caps.is_empty() {
                format!("[{kind}]")
            } else {
                format!("[{kind} {}]", caps.join(","))
            };
            for op in &m.ops {
                let call = if m.ops.len() == 1 {
                    m.name.clone()
                } else {
                    format!("{}.{}", m.name, op.name)
                };
                let mut args = schema::summary(&op.args);
                if op.selection {
                    args = if args.is_empty() {
                        "sel".into()
                    } else {
                        format!("sel {args}")
                    };
                }
                let sep = if args.is_empty() { "" } else { " " };
                out.push_str(&format!("{call}{sep}{args} | {} {tail}\n", op.desc));
            }
        }
        for (path, e) in &self.broken {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("?");
            out.push_str(&format!("! {name}: {} {}\n", e.code, e.msg));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = crate::test_dir(&format!("reg-{tag}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_plugin(root: &Path, name: &str, version: &str) {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("p.py"), "def go(scene, args):\n    return []\n").unwrap();
        std::fs::write(
            d.join(MANIFEST),
            format!("name=\"{name}\"\nversion=\"{version}\"\nkind=\"python\"\nentry=\"p.py\"\ncapabilities=[\"scene.edit\"]\n[[op]]\nname=\"go\"\ndesc=\"do it\"\n"),
        )
        .unwrap();
    }

    #[test]
    fn project_wins_and_broken_are_listed() {
        let (proj, user) = (tmp("proj"), tmp("user"));
        write_plugin(&proj, "dup", "2.0");
        write_plugin(&user, "dup", "1.0");
        write_plugin(&user, "only-user", "1.0");
        std::fs::create_dir_all(user.join("bad")).unwrap();
        std::fs::write(user.join("bad").join(MANIFEST), "name = 3").unwrap();
        let r = Registry::discover(&[
            (proj.clone(), Origin::Project),
            (user.clone(), Origin::User),
        ]);
        assert_eq!(r.get("dup").unwrap().manifest.version, "2.0");
        assert_eq!(r.get("dup").unwrap().origin, Origin::Project);
        assert!(r.get("only-user").is_some());
        assert_eq!(r.broken.len(), 1);
        let d = r.describe();
        assert!(d.contains("dup | do it [python edit]"), "{d}");
        assert!(d.contains("! bad: E_MANIFEST"), "{d}");
        assert_eq!(r.resolve("dup").unwrap().1.name, "go");
        assert_eq!(r.resolve("plugin:dup.go").unwrap().1.name, "go");
        assert!(r.resolve("dup.nope").unwrap_err().hint.contains("dup.go"));
        let _ = std::fs::remove_dir_all(proj);
        let _ = std::fs::remove_dir_all(user);
    }

    #[test]
    fn missing_entry_is_broken() {
        let root = tmp("noentry");
        write_plugin(&root, "x", "1");
        std::fs::remove_file(root.join("x").join("p.py")).unwrap();
        let r = Registry::discover(&[(root.clone(), Origin::Project)]);
        assert!(r.broken[0].1.msg.contains("entry 'p.py' not found"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn script_header_variants() {
        let (d, s, _) = script_header("#!/usr/bin/env python3\n'''Do X.'''\n").unwrap();
        assert_eq!((d.as_str(), s), ("Do X.", false));
        let (d, _, a) = script_header("x = 1\n").unwrap();
        assert_eq!(d, "custom script");
        assert_eq!(a["additionalProperties"], true);
        assert!(script_header("\"\"\"d\nkiln: args={bad\n\"\"\"").is_err());
    }
}

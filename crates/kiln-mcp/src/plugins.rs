//! Plugins in kiln-mcp (`docs/PLUGINS.md`): `run code="plugin:<name>[.<op>] {json args}"` runs a
//! kiln-plugin operator (WASM or Python) on the open scene. The host checks the proposal and
//! applies it to a copy; the server commits that copy like an `edit` (one rev, lint lines,
//! `check=fast`). Plugin errors pass through unchanged (`CODE: msg; hint: h`).
//!
//! Discovery: the project's `plugins/`, then `~/.kiln/plugins/` (`$KILN_HOME`). It runs again when
//! a call names a plugin not seen yet, so a dropped-in folder works without a restart.
//!
//! Feature `plugins` (default) builds the host in; without it plugin calls answer `E_NO_PLUGINS`
//! and `scene open` lists none (a lean `kiln` without wasmtime).
use crate::out::ToolError;
use kiln_ir::Scene;
#[cfg(feature = "plugins")]
use kiln_plugin::{schema, Host, HostConfig, PluginError, Registry};
use serde_json::{Map, Value};
use std::path::Path;
#[cfg(feature = "plugins")]
use std::path::PathBuf;

/// Prefix of a plugin call in `run code=`.
pub const PREFIX: &str = "plugin:";

/// Byte cap of the `scene open` plugin line (longer lists end with `+N more`).
pub const LINE_CAP: usize = 600;

const EXAMPLE: &str =
    r#"code="plugin:array {\"count\":3,\"offset\":[0.15,0,0],\"sel\":\"Bottle\"}""#;

/// The plugin host for one project folder.
#[cfg(feature = "plugins")]
pub struct Plugins {
    host: Host,
    dir: PathBuf,
}

/// A plugin's proposal applied to a copy of the scene, ready to commit.
pub struct Applied {
    pub scene: Scene,
    /// New files written (`assets.write`), relative to the scene folder.
    pub files: Vec<String>,
    /// To remove them again when the commit fails.
    #[cfg(feature = "plugins")]
    pub written: kiln_plugin::files::Written,
    /// The plugin's one-line log.
    pub log: String,
    /// Render requests (`render.request` capability), for the agent to act on.
    pub render: Vec<Value>,
}

#[cfg(feature = "plugins")]
fn config() -> HostConfig {
    HostConfig {
        cache_dir: Some(kiln_plugin::kiln_home().join("cache").join("wasm")),
        ..Default::default()
    }
}

/// A plugin error as a tool error, unchanged.
///
/// ```
/// let e = kiln_plugin::PluginError::new("E_SEL", "array.array needs a selection", "pass sel=<names>");
/// assert_eq!(kiln_mcp::plugins::tool_error(e).to_string(), "E_SEL: array.array needs a selection; hint: pass sel=<names>");
/// ```
#[cfg(feature = "plugins")]
pub fn tool_error(e: PluginError) -> ToolError {
    ToolError::new(e.code, e.msg, e.hint)
}

#[cfg(feature = "plugins")]
fn errs(v: Vec<PluginError>) -> Vec<ToolError> {
    v.into_iter().map(tool_error).collect()
}

/// Split `plugin:<target> {json}` into the target and its args object. `None` when `code` is
/// not a plugin call. An empty target asks for the full listing.
///
/// ```
/// use kiln_mcp::plugins::parse_call;
/// let (t, a) = parse_call(r#"plugin:array {"count":3}"#).unwrap().unwrap();
/// assert_eq!((t.as_str(), a["count"].as_i64()), ("array", Some(3)));
/// assert_eq!(parse_call("plugin:scatter.scatter").unwrap().unwrap().0, "scatter.scatter");
/// assert!(parse_call("plugin:array [1]").unwrap().is_err());
/// assert!(parse_call("print(1)").is_none());
/// ```
pub fn parse_call(code: &str) -> Option<Result<(String, Value), ToolError>> {
    let rest = code.trim().strip_prefix(PREFIX)?;
    let (target, args) = match rest.find(|c: char| c.is_whitespace() || c == '{') {
        Some(i) => (rest[..i].trim(), rest[i..].trim()),
        None => (rest.trim(), ""),
    };
    let args = if args.is_empty() {
        Ok(Value::Object(Map::new()))
    } else {
        match serde_json::from_str::<Value>(args) {
            Ok(v @ Value::Object(_)) => Ok(v),
            Ok(_) => Err("plugin args must be one JSON object".to_string()),
            Err(e) => Err(format!("plugin args are not JSON: {e}")),
        }
    };
    Some(
        args.map(|a| (target.to_string(), a))
            .map_err(|m| ToolError::new("E_ARG", m, EXAMPLE)),
    )
}

/// First clause of a description, at most 64 chars, cut at a word.
#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
fn short(desc: &str) -> String {
    let d = desc
        .split(" (")
        .next()
        .unwrap_or(desc)
        .trim()
        .trim_end_matches('.');
    if d.len() <= 64 {
        return d.to_string();
    }
    let mut cut = 64;
    while !d.is_char_boundary(cut) {
        cut -= 1;
    }
    let head = &d[..cut];
    head[..head.rfind(' ').unwrap_or(cut)].to_string()
}

#[cfg(feature = "plugins")]
impl Plugins {
    /// Discover the plugins for a project folder.
    ///
    /// ```
    /// let p = kiln_mcp::plugins::Plugins::discover(std::path::Path::new("/nonexistent"));
    /// println!("{}", p.line()); // "" unless ~/.kiln/plugins holds some
    /// ```
    pub fn discover(dir: &Path) -> Plugins {
        Plugins {
            host: Host::new(Registry::discover(&Registry::default_roots(dir)), config()),
            dir: dir.to_path_buf(),
        }
    }

    /// The `scene open` line: `plugins: name(args) what it does; ...`, plus a `! plugin` line
    /// per broken one. Empty when there are none.
    pub fn line(&self) -> String {
        let reg = self.host.registry();
        let mut items = vec![];
        for p in &reg.plugins {
            let m = &p.manifest;
            for op in &m.ops {
                let call = if m.ops.len() == 1 {
                    m.name.clone()
                } else {
                    format!("{}.{}", m.name, op.name)
                };
                let mut a = schema::summary(&op.args);
                if op.selection {
                    a = if a.is_empty() {
                        "sel".into()
                    } else {
                        format!("sel {a}")
                    };
                }
                items.push(format!("{call}({a}) {}", short(&op.desc)));
            }
        }
        let mut out = String::new();
        if !items.is_empty() {
            out = "plugins:".to_string();
            for (i, it) in items.iter().enumerate() {
                if out.len() + it.len() > LINE_CAP && i > 0 {
                    out += &format!(" +{} more (run code=plugin: lists all)", items.len() - i);
                    break;
                }
                out += if i == 0 { " " } else { "; " };
                out += it;
            }
        }
        for (path, e) in &reg.broken {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("?");
            if !out.is_empty() {
                out += "\n";
            }
            out += &format!("! plugin {name} not loaded: {e}");
        }
        out
    }

    /// Full listing, one line per operator (`run code=plugin:`).
    pub fn describe(&self) -> String {
        self.host.describe()
    }

    /// Run `target` with `args` (`args.sel` = selector) on `scene` and apply its proposal to a
    /// copy. Looks for plugins again first when `target` is unknown.
    pub fn apply(
        &mut self,
        scene: &Scene,
        target: &str,
        args: &Value,
    ) -> Result<Applied, Vec<ToolError>> {
        if self.host.registry().resolve(target).is_err() {
            *self = Plugins::discover(&self.dir);
        }
        let p = self
            .host
            .propose(scene, &self.dir, target, args, None)
            .map_err(errs)?;
        let mut new = scene.clone();
        let w = self.host.write_files(&self.dir, &p).map_err(errs)?;
        kiln_plugin::apply(&mut new, &p)
            .inspect_err(|_| w.undo())
            .map_err(errs)?;
        Ok(Applied {
            scene: new,
            files: p.files.iter().map(|f| f.path.clone()).collect(),
            written: w,
            log: p.log,
            render: p.render,
        })
    }
}

/// Without feature `plugins`: no host; plugin calls answer `E_NO_PLUGINS`.
#[cfg(not(feature = "plugins"))]
pub struct Plugins;

#[cfg(not(feature = "plugins"))]
fn not_built() -> ToolError {
    ToolError::new(
        "E_NO_PLUGINS",
        "plugins are not built into this kiln",
        "rebuild with --features plugins",
    )
}

#[cfg(not(feature = "plugins"))]
impl Plugins {
    /// No discovery without the feature.
    ///
    /// ```
    /// let p = kiln_mcp::plugins::Plugins::discover(std::path::Path::new("."));
    /// assert_eq!(p.line(), "");
    /// ```
    pub fn discover(_dir: &Path) -> Plugins {
        Plugins
    }

    /// Nothing to list at `scene open`.
    pub fn line(&self) -> String {
        String::new()
    }

    /// The listing says why it is empty.
    pub fn describe(&self) -> String {
        not_built().to_string()
    }

    /// Always `E_NO_PLUGINS`.
    pub fn apply(
        &mut self,
        _scene: &Scene,
        _target: &str,
        _args: &Value,
    ) -> Result<Applied, Vec<ToolError>> {
        Err(vec![not_built()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_cuts_at_clause_and_word() {
        assert_eq!(
            short(
                "duplicate the selection N times along an offset (relative=offset in bbox sizes)"
            ),
            "duplicate the selection N times along an offset"
        );
        assert_eq!(short("Drop it."), "Drop it");
        let s = short(&"word ".repeat(30));
        assert!(s.len() <= 64 && s.ends_with("word"));
    }
}

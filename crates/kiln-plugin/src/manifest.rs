//! `kiln-plugin.toml`: name, version, kind, entry, capabilities, limits and operators.
//!
//! ```toml
//! name = "array"
//! version = "0.1.0"
//! kind = "wasm"                         # wasm | python
//! entry = "array.wasm"
//! capabilities = ["scene.read", "scene.edit"]
//! assets = []                           # files readable with "assets.read" (project-relative)
//!
//! [[op]]
//! name = "array"
//! desc = "duplicate the selection N times along an offset"
//! selection = true                      # needs a non-empty `sel`
//! args = '{"type":"object","properties":{"count":{"type":"integer","minimum":1,"default":2}}}'
//! ```
use crate::error::PluginError;
use crate::schema;
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;

/// The manifest file name.
pub const MANIFEST: &str = "kiln-plugin.toml";

/// The only WASM/JSON ABI version this host speaks.
pub const ABI_VERSION: u32 = 1;

/// Plugin implementation kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginKind {
    Wasm,
    Python,
}

impl PluginKind {
    /// Keyword as written in the manifest.
    ///
    /// ```
    /// assert_eq!(kiln_plugin::PluginKind::Wasm.keyword(), "wasm");
    /// ```
    pub fn keyword(self) -> &'static str {
        match self {
            PluginKind::Wasm => "wasm",
            PluginKind::Python => "python",
        }
    }
}

/// What a plugin may see and do. Everything is denied unless listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    /// See the whole scene (without it: only the selected objects).
    SceneRead,
    /// Return edits (without it any edit is rejected).
    SceneEdit,
    /// Read the files listed in `assets` (WASM: `kiln.read_asset`; Python: `open`).
    AssetsRead,
    /// Return render requests (the caller decides whether to render).
    RenderRequest,
    /// Return new files for the host to write under the scene folder ([`crate::files`]).
    AssetsWrite,
    /// Network access (Python only; WASM has no network import in ABI 1).
    Net,
}

impl Capability {
    /// All capabilities with their manifest keywords.
    pub const ALL: [(Capability, &'static str); 6] = [
        (Capability::SceneRead, "scene.read"),
        (Capability::SceneEdit, "scene.edit"),
        (Capability::AssetsRead, "assets.read"),
        (Capability::AssetsWrite, "assets.write"),
        (Capability::RenderRequest, "render.request"),
        (Capability::Net, "net"),
    ];

    /// Parse a manifest keyword.
    ///
    /// ```
    /// use kiln_plugin::Capability;
    /// assert_eq!(Capability::parse("scene.edit"), Some(Capability::SceneEdit));
    /// assert_eq!(Capability::parse("fs"), None);
    /// ```
    pub fn parse(s: &str) -> Option<Capability> {
        Self::ALL.iter().find(|(_, k)| *k == s).map(|(c, _)| *c)
    }

    /// Manifest keyword.
    ///
    /// ```
    /// assert_eq!(kiln_plugin::Capability::Net.keyword(), "net");
    /// ```
    pub fn keyword(self) -> &'static str {
        Self::ALL.iter().find(|(c, _)| *c == self).unwrap().1
    }

    /// Short form used in the compact listing.
    ///
    /// ```
    /// assert_eq!(kiln_plugin::Capability::SceneEdit.short(), "edit");
    /// ```
    pub fn short(self) -> &'static str {
        match self {
            Capability::SceneRead => "read",
            Capability::SceneEdit => "edit",
            Capability::AssetsRead => "assets",
            Capability::AssetsWrite => "write",
            Capability::RenderRequest => "render",
            Capability::Net => "net",
        }
    }
}

/// One operator a plugin exports.
#[derive(Clone, Debug, PartialEq)]
pub struct OpSpec {
    pub name: String,
    /// One line.
    pub desc: String,
    /// The operator needs a non-empty selection (`sel`).
    pub selection: bool,
    /// JSON Schema (subset, see [`crate::schema`]) for the args object.
    pub args: Value,
}

/// Per-plugin limits (capped by the host's [`crate::Limits`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ManifestLimits {
    pub timeout_ms: Option<u64>,
    pub memory_mb: Option<u64>,
}

/// A parsed, validated manifest.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub kind: PluginKind,
    pub entry: String,
    pub abi: u32,
    pub description: String,
    pub caps: Vec<Capability>,
    pub assets: Vec<String>,
    pub limits: ManifestLimits,
    pub ops: Vec<OpSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    name: String,
    version: String,
    kind: String,
    entry: String,
    #[serde(default)]
    abi: Option<u32>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    assets: Vec<String>,
    #[serde(default)]
    net: Option<bool>,
    #[serde(default)]
    limits: Option<RawLimits>,
    #[serde(default, rename = "op")]
    ops: Vec<RawOp>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLimits {
    timeout_ms: Option<u64>,
    memory_mb: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOp {
    name: String,
    desc: String,
    #[serde(default)]
    selection: bool,
    #[serde(default)]
    args: Option<toml::Value>,
}

fn bad(msg: impl Into<String>, hint: impl Into<String>) -> PluginError {
    PluginError::new("E_MANIFEST", msg, hint)
}

/// Plugin and operator names: `[a-z0-9_-]`, starting with a letter, at most 40 chars.
///
/// ```
/// assert!(kiln_plugin::valid_name("tree-gen2"));
/// assert!(!kiln_plugin::valid_name("../x"));
/// ```
pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 40
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn toml_to_json(v: toml::Value) -> Value {
    match v {
        toml::Value::String(s) => Value::String(s),
        toml::Value::Integer(i) => Value::from(i),
        toml::Value::Float(f) => Value::from(f),
        toml::Value::Boolean(b) => Value::Bool(b),
        toml::Value::Datetime(d) => Value::String(d.to_string()),
        toml::Value::Array(a) => Value::Array(a.into_iter().map(toml_to_json).collect()),
        toml::Value::Table(t) => {
            Value::Object(t.into_iter().map(|(k, v)| (k, toml_to_json(v))).collect())
        }
    }
}

impl Manifest {
    /// Parse and validate manifest text.
    ///
    /// ```
    /// let m = kiln_plugin::Manifest::parse(r#"
    /// name = "hello"
    /// version = "0.1.0"
    /// kind = "python"
    /// entry = "hello.py"
    /// capabilities = ["scene.read"]
    /// [[op]]
    /// name = "hi"
    /// desc = "say hi"
    /// "#).unwrap();
    /// assert_eq!(m.ops[0].name, "hi");
    /// assert!(kiln_plugin::Manifest::parse("name = 1").is_err());
    /// ```
    pub fn parse(text: &str) -> Result<Manifest, PluginError> {
        let raw: RawManifest = toml::from_str(text).map_err(|e| {
            let msg = e.message().to_string();
            bad(
                format!("kiln-plugin.toml: {msg}"),
                "fields: name version kind entry capabilities assets limits [[op]]",
            )
        })?;
        if !valid_name(&raw.name) {
            return Err(bad(
                format!("bad plugin name '{}'", raw.name),
                "use lowercase letters, digits, '-' or '_' (max 40)",
            ));
        }
        let kind = match raw.kind.as_str() {
            "wasm" => PluginKind::Wasm,
            "python" => PluginKind::Python,
            k => {
                return Err(bad(
                    format!("unknown kind '{k}'"),
                    "kind = \"wasm\" | \"python\"",
                ))
            }
        };
        if raw.entry.is_empty()
            || Path::new(&raw.entry).is_absolute()
            || raw.entry.split(['/', '\\']).any(|c| c == "..")
        {
            return Err(bad(
                format!("bad entry '{}'", raw.entry),
                "a file inside the plugin folder, e.g. entry = \"plugin.wasm\"",
            ));
        }
        let abi = raw.abi.unwrap_or(ABI_VERSION);
        if abi != ABI_VERSION {
            return Err(PluginError::new(
                "E_ABI",
                format!("plugin wants ABI {abi}, host speaks {ABI_VERSION}"),
                "rebuild the plugin against ABI 1",
            ));
        }
        let mut caps = vec![];
        for c in &raw.capabilities {
            let cap = Capability::parse(c).ok_or_else(|| {
                let all: Vec<&str> = Capability::ALL.iter().map(|(_, k)| *k).collect();
                bad(
                    format!("unknown capability '{c}'"),
                    format!("one of: {}", all.join(" ")),
                )
            })?;
            if !caps.contains(&cap) {
                caps.push(cap);
            }
        }
        if raw.net == Some(true) && !caps.contains(&Capability::Net) {
            caps.push(Capability::Net);
        }
        caps.sort();
        if !raw.assets.is_empty() && !caps.contains(&Capability::AssetsRead) {
            return Err(bad(
                "assets listed without the assets.read capability",
                "add \"assets.read\" to capabilities or drop assets",
            ));
        }
        for a in &raw.assets {
            if Path::new(a).is_absolute() || a.split(['/', '\\']).any(|c| c == "..") {
                return Err(bad(
                    format!("bad asset path '{a}'"),
                    "asset paths are project-relative, without '..'",
                ));
            }
        }
        if raw.ops.is_empty() {
            return Err(bad(
                "no operators",
                "add at least one [[op]] with name and desc",
            ));
        }
        let mut ops: Vec<OpSpec> = vec![];
        for o in raw.ops {
            if !valid_name(&o.name) || o.name.contains('-') {
                return Err(bad(
                    format!("bad op name '{}'", o.name),
                    "use lowercase letters, digits and '_'",
                ));
            }
            if ops.iter().any(|p| p.name == o.name) {
                return Err(bad(
                    format!("duplicate op '{}'", o.name),
                    "op names are unique",
                ));
            }
            if o.desc.trim().is_empty() || o.desc.contains('\n') {
                return Err(bad(
                    format!("op '{}': desc must be one line", o.name),
                    "desc = \"...\"",
                ));
            }
            let args = match o.args.map(toml_to_json) {
                None => serde_json::json!({"type": "object"}),
                Some(Value::String(s)) => serde_json::from_str(&s).map_err(|e| {
                    bad(
                        format!("op '{}': args is not JSON: {e}", o.name),
                        "args = '{\"type\":\"object\"}'",
                    )
                })?,
                Some(v) => v,
            };
            schema::check_schema(&args).map_err(|m| {
                bad(
                    format!("op '{}': args schema: {m}", o.name),
                    "a JSON schema with type properties required items minItems maxItems minimum maximum enum default description",
                )
            })?;
            ops.push(OpSpec {
                name: o.name,
                desc: o.desc.trim().to_string(),
                selection: o.selection,
                args,
            });
        }
        let limits = raw
            .limits
            .map_or(ManifestLimits::default(), |l| ManifestLimits {
                timeout_ms: l.timeout_ms,
                memory_mb: l.memory_mb,
            });
        Ok(Manifest {
            name: raw.name,
            version: raw.version,
            kind,
            entry: raw.entry,
            abi,
            description: raw.description,
            caps,
            assets: raw.assets,
            limits,
            ops,
        })
    }

    /// Does the manifest grant `c`?
    ///
    /// ```
    /// let m = kiln_plugin::Manifest::parse("name=\"a\"\nversion=\"1\"\nkind=\"wasm\"\nentry=\"a.wasm\"\ncapabilities=[\"scene.edit\"]\n[[op]]\nname=\"x\"\ndesc=\"d\"\n").unwrap();
    /// assert!(m.has(kiln_plugin::Capability::SceneEdit) && !m.has(kiln_plugin::Capability::Net));
    /// ```
    pub fn has(&self, c: Capability) -> bool {
        self.caps.contains(&c)
    }

    /// Operator by name.
    ///
    /// ```
    /// let m = kiln_plugin::Manifest::parse("name=\"a\"\nversion=\"1\"\nkind=\"wasm\"\nentry=\"a.wasm\"\n[[op]]\nname=\"x\"\ndesc=\"d\"\n").unwrap();
    /// assert!(m.op("x").is_some() && m.op("y").is_none());
    /// ```
    pub fn op(&self, name: &str) -> Option<&OpSpec> {
        self.ops.iter().find(|o| o.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"
name = "array"
version = "0.1.0"
kind = "wasm"
entry = "array.wasm"
capabilities = ["scene.edit", "scene.read", "scene.read"]

[limits]
timeout_ms = 500

[[op]]
name = "array"
desc = "dup"
selection = true
[op.args]
type = "object"
required = ["count"]
[op.args.properties.count]
type = "integer"
minimum = 1
"#;

    #[test]
    fn parses_table_schema_and_dedups_caps() {
        let m = Manifest::parse(OK).unwrap();
        assert_eq!(m.caps, vec![Capability::SceneRead, Capability::SceneEdit]);
        assert_eq!(m.limits.timeout_ms, Some(500));
        assert_eq!(m.ops[0].args["properties"]["count"]["minimum"], 1);
        assert!(m.ops[0].selection);
    }

    #[test]
    fn rejects_bad_fields() {
        let cases = [
            (
                OK.replace("kind = \"wasm\"", "kind = \"lua\""),
                "unknown kind",
            ),
            (
                OK.replace("\"scene.edit\",", "\"fs.write\","),
                "unknown capability",
            ),
            (OK.replace("array.wasm", "../x.wasm"), "bad entry"),
            (
                OK.replace("name = \"array\"\nversion", "name = \"Array\"\nversion"),
                "bad plugin name",
            ),
            (
                OK.replace("type = \"integer\"", "type = \"int\""),
                "args schema",
            ),
            (OK.replace("[limits]", "[limits]\nfoo = 1"), "unknown field"),
            (format!("{OK}\nassets = [\"a.png\"]"), "assets"),
        ];
        for (text, want) in cases {
            let e = Manifest::parse(&text).unwrap_err();
            assert!(e.msg.contains(want) || e.hint.contains(want), "{want}: {e}");
        }
    }

    #[test]
    fn abi_mismatch_is_e_abi() {
        let e = Manifest::parse(&OK.replace("entry = ", "abi = 2\nentry = ")).unwrap_err();
        assert_eq!(e.code, "E_ABI");
    }

    #[test]
    fn json_string_schema_and_net_flag() {
        let t = "name=\"p\"\nversion=\"1\"\nkind=\"python\"\nentry=\"p.py\"\nnet=true\n[[op]]\nname=\"go\"\ndesc=\"d\"\nargs='{\"type\":\"object\",\"properties\":{\"n\":{\"type\":\"number\"}}}'\n";
        let m = Manifest::parse(t).unwrap();
        assert!(m.has(Capability::Net));
        assert_eq!(m.ops[0].args["properties"]["n"]["type"], "number");
    }
}

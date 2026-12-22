//! Proposed edits: what an operator returns, how the host checks it against the plugin's
//! capabilities, and how it lands as one kiln-ir [`Tx`](kiln_ir::Tx).
//!
//! Operator output (ABI 1):
//! ```json
//! {"edits":[
//!    {"op":"add","name":"Bottle.001","from":"Bottle","pos":[0.2,0.55,0.9]},
//!    {"op":"add","name":"Box","prim":"cube","mat":"red_plastic","scale":[0.1,0.1,0.1]},
//!    {"op":"set","name":"Glass","pos":[0,0,0],"rot":[0,0,1.57],"visible":true,"tags":["a"]},
//!    {"op":"remove","name":"Old"}],
//!  "log":"one line for the agent",
//!  "render":[{"mode":"fast"}]}
//! ```
//! or `{"error":{"code":"E_ARG","msg":"...","hint":"..."}}`. Unknown keys are rejected.
use crate::error::{e1, PluginError};
use kiln_ir::{ChangeSet, Kind, Mesh, MeshSrc, ObjKind, Object, Prim, Scene};
use serde_json::{Map, Value};
use std::collections::HashSet;

/// Partial transform: only the given parts change. Rotation in radians (XYZ Euler).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct XfPatch {
    pub pos: Option<[f32; 3]>,
    pub rot: Option<[f32; 3]>,
    pub scale: Option<[f32; 3]>,
}

/// One proposed edit.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// New object: a linked duplicate of `from`, a primitive mesh `prim`, or an empty.
    Add {
        name: String,
        from: Option<String>,
        prim: Option<String>,
        mat: Option<String>,
        parent: Option<String>,
        xf: XfPatch,
        visible: Option<bool>,
        tags: Option<Vec<String>>,
    },
    /// Change an existing object.
    Set {
        name: String,
        xf: XfPatch,
        visible: Option<bool>,
        tags: Option<Vec<String>>,
    },
    /// Remove an object.
    Remove { name: String },
}

impl Edit {
    /// Target object name.
    ///
    /// ```
    /// let e = kiln_plugin::Edit::Remove { name: "A".into() };
    /// assert_eq!(e.name(), "A");
    /// ```
    pub fn name(&self) -> &str {
        match self {
            Edit::Add { name, .. } | Edit::Set { name, .. } | Edit::Remove { name } => name,
        }
    }
}

/// A parsed operator result.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proposal {
    pub edits: Vec<Edit>,
    /// One line for the caller (capped at 200 chars).
    pub log: String,
    /// Render requests (needs `render.request`); passed through to the caller.
    pub render: Vec<Value>,
    /// New files (needs `assets.write`); the host writes them ([`crate::files::write`]).
    pub files: Vec<crate::files::NewFile>,
}

/// What the plugin may do with this call.
#[derive(Clone, Debug, Default)]
pub struct Policy {
    pub can_edit: bool,
    pub can_render: bool,
    pub can_write: bool,
    /// Object names the plugin could see (its view).
    pub visible: HashSet<String>,
    /// Material names it may bind (empty without `scene.read`).
    pub materials: HashSet<String>,
    pub max_edits: usize,
}

fn out_err(msg: impl Into<String>, hint: impl Into<String>) -> PluginError {
    PluginError::new("E_OUTPUT", msg, hint)
}

const MAX_ABS: f64 = 1e6;

fn vec3(v: &Value, path: &str) -> Result<[f32; 3], PluginError> {
    let a = v
        .as_array()
        .filter(|a| a.len() == 3)
        .ok_or_else(|| out_err(format!("{path}: expected [x,y,z]"), "three numbers"))?;
    let mut r = [0f32; 3];
    for (i, x) in a.iter().enumerate() {
        let f = x
            .as_f64()
            .filter(|f| f.is_finite() && f.abs() <= MAX_ABS)
            .ok_or_else(|| {
                out_err(
                    format!("{path}[{i}]: not a finite number <= 1e6"),
                    "check the math (NaN/inf?)",
                )
            })?;
        r[i] = f as f32;
    }
    Ok(r)
}

fn name_of(v: Option<&Value>, path: &str) -> Result<String, PluginError> {
    let s = v.and_then(Value::as_str).ok_or_else(|| {
        out_err(
            format!("{path}: expected a name string"),
            "\"name\":\"Cube.001\"",
        )
    })?;
    if s.is_empty() || s.len() > 128 || s.chars().any(char::is_control) {
        return Err(out_err(
            format!("{path}: bad name {s:?}"),
            "1-128 printable characters",
        ));
    }
    Ok(s.to_string())
}

fn opt_name(m: &Map<String, Value>, k: &str, path: &str) -> Result<Option<String>, PluginError> {
    m.get(k)
        .map(|v| name_of(Some(v), &format!("{path}.{k}")))
        .transpose()
}

fn tags(m: &Map<String, Value>, path: &str) -> Result<Option<Vec<String>>, PluginError> {
    let Some(v) = m.get("tags") else {
        return Ok(None);
    };
    let a = v.as_array().ok_or_else(|| {
        out_err(
            format!("{path}.tags: expected a list of names"),
            "[\"hero\"]",
        )
    })?;
    a.iter()
        .enumerate()
        .map(|(i, t)| name_of(Some(t), &format!("{path}.tags[{i}]")))
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

fn xf(m: &Map<String, Value>, path: &str) -> Result<XfPatch, PluginError> {
    let g = |k: &str| {
        m.get(k)
            .map(|v| vec3(v, &format!("{path}.{k}")))
            .transpose()
    };
    Ok(XfPatch {
        pos: g("pos")?,
        rot: g("rot")?,
        scale: g("scale")?,
    })
}

fn parse_edit(v: &Value, i: usize) -> Result<Edit, PluginError> {
    let path = format!("edits[{i}]");
    let m = v.as_object().ok_or_else(|| {
        out_err(
            format!("{path}: expected an object"),
            "{\"op\":\"set\",\"name\":\"A\",\"pos\":[0,0,1]}",
        )
    })?;
    let op = m.get("op").and_then(Value::as_str).unwrap_or("");
    let allowed: &[&str] = match op {
        "add" => &[
            "op", "name", "from", "prim", "mat", "parent", "pos", "rot", "scale", "visible", "tags",
        ],
        "set" => &["op", "name", "pos", "rot", "scale", "visible", "tags"],
        "remove" => &["op", "name"],
        _ => {
            return Err(out_err(
                format!(
                    "{path}.op: unknown op {:?}",
                    m.get("op").unwrap_or(&Value::Null)
                ),
                "op is add | set | remove",
            ))
        }
    };
    if let Some(k) = m.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(out_err(
            format!("{path}: unknown key '{k}' for {op}"),
            format!("{op} takes: {}", allowed[1..].join(" ")),
        ));
    }
    let name = name_of(m.get("name"), &format!("{path}.name"))?;
    let visible = match m.get("visible") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(out_err(format!("{path}.visible: expected true/false"), "")),
    };
    Ok(match op {
        "add" => {
            let from = opt_name(m, "from", &path)?;
            let prim = opt_name(m, "prim", &path)?;
            if from.is_some() && prim.is_some() {
                return Err(out_err(
                    format!("{path}: both from and prim"),
                    "use one: from=<object> or prim=<cube|...>",
                ));
            }
            if let Some(p) = &prim {
                if Prim::default_of(p).is_none() {
                    return Err(out_err(
                        format!("{path}.prim: unknown primitive '{p}'"),
                        format!("one of: {}", Prim::NAMES.join(" ")),
                    ));
                }
            }
            let mat = opt_name(m, "mat", &path)?;
            if mat.is_some() && prim.is_none() {
                return Err(out_err(
                    format!("{path}.mat: only with prim"),
                    "duplicates keep the source material",
                ));
            }
            Edit::Add {
                name,
                from,
                prim,
                mat,
                parent: opt_name(m, "parent", &path)?,
                xf: xf(m, &path)?,
                visible,
                tags: tags(m, &path)?,
            }
        }
        "set" => Edit::Set {
            name,
            xf: xf(m, &path)?,
            visible,
            tags: tags(m, &path)?,
        },
        _ => Edit::Remove { name },
    })
}

fn known_code(c: &str) -> &'static str {
    ["E_ARG", "E_SEL", "E_ASSET"]
        .into_iter()
        .find(|k| *k == c)
        .unwrap_or("E_PLUGIN")
}

/// Parse operator output bytes (strict). A plugin-reported `error` becomes its code when it is
/// `E_ARG`/`E_SEL`/`E_ASSET`, else `E_PLUGIN`.
///
/// ```
/// let p = kiln_plugin::parse_output(br#"{"edits":[{"op":"remove","name":"A"}],"log":"x"}"#, 100).unwrap();
/// assert_eq!(p.edits.len(), 1);
/// let e = kiln_plugin::parse_output(br#"{"edits":[{"op":"explode","name":"A"}]}"#, 100).unwrap_err();
/// assert_eq!(e[0].code, "E_OUTPUT");
/// ```
pub fn parse_output(bytes: &[u8], max_edits: usize) -> Result<Proposal, Vec<PluginError>> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| {
        e1(
            "E_OUTPUT",
            format!("operator output is not JSON: {e}"),
            "return {\"edits\":[...]} or {\"error\":{...}}",
        )
    })?;
    parse_value(v, max_edits)
}

/// [`parse_output`] for an already-decoded value.
pub(crate) fn parse_value(v: Value, max_edits: usize) -> Result<Proposal, Vec<PluginError>> {
    let Some(m) = v.as_object() else {
        return Err(e1(
            "E_OUTPUT",
            "operator output is not an object",
            "return {\"edits\":[...]}",
        ));
    };
    if let Some(err) = m.get("error") {
        let s = |k: &str| err.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let code = s("code");
        let msg = if known_code(&code) == "E_PLUGIN" && !code.is_empty() {
            format!("{code}: {}", s("msg"))
        } else {
            s("msg")
        };
        return Err(e1(known_code(&code), msg, s("hint")));
    }
    if let Some(k) = m
        .keys()
        .find(|k| !["edits", "log", "render", "files"].contains(&k.as_str()))
    {
        return Err(e1(
            "E_OUTPUT",
            format!("unknown key '{k}' in output"),
            "keys: edits log render files",
        ));
    }
    let edits = match m.get("edits") {
        None => &vec![],
        Some(Value::Array(a)) => a,
        Some(_) => return Err(e1("E_OUTPUT", "edits must be a list", "\"edits\":[...]")),
    };
    if edits.len() > max_edits {
        return Err(e1(
            "E_OUTPUT",
            format!("{} edits, limit {max_edits}", edits.len()),
            "split the work into several calls",
        ));
    }
    let mut errs = vec![];
    let mut out = Vec::with_capacity(edits.len());
    for (i, e) in edits.iter().enumerate() {
        match parse_edit(e, i) {
            Ok(e) => out.push(e),
            Err(e) => errs.push(e),
        }
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let log = match m.get("log") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.lines().next().unwrap_or("").chars().take(200).collect(),
        Some(_) => return Err(e1("E_OUTPUT", "log must be a string", "")),
    };
    let render = match m.get("render") {
        None => vec![],
        Some(Value::Array(a)) if a.iter().all(Value::is_object) => a.clone(),
        Some(_) => {
            return Err(e1(
                "E_OUTPUT",
                "render must be a list of objects",
                "[{\"mode\":\"fast\"}]",
            ))
        }
    };
    Ok(Proposal {
        edits: out,
        log,
        render,
        files: match m.get("files") {
            None => vec![],
            Some(f) => crate::files::parse(f)?,
        },
    })
}

/// Check a proposal against the policy: every rejected edit gets an `E_CAP` error.
///
/// ```
/// use kiln_plugin::*;
/// let p = parse_output(br#"{"edits":[{"op":"set","name":"Floor","pos":[0,0,1]}]}"#, 10).unwrap();
/// let mut pol = Policy { can_edit: true, max_edits: 10, ..Default::default() };
/// pol.visible.insert("Bottle".into());
/// assert_eq!(check(&p, &pol, "demo").unwrap_err()[0].code, "E_CAP");
/// ```
pub fn check(p: &Proposal, pol: &Policy, plugin: &str) -> Result<(), Vec<PluginError>> {
    let mut errs = vec![];
    if !p.edits.is_empty() && !pol.can_edit {
        errs.push(PluginError::new(
            "E_CAP",
            format!(
                "plugin '{plugin}' returned {} edits without scene.edit",
                p.edits.len()
            ),
            "add \"scene.edit\" to capabilities in kiln-plugin.toml",
        ));
        return Err(errs);
    }
    if !p.render.is_empty() && !pol.can_render {
        errs.push(PluginError::new(
            "E_CAP",
            format!("plugin '{plugin}' requested a render without render.request"),
            "add \"render.request\" to capabilities",
        ));
    }
    if !p.files.is_empty() && !pol.can_write {
        errs.push(PluginError::new(
            "E_CAP",
            format!(
                "plugin '{plugin}' returned {} files without assets.write",
                p.files.len()
            ),
            "add \"assets.write\" to capabilities in kiln-plugin.toml",
        ));
    }
    let mut seen = pol.visible.clone();
    let unseen = |n: &str, what: &str| {
        PluginError::new(
            "E_CAP",
            format!("{what} '{n}' is outside the plugin's view"),
            "select it (sel=...) or grant scene.read",
        )
    };
    for e in &p.edits {
        match e {
            Edit::Set { name, .. } | Edit::Remove { name } => {
                if !seen.contains(name) {
                    errs.push(unseen(name, "edit target"));
                }
            }
            Edit::Add {
                name,
                from,
                parent,
                mat,
                ..
            } => {
                for (n, what) in [(from, "source"), (parent, "parent")] {
                    if let Some(n) = n {
                        if !seen.contains(n) {
                            errs.push(unseen(n, what));
                        }
                    }
                }
                if let Some(m) = mat {
                    if !pol.materials.contains(m) {
                        errs.push(unseen(m, "material"));
                    }
                }
                seen.insert(name.clone());
            }
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs)
    }
}

fn patch(x: &mut kiln_ir::Transform, p: &XfPatch) {
    if let Some(v) = p.pos {
        x.pos = v;
    }
    if let Some(v) = p.rot {
        x.rot = v;
    }
    if let Some(v) = p.scale {
        x.scale = v;
    }
}

fn free_mesh_name(s: &Scene, base: &str) -> String {
    if s.find(Kind::Mesh, base).is_none() {
        return base.to_string();
    }
    (1..)
        .map(|i| format!("{base}.{i:03}"))
        .find(|n| s.find(Kind::Mesh, n).is_none())
        .unwrap()
}

fn edit_err(i: usize, e: &Edit, issue: kiln_ir::Issue) -> PluginError {
    PluginError::new(
        "E_EDIT",
        format!("edits[{i}] ({}): {}", e.name(), issue.msg),
        issue.hint,
    )
}

/// Apply a (checked) proposal as ONE transaction: all edits land with one rev bump and one
/// [`ChangeSet`], or none do.
///
/// ```
/// use kiln_plugin::*;
/// let mut s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj A mesh=box\n").unwrap();
/// let p = parse_output(br#"{"edits":[{"op":"add","name":"A.001","from":"A","pos":[2,0,0]}]}"#, 10).unwrap();
/// let cs = apply(&mut s, &p).unwrap();
/// assert_eq!((cs.from, cs.to, s.objects.len()), (0, 1, 2));
/// ```
pub fn apply(scene: &mut Scene, p: &Proposal) -> Result<ChangeSet, Vec<PluginError>> {
    let mut tx = scene.begin();
    let mut errs = vec![];
    for (i, e) in p.edits.iter().enumerate() {
        let r: Result<(), kiln_ir::Issue> = (|| {
            let find = |tx: &kiln_ir::Tx, n: &str| {
                tx.get().find(Kind::Object, n).ok_or_else(|| {
                    kiln_ir::Issue::new(format!("no obj '{n}'"), "use a name from the scene view")
                })
            };
            match e {
                Edit::Add {
                    name,
                    from,
                    prim,
                    mat,
                    parent,
                    xf,
                    visible,
                    tags,
                } => {
                    let mut o = match from {
                        Some(f) => {
                            let id = find(&tx, f)?;
                            let mut o = tx.get().object(id).unwrap().clone();
                            o.name = name.clone();
                            o
                        }
                        None => Object::new(kiln_ir::Id(0), name),
                    };
                    if let Some(pn) = prim {
                        let mats = match mat {
                            Some(m) => vec![tx.get().find(Kind::Material, m).ok_or_else(|| {
                                kiln_ir::Issue::new(
                                    format!("no mat '{m}'"),
                                    "use a name from the view's materials",
                                )
                            })?],
                            None => vec![],
                        };
                        let mesh = Mesh {
                            id: kiln_ir::Id(0),
                            name: free_mesh_name(tx.get(), name),
                            src: MeshSrc::Prim(Prim::default_of(pn).unwrap()),
                            mats,
                            targets: vec![],
                            extras: Default::default(),
                        };
                        let mid = tx.add_mesh(mesh)?;
                        o.kind = ObjKind::Mesh(kiln_ir::MeshInst {
                            mesh: mid,
                            skin: None,
                            morph: vec![],
                            outline: None,
                        });
                    }
                    if let Some(pn) = parent {
                        o.parent = Some(find(&tx, pn)?);
                    }
                    patch(&mut o.xf, xf);
                    if let Some(v) = visible {
                        o.visible = *v;
                    }
                    if let Some(t) = tags {
                        o.tags = t.clone();
                    }
                    tx.add_object(o)?;
                }
                Edit::Set {
                    name,
                    xf,
                    visible,
                    tags,
                } => {
                    let id = find(&tx, name)?;
                    let o = tx.object(id)?;
                    patch(&mut o.xf, xf);
                    if let Some(v) = visible {
                        o.visible = *v;
                    }
                    if let Some(t) = tags {
                        o.tags = t.clone();
                    }
                }
                Edit::Remove { name } => {
                    let id = find(&tx, name)?;
                    tx.remove(id)?;
                }
            }
            Ok(())
        })();
        if let Err(issue) = r {
            errs.push(edit_err(i, e, issue));
        }
    }
    if !errs.is_empty() {
        return Err(errs); // tx dropped: scene restored
    }
    tx.commit().map_err(|issues| {
        issues
            .into_iter()
            .map(|i| PluginError::new("E_EDIT", i.msg, i.hint))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene() -> Scene {
        kiln_lang::parse("kiln 1\nscene s\nmat red base=1,0,0\nmesh box cube size=1\nobj A mesh=box\nobj B mesh=box pos=3,0,0\n").unwrap()
    }

    fn pol(vis: &[&str]) -> Policy {
        Policy {
            can_edit: true,
            can_render: false,
            can_write: false,
            visible: vis.iter().map(|s| s.to_string()).collect(),
            materials: ["red".to_string()].into(),
            max_edits: 100,
        }
    }

    #[test]
    fn malformed_outputs_are_rejected_with_paths() {
        let cases: [(&[u8], &str); 9] = [
            (b"not json", "not JSON"),
            (b"[1,2]", "not an object"),
            (br#"{"edits":{}}"#, "must be a list"),
            (
                br#"{"edits":[{"op":"set","name":"A","pos":[1,2]}]}"#,
                "edits[0].pos",
            ),
            (
                br#"{"edits":[{"op":"set","name":"A","pos":[1,2,1e300]}]}"#,
                "edits[0].pos[2]",
            ),
            (
                br#"{"edits":[{"op":"set","name":"A","color":[1,0,0]}]}"#,
                "unknown key 'color'",
            ),
            (
                br#"{"edits":[{"op":"add","name":"X","prim":"teapot"}]}"#,
                "unknown primitive",
            ),
            (br#"{"edits":[{"op":"set","name":""}]}"#, "bad name"),
            (br#"{"edits":[], "extra":1}"#, "unknown key 'extra'"),
        ];
        for (b, want) in cases {
            let e = parse_output(b, 10).unwrap_err();
            assert_eq!(e[0].code, "E_OUTPUT");
            assert!(e[0].msg.contains(want), "{want}: {}", e[0]);
        }
        assert!(parse_output(
            br#"{"edits":[{"op":"remove","name":"A"},{"op":"remove","name":"B"}]}"#,
            1
        )
        .is_err());
    }

    #[test]
    fn plugin_errors_keep_known_codes() {
        let e =
            parse_output(br#"{"error":{"code":"E_ARG","msg":"count","hint":"h"}}"#, 1).unwrap_err();
        assert_eq!((e[0].code, e[0].msg.as_str()), ("E_ARG", "count"));
        let e = parse_output(br#"{"error":{"code":"OOPS","msg":"m"}}"#, 1).unwrap_err();
        assert_eq!((e[0].code, e[0].msg.as_str()), ("E_PLUGIN", "OOPS: m"));
    }

    #[test]
    fn capability_checks() {
        let p = parse_output(
            br#"{"edits":[{"op":"add","name":"C","from":"A"},{"op":"set","name":"C","pos":[0,0,1]},{"op":"set","name":"B","pos":[0,0,1]}]}"#,
            10,
        )
        .unwrap();
        // C was added by the plugin itself, so it may set it; B is unseen.
        let e = check(&p, &pol(&["A"]), "t").unwrap_err();
        assert_eq!(e.len(), 1);
        assert!(e[0].msg.contains("'B'"));
        assert!(check(&p, &pol(&["A", "B"]), "t").is_ok());
        let mut no_edit = pol(&["A", "B"]);
        no_edit.can_edit = false;
        assert!(check(&p, &no_edit, "t").unwrap_err()[0]
            .msg
            .contains("without scene.edit"));
        let r = parse_output(br#"{"render":[{"mode":"fast"}]}"#, 10).unwrap();
        assert!(check(&r, &pol(&[]), "t").unwrap_err()[0]
            .msg
            .contains("render.request"));
    }

    #[test]
    fn apply_is_all_or_nothing() {
        let mut s = scene();
        let p = parse_output(
            br#"{"edits":[{"op":"set","name":"A","pos":[0,0,5]},{"op":"add","name":"B","from":"A"}]}"#,
            10,
        )
        .unwrap();
        let e = apply(&mut s, &p).unwrap_err();
        assert_eq!(e[0].code, "E_EDIT");
        assert!(e[0].msg.contains("edits[1] (B)"), "{}", e[0]);
        assert_eq!(s.rev, 0);
        assert_eq!(s.objects[0].xf.pos, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn apply_prim_with_material_and_remove() {
        let mut s = scene();
        let p = parse_output(
            br#"{"edits":[{"op":"add","name":"box","prim":"cube","mat":"red","scale":[0.5,0.5,0.5]},{"op":"remove","name":"B"}]}"#,
            10,
        )
        .unwrap();
        let cs = apply(&mut s, &p).unwrap();
        assert_eq!(cs.to, 1);
        let id = s.find(Kind::Object, "box").unwrap();
        let ObjKind::Mesh(mi) = &s.object(id).unwrap().kind else {
            panic!()
        };
        let mesh = s.mesh(mi.mesh).unwrap();
        assert_eq!(mesh.name, "box.001"); // "box" is taken in the mesh namespace
        assert_eq!(mesh.mats, vec![s.find(Kind::Material, "red").unwrap()]);
        assert!(s.find(Kind::Object, "B").is_none());
    }
}

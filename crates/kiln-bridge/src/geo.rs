//! Geometry Nodes: import from `.blend` (GN modifiers -> IR `geo` graphs, kiln-geo's catalog)
//! and lowering for the Blender-mode CLI (graphs evaluated by kiln-geo, so `kiln-blender render`
//! of a scene with `geo` lines shows the same instances the native renderer does).
//!
//! The import runs headless Blender once on the file ([`DUMP_PY`] prints the node trees as JSON),
//! then [`from_dump`] maps each modifier's tree onto kiln-geo nodes. A modifier with a node, an
//! enum setting or a linked input kiln-geo does not have is reported in `dropped`, not guessed.
use crate::session::find_blender;
use crate::BridgeError;
use kiln_geo::nodes::{self, Def, Spec, Ty};
use kiln_ir::{GeoArg, GeoGraph, GeoNode, Scene};
use serde::Serialize;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Command;

/// `s` with its geo graphs evaluated into plain IR (inline meshes; instances as child objects
/// sharing the instanced mesh), plus per-graph stats.
pub fn lowered<'a>(s: &'a Scene, dir: &Path) -> (Cow<'a, Scene>, Vec<kiln_geo::Stat>) {
    if !kiln_geo::has_geo(s) && s.code.is_empty() && !s.things_move() {
        return (Cow::Borrowed(s), vec![]);
    }
    let mut assets = kiln_io::glb::Assets::new(dir);
    // a mistake in a `code` block is reported by `kiln_io::phys::lowered`, which every caller runs next
    let s = kiln_io::code::lowered(s, &mut assets).map_or(Cow::Borrowed(s), |r| r.0);
    if !kiln_geo::has_geo(&s) {
        return (s, vec![]);
    }
    let (out, st) = kiln_io::geo::lowered(&s, &mut assets);
    (Cow::Owned(out), st)
}

/// Prints `KILNGEO <json>`: every object's enabled GN modifiers, each tree's nodes (bl_idname,
/// enum/bool properties, inputs with name, enabled, value and links in evaluation order) and the
/// modifier's values for the group inputs.
pub const DUMP_PY: &str = r#"
import bpy, json
def val(v):
    if v is None: return None
    if isinstance(v, bpy.types.ID): return {"id": v.name}
    if isinstance(v, (bool, int, float, str)): return v
    try: return [float(x) for x in v]
    except TypeError: return str(v)
SKIP = {"location", "width", "height", "name", "label", "bl_idname", "bl_label", "bl_description",
        "bl_icon", "bl_static_type", "bl_width_default", "bl_width_min", "bl_width_max",
        "bl_height_default", "bl_height_min", "bl_height_max", "type", "rna_type", "color",
        "select", "show_options", "show_preview", "hide", "mute", "show_texture", "use_custom_color",
        "warning_propagation", "color_tag", "location_absolute"}
def node(n):
    props = {}
    for p in n.bl_rna.properties:
        if p.identifier in SKIP or p.is_readonly or p.type not in {"ENUM", "BOOLEAN"}: continue
        try: props[p.identifier] = getattr(n, p.identifier)
        except Exception: pass
    ins = []
    for i, s in enumerate(n.inputs):
        links = [{"node": l.from_node.name, "socket": l.from_socket.identifier, "sname": l.from_socket.name}
                 for l in s.links if not l.is_muted]
        ins.append({"i": i, "name": s.name, "id": s.identifier, "enabled": s.enabled,
                    "value": val(getattr(s, "default_value", None)), "links": links})
    outs = [{"name": s.name, "id": s.identifier, "enabled": s.enabled} for s in n.outputs]
    tree = n.node_tree.name if getattr(n, "node_tree", None) else None
    return {"name": n.name, "bl": n.bl_idname, "props": props, "ins": ins, "outs": outs,
            "mute": n.mute, "tree": tree}
out = []
for ob in bpy.data.objects:
    for m in ob.modifiers:
        if m.type != "NODES" or not m.show_viewport: continue
        g = m.node_group
        if g is None: continue
        items = [it for it in g.interface.items_tree if getattr(it, "item_type", "") == "SOCKET"
                 and it.in_out == "INPUT"]
        gin = {}
        for it in items:
            try: gin[it.identifier] = {"name": it.name, "type": it.socket_type, "value": val(m[it.identifier])}
            except Exception: gin[it.identifier] = {"name": it.name, "type": it.socket_type, "value": None}
        out.append({"obj": ob.name, "mod": m.name, "group": g.name, "inputs": gin,
                    "nodes": [node(n) for n in g.nodes]})
print("KILNGEO " + json.dumps(out))
"#;

/// One GN modifier, imported (graph) or not (dropped says why).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Imported {
    pub obj: String,
    pub modifier: String,
    pub group: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graph: Option<GeoGraph>,
    /// What kiln-geo lacks for this modifier (node names and settings), empty when imported.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<String>,
}

/// Run Blender on `blend` and import its GN modifiers.
pub fn import_blend(blend: &Path, blender: Option<&Path>) -> Result<Vec<Imported>, BridgeError> {
    let bl = find_blender(blender)?;
    let out = Command::new(&bl)
        .arg("-b")
        .arg(blend)
        .args(["--python-exit-code", "1", "--python-expr", DUMP_PY])
        .output()
        .map_err(|e| BridgeError::Io {
            msg: format!("{}: {e}", bl.display()),
        })?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find_map(|l| l.strip_prefix("KILNGEO "));
    let Some(line) = line.filter(|_| out.status.success()) else {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(BridgeError::Blender {
            op: "geo import".into(),
            msg: format!("{}: no node dump", blend.display()),
            trace: err.lines().rev().take(8).collect::<Vec<_>>().join("\n"),
        });
    };
    let v: Value = serde_json::from_str(line).map_err(|e| BridgeError::Io {
        msg: format!("node dump: {e}"),
    })?;
    Ok(from_dump(&v))
}

/// Blender settings kiln-geo evaluates: (bl_idname, property, the values it supports).
/// Any other value drops the modifier (`resample mode=LENGTH`, Poisson scatter, ...).
const SUPPORTED: &[(&str, &str, &[&str])] = &[
    (
        "GeometryNodeDistributePointsOnFaces",
        "distribute_method",
        &["RANDOM"],
    ),
    ("GeometryNodeResampleCurve", "mode", &["COUNT"]),
    ("GeometryNodeMeshLine", "count_mode", &["TOTAL"]),
    ("GeometryNodeCurvePrimitiveCircle", "mode", &["RADIUS"]),
    ("GeometryNodeCurvePrimitiveLine", "mode", &["POINTS"]),
    ("GeometryNodeTransform", "mode", &["COMPONENTS"]),
    ("ShaderNodeMath", "use_clamp", &["false"]),
    (
        "FunctionNodeRandomValue",
        "data_type",
        &["FLOAT", "FLOAT_VECTOR", "INT", "BOOLEAN"],
    ),
    ("ShaderNodeMapRange", "data_type", &["FLOAT"]),
    ("ShaderNodeMix", "data_type", &["FLOAT", "VECTOR", "RGBA"]),
    ("ShaderNodeMix", "blend_type", &["MIX"]),
    ("ShaderNodeMix", "factor_mode", &["UNIFORM"]),
    ("ShaderNodeMix", "clamp_factor", &["true"]),
    ("ShaderNodeMix", "clamp_result", &["false"]),
    (
        "GeometryNodeSwitch",
        "input_type",
        &["FLOAT", "INT", "BOOLEAN", "VECTOR", "RGBA", "GEOMETRY"],
    ),
    ("FunctionNodeCompare", "data_type", &["FLOAT", "INT"]),
    ("ShaderNodeClamp", "clamp_type", &["MINMAX"]),
    ("ShaderNodeTexNoise", "noise_dimensions", &["3D"]),
    ("ShaderNodeTexNoise", "noise_type", &["FBM"]),
    ("ShaderNodeTexNoise", "normalize", &["true"]),
    ("ShaderNodeTexVoronoi", "voronoi_dimensions", &["3D"]),
    ("ShaderNodeTexVoronoi", "normalize", &["false"]),
    ("GeometryNodeRaycast", "mapping", &["INTERPOLATED"]),
    (
        "GeometryNodeRaycast",
        "data_type",
        &["FLOAT", "FLOAT_VECTOR", "INT", "BOOLEAN", "FLOAT_COLOR"],
    ),
    (
        "GeometryNodeSampleIndex",
        "data_type",
        &["FLOAT", "FLOAT_VECTOR", "INT", "BOOLEAN", "FLOAT_COLOR"],
    ),
    (
        "GeometryNodeSampleNearestSurface",
        "data_type",
        &["FLOAT", "FLOAT_VECTOR", "INT", "BOOLEAN", "FLOAT_COLOR"],
    ),
    (
        "GeometryNodeInputNamedAttribute",
        "data_type",
        &["FLOAT", "FLOAT_VECTOR", "INT", "BOOLEAN", "FLOAT_COLOR"],
    ),
    (
        "GeometryNodeStoreNamedAttribute",
        "data_type",
        &["FLOAT", "FLOAT_VECTOR", "INT", "BOOLEAN", "FLOAT_COLOR"],
    ),
    ("GeometryNodeExtrudeMesh", "mode", &["FACES"]),
    ("GeometryNodeScaleElements", "domain", &["FACE"]),
    ("GeometryNodeDeleteGeometry", "mode", &["ALL"]),
    ("GeometryNodeSetShadeSmooth", "domain", &["FACE"]),
    (
        "GeometryNodeCurvePrimitiveQuadrilateral",
        "mode",
        &["RECTANGLE"],
    ),
    ("GeometryNodeCurveArc", "mode", &["RADIUS"]),
    (
        "GeometryNodeCurvePrimitiveBezierSegment",
        "mode",
        &["POSITION"],
    ),
    ("GeometryNodeTrimCurve", "mode", &["FACTOR"]),
    ("GeometryNodeCurveToPoints", "mode", &["COUNT"]),
];

/// Inputs kiln-geo has no key for, with the one value it works at.
const FIXED: &[(&str, &str, &str)] = &[
    ("GeometryNodeMergeByDistance", "Mode", "All"),
    ("GeometryNodeFillCurve", "Fill Rule", "Even-Odd"),
    ("GeometryNodeScaleElements", "Scale Mode", "Uniform"),
    ("GeometryNodeCurveArc", "Connect Center", "false"),
    ("GeometryNodeCurveArc", "Invert Arc", "false"),
    ("GeometryNodeTrimCurve", "Selection", "true"),
    ("GeometryNodeProximity", "Group ID", "0"),
    ("GeometryNodeFillCurve", "Group ID", "0"),
    ("GeometryNodeDelaunayTriangulation", "Group ID", "0"),
    ("GeometryNodeDelaunayTriangulation", "Type", "Triangles"),
    ("GeometryNodeRaycast", "Interpolation", "Interpolated"),
    ("GeometryNodeSampleNearestSurface", "Group ID", "0"),
    ("GeometryNodeSampleNearestSurface", "Sample Group ID", "0"),
];

#[derive(Clone, Copy)]
struct Bn<'a> {
    v: &'a Value,
}

impl<'a> Bn<'a> {
    fn s(self, k: &str) -> &'a str {
        self.v[k].as_str().unwrap_or("")
    }
    fn ins(self) -> impl Iterator<Item = &'a Value> + 'a {
        self.v["ins"].as_array().into_iter().flatten()
    }
    fn prop(self, k: &str) -> Option<String> {
        match &self.v["props"][k] {
            Value::String(s) => Some(s.clone()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    }
    /// The enabled input for a catalog socket (`bl` = name, or index for Math's "0".."2").
    fn input(self, bl: &str) -> Option<&'a Value> {
        let idx: Option<u64> = bl.parse().ok();
        self.ins().find(|i| {
            i["enabled"].as_bool().unwrap_or(true)
                && match idx {
                    Some(n) => i["i"].as_u64() == Some(n),
                    None => i["name"].as_str() == Some(bl),
                }
        })
    }
}

/// Map a dump (the `KILNGEO` JSON) to IR graphs.
pub fn from_dump(v: &Value) -> Vec<Imported> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let mut im = Imported {
                obj: m["obj"].as_str().unwrap_or("").into(),
                modifier: m["mod"].as_str().unwrap_or("").into(),
                group: m["group"].as_str().unwrap_or("").into(),
                graph: None,
                dropped: vec![],
            };
            // Blender's bundled shading asset: its normals are already in the exported glTF
            if im.group.starts_with("Smooth by Angle") {
                im.dropped = vec![
                    "Smooth by Angle: shading only, the glTF export carries its normals".into(),
                ];
                return im;
            }
            match Tree::new(m).graph() {
                Ok(g) => im.graph = Some(g),
                Err(d) => im.dropped = d,
            }
            im
        })
        .collect()
}

struct Tree<'a> {
    nodes: HashMap<&'a str, Bn<'a>>,
    /// group input values by socket identifier and by name
    gin: &'a Value,
    out: GeoGraph,
    /// Blender node name -> kiln node name (nodes already converted)
    done: HashMap<String, String>,
    names: BTreeMap<String, usize>,
    dropped: Vec<String>,
}

impl<'a> Tree<'a> {
    fn new(m: &'a Value) -> Tree<'a> {
        let nodes = m["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|n| (n["name"].as_str().unwrap_or(""), Bn { v: n }))
            .collect();
        Tree {
            nodes,
            gin: &m["inputs"],
            out: GeoGraph::default(),
            done: HashMap::new(),
            names: BTreeMap::new(),
            dropped: vec![],
        }
    }

    fn graph(mut self) -> Result<GeoGraph, Vec<String>> {
        let Some(go) = self
            .nodes
            .values()
            .find(|n| n.s("bl") == "NodeGroupOutput")
            .copied()
        else {
            return Err(vec!["no Group Output".into()]);
        };
        let Some(link) = go.ins().next().and_then(|i| i["links"].as_array()?.first()) else {
            return Err(vec!["nothing linked to the Group Output".into()]);
        };
        let root = self.link(link);
        match root {
            Some(GeoArg::Link { node, .. }) if self.dropped.is_empty() => {
                self.out.out = node;
                // the output node last, as `.kiln` prints it
                let i = self.out.nodes.iter().position(|n| n.name == self.out.out);
                if let Some(i) = i {
                    let n = self.out.nodes.remove(i);
                    self.out.nodes.push(n);
                }
                Ok(self.out)
            }
            _ if !self.dropped.is_empty() => {
                self.dropped.sort();
                self.dropped.dedup();
                Err(self.dropped)
            }
            _ => Err(vec!["the output is not a geometry node".into()]),
        }
    }

    /// The value a link brings: a kiln link to a converted node, or a group input's value.
    fn link(&mut self, l: &Value) -> Option<GeoArg> {
        let from = l["node"].as_str()?;
        let n = *self.nodes.get(from)?;
        let bl = n.s("bl");
        if bl == "NodeReroute" {
            let next = n.ins().next()?["links"].as_array()?.first()?;
            return self.link(next);
        }
        if bl == "NodeGroupInput" {
            let id = l["socket"].as_str()?;
            let gin = &self.gin[id];
            let geo = match gin["type"].as_str() {
                Some(t) => t == "NodeSocketGeometry",
                None => l["sname"].as_str() == Some("Geometry"),
            };
            if geo {
                let name = self.convert_input();
                return Some(GeoArg::Link {
                    node: name,
                    socket: String::new(),
                });
            }
            let v = value_arg(&gin["value"]);
            if v.is_none() {
                let name = gin["name"].as_str().unwrap_or(id);
                self.dropped.push(format!("group input '{name}': no value"));
            }
            return v;
        }
        let name = self.convert(from)?;
        let spec = nodes::spec(self.kind_of(&name)?)?;
        let sname = l["sname"].as_str().unwrap_or("");
        let key = spec
            .outs
            .iter()
            .find(|(k, _)| nodes::bl_out(spec.kind, k) == sname)
            .map(|(k, _)| *k);
        let Some(key) = key else {
            self.dropped.push(format!("{from}: output '{sname}'"));
            return None;
        };
        let socket = if spec.out(key) == Some(0) {
            String::new()
        } else {
            key.to_string()
        };
        Some(GeoArg::Link { node: name, socket })
    }

    fn kind_of(&self, name: &str) -> Option<&str> {
        self.out.node(name).map(|n| n.kind.as_str())
    }

    fn fresh(&mut self, kind: &str) -> String {
        let k = self.names.entry(kind.to_string()).or_insert(0);
        *k += 1;
        if *k == 1 {
            kind.to_string()
        } else {
            format!("{kind}{k}")
        }
    }

    fn convert_input(&mut self) -> String {
        if let Some(n) = self.done.get("\0input") {
            return n.clone();
        }
        let name = self.fresh("input");
        self.out.nodes.push(GeoNode {
            name: name.clone(),
            kind: "input".into(),
            args: vec![],
        });
        self.done.insert("\0input".into(), name.clone());
        name
    }

    /// Convert Blender node `from` (and what feeds it); its kiln name, or None (dropped).
    fn convert(&mut self, from: &str) -> Option<String> {
        if let Some(n) = self.done.get(from) {
            return Some(n.clone());
        }
        let n = *self.nodes.get(from)?;
        let (bl, nv) = (n.s("bl"), n.v);
        if nv["mute"].as_bool() == Some(true) {
            self.dropped.push(format!("{from}: muted node"));
            return None;
        }
        let Some(spec) = nodes::by_blender(bl) else {
            let what = match nv["tree"].as_str() {
                Some(t) => format!("node group '{t}'"),
                None => bl.to_string(),
            };
            self.dropped.push(format!("{from}: {what}"));
            return None;
        };
        for (b, p, ok) in SUPPORTED {
            if *b == bl {
                if let Some(v) = n.prop(p) {
                    if !ok.contains(&v.as_str()) {
                        self.dropped.push(format!("{from}: {p}={v}"));
                        return None;
                    }
                }
            }
        }
        for (_, p, ok) in FIXED.iter().filter(|(b, ..)| *b == bl) {
            let v = n.input(p).map(|s| match &s["value"] {
                Value::String(s) => s.clone(),
                v => v.to_string(),
            });
            if let Some(v) = v.filter(|v| v != ok) {
                self.dropped.push(format!("{from}: {p}={v}"));
                return None;
            }
        }
        let name = self.fresh(spec.kind);
        self.done.insert(from.to_string(), name.clone());
        let args = self.args(spec, n, from)?;
        self.out.nodes.push(GeoNode {
            name: name.clone(),
            kind: spec.kind.into(),
            args,
        });
        Some(name)
    }

    fn args(
        &mut self,
        spec: &'static Spec,
        n: Bn<'a>,
        from: &str,
    ) -> Option<Vec<(String, GeoArg)>> {
        let mut args = vec![];
        let mut used = vec![];
        // Join: the multi-input's links in evaluation order, a..d
        if spec.kind == "join" {
            let links: Vec<Value> = n.input("Geometry")?["links"].as_array()?.clone();
            if links.len() > spec.ins.len() {
                self.dropped
                    .push(format!("{from}: join of {} (kiln joins 4)", links.len()));
                return None;
            }
            for (k, l) in spec.ins.iter().zip(&links) {
                args.push((k.key.to_string(), self.link(l)?));
            }
            return Some(args);
        }
        for i in spec.ins {
            if i.bl.chars().next().is_some_and(|c| c.is_ascii_lowercase()) {
                // an enum property
                let Some(v) = n.prop(i.bl) else { continue };
                let Some(ours) = nodes::bl_enum(spec.kind, i.key)
                    .iter()
                    .find(|(_, b)| *b == v)
                else {
                    self.dropped.push(format!("{from}: {}={v}", i.bl));
                    return None;
                };
                if i.def != Def::E(ours.0) {
                    args.push((i.key.to_string(), GeoArg::Text(ours.0.to_string())));
                }
                continue;
            }
            let Some(sock) = n.input(i.bl) else { continue };
            used.push(sock["i"].as_u64());
            if let Some(l) = sock["links"].as_array().and_then(|l| l.first()) {
                args.push((i.key.to_string(), self.link(l)?));
                continue;
            }
            // an unlinked Position / ID input is the implicit field, not its shown value
            if matches!(i.def, Def::Pos | Def::Normal | Def::Id) {
                continue;
            }
            let Some(a) = value_arg(&sock["value"]) else {
                continue;
            };
            if !is_default(i.def, i.ty, &a) {
                args.push((i.key.to_string(), a));
            }
        }
        // a linked input kiln-geo has no socket for changes the result: not guessed
        for s in n.ins() {
            let linked = s["links"].as_array().is_some_and(|l| !l.is_empty());
            if linked && s["enabled"].as_bool().unwrap_or(true) && !used.contains(&s["i"].as_u64())
            {
                self.dropped.push(format!(
                    "{from}: input '{}'",
                    s["name"].as_str().unwrap_or("?")
                ));
                return None;
            }
        }
        Some(args)
    }
}

/// A socket or modifier value as an IR argument (objects by name; bools as 0/1). Blender
/// stores f32: the shortest f32 spelling is kept (0.8, not 0.800000011920929).
fn value_arg(v: &Value) -> Option<GeoArg> {
    let f = |x: f64| (x as f32).to_string().parse::<f64>().unwrap_or(x);
    match v {
        Value::Bool(b) => Some(GeoArg::Num(vec![f64::from(u8::from(*b))])),
        Value::String(s) if !s.is_empty() => Some(GeoArg::Text(s.clone())),
        Value::Number(x) => Some(GeoArg::Num(vec![f(x.as_f64()?)])),
        Value::Array(a) => Some(GeoArg::Num(
            a.iter().filter_map(Value::as_f64).map(f).collect(),
        )),
        Value::Object(o) => o.get("id")?.as_str().map(|s| GeoArg::Text(s.into())),
        _ => None,
    }
}

/// Equal to the catalog default (then left out). Random min/max (`Num`) are always written:
/// Blender's defaults differ by data type (int max 100) and kiln's do not.
fn is_default(d: Def, ty: Ty, a: &GeoArg) -> bool {
    let GeoArg::Num(v) = a else { return false };
    let eq = |x: f64, y: f64| (x - y).abs() <= 1e-6 * y.abs().max(1.0);
    match (d, ty) {
        (_, Ty::Num) => false,
        (Def::F(x), _) => v.len() == 1 && eq(v[0], x),
        (Def::B(b), _) => v.len() == 1 && eq(v[0], f64::from(u8::from(b))),
        (Def::V(w), _) => v.len() == 3 && v.iter().zip(w).all(|(a, b)| eq(*a, b)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sock(i: u64, name: &str, value: Value, links: Value) -> Value {
        json!({"i": i, "name": name, "id": name, "enabled": true, "value": value, "links": links})
    }

    #[test]
    fn scatter_tree_imports_and_prints_as_one_line() {
        let l = |n: &str, s: &str| json!([{"node": n, "socket": s, "sname": s}]);
        let dump = json!([{
            "obj": "Ground", "mod": "GeometryNodes", "group": "Scatter",
            "inputs": {"Socket_0": {"name": "Geometry", "type": "NodeSocketGeometry", "value": null}},
            "nodes": [
                {"name": "Group Input", "bl": "NodeGroupInput", "props": {}, "ins": [], "mute": false},
                {"name": "Distribute", "bl": "GeometryNodeDistributePointsOnFaces",
                 "props": {"distribute_method": "RANDOM", "use_legacy_normal": false}, "mute": false,
                 "ins": [sock(0, "Mesh", Value::Null, l("Group Input", "Socket_0")),
                         sock(1, "Selection", json!(true), json!([])),
                         sock(4, "Density", json!(4.0), json!([])),
                         sock(6, "Seed", json!(3), json!([]))]},
                {"name": "Pine", "bl": "GeometryNodeObjectInfo",
                 "props": {"transform_space": "ORIGINAL"}, "mute": false,
                 "ins": [sock(0, "Object", json!({"id": "Pine"}), json!([])),
                         sock(1, "As Instance", json!(true), json!([]))]},
                {"name": "Instance on Points", "bl": "GeometryNodeInstanceOnPoints", "props": {}, "mute": false,
                 "ins": [sock(0, "Points", Value::Null, l("Distribute", "Points")),
                         sock(2, "Instance", Value::Null, l("Pine", "Geometry")),
                         sock(6, "Scale", json!([1.0, 1.0, 1.0]), json!([]))]},
                {"name": "Group Output", "bl": "NodeGroupOutput", "props": {}, "mute": false,
                 "ins": [sock(0, "Geometry", Value::Null, l("Instance on Points", "Instances"))]}
            ]
        }]);
        let im = from_dump(&dump);
        assert_eq!(im.len(), 1);
        assert!(im[0].dropped.is_empty(), "{:?}", im[0].dropped);
        let g = im[0].graph.as_ref().unwrap();
        assert_eq!(g.out, "instance");
        let kinds: Vec<&str> = g.nodes.iter().map(|n| n.kind.as_str()).collect();
        assert_eq!(kinds, ["input", "scatter", "object", "instance"]);
        let sc = g.node("scatter").unwrap();
        assert_eq!(sc.arg("density"), Some(&GeoArg::Num(vec![4.0])));
        assert_eq!(sc.arg("seed"), Some(&GeoArg::Num(vec![3.0])));
        assert!(sc.arg("sel").is_none(), "defaults are left out");
    }

    #[test]
    fn unknown_nodes_and_settings_are_reported() {
        let dump = json!([{
            "obj": "Cube", "mod": "Smooth by Angle", "group": "Smooth by Angle",
            "inputs": {},
            "nodes": [
                {"name": "Group Input", "bl": "NodeGroupInput", "props": {}, "ins": [], "mute": false},
                {"name": "Set Shade Smooth", "bl": "GeometryNodeSetShadeSmooth", "props": {}, "ins": [], "mute": false},
                {"name": "Group Output", "bl": "NodeGroupOutput", "props": {}, "mute": false,
                 "ins": [sock(0, "Geometry", Value::Null, json!([{"node": "Set Shade Smooth", "socket": "Geometry", "sname": "Geometry"}]))]}
            ]
        }, {
            "obj": "Box", "mod": "GN", "group": "Hit it", "inputs": {},
            "nodes": [
                {"name": "Dual", "bl": "GeometryNodeDualMesh", "props": {}, "ins": [], "mute": false},
                {"name": "Group Output", "bl": "NodeGroupOutput", "props": {}, "mute": false,
                 "ins": [sock(0, "Geometry", Value::Null, json!([{"node": "Dual", "socket": "Dual Mesh", "sname": "Dual Mesh"}]))]}
            ]
        }, {
            "obj": "Rope", "mod": "GN", "group": "Rope", "inputs": {},
            "nodes": [
                {"name": "Resample", "bl": "GeometryNodeResampleCurve", "props": {"mode": "LENGTH"}, "ins": [], "mute": false},
                {"name": "Group Output", "bl": "NodeGroupOutput", "props": {}, "mute": false,
                 "ins": [sock(0, "Geometry", Value::Null, json!([{"node": "Resample", "socket": "Curve", "sname": "Curve"}]))]}
            ]
        }]);
        let im = from_dump(&dump);
        assert_eq!(
            im[0].dropped,
            ["Smooth by Angle: shading only, the glTF export carries its normals"]
        );
        assert_eq!(im[1].dropped, ["Dual: GeometryNodeDualMesh"]);
        assert_eq!(im[2].dropped, ["Resample: mode=LENGTH"]);
        assert!(im[0].graph.is_none());
    }
}

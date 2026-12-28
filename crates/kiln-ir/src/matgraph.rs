//! Material graphs (`mat X { n = noise(obj, scale=4); base = ramp(n, #2b1a10, #8a6a4a) }`): the typed,
//! flat form that `kiln-mat` parses from text, compiles for the native renderers and `kiln-bridge` turns into
//! Blender shader nodes. Node kinds and their arguments are defined by `kiln_mat::spec`.
use crate::{AlphaMode, Material};
use serde::{Deserialize, Serialize};

/// A node argument.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MatArg {
    F(f32),
    /// Vector or linear RGB.
    V([f32; 3]),
    /// Output `out` (0 = main) of an earlier node; `comp` 0 = whole, 1..3 = x y z.
    N { node: u32, out: u8, comp: u8 },
    /// Enum value or file.
    Text(String),
    /// Ramp or curve stops: position, value.
    Stops(Vec<(f32, [f32; 3])>),
}

/// One node; `args` holds every argument of its kind, defaults filled in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MatNode {
    pub kind: String,
    pub args: Vec<(String, MatArg)>,
}

impl MatNode {
    /// An argument by name.
    ///
    /// ```
    /// let n = kiln_ir::MatNode { kind: "sin".into(), args: vec![("x".into(), kiln_ir::MatArg::F(1.0))] };
    /// assert_eq!(n.arg("x"), Some(&kiln_ir::MatArg::F(1.0)));
    /// ```
    pub fn arg(&self, name: &str) -> Option<&MatArg> {
        self.args.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }
}

/// A material's graph. `src` is the text between the braces (what `.kiln` prints); `nodes` and `outs` are its
/// expansion: nodes only refer to earlier nodes, `outs` assigns material channels.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MatGraph {
    pub src: String,
    pub nodes: Vec<MatNode>,
    pub outs: Vec<(String, MatArg)>,
}

impl MatGraph {
    /// The value of a channel, if the graph sets it.
    ///
    /// ```
    /// assert!(kiln_ir::MatGraph::default().out("base").is_none());
    /// ```
    pub fn out(&self, channel: &str) -> Option<&MatArg> {
        self.outs.iter().find(|(k, _)| k == channel).map(|(_, v)| v)
    }
}

/// Whether a material has a place for a channel of its graph: a toon material has only the colour its ramp shades, an unlit
/// one its colour and alpha, and `alpha=opaque` next to a graph means what it says.
pub fn takes(m: &Material, channel: &str) -> bool {
    match channel {
        "base" => true,
        "alpha" => m.toon.is_none() && m.alpha != AlphaMode::Opaque,
        _ => m.toon.is_none() && !m.unlit,
    }
}

/// Channels that graphs set and their materials leave out, one line per material: every engine shows them as notes.
///
/// ```
/// let mut m = kiln_ir::Material::new(kiln_ir::Id(1), "leaf");
/// m.unlit = true;
/// let set = |c: &str| (c.to_string(), kiln_ir::MatArg::F(0.5));
/// m.graph = Some(Box::new(kiln_ir::MatGraph { outs: vec![set("base"), set("rough")], ..Default::default() }));
/// let mut s = kiln_ir::Scene::new("s");
/// s.materials.push(m);
/// assert_eq!(kiln_ir::matgraph::idle_channels(&s), ["mat leaf: rough from its graph does nothing: an unlit material takes base and alpha"]);
/// (s.materials[0].unlit, s.materials[0].vary) = (false, 0.5);
/// assert_eq!(kiln_ir::matgraph::idle_channels(&s), ["mat leaf: vary= leaves the gloss alone: its graph sets rough"]);
/// ```
pub fn idle_channels(s: &crate::Scene) -> Vec<String> {
    let line = |m: &Material| {
        let g = m.graph.as_ref()?;
        let idle: Vec<&str> = g.outs.iter().map(|o| o.0.as_str()).filter(|c| !takes(m, c)).collect();
        let why = match idle[..] {
            [] => return None,
            _ if m.toon.is_some() => "a toon material takes base",
            ["alpha"] => "the material says alpha=opaque",
            _ => "an unlit material takes base and alpha",
        };
        let verb = if idle.len() > 1 { "do" } else { "does" };
        Some(format!("mat {}: {} from its graph {verb} nothing: {why}", m.name, idle.join(", ")))
    };
    let gloss = |m: &Material| {
        let g = m.graph.as_ref()?;
        // `loose()`, `laid()` and `dust()` pass on the gloss of the line: nothing to say
        let own = g.nodes.iter().any(|n| n.kind == "mat_rough" || n.args.iter().any(|a| a.1 == MatArg::Text("mr_tex".into())));
        // vary=1 is what Kiln writes itself, for the sake of the copies
        let set = m.vary > 0.0 && m.vary < 1.0 && !own && g.out("rough").is_some();
        set.then(|| format!("mat {}: vary= leaves the gloss alone: its graph sets rough", m.name))
    };
    s.materials.iter().filter_map(line).chain(s.materials.iter().filter_map(gloss)).collect()
}

/// A reusable material (`shader wood(scale=4, dark=#2b1a10) { ... }`), kept as text; users are expanded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MatDef {
    pub name: String,
    /// Parameter list text, without the parentheses.
    pub params: String,
    pub src: String,
}

//! Material graphs (`mat X { ... }`) as Blender shader nodes: one node of the same name per graph node, added to the
//! material's own node graph; the channels the graph sets replace the Principled inputs.
use crate::graph::*;
use kiln_ir::{AlphaMode, AssetRef, Filter, MatArg, MatGraph, MatNode, Material, Wrap};

/// A property of a [`Kind::Raw`] node.
#[derive(Clone, Debug, PartialEq)]
pub enum Prop {
    S(String),
    B(bool),
    I(i32),
    F(f32),
    /// Float Curve points.
    Curve(Vec<[f32; 2]>),
    /// Python expression of `frame` and `fps` driving the node's value.
    Driver(&'static str),
}

const fn i(n: usize) -> Sock {
    Sock { bl: Bl::I(n), cy: "" }
}
const fn n(s: &'static str) -> Sock {
    Sock { bl: Bl::N(s), cy: "" }
}
fn up(s: &str) -> Prop {
    Prop::S(s.to_uppercase())
}

struct M<'a> {
    g: &'a mut Graph,
    mg: &'a MatGraph,
    /// Whether each graph node gives a vector.
    vecs: Vec<bool>,
    /// Key and main output socket names are by graph node index.
    key: Vec<String>,
    /// `mat_*` nodes: what feeds the material's own pin.
    own: Vec<Option<Src>>,
}

#[derive(Clone, Debug)]
enum Src {
    Link(String, Sock),
    Val(Val),
}

/// (Math operation, Vector Math operation); empty = none.
fn math(kind: &str) -> Option<(&'static str, &'static str)> {
    Some(match kind {
        "add" => ("ADD", "ADD"),
        "sub" => ("SUBTRACT", "SUBTRACT"),
        "mul" => ("MULTIPLY", "MULTIPLY"),
        "div" => ("DIVIDE", "DIVIDE"),
        "pow" => ("POWER", ""),
        "log" => ("LOGARITHM", ""),
        "sqrt" => ("SQRT", ""),
        "invsqrt" => ("INVERSE_SQRT", ""),
        "exp" => ("EXPONENT", ""),
        "abs" => ("ABSOLUTE", "ABSOLUTE"),
        "min" => ("MINIMUM", "MINIMUM"),
        "max" => ("MAXIMUM", "MAXIMUM"),
        "lt" => ("LESS_THAN", ""),
        "gt" => ("GREATER_THAN", ""),
        "sign" => ("SIGN", "SIGN"),
        "compare" => ("COMPARE", ""),
        "smin" => ("SMOOTH_MIN", ""),
        "smax" => ("SMOOTH_MAX", ""),
        "round" => ("ROUND", ""),
        "floor" => ("FLOOR", "FLOOR"),
        "ceil" => ("CEIL", "CEIL"),
        "trunc" => ("TRUNC", ""),
        "fract" => ("FRACT", "FRACTION"),
        "mod" => ("FLOORED_MODULO", ""),
        "fmod" => ("MODULO", "MODULO"),
        "wrap" => ("WRAP", "WRAP"),
        "snap" => ("SNAP", "SNAP"),
        "pingpong" => ("PINGPONG", ""),
        "sin" => ("SINE", "SINE"),
        "cos" => ("COSINE", "COSINE"),
        "tan" => ("TANGENT", "TANGENT"),
        "asin" => ("ARCSINE", ""),
        "acos" => ("ARCCOSINE", ""),
        "atan" => ("ARCTANGENT", ""),
        "atan2" => ("ARCTAN2", ""),
        "sinh" => ("SINH", ""),
        "cosh" => ("COSH", ""),
        "tanh" => ("TANH", ""),
        "dot" => ("", "DOT_PRODUCT"),
        "cross" => ("", "CROSS_PRODUCT"),
        "length" => ("", "LENGTH"),
        "distance" => ("", "DISTANCE"),
        "normalize" => ("", "NORMALIZE"),
        "reflect" => ("", "REFLECT"),
        "refract" => ("", "REFRACT"),
        "faceforward" => ("", "FACEFORWARD"),
        "project" => ("", "PROJECT"),
        _ => return None,
    })
}

impl M<'_> {
    fn node(&mut self, key: &str, id: &'static str, props: Vec<(&'static str, Prop)>) -> String {
        self.g.nodes.push(Node { key: key.into(), kind: Kind::Raw(id, props), inputs: vec![] });
        key.into()
    }
    fn wide(&self, a: &MatArg) -> bool {
        kiln_mat::is_vec(self.mg, &self.vecs, a)
    }
    fn link(&mut self, from: String, out: Sock, to: &str, inp: Sock) {
        self.g.links.push(Link { from, out, to: to.into(), inp });
    }

    /// Output socket of a graph node.
    fn out(&self, node: usize, out: u8) -> Sock {
        let k = self.mg.nodes[node].kind.as_str();
        match (k, out) {
            ("gen", _) => n("Generated"),
            ("uv", _) => n("UV"),
            ("pos", _) => n("Position"),
            ("obj" | "obj_nrm", _) => i(0),
            ("nrm", _) => n("Normal"),
            ("face_nrm", _) => n("True Normal"),
            ("view", _) => n("Incoming"),
            ("backface", _) => n("Backfacing"),
            ("rand", _) => n("Random"),
            ("obj_loc", _) => n("Location"),
            ("dot" | "length" | "distance", _) => i(1),
            ("map", _) => i(self.vec_node(node) as usize),
            ("mix", _) => i(if self.rgba_mix(node) { 2 } else { 0 }),
            ("facing", _) => i(1),
            ("wave" | "gradient", _) => i(1),
            ("voronoi", 0) => n(if self.text(node, "feature") == "radius" { "Radius" } else { "Distance" }),
            ("voronoi", 1) => n("Color"),
            ("voronoi", _) => n("Position"),
            (_, o) => i(o as usize),
        }
    }
    fn vec_node(&self, node: usize) -> bool {
        self.wide(&MatArg::N { node: node as u32, out: 0, comp: 0 })
    }
    fn rgba_mix(&self, node: usize) -> bool {
        self.vec_node(node) || self.text(node, "mode") != "mix"
    }
    fn text(&self, node: usize, k: &str) -> String {
        match self.mg.nodes[node].arg(k) {
            Some(MatArg::Text(t)) => t.clone(),
            _ => String::new(),
        }
    }

    /// Set or link an input. `ty`: 0 number, 1 vector, 2 colour.
    fn input(&mut self, to: &str, s: Sock, a: &MatArg, ty: u8) {
        let val = match (a, ty) {
            (MatArg::F(x), 0) => Val::F(*x),
            (MatArg::F(x), 1) => Val::V3([*x; 3]),
            (MatArg::F(x), _) => Val::Rgba([*x, *x, *x, 1.0]),
            (MatArg::V(v), 2) => Val::Rgba([v[0], v[1], v[2], 1.0]),
            (MatArg::V(v), _) => Val::V3(*v),
            (MatArg::N { node, out, comp }, _) => {
                let k = *node as usize;
                let (mut from, mut so) = match &self.own[k] {
                    Some(Src::Link(f, o)) => (f.clone(), *o),
                    Some(Src::Val(v)) => {
                        // the material's plain value, as a node
                        let v = v.clone();
                        let key = format!("mg{k}_own");
                        if !self.g.nodes.iter().any(|x| x.key == key) {
                            let id = if matches!(v, Val::F(_)) { "ShaderNodeValToRGB" } else { "ShaderNodeCombineXYZ" };
                            let _ = id;
                            self.node(&key, "ShaderNodeCombineXYZ", vec![]);
                            let c = match v {
                                Val::F(x) => [x, 0.0, 0.0],
                                Val::Rgba(c) => [c[0], c[1], c[2]],
                                Val::V3(c) => c,
                            };
                            let l = self.g.nodes.last_mut().expect("pushed");
                            l.inputs = (0..3).map(|j| (i(j), Val::F(c[j]))).collect();
                        }
                        if self.mg.nodes[k].kind != "mat_base" && self.mg.nodes[k].kind != "mat_emit" {
                            // a number: first component
                            let sep = self.part(key, i(0));
                            self.link(sep, i(0), to, s);
                            return;
                        }
                        (key, i(0))
                    }
                    None => (self.key[k].clone(), self.out(k, *out)),
                };
                if *comp > 0 {
                    from = self.part(from, so);
                    so = i(*comp as usize - 1);
                }
                self.link(from, so, to, s);
                return;
            }
            _ => return,
        };
        let node = self.g.nodes.iter_mut().find(|x| x.key == to).expect("target node");
        node.inputs.retain(|x| x.0 != s);
        node.inputs.push((s, val));
    }

    /// Separate XYZ of an output, shared.
    fn part(&mut self, from: String, so: Sock) -> String {
        let o = match so.bl {
            Bl::I(x) => x.to_string(),
            Bl::N(x) => x.replace(' ', "_"),
        };
        let key = format!("{from}_{o}_xyz");
        if !self.g.nodes.iter().any(|x| x.key == key) {
            self.node(&key, "ShaderNodeSeparateXYZ", vec![]);
            self.link(from, so, &key, i(0));
        }
        key
    }

    /// Blender's object space is that of the mesh; Kiln's is in metres. The nodes that give both: texture coordinates, and
    /// (`obj_size`) how long the object's axes are in the world.
    fn own_space(&mut self) -> String {
        let key = "obj_coords".to_string();
        if !self.g.nodes.iter().any(|x| x.key == key) {
            self.node(&key, "ShaderNodeTexCoord", vec![]);
            self.node("obj_size", "ShaderNodeCombineXYZ", vec![]);
            for (j, a) in ["x", "y", "z"].into_iter().enumerate() {
                let (turn, long) = (format!("obj_axis_{a}"), format!("obj_long_{a}"));
                let to = vec![("vector_type", up("vector")), ("convert_from", up("object")), ("convert_to", up("world"))];
                self.node(&turn, "ShaderNodeVectorTransform", to);
                let mut axis = [0.0; 3];
                axis[j] = 1.0;
                self.g.nodes.last_mut().expect("pushed").inputs = vec![(i(0), Val::V3(axis))];
                self.node(&long, "ShaderNodeVectorMath", vec![("operation", up("length"))]);
                self.link(turn, i(0), &long, i(0));
                self.link(long, i(1), "obj_size", i(j));
            }
        }
        key
    }
    /// `key` = that output of the texture coordinates with the size of the object.
    fn vector(&mut self, key: &str, op: &str, own: &str, out: Sock) {
        self.node(key, "ShaderNodeVectorMath", vec![("operation", up(op))]);
        self.link(own.into(), out, key, i(0));
        self.link("obj_size".into(), i(0), key, i(1));
    }

    fn add(&mut self, k: usize) {
        let nd: MatNode = self.mg.nodes[k].clone();
        let key = self.key[k].clone();
        let arg = |x: &str| nd.arg(x).cloned().unwrap_or(MatArg::F(0.0));
        let num = |x: &str| if let MatArg::F(v) = arg(x) { v } else { 0.0 };
        let txt = |x: &str| if let MatArg::Text(t) = arg(x) { t } else { String::new() };
        let dim = || Prop::S(format!("{}D", num("dim") as i32));
        let deg = |a: MatArg| match a {
            MatArg::F(x) => MatArg::F(x.to_radians()),
            MatArg::V(v) => MatArg::V(v.map(f32::to_radians)),
            a => a,
        };
        if let Some((f, v)) = math(&nd.kind) {
            let wide = f.is_empty() || self.vec_node(k);
            self.node(&key, if wide { "ShaderNodeVectorMath" } else { "ShaderNodeMath" }, vec![("operation", Prop::S(if wide { v } else { f }.into()))]);
            for (j, (_, a)) in nd.args.iter().enumerate() {
                // Refract keeps its IOR in the Scale input
                let ior = nd.kind == "refract" && j == 2;
                self.input(&key, i(if ior { 3 } else { j }), a, u8::from(wide && !ior));
            }
            return;
        }
        // (node, properties, inputs: argument, socket, type)
        type Ins = Vec<(&'static str, Sock, u8)>;
        let (id, props, ins): (&'static str, Vec<(&'static str, Prop)>, Ins) = match nd.kind.as_str() {
            "gen" => ("ShaderNodeTexCoord", vec![], vec![]),
            "obj" => {
                let own = self.own_space();
                self.vector(&key, "MULTIPLY", &own, n("Object"));
                return;
            }
            "obj_nrm" => {
                let (own, turned) = (self.own_space(), format!("{key}_size"));
                self.vector(&turned, "DIVIDE", &own, n("Normal"));
                self.node(&key, "ShaderNodeVectorMath", vec![("operation", up("normalize"))]);
                self.link(turned, i(0), &key, i(0));
                return;
            }
            "uv" => {
                self.g.nodes.push(Node { key, kind: Kind::UvMap(0), inputs: vec![] });
                return;
            }
            "pos" | "nrm" | "face_nrm" | "view" | "backface" => ("ShaderNodeNewGeometry", vec![], vec![]),
            "tangent" => ("ShaderNodeTangent", vec![("direction_type", up("uv_map"))], vec![]),
            "rand" | "obj_loc" => ("ShaderNodeObjectInfo", vec![], vec![]),
            "time" => ("ShaderNodeValue", vec![("driver", Prop::Driver("frame/fps"))], vec![]),
            "frame" => ("ShaderNodeValue", vec![("driver", Prop::Driver("frame"))], vec![]),
            "clamp" => ("ShaderNodeClamp", vec![], vec![("x", i(0), 0), ("min", i(1), 0), ("max", i(2), 0)]),
            "map" => {
                let w = self.vec_node(k);
                let ty = match txt("type").as_str() {
                    "stepped" => "STEPPED",
                    "smooth" => "SMOOTHSTEP",
                    "smoother" => "SMOOTHERSTEP",
                    _ => "LINEAR",
                };
                let o = if w { 6 } else { 0 };
                let names = ["x", "a", "b", "c", "d", "steps"];
                (
                    "ShaderNodeMapRange",
                    vec![
                        ("data_type", Prop::S(if w { "FLOAT_VECTOR" } else { "FLOAT" }.into())),
                        ("interpolation_type", Prop::S(ty.into())),
                        ("clamp", Prop::B(num("clamp") != 0.0)),
                    ],
                    names.iter().enumerate().map(|(j, a)| (*a, i(o + j), w as u8)).collect(),
                )
            }
            "vec" => ("ShaderNodeCombineXYZ", vec![], vec![("x", i(0), 0), ("y", i(1), 0), ("z", i(2), 0)]),
            "mapping" => {
                self.node(&key, "ShaderNodeMapping", vec![]);
                self.input(&key, n("Vector"), &arg("p"), 1);
                self.input(&key, n("Location"), &arg("loc"), 1);
                self.input(&key, n("Scale"), &arg("scale"), 1);
                let mut r = deg(arg("rot"));
                if let MatArg::N { .. } = r {
                    let rad = format!("{key}_rad");
                    self.node(&rad, "ShaderNodeVectorMath", vec![("operation", up("multiply"))]);
                    self.input(&rad, i(0), &r, 1);
                    self.input(&rad, i(1), &MatArg::F(1f32.to_radians()), 1);
                    self.link(rad, i(0), &key, n("Rotation"));
                    r = MatArg::Text(String::new());
                }
                self.input(&key, n("Rotation"), &r, 1);
                return;
            }
            "rotate" => {
                self.node(&key, "ShaderNodeVectorRotate", vec![("rotation_type", up("axis_angle"))]);
                self.input(&key, n("Vector"), &arg("p"), 1);
                self.input(&key, n("Axis"), &arg("axis"), 1);
                let a = arg("angle");
                if let MatArg::N { .. } = a {
                    let rad = format!("{key}_rad");
                    self.node(&rad, "ShaderNodeMath", vec![("operation", up("radians"))]);
                    self.input(&rad, i(0), &a, 0);
                    self.link(rad, i(0), &key, n("Angle"));
                } else {
                    self.input(&key, n("Angle"), &deg(a), 0);
                }
                return;
            }
            "mix" => {
                let rgba = self.rgba_mix(k);
                let mode = match txt("mode").as_str() {
                    "soft" => "SOFT_LIGHT".into(),
                    "linear" => "LINEAR_LIGHT".into(),
                    m => m.to_uppercase(),
                };
                let mut p = vec![("data_type", Prop::S(if rgba { "RGBA" } else { "FLOAT" }.into())), ("clamp_factor", Prop::B(true))];
                if rgba {
                    p.push(("blend_type", Prop::S(mode)));
                }
                let (o, t) = if rgba { (6, 2) } else { (2, 0) };
                ("ShaderNodeMix", p, vec![("t", i(0), 0), ("a", i(o), t), ("b", i(o + 1), t)])
            }
            "hsv" => ("ShaderNodeHueSaturation", vec![], vec![("hue", i(0), 0), ("sat", i(1), 0), ("val", i(2), 0), ("fac", i(3), 0), ("c", i(4), 2)]),
            "gamma" => ("ShaderNodeGamma", vec![], vec![("c", i(0), 2), ("gamma", i(1), 0)]),
            "bricon" => ("ShaderNodeBrightContrast", vec![], vec![("c", i(0), 2), ("bright", i(1), 0), ("contrast", i(2), 0)]),
            "invert" => ("ShaderNodeInvert", vec![], vec![("fac", i(0), 0), ("c", i(1), 2)]),
            "to_hsv" | "from_hsv" => {
                let to = nd.kind == "to_hsv";
                let a = format!("{key}_split");
                let (first, second) = if to { ("ShaderNodeSeparateColor", "ShaderNodeCombineXYZ") } else { ("ShaderNodeSeparateXYZ", "ShaderNodeCombineColor") };
                let hsv = || vec![("mode", up("hsv"))];
                self.node(&a, first, if to { hsv() } else { vec![] });
                self.input(&a, i(0), &arg("c"), if to { 2 } else { 1 });
                self.node(&key, second, if to { vec![] } else { hsv() });
                (0..3).for_each(|j| self.link(a.clone(), i(j), &key, i(j)));
                return;
            }
            "bw" => ("ShaderNodeRGBToBW", vec![], vec![("c", i(0), 2)]),
            "ramp" => {
                let MatArg::Stops(st) = arg("stops") else { return };
                let interp = match txt("interp").as_str() {
                    "constant" => kiln_ir::RampInterp::Constant,
                    "ease" => kiln_ir::RampInterp::Ease,
                    "cardinal" => kiln_ir::RampInterp::Cardinal,
                    "bspline" => kiln_ir::RampInterp::Bspline,
                    _ => kiln_ir::RampInterp::Linear,
                };
                let stops = st.iter().map(|(p, c)| kiln_ir::Stop { pos: *p, color: [c[0], c[1], c[2], 1.0] }).collect();
                self.g.nodes.push(Node { key: key.clone(), kind: Kind::Ramp(interp, stops), inputs: vec![] });
                self.input(&key, i(0), &arg("t"), 0);
                return;
            }
            "curve" => {
                let MatArg::Stops(st) = arg("stops") else { return };
                let c = st.iter().map(|(p, c)| [*p, c[0]]).collect();
                ("ShaderNodeFloatCurve", vec![("curve", Prop::Curve(c))], vec![("x", i(1), 0)])
            }
            "normalmap" => {
                self.g.nodes.push(Node { key: key.clone(), kind: Kind::NormalMap(0), inputs: vec![] });
                self.input(&key, n("Strength"), &arg("strength"), 0);
                self.input(&key, n("Color"), &arg("c"), 2);
                return;
            }
            "fresnel" => ("ShaderNodeFresnel", vec![], vec![("ior", i(0), 0)]),
            "facing" => ("ShaderNodeLayerWeight", vec![], vec![("blend", i(0), 0)]),
            "noise" => (
                "ShaderNodeTexNoise",
                vec![
                    ("noise_dimensions", dim()),
                    (
                        "noise_type",
                        Prop::S(
                            match txt("type").as_str() {
                                "multi" => "MULTIFRACTAL",
                                "hybrid" => "HYBRID_MULTIFRACTAL",
                                "ridged" => "RIDGED_MULTIFRACTAL",
                                "hetero" => "HETERO_TERRAIN",
                                _ => "FBM",
                            }
                            .into(),
                        ),
                    ),
                    ("normalize", Prop::B(num("norm") != 0.0)),
                ],
                vec![
                    ("p", n("Vector"), 1), ("w", n("W"), 0), ("scale", n("Scale"), 0), ("detail", n("Detail"), 0), ("rough", n("Roughness"), 0),
                    ("lac", n("Lacunarity"), 0), ("offset", n("Offset"), 0), ("gain", n("Gain"), 0), ("distort", n("Distortion"), 0),
                ],
            ),
            "voronoi" => (
                "ShaderNodeTexVoronoi",
                vec![
                    ("voronoi_dimensions", dim()),
                    (
                        "feature",
                        Prop::S(
                            match txt("feature").as_str() {
                                "f2" => "F2",
                                "smooth" => "SMOOTH_F1",
                                "edge" => "DISTANCE_TO_EDGE",
                                "radius" => "N_SPHERE_RADIUS",
                                _ => "F1",
                            }
                            .into(),
                        ),
                    ),
                    ("distance", Prop::S(if txt("metric") == "euclid" { "EUCLIDEAN".into() } else { txt("metric").to_uppercase() })),
                    ("normalize", Prop::B(num("norm") != 0.0)),
                ],
                vec![
                    ("p", n("Vector"), 1), ("w", n("W"), 0), ("scale", n("Scale"), 0), ("detail", n("Detail"), 0), ("rough", n("Roughness"), 0),
                    ("lac", n("Lacunarity"), 0), ("smooth", n("Smoothness"), 0), ("exp", n("Exponent"), 0), ("rand", n("Randomness"), 0),
                ],
            ),
            "wave" => {
                let rings = txt("type") == "rings";
                let d = match (txt("dir").as_str(), rings) {
                    ("diagonal" | "spherical", false) => "DIAGONAL".into(),
                    ("diagonal" | "spherical", true) => "SPHERICAL".into(),
                    (d, _) => d.to_uppercase(),
                };
                (
                    "ShaderNodeTexWave",
                    vec![("wave_type", up(&txt("type"))), (if rings { "rings_direction" } else { "bands_direction" }, Prop::S(d)), ("wave_profile", up(&txt("profile")))],
                    vec![
                        ("p", n("Vector"), 1), ("scale", n("Scale"), 0), ("distort", n("Distortion"), 0), ("detail", n("Detail"), 0),
                        ("dscale", n("Detail Scale"), 0), ("drough", n("Detail Roughness"), 0), ("phase", n("Phase Offset"), 0),
                    ],
                )
            }
            "magic" => (
                "ShaderNodeTexMagic",
                vec![("turbulence_depth", Prop::I(num("depth") as i32))],
                vec![("p", n("Vector"), 1), ("scale", n("Scale"), 0), ("distort", n("Distortion"), 0)],
            ),
            "gradient" => ("ShaderNodeTexGradient", vec![("gradient_type", up(&txt("type")))], vec![("p", n("Vector"), 1)]),
            "checker" => ("ShaderNodeTexChecker", vec![], vec![("p", n("Vector"), 1), ("a", n("Color1"), 2), ("b", n("Color2"), 2), ("scale", n("Scale"), 0)]),
            "brick" => (
                "ShaderNodeTexBrick",
                vec![
                    ("offset", Prop::F(num("offset"))), ("offset_frequency", Prop::I(num("freq") as i32)),
                    ("squash", Prop::F(num("squash"))), ("squash_frequency", Prop::I(num("sfreq") as i32)),
                ],
                vec![
                    ("p", n("Vector"), 1), ("a", n("Color1"), 2), ("b", n("Color2"), 2), ("mortar", n("Mortar"), 2), ("scale", n("Scale"), 0),
                    ("size", n("Mortar Size"), 0), ("smooth", n("Mortar Smooth"), 0), ("bias", n("Bias"), 0), ("width", n("Brick Width"), 0),
                    ("height", n("Row Height"), 0),
                ],
            ),
            "white" => ("ShaderNodeTexWhiteNoise", vec![("noise_dimensions", dim())], vec![("p", n("Vector"), 1), ("w", n("W"), 0)]),
            "image" => {
                let r = ImgRef {
                    // only a picture of the line can be inside a GLB; else a `#` belongs to the name
                    src: if txt("file").contains("#img:") { AssetRef::parse(&txt("file")) } else { AssetRef { file: txt("file"), frag: String::new() } },
                    data: txt("space") == "data",
                    wrap: if txt("wrap") == "clamp" { Wrap::Clamp } else { Wrap::Repeat },
                    filter: if txt("filter") == "nearest" { Filter::Nearest } else { Filter::Linear },
                };
                self.g.nodes.push(Node { key: key.clone(), kind: Kind::Image(r), inputs: vec![] });
                self.input(&key, n("Vector"), &arg("p"), 1);
                return;
            }
            _ => return, // mat_*: resolved by `own`
        };
        self.node(&key, id, props);
        for (a, s, ty) in ins {
            self.input(&key, s, &arg(a), ty);
        }
    }

    /// What feeds an input now.
    fn peek(&self, (node, s): &Pin) -> Option<Src> {
        if let Some(l) = self.g.links.iter().find(|l| l.to == *node && l.inp == *s) {
            return Some(Src::Link(l.from.clone(), l.out));
        }
        let b = self.g.nodes.iter().find(|x| x.key == *node)?;
        b.inputs.iter().find(|x| x.0 == *s).map(|x| Src::Val(x.1.clone()))
    }

    /// The same, taken out of the graph.
    fn take(&mut self, pin: &Pin) -> Option<Src> {
        let src = self.peek(pin);
        self.g.links.retain(|l| l.to != pin.0 || l.inp != pin.1);
        if let Some(b) = self.g.nodes.iter_mut().find(|x| x.key == pin.0) {
            b.inputs.retain(|x| x.0 != pin.1);
        }
        src
    }

    fn feed(&mut self, (to, s): &Pin, src: Src) {
        match src {
            Src::Link(f, o) => self.link(f, o, to, *s),
            Src::Val(v) => self.g.nodes.iter_mut().find(|n| n.key == *to).expect("node").inputs.push((*s, v)),
        }
    }

    /// An input's new source.
    fn set(&mut self, pin: &Pin, a: &MatArg, ty: u8) {
        self.take(pin);
        self.input(&pin.0, pin.1, a, ty);
    }

    /// `alpha=` on the graph's alpha, or on the material's own when the graph only reads it.
    fn alpha(&mut self, pin: &Pin, m: &Material, a: Option<&MatArg>) {
        match m.alpha {
            AlphaMode::Opaque => self.set(pin, &MatArg::F(1.0), 0),
            AlphaMode::Mask if m.cutoff == 0.0 => self.set(pin, &MatArg::F(1.0), 0),
            AlphaMode::Mask if m.cutoff > 1.0 => self.set(pin, &MatArg::F(0.0), 0),
            AlphaMode::Mask => {
                // 1 - (alpha < cutoff), as for a texture
                let before = self.take(pin);
                self.node("mg_hole", "ShaderNodeMath", vec![("operation", up("less_than"))]);
                match (a, before) {
                    (Some(a), _) => self.input("mg_hole", i(0), a, 0),
                    (None, Some(src)) => self.feed(&("mg_hole".into(), i(0)), src),
                    _ => {}
                }
                self.input("mg_hole", i(1), &MatArg::F(m.cutoff), 0);
                self.node("mg_solid", "ShaderNodeMath", vec![("operation", up("subtract"))]);
                self.input("mg_solid", i(0), &MatArg::F(1.0), 0);
                self.link("mg_hole".into(), i(0), "mg_solid", i(1));
                self.link("mg_solid".into(), i(0), &pin.0, pin.1);
            }
            AlphaMode::Blend => {
                if let Some(a) = a {
                    self.set(pin, a, 0);
                }
            }
        }
    }
}

/// Principled input of a channel, its type and the factor from Kiln's unit.
fn socket(c: &str) -> Option<(Sock, u8, f32)> {
    Some(match c {
        "metal" => (sk::METAL, 0, 1.0),
        "rough" => (sk::ROUGH, 0, 1.0),
        "emit" => (sk::EMIT, 2, 1.0),
        "emit_strength" => (sk::EMIT_STR, 0, 1.0),
        "clearcoat" => (sk::COAT, 0, 1.0),
        "clearcoat_rough" => (sk::COAT_ROUGH, 0, 1.0),
        "transmission" => (sk::TRANS, 0, 1.0),
        "ior" => (sk::IOR, 0, 1.0),
        "specular" => (sk::SPEC, 0, 0.5),
        "specular_color" => (sk::SPEC_TINT, 2, 1.0),
        "aniso" => (sk::ANISO, 0, 1.0),
        "aniso_rot" => (sk::ANISO_ROT, 0, 1.0 / 360.0),
        _ => return None,
    })
}

/// Add the material's graph to its node graph. Channels a material has no place for (`rough` with `unlit=true`) stay out;
/// `kiln_ir::matgraph::idle_channels` names them.
pub(crate) fn add(g: &mut Graph, h: &Hooks, m: &Material) {
    let Some(mg) = &m.graph else { return };
    let mg = &*kiln_mat::with_pictures(mg, m);
    let count = mg.nodes.len();
    let mut b = M { g, mg, vecs: kiln_mat::vecs(mg), key: (0..count).map(|k| format!("mg{k}")).collect(), own: vec![None; count] };
    let bsdf = |s: Sock| h.bsdf.clone().map(|p| (p, s));
    // the material's own values, read by `mat_*`
    for (k, x) in mg.nodes.iter().enumerate() {
        let Some(c) = x.kind.strip_prefix("mat_") else { continue };
        let (pin, plain) = match c {
            "base" => (h.base.first().cloned(), Val::Rgba(m.base)),
            "alpha" => (h.own_alpha.clone(), Val::F(m.base[3])),
            "metal" => (bsdf(sk::METAL), Val::F(m.metal)),
            "rough" => (bsdf(sk::ROUGH), Val::F(m.rough)),
            _ => (bsdf(sk::EMIT), Val::Rgba([m.emit[0], m.emit[1], m.emit[2], 1.0])),
        };
        b.own[k] = Some(pin.and_then(|p| b.peek(&p)).unwrap_or(Src::Val(plain)));
    }
    (0..count).for_each(|k| b.add(k));
    for (c, a) in &mg.outs {
        if c == "base" {
            h.base.iter().for_each(|p| b.set(p, a, 2));
            continue;
        }
        let Some((s, ty, f)) = socket(c) else { continue };
        let Some(pin) = bsdf(s) else { continue };
        match a {
            MatArg::F(x) => b.set(&pin, &MatArg::F(x * f), ty),
            a if f == 1.0 => b.set(&pin, a, ty),
            a => {
                let k = format!("mg_{c}");
                b.node(&k, "ShaderNodeMath", vec![("operation", up("multiply"))]);
                b.input(&k, i(0), a, 0);
                b.input(&k, i(1), &MatArg::F(f), 0);
                b.take(&pin);
                b.link(k, i(0), &pin.0, s);
            }
        }
    }
    let reads_alpha = mg.nodes.iter().any(|n| n.kind == "mat_alpha");
    if let (Some(pin), true) = (&h.alpha, mg.out("alpha").is_some() || reads_alpha) {
        b.alpha(pin, m, mg.out("alpha"));
    }
    if let Some(a) = mg.out("normal") {
        h.normal.iter().for_each(|p| b.set(p, a, 1));
    }
    if let Some(a) = mg.out("bump") {
        for (j, pin) in h.normal.iter().enumerate() {
            let before = b.take(pin);
            let k = if j == 0 { "mg_bump".to_string() } else { format!("mg_bump{j}") };
            b.node(&k, "ShaderNodeBump", vec![]);
            b.input(&k, n("Strength"), &MatArg::F(1.0), 0);
            b.input(&k, n("Distance"), &MatArg::F(1.0), 0);
            b.input(&k, n("Height"), a, 0);
            if let Some(Src::Link(f, o)) = before {
                b.link(f, o, &k, n("Normal"));
            }
            b.link(k, i(0), &pin.0, pin.1);
        }
    }
    b.g.refract |= mg.out("transmission").is_some();
}

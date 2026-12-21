//! Node catalog: kinds, inputs (types, defaults), outputs, and the Blender node each maps to.
//! The `.kiln` syntax, help, bridge import and evaluator all read this table.

/// Input or output type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    Geo,
    Float,
    Int,
    Bool,
    Vec3,
    /// Euler rotation (radians in the IR, degrees in `.kiln`).
    Rot,
    /// Float or vector, by the node's `type`.
    Num,
    /// One of the listed names.
    Enum(&'static [&'static str]),
    /// An object name.
    Obj,
}

/// Default of an input.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Def {
    None,
    F(f64),
    V([f64; 3]),
    B(bool),
    E(&'static str),
    /// The Position field.
    Pos,
    /// The ID field (`id` attribute, else index).
    Id,
}

/// One input.
#[derive(Clone, Copy, Debug)]
pub struct In {
    pub key: &'static str,
    pub ty: Ty,
    pub def: Def,
    /// Blender socket identifier (bridge import), "" = the enum/property `blender_prop`.
    pub bl: &'static str,
}

/// One node kind.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub kind: &'static str,
    /// Blender `bl_idname`.
    pub blender: &'static str,
    pub ins: &'static [In],
    pub outs: &'static [(&'static str, Ty)],
    pub help: &'static str,
}

const fn i(key: &'static str, ty: Ty, def: Def, bl: &'static str) -> In {
    In { key, ty, def, bl }
}

pub const FILL: &[&str] = &["none", "ngon", "tris"];
pub const SPACE: &[&str] = &["original", "relative"];
pub const RTYPE: &[&str] = &["float", "vector", "int", "bool"];
pub const LINE_MODE: &[&str] = &["offset", "end"];
pub const M2P_MODE: &[&str] = &["verts", "faces"];

use Def::*;
use Ty::*;

/// Every node kind.
pub const SPECS: &[Spec] = &[
    Spec {
        kind: "input",
        blender: "NodeGroupInput",
        ins: &[],
        outs: &[("geo", Geo)],
        help: "the object's own mesh",
    },
    Spec {
        kind: "object",
        blender: "GeometryNodeObjectInfo",
        ins: &[
            i("obj", Obj, None, "Object"),
            i("space", Enum(SPACE), E("original"), "transform_space"),
        ],
        outs: &[("geo", Geo)],
        help: "another object's mesh; space=relative puts it where it is in the world",
    },
    Spec {
        kind: "grid",
        blender: "GeometryNodeMeshGrid",
        ins: &[
            i("size_x", Float, F(1.0), "Size X"),
            i("size_y", Float, F(1.0), "Size Y"),
            i("vx", Int, F(3.0), "Vertices X"),
            i("vy", Int, F(3.0), "Vertices Y"),
        ],
        outs: &[("mesh", Geo)],
        help: "flat grid in XY",
    },
    Spec {
        kind: "cube",
        blender: "GeometryNodeMeshCube",
        ins: &[
            i("size", Vec3, V([1.0, 1.0, 1.0]), "Size"),
            i("vx", Int, F(2.0), "Vertices X"),
            i("vy", Int, F(2.0), "Vertices Y"),
            i("vz", Int, F(2.0), "Vertices Z"),
        ],
        outs: &[("mesh", Geo)],
        help: "box",
    },
    Spec {
        kind: "sphere",
        blender: "GeometryNodeMeshUVSphere",
        ins: &[
            i("seg", Int, F(32.0), "Segments"),
            i("rings", Int, F(16.0), "Rings"),
            i("r", Float, F(1.0), "Radius"),
        ],
        outs: &[("mesh", Geo)],
        help: "UV sphere",
    },
    Spec {
        kind: "cylinder",
        blender: "GeometryNodeMeshCylinder",
        ins: &[
            i("verts", Int, F(32.0), "Vertices"),
            i("side", Int, F(1.0), "Side Segments"),
            i("fill_seg", Int, F(1.0), "Fill Segments"),
            i("r", Float, F(1.0), "Radius"),
            i("depth", Float, F(2.0), "Depth"),
            i("fill", Enum(FILL), E("ngon"), "fill_type"),
        ],
        outs: &[("mesh", Geo)],
        help: "cylinder along Z",
    },
    Spec {
        kind: "cone",
        blender: "GeometryNodeMeshCone",
        ins: &[
            i("verts", Int, F(32.0), "Vertices"),
            i("side", Int, F(1.0), "Side Segments"),
            i("fill_seg", Int, F(1.0), "Fill Segments"),
            i("r1", Float, F(0.0), "Radius Top"),
            i("r2", Float, F(1.0), "Radius Bottom"),
            i("depth", Float, F(2.0), "Depth"),
            i("fill", Enum(FILL), E("ngon"), "fill_type"),
        ],
        outs: &[("mesh", Geo)],
        help: "cone along Z (r1 top, r2 bottom)",
    },
    Spec {
        kind: "circle",
        blender: "GeometryNodeMeshCircle",
        ins: &[
            i("verts", Int, F(32.0), "Vertices"),
            i("r", Float, F(1.0), "Radius"),
            i("fill", Enum(FILL), E("none"), "fill_type"),
        ],
        outs: &[("mesh", Geo)],
        help: "mesh circle in XY",
    },
    Spec {
        kind: "line",
        blender: "GeometryNodeMeshLine",
        ins: &[
            i("count", Int, F(10.0), "Count"),
            i("start", Vec3, V([0.0, 0.0, 0.0]), "Start Location"),
            i("offset", Vec3, V([0.0, 0.0, 1.0]), "Offset"),
            i("mode", Enum(LINE_MODE), E("offset"), "mode"),
        ],
        outs: &[("mesh", Geo)],
        help: "count vertices from start, offset apart (mode=end: offset is the end point)",
    },
    Spec {
        kind: "curve_line",
        blender: "GeometryNodeCurvePrimitiveLine",
        ins: &[
            i("start", Vec3, V([0.0, 0.0, 0.0]), "Start"),
            i("end", Vec3, V([0.0, 0.0, 1.0]), "End"),
        ],
        outs: &[("curve", Geo)],
        help: "straight curve",
    },
    Spec {
        kind: "curve_circle",
        blender: "GeometryNodeCurvePrimitiveCircle",
        ins: &[
            i("res", Int, F(32.0), "Resolution"),
            i("r", Float, F(1.0), "Radius"),
        ],
        outs: &[("curve", Geo)],
        help: "closed curve circle in XY",
    },
    Spec {
        kind: "transform",
        blender: "GeometryNodeTransform",
        ins: &[
            i("geo", Geo, None, "Geometry"),
            i("pos", Vec3, V([0.0, 0.0, 0.0]), "Translation"),
            i("rot", Rot, V([0.0, 0.0, 0.0]), "Rotation"),
            i("scale", Vec3, V([1.0, 1.0, 1.0]), "Scale"),
        ],
        outs: &[("geo", Geo)],
        help: "move/rotate/scale",
    },
    Spec {
        kind: "join",
        blender: "GeometryNodeJoinGeometry",
        ins: &[
            i("a", Geo, None, "Geometry"),
            i("b", Geo, None, "Geometry"),
            i("c", Geo, None, "Geometry"),
            i("d", Geo, None, "Geometry"),
        ],
        outs: &[("geo", Geo)],
        help: "merge geometries",
    },
    Spec {
        kind: "scatter",
        blender: "GeometryNodeDistributePointsOnFaces",
        ins: &[
            i("mesh", Geo, None, "Mesh"),
            i("density", Float, F(10.0), "Density"),
            i("seed", Int, F(0.0), "Seed"),
            i("sel", Bool, B(true), "Selection"),
        ],
        outs: &[("points", Geo), ("normal", Vec3), ("rotation", Rot)],
        help: "random points on faces (points per m2)",
    },
    Spec {
        kind: "instance",
        blender: "GeometryNodeInstanceOnPoints",
        ins: &[
            i("points", Geo, None, "Points"),
            i("inst", Geo, None, "Instance"),
            i("sel", Bool, B(true), "Selection"),
            i("rot", Rot, V([0.0, 0.0, 0.0]), "Rotation"),
            i("scale", Vec3, V([1.0, 1.0, 1.0]), "Scale"),
        ],
        outs: &[("instances", Geo)],
        help: "a copy of inst on every point (shared mesh)",
    },
    Spec {
        kind: "realize",
        blender: "GeometryNodeRealizeInstances",
        ins: &[i("geo", Geo, None, "Geometry")],
        outs: &[("geo", Geo)],
        help: "instances to real geometry",
    },
    Spec {
        kind: "set_pos",
        blender: "GeometryNodeSetPosition",
        ins: &[
            i("geo", Geo, None, "Geometry"),
            i("sel", Bool, B(true), "Selection"),
            i("pos", Vec3, Pos, "Position"),
            i("offset", Vec3, V([0.0, 0.0, 0.0]), "Offset"),
        ],
        outs: &[("geo", Geo)],
        help: "move points / vertices / instances",
    },
    Spec {
        kind: "mesh_to_points",
        blender: "GeometryNodeMeshToPoints",
        ins: &[
            i("mesh", Geo, None, "Mesh"),
            i("mode", Enum(M2P_MODE), E("verts"), "mode"),
            i("radius", Float, F(0.05), "Radius"),
        ],
        outs: &[("points", Geo)],
        help: "points at vertices or face centres",
    },
    Spec {
        kind: "resample",
        blender: "GeometryNodeResampleCurve",
        ins: &[
            i("curve", Geo, None, "Curve"),
            i("count", Int, F(10.0), "Count"),
        ],
        outs: &[("curve", Geo)],
        help: "count evenly spaced points",
    },
    Spec {
        kind: "curve_to_mesh",
        blender: "GeometryNodeCurveToMesh",
        ins: &[
            i("curve", Geo, None, "Curve"),
            i("profile", Geo, None, "Profile Curve"),
            i("caps", Bool, B(false), "Fill Caps"),
        ],
        outs: &[("mesh", Geo)],
        help: "sweep profile along curve (tube)",
    },
    Spec {
        kind: "random",
        blender: "FunctionNodeRandomValue",
        ins: &[
            i("type", Enum(RTYPE), E("float"), "data_type"),
            i("min", Num, F(0.0), "Min"),
            i("max", Num, F(1.0), "Max"),
            i("prob", Float, F(0.5), "Probability"),
            i("id", Int, Id, "ID"),
            i("seed", Int, F(0.0), "Seed"),
        ],
        outs: &[("value", Num)],
        help: "random per element (Blender's hash)",
    },
    Spec {
        kind: "math",
        blender: "ShaderNodeMath",
        ins: &[
            i("op", Enum(crate::field::MATH_OPS), E("add"), "operation"),
            i("a", Float, F(0.5), "0"),
            i("b", Float, F(0.5), "1"),
            i("c", Float, F(0.5), "2"),
        ],
        outs: &[("value", Float)],
        help: "float math",
    },
    Spec {
        kind: "vmath",
        blender: "ShaderNodeVectorMath",
        ins: &[
            i("op", Enum(crate::field::VMATH_OPS), E("add"), "operation"),
            i("a", Vec3, V([0.0, 0.0, 0.0]), "0"),
            i("b", Vec3, V([0.0, 0.0, 0.0]), "1"),
            i("s", Float, F(1.0), "Scale"),
        ],
        outs: &[("vector", Vec3), ("value", Float)],
        help: "vector math",
    },
    Spec {
        kind: "pos",
        blender: "GeometryNodeInputPosition",
        ins: &[],
        outs: &[("pos", Vec3)],
        help: "position",
    },
    Spec {
        kind: "normal",
        blender: "GeometryNodeInputNormal",
        ins: &[],
        outs: &[("normal", Vec3)],
        help: "normal",
    },
    Spec {
        kind: "index",
        blender: "GeometryNodeInputIndex",
        ins: &[],
        outs: &[("index", Int)],
        help: "element index",
    },
    Spec {
        kind: "id",
        blender: "GeometryNodeInputID",
        ins: &[],
        outs: &[("id", Int)],
        help: "stable id",
    },
    Spec {
        kind: "combine",
        blender: "ShaderNodeCombineXYZ",
        ins: &[
            i("x", Float, F(0.0), "X"),
            i("y", Float, F(0.0), "Y"),
            i("z", Float, F(0.0), "Z"),
        ],
        outs: &[("vector", Vec3)],
        help: "x,y,z to vector",
    },
    Spec {
        kind: "separate",
        blender: "ShaderNodeSeparateXYZ",
        ins: &[i("v", Vec3, V([0.0, 0.0, 0.0]), "Vector")],
        outs: &[("x", Float), ("y", Float), ("z", Float)],
        help: "vector to x,y,z",
    },
];

/// Spec of a kind.
///
/// ```
/// assert_eq!(kiln_geo::nodes::spec("scatter").unwrap().blender, "GeometryNodeDistributePointsOnFaces");
/// ```
pub fn spec(kind: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.kind == kind)
}

/// Spec by Blender `bl_idname`.
pub fn by_blender(idname: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.blender == idname)
}

impl Spec {
    pub fn input(&self, key: &str) -> Option<&'static In> {
        self.ins.iter().find(|i| i.key == key)
    }
    /// Output index by name ("" = 0).
    pub fn out(&self, key: &str) -> Option<usize> {
        if key.is_empty() {
            return Some(0);
        }
        self.outs.iter().position(|(k, _)| *k == key)
    }
}

/// One line per node kind for `inspect what=help` (`kind in=default.. -> outs: help`).
pub fn help() -> String {
    let mut s = String::new();
    for sp in SPECS {
        let ins: Vec<String> = sp
            .ins
            .iter()
            .map(|i| match (i.ty, i.def) {
                (Ty::Geo, _) => i.key.to_string(),
                (_, Def::F(v)) => format!("{}={}", i.key, v),
                (_, Def::V(v)) if i.ty == Ty::Rot => format!(
                    "{}={},{},{}",
                    i.key,
                    v[0].to_degrees(),
                    v[1].to_degrees(),
                    v[2].to_degrees()
                ),
                (_, Def::V(v)) => format!("{}={},{},{}", i.key, v[0], v[1], v[2]),
                (_, Def::B(b)) => format!("{}={}", i.key, u8::from(b)),
                (Ty::Enum(o), Def::E(e)) if o.len() <= 4 => {
                    format!("{}={}", i.key, o.join("|")).replacen(e, &format!("{e}*"), 1)
                }
                (_, Def::E(e)) => format!("{}={e}", i.key),
                (_, Def::Pos) => format!("{}=pos", i.key),
                (_, Def::Id) => format!("{}=id", i.key),
                (_, Def::None) => i.key.to_string(),
            })
            .collect();
        let outs: Vec<&str> = sp.outs.iter().map(|(k, _)| *k).collect();
        s += &format!(
            "  {} {} -> {}: {}\n",
            sp.kind,
            ins.join(" "),
            outs.join(","),
            sp.help
        );
    }
    s
}

/// Blender enum identifiers for an enum input (ours, Blender's), by node kind and key.
pub fn bl_enum(kind: &str, key: &str) -> &'static [(&'static str, &'static str)] {
    match (kind, key) {
        (_, "fill") => &[("none", "NONE"), ("ngon", "NGON"), ("tris", "TRIANGLE_FAN")],
        (_, "space") => &[("original", "ORIGINAL"), ("relative", "RELATIVE")],
        ("random", "type") => &[
            ("float", "FLOAT"),
            ("vector", "FLOAT_VECTOR"),
            ("int", "INT"),
            ("bool", "BOOLEAN"),
        ],
        ("line", "mode") => &[("offset", "OFFSET"), ("end", "END_POINTS")],
        ("mesh_to_points", "mode") => &[("verts", "VERTICES"), ("faces", "FACES")],
        ("math", "op") => &[
            ("add", "ADD"),
            ("sub", "SUBTRACT"),
            ("mul", "MULTIPLY"),
            ("div", "DIVIDE"),
            ("madd", "MULTIPLY_ADD"),
            ("pow", "POWER"),
            ("log", "LOGARITHM"),
            ("sqrt", "SQRT"),
            ("abs", "ABSOLUTE"),
            ("min", "MINIMUM"),
            ("max", "MAXIMUM"),
            ("lt", "LESS_THAN"),
            ("gt", "GREATER_THAN"),
            ("sign", "SIGN"),
            ("round", "ROUND"),
            ("floor", "FLOOR"),
            ("ceil", "CEIL"),
            ("fract", "FRACT"),
            ("mod", "MODULO"),
            ("fmod", "FLOORED_MODULO"),
            ("wrap", "WRAP"),
            ("snap", "SNAP"),
            ("sin", "SINE"),
            ("cos", "COSINE"),
            ("tan", "TANGENT"),
            ("rad", "RADIANS"),
            ("deg", "DEGREES"),
        ],
        ("vmath", "op") => &[
            ("add", "ADD"),
            ("sub", "SUBTRACT"),
            ("mul", "MULTIPLY"),
            ("div", "DIVIDE"),
            ("scale", "SCALE"),
            ("cross", "CROSS_PRODUCT"),
            ("dot", "DOT_PRODUCT"),
            ("length", "LENGTH"),
            ("distance", "DISTANCE"),
            ("normalize", "NORMALIZE"),
            ("min", "MINIMUM"),
            ("max", "MAXIMUM"),
            ("abs", "ABSOLUTE"),
            ("floor", "FLOOR"),
            ("fract", "FRACTION"),
        ],
        _ => &[],
    }
}

/// Blender output socket name of output `key` of `kind`.
pub fn bl_out(kind: &str, key: &str) -> &'static str {
    match (kind, key) {
        ("input", _)
        | ("object", _)
        | ("transform", _)
        | ("join", _)
        | ("realize", _)
        | ("set_pos", _) => "Geometry",
        (_, "mesh") => "Mesh",
        (_, "curve") => "Curve",
        (_, "points") => "Points",
        (_, "instances") => "Instances",
        (_, "normal") => "Normal",
        (_, "rotation") => "Rotation",
        (_, "value") => "Value",
        (_, "vector") => "Vector",
        (_, "pos") => "Position",
        (_, "index") => "Index",
        (_, "id") => "ID",
        (_, "x") => "X",
        (_, "y") => "Y",
        (_, "z") => "Z",
        _ => "",
    }
}

/// The catalog as JSON (for the Blender-side parity and import scripts).
pub fn catalog_json() -> String {
    let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let mut out = vec![];
    for sp in SPECS {
        let ins: Vec<String> = sp
            .ins
            .iter()
            .map(|i| {
                let ty = match i.ty {
                    Ty::Geo => "geo",
                    Ty::Float => "float",
                    Ty::Int => "int",
                    Ty::Bool => "bool",
                    Ty::Vec3 => "vec",
                    Ty::Rot => "rot",
                    Ty::Num => "num",
                    Ty::Enum(_) => "enum",
                    Ty::Obj => "obj",
                };
                let en: Vec<String> = bl_enum(sp.kind, i.key)
                    .iter()
                    .map(|(a, b)| format!("{}:{}", q(a), q(b)))
                    .collect();
                format!(
                    "{{\"key\":{},\"ty\":\"{ty}\",\"bl\":{},\"enum\":{{{}}}}}",
                    q(i.key),
                    q(i.bl),
                    en.join(",")
                )
            })
            .collect();
        let outs: Vec<String> = sp
            .outs
            .iter()
            .map(|(k, _)| format!("[{},{}]", q(k), q(bl_out(sp.kind, k))))
            .collect();
        out.push(format!(
            "{}:{{\"blender\":{},\"ins\":[{}],\"outs\":[{}]}}",
            q(sp.kind),
            q(sp.blender),
            ins.join(","),
            outs.join(",")
        ));
    }
    format!("{{{}}}", out.join(","))
}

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
    /// Any other name.
    Name,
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
    /// The Normal field.
    Normal,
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
pub const DELAUNAY: &[&str] = &["full", "inside", "holes"];
pub const RULE: &[&str] = &["evenodd", "nonzero"];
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
        kind: "place",
        blender: "",
        ins: &[],
        outs: &[("geo", Geo)],
        help: "kiln's own scatter; written as the `place` recipe line",
    },
    Spec {
        kind: "terrain",
        blender: "",
        ins: &[],
        outs: &[("geo", Geo)],
        help: "land shaped by water; written as the `terrain` recipe line",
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
    Spec {
        kind: "map",
        blender: "ShaderNodeMapRange",
        ins: &[
            i("v", Float, F(1.0), "Value"),
            i("from_min", Float, F(0.0), "From Min"),
            i("from_max", Float, F(1.0), "From Max"),
            i("to_min", Float, F(0.0), "To Min"),
            i("to_max", Float, F(1.0), "To Max"),
            i("steps", Float, F(4.0), "Steps"),
            i(
                "mode",
                Enum(crate::more::MAP_MODE),
                E("linear"),
                "interpolation_type",
            ),
            i("clamp", Enum(crate::more::ON), E("1"), "clamp"),
        ],
        outs: &[("value", Float)],
        help: "v from one range to another",
    },
    Spec {
        kind: "mix",
        blender: "ShaderNodeMix",
        ins: &[
            i("a", Num, F(0.0), "A"),
            i("b", Num, F(0.0), "B"),
            i("t", Float, F(0.5), "Factor"),
        ],
        outs: &[("value", Num)],
        help: "a to b by t (numbers or vectors)",
    },
    Spec {
        kind: "switch",
        blender: "GeometryNodeSwitch",
        ins: &[
            i("on", Bool, B(false), "Switch"),
            i("a", Num, F(0.0), "False"),
            i("b", Num, F(0.0), "True"),
        ],
        outs: &[("out", Num)],
        help: "b where on, else a (values or geometry)",
    },
    Spec {
        kind: "compare",
        blender: "FunctionNodeCompare",
        ins: &[
            i("op", Enum(crate::more::COMPARE_OPS), E("gt"), "operation"),
            i("a", Float, F(0.0), "A"),
            i("b", Float, F(0.0), "B"),
            i("eps", Float, F(0.001), "Epsilon"),
        ],
        outs: &[("yes", Bool)],
        help: "a > b and the like, for sel=",
    },
    Spec {
        kind: "bool",
        blender: "FunctionNodeBooleanMath",
        ins: &[
            i("op", Enum(crate::more::BOOL_OPS), E("and"), "operation"),
            i("a", Bool, B(false), "0"),
            i("b", Bool, B(false), "1"),
        ],
        outs: &[("yes", Bool)],
        help: "join two sel=",
    },
    Spec {
        kind: "clamp",
        blender: "ShaderNodeClamp",
        ins: &[
            i("v", Float, F(1.0), "Value"),
            i("min", Float, F(0.0), "Min"),
            i("max", Float, F(1.0), "Max"),
        ],
        outs: &[("value", Float)],
        help: "v held between min and max",
    },
    Spec {
        kind: "noise",
        blender: "ShaderNodeTexNoise",
        ins: &[
            i("at", Vec3, Pos, "Vector"),
            i("scale", Float, F(5.0), "Scale"),
            i("detail", Float, F(2.0), "Detail"),
            i("rough", Float, F(0.5), "Roughness"),
            i("lac", Float, F(2.0), "Lacunarity"),
            i("distort", Float, F(0.0), "Distortion"),
        ],
        outs: &[("fac", Float), ("color", Vec3)],
        help: "Blender's Perlin noise, 0 to 1 (about 0.5); color = three of them",
    },
    Spec {
        kind: "near",
        blender: "GeometryNodeProximity",
        ins: &[
            i("geo", Geo, None, "Geometry"),
            i("at", Vec3, Pos, "Sample Position"),
            i(
                "to",
                Enum(crate::more::NEAR_TO),
                E("faces"),
                "target_element",
            ),
        ],
        outs: &[("pos", Vec3), ("dist", Float)],
        help: "nearest place on geo, and how far",
    },
    Spec {
        kind: "voronoi",
        blender: "ShaderNodeTexVoronoi",
        ins: &[
            i("at", Vec3, Pos, "Vector"),
            i("scale", Float, F(5.0), "Scale"),
            i("detail", Float, F(0.0), "Detail"),
            i("rough", Float, F(0.5), "Roughness"),
            i("lac", Float, F(2.0), "Lacunarity"),
            i("smooth", Float, F(1.0), "Smoothness"),
            i("exp", Float, F(0.5), "Exponent"),
            i("random", Float, F(1.0), "Randomness"),
            i("feature", Enum(crate::more::FEATURE), E("f1"), "feature"),
            i("metric", Enum(crate::more::METRIC), E("euclid"), "distance"),
        ],
        outs: &[("dist", Float), ("color", Vec3), ("pos", Vec3)],
        help: "cells: distance to the nearest point (or edge), a colour per cell, the point",
    },
    Spec {
        kind: "raycast",
        blender: "GeometryNodeRaycast",
        ins: &[
            i("geo", Geo, None, "Target Geometry"),
            i("value", Num, F(0.0), "Attribute"),
            i("at", Vec3, Pos, "Source Position"),
            i("dir", Vec3, V([0.0, 0.0, -1.0]), "Ray Direction"),
            i("length", Float, F(100.0), "Ray Length"),
        ],
        outs: &[
            ("hit", Bool),
            ("pos", Vec3),
            ("normal", Vec3),
            ("dist", Float),
            ("value", Num),
        ],
        help: "where a ray from each point first meets geo; value = geo's own there",
    },
    Spec {
        kind: "sample_index",
        blender: "GeometryNodeSampleIndex",
        ins: &[
            i("geo", Geo, None, "Geometry"),
            i("value", Num, F(0.0), "Value"),
            i("index", Int, F(0.0), "Index"),
            i("domain", Enum(crate::more::DOMAIN), E("points"), "domain"),
            i("clamp", Bool, B(false), "clamp"),
        ],
        outs: &[("value", Num)],
        help: "the value geo has at that number",
    },
    Spec {
        kind: "sample_nearest",
        blender: "GeometryNodeSampleNearest",
        ins: &[
            i("geo", Geo, None, "Geometry"),
            i("at", Vec3, Pos, "Sample Position"),
            i("domain", Enum(&["points", "faces"]), E("points"), "domain"),
        ],
        outs: &[("index", Int)],
        help: "number of geo's nearest point or face",
    },
    Spec {
        kind: "sample_surface",
        blender: "GeometryNodeSampleNearestSurface",
        ins: &[
            i("geo", Geo, None, "Mesh"),
            i("value", Num, F(0.0), "Value"),
            i("at", Vec3, Pos, "Sample Position"),
        ],
        outs: &[("value", Num), ("valid", Bool)],
        help: "the value geo has at its nearest place",
    },
    Spec {
        kind: "align",
        blender: "FunctionNodeAlignRotationToVector",
        ins: &[
            i("rot", Rot, V([0.0, 0.0, 0.0]), "Rotation"),
            i("t", Float, F(1.0), "Factor"),
            i("to", Vec3, V([0.0, 0.0, 1.0]), "Vector"),
            i("axis", Enum(crate::more::AXIS), E("z"), "axis"),
            i("pivot", Enum(crate::more::PIVOT), E("auto"), "pivot_axis"),
        ],
        outs: &[("rot", Rot)],
        help: "rotation whose axis points along to",
    },
    Spec {
        kind: "attr",
        blender: "GeometryNodeInputNamedAttribute",
        ins: &[i("name", Name, None, "Name")],
        outs: &[("value", Num)],
        help: "values kept by store",
    },
    Spec {
        kind: "store",
        blender: "GeometryNodeStoreNamedAttribute",
        ins: &[
            i("geo", Geo, None, "Geometry"),
            i("name", Name, None, "Name"),
            i("value", Num, F(0.0), "Value"),
            i("sel", Bool, B(true), "Selection"),
            i("domain", Enum(crate::more::DOMAIN), E("points"), "domain"),
        ],
        outs: &[("geo", Geo)],
        help: "keep values by name; name=color shows with mat vcol=true, name=uv is the UVs",
    },
    Spec {
        kind: "extrude",
        blender: "GeometryNodeExtrudeMesh",
        ins: &[
            i("mesh", Geo, None, "Mesh"),
            i("sel", Bool, B(true), "Selection"),
            i("offset", Vec3, Normal, "Offset"),
            i("scale", Float, F(1.0), "Offset Scale"),
            i("each", Bool, B(true), "Individual"),
        ],
        outs: &[("mesh", Geo), ("top", Bool), ("side", Bool)],
        help: "pull faces out along their normal; each=0 moves them as one piece",
    },
    Spec {
        kind: "scale_faces",
        blender: "GeometryNodeScaleElements",
        ins: &[
            i("geo", Geo, None, "Geometry"),
            i("sel", Bool, B(true), "Selection"),
            i("scale", Float, F(1.0), "Scale"),
            i("center", Vec3, Pos, "Center"),
        ],
        outs: &[("geo", Geo)],
        help: "scale faces about their middle; touching ones as one",
    },
    Spec {
        kind: "subdivide",
        blender: "GeometryNodeSubdivideMesh",
        ins: &[
            i("mesh", Geo, None, "Mesh"),
            i("level", Int, F(1.0), "Level"),
        ],
        outs: &[("mesh", Geo)],
        help: "every face into quads, same shape",
    },
    Spec {
        kind: "delete",
        blender: "GeometryNodeDeleteGeometry",
        ins: &[
            i("geo", Geo, None, "Geometry"),
            i("sel", Bool, B(true), "Selection"),
            i("domain", Enum(crate::more::DOMAIN), E("points"), "domain"),
        ],
        outs: &[("geo", Geo)],
        help: "without the points, faces or instances sel picks",
    },
    Spec {
        kind: "split",
        blender: "GeometryNodeSeparateGeometry",
        ins: &[
            i("geo", Geo, None, "Geometry"),
            i("sel", Bool, B(true), "Selection"),
            i("domain", Enum(crate::more::DOMAIN), E("points"), "domain"),
        ],
        outs: &[("yes", Geo), ("no", Geo)],
        help: "what sel picks, and the rest",
    },
    Spec {
        kind: "weld",
        blender: "GeometryNodeMergeByDistance",
        ins: &[
            i("geo", Geo, None, "Geometry"),
            i("sel", Bool, B(true), "Selection"),
            i("dist", Float, F(0.001), "Distance"),
        ],
        outs: &[("geo", Geo)],
        help: "join points nearer than dist",
    },
    Spec {
        kind: "shade",
        blender: "GeometryNodeSetShadeSmooth",
        ins: &[
            i("mesh", Geo, None, "Mesh"),
            i("sel", Bool, B(true), "Selection"),
            i("smooth", Bool, B(true), "Shade Smooth"),
            i("angle", Float, F(180.0), ""),
        ],
        outs: &[("mesh", Geo)],
        help: "smooth or flat faces; angle=40 keeps folds over 40 degrees sharp",
    },
    Spec {
        kind: "flip",
        blender: "GeometryNodeFlipFaces",
        ins: &[
            i("mesh", Geo, None, "Mesh"),
            i("sel", Bool, B(true), "Selection"),
        ],
        outs: &[("mesh", Geo)],
        help: "turn faces over",
    },
    Spec {
        kind: "bounds",
        blender: "GeometryNodeBoundBox",
        ins: &[i("geo", Geo, None, "Geometry")],
        outs: &[("mesh", Geo), ("min", Vec3), ("max", Vec3)],
        help: "box around geo and its corners",
    },
    Spec {
        kind: "move_inst",
        blender: "GeometryNodeTranslateInstances",
        ins: &[
            i("inst", Geo, None, "Instances"),
            i("sel", Bool, B(true), "Selection"),
            i("by", Vec3, V([0.0, 0.0, 0.0]), "Translation"),
            i("own", Bool, B(true), "Local Space"),
        ],
        outs: &[("instances", Geo)],
        help: "move instances (own=1: along their own axes)",
    },
    Spec {
        kind: "turn_inst",
        blender: "GeometryNodeRotateInstances",
        ins: &[
            i("inst", Geo, None, "Instances"),
            i("sel", Bool, B(true), "Selection"),
            i("by", Rot, V([0.0, 0.0, 0.0]), "Rotation"),
            i("pivot", Vec3, V([0.0, 0.0, 0.0]), "Pivot Point"),
            i("own", Bool, B(true), "Local Space"),
        ],
        outs: &[("instances", Geo)],
        help: "turn instances",
    },
    Spec {
        kind: "scale_inst",
        blender: "GeometryNodeScaleInstances",
        ins: &[
            i("inst", Geo, None, "Instances"),
            i("sel", Bool, B(true), "Selection"),
            i("by", Vec3, V([1.0, 1.0, 1.0]), "Scale"),
            i("pivot", Vec3, V([0.0, 0.0, 0.0]), "Center"),
            i("own", Bool, B(true), "Local Space"),
        ],
        outs: &[("instances", Geo)],
        help: "scale instances",
    },
    Spec {
        kind: "points",
        blender: "GeometryNodePoints",
        ins: &[
            i("count", Int, F(1.0), "Count"),
            i("pos", Vec3, V([0.0, 0.0, 0.0]), "Position"),
            i("radius", Float, F(0.1), "Radius"),
        ],
        outs: &[("points", Geo)],
        help: "count points; pos may use index",
    },
    Spec {
        kind: "ico",
        blender: "GeometryNodeMeshIcoSphere",
        ins: &[
            i("r", Float, F(1.0), "Radius"),
            i("sub", Int, F(1.0), "Subdivisions"),
        ],
        outs: &[("mesh", Geo)],
        help: "ball of even triangles",
    },
    Spec {
        kind: "spiral",
        blender: "GeometryNodeCurveSpiral",
        ins: &[
            i("res", Int, F(32.0), "Resolution"),
            i("turns", Float, F(2.0), "Rotations"),
            i("r1", Float, F(1.0), "Start Radius"),
            i("r2", Float, F(2.0), "End Radius"),
            i("height", Float, F(2.0), "Height"),
            i("reverse", Bool, B(false), "Reverse"),
        ],
        outs: &[("curve", Geo)],
        help: "spiral or spring curve; res points a turn",
    },
    Spec {
        kind: "star",
        blender: "GeometryNodeCurveStar",
        ins: &[
            i("points", Int, F(8.0), "Points"),
            i("r1", Float, F(1.0), "Inner Radius"),
            i("r2", Float, F(2.0), "Outer Radius"),
            i("twist", Rot, F(0.0), "Twist"),
        ],
        outs: &[("curve", Geo)],
        help: "closed star curve",
    },
    Spec {
        kind: "rect",
        blender: "GeometryNodeCurvePrimitiveQuadrilateral",
        ins: &[
            i("x", Float, F(2.0), "Width"),
            i("y", Float, F(2.0), "Height"),
        ],
        outs: &[("curve", Geo)],
        help: "closed rectangle curve",
    },
    Spec {
        kind: "arc",
        blender: "GeometryNodeCurveArc",
        ins: &[
            i("res", Int, F(16.0), "Resolution"),
            i("r", Float, F(1.0), "Radius"),
            i("start", Rot, F(0.0), "Start Angle"),
            i("sweep", Rot, F(5.497787143782138), "Sweep Angle"),
        ],
        outs: &[("curve", Geo)],
        help: "part of a circle",
    },
    Spec {
        kind: "bezier",
        blender: "GeometryNodeCurvePrimitiveBezierSegment",
        ins: &[
            i("res", Int, F(16.0), "Resolution"),
            i("start", Vec3, V([-1.0, 0.0, 0.0]), "Start"),
            i("h1", Vec3, V([-0.5, 0.5, 0.0]), "Start Handle"),
            i("h2", Vec3, V([0.0, 0.0, 0.0]), "End Handle"),
            i("end", Vec3, V([1.0, 0.0, 0.0]), "End"),
        ],
        outs: &[("curve", Geo)],
        help: "curve from start to end, pulled by h1 and h2",
    },
    Spec {
        kind: "trim",
        blender: "GeometryNodeTrimCurve",
        ins: &[
            i("curve", Geo, None, "Curve"),
            i("start", Float, F(0.0), "Start"),
            i("end", Float, F(1.0), "End"),
        ],
        outs: &[("curve", Geo)],
        help: "the part between two shares of the length",
    },
    Spec {
        kind: "to_points",
        blender: "GeometryNodeCurveToPoints",
        ins: &[
            i("curve", Geo, None, "Curve"),
            i("count", Int, F(10.0), "Count"),
        ],
        outs: &[
            ("points", Geo),
            ("tangent", Vec3),
            ("normal", Vec3),
            ("rot", Rot),
        ],
        help: "points along a curve; rot turns z along it",
    },
    Spec {
        kind: "fill",
        blender: "GeometryNodeFillCurve",
        ins: &[i("curve", Geo, None, "Curve")],
        outs: &[("mesh", Geo)],
        help: "flat face inside each closed curve",
    },
    Spec {
        kind: "delaunay",
        blender: "GeometryNodeDelaunayTriangulation",
        ins: &[
            i("geo", Geo, None, "Geometry"),
            i("mode", Enum(DELAUNAY), E("full"), "Mode"),
            i("rule", Enum(RULE), E("evenodd"), "Fill Rule"),
        ],
        outs: &[("mesh", Geo), ("crossing", Bool)],
        help: "even flat triangles between points, along edges, faces and curves; crossing = where two edges met",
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
                (Ty::Rot, Def::F(v)) => format!("{}={:.0}", i.key, v.to_degrees()),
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
                (_, Def::Normal) => format!("{}=normal", i.key),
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
        ("delaunay", "mode") => &[("full", "Full"), ("inside", "Inside"), ("holes", "Inside With Holes")],
        ("delaunay", "rule") => &[("evenodd", "Even-Odd"), ("nonzero", "Non-Zero")],
        (_, "space") => &[("original", "ORIGINAL"), ("relative", "RELATIVE")],
        ("random", "type") => &[
            ("float", "FLOAT"),
            ("vector", "FLOAT_VECTOR"),
            ("int", "INT"),
            ("bool", "BOOLEAN"),
        ],
        ("line", "mode") => &[("offset", "OFFSET"), ("end", "END_POINTS")],
        ("mesh_to_points", "mode") => &[("verts", "VERTICES"), ("faces", "FACES")],
        ("map", "mode") => &[
            ("linear", "LINEAR"),
            ("stepped", "STEPPED"),
            ("smooth", "SMOOTHSTEP"),
            ("smoother", "SMOOTHERSTEP"),
        ],
        ("map", "clamp") => &[("1", "true"), ("0", "false")],
        ("compare", "op") => &[
            ("lt", "LESS_THAN"),
            ("le", "LESS_EQUAL"),
            ("gt", "GREATER_THAN"),
            ("ge", "GREATER_EQUAL"),
            ("eq", "EQUAL"),
            ("ne", "NOT_EQUAL"),
        ],
        ("bool", "op") => &[
            ("and", "AND"),
            ("or", "OR"),
            ("not", "NOT"),
            ("nand", "NAND"),
            ("nor", "NOR"),
            ("xnor", "XNOR"),
            ("xor", "XOR"),
        ],
        ("near", "to") => &[("faces", "FACES"), ("points", "POINTS")],
        ("voronoi", "feature") => &[
            ("f1", "F1"),
            ("f2", "F2"),
            ("smooth", "SMOOTH_F1"),
            ("edge", "DISTANCE_TO_EDGE"),
        ],
        ("voronoi", "metric") => &[
            ("euclid", "EUCLIDEAN"),
            ("manhattan", "MANHATTAN"),
            ("chebychev", "CHEBYCHEV"),
            ("minkowski", "MINKOWSKI"),
        ],
        ("align", "axis") => &[("x", "X"), ("y", "Y"), ("z", "Z")],
        ("align", "pivot") => &[("auto", "AUTO"), ("x", "X"), ("y", "Y"), ("z", "Z")],
        (_, "domain") => &[
            ("points", "POINT"),
            ("faces", "FACE"),
            ("instances", "INSTANCE"),
        ],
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
        | ("set_pos", _)
        | ("store", _)
        | ("scale_faces", _)
        | ("delete", _)
        | ("weld", _) => "Geometry",
        ("map", _) | ("mix", _) | ("clamp", _) | ("compare", _) => "Result",
        ("switch", _) => "Output",
        ("bool", _) => "Boolean",
        ("attr", _) => "Attribute",
        ("split", "yes") => "Selection",
        ("split", _) => "Inverted",
        ("bounds", "mesh") => "Bounding Box",
        ("bounds", "min") => "Min",
        ("bounds", "max") => "Max",
        ("raycast", "hit") => "Is Hit",
        ("raycast", "pos") => "Hit Position",
        ("raycast", "normal") => "Hit Normal",
        ("raycast", "dist") => "Hit Distance",
        ("raycast", "value") => "Attribute",
        ("sample_surface", "valid") => "Is Valid",
        (_, "crossing") => "Intersection Points",
        (_, "top") => "Top",
        (_, "side") => "Side",
        (_, "fac") => "Factor",
        (_, "color") => "Color",
        (_, "dist") => "Distance",
        (_, "tangent") => "Tangent",
        (_, "rot") => "Rotation",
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
                    Ty::Name => "name",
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

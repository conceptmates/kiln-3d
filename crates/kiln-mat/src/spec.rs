//! The functions, inputs and channels of a material graph. Formulas and defaults are those of Blender's node of the
//! same name (`kiln-bridge` builds exactly that node).

/// Argument type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ty {
    /// Number.
    F,
    /// Vector or colour.
    V,
    /// Either; the result is a vector when any such argument is.
    A,
    /// One of these words.
    E(&'static [&'static str]),
    /// A constant whole number in this range.
    I(i32, i32),
    /// A constant number.
    C,
    /// A file name.
    S,
}

/// Default of an argument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum D {
    Req,
    N(f32),
    V3([f32; 3]),
    /// An input, by name.
    In(&'static str),
    W(&'static str),
}

/// A result: name, is a vector, component of the bytecode register (0 = xyz, 1 = x, 4 = w).
pub type Out = (&'static str, bool, u8);

/// One function.
pub struct Fun {
    pub name: &'static str,
    pub args: &'static [(&'static str, Ty, D)],
    /// Main result first. An `A` function's main result follows its arguments.
    pub outs: &'static [Out],
}

use Ty::*;
use D::{In, Req, N, V3, W};

const F1: &[Out] = &[("", false, 1)];
const V1: &[Out] = &[("", true, 0)];
const X: &[(&str, Ty, D)] = &[("x", F, Req)];
const XA: &[(&str, Ty, D)] = &[("x", A, Req)];
const AB: &[(&str, Ty, D)] = &[("a", A, Req), ("b", A, Req)];
const FF: &[(&str, Ty, D)] = &[("a", F, Req), ("b", F, Req)];
const VV: &[(&str, Ty, D)] = &[("a", V, Req), ("b", V, Req)];
const VF: &[(&str, Ty, D)] = &[("c", V, Req)];
const GREY8: D = V3([0.8; 3]);
const GREY2: D = V3([0.2; 3]);

pub const BLENDS: &[&str] = &[
    "mix", "add", "multiply", "subtract", "screen", "divide", "difference", "darken", "lighten", "overlay", "dodge",
    "burn", "soft", "linear", "exclusion", "hue", "saturation", "value", "color",
];
pub const NOISES: &[&str] = &["fbm", "multi", "hybrid", "ridged", "hetero"];
pub const VFEAT: &[&str] = &["f1", "f2", "smooth", "edge", "radius"];
pub const VMETRIC: &[&str] = &["euclid", "manhattan", "chebychev", "minkowski"];
pub const GRADS: &[&str] = &["linear", "quadratic", "easing", "diagonal", "radial", "quadratic_sphere", "spherical"];
pub const MAPS: &[&str] = &["linear", "stepped", "smooth", "smoother"];
pub const INTERPS: &[&str] = &["linear", "constant", "ease", "cardinal", "bspline"];

/// Every function.
pub const FUNS: &[Fun] = &[
    // operators print as + - * /; the names work too
    Fun { name: "add", args: AB, outs: F1 },
    Fun { name: "sub", args: AB, outs: F1 },
    Fun { name: "mul", args: AB, outs: F1 },
    Fun { name: "div", args: AB, outs: F1 },
    Fun { name: "pow", args: FF, outs: F1 },
    Fun { name: "log", args: &[("x", F, Req), ("base", F, N(std::f32::consts::E))], outs: F1 },
    Fun { name: "sqrt", args: X, outs: F1 },
    Fun { name: "invsqrt", args: X, outs: F1 },
    Fun { name: "exp", args: X, outs: F1 },
    Fun { name: "abs", args: XA, outs: F1 },
    Fun { name: "min", args: AB, outs: F1 },
    Fun { name: "max", args: AB, outs: F1 },
    Fun { name: "lt", args: FF, outs: F1 },
    Fun { name: "gt", args: FF, outs: F1 },
    Fun { name: "sign", args: XA, outs: F1 },
    Fun { name: "compare", args: &[("a", F, Req), ("b", F, Req), ("eps", F, N(0.5))], outs: F1 },
    Fun { name: "smin", args: &[("a", F, Req), ("b", F, Req), ("d", F, N(0.1))], outs: F1 },
    Fun { name: "smax", args: &[("a", F, Req), ("b", F, Req), ("d", F, N(0.1))], outs: F1 },
    Fun { name: "round", args: X, outs: F1 },
    Fun { name: "floor", args: XA, outs: F1 },
    Fun { name: "ceil", args: XA, outs: F1 },
    Fun { name: "trunc", args: X, outs: F1 },
    Fun { name: "fract", args: XA, outs: F1 },
    // mod floors (GLSL), fmod truncates (C); a vector `mod` is `wrap(x, b, 0)`
    Fun { name: "mod", args: FF, outs: F1 },
    Fun { name: "fmod", args: AB, outs: F1 },
    Fun { name: "wrap", args: &[("x", A, Req), ("max", A, N(1.0)), ("min", A, N(0.0))], outs: F1 },
    Fun { name: "snap", args: &[("x", A, Req), ("step", A, Req)], outs: F1 },
    Fun { name: "pingpong", args: &[("x", F, Req), ("scale", F, N(0.5))], outs: F1 },
    Fun { name: "sin", args: XA, outs: F1 },
    Fun { name: "cos", args: XA, outs: F1 },
    Fun { name: "tan", args: XA, outs: F1 },
    Fun { name: "asin", args: X, outs: F1 },
    Fun { name: "acos", args: X, outs: F1 },
    Fun { name: "atan", args: X, outs: F1 },
    Fun { name: "atan2", args: FF, outs: F1 },
    Fun { name: "sinh", args: X, outs: F1 },
    Fun { name: "cosh", args: X, outs: F1 },
    Fun { name: "tanh", args: X, outs: F1 },
    Fun { name: "clamp", args: &[("x", F, Req), ("min", F, N(0.0)), ("max", F, N(1.0))], outs: F1 },
    Fun {
        name: "map",
        args: &[
            ("x", A, Req), ("a", A, N(0.0)), ("b", A, N(1.0)), ("c", A, N(0.0)), ("d", A, N(1.0)),
            ("type", E(MAPS), W("linear")), ("steps", F, N(4.0)), ("clamp", I(0, 1), N(1.0)),
        ],
        outs: F1,
    },
    // vectors
    Fun { name: "vec", args: &[("x", F, Req), ("y", F, Req), ("z", F, Req)], outs: V1 },
    Fun { name: "dot", args: VV, outs: F1 },
    Fun { name: "cross", args: VV, outs: V1 },
    Fun { name: "length", args: &[("v", V, Req)], outs: F1 },
    Fun { name: "distance", args: VV, outs: F1 },
    Fun { name: "normalize", args: &[("v", V, Req)], outs: V1 },
    Fun { name: "reflect", args: VV, outs: V1 },
    Fun { name: "refract", args: &[("a", V, Req), ("b", V, Req), ("ior", F, N(1.0))], outs: V1 },
    Fun { name: "faceforward", args: &[("a", V, Req), ("b", V, Req), ("c", V, Req)], outs: V1 },
    Fun { name: "project", args: VV, outs: V1 },
    Fun {
        name: "mapping",
        args: &[("p", V, Req), ("loc", V, V3([0.0; 3])), ("rot", V, V3([0.0; 3])), ("scale", V, V3([1.0; 3]))],
        outs: V1,
    },
    Fun { name: "rotate", args: &[("p", V, Req), ("axis", V, V3([0.0, 0.0, 1.0])), ("angle", F, N(0.0))], outs: V1 },
    // colour
    Fun {
        name: "mix",
        args: &[("a", A, Req), ("b", A, Req), ("t", F, N(0.5)), ("mode", E(BLENDS), W("mix"))],
        outs: F1,
    },
    Fun {
        name: "hsv",
        args: &[("c", V, Req), ("hue", F, N(0.5)), ("sat", F, N(1.0)), ("val", F, N(1.0)), ("fac", F, N(1.0))],
        outs: V1,
    },
    Fun { name: "gamma", args: &[("c", V, Req), ("gamma", F, N(1.0))], outs: V1 },
    Fun { name: "bricon", args: &[("c", V, Req), ("bright", F, N(0.0)), ("contrast", F, N(0.0))], outs: V1 },
    Fun { name: "invert", args: &[("c", V, Req), ("fac", F, N(1.0))], outs: V1 },
    Fun { name: "to_hsv", args: VF, outs: V1 },
    Fun { name: "from_hsv", args: VF, outs: V1 },
    Fun { name: "bw", args: VF, outs: F1 },
    // `ramp(t, stop, stop, ..., interp=)` and `curve(x, 0:0, 0.5:0.8, 1:1)`: stops are `pos:value` or values
    Fun { name: "ramp", args: &[("t", F, Req), ("interp", E(INTERPS), W("linear"))], outs: V1 },
    Fun { name: "curve", args: &[("x", F, Req)], outs: F1 },
    // shading
    Fun { name: "normalmap", args: &[("c", V, Req), ("strength", F, N(1.0))], outs: V1 },
    Fun { name: "fresnel", args: &[("ior", F, N(1.5))], outs: F1 },
    Fun { name: "facing", args: &[("blend", F, N(0.5))], outs: F1 },
    // textures
    Fun {
        name: "noise",
        args: &[
            ("p", V, In("gen")), ("scale", F, N(5.0)), ("detail", F, N(2.0)), ("rough", F, N(0.5)), ("lac", F, N(2.0)),
            ("distort", F, N(0.0)), ("w", F, N(0.0)), ("offset", F, N(0.0)), ("gain", F, N(1.0)),
            ("type", E(NOISES), W("fbm")), ("norm", I(0, 1), N(1.0)), ("dim", I(1, 4), N(3.0)),
        ],
        outs: &[("fac", false, 4), ("color", true, 0)],
    },
    Fun {
        name: "voronoi",
        args: &[
            ("p", V, In("gen")), ("scale", F, N(5.0)), ("detail", F, N(0.0)), ("rough", F, N(0.5)), ("lac", F, N(2.0)),
            ("smooth", F, N(1.0)), ("exp", F, N(0.5)), ("rand", F, N(1.0)), ("w", F, N(0.0)),
            ("feature", E(VFEAT), W("f1")), ("metric", E(VMETRIC), W("euclid")), ("norm", I(0, 1), N(0.0)),
            ("dim", I(1, 4), N(3.0)),
        ],
        outs: &[("dist", false, 4), ("color", true, 0), ("pos", true, 0)],
    },
    Fun {
        name: "wave",
        args: &[
            ("p", V, In("gen")), ("scale", F, N(5.0)), ("distort", F, N(0.0)), ("detail", F, N(2.0)),
            ("dscale", F, N(1.0)), ("drough", F, N(0.5)), ("phase", F, N(0.0)), ("type", E(&["bands", "rings"]), W("bands")),
            ("dir", E(&["x", "y", "z", "diagonal", "spherical"]), W("x")), ("profile", E(&["sin", "saw", "tri"]), W("sin")),
        ],
        outs: F1,
    },
    Fun {
        name: "magic",
        args: &[("p", V, In("gen")), ("scale", F, N(5.0)), ("distort", F, N(1.0)), ("depth", I(0, 10), N(2.0))],
        outs: &[("color", true, 0), ("fac", false, 4)],
    },
    Fun { name: "gradient", args: &[("p", V, In("gen")), ("type", E(GRADS), W("linear"))], outs: F1 },
    Fun {
        name: "checker",
        args: &[("p", V, In("gen")), ("a", V, GREY8), ("b", V, GREY2), ("scale", F, N(5.0))],
        outs: &[("color", true, 0), ("fac", false, 1)],
    },
    Fun {
        name: "brick",
        args: &[
            ("p", V, In("gen")), ("a", V, GREY8), ("b", V, GREY2), ("mortar", V, V3([0.0; 3])), ("scale", F, N(5.0)),
            ("size", F, N(0.02)), ("smooth", F, N(0.1)), ("bias", F, N(0.0)), ("width", F, N(0.5)), ("height", F, N(0.25)),
            ("offset", C, N(0.5)), ("freq", I(1, 15), N(2.0)), ("squash", C, N(1.0)), ("sfreq", I(1, 15), N(2.0)),
        ],
        outs: &[("color", true, 0), ("fac", false, 4)],
    },
    Fun {
        name: "white",
        args: &[("p", V, In("gen")), ("w", F, N(0.0)), ("dim", I(1, 4), N(3.0))],
        outs: &[("value", false, 4), ("color", true, 0)],
    },
    Fun {
        name: "image",
        args: &[
            ("file", S, Req), ("p", V, In("uv")), ("wrap", E(&["repeat", "clamp"]), W("repeat")),
            ("filter", E(&["linear", "nearest"]), W("linear")), ("space", E(&["srgb", "data"]), W("srgb")),
        ],
        outs: &[("color", true, 0), ("alpha", false, 4)],
    },
];

/// Inputs: name, is a vector, input number of the interpreter (`time` and `frame` are patched constants), meaning.
pub const INPUTS: &[(&str, bool, u8, &str)] = &[
    ("uv", true, 0, "UV"),
    ("gen", true, 1, "generated, 0..1 over the object's bounds"),
    ("obj", true, 2, "object space, in metres whatever the scale of the object"),
    ("pos", true, 3, "world space, metres"),
    ("nrm", true, 4, "shading normal, world"),
    ("face_nrm", true, 5, "true (face) normal"),
    ("obj_nrm", true, 16, "shading normal, object space"),
    ("tangent", true, 6, "UV tangent"),
    ("view", true, 7, "direction to the viewer"),
    ("rand", false, 8, "random per object, 0..1"),
    ("obj_loc", true, 9, "object origin, world"),
    ("backface", false, 10, "1 on back faces"),
    ("time", false, 100, "seconds"),
    ("frame", false, 101, "frame number"),
    ("tex_uv", true, 102, "the UV of the pictures on the line: uv with its tex_repeat"),
];

/// Channels: name, is a vector, output number, aliases.
pub const CHANNELS: &[(&str, bool, u8, &[&str])] = &[
    ("base", true, 0, &["color", "colour", "albedo", "base_color"]),
    ("metal", false, 1, &["metallic", "metalness"]),
    ("rough", false, 2, &["roughness"]),
    ("normal", true, 3, &[]),
    ("bump", false, 4, &["height"]),
    ("emit", true, 5, &["emission", "emissive"]),
    ("emit_strength", false, 6, &["emission_strength"]),
    ("alpha", false, 7, &["opacity"]),
    ("clearcoat", false, 8, &["coat"]),
    ("clearcoat_rough", false, 9, &["coat_rough"]),
    ("transmission", false, 10, &["transmissive"]),
    ("ior", false, 11, &[]),
    ("specular", false, 12, &["spec"]),
    ("specular_color", true, 13, &["spec_tint"]),
    ("aniso", false, 14, &["anisotropy", "anisotropic"]),
    ("aniso_rot", false, 15, &[]),
    // where `height_tex=` gives real relief: how high, 0..1; nothing that shades reads it
    ("relief", false, 16, &[]),
];

/// Channels whose own value (the `mat` key, its texture included) a graph can read, and their input number.
pub const READ: &[(&str, u8)] = &[("base", 11), ("metal", 12), ("rough", 13), ("alpha", 14), ("emit", 15)];

/// A function by name.
pub fn fun(name: &str) -> Option<&'static Fun> {
    FUNS.iter().find(|f| f.name == name)
}

/// One line per function: name, arguments with defaults, extra outputs.
pub fn help() -> String {
    let mut s = String::from(
        "mat <name> { value = expr; channel = expr } key=value ...: a graph per surface point; also over several lines\n\
         \x20 numbers, #rrggbb, (x,y,z), + - * / % ^ < >, .x .y .z; shader <name>(param=default, ...) { ... } defines a \
         reusable one, mat X <name>(param=value) uses it\n",
    );
    s += &format!("inputs: {}\n", INPUTS.iter().map(|i| i.0).collect::<Vec<_>>().join(" "));
    s += &format!("channels: {}\n", CHANNELS.iter().map(|i| i.0).collect::<Vec<_>>().join(" "));
    s += "ready-made (mat X <name>(value=..)):\n";
    for l in include_str!("library.kiln").lines() {
        if let Some(d) = l.strip_prefix("shader ") {
            s += &format!("  {}\n", d.trim_end_matches(['{', ' ']));
        }
    }
    for f in FUNS {
        let a: Vec<String> = f
            .args
            .iter()
            .map(|(n, t, d)| {
                let d = match d {
                    Req => return n.to_string(),
                    N(v) if *t == I(0, 1) || v.fract() == 0.0 => format!("{}", *v as i64),
                    N(v) => format!("{v}"),
                    V3(v) => format!("({},{},{})", v[0], v[1], v[2]),
                    In(w) | W(w) => w.to_string(),
                };
                match t {
                    E(o) => format!("{n}={}", o.join("|")),
                    _ => format!("{n}={d}"),
                }
            })
            .collect();
        s += &format!("{}({})", f.name, a.join(" "));
        if f.outs.len() > 1 {
            s += &format!(" -> {}", f.outs.iter().map(|o| format!(".{}", o.0)).collect::<Vec<_>>().join(" "));
        }
        s.push('\n');
    }
    s
}

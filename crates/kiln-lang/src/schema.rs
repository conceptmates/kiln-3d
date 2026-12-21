//! Statement schemas: canonical key order, value types and aliases. The printer, the parser and
//! the GBNF generator all read these tables, so the three stay in step.
use std::sync::LazyLock;

/// Value types.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum T {
    Num,
    Int,
    Bool,
    V2,
    V3,
    /// 3 or 4 floats (alpha optional).
    Col,
    /// Angle: degrees in text, radians in the IR.
    Ang,
    Ang3,
    /// Reference to a named entity.
    Name,
    Names,
    /// Free word (ident or quoted), not resolved.
    Text,
    Str,
    Enum(&'static [&'static str]),
    IRange,
    NRange,
    Res,
    Json,
    Nums,
    Pairs,
    /// UV transform: offset x, offset y, rotation (deg), scale x, scale y.
    Xf5,
}

pub(crate) struct Schema {
    pub kw: &'static str,
    pub keys: Vec<(String, T)>,
    pub aliases: &'static [(&'static str, &'static str)],
}

impl Schema {
    pub fn ty(&self, key: &str) -> Option<T> {
        self.keys.iter().find(|(k, _)| k == key).map(|(_, t)| *t)
    }
    pub fn canon<'a>(&self, key: &'a str) -> &'a str {
        self.aliases
            .iter()
            .find(|(a, _)| *a == key)
            .map(|(_, k)| *k)
            .unwrap_or(key)
    }
}

pub(crate) const MODES: &[&str] = &["fast", "pt", "blender"];
pub(crate) const ENGINES: &[&str] = &["eevee", "cycles", "workbench"];
pub(crate) const ALPHAS: &[&str] = &["opaque", "mask", "blend"];
pub(crate) const SHAPES: &[&str] = &["square", "rectangle", "disk", "ellipse"];
pub(crate) const FITS: &[&str] = &["auto", "horizontal", "vertical"];
pub(crate) const IBMS: &[&str] = &["identity", "rest"];
pub(crate) const LIGHTS: &[&str] = &["point", "sun", "spot", "area"];
pub(crate) const RAMPS: &[&str] = &["constant", "linear", "ease", "cardinal", "bspline"];
pub(crate) const INTERPS: &[&str] = &["step", "linear", "cubic"];
pub(crate) const PROPS: &[&str] = &[
    "pos", "rot", "quat", "scale", "morph", "focus", "fstop", "lens", "power", "color", "vis",
];

/// Prim name -> parameter keys (canonical order).
pub(crate) const PRIM_KEYS: &[(&str, &[(&str, T)])] = &[
    ("cube", &[("size", T::Num)]),
    ("plane", &[("size", T::Num)]),
    (
        "sphere",
        &[("r", T::Num), ("seg", T::Int), ("rings", T::Int)],
    ),
    ("ico", &[("r", T::Num), ("subdiv", T::Int)]),
    (
        "cylinder",
        &[("r", T::Num), ("depth", T::Num), ("verts", T::Int)],
    ),
    (
        "cone",
        &[
            ("r1", T::Num),
            ("r2", T::Num),
            ("depth", T::Num),
            ("verts", T::Int),
        ],
    ),
    (
        "torus",
        &[
            ("r", T::Num),
            ("minor", T::Num),
            ("seg", T::Int),
            ("rings", T::Int),
        ],
    ),
    (
        "star",
        &[("r", T::Num), ("inner", T::Num), ("points", T::Int)],
    ),
    ("poly", &[("r", T::Num), ("sides", T::Int)]),
    ("rrect", &[("w", T::Num), ("h", T::Num), ("round", T::Num)]),
];

/// `tex` shapes and the keys each takes (see [`kiln_ir::Shape2`]).
pub(crate) const SHAPE_KEYS: &[(&str, &[&str])] = &[
    ("rect", &["w", "h", "round"]),
    ("disc", &["r"]),
    ("ring", &["r", "inner"]),
    ("star", &["r", "inner", "points"]),
    ("poly", &["r", "sides"]),
];

const XF_KEYS: &[(&str, T)] = &[
    ("parent", T::Name),
    ("pos", T::V3),
    ("rot", T::Ang3),
    ("scale", T::V3),
    ("hide", T::Bool),
    ("tags", T::Names),
];
/// `obj` aliases: the transform ones plus the names agents guess for ray visibility.
const OBJ_ALIASES: &[(&str, &str)] = &[
    ("location", "pos"),
    ("loc", "pos"),
    ("position", "pos"),
    ("translation", "pos"),
    ("rotation", "rot"),
    ("rotation_euler", "rot"),
    ("hidden", "hide"),
    ("tag", "tags"),
    ("cast_shadow", "shadow"),
    ("cast_shadows", "shadow"),
    ("shadows", "shadow"),
    ("casts", "shadow"),
    ("visible_shadow", "shadow"),
    ("visible_camera", "camera"),
    ("camera_visible", "camera"),
];

fn ks(list: &[(&str, T)]) -> Vec<(String, T)> {
    list.iter().map(|(k, t)| (k.to_string(), *t)).collect()
}

pub(crate) static SCHEMAS: LazyLock<Vec<Schema>> = LazyLock::new(|| {
    let mut mat = ks(&[
        ("base", T::Col),
        ("metal", T::Num),
        ("rough", T::Num),
        ("ior", T::Num),
        ("transmission", T::Num),
        ("clearcoat", T::Num),
        ("clearcoat_rough", T::Num),
        ("clearcoat_normal_scale", T::Num),
        ("specular", T::Num),
        ("specular_color", T::V3),
        ("aniso", T::Num),
        ("aniso_rot", T::Ang),
        ("emit", T::V3),
        ("emit_strength", T::Num),
        ("alpha", T::Enum(ALPHAS)),
        ("cutoff", T::Num),
        ("cull", T::Bool),
        ("unlit", T::Bool),
        ("normal_scale", T::Num),
        ("ao", T::Num),
        ("vcol", T::Bool),
        ("toon", T::Name),
        ("rim", T::Num),
    ]);
    for s in kiln_ir::TexSlot::ALL {
        mat.push((format!("{}_tex", s.key()), T::Str));
        mat.push((format!("{}_tex_uv", s.key()), T::Int));
        mat.push((format!("{}_tex_xf", s.key()), T::Xf5));
        mat.push((
            format!("{}_tex_wrap", s.key()),
            T::Enum(&kiln_ir::Wrap::NAMES),
        ));
        mat.push((
            format!("{}_tex_filter", s.key()),
            T::Enum(&kiln_ir::Filter::NAMES),
        ));
    }
    mat.push(("x".into(), T::Json));
    let with_xf = |head: &[(&str, T)]| {
        let mut v = ks(head);
        v.extend(ks(XF_KEYS));
        v.push(("src".into(), T::Str));
        v.push(("x".into(), T::Json));
        v
    };
    let mut obj = ks(&[
        ("mesh", T::Name),
        ("skin", T::Name),
        ("morph", T::Nums),
        ("armature", T::Name),
    ]);
    // `bone=` right after `parent=`: the object rides that bone of the parent armature
    obj.extend(ks(&XF_KEYS[..1]));
    obj.push(("bone".into(), T::Text));
    obj.extend(ks(&XF_KEYS[1..]));
    obj.extend(ks(&[
        ("outline", T::Num),
        ("ink", T::Name),
        ("outline_offset", T::Num),
        ("outline_flip", T::Bool),
        ("outline_rim", T::Bool),
        ("outline_mat_offset", T::Int),
        ("outline_baked", T::Bool),
        ("shadow", T::Bool),
        ("camera", T::Bool),
        ("src", T::Str),
        ("pose_pos", T::V3),
        ("pose_rot", T::Ang3),
        ("pose_scale", T::V3),
        ("mat", T::Names),
        ("x", T::Json),
    ]));
    let mut mesh_keys: Vec<(String, T)> = vec![];
    for (_, keys) in PRIM_KEYS {
        for (k, t) in keys.iter() {
            if !mesh_keys.iter().any(|(m, _)| m == k) {
                mesh_keys.push((k.to_string(), *t));
            }
        }
    }
    mesh_keys.extend(ks(&[
        ("mat", T::Names),
        ("targets", T::Names),
        ("x", T::Json),
    ]));
    vec![
        Schema {
            kw: "scene",
            keys: ks(&[("rev", T::Int), ("x", T::Json)]),
            aliases: &[],
        },
        Schema {
            kw: "timeline",
            keys: ks(&[("fps", T::Num), ("frames", T::IRange)]),
            aliases: &[("frame_range", "frames"), ("range", "frames")],
        },
        Schema {
            kw: "render",
            keys: ks(&[
                ("mode", T::Enum(MODES)),
                ("engine", T::Enum(ENGINES)),
                ("res", T::Res),
                ("pct", T::Int),
                ("spp", T::Int),
                ("bounces", T::Nums),
                ("transparent", T::Bool),
                ("view", T::Text),
                ("look", T::Text),
                ("exposure", T::Num),
                ("gamma", T::Num),
                ("x", T::Json),
            ]),
            aliases: &[
                ("resolution", "res"),
                ("samples", "spp"),
                ("view_transform", "view"),
                ("film_transparent", "transparent"),
            ],
        },
        Schema {
            kw: "bloom",
            keys: ks(&[
                ("threshold", T::Num),
                ("smooth", T::Num),
                ("strength", T::Num),
                ("size", T::Num),
                ("max", T::Num),
                ("sat", T::Num),
                ("tint", T::V3),
            ]),
            aliases: &[
                ("smoothness", "smooth"),
                ("saturation", "sat"),
                ("maximum", "max"),
            ],
        },
        Schema {
            kw: "world",
            keys: ks(&[
                ("color", T::V3),
                ("strength", T::Num),
                ("hdri", T::Str),
                ("rot", T::Ang3),
                ("reflect", T::Num),
                ("x", T::Json),
            ]),
            aliases: &[
                ("colour", "color"),
                ("hdr", "hdri"),
                ("env", "hdri"),
                ("rotation", "rot"),
            ],
        },
        Schema {
            kw: "extra",
            keys: vec![],
            aliases: &[],
        },
        Schema {
            kw: "ramp",
            keys: vec![],
            aliases: &[],
        },
        Schema {
            kw: "mat",
            keys: mat,
            aliases: &[
                ("base_color", "base"),
                ("color", "base"),
                ("colour", "base"),
                ("albedo", "base"),
                ("metallic", "metal"),
                ("metalness", "metal"),
                ("spec", "specular"),
                ("roughness", "rough"),
                ("emission", "emit"),
                ("emissive", "emit"),
                ("emission_strength", "emit_strength"),
                ("alpha_mode", "alpha"),
                ("backface_culling", "cull"),
                ("vertex_color", "vcol"),
                ("vertex_colors", "vcol"),
            ],
        },
        Schema {
            kw: "mesh",
            keys: mesh_keys,
            aliases: &[
                ("material", "mat"),
                ("mats", "mat"),
                ("radius", "r"),
                ("segments", "seg"),
            ],
        },
        Schema {
            kw: "obj",
            keys: obj,
            aliases: OBJ_ALIASES,
        },
        Schema {
            kw: "light",
            keys: with_xf(&[
                ("power", T::Num),
                ("strength", T::Num),
                ("color", T::V3),
                ("radius", T::Num),
                ("angle", T::Ang),
                ("cone", T::Ang),
                ("blend", T::Num),
                ("shape", T::Enum(SHAPES)),
                ("size", T::V2),
                ("spread", T::Ang),
                ("shadow", T::Bool),
                ("range", T::Num),
                ("soft_falloff", T::Bool),
                ("temp", T::Num),
            ]),
            aliases: &[
                ("location", "pos"),
                ("loc", "pos"),
                ("position", "pos"),
                ("rotation", "rot"),
                ("rotation_euler", "rot"),
                ("energy", "power"),
                ("watts", "power"),
                ("colour", "color"),
                ("shadow_soft_size", "radius"),
                ("spot_size", "cone"),
                ("spot_blend", "blend"),
                ("hidden", "hide"),
            ],
        },
        Schema {
            kw: "cam",
            keys: with_xf(&[
                ("ortho", T::Num),
                ("lens", T::Num),
                ("sensor", T::Num),
                ("sensor_height", T::Num),
                ("fit", T::Enum(FITS)),
                ("clip", T::NRange),
                ("fstop", T::Num),
                ("focus", T::Num),
                ("focus_obj", T::Name),
                ("blades", T::Int),
                ("aperture_rot", T::Ang),
                ("aperture_ratio", T::Num),
            ]),
            aliases: &[
                ("location", "pos"),
                ("loc", "pos"),
                ("position", "pos"),
                ("rotation", "rot"),
                ("rotation_euler", "rot"),
                ("focal", "lens"),
                ("focal_length", "lens"),
                ("lens_mm", "lens"),
                ("sensor_width", "sensor"),
                ("f_stop", "fstop"),
                ("aperture", "fstop"),
                ("focus_distance", "focus"),
                ("focus_object", "focus_obj"),
                ("hidden", "hide"),
            ],
        },
        Schema {
            kw: "skin",
            keys: ks(&[
                ("ibm", T::Enum(IBMS)),
                ("root", T::Name),
                ("joints", T::Names),
            ]),
            aliases: &[],
        },
        Schema {
            kw: "clip",
            keys: ks(&[("bind", T::Pairs), ("x", T::Json)]),
            aliases: &[],
        },
        Schema {
            kw: "track",
            keys: vec![],
            aliases: &[],
        },
        Schema {
            kw: "shot",
            keys: ks(&[
                ("frames", T::IRange),
                ("cam", T::Name),
                ("scene", T::Str),
                ("src", T::Int),
                ("x", T::Json),
            ]),
            aliases: &[("camera", "cam"), ("range", "frames")],
        },
        Schema {
            kw: "tex",
            keys: ks(&[
                ("r", T::Num),
                ("inner", T::Num),
                ("points", T::Int),
                ("sides", T::Int),
                ("w", T::Num),
                ("h", T::Num),
                ("round", T::Num),
                ("fill", T::Col),
                ("fill2", T::Col),
                ("bg", T::Col),
                ("size", T::Int),
                ("x", T::Json),
            ]),
            aliases: &[("color", "fill"), ("color2", "fill2"), ("res", "size")],
        },
        Schema {
            kw: "lineart",
            keys: ks(&[
                ("source", T::Text),
                ("color", T::Col),
                ("radius", T::Num),
                ("opacity", T::Num),
                ("crease", T::Ang),
                ("edges", T::Names),
                ("layer", T::Text),
                ("material", T::Text),
                ("x", T::Json),
            ]),
            aliases: &[("thickness", "radius"), ("colour", "color")],
        },
        Schema {
            kw: "geo",
            keys: vec![],
            aliases: &[],
        },
        Schema {
            kw: "comp",
            keys: vec![],
            aliases: &[],
        },
        Schema {
            kw: "bone",
            keys: vec![],
            aliases: &[],
        },
        Schema {
            kw: "pose",
            keys: vec![],
            aliases: &[],
        },
        Schema {
            kw: "ik",
            keys: vec![],
            aliases: &[],
        },
        Schema {
            kw: "con",
            keys: vec![],
            aliases: &[],
        },
    ]
});

/// Keyword aliases accepted by the parser.
pub(crate) const KW_ALIASES: &[(&str, &str)] = &[
    ("object", "obj"),
    ("camera", "cam"),
    ("material", "mat"),
    ("lamp", "light"),
    ("animation", "clip"),
    ("anim", "clip"),
];

pub(crate) fn schema(kw: &str) -> Option<&'static Schema> {
    SCHEMAS.iter().find(|s| s.kw == kw)
}

fn rule(t: T) -> String {
    match t {
        T::Num | T::Ang => "num".into(),
        T::Int => "int".into(),
        T::Bool => "bool".into(),
        T::V2 => "vec2".into(),
        T::V3 | T::Ang3 => "vec3".into(),
        T::Col => "col".into(),
        T::Name | T::Text => "name".into(),
        T::Names => "names".into(),
        T::Str => "str".into(),
        T::Enum(opts) => format!(
            "({})",
            opts.iter()
                .map(|o| format!("\"{o}\""))
                .collect::<Vec<_>>()
                .join(" | ")
        ),
        T::IRange => "irange".into(),
        T::NRange => "nrange".into(),
        T::Res => "res".into(),
        T::Json => "json".into(),
        T::Nums => "nums".into(),
        T::Pairs => "pairs".into(),
        T::Xf5 => "vec5".into(),
    }
}

fn opt_keys(keys: &[(String, T)]) -> String {
    keys.iter()
        .map(|(k, t)| format!(" (\" {k}=\" {})?", rule(*t)))
        .collect()
}

/// The canonical-form GBNF grammar (llama.cpp format), generated from the schemas.
pub fn generate() -> String {
    let mut g = String::from(
        "# scene.kiln grammar, canonical form (what `kiln print` writes). llama.cpp GBNF.\n\
         # Generated by kiln_lang::gbnf_generate(); `cargo test -p kiln-lang` checks it is current.\n\
         root ::= \"kiln 1\\n\" (stmt \"\\n\")*\n",
    );
    let names: Vec<String> = SCHEMAS.iter().map(|s| format!("st-{}", s.kw)).collect();
    g += &format!("stmt ::= {}\n", names.join(" | "));
    for s in SCHEMAS.iter() {
        let body = match s.kw {
            "timeline" | "render" | "bloom" | "world" => format!("\"{}\"{}", s.kw, opt_keys(&s.keys)),
            "extra" => "\"extra \" name \" \" json".into(),
            "ramp" => format!("\"ramp \" name \" \" {} (\" \" num \":\" col)+", rule(T::Enum(RAMPS))),
            "track" => format!(
                "\"track \" name \" \" name \".\" {} \" \" {} (\" \" num \":\" nums (\"/\" nums \"/\" nums)?)+",
                rule(T::Enum(PROPS)),
                rule(T::Enum(INTERPS))
            ),
            "mesh" => {
                let prims: Vec<String> = PRIM_KEYS
                    .iter()
                    .map(|(p, keys)| format!("\" {p}\"{}", opt_keys(&ks(keys))))
                    .collect();
                let tail: Vec<(String, T)> = s.keys.iter().filter(|(k, _)| k == "mat" || k == "targets" || k == "x").cloned().collect();
                format!("\"mesh \" name (\" from \" str | {}){}", prims.join(" | "), opt_keys(&tail))
            }
            "light" => format!("\"light \" name \" \" {}{}", rule(T::Enum(LIGHTS)), opt_keys(&s.keys)),
            "skin" | "clip" => format!("\"{} \" name (\" from \" str)?{}", s.kw, opt_keys(&s.keys)),
            "tex" => {
                let shapes: Vec<String> = SHAPE_KEYS.iter().map(|(n, _)| format!("\"{n}\"")).collect();
                format!("\"tex \" name \" \" ({}){}", shapes.join(" | "), opt_keys(&s.keys))
            }
            "geo" => "\"geo \" name \" \" ident (\"=\" ident)? (\" \" ident \"=\" gval)*".into(),
            "comp" => "\"comp \" ident \" \" ident (\" \" ident \"=\" cval)*".into(),
            // kiln-rig lines: <Arm>.<bone>, bare words (connect, track_to), key=value
            "bone" | "pose" | "ik" | "con" => format!("\"{} \" name (\" \" (ident \"=\" cval | ident))*", s.kw),
            kw => format!("\"{kw} \" name{}", opt_keys(&s.keys)),
        };
        g += &format!("st-{} ::= {}\n", s.kw, body);
    }
    g += r#"num ::= "-"? [0-9]+ ("." [0-9]+)?
int ::= "-"? [0-9]+
bool ::= "true" | "false"
vec2 ::= num "," num
vec3 ::= num "," num "," num
vec4 ::= num "," num "," num "," num
vec5 ::= num "," num "," num "," num "," num
col ::= vec3 | vec4
nums ::= num ("," num)*
irange ::= int ".." int
nrange ::= num ".." num
res ::= [0-9]+ "x" [0-9]+
ident ::= [A-Za-z_] [A-Za-z0-9_.-]*
str ::= "\"" ([^"\\\x00-\x1F] | "\\" ["\\nrt])* "\""
name ::= ident | str
names ::= name ("," name)*
gval ::= nums | nrange | name
cval ::= [A-Za-z0-9_.:,-]+
pairs ::= name ":" name ("," name ":" name)*
json ::= jobj | jarr | jstr | jnum | "true" | "false" | "null"
jobj ::= "{" (jstr ":" json ("," jstr ":" json)*)? "}"
jarr ::= "[" (json ("," json)*)? "]"
jstr ::= "\"" ([^"\\\x7F\x00-\x1F] | "\\" (["\\/bfnrt] | "u" [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F]))* "\""
jnum ::= "-"? ([0-9] | [1-9] [0-9]*) ("." [0-9]+)? ([eE] [-+]? [0-9]+)?
"#;
    g
}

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
    /// One number, or frame:value pairs (`0:0.3,40:0.7`).
    Keyed,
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
/// `still=`: as [`kiln_ir::Render::still`].
pub(crate) const STILL: &[&str] = &["off", "auto"];
pub(crate) const TUNE: &[&str] = &["off", "auto"];
pub(crate) const DENOISERS: &[&str] = &["oidn", "kiln", "off"];
/// `render far_fog=`.
pub(crate) const FAR_FOG: &[&str] = &["auto", "live", "still"];
pub(crate) const ALPHAS: &[&str] = &["opaque", "mask", "blend"];
/// `mat shadow=`: the shadow of glass.
pub(crate) const MAT_SHADOWS: &[&str] = &["full", "clear"];
pub(crate) const SHAPES: &[&str] = &["square", "rectangle", "disk", "ellipse"];
pub(crate) const EYES: &[&str] = &["offaxis", "parallel", "toe"];
pub(crate) const PIVOTS: &[&str] = &["left", "center", "right"];
pub(crate) const LAYOUTS: &[&str] = &["sbs", "tb", "left", "right"];
pub(crate) const FITS: &[&str] = &["auto", "horizontal", "vertical"];
pub(crate) const IBMS: &[&str] = &["identity", "rest"];
pub(crate) const LIGHTS: &[&str] = &["point", "sun", "spot", "area"];
pub(crate) const RAMPS: &[&str] = &["constant", "linear", "ease", "cardinal", "bspline"];
pub(crate) const INTERPS: &[&str] = &["step", "linear", "cubic"];
pub(crate) const PROPS: &[&str] = &[
    "pos", "rot", "quat", "scale", "morph", "focus", "fstop", "lens", "shift", "power", "strength", "color", "radius",
    "angle", "cone", "size", "vis",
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
    ("unwrap", "uv"),
    ("uvs", "uv"),
    ("is_shadow_catcher", "shadow_catcher"),
    ("catcher", "shadow_catcher"),
    ("is_holdout", "holdout"),
    ("displace", "disp"),
    ("displacement", "disp"),
    ("subdivide", "subsurf"),
    ("subdivision", "subsurf"),
    ("catmull_clark", "subsurf"),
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
        ("relief", T::Num),
        ("ao", T::Num),
        ("vcol", T::Bool),
        ("toon", T::Name),
        ("rim", T::Num),
        ("bevel", T::Num),
        ("vary", T::Num),
        ("shadow", T::Enum(MAT_SHADOWS)),
        ("translucency", T::Num),
        ("translucency_color", T::V3),
        ("subsurface", T::Num),
        ("subsurface_radius", T::V3),
        ("subsurface_anisotropy", T::Num),
        ("clearcoat_color", T::V3),
        ("clearcoat_ior", T::Num),
        ("clearcoat_dark", T::Num),
        ("sheen", T::Num),
        ("sheen_rough", T::Num),
        ("sheen_color", T::V3),
        ("film", T::Num),
        ("film_ior", T::Num),
        ("film_weight", T::Num),
        ("dispersion", T::Num),
        ("diffuse_rough", T::Num),
        ("glass_depth", T::Num),
        ("volume", T::Num),
        ("volume_color", T::V3),
        ("volume_aniso", T::Num),
        ("volume_soft", T::Num),
        ("volume_noise", T::Num),
        ("volume_noise_size", T::Num),
        ("volume_wind", T::V3),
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
        ("shadow_catcher", T::Bool),
        ("holdout", T::Bool),
        ("subsurf", T::Int),
        ("crease", T::Nums),
        ("uv", T::Text),
        ("disp", T::Str),
        ("height", T::Nums),
        ("dice", T::Num),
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
                ("tune", T::Enum(TUNE)),
                ("denoise", T::Enum(DENOISERS)),
                ("shutter", T::Num),
                ("still", T::Enum(STILL)),
                ("lod", T::Num),
                ("bounces", T::Nums),
                ("transparent", T::Bool),
                ("far", T::Text),
                ("far_fog", T::Enum(FAR_FOG)),
                ("round", T::Text),
                ("view", T::Text),
                ("look", T::Text),
                ("lut", T::Str),
                ("lut_mix", T::Num),
                ("exposure", T::Num),
                ("gamma", T::Num),
                ("x", T::Json),
            ]),
            aliases: &[
                ("resolution", "res"),
                ("samples", "spp"),
                ("motion_blur", "shutter"),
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
                ("pano", T::Str),
                ("ground", T::Num),
                ("dome", T::Num),
                ("pano_at", T::V2),
                ("photo", T::Str),
                ("lens", T::Num),
                ("horizon", T::Num),
                ("roll", T::Num),
                ("depth", T::Str),
                ("depth_ends", T::V2),
                ("rot", T::Ang3),
                ("reflect", T::Num),
                ("room_light", T::Bool),
                ("sky", T::Bool),
                ("sky_air", T::Num),
                ("sky_dust", T::Num),
                ("sky_ozone", T::Num),
                ("clouds", T::Text),
                ("clouds_height", T::Num),
                ("clouds_wind", T::V2),
                ("clouds_seed", T::Int),
                ("fog", T::Num),
                ("fog_color", T::V3),
                ("fog_aniso", T::Num),
                ("fog_min", T::V3),
                ("fog_max", T::V3),
                ("fog_height", T::Num),
                ("fog_base", T::Num),
                ("fog_over", T::Names),
                ("fog_noise", T::Num),
                ("fog_noise_size", T::Num),
                ("fog_wind", T::V3),
                ("fog_bounces", T::Int),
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
            kw: "shader",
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
                ("coat_color", "clearcoat_color"),
                ("coat_tint", "clearcoat_color"),
                ("coat_ior", "clearcoat_ior"),
                ("sheen_roughness", "sheen_rough"),
                ("sheen_tint", "sheen_color"),
                ("iridescence", "film"),
                ("thin_film", "film"),
                ("thin_film_thickness", "film"),
                ("thin_film_ior", "film_ior"),
                ("diffuse_roughness", "diffuse_rough"),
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
                ("soft", T::Num),
                ("shadow", T::Bool),
                ("only", T::Names),
                ("sky", T::Bool),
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
                ("feather", "soft"),
                ("softness", "soft"),
                ("light_linking", "only"),
                ("receivers", "only"),
                ("hidden", "hide"),
            ],
        },
        Schema {
            kw: "cam",
            keys: with_xf(&[
                ("ortho", T::Num),
                ("ray", T::Str),
                ("shot", T::Text),
                ("of", T::Text),
                ("over", T::Name),
                ("angle", T::Text),
                ("side", T::Text),
                ("dutch", T::Num),
                ("place", T::Enum(&kiln_ir::shot::Place::NAMES)),
                ("when", T::Int),
                ("blur", T::Enum(&kiln_ir::shot::Blur::NAMES)),
                ("sharp", T::Text),
                ("pano", T::Enum(&kiln_ir::camera::Pano::NAMES)),
                ("lat", T::NRange),
                ("lon", T::NRange),
                ("tall", T::NRange),
                ("radius", T::Num),
                ("fov", T::Ang),
                ("k", T::Nums),
                ("lens", T::Text),
                ("shift", T::V2),
                ("stereo", T::Enum(EYES)),
                ("ipd", T::Num),
                ("converge", T::Num),
                ("pivot", T::Enum(PIVOTS)),
                ("spherical", T::Bool),
                ("poles", T::NRange),
                ("eyes", T::Enum(LAYOUTS)),
                ("sensor", T::Text),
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
            kw: "tune",
            // the words are kiln-tune's: a new knob needs nothing here
            keys: std::iter::once(("frames".to_string(), T::IRange))
                .chain(kiln_tune::KNOBS.iter().map(|k| (k.word.to_string(), if k.word == "spp" { T::Int } else { T::Num })))
                .collect(),
            aliases: &[("samples", "spp"), ("range", "frames")],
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
        Schema {
            kw: "physics",
            keys: ks(&[
                ("gravity", T::V3),
                ("substeps", T::Int),
                ("frames", T::IRange),
                ("wind", T::V3),
                ("gust", T::Num),
                ("seed", T::Int),
            ]),
            aliases: &[("steps", "substeps"), ("turbulence", "gust")],
        },
        Schema {
            kw: "strands",
            keys: ks(&[
                ("count", T::Int),
                ("length", T::Num),
                ("width", T::Num),
                ("mat", T::Name),
                ("blade", T::Bool),
                ("map", T::Str),
                ("guides", T::Str),
                ("lean", T::V3),
                ("segs", T::Int),
                ("random", T::Num),
                ("up", T::Num),
                ("spread", T::Num),
                ("droop", T::Num),
                ("frizz", T::Num),
                ("curl", T::Num),
                ("turns", T::Num),
                ("clump", T::Num),
                ("clump_size", T::Num),
                ("guard", T::Num),
                ("root", T::Num),
                ("tip", T::Num),
                ("vary", T::Num),
                ("ground", T::Num),
                ("near", T::Nums),
                ("seed", T::Int),
            ]),
            aliases: &[
                ("material", "mat"),
                ("thickness", "width"),
                ("comb", "lean"),
                ("gravity", "droop"),
                ("noise", "frizz"),
                ("length_random", "random"),
                ("points", "segs"),
            ],
        },
        Schema {
            kw: "paint",
            keys: ks(&[
                ("on", T::Name),
                ("at", T::Nums),
                ("r", T::Num),
                ("amount", T::Num),
                ("size", T::Num),
                ("turn", T::Num),
                ("tex", T::Str),
                ("gaps", T::Num),
                ("low", T::Num),
                ("drops", T::Int),
                ("drip", T::Num),
                ("alpha", T::Num),
                ("rough", T::Num),
                ("metal", T::Num),
                ("soft", T::Num),
                ("ragged", T::Num),
                ("color", T::Col),
                ("seed", T::Int),
            ]),
            aliases: &[
                ("colour", "color"),
                ("base", "color"),
                ("radius", "r"),
                ("pts", "at"),
                ("points", "at"),
                ("pos", "at"),
                ("opacity", "alpha"),
                ("roughness", "rough"),
                ("obj", "on"),
            ],
        },
        Schema {
            kw: "code",
            keys: vec![],
            aliases: &[],
        },
        Schema {
            kw: "water",
            keys: ks(&[
                ("wind", T::Num),
                ("dir", T::Ang),
                ("fetch", T::Num),
                ("depth", T::Num),
                ("chop", T::Num),
                ("level", T::Num),
                ("color", T::Enum(&kiln_ir::water::Clear::NAMES)),
                ("absorb", T::V3),
                ("scatter", T::V3),
                ("detail", T::Num),
                ("seed", T::Int),
            ]),
            aliases: &[("colour", "color")],
        },
        Schema {
            kw: "wave",
            keys: ks(&[
                ("height", T::Num),
                ("speed", T::Num),
                ("dir", T::Ang),
                ("peel", T::Num),
                ("tube", T::Num),
                ("at", T::V2),
                ("time", T::Num),
                ("width", T::Num),
                ("foam", T::Num),
                ("spray", T::Num),
                ("seed", T::Int),
            ]),
            aliases: &[],
        },
        Schema {
            kw: "float",
            keys: ks(&[
                ("on", T::Name),
                ("wave", T::Int),
                ("ahead", T::Keyed),
                ("up", T::Keyed),
                ("lift", T::Num),
                ("tilt", T::Num),
                ("turn", T::Ang),
                ("size", T::Num),
                ("wide", T::Num),
                ("wake", T::Num),
            ]),
            aliases: &[("sea", "on"), ("water", "on"), ("width", "wide")],
        },
        Schema {
            kw: "particles",
            keys: ks(&[
                ("from", T::Text),
                ("area", T::Text),
                ("rate", T::Text),
                ("count", T::Text),
                ("burst", T::Text),
                ("life", T::Text),
                ("speed", T::Text),
                ("drag", T::Text),
                ("spin", T::Text),
                ("size", T::Text),
                ("lights", T::Int),
                ("glow", T::Text),
                ("opacity", T::Text),
                ("flip", T::Text),
                ("color", T::Text),
                ("warm", T::Num),
                ("spread", T::Num),
                ("inherit", T::Num),
                ("gravity", T::Num),
                ("wind", T::Num),
                ("max_speed", T::Num),
                ("bounce", T::Num),
                ("friction", T::Num),
                ("stretch", T::Num),
                ("trail", T::Num),
                ("frames", T::IRange),
                ("max", T::Int),
                ("seed", T::Int),
                ("steps", T::Int),
                ("vel", T::V3),
                ("fade", T::V2),
                ("hit", T::Enum(&kiln_ir::particles::OnHit::NAMES)),
                ("draw", T::Enum(&kiln_ir::particles::Draw::NAMES)),
                ("align", T::Enum(&kiln_ir::particles::Align::NAMES)),
                ("inst", T::Names),
                ("soft", T::Bool),
                ("pos", T::V3),
                ("rot", T::V3),
                ("parent", T::Name),
                ("code", T::Name),
                ("args", T::Json),
                ("mat", T::Text),
            ]),
            aliases: &[
                ("lifetime", "life"),
                ("velocity", "vel"),
                ("colour", "color"),
                ("collide", "hit"),
                ("restitution", "bounce"),
                ("substeps", "steps"),
                ("emission", "glow"),
                ("alpha", "opacity"),
                ("material", "mat"),
                ("prewarm", "warm"),
                ("instance", "inst"),
            ],
        },
        Schema {
            kw: "liquid",
            keys: ks(&[
                ("what", T::Enum(&kiln_ir::liquid::What::NAMES)),
                ("pos", T::V3),
                ("in", T::Name),
                ("fill", T::Num),
                ("pour", T::Num),
                ("radius", T::Num),
                ("drops", T::Int),
                ("thick", T::Num),
                ("time", T::V2),
                ("dir", T::V3),
                ("size", T::V3),
                ("mat", T::Name),
                ("around", T::Names),
            ]),
            aliases: &[
                ("kind", "what"),
                ("litres", "pour"),
                ("liters", "pour"),
                ("r", "radius"),
                ("direction", "dir"),
                ("from", "in"),
                ("detail", "drops"),
                ("viscosity", "thick"),
                ("material", "mat"),
            ],
        },
        Schema {
            kw: "smoke",
            keys: ks(&[
                ("from", T::Text),
                ("file", T::Str),
                ("pos", T::V3),
                ("size", T::V3),
                ("detail", T::Int),
                ("radius", T::Num),
                ("fire", T::Num),
                ("soot", T::Num),
                ("density", T::Num),
                ("glow", T::Num),
                ("temp", T::Num),
                ("lift", T::Num),
                ("swirl", T::Num),
                ("flicker", T::Num),
                ("fade", T::Num),
                ("wind", T::Num),
                ("warm", T::Num),
                ("color", T::Nums),
                ("speed", T::V3),
                ("around", T::Names),
                ("lamp", T::Num),
            ]),
            aliases: &[
                ("albedo", "color"),
                ("colour", "color"),
                ("resolution", "detail"),
                ("res", "detail"),
                ("r", "radius"),
                ("vel", "speed"),
                ("velocity", "speed"),
                ("buoyancy", "lift"),
                ("vorticity", "swirl"),
                ("turbulence", "swirl"),
                ("prewarm", "warm"),
                ("collide", "around"),
                ("light", "lamp"),
                ("box", "size"),
                ("domain", "size"),
            ],
        },
        Schema {
            kw: "force",
            keys: ks(&[
                ("to", T::Text),
                ("at", T::V3),
                ("axis", T::V3),
                ("along", T::Text),
                ("strength", T::Num),
                ("radius", T::Num),
                ("scale", T::Num),
                ("speed", T::Num),
                ("align", T::Num),
                ("cohere", T::Num),
                ("separate", T::Num),
            ]),
            aliases: &[("size", "scale"), ("points", "along")],
        },
        Schema {
            kw: "move",
            keys: ks(&[
                ("of", T::Name),
                ("by", T::Num),
                ("rise", T::Num),
                ("lens", T::Num),
                ("at", T::V3),
                ("via", T::Text),
                ("lag", T::Num),
                ("ahead", T::Num),
                ("amount", T::Num),
                ("speed", T::Num),
                ("hits", T::Nums),
                ("bpm", T::Num),
                ("decay", T::Num),
                ("seed", T::Int),
                ("ease", T::Enum(&kiln_ir::moves::Ease::NAMES)),
                ("frames", T::IRange),
            ]),
            aliases: &[
                ("to", "of"),
                ("around", "of"),
                ("target", "of"),
                ("on", "of"),
                ("deg", "by"),
                ("angle", "by"),
                ("dist", "by"),
                ("distance", "by"),
                ("strength", "amount"),
                ("points", "via"),
                ("along", "via"),
                ("smooth", "lag"),
                ("range", "frames"),
            ],
        },
        Schema {
            kw: "rule",
            keys: vec![],
            aliases: &[],
        },
        Schema {
            kw: "body",
            keys: ks(&[
                ("shape", T::Enum(&kiln_ir::phys::BodyShape::NAMES)),
                ("mass", T::Num),
                ("density", T::Num),
                ("friction", T::Num),
                ("bounce", T::Num),
                ("damping", T::V2),
                ("vel", T::V3),
                ("spin", T::Ang3),
                ("start", T::Int),
                ("stiffness", T::Num),
                ("detail", T::Num),
            ]),
            aliases: &[
                ("restitution", "bounce"),
                ("bounciness", "bounce"),
                ("velocity", "vel"),
                ("angular_velocity", "spin"),
                ("collision", "shape"),
            ],
        },
        Schema {
            kw: "cloth",
            keys: ks(&[
                ("pin", T::Names),
                ("detail", T::Num),
                ("density", T::Num),
                ("stretch", T::Num),
                ("shear", T::Num),
                ("bend", T::Num),
                ("thickness", T::Num),
                ("friction", T::Num),
                ("damping", T::Num),
                ("substeps", T::Int),
                ("self", T::Bool),
            ]),
            aliases: &[
                ("pins", "pin"),
                ("steps", "substeps"),
                ("self_collision", "self"),
            ],
        },
        Schema {
            kw: "joint",
            keys: ks(&[
                ("to", T::Name),
                ("at", T::V3),
                ("at2", T::V3),
                ("axis", T::V3),
                ("limits", T::NRange),
                ("length", T::Num),
                ("stiffness", T::Num),
                ("damping", T::Num),
                ("collide", T::Bool),
            ]),
            aliases: &[
                ("target", "to"),
                ("pivot", "at"),
                ("limit", "limits"),
                ("rest", "length"),
            ],
        },
    ]
});

/// Keyword aliases accepted by the parser.
pub(crate) const KW_ALIASES: &[(&str, &str)] = &[
    ("fur", "strands"),
    ("fire", "smoke"),
    ("fluid", "liquid"),
    ("hair", "strands"),
    ("grass", "strands"),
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
        T::Keyed => "cval".into(),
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
            "timeline" | "render" | "bloom" | "world" | "physics" => format!("\"{}\"{}", s.kw, opt_keys(&s.keys)),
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
            // names of lenses and sensors are written as their numbers
            "cam" => {
                let num = |k: &str| matches!(k, "lens" | "sensor");
                let keys: Vec<_> = s.keys.iter().map(|(k, t)| (k.clone(), if num(k) { T::Num } else { *t })).collect();
                format!("\"cam \" name{}", opt_keys(&keys))
            }
            "light" => format!("\"light \" name \" \" {}{}", rule(T::Enum(LIGHTS)), opt_keys(&s.keys)),
            "skin" | "clip" => format!("\"{} \" name (\" from \" str)?{}", s.kw, opt_keys(&s.keys)),
            "tex" => {
                let shapes: Vec<String> = SHAPE_KEYS.iter().map(|(n, _)| format!("\"{n}\"")).collect();
                format!("\"tex \" name \" \" ({}){}", shapes.join(" | "), opt_keys(&s.keys))
            }
            "paint" => format!("\"paint \" name \" \" {}{}", rule(T::Enum(&kiln_ir::paint::PaintKind::NAMES)), opt_keys(&s.keys)),
            "body" => format!("\"body \" name \" \" {}{}", rule(T::Enum(&kiln_ir::phys::BodyKind::NAMES)), opt_keys(&s.keys)),
            "cloth" => format!("\"cloth \" name \" \" {}{}", rule(T::Enum(&kiln_ir::phys::Fabric::NAMES)), opt_keys(&s.keys)),
            "joint" => format!("\"joint \" name \" \" {}{}", rule(T::Enum(&kiln_ir::phys::JointKind::NAMES)), opt_keys(&s.keys)),
            "force" => format!("\"force \" name \" \" {}{}", rule(T::Enum(&kiln_ir::particles::ForceKind::NAMES)), opt_keys(&s.keys)),
            "move" => format!(
                "\"move \" name \" \" {}{}",
                rule(T::Enum(&kiln_ir::moves::MoveKind::NAMES)),
                opt_keys(&s.keys).replace("\" via=\" name", "\" via=\" vias")
            ),
            "rule" => "\"rule \" name \" \" [^\\n]+".into(),
            "geo" => "\"geo \" name \" \" ident (\"=\" ident)? (\" \" ident \"=\" gval)*".into(),
            "comp" => "\"comp \" ident \" \" ident (\" \" ident \"=\" cval)*".into(),
            // kiln-rig lines: <Arm>.<bone>, bare words (connect, track_to), key=value
            "bone" | "pose" | "ik" | "con" => format!("\"{} \" name (\" \" (ident \"=\" cval | ident))*", s.kw),
            "shader" => "\"shader \" ident \"(\" gexpr* \") { \" gexpr* \" }\"".into(),
            "mat" => format!("\"mat \" name (\" {{ \" gexpr* \" }}\")?{}", opt_keys(&s.keys)),
            "code" => format!(
                "\"code \" name (\" \" {})? (\" on=\" names)? (\" \" ident \"=\" (cval | str))* \" \" block",
                rule(T::Enum(&["frame", "verts", "sim"]))
            ),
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
vias ::= (vec3 | name) ("/" (vec3 | name))+
gval ::= nums | nrange | name
cval ::= [A-Za-z0-9_.:,-]+
gexpr ::= [A-Za-z0-9_.:,;=()#+*/%^<>?!&| -] | str | gblock
gblock ::= "{" gexpr* "}"
block ::= "{" ([^{}"] | str | block)* "}"
pairs ::= name ":" name ("," name ":" name)*
json ::= jobj | jarr | jstr | jnum | "true" | "false" | "null"
jobj ::= "{" (jstr ":" json ("," jstr ":" json)*)? "}"
jarr ::= "[" (json ("," json)*)? "]"
jstr ::= "\"" ([^"\\\x7F\x00-\x1F] | "\\" (["\\/bfnrt] | "u" [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F]))* "\""
jnum ::= "-"? ([0-9] | [1-9] [0-9]*) ("." [0-9]+)? ([eE] [-+]? [0-9]+)?
"#;
    g
}

//! Compositor graph IR and the `.kiln` `comp` line parser.
//!
//! One node per line, evaluated in order; the last node is the output:
//!
//! ```text
//! comp <name> <op> [key=value ...]
//! ```
//!
//! Image inputs (`in=`, `b=`, `c=`, `scale=`, `fac=`, `bg=`, `fg=`, `mask=`, `value=`) take a source: `render` (the input
//! frame), the name of an earlier node, a number (constant value) or `r,g,b[,a]` (constant colour). `in=`
//! defaults to the previous node (`render` for the first). Values are Blender's node inputs with the same
//! defaults; angles are in degrees.

use crate::look::{self, Dirt, Flare, Grain, Vignette};
use crate::{Error, Result};

/// A node input.
#[derive(Clone, Debug, PartialEq)]
pub enum Src {
    /// The frame passed to [`crate::Comp::run`].
    Render,
    /// An earlier node's output.
    Node(String),
    /// A picture layer of the frame ([`is_layer`]).
    Layer(String),
    /// A constant value (a float socket, or grey for a colour socket).
    Value(f32),
    /// A constant colour.
    Color([f32; 4]),
}

/// Is this the name of a picture layer: `depth`, `normal`, `color`, `glow`, `sky`, `shadow`, `mask:OBJECT` or
/// `mat:MATERIAL`?
///
/// ```
/// assert!(kiln_comp::ir::is_layer("depth") && kiln_comp::ir::is_layer("mask:Hero"));
/// assert!(!kiln_comp::ir::is_layer("mask:") && !kiln_comp::ir::is_layer("render"));
/// ```
pub fn is_layer(n: &str) -> bool {
    let of = |k: &str| n.strip_prefix(k).is_some_and(|o| !o.is_empty());
    matches!(n, "depth" | "normal" | "color" | "glow" | "sky" | "shadow") || of("mask:") || of("mat:")
}

/// The socket type of a layer.
pub fn layer_kind(n: &str) -> Kind {
    match n {
        "normal" => Kind::Vector,
        "color" | "glow" | "sky" | "shadow" => Kind::Color,
        _ => Kind::Float,
    }
}

/// Glare type (Blender `Type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlareKind {
    Bloom,
    Streaks,
    Ghosts,
    SimpleStar,
    FogGlow,
}

/// Glare quality: the glare is computed at 1/1, 1/2 or 1/4 resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    High,
    Medium,
    Low,
}

impl Quality {
    pub fn factor(self) -> i32 {
        match self {
            Quality::High => 1,
            Quality::Medium => 2,
            Quality::Low => 4,
        }
    }
}

/// Blender's Glare node inputs.
#[derive(Clone, Debug, PartialEq)]
pub struct Glare {
    pub kind: GlareKind,
    pub quality: Quality,
    pub threshold: f32,
    pub smoothness: f32,
    /// Clamp highlights to `threshold + maximum`.
    pub clamp: bool,
    pub maximum: f32,
    pub strength: f32,
    pub saturation: f32,
    pub tint: [f32; 3],
    /// Bloom size, fraction of the smaller image side (0..1).
    pub size: f32,
    pub streaks: i32,
    /// Streaks angle, radians.
    pub angle: f32,
    pub iterations: i32,
    pub fade: f32,
    pub color_modulation: f32,
    /// Simple Star: diagonal star.
    pub diagonal: bool,
}

impl Default for Glare {
    fn default() -> Self {
        Glare {
            kind: GlareKind::Streaks,
            quality: Quality::Medium,
            threshold: 1.0,
            smoothness: 0.1,
            clamp: false,
            maximum: 10.0,
            strength: 1.0,
            saturation: 1.0,
            tint: [1.0; 3],
            size: 0.5,
            streaks: 4,
            angle: 0.0,
            iterations: 3,
            fade: 0.9,
            color_modulation: 0.25,
            diagonal: true,
        }
    }
}

impl Glare {
    /// Blender bloom at Quality High (what kiln's `bloom` statement means).
    pub fn bloom(threshold: f32, smoothness: f32, strength: f32, size: f32) -> Glare {
        Glare {
            kind: GlareKind::Bloom,
            quality: Quality::High,
            threshold,
            smoothness,
            strength,
            size,
            ..Glare::default()
        }
    }
}

/// Blur filter (Blender `Type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlurKernel {
    Box,
    Tent,
    Quad,
    Cubic,
    Catrom,
    Gauss,
    /// Blender's Fast Gaussian: nearly the same picture, and a large size costs no more than a small one.
    Fast,
    Mitch,
}

/// 3x3 filter (Blender Filter node).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    Soften,
    Sharpen,
    SharpenDiamond,
    Laplace,
    Sobel,
    Prewitt,
    Kirsch,
    Shadow,
}

/// Mix blend mode (Blender Mix node, colour).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Mix,
    Add,
    Multiply,
    Screen,
    Overlay,
    Subtract,
    Divide,
    Difference,
    Exclusion,
    Darken,
    Lighten,
    Dodge,
    Burn,
    Hue,
    Saturation,
    Value,
    Color,
    SoftLight,
    LinearLight,
}

/// Colour Balance mode.
#[derive(Clone, Debug, PartialEq)]
pub enum Balance {
    /// Lift/Gamma/Gain: base value and colour per term.
    Lgg {
        lift: f32,
        lift_color: [f32; 3],
        gamma: f32,
        gamma_color: [f32; 3],
        gain: f32,
        gain_color: [f32; 3],
    },
    /// ASC CDL Offset/Power/Slope.
    Cdl {
        offset: f32,
        offset_color: [f32; 3],
        power: f32,
        power_color: [f32; 3],
        slope: f32,
        slope_color: [f32; 3],
    },
    /// White point: chromatic adaption between two temperature/tint white points.
    WhitePoint {
        in_temp: f32,
        in_tint: f32,
        out_temp: f32,
        out_tint: f32,
    },
}

impl Balance {
    /// Colour inputs clamped at 0, as Blender's colour sockets are.
    pub fn clamped(&self) -> Balance {
        let z = |c: &[f32; 3]| c.map(|x| x.max(0.0));
        match self {
            Balance::Lgg {
                lift,
                lift_color,
                gamma,
                gamma_color,
                gain,
                gain_color,
            } => Balance::Lgg {
                lift: *lift,
                lift_color: z(lift_color),
                gamma: *gamma,
                gamma_color: z(gamma_color),
                gain: *gain,
                gain_color: z(gain_color),
            },
            Balance::Cdl {
                offset,
                offset_color,
                power,
                power_color,
                slope,
                slope_color,
            } => Balance::Cdl {
                offset: *offset,
                offset_color: z(offset_color),
                power: *power,
                power_color: z(power_color),
                slope: *slope,
                slope_color: z(slope_color),
            },
            w => w.clone(),
        }
    }
}

/// RGB Curves: control points per curve (C = combined, applied after R/G/B), black and white levels.
#[derive(Clone, Debug, PartialEq)]
pub struct Curves {
    pub c: Vec<[f32; 2]>,
    pub r: Vec<[f32; 2]>,
    pub g: Vec<[f32; 2]>,
    pub b: Vec<[f32; 2]>,
    pub black: [f32; 3],
    pub white: [f32; 3],
    /// Film-like tone (hue-preserving, C curve only).
    pub film_like: bool,
    /// Extrapolate beyond the end points (Blender default) instead of holding them.
    pub extrapolate: bool,
    /// `interp=natural`: natural cubic splines through the points, held flat outside them and clipped
    /// to 0..1 (ffmpeg's `curves` filter), instead of Blender's auto-handle curves.
    pub natural: bool,
}

impl Default for Curves {
    fn default() -> Self {
        let id = vec![[0.0, 0.0], [1.0, 1.0]];
        Curves {
            c: id.clone(),
            r: id.clone(),
            g: id.clone(),
            b: id,
            black: [0.0; 3],
            white: [1.0; 3],
            film_like: false,
            extrapolate: true,
            natural: false,
        }
    }
}

/// Lens Distortion type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LensKind {
    Radial,
    Horizontal,
}

/// Mask shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskShape {
    Ellipse,
    Box,
}

/// Mask operation against the base mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskOp {
    Add,
    Subtract,
    Multiply,
    Not,
}

/// Alpha Over type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaMode {
    Over,
    Disjoint,
    Conjoint,
}

/// Math node operation (Blender Math, float).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    MultiplyAdd,
    Power,
    Logarithm,
    Sqrt,
    InverseSqrt,
    Absolute,
    Exponent,
    Minimum,
    Maximum,
    LessThan,
    GreaterThan,
    Sign,
    Compare,
    SmoothMin,
    SmoothMax,
    Round,
    Floor,
    Ceil,
    Truncate,
    Fraction,
    Modulo,
    FlooredModulo,
    Wrap,
    Snap,
    PingPong,
    Sine,
    Cosine,
    Tangent,
    ArcSine,
    ArcCosine,
    ArcTangent,
    ArcTan2,
    Sinh,
    Cosh,
    Tanh,
    Radians,
    Degrees,
}

/// Vector Math node operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VecOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    MultiplyAdd,
    Cross,
    Project,
    Reflect,
    Refract,
    Faceforward,
    Dot,
    Distance,
    Length,
    Scale,
    Normalize,
    Absolute,
    Power,
    Sign,
    Minimum,
    Maximum,
    Floor,
    Ceil,
    Fraction,
    Modulo,
    Wrap,
    Snap,
    Round,
    Sine,
    Cosine,
    Tangent,
}

impl VecOp {
    /// Operations whose output is the Value socket (a float) rather than the Vector socket.
    pub fn is_scalar(self) -> bool {
        matches!(self, VecOp::Dot | VecOp::Distance | VecOp::Length)
    }
}

/// Map Range interpolation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapInterp {
    Linear,
    Stepped,
    SmoothStep,
    SmootherStep,
}

/// Map Range node inputs (constants; per component for the vector type).
#[derive(Clone, Debug, PartialEq)]
pub struct MapRange {
    /// Vector data type (map x, y, z separately) instead of float.
    pub vector: bool,
    pub interp: MapInterp,
    pub from_min: [f32; 3],
    pub from_max: [f32; 3],
    pub to_min: [f32; 3],
    pub to_max: [f32; 3],
    pub steps: [f32; 3],
    /// Clamp the result to the target range (Linear and Stepped only, as in Blender).
    pub clamp: bool,
}

impl Default for MapRange {
    fn default() -> Self {
        MapRange {
            vector: false,
            interp: MapInterp::Linear,
            from_min: [0.0; 3],
            from_max: [1.0; 3],
            to_min: [0.0; 3],
            to_max: [1.0; 3],
            steps: [4.0; 3],
            clamp: true,
        }
    }
}

/// The socket type of a node's output, which decides how a float input converts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// RGBA colour; a float input reads its Rec.709 luminance.
    Color,
    /// A float stored as (v, v, v, 1).
    Float,
    /// A 3D vector stored as (x, y, z, 1); a float input reads the average of x, y, z.
    Vector,
}

/// A compositor operation and its inputs.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Glare {
        input: Src,
        glare: Glare,
    },
    Blur {
        input: Src,
        /// Radius in pixels, x and y.
        size: [f32; 2],
        kernel: BlurKernel,
        /// Extend Bounds: treat outside pixels as transparent black instead of the edge colour.
        extend: bool,
    },
    Filter {
        input: Src,
        kind: FilterKind,
        fac: Src,
    },
    Mix {
        a: Src,
        b: Src,
        fac: Src,
        blend: Blend,
        clamp_fac: bool,
        clamp_result: bool,
    },
    Exposure {
        input: Src,
        ev: f32,
    },
    BrightContrast {
        input: Src,
        bright: f32,
        contrast: f32,
    },
    Hsv {
        input: Src,
        hue: f32,
        sat: f32,
        val: f32,
        fac: Src,
    },
    ColorBalance {
        input: Src,
        balance: Balance,
        fac: Src,
    },
    Curves {
        input: Src,
        curves: Curves,
        fac: Src,
    },
    Lens {
        input: Src,
        kind: LensKind,
        distortion: f32,
        dispersion: f32,
        fit: bool,
    },
    Mask {
        mask: Src,
        value: Src,
        shape: MaskShape,
        op: MaskOp,
        /// Centre, fraction of the frame (0..1, y up as in Blender).
        pos: [f32; 2],
        /// Width and height, fraction of the frame width.
        size: [f32; 2],
        /// Rotation, radians.
        rot: f32,
    },
    AlphaOver {
        bg: Src,
        fg: Src,
        fac: Src,
        mode: AlphaMode,
        straight: bool,
    },
    /// Math (float sockets a, b, c).
    Math {
        a: Src,
        b: Src,
        c: Src,
        op: MathOp,
        /// Clamp the result to 0..1.
        clamp: bool,
    },
    /// Vector Math (vector sockets a, b, c; float `scale` for scale and refract).
    VectorMath {
        a: Src,
        b: Src,
        c: Src,
        scale: Src,
        op: VecOp,
    },
    /// Map Range (float or vector).
    MapRange {
        input: Src,
        map: MapRange,
    },
    Vignette {
        input: Src,
        vignette: Vignette,
    },
    Grain {
        input: Src,
        grain: Grain,
    },
    Flare {
        input: Src,
        flare: Flare,
    },
    Dirt {
        input: Src,
        dirt: Dirt,
    },
}

impl Op {
    /// The inputs that may reference images, in a fixed order.
    pub fn sources(&self) -> Vec<&Src> {
        match self {
            Op::Glare { input, .. }
            | Op::Blur { input, .. }
            | Op::Exposure { input, .. }
            | Op::BrightContrast { input, .. }
            | Op::Vignette { input, .. }
            | Op::Grain { input, .. }
            | Op::Flare { input, .. }
            | Op::Dirt { input, .. }
            | Op::Lens { input, .. } => vec![input],
            Op::Filter { input, fac, .. }
            | Op::Hsv { input, fac, .. }
            | Op::ColorBalance { input, fac, .. }
            | Op::Curves { input, fac, .. } => vec![input, fac],
            Op::Mix { a, b, fac, .. } => vec![a, b, fac],
            Op::Mask { mask, value, .. } => vec![mask, value],
            Op::AlphaOver { bg, fg, fac, .. } => vec![bg, fg, fac],
            Op::Math { a, b, c, .. } => vec![a, b, c],
            Op::VectorMath { a, b, c, scale, .. } => vec![a, b, c, scale],
            Op::MapRange { input, .. } => vec![input],
        }
    }

    /// The output socket type.
    pub fn kind(&self) -> Kind {
        match self {
            Op::Math { .. } => Kind::Float,
            Op::VectorMath { op, .. } if op.is_scalar() => Kind::Float,
            Op::VectorMath { .. } => Kind::Vector,
            Op::MapRange { map, .. } if map.vector => Kind::Vector,
            Op::MapRange { .. } | Op::Mask { .. } => Kind::Float,
            _ => Kind::Color,
        }
    }

    /// The `comp` op keyword.
    pub fn keyword(&self) -> &'static str {
        match self {
            Op::Glare { .. } => "glare",
            Op::Blur { .. } => "blur",
            Op::Filter { .. } => "filter",
            Op::Mix { .. } => "mix",
            Op::Exposure { .. } => "exposure",
            Op::BrightContrast { .. } => "bright_contrast",
            Op::Hsv { .. } => "hsv",
            Op::ColorBalance { .. } => "color_balance",
            Op::Curves { .. } => "curves",
            Op::Lens { .. } => "lens",
            Op::Mask {
                shape: MaskShape::Ellipse,
                ..
            } => "ellipse_mask",
            Op::Mask { .. } => "box_mask",
            Op::AlphaOver { .. } => "alpha_over",
            Op::Math { .. } => "math",
            Op::VectorMath { .. } => "vector_math",
            Op::MapRange { .. } => "map_range",
            Op::Vignette { .. } => "vignette",
            Op::Grain { .. } => "grain",
            Op::Flare { .. } => "flare",
            Op::Dirt { .. } => "dirt",
        }
    }
}

/// A named node.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub name: String,
    pub op: Op,
}

/// A compositor graph: nodes in evaluation order; the last one is the output.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
}

impl Graph {
    /// Parse `comp` lines; other lines (and `#` comments) are ignored, so a whole `.kiln` file can be passed.
    pub fn parse(text: &str) -> Result<Graph> {
        let mut g = Graph::default();
        for (i, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if !is_comp_line(line) {
                continue;
            }
            let node = parse_comp(line, &g).map_err(|e| Error {
                msg: format!("line {}: {}", i + 1, e.msg),
                ..e
            })?;
            g.nodes.push(node);
        }
        Ok(g)
    }

    /// Whether it draws film grain, which an encoder keeps only at a fine setting.
    ///
    /// ```
    /// let g = |t: &str| kiln_comp::Graph::parse(t).unwrap().grains();
    /// assert!(g("comp Film grain amount=0.2") && !g("comp Corners vignette"));
    /// ```
    pub fn grains(&self) -> bool {
        self.nodes.iter().any(|n| matches!(n.op, Op::Grain { .. }))
    }

    /// The picture layers the nodes read, each once.
    ///
    /// ```
    /// let g = kiln_comp::Graph::parse("comp fog mix b=0.6,0.7,0.8,1 fac=0.3\ncomp hero mix b=fog fac=mask:Hero in=glow").unwrap();
    /// assert_eq!(g.layers(), ["glow", "mask:Hero"]);
    /// // a node of the same name comes first; both spellings of colour
    /// let g = kiln_comp::Graph::parse("comp depth blur in=render size=2\ncomp out mix b=depth in=colour").unwrap();
    /// assert_eq!(g.layers(), ["color"]);
    /// ```
    pub fn layers(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for s in self.nodes.iter().flat_map(|n| n.op.sources()) {
            if let Src::Layer(l) = s {
                if !out.contains(l) {
                    out.push(l.clone());
                }
            }
        }
        out
    }

    /// Every pixel of the result comes from the same pixel of the picture, wherever it is: a large picture can go through strip by strip.
    ///
    /// ```
    /// let g = |t| kiln_comp::Graph::parse(t).unwrap();
    /// assert!(g("comp up exposure ev=1\ncomp out mix in=render b=up fac=0.5").per_pixel());
    /// // a blur looks beside its pixel, a vignette asks where it is, a layer is a picture of its own
    /// assert!(!g("comp up exposure ev=1\ncomp out blur in=up size=2").per_pixel());
    /// assert!(!g("comp v vignette").per_pixel() && !g("comp fog mix b=0.6,0.7,0.8,1 fac=depth").per_pixel());
    /// ```
    pub fn per_pixel(&self) -> bool {
        let own = |op: &Op| {
            matches!(
                op,
                Op::Mix { .. }
                    | Op::Exposure { .. }
                    | Op::BrightContrast { .. }
                    | Op::Hsv { .. }
                    | Op::ColorBalance { .. }
                    | Op::Curves { .. }
                    | Op::AlphaOver { .. }
                    | Op::Math { .. }
                    | Op::VectorMath { .. }
                    | Op::MapRange { .. }
            )
        };
        self.layers().is_empty() && self.nodes.iter().all(|n| own(&n.op))
    }

    /// Check names and references.
    pub fn validate(&self) -> Result<()> {
        for (i, n) in self.nodes.iter().enumerate() {
            if self.nodes[..i].iter().any(|m| m.name == n.name) {
                return Err(Error::new(
                    "E_COMP_NAME",
                    format!("duplicate comp node '{}'", n.name),
                    "each comp node needs its own name",
                ));
            }
            for s in n.op.sources() {
                if let Src::Node(r) = s {
                    if !self.nodes[..i].iter().any(|m| &m.name == r) {
                        return Err(Error::new(
                            "E_COMP_REF",
                            format!(
                                "comp '{}' reads '{r}', which is not an earlier comp node",
                                n.name
                            ),
                            "inputs are `render`, an earlier node name, a layer (depth, normal, color, glow, sky, shadow, mask:OBJECT, mat:MATERIAL), a number or r,g,b[,a]",
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// Print as `comp` lines (round-trips through [`Graph::parse`]).
    pub fn print(&self) -> String {
        self.nodes.iter().map(|n| print_comp(n) + "\n").collect()
    }
}

/// Whether a (trimmed) line is a `comp` line.
pub fn is_comp_line(line: &str) -> bool {
    line == "comp" || line.starts_with("comp ") || line.starts_with("comp\t")
}

fn bad(msg: impl Into<String>, hint: impl Into<String>) -> Error {
    Error::new("E_COMP", msg, hint)
}

fn num(k: &str, v: &str) -> Result<f32> {
    v.parse::<f32>()
        .ok()
        .filter(|x| x.is_finite())
        .ok_or_else(|| bad(format!("{k}={v}: not a number"), format!("e.g. {k}=0.5")))
}

fn int(k: &str, v: &str) -> Result<i32> {
    v.parse::<i32>()
        .map_err(|_| bad(format!("{k}={v}: not an integer"), format!("e.g. {k}=3")))
}

fn boolean(k: &str, v: &str) -> Result<bool> {
    match v {
        "1" | "true" | "on" | "yes" => Ok(true),
        "0" | "false" | "off" | "no" => Ok(false),
        _ => Err(bad(
            format!("{k}={v}: not a bool"),
            format!("{k}=true|false"),
        )),
    }
}

fn nums(k: &str, v: &str, n: usize) -> Result<Vec<f32>> {
    let xs = v
        .split(',')
        .map(|x| num(k, x))
        .collect::<Result<Vec<_>>>()?;
    if xs.len() == n || (xs.len() == 1 && n > 1) {
        Ok(if xs.len() == 1 { vec![xs[0]; n] } else { xs })
    } else {
        Err(bad(
            format!("{k}={v}: expected {n} comma-separated numbers"),
            format!("e.g. {k}={}", vec!["1"; n].join(",")),
        ))
    }
}

fn v3(k: &str, v: &str) -> Result<[f32; 3]> {
    let x = nums(k, v, 3)?;
    Ok([x[0], x[1], x[2]])
}

fn v2(k: &str, v: &str) -> Result<[f32; 2]> {
    let x = nums(k, v, 2)?;
    Ok([x[0], x[1]])
}

fn points(k: &str, v: &str) -> Result<Vec<[f32; 2]>> {
    let pts = v
        .split(',')
        .map(|p| {
            let (x, y) = p.split_once(':').ok_or_else(|| {
                bad(
                    format!("{k}={v}: points are x:y"),
                    format!("e.g. {k}=0:0,0.5:0.6,1:1"),
                )
            })?;
            Ok([num(k, x)?, num(k, y)?])
        })
        .collect::<Result<Vec<_>>>()?;
    if pts.len() < 2 {
        return Err(bad(
            format!("{k}={v}: a curve needs at least 2 points"),
            format!("e.g. {k}=0:0,1:1"),
        ));
    }
    Ok(pts)
}

fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    c.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && c.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn src(k: &str, v: &str) -> Result<Src> {
    if v == "render" {
        return Ok(Src::Render);
    }
    if is_ident(v) {
        return Ok(Src::Node(v.to_string()));
    }
    if is_layer(v) {
        return Ok(Src::Layer(v.to_string()));
    }
    let xs = v
        .split(',')
        .map(|x| num(k, x))
        .collect::<Result<Vec<_>>>()?;
    match xs.as_slice() {
        [x] => Ok(Src::Value(*x)),
        [r, g, b] => Ok(Src::Color([*r, *g, *b, 1.0])),
        [r, g, b, a] => Ok(Src::Color([*r, *g, *b, *a])),
        _ => Err(bad(
            format!("{k}={v}: not a source"),
            "render, an earlier node name, a number or r,g,b[,a]",
        )),
    }
}

fn pick<T: Copy>(k: &str, v: &str, table: &[(&str, T)]) -> Result<T> {
    table
        .iter()
        .find(|(n, _)| *n == v)
        .map(|(_, t)| *t)
        .ok_or_else(|| {
            bad(
                format!("{k}={v}: unknown"),
                format!(
                    "{k}={}",
                    table.iter().map(|(n, _)| *n).collect::<Vec<_>>().join("|")
                ),
            )
        })
}

const GLARE_KINDS: &[(&str, GlareKind)] = &[
    ("bloom", GlareKind::Bloom),
    ("streaks", GlareKind::Streaks),
    ("ghosts", GlareKind::Ghosts),
    ("simple_star", GlareKind::SimpleStar),
    ("fog_glow", GlareKind::FogGlow),
];
const QUALITIES: &[(&str, Quality)] = &[
    ("high", Quality::High),
    ("medium", Quality::Medium),
    ("low", Quality::Low),
];
const BLUR_KERNELS: &[(&str, BlurKernel)] = &[
    ("box", BlurKernel::Box),
    ("tent", BlurKernel::Tent),
    ("quad", BlurKernel::Quad),
    ("cubic", BlurKernel::Cubic),
    ("catrom", BlurKernel::Catrom),
    ("gauss", BlurKernel::Gauss),
    ("fast", BlurKernel::Fast),
    ("mitch", BlurKernel::Mitch),
];
const FILTERS: &[(&str, FilterKind)] = &[
    ("soften", FilterKind::Soften),
    ("sharpen", FilterKind::Sharpen),
    ("sharpen_diamond", FilterKind::SharpenDiamond),
    ("laplace", FilterKind::Laplace),
    ("sobel", FilterKind::Sobel),
    ("prewitt", FilterKind::Prewitt),
    ("kirsch", FilterKind::Kirsch),
    ("shadow", FilterKind::Shadow),
];
const BLENDS: &[(&str, Blend)] = &[
    ("mix", Blend::Mix),
    ("add", Blend::Add),
    ("multiply", Blend::Multiply),
    ("screen", Blend::Screen),
    ("overlay", Blend::Overlay),
    ("subtract", Blend::Subtract),
    ("divide", Blend::Divide),
    ("difference", Blend::Difference),
    ("exclusion", Blend::Exclusion),
    ("darken", Blend::Darken),
    ("lighten", Blend::Lighten),
    ("dodge", Blend::Dodge),
    ("burn", Blend::Burn),
    ("hue", Blend::Hue),
    ("saturation", Blend::Saturation),
    ("value", Blend::Value),
    ("color", Blend::Color),
    ("soft_light", Blend::SoftLight),
    ("linear_light", Blend::LinearLight),
];
const MASK_OPS: &[(&str, MaskOp)] = &[
    ("add", MaskOp::Add),
    ("subtract", MaskOp::Subtract),
    ("multiply", MaskOp::Multiply),
    ("not", MaskOp::Not),
];
const ALPHA_MODES: &[(&str, AlphaMode)] = &[
    ("over", AlphaMode::Over),
    ("disjoint", AlphaMode::Disjoint),
    ("conjoint", AlphaMode::Conjoint),
];
const LENS_KINDS: &[(&str, LensKind)] = &[
    ("radial", LensKind::Radial),
    ("horizontal", LensKind::Horizontal),
];

const MATH_OPS: &[(&str, MathOp)] = &[
    ("add", MathOp::Add),
    ("subtract", MathOp::Subtract),
    ("multiply", MathOp::Multiply),
    ("divide", MathOp::Divide),
    ("multiply_add", MathOp::MultiplyAdd),
    ("power", MathOp::Power),
    ("logarithm", MathOp::Logarithm),
    ("sqrt", MathOp::Sqrt),
    ("inverse_sqrt", MathOp::InverseSqrt),
    ("absolute", MathOp::Absolute),
    ("exponent", MathOp::Exponent),
    ("minimum", MathOp::Minimum),
    ("maximum", MathOp::Maximum),
    ("less_than", MathOp::LessThan),
    ("greater_than", MathOp::GreaterThan),
    ("sign", MathOp::Sign),
    ("compare", MathOp::Compare),
    ("smooth_min", MathOp::SmoothMin),
    ("smooth_max", MathOp::SmoothMax),
    ("round", MathOp::Round),
    ("floor", MathOp::Floor),
    ("ceil", MathOp::Ceil),
    ("truncate", MathOp::Truncate),
    ("fraction", MathOp::Fraction),
    ("modulo", MathOp::Modulo),
    ("floored_modulo", MathOp::FlooredModulo),
    ("wrap", MathOp::Wrap),
    ("snap", MathOp::Snap),
    ("pingpong", MathOp::PingPong),
    ("sine", MathOp::Sine),
    ("cosine", MathOp::Cosine),
    ("tangent", MathOp::Tangent),
    ("arcsine", MathOp::ArcSine),
    ("arccosine", MathOp::ArcCosine),
    ("arctangent", MathOp::ArcTangent),
    ("arctan2", MathOp::ArcTan2),
    ("sinh", MathOp::Sinh),
    ("cosh", MathOp::Cosh),
    ("tanh", MathOp::Tanh),
    ("radians", MathOp::Radians),
    ("degrees", MathOp::Degrees),
];
const VEC_OPS: &[(&str, VecOp)] = &[
    ("add", VecOp::Add),
    ("subtract", VecOp::Subtract),
    ("multiply", VecOp::Multiply),
    ("divide", VecOp::Divide),
    ("multiply_add", VecOp::MultiplyAdd),
    ("cross", VecOp::Cross),
    ("project", VecOp::Project),
    ("reflect", VecOp::Reflect),
    ("refract", VecOp::Refract),
    ("faceforward", VecOp::Faceforward),
    ("dot", VecOp::Dot),
    ("distance", VecOp::Distance),
    ("length", VecOp::Length),
    ("scale", VecOp::Scale),
    ("normalize", VecOp::Normalize),
    ("absolute", VecOp::Absolute),
    ("power", VecOp::Power),
    ("sign", VecOp::Sign),
    ("minimum", VecOp::Minimum),
    ("maximum", VecOp::Maximum),
    ("floor", VecOp::Floor),
    ("ceil", VecOp::Ceil),
    ("fraction", VecOp::Fraction),
    ("modulo", VecOp::Modulo),
    ("wrap", VecOp::Wrap),
    ("snap", VecOp::Snap),
    ("round", VecOp::Round),
    ("sine", VecOp::Sine),
    ("cosine", VecOp::Cosine),
    ("tangent", VecOp::Tangent),
];
const MAP_INTERPS: &[(&str, MapInterp)] = &[
    ("linear", MapInterp::Linear),
    ("stepped", MapInterp::Stepped),
    ("smoothstep", MapInterp::SmoothStep),
    ("smootherstep", MapInterp::SmootherStep),
];
const MAP_TYPES: &[(&str, bool)] = &[("float", false), ("vector", true)];

fn name_of<T: PartialEq + Copy>(t: T, table: &[(&'static str, T)]) -> &'static str {
    table
        .iter()
        .find(|(_, x)| *x == t)
        .map(|(n, _)| *n)
        .unwrap_or("?")
}

/// Parse one `comp` line; `prev` supplies the default `in=` (the previous node).
pub fn parse_comp(line: &str, prev: &Graph) -> Result<Node> {
    let mut toks = line.split_whitespace();
    toks.next(); // "comp"
    let usage = "comp <name> <op> key=value ... (ops: glare blur filter mix exposure bright_contrast hsv color_balance curves lens ellipse_mask box_mask alpha_over math vector_math map_range vignette grain flare dirt halation anamorphic)";
    let name = toks
        .next()
        .ok_or_else(|| bad("comp: missing name", usage))?;
    if !is_ident(name) || name == "render" {
        return Err(bad(
            format!("comp name '{name}' is not an identifier"),
            "e.g. comp glow glare type=bloom",
        ));
    }
    let op = toks
        .next()
        .ok_or_else(|| bad(format!("comp {name}: missing op"), usage))?;
    let mut kv: Vec<(&str, &str)> = Vec::new();
    for t in toks {
        let (k, v) = t
            .split_once('=')
            .ok_or_else(|| bad(format!("comp {name}: '{t}' is not key=value"), usage))?;
        if kv.iter().any(|(k2, _)| *k2 == k) {
            return Err(bad(
                format!("comp {name}: '{k}' given twice"),
                "give each key once",
            ));
        }
        kv.push((k, v));
    }
    let default_in = prev
        .nodes
        .last()
        .map_or(Src::Render, |n| Src::Node(n.name.clone()));
    let mut used = vec![false; kv.len()];
    let mut known: Vec<String> = vec![];
    let mut get = |k: &str| -> Option<&str> {
        if !known.iter().any(|x| x == k) {
            known.push(k.to_string());
        }
        let i = kv.iter().position(|(k2, _)| *k2 == k)?;
        used[i] = true;
        Some(kv[i].1)
    };
    macro_rules! opt {
        ($k:expr, $f:expr, $d:expr) => {
            match get($k) {
                Some(v) => $f($k, v)?,
                None => $d,
            }
        };
    }
    // an earlier node may have the name of a layer
    let src = |k: &str, v: &str| match src(k, v)? {
        Src::Node(n) if n == "colour" && !prev.nodes.iter().any(|m| m.name == n) => Ok(Src::Layer("color".into())),
        Src::Node(n) if is_layer(&n) && !prev.nodes.iter().any(|m| m.name == n) => Ok(Src::Layer(n)),
        s => Ok(s),
    };
    let input = opt!("in", src, default_in.clone());
    let op = match op {
        // halation and anamorphic are glare nodes with other defaults
        "glare" | "halation" | "anamorphic" => {
            let d = match op {
                "halation" => look::halation(),
                "anamorphic" => look::anamorphic(),
                _ => Glare::default(),
            };
            let kind = opt!("type", |k, v| pick(k, v, GLARE_KINDS), d.kind);
            Op::Glare {
                input,
                glare: Glare {
                    kind,
                    quality: opt!("quality", |k, v| pick(k, v, QUALITIES), d.quality),
                    threshold: opt!("threshold", num, d.threshold),
                    smoothness: opt!("smooth", num, d.smoothness),
                    clamp: opt!("clamp", boolean, d.clamp),
                    maximum: opt!("max", num, d.maximum),
                    strength: opt!("strength", num, d.strength),
                    saturation: opt!("sat", num, d.saturation),
                    tint: opt!("tint", v3, d.tint),
                    size: opt!("size", num, d.size),
                    streaks: opt!("streaks", int, d.streaks),
                    angle: opt!("angle", num, d.angle.to_degrees()).to_radians(),
                    iterations: opt!("iterations", int, d.iterations),
                    fade: opt!("fade", num, d.fade),
                    color_modulation: opt!("colmod", num, d.color_modulation),
                    diagonal: opt!("diagonal", boolean, d.diagonal),
                },
            }
        }
        "blur" => Op::Blur {
            input,
            size: opt!("size", v2, [0.0, 0.0]),
            kernel: opt!("type", |k, v| pick(k, v, BLUR_KERNELS), BlurKernel::Gauss),
            extend: opt!("extend", boolean, false),
        },
        "filter" => Op::Filter {
            input,
            kind: opt!("type", |k, v| pick(k, v, FILTERS), FilterKind::Soften),
            fac: opt!("fac", src, Src::Value(1.0)),
        },
        "mix" => Op::Mix {
            a: input,
            b: opt!("b", src, Src::Value(0.0)),
            fac: opt!("fac", src, Src::Value(0.5)),
            blend: opt!("blend", |k, v| pick(k, v, BLENDS), Blend::Mix),
            clamp_fac: opt!("clamp_fac", boolean, true),
            clamp_result: opt!("clamp", boolean, false),
        },
        "exposure" => Op::Exposure {
            input,
            ev: opt!("ev", num, 0.0),
        },
        "bright_contrast" => Op::BrightContrast {
            input,
            bright: opt!("bright", num, 0.0),
            contrast: opt!("contrast", num, 0.0),
        },
        "hsv" => Op::Hsv {
            input,
            hue: opt!("hue", num, 0.5),
            sat: opt!("sat", num, 1.0),
            val: opt!("val", num, 1.0),
            fac: opt!("fac", src, Src::Value(1.0)),
        },
        "color_balance" => {
            let mode = get("mode").unwrap_or("lgg");
            let balance = match mode {
                "lgg" => Balance::Lgg {
                    lift: opt!("lift", num, 0.0),
                    lift_color: opt!("lift_color", v3, [1.0; 3]),
                    gamma: opt!("gamma", num, 1.0),
                    gamma_color: opt!("gamma_color", v3, [1.0; 3]),
                    gain: opt!("gain", num, 1.0),
                    gain_color: opt!("gain_color", v3, [1.0; 3]),
                },
                "cdl" => Balance::Cdl {
                    offset: opt!("offset", num, 0.0),
                    offset_color: opt!("offset_color", v3, [0.0; 3]),
                    power: opt!("power", num, 1.0),
                    power_color: opt!("power_color", v3, [1.0; 3]),
                    slope: opt!("slope", num, 1.0),
                    slope_color: opt!("slope_color", v3, [1.0; 3]),
                },
                "whitepoint" => Balance::WhitePoint {
                    in_temp: opt!("in_temp", num, 6500.0),
                    in_tint: opt!("in_tint", num, 10.0),
                    out_temp: opt!("out_temp", num, 6500.0),
                    out_tint: opt!("out_tint", num, 10.0),
                },
                _ => {
                    return Err(bad(
                        format!("mode={mode}: unknown"),
                        "mode=lgg|cdl|whitepoint",
                    ))
                }
            };
            Op::ColorBalance {
                input,
                balance,
                fac: opt!("fac", src, Src::Value(1.0)),
            }
        }
        "curves" => {
            let d = Curves::default();
            Op::Curves {
                input,
                curves: Curves {
                    c: opt!("c", points, d.c),
                    r: opt!("r", points, d.r),
                    g: opt!("g", points, d.g),
                    b: opt!("b", points, d.b),
                    black: opt!("black", v3, d.black),
                    white: opt!("white", v3, d.white),
                    film_like: opt!("film_like", boolean, d.film_like),
                    extrapolate: opt!("extrapolate", boolean, d.extrapolate),
                    natural: opt!(
                        "interp",
                        |k, v| match v {
                            "natural" => Ok(true),
                            "blender" => Ok(false),
                            _ => Err(bad(format!("{k}={v}"), "interp=blender|natural")),
                        },
                        d.natural
                    ),
                },
                fac: opt!("fac", src, Src::Value(1.0)),
            }
        }
        "lens" => Op::Lens {
            input,
            kind: opt!("type", |k, v| pick(k, v, LENS_KINDS), LensKind::Radial),
            distortion: opt!("distort", num, 0.0),
            dispersion: opt!("dispersion", num, 0.0),
            fit: opt!("fit", boolean, false),
        },
        "ellipse_mask" | "box_mask" => Op::Mask {
            mask: opt!("mask", src, Src::Value(0.0)),
            value: opt!("value", src, Src::Value(1.0)),
            shape: if op == "box_mask" {
                MaskShape::Box
            } else {
                MaskShape::Ellipse
            },
            op: opt!("op", |k, v| pick(k, v, MASK_OPS), MaskOp::Add),
            pos: opt!("pos", v2, [0.5, 0.5]),
            size: opt!("size", v2, [0.2, 0.1]),
            rot: opt!("rot", num, 0.0).to_radians(),
        },
        "alpha_over" => Op::AlphaOver {
            bg: opt!("bg", src, input),
            fg: opt!("fg", src, Src::Color([1.0; 4])),
            fac: opt!("fac", src, Src::Value(1.0)),
            mode: opt!("mode", |k, v| pick(k, v, ALPHA_MODES), AlphaMode::Over),
            straight: opt!("straight", boolean, false),
        },
        "math" => Op::Math {
            a: input,
            b: opt!("b", src, Src::Value(0.5)),
            c: opt!("c", src, Src::Value(0.5)),
            op: opt!("op", |k, v| pick(k, v, MATH_OPS), MathOp::Add),
            clamp: opt!("clamp", boolean, false),
        },
        "vector_math" => Op::VectorMath {
            a: input,
            b: opt!("b", src, Src::Value(0.0)),
            c: opt!("c", src, Src::Value(0.0)),
            scale: opt!("scale", src, Src::Value(1.0)),
            op: opt!("op", |k, v| pick(k, v, VEC_OPS), VecOp::Add),
        },
        "vignette" => {
            let d = Vignette::default();
            Op::Vignette {
                input,
                vignette: Vignette {
                    amount: opt!("amount", num, d.amount),
                    size: opt!("size", num, d.size),
                    soft: opt!("soft", num, d.soft),
                },
            }
        }
        "grain" => {
            let d = Grain::default();
            Op::Grain {
                input,
                grain: Grain {
                    amount: opt!("amount", num, d.amount),
                    size: opt!("size", num, d.size),
                    color: opt!("color", num, d.color),
                    seed: opt!("seed", int, d.seed),
                },
            }
        }
        "flare" => {
            let d = Flare::default();
            Op::Flare {
                input,
                flare: Flare {
                    strength: opt!("strength", num, d.strength),
                    size: opt!("size", num, d.size),
                    tint: opt!("tint", v3, d.tint),
                    light: get("light").map(str::to_string),
                    at: match get("at") {
                        Some(v) => Some(v2("at", v)?),
                        None => None,
                    },
                },
            }
        }
        "dirt" => {
            let d = Dirt::default();
            Op::Dirt {
                input,
                dirt: Dirt {
                    threshold: opt!("threshold", num, d.threshold),
                    strength: opt!("strength", num, d.strength),
                    size: opt!("size", num, d.size),
                    scale: opt!("scale", num, d.scale),
                    seed: opt!("seed", int, d.seed),
                },
            }
        }
        "map_range" => {
            let d = MapRange::default();
            Op::MapRange {
                input,
                map: MapRange {
                    vector: opt!("type", |k, v| pick(k, v, MAP_TYPES), d.vector),
                    interp: opt!("interp", |k, v| pick(k, v, MAP_INTERPS), d.interp),
                    from_min: opt!("from_min", v3, d.from_min),
                    from_max: opt!("from_max", v3, d.from_max),
                    to_min: opt!("to_min", v3, d.to_min),
                    to_max: opt!("to_max", v3, d.to_max),
                    steps: opt!("steps", v3, d.steps),
                    clamp: opt!("clamp", boolean, d.clamp),
                },
            }
        }
        _ => return Err(bad(format!("comp {name}: unknown op '{op}'"), usage)),
    };
    if let Some(i) = used.iter().position(|u| !u) {
        return Err(bad(
            format!(
                "comp {name}: unknown key '{}' for {}",
                kv[i].0,
                op.keyword()
            ),
            format!("valid: {}", known.join(" ")),
        ));
    }
    let node = Node {
        name: name.to_string(),
        op,
    };
    let mut g = prev.clone();
    g.nodes.push(node.clone());
    g.validate()?;
    Ok(node)
}

fn fmt_f(x: f32) -> String {
    let s = format!("{x}");
    if s.contains('e') {
        format!("{x:.6}")
    } else {
        s
    }
}

fn fmt_src(s: &Src) -> String {
    match s {
        Src::Render => "render".into(),
        Src::Node(n) | Src::Layer(n) => n.clone(),
        Src::Value(v) => fmt_f(*v),
        Src::Color(c) => c.iter().map(|x| fmt_f(*x)).collect::<Vec<_>>().join(","),
    }
}

fn fmt_v(v: &[f32]) -> String {
    v.iter().map(|x| fmt_f(*x)).collect::<Vec<_>>().join(",")
}

fn fmt_pts(p: &[[f32; 2]]) -> String {
    p.iter()
        .map(|[x, y]| format!("{}:{}", fmt_f(*x), fmt_f(*y)))
        .collect::<Vec<_>>()
        .join(",")
}

/// Print one node as a `comp` line (every key explicit).
pub fn print_comp(n: &Node) -> String {
    let mut kv: Vec<(String, String)> = Vec::new();
    let mut put = |k: &str, v: String| kv.push((k.to_string(), v));
    match &n.op {
        Op::Glare { input, glare: g } => {
            put("in", fmt_src(input));
            put("type", name_of(g.kind, GLARE_KINDS).into());
            put("quality", name_of(g.quality, QUALITIES).into());
            put("threshold", fmt_f(g.threshold));
            put("smooth", fmt_f(g.smoothness));
            put("clamp", g.clamp.to_string());
            put("max", fmt_f(g.maximum));
            put("strength", fmt_f(g.strength));
            put("sat", fmt_f(g.saturation));
            put("tint", fmt_v(&g.tint));
            put("size", fmt_f(g.size));
            put("streaks", g.streaks.to_string());
            put("angle", fmt_f(g.angle.to_degrees()));
            put("iterations", g.iterations.to_string());
            put("fade", fmt_f(g.fade));
            put("colmod", fmt_f(g.color_modulation));
            put("diagonal", g.diagonal.to_string());
        }
        Op::Blur {
            input,
            size,
            kernel,
            extend,
        } => {
            put("in", fmt_src(input));
            put("size", fmt_v(size));
            put("type", name_of(*kernel, BLUR_KERNELS).into());
            put("extend", extend.to_string());
        }
        Op::Filter { input, kind, fac } => {
            put("in", fmt_src(input));
            put("type", name_of(*kind, FILTERS).into());
            put("fac", fmt_src(fac));
        }
        Op::Mix {
            a,
            b,
            fac,
            blend,
            clamp_fac,
            clamp_result,
        } => {
            put("in", fmt_src(a));
            put("b", fmt_src(b));
            put("fac", fmt_src(fac));
            put("blend", name_of(*blend, BLENDS).into());
            put("clamp_fac", clamp_fac.to_string());
            put("clamp", clamp_result.to_string());
        }
        Op::Exposure { input, ev } => {
            put("in", fmt_src(input));
            put("ev", fmt_f(*ev));
        }
        Op::BrightContrast {
            input,
            bright,
            contrast,
        } => {
            put("in", fmt_src(input));
            put("bright", fmt_f(*bright));
            put("contrast", fmt_f(*contrast));
        }
        Op::Hsv {
            input,
            hue,
            sat,
            val,
            fac,
        } => {
            put("in", fmt_src(input));
            put("hue", fmt_f(*hue));
            put("sat", fmt_f(*sat));
            put("val", fmt_f(*val));
            put("fac", fmt_src(fac));
        }
        Op::ColorBalance {
            input,
            balance,
            fac,
        } => {
            put("in", fmt_src(input));
            match balance {
                Balance::Lgg {
                    lift,
                    lift_color,
                    gamma,
                    gamma_color,
                    gain,
                    gain_color,
                } => {
                    put("mode", "lgg".into());
                    put("lift", fmt_f(*lift));
                    put("lift_color", fmt_v(lift_color));
                    put("gamma", fmt_f(*gamma));
                    put("gamma_color", fmt_v(gamma_color));
                    put("gain", fmt_f(*gain));
                    put("gain_color", fmt_v(gain_color));
                }
                Balance::Cdl {
                    offset,
                    offset_color,
                    power,
                    power_color,
                    slope,
                    slope_color,
                } => {
                    put("mode", "cdl".into());
                    put("offset", fmt_f(*offset));
                    put("offset_color", fmt_v(offset_color));
                    put("power", fmt_f(*power));
                    put("power_color", fmt_v(power_color));
                    put("slope", fmt_f(*slope));
                    put("slope_color", fmt_v(slope_color));
                }
                Balance::WhitePoint {
                    in_temp,
                    in_tint,
                    out_temp,
                    out_tint,
                } => {
                    put("mode", "whitepoint".into());
                    put("in_temp", fmt_f(*in_temp));
                    put("in_tint", fmt_f(*in_tint));
                    put("out_temp", fmt_f(*out_temp));
                    put("out_tint", fmt_f(*out_tint));
                }
            }
            put("fac", fmt_src(fac));
        }
        Op::Curves { input, curves, fac } => {
            put("in", fmt_src(input));
            put("c", fmt_pts(&curves.c));
            put("r", fmt_pts(&curves.r));
            put("g", fmt_pts(&curves.g));
            put("b", fmt_pts(&curves.b));
            put("black", fmt_v(&curves.black));
            put("white", fmt_v(&curves.white));
            put("film_like", curves.film_like.to_string());
            put("extrapolate", curves.extrapolate.to_string());
            if curves.natural {
                put("interp", "natural".into());
            }
            put("fac", fmt_src(fac));
        }
        Op::Lens {
            input,
            kind,
            distortion,
            dispersion,
            fit,
        } => {
            put("in", fmt_src(input));
            put("type", name_of(*kind, LENS_KINDS).into());
            put("distort", fmt_f(*distortion));
            put("dispersion", fmt_f(*dispersion));
            put("fit", fit.to_string());
        }
        Op::Mask {
            mask,
            value,
            op,
            pos,
            size,
            rot,
            ..
        } => {
            put("mask", fmt_src(mask));
            put("value", fmt_src(value));
            put("op", name_of(*op, MASK_OPS).into());
            put("pos", fmt_v(pos));
            put("size", fmt_v(size));
            put("rot", fmt_f(rot.to_degrees()));
        }
        Op::AlphaOver {
            bg,
            fg,
            fac,
            mode,
            straight,
        } => {
            put("bg", fmt_src(bg));
            put("fg", fmt_src(fg));
            put("fac", fmt_src(fac));
            put("mode", name_of(*mode, ALPHA_MODES).into());
            put("straight", straight.to_string());
        }
        Op::Math { a, b, c, op, clamp } => {
            put("in", fmt_src(a));
            put("b", fmt_src(b));
            put("c", fmt_src(c));
            put("op", name_of(*op, MATH_OPS).into());
            put("clamp", clamp.to_string());
        }
        Op::VectorMath { a, b, c, scale, op } => {
            put("in", fmt_src(a));
            put("b", fmt_src(b));
            put("c", fmt_src(c));
            put("scale", fmt_src(scale));
            put("op", name_of(*op, VEC_OPS).into());
        }
        Op::Vignette { input, vignette: v } => {
            put("in", fmt_src(input));
            put("amount", fmt_f(v.amount));
            put("size", fmt_f(v.size));
            put("soft", fmt_f(v.soft));
        }
        Op::Grain { input, grain: g } => {
            put("in", fmt_src(input));
            put("amount", fmt_f(g.amount));
            put("size", fmt_f(g.size));
            put("color", fmt_f(g.color));
            put("seed", g.seed.to_string());
        }
        Op::Flare { input, flare: f } => {
            put("in", fmt_src(input));
            put("strength", fmt_f(f.strength));
            put("size", fmt_f(f.size));
            put("tint", fmt_v(&f.tint));
            if let Some(l) = &f.light {
                put("light", l.clone());
            }
            if let Some(a) = &f.at {
                put("at", fmt_v(a));
            }
        }
        Op::Dirt { input, dirt: d } => {
            put("in", fmt_src(input));
            put("threshold", fmt_f(d.threshold));
            put("strength", fmt_f(d.strength));
            put("size", fmt_f(d.size));
            put("scale", fmt_f(d.scale));
            put("seed", d.seed.to_string());
        }
        Op::MapRange { input, map } => {
            put("in", fmt_src(input));
            put("type", name_of(map.vector, MAP_TYPES).into());
            put("interp", name_of(map.interp, MAP_INTERPS).into());
            put("from_min", fmt_v(&map.from_min));
            put("from_max", fmt_v(&map.from_max));
            put("to_min", fmt_v(&map.to_min));
            put("to_max", fmt_v(&map.to_max));
            put("steps", fmt_v(&map.steps));
            put("clamp", map.clamp.to_string());
        }
    }
    let mut s = format!("comp {} {}", n.name, n.op.keyword());
    for (k, v) in kv {
        s.push_str(&format!(" {k}={v}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_defaults_to_previous() {
        let g = Graph::parse(
            "scene x\ncomp e exposure ev=1\ncomp glow glare type=bloom quality=high strength=0.8 size=0.6\n",
        )
        .unwrap();
        assert_eq!(g.nodes.len(), 2);
        match &g.nodes[1].op {
            Op::Glare { input, glare } => {
                assert_eq!(input, &Src::Node("e".into()));
                assert_eq!(glare.kind, GlareKind::Bloom);
                assert_eq!(glare.quality, Quality::High);
                assert_eq!(glare.strength, 0.8);
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn round_trip() {
        let text = "comp a filter type=sobel\n\
                    comp b mix in=render b=a fac=0.3 blend=multiply\n\
                    comp c curves c=0:0,0.5:0.6,1:1 black=0.01\n\
                    comp d color_balance mode=cdl slope=1.1 offset_color=0.01,0,0\n\
                    comp m ellipse_mask pos=0.5,0.5 size=0.6,0.4 rot=15\n\
                    comp e alpha_over bg=d fg=0,0,0,0.5 fac=m\n\
                    comp f lens distort=0.05 dispersion=0.02\n\
                    comp g blur size=4,2 type=tent\n\
                    comp h glare type=streaks streaks=6 angle=30\n\
                    comp i vector_math in=a op=length\n\
                    comp j map_range in=i from_max=0.5 interp=smoothstep\n\
                    comp k math in=j b=i op=smooth_min c=0.2 clamp=true\n\
                    comp l map_range in=render type=vector to_min=1,0,0 steps=3,4,5 interp=stepped\n\
                    comp w1 vignette amount=0.5\n\
                    comp w2 grain seed=3\n\
                    comp w3 flare light=Sun tint=1,0.5,0.2\n\
                    comp w4 flare at=0.2,0.8\n\
                    comp w5 dirt scale=2\n\
                    comp w6 halation size=0.2\n\
                    comp w7 anamorphic\n";
        let g = Graph::parse(text).unwrap();
        let g2 = Graph::parse(&g.print()).unwrap();
        assert_eq!(g, g2);
    }

    #[test]
    fn errors() {
        let e = Graph::parse("comp a glare type=nope").unwrap_err();
        assert!(e.msg.contains("type=nope"), "{e}");
        let e = Graph::parse("comp a exposure in=zz").unwrap_err();
        assert_eq!(e.code, "E_COMP_REF");
        let e = Graph::parse("comp a exposure ev=1 bogus=2").unwrap_err();
        assert!(e.msg.contains("bogus"), "{e}");
        let e = Graph::parse("comp a math op=nope").unwrap_err();
        assert!(e.msg.contains("op=nope"), "{e}");
        let e = Graph::parse("comp a exposure\ncomp a exposure").unwrap_err();
        assert_eq!(e.code, "E_COMP_NAME");
    }
}

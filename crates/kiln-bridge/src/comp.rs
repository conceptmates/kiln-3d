//! `comp` lines for Blender: the kiln-comp graph as a node spec `kiln_rt.comp_graph` builds into the
//! scene's compositor tree, with the Render Layers image as `render`.
//!
//! The spec is the parity harness format (`crates/kiln-comp/parity/cases.py`, checked against
//! Blender 5.3 at SSIM >= 0.99999): `{"nodes": [[bl_idname, {input: value}, {prop: value},
//! {input: src}]], "out": output identifier}`; a src is `"render"` or `[node index, output
//! identifier]`, an input key is a socket identifier or name.

use kiln_comp::ir::{
    AlphaMode, Balance, Blend, BlurKernel, FilterKind, LensKind, MapInterp, MaskOp, MaskShape,
};
use kiln_comp::{GlareKind, Graph, Kind, Op, Src};
use serde_json::{json, Map, Value};

/// UpperCamel enum names as Blender's UPPER_SNAKE identifiers.
fn snake(debug: &str) -> String {
    let mut s = String::new();
    for (i, ch) in debug.chars().enumerate() {
        if ch.is_ascii_uppercase() && i > 0 {
            s.push('_');
        }
        s.push(ch.to_ascii_uppercase());
    }
    s
}

fn math_op(op: kiln_comp::MathOp) -> String {
    use kiln_comp::MathOp as M;
    match op {
        M::Truncate => "TRUNC".into(),
        M::Fraction => "FRACT".into(),
        M::PingPong => "PINGPONG".into(),
        o => snake(&format!("{o:?}")).replace("ARC_", "ARC"),
    }
}

fn vec_op(op: kiln_comp::VecOp) -> String {
    use kiln_comp::VecOp as V;
    match op {
        V::Cross => "CROSS_PRODUCT".into(),
        V::Dot => "DOT_PRODUCT".into(),
        o => snake(&format!("{o:?}")),
    }
}

/// The output socket a node's consumers read.
fn out_ident(op: &Op) -> &'static str {
    match op {
        Op::Mix { .. } | Op::Vignette { .. } | Op::Grain { .. } | Op::Flare { .. } | Op::Dirt { .. } => "Result_Color",
        Op::Mask { .. } => "Mask",
        Op::Math { .. } => "Value",
        Op::VectorMath { op, .. } if op.is_scalar() => "Value",
        Op::VectorMath { .. } => "Vector",
        Op::MapRange { map, .. } if map.vector => "Vector",
        Op::MapRange { .. } => "Result",
        _ => "Image",
    }
}

fn c4(c: [f32; 3]) -> Value {
    json!([c[0], c[1], c[2], 1.0])
}

struct Spec<'a> {
    g: &'a Graph,
    /// The Blender node that gives each graph node's output.
    ends: &'a [usize],
    ins: Map<String, Value>,
    props: Map<String, Value>,
    links: Map<String, Value>,
}

impl Spec<'_> {
    /// Input `sock` (of socket kind `k`) from `src`: a link, or a constant.
    fn src(&mut self, sock: &str, k: Kind, src: &Src) {
        let lum = |c: &[f32; 4]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        match src {
            Src::Render => {
                self.links.insert(sock.into(), json!("render"));
            }
            Src::Node(n) => {
                if let Some(i) = self.g.nodes.iter().position(|x| &x.name == n) {
                    let o = out_ident(&self.g.nodes[i].op);
                    self.links.insert(sock.into(), json!([self.ends[i], o]));
                }
            }
            Src::Layer(l) => {
                self.links.insert(sock.into(), json!(format!("layer:{l}")));
            }
            Src::Value(v) => {
                let v = match k {
                    Kind::Color => json!([v, v, v, 1.0]),
                    Kind::Vector => json!([v, v, v]),
                    Kind::Float => json!(v),
                };
                self.ins.insert(sock.into(), v);
            }
            Src::Color(c) => {
                let v = match k {
                    Kind::Color => json!(c),
                    Kind::Vector => json!([c[0], c[1], c[2]]),
                    Kind::Float => json!(lum(c)),
                };
                self.ins.insert(sock.into(), v);
            }
        }
    }
    fn set(&mut self, sock: &str, v: Value) {
        self.ins.insert(sock.into(), v);
    }
    fn prop(&mut self, k: &str, v: Value) {
        self.props.insert(k.into(), v);
    }
}

fn curve(pts: &[[f32; 2]]) -> Value {
    json!(pts.iter().map(|p| json!([p[0], p[1]])).collect::<Vec<_>>())
}

/// The node spec of `g` for `kiln_rt.comp_graph`.
///
/// ```
/// let g = kiln_comp::Graph::parse("comp g glare type=bloom quality=high strength=0.5\ncomp l vector_math in=render op=length\ncomp m mix in=g b=0,0,0,1 fac=l").unwrap();
/// let s = kiln_bridge::comp::spec(&g);
/// assert_eq!(s["nodes"][0][0], "CompositorNodeGlare");
/// assert_eq!(s["nodes"][0][1]["Strength"], 0.5);
/// assert_eq!(s["nodes"][1][2]["operation"], "LENGTH");
/// assert_eq!(s["nodes"][2][3]["Factor_Float"], serde_json::json!([1, "Value"]));
/// assert_eq!(s["nodes"][2][3]["A_Color"], serde_json::json!([0, "Image"]));
/// assert_eq!(s["out"], "Result_Color");
/// let g = kiln_comp::Graph::parse("comp up exposure in=render ev=1\ncomp out mix in=render b=up fac=mask:Chair").unwrap();
/// assert_eq!(kiln_bridge::comp::spec(&g)["nodes"][1][3]["Factor_Float"], "layer:mask:Chair");
/// ```
pub fn spec(g: &Graph) -> Value {
    let mut nodes = vec![];
    let mut flares = vec![];
    let mut ends = vec![];
    for n in &g.nodes {
        let mut s = Spec {
            g,
            ends: &ends,
            ins: Map::new(),
            props: Map::new(),
            links: Map::new(),
        };
        let t = match &n.op {
            Op::Vignette { input, .. }
            | Op::Grain { input, .. }
            | Op::Flare { input, .. }
            | Op::Dirt { input, .. } => {
                s.src("Image", Kind::Color, input);
                let image = s.links.remove("Image").unwrap_or(json!("render"));
                lens_look(&n.op, image, &mut nodes, &mut flares);
                ends.push(nodes.len() - 1);
                continue;
            }
            Op::Glare { input, glare: gl } => {
                s.src("Image", Kind::Color, input);
                let ty = match gl.kind {
                    GlareKind::Bloom => "Bloom",
                    GlareKind::Streaks => "Streaks",
                    GlareKind::Ghosts => "Ghosts",
                    GlareKind::SimpleStar => "Simple Star",
                    GlareKind::FogGlow => "Fog Glow",
                };
                s.set("Type", json!(ty));
                s.set("Quality", json!(format!("{:?}", gl.quality)));
                s.set("Highlights Threshold", json!(gl.threshold));
                s.set("Highlights Smoothness", json!(gl.smoothness));
                s.set("Clamp Highlights", json!(gl.clamp));
                s.set("Maximum Highlights", json!(gl.maximum));
                s.set("Strength", json!(gl.strength));
                s.set("Saturation", json!(gl.saturation));
                s.set("Tint", c4(gl.tint));
                s.set("Size", json!(gl.size));
                s.set("Streaks", json!(gl.streaks));
                s.set("Streaks Angle", json!(gl.angle));
                s.set("Iterations", json!(gl.iterations));
                s.set("Fade", json!(gl.fade));
                s.set("Color Modulation", json!(gl.color_modulation));
                s.set("Diagonal Star", json!(gl.diagonal));
                "CompositorNodeGlare"
            }
            Op::Blur {
                input,
                size,
                kernel,
                extend,
            } => {
                s.src("Image", Kind::Color, input);
                let ty = match kernel {
                    BlurKernel::Box => "Flat",
                    BlurKernel::Tent => "Tent",
                    BlurKernel::Quad => "Quadratic",
                    BlurKernel::Cubic => "Cubic",
                    BlurKernel::Catrom => "Catrom",
                    BlurKernel::Gauss => "Gaussian",
                    BlurKernel::Fast => "Fast Gaussian",
                    BlurKernel::Mitch => "Mitch",
                };
                s.set("Type", json!(ty));
                s.set("Size", json!(size));
                s.set("Extend Bounds", json!(extend));
                "CompositorNodeBlur"
            }
            Op::Filter { input, kind, fac } => {
                s.src("Image", Kind::Color, input);
                s.src("Fac", Kind::Float, fac);
                let ty = match kind {
                    FilterKind::Soften => "Soften",
                    FilterKind::Sharpen => "Box Sharpen",
                    FilterKind::SharpenDiamond => "Diamond Sharpen",
                    FilterKind::Laplace => "Laplace",
                    FilterKind::Sobel => "Sobel",
                    FilterKind::Prewitt => "Prewitt",
                    FilterKind::Kirsch => "Kirsch",
                    FilterKind::Shadow => "Shadow",
                };
                s.set("Type", json!(ty));
                "CompositorNodeFilter"
            }
            Op::Mix {
                a,
                b,
                fac,
                blend,
                clamp_fac,
                clamp_result,
            } => {
                s.src("A_Color", Kind::Color, a);
                s.src("B_Color", Kind::Color, b);
                s.src("Factor_Float", Kind::Float, fac);
                s.prop("data_type", json!("RGBA"));
                let bt = match blend {
                    Blend::Mix => "MIX".to_string(),
                    b => snake(&format!("{b:?}")),
                };
                s.prop("blend_type", json!(bt));
                s.prop("clamp_factor", json!(clamp_fac));
                s.prop("clamp_result", json!(clamp_result));
                "ShaderNodeMix"
            }
            Op::Exposure { input, ev } => {
                s.src("Image", Kind::Color, input);
                s.set("Exposure", json!(ev));
                "CompositorNodeExposure"
            }
            Op::BrightContrast {
                input,
                bright,
                contrast,
            } => {
                s.src("Image", Kind::Color, input);
                s.set("Bright", json!(bright));
                s.set("Contrast", json!(contrast));
                "CompositorNodeBrightContrast"
            }
            Op::Hsv {
                input,
                hue,
                sat,
                val,
                fac,
            } => {
                s.src("Image", Kind::Color, input);
                s.src("Fac", Kind::Float, fac);
                s.set("Hue", json!(hue));
                s.set("Saturation", json!(sat));
                s.set("Value", json!(val));
                "CompositorNodeHueSat"
            }
            Op::ColorBalance {
                input,
                balance,
                fac,
            } => {
                s.src("Image", Kind::Color, input);
                s.src("Fac", Kind::Float, fac);
                match balance {
                    Balance::Lgg {
                        lift,
                        lift_color,
                        gamma,
                        gamma_color,
                        gain,
                        gain_color,
                    } => {
                        s.set("Type", json!("Lift/Gamma/Gain"));
                        s.set("Base Lift", json!(lift));
                        s.set("Color Lift", c4(*lift_color));
                        s.set("Base Gamma", json!(gamma));
                        s.set("Color Gamma", c4(*gamma_color));
                        s.set("Base Gain", json!(gain));
                        s.set("Color Gain", c4(*gain_color));
                    }
                    Balance::Cdl {
                        offset,
                        offset_color,
                        power,
                        power_color,
                        slope,
                        slope_color,
                    } => {
                        s.set("Type", json!("Offset/Power/Slope (ASC-CDL)"));
                        s.set("Base Offset", json!(offset));
                        s.set("Color Offset", c4(*offset_color));
                        s.set("Base Power", json!(power));
                        s.set("Color Power", c4(*power_color));
                        s.set("Base Slope", json!(slope));
                        s.set("Color Slope", c4(*slope_color));
                    }
                    Balance::WhitePoint {
                        in_temp,
                        in_tint,
                        out_temp,
                        out_tint,
                    } => {
                        s.set("Type", json!("White Point"));
                        s.set("Input Temperature", json!(in_temp));
                        s.set("Input Tint", json!(in_tint));
                        s.set("Output Temperature", json!(out_temp));
                        s.set("Output Tint", json!(out_tint));
                    }
                }
                "CompositorNodeColorBalance"
            }
            Op::Curves { input, curves, fac } => {
                s.src("Image", Kind::Color, input);
                s.src("Fac", Kind::Float, fac);
                s.set("Black Level", c4(curves.black));
                s.set("White Level", c4(curves.white));
                // mapping.curves[0..3] = r, g, b, combined; Blender has no natural spline, so
                // `interp=natural` goes over as that spline sampled at 33 points
                let pts = |p: &Vec<[f32; 2]>| {
                    if !curves.natural {
                        return p.clone();
                    }
                    let t = kiln_comp::curves::CurveTable::natural(p);
                    (0..=32)
                        .map(|i| {
                            let x = i as f32 / 32.0;
                            [x, t.eval(false, x)]
                        })
                        .collect()
                };
                s.prop(
                    "curves",
                    json!({"0": curve(&pts(&curves.r)), "1": curve(&pts(&curves.g)), "2": curve(&pts(&curves.b)), "3": curve(&pts(&curves.c))}),
                );
                if curves.film_like {
                    s.prop("tone", json!("FILMLIKE"));
                }
                s.prop(
                    "extend",
                    json!(if curves.extrapolate {
                        "EXTRAPOLATED"
                    } else {
                        "HORIZONTAL"
                    }),
                );
                "CompositorNodeCurveRGB"
            }
            Op::Lens {
                input,
                kind,
                distortion,
                dispersion,
                fit,
            } => {
                s.src("Image", Kind::Color, input);
                let ty = match kind {
                    LensKind::Radial => "Radial",
                    LensKind::Horizontal => "Horizontal",
                };
                s.set("Type", json!(ty));
                s.set("Distortion", json!(distortion));
                s.set("Dispersion", json!(dispersion));
                s.set("Fit", json!(fit));
                "CompositorNodeLensdist"
            }
            Op::Mask {
                mask,
                value,
                shape,
                op,
                pos,
                size,
                rot,
            } => {
                s.src("Mask", Kind::Float, mask);
                s.src("Value", Kind::Float, value);
                let o = match op {
                    MaskOp::Add => "Add",
                    MaskOp::Subtract => "Subtract",
                    MaskOp::Multiply => "Multiply",
                    MaskOp::Not => "Not",
                };
                s.set("Operation", json!(o));
                s.set("Position", json!(pos));
                s.set("Size", json!(size));
                s.set("Rotation", json!(rot));
                match shape {
                    MaskShape::Ellipse => "CompositorNodeEllipseMask",
                    MaskShape::Box => "CompositorNodeBoxMask",
                }
            }
            Op::AlphaOver {
                bg,
                fg,
                fac,
                mode,
                straight,
            } => {
                s.src("Background", Kind::Color, bg);
                s.src("Foreground", Kind::Color, fg);
                s.src("Fac", Kind::Float, fac);
                let ty = match mode {
                    AlphaMode::Over => "Over",
                    AlphaMode::Disjoint => "Disjoint Over",
                    AlphaMode::Conjoint => "Conjoint Over",
                };
                s.set("Type", json!(ty));
                s.set("Straight Alpha", json!(straight));
                "CompositorNodeAlphaOver"
            }
            Op::Math { a, b, c, op, clamp } => {
                s.src("Value", Kind::Float, a);
                s.src("Value_001", Kind::Float, b);
                s.src("Value_002", Kind::Float, c);
                s.prop("operation", json!(math_op(*op)));
                s.prop("use_clamp", json!(clamp));
                "ShaderNodeMath"
            }
            Op::VectorMath { a, b, c, scale, op } => {
                s.src("Vector", Kind::Vector, a);
                s.src("Vector_001", Kind::Vector, b);
                s.src("Vector_002", Kind::Vector, c);
                s.src("Scale", Kind::Float, scale);
                s.prop("operation", json!(vec_op(*op)));
                "ShaderNodeVectorMath"
            }
            Op::MapRange { input, map } => {
                let interp = match map.interp {
                    MapInterp::Linear => "LINEAR",
                    MapInterp::Stepped => "STEPPED",
                    MapInterp::SmoothStep => "SMOOTHSTEP",
                    MapInterp::SmootherStep => "SMOOTHERSTEP",
                };
                s.prop("interpolation_type", json!(interp));
                s.prop("clamp", json!(map.clamp));
                if map.vector {
                    s.src("Vector", Kind::Vector, input);
                    s.prop("data_type", json!("FLOAT_VECTOR"));
                    s.set("From_Min_FLOAT3", json!(map.from_min));
                    s.set("From_Max_FLOAT3", json!(map.from_max));
                    s.set("To_Min_FLOAT3", json!(map.to_min));
                    s.set("To_Max_FLOAT3", json!(map.to_max));
                    s.set("Steps_FLOAT3", json!(map.steps));
                } else {
                    s.src("Value", Kind::Float, input);
                    s.prop("data_type", json!("FLOAT"));
                    s.set("From Min", json!(map.from_min[0]));
                    s.set("From Max", json!(map.from_max[0]));
                    s.set("To Min", json!(map.to_min[0]));
                    s.set("To Max", json!(map.to_max[0]));
                    s.set("Steps", json!(map.steps[0]));
                }
                "ShaderNodeMapRange"
            }
        };
        nodes.push(json!([t, s.ins, s.props, s.links]));
        ends.push(nodes.len() - 1);
    }
    let out = g.nodes.last().map(|n| out_ident(&n.op)).unwrap_or("Image");
    json!({"nodes": nodes, "out": out, "flares": flares})
}

/// The lens look nodes out of Blender's own nodes, the same formulas as kiln-comp's `look.wgsl`. The last node is a Mix.
/// A flare's light goes to `flares`: kiln_rt keys its place and colour on every frame.
fn lens_look(op: &Op, image: Value, nodes: &mut Vec<Value>, flares: &mut Vec<Value>) {
    use kiln_comp::look::{GHOSTS, GLOW};
    let mut add = |t: &str, ins: Value, props: Value, links: Value| {
        nodes.push(json!([t, ins, props, links]));
        nodes.len() - 1
    };
    const VM: &str = "ShaderNodeVectorMath";
    const MA: &str = "ShaderNodeMath";
    let mix = |blend: &str| json!({"data_type": "RGBA", "blend_type": blend});
    let step = json!({"data_type": "FLOAT", "interpolation_type": "SMOOTHSTEP"});
    // noise at `scale` cells per Uniform unit, `depth` (a link or a number) deep
    macro_rules! noise {
        ($uv:expr, $scale:expr, $depth:expr, $detail:expr, $rough:expr) => {{
            let (mut ins, mut links) = (json!({}), json!({}));
            if $depth.is_number() { ins["Z"] = $depth } else { links["Z"] = $depth }
            let z = add("ShaderNodeCombineXYZ", ins, json!({}), links);
            let v = add(VM, json!({"Vector_001": [$scale, $scale, 0.0]}), json!({"operation": "MULTIPLY_ADD"}),
                json!({"Vector": [$uv, "Uniform"], "Vector_002": [z, "Vector"]}));
            add("ShaderNodeTexNoise", json!({"Scale": 1.0, "Detail": $detail, "Roughness": $rough, "Lacunarity": 2.0}),
                json!({"noise_dimensions": "3D"}), json!({"Vector": [v, "Vector"]}))
        }};
    }
    let uv = add("CompositorNodeImageCoordinates", json!({}), json!({}), json!({"Image": image}));
    let (blend, b) = match op {
        Op::Vignette { vignette: v, .. } => {
            let c = std::f32::consts::SQRT_2;
            let p = add(VM, json!({"Vector_001": [2.0, 2.0, 0.0], "Vector_002": [-1.0, -1.0, 0.0]}),
                json!({"operation": "MULTIPLY_ADD"}), json!({"Vector": [uv, "Normalized"]}));
            let d = add(VM, json!({}), json!({"operation": "LENGTH"}), json!({"Vector": [p, "Vector"]}));
            let r = add("ShaderNodeMapRange",
                json!({"From Min": v.size * c, "From Max": (v.size + v.soft.max(1e-3)) * c, "To Min": 1.0, "To Max": 1.0 - v.amount}),
                step, json!({"Value": [d, "Value"]}));
            ("MULTIPLY", json!([r, "Result"]))
        }
        Op::Grain { grain: g, .. } => {
            let t = add("CompositorNodeSceneTime", json!({}), json!({}), json!({}));
            let z = add(MA, json!({"Value_001": 2.0, "Value_002": g.depth()}), json!({"operation": "MULTIPLY_ADD"}),
                json!({"Value": [t, "Frame"]}));
            let n = noise!(uv, g.scale(), json!([z, "Value"]), 1.0, 0.6);
            let c = add("ShaderNodeMix", json!({"Factor_Float": g.color.clamp(0.0, 1.0)}), mix("MIX"),
                json!({"A_Color": [n, "Fac"], "B_Color": [n, "Color"]}));
            let e = add(VM, json!({"Vector_001": ([2.0 * g.amount; 3]), "Vector_002": ([-g.amount; 3])}),
                json!({"operation": "MULTIPLY_ADD"}), json!({"Vector": [c, "Result_Color"]}));
            let f = add(VM, json!({"Vector": ([2.0; 3])}), json!({"operation": "POWER"}), json!({"Vector_001": [e, "Vector"]}));
            ("MULTIPLY", json!([f, "Vector"]))
        }
        Op::Flare { flare: f, .. } => {
            let at = add("ShaderNodeCombineXYZ", json!({}), json!({}), json!({}));
            let light = add("ShaderNodeCombineXYZ", json!({}), json!({}), json!({}));
            let gain = f.tint.map(|t| t * f.strength);
            flares.push(json!({"at_node": at, "light_node": light, "gain": gain, "light": f.light, "at": f.at}));
            let mut acc = Value::Null;
            for (i, (k, r, weight, tint)) in
                std::iter::once((1.0, GLOW, 1.0, [1.0; 3])).chain(GHOSTS).enumerate()
            {
                let c = add(VM, json!({"Scale": k}), json!({"operation": "SCALE"}), json!({"Vector": [at, "Vector"]}));
                let d = add(VM, json!({}), json!({"operation": "DISTANCE"}), json!({"Vector": [uv, "Uniform"], "Vector_001": [c, "Vector"]}));
                let q = add(MA, json!({"Value_001": r * f.size}), json!({"operation": "DIVIDE"}), json!({"Value": [d, "Value"]}));
                let q2 = add(MA, json!({"Value_001": 2.0}), json!({"operation": "POWER"}), json!({"Value": [q, "Value"]}));
                let v = if i == 0 {
                    let g = add(MA, json!({"Value_001": 1.0}), json!({"operation": "ADD"}), json!({"Value": [q2, "Value"]}));
                    add(MA, json!({"Value_001": -2.0}), json!({"operation": "POWER"}), json!({"Value": [g, "Value"]}))
                } else {
                    let e = add("ShaderNodeMapRange", json!({"From Min": 0.8, "From Max": 1.0, "To Min": 1.0, "To Max": 0.0}),
                        step.clone(), json!({"Value": [q, "Value"]}));
                    let g = add(MA, json!({"Value_001": 0.6, "Value_002": 0.4}), json!({"operation": "MULTIPLY_ADD"}),
                        json!({"Value": [q2, "Value"]}));
                    add(MA, json!({}), json!({"operation": "MULTIPLY"}), json!({"Value": [g, "Value"], "Value_001": [e, "Result"]}))
                };
                let mut links = json!({"Vector_001": [v, "Value"]});
                if !acc.is_null() {
                    links["Vector_002"] = acc;
                }
                let a = add(VM, json!({"Vector": tint.map(|t| t * weight)}), json!({"operation": "MULTIPLY_ADD"}), links);
                acc = json!([a, "Vector"]);
            }
            let c = add(VM, json!({}), json!({"operation": "MULTIPLY"}), json!({"Vector": acc, "Vector_001": [light, "Vector"]}));
            ("ADD", json!([c, "Vector"]))
        }
        Op::Dirt { dirt: d, .. } => {
            let g = d.glare();
            let [s0, s1, z] = d.noise();
            let glare = add("CompositorNodeGlare",
                json!({"Type": "Bloom", "Quality": "High", "Highlights Threshold": g.threshold, "Highlights Smoothness": g.smoothness, "Strength": g.strength, "Size": g.size}),
                json!({}), json!({"Image": image}));
            let mut mark = |s: f32, detail: f32, rough: f32, from: f32, to: f32, k: f32| {
                let n = noise!(uv, s, json!(z), detail, rough);
                add("ShaderNodeMapRange", json!({"From Min": from, "From Max": to, "To Min": 0.0, "To Max": k}),
                    step.clone(), json!({"Value": [n, "Fac"]}))
            };
            let a = mark(s0, 2.0, 0.6, 0.45, 0.7, 0.6);
            let b = mark(s1, 0.0, 0.5, 0.64, 0.74, 1.2);
            let c = add(MA, json!({}), json!({"operation": "ADD"}), json!({"Value": [a, "Result"], "Value_001": [b, "Result"]}));
            let c = add(MA, json!({"Value_001": 0.1}), json!({"operation": "ADD"}), json!({"Value": [c, "Value"]}));
            let m = add("ShaderNodeMix", json!({"Factor_Float": 1.0}), mix("MULTIPLY"), json!({"A_Color": [glare, "Glare"], "B_Color": [c, "Value"]}));
            ("ADD", json!([m, "Result_Color"]))
        }
        _ => return,
    };
    add("ShaderNodeMix", json!({"Factor_Float": 1.0}), mix(blend), json!({"A_Color": image, "B_Color": b}));
}

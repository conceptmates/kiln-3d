//! Material node graphs: an IR [`Material`] becomes the node graph Blender 5.3.1's glTF importer
//! builds for the same glTF material (`io_import_scene_gltf2/blender/imp/pbrMetallicRoughness.py`,
//! `KHR_materials_unlit.py`, `texture.py`), plus Kiln's NPR graphs (toon ramp, outline ink) as the
//! Phase 0 scene builders made them. One graph feeds both the bpy compiler (kiln-bridge native
//! materials) and the Cycles XML writer, so both backends shade alike.
use kiln_ir::*;

/// A socket default value.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    F(f32),
    Rgba([f32; 4]),
    V3([f32; 3]),
}

/// Blender socket address: by name, or by index where names repeat (Math, Mix, Mix Shader).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bl {
    N(&'static str),
    I(usize),
}

/// A socket: Blender address and Cycles socket name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sock {
    pub bl: Bl,
    pub cy: &'static str,
}

const fn s(name: &'static str, cy: &'static str) -> Sock {
    Sock {
        bl: Bl::N(name),
        cy,
    }
}
const fn si(i: usize, cy: &'static str) -> Sock {
    Sock { bl: Bl::I(i), cy }
}

/// Socket table.
pub mod sk {
    use super::{s, si, Sock};
    pub const SURFACE: Sock = s("Surface", "surface");
    pub const BASE: Sock = s("Base Color", "base_color");
    pub const METAL: Sock = s("Metallic", "metallic");
    pub const ROUGH: Sock = s("Roughness", "roughness");
    pub const IOR: Sock = s("IOR", "ior");
    pub const ALPHA: Sock = s("Alpha", "alpha");
    pub const NORMAL: Sock = s("Normal", "normal");
    pub const SPEC: Sock = s("Specular IOR Level", "specular_ior_level");
    pub const SPEC_TINT: Sock = s("Specular Tint", "specular_tint");
    pub const ANISO: Sock = s("Anisotropic", "anisotropic");
    pub const ANISO_ROT: Sock = s("Anisotropic Rotation", "anisotropic_rotation");
    pub const TRANS: Sock = s("Transmission Weight", "transmission_weight");
    pub const COAT: Sock = s("Coat Weight", "coat_weight");
    pub const COAT_ROUGH: Sock = s("Coat Roughness", "coat_roughness");
    pub const COAT_NORMAL: Sock = s("Coat Normal", "coat_normal");
    pub const EMIT: Sock = s("Emission Color", "emission_color");
    pub const EMIT_STR: Sock = s("Emission Strength", "emission_strength");
    pub const SSS_W: Sock = s("Subsurface Weight", "subsurface_weight");
    pub const SSS_RADIUS: Sock = s("Subsurface Radius", "subsurface_radius");
    pub const SSS_SCALE: Sock = s("Subsurface Scale", "subsurface_scale");
    pub const SSS_G: Sock = s("Subsurface Anisotropy", "subsurface_anisotropy");
    pub const COAT_IOR: Sock = s("Coat IOR", "coat_ior");
    pub const COAT_TINT: Sock = s("Coat Tint", "coat_tint");
    pub const SHEEN: Sock = s("Sheen Weight", "sheen_weight");
    pub const SHEEN_ROUGH: Sock = s("Sheen Roughness", "sheen_roughness");
    pub const SHEEN_TINT: Sock = s("Sheen Tint", "sheen_tint");
    pub const FILM: Sock = s("Thin Film Thickness", "thin_film_thickness");
    pub const FILM_IOR: Sock = s("Thin Film IOR", "thin_film_ior");
    pub const MATTE_ROUGH: Sock = s("Diffuse Roughness", "diffuse_roughness");
    pub const BSDF: Sock = s("BSDF", "BSDF");
    pub const VECTOR: Sock = s("Vector", "vector");
    pub const COLOR: Sock = s("Color", "color");
    pub const IMG_ALPHA: Sock = s("Alpha", "alpha");
    pub const UV: Sock = s("UV", "UV");
    pub const LOCATION: Sock = s("Location", "location");
    pub const ROTATION: Sock = s("Rotation", "rotation");
    pub const SCALE: Sock = s("Scale", "scale");
    pub const RED: Sock = si(0, "r");
    pub const GREEN: Sock = si(1, "g");
    pub const BLUE: Sock = si(2, "b");
    pub const V1: Sock = si(0, "value1");
    pub const V2: Sock = si(1, "value2");
    pub const VALUE: Sock = si(0, "value");
    pub const FAC: Sock = si(0, "fac");
    pub const MIX_A: Sock = si(6, "a");
    pub const MIX_B: Sock = si(7, "b");
    pub const MIX_OUT: Sock = si(2, "result");
    pub const STRENGTH: Sock = s("Strength", "strength");
    pub const NORMAL_OUT: Sock = s("Normal", "normal");
    /// Bevel node output: Blender calls it "Normal", Cycles registers it as `bevel`
    /// (`SOCKET_OUT_NORMAL(bevel, "Normal")`, scene/shader_nodes.cpp); Cycles XML matches that name.
    pub const BEVEL_OUT: Sock = s("Normal", "bevel");
    pub const RADIUS: Sock = s("Radius", "radius");
    pub const EMISSION: Sock = s("Emission", "emission");
    pub const SH1: Sock = si(1, "closure1");
    pub const SH2: Sock = si(2, "closure2");
    pub const SHADER: Sock = s("Shader", "closure");
    pub const CAMERA_RAY: Sock = s("Is Camera Ray", "is_camera_ray");
    pub const SHADOW_RAY: Sock = s("Is Shadow Ray", "is_shadow_ray");
    pub const SINGULAR_RAY: Sock = s("Is Singular Ray", "is_singular_ray");
    pub const BACKFACING: Sock = s("Backfacing", "backfacing");
    pub const FRESNEL: Sock = s("Fresnel", "fresnel");
    pub const RAMP_FAC: Sock = s("Fac", "fac");
    pub const S2R_IN: Sock = s("Shader", "closure");
    pub const BLEND: Sock = s("Blend", "blend");
    pub const FACING: Sock = s("Facing", "facing");
    pub const TRANSL_NORMAL: Sock = s("Normal", "normal");
}

/// An image texture's source: an asset image (`file.glb#img:Name`), whether it holds data
/// (non-colour), and its sampler (wrap, filter).
#[derive(Clone, Debug, PartialEq)]
pub struct ImgRef {
    pub src: AssetRef,
    pub data: bool,
    pub wrap: Wrap,
    pub filter: Filter,
}

impl ImgRef {
    /// Blender Image Texture `extension` / Cycles `extension` names for the wrap mode.
    ///
    /// ```
    /// use kiln_cycles::graph::ImgRef;
    /// use kiln_ir::{AssetRef, Filter, Wrap};
    /// let r = ImgRef { src: AssetRef::parse("a.glb"), data: false, wrap: Wrap::Clamp, filter: Filter::Nearest };
    /// assert_eq!(r.extension(), ("EXTEND", "extend"));
    /// assert_eq!(r.interpolation(), ("Closest", "closest"));
    /// ```
    pub fn extension(&self) -> (&'static str, &'static str) {
        match self.wrap {
            Wrap::Repeat => ("REPEAT", "periodic"),
            Wrap::Clamp => ("EXTEND", "extend"),
            Wrap::Mirror => ("MIRROR", "mirror"),
        }
    }

    /// Blender / Cycles `interpolation` names for the filter.
    pub fn interpolation(&self) -> (&'static str, &'static str) {
        match self.filter {
            Filter::Linear => ("Linear", "linear"),
            Filter::Nearest => ("Closest", "closest"),
        }
    }
}

/// Node kinds (Blender `bl_idname` / Cycles node type in [`Kind::bl`] / [`Kind::cy`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Output,
    Principled,
    Image(ImgRef),
    UvMap(u32),
    /// `ShaderNodeVertexColor` on the mesh's render colour attribute.
    VertexColor,
    Mapping,
    SepColor,
    /// Blender `operation` enum (`MULTIPLY`, `SUBTRACT`, `LESS_THAN`, ...).
    Math(&'static str),
    /// `ShaderNodeMix`, RGBA, MULTIPLY.
    MixMul,
    /// `ShaderNodeMix`, RGBA, ADD.
    MixAdd,
    /// `ShaderNodeLayerWeight` (Fresnel / Facing).
    LayerWeight,
    NormalMap(u32),
    Emission,
    Transparent,
    /// `ShaderNodeBsdfTranslucent` (`mat translucency=`).
    Translucent,
    MixShader,
    LightPath,
    /// `ShaderNodeNewGeometry`.
    Geometry,
    Diffuse,
    ShaderToRgb,
    Ramp(RampInterp, Vec<Stop>),
    /// `ShaderNodeBevel` (render-time bevel; Cycles only, EEVEE passes the normal through).
    Bevel,
    /// A node of a material graph (`mat X { ... }`): `bl_idname` and properties. Blender only.
    Raw(&'static str, Vec<(&'static str, crate::matgraph::Prop)>),
}

/// Samples of the Bevel node (`mat bevel=`): Blender's default is 4; 8 keeps 1-spp noise down.
pub const BEVEL_SAMPLES: i32 = 8;

impl Kind {
    /// Blender node `bl_idname`.
    ///
    /// ```
    /// assert_eq!(kiln_cycles::graph::Kind::MixMul.bl(), "ShaderNodeMix");
    /// ```
    pub fn bl(&self) -> &'static str {
        match self {
            Kind::Output => "ShaderNodeOutputMaterial",
            Kind::Principled => "ShaderNodeBsdfPrincipled",
            Kind::Image(_) => "ShaderNodeTexImage",
            Kind::UvMap(_) => "ShaderNodeUVMap",
            Kind::VertexColor => "ShaderNodeVertexColor",
            Kind::Mapping => "ShaderNodeMapping",
            Kind::SepColor => "ShaderNodeSeparateColor",
            Kind::Math(_) => "ShaderNodeMath",
            Kind::MixMul | Kind::MixAdd => "ShaderNodeMix",
            Kind::LayerWeight => "ShaderNodeLayerWeight",
            Kind::NormalMap(_) => "ShaderNodeNormalMap",
            Kind::Emission => "ShaderNodeEmission",
            Kind::Transparent => "ShaderNodeBsdfTransparent",
            Kind::Translucent => "ShaderNodeBsdfTranslucent",
            Kind::MixShader => "ShaderNodeMixShader",
            Kind::LightPath => "ShaderNodeLightPath",
            Kind::Geometry => "ShaderNodeNewGeometry",
            Kind::Diffuse => "ShaderNodeBsdfDiffuse",
            Kind::ShaderToRgb => "ShaderNodeShaderToRGB",
            Kind::Ramp(..) => "ShaderNodeValToRGB",
            Kind::Bevel => "ShaderNodeBevel",
            Kind::Raw(id, _) => id,
        }
    }

    /// Cycles node type name (`None`: no Cycles equivalent).
    ///
    /// ```
    /// assert_eq!(kiln_cycles::graph::Kind::ShaderToRgb.cy(), None);
    /// ```
    pub fn cy(&self) -> Option<&'static str> {
        Some(match self {
            Kind::Output => "output",
            Kind::Principled => "principled_bsdf",
            Kind::Image(_) => "image_texture",
            Kind::UvMap(_) => "uvmap",
            Kind::VertexColor => "attribute",
            Kind::Mapping => "mapping",
            Kind::SepColor => "separate_color",
            Kind::Math(_) => "math",
            Kind::MixMul | Kind::MixAdd => "mix_color",
            Kind::LayerWeight => "layer_weight",
            Kind::NormalMap(_) => "normal_map",
            Kind::Emission => "emission",
            Kind::Transparent => "transparent_bsdf",
            Kind::Translucent => "translucent_bsdf",
            Kind::MixShader => "mix_closure",
            Kind::LightPath => "light_path",
            Kind::Geometry => "geometry",
            Kind::Diffuse => "diffuse_bsdf",
            Kind::Ramp(..) => "rgb_ramp",
            Kind::Bevel => "bevel",
            Kind::ShaderToRgb | Kind::Raw(..) => return None,
        })
    }
}

/// A node with its explicit input values.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub key: String,
    pub kind: Kind,
    pub inputs: Vec<(Sock, Val)>,
}

/// A link `from.out -> to.inp`.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub from: String,
    pub out: Sock,
    pub to: String,
    pub inp: Sock,
}

/// A material graph plus the Blender material settings the importer sets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    /// Backface culling (`use_backface_culling`).
    pub cull: bool,
    /// EEVEE `surface_render_method = BLENDED`.
    pub blend: bool,
    /// EEVEE `use_raytrace_refraction`.
    pub refract: bool,
    /// Viewport `diffuse_color`.
    pub viewport: Option<[f32; 4]>,
    /// UV sets the graph reads (0 = default).
    pub uv_sets: Vec<u32>,
    /// Features a Cycles-only backend cannot reproduce (EEVEE-only nodes).
    pub eevee_only: Vec<String>,
    /// The surface is transparent to shadow rays (outline ink, unlit): EEVEE needs
    /// `use_transparent_shadow` to evaluate that in its shadow maps.
    pub shadowless: bool,
}

pub(crate) type Pin = (String, Sock);

/// Where a material graph (`mat X { ... }`) reads and writes in the plain graph.
#[derive(Default)]
pub(crate) struct Hooks {
    /// The Principled BSDF, if the material has one.
    pub bsdf: Option<String>,
    /// The base colour: on the Principled, the Translucent it comes through to, or the Emission of unlit, toon and ink.
    pub base: Vec<Pin>,
    pub alpha: Option<Pin>,
    /// The material's own alpha before `alpha=mask` cuts it.
    pub own_alpha: Option<Pin>,
    pub normal: Vec<Pin>,
}

struct B<'a> {
    g: Graph,
    m: &'a Material,
    h: Hooks,
    /// The material graph sets or reads the alpha: the pin gets it uncut, `matgraph::add` applies `alpha=`.
    raw_alpha: bool,
}

impl B<'_> {
    fn add(&mut self, kind: Kind, inputs: Vec<(Sock, Val)>) -> String {
        let key = format!("n{}", self.g.nodes.len());
        if let Kind::ShaderToRgb = kind {
            self.g.eevee_only.push("Shader to RGB (toon)".into());
        }
        self.g.nodes.push(Node {
            key: key.clone(),
            kind,
            inputs,
        });
        key
    }
    fn link(&mut self, from: &str, out: Sock, to: &Pin) {
        self.g.links.push(Link {
            from: from.into(),
            out,
            to: to.0.clone(),
            inp: to.1,
        });
    }
    fn set(&mut self, pin: &Pin, v: Val) {
        let n = self.g.nodes.iter_mut().find(|n| n.key == pin.0).unwrap();
        n.inputs.retain(|(s, _)| *s != pin.1);
        n.inputs.push((pin.1, v));
    }
    fn uv(&mut self, uv: u32) {
        if !self.g.uv_sets.contains(&uv) {
            self.g.uv_sets.push(uv);
        }
    }

    /// `texture()`: Image Texture (+ Mapping for KHR_texture_transform, + UV Map when needed).
    fn texture(&mut self, t: &Tex, data: bool, color: Option<Pin>, alpha: Option<Pin>) {
        let img = self.add(
            Kind::Image(ImgRef {
                src: t.src.clone(),
                data,
                wrap: t.wrap,
                filter: t.filter,
            }),
            vec![],
        );
        if let Some(p) = color {
            self.link(&img, sk::COLOR, &p);
        }
        if let Some(p) = alpha {
            self.link(&img, sk::IMG_ALPHA, &p);
        }
        let mut target: Pin = (img, sk::VECTOR);
        let mut needs_uv = false;
        if let Some(x) = &t.xf {
            let (o, r, sc) = (x.offset, x.rotation, x.scale);
            let map = self.add(
                Kind::Mapping,
                vec![
                    (
                        sk::LOCATION,
                        Val::V3([o[0] + sc[1] * r.sin(), 1.0 - o[1] - sc[1] * r.cos(), 0.0]),
                    ),
                    (sk::ROTATION, Val::V3([0.0, 0.0, r])),
                    (sk::SCALE, Val::V3([sc[0], sc[1], 1.0])),
                ],
            );
            self.link(&map, sk::VECTOR, &target);
            target = (map, sk::VECTOR);
            needs_uv = true;
        }
        self.uv(t.uv);
        if t.uv != 0 || needs_uv {
            let uv = self.add(Kind::UvMap(t.uv), vec![]);
            self.link(&uv, sk::UV, &target);
        }
    }

    /// `scalar_factor_and_texture()`; channel 0..2 = R/G/B of a data texture, 4 = alpha.
    fn scalar(&mut self, mut target: Pin, factor: f32, slot: TexSlot, channel: usize) {
        let Some(t) = self.m.tex(slot).cloned() else {
            self.set(&target, Val::F(factor));
            return;
        };
        if factor != 1.0 {
            let n = self.add(Kind::Math("MULTIPLY"), vec![(sk::V2, Val::F(factor))]);
            self.link(&n, sk::VALUE, &target);
            target = (n, sk::V1);
        }
        if channel != 4 {
            let sep = self.add(Kind::SepColor, vec![]);
            let out = [sk::RED, sk::GREEN, sk::BLUE][channel];
            self.link(&sep, out, &target);
            self.texture(&t, true, Some((sep, sk::COLOR)), None);
        } else {
            self.texture(&t, false, None, Some(target));
        }
    }

    /// `color_factor_and_texture()`.
    fn color(&mut self, mut target: Pin, factor: [f32; 3], slot: TexSlot) {
        let Some(t) = self.m.tex(slot).cloned() else {
            self.set(&target, Val::Rgba([factor[0], factor[1], factor[2], 1.0]));
            return;
        };
        if factor != [1.0; 3] {
            let n = self.add(
                Kind::MixMul,
                vec![
                    (sk::FAC, Val::F(1.0)),
                    (sk::MIX_B, Val::Rgba([factor[0], factor[1], factor[2], 1.0])),
                ],
            );
            self.link(&n, sk::MIX_OUT, &target);
            target = (n, sk::MIX_A);
        }
        self.texture(&t, false, Some(target), None);
    }

    /// `normal_map()`.
    fn normal_map(&mut self, target: Pin, slot: TexSlot, scale: f32) {
        let Some(t) = self.m.tex(slot).cloned() else {
            return;
        };
        let nm = self.add(Kind::NormalMap(t.uv), vec![(sk::STRENGTH, Val::F(scale))]);
        self.link(&nm, sk::NORMAL_OUT, &target);
        self.uv(t.uv);
        self.texture(&t, true, Some((nm, sk::COLOR)), None);
    }

    /// `mat vcol=true`: a multiply by the mesh's vertex colours in front of `pin`; the pin that takes the rest.
    fn vertex_color(&mut self, pin: Pin) -> Pin {
        if !self.m.vertex_color {
            return pin;
        }
        let n = self.add(Kind::MixMul, vec![(sk::FAC, Val::F(1.0))]);
        self.link(&n, sk::MIX_OUT, &pin);
        let vc = self.add(Kind::VertexColor, vec![]);
        self.link(&vc, sk::COLOR, &(n.clone(), sk::MIX_B));
        (n, sk::MIX_A)
    }

    /// `base_color()`, times the vertex colours with `vcol=true`.
    fn base_color(&mut self, color: Pin, alpha: Option<Pin>) {
        let m = self.m;
        let mode = if self.raw_alpha { AlphaMode::Blend } else { m.alpha };
        let color = self.vertex_color(color);
        let cf = [m.base[0], m.base[1], m.base[2]];
        let af = m.base[3];
        let Some(t) = m.tex(TexSlot::Base).cloned() else {
            self.set(&color, Val::Rgba([cf[0], cf[1], cf[2], 1.0]));
            if let Some(a) = alpha {
                let v = match mode {
                    AlphaMode::Opaque => 1.0,
                    AlphaMode::Mask => {
                        if af >= m.cutoff {
                            1.0
                        } else {
                            0.0
                        }
                    }
                    AlphaMode::Blend => af,
                };
                self.set(&a, Val::F(v));
            }
            return;
        };
        let mut alpha = alpha;
        if mode == AlphaMode::Opaque {
            if let Some(a) = &alpha {
                self.set(a, Val::F(1.0));
            }
            alpha = None;
        }
        if mode == AlphaMode::Mask {
            if let Some(a) = alpha.clone() {
                if m.cutoff == 0.0 {
                    self.set(&a, Val::F(1.0));
                    alpha = None;
                } else if m.cutoff > 1.0 {
                    self.set(&a, Val::F(0.0));
                    alpha = None;
                } else {
                    let sub = self.add(Kind::Math("SUBTRACT"), vec![(sk::V1, Val::F(1.0))]);
                    self.link(&sub, sk::VALUE, &a);
                    let lt = self.add(Kind::Math("LESS_THAN"), vec![(sk::V2, Val::F(m.cutoff))]);
                    self.link(&lt, sk::VALUE, &(sub, sk::V2));
                    alpha = Some((lt, sk::V1));
                }
            }
        }
        let mut color = color;
        if cf != [1.0; 3] {
            let n = self.add(
                Kind::MixMul,
                vec![
                    (sk::FAC, Val::F(1.0)),
                    (sk::MIX_B, Val::Rgba([cf[0], cf[1], cf[2], 1.0])),
                ],
            );
            self.link(&n, sk::MIX_OUT, &color);
            color = (n, sk::MIX_A);
        }
        if af != 1.0 {
            if let Some(a) = alpha.clone() {
                let n = self.add(Kind::Math("MULTIPLY"), vec![(sk::V2, Val::F(af))]);
                self.link(&n, sk::VALUE, &a);
                alpha = Some((n, sk::V1));
            }
        }
        self.texture(&t, false, Some(color), alpha);
    }
}

/// Is `m` used as an outline ink anywhere in the scene?
///
/// ```
/// let s = kiln_ir::Scene::new("s");
/// assert!(!kiln_cycles::graph::is_ink(&s, kiln_ir::Id(1)));
/// ```
pub fn is_ink(s: &Scene, m: Id) -> bool {
    s.objects.iter().any(|o| match &o.kind {
        ObjKind::Mesh(mi) => mi.outline.as_ref().is_some_and(|ol| ol.ink == Some(m)),
        _ => false,
    })
}

/// Build the node graph of material `m` (see the module docs for which graph).
///
/// ```
/// let s = kiln_ir::Scene::new("s");
/// let m = kiln_ir::Material::new(kiln_ir::Id(1), "red");
/// let g = kiln_cycles::graph::material(&s, &m);
/// assert_eq!(g.nodes.len(), 2); // Principled + Output
/// assert!(!g.cull && !g.blend);
/// ```
pub fn material(s: &Scene, m: &Material) -> Graph {
    let (mut g, h) = plain(s, m);
    crate::matgraph::add(&mut g, &h, m);
    g
}

/// The node graph without the material's own graph.
fn plain(s: &Scene, m: &Material) -> (Graph, Hooks) {
    let mut b = B {
        g: Graph::default(),
        m,
        h: Hooks::default(),
        raw_alpha: m.graph.as_ref().is_some_and(|g| g.out("alpha").is_some() || g.nodes.iter().any(|n| n.kind == "mat_alpha")),
    };
    b.g.cull = m.cull;
    b.g.blend = m.alpha == AlphaMode::Blend;
    let rgb = [m.base[0], m.base[1], m.base[2]];
    if m.tex(TexSlot::Base).is_none() {
        b.g.viewport = Some(m.base);
    }
    let ramp = m
        .toon
        .and_then(|r| s.ramps.iter().find(|x| x.id == r))
        .cloned();
    if let Some(r) = ramp {
        // Phase 0 toon: Diffuse -> Shader to RGB -> ramp -> x base colour -> Emission
        let out = b.add(Kind::Output, vec![]);
        // stops are light levels; a ramp spans 0..1, so stops past 1 scale the diffuse down
        let top = r.stops.iter().fold(1.0f32, |a, s| a.max(s.pos));
        let dif = if top > 1.0 {
            let g = 0.8 / top;
            b.add(Kind::Diffuse, vec![(sk::COLOR, Val::Rgba([g, g, g, 1.0]))])
        } else {
            b.add(Kind::Diffuse, vec![])
        };
        let s2r = b.add(Kind::ShaderToRgb, vec![]);
        let mut stops = r.stops.clone();
        for s in &mut stops {
            s.pos /= top;
        }
        let rmp = b.add(Kind::Ramp(r.interp, stops), vec![]);
        let mul = b.add(
            Kind::MixMul,
            vec![
                (sk::FAC, Val::F(1.0)),
                (sk::MIX_B, Val::Rgba([rgb[0], rgb[1], rgb[2], 1.0])),
            ],
        );
        let em = b.add(Kind::Emission, vec![(sk::STRENGTH, Val::F(1.0))]);
        b.link(&dif, sk::BSDF, &(s2r.clone(), sk::S2R_IN));
        b.link(&s2r, sk::COLOR, &(rmp.clone(), sk::RAMP_FAC));
        let lit = b.vertex_color((mul.clone(), sk::MIX_A));
        b.link(&rmp, sk::COLOR, &lit);
        if m.rim > 0.0 {
            // rim: silhouette band (facing ratio above 1 - rim) brightened
            let lw = b.add(Kind::LayerWeight, vec![(sk::BLEND, Val::F(0.5))]);
            let gt = b.add(
                Kind::Math("GREATER_THAN"),
                vec![(sk::V2, Val::F(1.0 - m.rim.min(1.0)))],
            );
            let add = b.add(
                Kind::MixAdd,
                vec![(sk::MIX_B, Val::Rgba([0.5, 0.5, 0.5, 1.0]))],
            );
            b.link(&lw, sk::FACING, &(gt.clone(), sk::V1));
            b.link(&gt, sk::VALUE, &(add.clone(), sk::FAC));
            b.link(&mul, sk::MIX_OUT, &(add.clone(), sk::MIX_A));
            b.link(&add, sk::MIX_OUT, &(em.clone(), sk::COLOR));
        } else {
            b.link(&mul, sk::MIX_OUT, &(em.clone(), sk::COLOR));
        }
        b.link(&em, sk::EMISSION, &(out, sk::SURFACE));
        b.g.viewport = Some([rgb[0], rgb[1], rgb[2], 1.0]);
        b.h.base = vec![(mul, sk::MIX_B)];
        return (b.g, b.h);
    }
    if is_ink(s, m.id) {
        // ink: emission of the ink colour for camera rays (it occludes like the builder's hull),
        // transparent to every other ray: the hull never shadows its own object, and bounce rays
        // leaving the object pass through it to the world, as in EEVEE and Kiln's renderers
        // (jolteon k61). Before, only shadow rays passed, so Cycles lit inked objects darker.
        let out = b.add(Kind::Output, vec![]);
        let em = b.add(
            Kind::Emission,
            vec![(sk::COLOR, Val::Rgba([rgb[0], rgb[1], rgb[2], 1.0]))],
        );
        let lp = b.add(Kind::LightPath, vec![]);
        let tr = b.add(Kind::Transparent, vec![]);
        let mix = b.add(Kind::MixShader, vec![]);
        b.link(&lp, sk::CAMERA_RAY, &(mix.clone(), sk::FAC));
        b.link(&tr, sk::BSDF, &(mix.clone(), sk::SH1));
        b.link(&em, sk::EMISSION, &(mix.clone(), sk::SH2));
        b.link(&mix, sk::SHADER, &(out, sk::SURFACE));
        b.g.viewport = Some([rgb[0], rgb[1], rgb[2], 1.0]);
        b.g.shadowless = true;
        b.h.base = vec![(em, sk::COLOR)];
        return (b.g, b.h);
    }
    if m.unlit {
        // KHR_materials_unlit: emission for camera rays, transparent for everything else
        b.g.shadowless = true;
        let em = b.add(Kind::Emission, vec![]);
        let lp = b.add(Kind::LightPath, vec![]);
        let tr = b.add(Kind::Transparent, vec![]);
        let mix = b.add(Kind::MixShader, vec![]);
        b.link(&lp, sk::CAMERA_RAY, &(mix.clone(), sk::FAC));
        b.link(&tr, sk::BSDF, &(mix.clone(), sk::SH1));
        b.link(&em, sk::EMISSION, &(mix.clone(), sk::SH2));
        let out = b.add(Kind::Output, vec![]);
        let alpha = if m.alpha == AlphaMode::Opaque {
            b.link(&mix, sk::SHADER, &(out, sk::SURFACE));
            None
        } else {
            let mix2 = b.add(Kind::MixShader, vec![]);
            b.link(&tr, sk::BSDF, &(mix2.clone(), sk::SH1));
            b.link(&mix, sk::SHADER, &(mix2.clone(), sk::SH2));
            b.link(&mix2, sk::SHADER, &(out, sk::SURFACE));
            Some((mix2, sk::FAC))
        };
        b.h.base = vec![(em.clone(), sk::COLOR)];
        b.h.alpha = alpha.clone();
        // an opaque surface has no place for its alpha, but a graph may read it
        b.h.own_alpha = alpha.or_else(|| b.raw_alpha.then(|| (b.add(Kind::Math("ADD"), vec![(sk::V2, Val::F(0.0))]), sk::V1)));
        b.base_color((em, sk::COLOR), b.h.own_alpha.clone());
        return (b.g, b.h);
    }
    // pbrMetallicRoughness
    let p = b.add(Kind::Principled, vec![]);
    let out = b.add(Kind::Output, vec![]);
    let pin = |k: Sock| (p.clone(), k);
    let translucent = m.translucency > 0.0;
    let mut alpha = pin(sk::ALPHA);
    let transl = if translucent {
        // `mat translucency=`: Mix Shader (factor = translucency) of the Principled and a Translucent BSDF; cut-outs go
        // around both (Transparent mixed in by the alpha)
        let t = b.add(Kind::Translucent, vec![]);
        let mix = b.add(Kind::MixShader, vec![]);
        b.link(&p, sk::BSDF, &(mix.clone(), sk::SH1));
        b.link(&t, sk::BSDF, &(mix.clone(), sk::SH2));
        if m.alpha == AlphaMode::Opaque {
            b.link(&mix, sk::SHADER, &(out, sk::SURFACE));
        } else {
            let hole = b.add(Kind::Transparent, vec![]);
            let cut = b.add(Kind::MixShader, vec![]);
            b.link(&hole, sk::BSDF, &(cut.clone(), sk::SH1));
            b.link(&mix, sk::SHADER, &(cut.clone(), sk::SH2));
            b.link(&cut, sk::SHADER, &(out, sk::SURFACE));
            alpha = (cut, sk::FAC);
        }
        b.scalar((mix, sk::FAC), m.translucency, TexSlot::Translucency, 4);
        match m.translucency_color {
            Some(c) => b.color((t.clone(), sk::COLOR), c, TexSlot::TranslucencyColor),
            None => {
                b.h.base.push((t.clone(), sk::COLOR));
                b.base_color((t.clone(), sk::COLOR), None)
            }
        }
        Some(t)
    } else if m.clear_shadow && m.transmission > 0.0 {
        // `mat shadow=clear`: the glass for the camera and sharp reflections, for all other rays (light rays, matt and glossy
        // bounces) a Transparent BSDF with the tint of the glass less what a face mirrors. Layer Weight gives that part; on
        // back faces it needs the inverse index, or straight rays would meet total reflection.
        let lp = b.add(Kind::LightPath, vec![]);
        let sharp = b.add(Kind::Math("MAXIMUM"), vec![]);
        let geo = b.add(Kind::Geometry, vec![]);
        let front = 1.0 - 1.0 / m.ior.max(1e-3);
        let turn = b.add(Kind::Math("MULTIPLY"), vec![(sk::V2, Val::F((1.0 - m.ior) - front))]);
        let blend = b.add(Kind::Math("ADD"), vec![(sk::V2, Val::F(front))]);
        let lw = b.add(Kind::LayerWeight, vec![]);
        let tint = |c: f32| c.clamp(0.0, 1.0).sqrt() * m.transmission.min(1.0);
        let left = b.add(
            Kind::MixMul,
            vec![(sk::MIX_A, Val::Rgba([tint(rgb[0]), tint(rgb[1]), tint(rgb[2]), 1.0])), (sk::MIX_B, Val::Rgba([0.0, 0.0, 0.0, 1.0]))],
        );
        let tr = b.add(Kind::Transparent, vec![]);
        let mix = b.add(Kind::MixShader, vec![]);
        b.link(&lp, sk::CAMERA_RAY, &(sharp.clone(), sk::V1));
        b.link(&lp, sk::SINGULAR_RAY, &(sharp.clone(), sk::V2));
        b.link(&geo, sk::BACKFACING, &(turn.clone(), sk::V1));
        b.link(&turn, sk::VALUE, &(blend.clone(), sk::V1));
        b.link(&blend, sk::VALUE, &(lw.clone(), sk::BLEND));
        b.link(&lw, sk::FRESNEL, &(left.clone(), sk::FAC));
        b.link(&left, sk::MIX_OUT, &(tr.clone(), sk::COLOR));
        b.link(&sharp, sk::VALUE, &(mix.clone(), sk::FAC));
        b.link(&tr, sk::BSDF, &(mix.clone(), sk::SH1));
        b.link(&p, sk::BSDF, &(mix.clone(), sk::SH2));
        b.link(&mix, sk::SHADER, &(out, sk::SURFACE));
        b.g.shadowless = true;
        None
    } else {
        b.link(&p, sk::BSDF, &(out, sk::SURFACE));
        None
    };
    // emission (grey factor folded into strength, unless a graph sets or reads one of the two)
    let (mut ef, mut es) = (m.emit, m.emit_strength);
    if ef[0] == ef[1] && ef[1] == ef[2] && !m.graph.as_ref().is_some_and(|g| kiln_mat::emits(g, m)) {
        es *= ef[0];
        ef = [1.0; 3];
    }
    b.color(pin(sk::EMIT), ef, TexSlot::Emit);
    b.set(&pin(sk::EMIT_STR), Val::F(es));
    if m.subsurface > 0.0 {
        b.set(&pin(sk::SSS_W), Val::F(m.subsurface));
        b.set(&pin(sk::SSS_RADIUS), Val::V3(m.subsurface_radius));
        b.set(&pin(sk::SSS_SCALE), Val::F(1.0));
        b.set(&pin(sk::SSS_G), Val::F(m.subsurface_anisotropy));
    }
    if let Some(l) = &m.layers {
        // only what is set: older Blenders do not have all of these sockets
        let d = kiln_ir::Layers::default();
        let rgb = |c: [f32; 3]| Val::Rgba([c[0], c[1], c[2], 1.0]);
        if l.sheen > 0.0 {
            b.set(&pin(sk::SHEEN), Val::F(l.sheen));
            b.set(&pin(sk::SHEEN_ROUGH), Val::F(l.sheen_rough));
            b.set(&pin(sk::SHEEN_TINT), rgb(l.sheen_color));
        }
        if l.coat_color != d.coat_color {
            b.set(&pin(sk::COAT_TINT), rgb(l.coat_color));
        }
        if l.coat_ior != d.coat_ior {
            b.set(&pin(sk::COAT_IOR), Val::F(l.coat_ior));
        }
        if l.film > 0.0 {
            b.set(&pin(sk::FILM), Val::F(l.film));
            b.set(&pin(sk::FILM_IOR), Val::F(l.film_ior));
        }
        if l.diffuse_rough > 0.0 {
            b.set(&pin(sk::MATTE_ROUGH), Val::F(l.diffuse_rough));
        }
    }
    b.h.bsdf = Some(p.clone());
    b.h.base.insert(0, pin(sk::BASE));
    (b.h.alpha, b.h.own_alpha) = (Some(alpha.clone()), Some(alpha.clone()));
    b.base_color(pin(sk::BASE), Some(alpha));
    // metallic / roughness
    if let Some(t) = m.tex(TexSlot::Mr).cloned() {
        let mut mt = pin(sk::METAL);
        let mut rt = pin(sk::ROUGH);
        if m.metal != 1.0 {
            let n = b.add(Kind::Math("MULTIPLY"), vec![(sk::V2, Val::F(m.metal))]);
            b.link(&n, sk::VALUE, &mt);
            mt = (n, sk::V1);
        }
        if m.rough != 1.0 {
            let n = b.add(Kind::Math("MULTIPLY"), vec![(sk::V2, Val::F(m.rough))]);
            b.link(&n, sk::VALUE, &rt);
            rt = (n, sk::V1);
        }
        let sep = b.add(Kind::SepColor, vec![]);
        b.link(&sep, sk::BLUE, &mt);
        b.link(&sep, sk::GREEN, &rt);
        b.texture(&t, true, Some((sep, sk::COLOR)), None);
    } else {
        b.set(&pin(sk::METAL), Val::F(m.metal));
        b.set(&pin(sk::ROUGH), Val::F(m.rough));
    }
    // `mat bevel=`: Bevel node in front of the BSDF normal; a normal map feeds the Bevel node
    let normal = if m.bevel > 0.0 {
        let bv = b.add(Kind::Bevel, vec![(sk::RADIUS, Val::F(m.bevel))]);
        b.link(&bv, sk::BEVEL_OUT, &pin(sk::NORMAL));
        (bv, sk::NORMAL)
    } else {
        pin(sk::NORMAL)
    };
    b.h.normal.push(normal.clone());
    b.normal_map(normal, TexSlot::Normal, m.normal_scale);
    if let Some(t) = transl {
        b.h.normal.push((t.clone(), sk::TRANSL_NORMAL));
        b.normal_map((t, sk::TRANSL_NORMAL), TexSlot::Normal, m.normal_scale);
    }
    // clearcoat
    b.scalar(pin(sk::COAT), m.clearcoat, TexSlot::Clearcoat, 0);
    b.scalar(
        pin(sk::COAT_ROUGH),
        m.clearcoat_rough,
        TexSlot::ClearcoatRough,
        1,
    );
    b.normal_map(
        pin(sk::COAT_NORMAL),
        TexSlot::ClearcoatNormal,
        m.clearcoat_normal_scale,
    );
    // transmission
    b.scalar(pin(sk::TRANS), m.transmission, TexSlot::Transmission, 0);
    b.g.refract = m.transmission > 0.0;
    // specular: Blender IOR level = 0.5 x glTF specular
    b.scalar(pin(sk::SPEC), 0.5 * m.specular, TexSlot::Specular, 4);
    b.color(pin(sk::SPEC_TINT), m.specular_color, TexSlot::SpecularColor);
    // anisotropy (strength + rotation; an anisotropy texture is not mapped, see NOTES)
    b.set(&pin(sk::ANISO), Val::F(m.aniso));
    b.set(
        &pin(sk::ANISO_ROT),
        Val::F(m.aniso_rot / (2.0 * std::f32::consts::PI)),
    );
    b.set(&pin(sk::IOR), Val::F(m.ior));
    (b.g, b.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tex(slot: TexSlot, uv: u32, xf: Option<TexXf>) -> Tex {
        Tex {
            slot,
            src: AssetRef::parse("a.glb#img:x"),
            uv,
            xf,
            wrap: Default::default(),
            filter: Default::default(),
        }
    }

    /// `mat shadow=clear`: glass for the camera and sharp reflections, transparent for the rest.
    #[test]
    fn clear_glass_is_transparent_to_light_rays() {
        let s = Scene::new("s");
        let mut m = Material::new(Id(1), "m");
        m.transmission = 1.0;
        let plain = material(&s, &m);
        assert!(!plain.shadowless && !plain.nodes.iter().any(|n| n.kind == Kind::Transparent));
        m.clear_shadow = true;
        let g = material(&s, &m);
        assert!(g.shadowless);
        let key = |k: &Kind| g.nodes.iter().find(|n| n.kind == *k).unwrap().key.clone();
        let (mix, glass, clear, out) = (key(&Kind::MixShader), key(&Kind::Principled), key(&Kind::Transparent), key(&Kind::Output));
        let has = |a: &str, b: &str, at: Sock| g.links.iter().any(|l| l.from == a && l.to == b && l.inp == at);
        assert!(has(&clear, &mix, sk::SH1) && has(&glass, &mix, sk::SH2) && has(&mix, &out, sk::SURFACE));
        m.transmission = 0.0; // nothing to see through
        assert!(!material(&s, &m).shadowless);
    }

    #[test]
    fn pbr_textures_like_the_importer() {
        let s = Scene::new("s");
        let mut m = Material::new(Id(1), "m");
        m.base = [0.5, 0.5, 0.5, 1.0];
        m.metal = 1.0;
        m.rough = 0.7;
        m.tex = vec![
            tex(TexSlot::Base, 0, None),
            tex(TexSlot::Mr, 0, None),
            tex(TexSlot::Normal, 1, None),
        ];
        let g = material(&s, &m);
        let kinds: Vec<&str> = g.nodes.iter().map(|n| n.kind.bl()).collect();
        // Principled, Output, Mix(base factor), Image, Math(rough), SepColor, Image, NormalMap, Image, UVMap
        assert_eq!(
            kinds.iter().filter(|k| **k == "ShaderNodeTexImage").count(),
            3
        );
        assert_eq!(kinds.iter().filter(|k| **k == "ShaderNodeMath").count(), 1);
        assert!(kinds.contains(&"ShaderNodeUVMap"));
        assert_eq!(g.uv_sets, vec![0, 1]);
        let sep = g.nodes.iter().find(|n| n.kind == Kind::SepColor).unwrap();
        assert!(g
            .links
            .iter()
            .any(|l| l.from == sep.key && l.out == sk::BLUE && l.to == "n0"));
    }

    #[test]
    fn texture_transform_and_alpha_mask() {
        let s = Scene::new("s");
        let mut m = Material::new(Id(1), "m");
        m.base = [1.0, 1.0, 1.0, 1.0];
        m.alpha = AlphaMode::Mask;
        m.tex = vec![tex(
            TexSlot::Base,
            0,
            Some(TexXf {
                offset: [0.0, -2.0],
                rotation: 0.0,
                scale: [3.0, 3.0],
            }),
        )];
        let g = material(&s, &m);
        let map = g.nodes.iter().find(|n| n.kind == Kind::Mapping).unwrap();
        assert_eq!(map.inputs[0].1, Val::V3([0.0, 0.0, 0.0]));
        assert!(g.nodes.iter().any(|n| n.kind == Kind::Math("LESS_THAN")));
        assert!(g.nodes.iter().any(|n| n.kind == Kind::UvMap(0)));
    }

    #[test]
    fn vertex_colours_multiply_the_base_colour() {
        let s = Scene::new("s");
        let mut m = Material::new(Id(1), "m");
        m.base = [0.5, 0.4, 0.3, 1.0];
        let before = material(&s, &m);
        assert!(before.nodes.iter().all(|n| n.kind != Kind::VertexColor));
        m.vertex_color = true;
        for tx in [false, true] {
            m.tex = if tx {
                vec![tex(TexSlot::Base, 0, None)]
            } else {
                vec![]
            };
            let g = material(&s, &m);
            let vc = g.nodes.iter().find(|n| n.kind == Kind::VertexColor);
            let l = g.links.iter().find(|l| l.from == vc.unwrap().key).unwrap();
            let mix = g.nodes.iter().find(|n| n.key == l.to).unwrap();
            assert_eq!((&mix.kind, l.inp), (&Kind::MixMul, sk::MIX_B));
            // the other side holds the base colour, or the texture times it
            let set = mix.inputs.iter().any(|(k, _)| *k == sk::MIX_A);
            let linked = g
                .links
                .iter()
                .any(|l| l.to == mix.key && l.inp == sk::MIX_A);
            assert_eq!((set, linked), (!tx, tx));
            assert!(g
                .links
                .iter()
                .any(|l| l.from == mix.key && l.to == "n0" && l.inp == sk::BASE));
        }
    }

    #[test]
    fn subsurface_sets_the_principled_sockets_with_scale_one() {
        let mut m = Material::new(Id(1), "skin");
        let has = |g: &Graph| g.nodes[0].inputs.iter().any(|(s, v)| *s == sk::SSS_RADIUS && *v == Val::V3(kiln_ir::SKIN_RADIUS));
        assert!(!has(&material(&Scene::new("s"), &m)));
        m.subsurface = 1.0;
        let g = material(&Scene::new("s"), &m);
        assert!(has(&g) && g.nodes[0].inputs.iter().any(|(s, v)| *s == sk::SSS_SCALE && *v == Val::F(1.0)));
    }

    #[test]
    fn translucency_mixes_a_translucent_bsdf_inside_the_cut_out() {
        let s = Scene::new("s");
        let mut m = Material::new(Id(1), "leaf");
        m.translucency = 0.5;
        m.tex = vec![tex(TexSlot::Base, 0, None)];
        let count = |g: &Graph, k: &str| g.nodes.iter().filter(|n| n.kind.bl() == k).count();
        let g = material(&s, &m);
        assert_eq!((count(&g, "ShaderNodeBsdfTranslucent"), count(&g, "ShaderNodeMixShader")), (1, 1));
        // the base colour texture feeds both
        assert_eq!(count(&g, "ShaderNodeTexImage"), 2);
        m.alpha = AlphaMode::Mask;
        let g = material(&s, &m);
        assert_eq!((count(&g, "ShaderNodeBsdfTransparent"), count(&g, "ShaderNodeMixShader")), (1, 2));
        // the alpha drives the outer mix, not the Principled
        assert!(!g.links.iter().any(|l| l.to == "n0" && l.inp == sk::ALPHA));
        m.translucency = 0.0;
        assert_eq!(count(&material(&s, &m), "ShaderNodeMixShader"), 0);
    }

    #[test]
    fn unlit_toon_and_ink() {
        let mut s = Scene::new("s");
        let mut m = Material::new(Id(1), "u");
        m.unlit = true;
        let g = material(&s, &m);
        assert!(g.nodes.iter().any(|n| n.kind == Kind::LightPath));
        s.ramps.push(Ramp {
            id: Id(5),
            name: "t".into(),
            interp: RampInterp::Constant,
            stops: vec![],
        });
        m.unlit = false;
        m.toon = Some(Id(5));
        let g = material(&s, &m);
        assert_eq!(g.eevee_only.len(), 1);
        m.rim = 0.3;
        s.ramps[0].stops = vec![
            Stop {
                pos: 0.0,
                color: [0.3; 4],
            },
            Stop {
                pos: 2.0,
                color: [1.0; 4],
            },
        ];
        let g = material(&s, &m);
        let ramp = g
            .nodes
            .iter()
            .find(|n| matches!(n.kind, Kind::Ramp(..)))
            .unwrap();
        assert!(matches!(&ramp.kind, Kind::Ramp(_, st) if st[1].pos == 1.0));
        let dif = g.nodes.iter().find(|n| n.kind == Kind::Diffuse).unwrap();
        assert_eq!(dif.inputs[0].1, Val::Rgba([0.4, 0.4, 0.4, 1.0]));
        assert!(g.nodes.iter().any(|n| n.kind == Kind::LayerWeight));
        assert!(g.nodes.iter().any(|n| n.kind == Kind::MixAdd));
        assert!(g.nodes.iter().any(|n| n.kind == Kind::Math("GREATER_THAN")));
        m.rim = 0.0;
        let mut o = Object::new(Id(2), "o");
        o.kind = ObjKind::Mesh(MeshInst {
            mesh: Id(3),
            skin: None,
            morph: vec![],
            outline: Some(Outline {
                ink: Some(Id(1)),
                ..Default::default()
            }),
        });
        s.objects.push(o);
        m.toon = None;
        assert!(is_ink(&s, Id(1)));
        // ink: emission for camera rays only (transparent to shadow and bounce rays), so the hull
        // casts no shadow and does not hide the world from its own object
        let g = material(&s, &m);
        assert_eq!(g.nodes.len(), 5);
        assert!(g.shadowless);
        let lp = g.nodes.iter().find(|n| n.kind == Kind::LightPath).unwrap();
        let fac = g
            .links
            .iter()
            .find(|l| l.from == lp.key)
            .expect("light path drives the mix");
        assert_eq!(fac.out, sk::CAMERA_RAY);
        let em = g.nodes.iter().find(|n| n.kind == Kind::Emission).unwrap();
        assert!(g
            .links
            .iter()
            .any(|l| l.from == em.key && l.to == fac.to && l.inp == sk::SH2));
    }
}

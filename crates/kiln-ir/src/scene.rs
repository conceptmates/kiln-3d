//! Scene entities. Units: metres, radians, linear colour, Z-up (Blender convention).
use crate::math::{self, Mat4};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt;

/// Opaque passthrough data (Blender-only settings and anything else the IR does not model).
pub type Extras = BTreeMap<String, serde_json::Value>;

/// Stable entity id, unique across all kinds in a scene.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Id(pub u64);

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Entity kinds, in canonical (print) order. Each kind has its own name namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Ramp,
    Material,
    Mesh,
    Object,
    Skin,
    Clip,
    Shot,
    LineArt,
    Texture,
}

impl Kind {
    /// All kinds in canonical order.
    pub const ALL: [Kind; 9] = [
        Kind::Texture,
        Kind::Ramp,
        Kind::Material,
        Kind::Mesh,
        Kind::Object,
        Kind::Skin,
        Kind::Clip,
        Kind::Shot,
        Kind::LineArt,
    ];

    /// The `.kiln` keyword of this kind (objects also print as `light` / `cam`).
    ///
    /// ```
    /// assert_eq!(kiln_ir::Kind::Material.keyword(), "mat");
    /// ```
    pub fn keyword(self) -> &'static str {
        match self {
            Kind::Ramp => "ramp",
            Kind::Material => "mat",
            Kind::Mesh => "mesh",
            Kind::Object => "obj",
            Kind::Skin => "skin",
            Kind::Clip => "clip",
            Kind::Shot => "shot",
            Kind::LineArt => "lineart",
            Kind::Texture => "tex",
        }
    }
}

/// Local transform: position (m), Blender XYZ Euler rotation (rad), scale.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: [f32; 3],
}

impl Default for Transform {
    fn default() -> Self {
        Transform {
            pos: [0.0; 3],
            rot: [0.0; 3],
            scale: [1.0; 3],
        }
    }
}

impl Transform {
    /// Local matrix `T * R * S`.
    ///
    /// ```
    /// let t = kiln_ir::Transform { pos: [1.0, 2.0, 3.0], ..Default::default() };
    /// assert_eq!(t.matrix()[2][3], 3.0);
    /// ```
    pub fn matrix(&self) -> Mat4 {
        let f = |v: [f32; 3]| [v[0] as f64, v[1] as f64, v[2] as f64];
        math::trs_to_mat4(f(self.pos), math::euler_to_quat(f(self.rot)), f(self.scale))
    }
}

/// glTF-style asset reference: `file#fragment` (`#Node`, `#anim:Name`, `#img:@3`, ...).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AssetRef {
    pub file: String,
    pub frag: String,
}

impl AssetRef {
    /// Split `file#frag` at the first `#`.
    ///
    /// ```
    /// let r = kiln_ir::AssetRef::parse("scene.glb#anim:Walk");
    /// assert_eq!((r.file.as_str(), r.frag.as_str()), ("scene.glb", "anim:Walk"));
    /// ```
    pub fn parse(s: &str) -> AssetRef {
        match s.find('#') {
            Some(i) => AssetRef {
                file: s[..i].into(),
                frag: s[i + 1..].into(),
            },
            None => AssetRef {
                file: s.into(),
                frag: String::new(),
            },
        }
    }
}

impl fmt::Display for AssetRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.frag.is_empty() {
            write!(f, "{}", self.file)
        } else {
            write!(f, "{}#{}", self.file, self.frag)
        }
    }
}

// ---------------------------------------------------------------- objects

/// A node in the hierarchy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Object {
    pub id: Id,
    pub name: String,
    pub parent: Option<Id>,
    pub xf: Transform,
    /// Rendered (false = hidden in renders).
    pub visible: bool,
    pub tags: Vec<String>,
    pub kind: ObjKind,
    pub extras: Extras,
    /// The asset node this object came from (`file.glb#Node`), so tools can adopt it even when
    /// node names are not unique. `None` for objects made in Kiln.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src: Option<AssetRef>,
    /// Pose of a skin joint on top of its rest transform `xf` (Blender pose-bone
    /// location/rotation/scale). `xf` stays the rest (bind) pose; `None` = at rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<Transform>,
    /// Material overrides by slot (mesh primitive): `mats[i]` replaces the mesh's `mats[i]`, a
    /// shorter list keeps the later slots. Empty = the mesh's materials. Consumers that bind
    /// materials per mesh use [`Scene::lower_mat_overrides`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mats: Vec<Id>,
    /// Casts shadows (Blender `visible_shadow`, Cycles shadow-ray visibility). Default true.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub shadow: bool,
    /// Seen directly by the camera (Blender `visible_camera`); false keeps its shadows, light and
    /// reflections. Default true.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub camera: bool,
    /// Geometry Nodes modifier (`geo` lines): a node graph evaluated by `kiln-geo` whose result
    /// replaces this object's mesh (an empty gets the result alone). `None` = no modifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geo: Option<Box<GeoGraph>>,
    /// Armature: kiln-rig `bone` / `pose` / `ik` / `con` lines on `<this>.<bone>`, stored with bare
    /// bone names in file order; a `pose ... frame=N` line is a bone keyframe. Empty = no armature.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rig: Vec<String>,
    /// Object constraints (`con <obj> track_to|damped_track target=...`): the words after the name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cons: Vec<String>,
    /// Armature deforming this mesh (Blender's Armature modifier); the mesh's skin joints bind to
    /// its bones by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub armature: Option<Id>,
    /// Bone of the parent armature this object follows (Blender parent type Bone); the transform
    /// is relative to the posed bone's tail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_bone: Option<String>,
    /// Physics (`body` / `cloth` / `joint` lines), simulated by kiln-phys. `None` = not simulated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phys: Option<Box<crate::phys::Phys>>,
}

impl Object {
    /// A visible empty with an identity transform.
    ///
    /// ```
    /// let o = kiln_ir::Object::new(kiln_ir::Id(1), "Root");
    /// assert!(o.visible && o.parent.is_none());
    /// ```
    pub fn new(id: Id, name: &str) -> Object {
        Object {
            id,
            name: name.into(),
            parent: None,
            xf: Transform::default(),
            visible: true,
            tags: vec![],
            kind: ObjKind::Empty,
            extras: Extras::new(),
            src: None,
            pose: None,
            mats: vec![],
            shadow: true,
            camera: true,
            geo: None,
            rig: vec![],
            cons: vec![],
            armature: None,
            parent_bone: None,
            phys: None,
        }
    }
}

/// A Geometry Nodes graph on an object (Blender's Nodes modifier). Nodes are named; inputs are
/// constants, names (enums, objects) or links to an earlier node's output. Node kinds and their
/// sockets are defined by `kiln-geo` (`kiln_geo::nodes::SPECS`), so the IR stays a plain graph.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GeoGraph {
    pub nodes: Vec<GeoNode>,
    /// Name of the node whose geometry output is the result.
    pub out: String,
}

/// One node: `name=kind key=value ...` in `.kiln`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GeoNode {
    pub name: String,
    pub kind: String,
    /// Inputs set on this node, in written order (unset inputs take the kind's defaults).
    pub args: Vec<(String, GeoArg)>,
}

/// A node input value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GeoArg {
    /// Number or vector (1 or 3 components), in Blender units (radians for rotations).
    Num(Vec<f64>),
    /// Enum value or object name.
    Text(String),
    /// Output `socket` of node `node` ("" = its first output).
    Link { node: String, socket: String },
}

impl GeoGraph {
    /// Node by name.
    ///
    /// ```
    /// let g = kiln_ir::GeoGraph { nodes: vec![kiln_ir::GeoNode { name: "g".into(), kind: "grid".into(), args: vec![] }], out: "g".into() };
    /// assert_eq!(g.node("g").map(|n| n.kind.as_str()), Some("grid"));
    /// ```
    pub fn node(&self, name: &str) -> Option<&GeoNode> {
        self.nodes.iter().find(|n| n.name == name)
    }
}

impl GeoNode {
    /// Input value by key.
    pub fn arg(&self, key: &str) -> Option<&GeoArg> {
        self.args.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

/// What an object carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ObjKind {
    Empty,
    Mesh(MeshInst),
    Light(Light),
    Camera(Camera),
}

/// Mesh instance on an object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeshInst {
    pub mesh: Id,
    pub skin: Option<Id>,
    /// Default morph target weights (empty = all zero).
    pub morph: Vec<f32>,
    pub outline: Option<Outline>,
}

/// Inverted-hull outline (Blender Solidify modifier with flipped normals and an ink material).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outline {
    pub thickness: f32,
    pub ink: Option<Id>,
    pub offset: f32,
    pub flip: bool,
    pub rim: bool,
    pub mat_offset: i32,
    /// The hull geometry is already part of the referenced mesh data.
    pub baked: bool,
}

impl Default for Outline {
    fn default() -> Self {
        Outline {
            thickness: 0.02,
            ink: None,
            offset: 1.0,
            flip: true,
            rim: false,
            mat_offset: 1,
            baked: false,
        }
    }
}

/// Light types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LightKind {
    Point,
    Sun,
    Spot,
    Area,
}

/// Area light shapes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AreaShape {
    Square,
    Rectangle,
    Disk,
    Ellipse,
}

/// Light. Physical units: `power` in W (point/spot/area) or lux (sun; Blender W/m² x 683).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub kind: LightKind,
    pub color: [f32; 3],
    pub power: f32,
    /// Soft shadow radius (Blender `shadow_soft_size`), m.
    pub radius: f32,
    /// Sun angular diameter, rad.
    pub angle: f32,
    /// Spot cone full angle, rad.
    pub cone: f32,
    pub blend: f32,
    pub shape: AreaShape,
    pub size: [f32; 2],
    /// Area light spread, rad.
    pub spread: f32,
    pub shadow: bool,
    pub range: Option<f32>,
    /// Blender `use_soft_falloff` (point/spot/area; Cycles `is_sphere`-style soft falloff near the
    /// light). Blender default on.
    #[serde(default = "yes")]
    pub soft_falloff: bool,
    /// Colour temperature, kelvin: tints `color` with the blackbody colour (see [`Light::rgb`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp: Option<f32>,
}

/// Linear RGB of a blackbody at `k` kelvin, normalised so the largest channel is 1 (Tanner
/// Helland's fit of the CIE data, sRGB-decoded). 6500 K is about white; lower is warmer.
///
/// ```
/// let w = kiln_ir::kelvin_rgb(6500.0);
/// assert!(w.iter().all(|c| *c > 0.9), "{w:?}");
/// let t = kiln_ir::kelvin_rgb(3000.0);
/// assert!(t[0] == 1.0 && t[1] < 0.5 && t[2] < 0.25, "{t:?}");
/// let c = kiln_ir::kelvin_rgb(10000.0);
/// assert!(c[2] == 1.0 && c[0] < 0.75, "{c:?}");
/// ```
pub fn kelvin_rgb(k: f32) -> [f32; 3] {
    let t = (k.clamp(1000.0, 40000.0) / 100.0) as f64;
    let r = if t <= 66.0 {
        255.0
    } else {
        329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2)
    };
    let g = if t <= 66.0 {
        99.470_802_586_1 * t.ln() - 161.119_568_166_1
    } else {
        288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2)
    };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
    };
    let lin = |v: f64| {
        let s = (v / 255.0).clamp(0.0, 1.0);
        if s <= 0.040_45 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let c = [lin(r), lin(g), lin(b)];
    let m = c[0].max(c[1]).max(c[2]).max(1e-9);
    [(c[0] / m) as f32, (c[1] / m) as f32, (c[2] / m) as f32]
}

fn is_true(b: &bool) -> bool {
    *b
}

fn yes() -> bool {
    true
}

/// Lux per Blender sun W/m² (the glTF exporter's `PBR_WATTS_TO_LUMENS`).
pub const LUX_PER_W_M2: f32 = 683.0;

impl Light {
    /// Blender defaults for a light type.
    ///
    /// ```
    /// let sun = kiln_ir::Light::new(kiln_ir::LightKind::Sun);
    /// assert_eq!(sun.power, 683.0);
    /// ```
    pub fn new(kind: LightKind) -> Light {
        Light {
            kind,
            color: [1.0; 3],
            power: if kind == LightKind::Sun {
                LUX_PER_W_M2
            } else {
                1000.0
            },
            radius: 0.25,
            angle: 0.526f32.to_radians(),
            cone: 45f32.to_radians(),
            blend: 0.15,
            shape: AreaShape::Square,
            size: [0.25, 0.25],
            spread: std::f32::consts::PI,
            shadow: true,
            range: None,
            soft_falloff: true,
            temp: None,
        }
    }

    /// Emitted colour: `color`, times the blackbody colour of `temp` when set.
    ///
    /// ```
    /// let mut l = kiln_ir::Light::new(kiln_ir::LightKind::Area);
    /// assert_eq!(l.rgb(), [1.0; 3]);
    /// l.temp = Some(3000.0);
    /// assert_eq!(l.rgb(), kiln_ir::kelvin_rgb(3000.0));
    /// ```
    pub fn rgb(&self) -> [f32; 3] {
        let k = self.temp.map(kelvin_rgb).unwrap_or([1.0; 3]);
        [
            self.color[0] * k[0],
            self.color[1] * k[1],
            self.color[2] * k[2],
        ]
    }
}

/// Projection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Proj {
    Persp,
    Ortho,
    /// [`Camera::pano`].
    Pano,
    /// [`Camera::ray`].
    Custom,
}

/// Sensor fit (Blender).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SensorFit {
    Auto,
    Horizontal,
    Vertical,
}

/// Camera. Looks down its local -Z with +Y up (Blender).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Camera {
    pub proj: Proj,
    /// Focal length, mm.
    pub lens: f32,
    /// Sensor width, mm.
    pub sensor: f32,
    /// Sensor height, mm (Blender `sensor_height`; used when `fit` is vertical).
    #[serde(default = "sensor_h")]
    pub sensor_height: f32,
    pub fit: SensorFit,
    pub ortho_scale: f32,
    /// Near / far clip, m.
    pub clip: [f32; 2],
    pub dof: Option<Dof>,
    /// Frame moved without turning the camera, in parts of the longer fitted side (Blender's shift).
    #[serde(default, skip_serializing_if = "is_zero2")]
    pub shift: [f32; 2],
    /// Set exactly when `proj` is [`Proj::Pano`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pano: Option<crate::camera::Pano>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stereo: Option<crate::camera::Stereo>,
    /// The ray of each pixel ([`crate::camera::RayCode`]), set exactly when `proj` is [`Proj::Custom`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ray: Option<String>,
    /// How it travels, applied in order ([`crate::moves`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moves: Vec<crate::moves::Move>,
}

fn is_zero2(v: &[f32; 2]) -> bool {
    *v == [0.0; 2]
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            proj: Proj::Persp,
            lens: 50.0,
            sensor: 36.0,
            sensor_height: 24.0,
            fit: SensorFit::Auto,
            ortho_scale: 6.0,
            clip: [0.1, 1000.0],
            dof: None,
            shift: [0.0; 2],
            pano: None,
            stereo: None,
            ray: None,
            moves: vec![],
        }
    }
}

/// Depth of field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dof {
    pub fstop: f32,
    /// Focus distance, m (ignored when `focus_obj` is set).
    pub focus: f32,
    pub focus_obj: Option<Id>,
    pub blades: u32,
    /// Aperture rotation, rad.
    pub rotation: f32,
    pub ratio: f32,
}

impl Default for Dof {
    fn default() -> Self {
        Dof {
            fstop: 2.8,
            focus: 10.0,
            focus_obj: None,
            blades: 0,
            rotation: 0.0,
            ratio: 1.0,
        }
    }
}

// ---------------------------------------------------------------- meshes

/// Mesh data block: referenced, procedural or inline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mesh {
    pub id: Id,
    pub name: String,
    pub src: MeshSrc,
    /// Material per primitive / slot.
    pub mats: Vec<Id>,
    /// Morph target names.
    pub targets: Vec<String>,
    pub extras: Extras,
}

/// Where mesh data comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MeshSrc {
    /// `file.glb#Node` (the node's mesh), `#mesh:Name` or `#mesh:@i`.
    Ref(AssetRef),
    Prim(Prim),
    /// Inline arrays (never printed in `.kiln`; externalise first).
    Inline(Box<MeshData>),
}

/// Procedural primitives (Blender `primitive_*_add` parameters and defaults).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Prim {
    Cube {
        size: f32,
    },
    Plane {
        size: f32,
    },
    Sphere {
        r: f32,
        seg: u32,
        rings: u32,
    },
    Ico {
        r: f32,
        subdiv: u32,
    },
    Cylinder {
        r: f32,
        depth: f32,
        verts: u32,
    },
    Cone {
        r1: f32,
        r2: f32,
        depth: f32,
        verts: u32,
    },
    Torus {
        r: f32,
        minor: f32,
        seg: u32,
        rings: u32,
    },
    /// Flat star in the XY plane (Blender has none; agents drew one into a texture with numpy):
    /// `points` tips at radius `r`, notches at `inner * r`, a tip pointing +Y.
    Star {
        r: f32,
        inner: f32,
        points: u32,
    },
    /// Flat regular polygon in the XY plane (Blender's filled Circle with `sides` vertices).
    Poly {
        r: f32,
        sides: u32,
    },
    /// Flat rectangle in the XY plane with rounded corners of radius `round`.
    Rrect {
        w: f32,
        h: f32,
        round: f32,
    },
}

impl Prim {
    /// Primitive names, as written in `.kiln`.
    pub const NAMES: [&'static str; 10] = [
        "cube", "plane", "sphere", "ico", "cylinder", "cone", "torus", "star", "poly", "rrect",
    ];

    /// Blender defaults for a primitive name.
    ///
    /// ```
    /// assert_eq!(kiln_ir::Prim::default_of("cube"), Some(kiln_ir::Prim::Cube { size: 2.0 }));
    /// ```
    pub fn default_of(name: &str) -> Option<Prim> {
        Some(match name {
            "cube" => Prim::Cube { size: 2.0 },
            "plane" => Prim::Plane { size: 2.0 },
            "sphere" => Prim::Sphere {
                r: 1.0,
                seg: 32,
                rings: 16,
            },
            "ico" => Prim::Ico { r: 1.0, subdiv: 2 },
            "cylinder" => Prim::Cylinder {
                r: 1.0,
                depth: 2.0,
                verts: 32,
            },
            "cone" => Prim::Cone {
                r1: 1.0,
                r2: 0.0,
                depth: 2.0,
                verts: 32,
            },
            "torus" => Prim::Torus {
                r: 1.0,
                minor: 0.25,
                seg: 48,
                rings: 12,
            },
            "star" => Prim::Star {
                r: 1.0,
                inner: 0.4,
                points: 5,
            },
            "poly" => Prim::Poly { r: 1.0, sides: 6 },
            "rrect" => Prim::Rrect {
                w: 2.0,
                h: 2.0,
                round: 0.2,
            },
            _ => return None,
        })
    }

    /// The `.kiln` name of this primitive.
    ///
    /// ```
    /// assert_eq!(kiln_ir::Prim::Ico { r: 1.0, subdiv: 2 }.name(), "ico");
    /// ```
    pub fn name(&self) -> &'static str {
        match self {
            Prim::Cube { .. } => "cube",
            Prim::Plane { .. } => "plane",
            Prim::Sphere { .. } => "sphere",
            Prim::Ico { .. } => "ico",
            Prim::Cylinder { .. } => "cylinder",
            Prim::Cone { .. } => "cone",
            Prim::Torus { .. } => "torus",
            Prim::Star { .. } => "star",
            Prim::Poly { .. } => "poly",
            Prim::Rrect { .. } => "rrect",
        }
    }
}

/// Inline mesh arrays (Z-up). One entry per primitive / material slot.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MeshData {
    pub prims: Vec<PrimData>,
}

/// One drawable primitive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrimData {
    /// glTF primitive mode (4 = triangles).
    pub mode: u32,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 4]>,
    pub uv0: Vec<[f32; 2]>,
    pub uv1: Vec<[f32; 2]>,
    /// UV sets 2.. (`TEXCOORD_2`, ...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uv_extra: Vec<Vec<[f32; 2]>>,
    pub colors: Vec<[f32; 4]>,
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    pub targets: Vec<MorphData>,
}

impl Default for PrimData {
    fn default() -> Self {
        PrimData {
            mode: 4,
            positions: vec![],
            normals: vec![],
            tangents: vec![],
            uv0: vec![],
            uv1: vec![],
            uv_extra: vec![],
            colors: vec![],
            joints: vec![],
            weights: vec![],
            indices: vec![],
            targets: vec![],
        }
    }
}

/// Morph target deltas.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MorphData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 3]>,
}

// ---------------------------------------------------------------- materials

/// Alpha mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlphaMode {
    Opaque,
    Mask,
    Blend,
}

/// Texture slots of the Principled-style material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TexSlot {
    Base,
    /// glTF metallic-roughness (B = metal, G = rough).
    Mr,
    Normal,
    Ao,
    Emit,
    Transmission,
    Clearcoat,
    ClearcoatRough,
    ClearcoatNormal,
    Specular,
    SpecularColor,
    Aniso,
    /// Translucency weight (alpha channel, glTF `diffuseTransmissionTexture`).
    Translucency,
    /// Translucency colour (glTF `diffuseTransmissionColorTexture`).
    TranslucencyColor,
}

impl TexSlot {
    /// All slots in canonical order.
    pub const ALL: [TexSlot; 14] = [
        TexSlot::Base,
        TexSlot::Mr,
        TexSlot::Normal,
        TexSlot::Ao,
        TexSlot::Emit,
        TexSlot::Transmission,
        TexSlot::Clearcoat,
        TexSlot::ClearcoatRough,
        TexSlot::ClearcoatNormal,
        TexSlot::Specular,
        TexSlot::SpecularColor,
        TexSlot::Aniso,
        TexSlot::Translucency,
        TexSlot::TranslucencyColor,
    ];

    /// `.kiln` key stem (`base` -> `base_tex`).
    ///
    /// ```
    /// assert_eq!(kiln_ir::TexSlot::ClearcoatRough.key(), "clearcoat_rough");
    /// ```
    pub fn key(self) -> &'static str {
        match self {
            TexSlot::Base => "base",
            TexSlot::Mr => "mr",
            TexSlot::Normal => "normal",
            TexSlot::Ao => "ao",
            TexSlot::Emit => "emit",
            TexSlot::Transmission => "transmission",
            TexSlot::Clearcoat => "clearcoat",
            TexSlot::ClearcoatRough => "clearcoat_rough",
            TexSlot::ClearcoatNormal => "clearcoat_normal",
            TexSlot::Specular => "specular",
            TexSlot::SpecularColor => "specular_color",
            TexSlot::Aniso => "aniso",
            TexSlot::Translucency => "translucency",
            TexSlot::TranslucencyColor => "translucency_color",
        }
    }
}

fn sensor_h() -> f32 {
    24.0
}

/// Texture wrap mode (glTF sampler `wrapS`/`wrapT`; Blender image extension). Blender has one
/// mode for both axes, so the IR keeps one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Wrap {
    #[default]
    Repeat,
    /// glTF CLAMP_TO_EDGE, Blender EXTEND.
    Clamp,
    /// glTF MIRRORED_REPEAT, Blender MIRROR.
    Mirror,
}

impl Wrap {
    /// All modes, `.kiln` spelling in order.
    pub const NAMES: [&'static str; 3] = ["repeat", "clamp", "mirror"];
    /// `.kiln` / glTF-ish name.
    ///
    /// ```
    /// assert_eq!(kiln_ir::Wrap::Clamp.name(), "clamp");
    /// ```
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// Texture filter (glTF sampler `magFilter`; Blender image interpolation Linear / Closest).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Filter {
    #[default]
    Linear,
    Nearest,
}

impl Filter {
    /// All filters, `.kiln` spelling in order.
    pub const NAMES: [&'static str; 2] = ["linear", "nearest"];
    /// `.kiln` name.
    ///
    /// ```
    /// assert_eq!(kiln_ir::Filter::Nearest.name(), "nearest");
    /// ```
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// Texture reference: image asset, UV set, optional `KHR_texture_transform` and sampler.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tex {
    pub slot: TexSlot,
    pub src: AssetRef,
    pub uv: u32,
    pub xf: Option<TexXf>,
    #[serde(default)]
    pub wrap: Wrap,
    #[serde(default)]
    pub filter: Filter,
}

/// UV transform: offset, rotation (rad), scale.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TexXf {
    pub offset: [f32; 2],
    pub rotation: f32,
    pub scale: [f32; 2],
}

/// Principled-style PBR material with an NPR extension (toon ramp). Defaults follow Blender.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub id: Id,
    pub name: String,
    /// Linear RGBA.
    pub base: [f32; 4],
    pub metal: f32,
    pub rough: f32,
    pub ior: f32,
    pub transmission: f32,
    pub clearcoat: f32,
    pub clearcoat_rough: f32,
    /// glTF specular factor (1 = Blender IOR level 0.5).
    pub specular: f32,
    pub specular_color: [f32; 3],
    pub aniso: f32,
    /// Anisotropy rotation, rad.
    pub aniso_rot: f32,
    pub emit: [f32; 3],
    pub emit_strength: f32,
    pub alpha: AlphaMode,
    pub cutoff: f32,
    /// Backface culling (= glTF `doubleSided: false`).
    pub cull: bool,
    pub unlit: bool,
    pub normal_scale: f32,
    /// Occlusion strength.
    pub ao: f32,
    /// Toon bands (NPR): ramp driven by diffuse light, multiplied by `base`.
    pub toon: Option<Id>,
    pub tex: Vec<Tex>,
    pub extras: Extras,
    /// Multiply base colour by the mesh's vertex colours (glTF `COLOR_0`; Blender's importer
    /// wires a Color Attribute node). Off by default.
    #[serde(default)]
    pub vertex_color: bool,
    /// Toon rim: a lit band this wide (0..1 of the facing ratio) along the silhouette; 0 = off.
    #[serde(default)]
    pub rim: f32,
    /// Clearcoat normal map strength (glTF `clearcoatNormalTexture.scale`).
    #[serde(default = "one")]
    pub clearcoat_normal_scale: f32,
    /// Render-time bevel radius in metres (Blender's Bevel node on the shading normal: Cycles and Kiln `pt` round
    /// the shading of hard edges, EEVEE and Kiln `fast` ignore it). 0 = off.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bevel: f32,
    /// Light through a thin surface (leaf, paper, curtain, ear), 0..1: the factor of a Blender Mix Shader of this
    /// material and a Translucent BSDF; glTF `KHR_materials_diffuse_transmission`. 0 = off.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub translucency: f32,
    /// Colour of the light that comes through; `None` = the base colour with its texture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translucency_color: Option<[f32; 3]>,
    /// Light that enters a thick shape and scatters inside it (skin, wax, milk, marble), 0..1: Blender's Principled
    /// Subsurface Weight, method Random Walk. The mesh must be closed and true to size. 0 = off.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub subsurface: f32,
    /// Mean free path per colour channel in metres (Blender's Subsurface Radius x Scale). Default: human skin.
    #[serde(default = "skin_radius", skip_serializing_if = "is_skin_radius")]
    pub subsurface_radius: [f32; 3],
    /// -1..1, > 0 scatters forward (Blender's Subsurface Anisotropy; skin about 0.8 with a shorter radius).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub subsurface_anisotropy: f32,
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

/// Default of [`Material::subsurface_radius`]: human skin, red scatters widest (metres).
pub const SKIN_RADIUS: [f32; 3] = [0.0028, 0.00105, 0.00034];

fn skin_radius() -> [f32; 3] {
    SKIN_RADIUS
}
fn is_skin_radius(v: &[f32; 3]) -> bool {
    *v == SKIN_RADIUS
}

fn one() -> f32 {
    1.0
}

impl Material {
    /// Blender Principled BSDF defaults.
    ///
    /// ```
    /// let m = kiln_ir::Material::new(kiln_ir::Id(1), "red");
    /// assert_eq!((m.metal, m.rough), (0.0, 0.5));
    /// ```
    pub fn new(id: Id, name: &str) -> Material {
        Material {
            id,
            name: name.into(),
            base: [0.8, 0.8, 0.8, 1.0],
            metal: 0.0,
            rough: 0.5,
            ior: 1.5,
            transmission: 0.0,
            clearcoat: 0.0,
            clearcoat_rough: 0.03,
            specular: 1.0,
            specular_color: [1.0; 3],
            aniso: 0.0,
            aniso_rot: 0.0,
            emit: [0.0; 3],
            emit_strength: 1.0,
            alpha: AlphaMode::Opaque,
            cutoff: 0.5,
            cull: false,
            unlit: false,
            normal_scale: 1.0,
            ao: 1.0,
            toon: None,
            tex: vec![],
            extras: Extras::new(),
            vertex_color: false,
            rim: 0.0,
            clearcoat_normal_scale: 1.0,
            bevel: 0.0,
            translucency: 0.0,
            translucency_color: None,
            subsurface: 0.0,
            subsurface_radius: SKIN_RADIUS,
            subsurface_anisotropy: 0.0,
        }
    }

    /// The texture in a slot, if any.
    ///
    /// ```
    /// let m = kiln_ir::Material::new(kiln_ir::Id(1), "m");
    /// assert!(m.tex(kiln_ir::TexSlot::Base).is_none());
    /// ```
    pub fn tex(&self, slot: TexSlot) -> Option<&Tex> {
        self.tex.iter().find(|t| t.slot == slot)
    }
}

/// Colour ramp interpolation (Blender ColorRamp).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RampInterp {
    Constant,
    Linear,
    Ease,
    Cardinal,
    Bspline,
}

/// Colour ramp (toon bands).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ramp {
    pub id: Id,
    pub name: String,
    pub interp: RampInterp,
    pub stops: Vec<Stop>,
}

/// Ramp stop: position and linear RGBA.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stop {
    pub pos: f32,
    pub color: [f32; 4],
}

// ---------------------------------------------------------------- animation

/// Skin: joints and inverse bind matrices.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Skin {
    pub id: Id,
    pub name: String,
    pub joints: Vec<Id>,
    pub root: Option<Id>,
    pub ibm: Ibm,
}

/// Inverse bind matrices.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ibm {
    Identity,
    /// Computed from the joints' current world transforms.
    Rest,
    /// `file.glb#skin:Name`.
    Ref(AssetRef),
}

/// Keyframe interpolation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Interp {
    Step,
    Linear,
    Cubic,
}

/// Animated property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Prop {
    Pos,
    /// Euler XYZ, rad.
    Rot,
    /// Quaternion `[x, y, z, w]`.
    Quat,
    Scale,
    /// Morph weights (width = target count).
    Morph,
    /// Camera focus distance, m.
    Focus,
    Fstop,
    Lens,
    /// Camera shift, x and y.
    Shift,
    /// Light power (W, or lux for sun).
    Power,
    /// Light colour.
    Color,
    /// Visibility: 1 shown, 0 hidden (always stepped).
    Vis,
}

impl Prop {
    /// All properties.
    pub const ALL: [Prop; 12] = [
        Prop::Pos,
        Prop::Rot,
        Prop::Quat,
        Prop::Scale,
        Prop::Morph,
        Prop::Focus,
        Prop::Fstop,
        Prop::Lens,
        Prop::Shift,
        Prop::Power,
        Prop::Color,
        Prop::Vis,
    ];

    /// `.kiln` name.
    ///
    /// ```
    /// assert_eq!(kiln_ir::Prop::Quat.key(), "quat");
    /// ```
    pub fn key(self) -> &'static str {
        match self {
            Prop::Pos => "pos",
            Prop::Rot => "rot",
            Prop::Quat => "quat",
            Prop::Scale => "scale",
            Prop::Morph => "morph",
            Prop::Focus => "focus",
            Prop::Fstop => "fstop",
            Prop::Lens => "lens",
            Prop::Shift => "shift",
            Prop::Power => "power",
            Prop::Color => "color",
            Prop::Vis => "vis",
        }
    }

    /// Channel group: an inline track replaces a file clip's channels of the same group on the
    /// same object (`rot` and `quat` are one group).
    ///
    /// ```
    /// use kiln_ir::Prop;
    /// assert_eq!(Prop::Rot.group(), Prop::Quat.group());
    /// assert_ne!(Prop::Pos.group(), Prop::Scale.group());
    /// ```
    pub fn group(self) -> Prop {
        match self {
            Prop::Quat => Prop::Rot,
            p => p,
        }
    }

    /// Fixed value width (`None` for morph weights).
    ///
    /// ```
    /// assert_eq!(kiln_ir::Prop::Pos.width(), Some(3));
    /// ```
    pub fn width(self) -> Option<usize> {
        match self {
            Prop::Pos | Prop::Rot | Prop::Scale | Prop::Color => Some(3),
            Prop::Quat => Some(4),
            Prop::Shift => Some(2),
            Prop::Morph => None,
            _ => Some(1),
        }
    }
}

/// One keyframe track. `values` holds `width` floats per key (x3 for cubic: in-tangent, value, out-tangent).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub target: Id,
    pub prop: Prop,
    pub interp: Interp,
    /// Key times in frames.
    pub times: Vec<f32>,
    pub values: Vec<f32>,
}

impl Track {
    /// Floats per key (derived from the arrays).
    ///
    /// ```
    /// use kiln_ir::*;
    /// let t = Track { target: Id(1), prop: Prop::Pos, interp: Interp::Linear, times: vec![0.0, 1.0], values: vec![0.0; 6] };
    /// assert_eq!(t.width(), 3);
    /// ```
    pub fn width(&self) -> usize {
        let per = if self.interp == Interp::Cubic { 3 } else { 1 };
        if self.times.is_empty() {
            return self.prop.width().unwrap_or(0);
        }
        self.values.len() / (self.times.len() * per)
    }
}

/// Animation clip: tracks loaded from a glTF animation (`src`) and/or inline tracks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: Id,
    pub name: String,
    /// `file.glb#anim:Name`.
    pub src: Option<AssetRef>,
    /// Source node name -> object, where the names differ.
    pub bind: Vec<(String, Id)>,
    pub tracks: Vec<Track>,
    pub extras: Extras,
}

// ---------------------------------------------------------------- timeline, render, world

/// Frame rate, frame range and shots.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub fps: f32,
    pub start: i32,
    pub end: i32,
    pub shots: Vec<Shot>,
}

impl Default for Timeline {
    fn default() -> Self {
        Timeline {
            fps: 30.0,
            start: 0,
            end: 59,
            shots: vec![],
        }
    }
}

/// A shot: frame range with a camera. Cuts are the shot boundaries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shot {
    pub id: Id,
    pub name: String,
    pub start: i32,
    pub end: i32,
    pub camera: Option<Id>,
    /// Shot taken from another scene file (sequence strips).
    pub ext: Option<ExtShot>,
    pub extras: Extras,
}

/// External scene source of a shot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtShot {
    pub scene: String,
    pub camera: String,
    /// First source frame.
    pub src: i32,
}

/// Render mode (PLAN 7.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Fast,
    Pt,
    Blender,
}

/// Denoiser for path-traced (`mode=pt`) renders: `render denoise=oidn|kiln|off`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Denoise {
    /// Intel Open Image Denoise when the library is found (`KILN_OIDN`), else [`Denoise::Kiln`].
    #[default]
    Oidn,
    /// Kiln's own denoiser (the renderer's built-in one).
    Kiln,
    /// No denoising.
    Off,
}

impl Denoise {
    /// All values in `.kiln` order.
    pub const ALL: [Denoise; 3] = [Denoise::Oidn, Denoise::Kiln, Denoise::Off];

    /// The `.kiln` / MCP name.
    ///
    /// ```
    /// assert_eq!(kiln_ir::Denoise::default().as_str(), "oidn");
    /// assert_eq!(kiln_ir::Denoise::parse("off"), Some(kiln_ir::Denoise::Off));
    /// ```
    pub fn as_str(self) -> &'static str {
        match self {
            Denoise::Oidn => "oidn",
            Denoise::Kiln => "kiln",
            Denoise::Off => "off",
        }
    }

    /// Parse a `.kiln` / MCP name.
    pub fn parse(s: &str) -> Option<Denoise> {
        Denoise::ALL.into_iter().find(|d| d.as_str() == s)
    }
}

/// Blender engine used by `mode=blender`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Eevee,
    Cycles,
    Workbench,
}

/// Render settings and colour management.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Render {
    pub mode: Mode,
    pub engine: Engine,
    pub res: [u32; 2],
    pub pct: u32,
    pub spp: u32,
    /// `spp` was set explicitly to the default value (so `samples=64` still overrides an engine's
    /// own default such as Cycles 128). The parser sets it only when `spp` equals the default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spp_set: bool,
    /// Path-tracer denoiser (`mode=pt`; default OIDN when available).
    #[serde(default, skip_serializing_if = "is_default_denoise")]
    pub denoise: Denoise,
    /// Motion blur: shutter time in frames, centred on the frame, as Blender's Motion Blur > Shutter (0.5 = a
    /// 180 degree shutter; 0 = off).
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub shutter: f32,
    pub transparent: bool,
    /// View transform (`AgX`, `Standard`, `Filmic`, ...).
    pub view: String,
    pub look: String,
    pub exposure: f32,
    pub gamma: f32,
    pub bloom: Option<Bloom>,
    /// Cycles light-path limits `[max, diffuse, glossy, transmission, transparent]`; `None` =
    /// [`Scene::bounces`] defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounces: Option<[u32; 5]>,
    pub extras: Extras,
    /// Compositor graph: `comp` lines in evaluation order, as kiln-comp prints them (kiln-lang
    /// validates and canonicalises them). The `bloom` line, when set, is node `bloom` ahead of these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comp: Vec<String>,
}

fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}

fn is_default_denoise(d: &Denoise) -> bool {
    *d == Denoise::Oidn
}

impl Default for Render {
    fn default() -> Self {
        Render {
            mode: Mode::Blender,
            engine: Engine::Eevee,
            res: [1920, 1080],
            pct: 100,
            spp: 64,
            spp_set: false,
            denoise: Denoise::Oidn,
            shutter: 0.0,
            transparent: false,
            view: "AgX".into(),
            look: "None".into(),
            exposure: 0.0,
            gamma: 1.0,
            bloom: None,
            bounces: None,
            extras: Extras::new(),
            comp: Vec::new(),
        }
    }
}

/// Bloom (Blender Glare node, type Bloom).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bloom {
    pub threshold: f32,
    pub smooth: f32,
    pub strength: f32,
    pub size: f32,
    /// Clamp maximum (0 = no clamp).
    pub max: f32,
    pub sat: f32,
    pub tint: [f32; 3],
}

impl Default for Bloom {
    fn default() -> Self {
        Bloom {
            threshold: 1.0,
            smooth: 0.1,
            strength: 1.0,
            size: 0.5,
            max: 0.0,
            sat: 1.0,
            tint: [1.0; 3],
        }
    }
}

/// World: background colour or HDRI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct World {
    pub color: [f32; 3],
    pub strength: f32,
    pub hdri: Option<String>,
    /// HDRI rotation, Euler XYZ rad.
    pub rot: [f32; 3],
    /// Strength of a soft studio gradient seen only by glossy rays (`None` = auto, see
    /// [`Scene::reflect`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reflect: Option<f32>,
    /// Uniform fog (Blender Principled Volume): in a box when [`Fog::bounds`] is set (Blender: a volume cube; light
    /// from outside reaches it through clear air), else filling the world (Blender: the world's Volume output, which
    /// also absorbs all sun and sky light in Cycles). `None` = clear air.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fog: Option<Fog>,
    pub extras: Extras,
}

/// Uniform world fog, Blender's Principled Volume: scattering `color x density`, absorption `(1 - color) x
/// density` per metre, Henyey-Greenstein phase. Forward scattering (`anisotropy` 0.5-0.8) gives sun shafts.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fog {
    /// Extinction per metre (Principled Volume `Density`).
    pub density: f32,
    /// Scattering colour (single-scattering albedo).
    pub color: [f32; 3],
    /// Henyey-Greenstein `g`, -0.95..0.95 (0 = isotropic, Blender's default).
    pub anisotropy: f32,
    /// Fog box, world min and max corners (`None` = the whole world).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[[f32; 3]; 2]>,
}

impl Default for Fog {
    fn default() -> Self {
        Fog {
            density: 0.0,
            color: [1.0; 3],
            anisotropy: 0.0,
            bounds: None,
        }
    }
}

impl Default for World {
    fn default() -> Self {
        World {
            color: [0.0508, 0.0508, 0.0508],
            strength: 1.0,
            hdri: None,
            rot: [0.0; 3],
            reflect: None,
            fog: None,
            extras: Extras::new(),
        }
    }
}

/// Line Art (Blender Grease Pencil modifier).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LineArt {
    pub id: Id,
    pub name: String,
    /// `scene`, `collection:<name>` or `object:<name>`.
    pub source: String,
    pub color: [f32; 4],
    pub radius: f32,
    pub opacity: f32,
    /// Crease threshold, rad.
    pub crease: f32,
    /// Enabled edge types (`contour`, `loose`, `crease`, `material`, `edge_mark`, `intersection`, ...).
    pub edges: Vec<String>,
    pub layer: String,
    pub material: String,
    pub extras: Extras,
}

/// A flat 2D shape in an image's unit square: centred, sizes in image widths.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "shape")]
pub enum Shape2 {
    Rect {
        w: f32,
        h: f32,
        round: f32,
    },
    Disc {
        r: f32,
    },
    /// `inner`: the hole's radius as a share of `r`.
    Ring {
        r: f32,
        inner: f32,
    },
    /// `inner`: the notch radius as a share of `r`; one tip points up.
    Star {
        r: f32,
        inner: f32,
        points: u32,
    },
    Poly {
        r: f32,
        sides: u32,
    },
}

impl Shape2 {
    /// Shape names, as written in `.kiln`.
    pub const NAMES: [&'static str; 5] = ["rect", "disc", "ring", "star", "poly"];

    /// Defaults for a shape name (a margin of 5% of the image round it).
    ///
    /// ```
    /// assert_eq!(kiln_ir::Shape2::default_of("disc"), Some(kiln_ir::Shape2::Disc { r: 0.45 }));
    /// ```
    pub fn default_of(name: &str) -> Option<Shape2> {
        Some(match name {
            "rect" => Shape2::Rect {
                w: 0.9,
                h: 0.9,
                round: 0.0,
            },
            "disc" => Shape2::Disc { r: 0.45 },
            "ring" => Shape2::Ring {
                r: 0.45,
                inner: 0.6,
            },
            "star" => Shape2::Star {
                r: 0.45,
                inner: 0.4,
                points: 5,
            },
            "poly" => Shape2::Poly { r: 0.45, sides: 6 },
            _ => return None,
        })
    }

    pub fn name(&self) -> &'static str {
        match self {
            Shape2::Rect { .. } => "rect",
            Shape2::Disc { .. } => "disc",
            Shape2::Ring { .. } => "ring",
            Shape2::Star { .. } => "star",
            Shape2::Poly { .. } => "poly",
        }
    }
}

/// `tex <name> <shape> ...`: a generated image, written to [`Texture::file`] next to the scene
/// by `kiln_io::tex2d`: a 2D shape filled with one colour, or a top-to-bottom gradient from
/// `fill` to `fill2`, on `bg` (transparent by default). Materials use it by name
/// (`base_tex=<name>`). Agent test v8 motion: 4 `run` calls read or redrew card textures with
/// numpy (a five-pointed star) because nothing in `.kiln` made one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Texture {
    pub id: Id,
    pub name: String,
    pub shape: Shape2,
    /// Width and height, px.
    pub size: u32,
    /// Linear RGBA.
    pub fill: [f32; 4],
    pub fill2: Option<[f32; 4]>,
    pub bg: [f32; 4],
    pub extras: Extras,
}

impl Texture {
    pub fn new(id: Id, name: &str) -> Texture {
        Texture {
            id,
            name: name.into(),
            shape: Shape2::Disc { r: 0.45 },
            size: 512,
            fill: [1.0; 4],
            fill2: None,
            bg: [0.0; 4],
            extras: Extras::new(),
        }
    }

    /// The image file, relative to the scene: `tex/<name>.png`.
    ///
    /// ```
    /// assert_eq!(kiln_ir::Texture::new(kiln_ir::Id(1), "star5").file(), "tex/star5.png");
    /// ```
    pub fn file(&self) -> String {
        format!("tex/{}.png", self.name)
    }
}

/// Line Art edge type names.
pub const EDGE_TYPES: [&str; 8] = [
    "contour",
    "loose",
    "crease",
    "material",
    "edge_mark",
    "intersection",
    "light_contour",
    "shadow",
];

impl LineArt {
    /// Blender defaults.
    ///
    /// ```
    /// let la = kiln_ir::LineArt::new(kiln_ir::Id(1), "Lines");
    /// assert_eq!(la.source, "scene");
    /// ```
    pub fn new(id: Id, name: &str) -> LineArt {
        LineArt {
            id,
            name: name.into(),
            source: "scene".into(),
            color: [0.0, 0.0, 0.0, 1.0],
            radius: 0.0025,
            opacity: 1.0,
            crease: 140f32.to_radians(),
            edges: ["contour", "loose", "crease", "edge_mark", "intersection"]
                .map(String::from)
                .to_vec(),
            layer: "Lines".into(),
            material: String::new(),
            extras: Extras::new(),
        }
    }
}

// ---------------------------------------------------------------- scene

/// The scene: single source of truth. Entity vectors are kept in canonical print order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub name: String,
    pub rev: u64,
    pub next_id: u64,
    pub timeline: Timeline,
    pub render: Render,
    pub world: World,
    pub ramps: Vec<Ramp>,
    pub materials: Vec<Material>,
    pub meshes: Vec<Mesh>,
    pub objects: Vec<Object>,
    pub skins: Vec<Skin>,
    pub clips: Vec<Clip>,
    pub lineart: Vec<LineArt>,
    /// Generated images (`tex` lines).
    #[serde(default)]
    pub textures: Vec<Texture>,
    /// Physics world (`physics` line); `None` = the defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics: Option<crate::phys::Physics>,
    /// `code` lines, run by kiln-code. What they make is not listed here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub code: Vec<crate::code::Code>,
    pub extras: Extras,
}

/// Id and name lookups, built on demand.
pub struct Index<'a> {
    pub by_id: HashMap<Id, (Kind, usize)>,
    pub by_name: HashMap<(Kind, &'a str), Id>,
}

impl<'a> Index<'a> {
    /// Id of a named entity.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let id = s.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A"));
    /// assert_eq!(s.index().find(kiln_ir::Kind::Object, "A"), Some(id));
    /// ```
    pub fn find(&self, kind: Kind, name: &str) -> Option<Id> {
        self.by_name.get(&(kind, name)).copied()
    }
}

impl Scene {
    /// Strength of the reflection-only studio gradient: `world reflect=`, else auto: 1 when the
    /// world is a dark plain colour (no HDRI, luminance < 0.05) and a material is polished metal,
    /// which would mirror black (agent test v3 motion: the "silver" prism read as a dark outline;
    /// Blender renders it the same), else 0.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// s.world.color = [0.012, 0.015, 0.035];
    /// let mut m = kiln_ir::Material::new(kiln_ir::Id(1), "chrome");
    /// (m.metal, m.rough) = (1.0, 0.2);
    /// s.materials.push(m);
    /// assert_eq!(s.reflect(), 1.0);
    /// s.world.reflect = Some(0.0);
    /// assert_eq!(s.reflect(), 0.0);
    /// s.world = Default::default();
    /// assert_eq!(s.reflect(), 0.0);
    /// ```
    pub fn reflect(&self) -> f32 {
        if let Some(r) = self.world.reflect {
            return r.max(0.0);
        }
        let w = self.world.color;
        let lum = (0.2126 * w[0] + 0.7152 * w[1] + 0.0722 * w[2]) * self.world.strength;
        let polished = self.materials.iter().any(|m| {
            let emissive = m.emit_strength > 0.0 && m.emit.iter().any(|&c| c > 0.0);
            m.metal >= 0.7 && m.rough < 0.35 && !emissive
        });
        if self.world.hdri.is_none() && lum < 0.05 && polished {
            1.0
        } else {
            0.0
        }
    }

    /// Cycles bounce limits `[max, diffuse, glossy, transmission, transparent]`: `render x=
    /// {"cycles":{"glossy_bounces":..}}` over `render bounces=` over the default. The default is
    /// Blender's (12,4,4,12,8), except with glass (a transmissive material): 16,4,16,16,8, since 4
    /// glossy bounces render thick glass black (agent test v3 product).
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// s.materials.push(kiln_ir::Material::new(kiln_ir::Id(1), "a"));
    /// assert_eq!(s.bounces(), [12, 4, 4, 12, 8]);
    /// s.materials[0].transmission = 1.0;
    /// assert_eq!(s.bounces(), [16, 4, 16, 16, 8]);
    /// s.render.bounces = Some([8, 2, 8, 8, 8]);
    /// s.render.extras.insert("cycles".into(), serde_json::json!({"glossy_bounces": 3}));
    /// assert_eq!(s.bounces(), [8, 2, 3, 8, 8]);
    /// ```
    pub fn bounces(&self) -> [u32; 5] {
        let glass = self.materials.iter().any(|m| m.transmission > 0.0);
        let mut b = self.render.bounces.unwrap_or(if glass {
            [16, 4, 16, 16, 8]
        } else {
            [12, 4, 4, 12, 8]
        });
        if let Some(c) = self.render.extras.get("cycles") {
            let keys = [
                "max_bounces",
                "diffuse_bounces",
                "glossy_bounces",
                "transmission_bounces",
                "transparent_max_bounces",
            ];
            for (i, k) in keys.iter().enumerate() {
                if let Some(v) = c.get(*k).and_then(|v| v.as_u64()) {
                    b[i] = v as u32;
                }
            }
        }
        b
    }

    /// Empty scene with defaults.
    ///
    /// ```
    /// let s = kiln_ir::Scene::new("shot01");
    /// assert_eq!((s.rev, s.next_id), (0, 1));
    /// ```
    pub fn new(name: &str) -> Scene {
        Scene {
            name: name.into(),
            rev: 0,
            next_id: 1,
            timeline: Timeline::default(),
            render: Render::default(),
            world: World::default(),
            ramps: vec![],
            materials: vec![],
            meshes: vec![],
            objects: vec![],
            skins: vec![],
            clips: vec![],
            lineart: vec![],
            textures: vec![],
            physics: None,
            code: vec![],
            extras: Extras::new(),
        }
    }

    /// Allocate a fresh id.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// assert_eq!(s.alloc_id(), kiln_ir::Id(1));
    /// ```
    pub fn alloc_id(&mut self) -> Id {
        let id = Id(self.next_id);
        self.next_id += 1;
        id
    }

    /// Append an object with a fresh id (no validation; use a [`crate::Tx`] for checked edits).
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let id = s.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A"));
    /// assert_eq!(s.objects[0].id, id);
    /// ```
    pub fn add_object(&mut self, mut o: Object) -> Id {
        o.id = self.alloc_id();
        self.objects.push(o);
        self.objects.last().unwrap().id
    }

    /// Id/name index over every entity.
    ///
    /// ```
    /// let s = kiln_ir::Scene::new("s");
    /// assert!(s.index().by_id.is_empty());
    /// ```
    pub fn index(&self) -> Index<'_> {
        let mut by_id = HashMap::new();
        let mut by_name = HashMap::new();
        for (i, e) in self.ramps.iter().enumerate() {
            by_id.insert(e.id, (Kind::Ramp, i));
            by_name.insert((Kind::Ramp, e.name.as_str()), e.id);
        }
        for (i, e) in self.materials.iter().enumerate() {
            by_id.insert(e.id, (Kind::Material, i));
            by_name.insert((Kind::Material, e.name.as_str()), e.id);
        }
        for (i, e) in self.meshes.iter().enumerate() {
            by_id.insert(e.id, (Kind::Mesh, i));
            by_name.insert((Kind::Mesh, e.name.as_str()), e.id);
        }
        for (i, e) in self.objects.iter().enumerate() {
            by_id.insert(e.id, (Kind::Object, i));
            by_name.insert((Kind::Object, e.name.as_str()), e.id);
        }
        for (i, e) in self.skins.iter().enumerate() {
            by_id.insert(e.id, (Kind::Skin, i));
            by_name.insert((Kind::Skin, e.name.as_str()), e.id);
        }
        for (i, e) in self.clips.iter().enumerate() {
            by_id.insert(e.id, (Kind::Clip, i));
            by_name.insert((Kind::Clip, e.name.as_str()), e.id);
        }
        for (i, e) in self.timeline.shots.iter().enumerate() {
            by_id.insert(e.id, (Kind::Shot, i));
            by_name.insert((Kind::Shot, e.name.as_str()), e.id);
        }
        for (i, e) in self.lineart.iter().enumerate() {
            by_id.insert(e.id, (Kind::LineArt, i));
            by_name.insert((Kind::LineArt, e.name.as_str()), e.id);
        }
        for (i, e) in self.textures.iter().enumerate() {
            by_id.insert(e.id, (Kind::Texture, i));
            by_name.insert((Kind::Texture, e.name.as_str()), e.id);
        }
        Index { by_id, by_name }
    }

    /// Id of the entity `name` of `kind`.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let id = s.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "Cam"));
    /// assert_eq!(s.find(kiln_ir::Kind::Object, "Cam"), Some(id));
    /// ```
    pub fn find(&self, kind: Kind, name: &str) -> Option<Id> {
        self.entities(kind)
            .find(|(_, n)| *n == name)
            .map(|(id, _)| id)
    }

    /// `(id, name)` of every entity of a kind, in order.
    ///
    /// ```
    /// let s = kiln_ir::Scene::new("s");
    /// assert_eq!(s.entities(kiln_ir::Kind::Mesh).count(), 0);
    /// ```
    pub fn entities(&self, kind: Kind) -> Box<dyn Iterator<Item = (Id, &str)> + '_> {
        match kind {
            Kind::Ramp => Box::new(self.ramps.iter().map(|e| (e.id, e.name.as_str()))),
            Kind::Material => Box::new(self.materials.iter().map(|e| (e.id, e.name.as_str()))),
            Kind::Mesh => Box::new(self.meshes.iter().map(|e| (e.id, e.name.as_str()))),
            Kind::Object => Box::new(self.objects.iter().map(|e| (e.id, e.name.as_str()))),
            Kind::Skin => Box::new(self.skins.iter().map(|e| (e.id, e.name.as_str()))),
            Kind::Clip => Box::new(self.clips.iter().map(|e| (e.id, e.name.as_str()))),
            Kind::Shot => Box::new(self.timeline.shots.iter().map(|e| (e.id, e.name.as_str()))),
            Kind::LineArt => Box::new(self.lineart.iter().map(|e| (e.id, e.name.as_str()))),
            Kind::Texture => Box::new(self.textures.iter().map(|e| (e.id, e.name.as_str()))),
        }
    }

    /// Kind and name of an id.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let id = s.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A"));
    /// assert_eq!(s.name_of(id), Some((kiln_ir::Kind::Object, "A")));
    /// ```
    pub fn name_of(&self, id: Id) -> Option<(Kind, &str)> {
        Kind::ALL.iter().find_map(|&k| {
            self.entities(k)
                .find(|(i, _)| *i == id)
                .map(|(_, n)| (k, n))
        })
    }

    /// Object by id.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let id = s.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A"));
    /// assert_eq!(s.object(id).unwrap().name, "A");
    /// ```
    pub fn object(&self, id: Id) -> Option<&Object> {
        self.objects.iter().find(|o| o.id == id)
    }

    /// Mutable object by id.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let id = s.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A"));
    /// s.object_mut(id).unwrap().visible = false;
    /// ```
    pub fn object_mut(&mut self, id: Id) -> Option<&mut Object> {
        self.objects.iter_mut().find(|o| o.id == id)
    }

    /// Material by id.
    ///
    /// ```
    /// let s = kiln_ir::Scene::new("s");
    /// assert!(s.material(kiln_ir::Id(3)).is_none());
    /// ```
    pub fn material(&self, id: Id) -> Option<&Material> {
        self.materials.iter().find(|o| o.id == id)
    }

    /// Mesh by id.
    ///
    /// ```
    /// let s = kiln_ir::Scene::new("s");
    /// assert!(s.mesh(kiln_ir::Id(3)).is_none());
    /// ```
    pub fn mesh(&self, id: Id) -> Option<&Mesh> {
        self.meshes.iter().find(|o| o.id == id)
    }

    /// Camera for a frame: the shot covering it, else the first camera object.
    ///
    /// ```
    /// let s = kiln_ir::Scene::new("s");
    /// assert_eq!(s.active_camera(0), None);
    /// ```
    pub fn active_camera(&self, frame: i32) -> Option<Id> {
        let shot = self
            .timeline
            .shots
            .iter()
            .find(|s| frame >= s.start && frame <= s.end && s.camera.is_some());
        shot.and_then(|s| s.camera).or_else(|| {
            self.objects
                .iter()
                .find(|o| matches!(o.kind, ObjKind::Camera(_)))
                .map(|o| o.id)
        })
    }

    /// Look through the camera `name` in every frame, whatever the shots say. False when there is none of that name.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// for n in ["A", "B"] {
    ///     let mut o = kiln_ir::Object::new(kiln_ir::Id(0), n);
    ///     o.kind = kiln_ir::ObjKind::Camera(Default::default());
    ///     s.add_object(o);
    /// }
    /// assert!(s.look_through("B") && !s.look_through("C"));
    /// assert_eq!(s.active_camera(7), Some(s.objects[1].id));
    /// ```
    pub fn look_through(&mut self, name: &str) -> bool {
        let is = |o: &&Object| o.name == name && matches!(o.kind, ObjKind::Camera(_));
        let Some(id) = self.objects.iter().find(is).map(|o| o.id) else { return false };
        let (start, end) = (i32::MIN, i32::MAX);
        self.timeline.shots = vec![Shot { id: Id(0), name: name.into(), start, end, camera: Some(id), ext: None, extras: Default::default() }];
        true
    }

    /// World matrices of all objects (rest pose, no animation).
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let id = s.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A"));
    /// assert_eq!(s.world_matrices()[&id], kiln_ir::math::IDENTITY);
    /// ```
    pub fn world_matrices(&self) -> HashMap<Id, Mat4> {
        let pos: HashMap<Id, usize> = self
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| (o.id, i))
            .collect();
        let mut out: HashMap<Id, Mat4> = HashMap::with_capacity(self.objects.len());
        fn go(
            s: &Scene,
            pos: &HashMap<Id, usize>,
            out: &mut HashMap<Id, Mat4>,
            i: usize,
            depth: usize,
        ) -> Mat4 {
            let o = &s.objects[i];
            if let Some(m) = out.get(&o.id) {
                return *m;
            }
            let local = o.xf.matrix();
            let m = match o.parent.and_then(|p| pos.get(&p)) {
                Some(&pi) if depth < 10_000 => {
                    math::mat4_mul(&go(s, pos, out, pi, depth + 1), &local)
                }
                _ => local,
            };
            out.insert(o.id, m);
            m
        }
        for i in 0..self.objects.len() {
            go(self, &pos, &mut out, i, 0);
        }
        out
    }

    /// Rewrite every id (entity ids and references) through `f`.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// s.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A"));
    /// s.remap_ids(&mut |id| kiln_ir::Id(id.0 + 10));
    /// assert_eq!(s.objects[0].id, kiln_ir::Id(11));
    /// ```
    pub fn remap_ids(&mut self, f: &mut dyn FnMut(Id) -> Id) {
        let opt = |o: &mut Option<Id>, f: &mut dyn FnMut(Id) -> Id| {
            if let Some(i) = o {
                *i = f(*i);
            }
        };
        for r in &mut self.ramps {
            r.id = f(r.id);
        }
        for m in &mut self.materials {
            m.id = f(m.id);
            opt(&mut m.toon, f);
        }
        for m in &mut self.meshes {
            m.id = f(m.id);
            m.mats.iter_mut().for_each(|i| *i = f(*i));
        }
        for o in &mut self.objects {
            o.id = f(o.id);
            opt(&mut o.parent, f);
            opt(&mut o.armature, f);
            for i in o.phys.iter_mut().flat_map(|p| p.ids_mut()) {
                *i = f(*i);
            }
            o.mats.iter_mut().for_each(|i| *i = f(*i));
            match &mut o.kind {
                ObjKind::Mesh(mi) => {
                    mi.mesh = f(mi.mesh);
                    opt(&mut mi.skin, f);
                    if let Some(ol) = &mut mi.outline {
                        opt(&mut ol.ink, f);
                    }
                }
                ObjKind::Camera(c) => {
                    if let Some(d) = &mut c.dof {
                        opt(&mut d.focus_obj, f);
                    }
                    for m in &mut c.moves {
                        opt(&mut m.of, f);
                        for v in &mut m.via {
                            if let crate::moves::Via::Obj(i) = v {
                                *i = f(*i);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for s in &mut self.skins {
            s.id = f(s.id);
            s.joints.iter_mut().for_each(|i| *i = f(*i));
            opt(&mut s.root, f);
        }
        for c in &mut self.clips {
            c.id = f(c.id);
            c.bind.iter_mut().for_each(|(_, i)| *i = f(*i));
            c.tracks.iter_mut().for_each(|t| t.target = f(t.target));
        }
        for s in &mut self.timeline.shots {
            s.id = f(s.id);
            opt(&mut s.camera, f);
        }
        for l in &mut self.lineart {
            l.id = f(l.id);
        }
        for t in &mut self.textures {
            t.id = f(t.id);
        }
    }

    /// Renumber ids 1.. in canonical order (ramps, materials, meshes, objects, skins, clips, shots, line art).
    /// Parsing and importing end with this, so equal scenes get equal ids.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// s.next_id = 50;
    /// s.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A"));
    /// s.canonical_ids();
    /// assert_eq!((s.objects[0].id, s.next_id), (kiln_ir::Id(1), 2));
    /// ```
    pub fn canonical_ids(&mut self) {
        self.hierarchy_order();
        let mut map = HashMap::new();
        let mut n = 1u64;
        for k in Kind::ALL {
            for (id, _) in self.entities(k).collect::<Vec<_>>() {
                map.insert(id, Id(n));
                n += 1;
            }
        }
        self.remap_ids(&mut |id| *map.get(&id).unwrap_or(&id));
        self.next_id = n;
    }

    /// Reorder objects into hierarchy order (depth-first pre-order; roots and siblings keep their
    /// relative order). Part of the canonical form, so text, glTF export and re-import agree on order.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let a = s.add_object(Object::new(Id(0), "A"));
    /// s.add_object(Object::new(Id(0), "B"));
    /// let mut c = Object::new(Id(0), "C");
    /// c.parent = Some(a);
    /// s.add_object(c);
    /// s.hierarchy_order();
    /// assert_eq!(s.objects.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(), ["A", "C", "B"]);
    /// ```
    pub fn hierarchy_order(&mut self) {
        let n = self.objects.len();
        let pos: HashMap<Id, usize> = self
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| (o.id, i))
            .collect();
        let mut kids: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut roots = Vec::new();
        for (i, o) in self.objects.iter().enumerate() {
            match o.parent.and_then(|p| pos.get(&p)) {
                Some(&pi) => kids[pi].push(i),
                None => roots.push(i),
            }
        }
        let mut order = Vec::with_capacity(n);
        let mut seen = vec![false; n];
        let mut stack: Vec<usize> = roots.into_iter().rev().collect();
        while let Some(i) = stack.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            order.push(i);
            stack.extend(kids[i].iter().rev());
        }
        order.extend((0..n).filter(|i| !seen[*i]));
        if order.iter().enumerate().all(|(k, i)| k == *i) {
            return;
        }
        let mut old: Vec<Option<Object>> = std::mem::take(&mut self.objects)
            .into_iter()
            .map(Some)
            .collect();
        self.objects = order.iter().map(|&i| old[i].take().unwrap()).collect();
    }

    /// Give entities the ids of same-kind, same-name entities in `old`; new names get fresh ids
    /// above `old.next_id`. Used when a whole `.kiln` text replaces a live scene. Keeps `old.rev`.
    ///
    /// ```
    /// let mut old = kiln_ir::Scene::new("s");
    /// old.next_id = 7;
    /// let a = old.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A"));
    /// let mut new = kiln_ir::Scene::new("s");
    /// new.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "B"));
    /// new.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A"));
    /// new.adopt_ids(&old);
    /// assert_eq!(new.objects[1].id, a);
    /// assert_eq!(new.objects[0].id, kiln_ir::Id(8));
    /// ```
    pub fn adopt_ids(&mut self, old: &Scene) {
        let oi = old.index();
        let mut next = old.next_id.max(1);
        let mut map = HashMap::new();
        for k in Kind::ALL {
            for (id, name) in self.entities(k).collect::<Vec<_>>() {
                let nid = match oi.find(k, name) {
                    Some(o) => o,
                    None => {
                        next += 1;
                        Id(next - 1)
                    }
                };
                map.insert(id, nid);
            }
        }
        self.remap_ids(&mut |id| *map.get(&id).unwrap_or(&id));
        self.next_id = next;
        self.rev = old.rev;
    }

    /// Materials object `o` renders with: its mesh's, with the object's overrides on top.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let mut tx = s.begin();
    /// let a = tx.add_material(Material::new(Id(0), "a")).unwrap();
    /// let b = tx.add_material(Material::new(Id(0), "b")).unwrap();
    /// let cube = MeshSrc::Prim(Prim::default_of("cube").unwrap());
    /// let m = tx.add_mesh(Mesh { id: Id(0), name: "m".into(), src: cube, mats: vec![a, a], targets: vec![], extras: Extras::new() }).unwrap();
    /// for (n, over) in [("A", vec![]), ("B", vec![b])] {
    ///     let mut o = Object::new(Id(0), n);
    ///     o.kind = ObjKind::Mesh(MeshInst { mesh: m, skin: None, morph: vec![], outline: None });
    ///     o.mats = over;
    ///     tx.add_object(o).unwrap();
    /// }
    /// tx.commit().unwrap();
    /// assert_eq!(s.obj_mats(&s.objects[0]), vec![a, a]);
    /// assert_eq!(s.obj_mats(&s.objects[1]), vec![b, a]);
    /// ```
    pub fn obj_mats(&self, o: &Object) -> Vec<Id> {
        let mut m = match &o.kind {
            ObjKind::Mesh(mi) => self
                .mesh(mi.mesh)
                .map(|m| m.mats.clone())
                .unwrap_or_default(),
            _ => vec![],
        };
        for (i, id) in o.mats.iter().enumerate() {
            match m.get_mut(i) {
                Some(x) => *x = *id,
                None => m.push(*id),
            }
        }
        m
    }

    /// The scene with every material override turned into a mesh copy named `<mesh>~<object>`
    /// (objects with the same mesh and overrides share one copy), for consumers that bind
    /// materials per mesh (glTF export, Cycles XML). Borrowed when nothing is overridden.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let mut tx = s.begin();
    /// let a = tx.add_material(Material::new(Id(0), "a")).unwrap();
    /// let b = tx.add_material(Material::new(Id(0), "b")).unwrap();
    /// let cube = MeshSrc::Prim(Prim::default_of("cube").unwrap());
    /// let m = tx.add_mesh(Mesh { id: Id(0), name: "m".into(), src: cube, mats: vec![a, a], targets: vec![], extras: Extras::new() }).unwrap();
    /// for (n, over) in [("A", vec![]), ("B", vec![b])] {
    ///     let mut o = Object::new(Id(0), n);
    ///     o.kind = ObjKind::Mesh(MeshInst { mesh: m, skin: None, morph: vec![], outline: None });
    ///     o.mats = over;
    ///     tx.add_object(o).unwrap();
    /// }
    /// tx.commit().unwrap();
    /// let l = s.lower_mat_overrides();
    /// assert_eq!(l.meshes.len(), 2);
    /// assert_eq!((l.meshes[1].name.as_str(), l.meshes[1].mats.clone()), ("m~B", vec![b, a]));
    /// assert!(l.objects.iter().all(|o| o.mats.is_empty()));
    /// assert!(l.validate().is_empty());
    /// assert!(matches!(kiln_ir::Scene::new("x").lower_mat_overrides(), std::borrow::Cow::Borrowed(_)));
    /// ```
    pub fn lower_mat_overrides(&self) -> std::borrow::Cow<'_, Scene> {
        if self.objects.iter().all(|o| o.mats.is_empty()) {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut s = self.clone();
        let mut made: HashMap<(Id, Vec<Id>), Id> = HashMap::new();
        for i in 0..s.objects.len() {
            if s.objects[i].mats.is_empty() {
                continue;
            }
            let eff = s.obj_mats(&s.objects[i]);
            s.objects[i].mats.clear();
            let ObjKind::Mesh(mi) = &s.objects[i].kind else {
                continue;
            };
            let mid = mi.mesh;
            let Some(base) = s.mesh(mid).cloned() else {
                continue;
            };
            if base.mats == eff {
                continue;
            }
            let copy = match made.get(&(mid, eff.clone())) {
                Some(c) => *c,
                None => {
                    let mut m = base;
                    m.id = Id(s.next_id);
                    s.next_id += 1;
                    m.name = format!("{}~{}", m.name, s.objects[i].name);
                    m.mats = eff.clone();
                    let id = m.id;
                    s.meshes.push(m);
                    made.insert((mid, eff), id);
                    id
                }
            };
            if let ObjKind::Mesh(mi) = &mut s.objects[i].kind {
                mi.mesh = copy;
            }
        }
        std::borrow::Cow::Owned(s)
    }
}

//! Kiln IR -> bpy script. The script is a list of short calls into `py/kiln_rt.py`, deterministic
//! for a given scene. Assets referenced by glTF go through Blender's own glTF importer (meshes,
//! skins, armatures, glTF animations, images); everything else is built from the IR.
use crate::glbinfo::{GlbInfo, NodeKind};
use crate::pyfmt::{call, f, fs};
use crate::BridgeError;
use kiln_cycles::graph::{self, Bl, Graph, Kind as GK, Val};
use kiln_cycles::imgcache::{fnv, write_atomic, ImageCache};
use kiln_io::glb::{self, Assets, Frag};
use kiln_ir::camera::{Eyes, Layout, Pano, Stereo};
use kiln_ir::math::{mat4_mul, Mat4};
use kiln_ir::{
    AlphaMode, AreaShape, AssetRef, Camera, Change, ChangeSet, Filter, Ibm, Id, Interp, Kind,
    Light, LightKind, Material, MeshSrc, ObjKind, Object, Proj, Prop, Scene, SensorFit, Transform,
    Wrap,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Compile options.
#[derive(Clone, Debug, Default)]
pub struct Opts {
    /// Build every material from the shared graph instead of reusing the importer's.
    pub native_materials: bool,
    /// Where extracted images and binary meshes are written.
    pub cache: PathBuf,
}

/// How a material is realised in Blender.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MatMode {
    /// The glTF importer's material (IR equals the asset).
    Asset,
    /// Built from [`kiln_cycles::graph`].
    Native,
}

/// Where an IR object lives in Blender.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjSrc {
    /// An imported object (file, glTF node) kept as this IR object.
    Adopted(String, usize),
    /// A joint: a bone of an imported armature.
    Joint(String, usize),
    /// Created from the IR.
    Native,
}

/// Counts for reports.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Stats {
    pub assets: usize,
    pub adopted: usize,
    pub native_objects: usize,
    pub joints: usize,
    pub asset_mats: usize,
    pub native_mats: usize,
    pub native_meshes: usize,
    pub script_bytes: usize,
}

/// What a load decided; deltas are compiled against it.
pub struct Plan {
    pub base: PathBuf,
    pub opts: Opts,
    /// Imported glTF files (absolute, normalised), in import order.
    pub files: Vec<String>,
    pub info: HashMap<String, GlbInfo>,
    pub objs: HashMap<Id, ObjSrc>,
    pub mats: HashMap<Id, MatMode>,
    /// Asset-side local matrix of adopted objects (IR conventions; what the importer built).
    pub l_asset: HashMap<Id, Mat4>,
}

/// A compiled script.
pub struct Compiled {
    pub script: String,
    pub notes: Vec<String>,
    pub stats: Stats,
}

/// Absolute, normalised path of an asset file named in a scene at `base`.
///
/// ```
/// use std::path::Path;
/// assert_eq!(kiln_bridge::compile::abs_file(Path::new("/a/b"), "../c.glb"), "/a/c.glb");
/// ```
pub fn abs_file(base: &Path, file: &str) -> String {
    let p = Path::new(file);
    let j = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    glb::normalize(&j.to_string_lossy())
}

fn is_gltf(file: &str) -> bool {
    let l = file.to_ascii_lowercase();
    l.ends_with(".glb") || l.ends_with(".gltf")
}

/// `[[pos], [rot], [scale]]`, what `kiln_rt.M` takes.
pub fn xf_val(t: &Transform) -> Value {
    json!([fs(&t.pos), fs(&t.rot), fs(&t.scale)])
}

fn xf_eq(a: &Transform, b: &Transform) -> bool {
    m_eq(&a.matrix(), &b.matrix())
}

fn m_eq(a: &Mat4, b: &Mat4) -> bool {
    (0..4).all(|i| (0..4).all(|j| (a[i][j] - b[i][j]).abs() < 1e-5))
}

/// A matrix as 16 row-major floats (`kiln_rt.M` takes both forms).
fn m_val(m: &Mat4) -> Value {
    json!(m.iter().flatten().copied().collect::<Vec<f64>>())
}

/// +90 degrees about X (kiln-io's light/camera convention), row-major.
const RX90: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, -1.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Blender light data dict for `kiln_rt.light`.
///
/// ```
/// let mut l = kiln_ir::Light::new(kiln_ir::LightKind::Area);
/// l.temp = Some(2700.0);
/// let c = kiln_bridge::compile::light_d(&l)["color"].clone();
/// let (r, b) = (c[0].as_f64().unwrap(), c[2].as_f64().unwrap());
/// assert!(r > 0.99 && b < 0.2, "{c}"); // kelvin tints the colour Blender gets
/// ```
pub fn light_d(l: &Light) -> Value {
    let energy = if l.kind == LightKind::Sun {
        json!(kiln_io::sun_w_m2(l.power))
    } else {
        f(l.power)
    };
    let shape = match l.shape {
        AreaShape::Square => "SQUARE",
        AreaShape::Rectangle => "RECTANGLE",
        AreaShape::Disk => "DISK",
        AreaShape::Ellipse => "ELLIPSE",
    };
    let mut d = json!({"color": fs(&l.rgb()), "energy": energy, "shadow": l.shadow, "radius": f(l.radius),
        "angle": f(l.angle), "cone": f(l.cone), "blend": f(l.blend), "shape": shape, "size": fs(&l.size),
        "spread": f(l.spread), "range": l.range.map(f)});
    if !l.soft_falloff {
        d["soft_falloff"] = json!(false);
    }
    if l.soft > 0.0 && l.kind == LightKind::Area {
        d["soft"] = f(l.soft.min(0.98));
    }
    d
}

fn light_kind(l: &Light) -> &'static str {
    match l.kind {
        LightKind::Point => "POINT",
        LightKind::Sun => "SUN",
        LightKind::Spot => "SPOT",
        LightKind::Area => "AREA",
    }
}

/// Blender camera data dict for `kiln_rt.cam`.
pub fn cam_d(s: &Scene, c: &Camera) -> Value {
    let dof = c.dof.as_ref().map(|d| {
        json!({"fstop": f(d.fstop), "focus": f(d.focus), "blades": d.blades, "rotation": f(d.rotation),
            "ratio": f(d.ratio), "focus_obj": d.focus_obj.and_then(|i| s.object(i)).map(|o| o.name.clone())})
    });
    let kind = match c.proj {
        Proj::Ortho => "ORTHO",
        Proj::Pano => "PANO",
        // its rays are Kiln code, which Blender cannot run ([`compile`] says so)
        Proj::Persp | Proj::Custom => "PERSP",
    };
    let mut d = json!({"type": kind, "lens": f(c.lens), "sensor": f(c.sensor),
        "fit": match c.fit { SensorFit::Auto => "AUTO", SensorFit::Horizontal => "HORIZONTAL", SensorFit::Vertical => "VERTICAL" },
        "ortho": f(c.ortho_scale), "clip": fs(&c.clip), "dof": dof});
    if c.sensor_height != 24.0 {
        d["sensor_h"] = f(c.sensor_height);
    }
    if c.shift != [0.0; 2] {
        d["shift"] = fs(&c.shift);
    }
    if let Some(p) = c.pano {
        d["pano"] = pano_d(p);
    }
    if let Some(p) = c.stereo {
        d["stereo"] = stereo_d(p);
    }
    d
}

fn pano_d(p: Pano) -> Value {
    let set = |kind: &str, v: Value| {
        let mut v = v;
        v["panorama_type"] = json!(kind);
        v
    };
    match p {
        Pano::Equirect { lat, lon } => set(
            "EQUIRECTANGULAR",
            json!({"latitude_min": f(lat[0]), "latitude_max": f(lat[1]), "longitude_min": f(lon[0]), "longitude_max": f(lon[1])}),
        ),
        Pano::Equidistant { fov } => set("FISHEYE_EQUIDISTANT", json!({"fisheye_fov": f(fov)})),
        Pano::Equisolid { fov, lens } => {
            set("FISHEYE_EQUISOLID", json!({"fisheye_fov": f(fov), "fisheye_lens": f(lens)}))
        }
        Pano::Poly { fov, k } => {
            let mut v = json!({"fisheye_fov": f(fov)});
            for (i, k) in k.iter().enumerate() {
                v[format!("fisheye_polynomial_k{i}")] = json!(f64::from(*k));
            }
            set("FISHEYE_LENS_POLYNOMIAL", v)
        }
        Pano::Mirror => set("MIRRORBALL", json!({})),
        Pano::Cylinder { lon, tall, radius } => set(
            "CENTRAL_CYLINDRICAL",
            json!({"central_cylindrical_range_u_min": f(lon[0]), "central_cylindrical_range_u_max": f(lon[1]),
                "central_cylindrical_range_v_min": f(tall[0]), "central_cylindrical_range_v_max": f(tall[1]),
                "central_cylindrical_radius": f(radius)}),
        ),
        Pano::Face => set("EQUIANGULAR_CUBEMAP_FACE", json!({})),
    }
}

fn stereo_d(p: Stereo) -> Value {
    json!({"mode": match p.mode { Eyes::Offaxis => "OFFAXIS", Eyes::Parallel => "PARALLEL", Eyes::Toe => "TOE" },
        "ipd": f(p.ipd), "converge": f(p.converge),
        "pivot": match p.pivot { -1 => "LEFT", 1 => "RIGHT", _ => "CENTER" },
        "spherical": p.spherical, "poles": p.poles.map(|a| fs(&a)),
        "layout": match p.layout { Layout::Sbs => "sbs", Layout::Tb => "tb", Layout::Left => "left", Layout::Right => "right" }})
}

/// Blender UV map name the glTF importer gives UV set `i`.
///
/// ```
/// assert_eq!(kiln_bridge::compile::uv_name(1), "UVMap.001");
/// ```
pub fn uv_name(i: u32) -> String {
    if i == 0 {
        "UVMap".into()
    } else {
        format!("UVMap.{i:03}")
    }
}

fn val(v: &Val) -> Value {
    match v {
        Val::F(x) => f(*x),
        Val::Rgba(c) => fs(c),
        Val::V3(c) => fs(c),
    }
}

fn sock(b: Bl) -> Value {
    match b {
        Bl::N(n) => json!(n),
        Bl::I(i) => json!(i),
    }
}

/// Context shared by full and delta compiles.
#[path = "strands.rs"]
mod strands;

struct Cx<'a> {
    s: &'a Scene,
    plan: &'a Plan,
    assets: Assets,
    images: ImageCache,
    notes: Vec<String>,
}

impl Cx<'_> {
    fn name(&self, id: Id) -> Option<String> {
        self.s.object(id).map(|o| o.name.clone())
    }

    /// `(file, image index, extracted path or None, is_data)` for `kiln_rt._image`.
    fn image(&mut self, r: &graph::ImgRef) -> Value {
        let file = abs_file(&self.plan.base, &r.src.file);
        if !is_gltf(&file) {
            return json!([file, -1, file, r.data]);
        }
        let idx = self
            .plan
            .info
            .get(&file)
            .and_then(|i| i.frag(&r.src.frag))
            .and_then(|fr| match fr {
                Frag::Img(i) => Some(i),
                _ => None,
            });
        let imported = self.plan.files.contains(&file);
        let have = idx.is_some_and(|i| imported && self.plan.info[&file].imgs_in_mats.contains(&i));
        let path = if have {
            Value::Null
        } else {
            let ar = AssetRef {
                file: file.clone(),
                frag: r.src.frag.clone(),
            };
            match self.images.path(&mut self.assets, &ar) {
                Ok(p) => json!(p.to_string_lossy()),
                Err(e) => {
                    self.notes.push(format!("image {}: {e}", r.src));
                    Value::Null
                }
            }
        };
        json!([file, idx.map_or(-1, |i| i as i64), path, r.data])
    }

    fn mat_graph(&mut self, m: &Material) -> String {
        let g: Graph = graph::material(self.s, m);
        let cfg = json!({"cull": g.cull, "blend": g.blend, "refract": g.refract, "viewport": g.viewport.map(|c| fs(&c)), "noshadow": g.shadowless});
        let mut nodes = Vec::new();
        for n in &g.nodes {
            let props = match &n.kind {
                GK::Image(r) => {
                    let mut p = json!({"image": self.image(r)});
                    if r.wrap != Wrap::Repeat {
                        p["extension"] = json!(r.extension().0);
                    }
                    if r.filter != Filter::Linear {
                        p["interpolation"] = json!(r.interpolation().0);
                    }
                    p
                }
                GK::UvMap(i) | GK::NormalMap(i) => json!({"uv_map": uv_name(*i)}),
                GK::Bevel => json!({"samples": graph::BEVEL_SAMPLES}),
                GK::Math(op) => json!({"operation": op}),
                GK::Raw(_, props) => {
                    use kiln_cycles::matgraph::Prop;
                    let one = |p: &Prop| match p {
                        Prop::S(s) => json!(s),
                        Prop::B(b) => json!(b),
                        Prop::I(i) => json!(i),
                        Prop::F(x) => f(*x),
                        Prop::Curve(c) => json!(c.iter().map(|p| fs(p)).collect::<Vec<_>>()),
                        Prop::Driver(d) => json!(d),
                    };
                    Value::Object(props.iter().map(|(k, p)| (k.to_string(), one(p))).collect())
                }
                GK::MixMul => json!({"data_type": "RGBA", "blend_type": "MULTIPLY"}),
                GK::MixAdd => json!({"data_type": "RGBA", "blend_type": "ADD"}),
                GK::Ramp(interp, stops) => {
                    let st: Vec<Value> = stops
                        .iter()
                        .map(|s| json!([f(s.pos), fs(&s.color)]))
                        .collect();
                    json!({"ramp": [format!("{interp:?}").to_uppercase().replace("BSPLINE", "B_SPLINE"), st]})
                }
                _ => json!({}),
            };
            let inputs: Vec<Value> = n
                .inputs
                .iter()
                .map(|(k, v)| json!([sock(k.bl), val(v)]))
                .collect();
            nodes.push(json!([n.key, n.kind.bl(), props, inputs]));
        }
        let links: Vec<Value> = g
            .links
            .iter()
            .map(|l| json!([l.from, sock(l.out.bl), l.to, sock(l.inp.bl)]))
            .collect();
        call(
            "mat_graph",
            &[json!(m.name), cfg, json!(nodes), json!(links)],
        )
    }

    /// `mat volume=`: a volume shader on the object's mesh. A soft edge follows the shape of the mesh: one material for
    /// every shape that wears it.
    fn mat_volume(&mut self, m: &Material, v: &kiln_ir::Volume) -> String {
        let c = |shape: &str| {
            json!({"density": f(v.density), "color": fs(&v.color), "aniso": f(v.anisotropy), "soft": f(v.soft),
                   "shape": shape, "noise": fog_noise(&v.noise)})
        };
        let shapes = self.fog_shapes(m);
        if shapes.is_empty() {
            return call("mat_volume", &[json!(m.name), c("BOX")]);
        }
        shapes.iter().enumerate().map(|(i, x)| call("mat_volume", &[json!(fog_name(m, i, x)), c(x)])).collect()
    }

    /// The shapes of the meshes that wear a fog with a soft edge, in the order of the meshes.
    fn fog_shapes(&mut self, m: &Material) -> Vec<&'static str> {
        let mut out = vec![];
        if m.volume.is_some_and(|v| v.soft > 0.0) {
            for me in self.s.meshes.iter().filter(|me| me.mats.contains(&m.id)) {
                let x = self.fog_shape(me, m.id);
                if !out.contains(&x) {
                    out.push(x);
                }
            }
        }
        out
    }

    /// The shape the vertices of the parts with material `m` describe, as Kiln's renderer finds it.
    fn fog_shape(&mut self, me: &kiln_ir::Mesh, m: Id) -> &'static str {
        let md = match &me.src {
            MeshSrc::Prim(p) => kiln_io::prim::build(p),
            MeshSrc::Inline(d) => (**d).clone(),
            MeshSrc::Ref(r) => {
                let r = kiln_ir::AssetRef { file: abs_file(&self.plan.base, &r.file), ..r.clone() };
                match kiln_io::load::mesh_data(&mut self.assets, &r) {
                    Ok(d) => d,
                    Err(_) => return "BOX", // mesh_calls says why
                }
            }
        };
        let pos: Vec<[f32; 3]> = md
            .prims
            .iter()
            .enumerate()
            .filter(|(i, _)| strands::of_part(&me.mats, *i) == Some(m))
            .flat_map(|(_, p)| p.positions.iter().copied())
            .collect();
        shape_of(&pos)
    }

    /// Names of the materials of a mesh in Blender.
    fn worn(&mut self, me: &kiln_ir::Mesh) -> Vec<Option<String>> {
        let one = |id: &Id| {
            let m = self.s.material(*id)?;
            let shapes = self.fog_shapes(m);
            if shapes.len() < 2 {
                return Some(m.name.clone());
            }
            let x = self.fog_shape(me, m.id);
            Some(fog_name(m, shapes.iter().position(|y| *y == x).unwrap_or(0), x))
        };
        me.mats.iter().map(one).collect()
    }

    /// Built from the IR alone: a live edit makes an asset material native too.
    fn mat_native(&mut self, m: &Material) -> String {
        match &m.volume {
            Some(v) => self.mat_volume(m, v),
            None => self.mat_graph(m),
        }
    }

    fn material(&mut self, m: &Material) -> String {
        if m.volume.is_some() {
            return self.mat_native(m);
        }
        match (self.plan.mats.get(&m.id), mat_src(self.s, self.plan, m.id)) {
            // the importer does not wire vertex colours into the shader
            (Some(MatMode::Asset), Some((file, g))) if !m.vertex_color => {
                call("mat_asset", &[json!(m.name), json!(file), json!(g)])
            }
            _ => self.mat_graph(m),
        }
    }
}

/// The material of fog `m` for the `i`th shape that wears it.
fn fog_name(m: &Material, i: usize, shape: &str) -> String {
    if i == 0 {
        m.name.clone()
    } else {
        format!("{}~{shape}", m.name)
    }
}

/// Sphere (any ellipsoid), cylinder along z (vertices on its rims and in the middle of its caps), or the box around it.
fn shape_of(pos: &[[f32; 3]]) -> &'static str {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in pos {
        for a in 0..3 {
            (lo[a], hi[a]) = (lo[a].min(p[a]), hi[a].max(p[a]));
        }
    }
    let unit = |p: &[f32; 3], a: usize| (p[a] - 0.5 * (lo[a] + hi[a])) / (0.5 * (hi[a] - lo[a])).max(1e-6);
    let ball = |p: &[f32; 3]| ((0..3).map(|a| unit(p, a).powi(2)).sum::<f32>().sqrt() - 1.0).abs() < 0.03;
    let rim = |p: &[f32; 3]| {
        let r = unit(p, 0).hypot(unit(p, 1));
        (unit(p, 2).abs() - 1.0).abs() < 1e-3 && (r < 0.01 || (r - 1.0).abs() < 0.03)
    };
    match pos.len() > 8 {
        true if pos.iter().all(ball) => "BALL",
        true if pos.iter().all(rim) => "CYLINDER",
        _ => "BOX",
    }
}

/// [amount, size, wind x, y, z], null = even fog
pub(crate) fn fog_noise(n: &kiln_ir::FogNoise) -> Value {
    if n.amount <= 0.0 {
        return Value::Null;
    }
    json!([f(n.amount), f(n.size), f(n.wind[0]), f(n.wind[1]), f(n.wind[2])])
}

/// The glTF material an IR material comes from: (file, glTF material index), via the meshes using it.
fn mat_src(s: &Scene, plan: &Plan, mid: Id) -> Option<(String, usize)> {
    for me in &s.meshes {
        let MeshSrc::Ref(r) = &me.src else { continue };
        let file = abs_file(&plan.base, &r.file);
        let Some(info) = plan.info.get(&file) else {
            continue;
        };
        let Some(gm) = mesh_index(info, &r.frag) else {
            continue;
        };
        for (i, m) in me.mats.iter().enumerate() {
            if *m == mid {
                if let Some((Some(g), _)) = info.prims.get(gm).and_then(|p| p.get(i)) {
                    return Some((file, *g));
                }
            }
        }
    }
    None
}

fn mesh_node(info: &GlbInfo, frag: &str) -> Option<usize> {
    match info.frag(frag)? {
        Frag::Node(n) => info.node_mesh[n].map(|_| n),
        Frag::Mesh(m) => (0..info.node_mesh.len()).find(|&n| info.node_mesh[n] == Some(m)),
        _ => None,
    }
}

fn mesh_index(info: &GlbInfo, frag: &str) -> Option<usize> {
    match info.frag(frag)? {
        Frag::Node(n) => info.node_mesh[n],
        Frag::Mesh(m) => Some(m),
        _ => None,
    }
}

/// Material equality ignoring id, name, extras and how texture files are spelled.
fn mat_same(a: &Material, abase: &Path, b: &Material, bbase: &Path) -> bool {
    let norm = |m: &Material, base: &Path| {
        let mut m = m.clone();
        m.id = Id(0);
        m.name.clear();
        m.extras.clear();
        for t in &mut m.tex {
            t.src.file = abs_file(base, &t.src.file);
        }
        m
    };
    norm(a, abase) == norm(b, bbase)
}

/// The baseline (glTF-only) material for IR material `mid`, found through the mesh using it.
fn baseline_mat<'a>(s: &Scene, plan: &'a Plan, mid: Id) -> Option<&'a Material> {
    for me in &s.meshes {
        let MeshSrc::Ref(r) = &me.src else { continue };
        let file = abs_file(&plan.base, &r.file);
        let Some(info) = plan.info.get(&file) else {
            continue;
        };
        let Some(bs) = &info.baseline else { continue };
        let Some(i) = me.mats.iter().position(|m| *m == mid) else {
            continue;
        };
        let gm = mesh_index(info, &r.frag);
        for bm in &bs.meshes {
            if let MeshSrc::Ref(br) = &bm.src {
                if mesh_index(info, &br.frag) == gm && gm.is_some() {
                    return bm.mats.get(i).and_then(|id| bs.material(*id));
                }
            }
        }
    }
    None
}

/// Objects in hierarchy order (parents first), scene order among siblings.
pub fn hier_order(s: &Scene) -> Vec<Id> {
    let ids: HashSet<Id> = s.objects.iter().map(|o| o.id).collect();
    let mut kids: HashMap<Option<Id>, Vec<Id>> = HashMap::new();
    for o in &s.objects {
        let p = o.parent.filter(|p| ids.contains(p));
        kids.entry(p).or_default().push(o.id);
    }
    let mut out = Vec::with_capacity(s.objects.len());
    let mut stack: Vec<Id> = kids.get(&None).cloned().unwrap_or_default();
    stack.reverse();
    let mut seen = HashSet::new();
    while let Some(i) = stack.pop() {
        if !seen.insert(i) {
            continue;
        }
        out.push(i);
        if let Some(k) = kids.get(&Some(i)) {
            stack.extend(k.iter().rev().copied());
        }
    }
    // cycles (invalid scenes): append the rest
    for o in &s.objects {
        if !seen.contains(&o.id) {
            out.push(o.id);
        }
    }
    out
}

/// Analyse a scene: which assets to import, which IR objects adopt which imported objects, which
/// materials reuse the importer's.
pub fn plan(s: &Scene, base: &Path, opts: &Opts) -> Result<Plan, BridgeError> {
    if s.needs_bake() {
        return Err(BridgeError::Compile {
            msg: "the scene's physics or code is not baked; call kiln_io::phys::lowered first"
                .into(),
        });
    }
    // `tex` lines: Blender loads their images as files (kiln_io::tex2d)
    if let Err(e) = kiln_io::tex2d::write_all(s, base) {
        return Err(BridgeError::Compile {
            msg: format!("tex: {e}"),
        });
    }
    let mut files: Vec<String> = Vec::new();
    let mut add = |f: String| {
        if is_gltf(&f) && !files.contains(&f) {
            files.push(f);
        }
    };
    for m in &s.meshes {
        if let MeshSrc::Ref(r) = &m.src {
            add(abs_file(base, &r.file));
        }
    }
    for c in &s.clips {
        if let Some(r) = &c.src {
            add(abs_file(base, &r.file));
        }
    }
    for k in &s.skins {
        if let Ibm::Ref(r) = &k.ibm {
            add(abs_file(base, &r.file));
        }
    }
    let mut info = HashMap::new();
    let mut tex_files = Vec::new();
    for m in &s.materials {
        for t in &m.tex {
            let f = abs_file(base, &t.src.file);
            if is_gltf(&f) && !files.contains(&f) && !tex_files.contains(&f) {
                tex_files.push(f);
            }
        }
    }
    for f in files.iter().chain(tex_files.iter()) {
        let gi = GlbInfo::open(Path::new(f)).map_err(|e| BridgeError::Compile {
            msg: format!("asset {f}: {e}"),
        })?;
        info.insert(f.clone(), gi);
    }
    let mut p = Plan {
        base: base.to_path_buf(),
        opts: opts.clone(),
        files,
        info,
        objs: HashMap::new(),
        mats: HashMap::new(),
        l_asset: HashMap::new(),
    };

    // joints -> bones
    let mut taken: HashSet<(String, usize)> = HashSet::new();
    for k in &s.skins {
        let file = match &k.ibm {
            Ibm::Ref(r) => Some(abs_file(base, &r.file)),
            _ => None,
        };
        for j in &k.joints {
            let Some(o) = s.object(*j) else { continue };
            let found = file
                .iter()
                .chain(p.files.iter())
                .find_map(|f| p.info[f].node(&o.name).map(|n| (f.clone(), n)));
            if let Some((f, n)) = found {
                taken.insert((f.clone(), n));
                p.objs.insert(o.id, ObjSrc::Joint(f, n));
            }
        }
    }
    // mesh objects: adopt the node their mesh ref names (the same-named object first)
    let order = hier_order(s);
    let mut mesh_node_of: HashMap<Id, (String, usize)> = HashMap::new();
    for m in &s.meshes {
        if let MeshSrc::Ref(r) = &m.src {
            let f = abs_file(base, &r.file);
            if let Some(n) = p.info.get(&f).and_then(|i| mesh_node(i, &r.frag)) {
                mesh_node_of.insert(m.id, (f, n));
            }
        }
    }
    for pass in 0..2 {
        for id in &order {
            let o = s.object(*id).unwrap();
            let ObjKind::Mesh(mi) = &o.kind else { continue };
            if p.objs.contains_key(id) {
                continue;
            }
            let Some((f, n)) = mesh_node_of.get(&mi.mesh) else {
                continue;
            };
            if taken.contains(&(f.clone(), *n)) {
                continue;
            }
            if pass == 0 && p.info[f].names[*n].as_deref() != Some(o.name.as_str()) {
                continue;
            }
            taken.insert((f.clone(), *n));
            p.objs.insert(*id, ObjSrc::Adopted(f.clone(), *n));
        }
    }
    // other objects: by unique node name, matching kind
    for id in &order {
        let o = s.object(*id).unwrap();
        if p.objs.contains_key(id) {
            continue;
        }
        // an armature from rig lines is built here, never an imported node of the same name
        if !o.rig.is_empty() {
            p.objs.insert(*id, ObjSrc::Native);
            continue;
        }
        let ok = |k: NodeKind| match &o.kind {
            ObjKind::Empty => k == NodeKind::Empty,
            ObjKind::Camera(_) => k == NodeKind::Camera,
            ObjKind::Light(l) => {
                k == NodeKind::Light || (k == NodeKind::Empty && l.kind == LightKind::Area)
            }
            ObjKind::Mesh(_) => false,
        };
        let mut src = ObjSrc::Native;
        for f in &p.files {
            let gi = &p.info[f];
            let hits: Vec<usize> = (0..gi.names.len())
                .filter(|&n| gi.names[n].as_deref() == Some(o.name.as_str()))
                .collect();
            if hits.len() == 1 && ok(gi.kind[hits[0]]) && !taken.contains(&(f.clone(), hits[0])) {
                taken.insert((f.clone(), hits[0]));
                src = ObjSrc::Adopted(f.clone(), hits[0]);
                break;
            }
        }
        p.objs.insert(*id, src);
    }
    // asset-side transforms (baseline import, same names); an area light riding on a glTF empty
    // takes the light convention (* Rx90) the IR import gives it
    for (id, src) in &p.objs {
        if let ObjSrc::Adopted(f, n) = src {
            let o = s.object(*id).unwrap();
            // the same-named object, else the one named after the adopted node: a part asset's
            // node (`body` at the origin) is not the IR object's placement, and taking the IR
            // transform as the asset side made X cancel every later move (agent test v3 product)
            let bo = p.info[f].baseline.as_ref().and_then(|b| {
                let idx = b.index();
                idx.find(Kind::Object, &o.name)
                    .or_else(|| {
                        p.info[f].names[*n]
                            .as_deref()
                            .and_then(|nn| idx.find(Kind::Object, nn))
                    })
                    .and_then(|bid| b.object(bid))
            });
            let mut l = bo.map(|bo| bo.xf.matrix()).unwrap_or_else(|| o.xf.matrix());
            let area_on_empty = matches!(&o.kind, ObjKind::Light(li) if li.kind == LightKind::Area)
                && p.info[f].kind[*n] == NodeKind::Empty
                && bo.is_some_and(|bo| matches!(bo.kind, ObjKind::Empty));
            if area_on_empty {
                l = mat4_mul(&l, &RX90);
            }
            p.l_asset.insert(*id, l);
        }
    }
    // materials
    for m in &s.materials {
        let native = opts.native_materials
            || m.toon.is_some()
            || graph::is_ink(s, m.id)
            || mat_src(s, &p, m.id).is_none()
            || !baseline_mat(s, &p, m.id).is_some_and(|b| {
                let bbase = Path::new("/");
                mat_same(m, base, b, bbase)
            });
        p.mats.insert(
            m.id,
            if native {
                MatMode::Native
            } else {
                MatMode::Asset
            },
        );
    }
    Ok(p)
}

/// The glTF parent node of an adopted object vs the IR parent's source: true if they differ.
fn parent_moved(s: &Scene, p: &Plan, o: &Object, f: &str, n: usize) -> bool {
    let gp = p.info[f].parent[n];
    let ip = o.parent.and_then(|pid| match p.objs.get(&pid) {
        Some(ObjSrc::Adopted(pf, pn)) | Some(ObjSrc::Joint(pf, pn)) if pf == f => Some(Some(*pn)),
        Some(_) => Some(None),
        None => None,
    });
    match (gp, o.parent, ip) {
        (None, None, _) => false,
        (Some(g), Some(_), Some(Some(i))) => g != i,
        _ => {
            // the glTF parent may be a node the IR import dropped: then no IR parent is expected
            let _ = s;
            true
        }
    }
}

fn mesh_bin(
    cx: &mut Cx,
    md: &kiln_ir::MeshData,
    name: &str,
    groups: Option<Value>,
) -> Option<String> {
    let mut head = Vec::new();
    let mut body: Vec<u8> = Vec::new();
    // shape keys after every primitive's own data: one name list for the mesh, positions per primitive
    let mut keys: Vec<u8> = Vec::new();
    for p in &md.prims {
        if p.mode != 4 {
            cx.notes
                .push(format!("mesh {name}: primitive mode {} skipped", p.mode));
            continue;
        }
        let idx: Vec<u32> = if p.indices.is_empty() {
            (0..p.positions.len() as u32).collect()
        } else {
            p.indices.clone()
        };
        let n = !p.normals.is_empty() && p.normals.len() == p.positions.len();
        let uv = !p.uv0.is_empty() && p.uv0.len() == p.positions.len();
        let w = groups.is_some()
            && p.joints.len() == p.positions.len()
            && p.weights.len() == p.positions.len();
        let c = !p.colors.is_empty() && p.colors.len() == p.positions.len();
        let mut h = json!({"v": p.positions.len(), "i": idx.len(), "n": n, "uv": uv, "w": w, "t": p.targets.len()});
        if c {
            h["c"] = json!(true);
        }
        head.push(h);
        p.positions
            .iter()
            .flatten()
            .for_each(|x| body.extend(x.to_le_bytes()));
        if n {
            p.normals
                .iter()
                .flatten()
                .for_each(|x| body.extend(x.to_le_bytes()));
        }
        if uv {
            p.uv0
                .iter()
                .flatten()
                .for_each(|x| body.extend(x.to_le_bytes()));
        }
        if c {
            p.colors
                .iter()
                .flatten()
                .for_each(|x| body.extend(x.clamp(0.0, 1.0).to_le_bytes()));
        }
        if w {
            p.joints
                .iter()
                .flatten()
                .for_each(|x| body.extend(x.to_le_bytes()));
            p.weights
                .iter()
                .flatten()
                .for_each(|x| body.extend(x.to_le_bytes()));
        }
        idx.iter().for_each(|x| body.extend(x.to_le_bytes()));
        for t in &p.targets {
            for (a, b) in p.positions.iter().zip(&t.positions) {
                (0..3).for_each(|k| keys.extend((a[k] + b[k]).to_le_bytes()));
            }
        }
    }
    body.extend(&keys);
    let h = match &groups {
        Some(g) => json!({"prims": head, "groups": g}),
        None => json!({"prims": head}),
    }
    .to_string()
    .into_bytes();
    let mut all = (h.len() as u32).to_le_bytes().to_vec();
    all.extend(&h);
    all.extend(&body);
    let path = cx.images.dir.join(format!("mesh-{:08x}.bin", fnv(&all)));
    if !path.exists() {
        if let Err(e) = std::fs::create_dir_all(&cx.images.dir)
            .and_then(|_| write_atomic(&path, &all).map_err(std::io::Error::other))
        {
            cx.notes.push(format!("mesh {name}: {e}"));
            return None;
        }
    }
    Some(path.to_string_lossy().into_owned())
}

fn track_call(cx: &Cx, t: &kiln_ir::Track) -> Option<String> {
    let o = cx.s.object(t.target)?;
    // Blender has no such property on the object; the scene's notes name these keys
    if !kiln_ir::keys::works(cx.s, t) && !matches!(t.prop, Prop::Pos | Prop::Rot | Prop::Quat | Prop::Scale | Prop::Vis) {
        return None;
    }
    let (prop, w) = match t.prop {
        Prop::Pos => ("pos", 3),
        Prop::Rot => ("rot", 3),
        Prop::Quat => ("quat", 4),
        Prop::Scale => ("scale", 3),
        Prop::Morph => ("morph", 0),
        Prop::Focus => ("focus", 1),
        Prop::Fstop => ("fstop", 1),
        Prop::Lens => ("lens", 1),
        Prop::Shift => ("shift", 2),
        Prop::Power => ("power", 1),
        Prop::Color => ("color", 3),
        Prop::Radius => ("radius", 1),
        Prop::Angle => ("angle", 1),
        Prop::Cone => ("cone", 1),
        Prop::Size => ("size", 2),
        Prop::Vis => ("vis", 1),
    };
    let interp = match t.interp {
        Interp::Step => "step",
        Interp::Linear => "linear",
        Interp::Cubic => "cubic",
    };
    let mut v = t.values.clone();
    // Blender keys hide_render: hidden = 1 - vis, always constant
    let interp = if t.prop == Prop::Vis {
        v.iter_mut()
            .for_each(|x| *x = if *x >= 0.5 { 0.0 } else { 1.0 });
        "step"
    } else {
        interp
    };
    if t.prop == Prop::Quat {
        for q in v.chunks_mut(4) {
            if q.len() == 4 {
                q.rotate_right(1); // [x,y,z,w] -> [w,x,y,z]
            }
        }
    }
    if t.prop == Prop::Power {
        if let ObjKind::Light(l) = &o.kind {
            if l.kind == LightKind::Sun {
                v.iter_mut().for_each(|x| *x = kiln_io::sun_w_m2(*x) as f32);
            }
        }
    }
    if t.prop == Prop::Color {
        if let ObjKind::Light(l) = &o.kind {
            // Blender gets the lamp's temperature as a tint of its colour
            let k = l.temp.map_or([1.0; 3], kiln_ir::kelvin_rgb);
            v.iter_mut().enumerate().for_each(|(i, x)| *x *= k[i % 3]);
        }
    }
    let _ = w;
    Some(call(
        "track",
        &[
            json!(o.name),
            json!(prop),
            json!(interp),
            fs(&t.times),
            fs(&v),
        ],
    ))
}

/// Default Cycles adaptive-sampling noise threshold (Blender's is 0.01); `render
/// x={"cycles":{"adaptive_threshold":..}}` overrides it.
///
/// ```
/// assert_eq!(kiln_bridge::compile::CYCLES_NOISE, 0.1);
/// ```
pub const CYCLES_NOISE: f64 = 0.1;

fn render_d(s: &Scene, ex: &Value) -> Value {
    let r = &s.render;
    let rr = &ex["render"];
    let mut other = serde_json::Map::new();
    if let Some(m) = rr.as_object() {
        for (k, v) in m {
            if ![
                "resolution",
                "fps",
                "frames",
                "film_transparent",
                "use_compositing",
                "engine_in_blend",
                "eevee",
                "workbench",
                "cycles",
                "bpy",
            ]
            .contains(&k.as_str())
            {
                other.insert(k.clone(), v.clone());
            }
        }
    }
    let mut cm = ex["color_management"].clone();
    if let Some(m) = cm.as_object_mut() {
        m.remove("sequencer_colorspace");
        m.remove("display_device");
    }
    // bounce limits (glass-safe default, render bounces=, x= cycles keys) plus other x= cycles keys
    let mut cyc = r
        .extras
        .get("cycles")
        .and_then(|c| c.as_object().cloned())
        .unwrap_or_default();
    for (k, v) in [
        "max_bounces",
        "diffuse_bounces",
        "glossy_bounces",
        "transmission_bounces",
        "transparent_max_bounces",
    ]
    .iter()
    .zip(s.bounces())
    {
        cyc.insert(k.to_string(), json!(v));
    }
    // denoised Cycles stops a pixel at noise 0.1, not Blender's 0.01: agent test v4 product
    // finals ran ~2x faster with a mean pixel change of 0.3/255 against 256 spp
    cyc.entry("use_adaptive_sampling").or_insert(json!(true));
    cyc.entry("adaptive_threshold")
        .or_insert(json!(CYCLES_NOISE));
    let mut eevee = rr["eevee"].clone();
    if s.traces_glass() {
        eevee["use_raytracing"] = json!(true); // one switch for the whole scene: opaque surfaces trace reflections as well
    }
    json!({"res": [r.res[0], r.res[1]], "pct": r.pct, "transparent": r.transparent, "view": r.view, "look": r.look,
        "exposure": f(r.exposure), "gamma": f(r.gamma), "spp": r.spp, "shutter": f(r.shutter), "eevee": eevee, "cycles": cyc,
        "view_extra": cm, "render_extra": other})
}

fn world_call(s: &Scene, base: &Path) -> String {
    let w = &s.world;
    let hdri = w.hdri.as_ref().map(|h| abs_file(base, h));
    call(
        "world",
        &[
            fs(&w.color),
            f(w.strength),
            json!(hdri),
            fs(&w.rot),
            f(s.reflect()),
            // `world fog=`: [density, r, g, b, anisotropy (, min xyz, max xyz)] (null = clear air)
            match &w.fog {
                Some(fg) => {
                    let mut v = vec![
                        fg.density,
                        fg.color[0],
                        fg.color[1],
                        fg.color[2],
                        fg.anisotropy,
                    ];
                    if let Some([lo, hi]) = &fg.bounds {
                        v.extend(lo.iter().chain(hi));
                    }
                    json!(v)
                }
                None => Value::Null,
            },
            json!({"bounces": w.fog_bounces, "height": w.fog.map_or(0.0, |g| f64::from(g.height)),
                   "base": w.fog.map_or(0.0, |g| f64::from(g.base)),
                   "noise": w.fog.map_or(Value::Null, |g| fog_noise(&g.noise))}),
        ],
    )
}

fn bpy_extras(target: &str, ex: &kiln_ir::Extras, out: &mut String) {
    if let Some(m) = ex.get("bpy").and_then(Value::as_object) {
        for (path, d) in m {
            out.push_str(&call("extras", &[json!(target), json!(path), d.clone()]));
        }
    }
    // flat keys on an object (`x={"visible_shadow":false}`): the runtime sets the ones the
    // Blender object has and keeps the rest as data
    if !target.is_empty() && ex.keys().any(|k| k != "bpy") {
        let flat: serde_json::Map<String, Value> = ex
            .iter()
            .filter(|(k, _)| k.as_str() != "bpy")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        out.push_str(&call("flat_extras", &[json!(target), Value::Object(flat)]));
    }
}

/// `rays` call when an object hides from shadow or camera rays, catches shadows or is a holdout (nothing otherwise).
fn rays_call(o: &Object) -> String {
    if o.shadow && o.camera && !o.shadow_catcher && !o.holdout {
        return String::new();
    }
    rays_line(o)
}

/// What rays see of `o`: all four switches, whatever they were before.
fn rays_line(o: &Object) -> String {
    let mut a = vec![json!(o.name), json!(o.shadow), json!(o.camera)];
    if o.shadow_catcher || o.holdout {
        a.extend([json!(o.shadow_catcher), json!(o.holdout)]);
    }
    call("rays", &a)
}

fn obj_call(cx: &mut Cx, o: &Object, out: &mut String, stats: &mut Stats) {
    let parent = o.parent.and_then(|p| cx.name(p));
    let l = xf_val(&o.xf);
    let vis = o.visible;
    let src = cx.plan.objs.get(&o.id).cloned().unwrap_or(ObjSrc::Native);
    match src {
        ObjSrc::Joint(f, n) => {
            stats.joints += 1;
            out.push_str(&call("joint", &[json!(o.name), json!(f), json!(n)]));
            let la = cx.plan.info[&f].baseline.as_ref().and_then(|b| {
                b.index()
                    .find(Kind::Object, &o.name)
                    .and_then(|i| b.object(i))
                    .map(|x| x.xf)
            });
            if la.is_some_and(|la| !xf_eq(&la, &o.xf)) {
                cx.notes.push(format!(
                    "joint {}: rest transform edit not applied (bones keep the asset rest)",
                    o.name
                ));
            }
        }
        ObjSrc::Adopted(f, n) => {
            stats.adopted += 1;
            let la = cx
                .plan
                .l_asset
                .get(&o.id)
                .copied()
                .unwrap_or_else(|| o.xf.matrix());
            let lav = m_val(&la);
            let srcv = json!([f, n]);
            let c = match &o.kind {
                ObjKind::Light(li) => call(
                    "light",
                    &[
                        json!(o.name),
                        json!(light_kind(li)),
                        light_d(li),
                        srcv,
                        json!(parent),
                        lav,
                        json!(vis),
                    ],
                ),
                ObjKind::Camera(c) => call(
                    "cam",
                    &[
                        json!(o.name),
                        cam_d(cx.s, c),
                        srcv,
                        json!(parent),
                        lav,
                        json!(vis),
                    ],
                ),
                _ => call(
                    "adopt",
                    &[
                        json!(o.name),
                        json!(f),
                        json!(n),
                        json!(parent),
                        lav,
                        json!(vis),
                    ],
                ),
            };
            out.push_str(&c);
            if parent_moved(cx.s, cx.plan, o, &f, n) {
                out.push_str(&call("reparent", &[json!(o.name), json!(parent), l]));
            } else if !m_eq(&la, &o.xf.matrix()) {
                out.push_str(&call("xf", &[json!(o.name), l]));
            }
        }
        ObjSrc::Native => {
            stats.native_objects += 1;
            let c = match &o.kind {
                ObjKind::Empty if !o.rig.is_empty() => match crate::rig::bones(o) {
                    Ok(b) => call(
                        "armature",
                        &[json!(o.name), json!(parent), l, json!(vis), b],
                    ),
                    Err(e) => {
                        cx.notes.push(format!("rig {}: {e}", o.name));
                        call("empty", &[json!(o.name), json!(parent), l, json!(vis)])
                    }
                },
                ObjKind::Empty => call("empty", &[json!(o.name), json!(parent), l, json!(vis)]),
                ObjKind::Mesh(mi) => {
                    let mn = cx.s.mesh(mi.mesh).map(|m| m.name.clone());
                    call(
                        "mesh_obj",
                        &[json!(o.name), json!(mn), json!(parent), l, json!(vis)],
                    )
                }
                ObjKind::Light(li) => call(
                    "light",
                    &[
                        json!(o.name),
                        json!(light_kind(li)),
                        light_d(li),
                        Value::Null,
                        json!(parent),
                        l,
                        json!(vis),
                    ],
                ),
                ObjKind::Camera(c) => call(
                    "cam",
                    &[
                        json!(o.name),
                        cam_d(cx.s, c),
                        Value::Null,
                        json!(parent),
                        l,
                        json!(vis),
                    ],
                ),
            };
            out.push_str(&c);
        }
    }
    if let ObjKind::Mesh(mi) = &o.kind {
        if !mi.morph.is_empty() {
            out.push_str(&call("morph", &[json!(o.name), fs(&mi.morph)]));
        }
        if let Some(ol) = mi.outline.as_ref().filter(|ol| !ol.baked) {
            let ink = ol
                .ink
                .and_then(|i| cx.s.material(i))
                .map(|m| m.name.clone());
            out.push_str(&call(
                "outline",
                &[
                    json!(o.name),
                    f(ol.thickness),
                    json!(ink),
                    f(ol.offset),
                    json!(ol.flip),
                    json!(ol.rim),
                    json!(ol.mat_offset),
                ],
            ));
        }
    }
    bpy_extras(&o.name, &o.extras, out);
    out.push_str(&rays_call(o));
}

fn mesh_calls(cx: &mut Cx, out: &mut String, stats: &mut Stats) {
    for me in &cx.s.meshes {
        let mats = cx.worn(me);
        match &me.src {
            MeshSrc::Ref(r) => {
                let file = abs_file(&cx.plan.base, &r.file);
                let Some(info) = cx.plan.info.get(&file) else {
                    continue;
                };
                let (Some(n), Some(gm)) = (mesh_node(info, &r.frag), mesh_index(info, &r.frag))
                else {
                    cx.notes
                        .push(format!("mesh {}: {} has no mesh", me.name, r));
                    continue;
                };
                out.push_str(&call(
                    "mesh_asset",
                    &[json!(me.name), json!(file), json!(n)],
                ));
                let prims = &info.prims[gm];
                // keep the importer's slots when every primitive keeps its own asset material
                let same = me.mats.len() == prims.len()
                    && me.mats.iter().zip(prims).all(|(mid, (g, _))| {
                        cx.plan.mats.get(mid) == Some(&MatMode::Asset)
                            && mat_src(cx.s, cx.plan, *mid)
                                .is_some_and(|(sf, sg)| sf == file && Some(sg) == *g)
                    });
                if !same && !mats.is_empty() {
                    let gidx: Vec<Value> = prims.iter().map(|(g, _)| json!(g)).collect();
                    let tris: Vec<usize> = prims.iter().map(|(_, t)| *t).collect();
                    let mut ms = mats.clone();
                    ms.resize(prims.len(), mats.last().cloned().flatten());
                    out.push_str(&call(
                        "mesh_mats",
                        &[json!(me.name), json!(ms), json!(gidx), json!(tris)],
                    ));
                }
            }
            MeshSrc::Prim(pr) => {
                let md = kiln_io::prim::build(pr);
                native_mesh(cx, &md, &me.name, &mats, out, stats);
            }
            MeshSrc::Inline(md) => {
                let groups = me.extras.get(crate::rig::JOINTS).cloned();
                native_mesh_g(cx, md, &me.name, &mats, groups, out, stats)
            }
        }
    }
}

fn native_mesh(
    cx: &mut Cx,
    md: &kiln_ir::MeshData,
    name: &str,
    mats: &[Option<String>],
    out: &mut String,
    stats: &mut Stats,
) {
    native_mesh_g(cx, md, name, mats, None, out, stats)
}

/// A native mesh; `groups` (joint names) also writes the skin weights, for vertex groups.
fn native_mesh_g(
    cx: &mut Cx,
    md: &kiln_ir::MeshData,
    name: &str,
    mats: &[Option<String>],
    groups: Option<Value>,
    out: &mut String,
    stats: &mut Stats,
) {
    stats.native_meshes += 1;
    let Some(path) = mesh_bin(cx, md, name, groups) else {
        return;
    };
    let tri: Vec<&kiln_ir::PrimData> = md.prims.iter().filter(|p| p.mode == 4).collect();
    out.push_str(&call(
        "mesh_bin",
        &[json!(name), json!(path), json!(tri.len())],
    ));
    let tris: Vec<usize> = tri
        .iter()
        .map(|p| {
            if p.indices.is_empty() {
                p.positions.len() / 3
            } else {
                p.indices.len() / 3
            }
        })
        .collect();
    let mut ms = mats.to_vec();
    ms.resize(tris.len(), mats.last().cloned().flatten());
    out.push_str(&call(
        "mesh_mats",
        &[json!(name), json!(ms), Value::Null, json!(tris)],
    ));
}

/// Full compile: a script that builds `s` from a factory-empty Blender.
pub fn compile(s: &Scene, plan: &Plan) -> Result<Compiled, BridgeError> {
    let mut cx = Cx {
        s,
        plan,
        assets: Assets::new(plan.base.clone()),
        images: ImageCache::new(plan.opts.cache.join("img")),
        notes: Vec::new(),
    };
    let mut st = Stats {
        assets: plan.files.len(),
        ..Stats::default()
    };
    let mut out = String::new();
    let tl = &s.timeline;
    out.push_str(&call(
        "begin",
        &[json!(s.name), f(tl.fps), json!(tl.start), json!(tl.end)],
    ));
    for file in &plan.files {
        let info = &plan.info[file];
        let mut anims: Vec<usize> = s
            .clips
            .iter()
            .filter_map(|c| c.src.as_ref())
            .filter(|r| abs_file(&plan.base, &r.file) == *file)
            .filter_map(|r| info.anim(&r.frag))
            .collect();
        anims.sort_unstable();
        anims.dedup();
        // Line Art reads mesh topology: weld glTF's split vertices so seams are not drawn as borders
        let merge = !s.lineart.is_empty();
        out.push_str(&call("asset", &[json!(file), json!(anims), json!(merge)]));
    }
    for m in &s.materials {
        match plan.mats.get(&m.id) {
            Some(MatMode::Asset) => st.asset_mats += 1,
            _ => st.native_mats += 1,
        }
        let c = cx.material(m);
        out.push_str(&c);
    }
    mesh_calls(&mut cx, &mut out, &mut st);
    for id in hier_order(s) {
        let o = s.object(id).unwrap();
        obj_call(&mut cx, o, &mut out, &mut st);
        strands::calls(&mut cx, o, &mut out)?;
    }
    for c in &s.clips {
        if c.src.is_none() {
            for t in &c.tracks {
                if let Some(line) = track_call(&cx, t) {
                    out.push_str(&line);
                }
            }
        }
    }
    // rigs: armature poses, keys and constraints, skin modifiers, bone parents, object
    // constraints (after every object exists)
    rig_calls(&mut cx, &mut out);
    cx.notes.extend(kiln_ir::keys::idle(s));
    cx.notes.extend(kiln_ir::matgraph::idle_channels(s));
    let uneven: Vec<&str> = s.materials.iter().filter(|m| m.vary > 0.0).map(|m| m.name.as_str()).collect();
    if let Some(first) = uneven.first() {
        let more = if uneven.len() > 1 { format!(" and {} more", uneven.len() - 1) } else { String::new() };
        cx.notes.push(format!("mat {first}{more}: vary= is drawn by fast and pt only, Blender gets the even material"));
    }
    for m in &s.meshes {
        let MeshSrc::Ref(r) = &m.src else { continue };
        if kiln_io::load::splat_info(&mut cx.assets, r).is_ok_and(|i| i.is_some()) {
            cx.notes.push(format!("mesh {}: Gaussian splats are drawn by fast and pt only, Blender leaves them out", m.name));
        }
    }
    if s.world.pano.as_ref().is_some_and(|p| kiln_io::pano::film(&p.file)) {
        cx.notes.push("world pano= is a film: Blender shows its first picture all the time; fast and pt play it".into());
    }
    if s.render.far.is_some() {
        cx.notes.push("render far=: Blender draws the far things themselves in every frame; fast and pt make one picture of them".into());
    }
    if s.render.round.is_some() {
        cx.notes.push("render round=: Blender does not draw the rounded edges, it shows them sharp; fast and pt round them (or give a material bevel=, which Cycles draws)".into());
    }
    out.push_str(&only_calls(s, None));
    // focus objects may be created after their camera
    for o in &s.objects {
        if let ObjKind::Camera(c) = &o.kind {
            if c.proj == Proj::Custom {
                cx.notes.push(format!("cam {}: Blender cannot run ray=, it gets a plain lens; render with fast or pt", o.name));
            }
            if c.proj == Proj::Pano && s.render.engine != kiln_ir::Engine::Cycles {
                cx.notes.push(format!("cam {}: only Cycles draws pano=; render with engine=cycles, fast or pt", o.name));
            }
            if c.dof.as_ref().is_some_and(|d| d.focus_obj.is_some()) {
                out.push_str(&call("cam_set", &[json!(o.name), cam_d(s, c)]));
            }
        }
    }
    out.push_str(&markers_call(s));
    let ex = kiln_io::extras::build(s, &plan.base);
    cx.notes.extend(endless_fog(s));
    out.push_str(&world_call(s, &plan.base));
    out.push_str(&call("render", &[render_d(s, &ex)]));
    // `render x={"bpy":{"cycles":{...}}}`: paths from the scene, after render() (agent test v3
    // product set glossy bounces this way and nothing reached Blender)
    bpy_extras("", &s.render.extras, &mut out);
    // `comp` lines: the whole graph (the bloom line is its first node); else the bloom extras
    match kiln_lang::comp::graph(&s.render) {
        Ok(g) if !s.render.comp.is_empty() => {
            out.push_str(&call("comp_graph", &[crate::comp::spec(&g)]))
        }
        _ if !ex["compositor"].is_null() => {
            out.push_str(&call("compositor", &[ex["compositor"].clone()]))
        }
        _ => {}
    }
    for la in ex["line_art"].as_array().into_iter().flatten() {
        out.push_str(&call("lineart", std::slice::from_ref(la)));
    }
    bpy_extras("", &s.extras, &mut out);
    let cam = s
        .active_camera(tl.start)
        .and_then(|i| s.object(i))
        .map(|o| o.name.clone());
    out.push_str(&call("end", &[json!(cam)]));
    st.script_bytes = out.len();
    Ok(Compiled {
        script: out,
        notes: cx.notes,
        stats: st,
    })
}

fn rig_calls(cx: &mut Cx, out: &mut String) {
    let s = cx.s;
    for o in s.objects.iter().filter(|o| !o.rig.is_empty()) {
        // an armature built here takes its object channels of file clips as keys
        for c in s.clips.iter().filter(|c| c.src.is_some()) {
            if let Ok((ts, _)) = kiln_io::load::clip_tracks(s, c, &mut cx.assets) {
                for t in ts.iter().filter(|t| t.target == o.id) {
                    if let Some(l) = track_call(cx, t) {
                        out.push_str(&l);
                    }
                }
            }
        }
        match crate::rig::pose(s, o) {
            Ok(d) => out.push_str(&call("rig_pose", &[json!(o.name), d])),
            Err(e) => cx.notes.push(format!("rig {}: {e}", o.name)),
        }
    }
    for o in &s.objects {
        if let Some(a) = o.armature.and_then(|a| s.object(a)) {
            out.push_str(&call("arm_mod", &[json!(o.name), json!(a.name)]));
        }
        if let (Some(b), Some(p)) = (&o.parent_bone, o.parent.and_then(|p| s.object(p))) {
            out.push_str(&call(
                "bone_parent",
                &[json!(o.name), json!(p.name), json!(b), xf_val(&o.xf)],
            ));
        }
        if !o.cons.is_empty() {
            match crate::rig::obj_cons(s, o) {
                Ok(c) => out.push_str(&call("obj_cons", &[json!(o.name), c])),
                Err(e) => cx.notes.push(format!("con {}: {e}", o.name)),
            }
        }
    }
}

fn markers_call(s: &Scene) -> String {
    let cuts: Vec<Value> = s
        .timeline
        .shots
        .iter()
        .filter_map(|sh| {
            sh.camera
                .and_then(|c| s.object(c))
                .map(|o| json!([sh.start, o.name]))
        })
        .collect();
    if cuts.is_empty() {
        String::new()
    } else {
        call("markers", &[json!(cuts)])
    }
}

fn endless_fog(s: &Scene) -> Option<String> {
    if s.world.sky.is_some_and(|y| y.clouds.is_some()) {
        return Some("world clouds= in Blender are a picture of the first frame: they do not move and throw no shadows on the land (fast and pt do both)".into());
    }
    if !s.world.fog_over.is_empty() {
        return Some("world fog_over= is for Kiln's own renderers (fast, pt): Blender counts fog_base= and fog_height= from z = 0".into());
    }
    s.world.fog.is_some_and(|g| g.bounds.is_none() && g.height <= 0.0).then(|| {
        "world fog without fog_min= / fog_max= or fog_height=: Blender's fog has no end and swallows sun and sky \
         (a black picture); Kiln's own renderers stop it at the horizon"
            .into()
    })
}

/// The calls for lights with `only=`; `old`: the scene Blender has now.
fn only_calls(s: &Scene, old: Option<&Scene>) -> String {
    let by_name = |s: &Scene| -> Vec<(String, Vec<String>)> {
        let name = |i: Id| s.object(i).map(|o| o.name.clone()).unwrap_or_default();
        s.lit_only().into_iter().map(|(l, on)| (name(l), on.into_iter().map(name).collect())).collect()
    };
    let (new, old) = (by_name(s), old.map(by_name).unwrap_or_default());
    let gone = old.iter().filter(|(l, _)| new.iter().all(|(n, _)| n != l)).map(|(l, _)| call("light_only", &[json!(l), Value::Null]));
    let now = new.iter().filter(|x| !old.contains(x)).map(|(l, on)| call("light_only", &[json!(l), json!(on)]));
    gone.chain(now).collect()
}

/// An object with strands whose size in the scene differs (its own scale or a parent's).
fn fur_resized(old: &Scene, new: &Scene) -> Option<String> {
    if new.objects.iter().all(|o| o.strands.is_empty()) {
        return None;
    }
    let (a, b) = (old.world_matrices(), new.world_matrices());
    let size = |m: &kiln_ir::math::Mat4| kiln_ir::strands::stretch(m);
    let grown = new.objects.iter().filter(|o| !o.strands.is_empty()).find(|o| match (a.get(&o.id), b.get(&o.id)) {
        (Some(x), Some(y)) => size(x).iter().zip(size(y)).any(|(x, y)| (x - y).abs() > 1e-4 * y.abs().max(1e-6)),
        _ => false,
    });
    grown.map(|o| o.name.clone())
}

/// Incremental script for `cs` (old -> new). `Err(NeedsReload)` when a change needs a full load.
pub fn delta(
    old: &Scene,
    new: &Scene,
    cs: &ChangeSet,
    plan: &Plan,
) -> Result<Compiled, BridgeError> {
    let reload = |why: String| Err(BridgeError::NeedsReload { why });
    let mut cx = Cx {
        s: new,
        plan,
        assets: Assets::new(plan.base.clone()),
        images: ImageCache::new(plan.opts.cache.join("img")),
        notes: Vec::new(),
    };
    let mut st = Stats::default();
    let mut out = String::new();
    let mut done_mats: HashSet<Id> = HashSet::new();
    // Fur is grown once, at the size the body has in the scene, with a copy of its material.
    if let Some(name) = fur_resized(old, new) {
        return reload(format!("the strands of {name} grow again at its new size"));
    }
    let furs = |m: Id| match strands::wearer(new, m) {
        Some(o) => reload(format!("the strands of {o} have a copy of the material")).map(|_: Compiled| ()),
        None => Ok(()),
    };
    for ch in &cs.changes {
        match *ch {
            Change::Transform(id) => {
                let Some(o) = new.object(id) else {
                    return reload(format!("{ch}: no object"));
                };
                match plan.objs.get(&id) {
                    Some(ObjSrc::Joint(..)) => return reload(format!("joint {} moved", o.name)),
                    _ => out.push_str(&call("xf", &[json!(o.name), xf_val(&o.xf)])),
                }
            }
            Change::Material(id) => {
                let Some(m) = new.material(id) else {
                    return reload(format!("{ch}: no material"));
                };
                furs(id)?;
                if done_mats.insert(id) {
                    // an edited asset material becomes native; the runtime swaps it into every slot
                    let c = cx.mat_native(m);
                    out.push_str(&c);
                }
            }
            Change::Ramp(rid) => {
                for m in new.materials.iter().filter(|m| m.toon == Some(rid)) {
                    furs(m.id)?;
                    if done_mats.insert(m.id) {
                        let c = cx.mat_native(m);
                        out.push_str(&c);
                    }
                }
            }
            Change::Light(id) => {
                let Some(o) = new.object(id) else {
                    return reload(format!("{ch}"));
                };
                let ObjKind::Light(l) = &o.kind else {
                    return reload(format!("{ch}: not a light"));
                };
                match old.object(id).map(|x| &x.kind) {
                    Some(ObjKind::Light(ol)) if ol.kind == l.kind => {}
                    _ => return reload(format!("light {} changed type", o.name)),
                }
                out.push_str(&call("light_set", &[json!(o.name), light_d(l)]));
            }
            Change::Camera(id) => {
                let Some(o) = new.object(id) else {
                    return reload(format!("{ch}"));
                };
                let ObjKind::Camera(c) = &o.kind else {
                    return reload(format!("{ch}: not a camera"));
                };
                out.push_str(&call("cam_set", &[json!(o.name), cam_d(new, c)]));
            }
            Change::Object(id) => {
                let (Some(a), Some(b)) = (old.object(id), new.object(id)) else {
                    return reload(format!("{ch}"));
                };
                let same_kind = std::mem::discriminant(&a.kind) == std::mem::discriminant(&b.kind)
                    && match (&a.kind, &b.kind) {
                        (ObjKind::Mesh(x), ObjKind::Mesh(y)) => {
                            x.mesh == y.mesh && x.skin == y.skin && x.outline == y.outline
                        }
                        _ => true,
                    };
                if a.name != b.name || !same_kind || a.extras != b.extras {
                    return reload(format!("object {} rebuilt", b.name));
                }
                if a.strands != b.strands {
                    return reload(format!("the strands of {} changed", b.name));
                }
                if a.rig != b.rig
                    || a.cons != b.cons
                    || a.armature != b.armature
                    || a.parent_bone != b.parent_bone
                {
                    return reload(format!("rig of {} changed", b.name));
                }
                if a.visible != b.visible {
                    out.push_str(&call("vis", &[json!(b.name), json!(b.visible)]));
                }
                if (a.shadow, a.camera, a.shadow_catcher, a.holdout)
                    != (b.shadow, b.camera, b.shadow_catcher, b.holdout)
                {
                    out.push_str(&rays_line(b));
                }
                if a.parent != b.parent {
                    if matches!(plan.objs.get(&id), Some(ObjSrc::Joint(..))) {
                        return reload(format!("joint {} reparented", b.name));
                    }
                    let p = b.parent.and_then(|p| new.object(p)).map(|o| o.name.clone());
                    out.push_str(&call("reparent", &[json!(b.name), json!(p), xf_val(&b.xf)]));
                }
                if let (ObjKind::Mesh(x), ObjKind::Mesh(y)) = (&a.kind, &b.kind) {
                    if x.morph != y.morph {
                        out.push_str(&call("morph", &[json!(b.name), fs(&y.morph)]));
                    }
                }
            }
            Change::Add(Kind::Object, id) => {
                let Some(o) = new.object(id) else {
                    return reload(format!("{ch}"));
                };
                if let ObjKind::Mesh(mi) = &o.kind {
                    if !old.meshes.iter().any(|m| m.id == mi.mesh) {
                        return reload(format!("object {} needs a new mesh", o.name));
                    }
                }
                obj_call(&mut cx, o, &mut out, &mut st);
                strands::calls(&mut cx, o, &mut out)?;
            }
            Change::Remove(Kind::Object, id) => {
                let Some(o) = old.object(id) else { continue };
                if matches!(plan.objs.get(&id), Some(ObjSrc::Joint(..))) {
                    return reload(format!("joint {} removed", o.name));
                }
                out.push_str(&call("remove", &[json!(o.name)]));
            }
            Change::Add(Kind::Material, id) => {
                if let Some(m) = new.material(id) {
                    if done_mats.insert(id) {
                        let c = cx.mat_native(m);
                        out.push_str(&c);
                    }
                }
            }
            Change::Remove(Kind::Material, _) => {}
            Change::World => {
                cx.notes.extend(endless_fog(new));
                out.push_str(&world_call(new, &plan.base));
            }
            Change::Render => {
                if old.render.bloom != new.render.bloom
                    || old.render.comp != new.render.comp
                    || old.render.extras != new.render.extras
                {
                    return reload("compositor or render extras changed".into());
                }
                let ex = kiln_io::extras::build(new, &plan.base);
                out.push_str(&call("render", &[render_d(new, &ex)]));
            }
            Change::Shot(_) | Change::Add(Kind::Shot, _) | Change::Remove(Kind::Shot, _) => {
                out.push_str(&markers_call(new));
            }
            Change::Timeline => {
                let t = &new.timeline;
                // the wind of fog and smoke is written in metres per frame
                let blown = |n: &kiln_ir::FogNoise| n.amount > 0.0 && n.wind != [0.0; 3];
                if t.fps != old.timeline.fps
                    && (new.world.fog.is_some_and(|g| blown(&g.noise))
                        || new.materials.iter().any(|m| m.volume.is_some_and(|v| blown(&v.noise))))
                {
                    return reload("fps changed under a wind".into());
                }
                out.push_str(&call("timeline", &[f(t.fps), json!(t.start), json!(t.end)]));
                out.push_str(&markers_call(new));
            }
            other => return reload(format!("{other} needs a full load")),
        }
    }
    if old.timeline.fps != new.timeline.fps {
        // the driver of `time` in a material graph holds the frame rate
        let timed = |m: &&Material| m.graph.as_ref().is_some_and(|g| g.nodes.iter().any(|n| n.kind == "time"));
        for m in new.materials.iter().filter(timed) {
            let c = cx.mat_graph(m);
            out.push_str(&c);
        }
    }
    if old.traces_glass() != new.traces_glass() && !cs.changes.contains(&Change::Render) {
        out.push_str(&call("render", &[render_d(new, &kiln_io::extras::build(new, &plan.base))]));
    }
    // keys whose numbers depend on the lamp or camera they are for (tint, blur, kind of lens)
    let was = Cx {
        s: old,
        plan,
        assets: Assets::new(plan.base.clone()),
        images: ImageCache::new(plan.opts.cache.join("img")),
        notes: Vec::new(),
    };
    let edited: HashSet<Id> = cs.changes.iter().filter(|c| matches!(c, Change::Light(_) | Change::Camera(_))).filter_map(Change::id).collect();
    for t in new.clips.iter().flat_map(|c| &c.tracks).filter(|t| edited.contains(&t.target)) {
        match (track_call(&was, t), track_call(&cx, t)) {
            (a, b) if a == b => {}
            (_, Some(l)) => out.push_str(&l),
            _ => return reload(format!("{} has keys that no longer do anything", new.object(t.target).map_or("?", |o| o.name.as_str()))),
        }
    }
    out.push_str(&only_calls(new, Some(old)));
    st.script_bytes = out.len();
    Ok(Compiled {
        script: out,
        notes: cx.notes,
        stats: st,
    })
}

/// Whether `m` would be built natively (for reports).
pub fn mat_mode(plan: &Plan, m: Id) -> MatMode {
    plan.mats.get(&m).copied().unwrap_or(MatMode::Native)
}

#[allow(dead_code)]
fn alpha_blend(m: &Material) -> bool {
    m.alpha == AlphaMode::Blend
}

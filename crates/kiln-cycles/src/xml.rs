//! Kiln IR at one frame -> Cycles XML for the standalone binary (Phase 0 build with patch 0002).
//! One `<object>` per (mesh object, primitive); skinned and morphed meshes are deformed here and
//! written in world space. Materials come from [`crate::graph`] (the same graph the bridge builds).
use crate::eval::{self, light_strength, xdir, xform, Pose};
use crate::graph::{self, Graph, Kind as GK, Val};
use crate::imgcache::ImageCache;
use kiln_io::glb::{self, Assets};
use kiln_ir::camera::Pano;
use kiln_ir::math::{mat4_mul, Mat4};
use kiln_ir::{
    AreaShape, AssetRef, Id, LightKind, MeshData, MeshSrc, ObjKind, Proj, Scene, SensorFit,
    TexSlot, Track,
};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Principled BSDF socket defaults written for every principled node (Blender's UI defaults; the
/// Cycles node defaults differ for some).
const PRINCIPLED_DEFAULTS: &[(&str, &str)] = &[
    ("base_color", "0.8 0.8 0.8"),
    ("metallic", "0"),
    ("roughness", "0.5"),
    ("ior", "1.5"),
    ("alpha", "1"),
    ("diffuse_roughness", "0"),
    ("subsurface_weight", "0"),
    ("subsurface_radius", "1 0.2 0.1"),
    ("subsurface_scale", "0.05"),
    ("subsurface_ior", "1.4"),
    ("subsurface_anisotropy", "0"),
    ("specular_ior_level", "0.5"),
    ("specular_tint", "1 1 1"),
    ("anisotropic", "0"),
    ("anisotropic_rotation", "0"),
    ("transmission_weight", "0"),
    ("transmission_dispersion_scale", "0"),
    ("transmission_dispersion_abbe_number", "20"),
    ("coat_weight", "0"),
    ("coat_roughness", "0.03"),
    ("coat_ior", "1.5"),
    ("coat_tint", "1 1 1"),
    ("sheen_weight", "0"),
    ("sheen_roughness", "0.5"),
    ("sheen_tint", "1 1 1"),
    ("emission_color", "1 1 1"),
    ("emission_strength", "0"),
    ("thin_film_thickness", "0"),
    ("thin_film_ior", "1.33"),
    ("distribution", "multi_ggx"),
    ("subsurface_method", "random_walk"),
];

/// [`HEADER`] with the scene's bounce limits `[max, diffuse, glossy, transmission, transparent]`.
///
/// ```
/// let h = kiln_cycles::xml::header([16, 4, 16, 16, 8]);
/// assert!(h.contains(r#"max_bounce="16" max_diffuse_bounce="4" max_glossy_bounce="16" max_transmission_bounce="16""#));
/// assert!(h.contains(r#"transparent_max_bounce="8""#));
/// ```
pub fn header(b: [u32; 5]) -> String {
    HEADER
        .replace(
            r#"max_bounce="12" max_diffuse_bounce="4" max_glossy_bounce="4" max_transmission_bounce="12""#,
            &format!(
                r#"max_bounce="{}" max_diffuse_bounce="{}" max_glossy_bounce="{}" max_transmission_bounce="{}""#,
                b[0], b[1], b[2], b[3]
            ),
        )
        .replace(
            r#"transparent_max_bounce="8""#,
            &format!(r#"transparent_max_bounce="{}""#, b[4]),
        )
}

/// Film + integrator, as Blender 5.3.1 syncs its defaults (Phase 0 template).
const HEADER: &str = r#"<film exposure="1" filter_type="blackman_harris" filter_width="1.5" denoising_pass_follow_reflections="true"/>
<integrator min_bounce="0" max_bounce="12" max_diffuse_bounce="4" max_glossy_bounce="4" max_transmission_bounce="12" max_volume_bounce="0" transparent_min_bounce="0" transparent_max_bounce="8" volume_ray_marching="false" volume_max_steps="1024" volume_step_rate="1" caustics_reflective="true" caustics_refractive="true" filter_glossy="1" seed="0" sample_clamp_direct="0" sample_clamp_indirect="10" motion_blur="false" use_light_tree="true" light_sampling_threshold="0.01" sampling_pattern="blue_noise_pure" use_adaptive_sampling="true" adaptive_threshold="0.1" adaptive_min_samples="0" ao_bounces="0" scrambling_distance="1" use_denoise="true" denoiser_type="openimagedenoise" denoise_use_gpu="true" denoiser_prefilter="accurate" denoiser_quality="high" use_guiding="false" use_pixel_jitter="false"/>
"#;

/// One exported frame.
#[derive(Clone, Debug)]
pub struct Frame {
    pub xml: String,
    pub width: u32,
    pub height: u32,
    pub objects: usize,
    pub triangles: usize,
    pub lights: usize,
}

/// Features of `s` that standalone Cycles cannot reproduce (empty = supported).
///
/// ```
/// let mut s = kiln_ir::Scene::new("s");
/// assert!(kiln_cycles::xml::unsupported(&s).is_empty());
/// s.render.look = "Punchy".into();
/// assert_eq!(kiln_cycles::xml::unsupported(&s), vec!["view look Punchy"]);
/// ```
pub fn unsupported(s: &Scene) -> Vec<String> {
    let mut u: Vec<String> = Vec::new();
    let mut add = |x: String| {
        if !u.contains(&x) {
            u.push(x)
        }
    };
    if s.objects.iter().any(|o| !o.strands.is_empty()) {
        add("strands".into());
    }
    if s.world.fog.is_some_and(|f| f.bounds.is_none()) {
        // standalone Cycles drew the scene as if there was no fog (SSIM .997 with the fog taken out)
        add("fog in the whole world (world fog= without fog_min= and fog_max=)".into());
    }
    if s.has_phys() {
        add("physics that is not baked".into());
    }
    if !s.code.is_empty() {
        add("code that has not run".into());
    }
    if s.things_move() {
        add("moves of things that are not keys yet".into());
    }
    if s.reflect() > 0.0 && s.world.hdri.is_none() {
        add("world reflect".into());
    }
    let r = &s.render;
    if !(r.look.is_empty() || r.look == "None") {
        add(format!("view look {}", r.look));
    }
    if r.view != "AgX" && r.view != "Standard" {
        add(format!("view transform {}", r.view));
    }
    if r.transparent {
        add("film transparent".into());
    }
    for o in &s.objects {
        if matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Area && l.soft > 0.0) {
            add(format!("soft= of {}", o.name));
        }
    }
    if r.shutter > 0.0 {
        add("motion blur (shutter)".into());
    }
    if r.round.is_some() {
        add("rounded edges (render round=)".into());
    }
    for o in &s.objects {
        if matches!(&o.kind, ObjKind::Light(l) if !l.only.is_empty()) {
            add(format!("only= of {}", o.name));
        }
        if o.shadow_catcher || o.holdout {
            add(format!("shadow_catcher= or holdout= of {}", o.name));
        }
    }
    for k in r.extras.keys() {
        match k.as_str() {
            "eevee" | "workbench" | "glare" => {}
            "compositor" => add("compositor graph".into()),
            k => add(format!("render extra {k}")),
        }
    }
    if !s.lineart.is_empty() {
        add("Line Art (Grease Pencil)".into());
    }
    if s.world.fog.is_some_and(|f| f.height > 0.0 || f.noise.amount > 0.0) {
        add("height fog and uneven fog (world fog_height=, fog_over=, fog_noise=)".into());
    }
    for m in &s.materials {
        if m.graph.is_some() {
            add("material graphs".into());
        }
        let g = graph::material(s, m);
        for e in &g.eevee_only {
            add(e.clone());
        }
        if g.uv_sets.iter().any(|&i| i != 0) {
            add("second UV set (TEXCOORD_1 textures)".into());
        }
        if m.tex(TexSlot::Aniso).is_some() {
            add("anisotropy texture".into());
        }
        if m.vertex_color
            && (m.tex(TexSlot::Normal).is_some() || m.tex(TexSlot::ClearcoatNormal).is_some())
        {
            add("vertex colours (COLOR_0) with a normal map".into());
        }
        if m.volume.is_some() {
            add("fog bodies (mat volume=)".into());
        }
        if m.extras.contains_key("bpy") {
            add("Blender-only material extras".into());
        }
    }
    for o in &s.objects {
        if o.extras.contains_key("bpy") {
            add("Blender-only object extras".into());
        }
        if let ObjKind::Mesh(mi) = &o.kind {
            if mi.outline.as_ref().is_some_and(|ol| !ol.baked) {
                add("outline modifier (inverted hull)".into());
            }
        }
        if let ObjKind::Camera(c) = &o.kind {
            if c.dof.as_ref().is_some_and(|d| d.focus_obj.is_some()) {
                add("DOF focus object".into());
            }
            if c.stereo.is_some() {
                add("stereo camera".into());
            }
            if c.proj == Proj::Custom {
                add("camera rays written as code".into());
            }
        }
    }
    if s.extras.contains_key("bpy") {
        add("Blender-only scene extras".into());
    }
    if s.timeline.shots.iter().any(|sh| sh.ext.is_some()) {
        add("external shots (render per shot)".into());
    }
    u
}

fn abs(base: &Path, f: &str) -> String {
    let p = Path::new(f);
    glb::normalize(
        &if p.is_absolute() {
            p.to_path_buf()
        } else {
            base.join(p)
        }
        .to_string_lossy(),
    )
}

/// Column-major 16 floats (what the Cycles XML `matrix` attribute reads).
/// Cycles object ray visibility (`PATH_RAY_VISIBILITY_*`, kernel/types.h): all = 255, camera = 1,
/// shadow = 32 | 64 (opaque | transparent).
///
/// ```
/// let mut o = kiln_ir::Object::new(kiln_ir::Id(1), "o");
/// assert_eq!(kiln_cycles::xml::visibility(&o), 255);
/// o.shadow = false;
/// o.camera = false;
/// assert_eq!(kiln_cycles::xml::visibility(&o), 255 - 1 - 96);
/// // a card in front of a lamp only shades
/// o.shadow = true;
/// for k in ["visible_diffuse", "visible_glossy", "visible_transmission", "visible_volume_scatter"] {
///     o.extras.insert(k.into(), false.into());
/// }
/// assert_eq!(kiln_cycles::xml::visibility(&o), 96);
/// ```
pub fn visibility(o: &kiln_ir::Object) -> u32 {
    let mut v = 255;
    if !o.camera {
        v &= !1;
    }
    if !o.shadow {
        v &= !(32 | 64);
    }
    // Blender's own words for the kinds of rays, kept as extras: all four off leaves the shadow
    let off = |k: &str| o.extras.get(k).and_then(|x| x.as_bool()) == Some(false);
    if ["visible_diffuse", "visible_glossy", "visible_transmission", "visible_volume_scatter"].iter().all(|k| off(k)) {
        v &= 1 | 32 | 64;
    }
    v
}

fn colmajor(m: &Mat4) -> String {
    let mut s = String::new();
    for c in 0..4 {
        for r in m.iter() {
            let _ = write!(s, "{} ", r[c] as f32);
        }
    }
    s.pop();
    s
}

fn v3(v: [f32; 3]) -> String {
    format!("{} {} {}", v[0], v[1], v[2])
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

/// Per-scene export state (assets, meshes, tracks and shaders load once; frames reuse them).
pub struct Exporter<'a> {
    s: &'a Scene,
    base: PathBuf,
    assets: Assets,
    images: ImageCache,
    meshes: HashMap<Id, MeshData>,
    ibm: HashMap<Id, Vec<Mat4>>,
    tracks: Vec<Track>,
    shaders: String,
    shader_of: HashMap<Id, String>,
    /// Directory the XML is written to (the reader resolves file names against it).
    xml_dir: PathBuf,
    pub notes: Vec<String>,
}

impl<'a> Exporter<'a> {
    /// Load what `s` references; `cache` receives extracted images; the XML will live in `xml_dir`.
    pub fn new(
        s: &'a Scene,
        base: &Path,
        cache: &Path,
        xml_dir: &Path,
    ) -> Result<Exporter<'a>, String> {
        let mut assets = Assets::new(base);
        let (tracks, skipped) = eval::load_tracks(s, &mut assets)?;
        let mut ex = Exporter {
            s,
            base: base.to_path_buf(),
            assets,
            images: ImageCache::new(cache.join("img")),
            meshes: HashMap::new(),
            ibm: HashMap::new(),
            tracks,
            shaders: String::new(),
            shader_of: HashMap::new(),
            xml_dir: xml_dir.to_path_buf(),
            notes: vec![],
        };
        if skipped > 0 {
            ex.notes
                .push(format!("{skipped} animation channels without a target"));
        }
        for me in &s.meshes {
            let md = match &me.src {
                MeshSrc::Ref(r) => kiln_io::load::mesh_data(&mut ex.assets, r)
                    .map_err(|e| format!("mesh {}: {e}", me.name))?,
                MeshSrc::Prim(p) => kiln_io::prim::build(p),
                MeshSrc::Inline(d) => (**d).clone(),
            };
            ex.meshes.insert(me.id, md);
        }
        for k in &s.skins {
            let m = kiln_io::load::skin_ibm(s, k, &mut ex.assets)
                .map_err(|e| format!("skin {}: {e}", k.name))?;
            ex.ibm.insert(k.id, m);
        }
        let mut sh = String::new();
        sh.push_str("<shader name=\"light_default\">\n  <emission name=\"e\" color=\"1 1 1\" strength=\"1\"/>\n  <connect from=\"e emission\" to=\"output surface\"/>\n</shader>\n");
        for (i, m) in s.materials.iter().enumerate() {
            let name = format!("m{i}");
            let g = graph::material(s, m);
            let x = ex.shader_xml(&name, &g)?;
            sh.push_str(&x);
            ex.shader_of.insert(m.id, name);
        }
        sh.push_str("<shader name=\"m_default\">\n  <principled_bsdf name=\"p\"/>\n  <connect from=\"p bsdf\" to=\"output surface\"/>\n</shader>\n");
        ex.shaders = sh;
        Ok(ex)
    }

    fn image_attrs(&mut self, r: &graph::ImgRef) -> Result<String, String> {
        let ar = AssetRef {
            file: abs(&self.base, &r.src.file),
            frag: r.src.frag.clone(),
        };
        let p = self.images.path(&mut self.assets, &ar)?;
        Ok(format!(
            "filename=\"{}\" colorspace=\"{}\" interpolation=\"{}\" alpha_type=\"unassociated\" projection=\"flat\" extension=\"{}\"",
            esc(&self.rel(&p.to_string_lossy())),
            if r.data { "Non-Color" } else { "sRGB" },
            r.interpolation().1,
            r.extension().1
        ))
    }

    fn rel(&self, p: &str) -> String {
        glb::relative(p, &self.xml_dir.to_string_lossy())
    }

    fn shader_xml(&mut self, name: &str, g: &Graph) -> Result<String, String> {
        let mut x = format!("<shader name=\"{name}\">\n");
        let out_key = g
            .nodes
            .iter()
            .find(|n| n.kind == GK::Output)
            .map(|n| n.key.clone());
        for n in &g.nodes {
            let Some(cy) = n.kind.cy() else {
                return Err(format!(
                    "{name}: node {:?} has no Cycles equivalent",
                    n.kind.bl()
                ));
            };
            if n.kind == GK::Output {
                continue;
            }
            // normal maps need the mesh's UV tangents, where the colours travel (`frame`): white, reported above
            let mapped = |n: &graph::Node| matches!(n.kind, GK::NormalMap(_));
            if n.kind == GK::VertexColor && g.nodes.iter().any(mapped) {
                let _ = writeln!(x, "  <color name=\"{}\" value=\"1 1 1\"/>", n.key);
                continue;
            }
            // Blender's UI defaults where the Cycles node default differs (Emission strength is 10 in Cycles)
            let defaults: &[(&str, &str)] = match &n.kind {
                GK::Principled => PRINCIPLED_DEFAULTS,
                GK::Emission => &[("color", "1 1 1"), ("strength", "1")],
                GK::Math(_) => &[("value1", "0.5"), ("value2", "0.5")],
                _ => &[],
            };
            let mut attrs: Vec<(String, String)> = defaults
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let extra = match &n.kind {
                GK::Image(r) => self.image_attrs(r)?,
                GK::UvMap(_) => "attribute=\"\" from_dupli=\"false\"".into(),
                GK::NormalMap(_) => "space=\"tangent\" attribute=\"\"".into(),
                // the XML reader has no colours: they travel in the mesh's UV tangents (`frame`)
                GK::VertexColor => "attribute=\"tangent\"".into(),
                GK::Bevel => format!("samples=\"{}\"", graph::BEVEL_SAMPLES),
                GK::Mapping => "mapping_type=\"point\"".into(),
                GK::SepColor => "color_type=\"rgb\"".into(),
                GK::Math(op) => format!("math_type=\"{}\" use_clamp=\"false\"", op.to_lowercase()),
                GK::MixMul => {
                    "blend_type=\"multiply\" use_clamp=\"false\" use_clamp_result=\"false\"".into()
                }
                GK::MixAdd => {
                    "blend_type=\"add\" use_clamp=\"false\" use_clamp_result=\"false\"".into()
                }
                GK::Ramp(..) => return Err(format!("{name}: colour ramp not exported")),
                _ => String::new(),
            };
            for (s, v) in &n.inputs {
                let val = match v {
                    Val::F(f) => format!("{f}"),
                    Val::Rgba(c) => format!("{} {} {}", c[0], c[1], c[2]),
                    Val::V3(c) => v3(*c),
                };
                match attrs.iter_mut().find(|(k, _)| k == s.cy) {
                    Some(a) => a.1 = val,
                    None => attrs.push((s.cy.to_string(), val)),
                }
            }
            let _ = write!(x, "  <{cy} name=\"{}\" {extra}", n.key);
            for (k, v) in attrs {
                let _ = write!(x, " {k}=\"{v}\"");
            }
            x.push_str("/>\n");
        }
        for l in &g.links {
            let to = if Some(&l.to) == out_key.as_ref() {
                "output".to_string()
            } else {
                l.to.clone()
            };
            let _ = writeln!(
                x,
                "  <connect from=\"{} {}\" to=\"{to} {}\"/>",
                l.from, l.out.cy, l.inp.cy
            );
        }
        x.push_str("</shader>\n");
        Ok(x)
    }

    /// Cycles XML of frame `f`.
    pub fn frame(&mut self, f: i32) -> Result<Frame, String> {
        let s = self.s;
        let p: Pose = eval::pose(s, &self.tracks, f as f32);
        let r = &s.render;
        let w = (r.res[0] * r.pct / 100).max(1);
        let h = (r.res[1] * r.pct / 100).max(1);
        let mut x = String::with_capacity(1 << 20);
        x.push_str("<cycles>\n");
        x.push_str(&header(s.bounces()).replace(
            r#"max_volume_bounce="0""#,
            &format!(r#"max_volume_bounce="{}""#, s.world.fog_bounces),
        ));
        // camera
        let cam_id = s.active_camera(f).ok_or("no camera")?;
        let cam = p.cams.get(&cam_id).ok_or("active camera is not a camera")?;
        let cw = p.world[&cam_id];
        let (loc, q, _) = kiln_ir::math::mat4_decompose(&cw);
        let mut cm = kiln_ir::math::trs_to_mat4(loc, q, [1.0, 1.0, -1.0]);
        if let Some(p) = cam.pano {
            // Cycles' panoramas look along x with z up, its mirror ball along y (blender_camera_matrix)
            let turn = if p == Pano::Mirror {
                [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
            } else {
                [[0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [-1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
            };
            cm = kiln_ir::math::mat4_mul(&kiln_ir::math::trs_to_mat4(loc, q, [1.0; 3]), &turn);
        }
        cm[3] = [0.0, 0.0, 0.0, 1.0];
        let (xr, yr) = (w as f64, h as f64);
        let horiz = match cam.fit {
            SensorFit::Auto => xr > yr,
            SensorFit::Horizontal => true,
            SensorFit::Vertical => false,
        };
        let (ar, asp) = if horiz {
            (xr / yr, (xr / yr, 1.0))
        } else {
            (yr / xr, (1.0, yr / xr))
        };
        let lens = cam.lens as f64;
        // Blender: an explicit vertical fit measures the sensor_height, every other fit sensor (width)
        let sensor = if cam.fit == SensorFit::Vertical {
            cam.sensor_height
        } else {
            cam.sensor
        };
        let fov = 2.0 * ((0.5 * sensor as f64) / lens / ar).atan();
        let (ap, fd) = match &cam.dof {
            Some(d) => (
                (lens * 1e-3) / (2.0 * (d.fstop as f64).max(1e-5)),
                d.focus as f64,
            ),
            None => (0.0, 0.0),
        };
        let (blades, brot, ratio) = cam
            .dof
            .as_ref()
            .map_or((0, 0.0, 1.0), |d| (d.blades, d.rotation, d.ratio));
        let mut vp = (-asp.0, asp.0, -asp.1, asp.1);
        let ty = if cam.proj == Proj::Ortho {
            let k = cam.ortho_scale as f64 / 2.0;
            vp = (vp.0 * k, vp.1 * k, vp.2 * k, vp.3 * k);
            "orthograph"
        } else if cam.pano.is_some() {
            vp = (0.0, 1.0, 0.0, 1.0);
            "panorama"
        } else {
            "perspective"
        };
        let mv = match cam.proj {
            Proj::Persp => 2.0 * ar,
            Proj::Ortho => f64::from(cam.ortho_scale),
            _ => 1.0,
        };
        let (dx, dy) = (mv * f64::from(cam.shift[0]), mv * f64::from(cam.shift[1]));
        vp = (vp.0 + dx, vp.1 + dx, vp.2 + dy, vp.3 + dy);
        let mm = if horiz { [sensor, sensor / ar as f32] } else { [sensor / ar as f32, sensor] };
        let pano = cam.pano.map(pano_xml).unwrap_or_default();
        let mm = if cam.pano.is_some() { mm } else { [cam.sensor, cam.sensor_height] };
        let _ = writeln!(
            x,
            "<transform matrix=\"{}\">\n  <camera camera_type=\"{ty}\" width=\"{w}\" height=\"{h}\" fov=\"{}\" nearclip=\"{}\" farclip=\"{}\" aperturesize=\"{}\" focaldistance=\"{}\" blades=\"{blades}\" bladesrotation=\"{brot}\" aperture_ratio=\"{ratio}\" sensorwidth=\"{}\" sensorheight=\"{}\" viewplane.left=\"{}\" viewplane.right=\"{}\" viewplane.bottom=\"{}\" viewplane.top=\"{}\"{pano}/>\n</transform>",
            colmajor(&cm), fov as f32, cam.clip[0], cam.clip[1], ap as f32, fd as f32, mm[0], mm[1], vp.0 as f32, vp.1 as f32, vp.2 as f32, vp.3 as f32
        );
        // world
        let wo = &s.world;
        let _ = writeln!(
            x,
            "<background transparent=\"{}\" visibility=\"127\">",
            r.transparent
        );
        match &wo.hdri {
            Some(hd) => {
                let path = abs(&self.base, hd);
                let lin = path.to_ascii_lowercase().ends_with(".exr")
                    || path.to_ascii_lowercase().ends_with(".hdr");
                let _ = writeln!(
                    x,
                    "  <texture_coordinate name=\"tc\" from_dupli=\"false\"/>\n  <mapping name=\"map\" location=\"0 0 0\" rotation=\"{}\" scale=\"1 1 1\" mapping_type=\"point\"/>\n  <environment_texture name=\"env\" filename=\"{}\" colorspace=\"{}\" interpolation=\"linear\" alpha_type=\"associated\" projection=\"equirectangular\"/>\n  <background_shader name=\"bg\" strength=\"{}\"/>\n  <connect from=\"tc generated\" to=\"map vector\"/>\n  <connect from=\"map vector\" to=\"env vector\"/>\n  <connect from=\"env color\" to=\"bg color\"/>\n  <connect from=\"bg background\" to=\"output surface\"/>",
                    v3(wo.rot), esc(&self.rel(&path)), if lin { "Linear Rec.709" } else { "sRGB" }, wo.strength
                );
            }
            None => {
                let _ = writeln!(
                    x,
                    "  <background_shader name=\"bg\" color=\"{}\" strength=\"{}\"/>\n  <connect from=\"bg background\" to=\"output surface\"/>",
                    v3(wo.color),
                    wo.strength
                );
            }
        }
        // `world fog=` without a box: Principled Volume on the world's Volume output (as kiln-bridge)
        let fog_node = |f: &kiln_ir::Fog| {
            format!(
                "  <principled_volume name=\"fog\" color=\"{}\" density=\"{}\" anisotropy=\"{}\"/>\n  <connect from=\"fog volume\" to=\"output volume\"/>\n",
                v3(f.color),
                f.density,
                f.anisotropy
            )
        };
        if let Some(f) = wo.fog.as_ref().filter(|f| f.bounds.is_none()) {
            x.push_str(&fog_node(f));
        }
        x.push_str("</background>\n<state shader=\"default_background\">\n  <light light_type=\"background\" map_resolution=\"0\" use_mis=\"true\" max_bounces=\"1024\" use_caustics=\"false\" cast_shadow=\"true\"/>\n</state>\n");
        x.push_str(&self.shaders);
        // `world fog= fog_min= fog_max=`: a volume-only cube (kiln-bridge's KilnFog)
        if let Some((f, [lo, hi])) = wo.fog.as_ref().and_then(|f| Some((f, f.bounds?))) {
            let _ = write!(x, "<shader name=\"kiln_fog\">\n{}</shader>\n", fog_node(f));
            x.push_str("<object name=\"KilnFog\" visibility=\"255\"/>\n<state object=\"KilnFog\" shader=\"kiln_fog\">\n    <mesh P=\"");
            let c: Vec<[f32; 3]> = (0..8)
                .map(|i| {
                    // 1 mm larger, as in kiln-bridge: a floor in a face of the box would count as outside
                    let pick = |k: usize| if i >> k & 1 == 1 { hi[k] + 1e-3 } else { lo[k] - 1e-3 };
                    [pick(0), pick(1), pick(2)]
                })
                .collect();
            join3(&mut x, &c);
            x.push_str("\" nverts=\"");
            x.push_str("3 ".repeat(12).trim_end());
            x.push_str("\" verts=\"0 2 3 0 3 1 4 5 7 4 7 6 0 1 5 0 5 4 2 6 7 2 7 3 0 4 6 0 6 2 1 3 7 1 7 5\"/>\n</state>\n");
        }
        // lights
        let mut n_lights = 0;
        for o in &s.objects {
            let ObjKind::Light(_) = &o.kind else { continue };
            if !o.shown(p.vis.get(&o.id).copied()) {
                continue;
            }
            let l = &p.lights[&o.id];
            let e = light_strength(l);
            let c = l.rgb();
            let st = [c[0] * e, c[1] * e, c[2] * e];
            // Blender syncs is_sphere = !use_soft_falloff
            let sphere = !l.soft_falloff;
            let (ty, extra) = match l.kind {
                LightKind::Point => (
                    "point",
                    format!("radius=\"{}\" is_sphere=\"{sphere}\"", l.radius),
                ),
                LightKind::Spot => (
                    "spot",
                    format!(
                        "radius=\"{}\" is_sphere=\"{sphere}\" angle=\"{}\" smooth=\"{}\"",
                        l.radius, l.cone, l.blend
                    ),
                ),
                LightKind::Sun => ("sun", format!("angle=\"{}\"", l.angle)),
                LightKind::Area => {
                    let sq = matches!(l.shape, AreaShape::Square | AreaShape::Disk);
                    let el = matches!(l.shape, AreaShape::Disk | AreaShape::Ellipse);
                    ("area", format!("sizeu=\"{}\" sizev=\"{}\" ellipse=\"{el}\" spread=\"{}\" is_portal=\"false\"", l.size[0], if sq { l.size[0] } else { l.size[1] }, l.spread))
                }
            };
            let _ = writeln!(
                x,
                "<state shader=\"light_default\">\n  <transform matrix=\"{}\">\n    <light light_type=\"{ty}\" strength=\"{}\" cast_shadow=\"{}\" use_mis=\"true\" use_caustics=\"false\" max_bounces=\"1024\" normalize=\"true\" object_visibility=\"254\" {extra}/>\n  </transform>\n</state>",
                colmajor(&p.world[&o.id]),
                v3(st),
                l.shadow
            );
            n_lights += 1;
        }
        // meshes
        let (mut n_obj, mut n_tri) = (0, 0);
        for o in &s.objects {
            let ObjKind::Mesh(mi) = &o.kind else { continue };
            if !o.shown(p.vis.get(&o.id).copied()) {
                continue;
            }
            let Some(me) = s.mesh(mi.mesh) else { continue };
            let Some(md) = self.meshes.get(&mi.mesh) else {
                continue;
            };
            let weights = p.morph.get(&o.id).cloned().unwrap_or_default();
            let skin = mi
                .skin
                .and_then(|k| s.skins.iter().find(|x| x.id == k))
                .map(|k| {
                    let ibm = self.ibm.get(&k.id).cloned().unwrap_or_default();
                    k.joints
                        .iter()
                        .enumerate()
                        .map(|(i, j)| {
                            mat4_mul(
                                p.world.get(j).unwrap_or(&kiln_ir::math::IDENTITY),
                                ibm.get(i).unwrap_or(&kiln_ir::math::IDENTITY),
                            )
                        })
                        .collect::<Vec<Mat4>>()
                });
            let tfm = if skin.is_some() {
                kiln_ir::math::IDENTITY
            } else {
                p.world[&o.id]
            };
            for (pi, pr) in md.prims.iter().enumerate() {
                if pr.mode != 4 || pr.positions.is_empty() {
                    continue;
                }
                let mut pos = pr.positions.clone();
                let mut nor = pr.normals.clone();
                for (k, t) in pr.targets.iter().enumerate() {
                    let wk = weights.get(k).copied().unwrap_or(0.0);
                    if wk == 0.0 {
                        continue;
                    }
                    for (v, d) in pos.iter_mut().zip(&t.positions) {
                        for c in 0..3 {
                            v[c] += wk * d[c];
                        }
                    }
                    if nor.len() == t.normals.len() {
                        for (v, d) in nor.iter_mut().zip(&t.normals) {
                            for c in 0..3 {
                                v[c] += wk * d[c];
                            }
                        }
                    }
                }
                if let (Some(js), false) = (&skin, pr.joints.is_empty()) {
                    for vi in 0..pos.len() {
                        let (j, wt) = (
                            pr.joints[vi],
                            pr.weights.get(vi).copied().unwrap_or([1.0, 0.0, 0.0, 0.0]),
                        );
                        let mut m = [[0f64; 4]; 4];
                        for k in 0..4 {
                            if wt[k] == 0.0 {
                                continue;
                            }
                            let jm = js.get(j[k] as usize).unwrap_or(&kiln_ir::math::IDENTITY);
                            for a in 0..4 {
                                for b in 0..4 {
                                    m[a][b] += wt[k] as f64 * jm[a][b];
                                }
                            }
                        }
                        pos[vi] = xform(&m, pos[vi]);
                        if vi < nor.len() {
                            nor[vi] = xdir(&m, nor[vi]);
                        }
                    }
                }
                for n in &mut nor {
                    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                    if l > 0.0 {
                        *n = [n[0] / l, n[1] / l, n[2] / l];
                    }
                }
                let idx: Vec<u32> = if pr.indices.is_empty() {
                    (0..pos.len() as u32).collect()
                } else {
                    pr.indices.clone()
                };
                let ntri = idx.len() / 3;
                if ntri == 0 {
                    continue;
                }
                let mat = me.mats.get(pi).or(me.mats.last());
                let shader = mat
                    .and_then(|m| self.shader_of.get(m))
                    .cloned()
                    .unwrap_or_else(|| "m_default".into());
                let needs_tangent = mat.and_then(|m| s.material(*m)).is_some_and(|m| {
                    m.tex(TexSlot::Normal).is_some() || m.tex(TexSlot::ClearcoatNormal).is_some()
                });
                let vcol = mat
                    .and_then(|m| s.material(*m))
                    .is_some_and(|m| m.vertex_color);
                let smooth = nor.len() == pos.len();
                let uv: Option<Vec<[f32; 2]>> = (pr.uv0.len() == pos.len())
                    .then(|| pr.uv0.iter().map(|t| [t[0], 1.0 - t[1]]).collect());
                let oname = format!("o{}_{pi}", o.id.0);
                let _ = writeln!(
                    x,
                    "<object name=\"{oname}\" visibility=\"{}\" shadow_terminator_geometry_offset=\"0.1\" shadow_terminator_shading_offset=\"0\" is_shadow_catcher=\"false\" use_holdout=\"false\"/>\n<transform matrix=\"{}\">\n  <state object=\"{oname}\" shader=\"{shader}\" interpolation=\"{}\">",
                    visibility(o),
                    colmajor(&tfm),
                    if smooth { "smooth" } else { "flat" }
                );
                x.push_str("    <mesh P=\"");
                join3(&mut x, &pos);
                x.push_str("\" nverts=\"");
                x.push_str("3 ".repeat(ntri).trim_end());
                x.push_str("\" verts=\"");
                for (i, v) in idx[..ntri * 3].iter().enumerate() {
                    if i > 0 {
                        x.push(' ');
                    }
                    let _ = write!(x, "{v}");
                }
                x.push('"');
                if smooth {
                    x.push_str(" N=\"");
                    join3(&mut x, &nor);
                    x.push('"');
                }
                if let Some(uv) = &uv {
                    x.push_str(" UV=\"");
                    for (i, v) in idx[..ntri * 3].iter().enumerate() {
                        let t = uv[*v as usize];
                        if i > 0 {
                            x.push(' ');
                        }
                        let _ = write!(x, "{} {}", t[0], t[1]);
                    }
                    x.push('"');
                    if needs_tangent && smooth {
                        let (tg, sg) = tangents(&pos, &nor, uv, &idx[..ntri * 3]);
                        x.push_str(" tangent=\"");
                        join3(&mut x, &tg);
                        x.push_str("\" tangent_sign=\"");
                        for (i, v) in sg.iter().enumerate() {
                            if i > 0 {
                                x.push(' ');
                            }
                            let _ = write!(x, "{v}");
                        }
                        x.push('"');
                    }
                }
                if vcol && !(needs_tangent && smooth && uv.is_some()) {
                    // no colours = white, as in fast and pt
                    let c = |v: u32| match pr.colors.get(v as usize) {
                        Some(c) => [c[0], c[1], c[2]].map(|x| x.clamp(0.0, 1.0)),
                        None => [1.0; 3],
                    };
                    let c: Vec<[f32; 3]> = idx[..ntri * 3].iter().map(|v| c(*v)).collect();
                    x.push_str(" tangent=\"");
                    join3(&mut x, &c);
                    x.push('"');
                }
                x.push_str("/>\n  </state>\n</transform>\n");
                n_obj += 1;
                n_tri += ntri;
            }
        }
        x.push_str("</cycles>\n");
        Ok(Frame {
            xml: x,
            width: w,
            height: h,
            objects: n_obj,
            triangles: n_tri,
            lights: n_lights,
        })
    }
}

fn join3(x: &mut String, v: &[[f32; 3]]) {
    for (i, p) in v.iter().enumerate() {
        if i > 0 {
            x.push(' ');
        }
        let _ = write!(x, "{} {} {}", p[0], p[1], p[2]);
    }
}

struct Mikk<'a> {
    pos: &'a [[f32; 3]],
    nor: &'a [[f32; 3]],
    uv: &'a [[f32; 2]],
    idx: &'a [u32],
    out: Vec<[f32; 4]>,
}

impl mikktspace::Geometry for Mikk<'_> {
    fn num_faces(&self) -> usize {
        self.idx.len() / 3
    }
    fn num_vertices_of_face(&self, _f: usize) -> usize {
        3
    }
    fn position(&self, f: usize, v: usize) -> [f32; 3] {
        self.pos[self.idx[f * 3 + v] as usize]
    }
    fn normal(&self, f: usize, v: usize) -> [f32; 3] {
        self.nor[self.idx[f * 3 + v] as usize]
    }
    fn tex_coord(&self, f: usize, v: usize) -> [f32; 2] {
        self.uv[self.idx[f * 3 + v] as usize]
    }
    fn set_tangent_encoded(&mut self, t: [f32; 4], f: usize, v: usize) {
        self.out[f * 3 + v] = t;
    }
}

/// MikkTSpace tangents per corner (what Blender computes for normal maps): (tangent, sign).
///
/// ```
/// let pos = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
/// let nor = [[0.0, 0.0, 1.0]; 3];
/// let uv = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
/// let (t, s) = kiln_cycles::xml::tangents(&pos, &nor, &uv, &[0, 1, 2]);
/// assert!((t[0][0] - 1.0).abs() < 1e-4 && s[0] == 1.0);
/// ```
pub fn tangents(
    pos: &[[f32; 3]],
    nor: &[[f32; 3]],
    uv: &[[f32; 2]],
    idx: &[u32],
) -> (Vec<[f32; 3]>, Vec<f32>) {
    let mut g = Mikk {
        pos,
        nor,
        uv,
        idx,
        out: vec![[1.0, 0.0, 0.0, 1.0]; idx.len()],
    };
    mikktspace::generate_tangents(&mut g);
    let t = g.out.iter().map(|t| [t[0], t[1], t[2]]).collect();
    let s = g
        .out
        .iter()
        .map(|t| if t[3] < 0.0 { -1.0 } else { 1.0 })
        .collect();
    (t, s)
}

/// The camera attributes of a panorama, in Cycles' names.
fn pano_xml(p: Pano) -> String {
    let (kind, n): (&str, Vec<(&str, f32)>) = match p {
        Pano::Equirect { lat, lon } => (
            "equirectangular",
            vec![("latitude_min", lat[0]), ("latitude_max", lat[1]), ("longitude_min", lon[0]), ("longitude_max", lon[1])],
        ),
        Pano::Equidistant { fov } => ("fisheye_equidistant", vec![("fisheye_fov", fov)]),
        Pano::Equisolid { fov, lens } => ("fisheye_equisolid", vec![("fisheye_fov", fov), ("fisheye_lens", lens)]),
        Pano::Poly { fov, k } => (
            "fisheye_lens_polynomial",
            vec![
                ("fisheye_fov", fov),
                ("fisheye_polynomial_k0", k[0]),
                ("fisheye_polynomial_k1", k[1]),
                ("fisheye_polynomial_k2", k[2]),
                ("fisheye_polynomial_k3", k[3]),
                ("fisheye_polynomial_k4", k[4]),
            ],
        ),
        Pano::Mirror => ("mirrorball", vec![]),
        Pano::Cylinder { lon, tall, radius } => (
            "central_cylindrical",
            vec![
                ("central_cylindrical_range_u_min", lon[0]),
                ("central_cylindrical_range_u_max", lon[1]),
                ("central_cylindrical_range_v_min", tall[0] / radius),
                ("central_cylindrical_range_v_max", tall[1] / radius),
            ],
        ),
        Pano::Face => ("equiangular_cubemap_face", vec![]),
    };
    let mut x = format!(" panorama_type=\"{kind}\"");
    for (k, v) in n {
        let _ = write!(x, " {k}=\"{v}\"");
    }
    x
}

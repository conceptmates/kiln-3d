//! Phase 0 `extras.json` (Blender-only scene data) -> Jolteon's glTF extras schema, and GLB container I/O.
//! Port of the first Python port's `inject_extras` minus the per-frame pose bake (animation is now
//! played back by the resident session instead). `kiln-io` owns this mapping once `kiln-ir` lands.

use crate::error::{load_err, Result};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const GLB_MAGIC: u32 = 0x4654_6C67;
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;

/// JSON and BIN chunks of a `.glb`.
#[derive(Clone, Debug, PartialEq)]
pub struct Glb {
    pub json: Value,
    pub bin: Vec<u8>,
}

impl Glb {
    /// Parse a binary glTF container.
    ///
    /// ```
    /// let glb = kiln_render::extras::Glb { json: serde_json::json!({"asset": {"version": "2.0"}}), bin: vec![1, 2, 3] };
    /// let back = kiln_render::extras::Glb::parse(&glb.to_bytes()).unwrap();
    /// assert_eq!(back.bin[..3], [1, 2, 3]);
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let (json, bin) = Self::split(bytes)?;
        Ok(Self { json, bin: bin.to_vec() })
    }

    /// [`Glb::parse`] that leaves the binary chunk where it is.
    ///
    /// ```
    /// use kiln_render::extras::Glb;
    /// let file = Glb { json: serde_json::json!({"asset": {"version": "2.0"}}), bin: vec![1, 2, 3, 4] }.to_bytes();
    /// let (json, bin) = Glb::split(&file).unwrap();
    /// assert!(json["asset"]["version"] == "2.0" && bin == [1, 2, 3, 4] && file.as_ptr_range().contains(&bin.as_ptr()));
    /// ```
    pub fn split(bytes: &[u8]) -> Result<(Value, &[u8])> {
        let u32_at = |o: usize| {
            bytes
                .get(o..o + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        if u32_at(0) != Some(GLB_MAGIC) {
            return Err(load_err("not a .glb (bad magic)"));
        }
        let mut pos = 12usize;
        let (mut json, mut bin) = (None, &[][..]);
        while let (Some(len), Some(kind)) = (u32_at(pos), u32_at(pos + 4)) {
            let (start, end) = (pos + 8, pos + 8 + len as usize);
            let data = bytes
                .get(start..end)
                .ok_or_else(|| load_err("truncated .glb chunk"))?;
            match kind {
                CHUNK_JSON => {
                    json = Some(
                        serde_json::from_slice(data)
                            .map_err(|e| load_err(format!("glb JSON: {e}")))?,
                    )
                }
                CHUNK_BIN => bin = data,
                _ => {}
            }
            pos = end;
        }
        Ok((json.ok_or_else(|| load_err(".glb has no JSON chunk"))?, bin))
    }

    /// Serialize back to a `.glb` (chunks padded to 4 bytes).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut js = serde_json::to_vec(&self.json).unwrap_or_default();
        while !js.len().is_multiple_of(4) {
            js.push(b' ');
        }
        let len = self.bin.len().next_multiple_of(4);
        let total = 12 + 8 + js.len() + if len == 0 { 0 } else { 8 + len };
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(js.len() as u32).to_le_bytes());
        out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
        out.extend_from_slice(&js);
        if len > 0 {
            out.extend_from_slice(&(len as u32).to_le_bytes());
            out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
            out.extend_from_slice(&self.bin);
            out.resize(total, 0);
        }
        out
    }
}

/// Options for mapping `extras.json`.
///
/// ```
/// let o = kiln_render::extras::ExtrasOptions::default();
/// assert!(o.glare && o.env_dirs.is_empty());
/// ```
#[derive(Clone, Debug)]
pub struct ExtrasOptions {
    /// Directories holding Jolteon-readable copies (`<stem>.exr`, ZIP/RLE/none) of world HDRIs whose originals
    /// use EXR compressions Jolteon cannot read (Blender's studio lights are DWAB).
    pub env_dirs: Vec<PathBuf>,
    /// Map a compositor Glare (Bloom) node to `jolteon_glare`: Blender's bloom, on the GPU in fast mode (patch
    /// k08) and as the CPU post (port-02) in pt / audit renders. On by default.
    pub glare: bool,
}

impl Default for ExtrasOptions {
    fn default() -> Self {
        ExtrasOptions {
            env_dirs: Vec::new(),
            glare: true,
        }
    }
}

/// glTF Y-up -> Blender Z-up for a point: `(x, y, z) -> (x, -z, y)`.
fn g2b(p: [f32; 3]) -> [f32; 3] {
    [p[0], -p[2], p[1]]
}

fn f(v: &Value, default: f64) -> f64 {
    v.as_f64().unwrap_or(default)
}

fn arr3(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array()?;
    Some([
        a.first()?.as_f64()?,
        a.get(1)?.as_f64()?,
        a.get(2)?.as_f64()?,
    ])
}

/// Area light (Jolteon `jolteon_area_lights` record) from an `extras.json` entry and, when it is animated,
/// the Z-up world position of the glTF empty that carries it.
pub fn area_light_record(a: &Value, animated_pos: Option<[f32; 3]>) -> Option<Value> {
    let m = a.get("matrix_world")?.as_array()?;
    let row = |r: usize| -> Option<[f64; 4]> {
        let x = m.get(r)?.as_array()?;
        Some([
            x.first()?.as_f64()?,
            x.get(1)?.as_f64()?,
            x.get(2)?.as_f64()?,
            x.get(3)?.as_f64()?,
        ])
    };
    let (r0, r1, r2) = (row(0)?, row(1)?, row(2)?);
    let col = |k: usize| [r0[k], r1[k], r2[k]];
    let norm = |c: [f64; 3]| (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
    let (cx, cy, cz) = (col(0), col(1), col(2));
    let (sx, sy, sz) = (
        norm(cx).max(1e-12),
        norm(cy).max(1e-12),
        norm(cz).max(1e-12),
    );
    let mut pos = [r0[3], r1[3], r2[3]];
    if let Some(p) = animated_pos {
        pos = [p[0] as f64, p[1] as f64, p[2] as f64];
    }
    let shape = a.get("shape").and_then(Value::as_str).unwrap_or("SQUARE");
    let size = f(a.get("size").unwrap_or(&Value::Null), 1.0);
    let size_y = if matches!(shape, "RECTANGLE" | "ELLIPSE") {
        f(a.get("size_y").unwrap_or(&Value::Null), size)
    } else {
        size
    };
    let color = arr3(a.get("color").unwrap_or(&Value::Null)).unwrap_or([1.0; 3]);
    Some(json!({
        "name": a.get("name").cloned().unwrap_or(Value::Null),
        "pos": pos,
        "dir": [-cz[0] / sz, -cz[1] / sz, -cz[2] / sz],
        "up": [cy[0] / sy, cy[1] / sy, cy[2] / sy],
        "width": size * sx,
        "height": size_y * sy,
        "color": color,
        "power": f(a.get("power_w").unwrap_or(&Value::Null), 100.0),
        "shape": if matches!(shape, "DISK" | "ELLIPSE") { "DISK" } else { "RECTANGLE" },
        "spread": f(a.get("spread").unwrap_or(&Value::Null), std::f64::consts::PI),
        "soft": f(a.get("soft").unwrap_or(&Value::Null), 0.0),
        "smooth": 0.0,
    }))
}

/// Resolve a world HDRI path to a Jolteon-readable file (`env_dirs/<stem>.exr` first).
pub fn resolve_env(path: &str, env_dirs: &[PathBuf]) -> String {
    let stem = Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    for d in env_dirs {
        for cand in [
            d.join(format!("{stem}.exr")),
            d.join(format!("world_{stem}.exr")),
        ] {
            if cand.is_file() {
                return cand.to_string_lossy().into_owned();
            }
        }
    }
    path.to_string()
}

/// The compositor Glare node of `extras.json`, if any.
pub fn glare_node(ex: &Value) -> Option<&Value> {
    ex.get("compositor")?
        .get("nodes")?
        .as_array()?
        .iter()
        .find(|n| {
            n.get("type")
                .and_then(Value::as_str)
                .is_some_and(|t| t.contains("Glare"))
                || n.get("bl_idname")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.contains("Glare"))
        })
}

/// Blender Line Art entries (`line_art[]`: Grease Pencil LINEART modifier properties, as kiln-io and the Blender
/// exporter write them) as Jolteon k43 records; modifiers off for render are skipped.
///
/// ```
/// let ex = serde_json::json!({"line_art": [{"radius": 0.004, "use_contour": true, "use_crease": false,
///     "crease_threshold": 2.4, "gp_material": {"color": [0.1, 0.1, 0.1, 1.0]}}, {"show_render": false}]});
/// let l = kiln_render::extras::lineart_extras(&ex);
/// assert_eq!(l.len(), 1);
/// assert_eq!(l[0]["radius"], 0.004);
/// assert_eq!(l[0]["crease_edges"], false);
/// assert_eq!(l[0]["color"][0], 0.1);
/// ```
pub fn lineart_extras(ex: &Value) -> Vec<Value> {
    let Some(arr) = ex.get("line_art").and_then(Value::as_array) else {
        return vec![];
    };
    arr.iter()
        .filter(|l| l.get("show_render").and_then(Value::as_bool) != Some(false))
        .map(|l| {
            let b = |k: &str, d: bool| l.get(k).and_then(Value::as_bool).unwrap_or(d);
            let color = l
                .pointer("/gp_material/color")
                .and_then(Value::as_array)
                .map(|c| {
                    (0..4)
                        .map(|i| f(c.get(i).unwrap_or(&Value::Null), 1.0))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| vec![0.0, 0.0, 0.0, 1.0]);
            json!({
                "color": color,
                "radius": f(&l["radius"], 0.0025),
                "opacity": f(&l["opacity"], 1.0),
                "crease": f(&l["crease_threshold"], 140f64.to_radians()),
                "contour": b("use_contour", true),
                "crease_edges": b("use_crease", true),
                "intersection": b("use_intersection", true),
                "material": b("use_material", false),
            })
        })
        .collect()
}

/// Write Jolteon's scene / node / camera extras into the glTF JSON (frame-0 values). `area_pos` gives the
/// Z-up world position of animated area lights by name.
pub fn inject(
    json: &mut Value,
    ex: &Value,
    opts: &ExtrasOptions,
    area_pos: &dyn Fn(&str) -> Option<[f32; 3]>,
) {
    let scene_idx = json.get("scene").and_then(Value::as_u64).unwrap_or(0) as usize;
    let mut e = Map::new();
    // EEVEE Raytracing (screen-traced reflections), emulated by the fast renderer (jolteon k39).
    if ex
        .pointer("/render/eevee/use_raytracing")
        .and_then(Value::as_bool)
        == Some(true)
    {
        e.insert("jolteon_eevee_raytracing".into(), json!(true));
    }
    // Blender Cycles' path limits and sample clamps (scene.cycles: Blender's defaults unless the scene's
    // `x={"cycles":{..}}` sets them), followed by the GPU path tracer (jolteon k50).
    let cy = |k: &str, d: f64| {
        ex.pointer(&format!("/render/cycles/{k}"))
            .and_then(Value::as_f64)
            .unwrap_or(d)
    };
    e.insert(
        "jolteon_cycles".into(),
        json!({
            "max_bounces": cy("max_bounces", 12.0).max(0.0) as u64,
            "diffuse_bounces": cy("diffuse_bounces", 4.0).max(0.0) as u64,
            "glossy_bounces": cy("glossy_bounces", 4.0).max(0.0) as u64,
            "transmission_bounces": cy("transmission_bounces", 12.0).max(0.0) as u64,
            "direct_clamp": cy("sample_clamp_direct", 0.0),
            "indirect_clamp": cy("sample_clamp_indirect", 10.0),
        }),
    );
    // Line Art (Grease Pencil LINEART modifiers), drawn by the fast renderer's line pass (jolteon k43).
    let lineart = lineart_extras(ex);
    if !lineart.is_empty() {
        e.insert("jolteon_lineart".into(), Value::Array(lineart));
    }
    let cm = ex.get("color_management").cloned().unwrap_or(Value::Null);
    e.insert(
        "jolteon_view_transform".into(),
        json!(cm
            .get("view_transform")
            .and_then(Value::as_str)
            .unwrap_or("Standard")),
    );
    e.insert(
        "jolteon_exposure_ev".into(),
        json!(f(cm.get("exposure").unwrap_or(&Value::Null), 0.0)),
    );
    // `render transparent=true` (k116)
    if ex.get("render").and_then(|r| r.get("film_transparent")).and_then(Value::as_bool) == Some(true) {
        e.insert("jolteon_transparent".into(), json!(true));
    }
    // `render round=` (k119)
    if let Some(r) = ex.get("render").and_then(|r| r.get("round")).and_then(Value::as_f64) {
        e.insert("jolteon_round".into(), json!(r));
    }
    // Blender look ("AgX - Punchy", ...): jolteon k47 bakes Blender's AgX looks.
    if let Some(look) = cm.get("look").and_then(Value::as_str) {
        if !(look.is_empty() || look == "None") {
            e.insert("jolteon_look".into(), json!(look));
        }
    }
    if opts.glare {
        if let Some(g) = glare_node(ex).and_then(|g| g.get("inputs")) {
            if g.get("Type")
                .and_then(Value::as_str)
                .is_some_and(|t| t.eq_ignore_ascii_case("bloom"))
            {
                let clamp = g.get("Clamp").and_then(Value::as_bool).unwrap_or(false);
                let tint = arr3(g.get("Tint").unwrap_or(&Value::Null)).unwrap_or([1.0; 3]);
                e.insert(
                    "jolteon_glare".into(),
                    json!({
                        "threshold": f(&g["Threshold"], 1.0), "smoothness": f(&g["Smoothness"], 0.1),
                        "strength": f(&g["Strength"], 1.0), "size": f(&g["Size"], 0.5),
                        "maximum": if clamp { f(&g["Maximum"], 0.0) } else { 0.0 },
                        "saturation": f(&g["Saturation"], 1.0), "tint": tint,
                    }),
                );
            }
        }
    }
    let w = ex.get("world").cloned().unwrap_or(Value::Null);
    // Kiln `world fog=` (kiln-io `extras.world.fog`): Blender's world Principled Volume = jolteon's uniform world
    // medium (sigma_s = color x density, sigma_a = (1 - color) x density, HG g), fast and pt (k71). `fog_height=`: the
    // density falls to 1/e per `height` metres above `base`; `fog_noise=`: `jolteon_ir::KilnFog` (k86).
    if let Some(n) = w.get("fog_bounces") {
        e.insert("jolteon_fog_bounces".into(), n.clone());
    }
    if let Some(fog) = w.get("fog").filter(|v| f(&v["density"], 0.0) > 0.0) {
        let height = f(&fog["height"], 0.0);
        e.insert(
            "jolteon_world_volume".into(),
            json!({"density": f(&fog["density"], 0.0), "color": arr3(&fog["color"]).unwrap_or([1.0; 3]),
                   "anisotropy": f(&fog["anisotropy"], 0.0), "bounds": fog["bounds"],
                   "height_falloff": if height > 0.0 { 1.0 / height } else { 0.0 }, "height_base": f(&fog["base"], 0.0),
                   // height fog thins out by itself: no distance limit is needed
                   "max_distance": if height > 0.0 && w.get("fog_over").is_some() { 1e5 } else if height > 0.0 { 5000.0 } else { 0.0 }, "noise": fog_noise(&fog["noise"])}),
        );
    }
    match w.get("type").and_then(Value::as_str) {
        Some("hdri") => {
            let path = w.get("path").and_then(Value::as_str).unwrap_or("");
            let rot_z = w
                .get("rotation_euler_rad")
                .and_then(|r| r.get(2))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            e.insert(
                "jolteon_world_env".into(),
                json!({"path": resolve_env(path, &opts.env_dirs), "strength": f(&w["strength"], 1.0),
                       "rotation_deg": rot_z.to_degrees(), "bg_ev": 0.0}),
            );
        }
        Some("color") => {
            let s = f(&w["strength"], 1.0);
            let c = arr3(&w["color"]).unwrap_or([0.05; 3]);
            e.insert(
                "jolteon_world".into(),
                json!([c[0] * s, c[1] * s, c[2] * s]),
            );
            // Kiln `world reflect=` (the IR's `Scene::reflect`, set by `ir.rs`): glossy rays see Blender's studio
            // sky (jolteon k48).
            let r = f(w.get("reflect").unwrap_or(&Value::Null), 0.0);
            if r > 0.0 {
                e.insert("jolteon_world_reflect".into(), json!(r));
            }
        }
        _ => {}
    }
    let lights: Vec<Value> = ex
        .get("area_lights")
        .and_then(Value::as_array)
        .map(|v| {
            v.iter()
                .filter_map(|a| {
                    let name = a.get("name").and_then(Value::as_str).unwrap_or("");
                    let animated = a
                        .get("animated")
                        .is_some_and(|x| !x.is_null() && x != &json!(false));
                    area_light_record(a, if animated { area_pos(name) } else { None })
                })
                .collect()
        })
        .unwrap_or_default();
    if !lights.is_empty() {
        e.insert("jolteon_area_lights".into(), Value::Array(lights));
    }
    // Lights without shadows (`light X shadow=off`, jolteon k100).
    let off: Vec<&str> = ["area_lights", "punctual_lights_blender_units"]
        .iter()
        .filter_map(|k| ex.get(k).and_then(Value::as_array))
        .flatten()
        .filter(|l| l.get("use_shadow") == Some(&json!(false)))
        .filter_map(|l| l.get("name").and_then(Value::as_str))
        .collect();
    if !off.is_empty() {
        e.insert("jolteon_no_shadow_lights".into(), json!(off));
    }
    // Lights for some objects alone (`light X only=A,B`, jolteon k104): a number for every different set of objects.
    let mut sets: Vec<&Value> = vec![];
    let mut only: Vec<Value> = vec![];
    for l in ex.get("light_only").and_then(Value::as_array).into_iter().flatten() {
        let at = sets.iter().position(|s| *s == &l["objects"]).unwrap_or_else(|| {
            sets.push(&l["objects"]);
            sets.len() - 1
        });
        only.push(json!([l["light"], at + 1]));
    }
    if !only.is_empty() {
        e.insert("jolteon_only_lights".into(), Value::Array(only));
    }
    let mut member: std::collections::BTreeMap<&str, u32> = Default::default();
    for (i, s) in sets.iter().enumerate() {
        for n in s.as_array().into_iter().flatten().filter_map(Value::as_str) {
            *member.entry(n).or_default() |= 1 << i;
        }
    }
    if let Some(scene) = json
        .get_mut("scenes")
        .and_then(|s| s.get_mut(scene_idx))
        .and_then(Value::as_object_mut)
    {
        let extras = scene.entry("extras").or_insert_with(|| json!({}));
        if let Some(obj) = extras.as_object_mut() {
            obj.extend(e);
        }
    }
    // Sun angular diameter (glTF has none) on the light's node.
    let names: Vec<(usize, String)> = json
        .get("nodes")
        .and_then(Value::as_array)
        .map(|n| {
            n.iter()
                .enumerate()
                .filter_map(|(i, x)| Some((i, x.get("name")?.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    for pl in ex
        .get("punctual_lights_blender_units")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(name) = pl.get("name").and_then(Value::as_str) else {
            continue;
        };
        // Sun: angular diameter. Point / spot (kiln k69): Blender's `shadow_soft_size` = the sphere radius Cycles
        // samples (soft shadows, highlight size); Jolteon otherwise used a fixed 0.05 m (the IR default is 0.25).
        let (key, v) = match pl.get("type").and_then(Value::as_str) {
            Some("SUN") => match pl.get("angle_rad").and_then(Value::as_f64) {
                Some(a) => ("jolteon_sun_angle", a.to_degrees()),
                None => continue,
            },
            Some("POINT" | "SPOT") => match pl.get("shadow_soft_size").and_then(Value::as_f64) {
                Some(r) => ("jolteon_light_radius", r.max(0.0)),
                None => continue,
            },
            _ => continue,
        };
        if let Some(&(ni, _)) = names.iter().find(|(_, n)| n == name) {
            if let Some(node) = json["nodes"].get_mut(ni).and_then(Value::as_object_mut) {
                let extras = node.entry("extras").or_insert_with(|| json!({}));
                extras[key] = json!(v);
            }
        }
    }
    // Inverted-hull outlines added as a modifier (`baked: false`; the IR's `outline=` on a mesh object): Jolteon
    // k44 builds the Solidify shell on that node.
    for h in ex
        .get("outlines_inverted_hull")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if h.get("baked").and_then(Value::as_bool) != Some(false) {
            continue;
        }
        let Some(name) = h.get("object").and_then(Value::as_str) else {
            continue;
        };
        if let Some(&(ni, _)) = names.iter().find(|(_, n)| n == name) {
            if let Some(node) = json["nodes"].get_mut(ni).and_then(Value::as_object_mut) {
                let extras = node.entry("extras").or_insert_with(|| json!({}));
                extras["jolteon_outline"] = json!({
                    "thickness": f(&h["thickness"], 0.02),
                    "offset": f(&h["offset"], 1.0),
                    "ink": h.get("ink_material").cloned().unwrap_or(Value::Null),
                });
            }
        }
    }
    for (name, bits) in member {
        if let Some(&(ni, _)) = names.iter().find(|(_, n)| n == name) {
            if let Some(node) = json["nodes"].get_mut(ni).and_then(Value::as_object_mut) {
                node.entry("extras").or_insert_with(|| json!({}))["jolteon_light_sets"] = json!(bits);
            }
        }
    }
    // Objects that cast no shadow or are hidden from the camera (`kiln_rays`, from kiln-render's IR source; Blender
    // `visible_shadow` / `visible_camera`): Jolteon's node visibility.
    for r in ex
        .get("kiln_rays")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(name) = r.get("object").and_then(Value::as_str) else {
            continue;
        };
        if let Some(&(ni, _)) = names.iter().find(|(_, n)| n == name) {
            if let Some(node) = json["nodes"].get_mut(ni).and_then(Value::as_object_mut) {
                let extras = node.entry("extras").or_insert_with(|| json!({}));
                if r.get("shadow").and_then(Value::as_bool) == Some(false) {
                    extras["jolteon_visible_shadow"] = json!(false);
                }
                if r.get("camera").and_then(Value::as_bool) == Some(false) {
                    extras["jolteon_visible_camera"] = json!(false);
                }
                for (k, to) in [("catcher", "jolteon_shadow_catcher"), ("holdout", "jolteon_holdout")] {
                    if r.get(k).and_then(Value::as_bool) == Some(true) {
                        extras[to] = json!(true);
                    }
                }
            }
        }
    }
    // Camera lens + depth of field on every camera.
    let cam = ex.get("camera").cloned().unwrap_or(Value::Null);
    let dof = cam.get("dof").cloned().unwrap_or(Value::Null);
    let use_dof = dof.get("use_dof").and_then(Value::as_bool).unwrap_or(false);
    let record = json!({
        "lens_mm": f(&cam["lens_mm"], 50.0),
        "fstop": if use_dof { f(&dof["aperture_fstop"], 0.0) } else { 0.0 },
        "focus": focus_at(&dof, ex, 0),
        "blades": dof.get("aperture_blades").and_then(Value::as_i64).unwrap_or(0),
        "rotation": f(&dof["aperture_rotation"], 0.0),
        "ratio": f(&dof["aperture_ratio"], 1.0),
    });
    if let Some(cams) = json.get_mut("cameras").and_then(Value::as_array_mut) {
        for c in cams {
            if let Some(o) = c.as_object_mut() {
                let extras = o.entry("extras").or_insert_with(|| json!({}));
                extras["jolteon_camera"] = record.clone();
            }
        }
    }
    npr_materials(json, ex);
}

/// Toon ramps and outline ink on the glTF materials (glTF only carries the toon materials' colour, as emission,
/// and leaves the ink material empty): `toon_shading` (materials by name) and `kiln.ramps` (material name lists)
/// -> `jolteon_toon` (k14) on each user, with the material's `kiln.ir.mat.<name>.rim` (k66);
/// `outlines_inverted_hull[].ink_material` -> unlit black, as Blender's
/// ink is a black Emission. Ramp interpolations other than CONSTANT are baked as LINEAR.
fn npr_materials(json: &mut Value, ex: &Value) {
    let mut toon: HashMap<String, Value> = HashMap::new();
    let first = ex.get("toon_shading").into_iter();
    let more = ex
        .pointer("/kiln/ramps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    for r in first.chain(more) {
        let stops: Vec<Value> = r
            .get("ramp")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|s| {
                let c = s.get("color")?.as_array()?;
                Some(json!([
                    f(&s["pos"], 0.0),
                    f(&c[0], 0.0),
                    f(&c[1], 0.0),
                    f(&c[2], 0.0)
                ]))
            })
            .collect();
        if stops.is_empty() {
            continue;
        }
        let interp = r
            .get("interpolation")
            .and_then(Value::as_str)
            .unwrap_or("LINEAR");
        let record = json!({"ramp": stops, "interp": interp});
        let names: Vec<String> = match r.get("materials") {
            Some(Value::Object(m)) => m.keys().cloned().collect(),
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|n| Some(n.as_str()?.to_string()))
                .collect(),
            _ => vec![],
        };
        for n in names {
            toon.entry(n).or_insert_with(|| record.clone());
        }
    }
    let inks: Vec<&str> = ex
        .get("outlines_inverted_hull")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|h| h.get("ink_material")?.as_str())
        .collect();
    let Some(mats) = json.get_mut("materials").and_then(Value::as_array_mut) else {
        return;
    };
    let mut unlit = false;
    for m in mats.iter_mut() {
        let name = m
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let Some(o) = m.as_object_mut() else {
            continue;
        };
        if let Some(t) = toon.get(&name) {
            let mut t = t.clone();
            // the material's toon rim (k66), kept by kiln-io in kiln.ir.mat
            let rim = ex
                .get("kiln")
                .and_then(|k| k.get("ir"))
                .and_then(|i| i.get("mat"))
                .and_then(|m| m.get(&name))
                .and_then(|e| e.get("rim"))
                .and_then(Value::as_f64)
                .filter(|r| *r > 0.0);
            if let Some(r) = rim {
                t["rim"] = json!(r);
            }
            let extras = o.entry("extras").or_insert_with(|| json!({}));
            extras["jolteon_toon"] = t;
        }
        // Kiln `mat vcol=true` (kept by kiln-io in kiln.ir.mat): base colour x the mesh's vertex colours (c01).
        let ir_mat = |k: &str| {
            let ir = ex.get("kiln")?.get("ir")?;
            ir.get("mat")?.get(&name)?.get(k)
        };
        if ir_mat("vcol").and_then(Value::as_bool) == Some(true) {
            let extras = o.entry("extras").or_insert_with(|| json!({}));
            extras["jolteon_vertex_color"] = json!(true);
        }
        // Kiln `mat bevel=` (kept by kiln-io in kiln.ir.mat): Blender's Bevel node radius -> jolteon's port of Cycles'
        // svm_bevel (k75; pt only, like Cycles; EEVEE and fast ignore it). jolteon's own probe bevel is not used:
        // it moved pt away from Cycles (bevel_cubes .9973 -> .9855).
        let bevel = ir_mat("bevel").and_then(Value::as_f64).filter(|r| *r > 0.0);
        if let Some(r) = bevel {
            let extras = o.entry("extras").or_insert_with(|| json!({}));
            extras["jolteon_bevel"] = json!(r);
        }
        // Kiln `mat shadow=clear` (k118).
        if ir_mat("clear_shadow").and_then(Value::as_bool) == Some(true) {
            let extras = o.entry("extras").or_insert_with(|| json!({}));
            extras["jolteon_clear_shadow"] = json!(true);
        }
        // Kiln `mat vary=` (m19); `vary.rs` gives every object its number.
        if let Some(v) = ir_mat("vary").and_then(Value::as_f64).filter(|v| *v > 0.0) {
            let extras = o.entry("extras").or_insert_with(|| json!({}));
            extras["jolteon_vary"] = json!(v);
        }
        // Kiln `mat volume=` (k86): a body of fog, `jolteon_ir::KilnFogBody::volume`.
        if let Some(v) = ex.pointer("/kiln/ir/mat").and_then(|m| m.get(&name)).and_then(|m| m.get("volume")) {
            let c = arr3(&v["color"]).unwrap_or([1.0; 3]);
            let n = fog_noise(&v["noise"]);
            let extras = o.entry("extras").or_insert_with(|| json!({}));
            extras["jolteon_volume"] = json!([f(&v["density"], 0.0), c[0], c[1], c[2], f(&v["anisotropy"], 0.0),
                f(&v["soft"], 0.0), n[0], n[1], n[2], n[3], n[4]]);
        }
        // Kiln `mat subsurface=` (k83): Blender's Principled Subsurface.
        let mat_ir = ex
            .get("kiln")
            .and_then(|k| k.get("ir"))
            .and_then(|i| i.get("mat"))
            .and_then(|m| m.get(&name));
        let num = |k: &str| mat_ir.and_then(|m| m.get(k)).and_then(Value::as_f64);
        if let Some(w) = num("subsurface").filter(|w| *w > 0.0) {
            let r = mat_ir
                .and_then(|m| m.get("subsurface_radius"))
                .and_then(|r| serde_json::from_value::<[f64; 3]>(r.clone()).ok())
                .unwrap_or(kiln_ir::SKIN_RADIUS.map(f64::from));
            let g = num("subsurface_anisotropy").unwrap_or(0.0);
            let extras = o.entry("extras").or_insert_with(|| json!({}));
            extras["jolteon_sss"] = json!([r[0], r[1], r[2], w, g]);
        }
        // Kiln's layers (k223): sheen, film, dispersion and the inside of glass stand in the glTF, these have no place there.
        if let Some(l) = mat_ir.and_then(|m| m.get("layers")) {
            let mut own = json!({"coat_color": l["coat_color"], "coat_ior": l["coat_ior"], "matte": l["diffuse_rough"]});
            if l["coat_dark"].is_number() {
                own["coat_dark"] = l["coat_dark"].clone();
            }
            let extras = o.entry("extras").or_insert_with(|| json!({}));
            extras["jolteon_layers"] = own;
        }
        if inks.contains(&name.as_str()) {
            o.insert(
                "pbrMetallicRoughness".into(),
                json!({"baseColorFactor": [0.0, 0.0, 0.0, 1.0], "metallicFactor": 0.0}),
            );
            let ext = o.entry("extensions").or_insert_with(|| json!({}));
            ext["KHR_materials_unlit"] = json!({});
            unlit = true;
        }
    }
    if unlit {
        let used = json
            .as_object_mut()
            .map(|o| o.entry("extensionsUsed").or_insert_with(|| json!([])));
        if let Some(Value::Array(u)) = used {
            if !u.iter().any(|v| v == "KHR_materials_unlit") {
                u.push(json!("KHR_materials_unlit"));
            }
        }
    }
}

/// Coloured glass (jolteon m20): mark the materials whose base colour tints the light that goes through. Returns what is
/// left out: with a glTF volume the light takes the volume's colour only.
pub(crate) fn tint_glass(json: &mut Value) -> Vec<String> {
    let mut notes = vec![];
    for m in json.get_mut("materials").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
        if !tints_glass(m) {
            continue;
        }
        if m.get("extensions").is_some_and(|e| e.get("KHR_materials_volume").is_some_and(|v| v.get("attenuationColor").is_some())) {
            // Kiln's own `glass_depth=`: the volume has the base colour
            let inside = &m["extensions"]["KHR_materials_volume"]["attenuationColor"];
            let face = m.get("pbrMetallicRoughness").map_or(&Value::Null, |p| &p["baseColorFactor"]);
            if (0..3).all(|i| face[i].is_number() && face[i] == inside[i]) {
                continue;
            }
            let name = m.get("name").and_then(Value::as_str).unwrap_or("?");
            notes.push(format!("mat {name}: glass with a volume takes the volume's colour, its base colour is left out"));
            continue;
        }
        let extras = m.entry("extras").or_insert_with(|| json!({}));
        extras["jolteon_glass_tint"] = json!(true);
    }
    notes
}

/// A material that lets light through and has a colour, a texture or vertex colours. A `jolteon_transmission_color`
/// written by hand wins.
fn tints_glass(m: &Map<String, Value>) -> bool {
    let ext = |n: &str| m.get("extensions").and_then(|e| e.get(n));
    let clear = ext("KHR_materials_transmission").and_then(|t| t.get("transmissionFactor")).and_then(Value::as_f64);
    let own = |n: &str| m.get("extras").and_then(|e| e.get(n)).is_some();
    clear.is_some_and(|w| w > 0.0) && !own("jolteon_transmission_color") && (coloured(m) || own("jolteon_vertex_color"))
}

fn coloured(m: &Map<String, Value>) -> bool {
    let Some(p) = m.get("pbrMetallicRoughness") else { return false };
    let white = |c: &Vec<Value>| c.iter().take(3).all(|v| v.as_f64().is_some_and(|v| v >= 1.0));
    p.get("baseColorTexture").is_some() || p.get("baseColorFactor").and_then(Value::as_array).is_some_and(|c| !white(c))
}

/// Camera focus distance at `frame` (per-frame focus pulls in `dof.focus_distance_per_frame`).
pub fn focus_at(dof: &Value, ex: &Value, frame: i64) -> f64 {
    let base = f(dof.get("focus_distance").unwrap_or(&Value::Null), 10.0);
    let f0 = ex
        .get("render")
        .and_then(|r| r.get("frames"))
        .and_then(|v| v.get(0))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    match dof
        .get("focus_distance_per_frame")
        .and_then(Value::as_array)
    {
        Some(pf) if !pf.is_empty() => {
            let i = (frame - f0).clamp(0, pf.len() as i64 - 1) as usize;
            pf[i].as_f64().unwrap_or(base)
        }
        _ => base,
    }
}

/// Z-up world position (Blender frame) of a glTF world matrix's translation.
pub fn zup_translation(world_cols: &[[f32; 4]; 4]) -> [f32; 3] {
    g2b([world_cols[3][0], world_cols[3][1], world_cols[3][2]])
}

/// `kiln_ir::FogNoise` as amount, size, wind x, y, z.
fn fog_noise(v: &Value) -> [f64; 5] {
    let n: kiln_ir::FogNoise = serde_json::from_value(v.clone()).unwrap_or_default();
    [n.amount, n.size, n.wind[0], n.wind[1], n.wind[2]].map(f64::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glb_round_trip_pads_chunks() {
        let g = Glb {
            json: json!({"asset": {"version": "2.0"}, "x": 1}),
            bin: vec![9; 5],
        };
        let bytes = g.to_bytes();
        assert_eq!(bytes.len() % 4, 0);
        let back = Glb::parse(&bytes).unwrap();
        assert_eq!(back.json, g.json);
        assert_eq!(&back.bin[..5], &[9; 5]);
        assert!(Glb::parse(b"nope").is_err());
    }

    #[test]
    fn area_light_matches_kiln_scene_py() {
        let a = json!({"name": "A", "matrix_world": [[1, 0, 0, 1], [0, 0, -1, 2], [0, 1, 0, 3], [0, 0, 0, 1]],
                       "shape": "RECTANGLE", "size": 2.0, "size_y": 0.5, "power_w": 600.0, "color": [1, 0.5, 0.25]});
        let r = area_light_record(&a, None).unwrap();
        assert_eq!(r["pos"], json!([1.0, 2.0, 3.0]));
        assert_eq!(r["dir"], json!([-0.0, 1.0, -0.0]));
        assert_eq!(r["width"], json!(2.0));
        assert_eq!(r["height"], json!(0.5));
        assert_eq!(r["shape"], json!("RECTANGLE"));
        assert_eq!(r["spread"], json!(std::f64::consts::PI));
        let moved = area_light_record(&a, Some([5.0, 6.0, 7.0])).unwrap();
        assert_eq!(moved["pos"], json!([5.0, 6.0, 7.0]));
    }

    #[test]
    fn inject_sets_scene_camera_and_sun_extras() {
        let mut j = json!({"scene": 0, "scenes": [{"nodes": [0, 1, 2]}], "nodes": [{"name": "Sun"}, {"name": "Lamp"}, {"name": "Spot"}],
            "cameras": [{"type": "perspective"}]});
        let ex = json!({
            "color_management": {"view_transform": "AgX", "exposure": 0.5},
            "world": {"type": "color", "color": [0.1, 0.2, 0.3], "strength": 2.0},
            "punctual_lights_blender_units": [{"name": "Sun", "type": "SUN", "angle_rad": 0.1},
                {"name": "Lamp", "type": "POINT", "shadow_soft_size": 0.25}, {"name": "Spot", "type": "SPOT"}],
            "camera": {"lens_mm": 45.0, "dof": {"use_dof": true, "aperture_fstop": 2.8, "focus_distance": 3.0}},
            "compositor": {"nodes": [{"type": "CompositorNodeGlare", "inputs": {"Type": "Bloom", "Strength": 0.8}}]}
        });
        inject(
            &mut j,
            &ex,
            &ExtrasOptions {
                env_dirs: vec![],
                glare: true,
            },
            &|_| None,
        );
        let e = &j["scenes"][0]["extras"];
        assert_eq!(e["jolteon_view_transform"], json!("AgX"));
        assert_eq!(e["jolteon_world"], json!([0.2, 0.4, 0.6]));
        assert_eq!(e["jolteon_glare"]["strength"], json!(0.8));
        assert!(
            (j["nodes"][0]["extras"]["jolteon_sun_angle"]
                .as_f64()
                .unwrap()
                - 5.7296)
                .abs()
                < 1e-3
        );
        // k69: point / spot radius (Blender shadow_soft_size); none given, Jolteon's own default
        assert_eq!(j["nodes"][1]["extras"]["jolteon_light_radius"], json!(0.25));
        assert!(j["nodes"][2].get("extras").is_none());
        assert_eq!(
            j["cameras"][0]["extras"]["jolteon_camera"]["fstop"],
            json!(2.8)
        );
        assert_eq!(
            j["cameras"][0]["extras"]["jolteon_camera"]["focus"],
            json!(3.0)
        );
    }

    #[test]
    fn only_coloured_glass_is_marked() {
        let glass = |base: Value, more: Value| {
            let mut m = json!({"name": "g", "pbrMetallicRoughness": base, "extensions": {"KHR_materials_transmission": {"transmissionFactor": 1.0}}});
            for (k, v) in more.as_object().unwrap() {
                m[k] = v.clone();
            }
            let mut j = json!({"materials": [m.clone()]});
            let notes = tint_glass(&mut j);
            let marked = j["materials"][0]["extras"]["jolteon_glass_tint"] == json!(true);
            assert!(marked || j["materials"][0] == m, "changed without a mark: {j}");
            (marked, notes.len())
        };
        let green = json!({"baseColorFactor": [0.1, 0.3, 0.1, 1.0]});
        let clear = json!({"extensions": {"KHR_materials_transmission": {"transmissionFactor": 0.0}}});
        let volume = json!({"extensions": {"KHR_materials_transmission": {"transmissionFactor": 1.0}, "KHR_materials_volume": {"attenuationColor": [1.0, 0.0, 0.0]}}});
        assert_eq!(glass(green.clone(), json!({})), (true, 0));
        assert_eq!(glass(json!({"baseColorTexture": {"index": 0}}), json!({})), (true, 0));
        assert_eq!(glass(json!({"baseColorFactor": [1.0, 1.0, 1.0, 1.0]}), json!({})), (false, 0));
        assert_eq!(glass(json!({}), json!({})), (false, 0));
        assert_eq!(glass(green.clone(), clear), (false, 0));
        assert_eq!(glass(green.clone(), json!({"extras": {"jolteon_transmission_color": [0.2, 0.5, 0.2]}})), (false, 0));
        assert_eq!(glass(green, volume), (false, 1), "a volume's colour wins and is named");
    }

    #[test]
    fn inject_marks_toon_ramps_and_unlit_ink() {
        let mut j = json!({"materials": [{"name": "toon_Cube", "emissiveFactor": [0.9, 0.4, 0.3]}, {"name": "ink"}, {"name": "other"}]});
        let ex = json!({
            "toon_shading": {"ramp": [{"pos": 0.0, "color": [0.28, 0.28, 0.34]}, {"pos": 0.7, "color": [1.0, 1.0, 1.0]}],
                             "interpolation": "CONSTANT", "materials": {"toon_Cube": [0.9, 0.4, 0.3]}},
            "outlines_inverted_hull": [{"object": "Cube", "ink_material": "ink"}]
        });
        inject(&mut j, &ex, &ExtrasOptions::default(), &|_| None);
        let t = &j["materials"][0]["extras"]["jolteon_toon"];
        assert_eq!(t["interp"], json!("CONSTANT"));
        assert_eq!(t["ramp"][1][0], json!(0.7));
        assert!(j["materials"][1]["extensions"]["KHR_materials_unlit"].is_object());
        assert_eq!(
            j["materials"][1]["pbrMetallicRoughness"]["baseColorFactor"][0],
            json!(0.0)
        );
        assert!(j["materials"][2].get("extras").is_none());
        assert_eq!(j["extensionsUsed"], json!(["KHR_materials_unlit"]));
        // Further IR ramps (kiln-io `kiln.ramps`) name their materials in a list.
        let mut j = json!({"materials": [{"name": "a"}, {"name": "b"}]});
        let ex = json!({"kiln": {"ramps": [{"ramp": [{"pos": 0.0, "color": [0.5, 0.5, 0.5]}],
                                           "interpolation": "EASE", "materials": ["b"]}]}});
        inject(&mut j, &ex, &ExtrasOptions::default(), &|_| None);
        assert!(j["materials"][0].get("extras").is_none());
        assert_eq!(
            j["materials"][1]["extras"]["jolteon_toon"]["interp"],
            json!("EASE")
        );
        // k66: a material's toon rim (kiln-io keeps it in kiln.ir.mat) rides along on its record only.
        let mut j = json!({"materials": [{"name": "a"}, {"name": "b"}]});
        let ex = json!({"kiln": {"ramps": [{"ramp": [{"pos": 0.0, "color": [0.5, 0.5, 0.5]}], "materials": ["a", "b"]}],
                                 "ir": {"mat": {"b": {"rim": 0.25}}}}});
        inject(&mut j, &ex, &ExtrasOptions::default(), &|_| None);
        assert!(j["materials"][0]["extras"]["jolteon_toon"]
            .get("rim")
            .is_none());
        assert_eq!(
            j["materials"][1]["extras"]["jolteon_toon"]["rim"],
            json!(0.25)
        );
    }

    #[test]
    fn focus_pull_and_env_resolution() {
        let ex = json!({"render": {"frames": [10, 20]}});
        let dof = json!({"focus_distance": 1.0, "focus_distance_per_frame": [1.0, 2.0, 3.0]});
        assert_eq!(focus_at(&dof, &ex, 11), 2.0);
        assert_eq!(focus_at(&dof, &ex, 99), 3.0);
        assert_eq!(resolve_env("/x/interior.exr", &[]), "/x/interior.exr");
        assert_eq!(
            zup_translation(&[
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [1.0, 2.0, 3.0, 1.0]
            ]),
            [1.0, -3.0, 2.0]
        );
    }
}

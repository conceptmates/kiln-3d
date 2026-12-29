//! IR -> GLB + `extras.json` (for the Blender bridge, `port/bridge/rebuild.py`).
//!
//! Referenced meshes/clips/skins are loaded through [`crate::load`] and rewritten (dense f32/u16/u32
//! accessors); images are embedded. Procedural meshes are generated and tagged `extras.kiln_prim` so a
//! re-import restores the primitive.
use crate::conv;
use crate::extras;
use crate::glb::{self, Assets};
use crate::load;
use crate::Error;
use kiln_ir::math::{self, Mat4};
use kiln_ir::*;
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// A glTF document in memory: every buffer view of it is a buffer of its own, and pictures may still lie in their files.
pub struct Parts {
    /// The document. Pictures from a file on disk have its whole path as `uri`.
    pub root: Value,
    /// The buffers, by number.
    pub bufs: Vec<Vec<u8>>,
}

impl Parts {
    /// As one `.glb`: all buffers behind each other in one.
    pub(crate) fn glb(mut self) -> Result<Vec<u8>, Error> {
        let mut starts = Vec::with_capacity(self.bufs.len());
        let mut len = 0usize;
        for b in &self.bufs {
            len = len.next_multiple_of(4);
            starts.push(len);
            len += b.len();
        }
        len = len.next_multiple_of(4);
        for v in self.root.get_mut("bufferViews").and_then(Value::as_array_mut).into_iter().flatten() {
            let i = v["buffer"].as_u64().unwrap_or(0) as usize;
            v["buffer"] = json!(0);
            v["byteOffset"] = json!(starts[i]);
        }
        if len > 0 {
            self.root["buffers"] = json!([{ "byteLength": len }]);
        } else if let Some(r) = self.root.as_object_mut() {
            r.remove("buffers");
        }
        let mut json = serde_json::to_vec(&self.root).map_err(|e| Error::Json(e.to_string()))?;
        json.resize(json.len().next_multiple_of(4), b' ');
        let total = 12 + 8 + json.len() + if len == 0 { 0 } else { 8 + len };
        let mut o = Vec::with_capacity(total);
        o.extend(b"glTF");
        o.extend(2u32.to_le_bytes());
        o.extend((total as u32).to_le_bytes());
        o.extend((json.len() as u32).to_le_bytes());
        o.extend(0x4E4F_534Au32.to_le_bytes());
        o.extend(&json);
        if len > 0 {
            o.extend((len as u32).to_le_bytes());
            o.extend(0x004E_4942u32.to_le_bytes());
            let from = o.len();
            // each is let go as soon as it is copied, so the meshes are there once
            for (b, at) in self.bufs.into_iter().zip(starts) {
                o.resize(from + at, 0);
                o.extend(b);
            }
            o.resize(from + len, 0);
        }
        Ok(o)
    }
}

/// Export result.
pub struct Exported {
    /// GLB bytes (none from [`parts`]).
    pub glb: Vec<u8>,
    /// `extras.json` contents.
    pub extras: Value,
    /// What could not be written (sorted, unique).
    pub dropped: Vec<String>,
    /// Baked particle systems: glTF has no particles, so the GLB only holds a placeholder object for each.
    pub clouds: Vec<crate::cloud::Cloud>,
    /// The object of every glTF node, in order (objects added by baking come after the scene's own).
    pub nodes: Vec<Id>,
    /// Materials with a graph, which glTF cannot carry, by the names they have in the GLB (particles use copies).
    pub graphs: Vec<Material>,
    /// Lens and focus keys the camera moves of the scene amount to (glTF has no place for them).
    pub camera_tracks: Vec<Track>,
    /// Lights with keys of their own (colour, power, sizes), which glTF has no place for either.
    pub lights: Vec<(Light, String, Vec<Track>)>,
    /// Keys that show and hide objects.
    pub shown: Vec<Track>,
}

/// Properties carried by glTF animation channels (the rest go to `extras.json` `kiln.tracks`).
///
/// ```
/// assert!(kiln_io::export::gltf_prop(kiln_ir::Prop::Quat));
/// assert!(!kiln_io::export::gltf_prop(kiln_ir::Prop::Focus));
/// ```
pub fn gltf_prop(p: Prop) -> bool {
    matches!(
        p,
        Prop::Pos | Prop::Rot | Prop::Quat | Prop::Scale | Prop::Morph
    )
}

/// Inverse of an affine/general 4x4 matrix (Gauss-Jordan; singular -> identity).
///
/// ```
/// use kiln_ir::math::*;
/// let m = trs_to_mat4([1.0, 2.0, 3.0], euler_to_quat([0.3, 0.2, 0.1]), [2.0, 2.0, 2.0]);
/// let p = mat4_mul(&m, &kiln_io::export::invert(&m));
/// assert!((0..4).all(|i| (0..4).all(|j| (p[i][j] - IDENTITY[i][j]).abs() < 1e-9)));
/// ```
pub fn invert(m: &Mat4) -> Mat4 {
    let mut a = *m;
    let mut inv = math::IDENTITY;
    for c in 0..4 {
        let p = (c..4)
            .max_by(|x, y| a[*x][c].abs().total_cmp(&a[*y][c].abs()))
            .unwrap();
        if a[p][c].abs() < 1e-300 {
            return math::IDENTITY;
        }
        a.swap(c, p);
        inv.swap(c, p);
        let d = a[c][c];
        for j in 0..4 {
            a[c][j] /= d;
            inv[c][j] /= d;
        }
        for r in 0..4 {
            if r != c {
                let f = a[r][c];
                for j in 0..4 {
                    a[r][j] -= f * a[c][j];
                    inv[r][j] -= f * inv[c][j];
                }
            }
        }
    }
    inv
}

#[derive(Default)]
struct W {
    bufs: Vec<Vec<u8>>,
    views: Vec<Value>,
    acc: Vec<Value>,
    /// Times of keys that are in the file: tracks with the same ones share them.
    times: HashMap<Vec<u32>, usize>,
    /// Leave out what hangs on what in a plant (`_PIVOT`, `_SWAY`): no renderer reads it.
    bare: bool,
    /// Leave pictures in their files.
    refer: bool,
}

const F32: u32 = 5126;
const U16: u32 = 5123;
const U32: u32 = 5125;
const U8: u32 = 5121;

impl W {
    fn view(&mut self, bytes: Vec<u8>, target: Option<u32>) -> usize {
        let mut v = json!({"buffer": self.bufs.len(), "byteOffset": 0, "byteLength": bytes.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.bufs.push(bytes);
        self.views.push(v);
        self.views.len() - 1
    }

    fn floats(
        &mut self,
        data: &[f32],
        n: usize,
        ty: &str,
        minmax: bool,
        target: Option<u32>,
    ) -> usize {
        let v = self.view(le_bytes(data, f32::to_le_bytes), target);
        let mut a =
            json!({"bufferView": v, "componentType": F32, "count": data.len() / n, "type": ty});
        if minmax && !data.is_empty() {
            let mut lo = vec![f32::INFINITY; n];
            let mut hi = vec![f32::NEG_INFINITY; n];
            for c in data.chunks(n) {
                for i in 0..n {
                    lo[i] = lo[i].min(c[i]);
                    hi[i] = hi[i].max(c[i]);
                }
            }
            a["min"] = json!(lo.iter().map(|x| *x as f64).collect::<Vec<_>>());
            a["max"] = json!(hi.iter().map(|x| *x as f64).collect::<Vec<_>>());
        }
        self.acc.push(a);
        self.acc.len() - 1
    }

    fn times(&mut self, data: &[f32]) -> usize {
        let key: Vec<u32> = data.iter().map(|x| x.to_bits()).collect();
        if let Some(i) = self.times.get(&key) {
            return *i;
        }
        let i = self.floats(data, 1, "SCALAR", true, None);
        self.times.insert(key, i);
        i
    }

    fn joints(&mut self, data: &[[u16; 4]]) -> usize {
        let small = data.iter().flatten().all(|j| *j < 256);
        let bytes: Vec<u8> = if small {
            data.iter().flatten().map(|j| *j as u8).collect()
        } else {
            data.iter()
                .flatten()
                .flat_map(|j| j.to_le_bytes())
                .collect()
        };
        let v = self.view(bytes, Some(34962));
        self.acc.push(json!({"bufferView": v, "componentType": if small { U8 } else { U16 }, "count": data.len(), "type": "VEC4"}));
        self.acc.len() - 1
    }

    fn indices(&mut self, data: &[u32]) -> usize {
        let max = data.iter().copied().max().unwrap_or(0);
        let (bytes, ct): (Vec<u8>, u32) = if max < 65535 {
            (
                le_bytes(data, |i| (i as u16).to_le_bytes()),
                U16,
            )
        } else {
            (le_bytes(data, u32::to_le_bytes), U32)
        };
        let v = self.view(bytes, Some(34963));
        self.acc.push(
            json!({"bufferView": v, "componentType": ct, "count": data.len(), "type": "SCALAR"}),
        );
        self.acc.len() - 1
    }
}

fn flat3(v: &[[f32; 3]], f: impl Fn([f32; 3]) -> [f32; 3]) -> Vec<f32> {
    v.iter().map(|x| f(*x)).collect::<Vec<_>>().into_flattened()
}

/// The bytes of many numbers: whole numbers at a time, not byte by byte.
fn le_bytes<T: Copy, const N: usize>(data: &[T], f: impl Fn(T) -> [u8; N]) -> Vec<u8> {
    data.iter().map(|x| f(*x)).collect::<Vec<_>>().into_flattened()
}

/// A mesh written before, now as `m`: the same accessors in other materials.
fn recolor(j: &mut Value, m: &Mesh, mat_idx: &HashMap<Id, usize>) {
    j["name"] = json!(m.name);
    let prims = j["primitives"].as_array_mut();
    for (i, p) in prims.into_iter().flatten().enumerate() {
        let mat = m.mats.get(i).or(m.mats.last());
        if let Some(p) = p.as_object_mut() {
            match mat.and_then(|id| mat_idx.get(id)) {
                Some(mi) => p.insert("material".into(), json!(mi)),
                None => p.remove("material"),
            };
        }
    }
}

fn mesh_json(w: &mut W, m: &Mesh, data: &MeshData, mat_idx: &HashMap<Id, usize>) -> Value {
    let mut prims = Vec::new();
    for (i, p) in data.prims.iter().enumerate() {
        let mut p = std::borrow::Cow::Borrowed(p);
        if w.refer && p.mode == 4 && p.normals.len() != p.positions.len() {
            // a file may leave this to its reader, but the renderer lets such faces all look up
            load::flat(p.to_mut());
        }
        let mut attr = Map::new();
        let tgt = Some(34962);
        attr.insert(
            "POSITION".into(),
            json!(w.floats(&flat3(&p.positions, conv::pos_b2g), 3, "VEC3", true, tgt)),
        );
        if !p.normals.is_empty() {
            attr.insert(
                "NORMAL".into(),
                json!(w.floats(&flat3(&p.normals, conv::pos_b2g), 3, "VEC3", false, tgt)),
            );
        }
        if !p.tangents.is_empty() {
            let t: Vec<f32> = p
                .tangents
                .iter()
                .flat_map(|t| {
                    let v = conv::pos_b2g([t[0], t[1], t[2]]);
                    [v[0], v[1], v[2], t[3]]
                })
                .collect();
            attr.insert("TANGENT".into(), json!(w.floats(&t, 4, "VEC4", false, tgt)));
        }
        for (k, uv) in [("TEXCOORD_0", &p.uv0), ("TEXCOORD_1", &p.uv1)] {
            if !uv.is_empty() {
                let f: Vec<f32> = uv.iter().flatten().copied().collect();
                attr.insert(k.into(), json!(w.floats(&f, 2, "VEC2", false, tgt)));
            }
        }
        for (i, uv) in p.uv_extra.iter().enumerate() {
            let f: Vec<f32> = uv.iter().flatten().copied().collect();
            attr.insert(
                format!("TEXCOORD_{}", i + 2),
                json!(w.floats(&f, 2, "VEC2", false, tgt)),
            );
        }
        if !p.colors.is_empty() {
            let f: Vec<f32> = p.colors.iter().flatten().copied().collect();
            attr.insert("COLOR_0".into(), json!(w.floats(&f, 4, "VEC4", false, tgt)));
        }
        if !p.pivot.is_empty() && !w.bare {
            let f = flat3(&p.pivot, conv::pos_b2g);
            attr.insert("_PIVOT".into(), json!(w.floats(&f, 3, "VEC3", false, tgt)));
        }
        if !p.sway.is_empty() && !w.bare {
            let v = w.view(p.sway.as_flattened().to_vec(), tgt);
            w.acc.push(
                json!({"bufferView": v, "componentType": U8, "count": p.sway.len(), "type": "VEC4"}),
            );
            attr.insert("_SWAY".into(), json!(w.acc.len() - 1));
        }
        if !p.joints.is_empty() {
            attr.insert("JOINTS_0".into(), json!(w.joints(&p.joints)));
        }
        if !p.weights.is_empty() {
            let f: Vec<f32> = p.weights.iter().flatten().copied().collect();
            attr.insert(
                "WEIGHTS_0".into(),
                json!(w.floats(&f, 4, "VEC4", false, tgt)),
            );
        }
        let mut pj = json!({"attributes": attr});
        if p.mode != 4 {
            pj["mode"] = json!(p.mode);
        }
        if !p.indices.is_empty() {
            pj["indices"] = json!(w.indices(&p.indices));
        }
        let mat = m
            .mats
            .get(i)
            .or(m.mats.last())
            .and_then(|id| mat_idx.get(id));
        if let Some(mi) = mat {
            pj["material"] = json!(mi);
        }
        if !p.targets.is_empty() {
            let t: Vec<Value> = p
                .targets
                .iter()
                .map(|t| {
                    let mut o = Map::new();
                    if !t.positions.is_empty() {
                        o.insert(
                            "POSITION".into(),
                            json!(w.floats(
                                &flat3(&t.positions, conv::pos_b2g),
                                3,
                                "VEC3",
                                true,
                                None
                            )),
                        );
                    }
                    if !t.normals.is_empty() {
                        o.insert(
                            "NORMAL".into(),
                            json!(w.floats(
                                &flat3(&t.normals, conv::pos_b2g),
                                3,
                                "VEC3",
                                false,
                                None
                            )),
                        );
                    }
                    if !t.tangents.is_empty() {
                        o.insert(
                            "TANGENT".into(),
                            json!(w.floats(
                                &flat3(&t.tangents, conv::pos_b2g),
                                3,
                                "VEC3",
                                false,
                                None
                            )),
                        );
                    }
                    Value::Object(o)
                })
                .collect();
            pj["targets"] = Value::Array(t);
        }
        prims.push(pj);
    }
    let mut ex: Map<String, Value> = m.extras.clone().into_iter().collect();
    if !m.targets.is_empty() {
        ex.insert("targetNames".into(), json!(m.targets));
    }
    if let MeshSrc::Prim(p) = &m.src {
        ex.insert("kiln_prim".into(), serde_json::to_value(p).unwrap());
    }
    let mut j = json!({"name": m.name, "primitives": prims});
    if !ex.is_empty() {
        j["extras"] = Value::Object(ex);
    }
    j
}

struct Images<'a> {
    assets: &'a mut Assets,
    index: HashMap<String, usize>,
    images: Vec<Value>,
    /// glTF textures: (image, sampler); default-sampler textures carry no sampler.
    textures: Vec<(usize, Option<usize>)>,
    samplers: Vec<(Wrap, Filter)>,
}

impl Images<'_> {
    /// Texture index for an image with a wrap/filter (repeat/linear = no sampler).
    fn texture(&mut self, img: usize, wrap: Wrap, filter: Filter) -> usize {
        let smp = if (wrap, filter) == (Wrap::Repeat, Filter::Linear) {
            None
        } else {
            Some(
                match self.samplers.iter().position(|x| *x == (wrap, filter)) {
                    Some(i) => i,
                    None => {
                        self.samplers.push((wrap, filter));
                        self.samplers.len() - 1
                    }
                },
            )
        };
        match self.textures.iter().position(|x| *x == (img, smp)) {
            Some(i) => i,
            None => {
                self.textures.push((img, smp));
                self.textures.len() - 1
            }
        }
    }

    fn textures_json(&self) -> Vec<Value> {
        self.textures
            .iter()
            .map(|(i, s)| match s {
                Some(s) => json!({"source": i, "sampler": s}),
                None => json!({"source": i}),
            })
            .collect()
    }

    fn samplers_json(&self) -> Vec<Value> {
        self.samplers
            .iter()
            .map(|(w, f)| {
                let w = match w {
                    Wrap::Repeat => 10497,
                    Wrap::Clamp => 33071,
                    Wrap::Mirror => 33648,
                };
                let (mag, min) = match f {
                    Filter::Linear => (9729, 9987),
                    Filter::Nearest => (9728, 9984),
                };
                json!({"magFilter": mag, "minFilter": min, "wrapS": w, "wrapT": w})
            })
            .collect()
    }
}

impl Images<'_> {
    fn get(&mut self, w: &mut W, r: &AssetRef) -> Result<usize, Error> {
        let key = format!("{}#{}", r.file, r.frag);
        if let Some(i) = self.index.get(&key) {
            return Ok(*i);
        }
        let (bytes, mime, name) = if let Some(b) = self.assets.made.get(&r.file) {
            let name = r.file.rsplit_once('.').map_or(r.file.as_str(), |n| n.0);
            (b.clone(), glb::mime_of(&r.file).to_string(), name.to_string())
        } else if r.frag.is_empty() {
            let p = self.assets.path(&r.file);
            let io = |e: std::io::Error| Error::Io(p.display().to_string(), e.to_string());
            let stem = Path::new(&r.file)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if let Some(uri) = p.to_str().filter(|_| w.refer) {
                if !std::fs::File::open(&p).and_then(|f| f.metadata()).map_err(io)?.is_file() {
                    return Err(Error::Io(uri.into(), "is not a file".into()));
                }
                self.images.push(json!({"name": stem, "uri": uri}));
                self.index.insert(key, self.images.len() - 1);
                return Ok(self.images.len() - 1);
            }
            (std::fs::read(&p).map_err(io)?, glb::mime_of(&r.file).to_string(), stem)
        } else {
            let a = self.assets.get(&r.file)?;
            let glb::Frag::Img(i) = glb::resolve(&a.doc, &r.frag)? else {
                return Err(Error::Ref(format!("{key} is not an image")));
            };
            let (b, m) = a.image(i)?;
            let name = a
                .doc
                .images()
                .nth(i)
                .and_then(|x| x.name().map(str::to_string))
                .unwrap_or_else(|| format!("image{i}"));
            (b, m, name)
        };
        // a glTF file without extensions has PNG and JPEG: WebP goes in as PNG
        let (bytes, mime) = if !w.refer && (mime == "image/webp" || crate::webp::is_webp(&bytes)) {
            let p = crate::webp::to_png(&bytes).map_err(|e| Error::Ref(format!("{key}: {e}")))?;
            (p.to_vec(), "image/png".to_string())
        } else {
            (bytes, mime)
        };
        let v = w.view(bytes, None);
        self.images
            .push(json!({"name": name, "bufferView": v, "mimeType": mime}));
        self.index.insert(key, self.images.len() - 1);
        Ok(self.images.len() - 1)
    }
}

fn tex_info(
    w: &mut W,
    im: &mut Images,
    t: &Tex,
    used: &mut BTreeSet<&'static str>,
) -> Result<Value, Error> {
    let img = im.get(w, &t.src)?;
    let i = im.texture(img, t.wrap, t.filter);
    let mut j = json!({ "index": i });
    if t.uv != 0 {
        j["texCoord"] = json!(t.uv);
    }
    if let Some(x) = &t.xf {
        used.insert("KHR_texture_transform");
        j["extensions"] = json!({"KHR_texture_transform": {"offset": [x.offset[0] as f64, x.offset[1] as f64],
            "rotation": x.rotation as f64, "scale": [x.scale[0] as f64, x.scale[1] as f64]}});
    }
    Ok(j)
}

fn f(x: f32) -> Value {
    json!(x as f64)
}

fn material_json(
    w: &mut W,
    im: &mut Images,
    m: &Material,
    used: &mut BTreeSet<&'static str>,
    dropped: &mut BTreeSet<String>,
) -> Result<Value, Error> {
    let mut tex: HashMap<TexSlot, Value> = HashMap::new();
    for t in &m.tex {
        if t.slot == TexSlot::Height {
            // glTF has no place for it; what draws has made real relief of it before this
            dropped.insert("material.height_tex (relief only when Kiln draws)".into());
            continue;
        }
        tex.insert(t.slot, tex_info(w, im, t, used)?);
    }
    let (base, mut emit) = if m.toon.is_some() {
        (
            [0.0, 0.0, 0.0, m.base[3]],
            [m.base[0], m.base[1], m.base[2]],
        )
    } else {
        (m.base, m.emit)
    };
    let mut strength = m.emit_strength;
    let peak = emit.iter().cloned().fold(0.0f32, f32::max);
    if peak > 1.0 {
        emit = emit.map(|x| x / peak);
        strength *= peak;
        dropped.insert("material.emit > 1 (rescaled into emissive_strength)".into());
    }
    let mut pbr = json!({"baseColorFactor": base.map(|x| x as f64), "metallicFactor": f(m.metal), "roughnessFactor": f(m.rough)});
    if let Some(t) = tex.remove(&TexSlot::Base) {
        pbr["baseColorTexture"] = t;
    }
    if let Some(t) = tex.remove(&TexSlot::Mr) {
        pbr["metallicRoughnessTexture"] = t;
    }
    let mut j = json!({"name": m.name, "pbrMetallicRoughness": pbr});
    if let Some(mut t) = tex.remove(&TexSlot::Normal) {
        t["scale"] = f(m.normal_scale);
        j["normalTexture"] = t;
    } else if m.normal_scale != 1.0 {
        dropped.insert("material.normal_scale (no normal texture)".into());
    }
    if let Some(mut t) = tex.remove(&TexSlot::Ao) {
        t["strength"] = f(m.ao);
        j["occlusionTexture"] = t;
    } else if m.ao != 1.0 {
        dropped.insert("material.ao (no occlusion texture)".into());
    }
    if let Some(t) = tex.remove(&TexSlot::Emit) {
        j["emissiveTexture"] = t;
    }
    if emit != [0.0; 3] {
        j["emissiveFactor"] = json!(emit.map(|x| x as f64));
    }
    match m.alpha {
        AlphaMode::Opaque => {}
        AlphaMode::Mask => {
            j["alphaMode"] = json!("MASK");
            j["alphaCutoff"] = f(m.cutoff);
        }
        AlphaMode::Blend => j["alphaMode"] = json!("BLEND"),
    }
    if m.alpha != AlphaMode::Mask && m.cutoff != 0.5 {
        dropped.insert("material.cutoff (alpha mode is not mask)".into());
    }
    if !m.cull {
        j["doubleSided"] = json!(true);
    }
    let mut ext = Map::new();
    if strength != 1.0 {
        ext.insert(
            "KHR_materials_emissive_strength".into(),
            json!({"emissiveStrength": f(strength)}),
        );
    }
    if m.ior != 1.5 {
        ext.insert("KHR_materials_ior".into(), json!({"ior": f(m.ior)}));
    }
    let tt = tex.remove(&TexSlot::Transmission);
    if m.transmission != 0.0 || tt.is_some() {
        let mut e = json!({"transmissionFactor": f(m.transmission)});
        if let Some(t) = tt {
            e["transmissionTexture"] = t;
        }
        ext.insert("KHR_materials_transmission".into(), e);
    }
    let (st, sct) = (
        tex.remove(&TexSlot::Specular),
        tex.remove(&TexSlot::SpecularColor),
    );
    if m.specular != 1.0 || m.specular_color != [1.0; 3] || st.is_some() || sct.is_some() {
        let mut e = json!({"specularFactor": f(m.specular), "specularColorFactor": m.specular_color.map(|x| x as f64)});
        if let Some(t) = st {
            e["specularTexture"] = t;
        }
        if let Some(t) = sct {
            e["specularColorTexture"] = t;
        }
        ext.insert("KHR_materials_specular".into(), e);
    }
    let cc = [
        TexSlot::Clearcoat,
        TexSlot::ClearcoatRough,
        TexSlot::ClearcoatNormal,
    ]
    .map(|s| tex.remove(&s));
    if m.clearcoat != 0.0
        || m.clearcoat_rough != Material::new(Id(0), "").clearcoat_rough
        || cc.iter().any(Option::is_some)
    {
        let mut e = json!({"clearcoatFactor": f(m.clearcoat), "clearcoatRoughnessFactor": f(m.clearcoat_rough)});
        for (k, t) in [
            "clearcoatTexture",
            "clearcoatRoughnessTexture",
            "clearcoatNormalTexture",
        ]
        .iter()
        .zip(cc)
        {
            if let Some(mut t) = t {
                if *k == "clearcoatNormalTexture" && m.clearcoat_normal_scale != 1.0 {
                    t["scale"] = f(m.clearcoat_normal_scale);
                }
                e[*k] = t;
            }
        }
        ext.insert("KHR_materials_clearcoat".into(), e);
    }
    let at = tex.remove(&TexSlot::Aniso);
    if m.aniso != 0.0 || m.aniso_rot != 0.0 || at.is_some() {
        let mut e = json!({"anisotropyStrength": f(m.aniso), "anisotropyRotation": f(m.aniso_rot)});
        if let Some(t) = at {
            e["anisotropyTexture"] = t;
        }
        ext.insert("KHR_materials_anisotropy".into(), e);
    }
    let (wt, ct) = (
        tex.remove(&TexSlot::Translucency),
        tex.remove(&TexSlot::TranslucencyColor),
    );
    if m.translucency != 0.0 || wt.is_some() {
        // no colour of its own: the light that comes through has the base colour
        let (c, ct) = match m.translucency_color {
            Some(c) => (c, ct),
            None if ct.is_some() => ([1.0; 3], ct),
            None => (
                [m.base[0], m.base[1], m.base[2]],
                j["pbrMetallicRoughness"].get("baseColorTexture").cloned(),
            ),
        };
        let mut e = json!({"diffuseTransmissionFactor": f(m.translucency),
            "diffuseTransmissionColorFactor": c.map(|x| x as f64)});
        if let Some(t) = wt {
            e["diffuseTransmissionTexture"] = t;
        }
        if let Some(t) = ct {
            e["diffuseTransmissionColorTexture"] = t;
        }
        ext.insert("KHR_materials_diffuse_transmission".into(), e);
    }
    if let Some(l) = &m.layers {
        if l.sheen > 0.0 {
            ext.insert(
                "KHR_materials_sheen".into(),
                json!({"sheenColorFactor": l.sheen_color.map(|c| f64::from(c * l.sheen)), "sheenRoughnessFactor": f(l.sheen_rough)}),
            );
        }
        if l.film > 0.0 {
            ext.insert(
                "KHR_materials_iridescence".into(),
                json!({"iridescenceFactor": f(l.film_weight), "iridescenceIor": f(l.film_ior),
                    "iridescenceThicknessMinimum": f(l.film), "iridescenceThicknessMaximum": f(l.film)}),
            );
        }
        if m.transmission > 0.0 && (l.dispersion > 0.0 || l.glass_depth > 0.0) {
            let mut v = json!({"thicknessFactor": f(l.glass_depth.max(0.01))}); // 0 would say: a sheet without an inside
            if l.glass_depth > 0.0 {
                v["attenuationDistance"] = f(l.glass_depth);
                v["attenuationColor"] = json!([m.base[0], m.base[1], m.base[2]].map(f64::from));
                if m.transmission >= 1.0 {
                    // or the faces would tint the light once more
                    j["pbrMetallicRoughness"]["baseColorFactor"] = json!([1.0, 1.0, 1.0, f64::from(m.base[3])]);
                }
            }
            ext.insert("KHR_materials_volume".into(), v);
        }
        if m.transmission > 0.0 && l.dispersion > 0.0 {
            ext.insert("KHR_materials_dispersion".into(), json!({"dispersion": f(l.dispersion)}));
        }
    }
    if m.unlit {
        ext.insert("KHR_materials_unlit".into(), json!({}));
    }
    for k in ext.keys() {
        used.insert(match k.as_str() {
            "KHR_materials_emissive_strength" => "KHR_materials_emissive_strength",
            "KHR_materials_ior" => "KHR_materials_ior",
            "KHR_materials_transmission" => "KHR_materials_transmission",
            "KHR_materials_specular" => "KHR_materials_specular",
            "KHR_materials_clearcoat" => "KHR_materials_clearcoat",
            "KHR_materials_anisotropy" => "KHR_materials_anisotropy",
            "KHR_materials_diffuse_transmission" => "KHR_materials_diffuse_transmission",
            "KHR_materials_sheen" => "KHR_materials_sheen",
            "KHR_materials_iridescence" => "KHR_materials_iridescence",
            "KHR_materials_volume" => "KHR_materials_volume",
            "KHR_materials_dispersion" => "KHR_materials_dispersion",
            _ => "KHR_materials_unlit",
        });
    }
    if !ext.is_empty() {
        j["extensions"] = Value::Object(ext);
    }
    if !m.extras.is_empty() {
        j["extras"] = json!(m.extras);
    }
    Ok(j)
}

fn is_cl(o: &Object) -> bool {
    matches!(o.kind, ObjKind::Camera(_) | ObjKind::Light(_))
}

/// Keys of an Euler track for glTF: cubic becomes linear, and linear segments are split so no
/// step rotates more than 30° about any axis (quaternion slerp would otherwise take the short way:
/// a 0..360° spin would vanish).
fn euler_keys(t: &Track, interp: &mut Interp, fps: f32) -> (Vec<f32>, Vec<[f64; 3]>) {
    let per = if *interp == Interp::Cubic { 3 } else { 1 };
    let w = t.width();
    let (mut times, mut out) = (Vec::new(), Vec::new());
    if per == 3 {
        // Cubic Euler keys cannot stay cubic in glTF (rotation is a quaternion there), so they are sampled once
        // per frame on the same cubic spline the position tracks export (glTF CUBICSPLINE: Hermite, tangents per
        // second) and written as linear keys. Zero tangents = Blender's flat end handles: a two-key track eases
        // like Blender's Bezier (was: linear between the keys, yaw 11.65 vs Blender 15.83 deg at f40 of 0..149).
        *interp = Interp::Linear;
        let at = |k: usize, j: usize| [0, 1, 2].map(|i| t.values[(k * 3 + j) * w + i] as f64);
        for k in 0..t.times.len() {
            if k > 0 {
                let (t0, t1) = (t.times[k - 1] as f64, t.times[k] as f64);
                let dt = (t1 - t0) / fps.max(1e-6) as f64;
                let (v0, b0, a1, v1) = (at(k - 1, 1), at(k - 1, 2), at(k, 0), at(k, 1));
                let n = ((t1 - t0) - 1e-6).ceil().max(1.0) as usize;
                for j in 1..n {
                    let s = j as f64 / n as f64;
                    let (s2, s3) = (s * s, s * s * s);
                    let h = [
                        2.0 * s3 - 3.0 * s2 + 1.0,
                        s3 - 2.0 * s2 + s,
                        -2.0 * s3 + 3.0 * s2,
                        s3 - s2,
                    ];
                    times.push((t0 + (t1 - t0) * s) as f32);
                    out.push([0, 1, 2].map(|i| {
                        h[0] * v0[i] + h[1] * dt * b0[i] + h[2] * v1[i] + h[3] * dt * a1[i]
                    }));
                }
            }
            times.push(t.times[k]);
            out.push(at(k, 1));
        }
        return (times, out);
    }
    let key = |k: usize| {
        let o = (k * per + per / 2) * w;
        [0, 1, 2].map(|i| t.values[o + i] as f64)
    };
    for k in 0..t.times.len() {
        let e = key(k);
        if k > 0 && *interp == Interp::Linear {
            let p = key(k - 1);
            let step = (0..3).map(|i| (e[i] - p[i]).abs()).fold(0.0, f64::max);
            let n = (step / 30f64.to_radians() - 1e-6).ceil().max(1.0) as usize;
            for j in 1..n {
                let u = j as f64 / n as f64;
                times.push(t.times[k - 1] + (t.times[k] - t.times[k - 1]) * u as f32);
                out.push([0, 1, 2].map(|i| p[i] + (e[i] - p[i]) * u));
            }
        }
        times.push(t.times[k]);
        out.push(e);
    }
    (times, out)
}

/// Export a scene to GLB bytes + `extras.json`. Relative asset paths resolve against `assets.base`.
///
/// ```
/// use kiln_ir::*;
/// let mut s = Scene::new("demo");
/// let mid = s.alloc_id();
/// s.meshes.push(Mesh { id: mid, name: "box".into(), src: MeshSrc::Prim(Prim::Cube { size: 1.0 }), mats: vec![], targets: vec![], extras: Extras::new() });
/// let mut o = Object::new(Id(0), "Box");
/// o.kind = ObjKind::Mesh(MeshInst { mesh: mid, skin: None, morph: vec![], outline: None });
/// s.add_object(o);
/// let out = kiln_io::export::export(&s, &mut kiln_io::glb::Assets::new(".")).unwrap();
/// let doc = kiln_io::glb::parse_json(kiln_io::glb::split(&out.glb).unwrap().0).unwrap();
/// assert_eq!(doc.meshes().count(), 1);
/// ```
pub fn export(s: &Scene, assets: &mut Assets) -> Result<Exported, Error> {
    let (mut e, p) = written(s, assets, false)?;
    e.glb = p.glb()?;
    Ok(e)
}

/// The same for a program that reads it right away, as [`Parts`]: nothing is packed, and the pictures stay in their files.
///
/// ```
/// use kiln_io::{export, glb::Assets};
/// let (e, p) = export::parts(&kiln_ir::Scene::new("x"), &mut Assets::new(".")).unwrap();
/// assert!(e.glb.is_empty() && p.root["scenes"][0]["name"] == "x" && p.bufs.is_empty());
/// ```
pub fn parts(s: &Scene, assets: &mut Assets) -> Result<(Exported, Parts), Error> {
    written(s, assets, true)
}

pub(crate) fn written(s: &Scene, assets: &mut Assets, refer: bool) -> Result<(Exported, Parts), Error> {
    // physics: simulated here (or read from the bake cache), so no native route renders it unbaked
    let own: Vec<Id> = s.clips.iter().map(|c| c.id).collect();
    let t = crate::times::step("physics");
    let (mut baked, clouds) = crate::phys::lowered_all(s, assets)?;
    drop(t);
    if let Some(want) = assets.levels.filter(|w| w.0 > 0.0) {
        assets.leveled = crate::geo::leveled(&mut baked, &clouds, assets, want);
    }
    // meshes in the scene itself step aside by name: a copy in other materials is then a line, not another mesh
    let mut held: HashMap<String, MeshData> = HashMap::new();
    if baked.objects.iter().any(|o| !o.mats.is_empty()) {
        for m in &mut baked.to_mut().meshes {
            if let MeshSrc::Inline(d) = &mut m.src {
                let file = format!("\0{}", m.id.0);
                held.insert(format!("{file}#"), std::mem::take(&mut **d));
                m.src = MeshSrc::Ref(AssetRef {
                    file,
                    frag: String::new(),
                });
            }
        }
    }
    let s: &Scene = &baked;
    let keyed = s.clips.iter().filter(|c| !own.contains(&c.id)).flat_map(|c| &c.tracks);
    let camera_tracks = keyed.filter(|t| matches!(t.prop, Prop::Lens | Prop::Focus)).cloned().collect();
    // glTF binds materials per mesh: per-object overrides become mesh copies
    let lowered = s.lower_mat_overrides();
    let s: &Scene = &lowered;
    let mut w = W {
        bare: assets.levels.is_some(),
        refer,
        ..Default::default()
    };
    let mut used: BTreeSet<&'static str> = BTreeSet::new();
    let mut dropped: BTreeSet<String> = BTreeSet::new();
    let base = assets.base.clone();

    // resolve clips (glTF animation data + inline tracks)
    let mut resolved = s.clone();
    for c in resolved.clips.iter_mut() {
        let (tracks, skipped) = load::clip_tracks(s, c, assets)?;
        if skipped > 0 {
            dropped.insert(format!(
                "clip {}: {skipped} channels with missing targets",
                c.name
            ));
        }
        c.tracks = tracks;
    }

    // materials + images
    let mat_idx: HashMap<Id, usize> = s
        .materials
        .iter()
        .enumerate()
        .map(|(i, m)| (m.id, i))
        .collect();
    let mut im = Images {
        assets,
        index: HashMap::new(),
        images: Vec::new(),
        textures: Vec::new(),
        samplers: Vec::new(),
    };
    let t = crate::times::step("materials");
    let mut materials = Vec::new();
    for m in &s.materials {
        materials.push(material_json(&mut w, &mut im, m, &mut used, &mut dropped)?);
        if m.graph.is_some() {
            dropped.insert(format!("material graph of '{}' (glTF has no node graphs: only its plain values are written)", m.name));
        }
        if m.toon.is_some() && m.emit != [0.0; 3] {
            dropped.insert(
                "material.emit on toon materials (glTF emissive carries the toon colour)".into(),
            );
        }
    }
    let images = std::mem::take(&mut im.images);
    let (textures, samplers) = (im.textures_json(), im.samplers_json());
    let assets = im.assets;

    // meshes
    drop(t);
    let t = crate::times::step("meshes");
    let mut mesh_idx: HashMap<Id, usize> = HashMap::new();
    let mut meshes: Vec<Value> = Vec::new();
    // what is written already, by source: copies share its accessors
    let mut wrote: HashMap<String, usize> = HashMap::new();
    for o in &s.objects {
        let ObjKind::Mesh(mi) = &o.kind else { continue };
        if mesh_idx.contains_key(&mi.mesh) {
            continue;
        }
        let m = s
            .mesh(mi.mesh)
            .ok_or_else(|| Error::Ref(format!("object {} has no mesh", o.name)))?;
        let data = match &m.src {
            MeshSrc::Ref(r) => {
                let key = format!("{}#{}", r.file, r.frag);
                match wrote.get(&key).filter(|_| m.targets.is_empty()) {
                    Some(i) => {
                        let mut j: Value = meshes[*i].clone();
                        recolor(&mut j, m, &mat_idx);
                        meshes.push(j);
                        mesh_idx.insert(m.id, meshes.len() - 1);
                        continue;
                    }
                    None => {
                        if m.targets.is_empty() {
                            wrote.insert(key.clone(), meshes.len());
                        }
                        match held.get(&key) {
                            Some(d) => std::borrow::Cow::Borrowed(d),
                            None => std::borrow::Cow::Owned(match assets.meshes.remove(&key) {
                                Some(d) => d,
                                None => load::mesh_data(assets, r)?,
                            }),
                        }
                    }
                }
            }
            MeshSrc::Prim(p) => std::borrow::Cow::Owned(crate::prim::build(p)),
            MeshSrc::Inline(d) => std::borrow::Cow::Borrowed(&**d),
        };
        meshes.push(mesh_json(&mut w, m, &data, &mat_idx));
        mesh_idx.insert(m.id, meshes.len() - 1);
    }
    assets.meshes.clear();
    for m in &s.meshes {
        if !mesh_idx.contains_key(&m.id) {
            dropped.insert(format!("mesh {} (unused)", m.name));
        }
    }

    // nodes, cameras, lights
    drop(t);
    let node_idx: HashMap<Id, usize> = s
        .objects
        .iter()
        .enumerate()
        .map(|(i, o)| (o.id, i))
        .collect();
    let skin_idx: HashMap<Id, usize> = s.skins.iter().enumerate().map(|(i, k)| (k.id, i)).collect();
    let mut children: HashMap<Id, Vec<usize>> = HashMap::new();
    let mut roots = Vec::new();
    for (i, o) in s.objects.iter().enumerate() {
        match o.parent {
            Some(p) => children.entry(p).or_default().push(i),
            None => roots.push(i),
        }
    }
    let aspect = s.render.res[0] as f32 / s.render.res[1].max(1) as f32;
    let (mut nodes, mut cameras, mut lights) = (Vec::new(), Vec::new(), Vec::new());
    for o in &s.objects {
        let pcl = o.parent.and_then(|p| s.object(p)).is_some_and(is_cl);
        let (t, r, sc) = conv::ir_to_trs(&o.xf, is_cl(o), pcl);
        let mut n = json!({ "name": o.name });
        if t != [0.0; 3] {
            n["translation"] = json!(t.map(|x| x as f64));
        }
        if r != [0.0, 0.0, 0.0, 1.0] {
            n["rotation"] = json!(r.map(|x| x as f64));
        }
        if sc != [1.0; 3] {
            n["scale"] = json!(sc.map(|x| x as f64));
        }
        if let Some(c) = children.get(&o.id) {
            n["children"] = json!(c);
        }
        match &o.kind {
            ObjKind::Mesh(mi) => {
                n["mesh"] = json!(mesh_idx[&mi.mesh]);
                if let Some(k) = mi.skin {
                    n["skin"] = json!(skin_idx[&k]);
                }
                if !mi.morph.is_empty() {
                    n["weights"] = json!(mi.morph.iter().map(|x| *x as f64).collect::<Vec<_>>());
                }
            }
            ObjKind::Camera(c) => {
                let cj = match c.proj {
                    // glTF has neither panoramas nor rays as code: a plain lens there, the rest in the extras
                    Proj::Persp | Proj::Pano | Proj::Custom => {
                        json!({"type": "perspective", "name": o.name, "perspective": {
                        "yfov": f(conv::camera_yfov(c, aspect)), "aspectRatio": f(aspect),
                        "znear": f(c.clip[0]), "zfar": f(c.clip[1])}})
                    }
                    Proj::Ortho => {
                        let [x, y] = conv::ortho_mag(c, aspect);
                        json!({"type": "orthographic", "name": o.name, "orthographic": {
                            "xmag": f(x), "ymag": f(y), "znear": f(c.clip[0]), "zfar": f(c.clip[1])}})
                    }
                };
                cameras.push(cj);
                n["camera"] = json!(cameras.len() - 1);
            }
            ObjKind::Light(l) if l.kind != LightKind::Area => {
                let mut lj = json!({"name": o.name, "color": l.rgb().map(|x| x as f64)});
                match l.kind {
                    LightKind::Sun => {
                        lj["type"] = json!("directional");
                        lj["intensity"] = f(l.power);
                    }
                    LightKind::Point => {
                        lj["type"] = json!("point");
                        lj["intensity"] = f(conv::w_to_cd(l.power));
                    }
                    _ => {
                        let outer = l.cone / 2.0;
                        lj["type"] = json!("spot");
                        lj["intensity"] = f(conv::w_to_cd(l.power));
                        lj["spot"] = json!({"innerConeAngle": f(outer - outer * l.blend), "outerConeAngle": f(outer)});
                    }
                }
                if let Some(r) = l.range {
                    lj["range"] = f(r);
                }
                lights.push(lj);
                n["extensions"] = json!({"KHR_lights_punctual": {"light": lights.len() - 1}});
                used.insert("KHR_lights_punctual");
            }
            _ => {}
        }
        if !o.extras.is_empty() && !is_cl(o) {
            n["extras"] = json!(o.extras);
        }
        nodes.push(n);
    }

    // skins
    let mut skins = Vec::new();
    for k in &s.skins {
        let mut j = json!({"name": k.name, "joints": k.joints.iter().map(|j| node_idx[j]).collect::<Vec<_>>()});
        if let Some(r) = k.root {
            j["skeleton"] = json!(node_idx[&r]);
        }
        if k.ibm != Ibm::Identity {
            let m: Vec<f32> = load::skin_ibm(s, k, assets)?
                .iter()
                .flat_map(conv::mat_b2g)
                .collect();
            j["inverseBindMatrices"] = json!(w.floats(&m, 16, "MAT4", false, None));
        }
        skins.push(j);
    }

    // animations
    let fps = s.timeline.fps;
    let mut anims = Vec::new();
    for c in &resolved.clips {
        let (mut channels, mut samplers) = (Vec::new(), Vec::new());
        for t in c.tracks.iter().filter(|t| gltf_prop(t.prop)) {
            let Some(o) = s.object(t.target) else {
                continue;
            };
            let (cl, pcl) = (
                is_cl(o),
                o.parent.and_then(|p| s.object(p)).is_some_and(is_cl),
            );
            let mut interp = t.interp;
            let (path, times, values): (&str, Vec<f32>, Vec<f32>) = match t.prop {
                Prop::Pos => {
                    let v = t.values.chunks(3);
                    (
                        "translation",
                        t.times.clone(),
                        v.flat_map(|v| conv::pos_node_b2g([v[0], v[1], v[2]], pcl))
                            .collect(),
                    )
                }
                Prop::Scale => {
                    let v = t.values.chunks(3);
                    (
                        "scale",
                        t.times.clone(),
                        v.flat_map(|v| conv::scale_swap([v[0], v[1], v[2]]))
                            .collect(),
                    )
                }
                Prop::Morph => ("weights", t.times.clone(), t.values.clone()),
                Prop::Quat => (
                    "rotation",
                    t.times.clone(),
                    t.values
                        .chunks(4)
                        .flat_map(|q| {
                            let q = [q[0], q[1], q[2], q[3]].map(|x| x as f64);
                            conv::quat_node_b2g(q, cl, pcl).map(|x| x as f32)
                        })
                        .collect(),
                ),
                _ => {
                    let (times, eulers) = euler_keys(t, &mut interp, fps);
                    let mut prev: Option<[f64; 4]> = None;
                    let mut out = Vec::new();
                    for e in eulers {
                        let mut q = conv::quat_node_b2g(math::euler_to_quat(e), cl, pcl);
                        if let Some(p) = prev {
                            if (0..4).map(|i| p[i] * q[i]).sum::<f64>() < 0.0 {
                                q = q.map(|x| -x);
                            }
                        }
                        prev = Some(q);
                        out.extend(q.map(|x| x as f32));
                    }
                    ("rotation", times, out)
                }
            };
            let times: Vec<f32> = times.iter().map(|x| x / fps).collect();
            let input = w.times(&times);
            let (n, ty) = match path {
                "weights" => (1, "SCALAR"),
                "rotation" => (4, "VEC4"),
                _ => (3, "VEC3"),
            };
            let output = w.floats(&values, n, ty, false, None);
            let interp = match interp {
                Interp::Step => "STEP",
                Interp::Linear => "LINEAR",
                Interp::Cubic => "CUBICSPLINE",
            };
            samplers.push(json!({"input": input, "output": output, "interpolation": interp}));
            channels.push(json!({"sampler": samplers.len() - 1, "target": {"node": node_idx[&t.target], "path": path}}));
        }
        if channels.is_empty() {
            continue;
        }
        let mut a = json!({"name": c.name, "channels": channels, "samplers": samplers});
        if !c.extras.is_empty() {
            a["extras"] = json!(c.extras);
        }
        anims.push(a);
    }

    let mut root = json!({
        "asset": {"version": "2.0", "generator": concat!("kiln ", env!("CARGO_PKG_VERSION"))},
        "scene": 0, "scenes": [{"name": s.name, "nodes": roots}], "nodes": nodes
    });
    let put = |root: &mut Value, k: &str, v: Vec<Value>| {
        if !v.is_empty() {
            root[k] = Value::Array(v);
        }
    };
    put(&mut root, "meshes", meshes);
    put(&mut root, "materials", materials);
    put(&mut root, "textures", textures);
    put(&mut root, "samplers", samplers);
    put(&mut root, "images", images);
    put(&mut root, "cameras", cameras);
    put(&mut root, "skins", skins);
    put(&mut root, "animations", anims);
    put(&mut root, "accessors", std::mem::take(&mut w.acc));
    put(&mut root, "bufferViews", std::mem::take(&mut w.views));
    put(&mut root, "buffers", w.bufs.iter().map(|b| json!({"byteLength": b.len()})).collect());
    if !lights.is_empty() {
        root["extensions"] = json!({"KHR_lights_punctual": {"lights": lights}});
    }
    if !used.is_empty() {
        root["extensionsUsed"] = json!(used);
    }
    let ex = extras::build(&resolved, &base);
    let keys = |f: &dyn Fn(&Track) -> bool| -> Vec<Track> {
        resolved.clips.iter().flat_map(|c| &c.tracks).filter(|t| f(t) && !t.times.is_empty()).cloned().collect()
    };
    let lights = resolved.objects.iter().filter_map(|o| match &o.kind {
        ObjKind::Light(l) => {
            let k = keys(&|t| t.target == o.id && t.prop.is_light());
            (!k.is_empty()).then(|| (l.clone(), o.name.clone(), k))
        }
        _ => None,
    });
    let lights = lights.collect();
    let e = Exported {
        glb: vec![],
        extras: ex,
        dropped: dropped.into_iter().collect(),
        clouds,
        camera_tracks,
        lights,
        shown: keys(&|t| t.prop == Prop::Vis),
        nodes: s.objects.iter().map(|o| o.id).collect(),
        graphs: s.materials.iter().filter(|m| m.graph.is_some()).cloned().collect(),
    };
    Ok((e, Parts { root, bufs: w.bufs }))
}

/// Export to `out` (GLB) and write `extras.json` next to it (`<stem>.extras.json`, or `extras.json`
/// when the GLB is named `scene.glb`). Returns the export result.
///
/// ```no_run
/// let s = kiln_ir::Scene::new("x");
/// kiln_io::export::export_glb(&s, &mut kiln_io::glb::Assets::new("."), std::path::Path::new("out.glb")).unwrap();
/// ```
pub fn export_glb(s: &Scene, assets: &mut Assets, out: &Path) -> Result<Exported, Error> {
    // a file on disk cannot carry particles: leave their placeholders out
    let dry = crate::liquid::without(s);
    let (mut plain, clouds) = crate::phys::lowered_all(&dry, assets)?;
    for c in &clouds {
        for o in plain.to_mut().objects.iter_mut() {
            if o.id == c.host || c.protos.contains(&o.id) {
                o.visible = false;
            }
        }
    }
    let gas = std::mem::take(&mut assets.gas);
    if !gas.is_empty() {
        crate::gas::hide(&gas, plain.to_mut());
    }
    let seas = std::mem::take(&mut assets.seas);
    if !seas.is_empty() {
        crate::water::hide(&seas, plain.to_mut());
    }
    let mut r = export(&plain, assets)?;
    r.dropped.extend(s.objects.iter().filter(|o| o.phys.as_ref().is_some_and(|p| p.liquid.is_some())).map(|o| format!("liquid '{}': glTF has no liquid", o.name)));
    r.dropped.extend(gas.iter().map(|g| format!("smoke '{}': glTF has no smoke", g.name)));
    r.dropped.extend(
        clouds
            .iter()
            .map(|c| format!("particles '{}': glTF has no particles", c.name)),
    );
    // the file has a picture of the sky and its sun as a plain lamp; `import_gltf` reads back what they were made from
    if let Some(sky) = &s.world.sky {
        r.extras["world"]["sky"] = json!(sky);
        for o in &s.objects {
            match &o.kind {
                ObjKind::Light(l) if l.sky => r.extras["kiln"]["ir"]["obj"][&o.name]["sky"] = json!({"power": l.power, "color": l.color}),
                _ => {}
            }
        }
    }
    r.dropped.extend(seas.iter().map(|w| format!("water '{}': glTF has no moving sea", w.name)));
    let io = |p: &Path| {
        let p = p.display().to_string();
        move |e: std::io::Error| Error::Io(p.clone(), e.to_string())
    };
    std::fs::write(out, &r.glb).map_err(io(out))?;
    let ep = extras_path(out);
    let text = serde_json::to_string_pretty(&r.extras).map_err(|e| Error::Json(e.to_string()))?;
    std::fs::write(&ep, text).map_err(io(&ep))?;
    Ok(r)
}

/// Where `extras.json` goes for a GLB path: `dir/extras.json` for `scene.glb`, else `dir/<stem>.extras.json`.
///
/// ```
/// use std::path::Path;
/// assert_eq!(kiln_io::export::extras_path(Path::new("a/scene.glb")), Path::new("a/extras.json"));
/// assert_eq!(kiln_io::export::extras_path(Path::new("a/x.glb")), Path::new("a/x.extras.json"));
/// ```
pub fn extras_path(glb: &Path) -> std::path::PathBuf {
    let stem = glb
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = if stem == "scene" {
        "extras.json".to_string()
    } else {
        format!("{stem}.extras.json")
    };
    glb.with_file_name(name)
}

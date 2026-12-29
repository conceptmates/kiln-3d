//! glTF/GLB -> IR. Reads only the JSON chunk: mesh, skin and animation data stay in the file as
//! asset references (`scene.glb#Node`, `#skin:Name`, `#anim:Name`), loaded on demand by [`crate::load`].
use crate::conv;
use crate::glb::{self, frag_for};
use crate::{extras, three::LISTS, Error};
use gltf::Document;
use kiln_ir::*;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Import options.
#[derive(Clone, Debug, Default)]
pub struct ImportOpts {
    /// Path written into asset references (normally the asset path relative to the `.kiln` file).
    /// Empty: the asset path as given.
    pub asset_ref: String,
    /// Phase 0 `extras.json` contents (data glTF cannot carry).
    pub extras: Option<Value>,
    /// Directory of the `.kiln` file: file paths in extras (HDRI) are made relative to it.
    pub base: Option<PathBuf>,
    /// Scene name when extras has none (default: file stem).
    pub name: Option<String>,
}

/// Import result.
#[derive(Clone, Debug)]
pub struct Imported {
    pub scene: Scene,
    /// What could not be represented, as `area.key` paths (sorted, unique), most with a
    /// `(reason)`; [`Imported::reasons`] splits them.
    pub dropped: Vec<String>,
    /// Kiln wrote the file, or its extras came with it: every number in it is meant.
    pub own: bool,
}

/// One dropped item: what (`area.key` path) and why it was not kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dropped {
    pub what: String,
    pub why: String,
}

/// Split a `dropped` entry into what and why: `path (reason)`, or a reason by kind for entries
/// that carry none (unsupported extension, Phase 0 bookkeeping, ...).
///
/// ```
/// let d = kiln_io::import::reason("gltf.node (instanced twice)");
/// assert_eq!((d.what.as_str(), d.why.as_str()), ("gltf.node", "instanced twice"));
/// assert_eq!(kiln_io::import::reason("gltf.ext.KHR_draco_mesh_compression").why, "glTF extension not supported");
/// assert_eq!(kiln_io::import::reason("extras.notes").why, "Phase 0 bookkeeping");
/// ```
pub fn reason(entry: &str) -> Dropped {
    if let Some(i) = entry.find(" (") {
        if entry.ends_with(')') {
            return Dropped {
                what: entry[..i].to_string(),
                why: entry[i + 2..entry.len() - 1].to_string(),
            };
        }
    }
    let why = if entry.starts_with("gltf.ext.") {
        "glTF extension not supported"
    } else if entry == "gltf.asset.copyright" {
        "asset metadata, not scene data"
    } else if entry == "gltf.mesh.primitive.extras" {
        "primitive extras have no place in the IR"
    } else if entry.starts_with("extras.") {
        "Phase 0 bookkeeping"
    } else if entry.starts_with("material.") || entry.starts_with("track") {
        "no glTF field for it"
    } else {
        "not representable in the IR"
    };
    Dropped {
        what: entry.to_string(),
        why: why.into(),
    }
}

impl Imported {
    /// Every dropped item with its reason.
    ///
    /// ```
    /// let i = kiln_io::import::Imported { scene: kiln_ir::Scene::new("s"), dropped: vec!["gltf.scenes (only the default scene)".into()], own: false };
    /// assert_eq!(i.reasons()[0].why, "only the default scene");
    /// ```
    pub fn reasons(&self) -> Vec<Dropped> {
        self.dropped.iter().map(|d| reason(d)).collect()
    }
}

/// Unique-name allocator.
#[derive(Default)]
pub(crate) struct Names(HashSet<String>);

impl Names {
    pub(crate) fn take(&mut self, base: &str) -> String {
        let base = if base.is_empty() { "unnamed" } else { base };
        if self.0.insert(base.to_string()) {
            return base.to_string();
        }
        self.numbered(base, 1)
    }

    /// `base` with the first free number from `i` on.
    fn numbered(&mut self, base: &str, i: usize) -> String {
        (i..)
            .map(|i| format!("{base}.{i:03}"))
            .find(|n| self.0.insert(n.clone()))
            .unwrap()
    }
}

/// Conversion context shared by import and extras.
pub(crate) struct Cx<'a> {
    pub doc: &'a Document,
    pub asset_ref: String,
    pub base: Option<PathBuf>,
    pub dropped: BTreeSet<String>,
    pub node_obj: Vec<Option<Id>>,
}

impl Cx<'_> {
    pub(crate) fn drop(&mut self, what: impl Into<String>) {
        self.dropped.insert(what.into());
    }
}

/// Import a `.glb`/`.gltf` file.
///
/// ```no_run
/// use kiln_io::import::*;
/// let r = import_gltf(std::path::Path::new("scene.glb"), &ImportOpts::default()).unwrap();
/// println!("{} objects, dropped {:?}", r.scene.objects.len(), r.dropped);
/// ```
pub fn import_gltf(path: &Path, opts: &ImportOpts) -> Result<Imported, Error> {
    let doc = glb::read_doc(path)?;
    let mut o = opts.clone();
    if o.asset_ref.is_empty() {
        o.asset_ref = path.to_string_lossy().into_owned();
    }
    if o.name.is_none() {
        o.name = path.file_stem().map(|s| s.to_string_lossy().into_owned());
    }
    import_with(&doc, &o, &places(path, &doc)?)
}

/// Most objects one node becomes.
const COPIES: usize = 20_000;

/// The places where a node shows its mesh, by the number of the node (`EXT_mesh_gpu_instancing`).
type Places = HashMap<usize, Vec<Transform>>;

fn places(path: &Path, doc: &Document) -> Result<Places, Error> {
    let mut out = Places::new();
    if !doc.extensions_used().any(|e| e == LISTS) {
        return Ok(out);
    }
    // they lie beside the meshes, not in the JSON
    let a = glb::Asset::open(path)?;
    for n in a.doc.nodes() {
        let Some(of) = n.extension_value(LISTS).and_then(|v| v["attributes"].as_object()) else { continue };
        let acc = |k: &str| a.doc.accessors().nth(of.get(k)?.as_u64()? as usize);
        let at = a.numbers::<3, _>(acc("TRANSLATION"), |v| v);
        let turn = a.numbers::<4, _>(acc("ROTATION"), |v| v);
        let size = a.numbers::<3, _>(acc("SCALE"), |v| v);
        let one = |k: usize| {
            let turn = turn.get(k).copied().unwrap_or([0.0, 0.0, 0.0, 1.0]);
            conv::trs_to_ir(at.get(k).copied().unwrap_or_default(), turn, size.get(k).copied().unwrap_or([1.0; 3]), false, false)
        };
        out.insert(n.index(), (0..at.len().max(turn.len()).max(size.len())).map(one).collect());
    }
    Ok(out)
}

pub(crate) fn raw_extras(r: &Option<Box<serde_json::value::RawValue>>) -> Extras {
    let Some(r) = r else { return Extras::new() };
    match serde_json::from_str::<Value>(r.get()) {
        Ok(Value::Object(m)) => m.into_iter().collect(),
        Ok(Value::Null) | Err(_) => Extras::new(),
        Ok(v) => Extras::from([("extras".to_string(), v)]),
    }
}

/// Vertex attributes that survive export (others stay readable through the asset reference).
const KEPT_ATTR: [&str; 10] = [
    "POSITION",
    "NORMAL",
    "TANGENT",
    "TEXCOORD_0",
    "TEXCOORD_1",
    "COLOR_0",
    "JOINTS_0",
    "WEIGHTS_0",
    "_PIVOT",
    "_SWAY",
];

const SUPPORTED_EXT: [&str; 17] = [
    "EXT_texture_webp",
    "KHR_lights_punctual",
    "KHR_materials_emissive_strength",
    "KHR_materials_ior",
    "KHR_materials_specular",
    "KHR_materials_transmission",
    "KHR_materials_unlit",
    "KHR_texture_transform",
    "KHR_materials_clearcoat",
    "KHR_materials_anisotropy",
    "KHR_materials_diffuse_transmission",
    "KHR_materials_sheen",
    "KHR_materials_iridescence",
    "KHR_materials_volume",
    "KHR_materials_dispersion",
    "KHR_mesh_quantization",
    glb::SEEN,
];

/// Import an already parsed document.
///
/// ```
/// use kiln_io::{glb, import::*};
/// let doc = glb::parse_json(br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
///   "nodes":[{"name":"Box","mesh":0,"translation":[0,1,0]}],
///   "meshes":[{"name":"Box","primitives":[{"attributes":{"POSITION":0}}]}],
///   "buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteLength":36}],
///   "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}]}"#).unwrap();
/// let r = import_doc(&doc, &ImportOpts { asset_ref: "a.glb".into(), ..Default::default() }).unwrap();
/// let o = &r.scene.objects[0];
/// assert_eq!((o.name.as_str(), o.xf.pos), ("Box", [0.0, 0.0, 1.0]));
/// assert_eq!(r.scene.meshes[0].src, kiln_ir::MeshSrc::Ref(kiln_ir::AssetRef::parse("a.glb#Box")));
/// // a hidden node hides what hangs on it
/// let doc = glb::parse_json(br#"{"asset":{"version":"2.0"},"extensionsRequired":["KHR_node_visibility"],
///   "scenes":[{"nodes":[0,2]}],"nodes":[{"children":[1],"extensions":{"KHR_node_visibility":{"visible":false}}},{},
///   {"extensions":{"KHR_node_visibility":{"visible":true}}}]}"#).unwrap();
/// let r = import_doc(&doc, &ImportOpts::default()).unwrap();
/// assert_eq!(r.scene.objects.iter().map(|o| o.visible).collect::<Vec<_>>(), [false, false, true]);
/// ```
pub fn import_doc(doc: &Document, opts: &ImportOpts) -> Result<Imported, Error> {
    import_with(doc, opts, &Places::new())
}

fn import_with(doc: &Document, opts: &ImportOpts, places: &Places) -> Result<Imported, Error> {
    let null = Value::Null;
    let ex = opts.extras.as_ref().unwrap_or(&null);
    let mut cx = Cx {
        doc,
        asset_ref: opts.asset_ref.clone(),
        base: opts.base.clone(),
        dropped: BTreeSet::new(),
        node_obj: vec![None; doc.nodes().count()],
    };
    let root = doc.as_json();
    if root.asset.copyright.is_some() {
        cx.drop("gltf.asset.copyright");
    }
    if root.extras.is_some()
        || root.asset.extras.is_some()
        || doc.scenes().any(|s| s.extras().is_some())
    {
        cx.drop("gltf.extras (root/asset/scene level)");
    }
    if doc
        .meshes()
        .flat_map(|m| m.primitives())
        .any(|p| p.extras().is_some())
    {
        cx.drop("gltf.mesh.primitive.extras");
    }
    for e in doc.extensions_used() {
        if !SUPPORTED_EXT.contains(&e) && (e != LISTS || places.is_empty()) {
            cx.drop(format!("gltf.ext.{e}"));
        }
    }
    let name = ex["scene"]
        .as_str()
        .map(str::to_string)
        .or(opts.name.clone())
        .unwrap_or_else(|| "scene".into());
    let mut s = Scene::new(&name);
    let res = &ex["render"]["resolution"];
    let aspect = match (res[0].as_f64(), res[1].as_f64()) {
        (Some(w), Some(h)) if h > 0.0 => (w / h) as f32,
        _ => s.render.res[0] as f32 / s.render.res[1] as f32,
    };
    let area: HashSet<&str> = ex["area_lights"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["name"].as_str())
        .collect();

    // materials
    let mut mnames = Names::default();
    let mut mat_ids = Vec::new();
    for m in doc.materials() {
        let id = s.alloc_id();
        let nm = mnames.take(
            m.name()
                .unwrap_or(&format!("mat{}", m.index().unwrap_or(0))),
        );
        s.materials.push(material(&mut cx, &m, id, &nm));
        mat_ids.push(id);
    }
    let mut default_mat = None;
    if doc.samplers().any(|sm| sm.wrap_s() != sm.wrap_t()) {
        cx.drop("gltf.sampler (wrapT differs from wrapS; Blender has one mode, wrapS kept)");
    }

    // materials whose primitives carry COLOR_0 (glTF multiplies base colour by it)
    let mut vcol_mats: HashSet<Id> = HashSet::new();

    // node names
    let node_names: Vec<Option<&str>> = doc.nodes().map(|n| n.name()).collect();
    let mut onames = Names::default();
    let skin_ids: Vec<Id> = doc.skins().map(|_| s.alloc_id()).collect();
    let mut mesh_ids: Vec<Option<Id>> = vec![None; doc.meshes().count()];
    let mut meshes = Names::default();

    let roots: Vec<gltf::Node> = match doc.default_scene().or_else(|| doc.scenes().next()) {
        Some(sc) => sc.nodes().collect(),
        None => {
            let mut child = vec![false; cx.node_obj.len()];
            doc.nodes()
                .flat_map(|n| n.children())
                .for_each(|c| child[c.index()] = true);
            doc.nodes().filter(|n| !child[n.index()]).collect()
        }
    };
    if doc.scenes().count() > 1 {
        cx.drop("gltf.scenes (only the default scene)");
    }
    // a node, what it hangs on, whether that is a camera or a light, and whether it is hidden
    let mut stack: Vec<(gltf::Node, Option<Id>, bool, bool)> =
        roots.into_iter().rev().map(|n| (n, None, false, false)).collect();
    while let Some((n, parent, pcl, hidden)) = stack.pop() {
        if cx.node_obj[n.index()].is_some() {
            cx.drop("gltf.node (instanced twice)");
            continue;
        }
        let nm = onames.take(
            &n.name()
                .map(str::to_string)
                .unwrap_or_else(|| format!("node{}", n.index())),
        );
        let cl = n.camera().is_some()
            || n.light().is_some()
            || n.name().is_some_and(|x| area.contains(x));
        let (t, r, sc) = n.transform().decomposed();
        let id = s.alloc_id();
        let mut o = Object::new(id, &nm);
        o.parent = parent;
        o.xf = conv::trs_to_ir(t, r, sc, cl, pcl);
        o.extras = raw_extras(n.extras());
        o.visible = !hidden && n.extension_value(glb::SEEN).is_none_or(|v| v["visible"] != false);
        let hidden = !o.visible;
        if let Some(c) = n.camera() {
            o.kind = ObjKind::Camera(camera(&c, aspect));
            if n.mesh().is_some() || n.light().is_some() {
                cx.drop("gltf.node (camera node also has mesh/light)");
            }
        } else if let Some(l) = n.light() {
            o.kind = ObjKind::Light(light(&l));
            if n.mesh().is_some() {
                cx.drop("gltf.node (light node also has a mesh)");
            }
        } else if let Some(m) = n.mesh() {
            let mid = match mesh_ids[m.index()] {
                Some(x) => x,
                None => {
                    let mid = s.alloc_id();
                    let mut mats = Vec::new();
                    for p in m.primitives() {
                        mats.push(match p.material().index() {
                            Some(i) => mat_ids[i],
                            None => *default_mat.get_or_insert_with(|| {
                                let did = s.alloc_id();
                                s.materials
                                    .push(Material::new(did, &mnames.take("default")));
                                did
                            }),
                        });
                        if p.mode() != gltf::mesh::Mode::Triangles {
                            cx.drop("gltf.mesh.mode (non-triangle primitives kept by ref only)");
                        }
                        for (sem, _) in p.attributes() {
                            let s = sem.to_string();
                            if s == "COLOR_0" {
                                vcol_mats.insert(*mats.last().expect("material"));
                            }
                            if !KEPT_ATTR.contains(&s.as_str()) && !s.starts_with("TEXCOORD_") {
                                cx.drop(format!("gltf.mesh.attribute {s} (not kept on export)"));
                            }
                        }
                    }
                    let mut mx = raw_extras(m.extras());
                    let targets = match mx.remove("targetNames") {
                        Some(Value::Array(a)) => a
                            .iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect(),
                        _ => Vec::new(),
                    };
                    let src = AssetRef {
                        file: cx.asset_ref.clone(),
                        frag: frag_for("", n.index(), &node_names),
                    };
                    mx.remove("kiln_splats"); // read from the file when it is drawn
                    // procedural meshes written by kiln export come back as primitives
                    let src = match mx.remove("kiln_prim").map(serde_json::from_value::<Prim>) {
                        Some(Ok(p)) => MeshSrc::Prim(p),
                        _ => MeshSrc::Ref(src),
                    };
                    let mname = meshes.take(m.name().unwrap_or(&nm));
                    s.meshes.push(Mesh {
                        id: mid,
                        name: mname,
                        src,
                        mats,
                        targets,
                        extras: mx,
                    });
                    mesh_ids[m.index()] = Some(mid);
                    mid
                }
            };
            let w = n.weights().or(m.weights()).unwrap_or(&[]);
            let morph = if w.iter().any(|x| *x != 0.0) {
                w.to_vec()
            } else {
                Vec::new()
            };
            o.kind = ObjKind::Mesh(MeshInst {
                mesh: mid,
                skin: n.skin().map(|k| skin_ids[k.index()]),
                morph,
                outline: None,
            });
        }
        cx.node_obj[n.index()] = Some(id);
        // a mesh at many places: an object for each, in the one that has the name
        let many = places.get(&n.index()).filter(|_| matches!(o.kind, ObjKind::Mesh(_)));
        let kind = many.map(|_| std::mem::replace(&mut o.kind, ObjKind::Empty));
        s.objects.push(o);
        for (k, xf) in many.into_iter().flatten().enumerate().take(COPIES) {
            let mut c = Object::new(s.alloc_id(), &onames.numbered(&nm, k + 1));
            (c.parent, c.xf, c.visible) = (Some(id), *xf, !hidden);
            c.kind.clone_from(kind.as_ref().expect("a mesh"));
            s.objects.push(c);
        }
        if let Some(all) = many.map(Vec::len).filter(|n| *n > COPIES) {
            cx.drop(format!("gltf.node.places ({nm}: {COPIES} of {all} are read)"));
        }
        let kids: Vec<_> = n.children().collect();
        for c in kids.into_iter().rev() {
            stack.push((c, Some(id), cl, hidden));
        }
    }
    if cx.node_obj.iter().any(Option::is_none) {
        cx.drop("gltf.node (not in the default scene)");
    }
    for m in s.materials.iter_mut().filter(|m| vcol_mats.contains(&m.id)) {
        m.vertex_color = true;
    }

    // skins
    let skin_names: Vec<Option<&str>> = doc.skins().map(|k| k.name()).collect();
    let mut snames = Names::default();
    for k in doc.skins() {
        let joints: Vec<Id> = k.joints().filter_map(|j| cx.node_obj[j.index()]).collect();
        if joints.len() != k.joints().count() {
            return Err(Error::Gltf(format!(
                "skin {} has joints outside the scene",
                k.index()
            )));
        }
        let ibm = if k.inverse_bind_matrices().is_some() {
            Ibm::Ref(AssetRef {
                file: cx.asset_ref.clone(),
                frag: frag_for("skin", k.index(), &skin_names),
            })
        } else {
            Ibm::Identity
        };
        let nm = snames.take(k.name().unwrap_or(&format!("skin{}", k.index())));
        let root = k.skeleton().and_then(|r| cx.node_obj[r.index()]);
        s.skins.push(Skin {
            id: skin_ids[k.index()],
            name: nm,
            joints,
            root,
            ibm,
        });
    }

    // clips (data stays in the asset)
    let anim_names: Vec<Option<&str>> = doc.animations().map(|a| a.name()).collect();
    let mut cnames = Names::default();
    let mut max_t = 0f32;
    for a in doc.animations() {
        let mut bind: Vec<(String, Id)> = Vec::new();
        for ch in a.channels() {
            let n = ch.target().node();
            if let gltf::accessor::Dimensions::Scalar = ch.sampler().input().dimensions() {
                if let Some(Value::Number(x)) = ch
                    .sampler()
                    .input()
                    .max()
                    .and_then(|m| m.as_array().and_then(|a| a.first().cloned()))
                {
                    max_t = max_t.max(x.as_f64().unwrap_or(0.0) as f32);
                }
            }
            let Some(oid) = cx.node_obj[n.index()] else {
                cx.drop("gltf.animation.channel (target outside the scene)");
                continue;
            };
            let key = frag_for("", n.index(), &node_names);
            let oname = &s.objects.iter().find(|o| o.id == oid).unwrap().name;
            if *oname != key && !bind.iter().any(|(k, _)| *k == key) {
                bind.push((key, oid));
            }
        }
        let id = s.alloc_id();
        let nm = cnames.take(a.name().unwrap_or(&format!("anim{}", a.index())));
        let src = AssetRef {
            file: cx.asset_ref.clone(),
            frag: frag_for("anim", a.index(), &anim_names),
        };
        s.clips.push(Clip {
            id,
            name: nm,
            src: Some(src),
            bind,
            tracks: Vec::new(),
            extras: Extras::new(),
        });
    }
    if max_t > 0.0 && ex["render"]["frames"].is_null() {
        s.timeline.end = s.timeline.start + (max_t * s.timeline.fps).round() as i32;
    }

    extras::apply(&mut s, ex, &mut cx)?;
    s.canonical_ids();
    let issues = s.validate();
    if !issues.is_empty() {
        let msg: Vec<String> = issues.iter().take(5).map(|i| i.to_string()).collect();
        return Err(Error::Gltf(format!(
            "imported scene is invalid: {}",
            msg.join("; ")
        )));
    }
    if !root.asset.generator.as_deref().is_some_and(|g| g.starts_with("kiln ")) {
        crate::views::keep_near(&mut s, &mut crate::glb::Assets::quick(cx.base.clone().unwrap_or_default()));
    }
    Ok(Imported {
        scene: s,
        dropped: cx.dropped.into_iter().collect(),
        own: opts.extras.is_some() || root.asset.generator.as_deref().is_some_and(|g| g.starts_with("kiln ")),
    })
}

pub(crate) fn camera(c: &gltf::Camera, aspect: f32) -> Camera {
    let mut cam = Camera::default();
    match c.projection() {
        gltf::camera::Projection::Perspective(p) => {
            cam.lens = conv::yfov_to_lens(p.yfov(), p.aspect_ratio().unwrap_or(aspect), cam.sensor);
            cam.clip = [p.znear(), p.zfar().unwrap_or(cam.clip[1])];
        }
        gltf::camera::Projection::Orthographic(o) => {
            cam.proj = Proj::Ortho;
            cam.ortho_scale = 2.0 * o.xmag().abs().max(o.ymag().abs());
            cam.clip = [o.znear(), o.zfar()];
        }
    }
    cam.clip_set = cam.clip != Camera::default().clip;
    cam
}

pub(crate) fn light(l: &gltf::khr_lights_punctual::Light) -> Light {
    use gltf::khr_lights_punctual::Kind as K;
    let mut li = match l.kind() {
        K::Directional => {
            let mut li = Light::new(LightKind::Sun);
            li.power = l.intensity();
            li
        }
        K::Point => {
            let mut li = Light::new(LightKind::Point);
            li.power = conv::cd_to_w(l.intensity());
            li
        }
        K::Spot {
            inner_cone_angle,
            outer_cone_angle,
        } => {
            let mut li = Light::new(LightKind::Spot);
            li.power = conv::cd_to_w(l.intensity());
            li.cone = outer_cone_angle * 2.0;
            li.blend = if outer_cone_angle > 0.0 {
                1.0 - inner_cone_angle / outer_cone_angle
            } else {
                0.0
            };
            li
        }
    };
    li.color = l.color();
    li.range = l.range();
    li
}

/// Asset reference of texture `ti`'s image (embedded: `asset#img:..`; external: the file path).
fn img_ref(cx: &Cx, ti: usize) -> Option<AssetRef> {
    let tex = cx.doc.textures().nth(ti)?;
    let img = tex.source();
    Some(match img.source() {
        gltf::image::Source::View { .. } => {
            let names: Vec<Option<&str>> = cx.doc.images().map(|i| i.name()).collect();
            AssetRef {
                file: cx.asset_ref.clone(),
                frag: frag_for("img", img.index(), &names),
            }
        }
        gltf::image::Source::Uri { uri, .. } => {
            let dir = Path::new(&cx.asset_ref)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let p = if dir.is_empty() {
                uri.to_string()
            } else {
                format!("{dir}/{uri}")
            };
            AssetRef {
                file: glb::normalize(&p),
                frag: String::new(),
            }
        }
    })
}

fn xf_from_json(v: &Value) -> Option<TexXf> {
    let t = v.get("KHR_texture_transform")?;
    let f2 = |k: &str, d: [f32; 2]| match &t[k] {
        Value::Array(a) if a.len() == 2 => [
            a[0].as_f64().unwrap_or(d[0] as f64) as f32,
            a[1].as_f64().unwrap_or(d[1] as f64) as f32,
        ],
        _ => d,
    };
    Some(TexXf {
        offset: f2("offset", [0.0; 2]),
        rotation: t["rotation"].as_f64().unwrap_or(0.0) as f32,
        scale: f2("scale", [1.0; 2]),
    })
}

/// Wrap and filter of texture `ti`'s sampler (glTF defaults: repeat, linear).
fn sampler(cx: &Cx, ti: usize) -> (Wrap, Filter) {
    use gltf::texture::{MagFilter, WrappingMode};
    let Some(t) = cx.doc.textures().nth(ti) else {
        return Default::default();
    };
    let sm = t.sampler();
    let wrap = match sm.wrap_s() {
        WrappingMode::Repeat => Wrap::Repeat,
        WrappingMode::ClampToEdge => Wrap::Clamp,
        WrappingMode::MirroredRepeat => Wrap::Mirror,
    };
    let filter = match sm.mag_filter() {
        Some(MagFilter::Nearest) => Filter::Nearest,
        _ => Filter::Linear,
    };
    (wrap, filter)
}

/// Texture from a JSON `textureInfo` (extensions read raw by the gltf crate).
fn tex_json(cx: &mut Cx, slot: TexSlot, v: &Value) -> Option<Tex> {
    let ti = v["index"].as_u64()? as usize;
    let src = img_ref(cx, ti)?;
    let (wrap, filter) = sampler(cx, ti);
    Some(Tex {
        slot,
        src,
        uv: v["texCoord"].as_u64().unwrap_or(0) as u32,
        xf: xf_from_json(&v["extensions"]),
        wrap,
        filter,
    })
}

fn tex_info(cx: &mut Cx, slot: TexSlot, info: Option<gltf::texture::Info>) -> Option<Tex> {
    let info = info?;
    let src = img_ref(cx, info.texture().index())?;
    let (wrap, filter) = sampler(cx, info.texture().index());
    let xf = info.texture_transform().map(|t| TexXf {
        offset: t.offset(),
        rotation: t.rotation(),
        scale: t.scale(),
    });
    Some(Tex {
        slot,
        src,
        uv: info.tex_coord(),
        xf,
        wrap,
        filter,
    })
}

fn f(v: &Value, k: &str, d: f32) -> f32 {
    v[k].as_f64().map(|x| x as f32).unwrap_or(d)
}

pub(crate) fn material(cx: &mut Cx, m: &gltf::Material, id: Id, name: &str) -> Material {
    let mut mat = Material::new(id, name);
    let pbr = m.pbr_metallic_roughness();
    mat.base = pbr.base_color_factor();
    mat.metal = pbr.metallic_factor();
    mat.rough = pbr.roughness_factor();
    mat.emit = m.emissive_factor();
    mat.emit_strength = m.emissive_strength().unwrap_or(1.0);
    mat.ior = m.ior().unwrap_or(1.5);
    mat.alpha = match m.alpha_mode() {
        gltf::material::AlphaMode::Opaque => AlphaMode::Opaque,
        gltf::material::AlphaMode::Mask => AlphaMode::Mask,
        gltf::material::AlphaMode::Blend => AlphaMode::Blend,
    };
    mat.cutoff = m.alpha_cutoff().unwrap_or(0.5);
    mat.cull = !m.double_sided();
    mat.unlit = m.unlit();
    mat.extras = raw_extras(m.extras());
    let neg = mat.extras.remove(glb::NEG_TEXCOORD);
    let mut tex = Vec::new();
    tex.extend(tex_info(cx, TexSlot::Base, pbr.base_color_texture()));
    tex.extend(tex_info(cx, TexSlot::Mr, pbr.metallic_roughness_texture()));
    if let Some(nt) = m.normal_texture() {
        mat.normal_scale = nt.scale();
        let xf = nt
            .extension_value("KHR_texture_transform")
            .map(|t| serde_json::json!({ "KHR_texture_transform": t }));
        if let Some(src) = img_ref(cx, nt.texture().index()) {
            let (wrap, filter) = sampler(cx, nt.texture().index());
            tex.push(Tex {
                slot: TexSlot::Normal,
                src,
                uv: nt.tex_coord(),
                xf: xf.as_ref().and_then(xf_from_json),
                wrap,
                filter,
            });
        }
    }
    if let Some(ot) = m.occlusion_texture() {
        mat.ao = ot.strength();
        let xf = ot
            .extension_value("KHR_texture_transform")
            .map(|t| serde_json::json!({ "KHR_texture_transform": t }));
        if let Some(src) = img_ref(cx, ot.texture().index()) {
            let (wrap, filter) = sampler(cx, ot.texture().index());
            tex.push(Tex {
                slot: TexSlot::Ao,
                src,
                uv: ot.tex_coord(),
                xf: xf.as_ref().and_then(xf_from_json),
                wrap,
                filter,
            });
        }
    }
    tex.extend(tex_info(cx, TexSlot::Emit, m.emissive_texture()));
    if let Some(t) = m.transmission() {
        mat.transmission = t.transmission_factor();
        tex.extend(tex_info(
            cx,
            TexSlot::Transmission,
            t.transmission_texture(),
        ));
    }
    if let Some(sp) = m.specular() {
        mat.specular = sp.specular_factor();
        mat.specular_color = sp.specular_color_factor();
        tex.extend(tex_info(cx, TexSlot::Specular, sp.specular_texture()));
        tex.extend(tex_info(
            cx,
            TexSlot::SpecularColor,
            sp.specular_color_texture(),
        ));
    }
    if let Some(cc) = m.extension_value("KHR_materials_clearcoat") {
        mat.clearcoat = f(cc, "clearcoatFactor", 0.0);
        // Blender's importer: a missing factor means Blender's 0.03 unless a texture drives it
        let d = if cc["clearcoatRoughnessTexture"].is_object() {
            0.0
        } else {
            mat.clearcoat_rough
        };
        mat.clearcoat_rough = f(cc, "clearcoatRoughnessFactor", d);
        tex.extend(tex_json(cx, TexSlot::Clearcoat, &cc["clearcoatTexture"]));
        tex.extend(tex_json(
            cx,
            TexSlot::ClearcoatRough,
            &cc["clearcoatRoughnessTexture"],
        ));
        tex.extend(tex_json(
            cx,
            TexSlot::ClearcoatNormal,
            &cc["clearcoatNormalTexture"],
        ));
        mat.clearcoat_normal_scale = f(&cc["clearcoatNormalTexture"], "scale", 1.0);
    }
    if let Some(an) = m.extension_value("KHR_materials_anisotropy") {
        mat.aniso = f(an, "anisotropyStrength", 0.0);
        mat.aniso_rot = f(an, "anisotropyRotation", 0.0);
        tex.extend(tex_json(cx, TexSlot::Aniso, &an["anisotropyTexture"]));
    }
    if let Some(dt) = m.extension_value("KHR_materials_diffuse_transmission") {
        mat.translucency = f(dt, "diffuseTransmissionFactor", 0.0);
        let mut c = [1.0f32; 3];
        for (i, x) in c.iter_mut().enumerate() {
            *x = dt["diffuseTransmissionColorFactor"][i]
                .as_f64()
                .unwrap_or(1.0) as f32;
        }
        let ct = tex_json(
            cx,
            TexSlot::TranslucencyColor,
            &dt["diffuseTransmissionColorTexture"],
        );
        // the base colour and its texture again: "the base colour comes through"
        let base = tex.iter().find(|t| t.slot == TexSlot::Base);
        let same = match (&ct, base) {
            (None, None) => true,
            (Some(a), Some(b)) => a.src == b.src && a.uv == b.uv && a.xf == b.xf,
            _ => false,
        };
        let near = (0..3).all(|i| (c[i] - mat.base[i]).abs() < 1e-5);
        if !(same && near) {
            mat.translucency_color = Some(c);
            tex.extend(ct);
        }
        tex.extend(tex_json(
            cx,
            TexSlot::Translucency,
            &dt["diffuseTransmissionTexture"],
        ));
    }
    mat.layers = layers(cx, m, &mut mat);
    tex.sort_by_key(|t| t.slot);
    mat.tex = tex;
    if let Some(Value::Object(neg)) = neg {
        non_uv(cx, &mut mat, &neg);
    }
    mat
}

/// Sheen, thin film, dispersion and the inside of glass. Their pictures have no place in Kiln.
fn layers(cx: &mut Cx, m: &gltf::Material, mat: &mut Material) -> Option<Box<kiln_ir::Layers>> {
    let mut l = kiln_ir::Layers::default();
    let mut pictures = |e: &Value, keys: &[&str]| {
        for k in keys.iter().filter(|k| e[**k].is_object()) {
            cx.drop(format!("material.{}.{k}", mat.name));
        }
    };
    if let Some(e) = m.extension_value("KHR_materials_sheen") {
        let c = [0, 1, 2].map(|i| e["sheenColorFactor"][i].as_f64().unwrap_or(0.0) as f32);
        let peak = c.iter().fold(0.0f32, |a, b| a.max(*b));
        if peak > 0.0 {
            (l.sheen, l.sheen_color, l.sheen_rough) = (peak.min(1.0), c.map(|x| x / peak), f(e, "sheenRoughnessFactor", 0.0));
        }
        pictures(e, &["sheenColorTexture", "sheenRoughnessTexture"]);
    }
    if let Some(e) = m.extension_value("KHR_materials_iridescence") {
        let w = f(e, "iridescenceFactor", 0.0);
        if w > 0.0 {
            (l.film_weight, l.film, l.film_ior) = (w, f(e, "iridescenceThicknessMaximum", 400.0), f(e, "iridescenceIor", 1.3));
        }
        pictures(e, &["iridescenceTexture", "iridescenceThicknessTexture"]);
    }
    if let Some(e) = m.extension_value("KHR_materials_dispersion") {
        l.dispersion = f(e, "dispersion", 0.0).max(0.0);
    }
    if let Some(e) = m.extension_value("KHR_materials_volume") {
        let c = [0, 1, 2].map(|i| e["attenuationColor"][i].as_f64().unwrap_or(1.0) as f32);
        let far = f(e, "attenuationDistance", 0.0);
        if far > 0.0 && c != [1.0; 3] && f(e, "thicknessFactor", 0.0) > 0.0 {
            l.glass_depth = far;
            // one colour for both: the inside, unless the faces have one of their own
            if mat.base[..3] == [1.0; 3] {
                mat.base[..3].copy_from_slice(&c);
            } else if mat.base[..3] != c {
                cx.drop(format!("material.{}.attenuationColor (the base colour takes its place)", mat.name));
            }
        }
    }
    l.kept()
}

/// glTF texture-info key -> slot.
fn slot_of(key: &str) -> Option<TexSlot> {
    Some(match key {
        "baseColorTexture" => TexSlot::Base,
        "metallicRoughnessTexture" => TexSlot::Mr,
        "normalTexture" => TexSlot::Normal,
        "occlusionTexture" => TexSlot::Ao,
        "emissiveTexture" => TexSlot::Emit,
        "transmissionTexture" => TexSlot::Transmission,
        "clearcoatTexture" => TexSlot::Clearcoat,
        "clearcoatRoughnessTexture" => TexSlot::ClearcoatRough,
        "clearcoatNormalTexture" => TexSlot::ClearcoatNormal,
        "specularTexture" => TexSlot::Specular,
        "specularColorTexture" => TexSlot::SpecularColor,
        "anisotropyTexture" => TexSlot::Aniso,
        "diffuseTransmissionTexture" => TexSlot::Translucency,
        "diffuseTransmissionColorTexture" => TexSlot::TranslucencyColor,
        _ => return None,
    })
}

/// Snake-case name of a slot (`base`, `emit`, ...).
pub(crate) fn slot_name(s: TexSlot) -> String {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// Drop entry for a texture whose coordinates the renderer does not have (`why` in parentheses).
pub(crate) fn texcoord_drop(mat: &str, slot: &str, why: &str) -> String {
    format!("material.{mat}.{slot}.texcoord ({why})")
}

/// Why a glTF `texCoord < 0` texture is dropped before `extras.json` says more.
pub(crate) const NON_UV: &str =
    "glTF texCoord -1: Blender Generated/Object coordinates or a mesh without the UV map; rendered with UV0";

/// Textures read through coordinates glTF cannot name (`texCoord < 0`: Blender Generated / Object
/// coordinates, or a UV map the mesh lacks). The IR texture keeps `uv: 0` (what a renderer without
/// them reads); `extras.texcoord.<slot>` carries the coordinate space (`non_uv` until `extras.json`
/// `material_texcoords` names it).
fn non_uv(cx: &mut Cx, mat: &mut Material, neg: &serde_json::Map<String, Value>) {
    let mut tc = serde_json::Map::new();
    for (k, v) in neg {
        let Some(slot) = slot_of(k) else { continue };
        let sn = slot_name(slot);
        let img = mat
            .tex
            .iter()
            .find(|t| t.slot == slot)
            .map(|t| t.src.to_string())
            .unwrap_or_default();
        tc.insert(
            sn.clone(),
            serde_json::json!({"coord": "non_uv", "gltf_texCoord": v, "image": img}),
        );
        cx.drop(texcoord_drop(&mat.name, &sn, NON_UV));
    }
    if !tc.is_empty() {
        mat.extras.insert("texcoord".into(), Value::Object(tc));
    }
}

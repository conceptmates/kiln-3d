//! glTF provider: `scene.glb` (+ Phase 0 `extras.json`) -> one static [`SceneSnapshot`] for the Jolteon
//! renderer plus glTF animation playback (node TRS, skins, morph targets, camera, lights) as [`FrameDeltas`].
//!
//! Static data goes through Jolteon's own glTF loader (same materials / textures / lights as Phase 0), with
//! the node of every created object recorded (fork patch k01). Animation, skins and morph targets, which
//! Jolteon's loader ignores, are read here with the `gltf` crate.

use crate::anim::{affine_rows, Interp, NodeGraph, NodeLocal, Track};
use crate::error::{input_err, load_err, Result};
use crate::extras::{self, ExtrasOptions, Glb};
use crate::lamps::AreaNode;
use crate::pictures::Pictures;
use crate::source::{DeformSpec, FrameDeltas, LightState, SceneSnapshot, SceneSource, Timeline};
use gltf::animation::util::ReadOutputs;
use gltf::animation::Interpolation;
use jolteon_cpu::loaders::JVal;
use jolteon_gpu::DeformMesh;
use jolteon_ir::{Camera, Mat4, Scene, Vec3};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Per-vertex xyz triples read from a glTF accessor.
type Vec3s = Vec<[f32; 3]>;

/// How to load a glTF scene.
#[derive(Clone, Debug, Default)]
pub struct GltfOptions {
    /// Extras mapping (HDRI copies, glare).
    pub extras: ExtrasOptions,
    /// `extras.json` to use; default: `extras.json` next to the `.glb` when present.
    pub extras_path: Option<PathBuf>,
    /// Override frames per second (default: `extras.render.fps`, else 30).
    pub fps: Option<f64>,
    /// Output aspect for a camera framed automatically (no glTF camera).
    pub aspect: Option<f32>,
    /// Keep every mesh object as its own TLAS instance (no coalescing) so any object can be moved later with
    /// [`GltfScene::set_node_local`]. Costs some render speed on scenes with many small static objects.
    pub dynamic_all: bool,
    /// Nodes that stay instances of their own without it, because something else than the file changes them (keys that
    /// hide and show).
    pub dynamic_nodes: Vec<usize>,
    /// Folder for the larger pictures once they are decoded; the next program finds them there.
    pub pictures: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    T,
    R,
    S,
    W,
}

struct Channel {
    node: usize,
    target: Target,
    track: Track,
}

struct SkinPlay {
    joints: Vec<usize>,
    ibm: Vec<Mat4>,
}

struct MorphSlot {
    node: usize,
    count: usize,
    defaults: Vec<f32>,
}

/// A glTF scene with animation playback.
pub struct GltfScene {
    snap: SceneSnapshot,
    graph: NodeGraph,
    rest_local: Vec<NodeLocal>,
    local: Vec<NodeLocal>,
    world: Vec<Mat4>,
    channels: Vec<Channel>,
    moving_objects: Vec<(u32, usize)>,
    skins: Vec<SkinPlay>,
    morphs: Vec<MorphSlot>,
    node_weights: Vec<Vec<f32>>,
    camera: Option<(usize, Camera)>,
    focus: Option<(Value, Value)>,
    lights: Vec<(u32, usize)>,
    area: Vec<usize>,
    scratch: Vec<f32>,
    yup: Mat4,
    /// Every `(object, node)` pair, the camera node and every light binding, animated or not (for edits).
    object_nodes: Vec<(usize, usize)>,
    /// Copies that `mat vary=` numbers by their place (`vary.rs`), each with the metres between its groves.
    copies: Vec<(usize, f32)>,
    skinned: Vec<bool>,
    camera_all: Option<(usize, Camera)>,
    lights_all: Vec<(u32, usize)>,
    area_all: Vec<AreaNode>,
}

fn interp(i: Interpolation) -> Interp {
    match i {
        Interpolation::Step => Interp::Step,
        Interpolation::Linear => Interp::Linear,
        Interpolation::CubicSpline => Interp::CubicSpline,
    }
}

/// A JSON value as Jolteon's loader has it.
fn jval(v: &Value) -> JVal {
    match v {
        Value::Null => JVal::Null,
        Value::Bool(b) => JVal::Bool(*b),
        Value::Number(n) => JVal::Num(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => JVal::Str(s.clone()),
        Value::Array(a) => JVal::Arr(a.iter().map(jval).collect()),
        Value::Object(o) => JVal::Obj(o.iter().map(|(k, v)| (k.clone(), jval(v))).collect()),
    }
}

/// Resolve `path` (scene dir with `scene.glb`, or a `.glb`) to the `.glb` and its `extras.json`.
pub fn scene_files(path: &Path, extras_path: Option<&Path>) -> (PathBuf, Option<PathBuf>) {
    let glb = if path.is_dir() {
        path.join("scene.glb")
    } else {
        path.to_path_buf()
    };
    let ex = match extras_path {
        Some(p) => Some(p.to_path_buf()),
        None => glb
            .parent()
            .map(|d| d.join("extras.json"))
            .filter(|p| p.is_file()),
    };
    (glb, ex)
}

impl GltfScene {
    pub(crate) fn snapshot_mut(&mut self) -> &mut SceneSnapshot {
        &mut self.snap
    }

    /// Where its camera starts to see: a file has Blender's near value even when nobody asked for one.
    pub(crate) fn see_from(&mut self, near: f32) {
        self.snap.scene.camera.z_near = near;
        for (_, c) in [&mut self.camera, &mut self.camera_all].into_iter().flatten() {
            c.z_near = near;
        }
    }

    /// Load `path` (a scene directory holding `scene.glb` [+ `extras.json`], or a `.glb` file).
    pub fn load(path: &Path, opts: &GltfOptions) -> Result<Self> {
        let (glb_path, ex_path) = scene_files(path, opts.extras_path.as_deref());
        let bytes = std::fs::read(&glb_path)
            .map_err(|e| load_err(format!("{}: {e}", glb_path.display())))?;
        let ex: Value = match &ex_path {
            Some(p) => {
                let s = std::fs::read_to_string(p)
                    .map_err(|e| load_err(format!("{}: {e}", p.display())))?;
                serde_json::from_str(&s).map_err(|e| load_err(format!("{}: {e}", p.display())))?
            }
            None => Value::Null,
        };
        let name = if path.is_dir() {
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("scene")
                .to_string()
        } else {
            glb_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("scene")
                .to_string()
        };
        Self::from_bytes(&name, &bytes, &ex, opts)
    }

    /// Load from `.glb` bytes and parsed `extras.json` (`Value::Null` when there is none).
    pub fn from_bytes(name: &str, bytes: &[u8], ex: &Value, opts: &GltfOptions) -> Result<Self> {
        // the meshes stay where they are: a big scene in memory once, not once for each reader
        let (json, bin) = Glb::split(bytes)?;
        let bufs = if bin.is_empty() { vec![] } else { vec![bin] };
        Self::from_parts(name, json, &bufs, ex, opts)
    }

    /// Load from a glTF document in memory with its buffers, as [`kiln_io::export::parts`] makes it: a buffer without a
    /// `uri` is the one of its number, pictures with one are read from that file.
    pub fn from_parts(name: &str, root: Value, bufs: &[impl AsRef<[u8]>], ex: &Value, opts: &GltfOptions) -> Result<Self> {
        Self::with_pictures(name, root, bufs, ex, opts, None)
    }

    /// [`GltfScene::from_parts`] with the pictures in `kept`, where the caller will look for more.
    pub(crate) fn with_pictures(
        name: &str,
        mut root: Value,
        bufs: &[impl AsRef<[u8]>],
        ex: &Value,
        opts: &GltfOptions,
        kept: Option<Arc<Pictures>>,
    ) -> Result<Self> {
        // WebP images (`EXT_texture_webp`) decode with kiln-io's decoder (jolteon k60).
        jolteon_cpu::loaders::kiln_set_webp_decoder(kiln_io::webp::decode);
        jolteon_cpu::loaders::kiln_set_jpeg_decoder(kiln_io::photo::read_jpeg);
        jolteon_cpu::loaders::kiln_set_png_decoder(kiln_io::photo::read_png);
        // Jolteon's loader reads meshes and materials (and knows their extensions); this pass only needs nodes,
        // skins and animations, so required material/texture extensions must not reject the file here.
        let t = kiln_io::times::step("document");
        let doc: gltf::json::Root = serde_json::from_value(root.clone()).map_err(|e| load_err(format!("glTF: {e}")))?;
        let doc = &gltf::Document::from_json_without_validation(doc);
        drop(t);
        let get = |b: gltf::Buffer<'_>| match b.source() {
            gltf::buffer::Source::Bin => bufs.get(b.index()).map(AsRef::as_ref),
            gltf::buffer::Source::Uri(_) => None,
        };
        let mut warnings = Vec::new();

        // Hierarchy and rest pose.
        let children: Vec<Vec<usize>> = doc
            .nodes()
            .map(|n| n.children().map(|c| c.index()).collect())
            .collect();
        let graph = NodeGraph::from_children(&children);
        let mut rest_local: Vec<NodeLocal> = doc
            .nodes()
            .map(|n| match n.transform() {
                gltf::scene::Transform::Matrix { matrix } => {
                    NodeLocal::Matrix(Mat4 { cols: matrix })
                }
                gltf::scene::Transform::Decomposed {
                    translation,
                    rotation,
                    scale,
                } => NodeLocal::Trs {
                    t: translation,
                    r: rotation,
                    s: scale,
                },
            })
            .collect();

        // Animation channels (every animation plays at once, as Phase 0 did).
        let mut channels = Vec::new();
        let mut t_max = 0.0f32;
        for anim in doc.animations() {
            for ch in anim.channels() {
                let node = ch.target().node().index();
                let reader = ch.reader(get);
                let Some(inputs) = reader.read_inputs() else {
                    continue;
                };
                let times: Vec<f32> = inputs.collect();
                let Some(outputs) = reader.read_outputs() else {
                    continue;
                };
                let it = interp(ch.sampler().interpolation());
                let keys_per = if it == Interp::CubicSpline { 3 } else { 1 };
                let (target, values, quat): (Target, Vec<f32>, bool) = match outputs {
                    ReadOutputs::Translations(v) => (Target::T, v.flatten().collect(), false),
                    ReadOutputs::Rotations(v) => {
                        (Target::R, v.into_f32().flatten().collect(), true)
                    }
                    ReadOutputs::Scales(v) => (Target::S, v.flatten().collect(), false),
                    ReadOutputs::MorphTargetWeights(v) => {
                        (Target::W, v.into_f32().collect(), false)
                    }
                };
                let width = match target {
                    Target::T | Target::S => 3,
                    Target::R => 4,
                    Target::W => values.len() / (times.len() * keys_per).max(1),
                };
                if times.is_empty() || width == 0 || values.len() != times.len() * keys_per * width
                {
                    warnings.push(format!(
                        "animation channel on node {node}: bad key data, skipped"
                    ));
                    continue;
                }
                t_max = t_max.max(*times.last().unwrap_or(&0.0));
                if target != Target::W {
                    if let NodeLocal::Matrix(_) = rest_local[node] {
                        let (t, r, s) = doc
                            .nodes()
                            .nth(node)
                            .map(|n| n.transform().decomposed())
                            .unwrap_or_default();
                        rest_local[node] = NodeLocal::Trs { t, r, s };
                    }
                }
                channels.push(Channel {
                    node,
                    target,
                    track: Track {
                        times,
                        values,
                        width,
                        interp: it,
                        quat,
                    },
                });
            }
        }
        let n_nodes = rest_local.len();
        let mut moved = vec![false; n_nodes];
        let mut weights_animated = vec![false; n_nodes];
        for c in &channels {
            if c.target == Target::W {
                weights_animated[c.node] = true;
            } else {
                moved[c.node] = true;
            }
        }
        let moving = graph.with_descendants(&moved);

        // Frame-0 pose: animated area lights start where their glTF empty is.
        let yup = Mat4::yup_to_zup();
        let mut local0 = rest_local.clone();
        let mut buf = vec![0.0f32; 64];
        apply_channels(&channels, 0.0, 0.0, &mut local0, &mut Vec::new(), &mut buf);
        let mut world0 = Vec::new();
        graph.world(&local0, &mut world0);
        let node_by_name = |nm: &str| {
            doc.nodes()
                .find(|n| n.name() == Some(nm))
                .map(|n| n.index())
        };

        // Static scene through Jolteon's loader, with Phase 0 extras mapped into its glTF extras schema.
        if !ex.is_null() {
            extras::inject(&mut root, ex, &opts.extras, &|nm| {
                node_by_name(nm).map(|ni| extras::zup_translation(&world0[ni].cols))
            });
        }
        warnings.append(&mut extras::tint_glass(&mut root));
        let mut scene = Scene { kiln_no_edges: true, ..Scene::default() };
        let t = kiln_io::times::step("jolteon loader");
        let bufs: Vec<&[u8]> = bufs.iter().map(AsRef::as_ref).collect();
        let kept = kept.or_else(|| opts.pictures.clone().map(Pictures::new));
        let load = || jolteon_cpu::loaders::kiln_load_parts(&mut scene, &jval(&root), &bufs, name);
        let (_, mut map) = jolteon_cpu::loaders::kiln_with_pictures(kept.map(|k| k as _), load).map_err(load_err)?;
        drop(t);
        // Blender's glTF importer parks `occlusionTexture` in an unconnected "glTF Material Output" group, so
        // EEVEE and Cycles render without it; Jolteon would multiply it into the world light.
        for m in &mut scene.materials {
            m.textures.occlusion = None;
        }
        hide_objects(&mut scene, &mut map, ex, &node_by_name);
        warnings.append(&mut scene.warnings.clone());
        if !scene.camera_from_asset {
            let b = scene.hero_bounds(false, 0);
            scene
                .camera
                .frame_aabb(b, 0.85, 35.0, 20.0, opts.aspect.unwrap_or(16.0 / 9.0));
            warnings.push("no glTF camera: framed the scene automatically".into());
        }

        // Objects: dynamic when their node moves; deformable when skinned or morphed.
        let n_obj = scene.objects.len();
        let mut dynamic = vec![false; n_obj];
        let mut moving_objects = Vec::new();
        let mut skinned = vec![false; scene.objects.len()];
        let mut deform = DeformSpec::default();
        let mut skins: Vec<SkinPlay> = Vec::new();
        let mut skin_base: Vec<(usize, u32)> = Vec::new();
        let mut morphs: Vec<MorphSlot> = Vec::new();
        for &(oi, ni) in &map.objects {
            if !scene.objects[oi].visible {
                // Hidden (`hide_objects`): never uploaded, so it neither moves nor deforms.
                continue;
            }
            let node = doc
                .nodes()
                .nth(ni)
                .ok_or_else(|| load_err("node map out of range"))?;
            let Some(mesh) = node.mesh() else { continue };
            let prims: Vec<gltf::Primitive<'_>> = mesh
                .primitives()
                .filter(|p| {
                    p.get(&gltf::Semantic::Positions)
                        .is_some_and(|a| a.count() > 0)
                })
                .collect();
            let skin = node.skin().filter(|_| {
                prims
                    .iter()
                    .any(|p| p.get(&gltf::Semantic::Joints(0)).is_some())
            });
            let n_targets = prims
                .iter()
                .map(|p| p.morph_targets().len())
                .max()
                .unwrap_or(0);
            let defaults: Vec<f32> = {
                let mut w = node
                    .weights()
                    .or(mesh.weights())
                    .map(|w| w.to_vec())
                    .unwrap_or_default();
                w.resize(n_targets, 0.0);
                w
            };
            let morphed =
                n_targets > 0 && (weights_animated[ni] || defaults.iter().any(|&w| w != 0.0));
            if moving[ni] && skin.is_none() {
                moving_objects.push((oi as u32, ni));
            }
            dynamic[oi] = opts.dynamic_all || opts.dynamic_nodes.contains(&ni) || moving[ni] || skin.is_some() || morphed;
            skinned[oi] = skin.is_some();
            if skin.is_none() && !morphed {
                continue;
            }
            let jm = scene.meshes[scene.objects[oi].mesh_idx].clone();
            let n = jm.positions.len();
            let counted: usize = prims
                .iter()
                .map(|p| p.get(&gltf::Semantic::Positions).map_or(0, |a| a.count()))
                .sum();
            if counted != n {
                warnings.push(format!(
                    "object {oi}: vertex count {counted} != loader {n}; not deformed"
                ));
                continue;
            }
            let rest_offset = (deform.rest.len() / 3) as u32;
            for v in 0..n {
                let p = jm.positions[v];
                let nr = jm.normals.get(v).copied().unwrap_or(Vec3::ZERO);
                let tg = jm.tangents.get(v).copied().unwrap_or([0.0; 4]);
                deform.rest.push([p.x, p.y, p.z, 1.0]);
                deform.rest.push([nr.x, nr.y, nr.z, 0.0]);
                deform.rest.push(tg);
            }
            let mut joint_base = 0u32;
            if let Some(skin) = &skin {
                joint_base = match skin_base.iter().find(|(s, _)| *s == skin.index()) {
                    Some(&(_, b)) => b,
                    None => {
                        let b = deform.joint_count as u32;
                        let joints: Vec<usize> = skin.joints().map(|j| j.index()).collect();
                        let mut ibm: Vec<Mat4> = skin
                            .reader(get)
                            .read_inverse_bind_matrices()
                            .map(|it| it.map(|m| Mat4 { cols: m }).collect())
                            .unwrap_or_default();
                        ibm.resize(joints.len(), Mat4::IDENTITY);
                        deform.joint_count += joints.len();
                        skins.push(SkinPlay { joints, ibm });
                        skin_base.push((skin.index(), b));
                        b
                    }
                };
                let mut unweighted = 0usize;
                for p in &prims {
                    let r = p.reader(get);
                    let cnt = p.get(&gltf::Semantic::Positions).map_or(0, |a| a.count());
                    let j0: Vec<[u16; 4]> = r
                        .read_joints(0)
                        .map(|j| j.into_u16().collect())
                        .unwrap_or_default();
                    let w0: Vec<[f32; 4]> = r
                        .read_weights(0)
                        .map(|w| w.into_f32().collect())
                        .unwrap_or_default();
                    let j1: Vec<[u16; 4]> = r
                        .read_joints(1)
                        .map(|j| j.into_u16().collect())
                        .unwrap_or_default();
                    let w1: Vec<[f32; 4]> = r
                        .read_weights(1)
                        .map(|w| w.into_f32().collect())
                        .unwrap_or_default();
                    for v in 0..cnt {
                        let ja = j0.get(v).copied().unwrap_or([0; 4]);
                        let jb = j1.get(v).copied().unwrap_or([0; 4]);
                        let mut wa = w0.get(v).copied().unwrap_or([0.0; 4]);
                        let mut wb = w1.get(v).copied().unwrap_or([0.0; 4]);
                        let sum: f32 = wa.iter().chain(wb.iter()).sum();
                        if sum > 1e-8 {
                            wa.iter_mut().chain(wb.iter_mut()).for_each(|w| *w /= sum);
                        } else {
                            unweighted += 1;
                            wa = [1.0, 0.0, 0.0, 0.0];
                        }
                        deform.joints.push(ja.map(u32::from));
                        deform.joints.push(jb.map(u32::from));
                        deform.weights.push(wa);
                        deform.weights.push(wb);
                    }
                }
                if unweighted > 0 {
                    warnings.push(format!(
                        "object {oi}: {unweighted} vertices without skin weights bound to joint 0"
                    ));
                }
            } else {
                deform.joints.extend(std::iter::repeat_n([0u32; 4], 2 * n));
                deform
                    .weights
                    .extend(std::iter::repeat_n([0.0f32; 4], 2 * n));
            }
            let (mut morph_targets, mut morph_weight_base, mut morph_delta_base) =
                (0u32, 0u32, 0u32);
            if morphed {
                morph_targets = n_targets as u32;
                morph_weight_base = deform.morph_weight_count as u32;
                morph_delta_base = (deform.morph_deltas.len() / 3) as u32;
                for t in 0..n_targets {
                    for p in &prims {
                        let cnt = p.get(&gltf::Semantic::Positions).map_or(0, |a| a.count());
                        let target = p.reader(get).read_morph_targets().nth(t);
                        let (dp, dn, dt): (Vec3s, Vec3s, Vec3s) = match target {
                            Some((a, b, c)) => (
                                a.map(|x| x.collect()).unwrap_or_default(),
                                b.map(|x| x.collect()).unwrap_or_default(),
                                c.map(|x| x.collect()).unwrap_or_default(),
                            ),
                            None => (Vec::new(), Vec::new(), Vec::new()),
                        };
                        for v in 0..cnt {
                            let a = dp.get(v).copied().unwrap_or([0.0; 3]);
                            let b = dn.get(v).copied().unwrap_or([0.0; 3]);
                            let c = dt.get(v).copied().unwrap_or([0.0; 3]);
                            deform.morph_deltas.push([a[0], a[1], a[2], 0.0]);
                            deform.morph_deltas.push([b[0], b[1], b[2], 0.0]);
                            deform.morph_deltas.push([c[0], c[1], c[2], 0.0]);
                        }
                    }
                }
                deform.morph_weight_count += n_targets;
                morphs.push(MorphSlot {
                    node: ni,
                    count: n_targets,
                    defaults,
                });
            }
            if skin.is_some() {
                // Skinning writes glTF world-space vertices; the instance only converts Y-up to Z-up.
                scene.objects[oi].set_transform(yup);
            }
            deform.meshes.push(DeformMesh {
                object: oi,
                rest_offset,
                joint_base,
                skinned: skin.is_some(),
                morph_targets,
                morph_weight_base,
                morph_delta_base,
            });
        }

        // Camera and lights driven by moving nodes (all bindings are kept for edits).
        let camera_all = map.camera.map(|ni| (ni, scene.camera));
        let lights_all: Vec<(u32, usize)> =
            map.lights.iter().map(|&(li, ni)| (li as u32, ni)).collect();
        let object_nodes = map.objects.clone();
        let camera = map
            .camera
            .filter(|&ni| moving[ni])
            .map(|ni| (ni, scene.camera));
        let dof = ex
            .get("camera")
            .and_then(|c| c.get("dof"))
            .cloned()
            .unwrap_or(Value::Null);
        let focus = dof
            .get("focus_distance_per_frame")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty())
            .map(|_| (dof.clone(), ex.clone()));
        let lights: Vec<(u32, usize)> = map
            .lights
            .iter()
            .filter(|&&(_, ni)| moving[ni])
            .map(|&(li, ni)| (li as u32, ni))
            .collect();
        let mut rest = Vec::new();
        graph.world(&rest_local, &mut rest);
        let mut area = Vec::new();
        let mut area_all = Vec::new();
        for a in ex
            .get("area_lights")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let animated = a
                .get("animated")
                .is_some_and(|x| !x.is_null() && x != &Value::Bool(false));
            let Some(nm) = a.get("name").and_then(Value::as_str) else {
                continue;
            };
            if let (Some(ni), Some(li)) = (
                node_by_name(nm),
                scene.lights.iter().position(|l| l.name == nm),
            ) {
                if animated || moving[ni] {
                    area.push(area_all.len());
                }
                area_all.push(AreaNode::new(li as u32, ni, &scene.lights[li], &(yup * rest[ni])));
            }
        }

        let fps = opts
            .fps
            .or_else(|| {
                ex.get("render")
                    .and_then(|r| r.get("fps"))
                    .and_then(Value::as_f64)
            })
            .unwrap_or(30.0);
        let (start, end) = match ex
            .get("render")
            .and_then(|r| r.get("frames"))
            .and_then(Value::as_array)
        {
            Some(f) if f.len() == 2 => (f[0].as_i64().unwrap_or(0), f[1].as_i64().unwrap_or(0)),
            _ => (0, (t_max as f64 * fps).round() as i64),
        };
        let mut snap = SceneSnapshot {
            name: name.to_string(),
            scene,
            dynamic,
            deform,
            timeline: Timeline { fps, start, end },
            warnings,
        };
        let mask = snap.deform_mask();
        let copies = crate::vary::attach(&mut snap.scene, &mask, &[]);
        let node_weights = morphs.iter().map(|m| m.defaults.clone()).collect();
        Ok(Self {
            snap,
            graph,
            local: rest_local.clone(),
            rest_local,
            world: Vec::new(),
            channels,
            moving_objects,
            skins,
            morphs,
            node_weights,
            camera,
            focus,
            lights,
            area,
            scratch: buf,
            yup,
            object_nodes,
            copies,
            skinned,
            camera_all,
            lights_all,
            area_all,
        })
    }

    /// Whether fast mode traces refracted rays (`kiln_ir::Scene::traces_glass`).
    pub(crate) fn trace_glass(&mut self, on: bool) {
        self.snap.scene.kiln_refraction = on;
    }

    pub(crate) fn attach_graphs(&mut self, mats: &[kiln_ir::Material], assets: &kiln_io::glb::Assets, kept: &Pictures) {
        let s = &mut self.snap;
        crate::matgraph::attach(mats, assets, &mut s.scene, &mut s.warnings, kept);
    }

    /// Every `(scene object, glTF node)` pair.
    pub fn object_nodes(&self) -> &[(usize, usize)] {
        &self.object_nodes
    }

    /// World matrix of glTF node `ni` at the time last sampled.
    pub(crate) fn node_world(&self, ni: usize) -> Option<Mat4> {
        self.world.get(ni).map(|m| self.yup * *m)
    }

    /// `mat vary=` again, for a scene that knows what its objects are.
    pub(crate) fn number(&mut self, things: &[crate::vary::Thing]) {
        let mask = self.snap.deform_mask();
        self.copies = crate::vary::attach(&mut self.snap.scene, &mask, things);
    }

    /// Copies that an edit moved get the number of the place where they stand now, as in a scene loaded with the edit.
    /// Returns those whose `kiln_vary` is another one now.
    pub(crate) fn number_moved(&mut self) -> Vec<(usize, u32)> {
        if self.copies.is_empty() {
            return vec![];
        }
        let mut rest = Vec::new();
        self.graph.world(&self.rest_local, &mut rest);
        let node: HashMap<usize, usize> = self.object_nodes.iter().copied().collect();
        let mut new = vec![];
        for &(oi, far) in &self.copies {
            let Some(&ni) = node.get(&oi).filter(|_| !self.skinned[oi]) else {
                continue;
            };
            let o = &mut self.snap.scene.objects[oi];
            let code = crate::vary::code_at(o, &(self.yup * rest[ni]), far);
            if code != o.kiln_vary {
                o.kiln_vary = code;
                new.push((oi, code));
            }
        }
        new
    }

    /// glTF node of the camera that became the render camera.
    pub fn camera_node(&self) -> Option<usize> {
        self.camera_all.map(|(ni, _)| ni)
    }

    /// The lights and the camera as they were read. `t` is another scene with the same nodes.
    pub(crate) fn same_look(&self, t: &GltfScene) -> bool {
        let (a, b) = (&self.snap.scene.lights, &t.snap.scene.lights);
        // the renderer's numbers have no equality; printed they are the same only when every bit is
        a.len() == b.len()
            && a.iter().zip(b).all(|(a, b)| format!("{a:?}") == format!("{:?}", like(b, a)))
            && format!("{:?}", self.camera_all) == format!("{:?}", t.camera_all)
            // and they hang on the same nodes
            && self.lights_all == t.lights_all
            && self.area_all.iter().map(|a| a.node).eq(t.area_all.iter().map(|a| a.node))
    }

    /// The lights and the camera hang on node `at[n]` instead of node `n`: those of a scene with some of the nodes of another.
    pub(crate) fn renumber(&mut self, at: &[usize]) {
        let cams = [&mut self.camera, &mut self.camera_all].into_iter().flatten().map(|c| &mut c.0);
        let lights = self.lights.iter_mut().chain(&mut self.lights_all).map(|l| &mut l.1);
        for n in cams.chain(lights).chain(self.area_all.iter_mut().map(|a| &mut a.node)) {
            *n = at.get(*n).copied().unwrap_or(*n);
        }
    }

    /// Take the lights and the camera of `t`, which has the same nodes and as many lights.
    pub(crate) fn take_look(&mut self, t: GltfScene) {
        for (a, b) in self.snap.scene.lights.iter_mut().zip(&t.snap.scene.lights) {
            *a = like(b, a);
        }
        if t.camera_all.is_some() {
            self.snap.scene.camera = t.snap.scene.camera;
        }
        // a camera that an edit moved is part of every frame from then on (`set_node_local`), so that it comes back after other eyes
        let eye = t.camera.or_else(|| self.camera.and(t.camera_all));
        (self.camera, self.camera_all, self.focus) = (eye, t.camera_all, t.focus);
        (self.lights, self.lights_all) = (t.lights, t.lights_all);
        (self.area, self.area_all) = (t.area, t.area_all);
    }

    /// Rest (un-animated) local transform of a node.
    pub fn rest_local(&self, node: usize) -> Option<NodeLocal> {
        self.rest_local.get(node).copied()
    }

    /// Replace a node's rest transform (an edit). From the next `sample` on, the node and its subtree play from
    /// the new transform (animation channels still override the components they animate). Fails without
    /// changing anything when a mesh object in the subtree is static (coalesced) or skinned; returns how many
    /// objects, lights and cameras the edit moves.
    pub fn set_node_local(&mut self, node: usize, local: NodeLocal) -> Result<usize> {
        let n = self.rest_local.len();
        if node >= n {
            return Err(input_err(format!("node {node} out of range ({n} nodes)")));
        }
        let mut mark = vec![false; n];
        mark[node] = true;
        let sub = self.graph.with_descendants(&mark);
        let objs: Vec<(usize, usize)> = self
            .object_nodes
            .iter()
            .copied()
            // hidden objects are not uploaded: nothing to move (unhiding one re-uploads the shot)
            .filter(|&(oi, ni)| sub[ni] && self.snap.scene.objects[oi].visible)
            .collect();
        if let Some(&(oi, _)) = objs
            .iter()
            .find(|&&(oi, _)| !self.snap.dynamic[oi] || self.skinned[oi])
        {
            return Err(input_err(format!(
                "object {} under node {node} is {} and cannot move in place",
                self.snap.scene.objects[oi].name,
                if self.skinned[oi] {
                    "skinned"
                } else {
                    "static"
                }
            )));
        }
        self.rest_local[node] = local;
        let mut moved = 0;
        for (oi, ni) in objs {
            if !self.moving_objects.iter().any(|&(o, _)| o as usize == oi) {
                self.moving_objects.push((oi as u32, ni));
            }
            moved += 1;
        }
        if let Some((ni, base)) = self.camera_all.filter(|&(ni, _)| sub[ni]) {
            if self.camera.is_none() {
                self.camera = Some((ni, base));
            }
            moved += 1;
        }
        for &(li, ni) in self.lights_all.iter().filter(|&&(_, ni)| sub[ni]) {
            if !self.lights.contains(&(li, ni)) {
                self.lights.push((li, ni));
            }
            moved += 1;
        }
        for k in (0..self.area_all.len()).filter(|&k| sub[self.area_all[k].node]) {
            if !self.area.contains(&k) {
                self.area.push(k);
            }
            moved += 1;
        }
        Ok(moved)
    }

    /// Objects whose transform is animated (excludes skinned meshes, which deform instead).
    pub fn moving_objects(&self) -> usize {
        self.moving_objects.len()
    }

    /// Number of animation channels played back.
    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }
}

/// Light `b` with what `a` has from the things of the scene: whom it is for, and the group it casts shadows with.
fn like(b: &jolteon_ir::Light, a: &jolteon_ir::Light) -> jolteon_ir::Light {
    jolteon_ir::Light { only: a.only, shadow_group: a.shadow_group, ..b.clone() }
}

/// Objects hidden in renders (extras `hidden_in_scene`: kiln-io writes `obj ... hide=true`, Blender's
/// `hide_render`). Their meshes stay in the snapshot with `visible = false`, so the upload skips them (no BLAS, no
/// camera, shadow or GI rays, no mesh light); their lights are dropped. As in Blender, a hidden parent does not
/// hide its children.
fn hide_objects(
    scene: &mut Scene,
    map: &mut jolteon_cpu::loaders::GltfNodeMap,
    ex: &Value,
    node_by_name: &dyn Fn(&str) -> Option<usize>,
) {
    let names: Vec<&str> = ex
        .get("hidden_in_scene")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if names.is_empty() {
        return;
    }
    let nodes: HashSet<usize> = names.iter().filter_map(|n| node_by_name(n)).collect();
    for &(oi, ni) in &map.objects {
        if nodes.contains(&ni) {
            scene.objects[oi].visible = false;
        }
    }
    let gone: Vec<bool> = (0..scene.lights.len())
        .map(|li| {
            names.contains(&scene.lights[li].name.as_str())
                || map
                    .lights
                    .iter()
                    .any(|&(l, ni)| l == li && nodes.contains(&ni))
        })
        .collect();
    if gone.iter().any(|&g| g) {
        let mut new_index = vec![usize::MAX; gone.len()];
        let mut n = 0;
        for (li, &g) in gone.iter().enumerate() {
            if !g {
                new_index[li] = n;
                n += 1;
            }
        }
        let mut li = 0;
        scene.lights.retain(|_| {
            li += 1;
            !gone[li - 1]
        });
        map.lights.retain(|&(l, _)| !gone[l]);
        for (l, _) in &mut map.lights {
            *l = new_index[*l];
        }
    }
}

/// Sample every channel at `t` (constant keys at `held`) into node locals (TRS) and per-morph-slot weights.
fn apply_channels(
    channels: &[Channel],
    t: f32,
    held: f32,
    local: &mut [NodeLocal],
    weights: &mut Vec<(usize, Vec<f32>)>,
    buf: &mut Vec<f32>,
) {
    for c in channels {
        if buf.len() < c.track.width {
            buf.resize(c.track.width, 0.0);
        }
        c.track.sample(if c.track.interp == Interp::Step { held } else { t }, buf);
        match (&mut local[c.node], c.target) {
            (NodeLocal::Trs { t, .. }, Target::T) => t.copy_from_slice(&buf[..3]),
            (NodeLocal::Trs { r, .. }, Target::R) => r.copy_from_slice(&buf[..4]),
            (NodeLocal::Trs { s, .. }, Target::S) => s.copy_from_slice(&buf[..3]),
            (_, Target::W) => weights.push((c.node, buf[..c.track.width].to_vec())),
            _ => {}
        }
    }
}

impl SceneSource for GltfScene {
    fn snapshot(&self) -> &SceneSnapshot {
        &self.snap
    }

    fn sample(&mut self, t: f64, out: &mut FrameDeltas) {
        self.sample_shutter(t, t, out);
    }

    fn sample_shutter(&mut self, centre: f64, t: f64, out: &mut FrameDeltas) {
        let t = t as f32;
        self.local.clone_from(&self.rest_local);
        let mut w_anim = Vec::new();
        apply_channels(
            &self.channels,
            t,
            centre as f32,
            &mut self.local,
            &mut w_anim,
            &mut self.scratch,
        );
        self.graph.world(&self.local, &mut self.world);
        for &(oi, ni) in &self.moving_objects {
            out.transforms.push((oi, self.yup * self.world[ni]));
        }
        for s in &self.skins {
            for (j, &jn) in s.joints.iter().enumerate() {
                let m = self.world[jn] * s.ibm[j];
                out.joint_rows.extend_from_slice(&affine_rows(&m));
            }
        }
        if !self.morphs.is_empty() {
            for (k, m) in self.morphs.iter().enumerate() {
                let w = &mut self.node_weights[k];
                w.clone_from(&m.defaults);
                if let Some((_, aw)) = w_anim.iter().rev().find(|(n, _)| *n == m.node) {
                    for (dst, src) in w.iter_mut().zip(aw) {
                        *dst = *src;
                    }
                }
                w.resize(m.count, 0.0);
                out.morph_weights.extend_from_slice(w);
            }
        }
        if let Some((ni, base)) = &self.camera {
            let m = self.yup * self.world[*ni];
            let pos = m.transform_point(Vec3::ZERO);
            let fwd = m.transform_vector(Vec3::new(0.0, 0.0, -1.0)).normalize();
            let up = m.transform_vector(Vec3::new(0.0, 1.0, 0.0)).normalize();
            let mut cam = *base;
            cam.pos = pos;
            cam.target = pos + fwd * 5.0;
            cam.up = if up.len_sq() > 1e-4 { up } else { Vec3::Z };
            out.camera = Some(cam);
        }
        if let Some((dof, ex)) = &self.focus {
            let frame = (centre * self.snap.timeline.fps).round() as i64;
            let mut cam = out.camera.unwrap_or(self.snap.scene.camera);
            cam.focus_distance = extras::focus_at(dof, ex, frame) as f32;
            out.camera = Some(cam);
        }
        for &(li, ni) in &self.lights {
            let l = &self.snap.scene.lights[li as usize];
            let m = self.yup * self.world[ni];
            out.lights.push((
                li,
                LightState {
                    pos: m.transform_point(Vec3::ZERO),
                    dir: m.transform_vector(Vec3::new(0.0, 0.0, -1.0)).normalize(),
                    ..LightState::of(l)
                },
            ));
        }
        for a in self.area.iter().map(|&k| &self.area_all[k]) {
            let l = &self.snap.scene.lights[a.light as usize];
            out.lights.push((a.light, a.at(l, &(self.yup * self.world[a.node]))));
        }
    }
}

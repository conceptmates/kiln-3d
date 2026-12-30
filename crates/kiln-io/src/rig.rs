//! Rigs (`bone` / `pose` / `ik` / `con` lines, kiln-rig) for the native renderer, the camera solver and the oracles:
//! at a frame, every armature is posed (rest-time `pose` lines, bone keys, IK, constraints), meshes
//! with `armature=` are skinned into inline meshes (clothes that were simulated on them lie as they lay then),
//! bone-parented objects move under the armature,
//! and object constraints set their owners' transforms. The result is plain IR.
use kiln_ir::math::{self, Mat4};
use kiln_ir::{Id, Mesh, MeshData, MeshInst, MeshSrc, ObjKind, Object, Scene, Transform};
use kiln_rig::bmath::{self as bm, M4, V3};
use kiln_rig::{Channel, Rot};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The scene uses rig lines, `armature=`, `bone=` or object constraints.
pub fn has_rig(s: &Scene) -> bool {
    s.objects.iter().any(|o| {
        !o.rig.is_empty() || !o.cons.is_empty() || o.armature.is_some() || o.parent_bone.is_some()
    })
}

/// The lowered scene changes with the frame: bone keys, IK / constraint targets that may move,
/// object constraints, an animated armature or target, or clothes that were simulated.
pub fn animated(s: &Scene) -> bool {
    s.objects.iter().any(|o| {
        !o.cons.is_empty()
            || o.worn.is_some()
            || o.rig.iter().any(|l| {
                l.starts_with("ik ")
                    || l.starts_with("con ")
                    || (l.starts_with("pose ") && l.contains(" frame="))
            })
    }) || !s.clips.is_empty() && has_rig(s)
}

/// kiln-ir (row-major f64) to kiln-rig (Blender column-major f32).
pub fn to_rig(m: &Mat4) -> M4 {
    let mut r = [[0f32; 4]; 4];
    for c in 0..4 {
        for (rr, row) in m.iter().enumerate() {
            r[c][rr] = row[c] as f32;
        }
    }
    r
}

/// kiln-rig to kiln-ir.
pub fn to_ir(m: &M4) -> Mat4 {
    let mut r = [[0f64; 4]; 4];
    for (c, col) in m.iter().enumerate() {
        for rr in 0..4 {
            r[rr][c] = col[rr] as f64;
        }
    }
    r
}

/// A matrix as a transform (Euler XYZ).
pub fn transform_of(m: &Mat4) -> Transform {
    let (t, q, s) = math::mat4_decompose(m);
    let e = math::quat_to_euler(q);
    let f = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32];
    Transform {
        pos: f(t),
        rot: f(e),
        scale: f(s),
    }
}

pub use kiln_lang::rig::{keys, Key};

fn seg<T: Copy>(ks: &[(f32, bool, T)], f: f32) -> Option<(T, T, f32)> {
    let first = ks.first()?;
    if f <= first.0 || ks.len() == 1 {
        return Some((first.2, first.2, 0.0));
    }
    let last = ks.last()?;
    if f >= last.0 {
        return Some((last.2, last.2, 0.0));
    }
    let i = ks.windows(2).position(|w| f >= w[0].0 && f < w[1].0)?;
    let (a, b) = (ks[i], ks[i + 1]);
    if a.1 {
        return Some((a.2, a.2, 0.0));
    }
    Some((a.2, b.2, (f - a.0) / (b.0 - a.0)))
}

fn lerp_rot(a: Rot, b: Rot, t: f32) -> Rot {
    match (a, b) {
        (Rot::Euler(x, o), Rot::Euler(y, _)) => Rot::Euler(bm::lerp(x, y, t), o),
        (Rot::Quat(x), Rot::Quat(y)) => {
            let d: f32 = (0..4).map(|i| x[i] * y[i]).sum();
            let s = if d < 0.0 { -1.0 } else { 1.0 };
            let q = [0, 1, 2, 3].map(|i| x[i] + (s * y[i] - x[i]) * t);
            Rot::Quat(bm::quat_normalize(q))
        }
        (Rot::AxisAngle(x, p), Rot::AxisAngle(y, q)) => {
            Rot::AxisAngle(bm::lerp(x, y, t), p + (q - p) * t)
        }
        _ if t < 0.5 => a,
        _ => b,
    }
}

/// A bone channel at `frame`: `base` (the rest-time pose) with its keyed components interpolated
/// (linear, or held after a `step` key), as Blender's F-curves do per component.
pub fn channel_at(base: Channel, ks: &[Key], frame: f32) -> Channel {
    let mut c = base;
    let loc: Vec<(f32, bool, V3)> = ks
        .iter()
        .filter_map(|k| Some((k.frame, k.step, k.loc?)))
        .collect();
    if let Some((a, b, t)) = seg(&loc, frame) {
        c.loc = bm::lerp(a, b, t);
    }
    let rot: Vec<(f32, bool, Rot)> = ks
        .iter()
        .filter_map(|k| Some((k.frame, k.step, k.rot?)))
        .collect();
    if let Some((a, b, t)) = seg(&rot, frame) {
        c.rot = lerp_rot(a, b, t);
    }
    let sc: Vec<(f32, bool, V3)> = ks
        .iter()
        .filter_map(|k| Some((k.frame, k.step, k.scale?)))
        .collect();
    if let Some((a, b, t)) = seg(&sc, frame) {
        c.scale = bm::lerp(a, b, t);
    }
    c
}

/// An armature posed at a frame.
pub struct Posed {
    pub rig: kiln_rig::Rig,
    pub chans: Vec<Channel>,
    pub pose: kiln_rig::Pose,
    /// Armature object world matrix (kiln-rig layout).
    pub world: M4,
}

impl Posed {
    /// World-space head and tail of bone `i`.
    pub fn bone_world(&self, i: usize) -> (V3, V3) {
        (
            bm::xform(&self.world, self.pose.head[i]),
            bm::xform(&self.world, self.pose.tail[i]),
        )
    }
}

/// The lines of an armature, read: its bones and rest pose, and its bone keys.
type Read = (kiln_rig::RigDoc, HashMap<String, Vec<Key>>);

/// Reads the lines of an armature. The last few stay read: a film poses the same thousand lines at every frame.
fn read(lines: &[String]) -> kiln_rig::Result<Rc<Read>> {
    const KEPT: usize = 8;
    thread_local!(static LAST: RefCell<Vec<(Vec<String>, Rc<Read>)>> = const { RefCell::new(vec![]) });
    if let Some(r) = LAST.with_borrow(|l| l.iter().find(|x| x.0 == lines).map(|x| x.1.clone())) {
        return Ok(r);
    }
    let r = Rc::new((kiln_lang::rig::doc(lines)?, keys(lines)));
    LAST.with_borrow_mut(|l| {
        if l.len() >= KEPT {
            l.remove(0);
        }
        l.push((lines.to_vec(), r.clone()));
    });
    Ok(r)
}

/// Pose armature `arm` at `frame`; `worlds` = object world matrices at that frame.
pub fn pose_arm(
    s: &Scene,
    worlds: &HashMap<Id, Mat4>,
    arm: &Object,
    frame: f32,
) -> kiln_rig::Result<Posed> {
    let lines = read(&arm.rig)?;
    let (doc, keyed) = &*lines;
    let names: Vec<&str> = s.objects.iter().map(|o| o.name.as_str()).collect();
    let (rig, mut chans) = doc.build(&names)?;
    for (b, k) in keyed {
        if let Some(i) = rig.arm.find(b) {
            chans[i] = channel_at(chans[i], k, frame);
        }
    }
    let w = |id: Id| to_rig(worlds.get(&id).unwrap_or(&math::IDENTITY));
    let objw: Vec<M4> = s.objects.iter().map(|o| w(o.id)).collect();
    let world = w(arm.id);
    let pose = rig.evaluate(&chans, &world, &objw)?;
    Ok(Posed {
        rig,
        chans,
        pose,
        world,
    })
}

/// Every armature of `s` posed at `frame`, by object id; failures as `(armature, message)`.
pub fn pose_all(
    s: &Scene,
    worlds: &HashMap<Id, Mat4>,
    frame: f32,
) -> (HashMap<Id, Posed>, Vec<String>) {
    let mut out = HashMap::new();
    let mut warn = vec![];
    for o in s.objects.iter().filter(|o| !o.rig.is_empty()) {
        match pose_arm(s, worlds, o, frame) {
            Ok(p) => {
                out.insert(o.id, p);
            }
            Err(e) => warn.push(format!("rig {}: {e}", o.name)),
        }
    }
    (out, warn)
}

/// Rest mesh data of skinned meshes (object-local, with joint names), loaded once per object.
#[derive(Default)]
pub struct RigCache {
    dir: PathBuf,
    assets: Option<crate::glb::Assets>,
    #[allow(clippy::type_complexity)]
    meshes: HashMap<Id, (MeshSrc, Mat4, Option<(MeshData, Vec<String>)>)>,
}

fn flat(c: [[f32; 4]; 4]) -> [f32; 16] {
    std::array::from_fn(|i| c[i / 4][i % 4])
}

/// glTF skinned positions are in bind space (the mesh node's transform is ignored): the
/// bind-to-world matrix (Z-up) of node `node`'s skin, from its first joint's rest world · IBM.
fn bind_to_world(a: &crate::glb::Asset, node: usize) -> Option<Mat4> {
    let doc = &a.doc;
    let sk = doc.nodes().nth(node)?.skin()?;
    let j = sk.joints().next()?;
    let ibm = sk
        .reader(|b| a.buffers.get(b.index()).map(|v| v.as_slice()))
        .read_inverse_bind_matrices()
        .and_then(|mut it| it.next())
        .map(|c| crate::conv::mat_g2b(&flat(c)))
        .unwrap_or(math::IDENTITY);
    let mut parent = vec![None; doc.nodes().count()];
    for n in doc.nodes() {
        for c in n.children() {
            parent[c.index()] = Some(n.index());
        }
    }
    let mut w = math::IDENTITY;
    let mut cur = Some(j.index());
    while let Some(i) = cur {
        let l = crate::conv::mat_g2b(&flat(doc.nodes().nth(i)?.transform().matrix()));
        w = math::mat4_mul(&l, &w);
        cur = parent[i];
    }
    Some(math::mat4_mul(&w, &ibm))
}

impl RigCache {
    /// Rest mesh of object `o` in its local space, and the skin's joint names (the glTF node's
    /// skin, else the object's `skin=` joints). `rest` = the object's world matrix at rest.
    pub fn mesh(
        &mut self,
        s: &Scene,
        dir: &Path,
        o: &Object,
        rest: &Mat4,
    ) -> Option<(MeshData, Vec<String>)> {
        let ObjKind::Mesh(mi) = &o.kind else {
            return None;
        };
        let m = s.meshes.iter().find(|m| m.id == mi.mesh)?;
        if self.dir != dir || self.assets.is_none() {
            self.dir = dir.to_path_buf();
            self.assets = Some(crate::glb::Assets::new(dir));
            self.meshes.clear();
        }
        if let Some((src, w, v)) = self.meshes.get(&o.id) {
            if *src == m.src && w == rest {
                return v.clone();
            }
        }
        let a = self.assets.as_mut()?;
        // joint names an edit with `bind` wrote
        let xn: Vec<String> = m
            .extras
            .get("kiln_joints")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let v = match &m.src {
            MeshSrc::Ref(r) => crate::load::mesh_data(a, r).ok().map(|mut d| {
                let joints = |sk: gltf::Skin| -> Vec<String> { sk.joints().map(|j| j.name().unwrap_or("").to_string()).collect() };
                // the joints of a mesh that is named by itself, not by its node: those of the node that shows it
                let mut shown = vec![];
                let (mut names, bind) = match a.get(&r.file) {
                    Ok(asset) => match crate::glb::resolve(&asset.doc, &r.frag) {
                        Ok(crate::glb::Frag::Node(i)) => (asset.doc.nodes().nth(i).and_then(|n| n.skin()).map(joints).unwrap_or_default(), bind_to_world(asset, i)),
                        Ok(crate::glb::Frag::Mesh(i)) => {
                            let node = asset.doc.nodes().find(|n| n.skin().is_some() && n.mesh().is_some_and(|m| m.index() == i));
                            shown = node.and_then(|n| n.skin()).map(joints).unwrap_or_default();
                            (vec![], None)
                        }
                        _ => (vec![], None),
                    },
                    Err(_) => (vec![], None),
                };
                if names.is_empty() {
                    names = xn.clone();
                }
                if names.is_empty() {
                    if let Some(k) = mi.skin.and_then(|k| s.skins.iter().find(|x| x.id == k)) {
                        names = k
                            .joints
                            .iter()
                            .filter_map(|j| s.object(*j))
                            .map(|o| o.name.clone())
                            .collect();
                    }
                }
                if names.is_empty() {
                    names = shown;
                }
                if let Some(b) = bind {
                    let to_local = to_rig(&math::mat4_mul(
                        &math::mat4_affine_inverse(rest).unwrap_or(math::IDENTITY),
                        &b,
                    ));
                    for p in &mut d.prims {
                        for v in &mut p.positions {
                            *v = bm::xform(&to_local, *v);
                        }
                        for n in &mut p.normals {
                            *n = bm::norm(bm::xform_dir(&to_local, *n));
                        }
                        for t in &mut p.targets {
                            for v in t.positions.iter_mut().chain(&mut t.normals) {
                                *v = bm::xform_dir(&to_local, *v);
                            }
                        }
                    }
                }
                (d, names)
            }),
            MeshSrc::Inline(d) => Some(((**d).clone(), xn)),
            MeshSrc::Prim(p) => Some((crate::prim::build(p), xn)),
        };
        self.meshes.insert(o.id, (m.src.clone(), *rest, v.clone()));
        v
    }
}

/// Skin `data` (mesh space) by `p`; `t2a` = mesh-to-armature matrix; `map[j]` = bone of joint j.
fn skin(data: &mut MeshData, p: &Posed, t2a: &M4, map: &[Option<u32>]) {
    let a2t = bm::inv4(t2a);
    for pr in &mut data.prims {
        let weights: kiln_rig::Weights = (0..pr.positions.len())
            .map(|v| {
                let (j, w) = (pr.joints.get(v), pr.weights.get(v));
                match (j, w) {
                    (Some(j), Some(w)) => (0..4)
                        .filter(|&k| w[k] > 0.0)
                        .filter_map(|k| Some((map.get(j[k] as usize).copied().flatten()?, w[k])))
                        .collect(),
                    _ => vec![],
                }
            })
            .collect();
        pr.positions = kiln_rig::armature_deform(&pr.positions, &weights, &p.pose, t2a);
        // normals: the weight-blended deform rotation, as GPU skinning does
        for (v, n) in pr.normals.iter_mut().enumerate() {
            let ws = &weights[v];
            let tot: f32 = ws.iter().map(|x| x.1).sum();
            if tot <= 1e-4 {
                continue;
            }
            let na = bm::xform_dir(t2a, *n);
            let mut acc = [0f32; 3];
            for &(b, w) in ws {
                if let Some(d) = p.pose.deform.get(b as usize) {
                    acc = bm::add(acc, bm::scale(bm::xform_dir(d, na), w / tot));
                }
            }
            *n = bm::norm(bm::xform_dir(&a2t, acc));
        }
        pr.tangents.clear();
        pr.joints.clear();
        pr.weights.clear();
    }
}

/// The points of `data`, one primitive after the other, where a simulation has them (object space), and their normals.
fn wear(data: &mut MeshData, at: &[([f32; 3], [f32; 3])]) {
    let mut at = at.iter();
    for pr in &mut data.prims {
        let n = pr.normals.len();
        for (i, (v, (p, m))) in pr.positions.iter_mut().zip(&mut at).enumerate() {
            *v = *p;
            if i < n {
                pr.normals[i] = *m;
            }
        }
        pr.tangents.clear();
        pr.joints.clear();
        pr.weights.clear();
    }
}

/// Shape keys before skinning (Blender order): `w` per target.
pub(crate) fn morph(data: &mut MeshData, w: &[f32]) {
    for pr in &mut data.prims {
        let targets = std::mem::take(&mut pr.targets);
        push(&mut pr.positions, &targets, w);
    }
}

fn push(at: &mut [[f32; 3]], targets: &[kiln_ir::MorphData], w: &[f32]) {
    for (m, k) in targets.iter().zip(w).filter(|x| *x.1 != 0.0) {
        for (p, d) in at.iter_mut().zip(&m.positions) {
            *p = bm::add(*p, bm::scale(*d, *k));
        }
    }
}

/// `data` with its shape keys at `w`, only what a skin moves and rays meet: points, triangles, joints. A baked sea has a key
/// for every frame, and a copy of the whole mesh had them all.
pub(crate) fn morphed(data: &MeshData, w: &[f32]) -> MeshData {
    let one = |p: &kiln_ir::PrimData| {
        let mut at = p.positions.clone();
        push(&mut at, &p.targets, w);
        kiln_ir::PrimData {
            mode: p.mode,
            positions: at,
            indices: p.indices.clone(),
            joints: p.joints.clone(),
            weights: p.weights.clone(),
            ..Default::default()
        }
    };
    MeshData { prims: data.prims.iter().map(one).collect() }
}

/// Constraint stack of an object's `con` lines, with target matrices (world).
fn con_stack(
    s: &Scene,
    o: &Object,
    worlds: &HashMap<Id, Mat4>,
    posed: &HashMap<Id, Posed>,
) -> Result<Vec<(kiln_rig::ConKind, M4, f32)>, String> {
    let mut st = vec![];
    for c in &o.cons {
        let mut d = kiln_rig::RigDoc::default();
        d.parse_line(&format!("con _ {c}"), 1).map_err(|e| e.msg)?;
        let cd = d.cons.pop().ok_or("empty con")?;
        let by_name = |n: &str| s.objects.iter().find(|x| x.name == n);
        let m = if let Some(t) = by_name(&cd.target) {
            to_rig(worlds.get(&t.id).unwrap_or(&math::IDENTITY))
        } else if let Some((a, b)) = kiln_lang::rig::split(&cd.target, |n| by_name(n).is_some()) {
            let arm = by_name(a).unwrap();
            let p = posed.get(&arm.id).ok_or(format!("rig {a} did not pose"))?;
            let i = p.rig.arm.find(b).ok_or(format!("no bone {b} in {a}"))?;
            let mut m = bm::mul4(&p.world, &p.pose.pose_mat[i]);
            let (h, t) = p.bone_world(i);
            bm::set_col3(&mut m, 3, bm::lerp(h, t, cd.head_tail));
            m
        } else {
            return Err(format!("no target '{}'", cd.target));
        };
        st.push((cd.kind, m, cd.influence));
    }
    Ok(st)
}

/// The scene's animation at one frame, before its rigs.
pub struct Moving<'a> {
    /// World matrices of all objects.
    pub worlds: HashMap<Id, Mat4>,
    /// Shape key weights of an object that keys them.
    pub morph: &'a dyn Fn(Id) -> Option<Vec<f32>>,
    /// The object has keys.
    pub keyed: &'a dyn Fn(Id) -> bool,
}

/// `s` at `frame` with its rigs evaluated; warnings for what could not be (named, not fatal).
pub fn lowered<'a>(
    s: &'a Scene,
    dir: &Path,
    at: &Moving,
    frame: f32,
    cache: &mut RigCache,
) -> (Cow<'a, Scene>, Vec<String>) {
    if !has_rig(s) {
        return (Cow::Borrowed(s), vec![]);
    }
    let worlds = &at.worlds;
    let (posed, mut warn) = pose_all(s, worlds, frame);
    let mut out = s.clone();
    let rest_w = s.world_matrices();
    // skinned meshes
    for oi in 0..s.objects.len() {
        let o = &s.objects[oi];
        let (Some(a), ObjKind::Mesh(mi)) = (o.armature, &o.kind) else {
            continue;
        };
        let Some(p) = posed.get(&a) else { continue };
        let Some(mesh) = s.meshes.iter().find(|m| m.id == mi.mesh) else {
            continue;
        };
        let rest = rest_w.get(&o.id).copied().unwrap_or(math::IDENTITY);
        let Some((mut data, names)) = cache.mesh(s, dir, o, &rest) else {
            warn.push(format!("{}: mesh {} did not load", o.name, mesh.name));
            continue;
        };
        if data.prims.iter().all(|p| p.weights.is_empty()) {
            warn.push(format!(
                "{}: armature set but mesh {} has no skin weights",
                o.name, mesh.name
            ));
            continue;
        }
        let map: Vec<Option<u32>> = names
            .iter()
            .map(|n| p.rig.arm.find(n).map(|i| i as u32))
            .collect();
        if map.iter().all(|m| m.is_none()) {
            warn.push(format!(
                "{}: no joint of mesh {} names a bone of the rig",
                o.name, mesh.name
            ));
            continue;
        }
        let mw: Vec<f32> = (at.morph)(o.id).unwrap_or_else(|| mi.morph.clone());
        // strands grow on the body at rest, or they would jump over the skin from pose to pose
        let rest: Vec<_> = data
            .prims
            .iter()
            .filter(|_| !o.strands.is_empty())
            .map(|p| {
                std::sync::Arc::new(kiln_ir::strands::Rest {
                    positions: p.positions.clone(),
                    normals: p.normals.clone(),
                })
            })
            .collect();
        morph(&mut data, &mw);
        let ow = to_rig(worlds.get(&o.id).unwrap_or(&math::IDENTITY));
        let t2a = bm::mul4(&bm::inv4(&p.world), &ow);
        let points: usize = data.prims.iter().map(|p| p.positions.len()).sum();
        match o.worn.as_ref().filter(|w| w.held.len() == points) {
            Some(w) => wear(&mut data, &w.at(frame)),
            None => skin(&mut data, p, &t2a, &map),
        }
        let id = out.alloc_id();
        out.meshes.push(Mesh {
            id,
            name: format!("{}~rig", mesh.name),
            src: MeshSrc::Inline(Box::new(data)),
            mats: mesh.mats.clone(),
            targets: vec![],
            extras: Default::default(),
        });
        let ob = &mut out.objects[oi];
        for s in &mut ob.strands {
            s.rest.clone_from(&rest);
        }
        ob.kind = ObjKind::Mesh(MeshInst {
            mesh: id,
            skin: None,
            morph: vec![],
            outline: mi.outline.clone(),
        });
    }
    // bone-parented objects: under the armature, at the posed bone's tail
    for oi in 0..s.objects.len() {
        let o = &s.objects[oi];
        let (Some(b), Some(a)) = (&o.parent_bone, o.parent) else {
            continue;
        };
        let Some(p) = posed.get(&a) else { continue };
        let Some(i) = p.rig.arm.find(b) else { continue };
        let m = bm::mul4(&p.pose.bone_parent_matrix(i), &to_rig(&o.xf.matrix()));
        out.objects[oi].xf = transform_of(&to_ir(&m));
    }
    // object constraints
    for oi in 0..s.objects.len() {
        let o = &s.objects[oi];
        if o.cons.is_empty() {
            continue;
        }
        match con_stack(s, o, worlds, &posed) {
            Ok(st) => {
                let ow = to_rig(worlds.get(&o.id).unwrap_or(&math::IDENTITY));
                let w = kiln_rig::rig::solve_constraints(&ow, &st);
                let pw = o
                    .parent
                    .and_then(|p| worlds.get(&p))
                    .copied()
                    .unwrap_or(math::IDENTITY);
                let local = bm::mul4(&bm::inv4(&to_rig(&pw)), &w);
                out.objects[oi].xf = transform_of(&to_ir(&local));
                if (at.keyed)(o.id) {
                    warn.push(format!(
                        "{}: constrained and keyed; native renders follow the keys",
                        o.name
                    ));
                }
            }
            Err(e) => warn.push(format!("{}: con {e}", o.name)),
        }
    }
    for o in &mut out.objects {
        o.rig.clear();
        o.cons.clear();
        o.armature = None;
        o.worn = None;
        o.parent_bone = None;
    }
    (Cow::Owned(out), warn)
}

/// `s` for the Blender bridge: each `armature=` mesh object gets its rest mesh in object space
/// (`{mesh}~rest`, inline) with the skin weights and the joint names (mesh extras
/// `kiln_joints`), for vertex groups and an Armature modifier; the rig lines stay for Blender to
/// pose. Shape keys of those meshes are not carried (warning).
pub fn for_bridge<'a>(
    s: &'a Scene,
    dir: &Path,
    cache: &mut RigCache,
) -> (Cow<'a, Scene>, Vec<String>) {
    if !s.objects.iter().any(|o| o.armature.is_some()) {
        return (Cow::Borrowed(s), vec![]);
    }
    let mut out = s.clone();
    let mut warn = vec![];
    let rest_w = s.world_matrices();
    for (oi, o) in s.objects.iter().enumerate() {
        let (Some(_), ObjKind::Mesh(mi)) = (o.armature, &o.kind) else {
            continue;
        };
        let Some(mesh) = s.meshes.iter().find(|m| m.id == mi.mesh) else {
            continue;
        };
        let rest = rest_w.get(&o.id).copied().unwrap_or(math::IDENTITY);
        let Some((mut data, names)) = cache.mesh(s, dir, o, &rest) else {
            warn.push(format!("{}: mesh {} did not load", o.name, mesh.name));
            continue;
        };
        if data.prims.iter().any(|p| !p.targets.is_empty()) {
            warn.push(format!(
                "{}: shape keys of a skinned mesh are not built in Blender mode",
                o.name
            ));
            for p in &mut data.prims {
                p.targets.clear();
            }
        }
        let id = out.alloc_id();
        let mut extras = mesh.extras.clone();
        extras.insert("kiln_joints".into(), serde_json::json!(names));
        out.meshes.push(Mesh {
            id,
            name: format!("{}~rest", mesh.name),
            src: MeshSrc::Inline(Box::new(data)),
            mats: mesh.mats.clone(),
            targets: vec![],
            extras,
        });
        out.objects[oi].kind = ObjKind::Mesh(MeshInst {
            mesh: id,
            skin: None,
            morph: vec![],
            outline: mi.outline.clone(),
        });
    }
    (Cow::Owned(out), warn)
}

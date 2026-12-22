//! kiln-ir input. A Kiln scene is exported in memory by `kiln-io` (GLB + Phase 0 `extras.json`) and played by the
//! glTF driver, so kiln-ir and glTF scenes share one loader, one animation player and one test path.
//!
//! A [`ChangeSet`] becomes in-place updates where the resident scene allows it: object / camera / light moves
//! (any subtree whose meshes have their own TLAS instance), visibility, and base colour / metalness / roughness
//! edits. Everything else (added or removed entities, mesh, light, camera-lens, world, render, clip edits, moves
//! of static or skinned meshes) re-exports and re-uploads that one shot. [`ApplyReport`] says which happened.

use crate::anim::NodeLocal;
use crate::error::{load_err, Result};
use crate::gltf_scene::{GltfOptions, GltfScene};
use crate::source::{FrameDeltas, MaterialParams, SceneSnapshot, SceneSource};
use kiln_io::glb::Assets;
use kiln_ir::{Change, ChangeSet, Id, ObjKind, Scene};
use crate::lens::Lens;
use std::collections::HashMap;

/// How to load a kiln-ir scene.
#[derive(Clone, Debug)]
pub struct IrOptions {
    /// glTF driver options (HDRI copies, glare, aspect). `dynamic_all` is set from `max_editable_objects`.
    pub gltf: GltfOptions,
    /// Scenes with at most this many objects keep every mesh object as its own TLAS instance, so any move is
    /// applied in place; larger scenes coalesce static meshes and re-upload when one of them moves.
    pub max_editable_objects: usize,
}

impl Default for IrOptions {
    fn default() -> Self {
        Self {
            gltf: GltfOptions::default(),
            max_editable_objects: 4096,
        }
    }
}

/// What [`crate::Session::apply`] did with a [`ChangeSet`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApplyReport {
    /// Edits applied in place (moved subtrees, visibility and material changes).
    pub incremental: usize,
    /// The shot was re-exported and re-uploaded.
    pub reloaded: bool,
    /// Why it was re-uploaded.
    pub reason: Option<String>,
}

/// A kiln-ir scene as a [`SceneSource`]: the glTF driver over the in-memory export, plus the id maps edits need.
pub struct IrSource {
    gltf: GltfScene,
    prev: Scene,
    opts: IrOptions,
    /// IR object id -> scene objects (Jolteon) it became.
    objects_of: HashMap<Id, Vec<u32>>,
    /// IR material id -> Jolteon material index (matched by name).
    material_of: HashMap<Id, u32>,
    /// The compositor graph, when the scene has `comp` lines (a lone `bloom` line is jolteon's own glare).
    comp: Option<std::rc::Rc<kiln_comp::Graph>>,
    /// Baked particle systems.
    pub(crate) clouds: Vec<crate::particles::Bound>,
    lens: Lens,
}

/// Edits a [`ChangeSet`] maps to without a re-upload.
#[derive(Debug, Default)]
pub(crate) struct IrEdit {
    pub(crate) locals: Vec<(usize, NodeLocal)>,
    pub(crate) deltas: FrameDeltas,
    pub(crate) count: usize,
}

fn is_cl(o: &kiln_ir::Object) -> bool {
    matches!(o.kind, ObjKind::Camera(_) | ObjKind::Light(_))
}

impl IrSource {
    /// Export `scene` (meshes resolved through `assets`) and load it.
    pub fn new(scene: &Scene, assets: &mut Assets, opts: &IrOptions) -> Result<Self> {
        let comp = if scene.render.comp.is_empty() {
            None
        } else {
            let g = kiln_lang::comp::graph(&scene.render).map_err(|e| load_err(format!("comp graph: {e}")))?;
            Some(std::rc::Rc::new(g))
        };
        let mut ex = kiln_io::export::export(scene, assets)
            .map_err(|e| load_err(format!("kiln-io export: {e}")))?;
        // `world reflect=` (explicit or the IR's automatic dark-world + polished-metal rule): kiln-bridge builds it
        // into the Blender world graph; the native renderers get it as `world.reflect` (jolteon k48).
        let reflect = scene.reflect();
        if reflect > 0.0 && scene.world.hdri.is_none() {
            if let Some(w) = ex.extras.get_mut("world").and_then(|w| w.as_object_mut()) {
                w.insert("reflect".into(), serde_json::json!(reflect));
            }
        }
        // `obj shadow=false` / `camera=false`: kiln-bridge hands them to Blender (`rays`); the native renderers get
        // them as node extras (`extras::inject`).
        let rays: Vec<serde_json::Value> = scene
            .objects
            .iter()
            .filter(|o| !o.shadow || !o.camera)
            .map(|o| serde_json::json!({"object": o.name, "shadow": o.shadow, "camera": o.camera}))
            .collect();
        if !rays.is_empty() {
            if let Some(m) = ex.extras.as_object_mut() {
                m.insert("kiln_rays".into(), serde_json::Value::Array(rays));
            }
        }
        let mut g = opts.gltf.clone();
        g.dynamic_all = scene.objects.len() <= opts.max_editable_objects;
        if g.aspect.is_none() && scene.render.res[1] > 0 {
            g.aspect = Some(scene.render.res[0] as f32 / scene.render.res[1] as f32);
        }
        let clouds = std::mem::take(&mut ex.clouds);
        let mut gltf = GltfScene::from_bytes(&scene.name, &ex.glb, &ex.extras, &g)?;
        // objects that baking the physics adds come after the scene's own
        let clouds = if clouds.is_empty() {
            vec![]
        } else {
            let mut of: HashMap<Id, Vec<usize>> = HashMap::new();
            for &(oi, ni) in gltf.object_nodes() {
                if let Some(id) = ex.nodes.get(ni) {
                    of.entry(*id).or_default().push(oi);
                }
            }
            crate::particles::bind(gltf.snapshot_mut(), clouds, |id| {
                of.get(&id).cloned().unwrap_or_default()
            })
        };
        // kiln-io writes one glTF node per IR object, in `scene.objects` order.
        let mut objects_of: HashMap<Id, Vec<u32>> = HashMap::new();
        for &(oi, ni) in gltf.object_nodes() {
            if let Some(o) = scene.objects.get(ni) {
                objects_of.entry(o.id).or_default().push(oi as u32);
            }
        }
        let jm = &gltf.snapshot().scene.materials;
        let material_of = scene
            .materials
            .iter()
            .filter_map(|m| {
                jm.iter()
                    .position(|j| j.name == m.name)
                    .map(|i| (m.id, i as u32))
            })
            .collect();
        let mut src = Self {
            comp,
            gltf,
            prev: scene.clone(),
            opts: opts.clone(),
            objects_of,
            material_of,
            clouds,
            lens: Lens::new(scene, std::mem::take(&mut ex.camera_tracks)),
        };
        src.gltf.snapshot_mut().warnings.extend(kiln_ir::camera::idle_keys(scene));
        // what the shot starts with, also the size of a ray table on the GPU
        let mut d = FrameDeltas::default();
        let tl = src.gltf.snapshot().timeline;
        let t = tl.time_of(tl.start);
        src.gltf.sample(t, &mut d);
        if src.lens_at(t, t, &mut d) {
            let s = &mut src.gltf.snapshot_mut().scene;
            s.camera = d.camera.unwrap_or(s.camera);
            s.kiln_rays = d.rays;
        }
        Ok(src)
    }

    /// The camera the IR asks for, over the glTF one. False when the glTF camera says it all.
    fn lens_at(&mut self, centre: f64, t: f64, out: &mut FrameDeltas) -> bool {
        let s = &self.prev;
        let fps = self.gltf.snapshot().timeline.fps;
        let r = s.render.res.map(|v| v.max(1) as f32);
        let aspect = self.opts.gltf.aspect.unwrap_or(r[0] / r[1]);
        let base = out.camera.unwrap_or(self.gltf.snapshot().scene.camera);
        let node = |id: Id| s.objects.iter().position(|o| o.id == id).and_then(|ni| self.gltf.node_world(ni));
        let Some((cam, rays)) = self.lens.camera(s, [centre, t].map(|t| (t * fps) as f32), aspect, base, node) else {
            return false;
        };
        out.camera = Some(cam);
        out.rays = rays;
        true
    }

    /// The camera that is on at `time`.
    pub(crate) fn camera_at(&self, time: f64) -> Option<Id> {
        self.prev.active_camera((time * self.gltf.snapshot().timeline.fps).round() as i32)
    }

    /// The stereo pair of the camera at `time`.
    pub(crate) fn stereo(&self, time: f64) -> Option<kiln_ir::camera::Stereo> {
        let f = (time * self.gltf.snapshot().timeline.fps).round() as i32;
        self.lens.stereo(&self.prev, f).copied()
    }

    /// Look through one eye of a stereo camera from now on (`None`: from between them).
    pub(crate) fn set_eye(&mut self, right: Option<bool>) {
        self.lens.eye = right.map(|right| crate::lens::Half { right });
    }

    /// The scene this source was built from (or last edited to).
    pub fn ir(&self) -> &Scene {
        &self.prev
    }

    /// Load options (used again for a re-upload).
    pub fn options(&self) -> &IrOptions {
        &self.opts
    }

    /// Scene objects an IR object became (empty for empties, lights, cameras and hidden objects).
    pub fn objects_of(&self, id: Id) -> &[u32] {
        self.objects_of.get(&id).map_or(&[], Vec::as_slice)
    }

    /// Map `cs` (which turned `self.ir()` into `scene`) to in-place edits, or say why it needs a re-upload.
    pub(crate) fn plan(
        &self,
        scene: &Scene,
        cs: &ChangeSet,
    ) -> std::result::Result<IrEdit, String> {
        if cs.from != self.prev.rev || cs.to != scene.rev {
            return Err(format!(
                "change set rev {}->{} does not follow rev {}",
                cs.from, cs.to, self.prev.rev
            ));
        }
        // any edit can change the simulated motion and what code makes, which are baked at load
        if scene.needs_bake() || self.prev.needs_bake() {
            return Err("physics and code are baked again".into());
        }
        if scene.has_moves() || self.prev.has_moves() {
            return Err("camera moves are keyed again".into());
        }
        let same_objects = scene.objects.len() == self.prev.objects.len()
            && scene
                .objects
                .iter()
                .zip(&self.prev.objects)
                .all(|(a, b)| a.id == b.id);
        if !same_objects {
            return Err("objects were added, removed or reordered".into());
        }
        let node_of: HashMap<Id, usize> = scene
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| (o.id, i))
            .collect();
        let mut e = IrEdit::default();
        for ch in &cs.changes {
            match *ch {
                Change::Transform(id) => {
                    let ni = *node_of
                        .get(&id)
                        .ok_or_else(|| format!("unknown object {id:?}"))?;
                    let o = &scene.objects[ni];
                    let pcl = o.parent.and_then(|p| scene.object(p)).is_some_and(is_cl);
                    let (t, r, s) = kiln_io::conv::ir_to_trs(&o.xf, is_cl(o), pcl);
                    e.locals.push((ni, NodeLocal::Trs { t, r, s }));
                }
                Change::Object(id) => {
                    let (Some(a), Some(b)) = (self.prev.object(id), scene.object(id)) else {
                        return Err(format!("unknown object {id:?}"));
                    };
                    let mut a2 = a.clone();
                    a2.visible = b.visible;
                    a2.name.clone_from(&b.name);
                    a2.tags.clone_from(&b.tags);
                    a2.xf = b.xf;
                    if a2 != *b {
                        return Err(format!("object {} changed beyond visibility", b.name));
                    }
                    if a.visible != b.visible {
                        let objs = self.objects_of(id);
                        if matches!(b.kind, ObjKind::Light(_)) {
                            return Err(format!("light {} was shown or hidden", b.name));
                        }
                        if objs.is_empty() && matches!(b.kind, ObjKind::Mesh(_)) {
                            return Err(format!("object {} is not in the uploaded scene", b.name));
                        }
                        let snap = self.gltf.snapshot();
                        if objs
                            .iter()
                            .any(|&oi| !snap.scene.objects[oi as usize].visible)
                        {
                            return Err(format!(
                                "object {} was hidden when the shot loaded",
                                b.name
                            ));
                        }
                        if objs
                            .iter()
                            .any(|&oi| !self.gltf.snapshot().dynamic[oi as usize])
                        {
                            return Err(format!("object {} is static (coalesced)", b.name));
                        }
                        e.deltas
                            .visibility
                            .extend(objs.iter().map(|&oi| (oi, b.visible)));
                    }
                }
                Change::Material(id) => {
                    let (Some(a), Some(b)) = (self.prev.material(id), scene.material(id)) else {
                        return Err(format!("unknown material {id:?}"));
                    };
                    let mut a2 = a.clone();
                    a2.base = b.base;
                    a2.metal = b.metal;
                    a2.rough = b.rough;
                    if a2 != *b || b.toon.is_some() || a.base[3] != b.base[3] {
                        return Err(format!(
                            "material {} changed beyond base colour / metal / rough",
                            b.name
                        ));
                    }
                    let mi = *self
                        .material_of
                        .get(&id)
                        .ok_or_else(|| format!("material {} not uploaded", b.name))?;
                    e.deltas.materials.push((
                        mi,
                        MaterialParams {
                            base_color: Some([b.base[0], b.base[1], b.base[2]]),
                            metalness: Some(b.metal),
                            roughness: Some(b.rough),
                            ..MaterialParams::default()
                        },
                    ));
                }
                ref other => return Err(format!("{other:?} needs a re-upload")),
            }
            e.count += 1;
        }
        Ok(e)
    }

    /// Apply planned node edits to the player (checks every edit first; nothing changes on error).
    pub(crate) fn commit_locals(
        &mut self,
        locals: &[(usize, NodeLocal)],
    ) -> std::result::Result<(), String> {
        let backup = self.gltf_clone_locals(locals);
        for (ni, l) in locals {
            if let Err(e) = self.gltf.set_node_local(*ni, *l) {
                for (bn, bl) in &backup {
                    let _ = self.gltf.set_node_local(*bn, *bl);
                }
                return Err(e.message);
            }
        }
        Ok(())
    }

    fn gltf_clone_locals(&self, locals: &[(usize, NodeLocal)]) -> Vec<(usize, NodeLocal)> {
        locals
            .iter()
            .filter_map(|(ni, _)| self.gltf.rest_local(*ni).map(|l| (*ni, l)))
            .collect()
    }

    /// Record `scene` as the current state after an in-place apply.
    pub(crate) fn comp(&self) -> Option<std::rc::Rc<kiln_comp::Graph>> {
        self.comp.clone()
    }

    pub(crate) fn set_ir(&mut self, scene: &Scene) {
        self.prev = scene.clone();
        self.lens = Lens::new(scene, vec![]);
    }
}

impl SceneSource for IrSource {
    fn snapshot(&self) -> &SceneSnapshot {
        self.gltf.snapshot()
    }
    fn sample(&mut self, t: f64, out: &mut FrameDeltas) {
        self.gltf.sample(t, out);
        self.lens_at(t, t, out);
    }
    fn sample_shutter(&mut self, centre: f64, t: f64, out: &mut FrameDeltas) {
        self.gltf.sample_shutter(centre, t, out);
        self.lens_at(centre, t, out);
    }
    fn shutter(&self) -> f64 {
        f64::from(self.prev.render.shutter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_ir::{Light, LightKind, Mesh, MeshInst, MeshSrc, Object, Prim};

    fn scene() -> Scene {
        let mut s = Scene::new("t");
        let mid = s.alloc_id();
        s.meshes.push(Mesh {
            id: mid,
            name: "box".into(),
            src: MeshSrc::Prim(Prim::Cube { size: 1.0 }),
            mats: vec![],
            targets: vec![],
            extras: Default::default(),
        });
        let mut o = Object::new(Id(0), "Box");
        o.kind = ObjKind::Mesh(MeshInst {
            mesh: mid,
            skin: None,
            morph: vec![],
            outline: None,
        });
        let bx = s.add_object(o);
        let mut l = Object::new(Id(0), "Key");
        l.kind = ObjKind::Light(Light::new(LightKind::Point));
        l.xf.pos = [2.0, -2.0, 3.0];
        s.add_object(l);
        let _ = bx;
        s
    }

    #[test]
    fn moves_map_in_place_and_others_reload() {
        let s0 = scene();
        let src = IrSource::new(&s0, &mut Assets::new("."), &IrOptions::default()).unwrap();
        let bx = s0.find(kiln_ir::Kind::Object, "Box").unwrap();
        assert_eq!(src.objects_of(bx).len(), 1);
        let mut s1 = s0.clone();
        let mut tx = s1.begin();
        let mut xf = s0.object(bx).unwrap().xf;
        xf.pos = [1.0, 2.0, 3.0];
        tx.set_xf(bx, xf).unwrap();
        let cs = tx.commit().unwrap();
        let e = src.plan(&s1, &cs).unwrap();
        assert_eq!((e.locals.len(), e.count), (1, 1));
        // glTF space is Y-up: Blender (x, y, z) -> glTF (x, z, -y).
        if let NodeLocal::Trs { t, .. } = e.locals[0].1 {
            assert_eq!(t, [1.0, 3.0, -2.0]);
        } else {
            panic!("expected TRS");
        }
        // A light edit needs a re-upload; a stale change set too.
        let key = s1.find(kiln_ir::Kind::Object, "Key").unwrap();
        let mut s2 = s1.clone();
        let mut tx = s2.begin();
        if let ObjKind::Light(l) = &mut tx.object(key).unwrap().kind {
            l.power = 500.0;
        }
        let cs2 = tx.commit().unwrap();
        assert!(src.plan(&s2, &cs2).is_err());
        assert!(src
            .plan(
                &s1,
                &ChangeSet {
                    from: 7,
                    to: 8,
                    changes: vec![]
                }
            )
            .is_err());
    }
}

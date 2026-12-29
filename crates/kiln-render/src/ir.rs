//! kiln-ir input. A Kiln scene is exported in memory by `kiln-io` (GLB + Phase 0 `extras.json`) and played by the
//! glTF driver, so kiln-ir and glTF scenes share one loader, one animation player and one test path.
//!
//! A [`ChangeSet`] becomes in-place updates where the resident scene allows it: object / camera / light moves
//! (any subtree whose meshes have their own TLAS instance), visibility, base colour / metalness / roughness and glow
//! edits, and what a light or a camera is set to. Everything else (added or removed entities, another kind of light,
//! light and glow from or to zero, mesh, world, render, clip edits, moves of static or skinned meshes; with relief also
//! the camera's place and lens) re-exports and re-uploads that one shot. [`ApplyReport`] says which happened.

use crate::anim::NodeLocal;
use crate::error::{load_err, Result};
use crate::gltf_scene::{GltfOptions, GltfScene};
use crate::lamps::Lamps;
use crate::lens::Lens;
use crate::pictures::Pictures;
use crate::source::{FrameDeltas, MaterialParams, SceneSnapshot, SceneSource};
use kiln_io::export::Exported;
use kiln_io::glb::Assets;
use kiln_ir::{Change, ChangeSet, Id, ObjKind, Scene};
use std::collections::HashMap;
use std::sync::Arc;

/// How to load a kiln-ir scene.
#[derive(Clone, Debug)]
pub struct IrOptions {
    /// glTF driver options (HDRI copies, glare, aspect). `dynamic_all` is set from `max_editable_objects`.
    pub gltf: GltfOptions,
    /// Scenes with at most this many objects keep every mesh object as its own TLAS instance, so any move is
    /// applied in place; larger scenes coalesce small meshes that are drawn once and re-upload when one of them moves.
    pub max_editable_objects: usize,
    /// Follow `render lod=`: detail levels (`kiln_geo::lod`) for the shot. `false` = every object as it is (for a view
    /// that leaves the scene's camera).
    pub levels: bool,
    /// Only these frames are drawn, in pictures of this size: of the strands that none of them shows only a few are kept.
    pub only: Option<(Vec<i64>, [u32; 2])>,
}

impl Default for IrOptions {
    fn default() -> Self {
        Self {
            gltf: GltfOptions::default(),
            max_editable_objects: 4096,
            levels: true,
            only: None,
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
    /// `prev` as it is drawn: simulated, its code run, its cameras and sky worked out. Known after the first edit in place.
    plain: Option<Scene>,
    opts: IrOptions,
    /// IR object id -> scene objects (Jolteon) it became.
    objects_of: HashMap<Id, Vec<u32>>,
    /// IR material id -> Jolteon material index (matched by name).
    material_of: HashMap<Id, u32>,
    /// Detail levels in use; they fit the camera's path as loaded.
    pub levels: Option<kiln_io::geo::Levels>,
    /// The compositor graph, when the scene has `comp` lines (a lone `bloom` line is jolteon's own glare).
    comp: Option<std::rc::Rc<kiln_comp::Graph>>,
    /// The colour table of `render lut=`.
    pub(crate) lut: Option<std::sync::Arc<jolteon_ir::KilnLut>>,
    /// Baked particle systems.
    pub(crate) clouds: Vec<crate::particles::Bound>,
    /// Smoke and fire.
    pub(crate) gas: Vec<crate::gas::Bound>,
    /// Liquids.
    pub(crate) liquid: Vec<crate::liquid::Bound>,
    /// The film around the scene.
    pub(crate) reel: Option<crate::reel::Bound>,
    /// Objects that stand for Gaussian splats.
    pub(crate) splats: Vec<crate::splats::Bound>,
    /// Seas.
    pub(crate) seas: Vec<crate::water::Bound>,
    lens: Lens,
    lamps: Lamps,
}

/// Edits a [`ChangeSet`] maps to without a re-upload.
#[derive(Default)]
pub(crate) struct IrEdit {
    pub(crate) locals: Vec<(usize, NodeLocal)>,
    pub(crate) deltas: FrameDeltas,
    pub(crate) count: usize,
    /// The edited scene as it is drawn, for [`IrSource::set_ir`].
    pub(crate) plain: Option<Scene>,
    /// Its lights and its camera, when the edit touches them.
    pub(crate) look: Option<Look>,
    /// The light of its world, when that is another one.
    pub(crate) sky: Option<jolteon_ir::EnvConfig>,
}

/// Export `scene` and read it. `eye` has the camera as it is written. The pictures are for its material graphs too.
fn read(scene: &Scene, eye: &Scene, assets: &mut Assets, opts: &IrOptions) -> Result<(GltfScene, Exported, GltfOptions, Arc<Pictures>)> {
    let t = kiln_io::times::step("export");
    let ex = kiln_io::export::parts(scene, assets);
    drop(t);
    if assets.once {
        assets.keep([]);
    }
    let (mut ex, parts) = ex.map_err(|e| load_err(format!("kiln-io export: {e}")))?;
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
    // A liquid's surface and films are not in the scene as it is written.
    let own = scene.objects.iter().map(|o| (&o.name, [o.shadow, o.camera, o.shadow_catcher, o.holdout]));
    // nor are the drops of a sea
    let drops = assets.seas.iter().filter(|w| w.spray.is_some()).filter_map(|w| Some((format!("{}.spray", w.name), scene.object(w.host)?)));
    let drops: Vec<(String, [bool; 4])> = drops.map(|(n, o)| (n, [o.shadow, o.camera, o.shadow_catcher, o.holdout])).collect();
    let rays: Vec<serde_json::Value> = own
        .chain(assets.liquid.iter().flat_map(|f| &f.flags).chain(&drops).map(|(n, f)| (n, *f)))
        .filter(|(_, f)| *f != [true, true, false, false])
        .map(|(name, [shadow, camera, catcher, holdout])| {
            serde_json::json!({"object": name, "shadow": shadow, "camera": camera, "catcher": catcher, "holdout": holdout})
        })
        .collect();
    if !rays.is_empty() {
        if let Some(m) = ex.extras.as_object_mut() {
            m.insert("kiln_rays".into(), serde_json::Value::Array(rays));
        }
    }
    // `render bounces=` and the longer paths that glass needs, as kiln-bridge hands them to Cycles
    if let Some(r) = ex.extras.get_mut("render").and_then(|r| r.as_object_mut()) {
        let limits = r.entry("cycles").or_insert_with(|| serde_json::json!({}));
        for (k, n) in ["max_bounces", "diffuse_bounces", "glossy_bounces", "transmission_bounces"].iter().zip(scene.bounces_wet()) {
            limits[*k] = n.into();
        }
    }
    // what a key shows must be there, even if it is hidden at first
    if let Some(h) = ex.extras.get_mut("hidden_in_scene").and_then(|h| h.as_array_mut()) {
        let shown = |id: Id| ex.shown.iter().any(|t| t.target == id);
        let poured = |n: &str| assets.liquid.iter().any(|f| f.flags.first().is_some_and(|x| x.0 == n) && shown(f.object));
        let sprayed = |n: &str| assets.seas.iter().any(|w| n.strip_suffix(".spray") == Some(&*w.name) && shown(w.host));
        let keyed = |n: &str| scene.objects.iter().any(|o| o.name == n && shown(o.id)) || poured(n) || sprayed(n);
        h.retain(|n| n.as_str().is_none_or(|n| !keyed(n)));
    }
    let mut g = opts.gltf.clone();
    let kept = Pictures::new(g.pictures.clone().unwrap_or_else(|| assets.base.join(".kiln-cache").join("pictures")));
    g.dynamic_all = scene.objects.len() <= opts.max_editable_objects;
    if !g.dynamic_all {
        let keyed: std::collections::HashSet<Id> = ex.shown.iter().map(|t| t.target).collect();
        g.dynamic_nodes = (0..ex.nodes.len()).filter(|i| keyed.contains(&ex.nodes[*i])).collect();
    }
    if g.aspect.is_none() && scene.render.res[1] > 0 {
        g.aspect = Some(scene.render.res[0] as f32 / scene.render.res[1] as f32);
    }
    let t = kiln_io::times::step("read glTF");
    let mut gltf = GltfScene::with_pictures(&scene.name, parts.root, &parts.bufs, &ex.extras, &g, Some(kept.clone()))?;
    // the file's camera is the first one; [`Lens`] looks through any other
    if let Some(c) = eye.objects.iter().find_map(|o| if let ObjKind::Camera(c) = &o.kind { Some(c) } else { None }) {
        gltf.see_from(c.near(kiln_ir::Mode::Pt));
    }
    drop(t);
    Ok((gltf, ex, g, kept))
}

/// `s` with nothing in it but its lights, its cameras, what they hang on, and the glow of the materials `glow`: small, and read
/// by the same code as the whole scene, so the numbers are the same to the last bit. Also the places its objects have in `s`.
fn bare(s: &Scene, glow: &[Id]) -> (Scene, Vec<usize>) {
    let at: HashMap<Id, usize> = s.objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
    // what a key shows and hides is part of the lamps
    let shown = s.clips.iter().flat_map(|c| &c.tracks).filter(|t| t.prop == kiln_ir::Prop::Vis).filter_map(|t| at.get(&t.target).copied());
    let mut keep = vec![false; s.objects.len()];
    for i in (0..s.objects.len()).filter(|i| is_cl(&s.objects[*i])).chain(shown) {
        let mut next = Some(i);
        while let Some(i) = next.filter(|i| !keep[*i]) {
            keep[i] = true;
            next = s.objects[i].parent.and_then(|p| at.get(&p).copied());
        }
    }
    // these name others that may count: everything stays
    let names = |o: &kiln_ir::Object| !o.cons.is_empty() || !o.rig.is_empty() || o.parent_bone.is_some();
    if s.clips.iter().any(|c| c.src.is_some()) || s.objects.iter().zip(&keep).any(|(o, k)| *k && names(o)) {
        keep.fill(true);
    }
    let kept = |id: Id| at.get(&id).is_some_and(|i| keep[*i]);
    let mut b = Scene::new(&s.name);
    (b.rev, b.next_id) = (s.rev, s.next_id);
    (b.timeline, b.render, b.extras) = (s.timeline.clone(), s.render.clone(), s.extras.clone());
    for c in &s.clips {
        b.clips.push(kiln_ir::Clip {
            id: c.id,
            name: c.name.clone(),
            src: c.src.clone(),
            bind: c.bind.iter().filter(|x| kept(x.1)).cloned().collect(),
            tracks: c.tracks.iter().filter(|t| kept(t.target)).cloned().collect(),
            extras: c.extras.clone(),
        });
    }
    b.world = kiln_ir::World { hdri: None, sky: None, pano: None, fog: None, fog_over: vec![], ..s.world.clone() };
    for (o, _) in s.objects.iter().zip(&keep).filter(|x| *x.1) {
        let mut n = kiln_ir::Object::new(o.id, &o.name);
        (n.parent, n.xf, n.visible, n.pose) = (o.parent, o.xf, o.visible, o.pose);
        (n.rig, n.cons, n.parent_bone) = (o.rig.clone(), o.cons.clone(), o.parent_bone.clone());
        match &o.kind {
            // worked out already
            ObjKind::Camera(c) => {
                n.kind = ObjKind::Camera(kiln_ir::Camera { shot: None, blur: None, sharp: None, ..c.clone() });
                n.extras = o.extras.clone();
            }
            ObjKind::Light(_) => (n.kind, n.extras) = (o.kind.clone(), o.extras.clone()),
            _ => {}
        }
        b.objects.push(n);
    }
    for m in s.materials.iter().filter(|m| glow.contains(&m.id)) {
        let mut n = kiln_ir::Material::new(m.id, &m.name);
        (n.emit, n.emit_strength) = (m.emit, m.emit_strength);
        b.materials.push(n);
    }
    (b, keep.iter().enumerate().filter_map(|(i, k)| k.then_some(i)).collect())
}

/// `world photo=`
fn in_a_photo(s: &Scene) -> bool {
    s.world.pano.as_ref().is_some_and(|p| p.photo.is_some())
}

/// The lights and the camera of an edited scene, for [`IrSource::relight`].
pub(crate) struct Look {
    gltf: GltfScene,
    lamps: Lamps,
}

/// Does `o` hang on object `id` (or is it that object)?
fn stands_on(s: &Scene, o: &kiln_ir::Object, id: Id) -> bool {
    let mut at = Some(o);
    for _ in 0..s.objects.len() {
        match at {
            Some(x) if x.id == id => return true,
            Some(x) => at = x.parent.and_then(|p| s.object(p)),
            None => return false,
        }
    }
    false
}

/// Objects the renderer never merges with others (a mesh drawn more than once, or a big one) have a place of their own
/// on the card: they can move there, however many objects the scene has.
fn own_place(snap: &mut crate::SceneSnapshot) {
    const MERGED: usize = 50_000; // triangles, `plan_instanced_scene_dyn`
    let mut of = vec![0u32; snap.scene.meshes.len()];
    for o in snap.scene.objects.iter().filter(|o| o.visible) {
        of[o.mesh_idx] += 1;
    }
    for (o, d) in snap.scene.objects.iter().zip(&mut snap.dynamic) {
        *d |= o.visible && (of[o.mesh_idx] > 1 || snap.scene.meshes[o.mesh_idx].drawn().1 > MERGED);
    }
}

impl IrSource {
    /// The scene's objects, and which of the renderer's objects each became (its strands too).
    pub(crate) fn named(&self, scene: &jolteon_ir::Scene) -> crate::session::Named {
        let all = &self.prev.objects;
        let at: HashMap<Id, usize> = all.iter().enumerate().map(|(k, o)| (o.id, k)).collect();
        let mut of: Vec<(usize, usize)> = vec![];
        for (k, o) in all.iter().enumerate() {
            of.extend(self.objects_of(o.id).iter().map(|i| (*i as usize, k)));
        }
        let own: HashMap<String, usize> =
            all.iter().enumerate().filter(|(_, o)| !o.strands.is_empty()).map(|(k, o)| (format!("{}.strands", o.name), k)).collect();
        if !own.is_empty() {
            of.extend(scene.objects.iter().enumerate().filter_map(|(i, o)| Some((i, *own.get(&o.name)?))));
        }
        // a surface is its line's
        of.extend(self.liquid.iter().filter_map(|b| Some((b.object, *at.get(&b.line())?))));
        crate::session::Named {
            names: all.iter().map(|o| o.name.clone()).collect(),
            parent: all.iter().map(|o| at.get(&o.parent?).copied()).collect(),
            of,
        }
    }
}

fn is_cl(o: &kiln_ir::Object) -> bool {
    matches!(o.kind, ObjKind::Camera(_) | ObjKind::Light(_))
}

impl IrSource {
    /// For what the GPU holds and the CPU can let go of.
    pub(crate) fn snapshot_mut(&mut self) -> &mut crate::source::SceneSnapshot {
        self.gltf.snapshot_mut()
    }

    /// Export `scene` (meshes resolved through `assets`) and load it.
    pub fn new(scene: &Scene, assets: &mut Assets, opts: &IrOptions) -> Result<Self> {
        let r = &scene.render;
        if jolteon_ir::ToneMapper::from_str_opt(&r.view).is_none() {
            let m = "is drawn by mode=blender only; fast and pt have AgX, Standard, Filmic, \"Khronos PBR Neutral\" and \"ACES 1.3\"";
            return Err(load_err(format!("render view=\"{}\" {m}", r.view)));
        }
        let lut = match &r.lut {
            Some(f) => {
                let bad = |e: String| load_err(format!("render lut=\"{f}\": {e}"));
                let t = std::fs::read(assets.path(f)).map_err(|e| bad(e.to_string()))?;
                let c = kiln_io::convert::files::cube::read(&String::from_utf8_lossy(&t)).map_err(bad)?.mixed(r.lut_mix);
                Some(std::sync::Arc::new(jolteon_ir::KilnLut { size: c.size, rgb: c.rgb }))
            }
            None => None,
        };
        let comp = if scene.render.comp.is_empty() {
            None
        } else {
            let g = kiln_lang::comp::graph(&scene.render)
                .map_err(|e| load_err(format!("comp graph: {e}")))?;
            Some(std::rc::Rc::new(g))
        };
        let mut sets: Vec<Vec<Id>> = scene.lit_only().into_iter().map(|x| x.1).collect();
        sets.sort();
        sets.dedup();
        let most = jolteon_ir::Light::SETS;
        if sets.len() > most {
            return Err(load_err(format!("lights are for {} different sets of objects (only=), {most} is the most", sets.len())));
        }
        // only where `render lod=` asks: making them took longer than they saved (docs/GEO.md)
        let px = scene.render.lod.filter(|px| opts.levels && *px > 0.0);
        assets.levels = Some((px.unwrap_or(0.0), 0));
        assets.leveled = None;
        // files that are read further on: they count for [`Assets::unchanged`] too
        for f in scene.world.hdri.as_deref().into_iter().chain(scene.world.pano.iter().map(|p| p.file.as_str())) {
            assets.path(f);
        }
        let out = read(scene, scene, assets, opts);
        assets.levels = None;
        let (mut gltf, mut ex, g, kept) = out?;
        let clouds = std::mem::take(&mut ex.clouds);
        let gas = std::mem::take(&mut assets.gas);
        let liquid = std::mem::take(&mut assets.liquid);
        let reel = assets.reel.take();
        let t = kiln_io::times::step("share");
        crate::share::share(gltf.snapshot_mut());
        drop(t);
        if crate::open::any(scene) {
            crate::open::leaves(&mut gltf.snapshot_mut().scene);
            // trees and bushes: all of a kind are one thing, whatever their seed, size and detail
            let mut things: Vec<crate::vary::Thing> = vec![None; gltf.snapshot().scene.objects.len()];
            for &(oi, ni) in gltf.object_nodes() {
                let Some(ObjKind::Mesh(mi)) = scene.objects.get(ni).map(|o| &o.kind) else { continue };
                things[oi] = scene.mesh(mi.mesh).and_then(crate::open::thing);
            }
            gltf.number(&things);
        }
        let t = kiln_io::times::step("strands and the rest");
        gltf.attach_graphs(&ex.graphs, assets, &kept);
        drop(kept);
        gltf.trace_glass(scene.traces_water());
        // objects that baking the physics adds come after the scene's own
        let seas = std::mem::take(&mut assets.seas);
        let (clouds, seas) = if clouds.is_empty() && seas.is_empty() {
            (vec![], vec![])
        } else {
            let mut of: HashMap<Id, Vec<usize>> = HashMap::new();
            for &(oi, ni) in gltf.object_nodes() {
                if let Some(id) = ex.nodes.get(ni) {
                    of.entry(*id).or_default().push(oi);
                }
            }
            let of = |id| of.get(&id).cloned().unwrap_or_default();
            (crate::particles::bind(gltf.snapshot_mut(), clouds, of), crate::water::bind(gltf.snapshot_mut(), seas, of))
        };
        // kiln-io writes one glTF node per IR object, in `scene.objects` order.
        let mut objects_of: HashMap<Id, Vec<u32>> = HashMap::new();
        for &(oi, ni) in gltf.object_nodes() {
            if let Some(o) = scene.objects.get(ni) {
                objects_of.entry(o.id).or_default().push(oi as u32);
            }
        }
        let jm = &gltf.snapshot().scene.materials;
        let material_of: HashMap<Id, u32> = scene
            .materials
            .iter()
            .filter_map(|m| {
                jm.iter()
                    .position(|j| j.name == m.name)
                    .map(|i| (m.id, i as u32))
            })
            .collect();
        // `strands` lines: grown here, on the mesh the renderer loaded (k87).
        for o in &scene.objects {
            for s in &o.strands {
                let of = objects_of.get(&o.id).cloned().unwrap_or_default();
                let map = s.map.as_ref().map(|r| kiln_io::mask::Mask::load(assets, r)).transpose().map_err(|e| load_err(format!("strands on {}: {e}", o.name)))?;
                let snap = gltf.snapshot();
                let areas: Vec<f64> = of.iter().enumerate().map(|(k, &oi)| crate::strands::area(snap, oi as usize, k, s)).collect();
                let all: f64 = areas.iter().sum::<f64>().max(1e-30);
                for (k, (&oi, a)) in of.iter().zip(&areas).enumerate() {
                    let part = kiln_ir::strands::Strands { count: (f64::from(s.count) * a / all).round() as u32, ..s.clone() };
                    let mat = s.mat.and_then(|m| material_of.get(&m).copied());
                    crate::strands::add(gltf.snapshot_mut(), oi as usize, k, &part, mat, map.as_ref(), &o.name);
                }
            }
        }
        if scene.world.fog.is_some_and(|g| g.height > 0.0) && !scene.world.fog_over.is_empty() {
            let on: Vec<usize> = scene.below(&scene.world.fog_over).iter().filter_map(|i| objects_of.get(i)).flatten().map(|o| *o as usize).collect();
            let land = crate::fog::land(&gltf.snapshot().scene, &on);
            let snap = gltf.snapshot_mut();
            if land.is_none() {
                snap.warnings.push("world fog_over=: these objects have no ground to lie on, the fog lies above z = 0".into());
            }
            snap.scene.kiln_fog.land = land;
        }
        gltf.snapshot_mut().scene.kiln_fog.clouds = crate::fog::clouds(scene);
        // the sun of a sky is seen in it
        let of_sky = scene.world.sky.and_then(|_| scene.objects.iter().find(|o| matches!(&o.kind, ObjKind::Light(l) if l.sky)));
        let snap = gltf.snapshot_mut();
        snap.scene.kiln_fog.sun_disc = of_sky.and_then(|o| snap.scene.lights.iter().position(|l| l.name == o.name)).map(|i| i as u32);
        let mut splats = vec![];
        let mut read: HashMap<Id, Option<std::sync::Arc<_>>> = HashMap::new();
        for o in &scene.objects {
            let ObjKind::Mesh(mi) = &o.kind else { continue };
            let Some(m) = scene.mesh(mi.mesh) else { continue };
            let kiln_ir::MeshSrc::Ref(r) = &m.src else { continue };
            if let std::collections::hash_map::Entry::Vacant(e) = read.entry(m.id) {
                let s = kiln_io::load::splats(assets, r).map_err(|e| load_err(format!("mesh {}: {e}", m.name)))?;
                e.insert(s.map(std::sync::Arc::new));
            }
            let Some(Some(data)) = read.get(&m.id) else { continue };
            let tint = m.mats.first().and_then(|id| scene.materials.iter().find(|x| x.id == *id)).map_or([1.0; 3], |x| [x.base[0], x.base[1], x.base[2]]);
            for &object in objects_of.get(&o.id).into_iter().flatten() {
                splats.push(crate::splats::Bound { object: object as usize, data: data.clone(), tint });
            }
        }
        // the films come after the scene's own objects
        let films: Vec<(usize, usize)> = gltf.object_nodes().to_vec();
        let liquid = crate::liquid::bind(gltf.snapshot_mut(), liquid, |id| films.iter().filter(|(_, ni)| ex.nodes.get(*ni) == Some(&id)).map(|(oi, _)| *oi).collect());
        // keys of its line show and hide it
        for b in &liquid {
            objects_of.entry(b.surface()).or_default().push(b.object as u32);
        }
        // and those of a sea its drops
        for (b, (o, _)) in seas.iter().filter_map(|b| Some((b, b.spray?))) {
            objects_of.entry(b.from.host).or_default().push(o as u32);
        }
        let of = |id: Id| {
            (scene.object(id).map(|o| o.name.clone()).unwrap_or_default(), objects_of.get(&id).cloned().unwrap_or_default())
        };
        let gas = gas.into_iter().map(|g| crate::gas::Bound { objects: objects_of.get(&g.object).map_or(vec![], |v| v.iter().map(|i| *i as usize).collect()), gas: g }).collect();
        let lamps = Lamps::new(&gltf.snapshot().scene, std::mem::take(&mut ex.lights), std::mem::take(&mut ex.shown), of);
        let mut src = Self {
            lut,
            gas,
            liquid,
            reel: reel.map(|r| crate::reel::Bound::new(r, &gltf.snapshot().scene)),
            comp,
            gltf,
            prev: scene.clone(),
            opts: opts.clone(),
            objects_of,
            material_of,
            levels: assets.leveled,
            plain: None,
            clouds,
            splats,
            seas,
            lens: Lens::new(scene, std::mem::take(&mut ex.camera_tracks)),
            lamps,
        };
        if !g.dynamic_all {
            own_place(src.gltf.snapshot_mut());
        }
        let told = &mut src.gltf.snapshot_mut().warnings;
        told.extend(kiln_ir::keys::idle(scene));
        told.extend(kiln_ir::matgraph::idle_channels(scene));
        drop(t);
        src.start_look();
        src.thin_strands();
        Ok(src)
    }

    /// [`IrOptions::only`].
    fn thin_strands(&mut self) {
        let Some((frames, size)) = self.opts.only.clone() else {
            return;
        };
        let Some(mut seen) = crate::strands::Seen::new(&self.gltf.snapshot().scene) else {
            return;
        };
        let _t = kiln_io::times::step("strands in no picture");
        let tl = self.gltf.snapshot().timeline;
        let len = self.shutter() / tl.fps.max(1e-6);
        for f in frames {
            let mid = tl.time_of(f);
            if self.stereo(mid).is_some() {
                return;
            }
            for k in if len > 0.0 {
                &[-0.5, 0.0, 0.5][..]
            } else {
                &[0.0]
            } {
                let mut d = FrameDeltas::default();
                self.sample_shutter(mid, mid + len * k, &mut d);
                if !seen.look(self.gltf.snapshot(), &d, size) {
                    return;
                }
            }
        }
        seen.thin(&mut self.gltf.snapshot_mut().scene);
    }

    /// The camera the IR asks for, over the glTF one. False when the glTF camera says it all.
    fn lens_at(&mut self, centre: f64, t: f64, out: &mut FrameDeltas) -> bool {
        let s = &self.prev;
        let fps = self.gltf.snapshot().timeline.fps;
        let r = s.render.res.map(|v| v.max(1) as f32);
        let aspect = self.opts.gltf.aspect.unwrap_or(r[0] / r[1]);
        let base = out.camera.unwrap_or(self.gltf.snapshot().scene.camera);
        let node = |id: Id| {
            s.objects
                .iter()
                .position(|o| o.id == id)
                .and_then(|ni| self.gltf.node_world(ni))
        };
        let Some((cam, rays)) =
            self.lens
                .camera(s, [centre, t].map(|t| (t * fps) as f32), aspect, base, node)
        else {
            return false;
        };
        out.camera = Some(cam);
        out.rays = rays;
        true
    }

    fn lamps_at(&self, centre: f64, t: f64, out: &mut FrameDeltas) {
        let snap = self.gltf.snapshot();
        let fps = snap.timeline.fps;
        self.lamps.sample(&snap.scene, [centre, t].map(|t| (t * fps) as f32), fps as f32, out);
    }

    /// The camera that is on at `time`.
    pub(crate) fn camera_at(&self, time: f64) -> Option<Id> {
        self.prev
            .active_camera((time * self.gltf.snapshot().timeline.fps).round() as i32)
    }

    /// `world room_light=` (k132).
    pub(crate) fn room_light(&self) -> bool {
        self.prev.world.room_light
    }

    /// `world photo=`: a part of the sky is a wide lamp for `fast`, so that things throw a soft shadow (k210).
    pub(crate) fn sky_lamp(&self) -> bool {
        in_a_photo(&self.prev)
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
        assets: &mut Assets,
    ) -> std::result::Result<IrEdit, String> {
        if cs.from != self.prev.rev || cs.to != scene.rev {
            return Err(format!(
                "change set rev {}->{} does not follow rev {}",
                cs.from, cs.to, self.prev.rev
            ));
        }
        if scene.reflect() != self.prev.reflect() {
            return Err("the world is reflected otherwise".into());
        }
        // where motion, things made by code, cameras, a sky or a panorama are worked out from the rest of the scene: what
        // the edit changes in what is drawn, not only in what is written
        let made = |s: &Scene| s.needs_bake() || s.has_moves() || s.has_shots() || s.world.sky.is_some() || s.world.pano.is_some();
        let (first, is, drawn);
        let mut plain_now = None;
        let scene_now = scene;
        let (prev, scene, changes) = if made(scene) || made(&self.prev) {
            let mut plain = |s: &Scene| {
                let all = kiln_io::phys::lowered_all(s, assets).map(|(s, c)| (s.into_owned(), c)).map_err(|e| e.to_string());
                assets.reel = None; // the film that runs goes on
                let (gas, liquid) = (std::mem::take(&mut assets.gas), std::mem::take(&mut assets.liquid));
                let seas = std::mem::take(&mut assets.seas);
                all.map(|(s, c)| (s, c, gas, liquid, seas))
            };
            let was = match &self.plain {
                Some(s) => s,
                None => {
                    first = plain(&self.prev)?.0;
                    &first
                }
            };
            let (s, clouds, gas, liquid, seas) = plain(scene)?;
            // the bakes that travel beside the scene
            if clouds.len() != self.clouds.len() || !clouds.iter().zip(&self.clouds).all(|(a, b)| a.same(&b.cloud)) {
                return Err("the particles are others".into());
            }
            if gas.len() != self.gas.len() || !gas.iter().zip(&self.gas).all(|(a, b)| *a == b.gas) {
                return Err("the smoke is another one".into());
            }
            if liquid.len() != self.liquid.len() || !liquid.iter().zip(&self.liquid).all(|(a, b)| b.is(a)) {
                return Err("the liquid is another one".into());
            }
            // (one that is hidden all the time is not on the card)
            if self.seas.iter().any(|b| !seas.contains(&b.from)) {
                return Err("the sea is another one".into());
            }
            is = s;
            drawn = kiln_ir::diff(was, &is);
            plain_now = Some(());
            (was, &is, &drawn.changes)
        } else {
            (&self.prev, scene, &cs.changes)
        };
        let same_objects = scene.objects.len() == prev.objects.len()
            && scene
                .objects
                .iter()
                .zip(&prev.objects)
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
        let to = scene_now;
        let moved: std::collections::HashSet<Id> = changes.iter().filter_map(|c| if let Change::Transform(id) = c { Some(*id) } else { None }).collect();
        // what hangs on something that moves, or is it
        let up = |o: &kiln_ir::Object| o.parent.and_then(|p| node_of.get(&p)).map(|i| &scene.objects[*i]);
        let hangs = |o: &kiln_ir::Object| std::iter::successors(Some(o), |x| up(x)).take(scene.objects.len()).any(|x| moved.contains(&x.id));
        let carried: Vec<&kiln_ir::Object> = scene.objects.iter().filter(|o| !moved.is_empty() && hangs(o)).collect();
        let carries = |what: &dyn Fn(&kiln_ir::Object) -> bool| carried.iter().any(|o| what(o));
        let camera_moves = carries(&|o| matches!(o.kind, ObjKind::Camera(_)));
        // a lamp has no surface that anything lies on or is cut for
        let moves = camera_moves || carries(&|o| matches!(o.kind, ObjKind::Mesh(_)));
        let mut look = carries(&|o| is_cl(o));
        let (mut must, mut glow, mut sky) = (false, vec![], false);
        // `disp=`: cut as fine as the cameras of the timeline see it
        let relief = scene.objects.iter().any(|o| o.disp.is_some());
        if relief && (camera_moves || carries(&|o| o.disp.is_some())) {
            return Err("relief is cut again for where the camera sees it from".into());
        }
        if moves && self.gltf.snapshot().scene.kiln_fog.land.is_some() {
            return Err("the fog lies on the ground again".into());
        }
        if self.levels.is_some() && moves {
            return Err("detail levels are chosen again".into());
        }
        let mut e = IrEdit::default();
        for ch in changes {
            match *ch {
                Change::Transform(id) => {
                    let ni = *node_of
                        .get(&id)
                        .ok_or_else(|| format!("unknown object {id:?}"))?;
                    let o = &scene.objects[ni];
                    if prev.object(id).is_some_and(|p| p.xf.scale != o.xf.scale) {
                        if let Some(f) = scene.objects.iter().find(|f| !f.strands.is_empty() && stands_on(scene, f, id)) {
                            // their lengths are metres in the scene, whatever the scale
                            return Err(format!("strands of {} grow again at the new scale", f.name));
                        }
                    }
                    let pcl = o.parent.and_then(|p| scene.object(p)).is_some_and(is_cl);
                    let (t, r, s) = kiln_io::conv::ir_to_trs(&o.xf, is_cl(o), pcl);
                    e.locals.push((ni, NodeLocal::Trs { t, r, s }));
                }
                Change::Object(id) => {
                    let (Some(a), Some(b)) = (prev.object(id), scene.object(id)) else {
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
                    let (Some(a), Some(b)) = (prev.material(id), scene.material(id)) else {
                        return Err(format!("unknown material {id:?}"));
                    };
                    let mut a2 = a.clone();
                    a2.base = b.base;
                    a2.metal = b.metal;
                    a2.rough = b.rough;
                    let shines = |m: &kiln_ir::Material| m.emit_strength > 0.0 && m.emit.iter().any(|c| *c > 0.0);
                    let glows = (a.emit, a.emit_strength) != (b.emit, b.emit_strength);
                    if glows && shines(a) == shines(b) {
                        (a2.emit, a2.emit_strength) = (b.emit, b.emit_strength);
                    }
                    if a2 != *b || b.toon.is_some() || b.graph.is_some() || b.unlit || !self.splats.is_empty() || a.base[3] != b.base[3] {
                        return Err(format!(
                            "material {} changed beyond base colour / metal / rough / the strength and colour of its glow",
                            b.name
                        ));
                    }
                    let mi = *self
                        .material_of
                        .get(&id)
                        .ok_or_else(|| format!("material {} not uploaded", b.name))?;
                    if glows {
                        glow.push((id, e.deltas.materials.len()));
                    }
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
                Change::Light(id) => {
                    let of = |s: &Scene| match &s.object(id)?.kind {
                        ObjKind::Light(l) => Some((l.clone(), s.object(id)?.name.clone())),
                        _ => None,
                    };
                    let (Some((a, _)), Some((b, name))) = (of(prev), of(scene)) else {
                        return Err(format!("unknown light {id:?}"));
                    };
                    let mut a2 = a.clone();
                    (a2.color, a2.temp, a2.power) = (b.color, b.temp, b.power);
                    (a2.radius, a2.angle, a2.cone, a2.blend) = (b.radius, b.angle, b.cone, b.blend);
                    (a2.size, a2.spread, a2.soft, a2.shadow, a2.soft_falloff) = (b.size, b.spread, b.soft, b.shadow, b.soft_falloff);
                    let shines = |l: &kiln_ir::Light| l.power > 0.0 && l.rgb().iter().any(|c| *c > 0.0);
                    if a2 != b || shines(&a) != shines(&b) {
                        return Err(format!("light {name} is another kind of light, or goes on or off"));
                    }
                    if b.kind == kiln_ir::LightKind::Sun && to.world.sky.is_some_and(|s| s.clouds.is_some()) {
                        return Err(format!("the sun {name} lights the clouds of the sky"));
                    }
                    must = true;
                }
                Change::Camera(id) => {
                    let of = |s: &Scene| match &s.object(id)?.kind {
                        ObjKind::Camera(c) => Some((c.clone(), s.object(id)?.name.clone(), s.object(id)?.moves.clone())),
                        _ => None,
                    };
                    let (Some((a, _, m)), Some((b, name, n))) = (of(prev), of(scene)) else {
                        return Err(format!("unknown camera {id:?}"));
                    };
                    let mut a2 = a.clone();
                    a2.dof.clone_from(&b.dof);
                    // what they come to is in the rest
                    (a2.shot, a2.blur, a2.sharp) = (b.shot.clone(), b.blur, b.sharp);
                    if (relief || self.levels.is_some()) && a2 != b {
                        return Err(format!("relief and detail levels are cut again for camera {name}"));
                    }
                    let coded = |c: &kiln_ir::Camera| c.proj == kiln_ir::Proj::Custom;
                    if coded(&a) != coded(&b) || a.stereo.is_some() != b.stereo.is_some() || m != n {
                        return Err(format!("camera {name} is another kind of camera"));
                    }
                    must = true;
                }
                Change::World => {
                    // clouds are things in the air, and the place around a photo has a lamp of its own
                    let kind = |s: &Scene| (s.world.sky.and_then(|s| s.clouds).is_some(), in_a_photo(s));
                    let (a, b) = (&prev.world, &scene.world);
                    let set = kiln_ir::World { color: b.color, strength: b.strength, hdri: b.hdri.clone(), rot: b.rot, ..a.clone() };
                    if set != *b || kind(&self.prev) != kind(to) || kind(to).0 {
                        return Err("the world changed beyond its light".into());
                    }
                    sky = true;
                }
                ref other => return Err(format!("{other:?} needs a re-upload")),
            }
            e.count += 1;
        }
        if sky {
            // read by the same code as the whole scene
            let mut s = bare(scene, &[]).0;
            s.world.hdri.clone_from(&scene.world.hdri);
            let gltf = read(&s, to, assets, &self.opts).map_err(|e| e.message)?.0;
            e.sky = Some(gltf.snapshot().scene.env.clone());
        }
        look |= must;
        if look || !glow.is_empty() {
            let ids: Vec<Id> = glow.iter().map(|g| g.0).collect();
            let mut read = |s: &Scene, eye: &Scene| {
                let (b, at) = bare(s, &ids);
                let mut r = read(&b, eye, assets, &self.opts).map_err(|e| e.message)?;
                r.0.renumber(&at);
                Ok::<_, String>(r)
            };
            let (was, now) = (read(prev, &self.prev)?.0, read(scene, to)?);
            let pbr = |g: &GltfScene, id: Id| {
                let name = &scene.material(id)?.name;
                let m = g.snapshot().scene.materials.iter().find(|m| m.name == *name)?;
                Some((m.pbr.emission_color, m.pbr.emission_luminance))
            };
            for (id, k) in glow {
                let (mi, p) = &mut e.deltas.materials[k];
                let held = self.gltf.snapshot().scene.materials.get(*mi as usize).map(|m| (m.pbr.emission_color, m.pbr.emission_luminance));
                let (Some(old), Some(new)) = (pbr(&was, id), pbr(&now.0, id)) else {
                    return Err("the glow is made otherwise".into());
                };
                if held != Some(old) {
                    return Err("the glow on the card is another one".into());
                }
                (p.emission_color, p.emission_strength) = (Some(new.0), Some(new.1));
            }
            if look {
                let (gltf, mut ex, ..) = now;
                let plain_light = |g: &GltfScene| g.snapshot().scene.lights.iter().all(|l| l.angular_profile.is_none());
                let kinds = |g: &GltfScene| g.snapshot().scene.lights.iter().map(|l| (std::mem::discriminant(&l.kind), l.name.clone())).collect::<Vec<_>>();
                if self.gltf.same_look(&was) && kinds(&was) == kinds(&gltf) && plain_light(&was) && plain_light(&gltf) {
                    let of = |id: Id| (scene.object(id).map(|o| o.name.clone()).unwrap_or_default(), self.objects_of(id).to_vec());
                    let lamps = Lamps::new(&gltf.snapshot().scene, std::mem::take(&mut ex.lights), std::mem::take(&mut ex.shown), of);
                    e.look = Some(Look { gltf, lamps });
                } else if must {
                    // a lamp that only moved goes on as before
                    return Err("the lights or the camera are not what the scene alone says".into());
                }
            }
        }
        e.plain = plain_now.map(|()| scene.clone());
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

    pub(crate) fn comp(&self) -> Option<std::rc::Rc<kiln_comp::Graph>> {
        self.comp.clone()
    }

    /// [`Scene::is_drawn`] of the scene as it was given.
    pub(crate) fn is_drawn(&self) -> bool {
        self.prev.is_drawn()
    }

    /// Record `scene` as the current state after an in-place apply.
    pub(crate) fn set_ir(&mut self, scene: &Scene, plain: Option<Scene>) {
        self.prev = scene.clone();
        self.plain = plain;
        let keys = std::mem::take(&mut self.lens.keys);
        self.lens = Lens::new(scene, keys);
    }

    /// [`GltfScene::number_moved`], after [`IrSource::commit_locals`].
    pub(crate) fn number_moved(&mut self) -> Vec<(usize, u32)> {
        self.gltf.number_moved()
    }

    /// The world lights the scene as the edit has it.
    pub(crate) fn set_env(&mut self, env: jolteon_ir::EnvConfig) {
        self.gltf.snapshot_mut().scene.env = env;
    }

    /// The materials glow as the edit has it, for the next edit to start from.
    pub(crate) fn set_glow(&mut self, all: &[(u32, MaterialParams)]) {
        let to = &mut self.gltf.snapshot_mut().scene.materials;
        for (i, p) in all {
            if let (Some(m), Some(c), Some(l)) = (to.get_mut(*i as usize), p.emission_color, p.emission_strength) {
                (m.pbr.emission_color, m.pbr.emission_luminance) = (c, l);
            }
        }
    }

    /// Shine and look as in the edited scene ([`IrSource::set_ir`] first), like a scene that was loaded with them.
    /// Returns the lights that are others, as they were and as they are.
    pub(crate) fn relight(&mut self, l: Look) -> Vec<(usize, jolteon_ir::Light, jolteon_ir::Light)> {
        let was = self.gltf.snapshot().scene.lights.clone();
        self.gltf.take_look(l.gltf);
        self.lamps = l.lamps;
        self.start_look();
        let now = self.gltf.snapshot().scene.lights.iter().cloned();
        was.into_iter().zip(now).enumerate().filter(|(_, (a, b))| format!("{a:?}") != format!("{b:?}")).map(|(k, (a, b))| (k, a, b)).collect()
    }

    /// Rays for a camera that looks along a table: before the upload, as its size stays.
    pub(crate) fn look_along(&mut self, rays: Vec<[[f32; 4]; 2]>) {
        self.gltf.snapshot_mut().scene.kiln_rays = Some(std::sync::Arc::new(jolteon_ir::KilnRays { rays }));
    }

    /// What the shot starts with, also the size of a ray table on the GPU.
    fn start_look(&mut self) {
        let mut d = FrameDeltas::default();
        let tl = self.gltf.snapshot().timeline;
        let t = tl.time_of(tl.start);
        self.gltf.sample(t, &mut d);
        if self.lens_at(t, t, &mut d) {
            let s = &mut self.gltf.snapshot_mut().scene;
            s.camera = d.camera.unwrap_or(s.camera);
            s.kiln_rays = d.rays;
        }
    }
}

impl SceneSource for IrSource {
    fn snapshot(&self) -> &SceneSnapshot {
        self.gltf.snapshot()
    }
    fn uploaded(&mut self) {
        crate::source::uploaded(&mut self.gltf.snapshot_mut().scene);
    }
    fn sample(&mut self, t: f64, out: &mut FrameDeltas) {
        self.gltf.sample(t, out);
        self.lens_at(t, t, out);
        self.lamps_at(t, t, out);
    }
    fn sample_shutter(&mut self, centre: f64, t: f64, out: &mut FrameDeltas) {
        self.gltf.sample_shutter(centre, t, out);
        self.lens_at(centre, t, out);
        self.lamps_at(centre, t, out);
    }
    fn shutter(&self) -> f64 {
        f64::from(self.prev.shutter())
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

    /// A plain lens comes from the glTF, any other from [`Lens`]: neither cuts what is near unless `clip=` says so, moving or not.
    #[test]
    fn only_a_written_clip_cuts_what_is_near() {
        for lens in ["", " shift=0.1,0"] {
            for (clip, near) in [("", kiln_ir::Camera::FREE), (" clip=0.1..1000", 0.1), (" clip=0.02..50", 0.02)] {
                for keys in ["", "clip go\ntrack go C.pos linear 0:0,-5,0 10:0,-4,0\n"] {
                    let s = kiln_lang::parse(&format!("kiln 1\nscene s\nmesh m cube\nobj Box mesh=m\ncam C pos=0,-5,0 rot=90,0,0{lens}{clip}\n{keys}")).unwrap();
                    let mut src = IrSource::new(&s, &mut Assets::new("."), &IrOptions::default()).unwrap();
                    let mut d = FrameDeltas::default();
                    src.sample(0.1, &mut d);
                    let got = [src.snapshot().scene.camera.z_near, d.camera.map_or(near, |c| c.z_near)];
                    assert_eq!(got, [near; 2], "{lens}{clip} {keys}");
                }
            }
        }
    }

    #[test]
    fn bounce_limits_reach_the_path_tracer() {
        let limits = |s: &Scene| {
            let src = IrSource::new(s, &mut Assets::new("."), &IrOptions::default()).unwrap();
            let c = src.snapshot().scene.cycles_sampling.unwrap();
            assert_eq!(c.indirect_clamp, 10.0);
            (c.max_bounces, c.bounce_limits.unwrap())
        };
        let mut s = scene();
        assert_eq!(limits(&s), (12, [4, 4, 12]));
        s.render.bounces = Some([5, 2, 2, 3, 8]);
        assert_eq!(limits(&s), (5, [2, 2, 3]));
        s.render.extras.insert("cycles".into(), serde_json::json!({"glossy_bounces": 9}));
        assert_eq!(limits(&s), (5, [2, 9, 3]));
        // glass wants longer paths, here as in Blender mode
        let mut s = scene();
        let id = s.alloc_id();
        s.materials.push(kiln_ir::Material::new(id, "glass"));
        s.materials[0].transmission = 1.0;
        assert_eq!(limits(&s), (16, [4, 16, 16]));
    }

    /// In fast mode a ray goes on through the far walls of a glass by a graph if all of it is glass (k188). Where the graph reads a
    /// value of the line that a picture changes, a part of it may be solid.
    #[test]
    fn a_graph_makes_all_of_a_thing_glass_only_if_no_part_can_be_solid() {
        for (line, graph, want) in [
            ("", "obj.x > -9", true),
            ("", "obj.x > 0", false),
            ("base=1,1,1", "base.x", true),
            ("base=0,1,1", "base.x", false),
            ("metal=1", "1 - metal", false),
            ("base_tex=\"pine_bark.jpg\"", "obj.x > -9", true),
            ("base=1,1,1 base_tex=\"pine_bark.jpg\"", "base.x - base.y < 0.3", false),
            ("base=1,1,1 mr_tex=\"pine_bark.jpg\"", "base.x", true),
            ("base=1,1,1 vcol=true", "base.x", false),
            ("metal=0 mr_tex=\"pine_bark.jpg\"", "1 - metal", false),
            ("emit=1,1,1 emit_tex=\"pine_bark.jpg\"", "emit.x", false),
        ] {
            let text = format!("kiln 1\nscene s\nmat G {{ transmission = {graph} }} {line}\nmesh m cube mat=G\nobj Box mesh=m\nobj Two mesh=m pos=2,0,0\ncam C pos=0,-5,0 rot=90,0,0\n");
            let s = kiln_lang::parse(&text).unwrap();
            let src = IrSource::new(&s, &mut Assets::new("../kiln-io/tests/fixtures"), &IrOptions::default()).unwrap();
            let flags = src.snapshot().scene.materials.iter().find(|m| m.name == "G").unwrap().pbr.flags;
            assert_ne!(flags & jolteon_ir::LOBE_GRAPH_GLASS, 0, "{text}");
            assert_eq!(flags & jolteon_ir::LOBE_ALL_GLASS != 0, want, "{text}");
        }
    }

    /// A solid plate of two large triangles beside a ball of a thousand small ones, which points spread over the list all miss.
    #[test]
    fn a_large_solid_part_among_small_triangles_is_found() {
        for (end, want) in [(9, true), (3, false)] {
            let text = format!("kiln 1\nscene s\nmat G {{ transmission = pos.x < {end} }}\nmesh ball sphere mat=G\nmesh plate plane mat=G\nobj Ball mesh=ball\nobj Plate mesh=plate pos=5,0,0\ncam C pos=0,-5,0 rot=90,0,0\n");
            let s = kiln_lang::parse(&text).unwrap();
            let src = IrSource::new(&s, &mut Assets::new("."), &IrOptions::default()).unwrap();
            let flags = src.snapshot().scene.materials.iter().find(|m| m.name == "G").unwrap().pbr.flags;
            assert_eq!(flags & jolteon_ir::LOBE_ALL_GLASS != 0, want, "{text}");
        }
    }

    /// `kiln view` tells the session that the camera moved, looks from elsewhere, and comes back with the next frame.
    #[test]
    fn a_camera_that_was_edited_is_part_of_every_frame() {
        let mut s = scene();
        let mut c = Object::new(Id(0), "C");
        c.kind = ObjKind::Camera(kiln_ir::Camera::default());
        c.xf.pos = [0.0, -6.0, 1.5];
        let c = s.add_object(c);
        let mut src = IrSource::new(&s, &mut Assets::new("."), &IrOptions::default()).unwrap();
        let mut d = FrameDeltas::default();
        src.sample(0.0, &mut d);
        assert!(d.camera.is_none(), "a camera that stands is not in the frames");
        let cs = ChangeSet { from: s.rev, to: s.rev, changes: vec![Change::Transform(c)] };
        let mut e = src.plan(&s, &cs, &mut Assets::new(".")).unwrap();
        src.commit_locals(&e.locals).unwrap();
        src.set_ir(&s, e.plain.take());
        src.relight(e.look.take().expect("the edit is about a camera"));
        d.clear();
        src.sample(0.0, &mut d);
        let (now, own) = (d.camera.expect("in every frame"), src.snapshot().scene.camera);
        assert!((now.pos - own.pos).len() < 1e-5 && (now.target - own.target).len() < 1e-4, "{now:?} {own:?}");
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
        let e = src.plan(&s1, &cs, &mut Assets::new(".")).unwrap();
        assert_eq!((e.locals.len(), e.count), (1, 1));
        // glTF space is Y-up: Blender (x, y, z) -> glTF (x, z, -y).
        if let NodeLocal::Trs { t, .. } = e.locals[0].1 {
            assert_eq!(t, [1.0, 3.0, -2.0]);
        } else {
            panic!("expected TRS");
        }
        // What a light is set to stays on the card; a light that goes out needs a re-upload, a stale change set too.
        let key = s1.find(kiln_ir::Kind::Object, "Key").unwrap();
        let mut s2 = s1.clone();
        let mut tx = s2.begin();
        if let ObjKind::Light(l) = &mut tx.object(key).unwrap().kind {
            l.power = 500.0;
        }
        let cs2 = tx.commit().unwrap();
        let cs2 = ChangeSet { from: cs.from, ..cs2 };
        let e = src.plan(&s2, &cs2, &mut Assets::new(".")).unwrap();
        assert!(e.look.is_some() && e.count == 1);
        let mut s3 = s1.clone();
        let mut tx = s3.begin();
        if let ObjKind::Light(l) = &mut tx.object(key).unwrap().kind {
            l.power = 0.0;
        }
        let cs3 = ChangeSet { from: cs.from, ..tx.commit().unwrap() };
        assert!(src.plan(&s3, &cs3, &mut Assets::new(".")).is_err());
        assert!(src
            .plan(
                &s1,
                &ChangeSet {
                    from: 7,
                    to: 8,
                    changes: vec![]
                },
                &mut Assets::new(".")
            )
            .is_err());
    }

    /// `mat vary=`: a copy has its number from its place, also when an edit moves it there.
    #[test]
    fn a_moved_copy_has_the_number_of_its_place() {
        let at = |x: f32| {
            let t = format!(
                "kiln 1\nscene s\nmat M vary=1\nmesh m cube mat=M\nobj A mesh=m\nobj B mesh=m pos=1.5,0,0\nobj Hub pos={x},0,0\n\
                 obj C mesh=m parent=Hub\ncam Cam pos=0,-5,0 rot=90,0,0\n"
            );
            kiln_lang::parse(&t).unwrap()
        };
        let load = |s: &Scene| IrSource::new(s, &mut Assets::new("."), &IrOptions::default()).unwrap();
        let numbers = |s: &IrSource| s.snapshot().scene.objects.iter().map(|o| o.kiln_vary).collect::<Vec<_>>();
        let (here, there) = (at(3.0), at(40.0));
        let (mut src, want) = (load(&here), numbers(&load(&there)));
        assert_ne!(numbers(&src), want, "does the place matter?");
        let e = src.plan(&there, &kiln_ir::diff(&here, &there), &mut Assets::new(".")).unwrap();
        src.commit_locals(&e.locals).unwrap();
        assert_eq!(src.number_moved().len(), 1);
        assert_eq!(numbers(&src), want);
        assert!(src.number_moved().is_empty());
    }

    /// Leaves that see less sky wear the material of the others: an edit in place reaches them.
    #[test]
    fn an_edit_of_a_leaf_reaches_the_dark_ones() {
        let mut s = scene();
        let leaf = s.alloc_id();
        s.materials.push(kiln_ir::Material::new(leaf, "leaf"));
        let face = kiln_ir::PrimData {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uv0: vec![[66.1, 0.1], [66.9, 0.1], [66.5, 0.9]],
            colors: vec![[1.0; 4]; 3],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        s.meshes[0].src = MeshSrc::Inline(Box::new(kiln_ir::MeshData { prims: vec![face] }));
        s.meshes[0].mats = vec![leaf];
        s.meshes[0].extras.insert("part".into(), "tree?kind=oak".into());
        let src = IrSource::new(&s, &mut Assets::new("."), &IrOptions::default()).unwrap();
        assert_eq!(crate::open::shaded(&src.snapshot().scene).len(), 1);
        let mut to = s.clone();
        let mut tx = to.begin();
        tx.material(leaf).unwrap().base = [0.1, 0.5, 0.7, 1.0];
        let cs = tx.commit().unwrap();
        let e = src.plan(&to, &cs, &mut Assets::new(".")).unwrap();
        let got: Vec<_> = e.deltas.materials.iter().map(|d| d.1.base_color).collect();
        assert_eq!((e.count, got), (1, vec![Some([0.1, 0.5, 0.7])]));
    }

    /// Strand lengths are metres in the scene: a new scale of the body or of what it hangs on needs new strands, a new
    /// place does not.
    #[test]
    fn a_new_scale_grows_the_strands_again() {
        let mut s0 = scene();
        let bx = s0.find(kiln_ir::Kind::Object, "Box").unwrap();
        let key = s0.find(kiln_ir::Kind::Object, "Key").unwrap();
        let hub = s0.add_object(Object::new(Id(0), "Hub"));
        let body = s0.objects.iter_mut().find(|o| o.id == bx).unwrap();
        body.strands = vec![kiln_ir::strands::Strands { count: 10, ..Default::default() }];
        body.parent = Some(hub);
        let src = IrSource::new(&s0, &mut Assets::new("."), &IrOptions::default()).unwrap();
        let plan = |id: Id, scale: f32| {
            let mut s = s0.clone();
            let mut tx = s.begin();
            let mut xf = s0.object(id).unwrap().xf;
            (xf.pos, xf.scale) = ([1.0, 2.0, 3.0], [scale; 3]);
            tx.set_xf(id, xf).unwrap();
            let cs = tx.commit().unwrap();
            src.plan(&s, &cs, &mut Assets::new(".")).map(|_| ())
        };
        for (id, fur) in [(bx, true), (hub, true), (key, false)] {
            assert!(plan(id, 1.0).is_ok(), "{id:?}");
            assert_eq!(plan(id, 2.0).is_err_and(|e| e.contains("strands of Box")), fur, "{id:?}");
        }
    }
}

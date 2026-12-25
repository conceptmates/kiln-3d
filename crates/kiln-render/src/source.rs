//! The seam between scene providers and the renderer.
//!
//! A [`SceneSource`] hands the renderer one static [`SceneSnapshot`] (uploaded once) and, for any time `t`,
//! the absolute state of everything that animates as [`FrameDeltas`]. Deltas are absolute values, not
//! increments, so frames can be rendered in any order. The glTF provider ([`crate::GltfScene`]) is the first
//! source; a `kiln-ir` adapter (scene IR + `ChangeSet`s) is meant to be the second.

use jolteon_gpu::{DeformInput, DeformMesh};
use jolteon_ir::{Camera, Light, LightKind, Mat4, Scene, Vec3};

/// Owned GPU deformation inputs of a snapshot (skinned and morphed meshes), concatenated per mesh.
/// Layouts follow [`jolteon_gpu::DeformInput`].
#[derive(Clone, Debug, Default)]
pub struct DeformSpec {
    pub meshes: Vec<DeformMesh>,
    /// 3 per vertex: rest position, normal, tangent.
    pub rest: Vec<[f32; 4]>,
    /// 2 per vertex: up to 8 joint indices relative to the mesh's `joint_base`.
    pub joints: Vec<[u32; 4]>,
    /// 2 per vertex: matching weights.
    pub weights: Vec<[f32; 4]>,
    /// 3 per target-vertex: position, normal, tangent deltas.
    pub morph_deltas: Vec<[f32; 4]>,
    /// Joint matrices over all skins.
    pub joint_count: usize,
    /// Morph weights over all meshes.
    pub morph_weight_count: usize,
}

impl DeformSpec {
    /// No skinned or morphed mesh.
    ///
    /// ```
    /// assert!(kiln_render::DeformSpec::default().is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty()
    }

    /// Deformed vertices per frame.
    ///
    /// ```
    /// let mut d = kiln_render::DeformSpec::default();
    /// d.rest = vec![[0.0; 4]; 6];
    /// assert_eq!(d.vertex_count(), 2);
    /// ```
    pub fn vertex_count(&self) -> usize {
        self.rest.len() / 3
    }

    /// Borrowed view for [`jolteon_gpu::ResidentScene::attach_deform`].
    ///
    /// ```
    /// let d = kiln_render::DeformSpec::default();
    /// assert_eq!(d.as_input().meshes.len(), 0);
    /// ```
    pub fn as_input(&self) -> DeformInput<'_> {
        DeformInput {
            meshes: &self.meshes,
            rest: &self.rest,
            joints: &self.joints,
            weights: &self.weights,
            morph_deltas: &self.morph_deltas,
            joint_count: self.joint_count,
            morph_weight_count: self.morph_weight_count,
        }
    }
}

/// Frame range and rate of a source (frames are inclusive; frame `f` is time `f / fps`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timeline {
    pub fps: f64,
    pub start: i64,
    pub end: i64,
}

impl Timeline {
    /// Time in seconds of `frame`.
    ///
    /// ```
    /// let tl = kiln_render::Timeline { fps: 30.0, start: 0, end: 59 };
    /// assert_eq!(tl.time_of(15), 0.5);
    /// assert_eq!(tl.frames(), 60);
    /// ```
    pub fn time_of(&self, frame: i64) -> f64 {
        frame as f64 / self.fps.max(1e-6)
    }

    /// Number of frames in the range.
    pub fn frames(&self) -> usize {
        (self.end - self.start + 1).max(0) as usize
    }
}

/// The static scene a source hands to the renderer once.
pub struct SceneSnapshot {
    /// Short name for labels and logs.
    pub name: String,
    /// Renderer scene: meshes, materials, textures, lights, camera, environment.
    pub scene: Scene,
    /// Per scene object: changes per frame (own TLAS instance, never coalesced).
    pub dynamic: Vec<bool>,
    /// Skinned / morphed meshes (their objects must be `dynamic` too).
    pub deform: DeformSpec,
    pub timeline: Timeline,
    /// Non-fatal load diagnostics.
    pub warnings: Vec<String>,
}

impl SceneSnapshot {
    /// Per scene object: has deformed vertices.
    ///
    /// ```
    /// let snap = kiln_render::SceneSnapshot::from_scene("empty", jolteon_ir::Scene::default());
    /// assert!(snap.deform_mask().is_empty());
    /// ```
    pub fn deform_mask(&self) -> Vec<bool> {
        let mut mask = vec![false; self.scene.objects.len()];
        for m in &self.deform.meshes {
            if let Some(v) = mask.get_mut(m.object) {
                *v = true;
            }
        }
        for s in &self.scene.kiln_strands {
            mask[s.object] = true;
        }
        mask
    }

    /// A static snapshot of `scene` (nothing animates; 1 frame at 30 fps).
    ///
    /// ```
    /// let snap = kiln_render::SceneSnapshot::from_scene("s", jolteon_ir::Scene::default());
    /// assert_eq!(snap.timeline.frames(), 1);
    /// ```
    pub fn from_scene(name: impl Into<String>, scene: Scene) -> Self {
        let n = scene.objects.len();
        Self {
            name: name.into(),
            scene,
            dynamic: vec![false; n],
            deform: DeformSpec::default(),
            timeline: Timeline {
                fps: 30.0,
                start: 0,
                end: 0,
            },
            warnings: Vec::new(),
        }
    }
}

/// The GPU has `scene`: let go of what only the upload needed, the points of strands and the pixels of pictures.
pub(crate) fn uploaded(scene: &mut Scene) {
    crate::strands::forget(scene);
    for t in &mut scene.textures {
        (t.rgba8, t.rgba32f) = Default::default();
    }
}

/// Animated state of one light (Z-up world).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightState {
    pub pos: Vec3,
    /// Direction the light shines toward.
    pub dir: Vec3,
    pub up: Vec3,
    pub color: Vec3,
    /// Watts (point / spot / area) or W/m² (sun), as in the snapshot's lights.
    pub power: f32,
    /// Its sizes: radius, cone, angle, sides.
    pub kind: LightKind,
}

impl LightState {
    /// The state `l` is in.
    pub fn of(l: &Light) -> LightState {
        LightState { pos: l.pos, dir: l.dir, up: l.up, color: l.color, power: l.power, kind: l.kind }
    }
}

/// Animated material parameters; `None` keeps the snapshot value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MaterialParams {
    pub base_color: Option<[f32; 3]>,
    pub metalness: Option<f32>,
    pub roughness: Option<f32>,
    pub emission_color: Option<[f32; 3]>,
    pub emission_strength: Option<f32>,
}

/// Absolute state of everything animated at one time. Empty fields mean "unchanged".
#[derive(Clone, Debug, Default)]
pub struct FrameDeltas {
    /// `(object, object-to-world)` in Z-up world; objects must be `dynamic` in the snapshot.
    pub transforms: Vec<(u32, Mat4)>,
    /// `(object, visible)`.
    pub visibility: Vec<(u32, bool)>,
    /// Skinning matrices of every skin, 3 rows (of a 3x4 matrix) per joint; empty = unchanged.
    pub joint_rows: Vec<[f32; 4]>,
    /// Every morph weight of the snapshot's deform spec; empty = unchanged.
    pub morph_weights: Vec<f32>,
    pub camera: Option<Camera>,
    /// The ray table of `camera`, if its rays are written as code.
    pub rays: Option<std::sync::Arc<jolteon_ir::KilnRays>>,
    /// `(light index, state)`.
    pub lights: Vec<(u32, LightState)>,
    /// `(material index, params)`.
    pub materials: Vec<(u32, MaterialParams)>,
}

impl FrameDeltas {
    /// Reset to "nothing changed", keeping allocations.
    ///
    /// ```
    /// let mut d = kiln_render::FrameDeltas::default();
    /// d.morph_weights.push(1.0);
    /// d.clear();
    /// assert!(d.is_empty());
    /// ```
    pub fn clear(&mut self) {
        self.transforms.clear();
        self.visibility.clear();
        self.joint_rows.clear();
        self.morph_weights.clear();
        self.camera = None;
        self.rays = None;
        self.lights.clear();
        self.materials.clear();
    }

    /// Nothing changes.
    pub fn is_empty(&self) -> bool {
        self.camera.is_none() && !self.changes_scene()
    }

    /// `d` on top of this: what both name is as `d` has it.
    pub(crate) fn add(&mut self, d: &FrameDeltas) {
        if d.is_empty() {
            return;
        }
        fn over<T: Copy>(to: &mut Vec<(u32, T)>, d: &[(u32, T)], both: impl Fn(T, T) -> T) {
            let mut at: std::collections::HashMap<u32, usize> = to.iter().enumerate().map(|(k, x)| (x.0, k)).collect();
            for &(i, v) in d {
                match at.get(&i) {
                    Some(&k) => to[k].1 = both(to[k].1, v),
                    None => {
                        at.insert(i, to.len());
                        to.push((i, v));
                    }
                }
            }
        }
        over(&mut self.transforms, &d.transforms, |_, v| v);
        over(&mut self.visibility, &d.visibility, |_, v| v);
        over(&mut self.lights, &d.lights, |_, v| v);
        over(&mut self.materials, &d.materials, |a, b| MaterialParams {
            base_color: b.base_color.or(a.base_color),
            metalness: b.metalness.or(a.metalness),
            roughness: b.roughness.or(a.roughness),
            emission_color: b.emission_color.or(a.emission_color),
            emission_strength: b.emission_strength.or(a.emission_strength),
        });
        if !d.joint_rows.is_empty() {
            self.joint_rows.clone_from(&d.joint_rows);
        }
        if !d.morph_weights.is_empty() {
            self.morph_weights.clone_from(&d.morph_weights);
        }
        if d.camera.is_some() {
            (self.camera, self.rays) = (d.camera, d.rays.clone());
        }
    }

    /// Something besides the camera changes (so temporal history must not be reused).
    ///
    /// ```
    /// let mut d = kiln_render::FrameDeltas::default();
    /// d.camera = Some(jolteon_ir::Camera::default());
    /// assert!(!d.changes_scene() && !d.is_empty());
    /// ```
    pub fn changes_scene(&self) -> bool {
        !(self.transforms.is_empty()
            && self.visibility.is_empty()
            && self.joint_rows.is_empty()
            && self.morph_weights.is_empty()
            && self.lights.is_empty()
            && self.materials.is_empty())
    }
}

/// A scene provider: one static snapshot plus random-access animated state.
pub trait SceneSource {
    /// The static scene, uploaded once by [`crate::Session::load`].
    fn snapshot(&self) -> &SceneSnapshot;
    /// Everything is on the GPU: let go of what only the upload needed.
    fn uploaded(&mut self) {}
    /// Fill `out` with the absolute state of every animated property at `t` seconds (`out` arrives cleared).
    fn sample(&mut self, t: f64, out: &mut FrameDeltas);
    /// The state at `t`, a moment of the shutter interval around `centre` (motion blur). Held (constant) keys keep
    /// their value at `centre`, so a cut or a teleport on a frame does not smear. Default: [`SceneSource::sample`].
    fn sample_shutter(&mut self, centre: f64, t: f64, out: &mut FrameDeltas) {
        let _ = centre;
        self.sample(t, out);
    }
    /// Shutter time in frames, centred on the frame (0 = no motion blur), as Blender's Motion Blur > Shutter.
    fn shutter(&self) -> f64 {
        0.0
    }
}

/// A source that never animates.
///
/// ```
/// use kiln_render::{FrameDeltas, SceneSource, StaticSource};
/// let mut s = StaticSource::new(kiln_render::SceneSnapshot::from_scene("s", jolteon_ir::Scene::default()));
/// let mut d = FrameDeltas::default();
/// s.sample(1.0, &mut d);
/// assert!(d.is_empty());
/// ```
pub struct StaticSource(SceneSnapshot);

impl StaticSource {
    /// Wrap a snapshot.
    pub fn new(snapshot: SceneSnapshot) -> Self {
        Self(snapshot)
    }
}

impl SceneSource for StaticSource {
    fn snapshot(&self) -> &SceneSnapshot {
        &self.0
    }
    fn sample(&mut self, _t: f64, _out: &mut FrameDeltas) {}
}

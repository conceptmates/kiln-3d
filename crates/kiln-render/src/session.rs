//! The resident render session: scenes are uploaded once, then every frame only sends what changed
//! (instance transforms, joint matrices, morph weights, camera, lights, material parameters) and the GPU
//! deforms, refits and renders in place.

use crate::error::{gpu_err, input_err, ErrorKind, RenderError, Result};
use crate::frame::{Frame, FrameTiming, Label, Mode, Passes, ENGINE};
use crate::ir::{ApplyReport, IrOptions, IrSource};
use crate::source::{FrameDeltas, SceneSource, Timeline};
use crate::video::{Mp4Writer, VideoOptions, VideoReport};
use jolteon_cpu::env::BakedEnv;
use jolteon_gpu::upload::{pack_lights, pack_materials};
use jolteon_gpu::{
    render_realtime_step_gpu, render_scene_gpu_uploaded, render_scene_gpu_uploaded_glare, GpuContext,
    GpuRealtimeSession, ResidentScene,
};
use jolteon_ir::{Camera, Light, RenderConfig, RenderEngineKind, Scene, ToneMapper};
use kiln_io::glb::Assets;
use std::path::Path;
use std::time::Instant;

/// Largest accepted image side.
pub const MAX_SIDE: u32 = 8192;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// Vulkan devices that are really CPU rasterizers. Kiln never renders on the CPU.
///
/// ```
/// assert!(kiln_render::is_software_device("llvmpipe (LLVM 17.0.6, 256 bits)"));
/// assert!(!kiln_render::is_software_device("NVIDIA GeForce RTX 3050 Laptop GPU"));
/// ```
pub fn is_software_device(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "llvmpipe",
        "lavapipe",
        "swiftshader",
        "softpipe",
        "software rasterizer",
    ]
    .iter()
    .any(|s| n.contains(s))
}

/// Handle of a loaded shot (a resident scene plus its animation source).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShotId(pub usize);

/// What to render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderRequest {
    pub mode: Mode,
    pub width: u32,
    pub height: u32,
    /// Samples per pixel. `pt`: path samples. `fast`: 1 = preview quality (one sample per frame); n > 1 = final
    /// quality (n jittered samples with lens DOF and varying shadow / AO noise, averaged in HDR before bloom and
    /// the view transform, like EEVEE's render samples).
    pub spp: u32,
    /// Overrides the scene's view transform (default: scene value, else AgX).
    pub tonemap: Option<ToneMapper>,
    /// Overrides the scene's exposure (default: scene value, else 0).
    pub exposure_ev: Option<f32>,
    /// Opt-in: go through the one-shot path with CPU post-processing and the render audit. Slow; never used
    /// for playback.
    pub audit: bool,
}

impl RenderRequest {
    /// A fast (realtime) request.
    ///
    /// ```
    /// let r = kiln_render::RenderRequest::fast(1920, 1080);
    /// assert_eq!((r.mode, r.spp, r.audit), (kiln_render::Mode::Fast, 1, false));
    /// ```
    pub fn fast(width: u32, height: u32) -> Self {
        Self {
            mode: Mode::Fast,
            width,
            height,
            spp: 1,
            tonemap: None,
            exposure_ev: None,
            audit: false,
        }
    }

    /// A fast request at final quality: `samples` accumulated samples per frame (1 = preview).
    ///
    /// ```
    /// let r = kiln_render::RenderRequest::fast_final(1920, 1080, 16);
    /// assert_eq!((r.mode, r.spp), (kiln_render::Mode::Fast, 16));
    /// ```
    pub fn fast_final(width: u32, height: u32, samples: u32) -> Self {
        Self {
            spp: samples.max(1),
            ..Self::fast(width, height)
        }
    }

    /// A path-traced request.
    ///
    /// ```
    /// assert_eq!(kiln_render::RenderRequest::pt(64, 64, 128).spp, 128);
    /// ```
    pub fn pt(width: u32, height: u32, spp: u32) -> Self {
        Self {
            mode: Mode::Pt,
            spp: spp.max(1),
            ..Self::fast(width, height)
        }
    }

    /// Check the request.
    ///
    /// ```
    /// assert!(kiln_render::RenderRequest::fast(0, 10).validate().is_err());
    /// assert!(kiln_render::RenderRequest::fast(16, 16).validate().is_ok());
    /// ```
    pub fn validate(&self) -> Result<()> {
        if self.width == 0 || self.height == 0 || self.width > MAX_SIDE || self.height > MAX_SIDE {
            return Err(input_err(format!(
                "size {}x{} outside 1..={MAX_SIDE}",
                self.width, self.height
            )));
        }
        if self.spp == 0 || self.spp > 1024 {
            return Err(input_err("spp must be in 1..=1024"));
        }
        Ok(())
    }

    /// Jolteon render settings for `scene`.
    ///
    /// ```
    /// let mut scene = jolteon_ir::Scene::default();
    /// scene.exposure_ev = Some(0.5);
    /// let c = kiln_render::RenderRequest::fast(320, 180).config(&scene);
    /// assert_eq!((c.width, c.height, c.exposure_ev), (320, 180, 0.5));
    /// assert_eq!(c.engine, jolteon_ir::RenderEngineKind::Realtime);
    /// assert_eq!(c.rt_sharpen, 0.0);
    /// ```
    pub fn config(&self, scene: &Scene) -> RenderConfig {
        RenderConfig {
            width: self.width,
            height: self.height,
            engine: match self.mode {
                Mode::Fast => RenderEngineKind::Realtime,
                Mode::Pt => RenderEngineKind::Path,
            },
            spp: if self.mode == Mode::Pt {
                self.spp.max(1)
            } else {
                1
            },
            tonemap: self
                .tonemap
                .or(scene.view_transform)
                .unwrap_or(ToneMapper::Agx),
            exposure_ev: self.exposure_ev.or(scene.exposure_ev).unwrap_or(0.0),
            // Blender AgX look (jolteon k47; applies only with the AgX view).
            kiln_look: scene.kiln_look,
            bloom_strength: 0.0,
            // Blender EEVEE does not sharpen; Jolteon's realtime default is CAS at 0.35.
            rt_sharpen: 0.0,
            strict: false,
            ..RenderConfig::default()
        }
    }
}

/// One contiguous run of a shot in a sequence: source frames `start .. start + frames`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cut {
    pub shot: ShotId,
    pub start: i64,
    pub frames: usize,
}

/// Facts about a loaded shot.
#[derive(Clone, Debug, PartialEq)]
pub struct ShotInfo {
    pub name: String,
    pub objects: usize,
    pub dynamic_objects: usize,
    pub deform_vertices: usize,
    pub lights: usize,
    pub timeline: Timeline,
    /// Upload (BVH build, buffers, textures, deform setup) wall time.
    pub upload_ms: f64,
    pub upload_bytes: usize,
    pub warnings: Vec<String>,
}

/// GPU memory allocated through the session's device (buffers, acceleration structures, textures).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryStats {
    pub allocated_bytes: u64,
    pub peak_bytes: u64,
}

/// Result of [`Session::render_sequence`].
#[derive(Clone, Debug)]
pub struct SequenceReport {
    pub label: Label,
    pub timings: Vec<FrameTiming>,
    /// Output frame index of the first frame of each cut.
    pub cut_frames: Vec<usize>,
    pub wall_ms: f64,
    pub video: VideoReport,
}

/// Where a shot's scene and animation come from.
enum Src {
    /// Any provider (glTF driver, tests, future sources).
    Dyn(Box<dyn SceneSource>),
    /// A kiln-ir scene (exported in memory, edited through `ChangeSet`s).
    Ir(Box<IrSource>),
}

impl Src {
    fn get(&self) -> &dyn SceneSource {
        match self {
            Src::Dyn(s) => s.as_ref(),
            Src::Ir(s) => s.as_ref(),
        }
    }
    fn get_mut(&mut self) -> &mut dyn SceneSource {
        match self {
            Src::Dyn(s) => s.as_mut(),
            Src::Ir(s) => s.as_mut(),
        }
    }
}

struct Shot {
    source: Src,
    /// Time last set with `set_time` / `set_frame`.
    time: Option<f64>,
    /// Working copy of the snapshot: camera, lights, materials and transforms follow the deltas.
    scene: Scene,
    resident: ResidentScene,
    info: ShotInfo,
    /// k36: index and power of the EEVEE world sun appended at upload (k19), and whether it is lit on the GPU.
    world_sun: Option<(usize, f32)>,
    world_sun_on: bool,
}

impl Shot {
    /// k36: the world sun is EEVEE's (World > Sun). `pt` integrates the full HDRI itself (NEE CDF and escaped rays,
    /// as Cycles does), so with the sun lit the bright region would count twice (hero: +10-25% radiance, hard
    /// shadow). Zeroing its power keeps light indices and buffer sizes; the CDF gives it ~no picks.
    fn set_world_sun(&mut self, on: bool) -> Result<()> {
        if let Some((li, power)) = self.world_sun {
            if self.world_sun_on != on {
                self.scene.lights[li].power = if on { power } else { 0.0 };
                self.resident
                    .write_lights(&pack_lights(&self.scene).0)
                    .map_err(gpu_err)?;
                self.world_sun_on = on;
            }
        }
        Ok(())
    }
}

/// A GPU render session holding any number of resident shots. Not `Send`: one session per thread.
pub struct Session {
    // Field order = drop order: GPU objects before the context.
    rt: Option<GpuRealtimeSession>,
    shots: Vec<Shot>,
    ctx: GpuContext,
    active: Option<usize>,
    scratch: FrameDeltas,
    pending_update_ms: f64,
    device: String,
    camera_override: Option<Camera>,
    pt_seed: u32,
    passes_on: bool,
    passes: Option<Passes>,
    /// kiln-comp for the path tracer's Glare Bloom, on its own wgpu device (jolteon drives Vulkan / Metal
    /// directly, there is no wgpu device to share), made at the first `bloom`; `Err` when that failed (pt then
    /// keeps jolteon's CPU glare).
    comp: Option<std::result::Result<kiln_comp::Comp, String>>,
}

/// jolteon's Glare Bloom (`scene.glare`, the `bloom` line) on kiln-comp: Blender's Glare node, Bloom, quality High.
fn comp_glare(
    c: &mut kiln_comp::Comp,
    rgb: &mut [jolteon_ir::Vec3],
    w: u32,
    h: u32,
    g: &jolteon_ir::GlareBloom,
) -> std::result::Result<(), String> {
    let glare = kiln_comp::Glare {
        clamp: g.maximum > 0.0,
        maximum: g.maximum,
        saturation: g.saturation,
        tint: g.tint,
        ..kiln_comp::Glare::bloom(g.threshold, g.smoothness, g.strength, g.size)
    };
    let mut rgba: Vec<f32> = Vec::with_capacity(rgb.len() * 4);
    for v in rgb.iter() {
        rgba.extend_from_slice(&[v.x, v.y, v.z, 1.0]);
    }
    c.glare_rgba(&mut rgba, w, h, &glare).map_err(|e| e.to_string())?;
    for (v, p) in rgb.iter_mut().zip(rgba.as_chunks::<4>().0) {
        *v = jolteon_ir::Vec3::new(p[0], p[1], p[2]);
    }
    Ok(())
}

/// Camera-space Z per unit of ray distance through the centre of pixel (x, y) of a `w` x `h` image (1 for an
/// orthographic camera), as jolteon's primary rays.
fn z_per_t(cam: &Camera, w: u32, h: u32, x: u32, y: u32) -> f32 {
    if !matches!(cam.projection, jolteon_ir::CameraProjection::Perspective) {
        return 1.0;
    }
    let half_h = (cam.fov_y_deg.to_radians() * 0.5).tan();
    let half_w = half_h * w as f32 / h.max(1) as f32;
    let a = (2.0 * (x as f32 + 0.5) / w as f32 - 1.0 + 2.0 * cam.shift_x) * half_w;
    let b = (1.0 - 2.0 * (y as f32 + 0.5) / h as f32 + 2.0 * cam.shift_y) * half_h;
    1.0 / (1.0 + a * a + b * b).sqrt()
}

impl Session {
    /// Open the GPU (Vulkan with ray queries). Fails with `E_NO_GPU` when there is no usable GPU or the only
    /// device is a CPU rasterizer.
    pub fn new() -> Result<Self> {
        let ctx = GpuContext::new().map_err(|e| {
            RenderError::new(
                ErrorKind::NoGpu,
                format!("no usable Vulkan ray-query GPU: {e}"),
            )
        })?;
        let device = ctx.device_name().to_string();
        if is_software_device(&device) {
            return Err(RenderError::new(
                ErrorKind::NoGpu,
                format!("device '{device}' is a CPU rasterizer; Kiln renders on the GPU only"),
            ));
        }
        Ok(Self {
            rt: None,
            shots: Vec::new(),
            ctx,
            active: None,
            scratch: FrameDeltas::default(),
            pending_update_ms: 0.0,
            device,
            camera_override: None,
            pt_seed: RenderConfig::default().seed,
            passes_on: false,
            passes: None,
            comp: None,
        })
    }

    /// Also produce the compositor passes (normal, depth) with every render, read with [`Session::passes`]. Off
    /// by default (fast mode: one small kernel and a 16 B/pixel readback).
    pub fn set_passes(&mut self, on: bool) {
        self.passes_on = on;
        if !on {
            self.passes = None;
        }
    }

    /// The last render's compositor passes: `None` when passes are off or the last render failed.
    ///
    /// ```no_run
    /// let mut s = kiln_render::Session::new()?;
    /// # let scene = kiln_ir::Scene::new("demo"); let mut assets = kiln_render::Assets::new(".");
    /// s.load(&scene, &mut assets)?;
    /// s.set_passes(true);
    /// let frame = s.render(&kiln_render::RenderRequest::fast(640, 360))?;
    /// let p = s.passes().unwrap();
    /// assert_eq!((p.width, p.height, p.normal.len()), (frame.width, frame.height, 640 * 360));
    /// # Ok::<(), kiln_render::RenderError>(())
    /// ```
    pub fn passes(&self) -> Option<&Passes> {
        self.passes.as_ref()
    }

    /// GPU name.
    pub fn device_name(&self) -> &str {
        &self.device
    }

    /// Load a kiln-ir scene (meshes resolved through `assets`) and keep it resident. The first loaded shot
    /// becomes active. Edit it later with [`Session::apply`].
    pub fn load(&mut self, scene: &kiln_ir::Scene, assets: &mut Assets) -> Result<ShotId> {
        self.load_ir_with(scene, assets, &IrOptions::default())
    }

    /// [`Session::load`] with options.
    pub fn load_ir_with(
        &mut self,
        scene: &kiln_ir::Scene,
        assets: &mut Assets,
        opts: &IrOptions,
    ) -> Result<ShotId> {
        let src = IrSource::new(scene, assets, opts)?;
        let shot = self.upload(Src::Ir(Box::new(src)))?;
        Ok(self.push_shot(shot))
    }

    /// Upload any [`SceneSource`] once and keep it resident (the glTF driver and tests use this). The first
    /// loaded shot becomes active.
    pub fn load_source(&mut self, source: Box<dyn SceneSource>) -> Result<ShotId> {
        let shot = self.upload(Src::Dyn(source))?;
        Ok(self.push_shot(shot))
    }

    fn push_shot(&mut self, shot: Shot) -> ShotId {
        self.shots.push(shot);
        let id = self.shots.len() - 1;
        if self.active.is_none() {
            self.active = Some(id);
        }
        ShotId(id)
    }

    fn upload(&self, source: Src) -> Result<Shot> {
        let t0 = Instant::now();
        let snap = source.get().snapshot();
        let mut scene = snap.scene.clone();
        // EEVEE's World > Sun (Blender defaults: threshold 10, angle 0.526 deg, shadows on): world radiance
        // above the threshold lights the scene as a shadowed sun instead of through the probes (NOTES k19).
        let (env, sun) = BakedEnv::build_kiln(&scene.env, 10.0);
        let mut world_sun = None;
        if let Some(s) = sun {
            let m = s.irradiance.x.max(s.irradiance.y).max(s.irradiance.z);
            world_sun = Some((scene.lights.len(), m));
            scene.lights.push(Light::sun(
                "kiln_world_sun",
                s.dir_to_sun,
                s.irradiance / m,
                m,
                0.526,
            ));
        }
        let mut resident = ResidentScene::upload(
            &self.ctx,
            &scene,
            &env,
            false,
            0,
            &snap.dynamic,
            &snap.deform_mask(),
        )
        .map_err(|e| RenderError::new(ErrorKind::Gpu, format!("upload '{}': {e}", snap.name)))?;
        if !snap.deform.is_empty() {
            resident
                .attach_deform(&self.ctx, &snap.deform.as_input())
                .map_err(gpu_err)?;
        }
        let info = ShotInfo {
            name: snap.name.clone(),
            objects: scene.objects.len(),
            dynamic_objects: snap.dynamic.iter().filter(|d| **d).count(),
            deform_vertices: snap.deform.vertex_count(),
            lights: scene.lights.len(),
            timeline: snap.timeline,
            upload_ms: ms(t0),
            upload_bytes: resident.upload_bytes(),
            warnings: snap.warnings.clone(),
        };
        Ok(Shot {
            source,
            time: None,
            scene,
            resident,
            info,
            world_sun,
            world_sun_on: true,
        })
    }

    /// Apply a kiln-ir edit to the active shot. `scene` is the scene after the edit (`cs` turned the shot's
    /// previous scene into it). Moves, visibility and base colour / metal / rough edits update the resident
    /// scene in place; anything else re-exports and re-uploads this shot (same [`ShotId`], history reset).
    pub fn apply(
        &mut self,
        scene: &kiln_ir::Scene,
        cs: &kiln_ir::ChangeSet,
        assets: &mut Assets,
    ) -> Result<ApplyReport> {
        let i = self.active_index()?;
        let Src::Ir(src) = &mut self.shots[i].source else {
            return Err(input_err(
                "the active shot was not loaded from kiln-ir (use apply_deltas)",
            ));
        };
        let plan = src
            .plan(scene, cs)
            .and_then(|e| src.commit_locals(&e.locals).map(|()| e));
        match plan {
            Ok(e) => {
                src.set_ir(scene);
                self.apply_deltas(&e.deltas)?;
                if !e.locals.is_empty() {
                    let t = match self.shots[i].time {
                        Some(t) => t,
                        None => self.timeline()?.time_of(self.timeline()?.start),
                    };
                    self.set_time(t)?;
                }
                Ok(ApplyReport {
                    incremental: e.count,
                    reloaded: false,
                    reason: None,
                })
            }
            Err(reason) => {
                let opts = src.options().clone();
                let fresh = IrSource::new(scene, assets, &opts)?;
                let shot = self.upload(Src::Ir(Box::new(fresh)))?;
                let time = self.shots[i].time;
                self.shots[i] = shot;
                self.reset_history();
                if let Some(t) = time {
                    self.set_time(t)?;
                }
                Ok(ApplyReport {
                    incremental: 0,
                    reloaded: true,
                    reason: Some(reason),
                })
            }
        }
    }

    fn shot_index(&self, id: ShotId) -> Result<usize> {
        if id.0 < self.shots.len() {
            Ok(id.0)
        } else {
            Err(input_err(format!(
                "unknown shot {} ({} loaded)",
                id.0,
                self.shots.len()
            )))
        }
    }

    fn active_index(&self) -> Result<usize> {
        self.active.ok_or_else(|| input_err("no shot loaded"))
    }

    /// Facts about a shot.
    pub fn shot_info(&self, id: ShotId) -> Result<&ShotInfo> {
        Ok(&self.shots[self.shot_index(id)?].info)
    }

    /// The active shot's own camera at its current frame. It follows the timeline; a camera override
    /// ([`Session::set_camera_override`]) does not change it.
    ///
    /// ```no_run
    /// # fn f(s: &kiln_render::Session) -> kiln_render::Result<()> {
    /// let cam: &kiln_render::Camera = s.scene_camera()?;
    /// println!("{:?} -> {:?}", cam.pos, cam.target);
    /// # Ok(())
    /// # }
    /// ```
    pub fn scene_camera(&self) -> Result<&Camera> {
        Ok(&self.shots[self.active_index()?].scene.camera)
    }

    /// Render from `camera` instead of the scene camera (`None`: the scene camera again), e.g. a viewer's free
    /// camera. The scene camera keeps following the timeline and is left intact ([`Session::scene_camera`]).
    ///
    /// ```no_run
    /// # fn f(s: &mut kiln_render::Session) -> kiln_render::Result<()> {
    /// let mut cam = *s.scene_camera()?;
    /// cam.pos.y += 1.0;
    /// s.set_camera_override(Some(cam));
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_camera_override(&mut self, camera: Option<Camera>) {
        self.camera_override = camera;
    }

    /// Path-tracing seed for the next [`Mode::Pt`] renders (default: Jolteon's, 42). Renders of the same state
    /// with different seeds have independent noise, so averaging them accumulates samples.
    ///
    /// ```no_run
    /// # fn f(s: &mut kiln_render::Session) -> kiln_render::Result<()> {
    /// let req = kiln_render::RenderRequest::pt(640, 360, 16);
    /// let mut sum = vec![0u32; 640 * 360 * 4];
    /// for pass in 0..4 {
    ///     s.set_pt_seed(1000 + pass);
    ///     for (a, b) in sum.iter_mut().zip(&s.render(&req)?.rgba) {
    ///         *a += u32::from(*b);
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_pt_seed(&mut self, seed: u32) {
        self.pt_seed = seed;
    }

    /// The active shot.
    pub fn active(&self) -> Option<ShotId> {
        self.active.map(ShotId)
    }

    /// Make `id` the shot that `apply` / `render` act on. Switching shots drops temporal history.
    pub fn activate(&mut self, id: ShotId) -> Result<()> {
        let i = self.shot_index(id)?;
        if self.active != Some(i) {
            self.active = Some(i);
            self.reset_history();
        }
        Ok(())
    }

    /// Drop temporal history (next fast frame renders without blending), e.g. at a cut.
    pub fn reset_history(&mut self) {
        if let Some(rt) = self.rt.as_mut() {
            rt.reset_history();
        }
    }

    /// Timeline of the active shot.
    pub fn timeline(&self) -> Result<Timeline> {
        Ok(self.shots[self.active_index()?].info.timeline)
    }

    /// Move the active shot to source frame `frame` (sample its source, apply the deltas). Returns update ms.
    pub fn set_frame(&mut self, frame: i64) -> Result<f64> {
        let t = self.timeline()?.time_of(frame);
        self.set_time(t)
    }

    /// Move the active shot to time `t` seconds. Returns update ms (sampling + apply + GPU deform/refit).
    pub fn set_time(&mut self, t: f64) -> Result<f64> {
        let t0 = Instant::now();
        let i = self.active_index()?;
        let mut d = std::mem::take(&mut self.scratch);
        d.clear();
        self.shots[i].source.get_mut().sample(t, &mut d);
        self.shots[i].time = Some(t);
        let before = self.pending_update_ms;
        let r = self.apply_deltas(&d);
        self.scratch = d;
        r?;
        self.pending_update_ms = before + ms(t0);
        Ok(self.pending_update_ms - before)
    }

    /// Apply absolute animated state to the active shot: incremental GPU updates only (instance transforms,
    /// GPU skinning/morphs + BLAS refit, TLAS rebuild, light/material buffer writes, camera).
    pub fn apply_deltas(&mut self, d: &FrameDeltas) -> Result<()> {
        let t0 = Instant::now();
        let i = self.active_index()?;
        let shot = &mut self.shots[i];
        for &(oi, m) in &d.transforms {
            let o = oi as usize;
            shot.resident.set_object_transform(o, &m).map_err(gpu_err)?;
            if let Some(obj) = shot.scene.objects.get_mut(o) {
                obj.transform = m;
                obj.inv_transform = m.inverse();
            }
        }
        for &(oi, v) in &d.visibility {
            let o = oi as usize;
            shot.resident.set_object_visible(o, v).map_err(gpu_err)?;
            if let Some(obj) = shot.scene.objects.get_mut(o) {
                obj.visible = v;
            }
        }
        if !d.joint_rows.is_empty() {
            shot.resident
                .write_joint_matrices(&d.joint_rows)
                .map_err(gpu_err)?;
        }
        if !d.morph_weights.is_empty() {
            shot.resident
                .write_morph_weights(&d.morph_weights)
                .map_err(gpu_err)?;
        }
        if let Some(c) = &d.camera {
            shot.scene.camera = *c;
        }
        if !d.lights.is_empty() {
            for (li, s) in &d.lights {
                let l = shot
                    .scene
                    .lights
                    .get_mut(*li as usize)
                    .ok_or_else(|| input_err(format!("light {li} out of range")))?;
                l.pos = s.pos;
                l.dir = s.dir;
                l.up = s.up;
                l.color = s.color;
                l.power = s.power;
            }
            shot.resident
                .write_lights(&pack_lights(&shot.scene).0)
                .map_err(gpu_err)?;
        }
        if !d.materials.is_empty() {
            for (mi, p) in &d.materials {
                let m = shot
                    .scene
                    .materials
                    .get_mut(*mi as usize)
                    .ok_or_else(|| input_err(format!("material {mi} out of range")))?;
                if let Some(v) = p.base_color {
                    m.pbr.base_color = v;
                }
                if let Some(v) = p.metalness {
                    m.pbr.base_metalness = v;
                }
                if let Some(v) = p.roughness {
                    m.pbr.specular_roughness = v;
                }
                if let Some(v) = p.emission_color {
                    m.pbr.emission_color = v;
                }
                if let Some(v) = p.emission_strength {
                    m.pbr.emission_luminance = v;
                }
            }
            shot.resident
                .write_materials(&pack_materials(&shot.scene).0)
                .map_err(gpu_err)?;
        }
        shot.resident.commit(&self.ctx).map_err(gpu_err)?;
        if d.changes_scene() {
            if let Some(rt) = self.rt.as_mut() {
                rt.mark_scene_changed();
            }
        }
        self.pending_update_ms += ms(t0);
        Ok(())
    }

    /// The label results of `req` carry in this session.
    pub fn label(&self, req: &RenderRequest) -> Label {
        Label {
            mode: req.mode,
            engine: ENGINE,
            device: self.device.clone(),
            spp: req.spp.max(1),
        }
    }

    /// Create the pipelines and frame buffers `req` needs, so the first frame does not pay for them.
    /// Returns the wall time spent.
    pub fn warm(&mut self, req: &RenderRequest) -> Result<f64> {
        req.validate()?;
        let t0 = Instant::now();
        let cfg = req.config(&Scene::default());
        self.ctx.warm_pipelines(&cfg);
        if req.mode == Mode::Fast && self.rt.is_none() {
            self.rt = Some(
                GpuRealtimeSession::new(&self.ctx, req.width, req.height, 0).map_err(gpu_err)?,
            );
        }
        Ok(ms(t0))
    }

    /// Render the active shot in its current state.
    pub fn render(&mut self, req: &RenderRequest) -> Result<Frame> {
        req.validate()?;
        let i = self.active_index()?;
        let update_ms = std::mem::take(&mut self.pending_update_ms);
        let label = self.label(req);
        let Self {
            rt,
            shots,
            ctx,
            camera_override,
            pt_seed,
            passes_on,
            passes,
            comp,
            ..
        } = self;
        *passes = None;
        let passes_on = *passes_on;
        shots[i].set_world_sun(req.mode != Mode::Pt)?;
        let mut cfg = req.config(&shots[i].scene);
        if req.mode == Mode::Pt {
            cfg.seed = *pt_seed;
        }
        // A camera override stands in for the scene camera during this render only.
        let scene_cam =
            (*camera_override).map(|c| std::mem::replace(&mut shots[i].scene.camera, c));
        let shot = &shots[i];
        let t0 = Instant::now();
        let result = (|| -> Result<_> {
            Ok(if req.mode == Mode::Fast && !req.audit {
                if rt.is_none() {
                    *rt = Some(
                        GpuRealtimeSession::new(ctx, req.width, req.height, 0).map_err(gpu_err)?,
                    );
                }
                let rt = rt.as_mut().ok_or_else(|| gpu_err("realtime session"))?;
                rt.set_kiln_samples(req.spp.max(1));
                // Blender 5.3 EEVEE's horizon scan (0.1 m thickness) barely occludes: ray-traced AO off matches the
                // EEVEE refs best (archviz preview SSIM 0.762 -> 0.945, product 0.860 -> 0.894; NOTES k12).
                rt.set_kiln_ao(1.8, 1.0);
                // EEVEE samples mipmapped textures and clips foliage on the filtered alpha.
                rt.set_kiln_tex_lod(true);
                // EEVEE lights diffuse surfaces from the world with L1 spherical harmonics.
                rt.set_kiln_world_sh_l1(true);
                // EEVEE draws blended materials unsorted (Transparency Overlap, Blender's default; NOTES k20).
                rt.set_kiln_blend_overlap(true);
                // EEVEE has no anisotropic specular (product bottle: SSIM 0.962 -> 0.970).
                rt.set_kiln_isotropic(true);
                // EEVEE renders local lights' shadow maps from the light centre: a surface through that centre
                // (a light against or half inside a wall) casts no shadow from it (product SSIM 0.948 -> 0.963; NOTES k52).
                rt.set_kiln_centre_shadows(true);
                // EEVEE's Raytracing (screen-traced reflections) when the source scene has it on.
                rt.set_kiln_ssr(shot.scene.eevee_raytracing);
                // Blender Line Art as the fast renderer's line pass (the first Line Art object).
                rt.set_kiln_lineart(shot.scene.kiln_lineart.first().copied());
                // EEVEE reconstructs with a 1.5 px Gaussian film filter (Blender's default `filter_size`).
                rt.set_kiln_film_filter(1.5);
                // ... and gathers neighbouring pixels with it even at one sample: the preview gets the matching
                // spatial filter (sigma 0.6 px; preview SSIM character 0.904 -> 0.980, product 0.938 -> 0.959,
                // every scene up; NOTES k34).
                rt.set_kiln_preview_filter(0.6);
                rt.set_kiln_passes(passes_on);
                let rgba =
                    render_realtime_step_gpu(ctx, shot.resident.gpu(), &shot.scene, &cfg, rt)
                        .map_err(gpu_err)?;
                if let Some((sw, sh, px)) = rt.take_kiln_passes() {
                    *passes = Some(Passes::from_nz(sw, sh, &px, req.width, req.height));
                }
                let total = ms(t0);
                let (_, readback_ms) = rt.last_timings();
                (
                    rgba,
                    FrameTiming {
                        update_ms,
                        render_ms: total - readback_ms,
                        readback_ms,
                    },
                    None,
                )
            } else {
                // Blender's Glare Bloom on kiln-comp's GPU glare (jolteon's CPU port: ~135 ms at 1080p).
                let gpu = shot.resident.gpu();
                let kc = shot.scene.glare.is_some().then(|| {
                    comp.get_or_insert_with(|| kiln_comp::Comp::new().map_err(|e| e.to_string()))
                });
                let out = match kc {
                    Some(Ok(c)) => {
                        let mut glare = |rgb: &mut [jolteon_ir::Vec3], w: u32, h: u32, g: &jolteon_ir::GlareBloom| {
                            comp_glare(c, rgb, w, h, g)
                        };
                        render_scene_gpu_uploaded_glare(ctx, gpu, &shot.scene, &cfg, &mut glare)
                    }
                    _ => render_scene_gpu_uploaded(ctx, gpu, &shot.scene, &cfg),
                }
                .map_err(gpu_err)?;
                if passes_on {
                    // Cycles' passes: the first hit's normal and camera Z (the buffers hold the ray distance).
                    let b = &out.buffers;
                    let (w, h) = (b.width, b.height);
                    let cam = &shot.scene.camera;
                    let px: Vec<[f32; 4]> = (0..(w as usize) * (h as usize))
                        .map(|i| {
                            let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
                            let n = b.normal.get(i).copied().unwrap_or_default();
                            let t = b.depth.get(i).copied().unwrap_or(f32::INFINITY);
                            [n.x, n.y, n.z, t * z_per_t(cam, w, h, x, y)]
                        })
                        .collect();
                    *passes = Some(Passes::from_nz(w, h, &px, req.width, req.height));
                }
                let timing = FrameTiming {
                    update_ms,
                    render_ms: ms(t0),
                    readback_ms: 0.0,
                };
                (out.rgba8, timing, req.audit.then_some(out.summary))
            })
        })();
        if let Some(c) = scene_cam {
            shots[i].scene.camera = c;
        }
        let (rgba, timing, audit) = result?;
        if rgba.len() != (req.width as usize) * (req.height as usize) * 4 {
            return Err(gpu_err(format!(
                "renderer returned {} bytes for {}x{}",
                rgba.len(),
                req.width,
                req.height
            )));
        }
        Ok(Frame {
            width: req.width,
            height: req.height,
            rgba,
            label,
            timing,
            audit,
        })
    }

    /// `set_frame(frame)` then `render(req)`; the frame's `update_ms` covers the frame change.
    pub fn render_frame(&mut self, frame: i64, req: &RenderRequest) -> Result<Frame> {
        self.set_frame(frame)?;
        self.render(req)
    }

    /// Render cuts back to back in this session and encode them to `out` (MP4 via ffmpeg/NVENC over a pipe; no
    /// per-frame files). Each cut activates its shot and starts without temporal history.
    pub fn render_sequence(
        &mut self,
        cuts: &[Cut],
        req: &RenderRequest,
        out: &Path,
        video: &VideoOptions,
    ) -> Result<SequenceReport> {
        req.validate()?;
        if cuts.is_empty() || cuts.iter().all(|c| c.frames == 0) {
            return Err(input_err("sequence has no frames"));
        }
        for c in cuts {
            self.shot_index(c.shot)?;
        }
        let t0 = Instant::now();
        let mut writer = Mp4Writer::start(out, req.width, req.height, video)?;
        let mut timings = Vec::with_capacity(cuts.iter().map(|c| c.frames).sum());
        let mut cut_frames = Vec::with_capacity(cuts.len());
        for c in cuts {
            self.activate(c.shot)?;
            self.reset_history();
            cut_frames.push(timings.len());
            for k in 0..c.frames {
                let f = self.render_frame(c.start + k as i64, req)?;
                timings.push(f.timing);
                writer.push(f.rgba)?;
            }
        }
        let video = writer.finish()?;
        Ok(SequenceReport {
            label: self.label(req),
            timings,
            cut_frames,
            wall_ms: ms(t0),
            video,
        })
    }

    /// GPU memory accounting of this session's device.
    pub fn memory(&self) -> MemoryStats {
        let (allocated_bytes, peak_bytes) = self.ctx.memory_stats();
        MemoryStats {
            allocated_bytes,
            peak_bytes,
        }
    }

    /// Restart peak tracking at the current allocation.
    pub fn reset_memory_peak(&self) {
        self.ctx.reset_memory_peak();
    }
}

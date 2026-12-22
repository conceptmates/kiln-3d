//! The resident render session: scenes are uploaded once, then every frame only sends what changed
//! (instance transforms, joint matrices, morph weights, camera, lights, material parameters) and the GPU
//! deforms, refits and renders in place.

use kiln_ir::camera::Layout;
use crate::error::{gpu_err, input_err, ErrorKind, RenderError, Result};
use crate::frame::{Frame, FrameTiming, Label, Mode, Passes, ENGINE};
use crate::ir::{ApplyReport, IrOptions, IrSource};
use crate::motion;
use crate::source::{FrameDeltas, SceneSource, Timeline};
use crate::video::{Mp4Writer, VideoOptions, VideoReport};
use jolteon_cpu::env::BakedEnv;
use jolteon_gpu::upload::{pack_lights, pack_materials};
use jolteon_gpu::{
    kiln_motion_split, render_realtime_motion_gpu, render_realtime_step_gpu, render_scene_gpu_motion,
    render_scene_gpu_uploaded, render_scene_gpu_uploaded_glare, GlareHook, GpuContext, GpuRealtimeSession,
    GpuUploadedScene, KilnMotion, ResidentScene,
};
use jolteon_ir::{Camera, DenoiseMode, Light, RenderConfig, RenderEngineKind, Scene, ToneMapper};
use kiln_io::glb::Assets;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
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
    /// `pt` denoiser (default: OIDN when the `oidn` feature and the library are there, else Kiln's own).
    pub denoise: kiln_ir::Denoise,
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
            denoise: kiln_ir::Denoise::Oidn,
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
    /// let mut pt = kiln_render::RenderRequest::pt(64, 64, 8);
    /// assert!(pt.config(&scene).oidn);
    /// pt.denoise = kiln_ir::Denoise::Kiln;
    /// assert!(!pt.config(&scene).oidn);
    /// pt.denoise = kiln_ir::Denoise::Off;
    /// assert_eq!(pt.config(&scene).denoise, jolteon_ir::DenoiseMode::Off);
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
            // pt only: fast mode keeps its own shadow denoise whatever the request says.
            denoise: if self.mode == Mode::Pt && self.denoise == kiln_ir::Denoise::Off {
                DenoiseMode::Off
            } else {
                DenoiseMode::Atrous5x5
            },
            oidn: self.mode == Mode::Pt && self.denoise == kiln_ir::Denoise::Oidn,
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
    fn comp(&self) -> Option<Rc<kiln_comp::Graph>> {
        match self {
            Src::Dyn(_) => None,
            Src::Ir(s) => s.comp(),
        }
    }
    fn get_mut(&mut self) -> &mut dyn SceneSource {
        match self {
            Src::Dyn(s) => s.as_mut(),
            Src::Ir(s) => s.as_mut(),
        }
    }
    fn clouds(&self) -> &[crate::particles::Bound] {
        match self {
            Src::Dyn(_) => &[],
            Src::Ir(s) => &s.clouds,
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
    /// Time, camera and picture height the particles on the GPU were written for.
    particles_at: Option<crate::particles::Seen>,
    /// The time the particles were last written for.
    particles_time: Option<f64>,
    /// A motion-blurred frame left the GPU at some moment of its shutter: re-pose before a render without blur.
    off_pose: bool,
}

/// How the last render was motion-blurred ([`Session::last_motion`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MotionStats {
    /// Poses across the shutter.
    pub poses: u32,
    /// Largest screen motion within the shutter, px.
    pub motion_px: f32,
    /// Pose updates: animation, GPU deformation, BLAS refits, TLAS builds (ms). Part of [`FrameTiming::update_ms`].
    pub pose_ms: f64,
    /// Path tracing over all poses (ms; `pt` only). Part of [`FrameTiming::render_ms`].
    pub trace_ms: f64,
}

/// One blurred frame's poses.
struct MotionPlan {
    centre: f64,
    /// Seconds the shutter is open.
    len: f64,
    times: Vec<f64>,
    px: f32,
}

/// [`KilnMotion`] over a shot: samples the source at the pose times and applies the deltas on the GPU.
struct ShotMotion<'a> {
    shot: &'a mut Shot,
    plan: &'a MotionPlan,
    /// A caller's camera stays put while the scene moves.
    camera: Option<Camera>,
    deltas: FrameDeltas,
}

impl KilnMotion for ShotMotion<'_> {
    fn poses(&self) -> u32 {
        self.plan.times.len() as u32
    }
    fn pose(&mut self, ctx: &GpuContext, i: i32) -> std::result::Result<(), String> {
        // Pose -1 (one step before the shutter opens) only gives the first pose its motion.
        let t = match self.plan.times[..] {
            [] => self.plan.centre,
            [a, b, ..] if i < 0 => a + (b - a) * f64::from(i),
            ref v => v[(i.max(0) as usize).min(v.len() - 1)],
        };
        // -1 = the shutter opens, 1 = it closes
        let s = (t - self.plan.centre) / (self.plan.len * 0.5).max(1e-12);
        self.shot.resident.move_particles(ctx, s as f32)?;
        self.deltas.clear();
        self.shot.source.get_mut().sample_shutter(self.plan.centre, t, &mut self.deltas);
        self.shot.apply(ctx, &self.deltas).map_err(|e| e.to_string())?;
        if let Some(c) = self.camera {
            self.shot.scene.camera = c;
        }
        Ok(())
    }
    fn remember(&mut self, ctx: &GpuContext) -> std::result::Result<(), String> {
        self.shot.resident.remember_pose(ctx)
    }
    fn view(&self) -> (&GpuUploadedScene, &Scene) {
        (self.shot.resident.gpu(), &self.shot.scene)
    }
}

impl Shot {
    /// Poses for a frame of `req` blurred over `shutter` frames; `None` when it needs no blur (shutter closed, a
    /// one-sample preview, an audit, or nothing moves).
    fn plan_motion(&mut self, req: &RenderRequest, shutter: f64, camera: Option<&Camera>) -> Result<Option<MotionPlan>> {
        if shutter.is_nan() || shutter <= 0.0 || req.audit || (req.mode == Mode::Fast && req.spp < 2) {
            return Ok(None);
        }
        let tl = self.info.timeline;
        let centre = self.time.unwrap_or_else(|| tl.time_of(tl.start));
        let len = shutter / tl.fps.max(1e-6);
        let mut d: [FrameDeltas; 3] = Default::default();
        for (d, t) in d.iter_mut().zip([centre - len * 0.5, centre, centre + len * 0.5]) {
            self.source.get_mut().sample_shutter(centre, t, d);
        }
        let [a, b, c] = &d;
        let own_camera = camera.is_none();
        let paths = crate::particles::paths(self.source.clouds(), centre, len, 4096)?;
        if paths.is_empty() && !motion::differs(a, b, own_camera) && !motion::differs(b, c, own_camera) {
            return Ok(None);
        }
        let cam = camera.copied().unwrap_or(self.scene.camera);
        let spec = &self.source.get().snapshot().deform;
        let px = motion::screen_motion(&self.scene, spec, &cam, !own_camera, [a, b, c], &paths, req.width, req.height);
        let n = match req.mode {
            Mode::Fast => req.spp,
            Mode::Pt => kiln_motion_split(req.spp, motion::poses_for(px)).0,
        };
        Ok(Some(MotionPlan { centre, len, times: motion::pose_times(centre, len, n), px }))
    }

    /// Write the particles for this moment and camera, unless the GPU has them. True when time moved on.
    /// With a `shutter` (seconds) they can also move within it, so they are written anew every time.
    fn draw_particles(&mut self, ctx: &GpuContext, height: u32, shutter: Option<f64>) -> Result<bool> {
        if self.source.clouds().is_empty() {
            return Ok(false);
        }
        let tl = self.info.timeline;
        let time = self.time.unwrap_or_else(|| tl.time_of(tl.start));
        let cam = self.scene.camera;
        let now = crate::particles::seen(time, &cam, height);
        if shutter.is_none() && self.particles_at == Some(now) {
            return Ok(false);
        }
        let last = self.particles_time.replace(time);
        crate::particles::update(
            ctx,
            self.source.clouds(),
            &mut self.resident,
            &self.scene,
            time,
            shutter,
            &cam,
            height,
        )?;
        let t = Instant::now();
        self.resident.commit(ctx).map_err(gpu_err)?;
        crate::particles::split("build", t);
        // moved within a shutter they are not where `now` says
        self.particles_at = shutter.is_none().then_some(now);
        Ok(last != Some(time))
    }

    /// Apply absolute animated state: incremental GPU updates only.
    fn apply(&mut self, ctx: &GpuContext, d: &FrameDeltas) -> Result<()> {
        for &(oi, m) in &d.transforms {
            let o = oi as usize;
            self.resident.set_object_transform(o, &m).map_err(gpu_err)?;
            if let Some(obj) = self.scene.objects.get_mut(o) {
                obj.transform = m;
                obj.inv_transform = m.inverse();
            }
        }
        for &(oi, v) in &d.visibility {
            let o = oi as usize;
            self.resident.set_object_visible(o, v).map_err(gpu_err)?;
            if let Some(obj) = self.scene.objects.get_mut(o) {
                obj.visible = v;
            }
        }
        if !d.joint_rows.is_empty() {
            self.resident
                .write_joint_matrices(&d.joint_rows)
                .map_err(gpu_err)?;
        }
        if !d.morph_weights.is_empty() {
            self.resident
                .write_morph_weights(&d.morph_weights)
                .map_err(gpu_err)?;
        }
        if let Some(c) = &d.camera {
            self.scene.camera = *c;
        }
        if let Some(t) = d.rays.as_ref().filter(|t| self.scene.kiln_rays.as_ref().is_none_or(|n| !std::sync::Arc::ptr_eq(n, t))) {
            self.resident.write_kiln_rays(t).map_err(gpu_err)?;
            self.scene.kiln_rays = Some(t.clone());
        }
        if !d.lights.is_empty() {
            for (li, s) in &d.lights {
                let l = self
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
            self.resident
                .write_lights(&pack_lights(&self.scene).0)
                .map_err(gpu_err)?;
        }
        if !d.materials.is_empty() {
            for (mi, p) in &d.materials {
                let m = self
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
            self.resident
                .write_materials(&pack_materials(&self.scene).0)
                .map_err(gpu_err)?;
        }
        self.resident.commit(ctx).map_err(gpu_err)?;
        Ok(())
    }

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
    /// The small view that measures how much of a lens flare's light is hidden.
    flare_probe: Option<GpuRealtimeSession>,
    /// The frame size of `rt`. jolteon starts over at a new size and forgets what was set on the session, so a new
    /// size opens a new session here, before its settings.
    rt_size: (u32, u32),
    /// `None` = unloaded ([`Session::unload`]); ids are never reused.
    shots: Vec<Option<Shot>>,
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
    comp: Option<std::result::Result<SharedComp, String>>,
    /// kiln-comp for fast mode's graph, made at the first graph.
    fast_comp: Option<std::result::Result<FastComp, String>>,
    /// Compositor time of the last render, ms.
    comp_ms: Option<f64>,
    shutter: Option<f64>,
    last_motion: Option<MotionStats>,
}

type SharedComp = Rc<RefCell<kiln_comp::Comp>>;

/// kiln-comp for fast mode: on jolteon's frame buffer, so the frame stays on the card, else (a GPU with one compute
/// queue) on a device of its own with copies through host memory.
#[derive(Clone)]
enum FastComp {
    Card(Rc<kiln_comp::CardComp>),
    Host(SharedComp),
}

impl FastComp {
    fn open(ctx: &GpuContext) -> std::result::Result<Self, String> {
        // KILN_COMP_HOST=1: the copy path on purpose (tests, or a driver that cannot share)
        let host = std::env::var_os("KILN_COMP_HOST").is_some_and(|v| v == "1");
        if !host {
            if let Some(c) = kiln_comp::CardComp::open(ctx).map_err(|e| e.to_string())? {
                return Ok(Self::Card(Rc::new(c)));
            }
        }
        eprintln!("kiln-render: comp graph: frames are copied through host memory (slower): KILN_COMP_HOST=1 or a GPU with one compute queue");
        let c = kiln_comp::Comp::new().map_err(|e| e.to_string())?;
        Ok(Self::Host(Rc::new(RefCell::new(c))))
    }
}

/// Run `graph` on linear RGBA pixels in place.
fn run_graph(c: &SharedComp, g: &kiln_comp::Graph, shot: &kiln_comp::Shot, px: &mut [[f32; 4]], w: u32, h: u32) -> std::result::Result<(), String> {
    let mut c = c.borrow_mut();
    c.set_shot(shot.clone());
    let out = c.run(g, px.as_flattened(), w, h).map_err(|e| e.to_string())?;
    px.as_flattened_mut().copy_from_slice(&out);
    Ok(())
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
    c.glare_rgba(&mut rgba, w, h, &glare)
        .map_err(|e| e.to_string())?;
    for (v, p) in rgb.iter_mut().zip(rgba.as_chunks::<4>().0) {
        *v = jolteon_ir::Vec3::new(p[0], p[1], p[2]);
    }
    Ok(())
}

/// Two pictures of `w` x `h` next to each other or, when `to` is no wider, below each other. An odd last column or
/// row stays empty.
fn side_by_side<T: Copy + Default>(a: &[T], b: &[T], [w, h]: [usize; 2], to: [usize; 2]) -> Vec<T> {
    let mut out = vec![T::default(); to[0] * to[1]];
    let wide = to[0] >= 2 * w;
    for (k, p) in [a, b].into_iter().enumerate() {
        let (x, y) = if wide { (k * w, 0) } else { (0, k * h) };
        for r in 0..h {
            out[(y + r) * to[0] + x..][..w].copy_from_slice(&p[r * w..][..w]);
        }
    }
    out
}

/// Camera-space Z per unit of ray distance through the centre of pixel (x, y) of a `w` x `h` image (1 for an
/// orthographic camera), as jolteon's primary rays.
fn z_per_t(cam: &Camera, w: u32, h: u32, x: u32, y: u32) -> f32 {
    // a panorama's depth is the distance, as Cycles'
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
            flare_probe: None,
            rt_size: (0, 0),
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
            fast_comp: None,
            comp_ms: None,
            shutter: None,
            last_motion: None,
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

    /// ms the last render spent in its compositor graph (`None`: the scene has no `comp` lines).
    pub fn last_comp_ms(&self) -> Option<f64> {
        self.comp_ms
    }

    /// Fast mode's compositor works on the renderer's own device, without copies through host memory. `false` before the
    /// first graph and on a GPU with one compute queue.
    pub fn comp_on_card(&self) -> bool {
        self.fast_comp.as_ref().is_some_and(|c| matches!(c, Ok(FastComp::Card(_))))
    }

    /// GPU name.
    pub fn device_name(&self) -> &str {
        &self.device
    }

    /// The denoiser of the last `pt` render (`"oidn-cuda"`, `"oidn-metal"`, `"oidn-cpu"`, `"kiln"`, `"off"`;
    /// `"none"` before any) and its time in ms (0 for Kiln's GPU denoiser, which runs with the path tracer).
    pub fn last_denoise(&self) -> (&'static str, f64) {
        self.ctx.last_denoise()
    }

    /// The OIDN device `pt` renders use (`Ok("cuda")`), or why they use Kiln's own denoiser.
    pub fn oidn(&self) -> std::result::Result<&'static str, String> {
        self.ctx.oidn_error()?;
        Ok(self.ctx.oidn_device().unwrap_or("none"))
    }

    /// Load a kiln-ir scene (meshes resolved through `assets`) and keep it resident. The new shot becomes active
    /// (renders and [`Session::apply`] act on it). Shots loaded before stay resident: switch back with
    /// [`Session::activate`], free them with [`Session::unload`], or replace the active shot in place with
    /// [`Session::reload_ir_with`] (a full reload that frees the old copy).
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

    /// Upload any [`SceneSource`] once and keep it resident (the glTF driver and tests use this). The new shot
    /// becomes active.
    pub fn load_source(&mut self, source: Box<dyn SceneSource>) -> Result<ShotId> {
        let shot = self.upload(Src::Dyn(source))?;
        Ok(self.push_shot(shot))
    }

    /// Replace the active shot with `scene`: a full reload. The old copy's GPU buffers are freed before the new
    /// scene is uploaded (peak memory = one copy) and the new scene keeps the shot's [`ShotId`]. It renders as
    /// `scene` loaded into a fresh session (timeline start, no temporal history). With no active shot this is
    /// [`Session::load_ir_with`]. An export error (e.g. a missing mesh file) leaves the old shot in place; a GPU
    /// upload error leaves no shot active.
    ///
    /// ```no_run
    /// # fn f(s: &mut kiln_render::Session, a: &kiln_ir::Scene, b: &kiln_ir::Scene) -> kiln_render::Result<()> {
    /// let mut assets = kiln_render::Assets::new(".");
    /// let opts = kiln_render::IrOptions::default();
    /// let id = s.load_ir_with(a, &mut assets, &opts)?;
    /// assert_eq!(s.reload_ir_with(b, &mut assets, &opts)?, id); // `b` is drawn, `a`'s copy is freed
    /// # Ok(())
    /// # }
    /// ```
    pub fn reload_ir_with(
        &mut self,
        scene: &kiln_ir::Scene,
        assets: &mut Assets,
        opts: &IrOptions,
    ) -> Result<ShotId> {
        let Some(i) = self.active else {
            return self.load_ir_with(scene, assets, opts);
        };
        let src = IrSource::new(scene, assets, opts)?;
        self.shots[i] = None;
        self.active = None;
        self.reset_history();
        let shot = self.upload(Src::Ir(Box::new(src)))?;
        self.shots[i] = Some(shot);
        self.active = Some(i);
        Ok(ShotId(i))
    }

    /// Free a shot's GPU copy. Its [`ShotId`] is invalid from then on (ids are never reused). Unloading the
    /// active shot leaves no shot active until the next load or [`Session::activate`].
    pub fn unload(&mut self, id: ShotId) -> Result<()> {
        let i = self.shot_index(id)?;
        self.shots[i] = None;
        if self.active == Some(i) {
            self.active = None;
            self.reset_history();
        }
        Ok(())
    }

    fn push_shot(&mut self, shot: Shot) -> ShotId {
        self.shots.push(Some(shot));
        let i = self.shots.len() - 1;
        // kiln patch k74: the newest shot is the one drawn (was: the first one loaded, so a caller that only
        // loads, like kiln-mcp's full reloads, kept rendering its first scene).
        self.set_active(i);
        ShotId(i)
    }

    fn set_active(&mut self, i: usize) {
        if self.active != Some(i) {
            self.active = Some(i);
            self.reset_history();
        }
    }

    fn shot(&self, i: usize) -> Result<&Shot> {
        self.shots
            .get(i)
            .and_then(Option::as_ref)
            .ok_or_else(|| input_err("no shot loaded"))
    }

    fn shot_mut(&mut self, i: usize) -> Result<&mut Shot> {
        self.shots
            .get_mut(i)
            .and_then(Option::as_mut)
            .ok_or_else(|| input_err("no shot loaded"))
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
        let clouds = source.clouds();
        let mut deform = snap.deform_mask();
        crate::particles::quads(clouds).for_each(|o| deform[o] = true);
        let mut resident = ResidentScene::upload_with_pool(
            &self.ctx,
            &scene,
            &env,
            false,
            0,
            &snap.dynamic,
            &deform,
            crate::particles::pool(clouds),
        )
        .map_err(|e| RenderError::new(ErrorKind::Gpu, format!("upload '{}': {e}", snap.name)))?;
        crate::particles::prepare(clouds, &mut resident, &mut scene).map_err(gpu_err)?;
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
            particles_at: None,
            particles_time: None,
            off_pose: false,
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
        let Src::Ir(src) = &mut self.shot_mut(i)?.source else {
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
                    let t = match self.shot(i)?.time {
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
                let time = self.shot(i)?.time;
                self.shots[i] = Some(shot);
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
        match self.shots.get(id.0) {
            Some(Some(_)) => Ok(id.0),
            Some(None) => Err(input_err(format!("shot {} was unloaded", id.0))),
            None => Err(input_err(format!(
                "unknown shot {} ({} loaded)",
                id.0,
                self.shots.iter().flatten().count()
            ))),
        }
    }

    /// What `graph` needs to know about the active shot at its current time to run on a finished `width`x`height` frame
    /// of it: the frame number, and where the light of each lens flare is and how much of it the scene hides.
    ///
    /// ```no_run
    /// # fn main() -> kiln_render::Result<()> {
    /// let scene = kiln_lang::parse("kiln 1\nscene s\ncam C pos=0,-4,1 rot=90,0,0\nlight Sun sun strength=3 rot=-80,0,0\n").unwrap();
    /// let graph = kiln_comp::Graph::parse("comp f flare light=Sun").unwrap();
    /// let mut s = kiln_render::Session::new()?;
    /// s.load(&scene, &mut kiln_render::Assets::new("."))?;
    /// s.set_frame(12)?;
    /// println!("{:?}", s.comp_shot(&graph, 1920, 1080)?.flares);
    /// # Ok(()) }
    /// ```
    pub fn comp_shot(&mut self, graph: &kiln_comp::Graph, width: u32, height: u32) -> Result<kiln_comp::Shot> {
        let i = self.active_index()?;
        let Self { shots, ctx, flare_probe, .. } = self;
        let sh = shots[i].as_mut().ok_or_else(|| input_err("the shot is unloaded"))?;
        let frame = sh.time.map_or(sh.info.timeline.start as f64, |t| (t * sh.info.timeline.fps).round());
        crate::flare::shot(graph, frame as f32, (width, height), ctx, &mut sh.scene, &sh.resident, flare_probe)
    }

    fn active_index(&self) -> Result<usize> {
        self.active.ok_or_else(|| input_err("no shot loaded"))
    }

    /// Facts about a shot.
    pub fn shot_info(&self, id: ShotId) -> Result<&ShotInfo> {
        Ok(&self.shot(self.shot_index(id)?)?.info)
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
        Ok(&self.shot(self.active_index()?)?.scene.camera)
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

    /// Motion blur shutter in frames for the next renders (`Some(0.0)` = off); `None`: the scene's own
    /// `render shutter=` (the default). Blurred are `pt` frames and `fast` frames of at least 2 samples, whenever
    /// something moves while the shutter is open: the shutter is centred on the frame, 0.5 = 180 degrees.
    ///
    /// ```no_run
    /// # fn f(s: &mut kiln_render::Session) -> kiln_render::Result<()> {
    /// s.set_shutter(Some(0.5));
    /// let frame = s.render_frame(12, &kiln_render::RenderRequest::pt(1920, 1080, 32))?;
    /// println!("{:?} {:?}", frame.timing, s.last_motion());
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_shutter(&mut self, frames: Option<f64>) {
        self.shutter = frames;
    }

    /// How the last render was motion-blurred; `None` when it was not.
    pub fn last_motion(&self) -> Option<MotionStats> {
        self.last_motion
    }

    /// The active shot.
    pub fn active(&self) -> Option<ShotId> {
        self.active.map(ShotId)
    }

    /// Make `id` the shot that `apply` / `render` act on. Switching shots drops temporal history.
    pub fn activate(&mut self, id: ShotId) -> Result<()> {
        let i = self.shot_index(id)?;
        self.set_active(i);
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
        Ok(self.shot(self.active_index()?)?.info.timeline)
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
        let sh = self.shot_mut(i)?;
        let cut = match (&sh.source, sh.time) {
            (Src::Ir(s), Some(last)) => s.camera_at(last) != s.camera_at(t),
            _ => false,
        };
        sh.source.get_mut().sample(t, &mut d);
        sh.time = Some(t);
        if cut {
            // the other camera's pictures are no history for this one
            self.reset_history();
        }
        let sh = self.shot_mut(i)?;
        sh.off_pose = false;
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
        let shot = self.shots[i]
            .as_mut()
            .ok_or_else(|| input_err("no shot loaded"))?;
        shot.apply(&self.ctx, d)?;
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
            self.rt_size = (req.width, req.height);
        }
        Ok(ms(t0))
    }

    /// Render the active shot in its current state. A stereo camera draws both eyes, each in its part of the picture.
    pub fn render(&mut self, req: &RenderRequest) -> Result<Frame> {
        req.validate()?;
        let i = self.active_index()?;
        let pair = match self.shots[i].as_ref() {
            Some(Shot { source: Src::Ir(s), info, time, .. }) if self.camera_override.is_none() => {
                s.stereo(time.unwrap_or_else(|| info.timeline.time_of(info.timeline.start)))
            }
            _ => None,
        };
        match pair {
            Some(p) => self.render_pair(req, i, p.layout),
            None => self.render_one(req),
        }
    }

    fn render_pair(&mut self, req: &RenderRequest, i: usize, layout: Layout) -> Result<Frame> {
        let mut part = *req;
        let eyes: &[bool] = match layout {
            Layout::Sbs => {
                part.width = (req.width / 2).max(1);
                &[false, true]
            }
            Layout::Tb => {
                part.height = (req.height / 2).max(1);
                &[false, true]
            }
            Layout::Left => &[false],
            Layout::Right => &[true],
        };
        let look = |s: &mut Self, eye: Option<bool>| {
            if let Some(Shot { source: Src::Ir(src), info, time, scene, .. }) = s.shots[i].as_mut() {
                src.set_eye(eye);
                let t = time.unwrap_or_else(|| info.timeline.time_of(info.timeline.start));
                let mut d = FrameDeltas::default();
                src.sample(t, &mut d);
                scene.camera = d.camera.unwrap_or(scene.camera);
            }
            // the other eye's picture is no history for this one
            s.reset_history();
        };
        let mut done = vec![];
        for &right in eyes {
            look(self, Some(right));
            let f = self.render_one(&part);
            let p = self.passes.take();
            match f {
                Ok(f) => done.push((f, p)),
                Err(e) => {
                    look(self, None);
                    return Err(e);
                }
            }
        }
        look(self, None);
        let mut done = done.into_iter();
        let Some((mut f, mut p)) = done.next() else {
            return Err(input_err("a stereo camera without eyes"));
        };
        for (g, q) in done {
            f.timing.update_ms += g.timing.update_ms;
            f.timing.render_ms += g.timing.render_ms;
            f.timing.readback_ms += g.timing.readback_ms;
            let (w, h) = (f.width as usize, f.height as usize);
            let to = [req.width as usize, req.height as usize];
            f.rgba = side_by_side(&f.rgba, &g.rgba, [w * 4, h], [to[0] * 4, to[1]]);
            if let (Some(p), Some(q)) = (p.as_mut(), q.as_ref()) {
                p.normal = side_by_side(&p.normal, &q.normal, [w, h], to);
                p.depth = side_by_side(&p.depth, &q.depth, [w, h], to);
                (p.width, p.height) = (req.width, req.height);
            }
            (f.width, f.height) = (req.width, req.height);
        }
        self.passes = p;
        Ok(f)
    }

    fn render_one(&mut self, req: &RenderRequest) -> Result<Frame> {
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
            fast_comp,
            comp_ms,
            flare_probe,
            shutter,
            rt_size,
            last_motion,
            ..
        } = self;
        *passes = None;
        *comp_ms = None;
        *last_motion = None;
        let passes_on = *passes_on;
        let sh = shots[i]
            .as_mut()
            .ok_or_else(|| input_err("no shot loaded"))?;
        sh.set_world_sun(req.mode != Mode::Pt)?;
        // The scene's compositor graph (it holds the bloom too), on the linear image before exposure and the view
        // transform, as Blender's compositor. A graph that cannot run fails the render.
        let graph = match sh.source.comp() {
            Some(g) => {
                let err = |e: &String| gpu_err(format!("compositor: {e}"));
                Some(if req.mode == Mode::Fast && !req.audit {
                    let c = fast_comp.get_or_insert_with(|| FastComp::open(ctx));
                    (c.as_ref().map_err(err)?.clone(), g)
                } else {
                    let c = comp.get_or_insert_with(|| {
                        kiln_comp::Comp::new().map(|c| Rc::new(RefCell::new(c))).map_err(|e| e.to_string())
                    });
                    (FastComp::Host(c.as_ref().map_err(err)?.clone()), g)
                })
            }
            None => None,
        };
        let mut cfg = req.config(&sh.scene);
        if req.mode == Mode::Pt {
            cfg.seed = *pt_seed;
        }
        // A camera override stands in for the scene camera during this render only.
        let own_cam = sh.scene.camera;
        let t0 = Instant::now();
        let frames = shutter.unwrap_or_else(|| sh.source.get().shutter());
        let plan = sh.plan_motion(req, frames, camera_override.as_ref())?;
        if plan.is_none() && sh.off_pose {
            let still = MotionPlan { centre: sh.time.unwrap_or_default(), len: 0.0, times: Vec::new(), px: 0.0 };
            ShotMotion { shot: sh, plan: &still, camera: None, deltas: FrameDeltas::default() }
                .pose(ctx, 0)
                .map_err(gpu_err)?;
            sh.off_pose = false;
        }
        let update_ms = update_ms + ms(t0);
        if let Some(c) = *camera_override {
            sh.scene.camera = c;
        }
        let view_cam = sh.scene.camera;
        sh.off_pose |= plan.is_some();
        let particles = !sh.source.clouds().is_empty();
        match sh.draw_particles(ctx, req.height, plan.as_ref().map(|p| p.len)) {
            Ok(true) => rt.iter_mut().for_each(|rt| rt.mark_scene_changed()),
            Ok(false) => {}
            Err(e) => {
                sh.scene.camera = own_cam;
                return Err(e);
            }
        }
        // jolteon calls its pt glare hook only for a scene with a glare: a stand-in during this render, never drawn.
        let scene_glare = sh.scene.glare;
        if graph.is_some() && scene_glare.is_none() {
            sh.scene.glare = Some(jolteon_ir::GlareBloom {
                threshold: 1.0,
                smoothness: 0.1,
                maximum: 0.0,
                strength: 0.0,
                saturation: 1.0,
                tint: [1.0; 3],
                size: 0.5,
            });
        }
        let t0 = Instant::now();
        let comp_shot = match &graph {
            Some((_, g)) => {
                let frame = sh.time.map_or(sh.info.timeline.start as f64, |t| (t * sh.info.timeline.fps).round());
                crate::flare::shot(g, frame as f32, (req.width, req.height), ctx, &mut sh.scene, &sh.resident, flare_probe)
            }
            None => Ok(kiln_comp::Shot::default()),
        };
        let result = (|| -> Result<_> {
            let comp_shot = comp_shot?;
            Ok(if req.mode == Mode::Fast && !req.audit {
                if *rt_size != (req.width, req.height) {
                    *rt = None;
                }
                if rt.is_none() {
                    *rt = Some(
                        GpuRealtimeSession::new(ctx, req.width, req.height, 0).map_err(gpu_err)?,
                    );
                    *rt_size = (req.width, req.height);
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
                // particles are drawn sorted, many layers deep
                rt.set_kiln_particles(particles);
                // EEVEE has no anisotropic specular (product bottle: SSIM 0.962 -> 0.970).
                rt.set_kiln_isotropic(true);
                // EEVEE renders local lights' shadow maps from the light centre: a surface through that centre
                // (a light against or half inside a wall) casts no shadow from it (product SSIM 0.948 -> 0.963; NOTES k52).
                rt.set_kiln_centre_shadows(true);
                // EEVEE's Raytracing (screen-traced reflections) when the source scene has it on.
                rt.set_kiln_ssr(sh.scene.eevee_raytracing);
                // Blender Line Art as the fast renderer's line pass (the first Line Art object).
                rt.set_kiln_lineart(sh.scene.kiln_lineart.first().copied());
                // EEVEE reconstructs with a 1.5 px Gaussian film filter (Blender's default `filter_size`).
                rt.set_kiln_film_filter(1.5);
                // ... and gathers neighbouring pixels with it even at one sample: the preview gets the matching
                // spatial filter (sigma 0.6 px; preview SSIM character 0.904 -> 0.980, product 0.938 -> 0.959,
                // every scene up; NOTES k34).
                rt.set_kiln_preview_filter(0.6);
                rt.set_kiln_passes(passes_on);
                match graph.clone() {
                    Some((FastComp::Card(c), g)) => rt.set_kiln_card_hook(Some(Box::new(move |f| {
                        c.run(&g, &comp_shot, &f).map_err(|e| e.to_string())
                    }))),
                    Some((FastComp::Host(c), g)) => rt.set_kiln_linear_hook(Some(Box::new(move |f| {
                        run_graph(&c, &g, &comp_shot, f.rgba, f.width, f.height)
                    }))),
                    None => rt.set_kiln_linear_hook(None),
                }
                let (rgba, pose_ms) = match &plan {
                    Some(p) => {
                        let mut m = ShotMotion {
                            shot: sh,
                            plan: p,
                            camera: *camera_override,
                            deltas: FrameDeltas::default(),
                        };
                        let r = render_realtime_motion_gpu(ctx, &mut m, &cfg, rt);
                        rt.mark_scene_changed();
                        r.map_err(gpu_err)?
                    }
                    None => (
                        render_realtime_step_gpu(ctx, sh.resident.gpu(), &sh.scene, &cfg, rt)
                            .map_err(gpu_err)?,
                        0.0,
                    ),
                };
                *last_motion = plan.as_ref().map(|p| MotionStats {
                    poses: p.times.len() as u32,
                    motion_px: p.px,
                    pose_ms,
                    trace_ms: 0.0,
                });
                *comp_ms = rt.kiln_linear_ms();
                if let Some((sw, sh, px)) = rt.take_kiln_passes() {
                    *passes = Some(Passes::from_nz(sw, sh, &px, req.width, req.height));
                }
                let total = ms(t0);
                let (_, readback_ms) = rt.last_timings();
                (
                    rgba,
                    FrameTiming {
                        update_ms: update_ms + pose_ms,
                        render_ms: total - readback_ms - pose_ms,
                        readback_ms,
                    },
                    None,
                )
            } else {
                // Blender's Glare Bloom on kiln-comp's GPU glare (jolteon's CPU port: ~135 ms at 1080p).
                let kc = (sh.scene.glare.is_some() && graph.is_none()).then(|| {
                    comp.get_or_insert_with(|| {
                        kiln_comp::Comp::new().map(|c| Rc::new(RefCell::new(c))).map_err(|e| e.to_string())
                    })
                });
                let mut graph_err = None;
                let (mut comp_hook, mut graph_hook);
                let glare: Option<GlareHook<'_>> = match (kc, &graph) {
                    (_, Some((FastComp::Host(c), g))) => {
                        graph_hook = |rgb: &mut [jolteon_ir::Vec3], w: u32, h: u32, _: &jolteon_ir::GlareBloom| {
                            let t = Instant::now();
                            let mut px: Vec<[f32; 4]> = rgb.iter().map(|v| [v.x, v.y, v.z, 1.0]).collect();
                            if let Err(e) = run_graph(c, g, &comp_shot, &mut px, w, h) {
                                graph_err = Some(e);
                            }
                            for (v, p) in rgb.iter_mut().zip(&px) {
                                *v = jolteon_ir::Vec3::new(p[0], p[1], p[2]);
                            }
                            *comp_ms = Some(ms(t));
                            Ok(())
                        };
                        Some(&mut graph_hook)
                    }
                    (Some(Ok(c)), _) => {
                        comp_hook = |rgb: &mut [jolteon_ir::Vec3], w: u32, h: u32, g: &jolteon_ir::GlareBloom| {
                            comp_glare(&mut c.borrow_mut(), rgb, w, h, g)
                        };
                        Some(&mut comp_hook)
                    }
                    _ => None,
                };
                let mut pose_ms = 0.0;
                let out = if let Some(p) = &plan {
                    let mut m = ShotMotion {
                        shot: sh,
                        plan: p,
                        camera: *camera_override,
                        deltas: FrameDeltas::default(),
                    };
                    let (out, (pose, trace)) =
                        render_scene_gpu_motion(ctx, &mut m, &cfg, glare).map_err(gpu_err)?;
                    pose_ms = pose;
                    *last_motion = Some(MotionStats {
                        poses: p.times.len() as u32,
                        motion_px: p.px,
                        pose_ms: pose,
                        trace_ms: trace,
                    });
                    if let Some(rt) = rt.as_mut() {
                        rt.mark_scene_changed();
                    }
                    out
                } else {
                    let gpu = sh.resident.gpu();
                    match glare {
                        Some(g) => render_scene_gpu_uploaded_glare(ctx, gpu, &sh.scene, &cfg, g),
                        None => render_scene_gpu_uploaded(ctx, gpu, &sh.scene, &cfg),
                    }
                    .map_err(gpu_err)?
                };
                if let Some(e) = graph_err {
                    return Err(gpu_err(format!("compositor: {e}")));
                }
                if passes_on {
                    // Cycles' passes: the first hit's normal and camera Z (the buffers hold the ray distance).
                    let b = &out.buffers;
                    let (w, h) = (b.width, b.height);
                    let cam = &view_cam;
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
                    update_ms: update_ms + pose_ms,
                    render_ms: ms(t0) - pose_ms,
                    readback_ms: 0.0,
                };
                (out.rgba8, timing, req.audit.then_some(out.summary))
            })
        })();
        sh.scene.camera = own_cam;
        sh.scene.glare = scene_glare;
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

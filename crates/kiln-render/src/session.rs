//! The resident render session: scenes are uploaded once, then every frame only sends what changed
//! (instance transforms, joint matrices, morph weights, camera, lights, material parameters) and the GPU
//! deforms, refits and renders in place.

use kiln_ir::camera::Layout;
use crate::error::{gpu_err, input_err, ErrorKind, RenderError, Result};
use crate::frame::{Frame, FrameTiming, Label, Mode, Passes, ENGINE};
use crate::ir::{ApplyReport, IrOptions, IrSource};
use crate::motion;
use crate::room::RoomStats;
use crate::still::{self, Ground, Grid, Raw, StillStats, Tile, Tiny};
use crate::source::{FrameDeltas, LightState, SceneSource, Timeline};
use crate::video::{Mp4Writer, VideoOptions, VideoReport};
use jolteon_cpu::env::{BakedEnv, KilnWorldSun, KILN_SKY_LAMP};
use jolteon_gpu::upload::{pack_fog, pack_fog_again, pack_lights, pack_materials, MeshMaterials};
use jolteon_gpu::{
    render_realtime_motion_gpu, render_realtime_step_gpu, render_scene_gpu_motion, smear_asked, smear_poses,
    render_scene_gpu_uploaded, render_scene_gpu_uploaded_glare, GlareHook, GpuContext, GpuRealtimeSession,
    GpuUploadedScene, KilnMotion, ResidentScene,
};
use jolteon_ir::{Camera, DenoiseMode, EnvConfig, EnvPreset, Light, RenderConfig, RenderEngineKind, Scene, ToneMapper};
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
    /// `pt`: moments of the open shutter, percent of what the motion asks for (100, the default).
    pub poses: u16,
    /// `pt`, a tuned film: of the two counts of moments that fit the samples the smaller one, when it is three quarters of the
    /// wish and 16 or more.
    pub fewer: bool,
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
            poses: 100,
            fewer: false,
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
            transparent_bg: scene.kiln_transparent,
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
    /// The objects of the scene by name.
    fn named(&self, scene: &Scene) -> Named {
        match self {
            Src::Ir(s) => s.named(scene),
            Src::Dyn(_) => Named {
                names: scene.objects.iter().map(|o| o.name.clone()).collect(),
                parent: vec![None; scene.objects.len()],
                of: (0..scene.objects.len()).map(|k| (k, k)).collect(),
            },
        }
    }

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
    fn is_drawn(&self) -> bool {
        matches!(self, Src::Ir(s) if s.is_drawn())
    }
    fn get_mut(&mut self) -> &mut dyn SceneSource {
        match self {
            Src::Dyn(s) => s.as_mut(),
            Src::Ir(s) => s.as_mut(),
        }
    }
    fn splats(&self) -> &[crate::splats::Bound] {
        match self {
            Src::Ir(s) => &s.splats,
            _ => &[],
        }
    }

    fn clouds(&self) -> &[crate::particles::Bound] {
        match self {
            Src::Dyn(_) => &[],
            Src::Ir(s) => &s.clouds,
        }
    }
    fn seas(&self) -> &[crate::water::Bound] {
        match self {
            Src::Dyn(_) => &[],
            Src::Ir(s) => &s.seas,
        }
    }
    /// `world room_light=`: `fast` lights a closed room with its own light (k132).
    fn room_light(&self) -> bool {
        match self {
            Src::Dyn(_) => false,
            Src::Ir(s) => s.room_light(),
        }
    }
    /// `world photo=`: a part of the sky is a wide lamp for `fast` (k210).
    fn sky_lamp(&self) -> bool {
        match self {
            Src::Dyn(_) => false,
            Src::Ir(s) => s.sky_lamp(),
        }
    }
    fn gas(&self) -> &[crate::gas::Bound] {
        match self {
            Src::Dyn(_) => &[],
            Src::Ir(s) => &s.gas,
        }
    }
    fn liquid(&self) -> &[crate::liquid::Bound] {
        match self {
            Src::Dyn(_) => &[],
            Src::Ir(s) => &s.liquid,
        }
    }
    fn reel(&self) -> Option<&crate::reel::Bound> {
        match self {
            Src::Dyn(_) => None,
            Src::Ir(s) => s.reel.as_ref(),
        }
    }
    fn reel_mut(&mut self) -> Option<&mut crate::reel::Bound> {
        match self {
            Src::Dyn(_) => None,
            Src::Ir(s) => s.reel.as_mut(),
        }
    }
    /// The colour table of `render lut=`.
    fn lut(&self) -> Option<std::sync::Arc<jolteon_ir::KilnLut>> {
        match self {
            Src::Dyn(_) => None,
            Src::Ir(s) => s.lut.clone(),
        }
    }
}

struct Shot {
    source: Src,
    /// Time last set with `set_time` / `set_frame`.
    time: Option<f64>,
    /// Loaded, and nobody has said what it looks like: its first picture is that of its first frame.
    fresh: bool,
    /// What the caller has said since the time was set ([`Session::apply_deltas`]): it holds when the light of a room is taken at another.
    said: FrameDeltas,
    /// Working copy of the snapshot: camera, lights, materials and transforms follow the deltas.
    scene: Scene,
    resident: ResidentScene,
    info: ShotInfo,
    /// k36: index and power of the EEVEE world sun appended at upload (k19) and of the wide lamp of a photo's sky (k210), and
    /// whether they are lit on the GPU.
    world_sun: Vec<(usize, f32)>,
    world_sun_on: bool,
    /// The materials of leaves that see less sky (`open.rs`) with how much less, and whether the GPU has them so.
    shade: Vec<(usize, f32)>,
    shade_on: bool,
    /// Time, camera and picture height the particles on the GPU were written for.
    particles_at: Option<crate::particles::Seen>,
    /// The same for the seas.
    sea_at: Option<(crate::particles::Seen, u32)>,
    /// The time the particles were last written for.
    particles_time: Option<f64>,
    /// The frame of the smoke on the GPU.
    gas_at: Option<i64>,
    /// The frame whose liquids are on the GPU, and whether they were to move within its shutter.
    liquid_at: Option<(i64, bool)>,
    /// Whether the glass around liquids is drawn as films (`fast`); `None` = not set yet.
    films: Option<bool>,
    /// The picture of the film around the scene that is shown.
    reel_at: Option<usize>,
    /// A motion-blurred frame left the GPU at some moment of its shutter: re-pose before a render without blur.
    off_pose: bool,
    /// k153: which materials each mesh has.
    seen: MeshMaterials,
    /// k132: the light of the rooms this shot was in; `None`: it does not want any (`world room_light=false`).
    rooms: Option<Rooms>,
    /// How the materials look on the GPU while a picture layer is drawn.
    look: Option<layers::Look>,
}

#[derive(Default)]
struct Rooms {
    world: Option<Rc<crate::room::Room>>,
    /// By frame and pose; the camera when it is not the scene's own.
    seen: Vec<(i64, u64, Option<Camera>, Rc<crate::room::Room>)>,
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
    /// Nothing else moves, no light and no colour changes.
    camera_only: bool,
}

/// [`KilnMotion`] over a shot: samples the source at the pose times and applies the deltas on the GPU.
struct ShotMotion<'a> {
    shot: &'a mut Shot,
    plan: &'a MotionPlan,
    /// A caller's camera stays put while the scene moves.
    camera: Option<Camera>,
    deltas: FrameDeltas,
    /// Of the picture, px.
    size: [u32; 2],
    /// The scene is not needed after this picture.
    last: bool,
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
        let t0 = Instant::now();
        self.shot.at(self.plan.centre, t, &mut self.deltas);
        ctx.stage("sample", ms(t0));
        self.shot.apply(ctx, &self.deltas).map_err(|e| e.to_string())?;
        if let Some(c) = self.camera {
            self.shot.scene.camera = c;
        }
        self.shot.place_splats(ctx, self.size[0], self.size[1])
    }
    fn remember(&mut self, ctx: &GpuContext) -> std::result::Result<(), String> {
        self.shot.resident.remember_pose(ctx)
    }
    fn view(&self) -> (&GpuUploadedScene, &Scene) {
        (self.shot.resident.gpu(), &self.shot.scene)
    }
    fn travel(&self) -> Option<f32> {
        self.plan.camera_only.then_some(self.plan.px)
    }
    fn traced(&mut self, ctx: &GpuContext) -> std::result::Result<(), String> {
        if self.last {
            self.shot.resident.let_go(ctx)?;
        }
        Ok(())
    }
}

impl Shot {
    /// Poses for a frame of `req` blurred over `shutter` frames; `None` when it needs no blur (shutter closed, a
    /// one-sample preview, an audit, or nothing moves).
    fn plan_motion(&mut self, req: &RenderRequest, shutter: f64, camera: Option<&Camera>, tiny: bool) -> Result<Option<MotionPlan>> {
        self.resident.set_awake(vec![]);
        if shutter.is_nan() || shutter <= 0.0 || req.audit || (req.mode == Mode::Fast && req.spp < 2) {
            return Ok(None);
        }
        let tl = self.info.timeline;
        let centre = self.time.unwrap_or_else(|| tl.time_of(tl.start));
        let len = shutter / tl.fps.max(1e-6);
        let mut d: [FrameDeltas; 3] = Default::default();
        for (d, t) in d.iter_mut().zip([centre - len * 0.5, centre, centre + len * 0.5]) {
            self.at(centre, t, d);
        }
        let mut odd: [FrameDeltas; 2] = Default::default();
        if req.mode == Mode::Pt && !tiny {
            for (d, t) in odd
                .iter_mut()
                .zip([centre - len * 0.19, centre + len * 0.19])
            {
                self.at(centre, t, d);
            }
        }
        let [a, b, c] = &d;
        // hidden at one moment of the shutter and seen at another: bent all the way through
        let seen = |d: &FrameDeltas, v: bool| d.visibility.iter().filter(|x| x.1 == v).map(|x| x.0 as usize).collect::<Vec<_>>();
        let hidden: Vec<usize> = d.iter().flat_map(|d| seen(d, false)).collect();
        self.resident.set_awake(d.iter().flat_map(|d| seen(d, true)).filter(|o| hidden.contains(o)).collect());
        let own_camera = camera.is_none();
        let mut paths = crate::particles::paths(self.source.clouds(), centre, len, 4096)?;
        paths.extend(crate::liquid::paths(self.source.liquid(), (centre * tl.fps).round(), len, 4096).map_err(input_err)?);
        if !self.source.seas().is_empty() {
            let eye = camera.copied().unwrap_or(self.scene.camera);
            let aspect = req.width as f32 / req.height.max(1) as f32;
            paths.extend(crate::water::paths(self.source.seas(), centre, len, &eye, aspect));
        }
        // the tiny picture of `still` always, or its random numbers would not be those of the frames that move
        if !tiny && paths.is_empty() && !motion::differs(a, b, own_camera) && !motion::differs(b, c, own_camera) {
            return Ok(None);
        }
        let cam = camera.copied().unwrap_or(self.scene.camera);
        let spec = &self.source.get().snapshot().deform;
        let way = |s, paths: &[_]| {
            motion::screen_motion(
                &self.scene,
                spec,
                &cam,
                !own_camera,
                s,
                paths,
                req.width,
                req.height,
            )
        };
        let [px, beside] = way([a, b, c], &paths);
        let lit = [a, c].iter().any(|d| d.lights != b.lights || d.materials != b.materials || d.visibility != b.visibility);
        // A shadow can cross the picture without its object, a rotor turn far between two of these moments, and fog has no
        // motion of its own: only a moving camera is known well enough.
        let things = !paths.is_empty() || motion::differs(a, b, false) || motion::differs(b, c, false);
        // Gaussian splats and smoke are written anew for the poses, into one buffer.
        let still = self.scene.kiln_fog.bodies.is_empty() && self.source.gas().is_empty() && !self.scene.kiln_splats;
        let camera_only = !lit && !things && still;
        let n = match req.mode {
            Mode::Fast => req.spp,
            Mode::Pt if tiny => req.spp,
            Mode::Pt => {
                let usual = motion::USUAL_POSES;
                let beside_px = beside.min(usual as f32);
                let mut n = motion::poses_for(px).max(motion::poses_for(beside_px));
                n = motion::fewer_poses(n, px.max(beside_px));
                // the way of light, colour, fog and smoke is not in `px`; what makes whole turns from one of the three
                // moments to the next seems to stand still, but not at two others
                let turns = |[x, y]: [f32; 2]| x.max(y) > 0.6 * px.max(beside) + 0.5;
                if lit || !still || n < usual && turns(way([&odd[0], b, &odd[1]], &[])) {
                    n = n.max(usual);
                }
                // to compare: so many for every picture that has blur
                let n = std::env::var("KILN_MOMENTS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .filter(|n| *n > 0)
                    .unwrap_or((n * u32::from(req.poses)).div_ceil(100));
                let n = smear_poses(smear_asked(), req.spp, px)
                    .unwrap_or_else(|| motion::moments(req.spp, n, req.fewer));
                if kiln_io::times::on() {
                    eprintln!("BLUR {px:.1} px, beside the picture {beside:.1} px, light changes: {lit}, fog or smoke: {}: {n} moments", !still);
                }
                n
            }
        };
        Ok(Some(MotionPlan { centre, len, times: motion::pose_times(centre, len, n), px, camera_only }))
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
        if crate::particles::fill(self.source.clouds(), &mut self.resident, &mut self.scene.kiln_fog, time)? {
            self.resident.write_fog(&pack_fog_again(&self.scene, &mut self.seen));
        }
        let t = Instant::now();
        self.resident.commit(ctx).map_err(gpu_err)?;
        crate::particles::split("build", t);
        // moved within a shutter they are not where `now` says
        self.particles_at = shutter.is_none().then_some(now);
        Ok(last != Some(time))
    }

    /// The glass around liquids, and the light through them, as this mode draws it. True when it was another one.
    fn draw_films(&mut self, ctx: &GpuContext, fast: bool) -> Result<bool> {
        if self.films == Some(fast) || !crate::liquid::differs(self.source.liquid()) {
            return Ok(false);
        }
        crate::liquid::show(self.source.liquid(), &mut self.resident, &self.scene, fast).map_err(gpu_err)?;
        crate::liquid::light(self.source.liquid(), &mut self.scene, fast);
        self.resident.write_materials(&self.materials()).map_err(gpu_err)?;
        self.resident.write_fog(&pack_fog(&self.scene));
        self.resident.commit(ctx).map_err(gpu_err)?;
        self.films = Some(fast);
        Ok(true)
    }

    /// Write the liquids of this frame, unless the GPU has them. True when they are others.
    /// With a `shutter` (seconds) they also move within it, so they are written anew every time.
    fn draw_liquid(&mut self, ctx: &GpuContext, shutter: Option<f64>) -> Result<bool> {
        let tl = self.info.timeline;
        let frame = self.time.map_or(tl.start as f64, |t| t * tl.fps).round();
        let now = (frame as i64, shutter.is_some());
        if self.source.liquid().is_empty() || (shutter.is_none() && self.liquid_at == Some(now)) {
            return Ok(false);
        }
        crate::liquid::write(self.source.liquid(), &mut self.resident, &self.scene, frame).map_err(input_err)?;
        if let Some(len) = shutter {
            crate::liquid::blur(ctx, self.source.liquid(), &mut self.resident, &self.scene, frame, len).map_err(input_err)?;
        }
        self.resident.commit(ctx).map_err(gpu_err)?;
        let last = self.liquid_at.replace(now);
        Ok(last.is_none_or(|l| l.0 != now.0))
    }

    /// The state at `t`, a moment of the shutter that is open around `centre`: the timeline's, and on top what the caller has said.
    fn at(&mut self, centre: f64, t: f64, out: &mut FrameDeltas) {
        self.source.get_mut().sample_shutter(centre, t, out);
        out.add(&self.said);
    }

    /// Bones and shape keys that nobody has set yet take the pose of the shot's frame.
    fn first_pose(&mut self, ctx: &GpuContext) -> Result<()> {
        if !self.resident.wants_pose() {
            return Ok(());
        }
        let tl = self.info.timeline;
        let mut d = FrameDeltas::default();
        self.source.get_mut().sample(self.time.unwrap_or_else(|| tl.time_of(tl.start)), &mut d);
        if !d.joint_rows.is_empty() {
            self.resident.write_joint_matrices(&d.joint_rows).map_err(gpu_err)?;
        }
        if !d.morph_weights.is_empty() {
            self.resident.write_morph_weights(&d.morph_weights).map_err(gpu_err)?;
        }
        if !self.resident.wants_pose() {
            self.resident.commit(ctx).map_err(gpu_err)?;
        }
        Ok(())
    }

    /// Write the seas for this moment and camera, unless the GPU has them. True when they changed.
    /// With a `shutter` (seconds) they can also move within it, so they are written anew every time.
    fn draw_water(&mut self, ctx: &GpuContext, width: u32, height: u32, shutter: Option<f64>) -> Result<bool> {
        if self.source.seas().is_empty() {
            return Ok(false);
        }
        let tl = self.info.timeline;
        let time = self.time.unwrap_or_else(|| tl.time_of(tl.start));
        let cam = self.scene.camera;
        // its mesh fits what the camera sees, however many pixels that has
        let aspect = width as f32 / height.max(1) as f32;
        let now = (crate::particles::seen(time, &cam, 0), aspect.to_bits());
        if shutter.is_none() && self.sea_at == Some(now) {
            return Ok(false);
        }
        crate::water::update(ctx, self.source.seas(), &mut self.resident, &self.scene, time, shutter, &cam, aspect)?;
        let t = Instant::now();
        self.resident.commit(ctx).map_err(gpu_err)?;
        crate::particles::split("sea build", t);
        self.sea_at = shutter.is_none().then_some(now);
        Ok(true)
    }

    /// Whether `d` changes anything besides the camera: a light that holds its value keeps the history of `fast`.
    fn changed_by(&self, d: &FrameDeltas) -> bool {
        let held = |i: u32, s: &LightState| self.scene.lights.get(i as usize).is_some_and(|l| LightState::of(l) == *s);
        let same = |i: u32, v: bool| self.scene.objects.get(i as usize).is_some_and(|o| o.visible == v);
        let gas = self.time.map(|t| (t * self.info.timeline.fps).round() as i64);
        let gas = !self.source.gas().is_empty() && gas != self.gas_at;
        let reel = self.next_picture().is_some();
        !(d.transforms.is_empty() && d.joint_rows.is_empty() && d.morph_weights.is_empty() && d.materials.is_empty())
            || d.lights.iter().any(|(i, s)| !held(*i, s))
            || d.visibility.iter().any(|&(i, v)| !same(i, v))
            || gas
            || reel
    }

    /// The picture of the film around the scene for the current time, when it is another one than is shown.
    fn next_picture(&self) -> Option<usize> {
        let i = self.source.reel()?.index(self.time? * self.info.timeline.fps);
        (self.reel_at != Some(i)).then_some(i)
    }

    /// Apply absolute animated state: incremental GPU updates only.
    fn apply(&mut self, ctx: &GpuContext, d: &FrameDeltas) -> Result<()> {
        let t = Instant::now();
        // Bodies of fog are not in the ray tracing scene: they follow their objects here, their noise the time.
        let mut fog = std::mem::take(&mut self.scene.kiln_fog);
        let mut fog_moved = false;
        if let Some(t) = self.time.map(|t| t as f32).filter(|t| fog.time != *t && fog.drifts()) {
            fog.time = t;
            fog_moved = true;
        }
        for &(oi, m) in &d.transforms {
            let o = oi as usize;
            if let Some(b) = fog.bodies.iter_mut().find(|b| b.object == o) {
                if b.grid.is_none() {
                    b.transform = m; // particles drawn as fog are in world space
                    fog_moved = true;
                }
                continue;
            }
            if !self.resident.is_dynamic(o) && self.scene.objects.get(o).is_some_and(|x| !x.visible) {
                continue; // a body of fog too many: not drawn, so nothing to move
            }
            self.resident.set_object_transform(o, &m).map_err(gpu_err)?;
            if let Some(obj) = self.scene.objects.get_mut(o) {
                obj.transform = m;
                obj.inv_transform = m.inverse();
            }
        }
        for &(oi, v) in &d.visibility {
            let o = oi as usize;
            if let Some(b) = fog.bodies.iter_mut().find(|b| b.object == o) {
                b.visible = v;
                fog_moved = true;
                continue;
            }
            if !self.resident.is_dynamic(o) && self.scene.objects.get(o).is_some_and(|x| !x.visible) {
                continue;
            }
            self.resident.set_object_visible(o, v).map_err(gpu_err)?;
            if let Some(obj) = self.scene.objects.get_mut(o) {
                obj.visible = v;
            }
        }
        if let Some(fast) = self.films.filter(|_| !d.visibility.is_empty()) {
            crate::liquid::show(self.source.liquid(), &mut self.resident, &self.scene, fast).map_err(gpu_err)?;
        }
        self.scene.kiln_fog = fog;
        let film = self.next_picture();
        if let (Some(i), Some(r)) = (film, self.source.reel_mut()) {
            r.show(i, self.reel_at, &mut self.resident).map_err(|e| input_err(format!("world pano=: {e}")))?;
            self.reel_at = Some(i);
        }
        if let Some(t) = self.time {
            let f = t * self.info.timeline.fps;
            if crate::gas::show(self.source.gas(), &mut self.scene, &mut self.gas_at, f) {
                fog_moved = true;
                self.resident.write_grids(&jolteon_gpu::upload::pack_grids(&self.scene)).map_err(gpu_err)?;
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
                l.kind = s.kind;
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
            self.resident.write_materials(&self.materials()).map_err(gpu_err)?;
        }
        // k115: with the spheres around what glows, which follow the objects and their materials
        let foggy = self.scene.volume.density > 0.0 || !self.scene.kiln_fog.bodies.is_empty();
        if fog_moved || foggy && !(d.transforms.is_empty() && d.visibility.is_empty() && d.materials.is_empty()) {
            self.resident.write_fog(&pack_fog_again(&self.scene, &mut self.seen));
        }
        ctx.stage("write", ms(t));
        let t = Instant::now();
        self.resident.commit(ctx).map_err(gpu_err)?;
        ctx.stage("commit", ms(t));
        Ok(())
    }

    /// The materials as the GPU has them.
    fn materials(&self) -> Vec<jolteon_gpu::upload::GpuMaterial> {
        let own = pack_materials(&self.scene).0;
        match self.look {
            Some(look) => own.iter().enumerate().map(|(k, m)| look(k, m)).collect(),
            None => own,
        }
    }

    /// k87: turn the strands' ribbons to this frame's camera and main light. `fast` draws strands finer than a pixel
    /// fewer and wider; `pt` samples them as they are (wide ones cost dense fur 6 % of its light).
    fn face_strands(&mut self, ctx: &GpuContext, req: &RenderRequest) -> Result<()> {
        let min_px = if req.mode == Mode::Fast { 1.0 } else { 0.0 };
        if let Some(mut v) = crate::strands::view(&self.scene, req.width, req.height, min_px) {
            v.turned = req.mode != Mode::Fast;
            self.resident.set_strand_view(&v);
            self.resident.commit(ctx).map_err(gpu_err)?;
        }
        Ok(())
    }

    /// k120: project the Gaussian splats for the camera and the objects as they stand now.
    fn place_splats(&mut self, ctx: &GpuContext, width: u32, height: u32) -> std::result::Result<(), String> {
        if self.source.splats().is_empty() {
            return Ok(());
        }
        let t = Instant::now();
        self.resident.write_splats(ctx, &crate::splats::block(self.source.splats(), &self.scene, width, height))?;
        ctx.stage("splats", ms(t));
        Ok(())
    }

    /// k36: the world sun is EEVEE's (World > Sun). `pt` integrates the full HDRI itself (NEE CDF and escaped rays,
    /// as Cycles does), so with the sun lit the bright region would count twice (hero: +10-25% radiance, hard
    /// shadow). Zeroing its power keeps light indices and buffer sizes; the CDF gives it ~no picks.
    fn set_world_sun(&mut self, on: bool) -> Result<()> {
        if !self.world_sun.is_empty() && self.world_sun_on != on {
            for &(li, power) in &self.world_sun {
                self.scene.lights[li].power = if on { power } else { 0.0 };
            }
            self.resident
                .write_lights(&pack_lights(&self.scene).0)
                .map_err(gpu_err)?;
            self.world_sun_on = on;
        }
        Ok(())
    }

    /// Leaves of Kiln's trees know how much sky they see, for `fast` alone: `pt` finds out with its rays, and an occlusion
    /// picture darkens its first bounce once more.
    fn set_shade(&mut self, on: bool) -> Result<()> {
        if !self.shade.is_empty() && self.shade_on != on {
            for (m, less) in &self.shade {
                self.scene.materials[*m].textures.occlusion_strength = if on { *less } else { 0.0 };
            }
            self.resident.write_materials(&self.materials()).map_err(gpu_err)?;
            self.shade_on = on;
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
    /// The picture that is asked for is the last one of its shot ([`Session::render_last`]).
    last: bool,
    passes_on: bool,
    passes: Option<Passes>,
    /// kiln-comp for the path tracer's Glare Bloom, on its own wgpu device (jolteon drives Vulkan / Metal
    /// directly, there is no wgpu device to share), made at the first `bloom`. While it cannot be opened pt
    /// keeps jolteon's CPU glare.
    comp: Option<SharedComp>,
    /// kiln-comp for fast mode's graph, made at the first graph.
    fast_comp: Option<FastComp>,
    /// Compositor time of the last render, ms.
    comp_ms: Option<f64>,
    shutter: Option<f64>,
    last_motion: Option<MotionStats>,
    /// `render still=auto`: on, its clean picture, and how the last frame was made.
    still: bool,
    ground: Option<Box<Ground>>,
    /// [`Session::posing`].
    posing: bool,
    last_still: Option<StillStats>,
    /// The tiny picture of `still` is being made: motion blur takes one pose per sample.
    tiny: bool,
    last_room: Option<RoomStats>,
    keep_rooms: bool,
    lay: layers::Layers,
    /// The sky of the last load, made ready for lighting: most edits that load a scene again leave it as it is.
    sky: RefCell<Option<Sky>>,
}

/// A sky with the lamps that `fast` has for its sun (k19) and for a part of the rest (k210), if the scene wants that.
struct Sky {
    of: EnvConfig,
    env: BakedEnv,
    sun: Option<KilnWorldSun>,
    lamp: Option<KilnWorldSun>,
    wants_lamp: bool,
}

impl Sky {
    /// The sky `env`: `kept` when it is that one, else made and kept.
    fn of<'a>(kept: &'a mut Option<Sky>, env: &EnvConfig, wants_lamp: bool) -> &'a Sky {
        if !kept.as_ref().is_some_and(|k| k.wants_lamp == wants_lamp && same_sky(&k.of, env)) {
            *kept = None; // its memory first
        }
        kept.get_or_insert_with(|| {
            let of = env.clone();
            let (env, sun, lamp) = if wants_lamp {
                BakedEnv::build_kiln_lamp(env, 10.0)
            } else {
                let (env, sun) = BakedEnv::build_kiln(env, 10.0);
                (env, sun, None)
            };
            Sky { of, env, sun, lamp, wants_lamp }
        })
    }

    /// Its lamps, to follow those of the scene.
    fn lamps(&self) -> Vec<Light> {
        // a face turned to a lamp so wide gets 0.87 of its strength
        let all = [(&self.sun, "kiln_world_sun", 0.526, 1.0), (&self.lamp, "kiln_sky_lamp", KILN_SKY_LAMP, 0.87)];
        let lamp = |(s, name, wide, gets): (&Option<KilnWorldSun>, &str, f32, f32)| {
            let s = s.as_ref()?;
            let m = s.irradiance.x.max(s.irradiance.y).max(s.irradiance.z);
            let in_sky = name == "kiln_sky_lamp"; // k215
            Some(Light { in_sky, ..Light::sun(name, s.dir_to_sun, s.irradiance / m, m / gets, wide) })
        };
        all.into_iter().filter_map(lamp).collect()
    }
}

/// Do both make the same [`BakedEnv`], bit for bit?
fn same_sky(a: &EnvConfig, b: &EnvConfig) -> bool {
    let rest = |e: &EnvConfig| [e.exposure_ev, e.rotation_deg, e.bg_blur, e.bg_exposure_ev].map(f32::to_bits);
    rest(a) == rest(b)
        && match (&a.preset, &b.preset) {
            (EnvPreset::Hdri(x), EnvPreset::Hdri(y)) => {
                (x.width, x.height, x.is_srgb, x.sampler) == (y.width, y.height, y.is_srgb, y.sampler)
                    && (std::sync::Arc::ptr_eq(&x.rgba8, &y.rgba8) || x.rgba8 == y.rgba8)
                    && (std::sync::Arc::ptr_eq(&x.rgba32f, &y.rgba32f)
                        || x.rgba32f.len() == y.rgba32f.len()
                            && x.rgba32f.iter().zip(&*y.rgba32f).all(|(p, q)| p.to_bits() == q.to_bits()))
            }
            (EnvPreset::Hdri(_), _) | (_, EnvPreset::Hdri(_)) => false,
            (x, y) => format!("{x:?}") == format!("{y:?}"),
        }
}

#[path = "layers.rs"]
mod layers;
pub(crate) use layers::Named;
pub use layers::{Cover, Layer, LayerPx, LAYERS, RANKS};
#[path = "trial.rs"]
mod trial;
pub use trial::{Ahead, Secs, Sum};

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
        own_comp().map(Self::Host)
    }
}

/// A compositor on a device of its own.
fn own_comp() -> std::result::Result<SharedComp, String> {
    kiln_comp::Comp::new().map(|c| Rc::new(RefCell::new(c))).map_err(|e| e.to_string())
}

/// What `slot` holds, or what `open` makes. One that could not be opened (a full card) is asked for again by the next picture.
fn opened<T: Clone>(slot: &mut Option<T>, open: impl FnOnce() -> std::result::Result<T, String>) -> std::result::Result<T, String> {
    match slot {
        Some(c) => Ok(c.clone()),
        None => open().map(|c| slot.insert(c).clone()),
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

/// While the driver compiles the kernels for the first picture on this machine: how long already, and what to say
/// ([`jolteon_gpu::kiln_warm::PREPARING`]). `None` when nothing waits for that.
pub fn preparing() -> Option<(std::time::Duration, &'static str)> {
    use jolteon_gpu::kiln_warm::{preparing, PREPARING};
    preparing().map(|d| (d, PREPARING))
}

/// Seconds this process has waited for the driver to compile kernels: no part of what a picture takes.
pub fn prepared_secs() -> f64 {
    jolteon_gpu::kiln_warm::waited().as_secs_f64()
}

impl Session {
    /// Compile every kernel into the driver's cache, so no render has to: `kiln warm`. `blended` = material
    /// graphs on blended surfaces too (minutes). `progress(done, all, kernel, seconds)`.
    pub fn warm_all(&self, blended: bool, progress: &mut dyn FnMut(usize, usize, &str, f32)) -> Result<()> {
        self.ctx.kiln_warm(blended, progress).map_err(|e| RenderError::new(ErrorKind::Gpu, e))
    }

    /// Open the GPU (Vulkan with ray queries). Fails with `E_NO_GPU` when there is no usable GPU or the only
    /// device is a CPU rasterizer.
    pub fn new() -> Result<Self> {
        // a scene that `kiln render --keep` left on the card makes room first
        kiln_io::keep::let_go();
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
            last: false,
            passes_on: false,
            passes: None,
            comp: None,
            fast_comp: None,
            comp_ms: None,
            shutter: None,
            last_motion: None,
            still: false,
            posing: false,
            ground: None,
            last_still: None,
            tiny: false,
            last_room: None,
            keep_rooms: false,
            lay: Default::default(),
            sky: RefCell::new(None),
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

    /// Whether the loaded scenes need a finely packed film: film grain in their `comp` lines, or a drawing.
    pub fn is_fine(&self) -> bool {
        self.shots.iter().flatten().any(|s| s.source.is_drawn() || s.source.comp().is_some_and(|g| g.grains()))
    }

    /// ms the last render spent in its compositor graph (`None`: the scene has no `comp` lines).
    pub fn last_comp_ms(&self) -> Option<f64> {
        self.comp_ms
    }

    /// Fast mode's compositor works on the renderer's own device, without copies through host memory. `false` before the
    /// first graph and on a GPU with one compute queue.
    pub fn comp_on_card(&self) -> bool {
        matches!(self.fast_comp, Some(FastComp::Card(_)))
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

    /// Where the time since the last call went, in ms per named stage: `sample` (animation), `write` + `commit` (scene
    /// update; `gpu_deform`, `gpu_blas`, `gpu_tlas` inside it), `trace`, `unpack`, `oidn_*`, `glare`, `resolve`, ...
    /// and `gpu_all`, the GPU time of every submission of the renderer.
    ///
    /// ```no_run
    /// # fn f(s: &mut kiln_render::Session) -> kiln_render::Result<()> {
    /// s.render_frame(0, &kiln_render::RenderRequest::pt(1920, 1080, 32))?;
    /// for (stage, ms) in s.take_stages() {
    ///     println!("{stage} {ms:.1} ms");
    /// }
    /// # Ok(()) }
    /// ```
    pub fn take_stages(&self) -> Vec<(&'static str, f64)> {
        self.ctx.take_stages()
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
        self.edited();
        let src = IrSource::new(scene, assets, opts)?;
        let old = self.shots[i].take();
        let seen = old.filter(|_| self.keep_rooms).and_then(|s| s.rooms).map(|r| r.seen);
        self.active = None;
        self.reset_history();
        let mut shot = self.upload(Src::Ir(Box::new(src)))?;
        if let (Some(r), Some(seen)) = (shot.rooms.as_mut(), seen) {
            r.seen = seen;
        }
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
            self.ground = None;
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

    fn upload(&self, mut source: Src) -> Result<Shot> {
        let t0 = Instant::now();
        self.ctx.kiln_build.set(0); // k160: each scene starts with the smallest path tracer
        let snap = source.get().snapshot();
        let mut scene = snap.scene.clone();
        let smoke: Vec<usize> = crate::particles::smoke(source.clouds()).collect();
        let fog_warning = crate::fog::take(&mut scene, &smoke);
        crate::splats::take(&mut scene, source.splats());
        crate::fog::fill_empty(&mut scene);
        crate::gas::prepare(source.gas(), &mut scene, snap.timeline.start as f64);
        scene.kiln_fog.time = snap.timeline.time_of(snap.timeline.start) as f32;
        // EEVEE's World > Sun (Blender defaults: threshold 10, angle 0.526 deg, shadows on): world radiance
        // above the threshold lights the scene as a shadowed sun instead of through the probes (NOTES k19).
        let shade = crate::open::shaded(&scene);
        let _all = kiln_io::times::step("upload");
        let t = kiln_io::times::step("sky");
        let mut kept = self.sky.borrow_mut();
        let sky = Sky::of(&mut kept, &scene.env, source.sky_lamp());
        let env = &sky.env;
        drop(t);
        let mut world_sun = vec![];
        for l in sky.lamps() {
            world_sun.push((scene.lights.len(), l.power));
            scene.lights.push(l);
        }
        scene.kiln_lut = source.lut();
        let clouds = source.clouds();
        let mut deform = snap.deform_mask();
        crate::particles::quads(clouds).for_each(|o| deform[o] = true);
        source.seas().iter().flat_map(|w| [Some(w.object), w.spray.map(|s| s.0)]).flatten().for_each(|o| deform[o] = true);
        let room = source.room_light().then(|| crate::room::Room::world(env, scene.kiln_world_reflect, crate::room::ROWS));
        source.liquid().iter().for_each(|b| deform[b.object] = true);
        let t = kiln_io::times::step("to the card");
        let mut resident = ResidentScene::upload_with_pool(
            &self.ctx,
            &scene,
            env,
            false,
            0,
            &snap.dynamic,
            &deform,
            crate::particles::pool(clouds),
            if room.is_some() { crate::room::ROWS } else { 0 },
        )
        .map_err(|e| RenderError::new(ErrorKind::Gpu, format!("upload '{}': {e}", snap.name)))?;
        drop(t);
        crate::particles::prepare(clouds, &mut resident, &mut scene).map_err(gpu_err)?;
        source.liquid().iter().try_for_each(|b| resident.set_moving_mesh(b.object)).map_err(gpu_err)?;
        for (oi, _) in source.seas().iter().filter_map(|w| w.spray) {
            resident.set_particle_quads(oi, true, true, false).map_err(gpu_err)?;
            resident.set_mist(oi).map_err(gpu_err)?;
        }
        for w in source.seas() {
            resident.set_moving_mesh(w.object).map_err(gpu_err)?;
        }
        if !snap.deform.is_empty() {
            resident
                .attach_deform(&self.ctx, &snap.deform.as_input())
                .map_err(gpu_err)?;
        }
        crate::source::uploaded(&mut scene);
        let info = ShotInfo {
            name: snap.name.clone(),
            objects: snap.scene.objects.len(),
            dynamic_objects: snap.dynamic.iter().filter(|d| **d).count(),
            deform_vertices: snap.deform.vertex_count(),
            lights: scene.lights.len(),
            timeline: snap.timeline,
            upload_ms: ms(t0),
            upload_bytes: resident.upload_bytes(),
            warnings: snap.warnings.iter().cloned().chain(fog_warning).chain(crate::splats::warning(source.splats(), &snap.scene.camera)).collect(),
        };
        match &mut source {
            Src::Dyn(s) => s.uploaded(),
            Src::Ir(s) => s.uploaded(),
        }
        // the GPU holds the seas now and they are written anew for each frame: their first meshes are of no use
        let own: Vec<usize> =
            source.seas().iter().flat_map(|w| [Some(w.object), w.spray.map(|s| s.0)]).flatten().collect();
        crate::water::forget(&mut scene, &own);
        if let Src::Ir(s) = &mut source {
            crate::water::forget(&mut s.snapshot_mut().scene, &own);
        }
        Ok(Shot {
            source,
            time: None,
            fresh: true,
            said: FrameDeltas::default(),
            scene,
            resident,
            info,
            world_sun,
            world_sun_on: true,
            shade,
            shade_on: true,
            particles_at: None,
            sea_at: None,
            particles_time: None,
            gas_at: None,
            liquid_at: None,
            films: None,
            reel_at: None,
            off_pose: false,
            seen: MeshMaterials::default(),
            rooms: room.map(|w| Rooms { world: Some(Rc::new(w)), seen: vec![] }),
            look: None,
        })
    }

    /// Shot `i` as it came from kiln-ir.
    fn ir_mut(&mut self, i: usize) -> Result<&mut IrSource> {
        match &mut self.shot_mut(i)?.source {
            Src::Ir(s) => Ok(s),
            Src::Dyn(_) => Err(input_err("the active shot was not loaded from kiln-ir (use apply_deltas)")),
        }
    }

    /// Light shot `i` with the sky `env`, in the place of its own (k214). `Err`: why the scene has to be loaded again.
    fn other_sky(&mut self, i: usize, env: EnvConfig) -> std::result::Result<(), String> {
        let sh = self.shots[i].as_mut().ok_or("no shot loaded")?;
        let mut kept = self.sky.borrow_mut();
        let sky = Sky::of(&mut kept, &env, sh.source.sky_lamp());
        let lamps = sky.lamps();
        if lamps.len() != sh.world_sun.len() || lamps.iter().zip(&sh.world_sun).any(|(l, held)| l.name != sh.scene.lights[held.0].name) {
            return Err("the sun in the picture of the world came or went".into());
        }
        if !sh.resident.write_env(&env, &sky.env) {
            return Err("the picture of the world has another size".into());
        }
        for (l, held) in lamps.into_iter().zip(&mut sh.world_sun) {
            held.1 = l.power;
            sh.scene.lights[held.0] = Light { power: if sh.world_sun_on { l.power } else { 0.0 }, ..l };
        }
        if !sh.world_sun.is_empty() {
            sh.resident.write_lights(&pack_lights(&sh.scene).0)?;
        }
        if let Some(r) = &mut sh.rooms {
            r.world = Some(Rc::new(crate::room::Room::world(&sky.env, sh.scene.kiln_world_reflect, crate::room::ROWS)));
        }
        if let Src::Ir(s) = &mut sh.source {
            s.set_env(env.clone());
        }
        sh.scene.env = env;
        if let Some(rt) = self.rt.as_mut() {
            rt.mark_scene_changed();
        }
        Ok(())
    }

    /// Apply a kiln-ir edit to the active shot. `scene` is the scene after the edit (`cs` turned the shot's
    /// previous scene into it). Moves, visibility, base colour / metal / rough / glow, what lights and cameras are set to and
    /// the light of the world update the resident scene in place; anything else re-exports and re-uploads this shot (same
    /// [`ShotId`], history reset).
    pub fn apply(
        &mut self,
        scene: &kiln_ir::Scene,
        cs: &kiln_ir::ChangeSet,
        assets: &mut Assets,
    ) -> Result<ApplyReport> {
        let i = self.active_index()?;
        self.edited();
        let plan = self.ir_mut(i)?.plan(scene, cs, assets).and_then(|mut e| match e.sky.take() {
            Some(env) => self.other_sky(i, env).map(|()| e),
            None => Ok(e),
        });
        let src = self.ir_mut(i)?;
        let plan = plan.and_then(|e| src.commit_locals(&e.locals).map(|()| e));
        match plan {
            Ok(mut e) => {
                src.set_ir(scene, e.plain.take());
                src.set_glow(&e.deltas.materials);
                let numbers = if e.locals.is_empty() { vec![] } else { src.number_moved() };
                let look = e.look.take().map(|l| {
                    let lights = src.relight(l);
                    let s = &src.snapshot().scene;
                    e.deltas.camera = Some(s.camera);
                    e.deltas.rays = s.kiln_rays.clone();
                    lights
                });
                if !self.keep_rooms {
                    self.shot_mut(i)?.rooms.iter_mut().for_each(|r| r.seen.clear());
                }
                let sh = self.shot_mut(i)?;
                for (o, code) in numbers {
                    sh.scene.objects[o].kiln_vary = code;
                    sh.resident.set_object_vary(o, code);
                }
                let seen = look.is_some();
                if let Some(all) = look {
                    // as they were loaded; the frame's own state comes after it
                    let sh = self.shot_mut(i)?;
                    for (k, was, mut l) in all {
                        let held = &mut sh.scene.lights[k];
                        if held.falloff_smooth != was.falloff_smooth {
                            l.falloff_smooth = held.falloff_smooth; // the lamp of a flame
                        }
                        e.deltas.lights.push((k as u32, LightState::of(&l)));
                        *held = l;
                    }
                    if let Some(rt) = self.rt.as_mut() {
                        rt.mark_scene_changed();
                    }
                }
                self.put(&e.deltas)?;
                let sh = self.shot_mut(i)?;
                if !sh.said.is_empty() {
                    sh.said.add(&e.deltas); // the edit came later
                }
                if !e.locals.is_empty() || seen {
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
                let time = self.shot(i)?.time;
                self.reload_ir_with(scene, assets, &opts)?;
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

    #[doc(hidden)]
    pub fn warm_tiles(&self, build: usize) -> Result<()> {
        self.ctx.warm_tiles(build).map_err(gpu_err)
    }

    #[doc(hidden)]
    pub fn set_raw_tiles(&mut self, tiles: Option<&[[u32; 4]]>) {
        self.ctx.set_tiles(tiles);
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

    /// While `on`, the light of rooms ([`Session::last_room`]) outlives changes to the scene: for a caller that uploads the
    /// next pose of a character before each frame. Off (the default), an edit has the pictures taken again.
    pub fn keep_rooms(&mut self, on: bool) {
        self.keep_rooms = on;
    }

    /// How the last `fast` render was lit by the room around its camera; `None` when it was not (outdoors, or
    /// `world room_light=false`).
    pub fn last_room(&self) -> Option<RoomStats> {
        self.last_room
    }

    /// How the last render was motion-blurred; `None` when it was not.
    pub fn last_motion(&self) -> Option<MotionStats> {
        self.last_motion
    }

    /// How many moving meshes of the active shot got a new ray search tree because their pose had made the old one slow.
    pub fn trees_built(&self) -> u32 {
        self.active.and_then(|i| self.shot(i).ok()).map_or(0, |s| s.resident.trees_built())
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
        let (i, keep) = (self.active_index()?, self.keep_rooms);
        let sh = self.shot_mut(i)?;
        if sh.said.changes_scene() && !keep {
            sh.rooms.iter_mut().for_each(|r| r.seen.clear());
        }
        sh.said.clear();
        self.go(t)
    }

    /// The active shot at time `t`, and what the caller has said on top of it.
    fn go(&mut self, t: f64) -> Result<f64> {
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
        d.add(&sh.said);
        let sample_ms = ms(t0);
        sh.time = Some(t);
        sh.fresh = false;
        if cut {
            // the other camera's pictures are no history for this one
            self.reset_history();
        }
        let sh = self.shot_mut(i)?;
        // material graphs that read `time` / `frame`
        let fps = sh.info.timeline.fps;
        let changed = sh.resident.set_kiln_time(t as f32, (t * fps) as f32);
        sh.off_pose = false;
        self.ctx.stage("sample", sample_ms);
        if let Some(rt) = self.rt.as_mut().filter(|_| changed) {
            rt.mark_scene_changed();
        }
        let before = self.pending_update_ms;
        let r = self.put(&d);
        self.scratch = d;
        r?;
        self.pending_update_ms = before + ms(t0);
        Ok(self.pending_update_ms - before)
    }

    /// Apply absolute animated state to the active shot: incremental GPU updates only (instance transforms,
    /// GPU skinning/morphs + BLAS refit, TLAS rebuild, light/material buffer writes, camera). What it does not name stands as the
    /// timeline has it, in a shot that was only loaded at its first frame. It holds until the time is set the next time: then what the
    /// timeline moves is as the timeline has it, and what it does not move (a camera that stands, a colour) stays as it was said.
    /// An edit ([`Session::apply`]) that moves something or changes a lamp or a camera sets the time again.
    pub fn apply_deltas(&mut self, d: &FrameDeltas) -> Result<()> {
        let (i, keep) = (self.active_index()?, self.keep_rooms);
        self.first_frame(i)?;
        self.put(d)?;
        let sh = self.shot_mut(i)?;
        sh.said.add(d);
        if d.changes_scene() && !keep {
            sh.rooms.iter_mut().for_each(|r| r.seen.clear()); // other things and lamps, another light in the room
        }
        Ok(())
    }

    /// A shot that was only loaded goes to its first frame.
    fn first_frame(&mut self, i: usize) -> Result<()> {
        if self.shot(i)?.fresh {
            let start = self.timeline()?.start;
            if let Err(e) = self.set_frame(start) {
                self.shot_mut(i)?.fresh = true; // a full card: the next picture tries again
                return Err(e);
            }
        }
        Ok(())
    }

    /// [`Session::apply_deltas`] for the session's own steps.
    fn put(&mut self, d: &FrameDeltas) -> Result<()> {
        let t0 = Instant::now();
        let i = self.active_index()?;
        let shot = self.shots[i]
            .as_mut()
            .ok_or_else(|| input_err("no shot loaded"))?;
        let changed = shot.changed_by(d);
        let r = shot.apply(&self.ctx, d);
        if let Some(rt) = self.rt.as_mut().filter(|_| changed) {
            rt.mark_scene_changed(); // after a refused step too: the next picture makes up for it
        }
        r?;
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

    /// Create the pipelines and frame buffers `req` needs, so the first frame does not pay for them: of the path tracer only
    /// the build that the active shot takes, or without a shot the one that most scenes take. Returns the wall time spent.
    pub fn warm(&mut self, req: &RenderRequest) -> Result<f64> {
        req.validate()?;
        let t0 = Instant::now();
        let cfg = req.config(&Scene::default());
        let shot = self.active_index().ok().and_then(|i| self.shots[i].as_ref());
        self.ctx.warm_pipelines(&cfg, shot.map(|s| (s.resident.gpu(), &s.scene)));
        if req.mode == Mode::Fast && self.rt.is_none() {
            self.rt = Some(
                GpuRealtimeSession::new(&self.ctx, req.width, req.height, 0).map_err(gpu_err)?,
            );
            self.rt_size = (req.width, req.height);
        }
        Ok(ms(t0))
    }

    /// Render the active shot in its current state. A stereo camera draws both eyes, each in its part of the picture.
    ///
    /// The last picture of a scene: [`Session::render_last`].
    pub fn render(&mut self, req: &RenderRequest) -> Result<Frame> {
        req.validate()?;
        let i = self.active_index()?;
        self.first_frame(i)?;
        self.shots[i].iter_mut().try_for_each(|s| s.first_pose(&self.ctx))?;
        let own = self.shots[i].as_ref().map(|s| s.scene.camera);
        let pair = match self.shots[i].as_ref() {
            // a camera from outside is one eye
            Some(Shot { source: Src::Ir(s), info, time, said, .. }) if self.camera_override.is_none() && said.camera.is_none() => {
                s.stereo(time.unwrap_or_else(|| info.timeline.time_of(info.timeline.start)))
            }
            _ => None,
        };
        let f = match pair {
            Some(p) => {
                self.last = false; // the other eye sees it too
                self.render_pair(req, i, p.layout)
            }
            None if self.still && req.mode == Mode::Pt => self.render_still(req),
            None => self.render_one(req),
        };
        if let (Err(_), Some(s), Some(c)) = (&f, self.shots[i].as_mut(), own) {
            s.scene.camera = c; // a picture that failed may have stopped while another camera stood in for it
        }
        f
    }

    /// From now on [`Session::render`] traces only what changes in the frames of a `pt` film (`render still=auto`): the
    /// first frame in full and with more samples, later ones where something moves, over that clean picture. The frame
    /// that needs it is traced in full; [`Session::last_still`] says which and why. Off drops the clean picture.
    ///
    /// ```no_run
    /// # fn main() -> kiln_render::Result<()> {
    /// # let mut s = kiln_render::Session::new()?;
    /// s.set_still(true);
    /// for f in 0..30 {
    ///     s.render_frame(f, &kiln_render::RenderRequest::pt(960, 540, 64))?;
    ///     println!("{:?}", s.last_still());
    /// }
    /// s.set_still(false);
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_still(&mut self, on: bool) {
        self.still = on;
        (self.ground, self.last_still) = (None, None);
    }

    /// From now on `pt` pictures are drawn in `n` x `n` parts (`1`: whole), for sizes that need too much memory whole: the same rays, and
    /// the denoiser and the compositor see one part after the other. `KILN_PARTS=<n>` asks for it from the start.
    pub fn set_parts(&mut self, n: u32) {
        self.ctx.set_parts(n);
    }

    /// Parts along one side of a `pt` picture ([`Session::set_parts`]).
    pub fn parts(&self) -> usize {
        self.ctx.parts()
    }

    /// The build of the path tracer that the last `pt` picture came from: `lean`, `fur`, `film`, `sparks`, `plain`, `whole` or `sea`.
    pub fn path_tracer(&self) -> &'static str {
        jolteon_gpu::upload::BUILDS[self.ctx.kiln_build.get()].0
    }

    /// While `on`, `pt` takes the whole path tracer also for scenes that a smaller build can draw. For tests that compare the two.
    pub fn whole_path_tracer(&mut self, on: bool) {
        self.ctx.kiln_whole.set(on);
        self.ctx.kiln_build.set(0);
    }

    /// While `on`, [`Session::apply`] and [`Session::reload_ir_with`] pose the scene of a film for its next frame (rigs
    /// that are bent outside this crate). Otherwise they are edits, after which the clean picture of
    /// [`Session::set_still`] is made anew.
    pub fn posing(&mut self, on: bool) {
        self.posing = on;
    }

    fn edited(&mut self) {
        if !self.posing {
            self.ground = None;
        }
    }

    /// While `held`, pictures are made as if [`Session::set_still`] were off, and the clean picture is kept: for one of
    /// another size between two frames of a film.
    pub fn hold_still(&mut self, held: bool) {
        self.still = !held;
    }

    /// How the last frame was made; `None` = [`Session::set_still`] is off.
    pub fn last_still(&self) -> Option<StillStats> {
        self.last_still
    }

    /// Trace only `tiles` of the active shot as it is now, take the rest from the clean picture of
    /// [`Session::set_still`], and denoise the joined picture as a whole. An error without a clean picture of this size,
    /// or with `denoise=kiln`.
    pub fn render_tiles(&mut self, req: &RenderRequest, tiles: &[Tile]) -> Result<Frame> {
        req.validate()?;
        self.first_frame(self.active_index()?)?;
        let grid = Grid { w: req.width, h: req.height };
        if let Some(why) = self.no_still(req) {
            return Err(input_err(format!("render_tiles: {why}")));
        }
        let Some(ground) = self.ground.take().filter(|g| g.grid == grid) else {
            return Err(input_err("render_tiles: no clean picture of this size (set_still, then render)"));
        };
        self.joined(req, ground, &grid.of_tiles(tiles))
    }

    /// Why `req` cannot be joined from parts.
    fn no_still(&self, req: &RenderRequest) -> Option<&'static str> {
        let i = self.active_index().ok();
        let clouds = i.and_then(|i| self.shots[i].as_ref()).is_some_and(|s| !s.source.clouds().is_empty());
        let seas = i.and_then(|i| self.shots[i].as_ref()).is_some_and(|s| !s.source.seas().is_empty());
        if req.mode != Mode::Pt || req.audit {
            return Some("only pt pictures without an audit");
        }
        match req.denoise {
            kiln_ir::Denoise::Off => None,
            kiln_ir::Denoise::Oidn if self.ctx.oidn_device().is_some() => None,
            _ => Some("Kiln's own denoiser needs the whole frame"),
        }
        .or(clouds.then_some("particles are everywhere"))
        .or(seas.then_some("the sea moves everywhere"))
        .or(i.is_some_and(|i| !self.wanted_layers(i).is_empty()).then_some("layers need the whole frame"))
    }

    /// Trace the blocks `on`, the others are those of `ground`, which goes back into the session.
    fn joined(&mut self, req: &RenderRequest, ground: Box<Ground>, on: &[bool]) -> Result<Frame> {
        let grid = ground.grid;
        let keep: Vec<bool> = on.iter().map(|v| !v).collect();
        self.ctx.set_tiles(Some(&grid.tiles(on)));
        let shared = Rc::new(RefCell::new(ground));
        let g = shared.clone();
        self.ctx.set_raw_hook(Some(Box::new(move |b| g.borrow_mut().raw.copy(b, grid, &keep, false))));
        let r = self.render_one(req);
        self.ctx.set_tiles(None);
        self.ctx.set_raw_hook(None);
        self.ground = Rc::into_inner(shared).map(RefCell::into_inner);
        r
    }

    /// `req` with the raw picture it is denoised from.
    fn with_raw(&mut self, req: &RenderRequest) -> Result<(Frame, Rc<RefCell<Option<jolteon_cpu::postfx::RenderBuffers>>>)> {
        let raw = Rc::new(RefCell::new(None));
        let to = raw.clone();
        self.ctx.set_raw_hook(Some(Box::new(move |b| *to.borrow_mut() = Some(b.clone()))));
        let r = self.render_one(req);
        self.ctx.set_raw_hook(None);
        Ok((r?, raw))
    }

    fn render_still(&mut self, req: &RenderRequest) -> Result<Frame> {
        // only a picture that is drawn whole is one render, all others draw the scene several times
        let end = std::mem::take(&mut self.last);
        let whole = |s: &mut Self, why| {
            s.last = end;
            s.last_still = Some(StillStats { traced: 1.0, rays: 1.0, whole: Some(why) });
            s.render_one(req)
        };
        if let Some(why) = self.no_still(req) {
            self.ground = None;
            return whole(self, why);
        }
        // the camera over this shutter and at the next frame, and every object
        let i = self.active_index()?;
        let own = self.camera_override;
        let shutter = self.shutter;
        let sh = self.shots[i].as_mut().ok_or_else(|| input_err("no shot loaded"))?;
        let tl = sh.info.timeline;
        let t = sh.time.unwrap_or_else(|| tl.time_of(tl.start));
        let open = shutter.unwrap_or_else(|| sh.source.get().shutter()).max(0.0) / tl.fps.max(1e-6);
        let times = [t - open * 0.5, t, t + open * 0.5];
        let mut states: [FrameDeltas; 3] = Default::default();
        for (d, at) in states.iter_mut().zip(times) {
            sh.at(t, at, d);
        }
        let mut next = FrameDeltas::default();
        sh.source.get_mut().sample(t + 1.0 / tl.fps.max(1e-6), &mut next);
        next.add(&sh.said);
        let cam = own.unwrap_or(sh.scene.camera);
        let moves = own.is_none() && states.iter().chain([&next]).filter_map(|d| d.camera).any(|c| !motion::same_camera(&c, &cam));
        let last = own.is_none() && !motion::same_camera(&cam, &self.ground.as_ref().map_or(cam, |g| g.camera));
        // a lamp changes the light everywhere, in places by less than the tiny picture can tell
        let lamps = states[1].lights.clone();
        let dims = states.iter().chain([&next]).any(|d| d.lights != lamps);
        if moves || last || dims || self.ground.as_ref().is_some_and(|g| g.lamps != lamps) {
            self.ground = None;
        }
        if moves || dims {
            return whole(self, if moves { "the camera moves" } else { "a lamp changes" });
        }
        let shown = if open > 0.0 { &states[..] } else { &states[1..2] };
        let mut things = motion::things(&sh.scene, &sh.source.get().snapshot().deform, &cam, shown, req.width, req.height);
        crate::liquid::changes(sh.source.liquid(), &mut things, &motion::Around::new(&cam, req.width, req.height), (t * tl.fps).round(), open).map_err(input_err)?;
        let ev = req.config(&sh.scene).exposure_ev;

        let grid = Grid { w: req.width, h: req.height };
        let [w, h] = Tiny::size(grid);
        let small = RenderRequest { width: w, height: h, denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(w, h, still::TINY_SPP) };
        let passes = std::mem::replace(&mut self.passes_on, false);
        // no compositor and no layers for it
        (self.tiny, self.lay.making) = (true, true);
        let tiny = self.with_raw(&small);
        (self.tiny, self.lay.making, self.passes_on) = (false, false, passes);
        let (first, tiny) = tiny?;
        let tiny = Tiny::of(tiny.borrow().as_ref().ok_or_else(|| gpu_err("no raw picture"))?, ev);
        let more = |mut f: Frame| {
            f.timing.update_ms += first.timing.update_ms;
            f.timing.render_ms += first.timing.render_ms;
            f
        };
        let part = |blocks: usize| blocks as f32 / grid.blocks() as f32;
        let tiny_rays = (w * h * still::TINY_SPP) as f32 / (req.width as f32 * req.height as f32 * req.spp.max(1) as f32);

        let key = (req.spp, self.pt_seed);
        let clean = RenderRequest { spp: (req.spp * still::CLEAN).min(4096), ..*req };
        let Some(mut ground) = self.ground.take().filter(|g| g.grid == grid && g.key == key) else {
            let (f, raw) = self.with_raw(&clean)?;
            let raw = Raw::of(raw.borrow().as_ref().ok_or_else(|| gpu_err("no raw picture"))?);
            let mut ground = Ground::new(grid, raw, cam, key, tiny, things);
            ground.lamps = lamps;
            self.ground = Some(Box::new(ground));
            self.last_still = Some(StillStats { traced: 1.0, rays: still::CLEAN as f32 + tiny_rays, whole: Some(still::FIRST) });
            return Ok(more(f));
        };
        let mut plan = ground.plan(tiny, things);
        let count = |v: &[bool]| v.iter().filter(|v| **v).count();
        if count(&plan.ground) > 0 {
            self.ctx.set_tiles(Some(&grid.tiles(&plan.ground)));
            self.lay.making = true;
            let made = self.with_raw(&RenderRequest { denoise: kiln_ir::Denoise::Off, ..clean });
            self.lay.making = false;
            self.ctx.set_tiles(None);
            let (_, raw) = made?;
            let mut raw = raw.borrow_mut();
            ground.raw.copy(raw.as_mut().ok_or_else(|| gpu_err("no raw picture"))?, grid, &plan.ground, true);
        }
        let share = part(count(&plan.changed));
        let too_much = share > still::MOST;
        if too_much {
            plan.changed.fill(true);
        }
        let traced = if too_much { 1.0 } else { share };
        self.last_still = Some(StillStats {
            traced: (traced + part(count(&plan.ground))).min(1.0),
            rays: traced + tiny_rays + part(count(&plan.ground)) * still::CLEAN as f32,
            whole: too_much.then_some("most of the picture changes"),
        });
        if too_much {
            self.ground = Some(ground);
            return Ok(more(self.render_one(req)?));
        }
        Ok(more(self.joined(req, ground, &plan.changed)?))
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
            let l = std::mem::take(&mut self.lay.done);
            match f {
                Ok(f) => done.push((f, p, l)),
                Err(e) => {
                    look(self, None);
                    return Err(e);
                }
            }
        }
        look(self, None);
        let mut done = done.into_iter();
        let Some((mut f, mut p, mut l)) = done.next() else {
            return Err(input_err("a stereo camera without eyes"));
        };
        for (g, q, m) in done {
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
            for (a, b) in l.iter_mut().zip(&m) {
                a.px = a.px.beside(&b.px, [w, h], to);
            }
            (f.width, f.height) = (req.width, req.height);
        }
        self.passes = p;
        self.lay.done = l;
        Ok(f)
    }

    /// k132: put the light of the room around the camera in the world's place for a `fast` frame, or the world back.
    fn light_room(&mut self, i: usize, req: &RenderRequest) -> Result<()> {
        self.last_room = None;
        let Some(mut rooms) = self.shots[i].as_mut().and_then(|s| s.rooms.take()) else {
            return Ok(());
        };
        let room = if req.mode == Mode::Fast && !req.audit { self.room(i, &mut rooms) } else { Ok(None) };
        let sh = self.shot_mut(i)?;
        sh.rooms = Some(rooms);
        let room = room?;
        let changed = sh.resident.write_room(room.as_ref().map(|r| jolteon_gpu::KilnRoom { at: r.at, sh: &r.sh, px: &r.px }));
        if let Some(rt) = self.rt.as_mut().filter(|_| changed) {
            rt.mark_scene_changed();
        }
        Ok(())
    }

    /// The light of the room at the shot's time: between two pictures, a second apart.
    fn room(&mut self, i: usize, rooms: &mut Rooms) -> Result<Option<Rc<crate::room::Room>>> {
        let sh = self.shot(i)?;
        let eye = self.camera_override.or(sh.said.camera);
        let tl = sh.info.timeline;
        let f = sh.time.map_or(tl.start, |t| (t * tl.fps).round() as i64);
        let (a, next) = crate::room::moments(f, (tl.start, tl.end), tl.fps, |x| match &sh.source {
            Src::Ir(s) => s.camera_at(tl.time_of(x)) == s.camera_at(tl.time_of(f)),
            Src::Dyn(_) => true,
        });
        let mut taken = (0, 0.0);
        let mut r = self.room_at(i, rooms, a, eye, &mut taken)?;
        // a camera from outside goes where it likes: the picture of its last place does until it is far from it
        if let Some((b, t)) = next.filter(|_| eye.is_none()) {
            let to = self.room_at(i, rooms, b, eye, &mut taken)?;
            if !Rc::ptr_eq(&r, &to) {
                r = Rc::new(r.mix(&to, t));
            }
        }
        if r.outdoors {
            return Ok(None);
        }
        self.last_room = Some(RoomStats { at: [r.at.x, r.at.y, r.at.z], open: r.open, taken: taken.0, ms: taken.1 });
        Ok(Some(r))
    }

    fn room_at(&mut self, i: usize, rooms: &mut Rooms, frame: i64, eye: Option<Camera>, taken: &mut (u32, f64)) -> Result<Rc<crate::room::Room>> {
        let near = |a: &Camera, b: &Camera, r: &crate::room::Room| (a.pos - b.pos).len() < 0.5 * (r.at - b.pos).len().max(0.2);
        let fits = |c: &Option<Camera>, r: &crate::room::Room| match (c, &eye) {
            (Some(c), Some(e)) => near(e, c, r),
            (None, None) => true,
            _ => false,
        };
        if let Some(s) = rooms.seen.iter().find(|s| s.0 == frame && fits(&s.2, &s.3)) {
            return Ok(s.3.clone());
        }
        let t0 = Instant::now();
        let was = self.shot(i)?.time;
        let at = self.shot(i)?.info.timeline.time_of(frame);
        let mut d = FrameDeltas::default();
        let sh = self.shot_mut(i)?;
        sh.source.get_mut().sample(at, &mut d);
        d.add(&sh.said);
        let pose = crate::room::pose_key(&d);
        let r = match rooms.seen.iter().find(|s| s.1 == pose && fits(&s.2, &s.3)) {
            Some(s) => s.3.clone(),
            None => {
                if let Err(e) = self.go(at) {
                    if let Some(t) = was {
                        let _ = self.go(t); // back to the time of the picture, whatever the card says
                    }
                    return Err(e);
                }
                let world = rooms.world.clone().ok_or_else(|| gpu_err("room light without a world"))?;
                let sh = self.shots[i].as_mut().ok_or_else(|| input_err("no shot loaded"))?;
                let own = sh.scene.camera;
                sh.scene.camera = eye.unwrap_or(own);
                let r = if crate::room::maybe(&sh.scene) {
                    // the path tracer sees the world itself, not the room of the last frame
                    sh.resident.write_room(None);
                    sh.set_world_sun(false).and_then(|()| sh.set_shade(false)).and_then(|()| {
                        let cfg = RenderRequest::pt(16, 16, 1).config(&sh.scene);
                        taken.0 += 1;
                        crate::room::take(&self.ctx, &mut sh.scene, &sh.resident, cfg, &world).map(Rc::new)
                    })
                } else {
                    Ok(world)
                };
                sh.scene.camera = own;
                if let Some(t) = was.filter(|t| *t != at) {
                    self.go(t)?;
                }
                r?
            }
        };
        if rooms.seen.len() > 7 {
            rooms.seen.remove(0);
        }
        rooms.seen.push((frame, pose, eye, r.clone()));
        taken.1 += ms(t0);
        Ok(r)
    }

    /// [`Session::render`] of a picture without layers, and the active shot is unloaded. On Apple silicon a `pt` picture with
    /// motion blur gives the memory of the scene to the denoiser, as soon as the last sample is traced.
    pub fn render_last(&mut self, req: &RenderRequest) -> Result<Frame> {
        let i = self.active_index()?;
        self.last = true;
        let r = self.render(req);
        self.last = false;
        self.unload(ShotId(i))?;
        r
    }

    fn render_one(&mut self, req: &RenderRequest) -> Result<Frame> {
        let i = self.active_index()?;
        let end = std::mem::take(&mut self.last); // not after the light of the room or a layer
        // the layers of a picture have its light, and show its materials in another way
        if !self.lay.making {
            self.light_room(i, req)?;
        }
        self.make_layers(req)?;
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
            tiny,
            last_room,
            lay,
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
        sh.set_shade(req.mode != Mode::Pt)?;
        // The scene's compositor graph (it holds the bloom too), on the linear image before exposure and the view
        // transform, as Blender's compositor. A graph that cannot run fails the render.
        let graph = match sh.source.comp().filter(|_| !lay.making) {
            Some(g) => {
                let c = if req.mode == Mode::Fast && !req.audit && lay.tap.is_none() {
                    opened(fast_comp, || FastComp::open(ctx))
                } else {
                    opened(comp, own_comp).map(FastComp::Host)
                };
                Some((c.map_err(|e| gpu_err(format!("compositor: {e}")))?, g))
            }
            None => None,
        };
        let mut cfg = req.config(&sh.scene);
        ctx.set_kiln_lut(sh.scene.kiln_lut.as_ref(), sh.scene.kiln_look).map_err(gpu_err)?;
        if req.mode == Mode::Pt {
            cfg.seed = *pt_seed;
        }
        // A camera override stands in for the scene camera during this render only.
        let own_cam = sh.scene.camera;
        let t0 = Instant::now();
        let frames = shutter.unwrap_or_else(|| sh.source.get().shutter());
        let mut plan = sh.plan_motion(req, frames, camera_override.as_ref(), *tiny)?;
        if let Some(p) = plan.as_mut().filter(|_| lay.making || lay.parts.is_some()) {
            p.camera_only = false; // layers are taken from each other and from the picture: all with the same samples
        }
        ctx.stage("plan", ms(t0));
        if plan.is_none() && sh.off_pose {
            let still = MotionPlan { centre: sh.time.unwrap_or_default(), len: 0.0, times: Vec::new(), px: 0.0, camera_only: false };
            ShotMotion { shot: sh, plan: &still, camera: None, deltas: FrameDeltas::default(), size: [req.width, req.height], last: false }
                .pose(ctx, 0)
                .map_err(gpu_err)?;
            sh.off_pose = false;
        }
        let update_ms = update_ms + ms(t0);
        if let Some(c) = *camera_override {
            sh.scene.camera = c;
        }
        let view_cam = sh.scene.camera;
        let ready = sh.face_strands(ctx, req).and_then(|()| {
            // what a full card refused in the last step: until then the ray tree may hold bodies whose memory went back
            sh.resident.commit(ctx).map_err(gpu_err)?;
            if plan.is_none() {
                sh.place_splats(ctx, req.width, req.height).map_err(gpu_err)?;
            }
            Ok(())
        });
        if let Err(e) = ready {
            sh.scene.camera = own_cam;
            return Err(e);
        }
        sh.off_pose |= plan.is_some();
        // (the spray of a sea is hundreds of thin cards, too)
        let particles = !sh.source.clouds().is_empty() || sh.source.seas().iter().any(|w| w.spray.is_some());
        let open = plan.as_ref().map(|p| p.len);
        // real glass while a layer is measured
        let films = req.mode == Mode::Fast && !lay.glass;
        // with an open shutter liquids, seas and particles are written anew, and each says how it moves
        sh.resident.clear_steps();
        let wet = sh.draw_films(ctx, films).and_then(|f| Ok(sh.draw_liquid(ctx, open)? || f));
        let wet = wet.and_then(|w| Ok(sh.draw_water(ctx, req.width, req.height, open)? || w));
        match wet.and_then(|w| Ok(sh.draw_particles(ctx, req.height, open)? || w)) {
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
            let mut comp_shot = comp_shot?;
            if let Some((_, g)) = &graph {
                let used = g.layers();
                comp_shot.layers = lay.done.iter().filter(|l| used.contains(&l.name)).map(|l| (l.name.clone(), l.px.rgba())).collect();
            }
            let tap = lay.tap.clone();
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
                // In a room lit by its own light things darken where they stand (k132).
                let near = if last_room.is_some() { crate::room::CONTACT } else { [1.8, 1.0] };
                rt.set_kiln_ao(near[0], near[1]);
                // EEVEE samples mipmapped textures and clips foliage on the filtered alpha.
                rt.set_kiln_tex_lod(true);
                // EEVEE lights diffuse surfaces from the world with L1 spherical harmonics. In a photo there is no picture of EEVEE
                // to match, and three bands have the light of its sky on every side (k216).
                rt.set_kiln_world_sh_l1(!sh.source.sky_lamp());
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
                rt.set_kiln_refraction(sh.scene.kiln_refraction);
                // Blender Line Art as the fast renderer's line pass (the first Line Art object).
                rt.set_kiln_lineart(sh.scene.kiln_lineart.first().copied().filter(|_| !lay.making));
                // EEVEE reconstructs with a 1.5 px Gaussian film filter (Blender's default `filter_size`).
                rt.set_kiln_film_filter(1.5);
                // ... and gathers neighbouring pixels with it even at one sample: the preview gets the matching
                // spatial filter (sigma 0.6 px; preview SSIM character 0.904 -> 0.980, product 0.938 -> 0.959,
                // every scene up; NOTES k34).
                rt.set_kiln_preview_filter(if lay.exact { 0.0 } else { 0.6 });
                rt.set_kiln_passes(passes_on);
                match graph.clone() {
                    Some((FastComp::Card(c), g)) => rt.set_kiln_card_hook(Some(Box::new(move |f| {
                        c.run(&g, &comp_shot, &f).map_err(|e| e.to_string())
                    }))),
                    Some((FastComp::Host(c), g)) => rt.set_kiln_linear_hook(Some(Box::new(move |f| {
                        if let Some(t) = &tap {
                            layers::keep(t, &f);
                        }
                        run_graph(&c, &g, &comp_shot, f.rgba, f.width, f.height)
                    }))),
                    None => rt.set_kiln_linear_hook(tap.map(|t| -> jolteon_gpu::LinearHook {
                        Box::new(move |f| {
                            layers::keep(&t, &f);
                            Ok(())
                        })
                    })),
                }
                let (rgba, pose_ms) = match &plan {
                    Some(p) => {
                        let mut m = ShotMotion {
                            shot: sh,
                            plan: p,
                            camera: *camera_override,
                            size: [req.width, req.height],
                            deltas: FrameDeltas::default(),
                            last: false,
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
                let kc = (sh.scene.glare.is_some() && graph.is_none()).then(|| opened(comp, own_comp).ok()).flatten();
                let mut graph_err = None;
                let (mut comp_hook, mut graph_hook);
                let glare: Option<GlareHook<'_>> = match (&kc, &graph) {
                    (_, Some((FastComp::Host(c), g))) => {
                        use rayon::prelude::*;
                        graph_hook = |rgb: &mut [jolteon_ir::Vec3], w: u32, h: u32, _: &jolteon_ir::GlareBloom| {
                            let t = Instant::now();
                            // a picture in parts: strip by strip, when no node looks beside its pixel
                            let strips = if tap.is_none() && g.per_pixel() { 2 * ctx.parts() - 1 } else { 1 };
                            let rows = (h as usize).div_ceil(strips);
                            for rgb in rgb.chunks_mut((w as usize * rows).max(1)) {
                                let mut px: Vec<[f32; 4]> = rgb.par_iter().map(|v| [v.x, v.y, v.z, 1.0]).collect();
                                if let Some(t) = &tap {
                                    t.borrow_mut().rgba.clone_from(&px);
                                }
                                let h = px.len() as u32 / w.max(1);
                                if let Err(e) = run_graph(c, g, &comp_shot, &mut px, w, h) {
                                    graph_err = Some(e);
                                    break;
                                }
                                rgb.par_iter_mut().zip(&px).for_each(|(v, p)| *v = jolteon_ir::Vec3::new(p[0], p[1], p[2]));
                            }
                            *comp_ms = Some(ms(t));
                            Ok(())
                        };
                        Some(&mut graph_hook)
                    }
                    (Some(c), _) => {
                        comp_hook = |rgb: &mut [jolteon_ir::Vec3], w: u32, h: u32, g: &jolteon_ir::GlareBloom| {
                            comp_glare(&mut c.borrow_mut(), rgb, w, h, g)
                        };
                        Some(&mut comp_hook)
                    }
                    _ => None,
                };
                let mut pose_ms = 0.0;
                ctx.skip_audit(!req.audit);
                let out = if let Some(p) = &plan {
                    let mut m = ShotMotion {
                        shot: sh,
                        plan: p,
                        camera: *camera_override,
                        size: [req.width, req.height],
                        deltas: FrameDeltas::default(),
                        last: end,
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
                if let Some(t) = &tap {
                    let px = &mut t.borrow_mut().rgba;
                    if graph.is_none() {
                        *px = out.buffers.beauty.iter().map(|v| [v.x, v.y, v.z, 1.0]).collect();
                    }
                    if sh.scene.kiln_transparent {
                        px.iter_mut().zip(&out.buffers.alpha).for_each(|(p, a)| p[3] = *a);
                    }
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
        self.end_layers(req.width, req.height);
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

    /// What a Mac's denoiser keeps for the next picture of the same size, in bytes. [`Session::memory`] does not count it. 0 elsewhere.
    pub fn denoiser_keeps(&self) -> u64 {
        self.ctx.denoiser_keeps()
    }

    /// Free memory of the card in MB, other programs counted; `None` where it is shared with the rest (Metal).
    pub fn free_memory_mb(&self) -> Option<u64> {
        self.ctx.free_memory_mb()
    }

    /// Restart peak tracking at the current allocation.
    pub fn reset_memory_peak(&self) {
        self.ctx.reset_memory_peak();
    }
}

//! The `kiln-render` backend (feature `render`): one resident GPU session, scene loaded once,
//! edits applied as change sets.
use crate::backend::*;
use kiln_ir::Scene;
use kiln_oracle::Image;
use kiln_render::{Assets, Mp4Writer, RenderRequest, Session, ShotId, VideoOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Resident `kiln-render` session: one scene, or the scenes of a video edit ([`EditScenes`]).
pub struct GpuRender {
    s: Session,
    /// The scene drawn now, its number, and the others.
    on: Slot,
    cur: usize,
    others: Vec<Slot>,
    /// Modes that gave a picture in this process.
    drawn: Vec<NativeMode>,
    /// `render still=auto`: the scene of the last sync asks for it, a film is being made with it, and how its frames were.
    still: bool,
    filming: bool,
    /// The picture that is being made is the last one of the scene.
    last: bool,
    sum: std::cell::RefCell<kiln_render::StillSum>,
    /// Pictures that are too small ([`crate::geolower::small`]), and what was said of them last.
    small: (String, String),
    /// A folder's files, opened to measure a scene that is not loaded yet.
    fresh: Option<(PathBuf, Assets)>,
    /// What liquids said when they were simulated, and how many of these a reply had.
    told: (Vec<String>, usize),
    /// What the next [`RenderBackend::sync`] is for, and what the last one was for.
    asked: Only,
    only: Only,
}

/// A resident scene.
#[derive(Default)]
struct Slot {
    shot: Option<ShotId>,
    assets: Option<Assets>,
    dir: PathBuf,
    last: Option<Scene>,
    rig: Option<RigState>,
    /// The liquids of a scene with rigs: simulated once, not for each frame's pose.
    poured: Vec<kiln_io::liquid::Flow>,
    part: Option<Part>,
    /// The frames to bake in this sync; `None` = the whole timeline.
    window: Option<(i32, i32)>,
    /// The frames it was loaded for, and their size; `None` = any.
    only: Only,
}

/// The frames that are drawn of a scene, and their size.
type Only = Option<(Vec<i64>, [u32; 2])>;

/// A scene whose `verts` code is baked only for the frames asked for.
struct Part {
    scene: Scene,
    dir: PathBuf,
    /// Baked now; `None` = nothing yet.
    has: Option<(i32, i32)>,
    /// Times other frames were asked for.
    asked: usize,
}

/// After so many looks at other frames the whole timeline is baked.
const PARTS: usize = 8;

/// A scene with rigs: kept before lowering, posed again for every frame it changes on.
struct RigState {
    pre: Scene,
    anim: kiln_oracle::Anim,
    cache: crate::riglower::RigCache,
    animated: bool,
    at: f64,
}

fn conv(e: kiln_render::RenderError) -> BackendError {
    let code = e.kind.code();
    let hint = match code {
        "E_NO_GPU" => "no Vulkan ray-query GPU here; use render mode=blender",
        "E_ENCODE" if cfg!(target_os = "macos") => "check ffmpeg with h264_videotoolbox",
        "E_ENCODE" => "check ffmpeg with h264_nvenc",
        _ => "",
    };
    BackendError::new(code, e.message, hint)
}

/// ms of the longest load of a scene in this program.
static LOADED: AtomicU64 = AtomicU64::new(0);

struct Load(Instant);

impl Drop for Load {
    fn drop(&mut self) {
        LOADED.fetch_max(self.0.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
}

/// Seconds the longest load of a scene took in this program.
pub fn load_secs() -> f64 {
    LOADED.load(Ordering::Relaxed) as f64 / 1e3
}

impl GpuRender {
    /// Open a session (`E_NO_GPU` without a usable GPU).
    pub fn new() -> Result<GpuRender, BackendError> {
        Ok(GpuRender {
            s: Session::new().map_err(conv)?,
            on: Slot::default(),
            cur: 0,
            others: vec![],
            drawn: vec![],
            still: false,
            filming: false,
            last: false,
            sum: Default::default(),
            small: Default::default(),
            fresh: None,
            told: Default::default(),
            asked: None,
            only: None,
        })
    }

    /// Draw the scene of number `i` from now on; a new number has none until [`RenderBackend::sync`].
    fn switch(&mut self, i: usize) -> Result<(), BackendError> {
        if i != self.cur {
            let n = self.others.len().max(i.max(self.cur) + 1);
            self.others.resize_with(n, Slot::default);
            let next = std::mem::take(&mut self.others[i]);
            self.others[self.cur] = std::mem::replace(&mut self.on, next);
            self.cur = i;
        }
        match self.on.shot {
            Some(id) => self.s.activate(id).map_err(conv),
            None => Ok(()),
        }
    }

    /// Free the scene drawn now.
    fn free(&mut self) -> Result<(), BackendError> {
        match std::mem::take(&mut self.on).shot {
            Some(id) => self.s.unload(id).map_err(conv),
            None => Ok(()),
        }
    }

    /// The scene at `frame` (between two frames too), the shutter open for `open` frames (`None`: as the scene says).
    fn picture(&mut self, frame: f64, open: Option<f64>, req: &FrameReq) -> Result<kiln_render::Frame, BackendError> {
        let own = self.on.part.as_ref().map_or(0.0, |p| f64::from(p.scene.render.shutter));
        let more = open.map_or(0.0, |o| (o - own).max(0.0));
        self.need(&[(frame - more).floor() as i32, (frame + more).ceil() as i32])?;
        self.at(frame)?;
        self.s.set_shutter(open);
        let fps = self.s.timeline().map_err(conv)?.fps;
        self.s.set_time(frame / fps.max(1e-6)).map_err(conv)?;
        // the first picture in a mode waits for the driver to compile the renderer: [`crate::first`]
        let before = kiln_render::prepared_secs();
        let t = Instant::now();
        let _step = kiln_io::times::step("picture");
        if kiln_io::times::on() {
            self.s.take_stages(); // of what came before
        }
        let f = if self.last { self.s.render_last(&Self::req(req)) } else { self.s.render(&Self::req(req)) }.map_err(conv)?;
        if kiln_io::times::on() {
            kiln_io::times::parts(
                "picture",
                &self.s.take_stages(),
                t.elapsed().as_secs_f64() * 1e3,
            );
        }
        if self.drawn.contains(&req.mode) && req.spp > 1 {
            crate::first::timed(req.mode, [req.w, req.h], req.spp, t.elapsed().as_secs_f64());
        }
        if !self.drawn.contains(&req.mode) {
            self.drawn.push(req.mode);
            crate::first::done(req.mode, kiln_render::prepared_secs() - before);
        }
        Ok(f)
    }

    fn req(r: &FrameReq) -> RenderRequest {
        match r.mode {
            // finals accumulate samples (SSR feedback, soft shadows, AA); previews stay at 1
            NativeMode::Fast if r.spp > 1 => RenderRequest::fast_final(r.w, r.h, r.spp),
            NativeMode::Fast => RenderRequest::fast(r.w, r.h),
            NativeMode::Pt => RenderRequest {
                denoise: r.denoise,
                ..RenderRequest::pt(r.w, r.h, r.spp)
            },
        }
    }

    /// Upload `scene`: change sets against the last upload when possible, else a full load.
    fn upload(&mut self, scene: &Scene, dir: &Path) -> Result<(), BackendError> {
        // loaded for all that is asked for now
        let whole = match (&self.on.only, &self.only) {
            (None, _) => true,
            (Some((has, was)), Some((want, size))) => {
                was == size && want.iter().all(|f| has.contains(f))
            }
            _ => false,
        };
        // a file that was written again since is read again: then all of it is
        match (&self.on.last, &mut self.on.assets) {
            (Some(last), Some(a)) if whole && self.on.dir == dir && a.unchanged() => {
                let _t = kiln_io::times::step("change");
                a.poured = self.on.poured.clone();
                let cs = kiln_ir::diff(last, scene);
                // also without a change: the next one counts from this revision
                if let Err(e) = self.s.apply(scene, &cs, a) {
                    if self.s.active().is_none() {
                        self.on = Slot::default();
                    }
                    return Err(conv(e));
                }
            }
            _ => {
                // a full load replaces the active shot in place and frees the old copy
                // (kiln-render k74; P2 room r1/r2 rendered a stale first scene for ~50 calls)
                let a = self.fresh.take().filter(|(d, a)| d == dir && a.unchanged());
                let mut a = a.map_or_else(|| Assets::new(dir), |x| x.1);
                a.poured = self.on.poured.clone();
                a.once = true;
                let _t = kiln_io::times::step("full load");
                let opts = kiln_render::IrOptions {
                    only: self.only.clone(),
                    ..ir_opts()
                };
                let r = match self.on.shot {
                    Some(_) => self.s.reload_ir_with(scene, &mut a, &opts),
                    None => self.s.load_ir_with(scene, &mut a, &opts),
                };
                match r {
                    Ok(id) => self.on.shot = Some(id),
                    Err(e) => {
                        // a failed upload leaves no shot; a failed export leaves the old one
                        if self.s.active().is_none() {
                            self.on = Slot::default();
                        }
                        return Err(conv(e));
                    }
                }
                a.once = false;
                self.on.assets = Some(a);
                self.on.dir = dir.to_path_buf();
                self.on.only = opts.only;
            }
        }
        self.on.last = Some(scene.clone());
        let info = self.s.active().and_then(|i| self.s.shot_info(i).ok());
        for w in info.iter().flat_map(|i| &i.warnings) {
            if w.starts_with("liquid ") {
                // how long it took is said once, what is wrong with it in every reply
                let say = if self.told.0.contains(w) { kiln_io::liquid::again(w) } else { Some(w.clone()) };
                let new = |s: &String| !self.told.0[self.told.1..].iter().any(|t| t == s || kiln_io::liquid::again(t).as_ref() == Some(s));
                if let Some(s) = say.filter(new) {
                    self.told.0.push(s);
                }
            }
        }
        Ok(())
    }

    /// Pose the rigs at `frame` (skinned meshes deformed on the CPU by kiln-rig) and upload.
    fn pose(&mut self, frame: f64) -> Result<(), BackendError> {
        let Some(mut r) = self.on.rig.take() else {
            return Ok(());
        };
        let dir = self.on.dir.clone();
        let (low, _) = crate::riglower::lowered(&r.pre, &dir, &r.anim, frame as f32, &mut r.cache);
        let mut low = low.into_owned();
        crate::riglower::still(&mut low, &r.pre, &r.anim, frame as f32);
        self.s.keep_rooms(true);
        self.s.posing(self.filming);
        let res = self.upload(&low, &dir);
        self.s.posing(false);
        self.s.keep_rooms(false);
        r.at = frame;
        self.on.rig = Some(r);
        res
    }

    /// Keep a scene with `verts` code until a frame is asked for; false when it is baked at once.
    fn later(&mut self, scene: &Scene, dir: &Path) -> bool {
        let verts = |c: &kiln_ir::code::Code| c.kind == kiln_ir::code::CodeKind::Verts;
        if !scene.code.iter().any(verts) || scene.has_phys() {
            self.on.part = None;
            return false;
        }
        if !matches!(&self.on.part, Some(p) if p.dir == dir && p.scene == *scene) {
            self.on.part = Some(Part {
                scene: scene.clone(),
                dir: dir.to_path_buf(),
                has: None,
                asked: 0,
            });
        }
        true
    }

    /// Bake and upload what `frames` need, when a part of the timeline is resident.
    fn need(&mut self, frames: &[i32]) -> Result<(), BackendError> {
        let Some(mut p) = self.on.part.take() else {
            return Ok(());
        };
        let t = p.scene.timeline.clone();
        let clamp = |f: i32| f.clamp(t.start, t.end.max(t.start));
        let mut r = Ok(());
        if let Some((a, b)) = crate::geolower::span(&p.scene, frames) {
            let (a, b) = (clamp(a), clamp(b));
            if !p.has.is_some_and(|h| h.0 <= a && b <= h.1) {
                p.asked += 1;
                let w = if p.asked > PARTS {
                    (t.start, t.end)
                } else {
                    (a, b)
                };
                self.on.window = Some(w);
                r = self.sync(&p.scene, &p.dir);
                self.on.window = None;
                p.has = r.is_ok().then_some(w);
            }
        }
        self.on.part = Some(p);
        r
    }

    /// Re-pose when the rigs move between frames.
    fn at(&mut self, frame: f64) -> Result<(), BackendError> {
        match &self.on.rig {
            Some(r) if r.animated && r.at != frame => self.pose(frame),
            _ => Ok(()),
        }
    }
}

/// Load options: the compositor's Glare (Bloom) node is mapped to Jolteon's bloom, so pt and
/// fast keep it (`kiln-render`'s default leaves it off).
fn ir_opts() -> kiln_render::IrOptions {
    let mut o = kiln_render::IrOptions::default();
    o.gltf.extras.glare = true;
    o.gltf.extras.env_dirs = crate::look::env_dirs();
    o
}

impl RenderBackend for GpuRender {
    fn backend(&self) -> String {
        "kiln-render".into()
    }
    fn card(&self) -> Option<crate::backend::Card> {
        let held = (self.s.memory().allocated_bytes + self.s.denoiser_keeps()) >> 20;
        Some(crate::backend::Card { held, free: self.s.free_memory_mb() })
    }
    /// pt results name the denoiser that ran (`jolteon-vulkan+oidn-cuda`, `+kiln`, `+off`).
    fn engine(&self, mode: NativeMode) -> String {
        match (mode, self.s.last_denoise().0) {
            (NativeMode::Pt, d) if d != "none" => format!("{}+{d}", kiln_render::ENGINE),
            _ => kiln_render::ENGINE.into(),
        }
    }
    fn denoised(&self, req: &FrameReq) -> String {
        if req.mode != NativeMode::Pt {
            let took = |r: &kiln_render::RoomStats| if r.taken > 0 { format!(" in {:.1}s", r.ms / 1000.0) } else { String::new() };
            let at = |r: kiln_render::RoomStats| format!("; room light: 360 picture at {:.1},{:.1},{:.1}{} (off: world room_light=false)", r.at[0], r.at[1], r.at[2], took(&r));
            return self.s.last_room().map_or_else(String::new, at);
        }
        let ran = self.s.last_denoise().0;
        let why = if ran == "kiln" {
            self.s.oidn().err()
        } else {
            None
        };
        let mut txt = crate::backend::denoise_txt(req.denoise, ran, why.as_deref());
        // a check between two frames of the film is not its end
        if !self.filming && self.sum.borrow().frames > 0 {
            txt += &format!("\n{}", self.sum.take().line());
        }
        txt
    }
    fn told(&mut self) -> String {
        let new = std::mem::replace(&mut self.told.1, self.told.0.len());
        let mut all: String = self.told.0[new..].iter().map(|l| format!("\n{l}")).collect();
        if self.small.0 != self.small.1 {
            self.small.1 = self.small.0.clone();
            all += &self.small.0;
        }
        all
    }
    fn only(&mut self, frames: Vec<i32>, req: &FrameReq) {
        if std::env::var("KILN_HAIR").is_ok_and(|v| v == "all") {
            return;
        }
        self.asked = Some((frames.into_iter().map(i64::from).collect(), [req.w, req.h]));
    }
    fn sync(&mut self, scene: &Scene, dir: &Path) -> Result<(), BackendError> {
        self.still = scene.render.still;
        // `verts` code is baked when a frame is asked for, for those frames
        if self.on.window.is_none() && self.later(scene, dir) {
            return Ok(());
        }
        self.only = self.asked.take();
        let written = scene;
        let _load = Load(Instant::now());
        let _all = kiln_io::times::step("sync");
        let t = kiln_io::times::step("code and geo");
        let (scene, _) = crate::geolower::lowered_at(scene, dir, self.on.window);
        let scene = &*scene;
        // geo graphs: evaluated here, instances arrive as objects sharing one mesh id
        let (low, _) = crate::geolower::lowered(scene, dir);
        drop(t);
        let t = kiln_io::times::step("picture sizes");
        // with the files that are open already, or that the full load goes on with
        let open = self.on.assets.as_mut().filter(|a| self.on.dir == dir && a.unchanged());
        let (low, fits) = match open {
            Some(a) => crate::geolower::fitted(written, low, self.on.window, a),
            None => {
                let mut a = Assets::new(dir);
                let r = crate::geolower::fitted(written, low, self.on.window, &mut a);
                self.fresh = Some((dir.to_path_buf(), a));
                r
            }
        };
        self.small.0 = crate::geolower::small(&fits);
        drop(t);
        let t = kiln_io::times::step("relief");
        let low = crate::geolower::raised(written, low, dir);
        drop(t);
        // comp graph: kiln-render runs it; bloom + end exposure alone go to the renderer's own
        let low = crate::comp::lowered(&low);
        if crate::riglower::has_rig(&low) {
            // the cameras first: a shot is solved once, not again for each frame's pose
            let pre = kiln_io::stage::cameras(low, &mut kiln_io::glb::Assets::new(dir))
                .map_err(|e| BackendError::new("E_SCENE", e.to_string(), ""))?
                .into_owned();
            let anim = kiln_oracle::Anim::load(&pre, &mut kiln_io::glb::Assets::new(dir));
            let at = self.on.rig.as_ref().map(|r| r.at).unwrap_or(0.0);
            self.only = None; // each frame has its pose from here
            self.on.poured = crate::riglower::poured(&pre, &anim, dir).map_err(|e| BackendError::new("E_PHYS", e.to_string(), "inspect what=help sel=liquid"))?;
            self.on.dir = dir.to_path_buf();
            self.on.rig = Some(RigState {
                animated: crate::riglower::animated(&pre),
                pre,
                anim,
                cache: self.on.rig.take().map(|r| r.cache).unwrap_or_default(),
                at,
            });
            return self.pose(at);
        }
        self.on.rig = None;
        self.on.poured.clear();
        self.upload(&low, dir)?;
        // a picture is the same whatever was drawn before it
        self.s.reset_history();
        Ok(())
    }
    fn afresh(&mut self) {
        self.s.reset_history();
    }
    fn frame(&mut self, frame: i32, req: &FrameReq) -> Result<Image, BackendError> {
        // one frame alone is always traced in full
        self.s.hold_still(true);
        let f = self.picture(f64::from(frame), None, req);
        self.s.hold_still(!self.filming);
        let f = f?;
        Ok(Image {
            w: f.width,
            h: f.height,
            rgba: f.rgba,
        })
    }
    fn last_frame(&mut self, frame: i32, req: &FrameReq) -> Result<Image, BackendError> {
        self.last = true;
        let r = self.frame(frame, req);
        self.last = false;
        self.on = Slot::default(); // the session let go of it
        r
    }
    /// On Apple silicon, where the card has no memory of its own: when the scene and the picture cleaner would take more than
    /// a third of the computer's memory together. `KILN_ONE_BY_ONE=1` always, `=0` never.
    fn one_by_one(&mut self, req: &FrameReq) -> bool {
        if !cfg!(target_os = "macos") || req.mode != NativeMode::Pt || self.still {
            return false;
        }
        // measured at 960x540 and 1920x1080: 1.6 to 1.7 KB for a pixel; in parts (3840x2160 in 2 x 2) it is the picture itself, and one part
        let px = u64::from(req.w) * u64::from(req.h);
        let cleaner = match (req.denoise, self.s.parts() as u64) {
            (kiln_ir::Denoise::Off, _) => 0,
            (_, 1) => (px * 1600) >> 20,
            (_, n) => (px * (150 + 1600 / (n * n))) >> 20,
        };
        let (own, all) = (kiln_io::times::memory(), kiln_io::times::computer());
        let yes = match std::env::var("KILN_ONE_BY_ONE").as_deref() {
            Ok("1") => true,
            Ok("0") => false,
            _ => own + cleaner > all / 3,
        };
        if yes {
            self.told.0.push(format!(
                "memory: the scene is loaded again for every picture; kept, it takes about {:.1} GB with the picture cleaner \
                 (KILN_ONE_BY_ONE=0 keeps it, faster)",
                (own + cleaner) as f64 / 1024.0
            ));
        }
        yes
    }
    fn video(
        &mut self,
        frames: &[i32],
        fps: f32,
        req: &FrameReq,
        out: &Path,
        each: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>,
        between: &mut crate::backend::Between,
    ) -> Result<(), BackendError> {
        let r = self.film_start(frames, req).and_then(|()| self.film(frames, fps, req, out, each, between));
        self.film_end(r.is_ok());
        r
    }
    fn film_start(&mut self, frames: &[i32], req: &FrameReq) -> Result<(), BackendError> {
        self.sum.take();
        self.filming = self.still && req.mode == NativeMode::Pt && frames.len() > 1;
        self.s.set_still(self.filming);
        self.need(frames)
    }
    fn film_frame(&mut self, frame: i32, req: &FrameReq) -> Result<Image, BackendError> {
        let f = self.picture(f64::from(frame), None, req)?;
        if let Some(s) = self.s.last_still().filter(|_| self.filming) {
            self.sum.borrow_mut().add(s);
        }
        Ok(Image {
            w: f.width,
            h: f.height,
            rgba: f.rgba,
        })
    }
    fn film_end(&mut self, ok: bool) {
        self.filming = false;
        self.s.set_still(false);
        if !ok {
            self.sum.take();
        }
    }
    fn layers(&mut self, ask: Option<&crate::layerfile::Ask>) -> Result<(), BackendError> {
        crate::layerfile::want(&mut self.s, ask)
    }
    fn save_layers(&self, size: [u32; 2], out: &Path, ask: &crate::layerfile::Ask) -> Result<Vec<std::path::PathBuf>, BackendError> {
        crate::layerfile::save(&self.s, size, out, ask)
    }
    fn light(&self) -> Option<Vec<[f32; 4]>> {
        self.s.layers().iter().find(|l| l.name == "picture").and_then(|l| match &l.px {
            kiln_render::LayerPx::Color(p) => Some(p.to_vec()),
            _ => None,
        })
    }
    fn join(&self, parts: &[(PathBuf, usize)], fps: f64, out: &Path) -> std::io::Result<()> {
        kiln_io::film::join(&VideoOptions::default().ffmpeg, parts, fps, &[], out)
    }
    fn png(&self, img: &Image) -> Vec<u8> {
        kiln_render::encode_png(img.w, img.h, &img.rgba).unwrap_or_else(|_| png_stored(img))
    }
}

impl GpuRender {
    fn film(
        &mut self,
        frames: &[i32],
        fps: f32,
        req: &FrameReq,
        out: &Path,
        each: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>,
        between: &mut crate::backend::Between,
    ) -> Result<(), BackendError> {
        let opts = VideoOptions {
            fps: fps as f64,
            ..Default::default()
        };
        let mut w = Mp4Writer::start(out, req.w, req.h, &opts).map_err(conv)?;
        for f in frames {
            let img = self.film_frame(*f, req)?;
            each(*f, &img)?;
            w.push(img.rgba).map_err(conv)?;
            match between(self) {
                Err(e) if e.code == crate::backend::CUT => break,
                r => {
                    if r? {
                        self.need(frames)?;
                    }
                }
            }
        }
        w.finish().map_err(conv)?;
        Ok(())
    }
}

/// Renders the scene strips of a video edit, each the way `render` renders its scene ([`crate::route`]). The GPU is
/// opened at the first scene.
///
/// ```no_run
/// let mut scenes = kiln_mcp::gpu::EditScenes::default();
/// let r = kiln_seq::render_file("edit.kiln".as_ref(), "out.mp4".as_ref(), &Default::default(), &mut scenes)?;
/// println!("{}", r.scenes); // pt spp=128; denoise oidn-cuda
/// # Ok::<(), kiln_seq::Error>(())
/// ```
#[derive(Default)]
pub struct EditScenes {
    gpu: Option<GpuRender>,
    shots: Vec<EditShot>,
    /// Seconds of one of the pt pictures with `mode=fast`.
    fast: Option<f64>,
    probed: bool,
    tell: Option<Tell>,
    /// Print what the scenes say, for example what a liquid took.
    loud: bool,
}

/// Told after every picture what the whole edit takes; an error stops the render.
pub type Tell = Box<dyn FnMut(&Cost) -> Result<(), kiln_seq::Error>>;

/// What the scene strips of an edit take, measured on the pictures so far.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cost {
    /// Pictures made.
    pub done: usize,
    /// Seconds for all pictures of the edit.
    pub secs: f64,
    /// The same with `mode=fast`, when some of them are pt.
    pub fast: Option<f64>,
    /// Most samples of a fast picture, when none of them is pt.
    pub spp: Option<u32>,
}

struct EditShot {
    req: FrameReq,
    /// Pictures the edit takes of it, and the scene frames they lie between (baked before the first one).
    all: usize,
    span: Option<[i32; 2]>,
    done: usize,
    /// Seconds of a picture taken only to know what they take.
    probe: Option<f64>,
    /// Seconds of the first picture (it builds pipelines) and of the others.
    first: f64,
    rest: f64,
    label: String,
}

impl EditShot {
    fn each(&self) -> Option<f64> {
        match self.done {
            0 => self.probe,
            1 => Some(self.first),
            n => Some(self.rest / (n - 1) as f64),
        }
    }
}

impl EditScenes {
    /// Call `tell` after every picture.
    pub fn telling(tell: Tell) -> EditScenes {
        EditScenes {
            tell: Some(tell),
            ..Default::default()
        }
    }

    /// For the command line: a film of an edit prints once how long it takes (a fast one only from a minute on).
    pub fn printing() -> EditScenes {
        let mut said = false;
        let all = EditScenes::telling(Box::new(move |c| {
            if said || c.done < 2 {
                return Ok(());
            }
            said = true;
            let span = crate::jobs::span;
            if let Some(fast) = c.fast {
                eprintln!("scene strips take about {}; with --mode fast about {}", span(c.secs), span(fast));
            } else if let Some(spp) = c.spp.filter(|s| *s > crate::tools::QUICK_SPP && c.secs > 60.0) {
                let less = crate::tools::quicker("--spp ", spp);
                eprintln!("scene strips take about {}; {less}", span(c.secs));
            }
            Ok(())
        }));
        EditScenes { loud: true, ..all }
    }

    /// Before the first picture of a pt film (`shot` is its scene), when somebody wants to know what it takes: a pt
    /// picture with `mode=fast` too, and with pt when the film doesn't start with one.
    fn probe(&mut self, shot: usize) -> Result<(), BackendError> {
        let is_pt = |s: &EditShot| s.req.mode == NativeMode::Pt && s.all > 0;
        let pictures: usize = self.shots.iter().filter(|s| is_pt(s)).map(|s| s.all).sum();
        if self.tell.is_none() || std::mem::replace(&mut self.probed, true) || pictures < crate::jobs::FILM_MIN {
            return Ok(());
        }
        let i = match self.shots.get(shot) {
            Some(s) if is_pt(s) => Some(shot),
            _ => self.shots.iter().position(is_pt),
        };
        let (Some(i), Some(gpu)) = (i, self.gpu.as_mut()) else {
            return Ok(());
        };
        let s = &mut self.shots[i];
        gpu.switch(i)?;
        let Some([a, b]) = s.span.take() else {
            return Ok(());
        };
        gpu.need(&[a, b])?;
        let mut one = |req: &FrameReq| {
            let t = Instant::now();
            gpu.picture(f64::from((a + b) / 2), None, req).map(|_| t.elapsed().as_secs_f64())
        };
        let fast = FrameReq {
            mode: NativeMode::Fast,
            spp: crate::tools::FAST_FINAL_SPP,
            ..s.req
        };
        // the second one: the first builds pipelines
        self.fast = one(&fast).and_then(|_| one(&fast)).ok();
        if i != shot {
            s.probe = Some(one(&s.req)?);
        }
        Ok(())
    }

    fn cost(&self) -> Cost {
        // a scene that had no picture yet counts as the others of its mode
        let mean = |m: NativeMode| {
            let v: Vec<f64> = self.shots.iter().filter(|s| s.req.mode == m).filter_map(EditShot::each).collect();
            (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
        };
        let (pt, fast) = (mean(NativeMode::Pt), mean(NativeMode::Fast).or(self.fast));
        let mut c = Cost {
            fast: self.fast.map(|_| 0.0),
            ..Default::default()
        };
        if !self.shots.iter().any(|s| s.req.mode == NativeMode::Pt) {
            c.spp = self.shots.iter().map(|s| s.req.spp).max();
        }
        for s in &self.shots {
            let is_pt = s.req.mode == NativeMode::Pt;
            let secs = s.all as f64 * s.each().or(if is_pt { pt } else { fast }).unwrap_or(0.0);
            c.done += s.done;
            c.secs += secs;
            if let (Some(f), Some(one)) = (&mut c.fast, self.fast) {
                *f += if is_pt { s.all as f64 * one } else { secs };
            }
        }
        c
    }
}

fn seq_err(e: BackendError) -> kiln_seq::Error {
    kiln_seq::Error::new(e.code, e.msg, e.hint)
}

impl kiln_seq::SceneRender for EditScenes {
    fn load(
        &mut self,
        scene: &Scene,
        dir: &Path,
        size: [u32; 2],
        opts: &kiln_seq::Options,
    ) -> Result<usize, kiln_seq::Error> {
        let ask = crate::route::Ask {
            mode: opts.mode.and_then(NativeMode::of),
            spp: opts.spp,
            denoise: opts.denoise,
            draft: opts.draft,
        };
        let req = crate::route::native(scene, &ask, size);
        let gpu = match &mut self.gpu {
            Some(g) => g,
            g => g.insert(GpuRender::new().map_err(seq_err)?),
        };
        let shot = self.shots.len();
        gpu.switch(shot).map_err(seq_err)?;
        gpu.sync(scene, dir).map_err(seq_err)?;
        if self.loud {
            gpu.told().lines().filter(|l| !l.is_empty()).for_each(|l| eprintln!("{l}"));
        }
        gpu.s.warm(&GpuRender::req(&req)).map_err(|e| seq_err(conv(e)))?;
        self.shots.push(EditShot {
            req,
            all: 0,
            span: None,
            done: 0,
            probe: None,
            first: 0.0,
            rest: 0.0,
            label: String::new(),
        });
        Ok(shot)
    }

    fn expect(&mut self, shot: usize, pictures: usize, [a, b]: [f64; 2]) {
        if let Some(s) = self.shots.get_mut(shot) {
            s.all = s.done + pictures;
            s.span = Some([a.floor() as i32, b.ceil() as i32]);
        }
    }

    fn picture(&mut self, shot: usize, frame: f64, open: f64, cut: bool) -> Result<kiln_seq::scenes::Picture, kiln_seq::Error> {
        let none = || kiln_seq::Error::new("E_RENDER", format!("no scene {shot}"), "");
        self.probe(shot).map_err(seq_err)?;
        let gpu = self.gpu.as_mut().ok_or_else(none)?;
        let s = self.shots.get_mut(shot).ok_or_else(none)?;
        gpu.switch(shot).map_err(seq_err)?;
        if let Some(span) = s.span.take() {
            gpu.need(&span).map_err(seq_err)?;
        }
        if cut {
            gpu.s.reset_history();
        }
        let t = crate::jobs::Clock::start();
        let f = gpu.picture(frame, Some(open), &s.req).map_err(seq_err)?;
        let secs = t.secs();
        s.done += 1;
        if s.done == 1 {
            s.first = secs;
            let mode = if s.req.mode == NativeMode::Pt { "pt" } else { "fast" };
            s.label = format!("{mode} spp={}{}", s.req.spp, gpu.denoised(&s.req));
        } else {
            s.rest += secs;
        }
        if s.done == s.all {
            gpu.free().map_err(seq_err)?;
        }
        let cost = self.cost();
        if let Some(tell) = &mut self.tell {
            tell(&cost)?;
        }
        Ok(kiln_seq::scenes::Picture {
            rgba: f.rgba,
            readback_ms: f.timing.readback_ms,
        })
    }

    fn device(&self) -> Option<String> {
        self.gpu.as_ref().map(|g| g.s.device_name().to_string())
    }

    fn label(&self) -> String {
        let mut v: Vec<&str> = vec![];
        for s in &self.shots {
            if !s.label.is_empty() && !v.contains(&s.label.as_str()) {
                v.push(&s.label);
            }
        }
        v.join(", ")
    }
}

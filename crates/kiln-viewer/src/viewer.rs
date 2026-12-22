//! The viewer core: one resident kiln-render [`Session`], the loaded IR, the camera, timeline position,
//! render mode and live reload. Window and headless front ends both drive this.

use crate::orbit::{normalize, Orbit};
use crate::watch::{FileWatch, Wake};
use kiln_ir::{Change, ChangeSet, Id, ObjKind, Scene};
use kiln_render::{Assets, Frame, FrameDeltas, IrOptions, Mode, RenderRequest, Session, Timeline};
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Fast frames rendered after the last change so the realtime path's still-camera accumulation converges.
pub const SETTLE_FRAMES: u32 = 24;

/// Progressive pt stops doubling once the next pass is predicted to take longer than this (a pass cannot be
/// interrupted, so input would wait for it).
pub const PT_PASS_BUDGET_MS: f64 = 2000.0;

/// A viewer error with a stable code (`E_IO`, `E_PARSE`, `E_NO_GPU`, ...); Display is `E_CODE: message`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewError {
    pub code: String,
    pub message: String,
}

impl ViewError {
    /// A new error.
    ///
    /// ```
    /// assert_eq!(kiln_viewer::ViewError::new("E_ARG", "bad").to_string(), "E_ARG: bad");
    /// ```
    pub fn new(code: &str, message: impl Into<String>) -> ViewError {
        ViewError {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ViewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ViewError {}

impl From<kiln_render::RenderError> for ViewError {
    fn from(e: kiln_render::RenderError) -> ViewError {
        ViewError::new(e.kind.code(), e.message)
    }
}

/// How to open a scene.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub width: u32,
    pub height: u32,
    /// Directories with world HDRI copies the renderer can read (default: `KILN_ENV_DIRS`).
    pub env_dirs: Vec<PathBuf>,
    /// Map the compositor's Glare node to bloom (kiln-mcp does the same).
    pub glare: bool,
    /// pt samples per pixel (the target of progressive accumulation in the window).
    pub pt_spp: u32,
    /// pt refines in passes of 1, 2, 4 ... `pt_spp` spp while nothing changes (window); else one pass.
    pub progressive: bool,
    pub start_frame: Option<i64>,
    pub viewer_cam: bool,
    pub mode: Mode,
}

impl Default for Options {
    /// ```
    /// let o = kiln_viewer::Options::default();
    /// assert_eq!((o.width, o.height, o.pt_spp), (1920, 1080, 64));
    /// ```
    fn default() -> Options {
        Options {
            width: 1920,
            height: 1080,
            env_dirs: std::env::var_os("KILN_ENV_DIRS")
                .map(|v| std::env::split_paths(&v).collect())
                .unwrap_or_default(),
            glare: true,
            pt_spp: 64,
            progressive: false,
            start_frame: None,
            viewer_cam: false,
            mode: Mode::Fast,
        }
    }
}

/// What one live reload did.
#[derive(Clone, Debug, PartialEq)]
pub struct EditReport {
    /// Scene revision shown after the edit.
    pub rev: u64,
    /// Short list of what changed (`mat red_plastic, move Bottle`).
    pub changes: String,
    pub count: usize,
    pub parse_ms: f64,
    /// `Session::apply` wall time (in-place GPU updates, or the re-upload).
    pub apply_ms: f64,
    pub incremental: usize,
    pub reloaded: bool,
    pub reason: Option<String>,
    /// Parse or read failure: the viewer keeps showing the last good revision.
    pub error: Option<String>,
    /// File mtime (the save).
    pub saved: Option<SystemTime>,
    pub detected: Instant,
    /// Save (mtime) to the first frame showing the edit.
    pub save_to_pixels_ms: Option<f64>,
    /// Change detected to the first frame showing the edit.
    pub detect_to_pixels_ms: Option<f64>,
}

impl EditReport {
    /// One HUD / log line.
    ///
    /// ```
    /// let r = kiln_viewer::EditReport {
    ///     rev: 4, changes: "mat red".into(), count: 1, parse_ms: 0.2, apply_ms: 0.5, incremental: 1,
    ///     reloaded: false, reason: None, error: None, saved: None, detected: std::time::Instant::now(),
    ///     save_to_pixels_ms: Some(31.0), detect_to_pixels_ms: Some(20.0),
    /// };
    /// assert_eq!(r.line(), "rev 4: mat red | in place 0.50 ms | save->pixels 31 ms");
    /// ```
    pub fn line(&self) -> String {
        if let Some(e) = &self.error {
            return format!("edit not applied: {e} (showing rev {})", self.rev);
        }
        if self.count == 0 {
            return format!("rev {}: saved, no change", self.rev);
        }
        let how = if self.reloaded {
            let why = self.reason.as_deref().unwrap_or("");
            let why: String = why.chars().take(48).collect();
            format!("full reload {:.0} ms ({why})", self.apply_ms)
        } else {
            format!("in place {:.2} ms", self.apply_ms)
        };
        let mut s = format!("rev {}: {} | {how}", self.rev, self.changes);
        if let Some(p) = self.save_to_pixels_ms {
            s += &format!(" | save->pixels {p:.0} ms");
        }
        s
    }
}

/// How the "scene camera" is shown.
#[derive(Clone, Copy, Debug)]
enum SceneCam {
    /// The renderer samples the scene camera every frame (its node was touched once, see `touch_camera`).
    Sampled,
    /// No usable scene camera: a fixed framing.
    Fixed(Orbit),
}

/// Pose of the scene's camera (rest pose, Z-up world).
struct IrCam {
    id: Id,
    pos: [f64; 3],
    fwd: [f64; 3],
    fov_y: f64,
    focus: Option<f64>,
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn text_hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn file_label(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn parse_scene(txt: &str, path: &Path) -> Result<Scene, ViewError> {
    kiln_lang::parse(txt).map_err(|es| {
        let e = &es[0];
        ViewError::new(
            "E_PARSE",
            format!("{}:{}:{}: {}", file_label(path), e.line, e.col, e.msg),
        )
    })
}

fn ir_camera(s: &Scene, aspect: f64) -> Option<IrCam> {
    let id = s.active_camera(s.timeline.start)?;
    let ObjKind::Camera(c) = &s.object(id)?.kind else {
        return None;
    };
    let m = *s.world_matrices().get(&id)?;
    // Row-major affine: column 3 = position, column 2 = local +Z (the camera looks down -Z).
    Some(IrCam {
        id,
        pos: [m[0][3], m[1][3], m[2][3]],
        fwd: normalize([-m[0][2], -m[1][2], -m[2][2]]),
        fov_y: f64::from(kiln_io::conv::camera_yfov(c, aspect as f32)),
        focus: c
            .dof
            .as_ref()
            .map(|d| f64::from(d.focus))
            .filter(|f| *f > 0.05),
    })
}

fn scene_box(s: &Scene, assets: &mut Assets) -> Option<([f64; 3], [f64; 3])> {
    let b = kiln_io::bounds::bounds_with(s, assets, &s.world_matrices());
    let mut it = b.values();
    let first = *it.next()?;
    let (mut lo, mut hi) = (first[0], first[1]);
    for bb in it {
        for k in 0..3 {
            lo[k] = lo[k].min(bb[0][k]);
            hi[k] = hi[k].max(bb[1][k]);
        }
    }
    Some((lo, hi))
}

/// The renderer camera for an orbit (pinhole: no depth of field while navigating).
///
/// ```
/// let o = kiln_viewer::Orbit { target: [0.0; 3], dist: 2.0, yaw: 0.0, pitch: 0.0, fov_y: 0.5 };
/// let c = kiln_viewer::viewer::orbit_camera(&o);
/// assert_eq!((c.pos.x, c.target.x, c.f_stop), (2.0, 0.0, 0.0));
/// ```
pub fn orbit_camera(o: &Orbit) -> jolteon_ir::Camera {
    let v = |a: [f64; 3]| jolteon_ir::Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32);
    jolteon_ir::Camera {
        pos: v(o.eye()),
        target: v(o.target),
        up: jolteon_ir::Vec3::new(0.0, 0.0, 1.0),
        fov_y_deg: o.fov_y.to_degrees() as f32,
        f_stop: 0.0,
        z_near: (o.dist * 1e-3).clamp(1e-3, 0.05) as f32,
        z_far: (o.dist * 200.0).max(1000.0) as f32,
        ..jolteon_ir::Camera::default()
    }
}

fn describe(c: &Change, old: &Scene, new: &Scene) -> String {
    let kind = match c {
        Change::Add(k, _) => return named(&format!("add {}", k.keyword()), c, old, new),
        Change::Remove(k, _) => return named(&format!("rm {}", k.keyword()), c, old, new),
        Change::Transform(_) => "move",
        Change::Object(_) => "obj",
        Change::Light(_) => "light",
        Change::Camera(_) => "cam",
        Change::Mesh(_) => "mesh",
        Change::Material(_) => "mat",
        Change::Ramp(_) => "ramp",
        Change::Skin(_) => "skin",
        Change::Clip(_) => "clip",
        Change::Shot(_) => "shot",
        Change::LineArt(_) => "lineart",
        Change::Texture(_) => "tex",
        Change::World => "world",
        Change::Render => "render",
        Change::Timeline => "timeline",
        Change::Scene => "scene",
    };
    named(kind, c, old, new)
}

fn named(kind: &str, c: &Change, old: &Scene, new: &Scene) -> String {
    match c
        .id()
        .and_then(|i| new.name_of(i).or_else(|| old.name_of(i)))
    {
        Some((_, n)) => format!("{kind} {n}"),
        None => kind.to_string(),
    }
}

/// Short text for a change set: at most 4 entries, then `+N more`.
///
/// ```
/// let a = kiln_lang::parse("kiln 1\nscene s\nobj A\n").unwrap();
/// let mut b = a.clone();
/// b.objects[0].xf.pos = [1.0, 0.0, 0.0];
/// assert_eq!(kiln_viewer::viewer::summarize(&kiln_ir::diff(&a, &b), &a, &b), "move A");
/// ```
pub fn summarize(cs: &ChangeSet, old: &Scene, new: &Scene) -> String {
    let mut parts: Vec<String> = cs
        .changes
        .iter()
        .take(4)
        .map(|c| describe(c, old, new))
        .collect();
    if cs.changes.len() > 4 {
        parts.push(format!("+{} more", cs.changes.len() - 4));
    }
    parts.join(", ")
}

/// Replace the first `old` with `new` in the file at `path` (an agent-style save). `E_EDIT` when `old` is absent.
///
/// ```no_run
/// kiln_viewer::viewer::edit_file("scene.kiln".as_ref(), "base=0.75,0.06,0.05", "base=0.1,0.3,0.9").unwrap();
/// ```
pub fn edit_file(path: &Path, old: &str, new: &str) -> Result<(), ViewError> {
    let txt = std::fs::read_to_string(path)
        .map_err(|e| ViewError::new("E_IO", format!("{}: {e}", path.display())))?;
    if !txt.contains(old) {
        return Err(ViewError::new(
            "E_EDIT",
            format!("'{old}' not found in {}", file_label(path)),
        ));
    }
    std::fs::write(path, txt.replacen(old, new, 1))
        .map_err(|e| ViewError::new("E_IO", format!("{}: {e}", path.display())))
}

/// A resident scene in a GPU session plus the viewer state around it.
pub struct Viewer {
    session: Session,
    assets: Assets,
    path: PathBuf,
    scene: Scene,
    hash: u64,
    timeline: Timeline,
    scene_cam: SceneCam,
    home: Orbit,
    orbit: Orbit,
    viewer_cam: bool,
    frame: i64,
    frame_dirty: bool,
    cam_dirty: bool,
    mode: Mode,
    pt_spp: u32,
    progressive: bool,
    pt_done: u32,
    pt_passes: u32,
    pt_ms_per_spp: f64,
    settle: u32,
    width: u32,
    height: u32,
    edits: u64,
    last_edit: Option<EditReport>,
    unshown: Option<EditReport>,
    watch: Option<FileWatch>,
    load_ms: f64,
}

impl Viewer {
    /// Parse `path`, open the GPU and upload the scene once.
    ///
    /// ```no_run
    /// let mut v = kiln_viewer::Viewer::open("scene.kiln".as_ref(), &kiln_viewer::Options::default()).unwrap();
    /// v.render().unwrap().save_png("frame.png".as_ref()).unwrap();
    /// ```
    pub fn open(path: &Path, o: &Options) -> Result<Viewer, ViewError> {
        let txt = std::fs::read_to_string(path)
            .map_err(|e| ViewError::new("E_IO", format!("{}: {e}", path.display())))?;
        let scene = parse_scene(&txt, path)?;
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf();
        let mut session = Session::new()?;
        let mut assets = Assets::new(&dir);
        let mut opts = IrOptions::default();
        opts.gltf.extras.glare = o.glare;
        opts.gltf.extras.env_dirs = o.env_dirs.clone();
        opts.gltf.aspect = Some(o.width as f32 / o.height.max(1) as f32);
        let t0 = Instant::now();
        session.load_ir_with(&scene, &mut assets, &opts)?;
        let load_ms = ms(t0);
        let timeline = session.timeline()?;
        let home = Orbit::framing([-1.0; 3], [1.0; 3], 40f64.to_radians());
        let mut v = Viewer {
            session,
            assets,
            path: path.to_path_buf(),
            scene,
            hash: text_hash(&txt),
            timeline,
            scene_cam: SceneCam::Fixed(home),
            home,
            orbit: home,
            viewer_cam: o.viewer_cam,
            frame: o
                .start_frame
                .unwrap_or(timeline.start)
                .clamp(timeline.start, timeline.end),
            frame_dirty: true,
            cam_dirty: true,
            mode: o.mode,
            pt_spp: o.pt_spp.max(1),
            progressive: o.progressive,
            pt_done: 0,
            pt_passes: 0,
            pt_ms_per_spp: 0.0,
            settle: SETTLE_FRAMES,
            width: o.width.max(1),
            height: o.height.max(1),
            edits: 0,
            last_edit: None,
            unshown: None,
            watch: None,
            load_ms,
        };
        v.home = v.home_orbit();
        v.orbit = v.home;
        v.touch_camera()?;
        Ok(v)
    }

    fn home_orbit(&mut self) -> Orbit {
        let aspect = f64::from(self.width) / f64::from(self.height);
        let bbox = scene_box(&self.scene, &mut self.assets);
        match ir_camera(&self.scene, aspect) {
            Some(c) => {
                let along = bbox.map(|(lo, hi)| {
                    let m = [
                        0.5 * (lo[0] + hi[0]) - c.pos[0],
                        0.5 * (lo[1] + hi[1]) - c.pos[1],
                        0.5 * (lo[2] + hi[2]) - c.pos[2],
                    ];
                    m[0] * c.fwd[0] + m[1] * c.fwd[1] + m[2] * c.fwd[2]
                });
                let dist = c.focus.or(along.filter(|d| *d > 0.1)).unwrap_or(5.0);
                Orbit::from_pose(c.pos, c.fwd, dist, c.fov_y)
            }
            None => {
                let (lo, hi) = bbox.unwrap_or(([-1.0; 3], [1.0; 3]));
                Orbit::framing(lo, hi, 40f64.to_radians())
            }
        }
    }

    /// Make the renderer sample the scene camera every frame. kiln-render only samples cameras that animate;
    /// an in-place no-op move of the camera node (a Transform change through `Session::apply`, the kiln-mcp
    /// path) registers it as moving, so `set_frame` restores it after the viewer camera was shown.
    fn touch_camera(&mut self) -> Result<(), ViewError> {
        let aspect = f64::from(self.width) / f64::from(self.height);
        self.scene_cam = SceneCam::Fixed(self.home);
        if let Some(c) = ir_camera(&self.scene, aspect) {
            let cs = ChangeSet {
                from: self.scene.rev,
                to: self.scene.rev,
                changes: vec![Change::Transform(c.id)],
            };
            let r = self.session.apply(&self.scene, &cs, &mut self.assets)?;
            if !r.reloaded {
                self.scene_cam = SceneCam::Sampled;
            }
        }
        self.cam_dirty = true;
        Ok(())
    }

    fn touched(&mut self) {
        self.settle = SETTLE_FRAMES;
        self.pt_done = 0;
        self.pt_passes = 0;
    }

    /// Samples progressive pt aims for now: `pt_spp`, or the last pass when the next one would exceed
    /// [`PT_PASS_BUDGET_MS`] (judged after two passes, so a cold pipeline compile does not count).
    fn pt_target(&self) -> u32 {
        if !self.progressive || self.pt_passes < 2 || self.pt_done == 0 {
            return self.pt_spp;
        }
        let next = (self.pt_done * 2).min(self.pt_spp);
        if f64::from(next) * self.pt_ms_per_spp > PT_PASS_BUDGET_MS {
            self.pt_done
        } else {
            self.pt_spp
        }
    }

    /// Watch the scene file for saves; `wake` runs on the watcher thread (the window wakes its loop).
    pub fn watch(&mut self, wake: Option<Wake>) {
        self.watch = Some(FileWatch::new(&self.path, wake, Duration::from_millis(250)));
    }

    /// Reload when the watcher saw a save. `Ok(None)` when nothing changed.
    pub fn poll_file(&mut self) -> Result<Option<EditReport>, ViewError> {
        let hit = self.watch.as_mut().is_some_and(|w| w.poll());
        if hit {
            self.reload(false)
        } else {
            Ok(None)
        }
    }

    fn failed(&mut self, msg: String, detected: Instant, saved: Option<SystemTime>) -> EditReport {
        let r = EditReport {
            rev: self.scene.rev,
            changes: String::new(),
            count: 0,
            parse_ms: 0.0,
            apply_ms: 0.0,
            incremental: 0,
            reloaded: false,
            reason: None,
            error: Some(msg),
            saved,
            detected,
            save_to_pixels_ms: None,
            detect_to_pixels_ms: None,
        };
        self.last_edit = Some(r.clone());
        r
    }

    /// Re-read the file, diff it against the loaded IR and apply the change set through the session (in place
    /// when kiln-render can, else it re-uploads the shot). `force` re-uploads even without changes.
    pub fn reload(&mut self, force: bool) -> Result<Option<EditReport>, ViewError> {
        let detected = Instant::now();
        let saved = std::fs::metadata(&self.path)
            .and_then(|m| m.modified())
            .ok();
        let txt = match std::fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) => {
                let m = format!("E_IO: {}: {e}", file_label(&self.path));
                return Ok(Some(self.failed(m, detected, saved)));
            }
        };
        let h = text_hash(&txt);
        if h == self.hash && !force {
            // Back to the last good text after a failed save: clear the error.
            if self.last_edit.as_ref().is_some_and(|e| e.error.is_some()) {
                let mut r = self.failed(String::new(), detected, saved);
                r.error = None;
                self.last_edit = Some(r.clone());
                return Ok(Some(r));
            }
            return Ok(None);
        }
        let t0 = Instant::now();
        let mut new = match parse_scene(&txt, &self.path) {
            Ok(s) => s,
            Err(e) => return Ok(Some(self.failed(e.to_string(), detected, saved))),
        };
        let file_rev = new.rev;
        new.adopt_ids(&self.scene);
        new.rev = file_rev.max(self.scene.rev + 1);
        let mut cs = kiln_ir::diff(&self.scene, &new);
        let parse_ms = ms(t0);
        self.hash = h;
        if force {
            cs.changes.push(Change::Scene);
        }
        let mut r = EditReport {
            rev: self.scene.rev,
            changes: String::new(),
            count: cs.changes.len(),
            parse_ms,
            apply_ms: 0.0,
            incremental: 0,
            reloaded: false,
            reason: None,
            error: None,
            saved,
            detected,
            save_to_pixels_ms: None,
            detect_to_pixels_ms: None,
        };
        if cs.is_empty() {
            self.last_edit = Some(r.clone());
            return Ok(Some(r));
        }
        let t1 = Instant::now();
        let a = self.session.apply(&new, &cs, &mut self.assets)?;
        r.apply_ms = ms(t1);
        r.changes = summarize(&cs, &self.scene, &new);
        r.incremental = a.incremental;
        r.reloaded = a.reloaded;
        r.reason = a.reason;
        r.rev = new.rev;
        self.scene = new;
        if a.reloaded {
            self.timeline = self.session.timeline()?;
            self.home = self.home_orbit();
            self.touch_camera()?;
            self.frame = self.frame.clamp(self.timeline.start, self.timeline.end);
            self.frame_dirty = true;
        }
        if self.viewer_cam || matches!(self.scene_cam, SceneCam::Fixed(_)) {
            self.cam_dirty = true;
        }
        self.touched();
        self.edits += 1;
        self.unshown = Some(r.clone());
        self.last_edit = Some(r.clone());
        Ok(Some(r))
    }

    /// Call once the last rendered frame is on screen: returns the edit it first shows, with its latency.
    pub fn shown(&mut self) -> Option<EditReport> {
        let mut r = self.unshown.take()?;
        r.save_to_pixels_ms = r
            .saved
            .and_then(|s| SystemTime::now().duration_since(s).ok())
            .map(|d| d.as_secs_f64() * 1e3);
        r.detect_to_pixels_ms = Some(ms(r.detected));
        self.last_edit = Some(r.clone());
        Some(r)
    }

    fn sync(&mut self) -> Result<(), ViewError> {
        if self.frame_dirty {
            self.frame_dirty = false;
            self.session.set_frame(self.frame)?;
            if self.viewer_cam || matches!(self.scene_cam, SceneCam::Fixed(_)) {
                self.cam_dirty = true;
            }
        }
        if self.cam_dirty {
            self.cam_dirty = false;
            let fixed = match (self.viewer_cam, self.scene_cam) {
                (true, _) => Some(self.orbit),
                (false, SceneCam::Fixed(o)) => Some(o),
                (false, SceneCam::Sampled) => None,
            };
            match fixed {
                Some(o) => {
                    let d = FrameDeltas {
                        camera: Some(orbit_camera(&o)),
                        ..FrameDeltas::default()
                    };
                    self.session.apply_deltas(&d)?;
                }
                None => {
                    self.session.set_frame(self.frame)?;
                }
            }
        }
        Ok(())
    }

    /// Render the current state at the current size (fast, or the next pt pass).
    pub fn render(&mut self) -> Result<Frame, ViewError> {
        self.sync()?;
        let (w, h) = (self.width, self.height);
        let req = match self.mode {
            Mode::Fast => RenderRequest::fast(w, h),
            Mode::Pt => {
                let spp = if !self.progressive {
                    self.pt_spp
                } else if self.pt_done == 0 {
                    1
                } else {
                    (self.pt_done * 2).min(self.pt_spp)
                };
                RenderRequest {
                    denoise: self.scene.render.denoise,
                    ..RenderRequest::pt(w, h, spp)
                }
            }
        };
        let f = self.session.render(&req)?;
        match self.mode {
            Mode::Fast => self.settle = self.settle.saturating_sub(1),
            Mode::Pt => {
                self.pt_done = req.spp;
                self.pt_passes += 1;
                self.pt_ms_per_spp = f.timing.render_ms / f64::from(req.spp.max(1));
            }
        }
        Ok(f)
    }

    /// Something changed since the last render, or the image is still refining.
    pub fn needs_render(&self) -> bool {
        self.frame_dirty
            || self.cam_dirty
            || match self.mode {
                Mode::Fast => self.settle > 0,
                Mode::Pt => self.pt_done < self.pt_target(),
            }
    }

    /// The frame or camera changed since the last render (refinement aside).
    pub fn changed(&self) -> bool {
        self.frame_dirty || self.cam_dirty
    }

    /// Render size.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Change the render size.
    pub fn set_size(&mut self, w: u32, h: u32) {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) != (self.width, self.height) {
            self.width = w;
            self.height = h;
            self.cam_dirty = true;
            self.touched();
        }
    }

    /// The active shot's timeline.
    pub fn timeline(&self) -> Timeline {
        self.timeline
    }

    /// Current frame.
    pub fn frame(&self) -> i64 {
        self.frame
    }

    /// Jump to `f` (clamped to the timeline).
    pub fn set_frame(&mut self, f: i64) {
        let f = f.clamp(self.timeline.start, self.timeline.end);
        if f != self.frame {
            self.frame = f;
            self.frame_dirty = true;
            self.touched();
        }
    }

    /// Step `n` frames (clamped).
    pub fn step(&mut self, n: i64) {
        self.set_frame(self.frame.saturating_add(n));
    }

    /// Next frame, wrapping at the end (playback).
    pub fn advance(&mut self) {
        let tl = self.timeline;
        let n = (tl.end - tl.start + 1).max(1);
        self.set_frame(tl.start + (self.frame - tl.start + 1).rem_euclid(n));
    }

    fn use_viewer_cam(&mut self) {
        if !self.viewer_cam {
            self.viewer_cam = true;
        }
        self.cam_dirty = true;
        self.touched();
    }

    /// Orbit the viewer camera (radians); switches to it.
    pub fn rotate(&mut self, dyaw: f64, dpitch: f64) {
        self.orbit.rotate(dyaw, dpitch);
        self.use_viewer_cam();
    }

    /// Pan the viewer camera by a pixel drag; switches to it.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.orbit.pan(dx, dy, f64::from(self.height));
        self.use_viewer_cam();
    }

    /// Scale the viewer camera's distance (`< 1` = closer); switches to it.
    pub fn zoom(&mut self, factor: f64) {
        self.orbit.zoom(factor);
        self.use_viewer_cam();
    }

    /// Reset the viewer camera to the scene camera's rest pose (or a framing) and switch to it.
    pub fn home(&mut self) {
        self.orbit = self.home;
        self.use_viewer_cam();
    }

    /// Show the viewer camera (`true`) or the scene camera.
    pub fn set_viewer_cam(&mut self, on: bool) {
        if on != self.viewer_cam {
            self.viewer_cam = on;
            self.cam_dirty = true;
            self.touched();
        }
    }

    /// The viewer camera is shown.
    pub fn viewer_cam(&self) -> bool {
        self.viewer_cam
    }

    /// Switch render mode; `spp` sets the pt sample target.
    pub fn set_mode(&mut self, mode: Mode, spp: Option<u32>) {
        if let Some(s) = spp {
            self.pt_spp = s.max(1);
        }
        self.mode = mode;
        self.touched();
    }

    /// Render mode.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Revision shown.
    pub fn rev(&self) -> u64 {
        self.scene.rev
    }

    /// Live edits applied so far.
    pub fn edits(&self) -> u64 {
        self.edits
    }

    /// The scene file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// GPU name.
    pub fn device(&self) -> &str {
        self.session.device_name()
    }

    /// Scene upload wall time at open, ms.
    pub fn load_ms(&self) -> f64 {
        self.load_ms
    }

    /// The loaded IR.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// HUD lines: mode, size, frame time, fps, frame, rev, camera; then the last edit.
    pub fn hud(&self, frame_ms: f64, fps: f64, playing: bool) -> Vec<String> {
        let tl = self.timeline;
        let mode = match self.mode {
            Mode::Fast => "fast".to_string(),
            Mode::Pt if self.pt_target() < self.pt_spp => format!(
                "pt {}/{} spp (pass budget {:.0} s)",
                self.pt_done,
                self.pt_spp,
                PT_PASS_BUDGET_MS / 1e3
            ),
            Mode::Pt => format!("pt {}/{} spp", self.pt_done, self.pt_spp),
        };
        let mut v = vec![format!(
            "{mode} {}x{} | {frame_ms:.1} ms {fps:.0} fps | frame {}/{} {} | rev {} | {} cam",
            self.width,
            self.height,
            self.frame,
            tl.end,
            if playing { "play" } else { "pause" },
            self.scene.rev,
            if self.viewer_cam { "viewer" } else { "scene" },
        )];
        if let Some(e) = &self.last_edit {
            v.push(e.line());
        }
        v
    }
}

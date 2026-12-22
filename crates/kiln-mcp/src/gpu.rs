//! The `kiln-render` backend (feature `render`): one resident GPU session, scene loaded once,
//! edits applied as change sets.
use crate::backend::*;
use kiln_ir::Scene;
use kiln_oracle::Image;
use kiln_render::{Assets, Mp4Writer, RenderRequest, Session, VideoOptions};
use std::path::{Path, PathBuf};

/// Resident `kiln-render` session.
pub struct GpuRender {
    s: Session,
    assets: Option<Assets>,
    dir: PathBuf,
    last: Option<Scene>,
    rig: Option<RigState>,
    part: Option<Part>,
    /// The frames to bake in this sync; `None` = the whole timeline.
    window: Option<(i32, i32)>,
}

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
    at: i32,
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

impl GpuRender {
    /// Open a session (`E_NO_GPU` without a usable GPU).
    pub fn new() -> Result<GpuRender, BackendError> {
        Ok(GpuRender {
            s: Session::new().map_err(conv)?,
            assets: None,
            dir: PathBuf::new(),
            last: None,
            rig: None,
            part: None,
            window: None,
        })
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
        // material overrides are lowered by the glTF export, so those scenes load in full
        let over = |s: &Scene| s.objects.iter().any(|o| !o.mats.is_empty());
        match (&self.last, &mut self.assets) {
            (Some(last), Some(a)) if self.dir == dir && !over(last) && !over(scene) => {
                let cs = kiln_ir::diff(last, scene);
                if !cs.is_empty() {
                    self.s.apply(scene, &cs, a).map_err(conv)?;
                }
            }
            _ => {
                // a full load replaces the active shot in place and frees the old copy
                // (kiln-render k74; P2 room r1/r2 rendered a stale first scene for ~50 calls)
                let mut a = Assets::new(dir);
                self.s
                    .reload_ir_with(scene, &mut a, &ir_opts())
                    .map_err(conv)?;
                self.assets = Some(a);
                self.dir = dir.to_path_buf();
            }
        }
        self.last = Some(scene.clone());
        Ok(())
    }

    /// Pose the rigs at `frame` (skinned meshes deformed on the CPU by kiln-rig) and upload.
    fn pose(&mut self, frame: i32) -> Result<(), BackendError> {
        let Some(mut r) = self.rig.take() else {
            return Ok(());
        };
        let dir = self.dir.clone();
        let (low, _) = crate::riglower::lowered(&r.pre, &dir, &r.anim, frame as f32, &mut r.cache);
        let res = self.upload(&low, &dir);
        r.at = frame;
        self.rig = Some(r);
        res
    }

    /// Keep a scene with `verts` code until a frame is asked for; false when it is baked at once.
    fn later(&mut self, scene: &Scene, dir: &Path) -> bool {
        let verts = |c: &kiln_ir::code::Code| c.kind == kiln_ir::code::CodeKind::Verts;
        if !scene.code.iter().any(verts) || scene.has_phys() {
            self.part = None;
            return false;
        }
        if !matches!(&self.part, Some(p) if p.dir == dir && p.scene == *scene) {
            self.part = Some(Part {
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
        let Some(mut p) = self.part.take() else {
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
                self.window = Some(w);
                r = self.sync(&p.scene, &p.dir);
                self.window = None;
                p.has = r.is_ok().then_some(w);
            }
        }
        self.part = Some(p);
        r
    }

    /// Re-pose when the rigs move between frames.
    fn at(&mut self, frame: i32) -> Result<(), BackendError> {
        match &self.rig {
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
    /// pt results name the denoiser that ran (`jolteon-vulkan+oidn-cuda`, `+kiln`, `+off`).
    fn engine(&self, mode: NativeMode) -> String {
        match (mode, self.s.last_denoise().0) {
            (NativeMode::Pt, d) if d != "none" => format!("{}+{d}", kiln_render::ENGINE),
            _ => kiln_render::ENGINE.into(),
        }
    }
    fn denoised(&self, req: &FrameReq) -> String {
        if req.mode != NativeMode::Pt {
            return String::new();
        }
        let ran = self.s.last_denoise().0;
        let why = if ran == "kiln" {
            self.s.oidn().err()
        } else {
            None
        };
        crate::backend::denoise_txt(req.denoise, ran, why.as_deref())
    }
    fn sync(&mut self, scene: &Scene, dir: &Path) -> Result<(), BackendError> {
        // `verts` code is baked when a frame is asked for, for those frames
        if self.window.is_none() && self.later(scene, dir) {
            return Ok(());
        }
        let (scene, _) = crate::geolower::lowered_at(scene, dir, self.window);
        let scene = &*scene;
        // geo graphs: evaluated here, instances arrive as objects sharing one mesh id
        let (low, _) = crate::geolower::lowered(scene, dir);
        // comp graph: kiln-render runs it; bloom + end exposure alone go to the renderer's own
        let low = crate::comp::lowered(&low);
        if crate::riglower::has_rig(&low) {
            let pre = low.into_owned();
            let anim = kiln_oracle::Anim::load(&pre, &mut kiln_io::glb::Assets::new(dir));
            let at = self.rig.as_ref().map(|r| r.at).unwrap_or(0);
            self.dir = dir.to_path_buf();
            self.rig = Some(RigState {
                animated: crate::riglower::animated(&pre),
                pre,
                anim,
                cache: self.rig.take().map(|r| r.cache).unwrap_or_default(),
                at,
            });
            return self.pose(at);
        }
        self.rig = None;
        self.upload(&low, dir)
    }
    fn frame(&mut self, frame: i32, req: &FrameReq) -> Result<Image, BackendError> {
        self.need(&[frame])?;
        self.at(frame)?;
        let f = self
            .s
            .render_frame(frame as i64, &Self::req(req))
            .map_err(conv)?;
        Ok(Image {
            w: f.width,
            h: f.height,
            rgba: f.rgba,
        })
    }
    fn video(
        &mut self,
        frames: &[i32],
        fps: f32,
        req: &FrameReq,
        out: &Path,
        each: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>,
    ) -> Result<(), BackendError> {
        self.need(frames)?;
        let opts = VideoOptions {
            fps: fps as f64,
            ..Default::default()
        };
        let rr = Self::req(req);
        let mut w = Mp4Writer::start(out, req.w, req.h, &opts).map_err(conv)?;
        for f in frames {
            self.at(*f)?;
            let fr = self.s.render_frame(*f as i64, &rr).map_err(conv)?;
            let img = Image {
                w: fr.width,
                h: fr.height,
                rgba: fr.rgba,
            };
            each(*f, &img)?;
            w.push(img.rgba).map_err(conv)?;
        }
        w.finish().map_err(conv)?;
        Ok(())
    }
    fn png(&self, img: &Image) -> Vec<u8> {
        kiln_render::encode_png(img.w, img.h, &img.rgba).unwrap_or_else(|_| png_stored(img))
    }
}

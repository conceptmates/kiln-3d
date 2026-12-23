//! The reply of a `pt` render names the denoiser that ran, known only after the first frame.
use kiln_mcp::backend::{denoise_txt, BackendError, FrameReq, NativeMode, RenderBackend};
use kiln_mcp::jobs::{render_worker, JobState, Jobs, NativeWork};
use kiln_oracle::Image;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Falls back to Kiln's own denoiser, as `kiln-render` without the OIDN library.
struct NoOidn {
    ran: &'static str,
}

impl RenderBackend for NoOidn {
    fn backend(&self) -> String {
        "test".into()
    }
    fn engine(&self, _: NativeMode) -> String {
        "test".into()
    }
    fn denoised(&self, req: &FrameReq) -> String {
        denoise_txt(
            req.denoise,
            self.ran,
            Some("libOIDN not found (set KILN_OIDN)"),
        )
    }
    fn sync(&mut self, _: &kiln_ir::Scene, _: &Path) -> Result<(), BackendError> {
        Ok(())
    }
    fn frame(&mut self, _: i32, req: &FrameReq) -> Result<Image, BackendError> {
        self.ran = "kiln";
        Ok(Image {
            w: req.w,
            h: req.h,
            rgba: vec![128; (req.w * req.h * 4) as usize],
        })
    }
    fn video(
        &mut self,
        _: &[i32],
        _: f32,
        _: &FrameReq,
        _: &Path,
        _: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>,
        _: &mut kiln_mcp::backend::Between,
    ) -> Result<(), BackendError> {
        unreachable!("stills only")
    }
}

#[test]
fn a_pt_reply_names_the_denoiser_and_a_missing_oidn() {
    let dir = std::env::temp_dir().join(format!("kiln-mcp-denoise-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let jobs = Arc::new(Jobs::default());
    let mut w = render_worker(
        Box::new(|| Ok(Box::new(NoOidn { ran: "none" }) as _)),
        jobs.clone(),
    );
    let mut render = |denoise, name: &str| {
        let id = jobs.add("pt".into(), 1);
        w.send(NativeWork {
            scene: Arc::new(kiln_ir::Scene::new("s")),
            dir: dir.clone(),
            frames: vec![0],
            fps: 24.0,
            req: FrameReq {
                mode: NativeMode::Pt,
                w: 8,
                h: 8,
                spp: 1,
                denoise,
            },
            out: Some(dir.join(name)),
            video: false,
            keep_image: false,
            inline: false,
            stills: vec![],
            layers: None,
            job: Some(id),
            reply: None,
            review: None,
            probe: None,
        });
        match &jobs.wait(&[id], Duration::from_secs(60))[0].state {
            JobState::Done(t) => t.clone(),
            s => panic!("{s:?}"),
        }
    };
    let t = render(kiln_ir::Denoise::Oidn, "a.png");
    assert_eq!(
        t,
        "-> a.png; denoise kiln\nwarn: Kiln's own denoiser ran, which leaves grain in fur, hair and leaves: libOIDN not found (set KILN_OIDN)"
    );
    // asked for by name: no warning
    assert_eq!(
        render(kiln_ir::Denoise::Kiln, "b.png"),
        "-> b.png; denoise kiln"
    );
    drop(w);
    let _ = std::fs::remove_dir_all(&dir);
}

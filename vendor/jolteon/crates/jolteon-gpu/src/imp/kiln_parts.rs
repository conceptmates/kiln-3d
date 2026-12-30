//! kiln patch k184: a large path-traced picture in parts (`kiln render --parts 2`, or 3 for a card of 4 GB). The scene, its
//! poses, the choice of what is in the picture and the random numbers are those of the whole picture, and so are the samples:
//! only what takes memory goes in parts. The path tracer gets the rows of a pose in bands, writes what only the built-in denoiser
//! reads into one small buffer, and gives its memory back before OIDN runs, which cleans the picture piece by piece
//! ([`crate::oidn::Oidn::denoise_parts`]).

use super::{pt_args, Buffer, ComputePipeline, GpuContext, GpuFrameParams, GpuPixelOut, GpuUploadedScene, PtBuffers};
use crate::oidn::Oidn;
use jolteon_cpu::postfx::RenderBuffers;
use jolteon_ir::{DenoiseMode, RenderConfig, Scene, Vec3};

/// Pixels that a piece for the denoiser sees beyond those that are taken of it, so that no seam shows: OIDN's `tileOverlap`, as 2.5
/// names it.
const BORDER: usize = 96;

/// `KILN_PARTS=<n>`: [`GpuContext::set_parts`] from the start.
pub(super) fn asked() -> u32 {
    std::env::var("KILN_PARTS").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
}

impl GpuContext {
    /// Path-traced pictures come in `n` x `n` parts, `1` = whole. The same picture within what the denoiser makes of its borders,
    /// with less memory, for sizes that do not fit whole. The denoiser of Kiln itself (`denoise=kiln`) needs the whole picture.
    pub fn set_parts(&self, n: u32) {
        self.kiln_parts.set(n);
    }

    /// Parts along one side, at least one.
    pub fn parts(&self) -> usize {
        self.kiln_parts.get().max(1) as usize
    }

    /// In parts, and nobody reads what the path tracer leaves for the built-in denoiser.
    pub(super) fn lean(&self, cfg: &RenderConfig) -> bool {
        self.parts() > 1
            && (cfg.denoise == DenoiseMode::Off || cfg.oidn && self.oidn().is_some())
            && std::env::var_os("JOLTEON_DUMP_AOV").is_none_or(|v| v.is_empty())
    }

    /// How many pieces OIDN gets of a picture along its sides, and their border: the picture's parts, and one more on a Mac, where
    /// it works in 1.4 KB for a pixel. `KILN_OIDN_PIECES=<x>x<y>[+<border>]`: so many (to compare).
    pub(super) fn oidn_parts(&self) -> Option<([usize; 2], usize)> {
        let n = self.parts();
        if n < 2 {
            return None;
        }
        let own = std::env::var("KILN_OIDN_PIECES").ok().and_then(|v| {
            let (size, border) = v.split_once('+').unwrap_or((&v, ""));
            let (a, b) = size.split_once('x')?;
            Some(([a.parse().ok()?, b.parse().ok()?], border.parse().unwrap_or(BORDER)))
        });
        Some(own.unwrap_or(([if cfg!(target_os = "macos") { n + 1 } else { n }; 2], BORDER)))
    }

    /// After a picture of `n` pixels in parts: the denoiser gives its memory back when the card has no room for the compositor and the
    /// next picture's pixels beside it.
    pub(super) fn make_room(&self, o: &Oidn, n: usize) {
        let need = (n * 96 >> 20) as u64 + 150;
        if self.parts() > 1 && self.free_memory_mb().is_some_and(|mb| mb < need) {
            o.let_go();
        }
    }

    /// One pose of a picture: `w` x `h` dispatch positions, in bands of rows when it comes in parts. (Metal stops a command buffer
    /// that runs for seconds.)
    pub(super) fn trace_bands(
        &self,
        pso: Option<&ComputePipeline>,
        scene: &Scene,
        (gpu, fp_buf, mut fp): (&GpuUploadedScene, &mut Buffer, GpuFrameParams),
        out: &[&Buffer; 7],
        w: usize,
        h: usize,
    ) -> Result<(), String> {
        let n = if self.tiles_on() { 1 } else { self.parts() };
        // whole workgroups
        let rows = h.div_ceil(n).next_multiple_of(8);
        let [from, to, turn, flags] = fp.kiln_mb;
        let most = super::kiln_tiles::most_samples(scene); // kiln patch w03
        for s in (from..to.max(from + 1)).step_by(most as usize) {
            let end = to.min(s.saturating_add(most));
            fp.kiln_mb = [s, end, turn, if end == to { flags } else { flags & !2 }];
            for y in (0..h).step_by(rows) {
                fp.flags_seed[3] = y as u32;
                fp_buf.as_mut_slice::<GpuFrameParams>(1)[0] = fp;
                self.trace(pso, scene, &pt_args(gpu, fp_buf, out), w, rows.min(h - y))?;
            }
        }
        fp.kiln_mb = [from, to, turn, flags];
        fp.flags_seed[3] = 0;
        fp_buf.as_mut_slice::<GpuFrameParams>(1)[0] = fp;
        Ok(())
    }
}

/// `RenderBuffers::new` for [`super::unpack_gpu_pixels`], which writes every pixel of it: zeros, in pages that the system makes when
/// they are first written, so by all of its threads.
pub(super) fn unwritten(width: u32, height: u32, num_lights: usize) -> RenderBuffers {
    let n = width as usize * height as usize;
    let vec3 = || {
        let v = Box::leak(vec![0.0f32; 3 * n].into_boxed_slice());
        // SAFETY: the memory of 3 n f32 is that of n Vec3, which are three f32 each (`repr(C)`), and nobody else has it
        unsafe { Vec::from_raw_parts(v.as_mut_ptr().cast::<Vec3>(), n, n) }
    };
    RenderBuffers {
        width,
        height,
        beauty: vec3(),
        alpha: vec![0.0; n],
        albedo: vec3(),
        normal: vec3(),
        depth: vec![0.0; n],
        variance: vec![0.0; n],
        obj_id: vec![0; n],
        roughness: vec![0.0; n],
        bypass_denoise: vec![false; n],
        ..RenderBuffers::new(0, 0, num_lights)
    }
}

impl PtBuffers {
    /// Buffers for `n` pixels of a picture in parts: the pixels, and one buffer for all that the built-in denoiser would read. The
    /// passes of a pose mix garbage into garbage there.
    pub(super) fn lean(ctx: &GpuContext, n: usize) -> Result<Self, String> {
        // first the kept ones: what a whole picture left goes back to the card before there is something new
        let kept = ctx.take_pt_buffers(n, true);
        let one = Some(ctx.device.new_device_buffer(n * 16)?);
        if let Some(b) = kept {
            return Ok(Self { one, ..b });
        }
        let none = || ctx.device.new_device_buffer(16);
        Ok(Self {
            n,
            lean: true,
            out_buf: ctx.device.new_readback_buffer(n * std::mem::size_of::<GpuPixelOut>())?,
            rr_diff_a: none()?,
            rr_diff_b: none()?,
            rr_spec_a: none()?,
            rr_spec_b: none()?,
            rr_diff_alb: none()?,
            rr_spec_alb: none()?,
            rr_wpos: none()?,
            rr_emit: none()?,
            sharc_buf: ctx.device.new_buffer_empty(super::SHARC_SLOTS * 8)?,
            one,
        })
    }

    /// The outputs of the path tracer, the pixels in `pix`.
    pub(super) fn outs<'a>(&'a self, pix: &'a Buffer) -> [&'a Buffer; 7] {
        match &self.one {
            Some(o) => [pix, o, o, o, o, o, o],
            None => [pix, &self.rr_diff_a, &self.rr_spec_a, &self.rr_diff_alb, &self.rr_spec_alb, &self.rr_wpos, &self.rr_emit],
        }
    }
}

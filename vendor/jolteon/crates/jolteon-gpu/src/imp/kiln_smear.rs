//! kiln patch k135: motion blur of a path-traced frame from few poses. Every pose traces its share of the samples; its
//! picture, albedo and normal are then smeared along the motion of what each pixel sees (the k81 kernels of the fast
//! mode) over that pose's slice of the shutter, and added. Each pixel picks one point of its smear and not the mean of
//! many: a mean spreads the noise into streaks, which the denoiser keeps.
//!
//! Known limits: what a mirror shows is smeared with the mirror, and so are shadows with the ground they fall on. The
//! built-in denoiser's inputs are not smeared: for OIDN and undenoised frames only.
use super::{Arg, Buffer, ComputePipeline, GpuContext, GpuFrameParams};
use jolteon_ir::Camera;

/// The longest smear of one slice, px (the k81 kernels stop there).
const LONGEST: f32 = 32.0;

/// `KILN_PT_SMEAR=<poses>`: the poses of a frame of `spp` samples in which things move `px` pixels, `None` when it is off.
/// More poses when a slice would get longer than the smear reaches, never more than samples.
///
/// ```
/// use jolteon_gpu::smear_poses;
/// assert_eq!(smear_poses(None, 48, 100.0), None);
/// assert_eq!(smear_poses(Some(8), 48, 100.0), Some(8));
/// assert_eq!(smear_poses(Some(8), 48, 400.0), Some(16)); // 25 px a slice
/// assert_eq!(smear_poses(Some(8), 4, 100.0), Some(4));
/// ```
pub fn smear_poses(want: Option<u32>, spp: u32, px: f32) -> Option<u32> {
    let far = (px / LONGEST).ceil().clamp(1.0, 64.0) as u32;
    want.filter(|n| *n > 1).map(|n| n.max(far.next_power_of_two()).min(spp.max(1)))
}

/// What the environment asks for.
pub fn smear_asked() -> Option<u32> {
    std::env::var("KILN_PT_SMEAR").ok().and_then(|v| v.parse().ok())
}

/// The kernels; the context keeps them.
pub(crate) struct Kernels {
    velocity: ComputePipeline,
    tile: ComputePipeline,
    accum: ComputePipeline,
    resolve: ComputePipeline,
    swap: ComputePipeline,
}

/// One frame's buffers, freed before the denoiser needs the memory.
pub(crate) struct Smear<'a> {
    k: &'a Kernels,
    w: usize,
    h: usize,
    poses: u32,
    vel: Buffer,
    tiles: Buffer,
    /// Sums of beauty, albedo, normal.
    acc: [Buffer; 3],
    fp: Buffer,
    /// width, height, pose, seed (at the end: poses)
    at: Buffer,
    scale: Buffer,
    clear: Buffer,
    swap: [Buffer; 2],
}

impl Kernels {
    pub(crate) fn new(ctx: &GpuContext) -> Result<Self, String> {
        let k = |n: &'static str| ctx.device.new_compute_pipeline(&ctx.lib, n);
        Ok(Self {
            velocity: k("kernel_kiln_mb_velocity")?,
            tile: k("kernel_kiln_mb_tile")?,
            accum: k("kernel_kiln_mb_pick")?,
            resolve: k("kernel_kiln_mb_resolve")?,
            swap: k("kernel_kiln_mb_swap")?,
        })
    }
}

impl<'a> Smear<'a> {
    pub(crate) fn new(ctx: &GpuContext, k: &'a Kernels, w: u32, h: u32, poses: u32) -> Result<Self, String> {
        let d = &ctx.device;
        let n = w as usize * h as usize;
        let sum = || d.new_device_buffer(n * 16);
        let row = |v: [u32; 4]| d.new_buffer_from_slice(&v);
        Ok(Self {
            k,
            w: w as usize,
            h: h as usize,
            poses,
            vel: sum()?,
            tiles: d.new_device_buffer(w.div_ceil(16) as usize * h.div_ceil(16) as usize * 16)?,
            acc: [sum()?, sum()?, sum()?],
            fp: d.new_buffer_empty(std::mem::size_of::<GpuFrameParams>())?,
            at: row([w, h, 0, poses])?,
            scale: row([w, h, 0, 1.0f32.to_bits()])?,
            clear: row([w, h, 0, 0.0f32.to_bits()])?,
            swap: [row([w, h, 1, 0])?, row([w, h, 2, 0])?],
        })
    }

    /// Smear and add the samples `s0..s1` that pose `p` just traced into `pix`, and empty `pix` for the next pose. The
    /// tracer keeps running means: on emptied pixels that is the pose's mean times its share so far. `scene` = the
    /// arguments of the tracer (scene first), `cam` = the camera of the pose before.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add(
        &mut self,
        ctx: &GpuContext,
        scene: &[Arg<'_>; 8],
        prev: &(Buffer, Buffer),
        (mut fp, cam): (GpuFrameParams, &Camera),
        pix: &Buffer,
        p: u32,
        (s0, s1): (u32, u32),
    ) -> Result<(), String> {
        let (w, h) = (self.w, self.h);
        let (right, up, fwd) = cam.basis();
        let hh = (cam.fov_y_deg * 0.5).to_radians().tan();
        fp.prev_pos_taa = [cam.pos.x, cam.pos.y, cam.pos.z, 0.0];
        fp.prev_fwd_still = [fwd.x, fwd.y, fwd.z, 1.0];
        fp.prev_right_hw = [right.x, right.y, right.z, hh * w as f32 / h.max(1) as f32];
        fp.prev_up_hh = [up.x, up.y, up.z, hh];
        self.fp.as_mut_slice::<GpuFrameParams>(1)[0] = fp;
        self.at.as_mut_slice::<u32>(4)[2..].copy_from_slice(&[p, fp.flags_seed[2]]);
        self.scale.as_mut_slice::<f32>(4)[3] = s1 as f32 / (s1 - s0).max(1) as f32;
        let b = |b| Arg::Buffer(b);
        let [a0, a1, a2, a3, a4, a5, a6, a7] = *scene;
        let vel = [a0, a1, a2, a3, a4, a5, a6, a7, b(&self.fp), b(&prev.0), b(&prev.1), b(&self.vel)];
        let tile = [b(&self.at), b(&self.vel), b(&self.tiles)];
        let [sum, alb, nrm] = &self.acc;
        let acc = [sum, alb, nrm].map(|a| [b(&self.at), b(pix), b(&self.vel), b(&self.tiles), b(a)]);
        let [scale, clear, s1, s2] = [&self.scale, &self.clear, &self.swap[0], &self.swap[1]].map(|q| [b(q), b(pix)]);
        let k = self.k;
        ctx.queue.dispatch_2d_chain_sync(&[
            (&k.velocity, &vel[..], w, h),
            (&k.tile, &tile[..], w.div_ceil(16), h.div_ceil(16)),
            (&k.swap, &scale[..], w, h),
            (&k.accum, &acc[0][..], w, h),
            (&k.swap, &s1[..], w, h),
            (&k.accum, &acc[1][..], w, h),
            (&k.swap, &s1[..], w, h),
            (&k.swap, &s2[..], w, h),
            (&k.accum, &acc[2][..], w, h),
            (&k.swap, &s2[..], w, h),
            (&k.swap, &clear[..], w, h),
        ])
    }

    /// Write the means over the poses into `pix`.
    pub(crate) fn finish(mut self, ctx: &GpuContext, pix: &Buffer) -> Result<(), String> {
        let (w, h, k) = (self.w, self.h, self.k);
        debug_assert!(self.poses > 0);
        self.at.as_mut_slice::<u32>(4)[3] = self.poses;
        let b = |b| Arg::Buffer(b);
        let [sum, alb, nrm] = &self.acc;
        let out = [sum, alb, nrm].map(|a| [b(&self.at), b(a), b(pix)]);
        let [s1, s2] = [&self.swap[0], &self.swap[1]].map(|q| [b(q), b(pix)]);
        ctx.queue.dispatch_2d_chain_sync(&[
            (&k.resolve, &out[0][..], w, h),
            (&k.swap, &s1[..], w, h),
            (&k.resolve, &out[1][..], w, h),
            (&k.swap, &s1[..], w, h),
            (&k.swap, &s2[..], w, h),
            (&k.resolve, &out[2][..], w, h),
            (&k.swap, &s2[..], w, h),
        ])
    }
}

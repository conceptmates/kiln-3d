//! kiln patch e01: hand the final linear beauty of a realtime frame to the caller (Kiln's compositor) and take it
//! back, once per output frame: after accumulation and depth of field, before exposure and the view transform.
//! Without a hook the step is unchanged (one submission).

use super::{Arg, Buffer, ComputePipeline, GpuContext, GpuRealtimeSession};
use std::time::Instant;

/// The linear frame a hook edits. Row-major, top row first.
pub struct LinearFrame<'a> {
    pub width: u32,
    pub height: u32,
    /// Scene-linear RGBA, before exposure. Edit in place.
    pub rgba: &'a mut [[f32; 4]],
    /// World normal in xyz, camera Z in w (1e10: nothing hit), when `set_kiln_passes` is on.
    pub normal_z: Option<&'a [[f32; 4]]>,
    /// Object id per pixel, from the last sample.
    pub ids: &'a [u32],
}

/// Edits a [`LinearFrame`]; an `Err` fails the render.
pub type LinearHook = Box<dyn FnMut(LinearFrame<'_>) -> Result<(), String>>;

/// The backend's buffer handle: a `VkBuffer`, or an `id<MTLBuffer>`.
#[cfg(not(target_os = "macos"))]
pub type RawBuffer = ash::vk::Buffer;
#[cfg(target_os = "macos")]
pub type RawBuffer = *mut std::ffi::c_void;

/// kiln patch e02: the linear frame on the card: RGBA f32, row-major, `width * height * 16` bytes (storage, transfer
/// source and destination). The hook must have finished its GPU work on it when it returns. Only jolteon makes one,
/// and it lives as long as the hook call.
#[non_exhaustive]
pub struct CardFrame<'a> {
    pub width: u32,
    pub height: u32,
    pub buffer: RawBuffer,
    owner: std::marker::PhantomData<&'a Buffer>,
}

/// Edits a [`CardFrame`]; an `Err` fails the render.
pub type CardHook = Box<dyn FnMut(CardFrame<'_>) -> Result<(), String>>;

enum Hook {
    Host(LinearHook),
    Card(CardHook),
}

impl Hook {
    fn on_card(&self) -> bool {
        !matches!(self, Hook::Host(_))
    }
}

/// The hook and its buffers. A host hook's buffers are host-visible, so there is no extra copy.
pub(super) struct KilnLinear {
    hook: Hook,
    res: Option<Res>,
    /// Wall time of the last hook call.
    ms: f64,
}

/// The kernels run inside the frame's own submissions: `out` ends the one before the hook, `back` starts the one after.
pub(super) struct Res {
    pub(super) out: ComputePipeline,
    pub(super) back: ComputePipeline,
    lin: Buffer,
    ids: Buffer,
    params: Buffer,
    w: u32,
    h: u32,
}

impl KilnLinear {
    /// Host-visible for a host hook, on the card for a card hook.
    fn frame_buffer(&self, ctx: &GpuContext, len: usize) -> Result<Buffer, String> {
        if self.hook.on_card() {
            return ctx.device.new_shared_buffer(len);
        }
        ctx.device.new_readback_buffer(len)
    }

    /// The kernels and buffers for a `w` x `h` frame.
    pub(super) fn prepare(&mut self, ctx: &GpuContext, w: u32, h: u32) -> Result<&Res, String> {
        if !self.res.as_ref().is_some_and(|r| r.w == w && r.h == h) {
            let n = w as usize * h as usize;
            self.res = Some(Res {
                out: ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_linear_out")?,
                back: ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_linear_in")?,
                lin: self.frame_buffer(ctx, n * 16)?,
                ids: self.frame_buffer(ctx, n * 4)?,
                params: ctx.device.new_buffer_from_slice(&[w, h, 0u32, 0u32])?,
                w,
                h,
            });
        }
        self.res.as_ref().ok_or_else(|| "linear hook buffers".into())
    }

    /// Call the hook on the prepared frame (the submission that ran `Res::out` must have finished).
    pub(super) fn run(&mut self, normal_z: Option<&[[f32; 4]]>) -> Result<&Res, String> {
        let r = self.res.as_mut().ok_or("linear hook buffers")?;
        let (w, h, n) = (r.w, r.h, r.w as usize * r.h as usize);
        let t = Instant::now();
        match &mut self.hook {
            Hook::Host(f) => f(LinearFrame {
                width: w,
                height: h,
                rgba: r.lin.as_mut_slice::<[f32; 4]>(n),
                normal_z,
                ids: r.ids.as_slice::<u32>(n),
            })?,
            Hook::Card(f) => f(CardFrame { width: w, height: h, buffer: r.lin.kiln_raw(), owner: std::marker::PhantomData })?,
        }
        self.ms = t.elapsed().as_secs_f64() * 1000.0;
        Ok(r)
    }
}

impl Res {
    pub(super) fn out_args<'a>(&'a self, pix: &'a Buffer) -> [Arg<'a>; 4] {
        [Arg::Buffer(pix), Arg::Buffer(&self.params), Arg::Buffer(&self.lin), Arg::Buffer(&self.ids)]
    }

    pub(super) fn back_args<'a>(&'a self, pix: &'a Buffer) -> [Arg<'a>; 3] {
        [Arg::Buffer(&self.lin), Arg::Buffer(&self.params), Arg::Buffer(pix)]
    }
}

impl GpuRealtimeSession {
    /// kiln patch e01: call `hook` on every frame's linear beauty (`None`: off, the default). The scene's Glare Bloom
    /// (`scene.glare`) is then skipped: the hook's compositor graph holds it.
    pub fn set_kiln_linear_hook(&mut self, hook: Option<LinearHook>) {
        self.set_hook(hook.map(Hook::Host));
    }

    /// kiln patch e02: as [`GpuRealtimeSession::set_kiln_linear_hook`], without the frame leaving the card.
    pub fn set_kiln_card_hook(&mut self, hook: Option<CardHook>) {
        self.set_hook(hook.map(Hook::Card));
    }

    fn set_hook(&mut self, hook: Option<Hook>) {
        let old = self.kiln_linear.take();
        self.kiln_linear = hook.map(|hook| {
            let res = old.filter(|k| k.hook.on_card() == hook.on_card()).and_then(|k| k.res);
            KilnLinear { hook, res, ms: 0.0 }
        });
    }

    /// kiln patch e01: wall time of the last frame's hook call, when a hook is set.
    pub fn kiln_linear_ms(&self) -> Option<f64> {
        self.kiln_linear.as_ref().map(|k| k.ms)
    }
}

#[cfg(not(target_os = "macos"))]
impl GpuContext {
    /// kiln patch e02: the Vulkan device, for a compositor on the same card (`None`: use the host hook).
    pub fn kiln_vulkan(&self) -> Option<crate::vulkan::KilnVulkan> {
        self.device.kiln_vulkan()
    }
}

//! The compositor on the renderer's own frame buffers, so frames never leave the card.

use crate::gpu::gpu_err;
use crate::{Comp, Graph, Image, Result, Shot};
use jolteon_gpu::{CardFrame, GpuContext};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

/// The process's compositor on the renderer's device, made at the first [`CardComp::open`] and kept, as jolteon keeps
/// its device. Every session uses it, one at a time: a Vulkan queue takes work from one thread at a time.
static CARD: Mutex<Option<Comp>> = Mutex::new(None);
static USERS: AtomicUsize = AtomicUsize::new(0);

fn card() -> MutexGuard<'static, Option<Comp>> {
    CARD.lock().unwrap_or_else(|e| e.into_inner())
}

/// A session's use of the process's compositor on the renderer's device.
pub struct CardComp(());

impl CardComp {
    /// `None` when the renderer's GPU has no second queue: use a [`Comp`] of its own and copy the frames then.
    pub fn open(ctx: &GpuContext) -> Result<Option<CardComp>> {
        let mut c = card();
        if c.is_none() {
            *c = backend::open(ctx)?;
        }
        Ok(c.is_some().then(|| {
            USERS.fetch_add(1, Ordering::AcqRel);
            CardComp(())
        }))
    }

    /// Run `graph` in place on a frame of the realtime renderer (`set_kiln_card_hook`). Returns when the GPU is done.
    pub fn run(&self, graph: &Graph, shot: &Shot, f: &CardFrame<'_>) -> Result<()> {
        let mut c = card();
        let comp = c.as_mut().ok_or_else(|| gpu_err("no compositor"))?;
        comp.set_shot(shot.clone());
        let (w, h) = (f.width, f.height);
        let size = u64::from(w) * u64::from(h) * 16;
        let desc = wgpu::BufferDescriptor {
            label: Some("renderer frame"),
            size,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        };
        let buf = backend::wrap(comp.device(), f, &desc)?;
        comp.run_in_place(graph, &Image { buf, w, h })
    }
}

impl Drop for CardComp {
    fn drop(&mut self) {
        // the last session gives the intermediate images' memory back
        if USERS.fetch_sub(1, Ordering::AcqRel) == 1 {
            if let Some(c) = card().as_mut() {
                c.trim();
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod backend {
    use super::*;
    use crate::gpu::comp_limits;
    use wgpu::hal::api::Vulkan;

    pub fn open(ctx: &GpuContext) -> Result<Option<Comp>> {
        let Some(v) = ctx.kiln_vulkan() else {
            return Ok(None);
        };
        let err = |what: &str, e: &dyn std::fmt::Display| gpu_err(format!("{what}: {e}"));
        // SAFETY (all blocks): `v` comes from jolteon: a live Vulkan 1.2 instance and device that are never destroyed,
        // with timeline semaphores on and these extensions enabled; jolteon submits to queue 0 only and `CARD`
        // lets one thread at a time use queue 1. The no-op drop callbacks keep wgpu from destroying what it does not own.
        let hal = unsafe {
            wgpu::hal::vulkan::Instance::from_raw(
                v.entry,
                v.instance,
                v.api_version,
                0,
                None,
                vec![],
                wgpu::InstanceFlags::empty(),
                wgpu::MemoryBudgetThresholds::default(),
                false,
                Some(Box::new(|| {})),
            )
        }
        .map_err(|e| err("wgpu instance", &e))?;
        let exposed = hal
            .expose_adapter(v.gpu)
            .ok_or_else(|| gpu_err("wgpu cannot use the renderer's GPU"))?;
        let mut limits = comp_limits(&exposed.capabilities.limits);
        // wgpu wants less than 4 GB per buffer here; an 8K frame is 0.5 GB
        limits.max_buffer_size = limits.max_buffer_size.min(1 << 31);
        limits.max_storage_buffer_binding_size =
            limits.max_storage_buffer_binding_size.min(1 << 31);
        let open = unsafe {
            exposed.adapter.device_from_raw(
                v.device,
                Some(Box::new(|| {})),
                v.extensions,
                wgpu::Features::empty(),
                &limits,
                &wgpu::MemoryHints::Performance,
                v.family,
                v.queue_index,
            )
        }
        .map_err(|e| err("wgpu device", &e))?;
        let instance = unsafe { wgpu::Instance::from_hal::<Vulkan>(hal) };
        let adapter = unsafe { instance.create_adapter_from_hal(exposed) };
        let desc = wgpu::DeviceDescriptor {
            label: Some("kiln-comp"),
            required_limits: limits,
            ..Default::default()
        };
        let (device, queue) = unsafe { adapter.create_device_from_hal(open, &desc) }
            .map_err(|e| err("wgpu device", &e))?;

        Ok(Some(Comp::from_device(device, queue)))
    }

    pub fn wrap(
        d: &wgpu::Device,
        f: &CardFrame<'_>,
        desc: &wgpu::BufferDescriptor<'_>,
    ) -> Result<wgpu::Buffer> {
        // SAFETY: only jolteon makes a `CardFrame`: a live buffer of this size on the shared device, usable as storage
        // and for copies, with no work pending until the hook returns. wgpu only drops its wrapper.
        Ok(unsafe {
            let hal =
                wgpu::hal::vulkan::Buffer::from_raw_externally_owned(f.buffer, Box::new(|| {}));
            d.create_buffer_from_hal::<Vulkan>(hal, desc)
        })
    }
}

#[cfg(target_os = "macos")]
mod backend {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_metal::{MTLBuffer, MTLDevice, MTLResource};
    use wgpu::hal::api::Metal;

    /// Metal buffers work on every queue of their device: a compositor of its own is enough.
    pub fn open(_: &GpuContext) -> Result<Option<Comp>> {
        Comp::new().map(Some)
    }

    pub fn wrap(
        d: &wgpu::Device,
        f: &CardFrame<'_>,
        desc: &wgpu::BufferDescriptor<'_>,
    ) -> Result<wgpu::Buffer> {
        // SAFETY: only jolteon makes a `CardFrame`: a live `id<MTLBuffer>` of this size with no work pending until the
        // hook returns. `retain` gives wgpu a reference of its own. The device check keeps it off another GPU.
        unsafe {
            let raw = f.buffer.cast::<ProtocolObject<dyn MTLBuffer>>();
            let raw = Retained::retain(raw).ok_or_else(|| gpu_err("no Metal buffer"))?;
            let id = raw.device().registryID();
            let same = d
                .as_hal::<Metal>()
                .is_some_and(|h| h.raw_device().registryID() == id);
            if !same {
                return Err(gpu_err(
                    "the compositor and the renderer use different GPUs",
                ));
            }
            let hal = wgpu::hal::metal::Device::buffer_from_raw(raw, desc.size);
            Ok(d.create_buffer_from_hal::<Metal>(hal, desc))
        }
    }
}

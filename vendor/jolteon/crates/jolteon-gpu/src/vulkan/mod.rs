//! Headless Vulkan 1.2 compute with KHR ray queries. No window or SDK is needed.
mod acceleration;
mod buffer;
mod compute;
mod kiln_fold;

pub use acceleration::AccelerationStructure;

pub use buffer::Buffer;
pub(crate) use compute::compile_all;
pub(super) use compute::{Arg, CommandQueue, ComputePipeline, Library};

use ash::{khr, vk};
use std::{ffi::CStr, rc::Rc, sync::Mutex};

struct Instance {
    _loader: ash::Entry,
    raw: ash::Instance,
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe { self.raw.destroy_instance(None) }
    }
}

/// kiln patch k33: the Vulkan loader, instance, device and queue, created once per process and never destroyed.
/// NVIDIA's driver (595.112 on the PREEMPT_RT box) deadlocks when `vkDestroyDevice` on one thread overlaps another
/// Vulkan thread's exit cleanup: the destroying thread holds a driver mutex while it waits for a driver worker
/// that needs the same mutex, and the exiting thread queues on it too (NOTES k33). Sessions therefore share one
/// device and only destroy their own objects.
struct Shared {
    _instance: Instance,
    raw: ash::Device,
    accel: khr::acceleration_structure::Device,
    memory: vk::PhysicalDeviceMemoryProperties,
    limits: vk::PhysicalDeviceLimits,
    scratch_alignment: u64,
    queue: vk::Queue,
    family: u32,
    /// kiln patch e02: the physical device, and whether queue 1 of `family` exists (for `KilnVulkan`).
    gpu: vk::PhysicalDevice,
    second_queue: bool,
    name: String,
    /// kiln patch k33: Vulkan requires external synchronization of a `VkQueue`; sessions on several threads
    /// submit one command buffer and wait for it under this lock.
    queue_lock: Mutex<()>,
    /// kiln patch m21: the driver took the device away, and in which kernels. Nothing works on it any more.
    lost: std::sync::OnceLock<String>,
    /// kiln patch m05: where compiled kernels are kept, and what stands for this device and driver in their names.
    kernel_cache: Option<(std::path::PathBuf, u64)>,
}

fn kernel_cache(props: &vk::PhysicalDeviceProperties) -> Option<(std::path::PathBuf, u64)> {
    let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let dir = set("JOLTEON_SHADER_CACHE_DIR")
        .or_else(|| set("XDG_CACHE_HOME").map(|d| d.join("jolteon")))
        .or_else(|| std::env::home_dir().map(|d| d.join(".cache/jolteon")))?; // kiln patch w01: Windows has no HOME
    let ids = [props.vendor_id, props.device_id, props.driver_version].map(u32::to_le_bytes).concat();
    Some((dir, jolteon_ir::fnv1a_64(&[&ids[..], &props.pipeline_cache_uuid].concat())))
}

/// kiln patch k33: the process-wide device, created by the first [`Device::system_default`] that succeeds.
static SHARED: Mutex<Option<&'static Shared>> = Mutex::new(None);

/// One session's view of the shared device ([`Shared`]); dropping it destroys nothing device-wide. Queue
/// submissions are synchronous and every child object is destroyed by its own owner.
struct Context {
    shared: &'static Shared,
    // kiln patch k04: bytes of device memory this context holds now / at most (buffers + acceleration structures).
    allocated: std::cell::Cell<u64>,
    peak: std::cell::Cell<u64>,
}

impl std::ops::Deref for Context {
    type Target = Shared;
    fn deref(&self) -> &Shared {
        self.shared
    }
}

pub(super) struct Device(Rc<Context>);

impl Device {
    pub(super) fn system_default() -> Result<Self, String> {
        let mut slot = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        let shared = match *slot {
            Some(s) => s,
            None => {
                let s: &'static Shared = Box::leak(Box::new(Shared::create()?));
                *slot = Some(s);
                s
            }
        };
        if let Some(why) = shared.lost.get() {
            return Err(why.clone());
        }
        Ok(Self(Rc::new(Context {
            shared,
            allocated: std::cell::Cell::new(0),
            peak: std::cell::Cell::new(0),
        })))
    }

    pub(super) fn name(&self) -> String {
        self.0.name.clone()
    }

    /// kiln patch k04: `(current, peak)` bytes of device memory allocated through this device.
    pub(super) fn memory_stats(&self) -> (u64, u64) {
        (self.0.allocated.get(), self.0.peak.get())
    }

    /// kiln patch k04: restart peak tracking from the current allocation.
    pub(super) fn reset_peak(&self) {
        self.0.peak.set(self.0.allocated.get());
    }
}

impl Shared {
    fn create() -> Result<Self, String> {
        let loader =
            unsafe { ash::Entry::load() }.map_err(|e| format!("load Vulkan driver: {e}"))?;
        let app = vk::ApplicationInfo::default()
            .application_name(c"Jolteon")
            .api_version(vk::API_VERSION_1_2);
        let raw = unsafe {
            loader.create_instance(
                &vk::InstanceCreateInfo::default().application_info(&app),
                None,
            )
        }
        .map_err(|e| format!("create Vulkan 1.2 instance: {e}"))?;
        let instance = Instance {
            raw,
            _loader: loader,
        };
        let mut devices =
            unsafe { instance.raw.enumerate_physical_devices() }.map_err(|e| e.to_string())?;
        devices.sort_by_key(|&gpu| {
            match unsafe { instance.raw.get_physical_device_properties(gpu) }.device_type {
                vk::PhysicalDeviceType::DISCRETE_GPU => 0,
                vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
                vk::PhysicalDeviceType::CPU => 3,
                _ => 2,
            }
        });
        let mut reasons = Vec::new();
        for gpu in devices {
            let props = unsafe { instance.raw.get_physical_device_properties(gpu) };
            let name = unsafe { CStr::from_ptr(props.device_name.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            if props.device_type == vk::PhysicalDeviceType::CPU
                && std::env::var_os("JOLTEON_VULKAN_ALLOW_SOFTWARE").as_deref()
                    != Some(std::ffi::OsStr::new("1"))
            {
                reasons.push(format!("{name} is a software device"));
                continue;
            }
            match create_device(&instance.raw, gpu, &props) {
                Ok((raw, family, scratch_alignment, second_queue)) => {
                    let queue = unsafe { raw.get_device_queue(family, 0) };
                    let memory = unsafe { instance.raw.get_physical_device_memory_properties(gpu) };
                    let accel = khr::acceleration_structure::Device::new(&instance.raw, &raw);
                    return Ok(Shared {
                        gpu,
                        second_queue,
                        _instance: instance,
                        raw,
                        accel,
                        memory,
                        limits: props.limits,
                        scratch_alignment,
                        queue,
                        family,
                        name,
                        queue_lock: Mutex::new(()),
                        lost: Default::default(),
                        kernel_cache: kernel_cache(&props),
                    });
                }
                Err(e) => reasons.push(format!("{name}: {e}")),
            }
        }
        Err(format!(
            "no compatible Vulkan ray-query GPU found ({})",
            reasons.join(", ")
        ))
    }
}

/// Device extensions jolteon needs and enables.
const EXTENSIONS: [&CStr; 3] = [
    khr::acceleration_structure::NAME,
    khr::ray_query::NAME,
    khr::deferred_host_operations::NAME,
];

/// kiln patch e02: the process-wide Vulkan device, for a compositor that works on jolteon's buffers. It is never
/// destroyed. `queue_index` is a queue jolteon does not submit to.
#[derive(Clone)]
#[non_exhaustive]
pub struct KilnVulkan {
    pub entry: ash::Entry,
    pub instance: ash::Instance,
    pub gpu: vk::PhysicalDevice,
    pub device: ash::Device,
    pub family: u32,
    pub queue_index: u32,
    pub api_version: u32,
    pub extensions: &'static [&'static CStr],
}

/// kiln patch k96: free MB of the largest device-local heap (`VK_EXT_memory_budget`: the driver's budget for this
/// process, which leaves out what others hold, less what it uses).
fn free_mb(instance: &ash::Instance, gpu: vk::PhysicalDevice) -> Option<u64> {
    // SAFETY: plain queries on the live physical device; the budget struct is read only when the device knows it.
    let known = unsafe { instance.enumerate_device_extension_properties(gpu) }.ok()?;
    if !known.iter().any(|p| p.extension_name_as_c_str().is_ok_and(|n| n == vk::EXT_MEMORY_BUDGET_NAME)) {
        return None;
    }
    let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
    let mut props = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
    unsafe { instance.get_physical_device_memory_properties2(gpu, &mut props) };
    let memory = props.memory_properties;
    let heaps = &memory.memory_heaps[..memory.memory_heap_count as usize];
    let (i, _) = heaps.iter().enumerate().filter(|(_, h)| h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL)).max_by_key(|(_, h)| h.size)?;
    Some(budget.heap_budget[i].saturating_sub(budget.heap_usage[i]) >> 20)
}

/// kiln patch k183: what `e` says, with the free megabytes when it is about memory. Not while the device is made (its lock is held).
fn says(e: vk::Result) -> String {
    match e {
        vk::Result::ERROR_OUT_OF_DEVICE_MEMORY | vk::Result::ERROR_OUT_OF_HOST_MEMORY => format!("out of memory{}", crate::kiln_card_free()),
        e => e.to_string(),
    }
}

/// kiln patch k183: [`free_mb`] of the card this process draws on; `None` before its first device.
pub(super) fn free_memory_mb() -> Option<u64> {
    let s = (*SHARED.lock().unwrap_or_else(|e| e.into_inner()))?;
    free_mb(&s._instance.raw, s.gpu)
}

impl Device {
    /// kiln patch e02: `None` when the queue family has one queue only.
    pub(super) fn kiln_vulkan(&self) -> Option<KilnVulkan> {
        let s = self.0.shared;
        s.second_queue.then(|| KilnVulkan {
            entry: s._instance._loader.clone(),
            instance: s._instance.raw.clone(),
            gpu: s.gpu,
            device: s.raw.clone(),
            family: s.family,
            queue_index: 1,
            api_version: vk::API_VERSION_1_2,
            extensions: &EXTENSIONS,
        })
    }
}

fn create_device(
    instance: &ash::Instance,
    gpu: vk::PhysicalDevice,
    props: &vk::PhysicalDeviceProperties,
) -> Result<(ash::Device, u32, u64, bool), String> {
    if props.api_version < vk::API_VERSION_1_2 {
        return Err("requires Vulkan 1.2".into());
    }
    let limits = props.limits;
    if limits.max_per_stage_descriptor_storage_buffers < 21
        || limits.max_descriptor_set_storage_buffers < 21
        || limits.max_per_stage_resources < 22
    {
        return Err("path tracing requires 21 storage buffers in one compute stage".into());
    }
    let families = unsafe { instance.get_physical_device_queue_family_properties(gpu) };
    let family = families
        .iter()
        .position(|q| q.queue_count > 0 && q.queue_flags.contains(vk::QueueFlags::COMPUTE))
        .ok_or("no compute queue")? as u32;
    // kiln patch e02: a second queue for the compositor's wgpu device ([`KilnVulkan`]).
    let second_queue = families[family as usize].queue_count > 1;
    let extensions = EXTENSIONS;
    let supported = unsafe { instance.enumerate_device_extension_properties(gpu) }
        .map_err(|e| e.to_string())?;
    for ext in extensions {
        if !supported
            .iter()
            .any(|p| unsafe { CStr::from_ptr(p.extension_name.as_ptr()) } == ext)
        {
            return Err(format!("missing {}", ext.to_string_lossy()));
        }
    }

    let mut v11 = vk::PhysicalDeviceVulkan11Features::default();
    let mut v12 = vk::PhysicalDeviceVulkan12Features::default();
    let mut acceleration = vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default();
    let mut rays = vk::PhysicalDeviceRayQueryFeaturesKHR::default();
    let mut features = vk::PhysicalDeviceFeatures2::default()
        .push_next(&mut v11)
        .push_next(&mut v12)
        .push_next(&mut acceleration)
        .push_next(&mut rays);
    unsafe { instance.get_physical_device_features2(gpu, &mut features) };
    if [
        v11.storage_buffer16_bit_access,
        v12.storage_buffer8_bit_access,
        v11.uniform_and_storage_buffer16_bit_access,
        v12.uniform_and_storage_buffer8_bit_access,
        v12.shader_float16,
        v12.shader_int8,
        v12.buffer_device_address,
        acceleration.acceleration_structure,
        rays.ray_query,
    ]
    .contains(&vk::FALSE)
    {
        return Err("requires ray queries, acceleration structures, buffer addresses and 8/16-bit shader support".into());
    }
    let mut accel_props = vk::PhysicalDeviceAccelerationStructurePropertiesKHR::default();
    let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut accel_props);
    unsafe { instance.get_physical_device_properties2(gpu, &mut properties) };
    let scratch_alignment = accel_props.min_acceleration_structure_scratch_offset_alignment as u64;
    if accel_props.max_per_stage_descriptor_acceleration_structures == 0 {
        return Err("no ray-query descriptors".into());
    }

    let mut v11 = vk::PhysicalDeviceVulkan11Features::default()
        .storage_buffer16_bit_access(true)
        .uniform_and_storage_buffer16_bit_access(true);
    let mut v12 = vk::PhysicalDeviceVulkan12Features::default()
        .storage_buffer8_bit_access(true)
        .uniform_and_storage_buffer8_bit_access(true)
        .shader_float16(true)
        .shader_int8(true)
        .buffer_device_address(true)
        // kiln patch e02: wgpu waits on timeline semaphores (every Vulkan 1.2 device has them).
        .timeline_semaphore(true);
    let mut acceleration =
        vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default().acceleration_structure(true);
    let mut rays = vk::PhysicalDeviceRayQueryFeaturesKHR::default().ray_query(true);
    let queues = [vk::DeviceQueueCreateInfo::default()
        .queue_family_index(family)
        .queue_priorities(if second_queue { &[1.0, 1.0] } else { &[1.0] })];
    let names = extensions.map(CStr::as_ptr);
    let info = vk::DeviceCreateInfo::default()
        .queue_create_infos(&queues)
        .enabled_extension_names(&names)
        .push_next(&mut v11)
        .push_next(&mut v12)
        .push_next(&mut acceleration)
        .push_next(&mut rays);
    let device = unsafe { instance.create_device(gpu, &info, None) }
        .map_err(|e| format!("create device: {e}{}", crate::free_txt(free_mb(instance, gpu))))?;
    Ok((device, family, scratch_alignment, second_queue))
}

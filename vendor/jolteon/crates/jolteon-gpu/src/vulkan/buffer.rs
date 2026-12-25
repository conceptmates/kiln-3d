use super::{Context, Device};
use ash::vk;
use std::{
    mem::{align_of, size_of, size_of_val},
    ptr::NonNull,
    rc::Rc,
};

pub struct Buffer {
    pub(super) ctx: Rc<Context>,
    pub(super) raw: vk::Buffer,
    memory: vk::DeviceMemory,
    mapped: Option<NonNull<u8>>,
    pub(super) len: usize,
    alloc_size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MemoryAccess {
    Device,
    Mapped,
    Readback,
}

impl Device {
    pub(in crate::vulkan) fn allocate(
        &self,
        bytes: usize,
        usage: vk::BufferUsageFlags,
        access: MemoryAccess,
    ) -> Result<Buffer, String> {
        let mapped = access != MemoryAccess::Device;
        let len = bytes.max(16);
        if mapped
            && usage.contains(vk::BufferUsageFlags::STORAGE_BUFFER)
            && len > self.0.limits.max_storage_buffer_range as usize
        {
            return Err(format!("{len}-byte storage buffer exceeds device range"));
        }
        let dev = &self.0.raw;
        let info = vk::BufferCreateInfo::default()
            .size(len as u64)
            .usage(usage);
        let raw = unsafe { dev.create_buffer(&info, None) }
            .map_err(|e| format!("create {len}-byte buffer: {e}"))?;
        let mut buffer = Buffer {
            ctx: self.0.clone(),
            raw,
            memory: vk::DeviceMemory::null(),
            mapped: None,
            len,
            alloc_size: 0,
        };
        let req = unsafe { dev.get_buffer_memory_requirements(raw) };
        let flags = if mapped {
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT
        } else {
            vk::MemoryPropertyFlags::DEVICE_LOCAL
        };
        let memory = &self.0.memory;
        let mut candidates: Vec<_> = (0..memory.memory_type_count)
            .filter(|i| req.memory_type_bits & (1 << i) != 0)
            .filter(|&i| {
                memory.memory_types[i as usize]
                    .property_flags
                    .contains(flags)
            })
            .collect();
        // Scalar CPU reads from uncached mapped VRAM can each cross PCIe.
        // Prefer CPU-cached coherent memory for output, retaining all compatible
        // heaps as fallbacks. Shader inputs and scratch still prefer local memory.
        candidates.sort_by_key(|&i| {
            let properties = memory.memory_types[i as usize].property_flags;
            (
                access == MemoryAccess::Readback
                    && !properties.contains(vk::MemoryPropertyFlags::HOST_CACHED),
                !properties.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL),
            )
        });
        let mut address =
            vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let mut alloc = vk::MemoryAllocateInfo::default().allocation_size(req.size);
        if usage.contains(vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS) {
            alloc = alloc.push_next(&mut address);
        }
        for index in candidates {
            match unsafe { dev.allocate_memory(&alloc.memory_type_index(index), None) } {
                Ok(mem) => {
                    buffer.memory = mem;
                    buffer.alloc_size = req.size;
                    let now = self.0.allocated.get() + req.size;
                    self.0.allocated.set(now);
                    self.0.peak.set(self.0.peak.get().max(now));
                    break;
                }
                Err(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY) => continue,
                Err(e) => return Err(format!("allocate {len} bytes: {e}")),
            }
        }
        if buffer.memory == vk::DeviceMemory::null() {
            // kiln patch k183: how much was wanted, and how much there is
            let mb = req.size.div_ceil(1 << 20);
            return Err(format!("out of memory: {mb} MB wanted{}. Free GPU memory or render smaller", crate::kiln_card_free()));
        }
        unsafe {
            dev.bind_buffer_memory(raw, buffer.memory, 0)
                .map_err(|e| e.to_string())?;
            if mapped {
                let ptr = dev
                    .map_memory(buffer.memory, 0, len as u64, vk::MemoryMapFlags::empty())
                    .map_err(|e| e.to_string())?;
                buffer.mapped = NonNull::new(ptr.cast());
                std::ptr::write_bytes(ptr.cast::<u8>(), 0, len);
            }
        }
        Ok(buffer)
    }

    pub(in crate::vulkan) fn initialized<T: Copy>(
        &self,
        data: &[T],
        usage: vk::BufferUsageFlags,
    ) -> Result<Buffer, String> {
        let buffer = self.allocate(size_of_val(data), usage, MemoryAccess::Mapped)?;
        // The upload records are repr(C) PODs and are copied without interpreting their bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(
                data.as_ptr(),
                buffer.mapped.unwrap().as_ptr().cast(),
                data.len(),
            );
        }
        Ok(buffer)
    }

    pub(crate) fn new_buffer_empty(&self, len: usize) -> Result<Buffer, String> {
        self.allocate(
            len,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryAccess::Mapped,
        )
    }

    // kiln-phase0 patch 09: GPU-only scratch (never mapped) for per-frame G-buffers the CPU does not read.
    pub(crate) fn new_device_buffer(&self, len: usize) -> Result<Buffer, String> {
        self.allocate(len, vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC, MemoryAccess::Device)
    }

    /// kiln patch e02: a GPU-only buffer the compositor's device also reads and writes.
    pub(crate) fn new_shared_buffer(&self, len: usize) -> Result<Buffer, String> {
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER
            | vk::BufferUsageFlags::TRANSFER_SRC
            | vk::BufferUsageFlags::TRANSFER_DST;
        self.allocate(len, usage, MemoryAccess::Device)
    }

    pub(crate) fn new_readback_buffer(&self, len: usize) -> Result<Buffer, String> {
        self.allocate(
            len,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            MemoryAccess::Readback,
        )
    }

    pub(crate) fn new_buffer_from_slice<T: Copy>(&self, data: &[T]) -> Result<Buffer, String> {
        self.initialized(data, vk::BufferUsageFlags::STORAGE_BUFFER)
    }

    /// kiln patch k02: host-visible storage buffer that acceleration-structure builds can also read by device
    /// address (resident vertices / indices: shaders, GPU skinning and BLAS refits share one copy).
    pub(crate) fn new_as_input_buffer_from_slice<T: Copy>(&self, data: &[T]) -> Result<Buffer, String> {
        self.initialized(
            data,
            vk::BufferUsageFlags::STORAGE_BUFFER
                | vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR
                | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
        )
    }
}

// Only plain numeric records may be viewed in driver-written memory.
/// # Safety
/// Implementors have no padding or invalid bit patterns. Driver-written bytes
/// can be read as initialized values of this type.
pub(crate) unsafe trait PixelData: Copy {}
unsafe impl PixelData for u8 {}
unsafe impl PixelData for u64 {}
unsafe impl PixelData for crate::upload::GpuFrameParams {}
unsafe impl PixelData for crate::upload::KilnPrevInstance {}
unsafe impl PixelData for crate::upload::KilnCopy {}
unsafe impl PixelData for crate::upload::GpuPostParams {}
unsafe impl PixelData for crate::upload::GpuNeuralParams {}
unsafe impl PixelData for crate::upload::GpuPixelOut {}
// kiln patch k02: repr(C) records written in place by resident scenes (all-f32 / all-u32 lanes, no padding).
unsafe impl PixelData for f32 {}
unsafe impl PixelData for u32 {}
unsafe impl PixelData for [f32; 4] {}
unsafe impl PixelData for crate::upload::GpuInstance {}
unsafe impl PixelData for crate::upload::GpuVertex {} // kiln patch k90
unsafe impl PixelData for vk::AccelerationStructureInstanceKHR {}
unsafe impl PixelData for crate::upload::GpuLight {}
unsafe impl PixelData for crate::upload::GpuEnvHeader {}
unsafe impl PixelData for crate::upload::GpuMaterial {}
unsafe impl PixelData for crate::upload::GpuTexDesc {} // kiln patch k134
unsafe impl PixelData for crate::upload::KilnDeformParams {}
unsafe impl PixelData for crate::upload::KilnStrandParams {}

impl Buffer {
    fn ptr<T: PixelData>(&self, count: usize) -> *mut T {
        let ptr = self.mapped.expect("host-visible buffer").as_ptr();
        assert!(count <= self.len / size_of::<T>() && ptr.align_offset(align_of::<T>()) == 0);
        ptr.cast()
    }
    pub(crate) fn as_slice<T: PixelData>(&self, count: usize) -> &[T] {
        unsafe { std::slice::from_raw_parts(self.ptr(count), count) }
    }
    /// kiln patch e02: the Vulkan handle.
    pub(crate) fn kiln_raw(&self) -> vk::Buffer {
        self.raw
    }

    pub(crate) fn as_mut_slice<T: PixelData>(&mut self, count: usize) -> &mut [T] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr(count), count) }
    }
    /// kiln patch k02: usable size in bytes.
    pub(crate) fn byte_len(&self) -> usize {
        self.len
    }

    pub(super) fn address(&self) -> u64 {
        unsafe {
            self.ctx
                .raw
                .get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(self.raw))
        }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            if self.mapped.is_some() {
                self.ctx.raw.unmap_memory(self.memory);
            }
            self.ctx.raw.destroy_buffer(self.raw, None);
            self.ctx.raw.free_memory(self.memory, None);
        }
        self.ctx.allocated.set(self.ctx.allocated.get().saturating_sub(self.alloc_size));
    }
}

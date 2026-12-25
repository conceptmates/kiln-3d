use super::buffer::MemoryAccess;
use super::{Buffer, CommandQueue, Context, Device};
use crate::upload::{BlasMeshDesc, GpuVertex, TlasInstanceDesc};
use ash::vk;
use jolteon_ir::Mat4;
use std::rc::Rc;

struct Structure {
    raw: vk::AccelerationStructureKHR,
    backing: Buffer,
}

impl Drop for Structure {
    fn drop(&mut self) {
        unsafe {
            self.backing
                .ctx
                .accel
                .destroy_acceleration_structure(self.raw, None);
        }
    }
}

pub struct AccelerationStructure {
    top: Structure,
    // Traversal through the TLAS still references all BLASes after the build completes.
    // kiln patch k136: `None` = given back while nobody sees its object.
    _bottoms: Vec<Option<Structure>>,
    // kiln patch k02: what per-frame BLAS refits and TLAS rebuilds need (None = one-shot build).
    resident: Option<Resident>,
}

impl AccelerationStructure {
    pub(super) fn handle(&self) -> vk::AccelerationStructureKHR {
        self.top.raw
    }
    pub(super) fn context(&self) -> &Rc<Context> {
        &self.top.backing.ctx
    }
}

impl Device {
    fn build_structure(
        &self,
        queue: &CommandQueue,
        kind: vk::AccelerationStructureTypeKHR,
        geometry: vk::AccelerationStructureGeometryKHR<'_>,
        count: u32,
    ) -> Result<Structure, String> {
        let flags = vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE;
        self.build_structure_ex(queue, kind, geometry, count, flags).map(|(s, _, _)| s)
    }

    /// kiln patch k02: `build_structure` with explicit build flags; also returns the build scratch buffer
    /// and the update-scratch size so resident structures can be rebuilt or refit in place later.
    fn build_structure_ex(
        &self,
        queue: &CommandQueue,
        kind: vk::AccelerationStructureTypeKHR,
        geometry: vk::AccelerationStructureGeometryKHR<'_>,
        count: u32,
        flags: vk::BuildAccelerationStructureFlagsKHR,
    ) -> Result<(Structure, Buffer, u64), String> {
        let geometries = [geometry];
        let info = vk::AccelerationStructureBuildGeometryInfoKHR::default()
            .ty(kind)
            .flags(flags)
            .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
            .geometries(&geometries);
        let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
        unsafe {
            self.0.accel.get_acceleration_structure_build_sizes(
                vk::AccelerationStructureBuildTypeKHR::DEVICE,
                &info,
                &[count],
                &mut sizes,
            );
        }
        let backing = self.allocate(
            usize::try_from(sizes.acceleration_structure_size).map_err(|e| e.to_string())?,
            vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR
                | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
            MemoryAccess::Device,
        )?;
        let create = vk::AccelerationStructureCreateInfoKHR::default()
            .ty(kind)
            .buffer(backing.raw)
            .size(sizes.acceleration_structure_size);
        let raw = unsafe { self.0.accel.create_acceleration_structure(&create, None) }.map_err(super::says)?;
        let structure = Structure { raw, backing };
        let align = self.0.scratch_alignment;
        let scratch_len = sizes
            .build_scratch_size
            .checked_add(align)
            .and_then(|s| usize::try_from(s).ok())
            .ok_or("Vulkan acceleration structure scratch size exceeds address space")?;
        let scratch = self.allocate(
            scratch_len,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
            MemoryAccess::Device,
        )?;
        let info = info
            .dst_acceleration_structure(raw)
            .scratch_data(vk::DeviceOrHostAddressKHR {
                device_address: scratch.address().next_multiple_of(align),
            });
        let ranges = [vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(count)];
        queue.submit(|cmd| {
            unsafe {
                self.0
                    .accel
                    .cmd_build_acceleration_structures(cmd, &[info], &[&ranges]);
                let barrier = vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_WRITE_KHR)
                    .dst_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_READ_KHR);
                self.0.raw.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::ACCELERATION_STRUCTURE_BUILD_KHR,
                    vk::PipelineStageFlags::ACCELERATION_STRUCTURE_BUILD_KHR
                        | vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[barrier],
                    &[],
                    &[],
                );
            }
            Ok(())
        })?;
        Ok((structure, scratch, sizes.update_scratch_size))
    }

    pub(crate) fn build_instanced_acceleration_structure(
        &self,
        queue: &CommandQueue,
        verts: &[GpuVertex],
        indices: &[u32],
        meshes: &[BlasMeshDesc],
        instances: &[TlasInstanceDesc],
    ) -> Result<AccelerationStructure, String> {
        if meshes.is_empty() || instances.is_empty() {
            return Err("Vulkan HW-BVH: empty mesh or instance list".into());
        }
        let input = vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR
            | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        let vbuf = self.initialized(verts, input)?;
        let ibuf = self.initialized(indices, input)?;
        let v_base = vbuf.address();
        let i_base = ibuf.address();

        let mut bottoms = Vec::with_capacity(meshes.len());
        let mut blas_addrs = Vec::with_capacity(meshes.len());
        for m in meshes {
            let tri_count = u32::try_from(m.tri_count).map_err(|_| "too many Vulkan primitives")?;
            let max_vertex =
                u32::try_from(m.vert_count.saturating_sub(1)).map_err(|_| "too many Vulkan vertices")?;
            let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
                .vertex_format(vk::Format::R32G32B32_SFLOAT)
                .vertex_data(vk::DeviceOrHostAddressConstKHR {
                    device_address: v_base + (m.vert_offset * std::mem::size_of::<GpuVertex>()) as u64,
                })
                .vertex_stride(std::mem::size_of::<GpuVertex>() as u64)
                .max_vertex(max_vertex)
                .index_type(vk::IndexType::UINT32)
                .index_data(vk::DeviceOrHostAddressConstKHR {
                    device_address: i_base + (m.tri_offset * 12) as u64,
                });
            let flags = if m.opaque {
                vk::GeometryFlagsKHR::OPAQUE
            } else {
                vk::GeometryFlagsKHR::empty()
            };
            let geometry = vk::AccelerationStructureGeometryKHR::default()
                .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
                .flags(flags)
                .geometry(vk::AccelerationStructureGeometryDataKHR { triangles });
            let blas = self.build_structure(
                queue,
                vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL,
                geometry,
                tri_count,
            )?;
            let addr = unsafe {
                self.0.accel.get_acceleration_structure_device_address(
                    &vk::AccelerationStructureDeviceAddressInfoKHR::default()
                        .acceleration_structure(blas.raw),
                )
            };
            blas_addrs.push(addr);
            bottoms.push(blas);
        }

        let vk_insts: Vec<vk::AccelerationStructureInstanceKHR> = instances
            .iter()
            .enumerate()
            .map(|(idx, inst)| {
                let c = inst.transform.cols;
                let flags = vk::GeometryInstanceFlagsKHR::TRIANGLE_FACING_CULL_DISABLE
                    | if inst.opaque {
                        vk::GeometryInstanceFlagsKHR::FORCE_OPAQUE
                    } else {
                        vk::GeometryInstanceFlagsKHR::FORCE_NO_OPAQUE
                    };
                vk::AccelerationStructureInstanceKHR {
                    transform: vk::TransformMatrixKHR {
                        matrix: [
                            c[0][0], c[1][0], c[2][0], c[3][0],
                            c[0][1], c[1][1], c[2][1], c[3][1],
                            c[0][2], c[1][2], c[2][2], c[3][2],
                        ],
                    },
                    instance_custom_index_and_mask: vk::Packed24_8::new(idx as u32, inst.mask as u8),
                    instance_shader_binding_table_record_offset_and_flags: vk::Packed24_8::new(
                        0,
                        flags.as_raw() as u8,
                    ),
                    acceleration_structure_reference: vk::AccelerationStructureReferenceKHR {
                        device_handle: blas_addrs[inst.blas_index as usize],
                    },
                }
            })
            .collect();
        let inst_buf = self.initialized(&vk_insts, input)?;
        let data = vk::AccelerationStructureGeometryInstancesDataKHR::default().data(
            vk::DeviceOrHostAddressConstKHR {
                device_address: inst_buf.address(),
            },
        );
        let geometry = vk::AccelerationStructureGeometryKHR::default()
            .geometry_type(vk::GeometryTypeKHR::INSTANCES)
            .geometry(vk::AccelerationStructureGeometryDataKHR { instances: data });
        let inst_count = u32::try_from(vk_insts.len()).map_err(|_| "too many Vulkan instances")?;
        let top = self.build_structure(
            queue,
            vk::AccelerationStructureTypeKHR::TOP_LEVEL,
            geometry,
            inst_count,
        )?;
        Ok(AccelerationStructure {
            top,
            _bottoms: bottoms.into_iter().map(Some).collect(),
            resident: None,
        })
    }
}

// ---- kiln patch k02: resident acceleration structures (per-frame BLAS refits + TLAS rebuilds) ----

/// Geometry of one BLAS, kept so it can be refit after its vertices change on the GPU.
struct BlasGeo {
    vertex_addr: u64,
    max_vertex: u32,
    index_addr: u64,
    tri_count: u32,
    opaque: bool,
    allow_update: bool,
    /// kiln patch k90: rebuilt with this many triangles instead of refit.
    live: Option<u32>,
    /// Byte offset of this BLAS's update scratch inside `Resident::blas_scratch`.
    scratch_offset: u64,
}

struct Resident {
    geos: Vec<BlasGeo>,
    blas_scratch: Option<Buffer>,
    instances: Vec<vk::AccelerationStructureInstanceKHR>,
    masks: Vec<u8>,
    inst_buf: Buffer,
    tlas_scratch: Buffer,
    /// kiln patch k90: instances after `instances` in `inst_buf` are written in place; this many are drawn.
    pool: usize,
    pool_live: usize,
    build_scratch: Option<Buffer>,
    dirty: bool,
    /// kiln patch k136: BLASes given back, with the instances that used them.
    dropped: std::collections::HashMap<u32, Vec<usize>>,
    /// kiln patch k187: how much scratch the trees of one turn share (`KILN_TREE_TURN_MB`), in bytes.
    turn: u64,
    /// kiln patch k187: the n-th memory that trees ask for from now on is refused (`KILN_TREE_FAIL=n`, for tests); 0: none.
    fail: u64,
}

/// kiln patch k187: a number from the environment, read when a scene is loaded.
fn knob(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}

/// kiln patch k187: see `Resident::fail`.
fn refused(left: &mut u64) -> Result<(), String> {
    match *left {
        0 => Ok(()),
        1 => {
            *left = 0;
            Err("out of memory for a ray tree (KILN_TREE_FAIL)".into())
        }
        n => {
            *left = n - 1;
            Ok(())
        }
    }
}

fn triangles_geometry(g: &BlasGeo) -> vk::AccelerationStructureGeometryKHR<'static> {
    let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
        .vertex_format(vk::Format::R32G32B32_SFLOAT)
        .vertex_data(vk::DeviceOrHostAddressConstKHR { device_address: g.vertex_addr })
        .vertex_stride(std::mem::size_of::<GpuVertex>() as u64)
        .max_vertex(g.max_vertex)
        .index_type(vk::IndexType::UINT32)
        .index_data(vk::DeviceOrHostAddressConstKHR { device_address: g.index_addr });
    let flags = if g.opaque { vk::GeometryFlagsKHR::OPAQUE } else { vk::GeometryFlagsKHR::empty() };
    vk::AccelerationStructureGeometryKHR::default()
        .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
        .flags(flags)
        .geometry(vk::AccelerationStructureGeometryDataKHR { triangles })
}

fn vk_transform(m: &Mat4) -> vk::TransformMatrixKHR {
    let c = m.cols;
    vk::TransformMatrixKHR {
        matrix: [
            c[0][0], c[1][0], c[2][0], c[3][0],
            c[0][1], c[1][1], c[2][1], c[3][1],
            c[0][2], c[1][2], c[2][2], c[3][2],
        ],
    }
}

fn vk_instance(idx: usize, inst: &TlasInstanceDesc, blas_addr: u64) -> vk::AccelerationStructureInstanceKHR {
    let flags = vk::GeometryInstanceFlagsKHR::TRIANGLE_FACING_CULL_DISABLE
        | if inst.opaque {
            vk::GeometryInstanceFlagsKHR::FORCE_OPAQUE
        } else {
            vk::GeometryInstanceFlagsKHR::FORCE_NO_OPAQUE
        };
    vk::AccelerationStructureInstanceKHR {
        transform: vk_transform(&inst.transform),
        instance_custom_index_and_mask: vk::Packed24_8::new(idx as u32, inst.mask as u8),
        instance_shader_binding_table_record_offset_and_flags: vk::Packed24_8::new(0, flags.as_raw() as u8),
        acceleration_structure_reference: vk::AccelerationStructureReferenceKHR { device_handle: blas_addr },
    }
}

/// kiln patch k90: a TLAS instance record of the mesh-copy pool.
pub(crate) type PoolRecord = vk::AccelerationStructureInstanceKHR;

fn instances_geometry(addr: u64) -> vk::AccelerationStructureGeometryKHR<'static> {
    let data = vk::AccelerationStructureGeometryInstancesDataKHR::default()
        .data(vk::DeviceOrHostAddressConstKHR { device_address: addr });
    vk::AccelerationStructureGeometryKHR::default()
        .geometry_type(vk::GeometryTypeKHR::INSTANCES)
        .geometry(vk::AccelerationStructureGeometryDataKHR { instances: data })
}

impl Device {
    /// kiln patch k02: build the BLASes straight from the resident vertex / index storage buffers (created by
    /// `new_as_input_buffer_from_slice`, so no second copy) and keep everything per-frame refits need.
    /// BLASes with `allow_update` can be refit after their vertices change; the TLAS is rebuilt per update.
    pub(crate) fn build_resident_acceleration_structure(
        &self,
        queue: &CommandQueue,
        verts: &Buffer,
        indices: &Buffer,
        meshes: &[BlasMeshDesc],
        instances: &[TlasInstanceDesc],
    ) -> Result<AccelerationStructure, String> {
        if meshes.is_empty() || instances.is_empty() {
            return Err("Vulkan HW-BVH: empty mesh or instance list".into());
        }
        let v_base = verts.address();
        let i_base = indices.address();
        let align = self.0.scratch_alignment.max(1);
        let mut geos = Vec::with_capacity(meshes.len());
        let mut bottoms = Vec::with_capacity(meshes.len());
        let mut blas_addrs = Vec::with_capacity(meshes.len());
        let mut scratch_total = 0u64;
        for m in meshes {
            let mut g = BlasGeo {
                vertex_addr: v_base + (m.vert_offset * std::mem::size_of::<GpuVertex>()) as u64,
                max_vertex: u32::try_from(m.vert_count.saturating_sub(1)).map_err(|_| "too many Vulkan vertices")?,
                index_addr: i_base + (m.tri_offset * 12) as u64,
                tri_count: u32::try_from(m.tri_count).map_err(|_| "too many Vulkan primitives")?,
                opaque: m.opaque,
                allow_update: m.allow_update,
                live: None,
                scratch_offset: 0,
            };
            let flags = vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE
                | if m.allow_update {
                    vk::BuildAccelerationStructureFlagsKHR::ALLOW_UPDATE
                } else {
                    vk::BuildAccelerationStructureFlagsKHR::empty()
                };
            let (blas, _scratch, update_size) = self.build_structure_ex(
                queue,
                vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL,
                triangles_geometry(&g),
                g.tri_count,
                flags,
            )?;
            if m.allow_update {
                g.scratch_offset = scratch_total;
                scratch_total += update_size.max(1).next_multiple_of(align);
            }
            let addr = unsafe {
                self.0.accel.get_acceleration_structure_device_address(
                    &vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(blas.raw),
                )
            };
            blas_addrs.push(addr);
            bottoms.push(blas);
            geos.push(g);
        }
        let blas_scratch = if scratch_total > 0 {
            Some(self.allocate(
                usize::try_from(scratch_total + align).map_err(|e| e.to_string())?,
                vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
                MemoryAccess::Device,
            )?)
        } else {
            None
        };
        let vk_insts: Vec<vk::AccelerationStructureInstanceKHR> = instances
            .iter()
            .enumerate()
            .map(|(idx, inst)| vk_instance(idx, inst, blas_addrs[inst.blas_index as usize]))
            .collect();
        let input = vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR
            | vk::BufferUsageFlags::STORAGE_BUFFER // kiln patch k91
            | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        let inst_buf = self.initialized(&vk_insts, input)?;
        let inst_count = u32::try_from(vk_insts.len()).map_err(|_| "too many Vulkan instances")?;
        let (top, tlas_scratch, _) = self.build_structure_ex(
            queue,
            vk::AccelerationStructureTypeKHR::TOP_LEVEL,
            instances_geometry(inst_buf.address()),
            inst_count,
            vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE,
        )?;
        let masks = instances.iter().map(|i| i.mask as u8).collect();
        Ok(AccelerationStructure {
            top,
            _bottoms: bottoms.into_iter().map(Some).collect(),
            resident: Some(Resident {
                geos,
                blas_scratch,
                instances: vk_insts,
                masks,
                inst_buf,
                tlas_scratch,
                pool: 0,
                pool_live: 0,
                build_scratch: None,
                dirty: false,
                dropped: Default::default(),
                turn: knob("KILN_TREE_TURN_MB").unwrap_or(256) << 20,
                fail: knob("KILN_TREE_FAIL").unwrap_or(0),
            }),
        })
    }
}

impl AccelerationStructure {
    fn resident_mut(&mut self) -> Result<&mut Resident, String> {
        self.resident.as_mut().ok_or_else(|| "acceleration structure was not built resident".to_string())
    }

    /// kiln patch k02: new object-to-world transform of TLAS instance `idx` (applied by the next refit).
    pub(crate) fn set_instance_transform(&mut self, idx: usize, m: &Mat4) -> Result<(), String> {
        let r = self.resident_mut()?;
        let inst = r.instances.get_mut(idx).ok_or("TLAS instance index out of range")?;
        let to = vk_transform(m);
        r.dirty |= inst.transform.matrix != to.matrix; // kiln patch k142
        inst.transform = to;
        Ok(())
    }

    /// kiln patch k02: show or hide TLAS instance `idx` (hidden = ray mask 0; applied by the next refit).
    pub(crate) fn set_instance_visible(&mut self, idx: usize, visible: bool) -> Result<(), String> {
        let r = self.resident_mut()?;
        let mask = if visible { *r.masks.get(idx).ok_or("TLAS instance index out of range")? } else { 0 };
        let inst = r.instances.get_mut(idx).ok_or("TLAS instance index out of range")?;
        let custom = inst.instance_custom_index_and_mask.low_24();
        r.dirty |= inst.instance_custom_index_and_mask.high_8() != mask; // kiln patch k142
        inst.instance_custom_index_and_mask = vk::Packed24_8::new(custom, mask);
        Ok(())
    }

    /// kiln patch k02: whether the next `encode_refit` has TLAS work even without BLAS refits.
    pub(crate) fn needs_tlas_rebuild(&self) -> bool {
        self.resident.as_ref().is_some_and(|r| r.dirty)
    }

    /// kiln patch k90: the last `n` instances become a pool, written in place with [`Self::pool_mut`].
    pub(crate) fn make_pool(&mut self, n: usize) -> Result<(), String> {
        let r = self.resident_mut()?;
        let fixed = r.instances.len().checked_sub(n).ok_or("pool larger than the TLAS")?;
        r.instances.truncate(fixed);
        r.instances.shrink_to_fit();
        r.pool = n;
        r.dirty = true;
        Ok(())
    }

    /// kiln patch k90: the records of `protos` (as uploaded, visible) and the first `live` slots of the pool.
    pub(crate) fn pool_protos(&mut self, protos: &[usize], live: usize) -> Result<Vec<PoolRecord>, String> {
        let r = self.resident_mut()?;
        if live > r.pool {
            return Err(format!("{live} mesh copies do not fit {} slots", r.pool));
        }
        let mut recs = Vec::with_capacity(protos.len());
        for &t in protos {
            let mut rec = *r.instances.get(t).ok_or("TLAS instance index out of range")?;
            rec.instance_custom_index_and_mask = vk::Packed24_8::new(0, r.masks[t]);
            recs.push(rec);
        }
        (r.pool_live, r.dirty) = (live, true);
        Ok(recs)
    }

    /// kiln patch k91: the instance records, for a kernel that moves the pool, and the first of its slots.
    pub(crate) fn pool_records(&mut self) -> Result<(&Buffer, usize), String> {
        let r = self.resident_mut()?;
        r.dirty = true;
        Ok((&r.inst_buf, r.instances.len()))
    }

    /// kiln patch k136: the next `commit` has work.
    pub(crate) fn touch(&mut self) {
        self.resident.iter_mut().for_each(|r| r.dirty = true);
    }

    /// kiln patch k136: give the memory of BLAS `b` back; its instances, all hidden, point at nothing until
    /// [`Self::restore_blas`]. False (and nothing done) for one so small that it is not worth it. No GPU work may be in flight.
    pub(crate) fn drop_blas(&mut self, b: u32) -> Result<bool, String> {
        const WORTH: usize = 4 << 20;
        let ctx = self.top.backing.ctx.clone();
        let slot = self._bottoms.get_mut(b as usize).ok_or("BLAS index out of range")?;
        let Some(s) = slot.take_if(|s| s.backing.byte_len() >= WORTH) else { return Ok(false) };
        // SAFETY: `s` is alive until the end of this function.
        let address = unsafe { ctx.accel.get_acceleration_structure_device_address(&vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(s.raw)) };
        let r = self.resident_mut()?;
        let mut users = Vec::new();
        for (i, inst) in r.instances.iter_mut().enumerate() {
            // SAFETY: Kiln fills this union with device addresses only.
            if unsafe { inst.acceleration_structure_reference.device_handle } == address {
                inst.acceleration_structure_reference = vk::AccelerationStructureReferenceKHR { device_handle: 0 };
                users.push(i);
            }
        }
        r.dropped.insert(b, users);
        r.dirty = true;
        Ok(true)
    }

    /// kiln patch k136: memory for a BLAS given back by [`Self::drop_blas`]; the next `encode_refit` must build it anew.
    pub(crate) fn restore_blas(&mut self, b: u32) -> Result<(), String> {
        let ctx = self.top.backing.ctx.clone();
        let r = self.resident_mut()?;
        // kiln patch k187: it stays noted until it has memory again, or a full card would leave the scene without it for good
        let Some(users) = r.dropped.get(&b).cloned() else { return Ok(()) };
        refused(&mut r.fail)?;
        let g = [triangles_geometry(&r.geos[b as usize])];
        let info = vk::AccelerationStructureBuildGeometryInfoKHR::default()
            .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)
            .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE | vk::BuildAccelerationStructureFlagsKHR::ALLOW_UPDATE)
            .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
            .geometries(&g);
        let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
        let kind = vk::AccelerationStructureBuildTypeKHR::DEVICE;
        // SAFETY: plain size query on this live device.
        unsafe { ctx.accel.get_acceleration_structure_build_sizes(kind, &info, &[r.geos[b as usize].tri_count], &mut sizes) };
        let backing = Device(ctx.clone()).allocate(
            usize::try_from(sizes.acceleration_structure_size).map_err(|e| e.to_string())?,
            vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
            MemoryAccess::Device,
        )?;
        let create = vk::AccelerationStructureCreateInfoKHR::default()
            .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)
            .buffer(backing.raw)
            .size(sizes.acceleration_structure_size);
        // SAFETY: `backing` has the size asked for and lives as long as the structure.
        let raw = unsafe { ctx.accel.create_acceleration_structure(&create, None) }.map_err(super::says)?;
        let s = Structure { raw, backing };
        // SAFETY: just made on this device.
        let device_handle = unsafe { ctx.accel.get_acceleration_structure_device_address(&vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(s.raw)) };
        for i in users {
            r.instances[i].acceleration_structure_reference = vk::AccelerationStructureReferenceKHR { device_handle };
        }
        r.dirty = true;
        r.dropped.remove(&b);
        self._bottoms[b as usize] = Some(s);
        Ok(())
    }

    /// kiln patch k90: build BLAS `b` anew from its first `tris` triangles whenever it is updated.
    pub(crate) fn set_blas_triangles(&mut self, b: u32, tris: u32) -> Result<(), String> {
        let g = self.resident_mut()?.geos.get_mut(b as usize).ok_or("BLAS index out of range")?;
        g.live = Some(tris.min(g.tri_count));
        Ok(())
    }

    /// kiln patch k187: the memory in which trees were built goes back once they are there, when it is much; not that of trees that are
    /// built at every frame (k90).
    pub(super) fn give_back_scratch(&mut self) {
        if let Ok(r) = self.resident_mut() {
            if r.build_scratch.as_ref().is_some_and(|s| s.byte_len() > 32 << 20) && r.geos.iter().all(|g| g.live.is_none()) {
                r.build_scratch = None;
            }
        }
    }

    /// kiln patch k02: record refits of the `refit` BLASes (their vertices were rewritten earlier in `cmd`)
    /// and a rebuild of the TLAS from the current instance transforms. The caller submits and waits.
    pub(super) fn encode_refit(&mut self, cmd: vk::CommandBuffer, refit: &[u32], anew: &[u32], mark: (vk::QueryPool, u32)) -> Result<(), String> {
        let ctx = self.top.backing.ctx.clone();
        let top_raw = self.top.raw;
        let bottoms: Vec<vk::AccelerationStructureKHR> = refit
            .iter()
            .map(|&b| self._bottoms.get(b as usize).and_then(|s| s.as_ref()).map(|s| s.raw).ok_or("no such BLAS"))
            .collect::<Result<_, _>>()?;
        let align = ctx.scratch_alignment.max(1);
        let r = self.resident_mut()?;
        let dev = &ctx.raw;
        if !refit.is_empty() {
            let scratch = r.blas_scratch.as_ref().ok_or("no BLAS was built with ALLOW_UPDATE")?;
            let base = scratch.address().next_multiple_of(align);
            let mut geoms = Vec::with_capacity(refit.len());
            for &b in refit {
                let g = &r.geos[b as usize];
                if !g.allow_update {
                    return Err(format!("BLAS {b} was not built with ALLOW_UPDATE"));
                }
                geoms.push([triangles_geometry(g)]);
            }
            // kiln patch k126: `anew`: a refit keeps the tree of the pose it was built in, see pose.rs
            let builds = |b: u32, g: &BlasGeo| anew.contains(&b) || g.live.is_some();
            // kiln patch k90: scratch of the BLASes built anew. kiln patch k187: in turns that share it once it would be much
            let mut built = vec![(0usize, 0u64); refit.len()];
            let (mut turns, mut end, mut total) = (0, 0, 0u64);
            for ((&b, g), at) in refit.iter().zip(&geoms).zip(&mut built) {
                if !builds(b, &r.geos[b as usize]) {
                    continue;
                }
                let info = vk::AccelerationStructureBuildGeometryInfoKHR::default()
                    .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)
                    .flags(
                        vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE
                            | vk::BuildAccelerationStructureFlagsKHR::ALLOW_UPDATE,
                    )
                    .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
                    .geometries(g);
                let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
                // SAFETY: plain size query on this live device.
                unsafe {
                    ctx.accel.get_acceleration_structure_build_sizes(
                        vk::AccelerationStructureBuildTypeKHR::DEVICE,
                        &info,
                        &[r.geos[b as usize].tri_count],
                        &mut sizes,
                    );
                }
                let size = sizes.build_scratch_size.next_multiple_of(align);
                if end > 0 && end + size > r.turn {
                    (turns, end) = (turns + 1, 0);
                }
                *at = (turns, end);
                end += size;
                total = total.max(end);
            }
            if total > 0 && r.build_scratch.as_ref().is_none_or(|s| (s.byte_len() as u64) < total + align) {
                refused(&mut r.fail)?;
                r.build_scratch = Some(Device(ctx.clone()).allocate(
                    usize::try_from(total + align).map_err(|e| e.to_string())?,
                    vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS,
                    MemoryAccess::Device,
                )?);
            }
            let build_base = r.build_scratch.as_ref().map_or(0, |s| s.address().next_multiple_of(align));
            let infos: Vec<_> = refit
                .iter()
                .zip(&geoms)
                .zip(&bottoms)
                .zip(&built)
                .map(|(((&b, g), &raw), &(_, at))| {
                    let geo = &r.geos[b as usize];
                    let (mode, src, scratch) = if builds(b, geo) {
                        (vk::BuildAccelerationStructureModeKHR::BUILD, vk::AccelerationStructureKHR::null(), build_base + at)
                    } else {
                        (vk::BuildAccelerationStructureModeKHR::UPDATE, raw, base + geo.scratch_offset)
                    };
                    vk::AccelerationStructureBuildGeometryInfoKHR::default()
                        .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)
                        .flags(
                            vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE
                                | vk::BuildAccelerationStructureFlagsKHR::ALLOW_UPDATE,
                        )
                        .mode(mode)
                        .src_acceleration_structure(src)
                        .dst_acceleration_structure(raw)
                        .geometries(g)
                        .scratch_data(vk::DeviceOrHostAddressKHR { device_address: scratch })
                })
                .collect();
            let ranges: Vec<[vk::AccelerationStructureBuildRangeInfoKHR; 1]> = refit
                .iter()
                .map(|&b| [vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count({
                    let g = &r.geos[b as usize];
                    g.live.unwrap_or(g.tri_count)
                })])
                .collect();
            let range_refs: Vec<&[vk::AccelerationStructureBuildRangeInfoKHR]> = ranges.iter().map(|x| &x[..]).collect();
            // SAFETY: every handle and device address belongs to this live device; the command buffer is recording.
            unsafe {
                let pre = [vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::ACCELERATION_STRUCTURE_READ_KHR)];
                dev.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::ACCELERATION_STRUCTURE_BUILD_KHR,
                    vk::DependencyFlags::empty(),
                    &pre,
                    &[],
                    &[],
                );
                for turn in 0..=turns {
                    let mine = || (0..refit.len()).filter(|&i| built[i].0 == turn);
                    if turn > 0 {
                        let again = [vk::MemoryBarrier::default()
                            .src_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_WRITE_KHR)
                            .dst_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_READ_KHR | vk::AccessFlags::ACCELERATION_STRUCTURE_WRITE_KHR)];
                        let at = vk::PipelineStageFlags::ACCELERATION_STRUCTURE_BUILD_KHR;
                        dev.cmd_pipeline_barrier(cmd, at, at, vk::DependencyFlags::empty(), &again, &[], &[]);
                    }
                    let (i, n): (Vec<_>, Vec<_>) = mine().map(|i| (infos[i], range_refs[i])).unzip();
                    ctx.accel.cmd_build_acceleration_structures(cmd, &i, &n);
                }
                let post = [vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_WRITE_KHR)
                    .dst_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_READ_KHR)];
                dev.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::ACCELERATION_STRUCTURE_BUILD_KHR,
                    vk::PipelineStageFlags::ACCELERATION_STRUCTURE_BUILD_KHR,
                    vk::DependencyFlags::empty(),
                    &post,
                    &[],
                    &[],
                );
            }
        }
        // SAFETY: kiln patch k95: the command buffer is recording and the query was reset at its start.
        unsafe { dev.cmd_write_timestamp(cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, mark.0, mark.1) };
        if refit.is_empty() && !r.dirty {
            return Ok(());
        }
        let n = r.instances.len();
        let bytes = n * std::mem::size_of::<vk::AccelerationStructureInstanceKHR>();
        // SAFETY: AccelerationStructureInstanceKHR is a repr(C) Vulkan record of plain integers / floats; the bytes
        // go verbatim into the host-visible instance buffer the TLAS build reads (no GPU work is in flight).
        let src = unsafe { std::slice::from_raw_parts(r.instances.as_ptr().cast::<u8>(), bytes) };
        r.inst_buf.as_mut_slice::<u8>(bytes).copy_from_slice(src);
        let geometry = [instances_geometry(r.inst_buf.address())];
        let info = vk::AccelerationStructureBuildGeometryInfoKHR::default()
            .ty(vk::AccelerationStructureTypeKHR::TOP_LEVEL)
            .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE)
            .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
            .dst_acceleration_structure(top_raw)
            .geometries(&geometry)
            .scratch_data(vk::DeviceOrHostAddressKHR {
                device_address: r.tlas_scratch.address().next_multiple_of(align),
            });
        let ranges = [vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count((n + r.pool_live) as u32)];
        // SAFETY: as above; the TLAS was sized for every instance, pool included.
        unsafe {
            let pre = [vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::HOST_WRITE)
                .dst_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_READ_KHR | vk::AccessFlags::SHADER_READ)];
            dev.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::HOST,
                vk::PipelineStageFlags::ACCELERATION_STRUCTURE_BUILD_KHR,
                vk::DependencyFlags::empty(),
                &pre,
                &[],
                &[],
            );
            ctx.accel.cmd_build_acceleration_structures(cmd, &[info], &[&ranges]);
            let post = [vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_WRITE_KHR)
                .dst_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_READ_KHR)];
            dev.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::ACCELERATION_STRUCTURE_BUILD_KHR,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &post,
                &[],
                &[],
            );
        }
        r.dirty = false;
        Ok(())
    }
}

//! kiln patch k02: resident scenes for Kiln (Vulkan and Metal, through the backend aliases in `imp`).
//!
//! The scene is uploaded once. Per frame only instance transforms, visibility, lights, materials, joint
//! matrices and morph weights change; deformed meshes are skinned / morphed on the GPU
//! (`kernel_kiln_deform`) and their BLASes refit in the same submission that rebuilds the TLAS.

use super::{GpuContext, GpuUploadedScene};
use crate::upload::{
    pack_scene_non_geometry_only, pack_unique_meshes_into, plan_instanced_scene_dyn, set_gpu_instance_transform,
    GpuInstance, GpuLight, GpuMaterial, GpuVertex, KilnDeformParams,
};
use super::{Arg, Buffer, ComputePipeline};
use jolteon_cpu::env::BakedEnv;
use jolteon_ir::{Mat4, Scene};

/// One deformable (skinned and/or morphed) object of a resident scene.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DeformMesh {
    /// Scene object index; it must have been marked `deform` at upload.
    pub object: usize,
    /// First vertex of this mesh in [`DeformInput::rest`], `joints` and `weights` (vertex units).
    pub rest_offset: u32,
    /// First joint matrix of this mesh's skin in the joint matrix array.
    pub joint_base: u32,
    /// Apply linear blend skinning (otherwise morph targets only, in mesh space).
    pub skinned: bool,
    /// Number of morph targets.
    pub morph_targets: u32,
    /// First weight of this mesh in the morph weight array.
    pub morph_weight_base: u32,
    /// First delta of this mesh in [`DeformInput::morph_deltas`], in target-vertex units
    /// (target `t`, vertex `v` is at `base + t * vertex_count + v`).
    pub morph_delta_base: u32,
}

/// Static inputs of GPU deformation, concatenated over all deformable meshes.
#[derive(Clone, Copy, Debug)]
pub struct DeformInput<'a> {
    pub meshes: &'a [DeformMesh],
    /// 3 per vertex: rest position (xyz), normal (xyz), tangent (xyzw), in the mesh's bind space.
    pub rest: &'a [[f32; 4]],
    /// 2 per vertex: up to 8 joint indices relative to the mesh's `joint_base`.
    pub joints: &'a [[u32; 4]],
    /// 2 per vertex: the matching weights (0 = unused slot).
    pub weights: &'a [[f32; 4]],
    /// 3 per target-vertex: position, normal and tangent deltas.
    pub morph_deltas: &'a [[f32; 4]],
    /// Joint matrices over all skins (each is 3 rows of a 3x4 matrix).
    pub joint_count: usize,
    /// Morph weights over all meshes.
    pub morph_weight_count: usize,
}

struct DeformSlot {
    blas: u32,
    params: Buffer,
    vert_count: u32,
}

struct DeformBatch {
    slots: Vec<DeformSlot>,
    rest: Buffer,
    joints: Buffer,
    weights: Buffer,
    morph_deltas: Buffer,
    joint_mats: Buffer,
    joint_count: usize,
    morph_weights: Buffer,
    morph_weight_count: usize,
    pso: ComputePipeline,
}

/// Threads per dispatch row of `kernel_kiln_deform` (it runs 8x8 groups over a `DEFORM_ROW`-wide grid).
const DEFORM_ROW: u32 = 1024;

/// A scene uploaded once and updated in place every frame.
pub struct ResidentScene {
    gpu: GpuUploadedScene,
    obj_tlas: Vec<u32>,
    obj_blas: Vec<u32>,
    inst_flags: Vec<u32>,
    blas_verts: Vec<(u32, u32)>,
    gpu_instance_count: usize,
    deform: Option<DeformBatch>,
    pending_deform: bool,
    upload_bytes: usize,
}

impl GpuContext {
    /// kiln patch k04: `(current, peak)` bytes of device memory held through this context.
    pub fn memory_stats(&self) -> (u64, u64) {
        self.device.memory_stats()
    }

    /// kiln patch k04: restart peak tracking from the current allocation.
    pub fn reset_memory_peak(&self) {
        self.device.reset_peak();
    }
}

impl ResidentScene {
    /// Upload `scene` once. `dynamic[oi]` objects keep their own TLAS instance so their transform and
    /// visibility can change per frame; `deform[oi]` objects also get a private refittable BLAS.
    pub fn upload(
        ctx: &GpuContext,
        scene: &Scene,
        env: &BakedEnv,
        include_hulls: bool,
        lod_level: u8,
        dynamic: &[bool],
        deform: &[bool],
    ) -> Result<Self, String> {
        let plan = plan_instanced_scene_dyn(scene, include_hulls, lod_level, dynamic, deform);
        if plan.total_tris == 0 || plan.total_verts == 0 || plan.tlas_instances.is_empty() {
            return Err("GPU HW-BVH: empty scene geometry".into());
        }
        let mut v_vec = vec![GpuVertex::default(); plan.total_verts];
        let mut i_vec = vec![0u32; plan.total_tris * 3];
        let mut m_vec = vec![0u32; plan.total_tris];
        pack_unique_meshes_into(scene, &plan, &mut v_vec, &mut i_vec, &mut m_vec);
        let verts = ctx.device.new_as_input_buffer_from_slice(&v_vec)?;
        let tri_indices = ctx.device.new_as_input_buffer_from_slice(&i_vec)?;
        let accel = ctx.device.build_resident_acceleration_structure(
            &ctx.queue,
            &verts,
            &tri_indices,
            &plan.meshes,
            &plan.tlas_instances,
        )?;
        let tri_mats = ctx.device.new_buffer_from_slice(&m_vec)?;
        let instances = ctx.device.new_buffer_from_slice(&plan.gpu_instances)?;
        let packed = pack_scene_non_geometry_only(scene, env, plan.has_transmissive, plan.has_alpha_mask);
        let upload_bytes = std::mem::size_of_val(v_vec.as_slice())
            + std::mem::size_of_val(i_vec.as_slice())
            + std::mem::size_of_val(m_vec.as_slice())
            + std::mem::size_of_val(plan.gpu_instances.as_slice())
            + packed.tex_pixels.len()
            + std::mem::size_of_val(packed.env_pixels.as_slice())
            + std::mem::size_of_val(packed.materials.as_slice())
            + std::mem::size_of_val(packed.lights.as_slice());
        let gpu = GpuUploadedScene::upload_non_geometry(ctx, scene, accel, verts, tri_indices, tri_mats, instances, packed)?;
        let obj_blas = plan
            .obj_tlas
            .iter()
            .map(|&t| if t == u32::MAX { u32::MAX } else { plan.gpu_instances[t as usize].meta[2] })
            .collect();
        let inst_flags = plan
            .obj_tlas
            .iter()
            .map(|&t| if t == u32::MAX { 0 } else { plan.gpu_instances[t as usize].meta[1] })
            .collect();
        let blas_verts = plan.meshes.iter().map(|m| (m.vert_offset as u32, m.vert_count as u32)).collect();
        Ok(Self {
            gpu,
            obj_tlas: plan.obj_tlas,
            obj_blas,
            inst_flags,
            blas_verts,
            gpu_instance_count: plan.gpu_instances.len(),
            deform: None,
            pending_deform: false,
            upload_bytes,
        })
    }

    /// The uploaded buffers, for render steps.
    pub fn gpu(&self) -> &GpuUploadedScene {
        &self.gpu
    }

    /// Bytes copied to the GPU by [`ResidentScene::upload`] (geometry, textures, environment, materials, lights).
    pub fn upload_bytes(&self) -> usize {
        self.upload_bytes
    }

    /// Whether object `oi` has its own TLAS instance (can move, hide or deform per frame).
    pub fn is_dynamic(&self, oi: usize) -> bool {
        self.obj_tlas.get(oi).is_some_and(|&t| t != u32::MAX)
    }

    fn tlas_of(&self, oi: usize) -> Result<usize, String> {
        match self.obj_tlas.get(oi) {
            Some(&t) if t != u32::MAX => Ok(t as usize),
            Some(_) => Err(format!("object {oi} is static (coalesced at upload); mark it dynamic")),
            None => Err(format!("object {oi} does not exist")),
        }
    }

    /// New object-to-world transform (Z-up world) for dynamic object `oi`; applied by [`ResidentScene::commit`].
    pub fn set_object_transform(&mut self, oi: usize, m: &Mat4) -> Result<(), String> {
        let t = self.tlas_of(oi)?;
        let n = self.gpu_instance_count;
        set_gpu_instance_transform(&mut self.gpu.instances.as_mut_slice::<GpuInstance>(n)[t], m);
        self.gpu.accel.set_instance_transform(t, m)
    }

    /// Show or hide dynamic object `oi`; applied by [`ResidentScene::commit`].
    pub fn set_object_visible(&mut self, oi: usize, visible: bool) -> Result<(), String> {
        let t = self.tlas_of(oi)?;
        self.gpu.accel.set_instance_visible(t, visible)
    }

    /// Overwrite the packed lights in place (same count and kinds as at upload).
    pub fn write_lights(&mut self, lights: &[GpuLight]) -> Result<(), String> {
        if lights.len() != self.gpu.num_lights as usize {
            return Err(format!("light count changed ({} -> {}); reload the scene", self.gpu.num_lights, lights.len()));
        }
        self.gpu.lights.as_mut_slice::<GpuLight>(lights.len()).copy_from_slice(lights);
        Ok(())
    }

    /// Overwrite the packed materials in place (same count as at upload; alpha / transmission flags must not flip).
    pub fn write_materials(&mut self, materials: &[GpuMaterial]) -> Result<(), String> {
        let cap = self.gpu.materials.byte_len() / std::mem::size_of::<GpuMaterial>();
        if materials.len() > cap {
            return Err(format!("material count grew ({cap} -> {}); reload the scene", materials.len()));
        }
        self.gpu.materials.as_mut_slice::<GpuMaterial>(materials.len()).copy_from_slice(materials);
        Ok(())
    }

    /// Upload the static deformation inputs (rest pose, joints, weights, morph deltas) once.
    pub fn attach_deform(&mut self, ctx: &GpuContext, input: &DeformInput<'_>) -> Result<(), String> {
        let n_rest = input.rest.len() / 3;
        if input.joints.len() != n_rest * 2 || input.weights.len() != n_rest * 2 {
            return Err("deform input: joints / weights must hold 2 entries per rest vertex".into());
        }
        let mut slots = Vec::with_capacity(input.meshes.len());
        for m in input.meshes {
            self.tlas_of(m.object)?;
            let blas = self.obj_blas[m.object];
            let (dst, count) = *self.blas_verts.get(blas as usize).ok_or("deform: object has no BLAS")?;
            if m.rest_offset as usize + count as usize > n_rest {
                return Err(format!("deform: object {} rest range exceeds the rest buffer", m.object));
            }
            let deltas_end = m.morph_delta_base as usize + m.morph_targets as usize * count as usize;
            if m.morph_targets > 0 && deltas_end * 3 > input.morph_deltas.len() {
                return Err(format!("deform: object {} morph deltas exceed the delta buffer", m.object));
            }
            if (m.morph_weight_base + m.morph_targets) as usize > input.morph_weight_count {
                return Err(format!("deform: object {} morph weights exceed the weight count", m.object));
            }
            let flags = self.inst_flags[m.object];
            let params = KilnDeformParams {
                counts: [count, dst, m.rest_offset, m.joint_base],
                morph_flags: [
                    m.morph_targets,
                    m.morph_weight_base,
                    m.morph_delta_base,
                    u32::from(m.skinned) | ((flags & 1) << 1) | ((flags & 2) << 1),
                ],
                dispatch: [DEFORM_ROW, 0, 0, 0],
                _pad: [0; 4],
            };
            slots.push(DeformSlot { blas, params: ctx.device.new_buffer_from_slice(&[params])?, vert_count: count });
        }
        let pso = ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_deform")?;
        self.deform = Some(DeformBatch {
            slots,
            rest: ctx.device.new_buffer_from_slice(input.rest)?,
            joints: ctx.device.new_buffer_from_slice(input.joints)?,
            weights: ctx.device.new_buffer_from_slice(input.weights)?,
            morph_deltas: ctx.device.new_buffer_from_slice(input.morph_deltas)?,
            joint_mats: ctx.device.new_buffer_empty(input.joint_count.max(1) * 48)?,
            joint_count: input.joint_count,
            morph_weights: ctx.device.new_buffer_empty(input.morph_weight_count.max(1) * 4)?,
            morph_weight_count: input.morph_weight_count,
            pso,
        });
        self.pending_deform = true;
        Ok(())
    }

    /// Joint matrices for every skin (3 rows of each 3x4 skinning matrix); applied by [`ResidentScene::commit`].
    pub fn write_joint_matrices(&mut self, rows: &[[f32; 4]]) -> Result<(), String> {
        let d = self.deform.as_mut().ok_or("no deformation attached")?;
        if rows.len() != d.joint_count * 3 {
            return Err(format!("expected {} joint rows, got {}", d.joint_count * 3, rows.len()));
        }
        if !rows.is_empty() {
            d.joint_mats.as_mut_slice::<[f32; 4]>(rows.len()).copy_from_slice(rows);
        }
        self.pending_deform = true;
        Ok(())
    }

    /// Morph weights for every deformable mesh; applied by [`ResidentScene::commit`].
    pub fn write_morph_weights(&mut self, weights: &[f32]) -> Result<(), String> {
        let d = self.deform.as_mut().ok_or("no deformation attached")?;
        if weights.len() != d.morph_weight_count {
            return Err(format!("expected {} morph weights, got {}", d.morph_weight_count, weights.len()));
        }
        if !weights.is_empty() {
            d.morph_weights.as_mut_slice::<f32>(weights.len()).copy_from_slice(weights);
        }
        self.pending_deform = true;
        Ok(())
    }

    /// Whether the next [`ResidentScene::commit`] has GPU work.
    pub fn has_pending(&self) -> bool {
        (self.pending_deform && self.deform.is_some()) || self.gpu.accel.needs_tlas_rebuild()
    }

    /// Apply pending updates in one submission: GPU deformation, BLAS refits, TLAS rebuild.
    /// Returns whether any GPU work ran.
    pub fn commit(&mut self, ctx: &GpuContext) -> Result<bool, String> {
        if !self.has_pending() {
            return Ok(false);
        }
        let GpuUploadedScene { verts, accel, .. } = &mut self.gpu;
        let verts: &Buffer = verts;
        let mut refit = Vec::new();
        let mut arg_sets: Vec<[Arg<'_>; 8]> = Vec::new();
        let mut dims: Vec<(usize, usize)> = Vec::new();
        let pso = match (&self.deform, self.pending_deform) {
            (Some(d), true) => {
                for s in &d.slots {
                    arg_sets.push([
                        Arg::Buffer(&s.params),
                        Arg::Buffer(verts),
                        Arg::Buffer(&d.rest),
                        Arg::Buffer(&d.joints),
                        Arg::Buffer(&d.weights),
                        Arg::Buffer(&d.joint_mats),
                        Arg::Buffer(&d.morph_weights),
                        Arg::Buffer(&d.morph_deltas),
                    ]);
                    dims.push((DEFORM_ROW as usize, s.vert_count.div_ceil(DEFORM_ROW).max(1) as usize));
                    refit.push(s.blas);
                }
                Some(&d.pso)
            }
            _ => None,
        };
        let passes: Vec<(&ComputePipeline, &[Arg<'_>], usize, usize)> = match pso {
            Some(p) => arg_sets.iter().zip(&dims).map(|(a, &(w, h))| (p, a.as_slice(), w, h)).collect(),
            None => Vec::new(),
        };
        ctx.queue.update_resident_sync(&passes, accel, &refit)?;
        self.pending_deform = false;
        Ok(true)
    }
}

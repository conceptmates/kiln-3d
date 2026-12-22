//! kiln patch k02: resident scenes for Kiln (Vulkan and Metal, through the backend aliases in `imp`).
//!
//! The scene is uploaded once. Per frame only instance transforms, visibility, lights, materials, joint
//! matrices and morph weights change; deformed meshes are skinned / morphed on the GPU
//! (`kernel_kiln_deform`) and their BLASes refit in the same submission that rebuilds the TLAS.

use super::{GpuContext, GpuUploadedScene};
use crate::flags::inst;
use crate::upload::{
    pack_scene_non_geometry_only, pack_unique_meshes_into, plan_instanced_scene_dyn, set_gpu_instance_transform,
    GpuInstance, GpuLight, GpuMaterial, GpuVertex, KilnCopy, KilnDeformParams, KilnMover, KilnPrevInstance,
    TlasInstanceDesc,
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
    tlas: u32,
    dst: u32,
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
    /// kiln patch k90: first pool slot in the instance buffer, slots, and BLASes to build anew.
    pool_base: usize,
    pool: usize,
    rebuild: Vec<u32>,
    /// kiln patch k81: the pose before the last one (fast motion blur).
    prev: Option<PrevPose>,
    /// kiln patch k91: quads of particles (instance, first vertex, vertices), what moves within the shutter, and where
    /// in the shutter (-1..1) it stands.
    quads: Vec<[u32; 3]>,
    movers: Vec<Mover>,
    move_pso: Option<(ComputePipeline, Buffer)>,
    /// kiln patch k94: the kernel that makes the records of the mesh copies, and what the CPU writes for it.
    copies: Option<(ComputePipeline, Buffer)>,
    moved_to: f32,
}

/// kiln patch k91: particles that move within the shutter ([`ResidentScene::set_quad_steps`]).
struct Mover {
    p: KilnMover,
    steps: Buffer,
    /// Quads: their BLAS.
    blas: Option<u32>,
}

/// kiln patch k90: one copy of an uploaded object, for [`ResidentScene::write_copies`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeshCopy {
    /// Index into the `protos` list, or [`MeshCopy::NONE`].
    pub proto: u32,
    /// Object-to-world, three rows.
    pub mat: [[f32; 4]; 3],
    /// Colour (RGB9E5), and opacity (unorm16) | glow (half) << 16.
    pub rgb: u32,
    pub look: u32,
}

impl MeshCopy {
    /// kiln patch k91: a slot that draws nothing.
    pub const NONE: u32 = u32::MAX;
}

/// kiln patch k81: buffers of [`ResidentScene::remember_pose`]; the matching GPU copies live in `GpuUploadedScene`.
struct PrevPose {
    save: ComputePipeline,
    /// Per deform slot: count, first vertex, first saved position.
    params: Vec<Buffer>,
    pending: bool,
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
        Self::upload_with_pool(ctx, scene, env, include_hulls, lod_level, dynamic, deform, 0)
    }

    /// kiln patch k90: [`ResidentScene::upload`] with room for `pool` mesh copies ([`ResidentScene::write_copies`]).
    #[allow(clippy::too_many_arguments)]
    pub fn upload_with_pool(
        ctx: &GpuContext,
        scene: &Scene,
        env: &BakedEnv,
        include_hulls: bool,
        lod_level: u8,
        dynamic: &[bool],
        deform: &[bool],
        pool: usize,
    ) -> Result<Self, String> {
        let mut plan = plan_instanced_scene_dyn(scene, include_hulls, lod_level, dynamic, deform);
        if plan.total_tris == 0 || plan.total_verts == 0 || plan.tlas_instances.is_empty() {
            return Err("GPU HW-BVH: empty scene geometry".into());
        }
        let pool_base = plan.gpu_instances.len();
        if pool > 0 {
            // instance k of the TLAS reads record k: the records after the objects get instances no ray sees
            let hidden = TlasInstanceDesc { transform: Mat4::IDENTITY, blas_index: 0, mask: 0, opaque: true };
            plan.tlas_instances.resize(pool_base + pool, hidden);
            plan.gpu_instances.resize(pool_base + pool, GpuInstance::default());
        }
        let mut v_vec = vec![GpuVertex::default(); plan.total_verts];
        let mut i_vec = vec![0u32; plan.total_tris * 3];
        let mut m_vec = vec![0u32; plan.total_tris];
        pack_unique_meshes_into(scene, &plan, &mut v_vec, &mut i_vec, &mut m_vec);
        let verts = ctx.device.new_as_input_buffer_from_slice(&v_vec)?;
        let tri_indices = ctx.device.new_as_input_buffer_from_slice(&i_vec)?;
        let mut accel = ctx.device.build_resident_acceleration_structure(
            &ctx.queue,
            &verts,
            &tri_indices,
            &plan.meshes,
            &plan.tlas_instances,
        )?;
        if pool > 0 {
            accel.make_pool(pool)?;
        }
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
            pool_base,
            pool,
            rebuild: vec![],
            prev: None,
            quads: vec![],
            movers: vec![],
            move_pso: None,
            copies: None,
            moved_to: 0.0,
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

    /// kiln patch k93: overwrite the ray table of a custom camera (same size as at upload).
    pub fn write_kiln_rays(&mut self, t: &jolteon_ir::KilnRays) -> Result<(), String> {
        if std::mem::size_of_val(&t.rays[..]) > self.gpu.tex_pixels.byte_len() {
            return Err("the scene was uploaded without this ray table; reload it".into());
        }
        self.gpu.tex_pixels.as_mut_slice::<[f32; 4]>(2 * t.rays.len()).copy_from_slice(t.rays.as_flattened());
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
            let tlas = self.obj_tlas[m.object];
            slots.push(DeformSlot { blas, params: ctx.device.new_buffer_from_slice(&[params])?, vert_count: count, tlas, dst });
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
        self.prev = None;
        Ok(())
    }

    /// kiln patch k81: keep the present pose (instance transforms, deformed vertex positions) as the previous one for the
    /// next [`ResidentScene::commit`]: the fast motion blur reads the motion between the two.
    pub fn remember_pose(&mut self, ctx: &GpuContext) -> Result<(), String> {
        let n = self.gpu_instance_count;
        if self.prev.is_none() {
            let save = ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_mb_save")?;
            let mut rows = vec![KilnPrevInstance::default(); n];
            let mut params = Vec::new();
            let mut total = 0u32;
            for s in self.deform.iter().flat_map(|d| &d.slots) {
                if let Some(r) = rows.get_mut(s.tlas as usize) {
                    r.meta = [1, total, s.dst, 0];
                }
                params.push(ctx.device.new_buffer_from_slice(&[s.vert_count, s.dst, total, 0])?);
                total += s.vert_count;
            }
            for q in &self.quads {
                if let Some(r) = rows.get_mut(q[0] as usize) {
                    r.meta = [1, total, q[1], 0];
                }
                total += q[2];
            }
            let inst = ctx.device.new_buffer_from_slice(&rows)?;
            let pos = ctx.device.new_device_buffer(total.max(1) as usize * 16)?;
            self.gpu.kiln_prev = Some((inst, pos));
            self.prev = Some(PrevPose { save, params, pending: false });
        }
        if let (Some((inst, _)), Some(p)) = (self.gpu.kiln_prev.as_mut(), self.prev.as_mut()) {
            // the pool's rows are kept by the kernel that moves it
            let n = if self.movers.is_empty() { n } else { self.pool_base };
            let now = self.gpu.instances.as_slice::<GpuInstance>(n);
            for (d, s) in inst.as_mut_slice::<KilnPrevInstance>(n).iter_mut().zip(now) {
                d.rows = [s.xform_r0, s.xform_r1, s.xform_r2];
            }
            p.pending = self.deform.is_some();
        }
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

    /// kiln patch k90: draw dynamic object `oi` as a particle system's quads (`GpuInstance.meta.y` bits 5, 7, 8, 9):
    /// `round` = soft at the rim, `soft` = half of the light passes through, `lit` = lights carry its glow, so diffuse bounces skip it. The object must be marked `deform`.
    pub fn set_particle_quads(
        &mut self,
        oi: usize,
        round: bool,
        soft: bool,
        lit: bool,
    ) -> Result<(), String> {
        let t = self.tlas_of(oi)?;
        self.gpu.kiln_particles = true;
        let n = self.gpu_instance_count;
        let m = &mut self.gpu.instances.as_mut_slice::<GpuInstance>(n)[t].meta;
        // no tangents: their place holds the colour
        let (first, count) = *self.blas_verts.get(self.obj_blas[oi] as usize).ok_or("object has no BLAS")?;
        if !self.quads.iter().any(|q| q[0] == t as u32) {
            self.quads.push([t as u32, first, count]);
            self.prev = None;
        }
        m[1] = (m[1] & !inst::TANGENTS)
            | inst::QUADS
            | u32::from(round) * inst::ROUND
            | u32::from(soft) * inst::SOFT
            | u32::from(lit) * inst::LIT;
        Ok(())
    }

    /// kiln patch k90: rewrite the vertices of a particle object: `write` gets all of them (four per quad, `pos_u` =
    /// place and u, `attr` = [`crate::upload::kiln_oct_encode`] normal, v, colour, look) and returns the quads used.
    pub fn write_particle_quads(
        &mut self,
        oi: usize,
        write: impl FnOnce(&mut [GpuVertex]) -> Result<usize, String>,
    ) -> Result<(), String> {
        self.tlas_of(oi)?;
        let blas = self.obj_blas[oi];
        let (first, count) = *self.blas_verts.get(blas as usize).ok_or("object has no BLAS")?;
        let (first, count) = (first as usize, count as usize);
        let v = &mut self.gpu.verts.as_mut_slice::<GpuVertex>(first + count)[first..];
        let n = write(v)?;
        if n == 0 {
            v[..count.min(4)].fill(GpuVertex::default()); // one quad without size: an empty BLAS is not portable
        }
        self.gpu.accel.set_blas_triangles(blas, 2 * n.max(1) as u32)?;
        if !self.rebuild.contains(&blas) {
            self.rebuild.push(blas);
        }
        Ok(())
    }

    /// kiln patch k90: draw `n` copies of the dynamic objects `protos`. Everything of a copy but its place, colour
    /// and look (mesh, materials, ray visibility) is its prototype's, which may itself be hidden.
    /// kiln patch k94: `copy` fills 64 bytes a copy on all threads, `kernel_kiln_copies` makes the records of them.
    pub fn write_copies(
        &mut self,
        ctx: &GpuContext,
        protos: &[usize],
        n: usize,
        copy: impl Fn(usize) -> MeshCopy + Sync,
    ) -> Result<(), String> {
        if n > self.pool {
            return Err(format!("{n} mesh copies do not fit {} slots", self.pool));
        }
        let at: Vec<usize> = protos.iter().map(|&o| self.tlas_of(o)).collect::<Result<_, _>>()?;
        self.gpu.kiln_particles = true;
        let recs = self.gpu.accel.pool_protos(&at, n)?;
        if n == 0 {
            return Ok(());
        }
        if at.is_empty() {
            return Err("no object to copy".into());
        }
        let all = self.gpu.instances.as_slice::<GpuInstance>(self.pool_base);
        let looks: Vec<GpuInstance> = at
            .iter()
            .map(|&t| {
                let mut g = all[t];
                g.meta[1] |= inst::COPY;
                g
            })
            .collect();
        if self.copies.is_none() {
            let pso = ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_copies")?;
            self.copies = Some((pso, ctx.device.new_buffer_empty(self.pool * std::mem::size_of::<KilnCopy>())?));
        }
        let Some((pso, small)) = &mut self.copies else { return Ok(()) };
        // small parts, taken as threads get to them: one that has to wait for a core holds up little
        const PART: usize = 8192;
        let parts = std::sync::Mutex::new(small.as_mut_slice::<KilnCopy>(n).chunks_mut(PART).enumerate());
        let work = || loop {
            let Some((k, part)) = parts.lock().ok().and_then(|mut p| p.next()) else { break };
            for (i, o) in part.iter_mut().enumerate() {
                let c = copy(k * PART + i);
                *o = KilnCopy { rows: c.mat, what: [c.proto, c.rgb, c.look, 0] };
            }
        };
        let threads = std::thread::available_parallelism().map_or(1, |t| t.get()).min(n.div_ceil(PART));
        std::thread::scope(|s| {
            (1..threads).for_each(|_| drop(s.spawn(work)));
            work();
        });
        let base = self.pool_base as u32;
        let (records, first) = self.gpu.accel.pool_records()?;
        let params = [n as u32, base, first as u32, u32::from(cfg!(target_os = "macos"))];
        let params = ctx.device.new_buffer_from_slice(&[params])?;
        let (looks, recs) = (ctx.device.new_buffer_from_slice(&looks)?, ctx.device.new_buffer_from_slice(&recs)?);
        let args = [
            Arg::Buffer(&params),
            Arg::Buffer(&*small),
            Arg::Buffer(&looks),
            Arg::Buffer(&recs),
            Arg::Buffer(&self.gpu.instances),
            Arg::Buffer(records),
        ];
        ctx.queue.dispatch_2d_chain_sync(&[(&*pso, args.as_slice(), DEFORM_ROW as usize, n.div_ceil(DEFORM_ROW as usize))])
    }

    /// kiln patch k91: the particles written last stand still again, or get new steps next.
    pub fn clear_steps(&mut self) {
        self.movers.clear();
        self.moved_to = 0.0;
    }

    /// kiln patch k91: how the quads of object `oi` move while the shutter is open: two steps for each `each` vertices in
    /// its own space, from the opening to the pose just written and from there to the closing.
    pub fn set_quad_steps(&mut self, ctx: &GpuContext, oi: usize, each: u32, steps: &[[[f32; 4]; 2]]) -> Result<(), String> {
        let t = self.tlas_of(oi)? as u32;
        let blas = self.obj_blas[oi];
        let mut at = self.deform.iter().flat_map(|d| &d.slots).map(|s| s.vert_count).sum::<u32>();
        let q = self.quads.iter().find(|q| {
            let hit = q[0] == t;
            at += if hit { 0 } else { q[2] };
            hit
        });
        let q = *q.ok_or("no particle quads")?;
        if steps.is_empty() {
            return Ok(());
        }
        if steps.len() * each as usize > q[2] as usize {
            return Err("more particle steps than quads".into());
        }
        self.movers.push(Mover {
            p: KilnMover { n: [steps.len() as u32, 0, q[1], each], o: [0, 0, at, 0], s: [0.0; 4] },
            steps: ctx.device.new_buffer_from_slice(steps)?,
            blas: Some(blas),
        });
        Ok(())
    }

    /// kiln patch k91: the same for the mesh copies written last: changes of their matrix rows.
    pub fn set_copy_steps(&mut self, ctx: &GpuContext, steps: &[[[[f32; 4]; 3]; 2]]) -> Result<(), String> {
        if steps.is_empty() {
            return Ok(());
        }
        if steps.len() > self.pool {
            return Err("more particle steps than copies".into());
        }
        self.movers.push(Mover {
            p: KilnMover {
                n: [steps.len() as u32, 1, self.pool_base as u32, 0],
                o: [0, u32::from(cfg!(target_os = "macos")), 0, 0],
                s: [0.0; 4],
            },
            steps: ctx.device.new_buffer_from_slice(steps)?,
            blas: None,
        });
        Ok(())
    }

    /// kiln patch k91: put the particles with steps at moment `s` of the shutter (-1 = open, 0 = as written, 1 = closed);
    /// the next [`ResidentScene::commit`] rebuilds what they are in. Their last places go to the velocity pass.
    pub fn move_particles(&mut self, ctx: &GpuContext, s: f32) -> Result<(), String> {
        if self.movers.is_empty() {
            return Ok(());
        }
        if self.move_pso.is_none() {
            let pso = ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_particle_move")?;
            self.move_pso = Some((pso, ctx.device.new_buffer_empty(64)?));
        }
        let (Some((pso, none)), GpuUploadedScene { verts, instances, accel, kiln_prev, .. }) = (&self.move_pso, &mut self.gpu)
        else {
            return Ok(());
        };
        let (records, first) = accel.pool_records()?;
        let (prev_inst, prev_pos) = kiln_prev.as_ref().map_or((none, none), |(i, p)| (i, p));
        let keep = u32::from(kiln_prev.is_some());
        let mut params = vec![];
        for m in &mut self.movers {
            m.p.o[0] = first as u32;
            m.p.o[3] = keep;
            m.p.s = [self.moved_to, s, 0.0, 0.0];
            params.push(ctx.device.new_buffer_from_slice(&[m.p])?);
            if let Some(b) = m.blas {
                if !self.rebuild.contains(&b) {
                    self.rebuild.push(b);
                }
            }
        }
        let args: Vec<[Arg<'_>; 7]> = self
            .movers
            .iter()
            .zip(&params)
            .map(|(m, p)| {
                [
                    Arg::Buffer(p),
                    Arg::Buffer(&m.steps),
                    Arg::Buffer(verts),
                    Arg::Buffer(instances),
                    Arg::Buffer(records),
                    Arg::Buffer(prev_pos),
                    Arg::Buffer(prev_inst),
                ]
            })
            .collect();
        let passes: Vec<_> = args
            .iter()
            .zip(&self.movers)
            .map(|(a, m)| (pso, a.as_slice(), DEFORM_ROW as usize, (m.p.n[0] as usize).div_ceil(DEFORM_ROW as usize)))
            .collect();
        ctx.queue.dispatch_2d_chain_sync(&passes)?;
        self.moved_to = s;
        Ok(())
    }

    /// Whether the next [`ResidentScene::commit`] has GPU work.
    pub fn has_pending(&self) -> bool {
        (self.pending_deform && self.deform.is_some()) || !self.rebuild.is_empty() || self.gpu.accel.needs_tlas_rebuild()
    }

    /// Apply pending updates in one submission: GPU deformation, BLAS refits, TLAS rebuild.
    /// Returns whether any GPU work ran.
    pub fn commit(&mut self, ctx: &GpuContext) -> Result<bool, String> {
        if !self.has_pending() {
            return Ok(false);
        }
        let GpuUploadedScene { verts, accel, kiln_prev, .. } = &mut self.gpu;
        let verts: &Buffer = verts;
        let mut refit = std::mem::take(&mut self.rebuild); // kiln patch k90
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
        // kiln patch k81: save the vertex positions of the remembered pose before they are overwritten.
        let mut save_args: Vec<[Arg<'_>; 3]> = Vec::new();
        let mut passes: Vec<(&ComputePipeline, &[Arg<'_>], usize, usize)> = Vec::new();
        if let (Some(p), Some((_, pos)), true) = (&self.prev, &*kiln_prev, pso.is_some()) {
            if p.pending {
                save_args.extend(p.params.iter().map(|b| [Arg::Buffer(b), Arg::Buffer(verts), Arg::Buffer(pos)]));
                passes.extend(save_args.iter().zip(&dims).map(|(a, &(w, h))| (&p.save, a.as_slice(), w, h)));
            }
        }
        if let Some(p) = pso {
            passes.extend(arg_sets.iter().zip(&dims).map(|(a, &(w, h))| (p, a.as_slice(), w, h)));
        }
        ctx.queue.update_resident_sync(&passes, accel, &refit)?;
        if let Some(p) = self.prev.as_mut() {
            p.pending = false;
        }
        self.pending_deform = false;
        Ok(true)
    }
}

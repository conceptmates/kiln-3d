//! kiln patch k02: resident scenes for Kiln (Vulkan and Metal, through the backend aliases in `imp`).
//!
//! The scene is uploaded once. Per frame only instance transforms, visibility, lights, materials, joint
//! matrices and morph weights change; deformed meshes are skinned / morphed on the GPU
//! (`kernel_kiln_deform`) and their BLASes refit in the same submission that rebuilds the TLAS.

use super::{GpuContext, GpuUploadedScene};
use crate::flags::{inst, BLADES, ROW_SHIFT};
use crate::pose::PoseTree;
use crate::upload::{
    kiln_thickness, mesh_ext, pack_scene_non_geometry_only, pack_unique_meshes_into, plan_instanced_scene_dyn, set_gpu_instance_transform,
    GpuEnvHeader, GpuFog, GpuInstance, GpuLight, GpuMaterial, GpuTexDesc, GpuVertex, KilnCopy, KilnDeformParams, KilnMover,
    KilnPrevInstance, KilnStrandParams, TlasInstanceDesc, GRID_ALIGN, GRID_PIXELS,
};
use super::{Arg, Buffer, ComputePipeline};
use jolteon_cpu::env::BakedEnv;
use jolteon_ir::{Mat4, Scene, Vec3};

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
    tree: Option<PoseTree>,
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
    /// kiln patch k126: joint rows and morph weights as last written.
    pose: (Vec<[f32; 4]>, Vec<f32>),
    pso: ComputePipeline,
}

/// Threads per dispatch row of `kernel_kiln_deform` (it runs 8x8 groups over a `DEFORM_ROW`-wide grid).
const DEFORM_ROW: u32 = 1024;

/// kiln patch k132: the light of a room, for [`ResidentScene::write_room`].
#[derive(Clone, Copy, Debug)]
pub struct KilnRoom<'a> {
    /// The place its 360 picture was taken from.
    pub at: Vec3,
    /// Its soft light.
    pub sh: &'a [Vec3; 9],
    /// Blurred copies of the picture, 256x128, 128x64, 64x32 and 32x16, then the picture itself, twice as wide as high.
    pub px: &'a [[f32; 4]],
}

impl KilnRoom<'_> {
    /// Pixels of the four copies (`eval_room` in shaders.metal knows it).
    pub const COPIES: usize = 43520;
}

/// A scene uploaded once and updated in place every frame.
pub struct ResidentScene {
    gpu: GpuUploadedScene,
    obj_tlas: Vec<u32>,
    /// kiln patch m07: local size of each object's mesh, for EEVEE's thickness.
    obj_ext: Vec<Vec3>,
    obj_blas: Vec<u32>,
    inst_flags: Vec<u32>,
    blas_verts: Vec<(u32, u32)>,
    /// kiln patch k110: first triangle of each BLAS and how many it has, and what [`ResidentScene::cut_triangles`] took out.
    blas_tris: Vec<(u32, u32)>,
    cut: std::collections::HashMap<u32, Vec<(u32, [u32; 3])>>,
    gpu_instance_count: usize,
    deform: Option<DeformBatch>,
    pending_deform: bool,
    upload_bytes: usize,
    /// kiln patch m02: material graph programs in `tri_mats`, and the length of that buffer in words.
    mat_slots: super::kiln_mat::MatSlots,
    mat_words: usize,
    /// kiln patch k90: first pool slot in the instance buffer, slots, and BLASes to build anew.
    pool_base: usize,
    pool: usize,
    rebuild: Vec<u32>,
    /// kiln patch k126: `KILN_BLAS_REBUILD=n` builds the trees of moving meshes anew at every n-th pose (0 = never) and not
    /// when they need it; poses so far, and how many trees were built anew.
    tree_every: Option<u32>,
    poses: u32,
    trees_built: u32,
    /// kiln patch k187: BLASes that need a new tree, until a commit has built it.
    due: Vec<u32>,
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
    /// kiln patch k87
    strands: Option<StrandBatch>,
    /// kiln patch k120: the first pixel behind the sky and the grids of fog.
    splats_at: Option<usize>,
    /// kiln patch k136: per object hidden, or drawn by copies; objects to keep up although they are hidden right now; per
    /// BLAS 0 = up to date, 1 = left alone while nobody sees it, 2 = and its memory given back.
    hidden: Vec<bool>,
    copied: Vec<bool>,
    awake: Vec<usize>,
    asleep: Vec<u8>,
    keep_hidden: bool,
    /// kiln patch k132: where the picture of a room lies behind the pixels of the sky, and what the header says without it.
    room_at: Option<usize>,
    own_sh: Option<[[[f32; 4]; 9]; 2]>,
}

/// kiln patch k91: particles that move within the shutter ([`ResidentScene::set_quad_steps`]).
struct Mover {
    p: KilnMover,
    steps: Buffer,
    /// Quads: their BLAS.
    blas: Option<u32>,
}

/// kiln patch k87: the strand objects of a scene and where they were last seen from.
struct StrandBatch {
    slots: Vec<StrandSlot>,
    pso: ComputePipeline,
    pending: bool,
}

struct StrandSlot {
    object: usize,
    body: usize,
    blas: u32,
    vert_count: u32,
    params: Buffer,
    now: KilnStrandParams,
    points: Buffer,
    roots: Buffer,
    /// kiln patch k185: a new tree was due before the first view; it is built with that view.
    owed: bool,
}

/// How much the matrix with these rows scales a volume, as a length: what Blender scales the radius of a hair with.
fn mean_scale(x: [[f32; 4]; 3]) -> f32 {
    let [a, b, c] = x.map(|r| Vec3::new(r[0], r[1], r[2]));
    a.dot(b.cross(c)).abs().cbrt().max(1e-9)
}

/// kiln patch k87: what the ribbons turn to (world space).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StrandView {
    /// Camera position and pixel width at distance 1, or the direction to an orthographic camera and 0.
    pub cam: [f32; 4],
    /// Pixel width of an orthographic camera.
    pub ortho_px: f32,
    /// Main light: position and 1, direction to it and 2, or all 0.
    pub light: [f32; 4],
    /// Strands finer than this many pixels are drawn fewer and wider (0 = never).
    pub min_px: f32,
    /// Thin strands face anywhere instead of the camera (light from all sides, for the path tracer).
    pub turned: bool,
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
    /// Per deform slot, then per strand slot that follows a deformed body: count, first vertex, first saved position;
    /// and the count again.
    params: Vec<(Buffer, u32)>,
    pending: bool,
    /// kiln patch k153: the transforms as the card has them: reading them back from there took 60 ms a pose.
    now: Vec<[[f32; 4]; 3]>,
}

impl GpuContext {
    /// kiln patch k04: `(current, peak)` bytes of device memory held through this context.
    pub fn memory_stats(&self) -> (u64, u64) {
        self.device.memory_stats()
    }

    /// kiln patch k96: free memory of the card in MB, as the driver sees it now (other programs counted); `None` when it
    /// does not tell (Metal: unified memory).
    pub fn free_memory_mb(&self) -> Option<u64> {
        #[cfg(not(target_os = "macos"))]
        return crate::vulkan::free_memory_mb();
        #[cfg(target_os = "macos")]
        None
    }

    /// kiln patch k184: bytes that the denoiser keeps on a Mac for the next picture of the same size. They belong to Metal Performance
    /// Shaders, so [`Self::memory_stats`] does not count them. 0 elsewhere.
    pub fn denoiser_keeps(&self) -> u64 {
        #[cfg(all(target_os = "macos", feature = "oidn"))]
        return crate::metal_ffi::mps_buffers::held();
        #[cfg(not(all(target_os = "macos", feature = "oidn")))]
        0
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
        Self::upload_with_pool(ctx, scene, env, include_hulls, lod_level, dynamic, deform, 0, 0)
    }

    /// kiln patch k90: [`ResidentScene::upload`] with room for `pool` mesh copies ([`ResidentScene::write_copies`]). k132: and
    /// for the light of a room with a picture of `rows` rows (0: none), written by [`ResidentScene::write_room`].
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
        rows: usize,
    ) -> Result<Self, String> {
        let dynamic = &super::kiln_mat::own_instances(scene, dynamic)[..]; // kiln patch m02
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
        // kiln patch p01: the card has them, the trees over them need the room
        let geometry_bytes = std::mem::size_of_val(v_vec.as_slice()) + std::mem::size_of_val(i_vec.as_slice());
        drop((v_vec, i_vec));
        let mut accel = ctx.device.build_resident_acceleration_structure(
            &ctx.queue,
            &verts,
            &tri_indices,
            &plan.meshes,
            &plan.tlas_instances,
        )?;
        // kiln patch k119: rounded edges
        let round = crate::round::pack(scene, &plan, deform);
        let round_at = if round.is_empty() { 0 } else { m_vec.len() as u32 };
        m_vec.extend(round);
        let mat_slots = super::kiln_mat::append(scene, &plan, deform, &mut m_vec);
        let mat_words = m_vec.len();
        if pool > 0 {
            accel.make_pool(pool)?;
        }
        let tri_mats = ctx.device.new_buffer_from_slice(&m_vec)?;
        let instances = ctx.device.new_buffer_from_slice(&plan.gpu_instances)?;
        let mut packed = pack_scene_non_geometry_only(scene, env, plan.has_transmissive, plan.has_alpha_mask);
        mat_slots.link(&mut packed.materials);
        // kiln patch k170: behind the sky before it goes to the card, whose memory the CPU reads at a crawl
        let room_at = (rows > 0).then_some(packed.env_pixels.len());
        if let Some(own) = room_at {
            packed.env_pixels.resize(own + 1 + KilnRoom::COPIES + 2 * rows * rows, [0.0; 4]);
        }
        packed.env_header.fog.glow_info[2] = f32::from_bits(round_at);
        let upload_bytes = geometry_bytes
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
            .map(|&t| if t == u32::MAX { u32::MAX } else { plan.tlas_instances[t as usize].blas_index })
            .collect();
        let inst_flags = plan
            .obj_tlas
            .iter()
            .map(|&t| if t == u32::MAX { 0 } else { plan.gpu_instances[t as usize].meta[1] })
            .collect();
        let blas_verts = plan.meshes.iter().map(|m| (m.vert_offset as u32, m.vert_count as u32)).collect();
        let mut me = Self {
            gpu,
            obj_tlas: plan.obj_tlas,
            obj_ext: scene.objects.iter().map(|o| scene.meshes.get(o.mesh_idx).map_or(Vec3::ZERO, |m| mesh_ext(m))).collect(),
            obj_blas,
            inst_flags,
            blas_verts,
            blas_tris: plan.meshes.iter().map(|m| (m.tri_offset as u32, m.tri_count as u32)).collect(),
            cut: Default::default(),
            gpu_instance_count: plan.gpu_instances.len(),
            deform: None,
            pending_deform: false,
            upload_bytes,
            mat_slots,
            mat_words,
            pool_base,
            pool,
            rebuild: vec![],
            due: vec![],
            tree_every: std::env::var("KILN_BLAS_REBUILD").ok().and_then(|v| v.parse().ok()),
            poses: 0,
            trees_built: 0,
            prev: None,
            quads: vec![],
            movers: vec![],
            move_pso: None,
            copies: None,
            moved_to: 0.0,
            strands: None,
            splats_at: None,
            hidden: vec![false; scene.objects.len()],
            copied: vec![false; scene.objects.len()],
            awake: vec![],
            asleep: vec![0; plan.meshes.len()],
            keep_hidden: std::env::var_os("KILN_KEEP_HIDDEN").is_some(),
            room_at,
            own_sh: None,
        };
        me.attach_strands(ctx, scene)?;
        Ok(me)
    }

    /// kiln patch k87: the strands' points and roots, once; their ribbons are made by the next [`ResidentScene::commit`].
    fn attach_strands(&mut self, ctx: &GpuContext, scene: &Scene) -> Result<(), String> {
        let mut slots = Vec::new();
        // Strands of an object that was not uploaded (hidden, another level of detail) are not drawn either.
        let seen: Vec<_> = scene.kiln_strands.iter().filter(|s| !s.points.is_empty() && self.is_dynamic(s.object)).collect();
        for s in seen {
            let w = s.segs as usize + 1;
            let n = s.points.len() / w;
            let (t, blas) = (self.tlas_of(s.object)?, self.obj_blas[s.object]);
            let (dst, count) = *self.blas_verts.get(blas as usize).ok_or("strands: object has no BLAS")?;
            if count as usize != n * (2 * w - 1) || s.roots.len() != n || s.points.len() != n * w {
                return Err(format!("strands of object {}: points, roots and ribbons do not fit together", s.object));
            }
            let mut points = std::borrow::Cow::Borrowed(&s.points[..]);
            let mut from = 0;
            let follow = s.follow && self.is_dynamic(s.body);
            if follow {
                let mesh = &scene.meshes[scene.objects[s.body].mesh_idx];
                from = self.blas_verts[self.obj_blas[s.body] as usize].0;
                let own = points.to_mut().as_mut_ptr() as usize;
                jolteon_cpu::sampler::parallel_for_chunks(n.div_ceil(4096), |part| {
                  for i in part * 4096..n.min((part + 1) * 4096) {
                    // SAFETY: the parts are ranges of strands of their own, and `points` is not touched until they are done
                    let c = unsafe { std::slice::from_raw_parts_mut((own as *mut [f32; 4]).add(i * w), w) };
                    let r = &s.roots[i];
                    let p = |i: usize| mesh.positions[r[i] as usize];
                    let (e1, e2) = (p(1) - p(0), p(2) - p(0));
                    let (n, t) = (e1.cross(e2).normalize(), e1.normalize());
                    let b = n.cross(t);
                    let f = |x: u32| x as f32 / 65535.0;
                    let o = p(0) + e1 * f(r[3] & 0xffff) + e2 * f(r[3] >> 16);
                    for q in c {
                        let d = Vec3::new(q[0], q[1], q[2]) - o;
                        (q[0], q[1], q[2]) = (d.dot(t), d.dot(b), d.dot(n));
                    }
                  }
                });
            }
            // Instance flags the shaders read: bit 11 strands, then segments from bit 12, bit 16 blades.
            let flags = &mut self.gpu.instances.as_mut_slice::<GpuInstance>(self.gpu_instance_count)[t].meta[1];
            *flags = (*flags & ((1 << ROW_SHIFT) - 1)) | inst::STRANDS | s.segs << ROW_SHIFT | u32::from(s.blade) * BLADES;
            let now = KilnStrandParams {
                counts: [n as u32, s.segs, dst, from],
                flags: [u32::from(s.blade) | u32::from(follow) << 1, 0, 0, 0],
                look: [s.ramp[0], s.ramp[1], 0.0, 0.0],
                ..Default::default()
            };
            slots.push(StrandSlot {
                object: s.object,
                body: s.body,
                blas,
                vert_count: count,
                params: ctx.device.new_buffer_from_slice(&[now])?,
                now,
                points: ctx.device.new_buffer_from_slice(&points)?,
                roots: ctx.device.new_buffer_from_slice(&s.roots)?,
                owed: false,
            });
        }
        if !slots.is_empty() {
            let pso = ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_strands")?;
            self.strands = Some(StrandBatch { slots, pso, pending: true });
        }
        Ok(())
    }

    /// kiln patch k87: turn the ribbons to this view; applied by [`ResidentScene::commit`]. Costs nothing if neither
    /// the view nor the strands' object moved.
    pub fn set_strand_view(&mut self, view: &StrandView) {
        let n = self.gpu_instance_count;
        let Some(b) = self.strands.as_mut() else { return };
        for s in &mut b.slots {
            let i = self.gpu.instances.as_slice::<GpuInstance>(n)[self.obj_tlas[s.object] as usize];
            let (x, m) = ([i.xform_r0, i.xform_r1, i.xform_r2], [i.nrm_r0, i.nrm_r1, i.nrm_r2]);
            let from = |p: [f32; 4], point: bool, w: f32| {
                let d: [f32; 3] = std::array::from_fn(|r| p[r] - if point { x[r][3] } else { 0.0 });
                [d[0], d[1], d[2], w]
            };
            let mut to = s.now;
            to.cam = from(view.cam, view.cam[3] > 0.0, view.cam[3]);
            to.light = from(view.light, view.light[3] == 1.0, view.light[3]);
            to.look[2] = view.min_px;
            to.look[3] = view.ortho_px;
            to.rows = std::array::from_fn(|r| {
                let v = if r < 3 { x[r] } else { m[r - 3] };
                [v[0], v[1], v[2], if r == 0 { mean_scale(x) } else { 0.0 }]
            });
            to.flags[0] = to.flags[0] & 3 | u32::from(view.min_px > 0.0 && s.now.counts[0] >= 2000) << 2 | u32::from(view.turned) << 3;
            if to != s.now {
                s.now = to;
                s.params.as_mut_slice::<KilnStrandParams>(1)[0] = to;
                b.pending = true;
            }
        }
    }

    /// kiln patch k179: nobody draws this scene again, and what is large in it goes back to the system now. Only on Apple
    /// silicon, where the card has no memory of its own; elsewhere nothing happens.
    pub fn let_go(&mut self, ctx: &GpuContext) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            (self.deform, self.strands, self.prev, self.copies) = (None, None, None, None);
            self.movers.clear();
            let g = &mut self.gpu;
            g.accel.let_go();
            g.kiln_prev = None;
            for b in [&mut g.verts, &mut g.tri_indices, &mut g.tri_mats, &mut g.tex_pixels] {
                *b = ctx.device.new_buffer_empty(16)?;
            }
        }
        let _ = ctx;
        Ok(())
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
        let inst = &mut self.gpu.instances.as_mut_slice::<GpuInstance>(n)[t];
        set_gpu_instance_transform(inst, m);
        if let Some(r) = self.prev.as_mut().and_then(|p| p.now.get_mut(t)) {
            let c = m.cols;
            *r = [0, 1, 2].map(|i| [c[0][i], c[1][i], c[2][i], c[3][i]]);
        }
        inst.meta[3] = self.obj_ext.get(oi).map_or(0.0, |&e| kiln_thickness(e, m)).to_bits();
        self.gpu.accel.set_instance_transform(t, m)?;
        for o in self.strands_on(oi) {
            self.set_object_transform(o, m)?; // kiln patch k87
        }
        Ok(())
    }

    /// kiln patch k211: another `SceneObject::kiln_vary` for object `oi`: a copy that moved has another number.
    pub fn set_object_vary(&mut self, oi: usize, code: u32) {
        let Ok(t) = self.tlas_of(oi) else { return };
        let n = self.gpu_instance_count;
        let flags = &mut self.gpu.instances.as_mut_slice::<GpuInstance>(n)[t].meta[1];
        *flags = (*flags & ((1 << ROW_SHIFT) - 1)) | code << ROW_SHIFT;
    }

    /// kiln patch k87: the strand objects that grow on object `oi`.
    fn strands_on(&self, oi: usize) -> Vec<usize> {
        self.strands.iter().flat_map(|b| &b.slots).filter(|s| s.body == oi && s.object != oi).map(|s| s.object).collect()
    }

    /// Show or hide dynamic object `oi`; applied by [`ResidentScene::commit`].
    pub fn set_object_visible(&mut self, oi: usize, visible: bool) -> Result<(), String> {
        let t = self.tlas_of(oi)?;
        self.gpu.accel.set_instance_visible(t, visible)?;
        self.hidden[oi] = !visible;
        for o in self.strands_on(oi) {
            self.set_object_visible(o, visible)?; // kiln patch k87
        }
        Ok(())
    }

    /// kiln patch k136: objects that are hidden now and seen at another moment of the same picture (a shutter they come
    /// into): they are kept up as if they were seen.
    pub fn set_awake(&mut self, objects: Vec<usize>) {
        self.awake = objects;
    }

    /// kiln patch k136: per BLAS, whether nobody sees an object that uses it: hidden (rays of every kind pass hidden
    /// objects), no copies of it, no visible fur on it.
    fn unseen(&self) -> Vec<bool> {
        let mut unseen = vec![!self.keep_hidden; self.asleep.len()];
        let mut seen = |o: usize| {
            if let Some(u) = self.obj_blas.get(o).and_then(|&b| unseen.get_mut(b as usize)) {
                *u = false;
            }
        };
        for o in 0..self.obj_blas.len() {
            if !self.hidden[o] || self.copied[o] || self.awake.contains(&o) {
                seen(o);
            }
        }
        for s in self.strands.iter().flat_map(|b| &b.slots).filter(|s| !self.hidden[s.object] || self.awake.contains(&s.body)) {
            seen(s.object);
            seen(s.body);
        }
        unseen
    }

    /// kiln patch k136: put the bodies that nobody sees to sleep and wake the others. The BLASes that need a new tree go into `due`.
    fn sleep_and_wake(&mut self) -> Result<(), String> {
        let unseen = self.unseen();
        let mut bodies: Vec<u32> = self.deform.iter().flat_map(|d| &d.slots).map(|s| s.blas).collect();
        bodies.extend(self.strands.iter().flat_map(|b| &b.slots).map(|s| s.blas));
        for b in bodies {
            let i = b as usize;
            match (self.asleep[i], unseen[i]) {
                (0, true) => {
                    self.asleep[i] = 1 + u8::from(self.gpu.accel.drop_blas(b)?);
                    if self.asleep[i] == 2 {
                        self.due.retain(|d| *d != b);
                    }
                }
                (1 | 2, false) => {
                    if self.asleep[i] == 2 {
                        self.gpu.accel.restore_blas(b)?;
                        if !self.due.contains(&b) {
                            self.due.push(b);
                        }
                    }
                    self.asleep[i] = 0;
                    self.pending_deform |= self.deform.is_some();
                    self.strands.iter_mut().for_each(|s| s.pending = true);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Overwrite the packed lights in place (same count and kinds as at upload).
    pub fn write_lights(&mut self, lights: &[GpuLight]) -> Result<(), String> {
        if lights.len() != self.gpu.num_lights as usize {
            return Err(format!("light count changed ({} -> {}); reload the scene", self.gpu.num_lights, lights.len()));
        }
        self.gpu.lights.as_mut_slice::<GpuLight>(lights.len()).copy_from_slice(lights);
        Ok(())
    }

    /// kiln patch m02: the time material graphs read; true when a graph uses it and it changed.
    pub fn set_kiln_time(&mut self, seconds: f32, frame: f32) -> bool {
        let words = self.gpu.tri_mats.as_mut_slice::<u32>(self.mat_words);
        self.mat_slots.set_time(words, seconds, frame)
    }

    /// kiln patch k132: light the scene with a room in place of the world; `None`: with the world again. The camera still sees the
    /// world, and so do mirrors and glass whose rays hit nothing. True when that changed something.
    pub fn write_room(&mut self, room: Option<KilnRoom>) -> bool {
        let h = &mut self.gpu.env_header.as_mut_slice::<GpuEnvHeader>(1)[0];
        match (room, self.room_at) {
            (Some(r), Some(at)) if r.px.len() > KilnRoom::COPIES => {
                let own = self.own_sh.get_or_insert([h.sh_l2, h.sh_shine]);
                for ((to, c), o) in h.sh_l2.iter_mut().zip(r.sh).zip(own[0].iter()) {
                    *to = [c.x, c.y, c.z, o[3]];
                }
                h.sh_shine = h.sh_l2;
                h.lit[0] = f32::from_bits(at as u32);
                let end = at + 1 + r.px.len();
                let to = &mut self.gpu.env_pixels.as_mut_slice::<[f32; 4]>(end)[at..end];
                to[0] = [r.at.x, r.at.y, r.at.z, ((r.px.len() - KilnRoom::COPIES) as f32 / 2.0).sqrt().round()];
                to[1..].copy_from_slice(r.px);
                true
            }
            _ => match self.own_sh.take() {
                Some(sh) => {
                    ([h.sh_l2, h.sh_shine], h.lit[0]) = (sh, 0.0);
                    true
                }
                None => false,
            },
        }
    }

    /// kiln patch k214: light the scene with another sky (`cfg`, made ready as `env`) in the place of the one it was uploaded
    /// with. False, and nothing is written, when its picture has another size.
    pub fn write_env(&mut self, cfg: &jolteon_ir::EnvConfig, env: &BakedEnv) -> bool {
        let h = &mut self.gpu.env_header.as_mut_slice::<GpuEnvHeader>(1)[0];
        let (w, high) = env.spec_mips.first().map_or((0, 0), |m| (m.0 as u32, m.1 as u32));
        if [h.dims[0], h.dims[1]] != [env.width as u32, env.height as u32] || h.mip_info[1..] != [w, high, env.spec_mips.len() as u32] {
            return false;
        }
        let (sh, weight) = crate::upload::pack_env(cfg, env);
        // while a room lights the scene (k132), its light stays in the header
        match &mut self.own_sh {
            Some(own) => (*own, h.sh_l2[0][3]) = (sh, sh[0][0][3]),
            None => [h.sh_l2, h.sh_shine] = sh,
        }
        (h.dims[2], h.dims[3]) = (weight.to_bits(), env.rotation_rad.to_bits());
        (h._pad[0], h._pad[1]) = (env.bg_blur.to_bits(), env.bg_exposure_scale.to_bits());
        let n = env.pixels.len() + env.spec_mips.iter().skip(1).map(|m| m.2.len()).sum::<usize>();
        let to = self.gpu.env_pixels.as_mut_slice::<[f32; 4]>(n);
        to.iter_mut().zip(crate::upload::env_px(env)).for_each(|(to, p)| *to = p);
        self.gpu.env_row_cdf.as_mut_slice::<f32>(env.row_cdf.len()).copy_from_slice(&env.row_cdf);
        self.gpu.env_cond_cdf.as_mut_slice::<f32>(env.cond_cdf.len()).copy_from_slice(&env.cond_cdf);
        true
    }

    /// kiln patch k86: overwrite the fog block (drift of the noise, bodies that move).
    pub fn write_fog(&mut self, fog: &GpuFog) {
        let h = &mut self.gpu.env_header.as_mut_slice::<GpuEnvHeader>(1)[0];
        let mut fog = *fog;
        fog.glow_info[2..].copy_from_slice(&h.fog.glow_info[2..]); // k119, k120: not of the fog
        // kiln patch k142: earlier poses of the frame may still read it
        if h.fog != fog {
            h.fog = fog;
        }
    }

    /// kiln patch k120: the Gaussian splats of the next picture, projected for its camera (`kiln_splats` in shaders.metal
    /// reads them); empty = none. They lie behind the pixels of the sky, whose buffer grows when they need it.
    pub fn write_splats(&mut self, ctx: &GpuContext, block: &[u32]) -> Result<(), String> {
        let own = *self.splats_at.get_or_insert_with(|| self.gpu.env_pixels.byte_len().div_ceil(16));
        let need = 16 * own + 4 * block.len();
        if need > self.gpu.env_pixels.byte_len() {
            let mut all = vec![[0.0f32; 4]; own + block.len().div_ceil(4) * 5 / 4];
            let had = self.gpu.env_pixels.byte_len().min(16 * own) / 16;
            all[..had].copy_from_slice(&self.gpu.env_pixels.as_mut_slice::<[f32; 4]>(had)[..had]);
            self.gpu.env_pixels = ctx.device.new_buffer_from_slice(&all)?;
        }
        if !block.is_empty() {
            self.gpu.env_pixels.as_mut_slice::<u32>(need / 4)[4 * own..].copy_from_slice(block);
        }
        let h = &mut self.gpu.env_header.as_mut_slice::<GpuEnvHeader>(1)[0];
        h.fog.glow_info[3] = f32::from_bits(if block.is_empty() { 0 } else { own as u32 });
        Ok(())
    }

    /// kiln patch k102: the cells (x fastest) of density grid `slot`, for a body with that [`jolteon_ir::KilnFogGrid`].
    pub fn write_fog_grid(&mut self, slot: u32, cells: &[f32]) -> Result<(), String> {
        let at = self.gpu.env_header.as_mut_slice::<GpuEnvHeader>(1)[0].vol_box_max[3] as usize * GRID_ALIGN;
        let first = 4 * (at + slot as usize * GRID_PIXELS);
        if 4 * (first + 4 * GRID_PIXELS) > self.gpu.env_pixels.byte_len() || cells.len() > 4 * GRID_PIXELS {
            return Err(format!("fog grid {slot} with {} cells has no room", cells.len()));
        }
        let end = first + cells.len();
        self.gpu.env_pixels.as_mut_slice::<f32>(end)[first..].copy_from_slice(cells);
        Ok(())
    }

    /// kiln patch s03: overwrite the cells of the smoke bodies ([`crate::pack_grids`]).
    pub fn write_grids(&mut self, words: &[u32]) -> Result<(), String> {
        const HEAD: usize = std::mem::size_of::<GpuEnvHeader>() / 4;
        if (HEAD + words.len()) * 4 > self.gpu.env_header.byte_len() {
            return Err("the smoke grew past the room it was uploaded with; reload the scene".into());
        }
        self.gpu.env_header.as_mut_slice::<u32>(HEAD + words.len())[HEAD..].copy_from_slice(words);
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

    /// kiln patch k134: other pixels for texture `i`, as large as at upload; `all` is from [`crate::upload::kiln_with_mips`].
    pub fn write_texture(&mut self, i: usize, size: [u32; 2], all: &[u8]) -> Result<(), String> {
        let n = self.gpu.tex_descs.byte_len() / std::mem::size_of::<GpuTexDesc>();
        let d = *self.gpu.tex_descs.as_mut_slice::<GpuTexDesc>(n).get(i).ok_or("no such texture")?;
        if [d.width, d.height] != size || all.len() != crate::upload::kiln_heap_bytes(&d) {
            return Err(format!("a picture of {}x{} where the first one had {}x{}", size[0], size[1], d.width, d.height));
        }
        let (from, end) = (d.offset as usize, d.offset as usize + all.len());
        if end > self.gpu.tex_pixels.byte_len() {
            return Err("the picture has no room".into());
        }
        self.gpu.tex_pixels.as_mut_slice::<u8>(end)[from..].copy_from_slice(all);
        Ok(())
    }

    /// Overwrite the packed materials in place (same count as at upload; alpha / transmission flags must not flip).
    pub fn write_materials(&mut self, materials: &[GpuMaterial]) -> Result<(), String> {
        let cap = self.gpu.materials.byte_len() / std::mem::size_of::<GpuMaterial>();
        if materials.len() > cap {
            return Err(format!("material count grew ({cap} -> {}); reload the scene", materials.len()));
        }
        let dst = self.gpu.materials.as_mut_slice::<GpuMaterial>(materials.len());
        dst.copy_from_slice(materials);
        self.mat_slots.link(dst);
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
            let tree = PoseTree::new(&params, input.rest, input.joints, input.weights, input.morph_deltas);
            slots.push(DeformSlot { blas, params: ctx.device.new_buffer_from_slice(&[params])?, vert_count: count, tlas, dst, tree });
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
            pose: Default::default(),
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
            let bodies = self.deform.iter().flat_map(|d| &d.slots).map(|s| (s.tlas as usize, s.vert_count, s.dst));
            // kiln patch k87: fur bends with its body
            let furs = self.strands.iter().flat_map(|b| &b.slots).filter(|s| s.now.flags[0] & 2 != 0);
            for (tlas, count, dst) in
                bodies.chain(furs.map(|s| (self.obj_tlas[s.object] as usize, s.vert_count, s.now.counts[2])))
            {
                if let Some(r) = rows.get_mut(tlas) {
                    r.meta = [1, total, dst, 0];
                }
                params.push((ctx.device.new_buffer_from_slice(&[count, dst, total, 0])?, count));
                total += count;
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
            let fixed = self.pool_base.min(n);
            let now = self.gpu.instances.as_slice::<GpuInstance>(fixed).iter().map(|s| [s.xform_r0, s.xform_r1, s.xform_r2]).collect();
            self.prev = Some(PrevPose { save, params, pending: false, now });
        }
        if let (Some((inst, _)), Some(p)) = (self.gpu.kiln_prev.as_mut(), self.prev.as_mut()) {
            // the pool's rows are kept by the kernel that moves it
            let n = if self.movers.is_empty() { n } else { self.pool_base };
            let inst = inst.as_mut_slice::<KilnPrevInstance>(n);
            // kiln patch k220: quads without steps stand still, and nothing keeps their last places
            for q in &self.quads {
                if let Some(r) = inst.get_mut(q[0] as usize) {
                    r.meta[0] = u32::from(self.movers.iter().any(|m| m.p.n[1] == 0 && m.p.n[2] == q[1]));
                }
            }
            for (d, s) in inst.iter_mut().zip(&p.now) {
                d.rows = *s;
            }
            // the card's own kernels write the pool
            let all = self.gpu.instances.as_slice::<GpuInstance>(n);
            for (d, s) in inst.iter_mut().zip(all).skip(p.now.len()) {
                d.rows = [s.xform_r0, s.xform_r1, s.xform_r2];
            }
            p.pending = self.deform.is_some();
        }
        Ok(())
    }

    /// Whether the bones and shape keys of this scene still wait for their first pose.
    pub fn wants_pose(&self) -> bool {
        self.deform.as_ref().is_some_and(|d| d.pose.0.is_empty() && d.pose.1.is_empty())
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
        d.pose.0 = rows.to_vec();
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
        d.pose.1 = weights.to_vec();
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
        // kiln patch k111: normals come with each frame's vertices, the mesh itself may have none
        m[1] = (m[1] & !inst::TANGENTS)
            | inst::NORMALS
            | inst::QUADS
            | u32::from(round) * inst::ROUND
            | u32::from(soft) * inst::SOFT
            | u32::from(lit) * inst::LIT;
        Ok(())
    }

    /// kiln patch k110, k220: the vertices of object `oi`, an ordinary mesh with its own BLAS (marked `deform`), are written like
    /// particle quads and may move within the shutter ([`ResidentScene::set_quad_steps`] with `each` = 1).
    pub fn set_moving_mesh(&mut self, oi: usize) -> Result<(), String> {
        let t = self.tlas_of(oi)? as u32;
        let (first, count) = *self.blas_verts.get(self.obj_blas[oi] as usize).ok_or("object has no BLAS")?;
        if !self.quads.iter().any(|q| q[0] == t) {
            self.quads.push([t, first, count]);
            self.prev = None;
        }
        let n = self.gpu_instance_count;
        self.gpu.instances.as_mut_slice::<GpuInstance>(n)[t as usize].meta[1] |= inst::NORMALS; // as above
        Ok(())
    }

    /// kiln patch k110: the quads of object `oi` are mist: lamp light goes on through them with little loss.
    pub fn set_mist(&mut self, oi: usize) -> Result<(), String> {
        let t = self.tlas_of(oi)?;
        let n = self.gpu_instance_count;
        self.gpu.instances.as_mut_slice::<GpuInstance>(n)[t].meta[1] |= crate::flags::MIST;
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

    /// kiln patch k110: leave these triangles of object `oi` out from the next [`ResidentScene::commit`] that builds it
    /// anew, and put back those left out before. They shrink to a point.
    pub fn cut_triangles(&mut self, oi: usize, tris: &[u32]) -> Result<(), String> {
        self.tlas_of(oi)?;
        let blas = self.obj_blas[oi];
        let (first, count) = *self.blas_tris.get(blas as usize).ok_or("object has no BLAS")?;
        if tris.iter().any(|&t| t >= count) {
            return Err(format!("the mesh has {count} triangles"));
        }
        let was = self.cut.remove(&blas).unwrap_or_default();
        if was.is_empty() && tris.is_empty() {
            return Ok(());
        }
        let (a, b) = (first as usize * 3, (first + count) as usize * 3);
        let idx = &mut self.gpu.tri_indices.as_mut_slice::<u32>(b)[a..];
        let (idx, _) = idx.as_chunks_mut::<3>();
        for (t, v) in was {
            idx[t as usize] = v;
        }
        let now = tris.iter().map(|&t| {
            let v = idx[t as usize];
            idx[t as usize] = [v[0]; 3];
            (t, v)
        });
        self.cut.insert(blas, now.collect());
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
        // kiln patch k136: what copies draw is seen, hidden or not
        protos.iter().for_each(|&o| self.copied[o] = true);
        if protos.iter().any(|&o| self.asleep[self.obj_blas[o] as usize] > 0) {
            self.gpu.accel.touch();
            self.commit(ctx)?;
        }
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
                // kiln patch m02: a graph finds its object's row of the table in the top bits
                g.meta[1] = (g.meta[1] & ((1 << ROW_SHIFT) - 1)) | inst::COPY | (t as u32) << ROW_SHIFT;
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
        // kiln patch k220: in the order of `remember_pose`: bodies, the fur that bends with them, quads
        let furs = self.strands.iter().flat_map(|b| &b.slots).filter(|s| s.now.flags[0] & 2 != 0).map(|s| s.vert_count);
        let mut at = self.deform.iter().flat_map(|d| &d.slots).map(|s| s.vert_count).chain(furs).sum::<u32>();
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
        (self.pending_deform && self.deform.is_some())
            || !self.rebuild.is_empty()
            || self.gpu.accel.needs_tlas_rebuild()
            || self.strands.as_ref().is_some_and(|b| b.pending)
    }

    /// kiln patch k126: how often the tree of a moving mesh was built anew because its pose had made it slow.
    pub fn trees_built(&self) -> u32 {
        self.trees_built
    }

    /// Apply pending updates in one submission: GPU deformation, BLAS refits, TLAS rebuild.
    /// Returns whether any GPU work ran.
    pub fn commit(&mut self, ctx: &GpuContext) -> Result<bool, String> {
        if !self.has_pending() {
            return Ok(false);
        }
        self.sleep_and_wake()?; // kiln patch k136
        let asleep = &self.asleep;
        let GpuUploadedScene { verts, accel, kiln_prev, .. } = &mut self.gpu;
        let verts: &Buffer = verts;
        let mut refit = self.rebuild.clone(); // kiln patch k90
        // kiln patch k187: trees whose memory has nothing in it yet, and those of a commit that failed (a full card)
        let woken: Vec<u32> = self.due.iter().copied().filter(|&b| asleep[b as usize] == 0).collect();
        // kiln patch k126: a refit keeps the tree of the pose it was built in; far from that pose it is slow
        let mut anew = woken.clone();
        if let (Some(d), true) = (&mut self.deform, self.pending_deform) {
            let (all, pose) = (self.tree_every.map(|n| n > 0 && self.poses % n == 0), &d.pose);
            self.poses = self.poses.wrapping_add(1);
            for s in d.slots.iter_mut().filter(|s| asleep[s.blas as usize] == 0) {
                if woken.contains(&s.blas) {
                    s.tree.iter_mut().for_each(|t| t.built(&pose.0, &pose.1));
                    continue;
                }
                if all.unwrap_or_else(|| s.tree.as_mut().is_some_and(|t| t.wants_new(&pose.0, &pose.1))) {
                    anew.push(s.blas);
                    // the fur on it lies as it does
                    let furs = self.strands.iter().flat_map(|b| &b.slots);
                    anew.extend(furs.filter(|f| f.now.flags[0] & 2 != 0 && self.obj_blas[f.body] == s.blas).map(|f| f.blas));
                }
            }
        }
        // kiln patch k185: before its first view (`rows` still 0) all ribbons of fur lie in one point, and a tree built of them stays
        // useless however often it is refitted. Such fur keeps the tree it has and gets the new one with that view.
        for f in self.strands.iter_mut().flat_map(|b| &mut b.slots).filter(|f| asleep[f.blas as usize] == 0) {
            let due = anew.contains(&f.blas);
            if f.now.rows[0][3] > 0.0 {
                if std::mem::take(&mut f.owed) && !due {
                    anew.push(f.blas);
                }
            } else if due {
                f.owed = true;
                if !woken.contains(&f.blas) {
                    anew.retain(|b| *b != f.blas);
                }
            }
        }
        self.trees_built += (anew.len() - woken.len()) as u32;
        let mut arg_sets: Vec<[Arg<'_>; 8]> = Vec::new();
        let mut dims: Vec<(usize, usize)> = Vec::new();
        let pso = match (&self.deform, self.pending_deform) {
            (Some(d), true) => {
                for s in d.slots.iter().filter(|s| asleep[s.blas as usize] == 0) {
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
                save_args.extend(p.params.iter().map(|(b, _)| [Arg::Buffer(b), Arg::Buffer(verts), Arg::Buffer(pos)]));
                passes.extend(save_args.iter().zip(&p.params).map(|(a, &(_, n))| {
                    (&p.save, a.as_slice(), DEFORM_ROW as usize, n.div_ceil(DEFORM_ROW).max(1) as usize)
                }));
            }
        }
        if let Some(p) = pso {
            passes.extend(arg_sets.iter().zip(&dims).map(|(a, &(w, h))| (p, a.as_slice(), w, h)));
        }
        // kiln patch k87: ribbons, after the surfaces they grow on.
        let mut strand_args: Vec<([Arg<'_>; 4], usize)> = Vec::new();
        if let Some(b) = &self.strands {
            for s in b.slots.iter().filter(|s| asleep[s.blas as usize] == 0).filter(|s| b.pending || (self.pending_deform && s.now.flags[0] & 2 != 0)) {
                let a = [Arg::Buffer(&s.params), Arg::Buffer(verts), Arg::Buffer(&s.points), Arg::Buffer(&s.roots)];
                strand_args.push((a, s.vert_count.div_ceil(DEFORM_ROW).max(1) as usize));
                refit.push(s.blas);
            }
            passes.extend(strand_args.iter().map(|(a, h)| (&b.pso, a.as_slice(), DEFORM_ROW as usize, *h)));
        }
        for b in &anew {
            if !self.due.contains(b) {
                self.due.push(*b); // fur that sleeps while its body gets a new tree stays here until it wakes
            }
        }
        ctx.queue.update_resident_sync(&passes, accel, &refit, &anew)?;
        self.due.retain(|b| !refit.contains(b));
        self.rebuild.clear();
        if let Some(b) = self.strands.as_mut() {
            b.pending = false;
        }
        if let Some(p) = self.prev.as_mut() {
            p.pending = false;
        }
        self.pending_deform = false;
        Ok(true)
    }
}

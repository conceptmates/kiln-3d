//! `#[repr(C)]` Unified-Memory GPU data structures matching `shaders.metal` and `ray_query.slang` byte-for-byte.
//!
//! Uses 2-level BLAS/TLAS instancing with compact indexed vertices (`32 B/vert`) and per-instance
//! transform/material/mask records (`112 B/instance`), eliminating flat world-space triangle duplication.

use crate::flags::{frame, inst};
use jolteon_cpu::env::BakedEnv;
use jolteon_cpu::sampler::parallel_for_chunks;
use jolteon_ir::{
    Camera, CameraProjection, DecalPreset, GrainKind, LightKind, Mat4, RenderConfig, Scene,
    TextureMapping, Vec2, Vec3, WearSubstrate, LOBE_ALPHA_BLEND, LOBE_ALPHA_MASK, LOBE_CULL_BACK, LOBE_TRANSMISSION, LOBE_UNLIT, PI,
};

/// TLAS hardware visibility masks (shared by Metal 3 and Vulkan 1.2).
pub const MASK_OPAQUE_SHADOW: u32 = 0x01;
pub const MASK_OPAQUE_NOSHADOW: u32 = 0x02;
pub const MASK_ALPHA_SHADOW: u32 = 0x04;
pub const MASK_ALPHA_NOSHADOW: u32 = 0x08;
pub const MASK_TRANS_SHADOW: u32 = 0x10;
pub const MASK_TRANS_NOSHADOW: u32 = 0x20;
/// Camera-invisible negative-fill flag cards / shadow blockers (skipped by primary camera rays,
/// visible to shadow rays and indirect bounces).
pub const MASK_FLAG_SHADOW: u32 = 0x40;
/// kiln patch k55: camera- and shadow-invisible objects (Blender `visible_camera` and `visible_shadow` off), seen by
/// indirect bounces only.
pub const MASK_BOUNCE_ONLY: u32 = 0x80;

/// Compact 32-byte local-space vertex (`pos_u.xyz` is consumed directly by Metal/Vulkan BLAS builders
/// with `vertexStride = 32`, `offset = 0`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GpuVertex {
    /// `xyz = local position`, `w = uv.x`.
    pub pos_u: [f32; 4],
    /// `x = oct_snorm16x2(normal)`, `y = uv.y.to_bits()`, `z = oct_snorm16x2(tangent.xyz)`,
    /// `w = tangent handedness flag (bit 0: 0 = +1.0, 1 = -1.0) | vertex colour << 1 (kiln patch c01)`.
    pub attr: [u32; 4],
}
const _: () = assert!(std::mem::size_of::<GpuVertex>() == 32);

/// 112-byte per-instance GPU shading & transform record (indexed by `instance_id` on ray hit).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GpuInstance {
    /// Object-to-world 3×4 transform rows (`[m00, m01, m02, tx]`, etc.).
    pub xform_r0: [f32; 4],
    pub xform_r1: [f32; 4],
    pub xform_r2: [f32; 4],
    /// Inverse-transpose 3×3 normal matrix rows; `.w` lanes carry `vert_offset`, `tri_offset`, `mat_override`.
    pub nrm_r0: [f32; 4],
    pub nrm_r1: [f32; 4],
    pub nrm_r2: [f32; 4],
    /// `x = packed_oid (oid | no_shadow<<30 | shadow_catcher<<31)`,
    /// `y = flags (bit0=has_normals, bit1=has_tangents, bit2=has_alpha_mask, bit3=has_transmissive)`,
    /// `z = blas_idx`, `w = hw_mask`.
    pub meta: [u32; 4],
}
const _: () = assert!(std::mem::size_of::<GpuInstance>() == 112);

/// kiln patch k84: does the scene need the `kernel_*_rich` variants (subsurface scattering)?
pub fn kiln_rich(scene: &Scene) -> bool {
    scene.materials.iter().any(|m| m.textures.kiln_sss[3] > 0.0)
}

/// Unique mesh slice descriptor for building one BLAS per referenced mesh.
#[derive(Clone, Copy, Debug)]
pub struct BlasMeshDesc {
    pub scene_mesh_idx: usize,
    pub vert_offset: usize,
    pub vert_count: usize,
    pub tri_offset: usize,
    pub tri_count: usize,
    pub opaque: bool,
    /// kiln patch k02: built with `ALLOW_UPDATE` so deformed vertices can be refit every frame.
    pub allow_update: bool,
}

/// Per-instance descriptor for building the hardware TLAS.
#[derive(Clone, Copy, Debug)]
pub struct TlasInstanceDesc {
    pub transform: Mat4,
    pub blas_index: u32,
    pub mask: u32,
    pub opaque: bool,
}

/// Per-mesh-slice copy/bake record consumed by `pack_unique_meshes_into`.
#[derive(Clone, Copy, Debug)]
pub struct MeshPackSlice {
    pub scene_mesh_idx: usize,
    /// `Some(oi)` when coalesced into a static world-space BLAS; `None` for local-space instanced BLAS.
    pub static_obj_idx: Option<usize>,
    pub vert_offset: usize,
    pub vert_count: usize,
    pub local_vert_base: u32,
    pub tri_offset: usize,
    pub tri_count: usize,
    pub mat_override: Option<u32>,
    pub oid_slot: u32,
}

/// Precomputed layout plan for zero-copy BLAS/TLAS scene upload.
pub struct InstancedScenePlan {
    pub meshes: Vec<BlasMeshDesc>,
    pub pack_slices: Vec<MeshPackSlice>,
    pub tlas_instances: Vec<TlasInstanceDesc>,
    pub gpu_instances: Vec<GpuInstance>,
    pub total_verts: usize,
    pub total_tris: usize,
    pub has_transmissive: bool,
    pub has_alpha_mask: bool,
    /// kiln patch k02: TLAS / `gpu_instances` slot of each scene object (`u32::MAX` = coalesced or hidden).
    pub obj_tlas: Vec<u32>,
}

/// 368-byte per-material GPU payload (matches `GpuMaterial` in `shaders.metal`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GpuMaterial {
    pub specular_color: [f32; 4],
    pub shader_range: [u32; 4], // first instruction, count, transmission depth bits, fuzz_roughness bits
    pub base_color_metal: [f32; 4],   // rgb, metalness
    pub spec_rough_ior_w: [f32; 4],   // roughness, ior, spec_weight, coat_weight
    pub trans_col_w: [f32; 4],        // trans_rgb, trans_weight
    pub fuzz_col_w: [f32; 4],         // fuzz_rgb, fuzz_weight
    pub emit_coat_fuzz_r: [f32; 4],   // emit_rgb * lum, coat_rough
    pub uv_xform: [f32; 4],           // offset.xy, scale.xy
    pub tex_ids_a: [i32; 4],          // base, mr, normal, occ (-1 = none)
    pub tex_ids_b: [f32; 4],          // emissive_id_bits, normal_scale, occ_strength, flags_bits
    pub alpha_uv_rot: [f32; 4],       // opacity, alpha_cutoff, uv_rotation, dispersion
    pub det0: [f32; 4],               // bevel_radius (< 0: -kiln_bevel_radius, k75), grain_kind (0..3), grain_scale, bump_amplitude
    pub det1: [f32; 4],               // smudge_roughness, smudge_scale, edge_wear, wear_radius
    pub det2: [f32; 4],               // wear_color.rgb, wear_roughness
    pub det3: [f32; 4],               // wear_bias.xyz, wear_substrate (0=Auto,1=Metal,2=Dielectric)
    pub det4: [f32; 4],               // cavity_dirt, joint_grime, joint_radius, dust
    pub det5: [f32; 4],               // dust_color.rgb, scratches
    pub det6: [f32; 4],               // scratch_depth, specular_anisotropy, specular_rotation, coat_darkening
    pub det7: [f32; 4],               // collimated_axis.xyz, eyebox_cos
    pub det8: [f32; 4],               // laser_speckle, speckle_scale, triplanar_scale, toon bits (k14 ramp id + 1, k66 rim)
    pub det9: [f32; 4],               // kiln k82: translucency colour.rgb, weight
    pub det10: [u32; 4], // kiln k82: translucency weight / colour texture id + 1, colour = base colour (0/1); k83: subsurface anisotropy bits
    pub det11: [f32; 4], // kiln k83: subsurface mean free path.rgb (m), weight
}
const _: () = assert!(std::mem::size_of::<GpuMaterial>() == 368);

/// 96-byte world-space OBB decal layer payload (matches `GpuDecal` in `shaders.metal`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GpuDecal {
    pub origin_sx: [f32; 4], // xyz = world OBB origin, w = size_x
    pub right_sy: [f32; 4],  // xyz = unit world right, w = size_y
    pub up_halfd: [f32; 4],  // xyz = unit world up, w = half_depth
    pub normal_op: [f32; 4], // xyz = unit world normal, w = opacity
    pub params0: [f32; 4],   // thickness, crinkle, peel, scuff
    pub params1: [f32; 4],   // roughness, preset (0=Silkscreen, 1=FoilSticker), texture_id, bind_oid (-1 = any)
}
const _: () = assert!(std::mem::size_of::<GpuDecal>() == 96);

/// 16-byte descriptor into the flat mipmapped RGBA8 texture heap.
/// `is_srgb` packs `(is_srgb_flag & 1) | (mip_count << 8)`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GpuTexDesc {
    pub offset: u32,
    pub width: u32,
    pub height: u32,
    pub is_srgb: u32,
}
const _: () = assert!(std::mem::size_of::<GpuTexDesc>() == 16);

/// 128-byte GPU light payload (matches `GpuLight` in `shaders.metal`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GpuLight {
    pub profile: [f32; 4],   // angular texture id, radiance scale, camera visibility, falloff smoothing
    pub pos_kind: [f32; 4],  // xyz = pos, w = kind (0=sun, 1=point, 2=spot, 3=area_rect, 4=area_disk, 5=mesh_emitter)
    pub dir_power: [f32; 4], // xyz = dir, w = power/radiance_scale
    pub up_sx: [f32; 4],     // xyz = up/right, w = size_x or radius
    pub color_sy: [f32; 4],  // rgb = color/rad, w = size_y or outer_angle or area
    pub extra: [f32; 4],     // sun/point/spot: [ang/blend, rad, prob, area]; area: [lu.xyz, prob]
    pub cdf_info: [f32; 4],  // x = pick_prob, y = cumulative_cdf, z = power_weight, w = 0
    pub shape: [f32; 4],     // x = feather (0..0.98), y = spread_rad, z = 0, w = 1 shares a shadow ray (k90)
}
const _: () = assert!(std::mem::size_of::<GpuLight>() == 128);

/// 272-byte GPU environment + world-volume header (L2 SH9 + dimensions + rotation + spec mips + fog + fog box).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GpuEnvHeader {
    pub sh_l2: [[f32; 4]; 9], // 144 B
    pub dims: [u32; 4],       // width, height, total_weight_bits, rotation_rad_bits
    pub mip_info: [u32; 4],   // mip0_offset, mip0_w, mip0_h, num_mips
    pub _pad: [u32; 4],       // bg_blur_bits, bg_exposure_scale_bits, 0, 0
    pub vol_sigma: [f32; 4],  // rgb = scatter_albedo (0..1), w = extinction density sigma_t (m^-1)
    pub vol_params: [f32; 4], // x = anisotropy g, y = max_distance, z = height_falloff k, w = height_base z0
    pub vol_emit: [f32; 4],   // rgb = volumetric emission radiance/m, w = 0
    pub vol_box_min: [f32; 4], // kiln patch k72: xyz = fog box min, w = 1 when the medium is confined to the box
    pub vol_box_max: [f32; 4], // kiln patch k72: xyz = fog box max
}
const _: () = assert!(std::mem::size_of::<GpuEnvHeader>() == 272);

/// 256-byte per-frame uniform block (matches `GpuFrameParams` in `shaders.metal`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GpuFrameParams {
    pub path_clamp: [f32; 4],       // direct, indirect, authored Cycles settings, adaptive_threshold
    pub lens: [f32; 4],             // radius, focus distance, blade count, blade rotation
    pub aperture_scale: [f32; 4],   // horizontal anamorphic scale, padding
    pub cam_pos_near: [f32; 4],
    pub cam_right_hw: [f32; 4],
    pub cam_up_hh: [f32; 4],
    pub cam_fwd_far: [f32; 4],
    pub shift_jit: [f32; 4],        // shift_x, shift_y, jit_px_x, jit_px_y
    pub dims_spp_bounces: [u32; 4], // width, height, spp, max_bounces
    pub flags_seed: [u32; 4],       // root_node/unused, num_lights, seed, frame_idx/row_offset
    pub opts: [u32; 4],             // flags(bit0=trans,bit1=alpha,bit2=area_lights), transparent_bg, use_ortho, ortho_scale_bits
    pub prev_pos_taa: [f32; 4],     // prev_cam_pos.xyz, taa_alpha (0 = disabled)
    pub prev_fwd_still: [f32; 4],   // prev_cam_fwd.xyz, is_still (1.0 or 0.0)
    pub prev_right_hw: [f32; 4],    // prev_cam_right.xyz, prev_half_w
    pub prev_up_hh: [f32; 4],       // prev_cam_up.xyz, prev_half_h
    /// kiln patch k80: one pose of a motion-blurred path-traced frame: sample range `[x, y)`, interleave | phase << 16,
    /// flags (1 on, 2 last visit).
    pub kiln_mb: [u32; 4],
    /// kiln patch k93: numbers of a panoramic lens, then eye, convergence, pole latitudes; with a ray table: its first
    /// word in the texture heap and its size (as bits).
    pub kiln_lens: [[f32; 4]; 3],
}
const _: () = assert!(std::mem::size_of::<GpuFrameParams>() == 304);

/// 32-byte parameter block for `MetalSR` v6 & `MetalRR` v7 passes.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GpuNeuralParams {
    pub dims: [u32; 4],      // in_w, in_h, out_w, out_h
    pub jit_flags: [f32; 4], // jit_x, jit_y, reset_history (0/1), step_or_spp
}
const _: () = assert!(std::mem::size_of::<GpuNeuralParams>() == 32);

/// 32-byte post-FX tonemap + CAS parameter block (matches `GpuPostParams` in `shaders.metal`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GpuPostParams {
    pub dims: [u32; 4],      // src_w, src_h, dst_w, dst_h
    pub tone_opts: [f32; 4], // exposure_scale, sharpen, transparent_bg (0/1), tonemap_mode
}
const _: () = assert!(std::mem::size_of::<GpuPostParams>() == 32);

/// 64-byte per-pixel output struct written by compute shaders -> unpacked to `RenderBuffers`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GpuPixelOut {
    pub beauty_alpha: [f32; 4], // rgb beauty, a alpha
    pub albedo_rough: [f32; 4], // rgb albedo, w roughness
    pub normal_depth: [f32; 4], // xyz normal, w depth
    pub meta: [f32; 4],         // x variance, y obj_id_bits, z bypass_bits, w shadow_hit_frac
}
const _: () = assert!(std::mem::size_of::<GpuPixelOut>() == 64);

pub struct PackedNonGeometryArrays {
    pub materials: Vec<GpuMaterial>,
    pub shader_ops: Vec<jolteon_ir::SvmOp>,
    pub tex_descs: Vec<GpuTexDesc>,
    pub tex_pixels: Vec<u8>,
    pub lights: Vec<GpuLight>,
    pub decals: Vec<GpuDecal>,
    pub num_decals: u32,
    pub env_header: GpuEnvHeader,
    pub env_pixels: Vec<[f32; 4]>,
    pub env_row_cdf: Vec<f32>,
    pub env_cond_cdf: Vec<f32>,
    pub has_transmissive: bool,
    pub has_alpha_mask: bool,
    pub has_area_lights: bool,
}

#[inline(always)]
fn oct_encode_snorm16x2(n: Vec3) -> u32 {
    let l1 = n.x.abs() + n.y.abs() + n.z.abs();
    let inv = if l1 > 1e-12 { 1.0 / l1 } else { 0.0 };
    let mut x = n.x * inv;
    let mut y = n.y * inv;
    if n.z < 0.0 {
        let ox = (1.0 - y.abs()).copysign(x);
        let oy = (1.0 - x.abs()).copysign(y);
        x = ox;
        y = oy;
    }
    let ix = (x.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16;
    let iy = (y.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16;
    (ix as u32) | ((iy as u32) << 16)
}

/// Build the 2-level BLAS/TLAS instancing plan from `Scene` without duplicating shared meshes,
/// coalescing groups of `>= 4` single-use static objects into unified world-space BLASes to
/// eliminate TLAS overlap and driver per-BLAS build overhead.
pub fn plan_instanced_scene(
    scene: &Scene,
    include_hulls: bool,
    lod_level: u8,
) -> InstancedScenePlan {
    plan_instanced_scene_dyn(scene, include_hulls, lod_level, &[], &[])
}

/// kiln patch k02: [`plan_instanced_scene`] for a resident scene. `dynamic[oi]` objects keep their own
/// TLAS instance (never coalesced into a static world-space BLAS) so their transform can change per frame;
/// `deform[oi]` objects also get a private BLAS built with `ALLOW_UPDATE` for per-frame vertex refits.
/// Missing entries mean static.
pub fn plan_instanced_scene_dyn(
    scene: &Scene,
    include_hulls: bool,
    lod_level: u8,
    dynamic: &[bool],
    deform: &[bool],
) -> InstancedScenePlan {
    let is_deform = |oi: usize| deform.get(oi).copied().unwrap_or(false);
    let is_dyn = |oi: usize| dynamic.get(oi).copied().unwrap_or(false) || is_deform(oi);
    let mat_cap = scene.materials.len().saturating_sub(1) as u32;
    let mat_is_alpha: Vec<bool> = scene
        .materials
        .iter()
        // kiln patch k42: unlit surfaces take the per-triangle path too (transparent to shadow rays).
        .map(|m| (m.pbr.flags & (LOBE_ALPHA_MASK | LOBE_ALPHA_BLEND | LOBE_CULL_BACK | LOBE_UNLIT)) != 0)
        .collect();
    let mat_is_trans: Vec<bool> = scene
        .materials
        .iter()
        .map(|m| (m.pbr.flags & LOBE_TRANSMISSION) != 0 && m.pbr.transmission_weight > 0.3)
        .collect();
    let mat_is_collimated: Vec<bool> = scene
        .materials
        .iter()
        .map(|m| m.detail.is_collimated())
        .collect();

    // 1. Collect visible objects and count per-mesh references to separate shared vs single-use meshes.
    let mut visible_objs: Vec<usize> = Vec::with_capacity(scene.objects.len());
    let mut mesh_ref_count: Vec<u32> = vec![0; scene.meshes.len()];
    for (oi, obj) in scene.objects.iter().enumerate() {
        if !obj.visible || (obj.is_collision_hull && !include_hulls) || obj.lod_level != lod_level {
            continue;
        }
        let Some(mesh) = scene.meshes.get(obj.mesh_idx) else {
            continue;
        };
        if mesh.indices.is_empty() || mesh.positions.is_empty() {
            continue;
        }
        visible_objs.push(oi);
        mesh_ref_count[obj.mesh_idx] += 1;
    }

    // Compute per-mesh intrinsic alpha/transmissive/collimated flags once.
    let mut mesh_flags_cache: Vec<Option<(bool, bool, bool)>> = vec![None; scene.meshes.len()];
    let mut get_mesh_flags = |mesh_idx: usize| -> (bool, bool, bool) {
        if let Some(f) = mesh_flags_cache[mesh_idx] {
            return f;
        }
        let mesh = &scene.meshes[mesh_idx];
        let mut m_alpha = false;
        let mut m_trans = false;
        let mut m_coll = false;
        if mesh.tri_materials.is_empty() {
            m_alpha = *mat_is_alpha.first().unwrap_or(&false);
            m_trans = *mat_is_trans.first().unwrap_or(&false);
            m_coll = *mat_is_collimated.first().unwrap_or(&false);
        } else {
            for &mi in &mesh.tri_materials {
                let idx = mi.min(mat_cap) as usize;
                if *mat_is_alpha.get(idx).unwrap_or(&false) {
                    m_alpha = true;
                }
                if *mat_is_trans.get(idx).unwrap_or(&false) {
                    m_trans = true;
                }
                if *mat_is_collimated.get(idx).unwrap_or(&false) {
                    m_coll = true;
                }
                if m_alpha && m_trans && m_coll {
                    break;
                }
            }
        }
        mesh_flags_cache[mesh_idx] = Some((m_alpha, m_trans, m_coll));
        (m_alpha, m_trans, m_coll)
    };

    // kiln patch k82: closed shapes with a translucent material (an ear, a balloon): the fast step lets light in through
    // their far wall. They keep an instance of their own, so a shadow ray can tell that wall from other objects.
    let transl = |m: u32| scene.materials.get(m.min(mat_cap) as usize).is_some_and(|m| m.pbr.diffuse_transmission_weight > 0.0);
    // kiln patch k83: a subsurface walk stays inside its own instance, so those objects keep one too.
    let sss = |m: u32| scene.materials.get(m.min(mat_cap) as usize).is_some_and(|m| m.textures.kiln_sss[3] > 0.0);
    let mut own = vec![false; scene.objects.len()];
    let mut closed: Vec<Option<bool>> = vec![None; scene.meshes.len()];
    let mut solid = vec![false; scene.objects.len()];
    for &oi in &visible_objs {
        let obj = &scene.objects[oi];
        let mesh = &scene.meshes[obj.mesh_idx];
        let uses = |f: &dyn Fn(u32) -> bool| match obj.material_override {
            Some(ov) => f(ov),
            None if mesh.tri_materials.is_empty() => f(0),
            None => mesh.tri_materials.iter().any(|&m| f(m)),
        };
        let any = uses(&transl);
        own[oi] = uses(&sss);
        solid[oi] = any && *closed[obj.mesh_idx].get_or_insert_with(|| kiln_is_closed(&mesh.positions, &mesh.indices));
    }

    // 2. Bucket single-use objects by `(mask, has_normals, has_tangents)` to coalesce `>= 4` into static BLASes.
    let can_pack_16 = mat_cap < 65_535 && visible_objs.len() * 2 < 65_535;
    let mut static_buckets: std::collections::BTreeMap<(u32, bool, bool), Vec<usize>> =
        std::collections::BTreeMap::new();
    let mut obj_info: Vec<(usize, bool, bool, u32, bool, bool)> = Vec::with_capacity(visible_objs.len());
    for &oi in &visible_objs {
        let obj = &scene.objects[oi];
        let mesh = &scene.meshes[obj.mesh_idx];
        let (m_alpha, m_trans, m_coll) = get_mesh_flags(obj.mesh_idx);
        let (inst_alpha, inst_trans, inst_coll) = if let Some(ov) = obj.material_override {
            let idx = ov.min(mat_cap) as usize;
            (
                *mat_is_alpha.get(idx).unwrap_or(&false),
                *mat_is_trans.get(idx).unwrap_or(&false),
                *mat_is_collimated.get(idx).unwrap_or(&false),
            )
        } else {
            (m_alpha, m_trans, m_coll)
        };
        let eff_shadow = obj.casts_shadow && !inst_coll;
        let mask = if !obj.visible_camera {
            if eff_shadow { MASK_FLAG_SHADOW } else { MASK_BOUNCE_ONLY }
        } else {
            match (inst_alpha, inst_trans, eff_shadow) {
                (true, _, true) => MASK_ALPHA_SHADOW,
                (true, _, false) => MASK_ALPHA_NOSHADOW,
                (false, true, true) => MASK_TRANS_SHADOW,
                (false, true, false) => MASK_TRANS_NOSHADOW,
                (false, false, true) => MASK_OPAQUE_SHADOW,
                (false, false, false) => MASK_OPAQUE_NOSHADOW,
            }
        };
        let has_normals = mesh.normals.len() == mesh.positions.len();
        let has_tangents = mesh.tangents.len() == mesh.positions.len();
        obj_info.push((oi, inst_alpha, inst_trans, mask, has_normals, has_tangents));
        // Coalesce small/medium single-use static objects (`<= 50k` tris each); leave mega-meshes
        // as individual BLASes so the GPU BVH builder can construct them concurrently.
        if can_pack_16 && mesh_ref_count[obj.mesh_idx] == 1 && mesh.indices.len() <= 50_000 && !is_dyn(oi) && !solid[oi] && !own[oi] {
            static_buckets.entry((mask, has_normals, has_tangents)).or_default().push(oi);
        }
    }

    let mut is_coalesced_obj = vec![false; scene.objects.len()];
    let mut coalesced_groups: Vec<((u32, bool, bool), Vec<usize>)> = Vec::new();
    for (key, objs) in static_buckets {
        if objs.len() >= 4 {
            for &oi in &objs {
                is_coalesced_obj[oi] = true;
            }
            coalesced_groups.push((key, objs));
        }
    }

    let mut meshes: Vec<BlasMeshDesc> = Vec::new();
    let mut pack_slices: Vec<MeshPackSlice> = Vec::new();
    let mut tlas_instances: Vec<TlasInstanceDesc> = Vec::with_capacity(visible_objs.len());
    let mut obj_tlas = vec![u32::MAX; scene.objects.len()];
    let mut gpu_instances: Vec<GpuInstance> = Vec::with_capacity(visible_objs.len());
    let mut total_verts = 0usize;
    let mut total_tris = 0usize;
    let mut any_alpha = false;
    let mut any_trans = false;

    // 3. Emit normal 2-level instanced BLASes & TLAS instances for non-coalesced objects.
    let mut mesh_to_blas: Vec<Option<usize>> = vec![None; scene.meshes.len()];
    for &(oi, inst_alpha, inst_trans, mask, has_normals, has_tangents) in &obj_info {
        if is_coalesced_obj[oi] {
            continue;
        }
        let obj = &scene.objects[oi];
        let mesh = &scene.meshes[obj.mesh_idx];
        let deformable = is_deform(oi);
        let blas_idx = if let Some(bi) = mesh_to_blas[obj.mesh_idx].filter(|_| !deformable) {
            bi
        } else {
            let bi = meshes.len();
            if !deformable {
                mesh_to_blas[obj.mesh_idx] = Some(bi);
            }
            let (m_alpha, _, _) = get_mesh_flags(obj.mesh_idx);
            let vo = total_verts;
            let to = total_tris;
            meshes.push(BlasMeshDesc {
                scene_mesh_idx: obj.mesh_idx,
                vert_offset: vo,
                vert_count: mesh.positions.len(),
                tri_offset: to,
                tri_count: mesh.indices.len(),
                opaque: !m_alpha,
                allow_update: deformable,
            });
            pack_slices.push(MeshPackSlice {
                scene_mesh_idx: obj.mesh_idx,
                static_obj_idx: None,
                vert_offset: vo,
                vert_count: mesh.positions.len(),
                local_vert_base: 0,
                tri_offset: to,
                tri_count: mesh.indices.len(),
                mat_override: None,
                oid_slot: 0,
            });
            total_verts += mesh.positions.len();
            total_tris += mesh.indices.len();
            bi
        };
        if inst_alpha {
            meshes[blas_idx].opaque = false;
        }
        any_alpha |= inst_alpha;
        any_trans |= inst_trans;

        let desc = meshes[blas_idx];
        let m = obj.transform.cols;
        let inv = obj.inv_transform.cols;
        let inst_flags = u32::from(has_normals) * inst::NORMALS
            | u32::from(has_tangents) * inst::TANGENTS
            | u32::from(inst_alpha) * inst::ALPHA
            | u32::from(inst_trans) * inst::TRANSMISSIVE
            | u32::from(solid[oi]) * inst::SOLID; // kiln patch k82
        let shadow_flag = if obj.casts_shadow { 0 } else { 1u32 << 30 };
        let packed_oid = obj.id | shadow_flag | if obj.is_shadow_catcher { 1u32 << 31 } else { 0 };
        let mat_ov = obj.material_override.map(|v| v.min(mat_cap)).unwrap_or(u32::MAX);

        obj_tlas[oi] = tlas_instances.len() as u32;
        tlas_instances.push(TlasInstanceDesc {
            transform: obj.transform,
            blas_index: blas_idx as u32,
            mask,
            opaque: !inst_alpha,
        });
        gpu_instances.push(GpuInstance {
            xform_r0: [m[0][0], m[1][0], m[2][0], m[3][0]],
            xform_r1: [m[0][1], m[1][1], m[2][1], m[3][1]],
            xform_r2: [m[0][2], m[1][2], m[2][2], m[3][2]],
            nrm_r0: [inv[0][0], inv[0][1], inv[0][2], f32::from_bits(desc.vert_offset as u32)],
            nrm_r1: [inv[1][0], inv[1][1], inv[1][2], f32::from_bits(desc.tri_offset as u32)],
            nrm_r2: [inv[2][0], inv[2][1], inv[2][2], f32::from_bits(mat_ov)],
            meta: [packed_oid, inst_flags, blas_idx as u32, mask],
        });
    }

    // 4. Emit one coalesced static world-space BLAS per bucket (`>= 4` single-use objects).
    // Append per-sub-object `packed_oid` records after `tlas_instances.len()` in `gpu_instances`.
    let tlas_total_final = tlas_instances.len() + coalesced_groups.len();
    let mut extra_oid_records: Vec<GpuInstance> = Vec::new();
    for ((mask, has_normals, has_tangents), objs) in coalesced_groups {
        let inst_alpha = mask == MASK_ALPHA_SHADOW || mask == MASK_ALPHA_NOSHADOW;
        let inst_trans = mask == MASK_TRANS_SHADOW || mask == MASK_TRANS_NOSHADOW;
        any_alpha |= inst_alpha;
        any_trans |= inst_trans;

        let blas_idx = meshes.len();
        let batch_vo = total_verts;
        let batch_to = total_tris;
        let mut batch_vc = 0usize;
        let mut batch_tc = 0usize;
        for &oi in &objs {
            let obj = &scene.objects[oi];
            let mesh = &scene.meshes[obj.mesh_idx];
            let oid_slot = (tlas_total_final + extra_oid_records.len()) as u32;
            let shadow_flag = if obj.casts_shadow { 0 } else { 1u32 << 30 };
            let packed_oid = obj.id | shadow_flag | if obj.is_shadow_catcher { 1u32 << 31 } else { 0 };
            // kiln patch k30: the record also keeps the object's world transform, so per-object data (EEVEE's
            // blend order by object origin) survives the merge into one world-space BLAS.
            let m = obj.transform.cols;
            extra_oid_records.push(GpuInstance {
                xform_r0: [m[0][0], m[1][0], m[2][0], m[3][0]],
                xform_r1: [m[0][1], m[1][1], m[2][1], m[3][1]],
                xform_r2: [m[0][2], m[1][2], m[2][2], m[3][2]],
                meta: [packed_oid, 0, 0, mask],
                ..GpuInstance::default()
            });
            pack_slices.push(MeshPackSlice {
                scene_mesh_idx: obj.mesh_idx,
                static_obj_idx: Some(oi),
                vert_offset: batch_vo + batch_vc,
                vert_count: mesh.positions.len(),
                local_vert_base: batch_vc as u32,
                tri_offset: batch_to + batch_tc,
                tri_count: mesh.indices.len(),
                mat_override: obj.material_override.map(|v| v.min(mat_cap)),
                oid_slot,
            });
            batch_vc += mesh.positions.len();
            batch_tc += mesh.indices.len();
        }
        meshes.push(BlasMeshDesc {
            scene_mesh_idx: usize::MAX,
            vert_offset: batch_vo,
            vert_count: batch_vc,
            tri_offset: batch_to,
            tri_count: batch_tc,
            opaque: !inst_alpha,
            allow_update: false,
        });
        total_verts += batch_vc;
        total_tris += batch_tc;

        // bit 4 (16u) signals merged static world-space BLAS: tri_mats packs (mat16 | oid_slot16<<16).
        let inst_flags = u32::from(has_normals) * inst::NORMALS
            | u32::from(has_tangents) * inst::TANGENTS
            | u32::from(inst_alpha) * inst::ALPHA
            | u32::from(inst_trans) * inst::TRANSMISSIVE
            | inst::STATIC;
        tlas_instances.push(TlasInstanceDesc {
            transform: Mat4::IDENTITY,
            blas_index: blas_idx as u32,
            mask,
            opaque: !inst_alpha,
        });
        gpu_instances.push(GpuInstance {
            xform_r0: [1.0, 0.0, 0.0, 0.0],
            xform_r1: [0.0, 1.0, 0.0, 0.0],
            xform_r2: [0.0, 0.0, 1.0, 0.0],
            nrm_r0: [1.0, 0.0, 0.0, f32::from_bits(batch_vo as u32)],
            nrm_r1: [0.0, 1.0, 0.0, f32::from_bits(batch_to as u32)],
            nrm_r2: [0.0, 0.0, 1.0, f32::from_bits(u32::MAX)],
            meta: [0, inst_flags, blas_idx as u32, mask],
        });
    }
    debug_assert_eq!(tlas_instances.len(), tlas_total_final);
    gpu_instances.extend(extra_oid_records);

    InstancedScenePlan {
        meshes,
        pack_slices,
        tlas_instances,
        gpu_instances,
        total_verts,
        total_tris,
        has_transmissive: any_trans,
        has_alpha_mask: any_alpha,
        obj_tlas,
    }
}

/// kiln patch c01: colour of a vertex without one (white) in `GpuVertex::attr[3]`.
pub const KILN_WHITE: u32 = 0x3fff_ffff << 1;

/// kiln patch c01: linear colour, 10 bits per channel as its square root (finer in the darks), above the tangent bit.
#[inline]
pub fn kiln_pack_color(c: [f32; 3]) -> u32 {
    let q = |v: f32| (v.clamp(0.0, 1.0).sqrt() * 1023.0 + 0.5) as u32;
    (q(c[0]) | (q(c[1]) << 10) | (q(c[2]) << 20)) << 1
}

/// Fill unique local-space (instanced) and baked world-space (coalesced static) `GpuVertex`,
/// `indices`, and `tri_mats` buffers in parallel across CPU cores.
pub fn pack_unique_meshes_into(
    scene: &Scene,
    plan: &InstancedScenePlan,
    verts_out: &mut [GpuVertex],
    indices_out: &mut [u32],
    tri_mats_out: &mut [u32],
) {
    assert!(verts_out.len() >= plan.total_verts);
    assert!(indices_out.len() >= plan.total_tris * 3);
    assert!(tri_mats_out.len() >= plan.total_tris);

    let mat_cap = scene.materials.len().saturating_sub(1) as u32;
    const VERT_CHUNK: usize = 8192;
    struct VertChunk {
        scene_mesh_idx: usize,
        static_obj_idx: Option<usize>,
        src_start: usize,
        count: usize,
        dst_offset: usize,
    }
    let mut v_chunks = Vec::new();
    for s_desc in &plan.pack_slices {
        let mut s = 0usize;
        while s < s_desc.vert_count {
            let c = (s_desc.vert_count - s).min(VERT_CHUNK);
            v_chunks.push(VertChunk {
                scene_mesh_idx: s_desc.scene_mesh_idx,
                static_obj_idx: s_desc.static_obj_idx,
                src_start: s,
                count: c,
                dst_offset: s_desc.vert_offset + s,
            });
            s += c;
        }
    }

    let vp = verts_out.as_mut_ptr() as usize;
    parallel_for_chunks(v_chunks.len(), |ci| {
        let ch = &v_chunks[ci];
        let mesh = &scene.meshes[ch.scene_mesh_idx];
        let has_n = mesh.normals.len() == mesh.positions.len();
        let has_uv = mesh.uvs.len() == mesh.positions.len();
        let has_t = mesh.tangents.len() == mesh.positions.len();
        let has_c = mesh.colors.len() == mesh.positions.len();
        let color = |vi: usize| if has_c { kiln_pack_color(mesh.colors[vi]) } else { KILN_WHITE };
        // SAFETY: Chunks partition `[0..plan.total_verts)` disjointly.
        let dst = unsafe {
            std::slice::from_raw_parts_mut((vp as *mut GpuVertex).add(ch.dst_offset), ch.count)
        };
        if let Some(oi) = ch.static_obj_idx {
            let obj = &scene.objects[oi];
            let xform = obj.transform;
            let inv = obj.inv_transform;
            for k in 0..ch.count {
                let vi = ch.src_start + k;
                let p = xform.transform_point(mesh.positions[vi]);
                let uv = if has_uv { mesh.uvs[vi] } else { Vec2::ZERO };
                let n_oct = if has_n {
                    oct_encode_snorm16x2(Mat4::transform_normal_with_inv(inv, mesh.normals[vi]))
                } else {
                    0
                };
                let (t_oct, t_sign) = if has_t {
                    let tv = mesh.tangents[vi];
                    let wt = xform.transform_vector(Vec3::new(tv[0], tv[1], tv[2])).normalize();
                    (oct_encode_snorm16x2(wt), u32::from(tv[3] < 0.0))
                } else {
                    (0, 0)
                };
                dst[k] = GpuVertex {
                    pos_u: [p.x, p.y, p.z, uv.x],
                    attr: [n_oct, uv.y.to_bits(), t_oct, t_sign | color(vi)],
                };
            }
        } else {
            for k in 0..ch.count {
                let vi = ch.src_start + k;
                let p = mesh.positions[vi];
                let uv = if has_uv { mesh.uvs[vi] } else { Vec2::ZERO };
                let n_oct = if has_n { oct_encode_snorm16x2(mesh.normals[vi]) } else { 0 };
                let (t_oct, t_sign) = if has_t {
                    let tv = mesh.tangents[vi];
                    (
                        oct_encode_snorm16x2(Vec3::new(tv[0], tv[1], tv[2])),
                        u32::from(tv[3] < 0.0),
                    )
                } else {
                    (0, 0)
                };
                dst[k] = GpuVertex {
                    pos_u: [p.x, p.y, p.z, uv.x],
                    attr: [n_oct, uv.y.to_bits(), t_oct, t_sign | color(vi)],
                };
            }
        }
    });

    // Copy indices and per-triangle materials in parallel across fixed-size triangle chunks
    // so large mega-meshes scale across all CPU cores too.
    const TRI_CHUNK: usize = 16_384;
    struct TriChunk {
        slice_idx: usize,
        src_start: usize,
        count: usize,
    }
    let mut t_chunks = Vec::with_capacity(plan.pack_slices.len());
    for (si, s_desc) in plan.pack_slices.iter().enumerate() {
        let mut s = 0usize;
        while s < s_desc.tri_count {
            let c = (s_desc.tri_count - s).min(TRI_CHUNK);
            t_chunks.push(TriChunk { slice_idx: si, src_start: s, count: c });
            s += c;
        }
    }
    let ip = indices_out.as_mut_ptr() as usize;
    let mp = tri_mats_out.as_mut_ptr() as usize;
    parallel_for_chunks(t_chunks.len(), |ci| {
        let ch = &t_chunks[ci];
        let s_desc = &plan.pack_slices[ch.slice_idx];
        let mesh = &scene.meshes[s_desc.scene_mesh_idx];
        let max_v = s_desc.vert_count.saturating_sub(1) as u32;
        let v_base = s_desc.local_vert_base;
        let is_static = s_desc.static_obj_idx.is_some();
        let oid_hi = s_desc.oid_slot << 16;
        let dst_tri_off = s_desc.tri_offset + ch.src_start;
        // SAFETY: Chunks partition `[0..plan.total_tris)` disjointly.
        let (idx_dst, mat_dst) = unsafe {
            (
                std::slice::from_raw_parts_mut(
                    (ip as *mut u32).add(dst_tri_off * 3),
                    ch.count * 3,
                ),
                std::slice::from_raw_parts_mut(
                    (mp as *mut u32).add(dst_tri_off),
                    ch.count,
                ),
            )
        };
        let tris = &mesh.indices[ch.src_start..ch.src_start + ch.count];
        for (k, &[a, b, c]) in tris.iter().enumerate() {
            idx_dst[k * 3] = v_base + a.min(max_v);
            idx_dst[k * 3 + 1] = v_base + b.min(max_v);
            idx_dst[k * 3 + 2] = v_base + c.min(max_v);
            let ti = ch.src_start + k;
            let mat = s_desc
                .mat_override
                .unwrap_or_else(|| mesh.tri_materials.get(ti).copied().unwrap_or(0).min(mat_cap));
            mat_dst[k] = if is_static { (mat & 0xFFFF) | oid_hi } else { mat };
        }
    });
}

/// Precomputed flat RGBA8 texture heap layout for zero-copy GPU upload.
pub struct TextureHeapPlan {
    pub descs: Vec<GpuTexDesc>,
    pub total_bytes: usize,
}

/// kiln patch k15: mip levels of a `w` x `h` texture, level 0 down to 1 x 1.
///
/// ```
/// assert_eq!(jolteon_gpu::upload::kiln_mip_levels(1024, 256), 11);
/// assert_eq!(jolteon_gpu::upload::kiln_mip_levels(1, 1), 1);
/// ```
pub fn kiln_mip_levels(w: u32, h: u32) -> u32 {
    32 - w.max(h).max(1).leading_zeros()
}

/// kiln patch k15: RGBA8 bytes of mip levels 1.. of a `w` x `h` texture.
fn kiln_mip_tail_bytes(w: u32, h: u32) -> usize {
    let (mut w, mut h, mut n) = (w, h, 0usize);
    for _ in 1..kiln_mip_levels(w, h) {
        (w, h) = ((w / 2).max(1), (h / 2).max(1));
        n += (w as usize) * (h as usize) * 4;
    }
    n
}

/// kiln patch k15: fill levels 1.. after level 0 in `px` with 2x2 box-filtered mips (sRGB textures averaged in
/// linear light, alpha linearly; odd sizes clamp the second tap).
fn kiln_build_mips(px: &mut [u8], w: u32, h: u32, srgb: bool) {
    let dec: Vec<f32> = (0..256)
        .map(|i| {
            let c = i as f32 / 255.0;
            if !srgb {
                c
            } else if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
        .collect();
    const ENC_N: usize = 4096;
    let enc: Vec<u8> = (0..=ENC_N)
        .map(|i| {
            let l = i as f32 / ENC_N as f32;
            let c = if !srgb {
                l
            } else if l <= 0.0031308 {
                l * 12.92
            } else {
                1.055 * l.powf(1.0 / 2.4) - 0.055
            };
            (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
        })
        .collect();
    let (mut sw, mut sh, mut src) = (w as usize, h as usize, 0usize);
    for _ in 1..kiln_mip_levels(w, h) {
        let (dw, dh) = ((sw / 2).max(1), (sh / 2).max(1));
        let dst = src + sw * sh * 4;
        for y in 0..dh {
            let (y0, y1) = ((2 * y).min(sh - 1), (2 * y + 1).min(sh - 1));
            for x in 0..dw {
                let (x0, x1) = ((2 * x).min(sw - 1), (2 * x + 1).min(sw - 1));
                let taps = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(tx, ty)| src + (ty * sw + tx) * 4);
                let o = dst + (y * dw + x) * 4;
                for c in 0..3 {
                    let l: f32 = taps.iter().map(|&t| dec[px[t + c] as usize]).sum::<f32>() * 0.25;
                    px[o + c] = enc[((l * ENC_N as f32) + 0.5) as usize];
                }
                let a: u32 = taps.iter().map(|&t| px[t + 3] as u32).sum();
                px[o + 3] = ((a + 2) / 4) as u8;
            }
        }
        (sw, sh, src) = (dw, dh, dst);
    }
}

/// kiln patch k93: bytes of the ray table.
fn kiln_table_bytes(scene: &Scene) -> usize {
    scene.kiln_rays.as_ref().map_or(0, |t| std::mem::size_of_val(&t.rays[..]))
}

/// Compute flat RGBA8 texture descriptors and total byte count without copying any pixels. kiln patch k15: each
/// full RGBA8 texture is followed by its mip chain, and `is_srgb` carries the level count in bits 8..
pub fn plan_texture_heap(scene: &Scene) -> TextureHeapPlan {
    let mut descs = Vec::with_capacity(scene.textures.len().max(1));
    // kiln patch k93: a custom camera's ray table comes first
    let mut offset = kiln_table_bytes(scene);
    let first = offset;
    for tex in &scene.textures {
        let byte_len = if !tex.rgba8.is_empty() {
            tex.rgba8.len()
        } else {
            (tex.width as usize) * (tex.height as usize) * 4
        };
        let full = byte_len > 0 && byte_len == (tex.width as usize) * (tex.height as usize) * 4;
        let levels = if full { kiln_mip_levels(tex.width, tex.height) } else { 1 };
        descs.push(GpuTexDesc {
            offset: offset as u32,
            width: tex.width,
            height: tex.height,
            is_srgb: u32::from(tex.is_srgb) | (levels << 8),
        });
        offset += byte_len + if full { kiln_mip_tail_bytes(tex.width, tex.height) } else { 0 };
    }
    if descs.is_empty() {
        descs.push(GpuTexDesc { offset: first as u32, width: 1, height: 1, is_srgb: 0 });
        offset += 4;
    }
    TextureHeapPlan {
        descs,
        total_bytes: offset.max(4),
    }
}

/// Copy all scene textures directly into a pre-sized GPU buffer in parallel (zero intermediate `Vec<u8>`).
pub fn pack_textures_into(scene: &Scene, plan: &TextureHeapPlan, dst: &mut [u8]) {
    assert!(dst.len() >= plan.total_bytes);
    let first = kiln_table_bytes(scene);
    if let Some(t) = &scene.kiln_rays {
        let numbers = t.rays.iter().flatten().flatten();
        for (d, v) in dst[..first].as_chunks_mut::<4>().0.iter_mut().zip(numbers) {
            *d = v.to_le_bytes();
        }
    }
    if scene.textures.is_empty() {
        dst[first..first + 4].copy_from_slice(&[255, 255, 255, 255]);
        return;
    }
    let dst_ptr = dst.as_mut_ptr() as usize;
    parallel_for_chunks(scene.textures.len(), |ti| {
        let tex = &scene.textures[ti];
        let off = plan.descs[ti].offset as usize;
        let byte_len = if !tex.rgba8.is_empty() {
            tex.rgba8.len()
        } else {
            (tex.width as usize) * (tex.height as usize) * 4
        };
        let mips = (plan.descs[ti].is_srgb >> 8) > 1;
        let tail = if mips { kiln_mip_tail_bytes(tex.width, tex.height) } else { 0 };
        // SAFETY: Each texture owns a disjoint `[off .. off + byte_len + tail)` slice in `dst` (level 0 + mips).
        let all = unsafe { std::slice::from_raw_parts_mut((dst_ptr as *mut u8).add(off), byte_len + tail) };
        let slice = &mut all[..byte_len];
        if !tex.rgba8.is_empty() {
            slice.copy_from_slice(&tex.rgba8);
        } else if !tex.rgba32f.is_empty() {
            for (out, &v) in slice.iter_mut().zip(tex.rgba32f.iter()) {
                *out = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        } else {
            slice.fill(255);
        }
        if mips {
            kiln_build_mips(all, tex.width, tex.height, tex.is_srgb);
        }
    });
}

/// Pack materials, textures, power-CDF lights, and environment buffers.
pub fn pack_scene_non_geometry_only(
    scene: &Scene,
    env: &BakedEnv,
    plan_has_trans: bool,
    plan_has_alpha: bool,
) -> PackedNonGeometryArrays {
    let tex_plan = plan_texture_heap(scene);
    let mut tex_pixels = vec![0u8; tex_plan.total_bytes];
    pack_textures_into(scene, &tex_plan, &mut tex_pixels);
    let mut packed = pack_scene_metadata_only(scene, env, plan_has_trans, plan_has_alpha);
    packed.tex_descs = tex_plan.descs;
    packed.tex_pixels = tex_pixels;
    packed
}

/// kiln patch k49: Blender EEVEE's default refraction thickness per material, used by the fast mode's
/// raytraced refraction (0 for materials without transmission).
///
/// When a material has no Thickness output, EEVEE models the inside of a refractive object as a sphere whose
/// diameter is the smallest world-space side of the object's bounding box (object scale times the mesh's local
/// box; `eevee_shader.cc`, `nodetree_thickness`). Thickness is per object there; a material shared by objects
/// of different sizes takes the smallest of them here.
///
/// ```
/// use jolteon_ir::{Mat4, Material, Mesh, OpenPbrParams, Scene, SceneObject, Vec3};
/// let mut scene = Scene::default();
/// let mut pbr = OpenPbrParams::default();
/// pbr.transmission_weight = 1.0;
/// let glass = scene.add_material(Material::from_pbr("glass", pbr));
/// let mesh = Mesh {
///     positions: vec![Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0), Vec3::new(1.0, -1.0, 1.0)],
///     indices: vec![[0, 1, 2]],
///     tri_materials: vec![glass],
///     ..Default::default()
/// };
/// let mi = scene.add_mesh(mesh);
/// let mut obj = SceneObject::new(0, "glass", mi);
/// obj.set_transform(Mat4::from_scale(Vec3::new(0.1, 0.2, 0.3)));
/// scene.add_object(obj);
/// let t = jolteon_gpu::upload::kiln_refraction_thickness(&scene);
/// assert!((t[glass as usize] - 0.2).abs() < 1e-6);
/// ```
pub fn kiln_refraction_thickness(scene: &Scene) -> Vec<f32> {
    let mut t = vec![f32::INFINITY; scene.materials.len()];
    let refractive = |m: usize| {
        scene.materials.get(m).is_some_and(|mat| (mat.pbr.flags & LOBE_TRANSMISSION) != 0 && mat.pbr.transmission_weight > 1e-4)
    };
    for obj in scene.objects.iter().filter(|o| o.visible) {
        let Some(mesh) = scene.meshes.get(obj.mesh_idx) else { continue };
        if !mesh.bounds.is_valid() {
            continue;
        }
        let ext = mesh.bounds.max - mesh.bounds.min;
        let col = |i: usize| Vec3::new(obj.transform.cols[i][0], obj.transform.cols[i][1], obj.transform.cols[i][2]).len();
        let thick = (ext.x * col(0)).min(ext.y * col(1)).min(ext.z * col(2));
        let mut apply = |m: usize| {
            if refractive(m) {
                t[m] = t[m].min(thick);
            }
        };
        match obj.material_override {
            Some(m) => apply(m as usize),
            None => {
                let mut seen: Vec<u32> = Vec::new();
                for &m in &mesh.tri_materials {
                    if !seen.contains(&m) {
                        seen.push(m);
                        apply(m as usize);
                    }
                }
            }
        }
    }
    t.iter().map(|&v| if v.is_finite() { v.max(0.0) } else { 0.0 }).collect()
}

/// kiln patch k02: GPU materials + SVM ops for `scene.materials`, and whether any material is
/// transmissive / alpha-tested (these two flags select instance masks, so flipping them needs a re-plan).
pub fn pack_materials(scene: &Scene) -> (Vec<GpuMaterial>, Vec<jolteon_ir::SvmOp>, bool, bool) {
    let mut has_transmissive = false;
    let mut has_alpha_mask = false;
    let mut shader_ops = Vec::new();
    let mut materials = Vec::with_capacity(scene.materials.len().max(1));
    let kiln_thick = kiln_refraction_thickness(scene);
    for (mat_i, mat) in scene.materials.iter().enumerate() {
        let p = &mat.pbr;
        if (p.flags & LOBE_TRANSMISSION) != 0 && p.transmission_weight > 0.3 {
            has_transmissive = true;
        }
        if (p.flags & (LOBE_ALPHA_MASK | LOBE_ALPHA_BLEND | LOBE_CULL_BACK | LOBE_UNLIT)) != 0 {
            has_alpha_mask = true;
        }
        let mt = &mat.textures;
        let tid = |o: Option<u32>| o.map(|v| v as i32).unwrap_or(-1);
        let offset = shader_ops.len() as u32;
        let count = mat.svm.len().min(jolteon_ir::shader::MAX_OPS);
        shader_ops.extend_from_slice(&mat.svm[..count]);
        let det = &mat.detail;
        let grain_kind = match det.grain_kind {
            GrainKind::None => 0.0,
            GrainKind::CastStipple => 1.0,
            GrainKind::BeadBlast => 2.0,
            GrainKind::FoilCrinkle => 3.0,
        };
        let wear_substrate = match det.wear_substrate {
            WearSubstrate::Auto => 0.0,
            WearSubstrate::Metal => 1.0,
            WearSubstrate::Dielectric => 2.0,
        };
        let triplanar_scale = match mt.mapping {
            TextureMapping::Uv => 0.0,
            TextureMapping::Triplanar { scale } => scale.max(1e-4),
        };
        let coll_ax = Vec3::from_array(det.collimated_axis);
        let coll_len = coll_ax.len();
        let coll_norm = if coll_len > 1e-4 { coll_ax * (1.0 / coll_len) } else { Vec3::ZERO };
        materials.push(GpuMaterial {
            // kiln patch k49: .w = EEVEE refraction thickness (`kiln_refraction_thickness`).
            specular_color: [p.specular_color[0], p.specular_color[1], p.specular_color[2], kiln_thick[mat_i]],
            shader_range: [
                offset,
                count as u32,
                p.transmission_depth.to_bits(),
                p.fuzz_roughness.to_bits(),
            ],
            base_color_metal: [p.base_color[0], p.base_color[1], p.base_color[2], p.base_metalness],
            spec_rough_ior_w: [
                p.specular_roughness.clamp(0.01, 1.0),
                p.specular_ior,
                p.specular_weight,
                p.coat_weight,
            ],
            trans_col_w: [
                p.transmission_color[0],
                p.transmission_color[1],
                p.transmission_color[2],
                p.transmission_weight,
            ],
            fuzz_col_w: [p.fuzz_color[0], p.fuzz_color[1], p.fuzz_color[2], p.fuzz_weight],
            emit_coat_fuzz_r: [
                p.emission_color[0] * p.emission_luminance,
                p.emission_color[1] * p.emission_luminance,
                p.emission_color[2] * p.emission_luminance,
                p.coat_roughness.clamp(0.01, 1.0),
            ],
            uv_xform: [
                mt.uv_transform.offset[0],
                mt.uv_transform.offset[1],
                mt.uv_transform.scale[0],
                mt.uv_transform.scale[1],
            ],
            tex_ids_a: [
                tid(mt.base_color),
                tid(mt.metallic_roughness),
                tid(mt.normal),
                tid(mt.occlusion),
            ],
            tex_ids_b: [
                f32::from_bits(tid(mt.emissive) as u32),
                mt.normal_scale,
                mt.occlusion_strength,
                f32::from_bits(p.flags),
            ],
            alpha_uv_rot: [p.opacity, p.alpha_cutoff, mt.uv_transform.rotation, p.transmission_dispersion],
            // kiln patch k75: Cycles' Bevel node radius travels negative in jolteon's bevel slot.
            det0: [
                if det.kiln_bevel_radius > 0.0 { -det.kiln_bevel_radius } else { det.bevel_radius },
                grain_kind,
                det.grain_scale,
                det.bump_amplitude,
            ],
            det1: [det.smudge_roughness, det.smudge_scale, det.edge_wear, det.wear_radius],
            det2: [det.wear_color[0], det.wear_color[1], det.wear_color[2], det.wear_roughness],
            det3: [det.wear_bias[0], det.wear_bias[1], det.wear_bias[2], wear_substrate],
            det4: [det.cavity_dirt, det.joint_grime, det.joint_radius, det.dust],
            det5: [det.dust_color[0], det.dust_color[1], det.dust_color[2], det.scratches],
            det6: [det.scratch_depth, p.specular_anisotropy, p.specular_rotation, p.coat_darkening],
            det7: [coll_norm.x, coll_norm.y, coll_norm.z, det.eyebox_cos],
            det8: [
                det.laser_speckle,
                det.speckle_scale,
                triplanar_scale,
                f32::from_bits(kiln_toon_bits(tid(mt.kiln_toon_ramp), mt.kiln_toon_rim)),
            ],
            det9: {
                let c = mt.kiln_transl_rgb.unwrap_or(p.base_color);
                [c[0], c[1], c[2], p.diffuse_transmission_weight.clamp(0.0, 1.0)]
            },
            det10: [
                (tid(mt.kiln_transl_weight) + 1) as u32,
                (tid(mt.kiln_transl_color) + 1) as u32,
                u32::from(mt.kiln_transl_rgb.is_none()),
                mt.kiln_sss[4].to_bits(),
            ],
            det11: [mt.kiln_sss[0], mt.kiln_sss[1], mt.kiln_sss[2], mt.kiln_sss[3]],
        });
    }
    if shader_ops.is_empty() {
        shader_ops.push(jolteon_ir::SvmOp::default());
    }

    (materials, shader_ops, has_transmissive, has_alpha_mask)
}

/// kiln patch k02: GPU lights with the power-weighted CDF, and whether any area light is present.
pub fn pack_lights(scene: &Scene) -> (Vec<GpuLight>, bool) {
    // 3. Lights with power-weighted CDF (suns weighted 20x, matching CPU LightSampler)
    let mut lights = Vec::with_capacity(scene.lights.len().max(1));
    let mut has_area_lights = false;
    let weights: Vec<f32> = scene
        .lights
        .iter()
        .map(|l| {
            let w = match l.kind {
                LightKind::Sun { .. } => l.color.luminance() * l.power * 20.0,
                _ => l.color.luminance() * l.power,
            };
            w.max(1e-4)
        })
        .collect();
    let total_w: f32 = weights.iter().sum::<f32>().max(1e-5);
    let mut cdf_acc = 0.0f32;
    let n_lights = scene.lights.len();
    for (li, l) in scene.lights.iter().enumerate() {
        let prob = (weights[li] / total_w).max(1e-6);
        cdf_acc += prob;
        let cdf = if li + 1 == n_lights { 1.0 } else { cdf_acc.min(1.0) };
        let cdf_info = [prob, cdf, weights[li], 0.0];
        let rad = l.radiance();
        let (id, scale) = l.angular_profile.map_or((-1.0, 0.0), |(id, scale)| (id as f32, scale));
        let profile = [id, scale, u8::from(l.visible_camera) as f32, l.falloff_smooth];
        let feather = l.feather.clamp(0.0, 0.98);
        match l.kind {
            LightKind::Sun { angular_diameter_rad } => lights.push(GpuLight {
                profile,
                pos_kind: [0.0, 0.0, 0.0, 0.0],
                dir_power: [l.dir.x, l.dir.y, l.dir.z, l.power],
                up_sx: [l.up.x, l.up.y, l.up.z, angular_diameter_rad],
                color_sy: [l.color.x * l.power, l.color.y * l.power, l.color.z * l.power, 0.0],
                extra: [angular_diameter_rad, 0.0, prob, 1.0],
                cdf_info,
                shape: [0.0, PI, 0.0, l.shadow_group as u8 as f32],
            }),
            LightKind::Point { radius } => lights.push(GpuLight {
                profile,
                pos_kind: [l.pos.x, l.pos.y, l.pos.z, 1.0],
                dir_power: [0.0, 0.0, -1.0, l.power],
                up_sx: [0.0, 0.0, 1.0, radius],
                color_sy: [rad.x, rad.y, rad.z, 0.0],
                extra: [0.0, radius, prob, 1.0],
                cdf_info,
                shape: [0.0, PI, 0.0, l.shadow_group as u8 as f32],
            }),
            LightKind::Spot { radius, outer_angle_rad, blend } => lights.push(GpuLight {
                profile,
                pos_kind: [l.pos.x, l.pos.y, l.pos.z, 2.0],
                dir_power: [l.dir.x, l.dir.y, l.dir.z, l.power],
                up_sx: [l.up.x, l.up.y, l.up.z, radius],
                color_sy: [rad.x, rad.y, rad.z, outer_angle_rad],
                extra: [blend, radius, prob, 1.0],
                cdf_info,
                shape: [0.0, PI, 0.0, l.shadow_group as u8 as f32],
            }),
            LightKind::AreaRect { size_x, size_y, spread_rad } => {
                has_area_lights = true;
                let (lr, lu, ln) = l.area_frame();
                lights.push(GpuLight {
                    profile,
                    pos_kind: [l.pos.x, l.pos.y, l.pos.z, if l.mesh_emitter { 5.0 } else { 3.0 }],
                    dir_power: [ln.x, ln.y, ln.z, l.power],
                    up_sx: [lr.x, lr.y, lr.z, size_x],
                    color_sy: [rad.x, rad.y, rad.z, size_y],
                    extra: [lu.x, lu.y, lu.z, prob],
                    cdf_info,
                    shape: [feather, spread_rad, 0.0, l.shadow_group as u8 as f32],
                });
            }
            LightKind::AreaDisk { radius, spread_rad } => {
                has_area_lights = true;
                let (lr, lu, ln) = l.area_frame();
                lights.push(GpuLight {
                    profile,
                    pos_kind: [l.pos.x, l.pos.y, l.pos.z, 4.0],
                    dir_power: [ln.x, ln.y, ln.z, l.power],
                    up_sx: [lr.x, lr.y, lr.z, radius],
                    color_sy: [rad.x, rad.y, rad.z, PI * radius * radius],
                    extra: [lu.x, lu.y, lu.z, prob],
                    cdf_info,
                    shape: [feather, spread_rad, 0.0, l.shadow_group as u8 as f32],
                });
            }
        }
    }

    (lights, has_area_lights)
}

/// Pack materials, power-CDF lights, and environment buffers without touching texture pixels
/// (pairs with zero-copy `plan_texture_heap` + `pack_textures_into`).
pub fn pack_scene_metadata_only(
    scene: &Scene,
    env: &BakedEnv,
    plan_has_trans: bool,
    plan_has_alpha: bool,
) -> PackedNonGeometryArrays {
    let tex_descs = Vec::new();
    let tex_pixels = Vec::new();

    // 2. Materials + 3. Lights (kiln patch k02: moved into pack_materials / pack_lights so a resident
    // scene can repack them in place every frame)
    let (materials, shader_ops, mat_trans, mat_alpha) = pack_materials(scene);
    let has_transmissive = plan_has_trans || mat_trans;
    let has_alpha_mask = plan_has_alpha || mat_alpha;
    let (lights, has_area_lights) = pack_lights(scene);

    // 4. Environment (base HDR + contiguous 5-mip prefiltered specular pyramid; disable redundant 2D CDF NEE for constant/black skies)
    let mut sh_l2 = [[0.0f32; 4]; 9];
    for i in 0..9 {
        sh_l2[i] = [env.sh_l2[i].x, env.sh_l2[i].y, env.sh_l2[i].z, 0.0];
    }
    let skip_env_nee = matches!(scene.env.preset, jolteon_ir::EnvPreset::Solid(_))
        || env.pixels.iter().all(|p| p.luminance() <= 1e-5);
    let env_tw = if skip_env_nee { 0.0f32 } else { env.total_weight };
    let mip0_offset = env.pixels.len() as u32;
    let (mip0_w, mip0_h) = env.spec_mips.first().map_or((0, 0), |m| (m.0 as u32, m.1 as u32));
    let num_mips = env.spec_mips.len() as u32;
    let total_mip_px: usize = env.spec_mips.iter().map(|m| m.2.len()).sum();
    let mut env_pixels: Vec<[f32; 4]> = Vec::with_capacity(env.pixels.len() + total_mip_px);
    for c in &env.pixels {
        env_pixels.push([c.x, c.y, c.z, 0.0]);
    }
    for (_, _, mip_pix) in &env.spec_mips {
        for c in mip_pix {
            env_pixels.push([c.x, c.y, c.z, 0.0]);
        }
    }
    let vol = scene.volume;
    let vol_col = vol.clamped_color();
    let env_header = GpuEnvHeader {
        sh_l2,
        dims: [
            env.width as u32,
            env.height as u32,
            env_tw.to_bits(),
            env.rotation_rad.to_bits(),
        ],
        mip_info: [mip0_offset, mip0_w, mip0_h, num_mips],
        // kiln patch k48: z = the world's reflect sky strength (`shaders.metal` kiln_reflect_sky; 0 = off).
        _pad: [env.bg_blur.to_bits(), env.bg_exposure_scale.to_bits(), scene.kiln_world_reflect.max(0.0).to_bits(), 0],
        vol_sigma: [vol_col.x, vol_col.y, vol_col.z, vol.density.max(0.0)],
        vol_params: [
            vol.clamped_anisotropy(),
            vol.effective_max_distance(),
            vol.height_falloff.max(0.0),
            vol.height_base,
        ],
        vol_emit: [vol.emission.x.max(0.0), vol.emission.y.max(0.0), vol.emission.z.max(0.0), 0.0],
        vol_box_min: vol.bounds.map_or([0.0; 4], |(lo, _)| [lo.x, lo.y, lo.z, 1.0]),
        vol_box_max: vol.bounds.map_or([0.0; 4], |(_, hi)| [hi.x, hi.y, hi.z, 0.0]),
    };

    // 3b. World-space OBB Decals
    let mut decals: Vec<GpuDecal> = Vec::with_capacity(scene.decals.len().max(1));
    for layer in &scene.decals {
        let Some(anchor) = scene.decal_anchors.get(layer.anchor_idx) else {
            continue;
        };
        if (layer.texture_id as usize) >= scene.textures.len() {
            continue;
        }
        let mut origin = anchor.origin;
        let mut right = anchor.right;
        let mut up = anchor.up;
        let mut normal = anchor.normal;
        let mut sx = anchor.size.x.max(1e-5);
        let mut sy = anchor.size.y.max(1e-5);
        let mut sz = anchor.size.z;
        let bind_oid: i32 = if let Some(boi) = anchor.bind_obj_idx {
            let Some(obj) = scene.objects.get(boi) else {
                continue;
            };
            if anchor.bind_world_from_local.cols != obj.transform.cols {
                let m = obj.transform * anchor.bind_world_from_local.inverse();
                origin = m.transform_point(anchor.origin);
                let rw = m.transform_vector(anchor.right);
                let uw = m.transform_vector(anchor.up);
                let nw = m.transform_vector(anchor.normal);
                let rl = rw.len().max(1e-6);
                let ul = uw.len().max(1e-6);
                let nl = nw.len().max(1e-6);
                right = rw * (1.0 / rl);
                up = uw * (1.0 / ul);
                normal = nw * (1.0 / nl);
                sx *= rl;
                sy *= ul;
                sz *= nl;
            }
            obj.id as i32
        } else if let Some(ref tpart) = anchor.target_part {
            match scene.objects.iter().find(|o| o.name == *tpart) {
                Some(o) => o.id as i32,
                None => continue,
            }
        } else {
            -1
        };
        let min_half = if anchor.bind_obj_idx.is_some() { 0.0032 } else { 1e-4 };
        let half_d = (sz * 0.5).max(min_half);
        let preset_f = match layer.preset {
            DecalPreset::Silkscreen => 0.0,
            DecalPreset::FoilSticker => 1.0,
        };
        decals.push(GpuDecal {
            origin_sx: [origin.x, origin.y, origin.z, sx],
            right_sy: [right.x, right.y, right.z, sy],
            up_halfd: [up.x, up.y, up.z, half_d],
            normal_op: [normal.x, normal.y, normal.z, layer.opacity],
            params0: [layer.thickness_m, layer.crinkle, layer.peel, layer.scuff],
            params1: [layer.roughness, preset_f, layer.texture_id as f32, bind_oid as f32],
        });
    }
    let num_decals = decals.len() as u32;
    if decals.is_empty() {
        decals.push(GpuDecal::default());
    }

    PackedNonGeometryArrays {
        materials,
        shader_ops,
        tex_descs,
        tex_pixels,
        lights,
        decals,
        num_decals,
        env_header,
        env_pixels,
        env_row_cdf: env.row_cdf.clone(),
        env_cond_cdf: env.cond_cdf.clone(),
        has_transmissive,
        has_alpha_mask,
        has_area_lights,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_frame_params(
    cam: &Camera,
    cfg: &RenderConfig,
    root_node: u32,
    num_lights: u32,
    has_transmissive: bool,
    has_alpha_mask: bool,
    has_area_lights: bool,
    frame_idx: u32,
    jit_px: (f32, f32),
    prev_cam: Option<&Camera>,
    taa_alpha: f32,
    is_still: bool,
) -> GpuFrameParams {
    let aspect = cfg.width as f32 / cfg.height.max(1) as f32;
    let (r, u, f) = cam.basis();
    let half_h = (cam.fov_y_deg * 0.5 * PI / 180.0).tan();
    let half_w = half_h * aspect;
    // kiln patch k93: opts.z = 0 perspective, 1 orthographic, 2 panoramic lens, 3 ray table
    let mut kiln_lens = [[0.0; 4]; 3];
    let (use_ortho, ortho_scale) = match cam.projection {
        CameraProjection::Perspective => (0u32, 1.0f32),
        CameraProjection::Orthographic { ortho_scale } => (1u32, ortho_scale),
        CameraProjection::Lens(l) => {
            let p = l.p;
            kiln_lens = [
                [p[0], p[1], p[2], p[3]],
                [p[4], p[5], p[6], p[7]],
                [l.eye, l.converge, l.poles[0], l.poles[1]],
            ];
            (2, f32::from_bits(l.kind))
        }
        CameraProjection::Rays { size } => {
            kiln_lens[0] = [0.0, f32::from_bits(size[0]), f32::from_bits(size[1]), 0.0];
            (3, 0.0)
        }
    };
    let (p_pos, p_r, p_u, p_f, p_hw, p_hh) = if let Some(pc) = prev_cam {
        let (pr, pu, pf) = pc.basis();
        let phh = (pc.fov_y_deg * 0.5 * PI / 180.0).tan();
        let phw = phh * aspect;
        (pc.pos, pr, pu, pf, phw, phh)
    } else {
        (cam.pos, r, u, f, half_w, half_h)
    };
    let adaptive_thr = if cfg.spp >= 16 && cfg.adaptive_threshold > 0.0 {
        cfg.adaptive_threshold
    } else {
        0.0
    };
    let sh_spp = if cfg.shadow_samples > 0 {
        cfg.shadow_samples.clamp(1, 16)
    } else if cfg.engine == jolteon_ir::RenderEngineKind::Fast {
        2
    } else {
        1
    };
    GpuFrameParams {
        path_clamp: [0.0, cfg.indirect_clamp, 0.0, adaptive_thr],
        lens: [cam.aperture_radius(), cam.focus_distance, cam.aperture_blades as f32, cam.aperture_rotation],
        aperture_scale: [1.0 / cam.aperture_ratio.max(0.01), sh_spp as f32, 0.0, 0.0],
        cam_pos_near: [cam.pos.x, cam.pos.y, cam.pos.z, cam.z_near],
        cam_right_hw: [r.x, r.y, r.z, half_w],
        cam_up_hh: [u.x, u.y, u.z, half_h],
        cam_fwd_far: [f.x, f.y, f.z, cam.z_far],
        shift_jit: [cam.shift_x, cam.shift_y, jit_px.0, jit_px.1],
        dims_spp_bounces: [cfg.width, cfg.height, cfg.spp.max(1), cfg.max_bounces],
        flags_seed: [root_node, num_lights, cfg.seed, frame_idx],
        opts: [
            u32::from(has_transmissive) * frame::TRANSMISSIVE
                | u32::from(has_alpha_mask) * frame::ALPHA_MASK
                | u32::from(has_area_lights) * frame::AREA_LIGHTS,
            u32::from(cfg.transparent_bg),
            use_ortho,
            ortho_scale.to_bits(),
        ],
        prev_pos_taa: [p_pos.x, p_pos.y, p_pos.z, taa_alpha],
        prev_fwd_still: [p_f.x, p_f.y, p_f.z, if is_still { 1.0 } else { 0.0 }],
        prev_right_hw: [p_r.x, p_r.y, p_r.z, p_hw],
        prev_up_hh: [p_u.x, p_u.y, p_u.z, p_hh],
        kiln_mb: [0; 4],
        kiln_lens,
    }
}

/// kiln patch k02: 64-byte parameter block of `kernel_kiln_deform` (one per deformable mesh).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KilnDeformParams {
    /// `x = vert_count, y = dst vertex offset (GpuVertex index), z = rest vertex offset, w = joint matrix base`.
    pub counts: [u32; 4],
    /// `x = morph target count, y = morph weight base, z = morph delta base (in target-vertex units), w = flags`
    /// (`bit0` skinned, `bit1` write normals, `bit2` write tangents).
    pub morph_flags: [u32; 4],
    /// `x = dispatch row width (threads per row)`.
    pub dispatch: [u32; 4],
    pub _pad: [u32; 4],
}
const _: () = assert!(std::mem::size_of::<KilnDeformParams>() == 64);

/// kiln patch k81: an instance one shutter slice earlier (`GpuKilnPrev` in `shaders.metal`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KilnPrevInstance {
    /// Object-to-world rows.
    pub rows: [[f32; 4]; 3],
    /// `x = 1` when deformed, `y` = first vertex in the saved positions, `z` = first vertex in the vertex buffer.
    pub meta: [u32; 4],
}
const _: () = assert!(std::mem::size_of::<KilnPrevInstance>() == 64);

/// kiln patch k91: one dispatch of `kernel_kiln_particle_move` (`GpuKilnMover` in `shaders.metal`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KilnMover {
    pub n: [u32; 4],
    pub o: [u32; 4],
    pub s: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<KilnMover>() == 48);

/// kiln patch k94: a mesh copy as `kernel_kiln_copies` reads it (`GpuKilnCopy` in `shaders.metal`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KilnCopy {
    /// Object-to-world rows.
    pub rows: [[f32; 4]; 3],
    /// Prototype (`u32::MAX` = none), colour, look, 0.
    pub what: [u32; 4],
}
const _: () = assert!(std::mem::size_of::<KilnCopy>() == 64);

/// kiln patch k02: rewrite the object-to-world rows and normal matrix of an instanced `GpuInstance`,
/// keeping the vertex / triangle offsets, material override and flags it already carries.
pub fn set_gpu_instance_transform(inst: &mut GpuInstance, m: &jolteon_ir::Mat4) {
    let c = m.cols;
    let inv = m.inverse().cols;
    inst.xform_r0 = [c[0][0], c[1][0], c[2][0], c[3][0]];
    inst.xform_r1 = [c[0][1], c[1][1], c[2][1], c[3][1]];
    inst.xform_r2 = [c[0][2], c[1][2], c[2][2], c[3][2]];
    inst.nrm_r0 = [inv[0][0], inv[0][1], inv[0][2], inst.nrm_r0[3]];
    inst.nrm_r1 = [inv[1][0], inv[1][1], inv[1][2], inst.nrm_r1[3]];
    inst.nrm_r2 = [inv[2][0], inv[2][1], inv[2][2], inst.nrm_r2[3]];
}

/// kiln patch k02: CPU reference of the oct encoding `kernel_kiln_deform` uses for normals and tangents.
pub fn kiln_oct_encode(n: Vec3) -> u32 {
    oct_encode_snorm16x2(n)
}

#[cfg(test)]
mod kiln_mip_tests {
    use super::*;
    use jolteon_ir::Texture2D;

    #[test]
    fn heap_mips_are_box_filtered_in_linear_light() {
        let mut scene = Scene::default();
        // 4 x 2 sRGB: left half black, right half white; alpha 0 / 255.
        let mut px = Vec::new();
        for _y in 0..2 {
            for x in 0..4 {
                let v = if x < 2 { 0 } else { 255 };
                px.extend_from_slice(&[v, v, v, v]);
            }
        }
        scene.add_texture(Texture2D::from_rgba8("t", 4, 2, px, true));
        let plan = plan_texture_heap(&scene);
        assert_eq!(plan.descs[0].is_srgb, 1 | (3 << 8));
        assert_eq!(plan.total_bytes, (8 + 2 + 1) * 4);
        let mut heap = vec![0u8; plan.total_bytes];
        pack_textures_into(&scene, &plan, &mut heap);
        // Level 1 (2 x 1): black, white. Level 2 (1 x 1): linear 0.5 -> sRGB 188, alpha 128.
        assert_eq!(&heap[32..40], &[0, 0, 0, 0, 255, 255, 255, 255]);
        assert_eq!(&heap[40..44], &[188, 188, 188, 128]);
    }
}

/// kiln patch k82: does the mesh enclose a volume? Edges are matched by position (exports split vertices along seams) and
/// up to 5 % of them may be open (a head without a neck); leaf cards and sheets have far more.
fn kiln_is_closed(pos: &[Vec3], tris: &[[u32; 3]]) -> bool {
    let key = |v: u32| pos.get(v as usize).map_or([0; 3], |p| [p.x + 0.0, p.y + 0.0, p.z + 0.0].map(f32::to_bits));
    let mut ids = std::collections::HashMap::new();
    let mut id = |v: u32| {
        let n = ids.len() as u32;
        *ids.entry(key(v)).or_insert(n)
    };
    let mut edges: std::collections::HashMap<(u32, u32), u32> = std::collections::HashMap::new();
    for t in tris {
        let [a, b, c] = t.map(&mut id);
        for (a, b) in [(a, b), (b, c), (c, a)] {
            if a != b {
                *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            }
        }
    }
    let open = edges.values().filter(|&&n| n == 1).count();
    !edges.is_empty() && open * 20 <= edges.len()
}

/// kiln patch k66: the toon word in `det8.w` (read as bits): ramp texture id + 1 in the low 16 bits (0 = no toon),
/// rim width x 255 in bits 16..23. The top byte stays 0, so the word is never a NaN pattern.
fn kiln_toon_bits(tex: i32, rim: f32) -> u32 {
    let id = (tex + 1) as u32;
    if tex < 0 || id > 0xFFFF {
        return 0;
    }
    id | (((rim.clamp(0.0, 1.0) * 255.0).round() as u32) << 16)
}

#[cfg(test)]
mod kiln_toon_tests {
    use super::kiln_toon_bits;

    #[test]
    fn toon_word_keeps_ramp_id_and_rim() {
        assert_eq!(kiln_toon_bits(-1, 0.5), 0);
        assert_eq!(kiln_toon_bits(0, 0.0), 1);
        let w = kiln_toon_bits(41, 0.3);
        assert_eq!(w & 0xFFFF, 42);
        assert!((((w >> 16) & 0xFF) as f32 / 255.0 - 0.3).abs() < 0.5 / 255.0);
        assert_eq!(kiln_toon_bits(7, 1.0) >> 24, 0);
        assert!(!f32::from_bits(kiln_toon_bits(65534, 1.0)).is_nan());
    }
}

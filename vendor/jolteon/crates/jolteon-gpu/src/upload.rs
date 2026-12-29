//! `#[repr(C)]` Unified-Memory GPU data structures matching `shaders.metal` and `ray_query.slang` byte-for-byte.
//!
//! Uses 2-level BLAS/TLAS instancing with compact indexed vertices (`32 B/vert`) and per-instance
//! transform/material/mask records (`112 B/instance`), eliminating flat world-space triangle duplication.

use crate::flags::{frame, inst};
use jolteon_cpu::env::BakedEnv;
use jolteon_cpu::sampler::parallel_for_chunks;
use jolteon_ir::{
    Camera, CameraProjection, DecalPreset, GrainKind, LightKind, Mat4, RenderConfig, Scene,
    TextureMapping, Vec2, Vec3, WearSubstrate, LOBE_ALPHA_BLEND, LOBE_ALPHA_MASK, LOBE_CLEAR_SHADOW, LOBE_CULL_BACK, LOBE_GRAPH_GLASS, LOBE_TRANSMISSION, LOBE_UNLIT, PI,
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
    /// `x = packed_oid (oid | holdout<<30 | shadow_catcher<<31)`,
    /// `y = flags (bit0=has_normals, bit1=has_tangents, bit2=has_alpha_mask, bit3=has_transmissive)`,
    /// `z = blas_idx`, `w = EEVEE thickness` (f32, kiln patch m07).
    pub meta: [u32; 4],
}
const _: () = assert!(std::mem::size_of::<GpuInstance>() == 112);

/// kiln patch k84: does the scene need the `kernel_*_rich` variants (subsurface scattering, water, uneven fog, bodies of fog, strands, Gaussian splats)?
pub fn kiln_rich(scene: &Scene) -> bool {
    let f = &scene.kiln_fog;
    let world = scene.volume.is_active() && f.noise[0] > 0.0;
    // k110: a weight below 0 is water
    world || f.land.is_some() || f.clouds.is_some() || scene.kiln_splats || !scene.kiln_strands.is_empty() || !f.bodies.is_empty() || scene.materials.iter().any(|m| m.textures.kiln_sss[3] != 0.0 || m.textures.kiln_coat[2].is_some() || kiln_layered(m))
}

/// kiln patch k223: does the material have fuzz, a thin film, rough matte, or a coat that is not clear lacquer of index 1.5?
pub fn kiln_layered(m: &jolteon_ir::Material) -> bool {
    let p = &m.pbr;
    (p.fuzz_weight > 1e-3 && p.flags & jolteon_ir::LOBE_ASHIKHMIN_VELVET == 0)
        || p.thin_film_weight > 1e-3
        || p.base_diffuse_roughness > 1e-5
        || p.coat_color != [1.0; 3]
        || p.coat_ior != 1.5
        || p.flags & jolteon_ir::LOBE_OPEN_COAT != 0
}

/// kiln patch k155: the parts of the path tracer that a build can lack, in the order of the bits of `KILN_PARTS` (`KILN_PART`,
/// `KILN_ALSO` and `KILN_SURE` in `shaders.metal`), and whether a scene needs them.
pub const PARTS: [(&str, fn(&Scene) -> bool); 20] = [
    ("fog", |s| s.volume.is_active() || !s.kiln_fog.bodies.is_empty() || s.kiln_fog.land.is_some()),
    // of the renderer below: relief, wear, dust, scratches, decals
    ("detail", |s| {
        let on = |d: &jolteon_ir::SurfaceDetail| {
            [d.bevel_radius, d.kiln_bevel_radius, d.bump_amplitude, d.smudge_roughness, d.edge_wear, d.cavity_dirt, d.joint_grime, d.dust, d.scratches].iter().any(|v| *v != 0.0)
        };
        !s.decals.is_empty() || s.materials.iter().any(|m| on(&m.detail))
    }),
    ("bevel", |s| s.materials.iter().any(|m| m.detail.kiln_bevel_radius != 0.0)),
    ("matte", |s| s.objects.iter().any(|o| o.kiln_holdout || o.is_shadow_catcher)),
    ("toon", |s| s.materials.iter().any(|m| m.textures.kiln_toon_ramp.is_some())),
    ("hologram", |s| s.materials.iter().any(|m| m.detail.collimated_axis != [0.0; 3])),
    ("program", |s| s.materials.iter().any(|m| !m.svm.is_empty())),
    // light rays that pass glass and take its colour: never with Blender's limits (k56)
    ("tinted_shadow", |s| s.cycles_sampling.is_none()),
    // the switches KILN_PT_QMC and KILN_PT_AUX (k97, k98)
    ("trial", |_| false), // `kiln_parts`
    ("hair", |s| !s.kiln_strands.is_empty()),
    ("skin", |s| s.materials.iter().any(|m| m.textures.kiln_sss[3] > 0.0)),
    ("uneven", |s| s.volume.is_active() && s.kiln_fog.noise[0] > 0.0),
    ("clouds", |s| s.kiln_fog.clouds.is_some()),
    ("land", |s| s.kiln_fog.land.is_some()),
    ("splats", |s| s.kiln_splats),
    ("bodies", |s| !s.kiln_fog.bodies.is_empty()),
    ("particles", |_| false), // known from what was uploaded: `kiln_parts` too
    ("coat", |s| s.materials.iter().any(|m| m.textures.kiln_coat != [None; 3])),
    ("water", |s| s.materials.iter().any(|m| m.textures.kiln_sss[3] < 0.0)), // k110
    ("layers", |s| s.materials.iter().any(kiln_layered)), // k223
];

const fn mask(parts: &[usize]) -> u32 {
    let (mut m, mut i) = (0, 0);
    while i < parts.len() {
        m |= 1 << parts[i];
        i += 1;
    }
    m
}

/// kiln patch k160: the path tracers that there are, and the parts they have. A scene takes the first one that has all it needs. Few,
/// because the graphics card's driver compiles each for up to a minute or two when it is first used.
pub const BUILDS: [(&str, u32); 7] = [
    ("lean", 0),
    ("fur", mask(&[9, 10, 17])),
    ("film", mask(&[0, 6, 9, 10, 11, 17])),
    ("sparks", mask(&[0, 6, 16])),
    ("plain", mask(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 17])),
    ("whole", mask(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 19])),
    // k110: its own, so the others stay as small and quick as without water
    ("sea", mask(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19])),
];

/// Is one of the switches for tried things set, by the names of its variables?
pub fn kiln_trial(set: impl Fn(&str) -> bool) -> bool {
    ["KILN_PT_QMC", "KILN_PT_AUX"].into_iter().any(set)
}

/// The parts of the path tracer that the scene needs, at any time: nothing that `PARTS` looks at can have keys (`Prop` in
/// kiln-ir), and what appears later (fog bodies, smoke, hair, hidden objects) is in the scene from the start.
pub fn kiln_parts(scene: &Scene, particles: bool, trial: bool) -> u32 {
    let needs = |i: &usize| PARTS[*i].1(scene) || (particles && PARTS[*i].0 == "particles") || (trial && PARTS[*i].0 == "trial");
    (0..PARTS.len()).filter(needs).fold(0, |m, i| m | 1 << i)
}

/// The first of [`BUILDS`] that has the parts `need`.
pub fn kiln_build(need: u32) -> usize {
    BUILDS.iter().position(|b| need & !b.1 == 0).unwrap_or(BUILDS.len() - 1)
}

/// Materials whose triangles are looked at one by one: their objects are in the alpha groups of the ray masks.
const ALPHA_GROUP: u32 = LOBE_ALPHA_MASK | LOBE_ALPHA_BLEND | LOBE_CULL_BACK | LOBE_UNLIT | LOBE_CLEAR_SHADOW;

/// kiln patch k142: is all that `build_instanced_scene_plan` puts in the alpha groups made of BLEND materials?
pub fn kiln_blend_only(scene: &Scene) -> bool {
    let any = |f: u32| scene.materials.iter().any(|m| m.pbr.flags & f != 0);
    let last = scene.materials.len().saturating_sub(1) as u32;
    // more than 1.5: the camera ray takes it for solid (`tri_passes_alpha_mask` with 2.5)
    let blends = |m: &jolteon_ir::Material| m.pbr.flags & LOBE_ALPHA_BLEND != 0 && m.pbr.opacity <= 1.5;
    // (in an alpha group, all BLEND) of the materials in use
    let of = |ms: &[u32]| {
        ms.iter().filter_map(|&m| scene.materials.get(m.min(last) as usize)).fold((false, true), |(a, b), m| {
            (a || m.pbr.flags & ALPHA_GROUP != 0, b && blends(m))
        })
    };
    let mut meshes: Vec<Option<(bool, bool)>> = vec![None; scene.meshes.len()];
    any(LOBE_ALPHA_BLEND)
        && scene.objects.iter().all(|o| {
            let (alpha, blend) = match (o.material_override, scene.meshes.get(o.mesh_idx)) {
                (Some(m), _) => of(&[m]),
                (None, None) => return true,
                (None, Some(mesh)) if mesh.tri_materials.is_empty() => of(&[0]),
                (None, Some(mesh)) => *meshes[o.mesh_idx].get_or_insert_with(|| of(&mesh.tri_materials)),
            };
            // a shadow catcher is never in the alpha groups (k117)
            !alpha || blend && !o.is_shadow_catcher
        })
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

/// 416-byte per-material GPU payload (matches `GpuMaterial` in `shaders.metal`).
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
    pub det12: [u32; 4], // kiln k175: clear coat: weight / roughness / normal texture id + 1, normal scale bits
    pub det13: [f32; 4], // kiln k223: clear coat: colour.rgb, index (0: no layers, `kiln_layered`)
    pub det14: [f32; 4], // kiln k223: thin film: weight, thickness (nm), index; roughness of the matte part
}
const _: () = assert!(std::mem::size_of::<GpuMaterial>() == 416);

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
/// `is_srgb` packs `(is_srgb_flag & 1) | sampler bits 1..5 (kiln patch m18, `Texture2D::sampler`) | (mip_count << 8)`.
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
    pub cdf_info: [f32; 4],  // x = pick_prob, y = cumulative_cdf, z = power_weight, w = set of objects it is for, 0 = all (k104)
    pub shape: [f32; 4],     // x = feather (0..0.98), y = spread_rad, z = 1 casts no shadow (k100), w = 1 shares a shadow ray (k90), -1 is in the mirrored sky too (k215)
}
const _: () = assert!(std::mem::size_of::<GpuLight>() == 128);

/// kiln patch k86: a body of fog.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuVolume {
    pub rows: [[f32; 4]; 3], // world -> unit shape (-1..1)
    pub col: [f32; 4],       // rgb = albedo, w = density
    pub par: [f32; 4],       // anisotropy, shape, soft edge, noise amount
    pub nse: [f32; 4],       // drift (m), 1 / noise size
}

/// kiln patch k86: the part of [`GpuEnvHeader`] that follows the scene's time and moving objects.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuFog {
    pub noise: [f32; 4], // world fog: drift (m), noise amount
    pub more: [f32; 4],  // 1 / noise size, number of bodies, bounces beyond the first, 0
    pub bodies: [GpuVolume; jolteon_ir::KilnFog::MAX_BODIES],
    pub glow_info: [f32; 4], // kiln patch k115: number of `glow`; k118: 1 = there is clear glass; k119: where the table of sharp edges is in the triangle materials (bits, 0 = off); k120: where the splats start in the sky's pixels (bits, 0 = none)
    pub glow: [GpuGlow; MAX_GLOWS],
    pub drift: [f32; 4],       // kiln patch k125: how far the clouds have drifted, x and y
}

/// kiln patch k115: a sphere around an object that glows; rays from fog aim at it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuGlow {
    pub ball: [f32; 4],  // middle, radius
    pub light: [f32; 4], // brightness
}

/// More glowing objects than this share the last sphere.
pub const MAX_GLOWS: usize = 16;

/// kiln patch k153: the materials of the meshes that were asked for, each once. A scene that moves packs its fog for every
/// pose; going through all triangles of all meshes again took 18 ms of each. Good as long as the meshes stay the same.
#[derive(Default)]
pub struct MeshMaterials(Vec<Option<Vec<u32>>>);

impl MeshMaterials {
    fn of(&mut self, scene: &Scene, mesh: usize) -> &[u32] {
        if self.0.len() <= mesh {
            self.0.resize(mesh + 1, None);
        }
        self.0[mesh].get_or_insert_with(|| {
            let mut all: Vec<u32> = vec![];
            for m in scene.meshes.get(mesh).into_iter().flat_map(|m| &m.tri_materials) {
                if all.last() != Some(m) && !all.contains(m) {
                    all.push(*m);
                }
            }
            all
        })
    }
}

/// kiln patch k115: the spheres around everything that glows, the strongest first; none without fog. A sphere only says where
/// to look: what is outside of one (a deformed mesh, a copy) is still found, with more grain.
fn pack_glows(scene: &Scene, seen: &mut MeshMaterials) -> Vec<GpuGlow> {
    let fog = scene.volume.density > 0.0 || scene.kiln_fog.bodies.iter().any(|b| b.visible && b.volume[0] > 0.0);
    let own = |m: &jolteon_ir::Material| m.pbr.emission_luminance.max(0.0) * m.pbr.emission_color.iter().fold(0.0f32, |a, c| a.max(*c));
    // kiln patch m22: a graph that makes the emission leaves the material's own as it was, mostly black
    let glow = |m: &jolteon_ir::Material| m.kiln_graph.as_ref().and_then(|g| g.light).unwrap_or_else(|| own(m));
    // kiln patch k149: an unlit surface lights nothing (k101), so a ray aimed at it is lost, and a sky ball took most of them
    let glow = |m: &jolteon_ir::Material| if m.pbr.flags & LOBE_UNLIT != 0 { 0.0 } else { glow(m) };
    let of: Vec<f32> = if fog { scene.materials.iter().map(glow).collect() } else { vec![] };
    if !of.iter().any(|g| *g > 1e-5) {
        return vec![];
    }
    let of = |m: u32| of.get(m as usize).copied().unwrap_or(0.0);
    let mut by_mesh = vec![None; scene.meshes.len()];
    let mut all: Vec<GpuGlow> = vec![];
    for (i, o) in scene.objects.iter().enumerate().filter(|(_, o)| o.visible) {
        let Some(known) = by_mesh.get_mut(o.mesh_idx) else { continue };
        let own = || *known.get_or_insert_with(|| seen.of(scene, o.mesh_idx).iter().fold(0.0f32, |a, m| a.max(of(*m))));
        let light = o.material_override.map_or_else(own, of);
        if light <= 1e-5 {
            continue;
        }
        let b = scene.object_bounds(i);
        let r = 0.5 * (b.max - b.min).len();
        if r > 0.0 && r.is_finite() {
            let c = (b.min + b.max) * 0.5;
            all.push(GpuGlow { ball: [c.x, c.y, c.z, r], light: [light, 0.0, 0.0, 0.0] });
        }
    }
    let power = |g: &GpuGlow| g.light[0] * g.ball[3] * g.ball[3];
    all.sort_by(|a, b| power(b).total_cmp(&power(a)));
    if all.len() > MAX_GLOWS {
        let rest = all.split_off(MAX_GLOWS - 1);
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for g in &rest {
            (0..3).for_each(|a| (lo[a], hi[a]) = (lo[a].min(g.ball[a] - g.ball[3]), hi[a].max(g.ball[a] + g.ball[3])));
        }
        let r = 0.5 * (0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f32>().sqrt();
        let c = [0, 1, 2].map(|a| 0.5 * (lo[a] + hi[a]));
        let light = rest.iter().map(power).sum::<f32>() / (r * r);
        all.push(GpuGlow { ball: [c[0], c[1], c[2], r], light: [light, 0.0, 0.0, 0.0] });
    }
    all
}

/// kiln patch k102: `float4`s of one grid of densities, and the step in which `GpuEnvHeader::vol_box_max.w` counts.
pub const GRID_PIXELS: usize = jolteon_ir::KilnFogGrid::SIDE.pow(3) / 4;
pub const GRID_ALIGN: usize = 1024;

/// kiln patch k118: whether light rays have to ask for the tint of glass on their way.
pub fn kiln_clear_glass(scene: &Scene) -> bool {
    scene.materials.iter().any(|m| m.pbr.flags & LOBE_CLEAR_SHADOW != 0)
}

/// kiln patch k86: the fog of `scene` at its `kiln_fog.time`.
pub fn pack_fog(scene: &Scene) -> GpuFog {
    pack_fog_again(scene, &mut MeshMaterials::default())
}

/// kiln patch k153: [`pack_fog`] for a scene whose meshes were looked through before.
pub fn pack_fog_again(scene: &Scene, seen: &mut MeshMaterials) -> GpuFog {
    let f = &scene.kiln_fog;
    // amount, size, wind -> drift, 1 / size
    let noise = |n: &[f32]| [n[2] * f.time, n[3] * f.time, n[4] * f.time, 1.0 / n[1].max(1e-3)];
    let w = noise(&f.noise);
    let mut g = GpuFog { noise: [w[0], w[1], w[2], f.noise[0].clamp(0.0, 1.0)], ..Default::default() };
    let mut n = 0;
    for (i, b) in f.bodies.iter().enumerate().filter(|(_, b)| b.visible && b.volume[0] > 0.0).take(g.bodies.len()) {
        let mut v = b.volume;
        // kiln patch s03: a box of cells with smoke and heat
        if let Some(gi) = f.gas.iter().position(|x| x.body == i) {
            let x = &f.gas[gi];
            let most = x.peak[0] + x.flame * x.peak[1];
            if x.cells.is_empty() || most <= 0.0 {
                continue;
            }
            let at: usize = f.gas[..gi].iter().map(|x| jolteon_ir::KilnGrid::words(x.cells.len())).sum();
            g.bodies[n] = GpuVolume {
                rows: x.unit_rows(&b.transform),
                col: [v[1].clamp(0.0, 1.0), v[2].clamp(0.0, 1.0), v[3].clamp(0.0, 1.0), most],
                par: [v[4].clamp(-0.95, 0.95), 4.0, x.flame, 0.0],
                // whole numbers a float holds exactly: at most 256 cells a side
                nse: [at as f32, ((x.n[0] - 1) | (x.n[1] - 1) << 8 | (x.n[2] - 1) << 16) as f32, x.peak[0], x.peak[1]],
            };
            n += 1;
            continue;
        }
        let mut soft = v[5].clamp(0.0, 1.0);
        if let Some(k) = b.grid {
            if k.peak <= 0.0 {
                continue;
            }
            v[0] *= k.peak;
            (0..3).for_each(|c| v[1 + c] *= k.rgb[c]);
            // 6 bits a side and the slot: a whole number that a float holds exactly
            let side = |a: usize| k.dims[a].clamp(1, jolteon_ir::KilnFogGrid::SIDE as u32) - 1;
            soft = (side(0) | side(1) << 6 | side(2) << 12 | k.slot << 18) as f32;
        }
        g.bodies[n] = GpuVolume {
            rows: b.unit_rows(),
            col: [v[1].clamp(0.0, 1.0), v[2].clamp(0.0, 1.0), v[3].clamp(0.0, 1.0), v[0]],
            par: [v[4].clamp(-0.95, 0.95), b.shape as f32, soft, v[6].clamp(0.0, 1.0)],
            nse: noise(&v[6..11]),
        };
        n += 1;
    }
    if let Some(c) = &f.clouds {
        g.drift = [c.wind[0] * f.time % c.tile, c.wind[1] * f.time % c.tile, 0.0, 0.0];
    }
    // how far the world's fog reaches from its middle, like `kiln_body_reach` in shaders.metal (height fog: as a layer
    // with the same fog above each other)
    let vol = &scene.volume;
    let mut inv = vol.bounds.map_or([0.0f32; 3], |(lo, hi)| (hi - lo).to_array().map(|l| 2.0 / l.max(1e-3)));
    inv[2] = inv[2].max(2.0 * vol.height_falloff);
    let reach = 3.0 / inv.iter().sum::<f32>().max(1e-6);
    g.more = [w[3], n as f32, f.bounces as f32, reach.min(vol.effective_max_distance())];
    let glows = pack_glows(scene, seen);
    g.glow_info[0] = glows.len() as f32;
    g.glow_info[1] = f32::from(u8::from(kiln_clear_glass(scene)));
    g.glow[..glows.len()].copy_from_slice(&glows);
    g
}

/// kiln patch s03: what follows the environment block in its buffer: per grid the colours of its heat, then its cells.
pub fn pack_grids(scene: &Scene) -> Vec<u32> {
    let mut w = Vec::with_capacity(scene.kiln_fog.room);
    for g in &scene.kiln_fog.gas {
        w.extend(g.ramp.iter().flatten().map(|v| v.to_bits()));
        w.extend(g.cells.chunks(2).map(|c| {
            let b = c.get(1).copied().unwrap_or_default();
            u32::from_le_bytes([c[0][0], c[0][1], b[0], b[1]])
        }));
    }
    w
}

const _: () = assert!(std::mem::size_of::<GpuEnvHeader>() == 476 * 4, "`kv_word` in shaders.metal starts behind the header");

/// kiln patch s03: room for the environment block, and the grids behind it.
fn env_words(scene: &Scene) -> Vec<u32> {
    let mut w = vec![0; std::mem::size_of::<GpuEnvHeader>() / 4];
    w.extend(pack_grids(scene));
    w.resize(w.len().max(std::mem::size_of::<GpuEnvHeader>() / 4 + scene.kiln_fog.room), 0);
    w
}

/// 1904-byte GPU environment + world-volume header (L2 SH9, twice + dimensions + rotation + spec mips + fog + fog box + bodies + glows).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GpuEnvHeader {
    pub sh_l2: [[f32; 4]; 9],    // 144 B
    pub sh_shine: [[f32; 4]; 9], // kiln patch k216: `BakedEnv::sh_shine`, in shaders.metal the second half of `sh_l2`
    pub dims: [u32; 4],       // width, height, total_weight_bits, rotation_rad_bits
    pub mip_info: [u32; 4],   // mip0_offset, mip0_w, mip0_h, num_mips
    pub _pad: [u32; 4],       // bg_blur_bits, bg_exposure_scale_bits, kiln_world_reflect bits, kiln_graph_parts
    pub vol_sigma: [f32; 4],  // rgb = scatter_albedo (0..1), w = extinction density sigma_t (m^-1)
    pub vol_params: [f32; 4], // x = anisotropy g, y = max_distance, z = height_falloff k, w = height_base z0
    pub vol_emit: [f32; 4],   // rgb = volumetric emission radiance/m, w = 1 when the scene has strands (kiln k87)
    pub vol_box_min: [f32; 4], // kiln patch k72: xyz = fog box min, w = 1 when the medium is confined to the box
    pub vol_box_max: [f32; 4], // kiln patch k72: xyz = fog box max
    pub fog: GpuFog,           // kiln patch k86
    pub land: [f32; 4],        // kiln patch k123: where the map of the ground starts in the sky's pixels (bits, 0 = none), no haze above this height
    pub land_map: [f32; 4],    // kiln patch k123: x, y of its corner, cells per metre in x and y
    pub cloud: [[f32; 4]; 6],  // kiln patch k125: see `GpuEnvHeader` in shaders.metal
    pub lit: [f32; 4],         // kiln patch k128: z = 1 + index of the sun whose disc is seen; k132: x = where the room starts in the sky's pixels (bits, 0 = none)
}
const _: () = assert!(std::mem::size_of::<GpuEnvHeader>() == 1904);

/// kiln patch k214: what `GpuEnvHeader` says of the light of a sky: `sh_l2` and `sh_shine`, and the weight in `dims` (0 = no ray is
/// sent to it).
pub(crate) fn pack_env(cfg: &jolteon_ir::EnvConfig, env: &BakedEnv) -> ([[[f32; 4]; 9]; 2], f32) {
    let mut sh = [&env.sh_l2, &env.sh_shine].map(|t| t.map(|c| [c.x, c.y, c.z, 0.0]));
    sh[0][0][3] = env.sun_clamp; // kiln patch m08
    let skip_env_nee = matches!(cfg.preset, jolteon_ir::EnvPreset::Solid(_)) || env.pixels.iter().all(|p| p.luminance() <= 1e-5);
    (sh, if skip_env_nee { 0.0 } else { env.total_weight })
}

/// kiln patch k214: its pixels, then those of its blurred copies.
pub(crate) fn env_px(env: &BakedEnv) -> impl Iterator<Item = [f32; 4]> + '_ {
    env.pixels.iter().chain(env.spec_mips.iter().skip(1).flat_map(|m| &m.2)).map(|c| [c.x, c.y, c.z, 0.0])
}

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
    /// kiln patch s03: what the buffer of `env_header` is made of, the grids of smoke behind it.
    pub env_words: Vec<u32>,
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
        // kiln patch k42: unlit surfaces take the per-triangle path too (transparent to shadow rays); k118: clear glass.
        .map(|m| (m.pbr.flags & ALPHA_GROUP) != 0)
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
        let (verts, tris) = mesh.drawn();
        if verts == 0 || tris == 0 {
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
    // kiln patch k83: a subsurface walk stays inside its own instance, so those objects keep one too. k110: and water.
    let sss = |m: u32| scene.materials.get(m.min(mat_cap) as usize).is_some_and(|m| m.textures.kiln_sss[3] != 0.0);
    // kiln patch k188: glass by a graph is solid to shadow rays, but a ray that meets it asks what else lies in that place.
    let by_graph = |m: u32| scene.materials.get(m.min(mat_cap) as usize).is_some_and(|m| m.pbr.flags & LOBE_GRAPH_GLASS != 0);
    // kiln patch k150: light rays pass through unlit surfaces (k42), so an object with nothing else stays out of their search.
    // Clear glass (k118) does not: they look for its tint.
    let lit = |m: u32| scene.materials.get(m.min(mat_cap) as usize).is_none_or(|m| m.pbr.flags & (LOBE_UNLIT | LOBE_CLEAR_SHADOW) != LOBE_UNLIT);
    let mut own = vec![false; scene.objects.len()];
    let mut solid = vec![false; scene.objects.len()];
    let mut unlit = vec![false; scene.objects.len()];
    let mut glass = vec![false; scene.objects.len()];
    // kiln patch k138: a mesh is looked through once, not once for each object that has it; the closed ones all at once
    let mut mats: Vec<Option<Vec<u32>>> = vec![None; scene.meshes.len()];
    let mut ask = vec![false; scene.meshes.len()];
    for &oi in &visible_objs {
        let obj = &scene.objects[oi];
        let mats = mats[obj.mesh_idx].get_or_insert_with(|| kiln_mesh_mats(&scene.meshes[obj.mesh_idx]));
        let uses = |f: &dyn Fn(u32) -> bool| match obj.material_override {
            Some(ov) => f(ov),
            None if mats.is_empty() => f(0),
            None => mats.iter().any(|&m| f(m)),
        };
        solid[oi] = uses(&transl);
        ask[obj.mesh_idx] |= solid[oi];
        glass[oi] = uses(&by_graph);
        own[oi] = glass[oi] || uses(&sss); // not merged with solid things: each hit on the group would ask for glass
        unlit[oi] = !uses(&lit);
    }
    let ask: Vec<usize> = (0..ask.len()).filter(|&i| ask[i]).collect();
    let found: Vec<std::sync::OnceLock<bool>> = ask.iter().map(|_| Default::default()).collect();
    parallel_for_chunks(ask.len(), |k| {
        let mesh = &scene.meshes[ask[k]];
        let _ = found[k].set(mesh.kiln_ribbons.is_none() && kiln_is_closed(&mesh.positions, &mesh.indices));
    });
    let mut closed = vec![false; scene.meshes.len()];
    ask.iter().zip(&found).for_each(|(&i, f)| closed[i] = f.get() == Some(&true));
    visible_objs.iter().for_each(|&oi| solid[oi] &= closed[scene.objects[oi].mesh_idx]);

    // 2. Bucket single-use objects by `(mask, alpha, transmissive, has_normals, has_tangents)` to coalesce `>= 4` into static BLASes.
    // kiln patch k186: among things that the camera does not see the mask alone does not tell which are cut out.
    type Bucket = (u32, bool, bool, bool, bool);
    let can_pack_16 = mat_cap < 65_535 && visible_objs.len() * 2 < 65_535;
    let mut static_buckets: std::collections::BTreeMap<Bucket, Vec<usize>> =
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
        let mask = if obj.is_shadow_catcher && obj.visible_camera {
            // kiln patch k117: it shades others, but the rays that look for shadows on catchers leave out this bit
            MASK_OPAQUE_NOSHADOW | if eff_shadow { MASK_FLAG_SHADOW } else { 0 }
        } else if !obj.visible_camera {
            if eff_shadow { MASK_FLAG_SHADOW } else { MASK_BOUNCE_ONLY }
        } else {
            match (inst_alpha, inst_trans, eff_shadow) {
                (true, _, true) if !unlit[oi] => MASK_ALPHA_SHADOW,
                (true, _, _) => MASK_ALPHA_NOSHADOW,
                (false, true, true) => MASK_TRANS_SHADOW,
                (false, true, false) => MASK_TRANS_NOSHADOW,
                (false, false, true) => MASK_OPAQUE_SHADOW,
                (false, false, false) => MASK_OPAQUE_NOSHADOW,
            }
        };
        let has_normals = mesh.kiln_ribbons.is_some() || mesh.normals.len() == mesh.positions.len();
        let has_tangents = mesh.tangents.len() == mesh.drawn().0;
        obj_info.push((oi, inst_alpha, inst_trans, mask, has_normals, has_tangents));
        // Coalesce small/medium single-use static objects (`<= 50k` tris each); leave mega-meshes
        // as individual BLASes so the GPU BVH builder can construct them concurrently.
        if can_pack_16 && mesh_ref_count[obj.mesh_idx] == 1 && mesh.drawn().1 <= 50_000 && !is_dyn(oi) && !solid[oi] && !own[oi] {
            static_buckets.entry((mask, inst_alpha, inst_trans, has_normals, has_tangents)).or_default().push(oi);
        }
    }

    let mut is_coalesced_obj = vec![false; scene.objects.len()];
    let mut coalesced_groups: Vec<(Bucket, Vec<usize>)> = Vec::new();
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
                vert_count: mesh.drawn().0,
                tri_offset: to,
                tri_count: mesh.drawn().1,
                opaque: !m_alpha,
                allow_update: deformable,
            });
            pack_slices.push(MeshPackSlice {
                scene_mesh_idx: obj.mesh_idx,
                static_obj_idx: None,
                vert_offset: vo,
                vert_count: mesh.drawn().0,
                local_vert_base: 0,
                tri_offset: to,
                tri_count: mesh.drawn().1,
                mat_override: None,
                oid_slot: 0,
            });
            total_verts += mesh.drawn().0;
            total_tris += mesh.drawn().1;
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
            | u32::from(inst_trans || glass[oi]) * inst::TRANSMISSIVE
            | u32::from(solid[oi]) * inst::SOLID // kiln patch k82
            | obj.kiln_vary << crate::flags::ROW_SHIFT; // kiln patch m19
        let holdout = u32::from(obj.kiln_holdout) << 30; // kiln patch k117
        let packed_oid = obj.id | holdout | if obj.is_shadow_catcher { 1u32 << 31 } else { 0 };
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
            meta: [packed_oid, inst_flags, obj.light_sets, kiln_thickness(mesh_ext(mesh), &obj.transform).to_bits()],
        });
    }

    // 4. Emit one coalesced static world-space BLAS per bucket (`>= 4` single-use objects).
    // Append per-sub-object `packed_oid` records after `tlas_instances.len()` in `gpu_instances`.
    let tlas_total_final = tlas_instances.len() + coalesced_groups.len();
    let mut extra_oid_records: Vec<GpuInstance> = Vec::new();
    for ((mask, inst_alpha, inst_trans, has_normals, has_tangents), objs) in coalesced_groups {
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
            let holdout = u32::from(obj.kiln_holdout) << 30; // kiln patch k117
            let packed_oid = obj.id | holdout | if obj.is_shadow_catcher { 1u32 << 31 } else { 0 };
            // kiln patch k30: the record also keeps the object's world transform, so per-object data (EEVEE's
            // blend order by object origin) survives the merge into one world-space BLAS.
            let m = obj.transform.cols;
            let inv = obj.inv_transform.cols;
            extra_oid_records.push(GpuInstance {
                xform_r0: [m[0][0], m[1][0], m[2][0], m[3][0]],
                xform_r1: [m[0][1], m[1][1], m[2][1], m[3][1]],
                xform_r2: [m[0][2], m[1][2], m[2][2], m[3][2]],
                // kiln patch m19: the inverse and the object's number, for a pattern in the object's own space
                nrm_r0: [inv[0][0], inv[0][1], inv[0][2], 0.0],
                nrm_r1: [inv[1][0], inv[1][1], inv[1][2], 0.0],
                nrm_r2: [inv[2][0], inv[2][1], inv[2][2], 0.0],
                meta: [packed_oid, obj.kiln_vary << crate::flags::ROW_SHIFT, obj.light_sets, kiln_thickness(mesh_ext(mesh), &obj.transform).to_bits()], // kiln patches m07, k104
                ..GpuInstance::default()
            });
            pack_slices.push(MeshPackSlice {
                scene_mesh_idx: obj.mesh_idx,
                static_obj_idx: Some(oi),
                vert_offset: batch_vo + batch_vc,
                vert_count: mesh.drawn().0,
                local_vert_base: batch_vc as u32,
                tri_offset: batch_to + batch_tc,
                tri_count: mesh.drawn().1,
                mat_override: obj.material_override.map(|v| v.min(mat_cap)),
                oid_slot,
            });
            batch_vc += mesh.drawn().0;
            batch_tc += mesh.drawn().1;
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
        if let Some(r) = &mesh.kiln_ribbons {
            let up = oct_encode_snorm16x2(Vec3::new(0.0, 0.0, 1.0)); // k177
            for (k, v) in dst.iter_mut().enumerate() {
                let (p, uv) = r.vertex(ch.src_start + k);
                *v = GpuVertex { pos_u: [p.x, p.y, p.z, uv.x], attr: [up, uv.y.to_bits(), 0, KILN_WHITE] };
            }
            return;
        }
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
        // kiln patch m13: a mirroring transform turns the triangles of a baked object round; keep their outer side
        let turned = s_desc.static_obj_idx.is_some_and(|oi| kiln_mirrors(&scene.objects[oi].transform));
        for k in 0..ch.count {
            let [a, b, c] = mesh.kiln_ribbons.as_ref().map_or_else(|| mesh.indices[ch.src_start + k], |r| r.tri(ch.src_start + k));
            let (b, c) = if turned { (c, b) } else { (b, c) };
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

/// kiln patch k134: what a texture takes in the heap.
pub(crate) fn kiln_heap_bytes(d: &GpuTexDesc) -> usize {
    let mips = if (d.is_srgb >> 8) > 1 { kiln_mip_tail_bytes(d.width, d.height) } else { 0 };
    d.width as usize * d.height as usize * 4 + mips
}

/// kiln patch k134: the pixels of an sRGB picture (RGBA8) and after them its smaller copies, as they lie in the heap.
///
/// ```
/// assert_eq!(jolteon_gpu::upload::kiln_with_mips(vec![9; 32], [4, 2]), [9; 32 + 8 + 4]);
/// ```
pub fn kiln_with_mips(mut rgba: Vec<u8>, [w, h]: [u32; 2]) -> Vec<u8> {
    rgba.resize(rgba.len() + kiln_mip_tail_bytes(w, h), 0);
    kiln_build_mips(&mut rgba, w, h, true, None);
    rgba
}

/// kiln patch k15: fill levels 1.. after level 0 in `px` with 2x2 box-filtered mips (sRGB textures averaged in
/// linear light, alpha linearly; odd sizes clamp the second tap). kiln patch k166: `cut` from [`kiln_cuts`]: what is
/// see-through gives no colour to the edge of a leaf, and the leaf keeps its size.
fn kiln_build_mips(px: &mut [u8], w: u32, h: u32, srgb: bool, cut: Option<f32>) {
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
        let (px, small) = px[src..].split_at_mut(sw * sh * 4);
        let row = |y: usize, out: &mut [u8]| {
            let (y0, y1) = ((2 * y).min(sh - 1), (2 * y + 1).min(sh - 1));
            for x in 0..dw {
                let (x0, x1) = ((2 * x).min(sw - 1), (2 * x + 1).min(sw - 1));
                let taps = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(tx, ty)| (ty * sw + tx) * 4);
                let o = x * 4;
                let a: u32 = taps.iter().map(|&t| px[t + 3] as u32).sum();
                // where nothing can be seen the colour stays, for the next smaller copy
                let by_alpha = cut.is_some() && a > 0;
                let weight = taps.map(|t| if by_alpha { px[t + 3] as f32 / a as f32 } else { 0.25 });
                for c in 0..3 {
                    let l: f32 = taps.iter().zip(weight).map(|(&t, w)| dec[px[t + c] as usize] * w).sum();
                    out[o + c] = enc[(((l * ENC_N as f32) + 0.5) as usize).min(ENC_N)];
                }
                out[o + 3] = ((a + 2) / 4) as u8;
            }
        };
        // kiln patch k170: a panorama on all threads (the other pictures are done long before it)
        let rows = if dw * dh < 1 << 20 { dh } else { 32 };
        let parts: Vec<_> = small[..dw * dh * 4].chunks_mut(rows * dw * 4).map(std::sync::Mutex::new).collect();
        parallel_for_chunks(parts.len(), |i| {
            let mut part = parts[i].lock().unwrap_or_else(|e| e.into_inner());
            part.chunks_exact_mut(dw * 4).enumerate().for_each(|(k, out)| row(i * rows + k, out));
        });
        (sw, sh, src) = (dw, dh, dst);
    }
    if let Some(cut) = cut.filter(|c| *c > 0.0) {
        kiln_keep_cover(px, w, h, ((cut * 255.0).ceil() as usize).clamp(1, 255));
    }
}

/// kiln patch k166: a smaller copy of a cut-out leaf that lost more than 5 % of it gets more alpha, until as large a share of
/// its pixels is over the cut (`cut` of 255) as in the full picture. Last of all: no copy is made from these.
fn kiln_keep_cover(px: &mut [u8], w: u32, h: u32, cut: usize) {
    let (mut w, mut h, mut at, mut full) = (w as usize, h as usize, 0, None);
    for _ in 0..kiln_mip_levels(w as u32, h as u32) {
        let copy = &mut px[at..at + w * h * 4];
        let mut of = [0usize; 256];
        copy.iter().skip(3).step_by(4).for_each(|&a| of[a as usize] += 1);
        let over: usize = of[cut..].iter().sum();
        let share = *full.get_or_insert(over as f64 / (w * h) as f64);
        let want = (share * (w * h) as f64).round() as usize;
        if (over as f64) < 0.95 * share * (w * h) as f64 {
            // the alpha that nearly this many pixels reach. Many of one alpha come all at once: then the nearer of both,
            // rather none of them than a sheet where blades were
            let mut n = over;
            let reached = (1..cut).rev().map(|a| { n += of[a]; (n.abs_diff(want), a) });
            let best = std::iter::once((want.abs_diff(over), cut)).chain(reached).min_by_key(|x| x.0).map_or(cut, |x| x.1);
            let more = cut as f32 / best as f32;
            copy.iter_mut().skip(3).step_by(4).for_each(|a| *a = (*a as f32 * more).ceil().min(255.0) as u8);
        }
        at += w * h * 4;
        (w, h) = ((w / 2).max(1), (h / 2).max(1));
    }
}

/// kiln patch k166: for each picture, whether its alpha cuts something out (`Some`), and from which alpha on it is solid
/// (0: it fades, nothing is cut). Of any other material alpha means nothing.
fn kiln_cuts(scene: &Scene) -> Vec<Option<f32>> {
    let mut cuts = vec![None; scene.textures.len()];
    for m in &scene.materials {
        let at = match m.pbr.flags {
            f if f & LOBE_ALPHA_MASK != 0 => m.pbr.alpha_cutoff / m.pbr.opacity.max(1e-3),
            f if f & LOBE_ALPHA_BLEND != 0 => 0.0,
            _ => continue,
        };
        if let Some(c) = m.textures.base_color.and_then(|t| cuts.get_mut(t as usize)) {
            *c = Some(at.min(1.0).max(c.unwrap_or(0.0)));
        }
    }
    cuts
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
        offset = offset.next_multiple_of(4); // kiln patch k142: `fetch_texel` reads whole texels
        let byte_len = if !tex.rgba8.is_empty() {
            tex.rgba8.len()
        } else {
            (tex.width as usize) * (tex.height as usize) * 4
        };
        // nearest reads the picture itself, as Blender's Closest does, never a smaller copy
        let full = byte_len > 0 && byte_len == (tex.width as usize) * (tex.height as usize) * 4 && tex.sampler & 2 == 0;
        let levels = if full { kiln_mip_levels(tex.width, tex.height) } else { 1 };
        descs.push(GpuTexDesc {
            offset: offset as u32,
            width: tex.width,
            height: tex.height,
            is_srgb: u32::from(tex.is_srgb) | tex.sampler | (levels << 8),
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
    let cuts = kiln_cuts(scene);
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
            kiln_build_mips(all, tex.width, tex.height, tex.is_srgb, cuts[ti].filter(|_| tex.is_srgb));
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

/// kiln patch m13: the transform mirrors (an odd number of negative scales).
pub fn kiln_mirrors(m: &jolteon_ir::Mat4) -> bool {
    let c = |i: usize| Vec3::new(m.cols[i][0], m.cols[i][1], m.cols[i][2]);
    c(0).cross(c(1)).dot(c(2)) < 0.0
}

/// kiln patch m07: local size of a mesh, zero without valid bounds.
pub fn mesh_ext(mesh: &jolteon_ir::Mesh) -> Vec3 {
    if mesh.bounds.is_valid() { mesh.bounds.max - mesh.bounds.min } else { Vec3::ZERO }
}

/// kiln patch m07: EEVEE's thickness of an object: the smallest side of its box in the world.
pub fn kiln_thickness(ext: Vec3, m: &jolteon_ir::Mat4) -> f32 {
    let side = |i: usize| Vec3::new(m.cols[i][0], m.cols[i][1], m.cols[i][2]).len();
    let t = (ext.x * side(0)).min(ext.y * side(1)).min(ext.z * side(2));
    if t.is_finite() { t.max(0.0) } else { 0.0 }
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
        scene.materials.get(m).is_some_and(|mat| {
            (mat.pbr.flags & LOBE_TRANSMISSION) != 0 && (mat.pbr.transmission_weight > 1e-4 || mat.kiln_graph.as_ref().is_some_and(|g| g.glass))
        })
    };
    let mut mats: Vec<Option<Vec<u32>>> = vec![None; scene.meshes.len()]; // k138
    for obj in scene.objects.iter().filter(|o| o.visible) {
        let Some(mesh) = scene.meshes.get(obj.mesh_idx) else { continue };
        if !mesh.bounds.is_valid() {
            continue;
        }
        let thick = kiln_thickness(mesh_ext(mesh), &obj.transform);
        let mut apply = |m: usize| {
            if refractive(m) {
                t[m] = t[m].min(thick);
            }
        };
        match obj.material_override {
            Some(m) => apply(m as usize),
            None => {
                let mats = mats[obj.mesh_idx].get_or_insert_with(|| kiln_mesh_mats(mesh));
                mats.iter().for_each(|&m| apply(m as usize));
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
        if (p.flags & ALPHA_GROUP) != 0 {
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
                // kiln patch m19: bits 8..15 = `mat vary=` x 255
                u32::from(mt.kiln_transl_rgb.is_none()) | ((det.kiln_vary * 255.0).round() as u32) << 8,
                mt.kiln_sss[4].to_bits(),
            ],
            det11: [mt.kiln_sss[0], mt.kiln_sss[1], mt.kiln_sss[2], mt.kiln_sss[3]],
            det12: {
                let [w, r, n] = mt.kiln_coat.map(|t| (tid(t) + 1) as u32);
                [w, r, n, mt.kiln_coat_scale.to_bits()]
            },
            det13: [p.coat_color[0], p.coat_color[1], p.coat_color[2], if kiln_layered(mat) { p.coat_ior.clamp(1.01, 3.0) } else { 0.0 }],
            det14: [p.thin_film_weight.clamp(0.0, 1.0), p.thin_film_thickness_nm.max(0.0), p.thin_film_ior.max(1.0), p.base_diffuse_roughness.clamp(0.0, 1.0)],
        });
    }
    if shader_ops.is_empty() {
        shader_ops.push(jolteon_ir::SvmOp::default());
    }

    (materials, shader_ops, has_transmissive, has_alpha_mask)
}

/// kiln patch k106: the chance of each lamp to be the one a sample goes to. Suns light everything and other lamps what is
/// near, so where both are on each kind gets a quarter, and the other half goes by brightness; in a kind, half is the same
/// for every lamp that is on and half goes by brightness. By brightness alone a sun beside a strong lamp was taken once in
/// 64 samples: pixels that had not met it yet looked calm, were finished early and stayed too dark.
fn kiln_pick_chances(scene: &Scene, weights: &[f32]) -> Vec<f32> {
    let dark = weights.iter().all(|&w| w <= 1e-4);
    let sun = |i: usize| usize::from(matches!(scene.lights[i].kind, LightKind::Sun { .. }));
    let (mut sum, mut n) = ([0.0f32; 2], [0.0f32; 2]);
    for (i, &w) in weights.iter().enumerate().filter(|(_, &w)| dark || w > 1e-4) {
        sum[sun(i)] += w;
        n[sun(i)] += 1.0;
    }
    let share = |k: usize| if n[1 - k] == 0.0 { 1.0 } else { 0.25 + 0.5 * sum[k] / (sum[0] + sum[1]) };
    let chance = |(i, &w): (usize, &f32)| {
        let k = sun(i);
        if dark || w > 1e-4 { share(k) * 0.5 * (w / sum[k] + 1.0 / n[k]) } else { 0.0 }
    };
    weights.iter().enumerate().map(chance).collect()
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
    let probs = kiln_pick_chances(scene, &weights);
    let mut cdf_acc = 0.0f32;
    let n_lights = scene.lights.len();
    for (li, l) in scene.lights.iter().enumerate() {
        let prob = probs[li];
        cdf_acc += prob;
        let cdf = if li + 1 == n_lights { 1.0 } else { cdf_acc.min(1.0) };
        let cdf_info = [prob, cdf, weights[li], l.only as f32];
        let rad = l.radiance();
        let (id, scale) = l.angular_profile.map_or((-1.0, 0.0), |(id, scale)| (id as f32, scale));
        let profile = [id, scale, u8::from(l.visible_camera) as f32, l.falloff_smooth];
        let feather = l.feather.clamp(0.0, 0.98);
        let last = if l.in_sky { -1.0 } else { (l.shadow_group && !l.no_shadow) as u8 as f32 };
        match l.kind {
            LightKind::Sun { angular_diameter_rad } => lights.push(GpuLight {
                profile,
                pos_kind: [0.0, 0.0, 0.0, 0.0],
                dir_power: [l.dir.x, l.dir.y, l.dir.z, l.power],
                up_sx: [l.up.x, l.up.y, l.up.z, angular_diameter_rad],
                color_sy: [l.color.x * l.power, l.color.y * l.power, l.color.z * l.power, 0.0],
                extra: [angular_diameter_rad, 0.0, prob, 1.0],
                cdf_info,
                shape: [0.0, PI, l.no_shadow as u8 as f32, last],
            }),
            LightKind::Point { radius } => lights.push(GpuLight {
                profile,
                pos_kind: [l.pos.x, l.pos.y, l.pos.z, 1.0],
                dir_power: [0.0, 0.0, -1.0, l.power],
                up_sx: [0.0, 0.0, 1.0, radius],
                color_sy: [rad.x, rad.y, rad.z, 0.0],
                extra: [0.0, radius, prob, 1.0],
                cdf_info,
                shape: [0.0, PI, l.no_shadow as u8 as f32, last],
            }),
            LightKind::Spot { radius, outer_angle_rad, blend } => lights.push(GpuLight {
                profile,
                pos_kind: [l.pos.x, l.pos.y, l.pos.z, 2.0],
                dir_power: [l.dir.x, l.dir.y, l.dir.z, l.power],
                up_sx: [l.up.x, l.up.y, l.up.z, radius],
                color_sy: [rad.x, rad.y, rad.z, outer_angle_rad],
                extra: [blend, radius, prob, 1.0],
                cdf_info,
                shape: [0.0, PI, l.no_shadow as u8 as f32, last],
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
                    shape: [feather, spread_rad, l.no_shadow as u8 as f32, last],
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
                    shape: [feather, spread_rad, l.no_shadow as u8 as f32, last],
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
    let ([sh_l2, sh_shine], env_tw) = pack_env(&scene.env, env);
    let (mip0_w, mip0_h) = env.spec_mips.first().map_or((0, 0), |m| (m.0 as u32, m.1 as u32));
    // kiln patch m08: mip 0 is the map itself and is not stored twice; its offset is where it would start.
    let mip0_offset = (env.pixels.len() as u32).wrapping_sub(mip0_w * mip0_h);
    let num_mips = env.spec_mips.len() as u32;
    let total_mip_px: usize = env.spec_mips.iter().skip(1).map(|m| m.2.len()).sum();
    let mut env_pixels: Vec<[f32; 4]> = Vec::with_capacity(env.pixels.len() + total_mip_px);
    env_pixels.extend(env_px(env));
    // kiln patch k123: the map of the ground, for haze by height above it
    let (mut land, mut land_map) = ([0.0; 4], [0.0; 4]);
    if let Some(l) = scene.kiln_fog.land.as_ref().filter(|_| scene.volume.height_falloff > 0.0) {
        land = [f32::from_bits(env_pixels.len() as u32), l.top + scene.volume.height_base + 9.0 / scene.volume.height_falloff, 0.0, 0.0];
        land_map = [l.min[0], l.min[1], l.per_metre[0], l.per_metre[1]];
        env_pixels.extend(l.heights.as_chunks::<4>().0);
    }
    let lit = [0.0, 0.0, f32::from_bits(scene.kiln_fog.sun_disc.map_or(0, |i| i + 1)), 0.0]; // kiln patch k128
    // kiln patch k125: the clouds: cells, small billows, the clear sky
    let mut cloud = [[0.0f32; 4]; 6];
    if let Some(c) = &scene.kiln_fog.clouds {
        let cells = env_pixels.len() as u32;
        env_pixels.extend(c.packed());
        let fine = env_pixels.len() as u32;
        env_pixels.extend(c.fine.as_chunks::<4>().0);
        let clear = env_pixels.len() as u32;
        env_pixels.extend(c.clear.iter().map(|x| [x[0], x[1], x[2], 0.0]));
        let with = |v: [f32; 3], w: f32| [v[0], v[1], v[2], w];
        cloud = [
            [f32::from_bits(cells), c.base, c.thick, c.tile],
            with(c.to_sun, f32::from_bits(fine)),
            with(c.sun, f32::from_bits(clear)),
            with(c.above, c.fine_tile),
            with(c.below, 0.0),
            with(c.air, 0.0),
        ];
    }
    // kiln patch k102: room for grids of densities behind the sky, from a multiple of `GRID_ALIGN` on
    let grids = scene.kiln_fog.grids as usize;
    let grids_at = env_pixels.len().next_multiple_of(GRID_ALIGN);
    if grids > 0 {
        env_pixels.resize(grids_at + grids * GRID_PIXELS, [0.0; 4]);
    }
    let vol = scene.volume;
    let vol_col = vol.clamped_color();
    let env_header = GpuEnvHeader {
        sh_l2,
        sh_shine,
        dims: [
            env.width as u32,
            env.height as u32,
            env_tw.to_bits(),
            env.rotation_rad.to_bits(),
        ],
        mip_info: [mip0_offset, mip0_w, mip0_h, num_mips],
        // kiln patch k48: z = the world's reflect sky strength (`shaders.metal` kiln_reflect_sky; 0 = off).
        _pad: [env.bg_blur.to_bits(), env.bg_exposure_scale.to_bits(), scene.kiln_world_reflect.max(0.0).to_bits(), scene.kiln_graph_parts()],
        vol_sigma: [vol_col.x, vol_col.y, vol_col.z, vol.density.max(0.0)],
        vol_params: [
            vol.clamped_anisotropy(),
            vol.effective_max_distance(),
            vol.height_falloff.max(0.0),
            vol.height_base,
        ],
        vol_emit: [vol.emission.x.max(0.0), vol.emission.y.max(0.0), vol.emission.z.max(0.0), if scene.kiln_strands.is_empty() { 0.0 } else { 1.0 }],
        vol_box_min: vol.bounds.map_or([0.0; 4], |(lo, _)| [lo.x, lo.y, lo.z, 1.0]),
        vol_box_max: {
            let at = if grids > 0 { (grids_at / GRID_ALIGN) as f32 } else { 0.0 };
            vol.bounds.map_or([0.0, 0.0, 0.0, at], |(_, hi)| [hi.x, hi.y, hi.z, at])
        },
        fog: pack_fog(scene),
        land,
        land_map,
        cloud,
        lit,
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
        env_words: env_words(scene),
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
    // kiln patch k152: no early stop with lens blur. Most samples of a pixel in the disc of a small light miss it, and a
    // pixel that has not met it yet looks calm: it stopped after 8 samples, black.
    let adaptive_thr = if cfg.spp >= 16 && cfg.adaptive_threshold > 0.0 && cam.aperture_radius() <= 0.0 {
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
                | u32::from(has_area_lights) * frame::AREA_LIGHTS
                | u32::from(cfg.kiln_eye_is_surface) * frame::EYE_IS_SURFACE,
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

/// kiln patch k87: parameters of `kernel_kiln_strands` (`GpuKilnStrands` in `shaders.metal`), one per strand object.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KilnStrandParams {
    /// Strands, segments, first vertex of the ribbons, first vertex of the mesh they follow.
    pub counts: [u32; 4],
    /// `x`: 1 = blades, 2 = the mesh deforms, 4 = fewer, wider strands where they are finer than a pixel.
    pub flags: [u32; 4],
    /// Camera seen from the object's origin, `w` = pixel width at distance 1 (orthographic: direction to it, 0).
    pub cam: [f32; 4],
    /// Main light seen from there too, `w`: 0 none, 1 position, 2 direction to it.
    pub light: [f32; 4],
    /// Colour factor at root and tip, smallest width in pixels, orthographic pixel width.
    pub look: [f32; 4],
    /// Rows of the object's 3x3 matrix (`[0][3]` = its scale, the geometric mean), then of its inverse transpose.
    pub rows: [[f32; 4]; 6],
}
const _: () = assert!(std::mem::size_of::<KilnStrandParams>() == 176);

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
    // kiln patch k153: the fourth numbers stay, and are not read: `inst` may lie in the card's memory
    inst.nrm_r0[..3].copy_from_slice(&inv[0][..3]);
    inst.nrm_r1[..3].copy_from_slice(&inv[1][..3]);
    inst.nrm_r2[..3].copy_from_slice(&inv[2][..3]);
}

/// kiln patch k02: CPU reference of the oct encoding `kernel_kiln_deform` uses for normals and tangents.
pub fn kiln_oct_encode(n: Vec3) -> u32 {
    oct_encode_snorm16x2(n)
}

#[cfg(test)]
mod kiln_glow_tests {
    use super::*;
    use jolteon_ir::{Aabb, Material, Mesh, SceneObject};

    /// What was looked up once gives the same fog as a fresh look, also when materials, places and visibility change.
    #[test]
    fn meshes_looked_through_once_give_the_same_glows() {
        let mut s = Scene::default();
        s.volume.density = 0.1;
        s.materials = vec![Material::default(); 4];
        let mesh = |m: &[u32]| {
            let bounds = Aabb { min: Vec3::ZERO, max: Vec3::new(1.0, 1.0, 1.0) };
            Mesh { tri_materials: m.to_vec(), bounds, ..Mesh::default() }.into()
        };
        s.meshes = vec![mesh(&[0, 0, 1, 1, 0]), mesh(&[2]), mesh(&[0, 3, 0])];
        s.objects = [0, 1, 2, 1].map(|m| SceneObject::new(0, "o", m)).to_vec();
        let mut seen = MeshMaterials::default();
        let mut counts = vec![];
        for step in 0..6 {
            match step {
                1 => s.materials[1].pbr.emission_luminance = 5.0,
                2 => s.materials[3].pbr.emission_luminance = 9.0,
                3 => s.objects[2].visible = false,
                4 => s.objects[0].transform.cols[3][0] = 7.0,
                5 => (s.materials[1].pbr.emission_luminance, s.objects[3].material_override) = (0.0, Some(3)),
                _ => {}
            }
            let (a, b) = (pack_fog(&s), pack_fog_again(&s, &mut seen));
            assert_eq!(a.glow_info, b.glow_info, "step {step}");
            for (a, b) in a.glow.iter().zip(&b.glow) {
                assert_eq!((a.ball, a.light), (b.ball, b.light), "step {step}");
            }
            counts.push(b.glow_info[0]);
        }
        assert_eq!(counts, [0.0, 1.0, 2.0, 1.0, 1.0, 1.0]);
    }

    /// k149: what is unlit lights nothing, so no ray from fog may be sent there; other glows keep their places.
    #[test]
    fn unlit_surfaces_are_no_glows() {
        let mut s = Scene::default();
        s.volume.density = 0.1;
        s.materials = vec![Material::default(); 2];
        s.materials.iter_mut().for_each(|m| m.pbr.emission_luminance = 5.0);
        let bounds = Aabb { min: Vec3::ZERO, max: Vec3::new(1.0, 1.0, 1.0) };
        s.meshes = [0, 1].map(|m| Mesh { tri_materials: vec![m], bounds, ..Mesh::default() }.into()).to_vec();
        s.objects = [0, 1].map(|m| SceneObject::new(0, "o", m)).to_vec();
        s.objects[1].transform.cols[3][0] = 7.0;
        let both = pack_fog(&s);
        s.materials[1].pbr.flags |= LOBE_UNLIT;
        let one = pack_fog(&s);
        assert_eq!((both.glow_info[0], one.glow_info[0]), (2.0, 1.0));
        assert!(one.glow[0].ball[0] < 2.0, "the lit one stays");
        s.materials[0].pbr.flags |= LOBE_UNLIT;
        assert_eq!(pack_fog(&s).glow_info[0], 0.0);
    }

    /// k150: an object with only unlit materials gets the plan it had with `shadow=false`; one lit triangle, clear glass or a
    /// body that only casts shadows keep what they had.
    #[test]
    fn light_rays_do_not_search_unlit_objects() {
        let mask = |flags: [u32; 2], tris: &[u32], set: &dyn Fn(&mut SceneObject)| {
            let mut s = Scene::default();
            s.materials = vec![Material::default(); 2];
            (0..2).for_each(|i| s.materials[i].pbr.flags |= flags[i]);
            let corners = vec![Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0)];
            let bounds = Aabb { min: Vec3::ZERO, max: Vec3::new(1.0, 1.0, 1.0) };
            s.meshes = vec![Mesh { positions: corners, indices: vec![[0, 1, 2]; tris.len()], tri_materials: tris.to_vec(), bounds, ..Mesh::default() }.into()];
            s.objects = vec![SceneObject::new(0, "o", 0)];
            set(&mut s.objects[0]);
            let plan = plan_instanced_scene(&s, false, 0);
            (plan.tlas_instances[0].mask, plan.has_alpha_mask)
        };
        let same = |_: &mut SceneObject| ();
        let u = LOBE_UNLIT;
        assert_eq!(mask([u, 0], &[0, 0], &same), (MASK_ALPHA_NOSHADOW, true));
        assert_eq!(mask([u, 0], &[0, 0], &|o| o.casts_shadow = false), (MASK_ALPHA_NOSHADOW, true));
        assert_eq!(mask([u, 0], &[1], &|o| o.material_override = Some(0)), (MASK_ALPHA_NOSHADOW, true));
        assert_eq!(mask([u, 0], &[0, 1], &same).0, MASK_ALPHA_SHADOW, "one lit triangle");
        assert_eq!(mask([u | LOBE_CLEAR_SHADOW, 0], &[0], &same).0, MASK_ALPHA_SHADOW, "clear glass");
        assert_eq!(mask([LOBE_ALPHA_MASK, 0], &[0], &same).0, MASK_ALPHA_SHADOW, "a leaf");
        assert_eq!(mask([0, 0], &[0], &same).0, MASK_OPAQUE_SHADOW);
        assert_eq!(mask([u, 0], &[0], &|o| o.visible_camera = false).0, MASK_FLAG_SHADOW, "a body for shadows only");
    }
}

#[cfg(test)]
mod kiln_mip_tests {
    use super::*;
    use jolteon_ir::Texture2D;

    /// k170: a large picture is halved on many threads, to the same numbers as strips of it, each on one.
    #[test]
    fn a_large_picture_is_halved_as_its_strips_are() {
        let (w, h) = (4096usize, 1024usize);
        let px: Vec<u8> = (0..w * h * 4).map(|i| ((i * 2654435761) >> 13) as u8).collect();
        let level1 = |px: &[u8], h: usize| {
            let mut all = px.to_vec();
            all.resize(px.len() + kiln_mip_tail_bytes(w as u32, h as u32), 0);
            kiln_build_mips(&mut all, w as u32, h as u32, true, Some(0.0));
            all[w * h * 4..][..w * h].to_vec()
        };
        let strips: Vec<u8> = px.chunks(w * 128 * 4).flat_map(|s| level1(s, 128)).collect();
        assert!(level1(&px, h) == strips);
    }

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

    /// The smaller copies of `px` (`n` x `n`) in a material with these flags.
    fn copies(px: Vec<u8>, n: u32, flags: u32) -> Vec<u8> {
        let mut scene = Scene::default();
        let t = scene.add_texture(Texture2D::from_rgba8("leaf", n, n, px, true));
        let mut m = jolteon_ir::Material::default();
        (m.pbr.flags, m.pbr.alpha_cutoff, m.textures.base_color) = (flags, 0.5, Some(t));
        scene.materials.push(m);
        let plan = plan_texture_heap(&scene);
        let mut heap = vec![0u8; plan.total_bytes];
        pack_textures_into(&scene, &plan, &mut heap);
        heap.split_off((n * n * 4) as usize)
    }

    /// kiln patch k166: what is see-through gives no colour to the edge of a leaf.
    #[test]
    fn small_copies_of_a_leaf_keep_its_colour() {
        let (leaf, nothing) = ([40, 100, 30, 255], [255, 255, 255, 0]);
        let px: Vec<u8> = [leaf, nothing, nothing, leaf].concat();
        for flags in [LOBE_ALPHA_MASK, LOBE_ALPHA_BLEND] {
            assert_eq!(copies(px.clone(), 2, flags), [40, 100, 30, 128]);
        }
        assert_eq!(copies(px, 2, 0), [189, 198, 189, 128]);
    }

    /// kiln patch k166: thin needles (one pixel in four, here and there) are still there in the smaller copies.
    #[test]
    fn small_copies_of_needles_keep_their_share() {
        let (n, mut x) = (128, 1u32);
        let mut dice = || {
            (x ^= x << 13, x ^= x >> 17, x ^= x << 5);
            x >> 30 == 0
        };
        let px: Vec<u8> = (0..n * n).flat_map(|_| [60, 90, 30, if dice() { 255 } else { 0 }]).collect();
        let shares = |flags| {
            let (all, mut w, mut at) = (copies(px.clone(), n, flags), n as usize / 2, 0);
            let mut out = vec![];
            while w >= 8 {
                let copy = &all[at..at + w * w * 4];
                out.push(copy.iter().skip(3).step_by(4).filter(|a| **a >= 128).count() as f32 / (w * w) as f32);
                (at, w) = (at + w * w * 4, w / 2);
            }
            out
        };
        let (averaged, kept) = (shares(LOBE_ALPHA_BLEND), shares(LOBE_ALPHA_MASK));
        assert!(averaged[1..].iter().all(|s| *s < 0.05), "{averaged:?}");
        assert!(kept.iter().all(|s| (0.18..0.28).contains(s)), "{kept:?}");
    }
}

/// kiln patch k138: a quick hash for numbers of our own, many of them.
#[derive(Default)]
struct KilnHasher(u64);

type KilnHash = std::hash::BuildHasherDefault<KilnHasher>;

impl std::hash::Hasher for KilnHasher {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes.chunks(4) {
            let mut w = [0; 4];
            w[..b.len()].copy_from_slice(b);
            self.write_u32(u32::from_le_bytes(w));
        }
    }
    fn write_u32(&mut self, x: u32) {
        self.0 = (self.0.rotate_left(26) ^ u64::from(x)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    fn write_usize(&mut self, _: usize) {} // the length of an array, always the same
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
}

/// kiln patch k138: the materials of a mesh, each once, in the order they come.
fn kiln_mesh_mats(mesh: &jolteon_ir::Mesh) -> Vec<u32> {
    let mut seen: Vec<u32> = Vec::new();
    for &m in &mesh.tri_materials {
        if seen.last() != Some(&m) && !seen.contains(&m) {
            seen.push(m);
        }
    }
    seen
}

/// kiln patch k82: does the mesh enclose a volume? Edges are matched by position (exports split vertices along seams) and
/// up to 5 % of them may be open (a head without a neck); leaf cards and sheets have far more.
fn kiln_is_closed(pos: &[Vec3], tris: &[[u32; 3]]) -> bool {
    let key = |v: u32| pos.get(v as usize).map_or([0; 3], |p| [p.x + 0.0, p.y + 0.0, p.z + 0.0].map(f32::to_bits));
    let mut ids: std::collections::HashMap<_, _, KilnHash> = std::collections::HashMap::with_capacity_and_hasher(pos.len(), KilnHash::default());
    let mut id = |v: u32| {
        let n = ids.len() as u32;
        *ids.entry(key(v)).or_insert(n)
    };
    let mut edges: std::collections::HashMap<(u32, u32), u32, KilnHash> = std::collections::HashMap::with_capacity_and_hasher(tris.len() * 3 / 2, KilnHash::default());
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

#[cfg(test)]
mod kiln_pick_tests {
    use super::pack_lights;
    use jolteon_ir::{Light, Scene};

    /// The chances add up to one, are what the table of sums gives, and leave no lamp that is on far behind.
    /// Whoever gives another part of the path tracer a name has to add it to `PARTS`, and a scene here.
    #[test]
    fn a_scene_gets_a_path_tracer_with_all_it_needs() {
        use super::{kiln_build, kiln_parts, BUILDS, PARTS};
        type Edit = fn(&mut Scene);
        let need: [(&str, &str, Edit); 28] = [
            ("fog", "fog", |s| s.volume.density = 0.1),
            ("detail", "relief", |s| s.materials[0].detail.bump_amplitude = 1e-5),
            ("detail", "wear", |s| s.materials[0].detail.edge_wear = 0.5),
            ("detail", "dirt", |s| s.materials[0].detail.cavity_dirt = 0.5),
            ("detail", "grime", |s| s.materials[0].detail.joint_grime = 0.5),
            ("detail", "dust", |s| s.materials[0].detail.dust = 0.5),
            ("detail", "scratches", |s| s.materials[0].detail.scratches = 0.5),
            ("detail", "smudges", |s| s.materials[0].detail.smudge_roughness = 0.1),
            ("bevel", "a bevel", |s| s.materials[0].detail.kiln_bevel_radius = 0.01),
            ("matte", "a holdout", |s| s.objects[0].kiln_holdout = true),
            ("matte", "a shadow catcher", |s| s.objects[0].is_shadow_catcher = true),
            ("toon", "a toon ramp", |s| s.materials[0].textures.kiln_toon_ramp = Some(0)),
            ("hologram", "a hologram", |s| s.materials[0].detail.collimated_axis = [0.0, 0.0, 1.0]),
            ("program", "a shader program", |s| s.materials[0].svm.push(jolteon_ir::SvmOp::default())),
            ("tinted_shadow", "the renderer's own shadows of glass", |s| s.cycles_sampling = None),
            ("hair", "hair", |s| s.kiln_strands.push(Default::default())),
            ("skin", "skin", |s| s.materials[0].textures.kiln_sss[3] = 0.5),
            ("water", "water", |s| s.materials[0].textures.kiln_sss[3] = -1.0),
            ("uneven", "uneven fog", |s| (s.volume.density, s.kiln_fog.noise[0]) = (0.1, 1.0)),
            ("clouds", "clouds", |s| s.kiln_fog.clouds = Some(Default::default())),
            ("land", "fog that lies on the land", |s| s.kiln_fog.land = Some(Default::default())),
            ("splats", "splats", |s| s.kiln_splats = true),
            ("layers", "fuzz", |s| s.materials[0].pbr.fuzz_weight = 0.5),
            ("layers", "a thin film", |s| s.materials[0].pbr.thin_film_weight = 0.5),
            ("layers", "rough matte", |s| s.materials[0].pbr.base_diffuse_roughness = 0.5),
            ("layers", "a coloured coat", |s| s.materials[0].pbr.coat_color = [1.0, 0.5, 0.2]),
            ("coat", "a picture of the clear coat", |s| s.materials[0].textures.kiln_coat[0] = Some(0)),
            ("bodies", "a hidden body of fog", |s| {
                let volume = Default::default();
                s.kiln_fog.bodies.push(jolteon_ir::KilnFogBody { object: 0, visible: false, volume, shape: 3, axis: 2, center: Default::default(), half: Default::default(), transform: Default::default(), grid: None });
            }),
        ];
        let limits = jolteon_ir::CyclesSampling { max_bounces: 12, direct_clamp: 0.0, indirect_clamp: 10.0, bounce_limits: None };
        let mut base = Scene { cycles_sampling: Some(limits), materials: vec![Default::default()], ..Scene::default() };
        base.add_object(jolteon_ir::SceneObject::new(0, "o", 0));
        assert_eq!((kiln_parts(&base, false, false), kiln_build(0)), (0, 0));
        let bit = |name: &str| 1u32 << PARTS.iter().position(|p| p.0 == name).expect(name);
        assert_eq!((kiln_parts(&base, true, false), kiln_parts(&base, false, true)), (bit("particles"), bit("trial")));
        assert!(["KILN_PT_QMC", "KILN_PT_AUX"].iter().all(|k| super::kiln_trial(|v| v == *k)) && !super::kiln_trial(|_| false));
        for (part, what, edit) in need {
            let mut s = base.clone();
            edit(&mut s);
            let parts = kiln_parts(&s, false, false);
            assert!(parts & bit(part) != 0, "{what}: {parts:b}");
            assert_eq!(parts & !BUILDS[kiln_build(parts)].1, 0, "{what}: {}", BUILDS[kiln_build(parts)].0);
        }
        // every part has a build, water one that nothing else takes, and what films use comes without the rest
        let all: u32 = (1 << PARTS.len()) - 1;
        assert_eq!(BUILDS[5..], [("whole", all & !bit("water")), ("sea", all)]);
        let wants = [bit("hair") | bit("skin"), bit("uneven") | bit("fog") | bit("program") | bit("hair"), bit("particles"), bit("bevel"), all & !bit("water"), bit("water")];
        assert_eq!(wants.map(|m| BUILDS[kiln_build(m)].0), ["fur", "film", "sparks", "plain", "whole", "sea"]);
        // the shader has the same names in the same order, uses each, and every one is tried here
        let text = include_str!("shaders.metal");
        let line = text.lines().find(|l| l.starts_with("constant uint KP_")).unwrap();
        let bits: Vec<String> = PARTS.iter().enumerate().map(|(i, p)| format!("KP_{} = {}u", p.0, 1u32 << i)).collect();
        assert_eq!(line, format!("constant uint {};", bits.join(", ")));
        for (part, _) in PARTS {
            assert!(["KILN_PART(", "KILN_ALSO(", "KILN_SURE("].iter().any(|m| [",", ")"].iter().any(|e| text.contains(&format!("{m}{part}{e}")))), "{part} is not in the shader");
            assert!(["trial", "particles"].contains(&part) || need.iter().any(|n| n.0 == part), "no scene here for {part}");
        }
    }

    #[test]
    fn every_lamp_gets_its_turn() {
        let mut many = vec![2.0; 200];
        many[0] = 0.4;
        let all: [(usize, &[f32]); 8] = [
            (1, &[25.0]), (1, &[1e-6]), (2, &[1e-6, 1e-6]), (1, &[25.0, 0.0]), (4, &[8.0, 0.02, 0.0, 300.0]), (2, &[0.0, 0.0]),
            (1, &[0.4, 500.0]), (1, &many),
        ];
        for (suns, powers) in all {
            let mut s = Scene::default();
            let (o, one) = (jolteon_ir::Vec3::ZERO, jolteon_ir::Vec3::ONE);
            for (i, &p) in powers.iter().enumerate() {
                let up = jolteon_ir::Vec3::new(0.0, 1.0, 2.0);
                s.lights.push(if i < suns { Light::sun("S", up, one, p, 0.5) } else { Light::area_rect("A", up, o, 1.0, 1.0, one, p) });
            }
            let l = pack_lights(&s).0;
            let mut below = 0.0;
            for g in &l {
                assert!((g.cdf_info[1] - below - g.cdf_info[0]).abs() < 1e-5, "{powers:?}");
                below = g.cdf_info[1];
            }
            assert_eq!(below, 1.0, "{powers:?}");
            for (i, (&p, g)) in powers.iter().zip(&l).enumerate().filter(|(_, (&p, _))| p > 0.001) {
                let kind = if i < suns { suns } else { powers.len() - suns };
                assert!(g.cdf_info[0] >= 0.125 / kind as f32, "lamp {i} of {p}: {}", g.cdf_info[0]);
            }
            if suns == 1 && powers.len() > 1 && powers[1] > 0.0 {
                assert!(l[0].cdf_info[0] >= 0.25);
            }
        }
    }
}

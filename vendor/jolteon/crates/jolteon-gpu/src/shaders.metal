// Parts marked "a port of Cycles" or "formulas from Cycles" are Blender Foundation code (Apache-2.0) or Open Shading Language
// code (BSD-3-Clause), rewritten for Kiln; the licence texts are in LICENSES/ at the top of the Kiln repository.
#include <metal_stdlib>
#include <metal_raytracing>
using namespace metal;
using namespace metal::raytracing;

// kiln patch k89: the particles (k90) stay out of Vulkan's plain path tracer, where their extra ray query cost scenes
// without any 8 to 14 % (NVIDIA); scenes with particles take the `_rich` one. vulkan/compile.py defines it there.
#if defined(__METAL_VERSION__)
#define KILN_PARTICLES 1
#endif

constant float PI = 3.14159265359f;

// kiln patch k155: parts of the path tracer that most scenes never ask for have names. `KILN_PARTS` is the mask of those a build has;
// without it a build has them all. KILN_ALSO(name, x) is `x`, and false in a build without the part; KILN_SURE(name, x) is `x`, and
// true there. `PARTS` in upload.rs has the same names in the same order and says what scenes need them.
constant uint KP_fog = 1u, KP_detail = 2u, KP_bevel = 4u, KP_matte = 8u, KP_toon = 16u, KP_hologram = 32u, KP_program = 64u, KP_tinted_shadow = 128u, KP_trial = 256u, KP_hair = 512u, KP_skin = 1024u, KP_uneven = 2048u, KP_clouds = 4096u, KP_land = 8192u, KP_splats = 16384u, KP_bodies = 32768u, KP_particles = 65536u, KP_coat = 131072u, KP_water = 262144u, KP_layers = 524288u;
#ifdef KILN_PARTS
#define KILN_PART(name) ((KILN_PARTS & KP_##name) != 0u)
#define KILN_ALSO(name, x) (KILN_PART(name) && (x))
#define KILN_SURE(name, x) (!KILN_PART(name) || (x))
#else
#define KILN_PART(name) true
#define KILN_ALSO(name, x) (x)
#define KILN_SURE(name, x) (x)
#endif

constant float TAU = 6.28318530718f;
constant float INV_PI = 0.31830988618f;

// kiln patch k144: a real call on Metal. Pasted into kernel_realtime, fog, clear glass and the shadow catcher left whole groups
// of 8 x 4 pixels wrong, others in every render (Apple M6, macOS 27.2). To make only the ray functions calls does not help.
#if defined(__METAL_VERSION__)
#define KILN_CALL __attribute__((noinline))
#else
#define KILN_CALL inline
#endif
constant uint INVALID_PRIM = 0xFFFFFFFFu;

// kiln patch k182: where a ray goes on that a surface at `t` has let pass: at the next float, on the same ray. A fixed step
// (0.1 mm before) jumps over all that lies close behind: short hair, or the skin itself under a clear sheet.
inline float kiln_behind(float t) { return as_type<float>(as_type<uint>(t) + 1u); }
// The same for a ray from `o` that stops at what it passes and goes on by itself (tinted shadows, hair behind hair, glass, layers): sheets
// in one place whose distances differ by rounding only are one. What was rounded are the distance and, far from the middle of the scene,
// the places of the sheets (8 thousandths of a mm at 100 m); for those never more than the 0.1 mm of before.
inline float kiln_beyond(float3 o, float t) {
    return t + max(max(2e-6f * t, 1e-6f), min(5e-7f * max(max(abs(o.x), abs(o.y)), abs(o.z)), 1e-4f));
}

// kiln patch k188: a lamp was picked from `p` on a surface, `dist` along `d`, but its light ray starts a little off it, at `o`. Turns `d` to
// the lamp and returns how far the ray goes, 0.1 mm less: with the way from `p` it ended behind the ceiling a lamp is set in.
inline float kiln_to_lamp(float3 p, float3 o, thread float3& d, float dist) {
    if (dist > 1e5f) return dist; // a sun
    float3 v = p + d * dist - o;
    float len = max(length(v), 1e-6f);
    d = v / len;
    return max(len - 1e-4f, 1e-4f); // a light ray begins at 0.1 mm: never a range that ends before
}

struct Bvh4Node {
    float4 min_x; float4 max_x;
    float4 min_y; float4 max_y;
    float4 min_z; float4 max_z;
    uint4 child;
    uchar octant_perm[8];
    uchar _pad[8];
};

struct Tri4SoA {
    float4 v0x; float4 v0y; float4 v0z;
    float4 v1x; float4 v1y; float4 v1z;
    float4 v2x; float4 v2y; float4 v2z;
    uint4 prim_id;
};

constant uint MASK_OPAQUE_SHADOW = 0x01u;
constant uint MASK_OPAQUE_NOSHADOW = 0x02u;
constant uint MASK_ALPHA_SHADOW = 0x04u;
constant uint MASK_ALPHA_NOSHADOW = 0x08u;
constant uint MASK_TRANS_SHADOW = 0x10u;
constant uint MASK_TRANS_NOSHADOW = 0x20u;
constant uint MASK_FLAG_SHADOW = 0x40u;
// kiln patch k55: camera- and shadow-invisible objects, seen by indirect bounces only.
constant uint MASK_BOUNCE_ONLY = 0x80u;
constant uint MASK_ALL_VISIBLE = 0x3Fu;
constant uint MASK_ALL_BOUNCE = 0xFFu;
constant uint MASK_ALL_SHADOW = 0x55u;

struct GpuVertex {
    float4 pos_u;
    uint4 attr;
};

struct GpuInstance {
    float4 xform_r0;
    float4 xform_r1;
    float4 xform_r2;
    float4 nrm_r0;
    float4 nrm_r1;
    float4 nrm_r2;
    uint4 meta;
};

struct GpuMaterial {
    float4 specular_color;
    uint4 shader_range;
    float4 base_color_metal;
    float4 spec_rough_ior_w;
    float4 trans_col_w;
    float4 fuzz_col_w;
    float4 emit_coat_fuzz_r;
    float4 uv_xform;
    int4 tex_ids_a;
    float4 tex_ids_b;
    float4 alpha_uv_rot; // opacity, alpha_cutoff, uv_rotation, dispersion
    float4 det0;         // bevel_radius (< 0: Cycles Bevel node radius, kiln k75), grain_kind (0..3), grain_scale, bump_amplitude
    float4 det1;         // smudge_roughness, smudge_scale, edge_wear, wear_radius
    float4 det2;         // wear_color.rgb, wear_roughness
    float4 det3;         // wear_bias.xyz, wear_substrate (0=Auto,1=Metal,2=Dielectric)
    float4 det4;         // cavity_dirt, joint_grime, joint_radius, dust
    float4 det5;         // dust_color.rgb, scratches
    float4 det6;         // scratch_depth, specular_anisotropy, specular_rotation, coat_darkening
    float4 det7;         // collimated_axis.xyz, eyebox_cos
    float4 det8;         // laser_speckle, speckle_scale, triplanar_scale, toon ramp tex id + 1 bits (kiln k14)
    float4 det9;         // kiln k82: translucency colour.rgb, weight
    uint4 det10;         // kiln k82: translucency weight texture id + 1, colour texture id + 1, colour = base colour (0/1); k83: subsurface anisotropy (float bits)
    float4 det11;        // kiln k83: subsurface mean free path.rgb (m), weight
    uint4 det12;         // kiln k175: clear coat: weight, roughness, normal texture id + 1, normal scale (float bits)
    float4 det13;        // kiln k223: clear coat: colour.rgb, index
    float4 det14;        // kiln k223: thin film: weight, thickness (nm), index; roughness of the matte part
};

struct GpuDecal {
    float4 origin_sx; // xyz = world OBB origin, w = size_x
    float4 right_sy;  // xyz = unit world right, w = size_y
    float4 up_halfd;  // xyz = unit world up, w = half_depth
    float4 normal_op; // xyz = unit world normal, w = opacity
    float4 params0;   // thickness, crinkle, peel, scuff
    float4 params1;   // roughness, preset (0=Silkscreen,1=FoilSticker), texture_id, bind_oid (-1=any)
};

struct GpuTexDesc {
    uint offset;
    uint width;
    uint height;
    uint is_srgb;
};

constant float4 path_spectrum[] = { SPECTRAL_BANDS };

struct GpuLight {
    float4 profile;
    float4 pos_kind;
    float4 dir_power;
    float4 up_sx;
    float4 color_sy;
    float4 extra;
    float4 cdf_info;
    float4 shape; // x = feather (0..0.98), y = spread_rad, z = 1: casts no shadow (kiln patch k100), w = 1: one shadow ray for the group (kiln patch k90), -1: the pictures of the sky hold it too (kiln patch k215)
};

// kiln patch k86: a body of fog (Kiln `mat volume=`): box, ellipsoid or cylinder.
#define KILN_BODIES 8
#define KILN_GLOWS 16
struct GpuVolume {
    float4 r0, r1, r2; // world -> unit shape (-1..1)
    float4 col;        // rgb = single-scattering albedo, w = density (1/m)
    float4 par;        // x = anisotropy g, y = shape (0 box, 1 ellipsoid, 2 cylinder along z, 3 a grid of densities: k102), z = soft edge (3: slot and size of the grid), w = noise amount
    float4 nse;        // xyz = drift (m), w = 1 / noise size
};

struct GpuEnvHeader {
    float4 sh_l2[18];  // soft light of the sky without its sun and the wide lamp (kiln patch k210), from KILN_WHOLE_SKY on with that lamp (k216)
    uint4 dims;
    uint4 mip_info;
    uint4 _pad;
    float4 vol_sigma;  // rgb = scatter_albedo (0..1), w = extinction density sigma_t (m^-1)
    float4 vol_params; // x = anisotropy g, y = max_distance, z = height_falloff k, w = height_base z0
    float4 vol_emit;   // rgb = volumetric emission radiance/m, w = 1 when the scene has strands (kiln k87)
    float4 vol_box_min; // kiln patch k72: xyz = fog box min, w = 1 when the medium is confined to the box
    float4 vol_box_max; // kiln patch k72: xyz = fog box max; k102: w = where the density grids start in the sky's pixels / 1024
    float4 vol_noise;   // kiln patch k86: xyz = drift (wind x time, m), w = noise amount of the world fog
    float4 vol_more;    // kiln patch k86: x = 1 / noise size, y = number of bodies, z = fog bounces, w = reach of the world's fog (m)
    GpuVolume vol_body[KILN_BODIES];
    float4 glow_info;   // kiln patch k115: x = number of spheres around what glows; k118: y, k119: z; k120: w = where the splats start in the sky's pixels (bits, 0 = none)
    float4 glow[2 * KILN_GLOWS]; // of each: middle, radius; brightness
    float4 cloud_drift; // kiln patch k125: how far the clouds have drifted, x and y
    float4 land;        // kiln patch k123: x = where the map of the ground starts in the sky's pixels (bits, 0 = none), y = no haze above this height
    float4 land_map;    // kiln patch k123: x, y of its corner, cells per metre in x and y
    float4 cloud;       // kiln patch k125: x = where the cells start in the sky's pixels (bits, 0 = none), underside, thickness, tile (m)
    float4 cloud_sun;   // direction to the sun, where the small billows start
    float4 cloud_light; // light of the sun on a plane that faces it, where the clear sky starts
    float4 cloud_above; // light from the sky, tile of the small billows (m)
    float4 cloud_below; // light from the ground
    float4 cloud_air;   // light lost in clear air per metre
    float4 lit;         // kiln patch k128: z = 1 + index of the sun whose disc is seen (bits)
};

struct GpuFrameParams {
    float4 path_clamp;
    float4 lens; // radius, focus distance, blade count, rotation
    float4 aperture_scale;
    float4 cam_pos_near;
    float4 cam_right_hw;
    float4 cam_up_hh;
    float4 cam_fwd_far;
    float4 shift_jit;
    uint4 dims_spp_bounces;
    uint4 flags_seed;
    uint4 opts;
    float4 prev_pos_taa;
    float4 prev_fwd_still;
    float4 prev_right_hw;
    float4 prev_up_hh;
    // kiln patch k80: one pose of a motion-blurred path-traced frame (w = 0: off). x, y = this dispatch's sample range
    // [x, y) of the frame's spp; z = interleave R (low 16 bits, power of two) | phase << 16; w = 1 | last visit << 1.
    uint4 kiln_mb;
    // kiln patch k93: with opts.z = 2 the eight numbers of the lens `opts.w`; eye offset, convergence, pole latitudes.
    // With opts.z = 3 `kiln_lens0.xyz` = first byte in the texture heap, width and height of the ray table (as uint).
    float4 kiln_lens0;
    float4 kiln_lens1;
    float4 kiln_lens2;
};

struct GpuNeuralParams {
    uint4 dims;       // in_w, in_h, out_w, out_h
    float4 jit_flags; // jit_x, jit_y, reset_history (0/1), step_or_spp
};

struct SRControllerWeights {
    half4 W1[16][3];
    half4 B1[4];
    half4 W2[4][4];
    half4 B2;
};

struct KPCNWeights {
    half4 W1[24][4];
    half4 B1[6];
    half4 W2[12][6];
    half4 B2[3];
};

constant uint WORLD_HASH_MASK = 65535u;

inline uint world_hash_key(float3 pos, float3 n) {
    int3 q = int3(floor(pos * 8.5f + 0.5f));
    uint oct = (n.x >= 0.0f ? 1u : 0u) | (n.y >= 0.0f ? 2u : 0u) | (n.z >= 0.0f ? 4u : 0u);
    uint h = uint(q.x) * 73856093u ^ uint(q.y) * 19349663u ^ uint(q.z) * 83492791u ^ (oct * 2654435761u);
    h ^= (h >> 16u);
    h *= 0x7feb352du;
    h ^= (h >> 15u);
    return h & WORLD_HASH_MASK;
}

struct GpuPixelOut {
    float4 beauty_alpha;
    float4 albedo_rough;
    float4 normal_depth;
    float4 meta;
};

// kiln patch k140: what a 16 x 16 pixel tile needs of the samples after the first (`kernel_kiln_tiles_decide`), kept in
// the G-buffer after its last pixel. beauty_alpha.x: a few samples are enough; .y: no soft shadow is
// near.
inline uint kiln_tile(uint2 p, uint w, uint h) {
    return w * h + (p.y / 16u) * ((w + 15u) / 16u) + p.x / 16u;
}

// ── PCG32 + Hash RNG + Owen-Scrambled ZSobol QMC ─────────────────────────────
inline uint pcg_next(thread uint& state) {
    state = state * 747796405u + 2891336453u;
    uint word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

inline float rng_f32(thread uint& state) {
    return float(pcg_next(state) >> 8u) * (1.0f / 16777216.0f);
}

inline float2 rng_f32_2(thread uint& state) {
    float x = rng_f32(state);
    float y = rng_f32(state);
    return float2(x, y);
}

inline uint hash_u32(uint x) {
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    x *= 0x846ca68bu;
    x ^= x >> 16u;
    return x;
}

inline uint laine_karras_perm(uint x, uint seed) {
    x += seed;
    x ^= x * 0x6c50b47cu;
    x ^= x * 0xb82f1e52u;
    x ^= x * 0xc7afe638u;
    x ^= x * 0x8d22f6e6u;
    return x;
}

inline uint owen_scramble(uint x, uint seed) {
    return reverse_bits(laine_karras_perm(reverse_bits(x), seed));
}

inline uint part1by1(uint n) {
    n &= 0x0000ffffu;
    n = (n ^ (n << 8u)) & 0x00ff00ffu;
    n = (n ^ (n << 4u)) & 0x0f0f0f0fu;
    n = (n ^ (n << 2u)) & 0x33333333u;
    n = (n ^ (n << 1u)) & 0x55555555u;
    return n;
}

inline uint morton2d(uint x, uint y) {
    return part1by1(x) | (part1by1(y) << 1u);
}

inline uint sobol_second(uint index) {
    index ^= (index >> 1u) & 0x55555555u;
    index ^= (index >> 2u) & 0x33333333u;
    index ^= (index >> 4u) & 0x0f0f0f0fu;
    index ^= (index >> 8u) & 0x00ff00ffu;
    index ^= index >> 16u;
    return reverse_bits(index);
}

struct ZSobolState {
    uint morton_idx;
    uint dim;
    uint seed;
};

inline ZSobolState zsobol_init(uint px, uint py, uint sample_idx, uint log2_spp, uint seed) {
    ZSobolState zs;
    zs.morton_idx = (morton2d(px, py) << log2_spp) | sample_idx;
    zs.dim = 0u;
    zs.seed = seed;
    return zs;
}

inline float zsobol_next_1d(thread ZSobolState& zs) {
    uint d = zs.dim;
    zs.dim += 1u;
    uint s_idx = owen_scramble(zs.morton_idx, hash_u32(zs.seed ^ (d * 0x9e3779b9u)));
    uint scrambled = owen_scramble(reverse_bits(s_idx), hash_u32(zs.seed ^ ((d + 1u) * 0x85ebca6bu)));
    return float(scrambled >> 8u) * (1.0f / 16777216.0f);
}

inline float2 zsobol_next_2d(thread ZSobolState& zs) {
    uint d = zs.dim;
    zs.dim += 2u;
    uint pair_seed = hash_u32(zs.seed ^ (d * 0x9e3779b9u));
    uint idx = owen_scramble(zs.morton_idx, pair_seed);
    uint x = owen_scramble(reverse_bits(idx), hash_u32(pair_seed ^ 0x517cc1b7u));
    uint y = owen_scramble(sobol_second(idx), hash_u32(pair_seed ^ 0x6c62272eu));
    return float2(float(x >> 8u) * (1.0f / 16777216.0f), float(y >> 8u) * (1.0f / 16777216.0f));
}

// kiln patch k97: two random numbers for one decision of a path. `on`: a point of the pixel's own Owen-scrambled Sobol
// set (`dim` = the decision's first dimension; 0-3 are pixel and lens), so that a pixel's samples spread evenly over
// lights, sky and directions; else the plain generator, which is left alone when `on`.
inline float2 kiln_u2(bool on, uint2 px, uint s, uint log2_spp, uint seed, uint dim, thread uint& rng) {
    if (on) {
        ZSobolState zs = zsobol_init(px.x, px.y, s, log2_spp, seed);
        zs.dim = dim;
        return zsobol_next_2d(zs);
    }
    return rng_f32_2(rng);
}

inline float2 zsobol_lens_sample(thread ZSobolState& zs, bool has_aperture) {
    if (has_aperture) return zsobol_next_2d(zs);
    zs.dim += 2u;
    return float2(0.0f);
}

inline float3 decode_oct_u32(uint packed) {
    int ix = int(packed << 16u) >> 16;
    int iy = int(packed) >> 16;
    float x = clamp(float(ix) * (1.0f / 32767.0f), -1.0f, 1.0f);
    float y = clamp(float(iy) * (1.0f / 32767.0f), -1.0f, 1.0f);
    float z = 1.0f - abs(x) - abs(y);
    if (z < 0.0f) {
        float ox = (1.0f - abs(y)) * (x >= 0.0f ? 1.0f : -1.0f);
        float oy = (1.0f - abs(x)) * (y >= 0.0f ? 1.0f : -1.0f);
        x = ox;
        y = oy;
    }
    return normalize(float3(x, y, z));
}

inline float3 inst_xform_dir(GpuInstance inst, float3 v) {
    return float3(dot(inst.xform_r0.xyz, v), dot(inst.xform_r1.xyz, v), dot(inst.xform_r2.xyz, v));
}

inline float3 inst_xform_normal(GpuInstance inst, float3 n) {
    return float3(dot(inst.nrm_r0.xyz, n), dot(inst.nrm_r1.xyz, n), dot(inst.nrm_r2.xyz, n));
}

// kiln patch m13: a mirroring transform (an odd number of negative scales) turns the winding of the triangles round, but not
// the normals: without a second turn the shading normal pointed away from the viewer.
inline bool kiln_mirrors(GpuInstance inst) {
    return dot(cross(inst.xform_r0.xyz, inst.xform_r1.xyz), inst.xform_r2.xyz) < 0.0f;
}

inline uint resolve_mat_idx(GpuInstance inst, uint prim_id, device const uint* tri_mats) {
    if ((inst.meta.y & 16u) != 0u) {
        uint tri_off = as_type<uint>(inst.nrm_r1.w);
        return tri_mats[tri_off + prim_id] & 0xFFFFu;
    }
    uint ov = as_type<uint>(inst.nrm_r2.w);
    if (ov != 0xFFFFFFFFu) return ov;
    uint tri_off = as_type<uint>(inst.nrm_r1.w);
    return tri_mats[tri_off + prim_id];
}

// kiln patch m07: EEVEE's thickness of the object a hit belongs to (its smallest world extent), for refraction. Particle
// copies have no word for it and take the smallest object of the material.
inline float kiln_hit_thickness(GpuInstance inst, uint prim_id, float mat_thick, device const uint* tri_mats, device const GpuInstance* instances) {
    if ((inst.meta.y & 64u) != 0u) return mat_thick;
    if ((inst.meta.y & 16u) != 0u) return as_type<float>(instances[tri_mats[as_type<uint>(inst.nrm_r1.w) + prim_id] >> 16u].meta.w);
    return as_type<float>(inst.meta.w);
}

inline float luma(float3 c) {
    return dot(c, float3(0.2126f, 0.7152f, 0.0722f));
}

inline float3 clamp_path(float3 c, uint bounce, float4 settings) {
    float max_l = bounce == 0u ? settings.x : settings.y;
    if (max_l <= 0.0f) return c;
    float l = settings.z > 0.0f ? dot(abs(c), float3(1.0f/3.0f)) : luma(c);
    return (l > max_l && l > 1e-6f) ? (c * (max_l / l)) : c;
}

// kiln patch k154: light that a ray meets (a glowing surface, the world, a lamp, a flame) belongs to the surface the ray came
// from, so only from the second surface on it counts as indirect, as in Cycles (`film_clamp_light(..., bounce - 1)`).
inline float3 clamp_met(float3 c, uint bounce, float4 settings) { return clamp_path(c, bounce > 0u ? bounce - 1u : 0u, settings); }

inline float srgb_to_lin(float c) {
    // kiln patch m21: no branch here and in fetch_texel. With `if (srgb)` around three `?:`, four times in a row, NVIDIA's
    // compiler (595) made code that never ends in the kernels that run material graphs.
    uint low = 0u - uint(c <= 0.04045f);
    // kiln patch k145: a curve within 0.04 % of ((c + 0.055) / 1.055)^2.4 for every byte above the straight part, 1 at 1. The one
    // before (c * (c * (c * 0.305306011 + 0.682171111) + 0.012522878)) was 45 % too dark at byte 11, 24 % at 20 and 6 % at 40.
    float curve = ((((c * 0.106741332f - 0.350753397f) * c + 0.699129641f) * c + 0.510338247f) * c + 0.0336526148f) * c + 0.000891540491f;
    return as_type<float>((as_type<uint>(c * (1.0f / 12.92f)) & low) | (as_type<uint>(curve) & ~low));
}

// The four bytes at `o`, 0 to 1. kiln patch k142: every texture starts at a multiple of 4, so Metal reads them at once.
inline float4 kiln_texel(uint o, device const uchar* pixels) {
#if defined(__METAL_VERSION__)
    uint v = *(device const uint*)(pixels + o);
    return float4(float(v & 255u), float((v >> 8u) & 255u), float((v >> 16u) & 255u), float(v >> 24u)) * (1.0f / 255.0f);
#else
    return float4(pixels[o], pixels[o + 1u], pixels[o + 2u], pixels[o + 3u]) * (1.0f / 255.0f);
#endif
}

inline float4 fetch_texel(
    uint base,
    uint w,
    uint x,
    uint y,
    uint is_srgb,
    device const uchar* pixels
) {
    uint lin = 0u - uint(is_srgb != 0u);
#if defined(KT_WORDS)
    // kiln patch k148: on Vulkan the heap is read as words, and a table that compile.py writes has the exact colour of every byte
    uint v = kt_words[(base >> 2u) + y * w + x];
    uint3 b = uint3(v & 255u, (v >> 8u) & 255u, (v >> 16u) & 255u);
    float4 c = float4(float(b.x), float(b.y), float(b.z), float(v >> 24u)) * (1.0f / 255.0f);
    float3 l = float3(kt_lin[b.x], kt_lin[b.y], kt_lin[b.z]);
#else
    float4 c = kiln_texel(base + (y * w + x) * 4u, pixels);
    float3 l = float3(srgb_to_lin(c.x), srgb_to_lin(c.y), srgb_to_lin(c.z));
#endif
    c.x = as_type<float>((as_type<uint>(l.x) & lin) | (as_type<uint>(c.x) & ~lin));
    c.y = as_type<float>((as_type<uint>(l.y) & lin) | (as_type<uint>(c.y) & ~lin));
    c.z = as_type<float>((as_type<uint>(l.z) & lin) | (as_type<uint>(c.z) & ~lin));
    return c;
}

// kiln patch m18: sampler bits of `GpuTexDesc.is_srgb`: 1 = nearest texel; 2-3 along u and 4-5 along v: 0 repeat, 1 clamp, 2 mirror.
inline float kiln_wrap(float u, uint mode) {
    float r = u - floor(u);
    if (mode == 1u) r = clamp(u, 0.0f, 1.0f);
    if (mode == 2u) {
        r = u - 2.0f * floor(0.5f * u);
        r = r > 1.0f ? 2.0f - r : r;
    }
    return r;
}

inline uint kiln_texel(int x, uint n, uint mode) {
    int m = int(n);
    int r = x < 0 ? x + m : (x >= m ? x - m : x);
    return uint(mode != 0u ? clamp(x, 0, m - 1) : r);
}

// kiln patch k15, m18: bilinear sample of one mip level at `base` (w x h texels); `bits` = `GpuTexDesc.is_srgb`.
inline float4 kiln_bilinear_level(uint base, uint w, uint h, uint bits, float2 uv, device const uchar* pixels) {
    uint mu = (bits >> 2u) & 3u, mv = (bits >> 4u) & 3u, is_srgb = bits & 1u;
    float fx = kiln_wrap(uv.x, mu) * float(w) - 0.5f;
    float fy = kiln_wrap(uv.y, mv) * float(h) - 0.5f;
    int x0 = int(floor(fx));
    int y0 = int(floor(fy));
    float tx = fx - float(x0);
    float ty = fy - float(y0);
    if ((bits & 2u) != 0u) {
        tx = tx < 0.5f ? 0.0f : 1.0f;
        ty = ty < 0.5f ? 0.0f : 1.0f;
    }
    uint ix0 = kiln_texel(x0, w, mu), ix1 = kiln_texel(x0 + 1, w, mu);
    uint iy0 = kiln_texel(y0, h, mv), iy1 = kiln_texel(y0 + 1, h, mv);
    float4 c00 = fetch_texel(base, w, ix0, iy0, is_srgb, pixels);
    float4 c10 = fetch_texel(base, w, ix1, iy0, is_srgb, pixels);
    float4 c01 = fetch_texel(base, w, ix0, iy1, is_srgb, pixels);
    float4 c11 = fetch_texel(base, w, ix1, iy1, is_srgb, pixels);
    return mix(mix(c00, c10, tx), mix(c01, c11, tx), ty);
}

inline float4 sample_tex_bilinear(
    int tex_id,
    float2 uv,
    device const GpuTexDesc* descs,
    device const uchar* pixels
) {
    float4 c = float4(1.0f);
    if (tex_id >= 0) {
        GpuTexDesc d = descs[tex_id];
        if (d.width != 0u && d.height != 0u) c = kiln_bilinear_level(d.offset, d.width, d.height, d.is_srgb, uv, pixels);
    }
    return c;
}

// kiln patch k15: trilinear sample of a heap texture's mip chain (`is_srgb >> 8` levels, each level right after
// the previous one). `lod_uv` = log2 of the pixel footprint in UV units; at or below mip 0, or without mips,
// this is `sample_tex_bilinear`.
inline float4 sample_tex_lod(
    int tex_id,
    float2 uv,
    float lod_uv,
    device const GpuTexDesc* descs,
    device const uchar* pixels
) {
    // kiln patch k148: one way out, and a level is read in two places instead of three. This is called in loops, where an early
    // `return` becomes a switch that NVIDIA's compiler has stumbled over before; it also makes kernel_pathtrace a fifth smaller.
    float4 c = float4(1.0f);
    if (tex_id >= 0) {
        GpuTexDesc d = descs[tex_id];
        if (d.width != 0u && d.height != 0u) {
            uint last = max(d.is_srgb >> 8u, 1u) - 1u;
            float lod = clamp(lod_uv + 0.5f * log2(float(d.width) * float(d.height)), 0.0f, float(last));
            uint l0 = uint(lod);
            float t = lod - float(l0);
            uint off = d.offset, w = d.width, h = d.height;
            for (uint k = 0u; k < l0; ++k) {
                off += w * h * 4u;
                w = max(w >> 1u, 1u);
                h = max(h >> 1u, 1u);
            }
            c = kiln_bilinear_level(off, w, h, d.is_srgb, uv, pixels);
            if (t > 0.0f) c = mix(c, kiln_bilinear_level(off + w * h * 4u, max(w >> 1u, 1u), max(h >> 1u, 1u), d.is_srgb, uv, pixels), t);
        }
    }
    return c;
}

inline float4 sample_tex_clamped_alpha(
    int tex_id,
    float2 uv,
    device const GpuTexDesc* descs,
    device const uchar* pixels
) {
    if (tex_id < 0 || uv.x < 0.0f || uv.x > 1.0f || uv.y < 0.0f || uv.y > 1.0f) return float4(0.0f);
    GpuTexDesc d = descs[tex_id];
    if (d.width == 0u || d.height == 0u) return float4(0.0f);
    uint is_srgb = d.is_srgb & 1u;
    uint w = d.width, h = d.height;
    uint base = d.offset;
    float fx = clamp(uv.x, 0.0f, 1.0f) * float(w) - 0.5f;
    float fy = clamp(uv.y, 0.0f, 1.0f) * float(h) - 0.5f;
    int x0 = clamp(int(floor(fx)), 0, int(w) - 1);
    int y0 = clamp(int(floor(fy)), 0, int(h) - 1);
    int x1 = min(x0 + 1, int(w) - 1);
    int y1 = min(y0 + 1, int(h) - 1);
    float tx = clamp(fx - float(x0), 0.0f, 1.0f);
    float ty = clamp(fy - float(y0), 0.0f, 1.0f);
    float4 c00 = fetch_texel(base, w, uint(x0), uint(y0), is_srgb, pixels);
    float4 c10 = fetch_texel(base, w, uint(x1), uint(y0), is_srgb, pixels);
    float4 c01 = fetch_texel(base, w, uint(x0), uint(y1), is_srgb, pixels);
    float4 c11 = fetch_texel(base, w, uint(x1), uint(y1), is_srgb, pixels);
    return mix(mix(c00, c10, tx), mix(c01, c11, tx), ty);
}

inline float sample_alpha_clamped(
    int tex_id,
    float2 uv,
    device const GpuTexDesc* descs,
    device const uchar* pixels
) {
    return sample_tex_clamped_alpha(tex_id, uv, descs, pixels).w;
}

inline float4 sample_tex_nearest(
    int tex_id,
    float2 uv,
    device const GpuTexDesc* descs,
    device const uchar* pixels
) {
    if (tex_id < 0) return float4(1.0f);
    GpuTexDesc d = descs[tex_id];
    if (d.width == 0u || d.height == 0u) return float4(1.0f);
    float u = kiln_wrap(uv.x, (d.is_srgb >> 2u) & 3u);
    float v = kiln_wrap(uv.y, (d.is_srgb >> 4u) & 3u);
    uint ix = min(uint(u * float(d.width)), d.width - 1u);
    uint iy = min(uint(v * float(d.height)), d.height - 1u);
    return fetch_texel(d.offset, d.width, ix, iy, d.is_srgb & 1u, pixels);
}

// kiln patch k68: toon ramp colour at Fac. The ramp texture holds 256 texels per unit of Fac and spans
// 0..width/256: jolteon-cpu makes it 256 x ceil(top stop) wide, so a ramp with stops past 1 (kiln's toon=N
// presets under strong lights) keeps them, as kiln-cycles does by dividing the stops and the 0.8 diffuse by the
// top stop. Past the span, Blender's ramp clamps to the last stop (k42: the nearest lookup would wrap u = 1).
inline float3 kiln_toon_ramp(int tex_id, float fac, device const GpuTexDesc* descs, device const uchar* pixels) {
    float span = max(float(descs[tex_id].width) * (1.0f / 256.0f), 1.0f);
    return sample_tex_nearest(tex_id, float2(clamp(fac / span, 0.0f, 0.99999f), 0.5f), descs, pixels).xyz;
}

// ── Metal 3 Native 2-Level Hardware BVH Intersector (`MTLInstanceAccelerationStructure`) ──
struct HitInfo {
    float t;
    float u;
    float v;
    uint inst_id;
    uint prim_id;
};

// kiln patch k90: particles. `GpuInstance.meta.y` bit 5 (32) = a particle system's quads: `attr.z` holds a corner's
// colour (RGB9E5) and `attr.w` its opacity (unorm16) and glow (half << 16); bit 6 (64) = a mesh copy, the same two
// words in `meta.z` / `meta.w`. Bit 7 (128) = round and soft at the rim, bit 8 (256) = half of the light passes through.
inline float3 kiln_rgb9e5(uint v) {
    return float3(float(v & 511u), float((v >> 9) & 511u), float((v >> 18) & 511u)) * exp2(float(v >> 27) - 24.0f);
}
inline float kiln_glow(uint v) {
    uint e = (v >> 26) & 31u;
    float m = float((v >> 16) & 1023u) * (1.0f / 1024.0f);
    return (e == 0u) ? m * exp2(-14.0f) : (1.0f + m) * exp2(float(e) - 15.0f);
}
inline float kiln_particle_alpha(GpuInstance inst, GpuVertex v0, GpuVertex v1, GpuVertex v2, float2 bary) {
    if ((inst.meta.y & 96u) == 0u) return 1.0f;
    if ((inst.meta.y & 64u) != 0u) return float(inst.meta.w & 65535u) * (1.0f / 65535.0f);
    float wb = max(1.0f - bary.x - bary.y, 0.0f);
    float a = (float(v0.attr.w & 65535u) * wb + float(v1.attr.w & 65535u) * bary.x + float(v2.attr.w & 65535u) * bary.y) * (1.0f / 65535.0f);
    if ((inst.meta.y & 128u) != 0u) {
        float2 uv = float2(v0.pos_u.w, as_type<float>(v0.attr.y)) * wb + float2(v1.pos_u.w, as_type<float>(v1.attr.y)) * bary.x
            + float2(v2.pos_u.w, as_type<float>(v2.attr.y)) * bary.y;
        float r = clamp(1.0f - length(uv * 2.0f - 1.0f), 0.0f, 1.0f);
        a *= r * r * (3.0f - 2.0f * r);
    }
    return a;
}

// Width of the card a corner triple belongs to (its corners 0 and 1 are one side of the quad).
inline float kiln_card_width(GpuInstance inst, uint prim_id, device const GpuVertex* verts, device const uint* tri_indices) {
    uint vo = as_type<uint>(inst.nrm_r0.w);
    uint i = (as_type<uint>(inst.nrm_r1.w) + (prim_id & ~1u)) * 3u;
    return length(verts[vo + tri_indices[i + 1u]].pos_u.xyz - verts[vo + tri_indices[i]].pos_u.xyz);
}

inline float2 apply_uv_xform(float2 uv, float4 xform, float rot) {
    float u = uv.x * xform.z;
    float v = uv.y * xform.w;
    if (abs(rot) > 1e-6f) {
        float s = sin(rot), c = cos(rot);
        return float2(u * c - v * s + xform.x, u * s + v * c + xform.y);
    }
    return float2(u + xform.x, v + xform.y);
}

// kiln patch k07: stateless hash in [0, 1) for stochastic alpha.
inline float kiln_hash01(uint x) {
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    x *= 0x846ca68bu;
    x ^= x >> 16u;
    return float(x >> 8u) * (1.0f / 16777216.0f);
}

// kiln patch k07: coverage alpha (alpha factor x base-texture alpha) of material `m` at a hit.
// kiln patch k15: ray-cone texture LOD. log2 of the pixel footprint in UV units for a triangle with world edges
// e1, e2 and UV edges du1, du2 (before the material's UV scale `uv_xform.zw`) seen with footprint width `foot`.
inline float kiln_lod_uv(float3 e1, float3 e2, float2 du1, float2 du2, float4 uv_xform, float foot) {
    float uv_area = abs(du1.x * du2.y - du1.y * du2.x) * abs(uv_xform.z * uv_xform.w);
    float w_area = length(cross(e1, e2));
    // kiln patch k31: -0.5 LOD bias. sqrt(area ratio) is the mean stretch of the two UV axes; matched to EEVEE
    // by sweep (+0.5 and -1.0 both worse, NOTES k31).
    return (uv_area > 0.0f && w_area > 0.0f && foot > 0.0f) ? log2(foot * sqrt(uv_area / w_area)) - 0.5f : -64.0f;
}

// kiln patch m03: fast mode with material graphs. Small kernels (kiln_mat_hits.metal) run before kernel_realtime and leave
// the camera hit and its graph's channels in out_buf, 16 words: t, u, v, triangle, instance, then halves base.xyz, rough,
// emission.xyz, metal, tint.xyz, spec, coat, coat rough, trans, ior, aniso, its rotation, the octahedral normal, and which
// channels the graph wrote (KM_OUT's modes). km_aux, 16 words, only in scenes that need them (env_hdr->_pad.w: 1 graphs,
// 2 with refraction, 4 a graph drives alpha): 0-3 blocked light taps, 4 penumbra, 5 flags (1 refracted hit, 2 4 ambient
// occlusion rays blocked, 8 reflection hit, 16 the refracted hit waits for its graph), 6 reflection distance, 7-11
// refracted hit (instance, t, u, v, triangle), 12-15 its surface (km_pack_small; before that the ray's direction).
#if defined(__METAL_VERSION__)
#ifndef KILN_MAT
#define KM_HOOK 1
#endif
inline uint km_half2(float a, float b) { return as_type<uint>(half2(a, b)); }
inline float2 km_unhalf2(uint v) { return float2(as_type<half2>(v)); }
#else
inline uint km_half2(float a, float b) { return f32tof16(a) | (f32tof16(b) << 16u); }
inline float2 km_unhalf2(uint v) { return float2(f16tof32(v & 0xFFFFu), f16tof32(v >> 16u)); }
#endif

// kiln patch k175: kernels whose clear coat can have a normal of its own (a picture, or a graph's Coat Normal)
#if defined(KILN_MAT) || defined(KM_HOOK) || defined(KILN_RICH)
#define KILN_COAT_N 1
#endif

// kiln patch c01: linear colour of one vertex (GpuVertex.attr.w above the tangent bit, 10 bits per channel, square root).
inline float3 kiln_vertex_color(uint w) {
    float3 c = float3(float((w >> 1u) & 1023u), float((w >> 11u) & 1023u), float((w >> 21u) & 1023u)) * (1.0f / 1023.0f);
    return c * c;
}

// kiln patch c01: vertex colour at a hit, linear, white on a mesh without colours.
inline float3 kiln_hit_color(uint w0, uint w1, uint w2, float b0, float b1, float b2) {
    return kiln_vertex_color(w0) * b0 + kiln_vertex_color(w1) * b1 + kiln_vertex_color(w2) * b2;
}

// kiln patch m01: material graphs. Only the *_mat kernels define KILN_MAT, so every other kernel is unchanged.
#ifdef KILN_MAT
#define KM_PASS(i, t, d) , i, t, d
#define KM_DIR(d) d
//@include kiln_mat.metal
#define KM_PART 1
//@include kiln_mat_shade.metal
#undef KM_PART
#else
#define KM_PASS(i, t, d)
#define KM_DIR(d) float3(0.0f)
#endif

// kiln patch m15: KM_PATH = the two kernels that path-trace graphs: kernel_kiln_mat_path (with KILN_MAT) and
// kernel_pathtrace_pause (without). In every other kernel these are empty.
#ifdef KM_PATH
#define KM_PART 1
//@include kiln_mat_path.metal
#undef KM_PART
#define KM_RESOLVE resolve_surface_ch
#define KM_CHAN_ARG thread KmChan& km_ch,
#ifndef KILN_MAT
#define KM_PAUSE 1
#endif
#else
#define KM_RESOLVE resolve_surface
#define KM_CHAN_ARG
#endif

inline float kiln_tri_alpha(
    GpuMaterial m,
    GpuInstance inst,
    uint prim_id,
    float2 bary,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
#ifdef KILN_MAT
    uint km_inst,
    device const uint* km_words,
    float3 km_dir,
#endif
    float cone_w = 0.0f,
    float3 ray_dir = float3(0.0f)
) {
    uint vert_off = as_type<uint>(inst.nrm_r0.w);
    uint tri_off = as_type<uint>(inst.nrm_r1.w);
    uint idx_base = (tri_off + prim_id) * 3u;
    GpuVertex v0 = verts[vert_off + tri_indices[idx_base]];
    GpuVertex v1 = verts[vert_off + tri_indices[idx_base + 1u]];
    GpuVertex v2 = verts[vert_off + tri_indices[idx_base + 2u]];
    float wb = max(1.0f - bary.x - bary.y, 0.0f);
    float2 uv0 = float2(v0.pos_u.w, as_type<float>(v0.attr.y));
    float2 uv1 = float2(v1.pos_u.w, as_type<float>(v1.attr.y));
    float2 uv2 = float2(v2.pos_u.w, as_type<float>(v2.attr.y));
    float2 uv = apply_uv_xform(uv0 * wb + uv1 * bary.x + uv2 * bary.y, m.uv_xform, m.alpha_uv_rot.z);
    float alpha = m.alpha_uv_rot.x;
#ifdef KILN_PARTICLES
    if (KILN_PART(particles)) alpha *= kiln_particle_alpha(inst, v0, v1, v2, bary); // kiln patch k90
#endif
    if (m.tex_ids_a.x >= 0) {
        // kiln patch k15: `cone_w` = pixel footprint width at the hit (0 = mip 0); EEVEE clips the filtered alpha.
        float lod_uv = -64.0f;
        if (cone_w > 0.0f) {
            bool is_static = (inst.meta.y & 16u) != 0u;
            float3 de1 = v1.pos_u.xyz - v0.pos_u.xyz;
            float3 de2 = v2.pos_u.xyz - v0.pos_u.xyz;
            float3 e1 = is_static ? de1 : inst_xform_dir(inst, de1);
            float3 e2 = is_static ? de2 : inst_xform_dir(inst, de2);
            // kiln patch k24: the shading path's 2x-anisotropic footprint (width over |cos|, capped at 2x), so
            // grazing cut-outs clip on the alpha EEVEE's anisotropic filtering sees.
            float3 gnv = cross(e1, e2);
            float gl = length(gnv);
            float foot = cone_w;
            if (gl > 0.0f && dot(ray_dir, ray_dir) > 0.0f) {
                float cos_v = max(abs(dot(ray_dir, gnv)) / gl, 1e-3f);
                foot *= max(1.0f, 0.5f / cos_v);
            }
            lod_uv = kiln_lod_uv(e1, e2, uv1 - uv0, uv2 - uv0, m.uv_xform, foot);
        }
        alpha *= sample_tex_lod(m.tex_ids_a.x, uv, lod_uv, tex_descs, tex_pixels).w;
    }
#ifdef KM_ALPHA
    if ((m.shader_range.y & 0x80000000u) != 0u) {
        alpha = km_alpha(m, inst, km_inst, prim_id, bary, km_dir, alpha, -64.0f, verts, tri_indices, km_words, tex_descs, tex_pixels);
    }
#endif
    return alpha;
}

// Steps that spread well alone and against one another, one per see-through layer.
constant float kiln_layer_step[8] = {0.618034f, 0.557439f, 0.848858f, 0.732051f, 0.185353f, 0.414214f, 0.645751f, 0.316625f};

inline float kiln_mist_cover(uint inst, uint prim, float2 b, float near_t, device const GpuVertex* verts, device const uint* tri_indices, device const GpuInstance* instances) {
    uint vo = as_type<uint>(instances[inst].nrm_r0.w), io = (as_type<uint>(instances[inst].nrm_r1.w) + prim) * 3u;
    float2 at = (prim & 1u) == 0u ? float2(b.x + b.y, b.y) : float2(b.x, b.x + b.y);
    float r = clamp(1.0f - length(at * 2.0f - 1.0f), 0.0f, 1.0f);
    float a = r * r * (3.0f - 2.0f * r);
    if (a <= 0.0f) return 0.0f;
    a *= float(verts[vo + tri_indices[io]].attr.w & 65535u) * (1.0f / 65535.0f);
    if (near_t >= 0.0f && (instances[inst].meta.y & 256u) != 0u) {
        a *= smoothstep(0.0f, 1.0f, near_t / max(0.35f * kiln_card_width(instances[inst], prim, verts, tri_indices), 1e-5f));
    }
    return a;
}

// kiln patch k07: `blend_xi` selects the BLEND test. < 0: alpha-test at alpha_cutoff (kiln-phase0 behaviour);
// [0, 1): stochastic, pass with probability alpha (xi is decorrelated per primitive); >= 1: pass iff
// alpha > blend_xi - 1 (fixed threshold). MASK materials always test at alpha_cutoff.
inline bool tri_passes_alpha_mask(
    uint inst_id,
    uint prim_id,
    float2 bary,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    float blend_xi,
    float cone_w = 0.0f,
    float3 ray_dir = float3(0.0f),
    float near_t = -1.0f // kiln patch k90: distance from where a shadow or bounce ray starts
) {
    if ((instances[inst_id].meta.y & 1056u) == 1056u && blend_xi >= 0.0f) {
        uint xi = uint(blend_xi * 16777216.0f);
        float thr = (blend_xi >= 1.0f) ? (blend_xi - 1.0f)
                                       : fract(kiln_hash01((inst_id * 2654435769u + prim_id) ^ ((xi & 4095u) * 3266489917u))
                                               + float(xi >> 12u) * kiln_layer_step[(inst_id + prim_id) & 7u]);
        return kiln_mist_cover(inst_id, prim_id, bary, near_t, verts, tri_indices, instances) > thr;
    }
    GpuInstance inst = instances[inst_id];
    if ((inst.meta.y & 4u) == 0u) return true;
    uint mat_idx = resolve_mat_idx(inst, prim_id, tri_mats);
    GpuMaterial m = mats[mat_idx];
    uint flags = as_type<uint>(m.tex_ids_b.w);
    if (blend_xi < -1.5f && (flags & 524288u) == 0u) return false; // kiln patch k188: `kiln_clear_walk` looks for clear glass only
    if ((flags & 3072u) == 0u) return true; // LOBE_ALPHA_MASK (1 << 10) | LOBE_ALPHA_BLEND (1 << 11)
    float alpha = kiln_tri_alpha(m, inst, prim_id, bary, verts, tri_indices, tex_descs, tex_pixels KM_PASS(inst_id, tri_mats, ray_dir), cone_w, ray_dir);
#ifdef KILN_PARTICLES
    // kiln patch k90: a soft particle fades in along rays that start next to it, else two cards that cut through each
    // other shadow one another on one side of the cut only and the line shows.
    if (KILN_ALSO(particles, near_t >= 0.0f && (inst.meta.y & 256u) != 0u)) {
        alpha *= smoothstep(0.0f, 1.0f, near_t / max(0.35f * kiln_card_width(inst, prim_id, verts, tri_indices), 1e-5f));
    }
#endif
    if ((flags & 2048u) != 0u && blend_xi >= 0.0f) {
        // Each layer steps through the samples (upper 12 bits of xi) in its own way, from a start that changes with the
        // seed in the lower 12. With one number for all, two layers hide one another alike in the whole picture.
        uint xi = uint(blend_xi * 16777216.0f);
        float thr = (blend_xi >= 1.0f) ? (blend_xi - 1.0f)
                                       : fract(kiln_hash01((inst_id * 2654435769u + prim_id) ^ ((xi & 4095u) * 3266489917u))
                                               + float(xi >> 12u) * kiln_layer_step[(inst_id + prim_id) & 7u]);
        return alpha > thr;
    }
    return alpha >= m.alpha_uv_rot.y;
}

// kiln patch k42: unlit surfaces (LOBE_UNLIT = 1 << 8) are transparent to shadow rays (Blender's importer graph and
// Kiln's outline ink), so an inverted hull never shadows its own object. Vulkan: vulkan/ray_query.slang.
// Window glass (`mat shadow=clear`, LOBE_CLEAR_SHADOW = 1 << 19, k118) is too; `kiln_clear_through` gives its tint.
inline bool tri_unlit(uint inst_id, uint prim_id, device const uint* tri_mats, device const GpuInstance* instances,
                      device const GpuMaterial* mats) {
    GpuInstance inst = instances[inst_id];
    if ((inst.meta.y & 4u) == 0u) return false;
    return (as_type<uint>(mats[resolve_mat_idx(inst, prim_id, tri_mats)].tex_ids_b.w) & (256u | 524288u)) != 0u;
}

// kiln patch k61: outline ink = unlit (1 << 8) + single-sided (LOBE_CULL_BACK = 1 << 16), Kiln's inverted hull. It is a
// camera-only surface: EEVEE (Blender 5.3 eevee_horizon_scan_eval_lib.glsl, eevee_ray_trace_screen_lib.glsl) lights a
// surface from the world probe + a screen-space trace of the depth buffer, where only the hull's rim exists, so it never
// occludes indirect light. A secondary ray leaving the object meets its own hull from inside, front-facing, and saw
// black: no world light on inked objects in the path tracer. Secondary rays (bounces, raytraced reflection/refraction,
// wear/bevel probes) skip it; camera rays keep it (back faces culled), so outlines still draw.
inline bool tri_ink(uint inst_id, uint prim_id, device const uint* tri_mats, device const GpuInstance* instances,
                    device const GpuMaterial* mats) {
    GpuInstance inst = instances[inst_id];
    if ((inst.meta.y & 4u) == 0u) return false;
    return (as_type<uint>(mats[resolve_mat_idx(inst, prim_id, tri_mats)].tex_ids_b.w) & 65792u) == 65792u;
}

#if defined(__METAL_VERSION__)
// Back-facing hit of a single-sided material (LOBE_CULL_BACK = 1 << 16). Vulkan: `tri_culled_backface`.
inline bool tri_faces_away(uint inst_id, uint prim_id, float3 d, device const GpuVertex* verts, device const uint* tri_indices,
                           device const uint* tri_mats, device const GpuInstance* instances, device const GpuMaterial* mats) {
    GpuInstance ci = instances[inst_id];
    if ((ci.meta.y & 4u) == 0u || (as_type<uint>(mats[resolve_mat_idx(ci, prim_id, tri_mats)].tex_ids_b.w) & 65536u) == 0u) return false;
    uint vo = as_type<uint>(ci.nrm_r0.w);
    uint ib = (as_type<uint>(ci.nrm_r1.w) + prim_id) * 3u;
    float3 p0 = verts[vo + tri_indices[ib]].pos_u.xyz;
    float3 p1 = verts[vo + tri_indices[ib + 1u]].pos_u.xyz;
    float3 p2 = verts[vo + tri_indices[ib + 2u]].pos_u.xyz;
    // Object-space ray direction: nrm_r0..2 hold the columns of the inverse object-to-world 3x3.
    float3 od = d.x * ci.nrm_r0.xyz + d.y * ci.nrm_r1.xyz + d.z * ci.nrm_r2.xyz;
    return dot(cross(p1 - p0, p2 - p0), od) > 0.0f;
}

// Whether a triangle stops a ray. Not: a cut out or clear place, an unlit surface on the way of light, ink on the way of a
// bounced ray (k61), the back of a glTF single-sided material (LOBE_CULL_BACK = 1 << 16) for all but light rays, so that
// inverted-hull outlines work. Metal port of rig-render patch 03 (Vulkan: vulkan/ray_query.slang instead of `hw_*`).
inline bool tri_stops(uint inst, uint prim, float2 bary, float t, float3 d, bool shadow_ray, bool camera_ray, float blend_xi,
                      float cone_spread, device const GpuVertex* verts, device const uint* tri_indices, device const uint* tri_mats,
                      device const GpuInstance* instances, device const GpuMaterial* mats, device const GpuTexDesc* tex_descs,
                      device const uchar* tex_pixels) {
    if ((instances[inst].meta.y & 1056u) == 1056u)
        return tri_passes_alpha_mask(inst, prim, bary, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, blend_xi, 0.0f, d, camera_ray ? -1.0f : t);
    if (shadow_ray) {
        if (tri_unlit(inst, prim, tri_mats, instances, mats)) return false;
    } else {
        if (tri_faces_away(inst, prim, d, verts, tri_indices, tri_mats, instances, mats)) return false;
        if (!camera_ray && tri_ink(inst, prim, tri_mats, instances, mats)) return false;
    }
    return tri_passes_alpha_mask(inst, prim, bary, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, blend_xi, t * cone_spread, d, camera_ray ? -1.0f : t);
}

#endif

// kiln patch k188: whether a triangle is glass (TRANSMISSIVE = 1 << 3 stands for a mesh with some glass in it). Glass by a graph
// (LOBE_GRAPH_GLASS = 1 << 21) has no transmission among its constants; it counts as glass all over.
inline bool tri_glass(uint inst_id, uint prim_id, device const uint* tri_mats, device const GpuInstance* instances,
                      device const GpuMaterial* mats) {
    GpuInstance inst = instances[inst_id];
    uint m = resolve_mat_idx(inst, prim_id, tri_mats);
    return (inst.meta.y & 8u) != 0u && (mats[m].trans_col_w.w > 0.3f || (as_type<uint>(mats[m].tex_ids_b.w) & 2097152u) != 0u);
}

#if defined(__METAL_VERSION__)
// How a ray goes on that the first thing it met has let pass (`best`, `stops` false), or that met glass. A real call: few rays need it, `hw_closest`
// stands in a kernel up to 20 times, and with more than the first question pasted there 1 to 37 blocks of 8 x 4 pixels were wrong in scenes with a
// material graph, others in every picture (Apple M6, macOS 27.2; see `KILN_CALL`). Where a graph cuts holes the two functions that ask it are real
// calls themselves, and it stands in them.
#ifdef KM_ALPHA
inline
#else
KILN_CALL
#endif
HitInfo hw_further(instance_acceleration_structure accel, float3 o, float3 d, float t_min, float t_max, HitInfo best, uint mask,
                   bool stops, bool shadow_ray, bool camera_ray, float blend_xi, float cone_spread,
                   device const GpuVertex* verts, device const uint* tri_indices, device const uint* tri_mats,
                   device const GpuInstance* instances, device const GpuMaterial* mats, device const GpuTexDesc* tex_descs,
                   device const uchar* tex_pixels) {
    ray r;
    r.origin = o;
    r.direction = d;
    r.max_distance = t_max;
    float from = -1.0f, to = t_max; // the first surface, not a strand, that let the ray pass, and a little behind the last one
    uint2 p0 = uint2(INVALID_PRIM), p1 = p0, p2 = p0, p3 = p0; // the last four that did: they need not be asked again
    if (!stops && blend_xi < -1.5f) {
        from = best.t; // `kiln_clear_walk` looks for clear glass only: one question
        best.inst_id = INVALID_PRIM;
    } else if (!stops) {
        // One surface after the other, so a graph that cuts holes runs only for those that the ray reaches: with all in one question, as on
        // Vulkan, leaves took 37 % longer. kiln patch k22: up to 64 that let it pass (was 8), so dense foliage looks as on Vulkan (pines, SSIM
        // 0.984 with 8); behind them one question for all the rest.
        intersector<triangle_data, instancing> inter;
        inter.assume_geometry_type(geometry_type::triangle);
        inter.force_opacity(forced_opacity::opaque);
        for (int s = 1;; ++s) {
            if ((instances[best.inst_id].meta.y & 1056u) == 1056u) s = 64; // kiln patch k232: spray is thousands of quads, one question for all
            if (from < 0.0f && ((instances[best.inst_id].meta.y & 2048u) == 0u || s == 64)) from = best.t;
            p3 = p2; p2 = p1; p1 = p0; p0 = uint2(best.inst_id, best.prim_id);
            r.min_distance = kiln_behind(best.t);
            best.inst_id = INVALID_PRIM;
            to = s < 64 ? min(t_max, kiln_beyond(o, r.min_distance)) : t_max;
            if (s == 64 || r.min_distance >= t_max) break;
            auto res = inter.intersect(r, accel, mask);
            if (res.type != intersection_type::triangle) break;
            best = {res.distance, res.triangle_barycentric_coord.x, res.triangle_barycentric_coord.y, res.instance_id, res.primitive_id};
            if (tri_stops(best.inst_id, best.prim_id, float2(best.u, best.v), best.t, d, shadow_ray, camera_ray, blend_xi, cone_spread,
                          verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels)) break;
        }
    }
    // kiln patch k213: a light ray that asks neither for solid things nor for glass is that of `hw_occluded`: whatever stops it will do
    if (shadow_ray && (mask & (MASK_OPAQUE_SHADOW | MASK_TRANS_SHADOW)) == 0u && best.inst_id != INVALID_PRIM) return best;
    // Where two things lie in one place an `intersector` meets one only, either of them, and the next one begins behind both. Two questions more
    // look for the other one. They stand here one after the other: written as one loop, one path-traced picture in 1,000 had a wrong block.
    intersection_params p;
    p.assume_geometry_type(geometry_type::triangle);
    if (from >= 0.0f) {
        // kiln patch k182: in the place of a surface that was passed (the skin under a clear copy of itself, the wall under a label)
        r.min_distance = max(t_min, as_type<float>(max(as_type<uint>(from), 1u) - 1u));
        r.max_distance = to;
        intersection_query<triangle_data, instancing> query;
        query.reset(r, accel, mask, p);
        while (query.next()) {
            uint2 c = uint2(query.get_candidate_instance_id(), query.get_candidate_primitive_id());
            if (all(c == p0) || all(c == p1) || all(c == p2) || all(c == p3)) continue;
            if (tri_stops(c.x, c.y, query.get_candidate_triangle_barycentric_coord(), query.get_candidate_triangle_distance(), d, shadow_ray, camera_ray,
                          blend_xi, cone_spread, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels)) query.commit_triangle_intersection();
        }
        if (query.get_committed_intersection_type() == intersection_type::triangle && (best.inst_id == INVALID_PRIM || query.get_committed_distance() < best.t)) {
            float2 bary = query.get_committed_triangle_barycentric_coord();
            best = {query.get_committed_distance(), bary.x, bary.y, query.get_committed_instance_id(), query.get_committed_primitive_id()};
        }
    }
    // kiln patch k188: what else lies in the place of glass goes first, or a ray through a glass would leave the table it stands on behind. Each
    // triangle is asked for its own material: a mesh may be glass in part. A light ray only wants to know that something stops it, unless it asks
    // for see-through things alone (`shadow_transmittance`).
    if (best.inst_id == INVALID_PRIM || (shadow_ray && (mask & MASK_OPAQUE_SHADOW) != 0u) || blend_xi < -1.5f ||
        !tri_glass(best.inst_id, best.prim_id, tri_mats, instances, mats)) return best;
    r.min_distance = max(t_min, as_type<float>(max(as_type<uint>(best.t), 1u) - 1u));
    r.max_distance = min(t_max, kiln_beyond(o, best.t)); // not one float: a hit at the very end of a range does not count
    p.force_opacity(forced_opacity::non_opaque);
    intersection_query<triangle_data, instancing> query;
    query.reset(r, accel, mask, p);
    while (query.next()) {
        uint2 c = uint2(query.get_candidate_instance_id(), query.get_candidate_primitive_id());
        if (tri_glass(c.x, c.y, tri_mats, instances, mats)) continue;
        if (tri_stops(c.x, c.y, query.get_candidate_triangle_barycentric_coord(), query.get_candidate_triangle_distance(), d, shadow_ray, camera_ray,
                      blend_xi, cone_spread, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels)) query.commit_triangle_intersection();
    }
    if (query.get_committed_intersection_type() == intersection_type::triangle) {
        float2 bary = query.get_committed_triangle_barycentric_coord();
        best = {query.get_committed_distance(), bary.x, bary.y, query.get_committed_instance_id(), query.get_committed_primitive_id()};
    }
    return best;
}
#endif

// A real call in the kernels where a material graph cuts holes, for the same reason (see `KILN_CALL`): the graph is run in here. All other
// kernels are steady with it pasted, and those that run graphs 10 % quicker.
#if defined(KM_ALPHA) && defined(__METAL_VERSION__)
__attribute__((noinline))
#endif
inline bool hw_closest(
    instance_acceleration_structure accel,
    bool has_alpha_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    float3 o,
    float3 d,
    float t_min,
    float t_max,
    thread HitInfo& best,
    bool shadow_ray = false,
    uint ray_mask = MASK_ALL_VISIBLE,
    float blend_xi = -1.0f,
    float cone_spread = 0.0f,
    bool camera_ray = false // kiln patch k61: false = secondary ray, skips outline ink
) {
    ray r;
    r.origin = o;
    r.direction = d;
    r.min_distance = t_min;
    r.max_distance = t_max;

    uint mask = shadow_ray ? (ray_mask & MASK_ALL_SHADOW) : ray_mask;
    best.inst_id = INVALID_PRIM;
    best.prim_id = INVALID_PRIM;
    intersector<triangle_data, instancing> inter;
    inter.assume_geometry_type(geometry_type::triangle);
    inter.force_opacity(forced_opacity::opaque);
    auto res = inter.intersect(r, accel, mask);
    if (res.type != intersection_type::triangle) return false;
    best = {res.distance, res.triangle_barycentric_coord.x, res.triangle_barycentric_coord.y, res.instance_id, res.primitive_id};
    uint kind = instances[best.inst_id].meta.y;
    bool stops = !has_alpha_mask || (kind & 4u) == 0u ||
                 tri_stops(best.inst_id, best.prim_id, float2(best.u, best.v), best.t, d, shadow_ray, camera_ray, blend_xi, cone_spread,
                           verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels);
    // a light ray only wants to know that something stops it, unless it asks for see-through things alone (`shadow_transmittance`)
    if (stops && ((kind & 8u) == 0u || (shadow_ray && (mask & MASK_OPAQUE_SHADOW) != 0u))) return true;
    best = hw_further(accel, o, d, t_min, t_max, best, mask, stops, shadow_ray, camera_ray, blend_xi, cone_spread, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels);
    return best.inst_id != INVALID_PRIM;
}

#if defined(KM_ALPHA) && defined(__METAL_VERSION__)
__attribute__((noinline)) // see `hw_further`
#endif
inline bool hw_occluded(
    instance_acceleration_structure accel,
    bool has_alpha_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    float3 o,
    float3 d,
    float t_min,
    float t_max,
    uint ray_mask = MASK_ALL_SHADOW,
    float blend_xi = -1.0f
) {
    ray r;
    r.origin = o;
    r.direction = d;
    r.min_distance = t_min;
    r.max_distance = t_max;

    intersector<triangle_data, instancing> inter;
    inter.assume_geometry_type(geometry_type::triangle);
    inter.force_opacity(forced_opacity::opaque);
    if (!has_alpha_mask) {
        inter.accept_any_intersection(true);
        return inter.intersect(r, accel, ray_mask).type != intersection_type::none;
    }
    // Two-stage mask-aware reject: solid blockers terminate on first hit without looping over opaque geometry.
    // kiln patch k186: what the camera does not see (MASK_FLAG_SHADOW) is solid or cut out. An `intersector` cannot tell which, so these are
    // asked below with the see-through ones.
    uint solid_mask = ray_mask & (MASK_OPAQUE_SHADOW | MASK_TRANS_SHADOW);
    if (solid_mask != 0u) {
        inter.accept_any_intersection(true);
        if (inter.intersect(r, accel, solid_mask).type != intersection_type::none) return true;
    }
    uint alpha_mask = ray_mask & (MASK_ALPHA_SHADOW | MASK_FLAG_SHADOW);
    if (alpha_mask == 0u) return false;
    inter.accept_any_intersection(false);
    auto res = inter.intersect(r, accel, alpha_mask);
    if (res.type != intersection_type::triangle) return false;
    if (tri_stops(res.instance_id, res.primitive_id, res.triangle_barycentric_coord, res.distance, d, true, false, blend_xi, 0.0f,
                  verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels)) return true;
    HitInfo best = {res.distance, 0.0f, 0.0f, res.instance_id, res.primitive_id};
    return hw_further(accel, o, d, t_min, t_max, best, alpha_mask, false, true, false, blend_xi, 0.0f, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels).inst_id != INVALID_PRIM;
}

KILN_CALL float hw_mist(instance_acceleration_structure accel, device const GpuVertex* verts, device const uint* tri_indices, device const uint* tri_mats,
                        device const GpuInstance* instances, device const GpuMaterial* mats, device const GpuTexDesc* tex_descs,
                        device const uchar* tex_pixels, float3 o, float3 d, float t_min, float t_max, float blend_xi) {
    ray r;
    r.origin = o;
    r.direction = d;
    r.min_distance = t_min;
    r.max_distance = t_max;
    intersection_params p;
    p.assume_geometry_type(geometry_type::triangle);
    p.force_opacity(forced_opacity::non_opaque);
    intersection_query<triangle_data, instancing> query;
    query.reset(r, accel, MASK_ALPHA_SHADOW, p);
    float tr = 1.0f;
    while (query.next()) {
        uint i = query.get_candidate_instance_id(), k = query.get_candidate_primitive_id();
        float2 bary = query.get_candidate_triangle_barycentric_coord();
        float t = query.get_candidate_triangle_distance();
        if ((instances[i].meta.y & 1056u) == 1056u) {
            tr *= 1.0f - 0.2f * kiln_mist_cover(i, k, bary, t, verts, tri_indices, instances);
            if (tr < 1e-3f) return 0.0f;
        } else if (tri_stops(i, k, bary, t, d, true, false, blend_xi, 0.0f, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels)) {
            return 0.0f;
        }
    }
    return tr;
}

// ── Environment Evaluation & 2D CDF Importance Sampling ──────────────────────
inline float3 sample_env_equirect(
    float u,
    float v,
    uint off,
    uint w,
    uint h,
    device const float4* env_pix
) {
    float fx = u * float(w) - 0.5f;
    float fy = v * float(h) - 0.5f;
    int x0 = int(floor(fx));
    int y0 = clamp(int(floor(fy)), 0, int(h) - 1);
    int y1 = min(y0 + 1, int(h) - 1);
    uint ix0 = uint(((x0 % int(w)) + int(w)) % int(w));
    uint ix1 = (ix0 + 1u) % w;
    float tx = fx - float(x0);
    float ty = clamp(fy - float(y0), 0.0f, 1.0f);
    float3 c0 = mix(env_pix[off + uint(y0) * w + ix0].xyz, env_pix[off + uint(y0) * w + ix1].xyz, tx);
    float3 c1 = mix(env_pix[off + uint(y1) * w + ix0].xyz, env_pix[off + uint(y1) * w + ix1].xyz, tx);
    return mix(c0, c1, ty);
}

inline float3 eval_env_dir(
    float3 dir,
    device const GpuEnvHeader& eh,
    device const float4* env_pix
) {
    uint w = eh.dims.x, h = eh.dims.y;
    if (w == 0u || h == 0u) return float3(0.18f);
    float rot = as_type<float>(eh.dims.w);
    float phi = atan2(dir.y, dir.x) + rot;
    float u = phi * (1.0f / TAU);
    u -= floor(u);
    float v = acos(clamp(dir.z, -1.0f, 1.0f)) * INV_PI;
    return sample_env_equirect(u, v, 0u, w, h, env_pix);
}

inline float3 eval_env_mip_img(
    float3 dir,
    float roughness,
    device const GpuEnvHeader& eh,
    device const float4* env_pix
) {
    uint num_mips = eh.mip_info.w;
    if (num_mips <= 1u || eh.mip_info.y == 0u || eh.mip_info.z == 0u) {
        return eval_env_dir(dir, eh, env_pix);
    }
    float rot = as_type<float>(eh.dims.w);
    float phi = atan2(dir.y, dir.x) + rot;
    float u = phi * (1.0f / TAU);
    u -= floor(u);
    float v = acos(clamp(dir.z, -1.0f, 1.0f)) * INV_PI;

    float lod = clamp(roughness, 0.0f, 1.0f) * float(num_mips - 1u);
    uint m0 = min(uint(floor(lod)), num_mips - 1u);
    uint m1 = min(m0 + 1u, num_mips - 1u);
    float t = lod - float(m0);

    uint off = eh.mip_info.x;
    uint mw = eh.mip_info.y;
    uint mh = eh.mip_info.z;
    for (uint i = 0u; i < m0; ++i) {
        off += mw * mh;
        mw = max(mw >> 1u, 8u);
        mh = max(mh >> 1u, 4u);
    }
    // kiln patch m08: mip 0 is the map itself, less the sun that is a light of its own
    float3 c0 = m0 == 0u ? sample_env_equirect(u, v, 0u, eh.dims.x, eh.dims.y, env_pix)
                         : sample_env_equirect(u, v, off, mw, mh, env_pix);
    float top = max(max(c0.x, c0.y), c0.z);
    if (m0 == 0u && eh.sh_l2[0].w > 0.0f && top > eh.sh_l2[0].w) c0 *= eh.sh_l2[0].w / top;
    if (m1 == m0 || t <= 1e-4f) return c0;
    uint off1 = off + mw * mh;
    uint mw1 = max(mw >> 1u, 8u);
    uint mh1 = max(mh >> 1u, 4u);
    float3 c1 = sample_env_equirect(u, v, off1, mw1, mh1, env_pix);
    return mix(c0, c1, t);
}

// kiln patch k48: Kiln `world reflect=` (kiln-bridge world()): glossy rays see a studio sky, Background
// (0.92, 0.94, 1.0) x MapRange(Generated.z, -0.2..0.8 -> 0.03 r..r), mixed in by Light Path "Is Glossy Ray";
// camera, diffuse and light-sampling rays see the plain colour. eh._pad.z = r (0 = off).
inline float3 kiln_reflect_sky(float3 dir, float kr) {
    return float3(0.92f, 0.94f, 1.0f) * mix(0.03f * kr, kr, clamp(dir.z + 0.2f, 0.0f, 1.0f));
}

// Glossy (prefiltered) world lookups: the k48 sky when the world has one.
inline float3 eval_env_mip(
    float3 dir,
    float roughness,
    device const GpuEnvHeader& eh,
    device const float4* env_pix
) {
    float kr = as_type<float>(eh._pad.z);
    if (kr > 0.0f) return kiln_reflect_sky(dir, kr);
    return eval_env_mip_img(dir, roughness, eh, env_pix);
}

// kiln patch k132: what is seen towards `d` from the middle of the room around the camera (Kiln `world room_light=`). In the
// sky's pixels at `eh.lit.x` (bits, 0 = no room): the place and the rows of its 360 picture, the copies of it from 256x128 down
// to 32x16, and the picture itself. `roughness` is spread over the five as in eval_env_mip.
inline float3 eval_room(float3 d, float roughness, device const GpuEnvHeader& eh, device const float4* env_pix) {
    uint at = as_type<uint>(eh.lit.x) + 1u;
    uint rows = max(uint(env_pix[at - 1u].w), 1u);
    float u = atan2(d.y, d.x) * (1.0f / TAU);
    u -= floor(u);
    float v = acos(clamp(d.z, -1.0f, 1.0f)) * INV_PI;
    float lod = clamp(roughness, 0.0f, 1.0f) * 4.0f;
    uint m = min(uint(lod), 3u);
    uint off0 = m == 0u ? 43520u : (131072u - (131072u >> (2u * (max(m, 1u) - 1u)))) / 3u;
    uint h0 = m == 0u ? rows : (256u >> m);
    uint off1 = (131072u - (131072u >> (2u * m))) / 3u;
    uint h1 = 128u >> m;
    float3 c0 = sample_env_equirect(u, v, at + off0, 2u * h0, h0, env_pix);
    float3 c1 = sample_env_equirect(u, v, at + off1, 2u * h1, h1, env_pix);
    return mix(c0, c1, lod - float(m));
}

// Glossy lookups in a direction that is not followed: the room when there is one, else the world.
inline float3 eval_probe(float3 d, float roughness, device const GpuEnvHeader& eh, device const float4* env_pix) {
    float3 c;
    if (as_type<uint>(eh.lit.x) != 0u) {
        c = eval_room(d, roughness, eh, env_pix);
    } else {
        c = eval_env_mip(d, roughness, eh, env_pix);
    }
    return c;
}

// kiln patch k128: the sun itself, for camera rays: its light over the disc its angle gives, darker towards the edge (the
// usual 0.6 of limb darkening), and no more than 40, so that the edge of the disc stays smooth.
inline float3 kiln_sun_disc(float3 d, device const GpuLight* lights, device const GpuEnvHeader& eh) {
    uint i = as_type<uint>(eh.lit.z);
    float3 c = float3(0.0f);
    if (i != 0u) {
        float3 e = d + normalize(lights[i - 1u].dir_power.xyz);
        float r = 2.0f * sin(0.25f * max(lights[i - 1u].extra.x, 0.001f)), x = dot(e, e) / (r * r);
        if (x < 1.0f && d.z > 0.0f) { // the lower half of a sky is ground
            float3 all = lights[i - 1u].color_sy.xyz / (3.14159265f * r * r);
            c = all * (min(1.0f, 40.0f / max(max(all.x, max(all.y, all.z)), 1e-6f)) * (0.4f + 0.6f * sqrt(1.0f - x)) * 1.25f * as_type<float>(eh._pad.y));
        }
    }
    return c;
}

inline float3 eval_env_bg(
    float3 dir,
    device const GpuEnvHeader& eh,
    device const float4* env_pix
) {
    float blur = as_type<float>(eh._pad.x);
    float bg_scale = as_type<float>(eh._pad.y);
    float3 c = (blur <= 1e-4f) ? eval_env_dir(dir, eh, env_pix) : eval_env_mip_img(dir, blur, eh, env_pix);
    return c * bg_scale;
}

inline float3 env_brdf_approx(float3 f0, float roughness, float nov) {
    const float4 c0 = float4(-1.0f, -0.0275f, -0.572f, 0.022f);
    const float4 c1 = float4(1.0f, 0.0425f, 1.04f, -0.04f);
    float4 r = roughness * c0 + c1;
    float a004 = min(r.x * r.x, exp2(-9.28f * nov)) * r.x + r.y;
    float2 ab = float2(-1.04f, 1.04f) * a004 + r.zw;
    return clamp(f0 * ab.x + ab.y, float3(0.0f), float3(1.0f));
}

// kiln patch m09: what a GGX surface reflects of an even world, for the fast mode. EEVEE's split sum with its energy of
// repeated bounces (Fdez-Aguera 2019, "A Multiple-Scattering Microfacet Model for Real-Time Image-based Lighting"):
// f0 * a + b, a and b integrated on a grid of 8 roughness x 12 dot(n, v) steps, two unorm16 per word.
constant uint kiln_ggx_ab[96] = {
    4208002329u, 2666815755u, 1574740515u, 873909225u, 448259400u, 207418275u, 83426055u, 27393630u, 6553500u, 917490u, 65535u, 65535u,
    3091742178u, 2446550676u, 1523229503u, 860802002u, 446817501u, 209122099u, 85195436u, 28507674u, 7077739u, 1048524u, 131039u, 65507u,
    1892912190u, 1499498837u, 1100523717u, 706791515u, 403365680u, 205450663u, 91944444u, 34863708u, 10550387u, 2358624u, 392654u, 65038u,
    1079426465u, 833467320u, 615102581u, 427672682u, 274125202u, 159702236u, 83289438u, 38005577u, 14675767u, 4518350u, 1045393u, 128215u,
    625989725u, 461424933u, 332186444u, 231850574u, 154649637u, 97175407u, 56544062u, 29871879u, 13816452u, 5297569u, 1497184u, 187086u,
    387376581u, 266587643u, 184467764u, 126073091u, 83997585u, 53850111u, 32812486u, 18656396u, 9612305u, 4238374u, 1420456u, 241023u,
    262204439u, 164219227u, 107656600u, 71018415u, 46308631u, 29463730u, 18124258u, 10586182u, 5735326u, 2719676u, 1080446u, 227786u,
    194571967u, 107986876u, 66233582u, 41652727u, 26313571u, 16414636u, 9989627u, 5858762u, 3235523u, 1595559u, 676683u, 151179u,
};

inline float2 kiln_split_sum(float roughness, float nov) {
    float x = clamp(roughness, 0.0f, 1.0f) * 7.0f, y = clamp(nov, 0.0f, 1.0f) * 11.0f;
    uint i = min(uint(x), 6u), j = min(uint(y), 10u);
    float2 c[4];
    for (uint k = 0u; k < 4u; ++k) {
        uint w = kiln_ggx_ab[(i + (k >> 1u)) * 12u + j + (k & 1u)];
        c[k] = float2(float(w & 65535u), float(w >> 16u)) * (1.0f / 65535.0f);
    }
    float fy = y - float(j);
    return mix(mix(c[0], c[1], fy), mix(c[2], c[3], fy), x - float(i));
}

// The gain by light that leaves the surface after more than one bounce.
inline float3 kiln_bounce_gain(float3 f0, float2 ab) {
    float miss = 1.0f - min(ab.x + ab.y, 1.0f);
    float3 fa = f0 + (float3(1.0f) - f0) * (1.0f / 21.0f);
    return float3(1.0f) + fa * miss / (float3(1.0f) - fa * miss);
}

inline float3 kiln_reflectance(float3 f0, float roughness, float nov) {
    float2 ab = kiln_split_sum(roughness, nov);
    float f90 = clamp(50.0f * max(max(f0.x, f0.y), f0.z), 0.0f, 1.0f);
    return (f0 * ab.x + float3(f90 * ab.y)) * kiln_bounce_gain(f0, ab);
}

// kiln patch k216: the table of the soft light in which the wide lamp of a photo's sky (k210) is still there: for what does not get
// the light of the lamp itself.
#define KILN_WHOLE_SKY 9u

// kiln patch k16: `l2_w` scales the L2 band (0 = L1 irradiance, as Blender EEVEE's world lighting). `at`: 0 or KILN_WHOLE_SKY.
inline float3 eval_env_sh(float3 n, device const GpuEnvHeader& eh, float l2_w = 1.0f, uint at = 0u) {
    float x = n.x, y = n.y, z = n.z;
    const float c0 = PI;
    const float c1 = (2.0f * PI) / 3.0f;
    const float c2 = PI * 0.25f * l2_w;
    float3 c = eh.sh_l2[at].xyz * (0.282095f * c0)
        + eh.sh_l2[at + 1u].xyz * (0.488603f * y * c1)
        + eh.sh_l2[at + 2u].xyz * (0.488603f * z * c1)
        + eh.sh_l2[at + 3u].xyz * (0.488603f * x * c1)
        + eh.sh_l2[at + 4u].xyz * (1.092548f * x * y * c2)
        + eh.sh_l2[at + 5u].xyz * (1.092548f * y * z * c2)
        + eh.sh_l2[at + 6u].xyz * (0.315392f * (3.0f * z * z - 1.0f) * c2)
        + eh.sh_l2[at + 7u].xyz * (1.092548f * x * z * c2)
        + eh.sh_l2[at + 8u].xyz * (0.546274f * (x * x - y * y) * c2);
    return max(c, float3(0.0f));
}

// kiln patch k18: EEVEE's sphere-probe reflection: the dominant direction (Frostbite listing 22), Blender's
// roughness -> mip mapping (`sphere_probe_roughness_to_lod`; the mips are GGX-prefiltered at the matching
// roughness on the CPU, eval_env_mip spreads its `roughness` linearly over the 5 mips), and the blend to the
// world's diffuse SH above roughness 0.7 (`sphere_probe_roughness_to_mix_fac`).
inline float3 kiln_probe_spec(float3 n, float3 wo, float roughness, device const GpuEnvHeader& eh,
                              device const float4* env_pix, float l2_w) {
    float m = roughness * roughness;
    float sm = 1.0f - m;
    float3 d = normalize(mix(n, reflect(-wo, n), sm * (sqrt(sm) + m)));
    float ratio = clamp(roughness / 0.7f, 0.0f, 1.0f);
    float3 c = eval_probe(d, ratio * 0.6f + sqrt(ratio) * 0.4f, eh, env_pix); // k132
    float f = clamp((roughness - 0.7f) / 0.2f, 0.0f, 1.0f);
    return mix(c, eval_env_sh(d, eh, l2_w, KILN_WHOLE_SKY) * INV_PI, f * f);
}

inline float env_pdf_dir(float3 dir, device const GpuEnvHeader& eh, device const float4* env_pix) {
    float tw = as_type<float>(eh.dims.z);
    if (tw <= 1e-6f) return 1.0f / (4.0f * PI);
    uint w = eh.dims.x, h = eh.dims.y;
    float rot = as_type<float>(eh.dims.w);
    float phi = atan2(dir.y, dir.x) + rot;
    float u = phi * (1.0f / TAU);
    u -= floor(u);
    float theta = acos(clamp(dir.z, -1.0f, 1.0f));
    uint x = min(uint(u * float(w)), w - 1u);
    uint y = min(uint((theta * INV_PI) * float(h)), h - 1u);
    // The CDF weights each texel by luminance times its exact solid angle (`BakedEnv::build`),
    // so the solid-angle density is the texel luminance over the total weight, times `wh / 2π²`.
    float lum = max(luma(env_pix[y * w + x].xyz), 1e-5f);
    return (lum * float(w * h)) / (tw * 2.0f * PI * PI);
}

// Bin of the normalized CDF `cdf[off .. off + n)` holding `u`, with `u`'s position inside the
// bin in `frac`. Takes an offset rather than a pointer so the Vulkan translation can index buffers.
inline uint env_pick_bin(device const float* cdf, uint off, uint n, float u, thread float& frac) {
    uint lo = 0u, hi = n - 1u;
    while (lo < hi) {
        uint mid = (lo + hi) >> 1u;
        if (cdf[off + mid] < u) lo = mid + 1u; else hi = mid;
    }
    float c0 = lo > 0u ? cdf[off + lo - 1u] : 0.0f;
    float width = cdf[off + lo] - c0;
    frac = clamp(width > 0.0f ? (u - c0) / width : 0.5f, 0.0f, 0.999999f);
    return lo;
}

inline void sample_env(
    float2 u_rand,
    device const GpuEnvHeader& eh,
    device const float4* env_pix,
    device const float* row_cdf,
    device const float* cond_cdf,
    thread float3& out_dir,
    thread float3& out_rad,
    thread float& out_pdf
) {
    uint w = eh.dims.x, h = eh.dims.y;
    float fy, fx;
    uint y = env_pick_bin(row_cdf, 0u, h, u_rand.y, fy);
    uint row_off = y * w;
    uint x = env_pick_bin(cond_cdf, row_off, w, u_rand.x, fx);
    // A uniform point in the texel's solid angle: uniform in `phi` and in `cos(theta)`.
    float rot = as_type<float>(eh.dims.w);
    float phi = (float(x) + fx) / float(w) * TAU - rot;
    float cos0 = cos(float(y) * PI / float(h));
    float cos1 = cos(float(y + 1u) * PI / float(h));
    float cos_t = clamp(mix(cos0, cos1, fy), -1.0f, 1.0f);
    float sin_t = sqrt(max(1.0f - cos_t * cos_t, 0.0f));
    out_dir = float3(sin_t * cos(phi), sin_t * sin(phi), cos_t);
    // Radiance as BSDF-sampled rays see it, so both MIS strategies estimate the same integral.
    out_rad = eval_env_dir(out_dir, eh, env_pix);
    float tw = max(as_type<float>(eh.dims.z), 1e-6f);
    float lum = max(luma(env_pix[row_off + x].xyz), 1e-5f);
    out_pdf = max((lum * float(w * h)) / (tw * 2.0f * PI * PI), 1e-5f);
}

// ── OpenPBR Surface Resolution & BSDF ────────────────────────────────────────
struct Surface {
    float3 specular_color;
    float3 pos;
    float3 geom_n;
    float3 n;
    float3 tangent;
    float3 bitangent;
    float3 base_color;
    float roughness;
    float alpha_x;
    float alpha_y;
    float metalness;
    float ior;
    float spec_w;
    float coat_w;
    float coat_r;
#ifdef KILN_COAT_N
    float3 coat_n; // kiln patch m01: Principled's Coat Normal, which bump leaves alone; 0 = the surface's
#endif
    float coat_darkening;
    float trans_w;
    float dispersion;
    float transmission_depth;
    float3 trans_col;
    uint material_flags;
    float fuzz_r;
    float fuzz_w;
    float3 fuzz_col;
    float3 emission;
    float baked_ao;
    float micro_ao;
    uint obj_id;
    uint light_sets;     // kiln patch k104: the sets of `only` lights that shine on its object, a bit each
    bool shadow_catcher;
    bool front;
    float3 transl_col;   // kiln patch k82: colour of the light that comes through a thin surface
    float transl_w;      // its share of the material, like the factor of a Principled / Translucent Mix Shader
    float3 sss_radius;   // kiln patch k83: subsurface mean free path per channel (m)
    float sss_w;         // Principled Subsurface Weight: this share of the diffuse goes through the volume
    float sss_g;         // its anisotropy
    bool water;          // kiln patch k110: `sss_radius` = light scattered per metre inside
    float foam;          // share of the water's surface under foam
    bool foamy;          // this hit is on the foam
    float hair;          // kiln patch k87: 1 = a round strand, shaded by kiln_hair_*
    float hair_x;        // where across it, -1..1
    float hair_b;       // kiln patch k87: least width of a hair's lobes after a bounce (Cycles' filter glossy)
    float3 hair_t;       // its direction, root to tip
    float3 smooth_n;     // kiln patch k229: the normal between the corners, as long as the triangle is wide; 0 = a flat one
    float lift;          // how far the smooth surface stands above the triangle here (m)
#ifdef KILN_RICH
    float3 coat_col;     // kiln patch k223: what the coat leaves of the light, seen from here (weight 0: white)
    float coat_ior;
    float3 film;         // thin film: weight, thickness (nm), index
    float matte_r;       // roughness of the matte part
#endif
};

inline void make_onb(float3 n, thread float3& t, thread float3& b) {
    float3 up = abs(n.z) < 0.999f ? float3(0.0f, 0.0f, 1.0f) : float3(1.0f, 0.0f, 0.0f);
    t = normalize(cross(up, n));
    b = cross(n, t);
}

// kiln patch k147: a normal that points away from the eye is turned until it is seen as flat as the surface itself is, 0.02 at
// most. It used to jump from 0.02 to 0.04: flat water mirrored other land from 50 eye heights on, a hard line under the shore.
inline float3 kiln_seen(float3 n, float3 gn, float3 wo) {
    float ndv = dot(n, wo), least = clamp(abs(dot(gn, wo)), 1e-4f, 0.02f);
    return (ndv < least) ? normalize(n + wo * (least - ndv)) : n;
}

// kiln patch k58: Cycles' `ensure_valid_specular_reflection` (Blender, intern/cycles/kernel/closure/bsdf_util.h,
// Apache-2.0; Cycles applies it to glossy and glass closures under the default Bump Map Correction): when reflecting
// the view direction `i` about the shading normal `n` would leave the geometric surface `ng` (both facing `i`), turn
// `n` towards `ng` just enough that the reflection clears it. On coarse smooth-shaded glass the raw normal sends rays
// into total internal reflection that the geometry contradicts, and they stay trapped until the glossy limit.
inline float3 kiln_valid_reflection_n(float3 ng, float3 i, float3 n) {
    float3 r = 2.0f * dot(n, i) * n - i;
    float iz = dot(i, ng);
    float threshold = min(0.9f * iz, 0.01f);
    if (dot(ng, r) >= threshold || all(abs(n - ng) < float3(1e-6f))) return n;
    float3 x = n - dot(n, ng) * ng;
    float xl = length(x);
    x = (xl > 1e-8f) ? (x / xl) : n;
    float ix = dot(i, x);
    float a = ix * ix + iz * iz;
    float b = 2.0f * (a + iz * threshold);
    float c = (threshold + iz) * (threshold + iz);
    float disc = sqrt(max(b * b - 4.0f * a * c, 0.0f));
    float nz2 = (ix < 0.0f) ? (0.25f * (b + disc) / a) : (0.25f * (b - disc) / a);
    return sqrt(max(1.0f - nz2, 0.0f)) * x + sqrt(max(nz2, 0.0f)) * ng;
}

inline float lattice_value(uint3 point) {
    uint3 p = point & 255u;
    uint h = p.x | (p.y << 8u) | (p.z << 16u);
    h = (h ^ (h >> 16u)) * 0x7feb352du;
    h = (h ^ (h >> 15u)) * 0x846ca68bu;
    return float((h ^ (h >> 16u)) >> 8u) / 16777216.0f;
}

inline float value_noise(float3 p) {
    float3 cell = floor(p);
    uint3 origin = uint3(cell - floor(cell / 256.0f) * 256.0f);
    float3 t = fract(p);
    t = t * t * (3.0f - 2.0f * t);
    float rows[4];
    for (uint i = 0; i < 4; ++i) {
        uint3 v = origin + uint3(0, i & 1u, i >> 1u);
        rows[i] = mix(lattice_value(v), lattice_value(v + uint3(1, 0, 0)), t.x);
    }
    return mix(mix(rows[0], rows[1], t.y), mix(rows[2], rows[3], t.y), t.z);
}

// kiln patch m19: `mat vary=`. Uneven gloss from three octaves of noise in the object's own space, turned off its axes,
// about five lumps across the object; it fades where a lump is smaller than a pixel. Three or more equal copies also
// differ a little in brightness and gloss. The object's number is in the top bits of its instance (`SceneObject::kiln_vary`);
// a particle's mesh copy takes its original's.
inline void kiln_vary(thread Surface& sp, float amount, float foot, GpuInstance inst, uint prim_id, device const uint* tri_mats, device const GpuInstance* instances) {
    uint code = inst.meta.y >> 12u;
    if ((inst.meta.y & 2080u) != 0u) return; // particle cards, strands
    if ((inst.meta.y & 64u) != 0u) code = instances[code].meta.y >> 12u;
    else if ((inst.meta.y & 16u) != 0u) {
        inst = instances[tri_mats[as_type<uint>(inst.nrm_r1.w) + prim_id] >> 16u];
        code = inst.meta.y >> 12u;
    }
    float id = float(code >> 8u);
    float gloss = 0.0f;
    if ((code & 255u) != 0u) {
        float3 d = sp.pos - float3(inst.xform_r0.w, inst.xform_r1.w, inst.xform_r2.w);
        float3 side = float3(length(float3(inst.xform_r0.x, inst.xform_r1.x, inst.xform_r2.x)),
                             length(float3(inst.xform_r0.y, inst.xform_r1.y, inst.xform_r2.y)),
                             length(float3(inst.xform_r0.z, inst.xform_r1.z, inst.xform_r2.z)));
        float cells = exp2((float(code & 255u) - 128.0f) * 0.125f) / max(max(side.x, side.y), max(side.z, 1e-9f));
        float3 q = (inst.nrm_r0.xyz * d.x + inst.nrm_r1.xyz * d.y + inst.nrm_r2.xyz * d.z) * side * cells;
        q = float3(dot(q, float3(0.36f, 0.48f, -0.8f)), dot(q, float3(-0.8f, 0.6f, 0.0f)), dot(q, float3(0.48f, 0.64f, 0.6f))) + id * 7.31f + 31.0f;
        float n = value_noise(q) * 0.55f + value_noise(q * 2.13f + 5.7f) * 0.3f + value_noise(q * 4.37f + 11.3f) * 0.15f;
        gloss = (n - 0.5f) * 1.8f * saturate(1.5f - foot * cells * 2.0f);
    }
    if (id > 0.0f) {
        float2 r = fract(float2(id * 0.61803399f, id * 0.75487767f)) * 2.0f - 1.0f;
        sp.base_color = saturate(sp.base_color * (1.0f + 0.08f * amount * r.x));
        gloss += 0.12f * r.y;
    }
    sp.roughness = clamp(sp.roughness + (sp.roughness + 0.04f) * gloss * amount, 0.015f, 1.0f);
}

inline void shade_program(thread Surface& sp, float2 uv, device const uint4* program, uint offset, uint count) {
    float3 reg[SVM_LIMIT];
    for (uint pc = 0; pc < min(count, uint(SVM_LIMIT)); ++pc) {
        uint4 inst = program[offset + pc];
        float3 a = inst.y < pc ? reg[inst.y] : float3(0.0f);
        float3 b = inst.z < pc ? reg[inst.z] : float3(0.0f);
        float3 c = inst.w < pc ? reg[inst.w] : float3(0.0f);
        float3 v = float3(0.0f);
        switch (inst.x) {
            case SVM_CONSTANT: v = as_type<float>(inst.y); break;
            case SVM_POSITION: v = sp.pos; break;
            case SVM_NORMAL: v = sp.n; break;
            case SVM_UV: v = float3(uv, 0.0f); break;
            case SVM_BASE: v = sp.base_color; break;
            case SVM_ROUGH: v = sp.roughness; break;
            case SVM_METALLIC: v = sp.metalness; break;
            case SVM_EMISSION: v = sp.emission; break;
            case SVM_TRANS_COLOR: v = sp.trans_col; break;
            case SVM_SET_TRANS_COLOR: sp.trans_col = saturate(a); v = sp.trans_col; break;
            case SVM_IOR: v = sp.ior; break;
            case SVM_DISPERSION: v = sp.dispersion; break;
            case SVM_COAT: v = sp.coat_w; break;
            case SVM_SET_IOR: sp.ior = clamp(a.x, 1.01f, 3.0f); v = sp.ior; break;
            case SVM_SET_DISPERSION: sp.dispersion = max(a.x, 0.0f); v = sp.dispersion; break;
            case SVM_SET_COAT: sp.coat_w = saturate(a.x); v = sp.coat_w; break;
            case SVM_ADD: v = a + b; break;
            case SVM_SUB: v = a - b; break;
            case SVM_MUL: v = a * b; break;
            case SVM_DIV: v = all(b != 0.0f) ? a / b : float3(0.0f); break;
            case SVM_NEG: v = -a; break;
            case SVM_SIN: v = sin(a); break;
            case SVM_COS: v = cos(a); break;
            case SVM_ABS: v = abs(a); break;
            case SVM_FLOOR: v = floor(a); break;
            case SVM_FRACT: v = fract(a); break;
            case SVM_MIN: v = min(a, b); break;
            case SVM_MAX: v = max(a, b); break;
            case SVM_MIX: v = mix(a, b, c); break;
            case SVM_RGB: v = float3(a.x, b.x, c.x); break;
            case SVM_DOT: v = dot(a, b); break;
            case SVM_LENGTH: v = length(a); break;
            case SVM_X: v = a.x; break;
            case SVM_Y: v = a.y; break;
            case SVM_Z: v = a.z; break;
            case SVM_NOISE: v = value_noise(a); break;
            case SVM_SET_BASE: sp.base_color = saturate(a); v = sp.base_color; break;
            case SVM_SET_ROUGH: sp.roughness = clamp(a.x, 0.015f, 1.0f); v = sp.roughness; break;
            case SVM_SET_METALLIC: sp.metalness = saturate(a.x); v = sp.metalness; break;
            case SVM_SET_EMISSION: sp.emission = max(a, 0.0f); v = sp.emission; break;
        }
        reg[pc] = all(isfinite(v)) ? v : float3(0.0f);
    }
}

#ifdef KILN_MAT
#define KM_PART 2
//@include kiln_mat_shade.metal
#undef KM_PART
#endif
// ── kiln patch k87: strands (fur, hair, grass) ──────────────────────────────────────────────────────────────
// A strand is a ribbon of triangles: vertices a, b per knot and one at the tip, 2 * segments - 1 triangles. Per vertex:
// attr.x = the side the ribbon shows, attr.z = the direction of growth, attr.w = brightness (4.12 fixed point, high half).
// `GpuInstance.meta.y`: bit 11 = strands, and then bits 12-15 = segments and bit 16 = blades (other instances keep m02's and
// m19's numbers from bit 12 on; bits 5-9 are the particles', k90).

#ifdef KILN_RICH
// Turns the flat hit on a ribbon into the point of a round hair (or a blade that is slightly hollow).
inline void kiln_strand_surface(HitInfo hit, GpuInstance inst, GpuVertex v0, GpuVertex v1, GpuVertex v2, float3 ray_d, thread Surface& sp) {
    uint tris = 2u * ((inst.meta.y >> 12u) & 15u) - 1u;
    uint k = hit.prim_id % tris;
    float wb = max(1.0f - hit.u - hit.v, 0.0f);
    // Across the ribbon, -1..1: corners a b a' (even), b b' a' (odd), a b tip (last).
    float x = ((k & 1u) != 0u) ? (wb + hit.u - hit.v) : (hit.u - wb - ((k + 1u == tris) ? 0.0f : hit.v));
    x = clamp(x, -1.0f, 1.0f);
    float shade = (wb * float(v0.attr.w >> 16u) + hit.u * float(v1.attr.w >> 16u) + hit.v * float(v2.attr.w >> 16u)) * (1.0f / 4096.0f);
    float3 T = normalize(inst_xform_dir(inst, decode_oct_u32(v0.attr.z) * wb + decode_oct_u32(v1.attr.z) * hit.u + decode_oct_u32(v2.attr.z) * hit.v));
    float3 F = inst_xform_normal(inst, decode_oct_u32(v0.attr.x) * wb + decode_oct_u32(v1.attr.x) * hit.u + decode_oct_u32(v2.attr.x) * hit.v);
    F = normalize(F - T * dot(F, T));
    float3 side = cross(T, F);
    if (dot(F, ray_d) > 0.0f) F = -F;
    bool blade = (inst.meta.y & 65536u) != 0u;
    sp.n = blade ? normalize(F + side * (0.35f * x)) : normalize(F * sqrt(max(1.0f - x * x, 0.0f)) + side * x);
    sp.smooth_n = float3(0.0f);
    float ndv = -dot(sp.n, ray_d);
    if (blade && ndv < 0.02f) sp.n = normalize(sp.n - ray_d * (0.04f - ndv));
    sp.tangent = normalize(T - sp.n * dot(T, sp.n));
    sp.bitangent = cross(sp.n, sp.tangent);
    sp.base_color *= shade;
    sp.transl_col *= shade;
    if (!blade) {
        sp.hair = 1.0f;
        // Where the ray meets the hair, -1..1, positive where the round surface leans to -cross(T, wo).
        sp.hair_x = (dot(side, cross(T, ray_d)) > 0.0f) ? x : -x;
        sp.hair_t = T;
        sp.metalness = 0.0f; sp.trans_w = 0.0f; sp.coat_w = 0.0f; sp.sss_w = 0.0f; sp.fuzz_w = 0.0f;
        // Light passes through a hair: a share of nothing on the far side opens the paths of thin surfaces (k82).
        sp.transl_w = 1e-6f; sp.transl_col = float3(0.0f);
    }
}

#endif


#ifdef KM_PATH
#define KM_PART 2
//@include kiln_mat_path.metal
#undef KM_PART
#endif

inline float fresnel_dielectric_gpu(float cos_i, float eta_i, float eta_t) {
    float ci = clamp(cos_i, -1.0f, 1.0f);
    float ei = (ci < 0.0f) ? eta_t : eta_i;
    float et = (ci < 0.0f) ? eta_i : eta_t;
    ci = abs(ci);
    float sin_i2 = max(1.0f - ci * ci, 0.0f);
    float e = ei / et;
    float sin_t2 = e * e * sin_i2;
    if (sin_t2 >= 1.0f) return 1.0f;
    float ct = sqrt(max(1.0f - sin_t2, 0.0f));
    float r_parl = (et * ci - ei * ct) / max(et * ci + ei * ct, 1e-6f);
    float r_perp = (ei * ci - et * ct) / max(ei * ci + et * ct, 1e-6f);
    return 0.5f * (r_parl * r_parl + r_perp * r_perp);
}

#ifdef KILN_RICH
// kiln patch k223: the layers of OpenPBR that a plain material lacks: fuzz, a thin film, a coat with its own colour and index, and
// rough matte. As Blender's Principled BSDF has them (intern/cycles/kernel/closure/{bsdf_sheen,bsdf_util,bsdf_oren_nayar}.h,
// SPDX-FileCopyrightText: 2011-2022 Blender Foundation, SPDX-License-Identifier: Apache-2.0); where Blender leaves something out,
// as in the OpenPBR 1.1 specification (Apache-2.0). Only scenes that ask for one come here (`layers` in upload.rs).
//
// Fuzz: Zeltner, Burley and Chiang 2022, "Practical Multiple-Scattering Sheen Using Linearly Transformed Cosines". Cycles' table,
// 32 x 32 over dot(n, v) and roughness: the two numbers of the transform (the second + 0.2, times 2.5) and the share of light it sends back.
constant uint kiln_sheen_ab[1024] = {
    2153907103u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u,
    2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u,
    2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2122515704u, 2085094517u, 2064911309u, 2067995274u,
    1884950524u, 2121481537u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u,
    2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u,
    2147483648u, 2147483648u, 2147483648u, 2147483648u, 1994523887u, 2124023002u, 2126645167u, 2106198532u, 2075724964u, 2028604777u, 2067337064u, 1976635569u,
    2034504993u, 1986934271u, 1983193275u, 1994141879u, 2010457869u, 1925065333u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u,
    2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u,
    1620379621u, 2071202211u, 2122123806u, 2125859450u, 2115439449u, 2088832214u, 2057899586u, 2027098089u, 2008486157u, 1965757499u, 1971460570u, 1960844194u,
    1929255736u, 1938432080u, 1894720426u, 1835018062u, 1872046397u, 1835738453u, 1818249062u, 1820604905u, 1713123447u, 1801073603u, 1777814909u, 1822908992u,
    1759863792u, 1930393229u, 1869378134u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 2147483648u, 1001982603u, 1849822512u, 2070482599u, 2102267650u,
    2109738813u, 2104627134u, 2091389058u, 2074874350u, 2054493159u, 2029458969u, 2004424870u, 1976703773u, 1962351472u, 1928339264u, 1907237462u, 1878729492u,
    1861429031u, 1846486710u, 1805135152u, 1809592832u, 1788163412u, 1774269079u, 1775517173u, 1811960951u, 1792823038u, 1824417117u, 1804100138u, 1877109966u,
    1804429945u, 1968401620u, 1827692029u, 2105177867u, 428870918u, 1551306906u, 2010649524u, 2047415638u, 2084967975u, 2093029097u, 2090473399u, 2081298652u,
    2062424548u, 2045582320u, 2022186409u, 1994858447u, 1971921214u, 1947935395u, 1907238526u, 1884366546u, 1856055449u, 1809787558u, 1790848566u, 1793666595u,
    1772499695u, 1786131969u, 1746614263u, 1725512981u, 1730953467u, 1763067425u, 1708411167u, 1760512678u, 1732659970u, 1763595687u, 1866030457u, 2160812848u,
    200478591u, 1194922941u, 1846810751u, 1991121906u, 2034507326u, 2050367468u, 2054693164u, 2051023442u, 2038047572u, 2028283051u, 2002068964u, 1974150994u,
    1941121234u, 1920281272u, 1893739759u, 1867656695u, 1837510345u, 1796354404u, 1772499816u, 1760179530u, 1748711282u, 1736522377u, 1735998775u, 1726758739u,
    1710375943u, 1676952745u, 1732987300u, 1751273040u, 1714573297u, 1810782812u, 1893554959u, 2117295850u, 210244125u, 987174649u, 1615011057u, 1887838693u,
    1972250020u, 2004363354u, 2018191993u, 2021076014u, 2018848133u, 2009607854u, 1996304351u, 1978806502u, 1954820690u, 1928344479u, 1907504402u, 1877292581u,
    1844459400u, 1807301041u, 1757625211u, 1735146681u, 1715420722u, 1648705637u, 1671250706u, 1648837858u, 1678329800u, 1609845258u, 1631145461u, 1640779983u,
    1698780475u, 1767725520u, 1864785740u, 2168545578u, 265098508u, 737090204u, 1278615902u, 1711023955u, 1886465061u, 1947348907u, 1973498459u, 1986606209u,
    1990669893u, 1987786654u, 1981167858u, 1968716318u, 1953971027u, 1934310487u, 1912880474u, 1887190636u, 1864449967u, 1839219047u, 1811038894u, 1776501957u,
    1749632551u, 1725384679u, 1659324996u, 1632390155u, 1611681339u, 1621053616u, 1627542468u, 1664833177u, 1684691631u, 1726045793u, 1856594621u, 2158519718u,
    279517329u, 536551078u, 1031415265u, 1473391722u, 1750413791u, 1861105179u, 1912748356u, 1936800697u, 1948401080u, 1953120116u, 1951088875u, 1945387583u,
    1933788001u, 1921664176u, 1906656742u, 1887061809u, 1867139125u, 1845840271u, 1820543699u, 1802718228u, 1781026164u, 1753829118u, 1730629895u, 1701860106u,
    1683313977u, 1677612818u, 1654610386u, 1654545608u, 1696292842u, 1733125069u, 1820419944u, 2150132429u, 248454298u, 404890382u, 851389184u, 1204957582u,
    1530476345u, 1730624505u, 1820606398u, 1866154646u, 1888502994u, 1901610708u, 1906198659u, 1907509774u, 1902332769u, 1895255200u, 1885031926u, 1872383798u,
    1854886006u, 1840468368u, 1820283585u, 1803965485u, 1780569524u, 1759008584u, 1742559448u, 1726569081u, 1710447708u, 1703173726u, 1710907399u, 1704551125u,
    1727030631u, 1743350061u, 1830055012u, 2149609609u, 219881714u, 330639378u, 683552831u, 982070983u, 1270889599u, 1539391915u, 1690518993u, 1769294111u,
    1812024241u, 1836600795u, 1851150265u, 1858883945u, 1862619905u, 1860916308u, 1856066996u, 1848530654u, 1838438445u, 1826642258u, 1810782889u, 1797348309u,
    1779326292u, 1764449960u, 1745707128u, 1740333552u, 1722901488u, 1717790149u, 1716479870u, 1729915251u, 1746037729u, 1783918149u, 1845785171u, 2148890059u,
    219817373u, 290532772u, 554382780u, 809843761u, 1060127250u, 1297958731u, 1515670455u, 1641238363u, 1713590847u, 1756976285u, 1782273706u, 1799182450u,
    1807637028u, 1813207977u, 1814191388u, 1810980471u, 1806786505u, 1801216266u, 1792696895u, 1781752717u, 1770087623u, 1761568327u, 1747216324u, 1736796493u,
    1727621911u, 1722313987u, 1723363048u, 1731227866u, 1755869935u, 1794995540u, 1861974160u, 2147253184u, 236006116u, 268579726u, 460864350u, 685130240u,
    901859313u, 1099189534u, 1296454041u, 1475106163u, 1580882099u, 1651858251u, 1694653832u, 1723162485u, 1742561578u, 1754030791u, 1763533892u, 1765107129u,
    1768318744u, 1767729258u, 1763404225u, 1760324361u, 1754819673u, 1747545536u, 1740533569u, 1736274093u, 1734111811u, 1729065990u, 1730246130u, 1743353816u,
    1763539484u, 1803975772u, 1859944269u, 2147189244u, 260911334u, 254491014u, 404504942u, 594954271u, 779636241u, 948982606u, 1109481447u, 1268276165u,
    1415077660u, 1515348470u, 1584817245u, 1632855663u, 1664378949u, 1685744114u, 1701800834u, 1714449660u, 1720675949u, 1723690958u, 1724084525u, 1726902913u,
    1729917913u, 1730114870u, 1727755934u, 1728411667u, 1726380450u, 1726905163u, 1736539392u, 1749974743u, 1775468766u, 1812693767u, 1880655233u, 2145224721u,
    288438097u, 257834949u, 374294491u, 534597287u, 691819664u, 841701848u, 979721833u, 1109746291u, 1239770565u, 1351641279u, 1453550413u, 1519545738u,
    1570795392u, 1605661001u, 1629844200u, 1654879349u, 1670936040u, 1673754437u, 1685354667u, 1694923273u, 1700690792u, 1702526143u, 1711636004u, 1714585489u,
    1720811789u, 1728217745u, 1739490358u, 1756726768u, 1778550720u, 1822067130u, 1879804878u, 2147913262u, 316554715u, 275007048u, 367349429u, 498423174u,
    632249186u, 765943988u, 887448919u, 998599009u, 1102867686u, 1200779241u, 1294430853u, 1381135574u, 1461352171u, 1513781453u, 1543273080u, 1581218839u,
    1609137559u, 1631158027u, 1642430566u, 1651737016u, 1667400469u, 1674806375u, 1687520711u, 1702987570u, 1708951686u, 1726384661u, 1733856138u, 1755811092u,
    1786482375u, 1827836023u, 1905169009u, 2148897922u, 351552655u, 308170053u, 376460768u, 485448899u, 602497707u, 718039015u, 825191559u, 923889814u,
    1014133787u, 1100511051u, 1181776385u, 1255963757u, 1324908175u, 1394573435u, 1456570948u, 1494778852u, 1529972073u, 1558021856u, 1585154119u, 1608878496u,
    1636076293u, 1649708106u, 1669434791u, 1684573945u, 1698009153u, 1711640974u, 1736479490u, 1756468321u, 1793889782u, 1842845585u, 1913100591u, 2148965146u,
    396577703u, 350573713u, 400645465u, 489776193u, 591555112u, 690646862u, 786330598u, 877557765u, 958102423u, 1034452687u, 1105232288u, 1171686431u,
    1234273882u, 1297123417u, 1353878064u, 1397787610u, 1440517481u, 1491308260u, 1515622464u, 1550487961u, 1587450613u, 1613403191u, 1638765949u, 1661638338u,
    1679267827u, 1704892737u, 1732090505u, 1758174155u, 1796709673u, 1841143412u, 1917099996u, 2148901266u, 450974510u, 403856453u, 438330654u, 512322577u,
    598962670u, 688420626u, 773028747u, 852787081u, 926843679u, 996968032u, 1060800827u, 1120897993u, 1176407570u, 1229099043u, 1280676358u, 1326814144u,
    1369675096u, 1415616215u, 1448908857u, 1486526862u, 1533188839u, 1568316454u, 1602985310u, 1635950236u, 1663016900u, 1691918566u, 1712759276u, 1757324083u,
    1802085486u, 1847043432u, 1923720862u, 2147264528u, 513170212u, 466117695u, 492465476u, 556758099u, 629766688u, 705462043u, 781681537u, 851937112u,
    921537238u, 984124910u, 1041862846u, 1094161216u, 1146262929u, 1193514918u, 1238931855u, 1283431245u, 1326423282u, 1366007408u, 1404674007u, 1440850216u,
    1478140531u, 1516872635u, 1553638635u, 1591059992u, 1629726527u, 1661446214u, 1700833623u, 1745070707u, 1796385662u, 1848159326u, 1925098815u, 2147724942u,
    585524100u, 543517873u, 562984394u, 616660180u, 679576212u, 746686341u, 814451661u, 875663228u, 935891653u, 990746030u, 1045403731u, 1091934890u,
    1139711199u, 1183686370u, 1224843456u, 1266721405u, 1304405017u, 1344972183u, 1381476094u, 1418635345u, 1453631895u, 1488890580u, 1523887096u, 1559604487u,
    1599254062u, 1635954463u, 1678618665u, 1722855704u, 1781117479u, 1845474074u, 1931064303u, 2148119722u, 669609024u, 634484092u, 650280599u, 695043470u,
    749898566u, 807571476u, 864523315u, 920623048u, 971676388u, 1023319465u, 1070637086u, 1112646221u, 1156555856u, 1194042923u, 1232775129u, 1271638383u,
    1305062129u, 1341762648u, 1377217966u, 1413787374u, 1447342118u, 1481355599u, 1516352108u, 1551283078u, 1588638861u, 1629402494u, 1671935608u, 1719318370u,
    1772206159u, 1836103973u, 1924250122u, 2147924668u, 769357167u, 740916876u, 753698700u, 792890987u, 840340477u, 889755817u, 937073822u, 984981515u,
    1030071037u, 1074439575u, 1114154980u, 1154918892u, 1189653455u, 1226747258u, 1261022982u, 1294839925u, 1329443269u, 1360900880u, 1393865794u, 1427223907u,
    1459336830u, 1494660979u, 1527429244u, 1561704825u, 1598077547u, 1639103300u, 1680325673u, 1725611277u, 1778892249u, 1842003627u, 1930280812u, 2148122692u,
    885423835u, 863602623u, 875794579u, 907843387u, 946838680u, 989176082u, 1029743835u, 1069066265u, 1106291430u, 1144827215u, 1179955058u, 1213247837u,
    1245754125u, 1275770015u, 1307620867u, 1336325979u, 1367652488u, 1398585768u, 1429060271u, 1458289599u, 1489288373u, 1519173022u, 1552793207u, 1585823575u,
    1622327327u, 1658110213u, 1699856832u, 1746387581u, 1797899058u, 1861665775u, 1947255953u, 2148058473u, 1020823648u, 1004703979u, 1016437098u, 1041801165u,
    1073128688u, 1107470638u, 1140632774u, 1172680666u, 1203483262u, 1232254148u, 1263580854u, 1291761775u, 1319877118u, 1346419565u, 1372372160u, 1398455787u,
    1425129207u, 1450622973u, 1478541532u, 1505608144u, 1533330102u, 1561052038u, 1591329854u, 1622328576u, 1656669621u, 1690945135u, 1727907622u, 1770702793u,
    1820969062u, 1883687136u, 1961019803u, 2148125241u, 1173066174u, 1163106781u, 1171825142u, 1192208400u, 1217244392u, 1243394279u, 1269806149u, 1294120746u,
    1319680413u, 1343142838u, 1366015375u, 1387970346u, 1410187414u, 1432797660u, 1454621464u, 1476510754u, 1498334487u, 1521010169u, 1544931016u, 1568786306u,
    1593559098u, 1619314930u, 1647167885u, 1674103344u, 1703725789u, 1735707526u, 1771686923u, 1809173667u, 1855311128u, 1908264379u, 1980747303u, 2148388531u,
    1344248509u, 1337893475u, 1344776721u, 1360113610u, 1378071646u, 1397405740u, 1416477516u, 1435221491u, 1453310009u, 1470939702u, 1488241643u, 1505936733u,
    1522910890u, 1540409292u, 1557055708u, 1574423000u, 1592576685u, 1610861446u, 1630522417u, 1649396966u, 1669909886u, 1690947106u, 1713295035u, 1738329917u,
    1764085680u, 1792659459u, 1822085269u, 1856622864u, 1895158162u, 1940050454u, 2000605812u, 2147734235u, 1529652040u, 1526442609u, 1531621788u, 1541715717u,
    1553840985u, 1566621411u, 1579467220u, 1592247375u, 1604765287u, 1617283115u, 1629538747u, 1641138975u, 1652935756u, 1666501956u, 1678954041u, 1691733786u,
    1704251370u, 1718145177u, 1731645763u, 1747309010u, 1763103328u, 1779356391u, 1796592499u, 1815860201u, 1836307519u, 1858917534u, 1883034867u, 1910625613u,
    1940837832u, 1978521108u, 2026362504u, 2147407583u, 1728555830u, 1726919144u, 1729804452u, 1735638442u, 1742913978u, 1750123787u, 1757661122u, 1765394945u,
    1772997632u, 1780207018u, 1787350816u, 1794887761u, 1802621292u, 1810354781u, 1818284873u, 1826214943u, 1834538160u, 1843844428u, 1852757480u, 1863046754u,
    1873401613u, 1885525815u, 1897125802u, 1910233104u, 1924585555u, 1939200189u, 1956174087u, 1975572826u, 1998248344u, 2024790472u, 2060311091u, 2147736184u,
    1935782536u, 1934932166u, 1936113421u, 1938539462u, 1941751680u, 1944767150u, 1947782460u, 1950666589u, 1954009398u, 1957679780u, 1961022443u, 1963709727u,
    1966986774u, 1970853630u, 1974654916u, 1978194040u, 1982388495u, 1986648481u, 1991301669u, 1996413588u, 2001918713u, 2007489357u, 2013191116u, 2019810319u,
    2027347010u, 2035866728u, 2045172902u, 2055462110u, 2066865471u, 2081611114u, 2101009829u, 2147737060u, 2147531071u, 2147270404u, 2147534050u, 2147273026u,
    2147208384u, 2147405731u, 2147406354u, 2147079194u, 2147276228u, 2147211055u, 2146949215u, 2147277164u, 2147539533u, 2147408677u, 2147408855u, 2147409021u,
    2146950394u, 2147081598u, 2147278293u, 2147278419u, 2147409589u, 2147802908u, 2147737460u, 2147803038u, 2147934184u, 2147803167u, 2148130898u, 2147934322u,
    2148130955u, 2148131050u, 2148458791u, 2147803435u,
};
constant uint kiln_sheen_e[512] = {
    1u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u,
    0u, 0u, 0u, 0u, 3084019u, 65541u, 0u, 0u, 0u, 0u, 0u, 0u,
    0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 419521386u, 6423231u, 524314u, 131076u,
    65537u, 65537u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u,
    1281068464u, 157949464u, 12386948u, 1966146u, 589839u, 262151u, 131075u, 65537u, 65537u, 65537u, 1u, 0u,
    0u, 0u, 0u, 0u, 1846780410u, 560086995u, 104402721u, 18612867u, 4522115u, 1703977u, 786448u, 393225u,
    262149u, 196611u, 65538u, 65537u, 65537u, 65537u, 65537u, 65537u, 2181737362u, 956258369u, 316744204u, 86182374u,
    24511140u, 8454356u, 3407952u, 1703975u, 917524u, 589836u, 393224u, 327685u, 196612u, 131075u, 65538u, 65537u,
    2378870793u, 1271884049u, 578237550u, 220534166u, 79955934u, 30343910u, 13041962u, 6226059u, 3342403u, 1966119u, 1310744u, 851984u,
    589835u, 458760u, 327685u, 262148u, 2502406620u, 1516926198u, 830751779u, 403317490u, 179638304u, 79234847u, 37094201u, 18088332u,
    9765063u, 5570673u, 3407937u, 2228267u, 1441821u, 1048595u, 786446u, 589835u, 2581312171u, 1709473192u, 1060131158u, 599732248u,
    314382890u, 160959858u, 82249440u, 42795909u, 23724512u, 13828368u, 8323234u, 5439591u, 3539011u, 2555949u, 1835039u, 1310744u,
    2640294616u, 1860600897u, 1260674081u, 794180638u, 470754458u, 269227333u, 151981057u, 86574803u, 49808355u, 29360710u, 17891676u, 11600091u,
    7667856u, 5308513u, 3735618u, 2621488u, 2682499786u, 1985448365u, 1427399957u, 975914745u, 632958710u, 396107243u, 242225787u, 148638547u,
    90769135u, 56230973u, 35717802u, 22938036u, 15270172u, 10354877u, 7274627u, 5308509u, 2715071129u, 2088013260u, 1576561773u, 1140281408u,
    790378699u, 531703491u, 349968862u, 227217636u, 147262194u, 95422232u, 62522528u, 41616143u, 28049931u, 18940254u, 13172977u, 9633965u,
    2737877575u, 2172883344u, 1702785769u, 1288525989u, 939409884u, 668675952u, 468197751u, 322508593u, 219549666u, 148507328u, 101189445u, 68879611u,
    47907692u, 32899678u, 23003555u, 16777515u, 2761536010u, 2246874180u, 1808824450u, 1417961422u, 1081821768u, 805844959u, 588654866u, 425139659u,
    302781799u, 214372154u, 151325365u, 106760093u, 75760982u, 53412816u, 37880497u, 27394547u, 2777854455u, 2307495621u, 1905884478u, 1539466883u,
    1215320490u, 936853441u, 711143615u, 532423875u, 396827505u, 292557915u, 213061343u, 154929884u, 113838062u, 82052546u, 59507756u, 43123466u,
    2795024812u, 2363857133u, 1993507219u, 1648978991u, 1335318641u, 1062815503u, 833239077u, 644295635u, 497230252u, 378083802u, 286331801u, 214765249u,
    160828179u, 119932999u, 88933931u, 65340571u, 2807607704u, 2415041285u, 2071037279u, 1747480999u, 1449746199u, 1182289453u, 950746931u, 759247580u,
    599074877u, 471932855u, 367663309u, 283579205u, 218238693u, 167578479u, 127535287u, 94832273u, 2825302424u, 2463145197u, 2142865693u, 1838708372u,
    1553884353u, 1295668383u, 1067337277u, 873216384u, 709177074u, 570435059u, 455417430u, 361502767u, 286659378u, 225054494u, 174394322u, 133105956u,
    2838868444u, 2504761022u, 2206501969u, 1923447542u, 1651665497u, 1402559188u, 1176915137u, 984236064u, 814953856u, 673131582u, 549921856u, 447225235u,
    362289163u, 291443550u, 232722306u, 181406802u, 2855252548u, 2542968938u, 2269089594u, 2000453426u, 1745448828u, 1505976510u, 1286886156u, 1092241058u,
    922303470u, 776745614u, 647309883u, 537404208u, 445193520u, 366221357u, 299307956u, 240062480u, 2870391451u, 2584519184u, 2324861494u, 2075165476u,
    1834185864u, 1602250328u, 1390172438u, 1198869742u, 1031553615u, 883439856u, 748892291u, 633874712u, 535569075u, 449191235u, 375003247u, 308352095u,
    2891428652u, 2623054797u, 2381616388u, 2147190542u, 1916565787u, 1695640502u, 1491885803u, 1305367338u, 1138051212u, 988561198u, 851982013u, 735588147u,
    632629393u, 540877528u, 458235302u, 386734370u, 2912334808u, 2660869544u, 2435684306u, 2215676561u, 1998683500u, 1786605779u, 1587963028u, 1407867166u,
    1240616622u, 1093158249u, 957824256u, 837105004u, 732180130u, 636627116u, 550904650u, 473112177u, 2933634245u, 2699405164u, 2490407599u, 2280295953u,
    2074706359u, 1874556290u, 1682467268u, 1505779429u, 1343706341u, 1197362075u, 1064977211u, 943274939u, 835990757u, 737029835u, 648685891u, 567288898u,
    2957620659u, 2736630096u, 2540150072u, 2342556038u, 2146993576u, 1954380337u, 1770286843u, 1599693931u, 1444764333u, 1300320709u, 1168198016u, 1049117195u,
    939670337u, 842282248u, 752365426u, 669526624u, 2983311099u, 2775296860u, 2589237190u, 2401342673u, 2211678592u, 2032959111u, 1858237425u, 1692625332u,
    1540710481u, 1401509805u, 1271615382u, 1154893893u, 1046954391u, 947665754u, 859780550u, 776941745u, 3009460276u, 2811866416u, 2636227156u, 2457901049u,
    2280820037u, 2104591014u, 1938520166u, 1780313784u, 1633707429u, 1500208465u, 1375753631u, 1261719187u, 1155483644u, 1058357749u, 969817198u, 888813407u,
    3040393652u, 2852630351u, 2683479278u, 2515245812u, 2343932118u, 2177730211u, 2017950965u, 1865708456u, 1724410609u, 1595433713u, 1475500924u, 1365726344u,
    1265913434u, 1171015814u, 1082540835u, 1003568668u, 3068771113u, 2891297137u, 2729158514u, 2567347676u, 2405405736u, 2244053658u, 2093973791u, 1948612716u,
    1812951023u, 1688168498u, 1572823331u, 1466325623u, 1370379389u, 1281707767u, 1196837318u, 1118323945u, 3098590412u, 2929308543u, 2772937197u, 2620563647u,
    2462881672u, 2310377004u, 2163574087u, 2024701121u, 1897559250u, 1777495395u, 1669949069u, 1567907933u, 1474845364u, 1389188431u, 1310937202u, 1236159451u,
    3126902350u, 2967057787u, 2816322677u, 2666767204u, 2520160898u, 2372047320u, 2232125729u, 2099347722u, 1977579894u, 1864135285u, 1761176567u, 1664509440u,
    1580753063u, 1499421636u, 1423529713u, 1353274032u, 3157966830u, 3004479352u, 2861412051u, 2714936894u, 2570493326u, 2431161614u, 2296155363u, 2171569421u,
    2056224237u, 1949988704u, 1848733996u, 1760521096u, 1678009956u, 1603822007u, 1532255615u, 1468291414u,
};
inline float4 kiln_sheen_cell(uint i) {
    uint ab = kiln_sheen_ab[i], e = kiln_sheen_e[i >> 1u] >> ((i & 1u) * 16u);
    return float4(float(ab & 65535u), float(ab >> 16u) * 0.4f, float(e & 65535u), 0.0f) * (1.0f / 65535.0f) - float4(0.0f, 0.2f, 0.0f, 0.0f);
}
// x, y = the transform, z = the light sent back
inline float3 kiln_sheen(float ndv, float roughness) {
    float x = clamp(ndv, 0.0f, 1.0f) * 31.0f, y = clamp(roughness, 1e-3f, 1.0f) * 31.0f;
    uint i = min(uint(x), 30u), j = min(uint(y), 30u);
    float fx = x - float(i);
    float4 a = mix(kiln_sheen_cell(j * 32u + i), kiln_sheen_cell(j * 32u + i + 1u), fx);
    float4 b = mix(kiln_sheen_cell(j * 32u + i + 32u), kiln_sheen_cell(j * 32u + i + 33u), fx);
    float3 r = mix(a, b, y - float(j)).xyz;
    return (r.x < 1e-5f || r.z < 1e-5f) ? float3(0.0f) : r;
}
// 1/sr, without the cosine of the light
inline float kiln_sheen_eval(float3 n, float3 wo, float3 wi, float roughness) {
    float ndv = dot(n, wo), ndl = dot(n, wi);
    float3 s = kiln_sheen(ndv, roughness);
    if (s.z <= 0.0f || ndl <= 0.0f) return 0.0f;
    float3 t = wo - n * ndv;
    float len = length(t);
    float lx = (len > 1e-5f) ? dot(wi, t) / len : 0.0f; // towards the eye, as Cycles' safe tangent
    float ly2 = max(1.0f - ndl * ndl - lx * lx, 0.0f);
    float ax = s.x * lx + s.y * ndl;
    float q = s.x / (ax * ax + s.x * s.x * ly2 + ndl * ndl);
    return s.z * q * q * INV_PI;
}

// A thin film: Belcour and Barla 2017, "A Practical Extension to Microfacet Theory for the Modeling of Varying Iridescence". What the eye makes of a path
// difference of `opd` nanometres, as linear sRGB; their fit of the CIE curves (Khronos' KHR_materials_iridescence has the same).
inline float3 kiln_film_eye(float opd) {
    float p = TAU * opd * 1e-9f;
    float3 xyz = float3(5.4856e-13f, 4.4201e-13f, 5.2481e-13f) * sqrt(TAU * float3(4.3278e+09f, 9.3046e+09f, 6.6121e+09f))
        * cos(float3(1.6810e+06f, 1.7953e+06f, 2.2084e+06f) * p) * exp(-p * p * float3(4.3278e+09f, 9.3046e+09f, 6.6121e+09f));
    xyz.x += 9.7470e-14f * sqrt(TAU * 4.5282e+09f) * cos(2.2399e+06f * p) * exp(-4.5282e+09f * p * p);
    xyz /= 1.0685e-7f;
    // white where no path is longer, as in Cycles' table
    return float3(dot(xyz, float3(3.2404542f, -1.5371385f, -0.4985314f)) / 1.2047843f, dot(xyz, float3(-0.9692660f, 1.8760108f, 0.0415560f)) / 0.9483008f,
                  dot(xyz, float3(0.0556434f, -0.2040259f, 1.0572252f)) / 0.9088427f);
}
// One polarisation: `r12` and `r23` are the amplitudes at the film's upper and lower face; the sign is the phase.
inline float3 kiln_film_sum(float r12, float3 r23, float3 eye1, float3 eye2, float3 eye3) {
    float R12 = r12 * r12, T = 1.0f - R12;
    float3 R23 = min(r23 * r23, float3(0.9999f));
    float3 back = R12 * R23;
    float3 Rs = T * T * R23 / (float3(1.0f) - back);
    float3 r = -r12 * r23; // = sqrt(back) with its sign: the odd terms change it
    float3 c = Rs - float3(T);
    return Rs + float3(R12) + 2.0f * c * r * (eye1 + r * (eye2 + r * eye3));
}
// Reflected by a film of `nm` nanometres and index `n1` between `n0` (the eye's side) and `n2` (one for each colour, for metal)
inline float3 kiln_film(float cos0, float n0, float n1, float3 n2, float nm) {
    n1 = mix(n0, n1, smoothstep(0.0f, 1.0f, nm));
    float s0 = 1.0f - cos0 * cos0;
    float s1 = s0 * (n0 / n1) * (n0 / n1);
    if (s1 >= 1.0f) return float3(1.0f);
    float c1 = sqrt(1.0f - s1);
    float3 c2 = sqrt(max(float3(1.0f) - s0 * (n0 / n2) * (n0 / n2), float3(0.0f))); // 0: all of it is sent back below, r = 1
    float rs = (n0 * cos0 - n1 * c1) / (n0 * cos0 + n1 * c1), rp = (n1 * cos0 - n0 * c1) / (n1 * cos0 + n0 * c1);
    float3 qs = (n1 * c1 - n2 * c2) / (n1 * c1 + n2 * c2), qp = (n2 * c1 - n1 * c2) / (n2 * c1 + n1 * c2);
    float opd = 2.0f * n1 * nm * c1;
    float3 e1 = kiln_film_eye(opd), e2 = kiln_film_eye(2.0f * opd), e3 = kiln_film_eye(3.0f * opd);
    return clamp(0.5f * (kiln_film_sum(rs, qs, e1, e2, e3) + kiln_film_sum(rp, qp, e1, e2, e3)), float3(0.0f), float3(1.0f));
}
// The index of a metal that sends back `f0` when seen from the front
inline float3 kiln_metal_ior(float3 f0) {
    float3 s = sqrt(clamp(f0, float3(0.0f), float3(0.998f)));
    return (float3(1.0f) + s) / (float3(1.0f) - s);
}
// The reflection `f` of the layer below the coat at `c`, with its film
inline float3 kiln_filmed(Surface sp, float c, float n0, float n2, float3 f) {
    if (!KILN_ALSO(layers, sp.film.x > 1e-3f)) return f;
    float3 d = kiln_film(c, n0, sp.film.z, float3(n2), sp.film.y) * (sp.spec_w * sp.coat_col);
    if (sp.metalness > 1e-3f) d = mix(d, kiln_film(c, n0, sp.film.z, kiln_metal_ior(sp.base_color), sp.film.y), sp.metalness);
    return mix(f, d, sp.film.x);
}
// The same as a reflection from the front, for what a whole world sends (three.js' `Schlick_to_F0`)
inline float3 kiln_filmed_front(Surface sp, float ndv, float3 f0) {
    if (!KILN_ALSO(layers, sp.film.x > 1e-3f)) return f0;
    float om = 1.0f - ndv, x = min(om * om * om * om * om, 0.9999f);
    float3 f = kiln_filmed(sp, ndv, 1.0f, max(sp.ior, 1.01f), f0 + (float3(1.0f) - f0) * x);
    return clamp((f - float3(x)) / (1.0f - x), float3(0.0f), float3(1.0f));
}

// Rough matte: Fujii's Oren-Nayar with the light of several bounces, colour included; without the cosine of the light
inline float kiln_matte_g(float c) {
    if (c < 1e-6f) return (0.5f * PI - 2.0f / 3.0f) - c;
    float s = sqrt(max(1.0f - c * c, 0.0f));
    return s * (acos(min(c, 1.0f)) - 2.0f / 3.0f - s * c) + 2.0f / 3.0f * (s / c) * (1.0f - s * s * s);
}
inline float3 kiln_matte(float3 color, float roughness, float ndv, float ndl, float vol) {
    float a = 1.0f / (PI + roughness * (0.5f * PI - 2.0f / 3.0f)), b = roughness * a;
    float t = vol - ndl * ndv;
    if (t > 0.0f) t /= max(max(ndl, ndv), 1e-6f);
    float3 c = saturate(color);
    float avg = a * PI + (TAU - 5.6f) / 3.0f * b;
    float3 ems = INV_PI * c * (avg / (1.0f - avg)) / (float3(1.0f) - c * (1.0f - avg));
    float lost = (1.0f - a * PI - b * kiln_matte_g(ndv)) * (1.0f - a * PI - b * kiln_matte_g(ndl));
    return color * (a + b * t) + color * ems * lost;
}

// Once the picture maps are read: the coat colours, darkens and roughens what lies under it.
inline void kiln_layers(thread Surface& sp, float4 coat, float4 film, float darkening, float3 wo) {
    sp.coat_ior = coat.w;
    sp.film = film.xyz;
    sp.matte_r = film.w;
    if (sp.coat_w <= 1e-3f) return;
    float n = max(sp.coat_ior, 1.01f), c = clamp(dot(sp.n, wo), 0.01f, 1.0f);
    float down = sqrt(1.0f - (1.0f - c * c) / (n * n));
    float3 tint = mix(float3(1.0f), pow(clamp(coat.xyz, float3(1e-4f), float3(1.0f)), float3(1.0f / down)), sp.coat_w);
    if ((sp.material_flags & (1u << 23)) != 0u) { // written as OpenPBR
        // light that goes back and forth under the coat, 4.4.3 "Coat darkening"
        float f = fresnel_dielectric_gpu(c, 1.0f, n);
        float e = log((10893.0f * n - 1438.2f) / (-774.4f * n * n + 10212.0f * n + 1.0f));
        float fs = (sp.ior - 1.0f) / (sp.ior + 1.0f);
        float rough = mix(mix(1.0f, sp.roughness, saturate(sp.spec_w * fs * fs)), sp.roughness, sp.metalness);
        float k = mix(f, 1.0f - (1.0f - e) / (n * n), rough);
        tint *= mix(float3(1.0f), float3(1.0f - k) / (float3(1.0f) - saturate(sp.base_color) * k), sp.coat_w * darkening);
        sp.coat_darkening = 0.0f;
        float r2 = sp.roughness * sp.roughness, c2 = sp.coat_r * sp.coat_r;
        sp.roughness = mix(sp.roughness, sqrt(sqrt(min(r2 * r2 + 2.0f * c2 * c2, 1.0f))), sp.coat_w);
    }
    sp.coat_col = tint;
    sp.base_color *= tint;
    sp.trans_col *= tint;
}
#endif

// kiln patch k223: what a coat of the scene's own index sends back from the front, its curve, and what the layers above leave
inline float kiln_coat_f0(Surface sp) {
#ifdef KILN_RICH
    if (KILN_ALSO(layers, sp.coat_ior != 1.5f)) return pow((sp.coat_ior - 1.0f) / (sp.coat_ior + 1.0f), 2.0f);
#endif
    return 0.04f;
}
inline float kiln_coat_f(Surface sp, float om5) {
    float f0 = kiln_coat_f0(sp);
    return f0 + (1.0f - f0) * om5;
}
// Under fuzz: the share of the light that reaches the rest. Not tinted, so as in Cycles by the brightest colour.
inline float kiln_fuzz_keep(Surface sp, float3 wo) {
#ifdef KILN_RICH
    if (KILN_ALSO(layers, sp.fuzz_w > 1e-3f) && (sp.material_flags & (1u << 14)) == 0u)
        return 1.0f - min(sp.fuzz_w * max(max(sp.fuzz_col.x, sp.fuzz_col.y), sp.fuzz_col.z) * kiln_sheen(dot(sp.n, wo), sp.fuzz_r).z, 1.0f);
#endif
    return 1.0f;
}
// For light that goes through
inline float kiln_glass_keep(Surface sp, float3 wo, float ndv) {
    float ior = 1.5f;
#ifdef KILN_RICH
    if (KILN_ALSO(layers, true)) ior = max(sp.coat_ior, 1.01f);
#endif
    return (sp.coat_w > 1e-3f ? 1.0f - sp.coat_w * fresnel_dielectric_gpu(ndv, 1.0f, ior) : 1.0f) * kiln_fuzz_keep(sp, wo);
}

inline Surface KM_RESOLVE(
    KM_CHAN_ARG
    HitInfo hit,
    float3 ray_o,
    float3 ray_d,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    device const uint4* shader_ops,
    uint bounce = 0u,
    float cone_spread = 0.0f
) {
    GpuInstance inst = instances[hit.inst_id];
    uint vert_off = as_type<uint>(inst.nrm_r0.w);
    uint tri_off = as_type<uint>(inst.nrm_r1.w);
    uint idx_base = (tri_off + hit.prim_id) * 3u;
    GpuVertex v0 = verts[vert_off + tri_indices[idx_base]];
    GpuVertex v1 = verts[vert_off + tri_indices[idx_base + 1u]];
    GpuVertex v2 = verts[vert_off + tri_indices[idx_base + 2u]];

    float wb = max(1.0f - hit.u - hit.v, 0.0f);
    float3 pos = ray_o + ray_d * hit.t;
    bool is_static = (inst.meta.y & 16u) != 0u;
    float3 de1 = v1.pos_u.xyz - v0.pos_u.xyz;
    float3 de2 = v2.pos_u.xyz - v0.pos_u.xyz;
    float3 e1 = is_static ? de1 : inst_xform_dir(inst, de1);
    float3 e2 = is_static ? de2 : inst_xform_dir(inst, de2);
    float l1 = length(e1), l2 = length(e2);
    float3 gc = (l1 > 1e-18f && l2 > 1e-18f) ? cross(e1 / l1, e2 / l2) : float3(0.0f);
    if (kiln_mirrors(inst)) gc = -gc; // kiln patch m13
    float gl = length(gc);
    float3 gn = (gl > 1e-7f) ? (gc / gl) : float3(0.0f, 0.0f, 1.0f);
    bool front = dot(ray_d, gn) <= 0.0f;
    if (!front) gn = -gn;

    float3 n = gn;
    float3 smooth_n = float3(0.0f);
    float lift = 0.0f;
    if ((inst.meta.y & 1u) != 0u) {
        float3 n0 = decode_oct_u32(v0.attr.x);
        float3 n1 = decode_oct_u32(v1.attr.x);
        float3 n2 = decode_oct_u32(v2.attr.x);
        float3 n_loc = n0 * wb + n1 * hit.u + n2 * hit.v;
        float3 n_w = is_static ? n_loc : inst_xform_normal(inst, n_loc);
        float nl = length(n_w);
        if (nl > 1e-6f) {
            n = n_w / nl;
            if (!front) n = -n;
            // kiln patch k229: up to the planes through the corners (Hanika 2021)
            float3 pa = de1 * hit.u + de2 * hit.v;
            float s = front ? -1.0f : 1.0f;
            float h = wb * max(s * dot(pa, n0), 0.0f) + hit.u * max(s * dot(pa - de1, n1), 0.0f) + hit.v * max(s * dot(pa - de2, n2), 0.0f);
            lift = h * l1 / max(length(de1), 1e-18f);
            smooth_n = n * max(l1, l2);
        }
    }
    float2 uv0 = float2(v0.pos_u.w, as_type<float>(v0.attr.y));
    float2 uv1 = float2(v1.pos_u.w, as_type<float>(v1.attr.y));
    float2 uv2 = float2(v2.pos_u.w, as_type<float>(v2.attr.y));
    float2 uv = uv0 * wb + uv1 * hit.u + uv2 * hit.v;

    uint mat_idx;
    uint packed_oid, light_sets;
    if (is_static) {
        uint pm = tri_mats[tri_off + hit.prim_id];
        mat_idx = pm & 0xFFFFu;
        packed_oid = instances[pm >> 16u].meta.x;
        light_sets = instances[pm >> 16u].meta.z;
    } else {
        mat_idx = resolve_mat_idx(inst, hit.prim_id, tri_mats);
        packed_oid = inst.meta.x;
        light_sets = (inst.meta.y & 64u) != 0u ? 0u : inst.meta.z; // a particle copy has its colour there
    }
    GpuMaterial m = mats[mat_idx];
    uv = apply_uv_xform(uv, m.uv_xform, m.alpha_uv_rot.z);
    // kiln patch k15: ray-cone texture LOD (fast step only; cone_spread 0 = mip 0 as upstream). The footprint is
    // the cone width over |cos| capped at 2x the width, like 2x anisotropic filtering (Blender's default).
    float lod_uv = -64.0f;
    if (cone_spread > 0.0f) {
        float cos_v = max(abs(dot(ray_d, gn)), 1e-3f);
        float foot = hit.t * cone_spread * max(1.0f, 0.5f / cos_v);
        lod_uv = kiln_lod_uv(e1, e2, uv1 - uv0, uv2 - uv0, m.uv_xform, foot);
    }

    Surface sp;
    sp.specular_color = m.specular_color.xyz;
    sp.pos = pos;
    sp.geom_n = gn;
    sp.n = n;
    sp.base_color = m.base_color_metal.xyz;
    sp.metalness = m.base_color_metal.w;
    sp.roughness = m.spec_rough_ior_w.x;
    sp.ior = m.spec_rough_ior_w.y;
    sp.spec_w = m.spec_rough_ior_w.z;
    sp.coat_w = m.spec_rough_ior_w.w;
    sp.coat_r = m.emit_coat_fuzz_r.w;
    sp.trans_col = m.trans_col_w.xyz;
    sp.trans_w = m.trans_col_w.w;
    sp.dispersion = m.alpha_uv_rot.w;
    sp.transmission_depth = as_type<float>(m.shader_range.z);
    sp.fuzz_col = m.fuzz_col_w.xyz;
    sp.fuzz_w = m.fuzz_col_w.w;
    sp.fuzz_r = max(0.05f, as_type<float>(m.shader_range.w));
    sp.material_flags = as_type<uint>(m.tex_ids_b.w);
    sp.emission = m.emit_coat_fuzz_r.xyz;
    sp.baked_ao = 1.0f;
    sp.micro_ao = 1.0f;
    sp.coat_darkening = m.det6.w;
    sp.obj_id = packed_oid & 0x3FFFFFFFu;
    sp.light_sets = light_sets;
    sp.shadow_catcher = (packed_oid & 0x80000000u) != 0u;
    sp.front = front;
    sp.transl_col = m.det9.xyz;
    sp.transl_w = m.det9.w;
    sp.sss_radius = m.det11.xyz;
#ifdef KILN_RICH // kiln patch k84: kernel_*_rich only; plain scenes keep the small kernels
    sp.sss_w = KILN_PART(skin) ? m.det11.w : 0.0f;
    sp.water = false;
    sp.foam = 0.0f;
    sp.foamy = false;
    if (KILN_ALSO(water, m.det11.w < 0.0f)) { // kiln patch k110
        sp.water = true;
        sp.sss_w = 0.0f;
        if ((inst.meta.y & 2u) == 0u) { // no tangents: its corners hold hidden slopes and foam there
            sp.foam = clamp(as_type<float>(v0.attr.w) * wb + as_type<float>(v1.attr.w) * hit.u + as_type<float>(v2.attr.w) * hit.v, 0.0f, 1.0f);
            // slopes of waves smaller than the mesh: a wider lobe (Beckmann: alpha^2 = both axes' variance)
            float hid = max(as_type<float>(v0.attr.z) * wb + as_type<float>(v1.attr.z) * hit.u + as_type<float>(v2.attr.z) * hit.v, 0.0f);
            float a_w = sp.roughness * sp.roughness;
            sp.roughness = sqrt(sqrt(min(a_w * a_w + hid, 0.25f)));
        }
    }
#else
    sp.water = false;
    sp.foam = 0.0f;
    sp.foamy = false;
    sp.sss_w = 0.0f;
#endif
    sp.sss_g = as_type<float>(m.det10.w);
    sp.hair = 0.0f;
    sp.hair_x = 0.0f;
    sp.hair_b = 0.0f;
    sp.hair_t = float3(0.0f);
    sp.smooth_n = smooth_n;
    sp.lift = lift;
    float3 surf_t, surf_b;
    make_onb(sp.n, surf_t, surf_b);
    if ((inst.meta.y & 2u) != 0u) {
        float3 t0 = decode_oct_u32(v0.attr.z);
        float3 t1 = decode_oct_u32(v1.attr.z);
        float3 t2 = decode_oct_u32(v2.attr.z);
        float3 t_loc = t0 * wb + t1 * hit.u + t2 * hit.v;
        float3 tw = is_static ? t_loc : inst_xform_dir(inst, t_loc);
        float twl = length(tw);
        if (twl > 1e-6f) {
            tw /= twl;
            float3 to = tw - sp.n * dot(tw, sp.n);
            float tol = length(to);
            if (tol > 1e-4f) {
                surf_t = to / tol;
                float tsgn = ((v0.attr.w & 1u) != 0u) ? -1.0f : 1.0f;
                surf_b = cross(sp.n, surf_t) * tsgn;
            }
        }
    }
    sp.tangent = surf_t;
    sp.bitangent = surf_b;
    float a_init = max(sp.roughness * sp.roughness, 0.004f);
    sp.alpha_x = a_init;
    sp.alpha_y = a_init;
#ifdef KILN_PARTICLES
    if (KILN_ALSO(particles, (inst.meta.y & 96u) != 0u)) { // kiln patch k90
        bool copy = (inst.meta.y & 64u) != 0u;
        float3 tint = kiln_rgb9e5(copy ? inst.meta.z : v0.attr.z);
        sp.base_color *= tint;
        sp.emission = sp.emission * tint + tint * kiln_glow(copy ? inst.meta.w : v0.attr.w);
    }
#endif

    bool fast_tex = (bounce >= 2u);
    if (m.tex_ids_a.x >= 0) {
        float4 bc = fast_tex
            ? sample_tex_nearest(m.tex_ids_a.x, uv, tex_descs, tex_pixels)
            : sample_tex_lod(m.tex_ids_a.x, uv, lod_uv, tex_descs, tex_pixels);
        sp.base_color *= bc.xyz;
    }
    // kiln patch c01; not on a particle quad (k90, bit 5: attr.w is opacity and glow) or a flat strand (k87: brightness).
    // kiln patch k224: bit 16 means that on strands only (bit 11); elsewhere it belongs to the number of `mat vary=` or to a row
    if ((sp.material_flags & (1u << 17)) != 0u && (inst.meta.y & 32u) == 0u && (inst.meta.y & 67584u) != 67584u) sp.base_color *= kiln_hit_color(v0.attr.w, v1.attr.w, v2.attr.w, wb, hit.u, hit.v);
    if (m.tex_ids_a.y >= 0) {
        float4 mr = fast_tex
            ? sample_tex_nearest(m.tex_ids_a.y, uv, tex_descs, tex_pixels)
            : sample_tex_lod(m.tex_ids_a.y, uv, lod_uv, tex_descs, tex_pixels);
        sp.roughness = clamp(sp.roughness * mr.y, 0.02f, 1.0f);
        sp.metalness = clamp(sp.metalness * mr.z, 0.0f, 1.0f);
    }
#if !defined(KILN_MAT) || !defined(KM_PATH) // kiln patch k226: no graph sets this, and with these branches in kernel_kiln_mat_path NVIDIA's compiler hung the card (k148)
    if (bounce == 0u && m.tex_ids_a.w >= 0 && m.tex_ids_b.z < 0.0f) {
        // kiln patch k222: a leaf of Kiln's own trees has the light of the sky it does not see in the whole part of its U, 64 and eighths
        sp.baked_ao = 1.0f - clamp(floor((uv0.x + uv1.x + uv2.x) / 3.0f) - 64.0f, 0.0f, 7.0f) / 8.0f;
    } else if (bounce == 0u && m.tex_ids_a.w >= 0) {
        float occ = sample_tex_lod(m.tex_ids_a.w, uv, lod_uv, tex_descs, tex_pixels).x;
        sp.baked_ao = mix(1.0f, occ, m.tex_ids_b.z);
    }
#endif
    int em_id = int(as_type<uint>(m.tex_ids_b.x));
    if (em_id >= 0) {
        float4 em = fast_tex
            ? sample_tex_nearest(em_id, uv, tex_descs, tex_pixels)
            : sample_tex_lod(em_id, uv, lod_uv, tex_descs, tex_pixels);
        sp.emission *= em.xyz;
    }
    if (sp.transl_w > 0.0f) { // kiln patch k82: KHR_materials_diffuse_transmission's textures (weight in A, colour in RGB)
        if (m.det10.x != 0u) sp.transl_w *= sample_tex_lod(int(m.det10.x) - 1, uv, lod_uv, tex_descs, tex_pixels).w;
        if (m.det10.y != 0u) sp.transl_col *= sample_tex_lod(int(m.det10.y) - 1, uv, lod_uv, tex_descs, tex_pixels).xyz;
        if ((m.det10.z & 1u) != 0u) sp.transl_col = sp.base_color;
        sp.emission *= 1.0f - sp.transl_w; // the Mix Shader scales the Principled's emission too
    }
    if (m.tex_ids_a.z >= 0 && (bounce == 0u || (bounce == 1u && sp.roughness < 0.35f))) {
        float3 tan_w = float3(1.0f, 0.0f, 0.0f);
        float t_sign = 1.0f;
        if ((inst.meta.y & 2u) != 0u) {
            float3 t0 = decode_oct_u32(v0.attr.z);
            float3 t1 = decode_oct_u32(v1.attr.z);
            float3 t2 = decode_oct_u32(v2.attr.z);
            float3 t_loc = t0 * wb + t1 * hit.u + t2 * hit.v;
            tan_w = is_static ? t_loc : inst_xform_dir(inst, t_loc);
            t_sign = ((v0.attr.w & 1u) != 0u) ? -1.0f : 1.0f;
        }
        float twl = length(tan_w);
        if (twl > 1e-12f) {
            tan_w /= twl;
            float3 t_orth = tan_w - n * dot(tan_w, n);
            float tl = length(t_orth);
            if (tl > 1e-4f) {
                float3 T = t_orth / tl;
                float3 B = cross(n, T) * t_sign;
                float3 nm = sample_tex_lod(m.tex_ids_a.z, uv, lod_uv, tex_descs, tex_pixels).xyz * 2.0f - 1.0f;
                nm.xy *= m.tex_ids_b.y;
                sp.n = normalize(T * nm.x + B * nm.y + n * max(nm.z, 0.05f));
            }
        }
    }
    if (m.det10.z > 255u) kiln_vary(sp, float(m.det10.z >> 8u) * (1.0f / 255.0f), hit.t * abs(cone_spread), inst, hit.prim_id, tri_mats, instances);
#ifdef KILN_COAT_N
    sp.coat_n = float3(0.0f);
#endif
    // kiln patch k175: the clear coat's pictures as glTF has them: how much (R), how rough (G), its own normal
    if (KILN_ALSO(coat, (m.det12.x | m.det12.y | m.det12.z) != 0u)) {
        if (m.det12.x != 0u) sp.coat_w *= sample_tex_lod(int(m.det12.x) - 1, uv, lod_uv, tex_descs, tex_pixels).x;
        if (m.det12.y != 0u) sp.coat_r *= sample_tex_lod(int(m.det12.y) - 1, uv, lod_uv, tex_descs, tex_pixels).y;
#ifdef KILN_COAT_N
        if (m.det12.z != 0u && bounce <= 1u) {
            float3 nm = sample_tex_lod(int(m.det12.z) - 1, uv, lod_uv, tex_descs, tex_pixels).xyz * 2.0f - 1.0f;
            nm.xy *= as_type<float>(m.det12.w);
            sp.coat_n = kiln_seen(normalize(surf_t * nm.x + surf_b * nm.y + n * max(nm.z, 0.05f)), sp.geom_n, normalize(-ray_d));
        }
#endif
    }
#if defined(KILN_MAT) && !defined(KM_HOOK)
    if ((m.shader_range.y & 0x80000000u) != 0u) {
        km_shade(sp, m, inst, hit.inst_id, hit.prim_id, float2(hit.u, hit.v), ray_d, cone_spread <= -2.0f ? -2.0f - cone_spread : hit.t * abs(cone_spread), lod_uv, verts, tri_indices, tri_mats, tex_descs, tex_pixels);
#ifdef KM_PATH
        km_ch = km_grab(sp, m);
    }
#define KM_ENDS 1
#else
    } else
#endif
#endif
#ifndef KM_ENDS // kiln patch k226: kernel_kiln_mat_path ends with its graph, nobody reads what comes after it
#ifdef KM_PAUSE
    if (m.shader_range.y >= 0x80000000u) km_put(sp, m, km_ch);
#endif
#ifdef KM_HOOK
    if (m.shader_range.y < 0x80000000u) // kiln patch m03: a graph, which km_apply brings
#endif
    if (KILN_ALSO(program, m.shader_range.y > 0u)) shade_program(sp, uv, shader_ops, m.shader_range.x, m.shader_range.y);
    if ((sp.material_flags & (1u << 18)) != 0u) sp.trans_col = sqrt(saturate(sp.base_color)); // kiln patch m20: Cycles' transmission tint
    if (as_type<uint>(m.tex_ids_b.w) & 4u) sp.dispersion = 0.0f; // thin-walled surface
    // Clamp shading normal facing view to avoid dark grazing rims on decimated/normal-mapped meshes
    float3 wo = normalize(-ray_d);
    sp.n = kiln_seen(sp.n, sp.geom_n, wo);
#ifdef KILN_RICH
    sp.coat_col = float3(1.0f);
    sp.coat_ior = 1.5f;
    sp.film = float3(0.0f);
    sp.matte_r = 0.0f;
#if defined(KM_PAUSE) || (defined(KILN_MAT) && !defined(KM_HOOK)) // the graph is on the surface already (km_put, km_shade)
    if (KILN_ALSO(layers, m.det13.w > 0.0f)) kiln_layers(sp, m.det13, m.det14, m.det6.w, wo);
#else
    if (KILN_ALSO(layers, m.det13.w > 0.0f && m.shader_range.y < 0x80000000u)) kiln_layers(sp, m.det13, m.det14, m.det6.w, wo); // a graph: after km_apply
#endif
#endif
    float3 t_o = sp.tangent - sp.n * dot(sp.tangent, sp.n);
    float tl_o = length(t_o);
    if (tl_o > 1e-4f) {
        sp.tangent = t_o / tl_o;
        sp.bitangent = normalize(cross(sp.n, sp.tangent));
    } else {
        make_onb(sp.n, sp.tangent, sp.bitangent);
    }
    float aniso = clamp(m.det6.y, -0.98f, 0.98f);
    float a_rot = m.det6.z * TAU;
    if (abs(a_rot) > 1e-4f) {
        float ca = cos(a_rot), sa = sin(a_rot);
        float3 rt = sp.tangent * ca + sp.bitangent * sa;
        float3 rb = sp.bitangent * ca - sp.tangent * sa;
        sp.tangent = normalize(rt);
        sp.bitangent = normalize(rb);
    }
    float a_base = max(sp.roughness * sp.roughness, 0.004f);
    if (abs(aniso) > 1e-3f) {
        float asp = sqrt(max(1.0f - 0.9f * abs(aniso), 0.05f));
        sp.alpha_x = (aniso >= 0.0f) ? max(a_base / asp, 0.002f) : max(a_base * asp, 0.002f);
        sp.alpha_y = (aniso >= 0.0f) ? max(a_base * asp, 0.002f) : max(a_base / asp, 0.002f);
    } else {
        sp.alpha_x = a_base;
        sp.alpha_y = a_base;
    }
#ifdef KILN_RICH
    if (KILN_ALSO(hair, (inst.meta.y & 2048u) != 0u)) kiln_strand_surface(hit, inst, v0, v1, v2, ray_d, sp); // kiln patch k87
#endif
#endif
    return sp;
}

#ifdef KM_PATH
inline Surface resolve_surface(
    HitInfo hit, float3 ray_o, float3 ray_d, device const GpuVertex* verts, device const uint* tri_indices, device const uint* tri_mats,
    device const GpuInstance* instances, device const GpuMaterial* mats, device const GpuTexDesc* tex_descs, device const uchar* tex_pixels,
    device const uint4* shader_ops, uint bounce = 0u, float cone_spread = 0.0f
) {
    KmChan c = km_no_chan();
    return resolve_surface_ch(c, hit, ray_o, ray_d, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, shader_ops, bounce, cone_spread);
}
#endif

// kiln patch k229: how far above the triangle a shadow ray to `wi` begins. Where light comes in low, the flat triangles of a
// smooth surface shade each other in teeth; seen from the smooth surface they do not. Cycles' "Geometry Offset" of 0.1; a ray
// that leaves below its own triangle clears it. 0: as before.
inline float kiln_lift(thread const Surface& sp, float3 wi) {
    float wide = length(sp.smooth_n);
    if (wide == 0.0f) return 0.0f;
    float nl = dot(sp.smooth_n, wi) / wide, gl = dot(sp.geom_n, wi);
    if (nl <= 0.0f || gl < -0.25f) return 0.0f;
    float k = (nl < 0.1f) ? 2.0f - (gl + nl) * 10.0f : 1.0f - gl * 10.0f;
    return sp.lift * clamp(k, 0.0f, 1.0f) + wide * max(-gl, 0.0f);
}

// ── Procedural Surface Detail, Weathering, Hardware-RT Bevel/Joint & OBB Decals ──
inline uint hash_cell_s(int ix, int iy, int iz, uint seed) {
    uint h = (uint(ix) * 0x9E3779B1u) ^ (uint(iy) * 0x85EBCA77u) ^ (uint(iz) * 0xC2B2AE3Du) ^ seed;
    h ^= h >> 16u;
    h *= 0x7FEB352Du;
    h ^= h >> 15u;
    h *= 0x846CA68Bu;
    return h ^ (h >> 16u);
}

inline float value_noise3_s(float3 p, uint seed) {
    int3 i0 = int3(floor(p));
    float3 f = p - float3(i0);
    float3 u = f * f * (3.0f - 2.0f * f);
    float acc = 0.0f;
    for (int dk = 0; dk <= 1; ++dk) {
        float wz = (dk == 0) ? (1.0f - u.z) : u.z;
        for (int dj = 0; dj <= 1; ++dj) {
            float wy = (dj == 0) ? (1.0f - u.y) : u.y;
            for (int di = 0; di <= 1; ++di) {
                float wx = (di == 0) ? (1.0f - u.x) : u.x;
                float v = float(hash_cell_s(i0.x + di, i0.y + dj, i0.z + dk, seed) >> 8u) * (1.0f / 16777216.0f);
                acc += v * (wx * wy * wz);
            }
        }
    }
    return acc;
}

inline float fbm3_s(float3 p, int oct, uint seed) {
    float sum = 0.0f;
    float amp = 0.5f;
    float norm = 0.0f;
    float3 q = p;
    for (int i = 0; i < oct; ++i) {
        sum += amp * value_noise3_s(q, seed + uint(i) * 0x9E3779B9u);
        norm += amp;
        q = q * 2.03f + float3(17.3f, 31.7f, 11.9f);
        amp *= 0.5f;
    }
    return sum / max(norm, 1e-6f);
}

inline float3 grad_vec3_c2(int ix, int iy, int iz, uint seed) {
    uint h = hash_cell_s(ix, iy, iz, seed);
    float z = float(h & 0xFFFFu) * (2.0f / 65535.0f) - 1.0f;
    float phi = float((h >> 16u) & 0xFFFFu) * (6.28318530718f / 65536.0f);
    float r = sqrt(max(1.0f - z * z, 0.0f));
    return float3(r * cos(phi), r * sin(phi), z);
}

// Continuous C2 quintic 3D gradient (Perlin) noise with exact analytical world gradient.
inline float4 perlin3_grad_c2(float3 p, uint seed) {
    float3 pi = floor(p);
    int3 i0 = int3(pi);
    float3 f = p - pi;

    float3 u  = f * f * f * (f * (f * 6.0f - 15.0f) + 10.0f);
    float3 du = 30.0f * f * f * (f - 1.0f) * (f - 1.0f);

    float3 g000 = grad_vec3_c2(i0.x,     i0.y,     i0.z,     seed);
    float3 g100 = grad_vec3_c2(i0.x + 1, i0.y,     i0.z,     seed);
    float3 g010 = grad_vec3_c2(i0.x,     i0.y + 1, i0.z,     seed);
    float3 g110 = grad_vec3_c2(i0.x + 1, i0.y + 1, i0.z,     seed);
    float3 g001 = grad_vec3_c2(i0.x,     i0.y,     i0.z + 1, seed);
    float3 g101 = grad_vec3_c2(i0.x + 1, i0.y,     i0.z + 1, seed);
    float3 g011 = grad_vec3_c2(i0.x,     i0.y + 1, i0.z + 1, seed);
    float3 g111 = grad_vec3_c2(i0.x + 1, i0.y + 1, i0.z + 1, seed);

    float v000 = dot(g000, f - float3(0.0f, 0.0f, 0.0f));
    float v100 = dot(g100, f - float3(1.0f, 0.0f, 0.0f));
    float v010 = dot(g010, f - float3(0.0f, 1.0f, 0.0f));
    float v110 = dot(g110, f - float3(1.0f, 1.0f, 0.0f));
    float v001 = dot(g001, f - float3(0.0f, 0.0f, 1.0f));
    float v101 = dot(g101, f - float3(1.0f, 0.0f, 1.0f));
    float v011 = dot(g011, f - float3(0.0f, 1.0f, 1.0f));
    float v111 = dot(g111, f - float3(1.0f, 1.0f, 1.0f));

    float k0 = v000;
    float k1 = v100 - v000;
    float k2 = v010 - v000;
    float k3 = v001 - v000;
    float k4 = v000 - v100 - v010 + v110;
    float k5 = v000 - v010 - v001 + v011;
    float k6 = v000 - v100 - v001 + v101;
    float k7 = -v000 + v100 + v010 - v110 + v001 - v101 - v011 + v111;

    float val = k0 + k1 * u.x + k2 * u.y + k3 * u.z
              + k4 * u.x * u.y + k5 * u.y * u.z + k6 * u.z * u.x
              + k7 * u.x * u.y * u.z;

    float3 g_interp = g000
        + (g100 - g000) * u.x
        + (g010 - g000) * u.y
        + (g001 - g000) * u.z
        + (g000 - g100 - g010 + g110) * (u.x * u.y)
        + (g000 - g010 - g001 + g011) * (u.y * u.z)
        + (g000 - g100 - g001 + g101) * (u.z * u.x)
        + (-g000 + g100 + g010 - g110 + g001 - g101 - g011 + g111) * (u.x * u.y * u.z);

    float3 dv_du = float3(
        k1 + k4 * u.y + k6 * u.z + k7 * u.y * u.z,
        k2 + k5 * u.z + k4 * u.x + k7 * u.z * u.x,
        k3 + k6 * u.x + k5 * u.y + k7 * u.x * u.y
    );

    float3 grad = g_interp + du * dv_du;
    return float4(val, grad.x, grad.y, grad.z);
}

// Exact integer-ninths orthonormal 3D octave rotations (zero axis-aligned grid artifacts on flat CAD planes).
inline float3 rot_oct1(float3 p) {
    const float k = 1.0f / 9.0f;
    return float3(
        ( 1.0f * p.x + 4.0f * p.y + 8.0f * p.z) * k,
        ( 4.0f * p.x + 7.0f * p.y - 4.0f * p.z) * k,
        (-8.0f * p.x + 4.0f * p.y - 1.0f * p.z) * k
    );
}
inline float3 rot_oct1_t(float3 g) {
    const float k = 1.0f / 9.0f;
    return float3(
        ( 1.0f * g.x + 4.0f * g.y - 8.0f * g.z) * k,
        ( 4.0f * g.x + 7.0f * g.y + 4.0f * g.z) * k,
        ( 8.0f * g.x - 4.0f * g.y - 1.0f * g.z) * k
    );
}
inline float3 rot_oct2(float3 p) {
    const float k = 1.0f / 9.0f;
    return float3(
        ( 4.0f * p.x + 7.0f * p.y - 4.0f * p.z) * k,
        (-8.0f * p.x + 4.0f * p.y - 1.0f * p.z) * k,
        ( 1.0f * p.x + 4.0f * p.y + 8.0f * p.z) * k
    );
}
inline float3 rot_oct2_t(float3 g) {
    const float k = 1.0f / 9.0f;
    return float3(
        ( 4.0f * g.x - 8.0f * g.y + 1.0f * g.z) * k,
        ( 7.0f * g.x + 4.0f * g.y + 4.0f * g.z) * k,
        (-4.0f * g.x - 1.0f * g.y + 8.0f * g.z) * k
    );
}

inline float nyquist_band_weight(float freq, float eff_px) {
    if (eff_px <= 1e-8f) return 1.0f;
    float lambda = 1.0f / max(freq, 1e-4f);
    float t = clamp((lambda - 2.4f * eff_px) / max(3.2f * eff_px, 1e-8f), 0.0f, 1.0f);
    return t * t * (3.0f - 2.0f * t);
}

// Physically based Nyquist-filtered C2 micro-grain with analytical Toksvig/LEAN unresolved slope variance.
inline float4 eval_pbr_micro_grain_gpu(
    int kind,
    float3 pos,
    float scale,
    float amp,
    float eff_px,
    thread float& out_unres_var
) {
    out_unres_var = 0.0f;
    if (kind == 0 || abs(amp) <= 1e-8f) return float4(0.0f);
    float s = max(scale, 1.0f);
    const float H_NORM = 2.0f;
    float a_norm = amp * H_NORM;

    if (kind == 1) { // CastStipple: tight VDI-24/27 molded-polymer & fine powder-coat micro-pebble
        float f0 = s * 0.42f;
        float f1 = s * 1.08f;
        float f2 = s * 2.10f;
        float w0 = 0.14f, w1 = 0.88f, w2 = 0.40f;
        float ny0 = nyquist_band_weight(f0, eff_px);
        float ny1 = nyquist_band_weight(f1, eff_px);
        float ny2 = nyquist_band_weight(f2, eff_px);

        float v = 0.0f;
        float3 g = float3(0.0f);
        if (ny0 > 1e-4f) {
            float4 n0 = perlin3_grad_c2(pos * f0, 0x1B873593u);
            float c = a_norm * w0 * ny0;
            v += n0.x * c;
            g += n0.yzw * (f0 * c);
        }
        if (ny1 > 1e-4f) {
            float4 n1 = perlin3_grad_c2(rot_oct1(pos * f1) + float3(19.3f, -11.7f, 7.9f), 0xCC9E2D51u);
            // Smooth dome shaping (h = v - 0.42 v^2): rounds pebble tops, softly cups valleys, zero frequency doubling.
            float h1 = n1.x - 0.42f * n1.x * n1.x;
            float dh1 = 1.0f - 0.84f * n1.x;
            float c = a_norm * w1 * ny1;
            v += h1 * c;
            g += rot_oct1_t(n1.yzw) * (dh1 * f1 * c);
        }
        if (ny2 > 1e-4f) {
            float4 n2 = perlin3_grad_c2(rot_oct2(pos * f2) + float3(-7.4f, 13.1f, -5.2f), 0x517CC1B7u);
            float h2 = n2.x - 0.38f * n2.x * n2.x;
            float dh2 = 1.0f - 0.76f * n2.x;
            float c = a_norm * w2 * ny2;
            v += h2 * c;
            g += rot_oct2_t(n2.yzw) * (dh2 * f2 * c);
        }
        float s0 = a_norm * w0 * f0;
        float s1 = a_norm * w1 * f1;
        float s2 = a_norm * w2 * f2;
        float uv = 0.30f * (
            (1.0f - ny0 * ny0) * s0 * s0 +
            (1.0f - ny1 * ny1) * s1 * s1 +
            (1.0f - ny2 * ny2) * s2 * s2
        );
        out_unres_var = min(uv, 0.12f);
        return float4(v, g.x, g.y, g.z);
    } else if (kind == 2) { // BeadBlast: isotropic fine satin anodized micro-grain
        float f0 = s * 0.55f;
        float f1 = s * 1.30f;
        float f2 = s * 2.55f;
        float w0 = 0.16f, w1 = 0.82f, w2 = 0.42f;
        float ny0 = nyquist_band_weight(f0, eff_px);
        float ny1 = nyquist_band_weight(f1, eff_px);
        float ny2 = nyquist_band_weight(f2, eff_px);

        float v = 0.0f;
        float3 g = float3(0.0f);
        if (ny0 > 1e-4f) {
            float4 n0 = perlin3_grad_c2(pos * f0, 0x85EBCA6Bu);
            float c = a_norm * w0 * ny0;
            v += n0.x * c;
            g += n0.yzw * (f0 * c);
        }
        if (ny1 > 1e-4f) {
            float4 n1 = perlin3_grad_c2(rot_oct1(pos * f1) + float3(-8.1f, 23.4f, -14.2f), 0xC2B2AE35u);
            float c = a_norm * w1 * ny1;
            v += n1.x * c;
            g += rot_oct1_t(n1.yzw) * (f1 * c);
        }
        if (ny2 > 1e-4f) {
            float4 n2 = perlin3_grad_c2(rot_oct2(pos * f2) + float3(11.3f, -6.7f, 17.9f), 0x94D049BBu);
            float c = a_norm * w2 * ny2;
            v += n2.x * c;
            g += rot_oct2_t(n2.yzw) * (f2 * c);
        }
        float s0 = a_norm * w0 * f0;
        float s1 = a_norm * w1 * f1;
        float s2 = a_norm * w2 * f2;
        float uv = 0.30f * (
            (1.0f - ny0 * ny0) * s0 * s0 +
            (1.0f - ny1 * ny1) * s1 * s1 +
            (1.0f - ny2 * ny2) * s2 * s2
        );
        out_unres_var = min(uv, 0.10f);
        return float4(v, g.x, g.y, g.z);
    } else { // FoilCrinkle: subtle smooth glossy laminate adhesive wave
        float f0 = s * 0.42f;
        float f1 = s * 0.95f;
        float w0 = 0.42f, w1 = 0.16f;
        float ny0 = nyquist_band_weight(f0, eff_px);
        float ny1 = nyquist_band_weight(f1, eff_px);
        float v = 0.0f;
        float3 g = float3(0.0f);
        if (ny0 > 1e-4f) {
            float4 n0 = perlin3_grad_c2(pos * f0, 0x27D4EB2Du);
            float c = a_norm * w0 * ny0;
            v += n0.x * c;
            g += n0.yzw * (f0 * c);
        }
        if (ny1 > 1e-4f) {
            float4 n1 = perlin3_grad_c2(rot_oct1(pos * f1) + float3(5.4f, -9.2f, 3.7f), 0x165667B1u);
            float c = a_norm * w1 * ny1;
            v += n1.x * c;
            g += rot_oct1_t(n1.yzw) * (f1 * c);
        }
        return float4(v, g.x, g.y, g.z);
    }
}

inline float4 eval_procedural_grain_gpu(int kind, float3 pos, float scale, float amp) {
    float dummy_var = 0.0f;
    return eval_pbr_micro_grain_gpu(kind, pos, scale, amp, 0.0f, dummy_var);
}

inline float4 eval_micro_scratches_gpu(float3 pos, float3 n_macro, float density, float depth) {
    if (density <= 1e-4f) return float4(0.0f);
    float d_clamp = clamp(density, 0.0f, 2.5f);
    float3 grad = float3(0.0f);
    float mask_max = 0.0f;
    float3 t0, b0;
    make_onb(n_macro, t0, b0);
    // 3-layer Merillou handling scratches:
    //   layer 0: long 8-15 mm fine handling hairlines across V-trough, hood & deck
    //   layer 1: medium 3-6 mm pocket/holster scuffs
    //   layer 2: dense fine 1-2.5 mm micro-scratches everywhere
    for (int layer = 0; layer < 3; ++layer) {
        float cell_scale = (layer == 0) ? 72.0f : ((layer == 1) ? 165.0f : 340.0f);
        float half_w = (layer == 0) ? 0.0046f : ((layer == 1) ? 0.0056f : 0.0052f);
        float prob = clamp(((layer == 0) ? 0.085f : ((layer == 1) ? 0.105f : 0.115f)) * d_clamp, 0.0f, 0.28f);
        float l_depth = (layer == 0) ? (depth * 1.15f) : ((layer == 1) ? depth : (depth * 0.65f));
        float l_gain = (layer == 0) ? 0.85f : ((layer == 1) ? 0.95f : 0.65f);
        uint seed = (layer == 0) ? 0x243F6A88u : ((layer == 1) ? 0x6A09E667u : 0xBB67AE85u);
        float3 q = pos * cell_scale;
        int3 i0 = int3(floor(q - 0.5f));
        for (int dk = 0; dk <= 1; ++dk) {
            int kz = i0.z + dk;
            for (int dj = 0; dj <= 1; ++dj) {
                int jy = i0.y + dj;
                for (int di = 0; di <= 1; ++di) {
                    int ix = i0.x + di;
                    uint h = hash_cell_s(ix, jy, kz, seed);
                    float r_spawn = float(h & 0xFFFFu) * (1.0f / 65535.0f);
                    if (r_spawn > prob) continue;
                    uint h2 = hash_cell_s(ix, jy, kz, seed ^ 0x9E3779B9u);
                    float3 c = float3(
                        float(ix) + 0.15f + 0.70f * float((h >> 16u) & 0xFFu) * (1.0f / 255.0f),
                        float(jy) + 0.15f + 0.70f * float((h >> 24u) & 0xFFu) * (1.0f / 255.0f),
                        float(kz) + 0.15f + 0.70f * float(h2 & 0xFFu) * (1.0f / 255.0f)
                    );
                    float ang = float((h2 >> 8u) & 0xFFFu) * (TAU / 4095.0f);
                    float half_len = (layer == 0 ? 0.22f : 0.16f) + 0.32f * float((h2 >> 20u) & 0xFFu) * (1.0f / 255.0f);
                    float sc_var = 0.30f + 0.70f * float((h2 >> 28u) & 0xFu) * (1.0f / 15.0f);
                    float3 dir = normalize(t0 * cos(ang) + b0 * sin(ang));
                    float3 perp = normalize(cross(n_macro, dir));
                    float3 rel = q - c;
                    float along = dot(rel, dir);
                    if (abs(along) >= half_len) continue;
                    float across = dot(rel, perp);
                    float u_w = abs(across) / half_w;
                    if (u_w >= 1.0f) continue;
                    float end_t = 1.0f - abs(along) / half_len;
                    float end_fade = clamp(end_t * 3.5f, 0.0f, 1.0f);
                    float w_prof = (1.0f - u_w * u_w) * end_fade;
                    mask_max = max(mask_max, w_prof * l_gain * sc_var);
                    float slope = ((across >= 0.0f) ? 1.0f : -1.0f) * (l_depth * cell_scale / max(half_w, 1e-4f)) * end_fade * sc_var;
                    grad += perp * slope;
                }
            }
        }
    }
    return float4(clamp(mask_max, 0.0f, 1.0f), grad.x, grad.y, grad.z);
}

// Variance-normalized 3D coherent complex phasor octave (re, im) matching CPU coherent_phasor_octave
inline float2 coherent_phasor_field_gpu(float3 q, uint seed) {
    const float R2 = 0.85f * 0.85f;
    const float INV_R2 = 1.0f / R2;
    int3 i0 = int3(floor(q - 0.5f));
    float re = 0.0f, im = 0.0f, w2 = 0.0f;
    for (int dk = 0; dk <= 1; ++dk) {
        int kz = i0.z + dk;
        for (int dj = 0; dj <= 1; ++dj) {
            int jy = i0.y + dj;
            for (int di = 0; di <= 1; ++di) {
                int ix = i0.x + di;
                uint h = hash_cell_s(ix, jy, kz, seed);
                float jx = (float(h & 0xFFu) * (1.0f / 255.0f) - 0.5f) * 0.72f;
                float jy_f = (float((h >> 8u) & 0xFFu) * (1.0f / 255.0f) - 0.5f) * 0.72f;
                float jz = (float((h >> 16u) & 0xFFu) * (1.0f / 255.0f) - 0.5f) * 0.72f;
                float3 d = q - float3(float(ix) + 0.5f + jx, float(jy) + 0.5f + jy_f, float(kz) + 0.5f + jz);
                float r2 = dot(d, d);
                if (r2 < R2) {
                    float t = 1.0f - r2 * INV_R2;
                    float w = t * t;
                    float phase = float((h >> 24u) & 0xFFu) * (TAU / 256.0f);
                    re += w * cos(phase);
                    im += w * sin(phase);
                    w2 += w * w;
                }
            }
        }
    }
    if (w2 <= 1e-6f) return float2(0.7071f, 0.7071f);
    float inv_s = 1.0f / sqrt(w2);
    return float2(re * inv_s, im * inv_s);
}

// High-contrast coherent Rayleigh interference laser speckle (|0.80 E1 + 0.60 E2|^2 + phase-vortex dark voids)
inline float eval_laser_speckle_gain_gpu(float3 pos, float strength, float scale) {
    float c = clamp(strength, 0.0f, 1.0f);
    if (c <= 1e-4f) return 1.0f;
    float s = max(scale, 50.0f);
    float2 e1 = coherent_phasor_field_gpu(pos * s, 0x51A7E291u);
    float3 p2 = float3(
        pos.x * 0.86f - pos.y * 0.51f,
        pos.x * 0.51f + pos.y * 0.86f,
        pos.z
    ) * (s * 2.13f) + float3(17.3f, -9.7f, 5.1f);
    float2 e2 = coherent_phasor_field_gpu(p2, 0xB74E1C63u);
    float re = 0.80f * e1.x + 0.60f * e2.x;
    float im = 0.80f * e1.y + 0.60f * e2.y;
    float rayleigh_i = re * re + im * im;
    // Deep destructive phase-vortex voids (<0.62 -> 0..0.14) + sparkling constructive laser peaks (1.5..3.8x)
    float shaped;
    if (rayleigh_i < 0.62f) {
        float t = rayleigh_i * (1.0f / 0.62f);
        shaped = (t * t * t) * 0.14f;
    } else {
        shaped = 0.14f + (rayleigh_i - 0.62f) * 1.72f;
    }
    return clamp(mix(1.0f, shaped, c), 0.04f, 3.8f);
}

inline float3 multi_bounce_ao_gpu(float3 albedo, float ao) {
    if (ao >= 0.9999f) return float3(1.0f);
    float aoc = clamp(ao, 0.0f, 1.0f);
    float3 r = clamp(albedo, 0.0f, 0.99f);
    float3 a = 2.0404f * r - 0.3324f;
    float3 b = -4.7951f * r + 0.6417f;
    float3 c = 2.7552f * r + 0.6903f;
    return clamp(((a * aoc + b) * aoc + c) * aoc, float3(0.0f), float3(1.0f));
}

inline float specular_ao_lagarde_gpu(float nov, float ao, float roughness) {
    if (ao >= 0.9999f) return 1.0f;
    float n_v = clamp(nov, 0.001f, 1.0f);
    float aoc = clamp(ao, 0.0f, 1.0f);
    float expo = exp2(-16.0f * clamp(roughness, 0.0f, 1.0f) - 1.0f);
    return clamp(pow(n_v + aoc, expo) - 1.0f + aoc, 0.0f, 1.0f);
}

inline uint resolve_hit_oid_and_normal(
    HitInfo h,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    thread float3& out_n
) {
    GpuInstance inst = instances[h.inst_id];
    uint v_off = as_type<uint>(inst.nrm_r0.w);
    uint t_off = as_type<uint>(inst.nrm_r1.w);
    bool is_static = (inst.meta.y & 16u) != 0u;
    uint i0 = v_off + tri_indices[(t_off + h.prim_id) * 3u + 0u];
    uint i1 = v_off + tri_indices[(t_off + h.prim_id) * 3u + 1u];
    uint i2 = v_off + tri_indices[(t_off + h.prim_id) * 3u + 2u];
    GpuVertex v0 = verts[i0], v1 = verts[i1], v2 = verts[i2];
    float wb = 1.0f - h.u - h.v;
    if ((inst.meta.y & 1u) != 0u) {
        float3 n_loc = decode_oct_u32(v0.attr.x) * wb + decode_oct_u32(v1.attr.x) * h.u + decode_oct_u32(v2.attr.x) * h.v;
        float3 nw = is_static ? n_loc : inst_xform_normal(inst, n_loc);
        float nl = length(nw);
        out_n = (nl > 1e-6f) ? (nw / nl) : float3(0.0f, 0.0f, 1.0f);
    } else {
        float3 de1 = v1.pos_u.xyz - v0.pos_u.xyz;
        float3 de2 = v2.pos_u.xyz - v0.pos_u.xyz;
        float3 e1 = is_static ? de1 : inst_xform_dir(inst, de1);
        float3 e2 = is_static ? de2 : inst_xform_dir(inst, de2);
        float3 gn = cross(e1, e2);
        float gl = length(gn);
        out_n = (gl > 1e-9f) ? (gn / gl) : float3(0.0f, 0.0f, 1.0f);
    }
    uint packed_oid = is_static ? instances[tri_mats[t_off + h.prim_id] >> 16u].meta.x : inst.meta.x;
    return packed_oid & 0x3FFFFFFFu;
}

// kiln patch k75: Cycles' Bevel node in the path tracer, a port of svm_bevel and its cubic falloff from Blender
// intern/cycles/kernel/svm/bevel.h (SPDX-FileCopyrightText: 2011-2022 Blender Foundation;
// SPDX-License-Identifier: Apache-2.0). Kiln `mat bevel=` (det0.x < 0: radius = -det0.x), 8 samples like Kiln's
// Bevel node. Each sample picks one axis of the geometric-normal frame (N 1/2, T 1/4, B 1/4), a point on the disk
// around the shading point with the cubic BSSRDF falloff, and traces through the surface along that axis against the
// same object only (Cycles scene_intersect_local, up to 4 hits); the hits' normals are summed with Cycles' MIS and
// falloff weights. Differences: Cycles keeps a random 4 of more than 4 hits, this the 4 nearest; jolteon's rng
// instead of Cycles' stratified sequence.
inline float kiln_bevel_cubic_pdf(float rm, float r) {
    if (r >= rm) return 0.0f;
    float rm5 = (rm * rm) * (rm * rm) * rm;
    float f = rm - r;
    return (10.0f * (f * f * f)) / (rm5 * PI);
}

// Solve 10x^2 - 20x^3 + 15x^4 - 4x^5 - xi = 0 (Newton-Raphson, as Cycles).
inline float kiln_bevel_quintic_root(float xi) {
    float x = 0.25f;
    for (int i = 0; i < 10; ++i) {
        float x2 = x * x;
        float x3 = x2 * x;
        float nx = 1.0f - x;
        float f = 10.0f * x2 - 20.0f * x3 + 15.0f * x2 * x2 - 4.0f * x2 * x3 - xi;
        float fd = 20.0f * (x * nx) * (nx * nx);
        if (abs(f) < 1e-6f || fd == 0.0f) break;
        x = clamp(x - f / fd, 0.0f, 1.0f);
    }
    return x;
}

// Geometric normal of a hit triangle in world space (winding order, not flipped towards the ray).
inline float3 kiln_hit_geom_n(HitInfo h, device const GpuVertex* verts, device const uint* tri_indices,
                              device const GpuInstance* instances) {
    GpuInstance inst = instances[h.inst_id];
    uint v_off = as_type<uint>(inst.nrm_r0.w);
    uint t_off = as_type<uint>(inst.nrm_r1.w);
    bool is_static = (inst.meta.y & 16u) != 0u;
    float3 p0 = verts[v_off + tri_indices[(t_off + h.prim_id) * 3u + 0u]].pos_u.xyz;
    float3 p1 = verts[v_off + tri_indices[(t_off + h.prim_id) * 3u + 1u]].pos_u.xyz;
    float3 p2 = verts[v_off + tri_indices[(t_off + h.prim_id) * 3u + 2u]].pos_u.xyz;
    float3 e1 = is_static ? (p1 - p0) : inst_xform_dir(inst, p1 - p0);
    float3 e2 = is_static ? (p2 - p0) : inst_xform_dir(inst, p2 - p0);
    float3 g = cross(e1, e2);
    float gl = length(g);
    return (gl > 1e-20f) ? (g / gl) : float3(0.0f, 0.0f, 1.0f);
}

// kiln patch k182: how far behind a surface a ray starts that goes through it. Only so far that rounding cannot make it meet the
// same triangle again: 2 millionths (17 units in the last place or more) of the largest length at hand. 0.2 mm for all, as
// before, started inside the skin under a thin film of glass. Never more than that.
inline float kiln_through(HitInfo h, float3 p, device const GpuVertex* verts, device const uint* tri_indices,
                          device const GpuInstance* instances) {
    GpuInstance inst = instances[h.inst_id];
    uint vo = as_type<uint>(inst.nrm_r0.w), ib = (as_type<uint>(inst.nrm_r1.w) + h.prim_id) * 3u;
    float3 p0 = verts[vo + tri_indices[ib]].pos_u.xyz;
    float3 e1 = verts[vo + tri_indices[ib + 1u]].pos_u.xyz - p0, e2 = verts[vo + tri_indices[ib + 2u]].pos_u.xyz - p0;
    float own = 0.0f; // the card tests a triangle in the space of its mesh, which may have its middle far away
    if ((inst.meta.y & 16u) == 0u) {
        e1 = inst_xform_dir(inst, e1);
        e2 = inst_xform_dir(inst, e2);
        own = length(inst_xform_dir(inst, p0));
    }
    float3 q = max(abs(p), float3(h.t, length(e1), length(e2)));
    return min(2e-6f * max(max(q.x, q.y), max(q.z, own)), 2e-4f);
}

// The bevelled normal at `p` (geometric normal `ng` and smooth normal `n` flipped towards the viewer, as Cycles'
// sd->Ng / sd->N), or `n` when no sample found the surface.
// The shading normal turns from `from` (smooth normal of the mesh) to `to`; a normal map keeps its detail on top.
inline void kiln_turn_normal(thread Surface& sp, float3 from, float3 to) {
    float3 nb = sp.n + (to - from);
    float nbl = length(nb);
    if (nbl <= 1e-6f) return;
    sp.n = nb / nbl;
    float3 t_o = sp.tangent - sp.n * dot(sp.tangent, sp.n);
    float tl_o = length(t_o);
    if (tl_o > 1e-4f) {
        sp.tangent = t_o / tl_o;
        sp.bitangent = normalize(cross(sp.n, sp.tangent));
    } else {
        make_onb(sp.n, sp.tangent, sp.bitangent);
    }
}

// kiln patch k119: rounded edges without rays (`render round=`, round.rs). Within a radius of a sharp outer edge the normal
// bends until it stands halfway between both faces on the edge itself; at a corner all three meet. `pixel` = width of a pixel
// there (0 = do not care): an edge much thinner than that fades out, it would only sparkle. `v`: the way back to the viewer.
// As in Cycles (ensure_valid_specular_reflection) the normal bends only so far that the mirrored ray leaves the surface:
// the far edge of a table, seen flat, would mirror the inside of the table and end in a dark line.
inline void kiln_round_edges(thread Surface& sp, HitInfo hit, float3 v, float pixel, bool own_bevel, uint table, device const GpuVertex* verts,
                             device const uint* tri_indices, device const uint* tri_mats, device const GpuInstance* instances,
                             device const GpuMaterial* mats) {
    if (table == 0u || !sp.front || sp.trans_w > 0.0f || (sp.material_flags & 256u) != 0u) return;
    GpuInstance inst = instances[hit.inst_id];
    uint tri = as_type<uint>(inst.nrm_r1.w) + hit.prim_id;
    if (tri >= tri_mats[table]) return;
    uint list = tri_mats[table + 2u + tri];
    if (list == 0u) return;
    list += table;
    float r = as_type<float>(tri_mats[table + 1u]);
    bool still = (inst.meta.y & 16u) != 0u; // in world space already
    if (r <= 0.0f) {
        uint at = table + tri_mats[list + 1u];
        float3 size = float3(as_type<float>(tri_mats[at]), as_type<float>(tri_mats[at + 1u]), as_type<float>(tri_mats[at + 2u]));
        if (!still) size *= float3(length(float3(inst.xform_r0.x, inst.xform_r1.x, inst.xform_r2.x)),
                                   length(float3(inst.xform_r0.y, inst.xform_r1.y, inst.xform_r2.y)),
                                   length(float3(inst.xform_r0.z, inst.xform_r1.z, inst.xform_r2.z)));
        float m = max(max(size.x, size.y), size.z);
        r = min(0.008f * m, 0.005f + 0.002f * m);
    }
    float own = -mats[resolve_mat_idx(inst, hit.prim_id, tri_mats)].det0.x; // `mat bevel=` wins
    if (own > 0.0f) {
        if (!own_bevel) return;
        r = own;
    }
    float3 n_sm;
    resolve_hit_oid_and_normal(hit, verts, tri_indices, tri_mats, instances, n_sm);
    float3 sum = n_sm;
    uint n = min(tri_mats[list], 8u);
    for (uint k = 0u; k < n; ++k) {
        uint at = list + 2u + k * 8u;
        float3 a = float3(as_type<float>(tri_mats[at]), as_type<float>(tri_mats[at + 1u]), as_type<float>(tri_mats[at + 2u]));
        float3 b = float3(as_type<float>(tri_mats[at + 3u]), as_type<float>(tri_mats[at + 4u]), as_type<float>(tri_mats[at + 5u]));
        if (!still) {
            a = inst_xform_dir(inst, a) + float3(inst.xform_r0.w, inst.xform_r1.w, inst.xform_r2.w);
            b = inst_xform_dir(inst, b) + float3(inst.xform_r0.w, inst.xform_r1.w, inst.xform_r2.w);
        }
        float3 ab = b - a;
        float s = clamp(dot(sp.pos - a, ab) / max(dot(ab, ab), 1e-20f), 0.0f, 1.0f);
        float w = 0.5f * (1.0f - length(sp.pos - a - ab * s) / r);
        if (w > 0.0f) {
            float3 o = mix(decode_oct_u32(tri_mats[at + 6u]), decode_oct_u32(tri_mats[at + 7u]), s);
            if (!still) o = inst_xform_normal(inst, o);
            sum += normalize(o) * (w / (1.0f - w));
        }
    }
    float seen = (pixel > 0.0f) ? clamp(2.0f * r / pixel - 0.5f, 0.0f, 1.0f) : 1.0f;
    float3 to = normalize(mix(n_sm, normalize(sum), seen));
    float flat_on = dot(v, sp.geom_n), lo = 0.0f, hi = 1.0f, bend = 1.0f;
    for (uint i = 0u; i < 8u; ++i) {
        float3 b = normalize(mix(n_sm, to, bend));
        bool leaves = 2.0f * dot(b, v) * dot(b, sp.geom_n) - flat_on >= min(0.5f * flat_on, 0.1f);
        lo = leaves ? bend : lo;
        hi = leaves ? hi : bend;
        bend = 0.5f * (lo + hi);
    }
    kiln_turn_normal(sp, n_sm, normalize(mix(n_sm, to, lo)));
}

inline float3 kiln_cycles_bevel(
    float3 p,
    float3 ng,
    float3 n,
    bool backfacing,
    uint obj_id,
    float radius,
    thread uint& rng,
    instance_acceleration_structure accel,
    bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels
) {
    float3 sum_n = float3(0.0f);
    for (int s = 0; s < 8; ++s) {
        float2 rd = rng_f32_2(rng);
        float3 dn = ng;
        float3 dt, db;
        make_onb(dn, dt, db);
        float pick_n = 0.5f, pick_t = 0.25f, pick_b = 0.25f;
        if (rd.x < 0.5f) {
            rd.x *= 2.0f;
        } else if (rd.x < 0.75f) {
            float3 tmp = dn;
            dn = dt;
            dt = tmp;
            pick_n = 0.25f;
            pick_t = 0.5f;
            rd.x = (rd.x - 0.5f) * 4.0f;
        } else {
            float3 tmp = dn;
            dn = db;
            db = tmp;
            pick_n = 0.25f;
            pick_b = 0.5f;
            rd.x = (rd.x - 0.75f) * 4.0f;
        }
        float phi = TAU * rd.x;
        float disk_r = kiln_bevel_quintic_root(rd.y) * radius;
        float disk_h = sqrt(max(radius * radius - disk_r * disk_r, 0.0f));
        float disk_pdf = kiln_bevel_cubic_pdf(radius, disk_r);
        if (disk_pdf <= 0.0f || disk_h <= 0.0f) continue;
        float3 o = p + dn * disk_h + (dt * cos(phi) + db * sin(phi)) * disk_r;
        float t_max = 2.0f * disk_h;
        float t0 = 0.0f;
        float3 s_sum = float3(0.0f);
        int hits = 0;
        for (int it = 0; it < 8; ++it) {
            HitInfo hh;
            if (!hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, -dn, t0, t_max, hh, false, MASK_ALL_BOUNCE)) break;
            t0 = hh.t + max(1e-3f * t_max, 1e-6f);
            float3 hn;
            if (resolve_hit_oid_and_normal(hh, verts, tri_indices, tri_mats, instances, hn) != obj_id) continue;
            hits += 1;
            if (hits > 4) continue;
            float3 hng = kiln_hit_geom_n(hh, verts, tri_indices, instances);
            float pdf_n = pick_n * abs(dot(dn, hng));
            float pdf_t = pick_t * abs(dot(dt, hng));
            float pdf_b = pick_b * abs(dot(db, hng));
            float den = pdf_n * pdf_n + pdf_t * pdf_t + pdf_b * pdf_b;
            if (den <= 0.0f) continue;
            float r = length(o - dn * hh.t - p);
            s_sum += hn * ((pdf_n / den) * (kiln_bevel_cubic_pdf(radius, r) / disk_pdf));
        }
        if (hits > 4) s_sum *= float(hits) / 4.0f;
        sum_n += s_sum;
    }
    float l = length(sum_n);
    if (!(l > 1e-30f)) return n;
    float3 bn = sum_n / l;
    return backfacing ? -bn : bn;
}

struct GpuProbeCache {
    bool valid;
    uint obj_id;
    float3 pos;
    float3 gn;
    float3 beveled_n;
    float ray_convexity;
    float concavity;
    float joint_prox;
};

// kiln patch k161: the shading normal as the eye can see it, and the frame of the highlight on it. The end of the step below, and all of
// it in a path tracer without surface detail: a strand of hair is often seen from the side, and this turns its normal.
inline void kiln_align(thread Surface& sp, float3 ray_d) {
    sp.n = kiln_seen(sp.n, sp.geom_n, normalize(-ray_d));
    float3 t_o = sp.tangent - sp.n * dot(sp.tangent, sp.n);
    float tl_o = length(t_o);
    if (tl_o > 1e-4f) {
        sp.tangent = t_o / tl_o;
        sp.bitangent = normalize(cross(sp.n, sp.tangent));
    } else {
        make_onb(sp.n, sp.tangent, sp.bitangent);
    }
}

inline void apply_surface_detail_and_decals(
    thread Surface& sp,
    GpuMaterial m,
    float3 ray_d,
    uint bounce,
    float px_footprint,
    thread GpuProbeCache& probe_cache,
    instance_acceleration_structure accel,
    bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    device const GpuDecal* decals,
    uint num_decals
) {
    float rough_in = sp.roughness;
    float bevel_r = m.det0.x;
    int grain_kind = int(m.det0.y + 0.5f);
    float grain_scale = m.det0.z;
    float bump_amp = m.det0.w;
    float smudge_r = m.det1.x;
    float smudge_s = m.det1.y;
    float edge_wear = m.det1.z;
    float wear_r = m.det1.w;
    float3 wear_col = m.det2.xyz;
    float wear_rough = m.det2.w;
    float3 wear_bias = m.det3.xyz;
    int wear_sub = int(m.det3.w + 0.5f);
    float cavity_dirt = m.det4.x;
    float joint_grime = m.det4.y;
    float joint_r = m.det4.z;
    float dust_w = m.det4.w;
    float3 dust_col = m.det5.xyz;
    float scratches = m.det5.w;
    float scratch_depth = m.det6.x;

    bool is_metal_sub = (wear_sub == 1) || (wear_sub == 0 && m.base_color_metal.w >= 0.30f);
    float chip_mask = 0.0f;
    float foil_cover = 0.0f;
    float decal_cover = 0.0f;
    float concavity_val = 0.0f;
    float joint_prox = 0.0f;
    float dust_sheen = 0.0f;
    float3 gn = sp.geom_n;
    float3 sn = sp.n;

    // 1. Deterministic 8-direction Hardware-RT bevel, curvature & cross-part joint probe with per-pixel register cache (bounce 0)
    // Fixed 8 axes (zero sample-to-sample variance!) -> silky smooth bevels & razor-sharp Phase 2 paint-chipping damage!
    bool needs_probe = (bevel_r > 1e-6f) || (edge_wear > 1e-4f) || (cavity_dirt > 1e-4f) || (joint_grime > 1e-4f) || (dust_w > 1e-4f);
    if (bounce == 0u && needs_probe) {
        float r_wear = (edge_wear > 1e-4f || cavity_dirt > 1e-4f || dust_w > 1e-4f) ? max(wear_r, 0.0004f) : 0.0f;
        float r_macro = max(max(r_wear, joint_r * 0.5f), max(bevel_r, 0.0004f));
        float r_cache2 = (0.65f * r_macro) * (0.65f * r_macro);
        float3 d_pos = sp.pos - probe_cache.pos;
        bool cache_hit = probe_cache.valid
            && (probe_cache.obj_id == sp.obj_id)
            && (dot(gn, probe_cache.gn) > 0.96f)
            && (dot(d_pos, d_pos) <= r_cache2);

        float ray_convexity = 0.0f;
        if (cache_hit) {
            sn = probe_cache.beveled_n;
            ray_convexity = probe_cache.ray_convexity;
            concavity_val = probe_cache.concavity;
            joint_prox = probe_cache.joint_prox;
        } else {
            float3 t_p, b_p;
            make_onb(sn, t_p, b_p);
            float3 bev_n = sn * 2.0f;
            float conv_sum = 0.0f;
            float conv_max = 0.0f;
            float conc_sum = 0.0f;
            float conc_max = 0.0f;

            if (bevel_r > 1e-6f || r_wear > 1e-6f) {
                for (int k = 0; k < 8; ++k) {
                    float ang = float(k) * (PI * 0.25f);
                    float3 dir_t = normalize(t_p * cos(ang) + b_p * sin(ang));
                    bool flat_interior = false;

                    if (r_wear > 1e-6f) {
                        float eps_w = max(0.04f * r_wear, 2e-6f);
                        bool hit_wall = false;
                        HitInfo hw;
                        if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sp.pos + gn * eps_w, dir_t, eps_w * 0.5f, r_wear, hw, false, MASK_ALL_VISIBLE)) {
                            float3 nh;
                            uint hoid = resolve_hit_oid_and_normal(hw, verts, tri_indices, tri_mats, instances, nh);
                            if (hoid == sp.obj_id) {
                                if (dot(nh, dir_t) > 0.0f) nh = -nh;
                                float crease = clamp(1.0f - dot(nh, sn), 0.0f, 1.0f);
                                if (crease > 0.06f) {
                                    float cw = clamp(1.0f - hw.t / r_wear, 0.0f, 1.0f) * sqrt(crease);
                                    conc_sum += cw;
                                    conc_max = max(conc_max, cw);
                                    hit_wall = true;
                                }
                            }
                        }
                        if (!hit_wall) {
                            float3 o_down = sp.pos + dir_t * r_wear + gn * (0.80f * r_wear);
                            HitInfo hd;
                            if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o_down, -gn, eps_w * 0.5f, 1.75f * r_wear, hd, false, MASK_ALL_VISIBLE)) {
                                float3 nh;
                                uint hoid = resolve_hit_oid_and_normal(hd, verts, tri_indices, tri_mats, instances, nh);
                                if (hoid == sp.obj_id) {
                                    if (dot(nh, -gn) > 0.0f) nh = -nh;
                                    float div = dot(dir_t, nh - sn);
                                    if (div > 0.22f) {
                                        float cv = clamp((div - 0.14f) * 1.45f, 0.0f, 1.0f);
                                        conv_sum += cv;
                                        conv_max = max(conv_max, cv);
                                    } else if (div < -0.26f) {
                                        float cc = clamp((-div - 0.18f) * 1.40f, 0.0f, 1.0f);
                                        conc_sum += cc;
                                        conc_max = max(conc_max, cc);
                                    } else if (r_wear >= bevel_r && dot(nh, sn) > 0.985f && abs(hd.t - 0.80f * r_wear) < 0.12f * r_wear) {
                                        flat_interior = true;
                                    }
                                } else {
                                    conv_sum += 0.65f;
                                    conv_max = max(conv_max, 0.65f);
                                }
                            } else {
                                float3 o_back = sp.pos + dir_t * r_wear - gn * (0.50f * r_wear);
                                HitInfo hb;
                                if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o_back, -dir_t, eps_w * 0.5f, 1.15f * r_wear, hb, false, MASK_ALL_VISIBLE)) {
                                    float3 nh;
                                    uint hoid = resolve_hit_oid_and_normal(hb, verts, tri_indices, tri_mats, instances, nh);
                                    if (hoid == sp.obj_id) {
                                        float d_edge = clamp(r_wear - hb.t, 0.0f, r_wear);
                                        float cv = clamp(1.0f - d_edge / r_wear, 0.0f, 1.0f);
                                        conv_sum += cv;
                                        conv_max = max(conv_max, cv);
                                    }
                                }
                            }
                        }
                    }

                    if (bevel_r > 1e-6f && !flat_interior) {
                        float eps_b = max(0.05f * bevel_r, 2e-6f);
                        bool handled_conc = false;
                        HitInfo hc;
                        if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sp.pos + gn * eps_b, dir_t, eps_b * 0.5f, bevel_r, hc, false, MASK_ALL_VISIBLE)) {
                            float3 nh;
                            uint hoid = resolve_hit_oid_and_normal(hc, verts, tri_indices, tri_mats, instances, nh);
                            if (hoid == sp.obj_id) {
                                if (dot(nh, dir_t) > 0.0f) nh = -nh;
                                if (dot(nh, sn) < 0.985f) {
                                    float w = clamp(1.0f - hc.t / bevel_r, 0.0f, 1.0f);
                                    bev_n += nh * (w * w * 0.85f);
                                    handled_conc = true;
                                }
                            }
                        }
                        if (!handled_conc) {
                            bool cliff = true;
                            float3 o_bd = sp.pos + dir_t * bevel_r + gn * (0.65f * bevel_r);
                            HitInfo hbd;
                            if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o_bd, -gn, eps_b * 0.5f, 1.35f * bevel_r, hbd, false, MASK_ALL_VISIBLE)) {
                                float3 nh;
                                uint hoid = resolve_hit_oid_and_normal(hbd, verts, tri_indices, tri_mats, instances, nh);
                                if (hoid == sp.obj_id) {
                                    cliff = false;
                                    if (dot(nh, -gn) > 0.0f) nh = -nh;
                                    if (dot(nh, sn) < 0.86f) {
                                        bev_n += nh * 0.35f;
                                    }
                                }
                            }
                            if (cliff) {
                                float3 o_bb = sp.pos + dir_t * bevel_r - gn * (0.45f * bevel_r);
                                HitInfo hbb;
                                if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o_bb, -dir_t, eps_b * 0.5f, 1.15f * bevel_r, hbb, false, MASK_ALL_VISIBLE)) {
                                    float3 nh;
                                    uint hoid = resolve_hit_oid_and_normal(hbb, verts, tri_indices, tri_mats, instances, nh);
                                    if (hoid == sp.obj_id) {
                                        if (dot(nh, -dir_t) > 0.0f) nh = -nh;
                                        float d_edge = clamp(bevel_r - hbb.t, 0.0f, bevel_r);
                                        float w = clamp(1.0f - d_edge / bevel_r, 0.0f, 1.0f);
                                        bev_n += nh * (w * w * 0.95f);
                                    }
                                }
                            }
                        }
                    }
                }
                if (bevel_r > 1e-6f) {
                    float bnl = length(bev_n);
                    if (bnl > 1e-5f) {
                        float3 cand = bev_n / bnl;
                        if (dot(cand, gn) > 0.03f) sn = cand;
                    }
                }
            }
            // Straight ridges stay at ~0.48-0.55 so multi-scale breakup cuts irregular jagged islands (matching Phase 2!),
            // while 3D corners reach ~0.80-1.0 via conv_sum / 2.3 for richer localized corner chipping.
            ray_convexity = clamp(max(conv_max * 0.58f, conv_sum / 2.3f), 0.0f, 1.0f);
            concavity_val = clamp(max(conc_max * 0.72f, conc_sum / 2.4f), 0.0f, 1.0f);

            if ((joint_grime > 1e-4f || edge_wear > 1e-4f) && joint_r > 1e-5f) {
                float j_max = 0.0f;
                float3 o_j = sp.pos + gn * min(joint_r * 0.16f, 0.0003f);
                for (int k = 0; k < 8; ++k) {
                    float ang = float(k) * (PI * 0.25f) + 0.1963495f;
                    float3 tang = t_p * cos(ang) + b_p * sin(ang);
                    float3 dj = normalize(tang * 0.90f + gn * 0.435f);
                    HitInfo jh;
                    if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o_j, dj, 1e-5f, joint_r, jh, false, MASK_ALL_VISIBLE)) {
                        float3 hn;
                        uint hoid = resolve_hit_oid_and_normal(jh, verts, tri_indices, tri_mats, instances, hn);
                        if (hoid != sp.obj_id) {
                            float w = max(1.0f - jh.t / joint_r, 0.0f);
                            j_max = max(j_max, w * w);
                        }
                    }
                }
                joint_prox = j_max;
            }

            probe_cache.valid = true;
            probe_cache.obj_id = sp.obj_id;
            probe_cache.pos = sp.pos;
            probe_cache.gn = gn;
            probe_cache.beveled_n = sn;
            probe_cache.ray_convexity = ray_convexity;
            probe_cache.concavity = concavity_val;
            probe_cache.joint_prox = joint_prox;
        }

        // Phase 2 Irregular Jagged Bare-Aluminum Edge Damage (Non-Uniform Organic Chips + Untouched Dark Spans)
        if (edge_wear > 1e-4f && ray_convexity > 0.14f) {
            float exposure = clamp(1.0f - 2.4f * concavity_val, 0.0f, 1.0f)
                           * clamp(1.0f - 2.0f * joint_prox, 0.0f, 1.0f);
            if (exposure > 0.03f) {
                float macro_conv = ray_convexity * exposure;
                if (macro_conv > 0.12f) {
                    float blen = length(wear_bias);
                    float dir_w = 1.0f;
                    if (blen > 1e-4f) {
                        float align = clamp(dot(sn, wear_bias / blen) * 0.5f + 0.5f, 0.0f, 1.0f);
                        float str = clamp(blen, 0.0f, 1.0f);
                        dir_w = (1.0f - 0.36f * str) + (0.52f * str) * pow(align, 1.25f);
                    }
                    // 3-octave jagged paint-chip breakup: 26 mm untouched/worn pockets + 6 mm nicks + 0.5 mm jagged flake edges
                    float n_pocket = fbm3_s(sp.pos * 38.0f, 2, 0x1F83D9ABu);
                    float n_nick = fbm3_s(sp.pos * 170.0f, 3, 0x3C6EF372u);
                    float n_jagged = fbm3_s(sp.pos * 1850.0f, 2, 0xBB67AE85u);
                    float breakup = n_pocket * 0.32f + n_nick * 0.42f + n_jagged * 0.26f;
                    float score = macro_conv * dir_w * (0.48f + 0.56f * edge_wear) + (breakup - 0.54f) * 0.92f;
                    if (is_metal_sub) {
                        if (score > 0.50f) {
                            float t = clamp((score - 0.50f) / 0.038f, 0.0f, 1.0f);
                            chip_mask = t * t * (3.0f - 2.0f * t);
                            float rim = 4.0f * chip_mask * (1.0f - chip_mask);
                            float3 alloy = wear_col;
                            if (max(max(alloy.x, alloy.y), alloy.z) < 0.60f) alloy = max(alloy, float3(0.65f));
                            sp.base_color = mix(sp.base_color * (1.0f - 0.28f * rim), alloy, chip_mask);
                            if (chip_mask > 0.08f) sp.metalness = (chip_mask >= 0.5f) ? 0.98f : 0.95f;
                            sp.roughness += (wear_rough - sp.roughness) * chip_mask;
                            sp.micro_ao *= 1.0f - 0.18f * rim;
                        }
                    } else if (score > 0.50f) {
                        float t = clamp((score - 0.50f) / 0.14f, 0.0f, 1.0f);
                        float sc = t * t * (3.0f - 2.0f * t) * 0.55f;
                        float3 chalk = clamp(sp.base_color + float3(0.032f), 0.0f, 0.30f);
                        sp.base_color = mix(sp.base_color, chalk, sc);
                        sp.metalness = 0.0f;
                        sp.roughness = min(sp.roughness + 0.11f * sc, 0.90f);
                    }
                }
            }
        }

        if (cavity_dirt > 1e-4f && concavity_val > 0.04f) {
            float cav = clamp(concavity_val * cavity_dirt, 0.0f, 0.85f);
            sp.baked_ao *= 1.0f - 0.45f * cav;
            sp.micro_ao *= 1.0f - 0.20f * cav;
            sp.base_color *= 1.0f - 0.28f * cav;
            sp.roughness = min(sp.roughness + 0.22f * cav, 0.95f);
        }

        if (joint_grime > 1e-4f && joint_prox > 0.03f) {
            float n_g = 0.72f + 0.28f * fbm3_s(sp.pos * 880.0f, 2, 0x510E527Fu);
            float grime = clamp(joint_prox * joint_grime * n_g, 0.0f, 0.88f);
            sp.base_color = mix(sp.base_color, float3(0.010f, 0.009f, 0.009f), 0.58f * grime);
            sp.metalness *= 1.0f - 0.72f * grime;
            sp.roughness += (0.66f - sp.roughness) * (0.60f * grime);
            sp.baked_ao *= 1.0f - 0.52f * grime;
            sp.micro_ao *= 1.0f - 0.34f * grime;
        }
    }

    // 2. OBB Multi-Channel Decal Compositor (Silkscreen & FoilSticker with curled-lip relief, peel & scuff)
    if (bounce <= 1u && num_decals > 0u) {
        for (uint di = 0u; di < num_decals; ++di) {
            GpuDecal dc = decals[di];
            int bind_oid = int(floor(dc.params1.w + 0.5f));
            if (bind_oid >= 0 && uint(bind_oid) != sp.obj_id) continue;
            int tex_id = int(floor(dc.params1.z + 0.5f));
            if (tex_id < 0) continue;

            float3 an = dc.normal_op.xyz;
            float facing = dot(gn, an);
            if (facing <= 0.15f) continue;
            float face_fade = clamp((facing - 0.15f) * 4.0f, 0.0f, 1.0f);

            float3 rel = sp.pos - dc.origin_sx.xyz;
            float dz = abs(dot(rel, an));
            float half_d = dc.up_halfd.w;
            if (dz > half_d) continue;
            float z_fade = clamp((half_d - dz) / max(half_d * 0.18f, 1e-5f), 0.0f, 1.0f);

            float sx = max(dc.origin_sx.w, 1e-5f);
            float sy = max(dc.right_sy.w, 1e-5f);
            float3 ar = dc.right_sy.xyz;
            float3 au = dc.up_halfd.xyz;
            float u = 0.5f + dot(rel, ar) / sx;
            float v = 0.5f - dot(rel, au) / sy;
            float op = dc.normal_op.w;
            float thick = dc.params0.x;
            float crinkle = dc.params0.y;
            float peel = dc.params0.z;
            float scuff = dc.params0.w;
            float d_rough = dc.params1.x;
            bool is_foil = (dc.params1.y > 0.5f);

            if (!is_foil) {
                if (u < 0.0f || u > 1.0f || v < 0.0f || v > 1.0f) continue;
                float4 samp = sample_tex_clamped_alpha(tex_id, float2(u, v), tex_descs, tex_pixels);
                float a = samp.w * op * face_fade * z_fade * (1.0f - 0.85f * chip_mask);
                if (scuff > 1e-3f && a > 1e-4f) {
                    float ns = fbm3_s(sp.pos * 460.0f, 3, 0x5BE0CD19u);
                    float rub = clamp((ns - (0.76f - 0.22f * scuff)) * 4.5f, 0.0f, 0.88f);
                    a *= 1.0f - rub;
                }
                if (a > 1e-4f) {
                    decal_cover = max(decal_cover, a);
                    sp.base_color = mix(sp.base_color, samp.xyz, a);
                    sp.metalness *= 1.0f - 0.92f * a;
                    sp.roughness += (d_rough - sp.roughness) * (0.85f * a);
                }
            } else {
                float pad_u = min(0.00045f / sx, 0.12f);
                float pad_v = min(0.00045f / sy, 0.12f);
                if (u < -pad_u || u > 1.0f + pad_u || v < -pad_v || v > 1.0f + pad_v) continue;
                float4 samp = sample_tex_clamped_alpha(tex_id, float2(u, v), tex_descs, tex_pixels);
                if (bounce == 0u) {
                    float du_ao = min(0.00036f / sx, 0.10f);
                    float dv_ao = min(0.00036f / sy, 0.10f);
                    float a_ring = 0.25f * (
                        sample_alpha_clamped(tex_id, float2(u + du_ao, v), tex_descs, tex_pixels)
                      + sample_alpha_clamped(tex_id, float2(u - du_ao, v), tex_descs, tex_pixels)
                      + sample_alpha_clamped(tex_id, float2(u, v + dv_ao), tex_descs, tex_pixels)
                      + sample_alpha_clamped(tex_id, float2(u, v - dv_ao), tex_descs, tex_pixels)
                    );
                    if (samp.w < 0.55f && a_ring > 0.04f) {
                        float undercut = clamp((1.0f - samp.w) * a_ring * 2.1f * face_fade * z_fade, 0.0f, 0.78f);
                        sp.baked_ao *= 1.0f - 0.55f * undercut;
                        sp.micro_ao *= 1.0f - 0.46f * undercut;
                        sp.base_color *= 1.0f - 0.25f * undercut;
                    }
                }
                float a = samp.w * op * face_fade * z_fade;
                if (a > 1e-4f) {
                    float du_l = min(0.00024f / sx, 0.08f);
                    float dv_l = min(0.00024f / sy, 0.08f);
                    float da_dx = (sample_alpha_clamped(tex_id, float2(u + du_l, v), tex_descs, tex_pixels)
                                 - sample_alpha_clamped(tex_id, float2(u - du_l, v), tex_descs, tex_pixels)) / max(2.0f * du_l * sx, 1e-5f);
                    float da_dy = -(sample_alpha_clamped(tex_id, float2(u, v + dv_l), tex_descs, tex_pixels)
                                  - sample_alpha_clamped(tex_id, float2(u, v - dv_l), tex_descs, tex_pixels)) / max(2.0f * dv_l * sy, 1e-5f);
                    float3 grad_in = ar * da_dx + au * da_dy;

                    float peel_mask = 0.0f;
                    float corner_scuff = 0.0f;
                    if (peel > 1e-3f || scuff > 1e-3f) {
                        float r_p = 0.00042f + 0.00055f * max(peel, scuff);
                        float du_p = min(r_p / sx, 0.18f);
                        float dv_p = min(r_p / sy, 0.18f);
                        float a_er = sample_alpha_clamped(tex_id, float2(u + du_p, v), tex_descs, tex_pixels);
                        a_er = min(a_er, sample_alpha_clamped(tex_id, float2(u - du_p, v), tex_descs, tex_pixels));
                        a_er = min(a_er, sample_alpha_clamped(tex_id, float2(u, v + dv_p), tex_descs, tex_pixels));
                        a_er = min(a_er, sample_alpha_clamped(tex_id, float2(u, v - dv_p), tex_descs, tex_pixels));
                        a_er = min(a_er, sample_alpha_clamped(tex_id, float2(u + 0.72f * du_p, v + 0.72f * dv_p), tex_descs, tex_pixels));
                        a_er = min(a_er, sample_alpha_clamped(tex_id, float2(u - 0.72f * du_p, v + 0.72f * dv_p), tex_descs, tex_pixels));
                        a_er = min(a_er, sample_alpha_clamped(tex_id, float2(u + 0.72f * du_p, v - 0.72f * dv_p), tex_descs, tex_pixels));
                        a_er = min(a_er, sample_alpha_clamped(tex_id, float2(u - 0.72f * du_p, v - 0.72f * dv_p), tex_descs, tex_pixels));
                        float rim_band = clamp(samp.w - a_er, 0.0f, 1.0f);
                        float uxc = clamp(abs(2.0f * u - 1.0f), 0.0f, 1.0f);
                        float vyc = clamp(abs(2.0f * v - 1.0f), 0.0f, 1.0f);
                        float corner_w = clamp(uxc * uxc * vyc * vyc, 0.0f, 1.0f);
                        float edge_zone = clamp(rim_band + 0.75f * corner_w, 0.0f, 1.0f);
                        if (edge_zone > 0.04f) {
                            float n_p = 0.68f * fbm3_s(sp.pos * 260.0f, 3, 0xA54FF53Au) + 0.32f * fbm3_s(sp.pos * 1450.0f, 2, 0x3C6EF372u);
                            if (peel > 1e-3f && rim_band > 0.04f) {
                                float ps = rim_band * (0.48f + 0.75f * peel) + (n_p - 0.54f) * 0.72f;
                                if (ps > 0.38f) {
                                    float pt = clamp((ps - 0.38f) / 0.06f, 0.0f, 1.0f);
                                    peel_mask = pt * pt * (3.0f - 2.0f * pt);
                                }
                            }
                            if (scuff > 1e-3f) {
                                float n_s = 0.60f * fbm3_s(sp.pos * 340.0f, 3, 0x5BE0CD19u) + 0.40f * fbm3_s(sp.pos * 1850.0f, 2, 0x1F83D9ABu);
                                float ss = edge_zone * (0.44f + 0.72f * scuff) + (n_s - 0.56f) * 0.70f;
                                if (ss > 0.42f) {
                                    float st = clamp((ss - 0.42f) / 0.08f, 0.0f, 1.0f);
                                    corner_scuff = st * st * (3.0f - 2.0f * st);
                                }
                            }
                        }
                    }
                    if (corner_scuff > 0.10f) {
                        float bite = clamp((corner_scuff - 0.32f) * 1.45f, 0.0f, 0.92f);
                        a *= 1.0f - bite;
                    }
                    if (a <= 1e-4f) continue;

                    foil_cover = max(foil_cover, a);
                    decal_cover = max(decal_cover, a);
                    float3 col = samp.xyz;
                    if (peel_mask > 1e-3f) {
                        col = mix(col, float3(0.70f, 0.72f, 0.75f), peel_mask * 0.78f);
                    }
                    if (corner_scuff > 1e-3f) {
                        col = mix(col, float3(0.72f, 0.74f, 0.77f), corner_scuff * 0.58f);
                    }
                    // Directional diagonal surface abrasion across foil laminate (Ref 2 CAUTION sticker wear)
                    float face_scuff = 0.0f;
                    if (scuff > 1e-3f) {
                        float3 diag_p = float3(
                            (sp.pos.x * 0.76f + sp.pos.y * 0.65f) * 820.0f,
                            (-sp.pos.x * 0.65f + sp.pos.y * 0.76f) * 145.0f,
                            sp.pos.z * 260.0f
                        );
                        float n_ab = fbm3_s(diag_p, 2, 0xA5A55A5Au);
                        float n_patch = fbm3_s(sp.pos * 135.0f, 2, 0x3C6EF372u);
                        face_scuff = clamp((n_ab - 0.56f) * 3.8f, 0.0f, 1.0f) * clamp((n_patch - 0.36f) * 2.4f, 0.0f, 1.0f) * scuff;
                        if (face_scuff > 1e-3f) {
                            col = mix(col, float3(0.74f, 0.76f, 0.79f), face_scuff * 0.52f);
                        }
                    }
                    sp.base_color = mix(sp.base_color, col, a);
                    float f_metal = mix(0.22f, 0.90f, max(peel_mask, max(corner_scuff * 0.72f, face_scuff * 0.80f)));
                    sp.metalness += (f_metal - sp.metalness) * a;
                    float f_rough = mix(d_rough, 0.14f, peel_mask * 0.65f);
                    f_rough = min(f_rough + corner_scuff * 0.15f + face_scuff * 0.12f, 0.55f);
                    sp.roughness += (f_rough - sp.roughness) * a;
                    float coat_w_d = mix(0.92f, 0.22f, max(peel_mask * 0.7f, max(corner_scuff * 0.6f, face_scuff * 0.5f)));
                    sp.coat_w = max(sp.coat_w, coat_w_d * a);
                    sp.coat_r = mix(sp.coat_r, 0.068f, a);
                    sp.coat_darkening = mix(sp.coat_darkening, 0.85f, a);

                    float lip_scale = max(thick, 0.00008f) * (1.25f + 2.4f * peel_mask);
                    float3 g_tot = -grad_in * (lip_scale * a);
                    if (crinkle > 1e-4f) {
                        float4 cg = eval_procedural_grain_gpu(3, sp.pos, 320.0f, crinkle * 0.000085f);
                        g_tot += cg.yzw * a;
                    }
                    float3 g_tan = g_tot - sn * dot(g_tot, sn);
                    float gm = length(g_tan);
                    if (gm > 0.55f) g_tan *= 0.55f / gm;
                    sn = normalize(sn - g_tan);
                }
            }
        }
    }

    // 3. Physically based Nyquist-filtered C2 micro-relief grain + analytical Toksvig/LEAN roughness
    if (bounce == 0u && grain_kind != 0 && abs(bump_amp) > 1e-8f) {
        float damp = clamp((1.0f - 0.82f * chip_mask) * (1.0f - 0.88f * foil_cover) * (1.0f - 0.22f * decal_cover), 0.08f, 1.0f);
        float ndv_g = max(abs(dot(gn, -ray_d)), 0.14f);
        float eff_px = px_footprint / sqrt(ndv_g);
        float unres_var = 0.0f;
        float4 gr = eval_pbr_micro_grain_gpu(grain_kind, sp.pos, grain_scale, bump_amp * damp, eff_px, unres_var);
        float3 gt = gr.yzw - sn * dot(gr.yzw, sn);
        float gm = length(gt);
        // Smooth rational slope compression (~12 deg soft ceiling): crisp tactile finish, zero dark bump craters
        float gm_soft = gm / (1.0f + gm * 4.8f);
        if (gm > 1e-6f) gt *= (gm_soft / gm);
        sn = normalize(sn - gt);
        float tok = clamp(gm_soft * gm_soft * 0.24f + unres_var, 0.0f, 0.14f);
        sp.roughness = clamp(sqrt(sp.roughness * sp.roughness + tok), 0.02f, 1.0f);
    }

    // 4. Two-scale mottled handling oils & matte grime smudges (coupled roughness + subtle tonal oil darkening)
    if (smudge_r > 1e-4f) {
        float sc_sm = max(smudge_s, 1.0f);
        float n_broad = fbm3_s(sp.pos * sc_sm, 3, 0x9E3779B9u);
        float n_oil = fbm3_s(sp.pos * (sc_sm * 2.35f) + float3(7.1f, -4.3f, 2.9f), 2, 0x243F6A88u);
        float mottle = (n_broad * 0.65f + n_oil * 0.35f - 0.5f) * 2.0f;
        float w_sm = (1.0f - 0.78f * foil_cover) * (1.0f - 0.75f * chip_mask);
        // Smooth finger-oil patches (mottle < 0) slightly darken & polish; dry rubbed patches (mottle > 0) lift roughness
        float delta_r = mottle * smudge_r * 1.25f * w_sm;
        sp.roughness = clamp(sp.roughness + delta_r, 0.02f, 1.0f);
        float oil_dark = clamp(-mottle, 0.0f, 1.0f) * min(smudge_r * 1.4f, 0.24f) * w_sm;
        float dry_lift = clamp(mottle, 0.0f, 1.0f) * min(smudge_r * 0.35f, 0.06f) * w_sm;
        sp.base_color = sp.base_color * (1.0f - oil_dark) + float3(0.0045f, 0.0044f, 0.0042f) * dry_lift;
    }

    // 5. Merillou 3-layer crisp handling micro-scratches across housing AND foil decals (uses clean macro normal `gn`)
    if (bounce == 0u && scratches > 1e-4f) {
        float4 sc = eval_micro_scratches_gpu(sp.pos, gn, scratches, scratch_depth);
        if (sc.x > 1e-3f) {
            float3 gt = sc.yzw - sn * dot(sc.yzw, sn);
            float gm = length(gt);
            if (gm > 0.55f) gt *= 0.55f / gm;
            if (foil_cover > 0.35f) {
                // Scratches cutting through printed foil sticker ink expose bright metallic aluminum backing
                float sc_f = sc.x * foil_cover * 0.85f;
                sn = normalize(sn - gt * 0.55f);
                sp.base_color = mix(sp.base_color, float3(0.76f, 0.78f, 0.81f), 0.68f * sc_f);
                sp.metalness = max(sp.metalness, 0.92f * sc_f);
                sp.roughness = mix(sp.roughness, 0.16f, 0.65f * sc_f);
            } else {
                float sc_eff = sc.x * (1.0f - 0.85f * foil_cover);
                sn = normalize(sn - gt * (1.0f - 0.85f * foil_cover));
                if (is_metal_sub) {
                    float3 sc_col = max(wear_col, float3(0.58f)) * 0.52f;
                    sp.base_color = mix(sp.base_color, sc_col, 0.38f * sc_eff);
                    sp.metalness = max(sp.metalness, 0.88f * sc_eff);
                    sp.roughness = mix(sp.roughness, max(wear_rough, 0.15f), 0.75f * sc_eff);
                } else {
                    sp.base_color = mix(sp.base_color, clamp(sp.base_color + float3(0.022f), 0.0f, 0.30f), 0.34f * sc_eff);
                    sp.roughness = min(sp.roughness + 0.09f * sc_eff, 0.92f);
                }
            }
        }
    }

    // 6. Hsu-Wong sheltered-only upward-facing dust (accumulates in crevices/joints, zero washout on open flats)
    if (dust_w > 1e-4f && foil_cover < 0.85f) {
        float up = clamp((sn.z - 0.30f) / 0.70f, 0.0f, 1.0f);
        float shelter = clamp((1.0f - sp.baked_ao) * 0.80f + 1.25f * concavity_val + 0.90f * joint_prox, 0.0f, 1.15f);
        float n_d = fbm3_s(sp.pos * 180.0f, 2, 0x7F4A7C15u);
        float dm = clamp(up * shelter * dust_w * (0.35f + 0.85f * n_d * n_d) * (1.0f - 0.85f * foil_cover) * (1.0f - 0.80f * chip_mask), 0.0f, 0.62f);
        if (dm > 0.02f) {
            sp.base_color = mix(sp.base_color, dust_col, 0.62f * dm);
            sp.metalness *= 1.0f - 0.82f * dm;
            sp.roughness += (0.88f - sp.roughness) * (0.72f * dm);
            dust_sheen = dm;
        }
    }
    if (dust_sheen > 0.02f) {
        sp.fuzz_w = max(sp.fuzz_w, 0.35f * dust_sheen);
        sp.fuzz_col = mix(sp.fuzz_col, dust_col * 1.4f, dust_sheen);
        sp.fuzz_r = max(sp.fuzz_r, 0.65f);
    }

    sp.n = sn;
    kiln_align(sp, ray_d);
    if (sp.roughness != rough_in) { // kiln patch k162: the shape of the highlight stays, a material graph can have set it
        float a_base = max(sp.roughness * sp.roughness, 0.004f), shape = sqrt(sp.alpha_x / sp.alpha_y);
        sp.alpha_x = max(a_base * shape, 0.002f);
        sp.alpha_y = max(a_base / shape, 0.002f);
    }
}

inline float fresnel_schlick_s(float cos_t, float f0) {
    float om = clamp(1.0f - cos_t, 0.0f, 1.0f);
    float om2 = om * om;
    return f0 + (1.0f - f0) * (om2 * om2 * om);
}

inline float ggx_d_iso(float3 n, float3 h, float a) {
    float ndh = max(dot(n, h), 0.0f);
    float3 c = cross(n, h);
    float sin2 = dot(c, c);
    float a2 = a * a;
    float d = sin2 + ndh * ndh * a2;
    return a2 / max(PI * d * d, 1e-18f);
}

inline float ggx_lambda_iso(float cos_t, float a) {
    float c = max(abs(cos_t), 1e-6f);
    float tan2 = max(1.0f - c * c, 0.0f) / (c * c);
    return 0.5f * (sqrt(1.0f + a * a * tan2) - 1.0f);
}

inline float ggx_g1_iso(float cos_t, float a) {
    return 1.0f / (1.0f + ggx_lambda_iso(cos_t, a));
}

inline float ggx_g2_iso(float cos_o, float cos_i, float a) {
    return 1.0f / (1.0f + ggx_lambda_iso(cos_o, a) + ggx_lambda_iso(cos_i, a));
}

inline float ggx_d_aniso(Surface sp, float3 h) {
    float ndh = dot(sp.n, h);
    if (ndh <= 0.0f) return 0.0f;
    if (abs(sp.alpha_x - sp.alpha_y) <= 1e-4f) {
        return ggx_d_iso(sp.n, h, sp.alpha_x);
    }
    float hx = dot(h, sp.tangent) / max(sp.alpha_x, 0.002f);
    float hy = dot(h, sp.bitangent) / max(sp.alpha_y, 0.002f);
    float d = hx * hx + hy * hy + ndh * ndh;
    return 1.0f / max(PI * sp.alpha_x * sp.alpha_y * d * d, 1e-18f);
}

inline float ggx_lambda_aniso(Surface sp, float3 v) {
    float ndv = abs(dot(sp.n, v));
    if (ndv <= 1e-6f) return 0.0f;
    if (abs(sp.alpha_x - sp.alpha_y) <= 1e-4f) {
        return ggx_lambda_iso(ndv, sp.alpha_x);
    }
    float vx = dot(v, sp.tangent) * sp.alpha_x;
    float vy = dot(v, sp.bitangent) * sp.alpha_y;
    return 0.5f * (sqrt(1.0f + (vx * vx + vy * vy) / (ndv * ndv)) - 1.0f);
}

inline float ggx_vis_aniso(Surface sp, float3 wo, float3 wi, float ndv, float ndl) {
    if (abs(sp.alpha_x - sp.alpha_y) <= 1e-4f) {
        // kiln patch k103: height-correlated Smith itself, as in Cycles and EEVEE. The linear approximation that stood here
        // (Hammon 2017) took 13 to 20 % of the light from a metal's rim at roughness 0.2 to 0.4.
        float a2 = sp.alpha_x * sp.alpha_x;
        return 0.5f / max(ndl * sqrt(ndv * ndv * (1.0f - a2) + a2) + ndv * sqrt(ndl * ndl * (1.0f - a2) + a2), 1e-5f);
    }
    float g2 = 1.0f / (1.0f + ggx_lambda_aniso(sp, wo) + ggx_lambda_aniso(sp, wi));
    return g2 / max(4.0f * ndv * ndl, 1e-5f);
}

inline float gpu_trans_pick_prob(Surface sp, float ndv) {
    if (sp.trans_w <= 1e-4f || sp.metalness >= 0.9999f) return 0.0f;
    bool thin_walled = (sp.material_flags & 4u) != 0u;
    float eta_i = (sp.front || thin_walled) ? 1.0f : max(sp.ior, 1.01f);
    float eta_t = (sp.front || thin_walled) ? max(sp.ior, 1.01f) : 1.0f;
    float fr = fresnel_dielectric_gpu(ndv, eta_i, eta_t);
    return clamp((1.0f - sp.metalness) * (1.0f - fr) * sp.trans_w, 0.0f, 0.98f);
}

inline bool eval_rough_transmission_gpu(Surface sp, float3 wo, float3 wi,
                                        thread float3& out_f, thread float& out_pdf) {
    out_f = float3(0.0f);
    out_pdf = 0.0f;
    if (sp.trans_w <= 1e-4f || sp.metalness >= 0.9999f || sp.roughness < 0.04f) return false;
    float ndv = dot(sp.n, wo);
    float ndl = dot(sp.n, wi);
    if (ndv <= 1e-5f || ndl >= -1e-5f) return false;
    float p_trans = gpu_trans_pick_prob(sp, ndv);
    if (p_trans <= 1e-4f) return false;
    float coat_atten = kiln_glass_keep(sp, wo, ndv);
    float3 tint = (sp.transmission_depth > 0.0f) ? float3(1.0f) : sp.trans_col;
    float3 scale = tint * (coat_atten * (1.0f - sp.metalness) * sp.trans_w);
    float a = sp.roughness * sp.roughness;
    float abs_ndl = -ndl;
    bool thin_walled = (sp.material_flags & 4u) != 0u;
    if (thin_walled) {
        float3 wi_up = wi - sp.n * (2.0f * ndl);
        float3 h_raw = wo + wi_up;
        float h_len = length(h_raw);
        if (h_len <= 1e-7f) return false;
        float3 h = h_raw / h_len;
        float ndh = dot(sp.n, h);
        float cos_oh = dot(wo, h);
        if (ndh <= 0.0f || cos_oh <= 1e-6f) return false;
        float D = ggx_d_iso(sp.n, h, a);
        float fr = fresnel_dielectric_gpu(cos_oh, 1.0f, max(sp.ior, 1.01f));
        out_f = scale * ((1.0f - fr) * D * ggx_g2_iso(ndv, abs_ndl, a) / max(4.0f * ndv * abs_ndl, 1e-7f));
        out_pdf = p_trans * ggx_g1_iso(ndv, a) * D / max(4.0f * ndv, 1e-7f);
        return true;
    }
    float eta_i = sp.front ? 1.0f : max(sp.ior, 1.01f);
    float eta_t = sp.front ? max(sp.ior, 1.01f) : 1.0f;
    float eta = eta_i / eta_t;
    float3 h_raw = -(wo * eta_i + wi * eta_t);
    float h_len = length(h_raw);
    if (h_len <= 1e-7f) return false;
    float3 h = h_raw / h_len;
    if (dot(sp.n, h) < 0.0f) h = -h;
    float cos_oh = dot(wo, h);
    float cos_ih = dot(wi, h);
    if (cos_oh <= 1e-6f || cos_ih >= -1e-6f) return false;
    float denom = eta * cos_oh + cos_ih;
    if (abs(denom) < 1e-6f) return false;
    float D = ggx_d_iso(sp.n, h, a);
    float jacobian = -cos_ih / (denom * denom);
    float fr = fresnel_dielectric_gpu(cos_oh, eta_i, eta_t);
    out_f = scale * ((1.0f - fr) * D * ggx_g2_iso(ndv, abs_ndl, a) * cos_oh * jacobian / max(ndv * abs_ndl, 1e-7f));
    out_pdf = p_trans * ggx_g1_iso(ndv, a) * D * cos_oh * jacobian / max(ndv, 1e-7f);
    return true;
}

inline float3 kiln_coat_normal(Surface sp) {
    float3 cn = sp.n;
#ifdef KILN_COAT_N
    if (dot(sp.coat_n, sp.coat_n) > 0.0f) cn = sp.coat_n;
#endif
    return cn;
}
// kiln patch m16: what the clear coat leaves for the layers under it: all but its reflectance as seen from `wo`, as Cycles and
// EEVEE do. Weighed by each light's own Fresnel term, coated rims gave back up to a tenth more light than came in.
inline float kiln_coat_keep(Surface sp, float3 wo) {
    if (sp.coat_w <= 1e-3f) return 1.0f;
    return 1.0f - sp.coat_w * kiln_reflectance(float3(kiln_coat_f0(sp)), sp.coat_r, clamp(dot(kiln_coat_normal(sp), wo), 0.01f, 1.0f)).x;
}

// ── kiln patch k87: hair shading ──
#ifdef KILN_RICH
// Principled Hair BSDF (Chiang et al. 2016) as in Blender, "Direct coloring", IOR 1.55, offset 2 degrees, no coat.
// Adapted from Cycles, kernel/closure/bsdf_principled_hair_chiang.h, Copyright 2018-2024 Blender Foundation, Apache-2.0,
// itself based on pbrt-v3, Copyright (c) 1998-2015 Matt Pharr, Greg Humphreys, and Wenzel Jakob, BSD-2-Clause (texts in
// LICENSES). Angles are measured from the plane across the hair.
struct KilnHair {
    float3 x, y, z;      // along the hair; the frame around it
    float sin_o, cos_o, phi_o;
    float gamma_o, gamma_t;
    float v, s;          // longitudinal variance, azimuthal logistic scale
    float3 ap0, ap1, ap2, ap3;
    float4 e;            // share of the energy per lobe: R, TT, TRT, the rest
};

// How far a new ray starts from a hair: hairs are thinner than the usual 0.2 mm, which would skip the ones next to it.
inline float kiln_hair_step(float3 p) { return max(1e-5f, 1e-6f * max(max(abs(p.x), abs(p.y)), abs(p.z))); }

inline float kiln_cos_of(float s) { return sqrt(max(1.0f - s * s, 0.0f)); }

inline float kiln_bessel_i0(float x) { // series for small arguments, only used below 10
    float x2 = x * x, term = 1.0f, sum = 1.0f;
    for (int i = 1; i < 12; ++i) { term *= x2 / float(4 * i * i); sum += term; }
    return sum;
}

inline float kiln_hair_mp(float si, float ci, float so, float co, float v) {
    float iv = 1.0f / v, c = ci * co * iv, s = si * so * iv;
    float r;
    if (v <= 0.1f) {
        float li0 = (c > 12.0f) ? c + 0.5f * (1.0f / (8.0f * c) - 1.8378770664f - log(c)) : log(kiln_bessel_i0(c));
        r = exp(li0 - s - iv + 0.69314718f + log(0.5f * iv));
    } else {
        float sh = 0.5f * (exp(iv) - exp(-iv));
        r = exp(-s) * kiln_bessel_i0(c) / (sh * 2.0f * v);
    }
    return r;
}

inline float kiln_logistic_cdf(float x, float s) { return 1.0f / (1.0f + exp(-x / s)); }

inline float kiln_hair_np(float phi, float p, thread const KilnHair& h) {
    float d = phi - (2.0f * p * h.gamma_t - 2.0f * h.gamma_o + p * PI);
    d -= TAU * floor((d + PI) * (1.0f / TAU));
    float e = exp(-abs(d) / h.s);
    return e / (h.s * (1.0f + e) * (1.0f + e) * (1.0f - 2.0f * kiln_logistic_cdf(-PI, h.s)));
}

// Where a shadow ray from a hair starts: shadow rays begin 0.1 mm after their origin, so that much earlier.
inline float3 kiln_hair_shadow_o(Surface sp, float3 wi) {
    float e = kiln_hair_step(sp.pos);
    return sp.pos + sp.geom_n * (dot(sp.geom_n, wi) >= 0.0f ? e : -e) - wi * (1e-4f - e);
}

inline KilnHair kiln_hair_setup(Surface sp, float3 wo) {
    KilnHair h;
    h.x = sp.hair_t;
    h.y = cross(h.x, wo);
    float yl = length(h.y);
    if (yl > 1e-5f) { h.y /= yl; h.z = cross(h.x, h.y); }
    else make_onb(h.x, h.y, h.z);
    h.sin_o = clamp(dot(wo, h.x), -1.0f, 1.0f);
    h.cos_o = kiln_cos_of(h.sin_o);
    h.phi_o = atan2(dot(wo, h.z), dot(wo, h.y));
    float off = clamp(sp.hair_x, -0.999f, 0.999f);
    float r = clamp(sp.roughness, 0.03f, 1.0f);
    float r2 = r * r, r4 = r2 * r2, r16 = r4 * r4 * r4 * r4;
    h.v = 0.726f * r + 0.812f * r2 + 3.7f * (r16 * r4);
    h.v *= h.v;
    h.s = (0.265f * r + 1.194f * r2 + 5.372f * (r16 * r4 * r2)) * 0.626657069f;
    h.v = max(h.v, sp.hair_b); // bsdf_hair_chiang_blur
    h.s = max(h.s, sp.hair_b);
    const float eta = 1.55f;
    h.gamma_o = asin(off);
    float cos_go = kiln_cos_of(off);
    float cos_t = kiln_cos_of(h.sin_o / eta);
    float sin_gt = clamp(off * h.cos_o / sqrt(max(eta * eta - h.sin_o * h.sin_o, 1e-6f)), -1.0f, 1.0f);
    float cos_gt = kiln_cos_of(sin_gt);
    h.gamma_t = asin(sin_gt);
    float fac = (((((0.245f * r + 5.574f) * r - 10.73f) * r + 2.532f) * r - 0.215f) * r + 5.969f);
    float3 sg = log(clamp(sp.base_color, 1e-4f, 0.9999f)) / fac;
    float3 tr = exp(-sg * sg * (2.0f * cos_gt / max(cos_t, 1e-4f)));
    float f = fresnel_dielectric_gpu(h.cos_o * cos_go, 1.0f, eta);
    h.ap1 = (1.0f - f) * (1.0f - f) * tr;
    h.ap2 = h.ap1 * tr * f;
    h.ap3 = h.ap2 * (tr * f / max(1.0f - tr * f, 1e-4f));
    // kiln patch k167: the material's specular scales the white shine only (1 = Blender's level of 0.5, as without it). Over 1
    // it stops where the hair would give back more than it gets; one number for all colours, so the shine stays white.
    float shine = f * sp.spec_w;
    if (sp.spec_w > 1.0f) {
        float3 rest = h.ap1 + h.ap2 + h.ap3;
        shine = max(f, min(shine, 1.0f - max(rest.x, max(rest.y, rest.z))));
    }
    h.ap0 = float3(shine);
    h.e = float4(luma(h.ap0), luma(h.ap1), luma(h.ap2), luma(h.ap3));
    h.e /= max(h.e.x + h.e.y + h.e.z + h.e.w, 1e-6f);
    return h;
}

// The scales tilt each lobe: sine and cosine of theta + a, a = -2 x, +1 x, +4 x the 2 degree offset.
// Sine and cosine of the angle to the hair, turned by the tilt of its scales (Blender's offset of 2 degrees): by
// twice the offset for reflected light, against it for light through the hair (once) and reflected inside (4 times).
inline float2 kiln_hair_tilt(float s, float c, uint lobe) {
    float sa = (lobe == 0u) ? 0.0697564737f : ((lobe == 1u) ? -0.0348994967f : -0.1391731010f);
    float ca = (lobe == 0u) ? 0.9975640503f : ((lobe == 1u) ? 0.9993908270f : 0.9902680687f);
    return float2(s * ca + c * sa, abs(c * ca - s * sa));
}

// Reflected and transmitted light times cosine for `wi`, and the density of kiln_hair_sample.
inline float3 kiln_hair_eval(thread const KilnHair& h, float3 wi, thread float& pdf) {
    float si = clamp(dot(wi, h.x), -1.0f, 1.0f), ci = kiln_cos_of(si);
    float phi = atan2(dot(wi, h.z), dot(wi, h.y)) - h.phi_o;
    float2 a0 = kiln_hair_tilt(h.sin_o, h.cos_o, 0u), a1 = kiln_hair_tilt(h.sin_o, h.cos_o, 1u), a2 = kiln_hair_tilt(h.sin_o, h.cos_o, 2u);
    float m0 = kiln_hair_mp(si, ci, a0.x, a0.y, h.v) * kiln_hair_np(phi, 0.0f, h);
    float m1 = kiln_hair_mp(si, ci, a1.x, a1.y, 0.25f * h.v) * kiln_hair_np(phi, 1.0f, h);
    float m2 = kiln_hair_mp(si, ci, a2.x, a2.y, 4.0f * h.v) * kiln_hair_np(phi, 2.0f, h);
    float m3 = kiln_hair_mp(si, ci, h.sin_o, h.cos_o, 4.0f * h.v) * (0.5f * INV_PI);
    pdf = h.e.x * m0 + h.e.y * m1 + h.e.z * m2 + h.e.w * m3;
    return h.ap0 * m0 + h.ap1 * m1 + h.ap2 * m2 + h.ap3 * m3;
}

// A direction of the BSDF. `lobe` = 0 reflected, 1 through the hair, 2 and 3 reflected inside.
inline float3 kiln_hair_sample(thread const KilnHair& h, float u0, float2 u, float u3, thread uint& lobe) {
    lobe = (u0 < h.e.x) ? 0u : ((u0 < h.e.x + h.e.y) ? 1u : ((u0 < h.e.x + h.e.y + h.e.z) ? 2u : 3u));
    float2 a = (lobe < 3u) ? kiln_hair_tilt(h.sin_o, h.cos_o, lobe) : float2(h.sin_o, h.cos_o);
    float v = (lobe == 0u) ? h.v : ((lobe == 1u) ? 0.25f * h.v : 4.0f * h.v);
    float rx = max(u.x, 1e-5f);
    float fac = clamp(1.0f + v * log(rx + (1.0f - rx) * exp(-2.0f / v)), -1.0f, 1.0f);
    float si = clamp(-fac * a.x + kiln_cos_of(fac) * cos(TAU * u.y) * a.y, -1.0f, 1.0f);
    float ci = kiln_cos_of(si);
    float phi;
    if (lobe == 3u) {
        phi = h.phi_o + TAU * u3;
    } else {
        float p = float(lobe);
        float lo = kiln_logistic_cdf(-PI, h.s);
        float q = clamp(lo + u3 * (1.0f - 2.0f * lo), 1e-6f, 1.0f - 1e-6f);
        phi = h.phi_o + (2.0f * p * h.gamma_t - 2.0f * h.gamma_o + p * PI) + clamp(-h.s * log(1.0f / q - 1.0f), -PI, PI);
    }
    return normalize(h.x * si + (h.y * cos(phi) + h.z * sin(phi)) * ci);
}
#endif

// kiln patch k103: light that leaves a rough surface after more than one bounce between its facets, scaled as Cycles does
// it for the Principled BSDF ("Multiscatter GGX"; Turquin 2019, "Practical multiple scattering compensation for microfacet
// models"): 1 + Fms * (1 - E) / E with Fms = Favg * Eavg / (1 - Favg * (1 - Eavg)). E is what a white metal sends back
// towards `wo` in one bounce (the table of m09), Eavg its mean over all directions, fitted to an integration (worst .0016).
inline float3 kiln_facet_gain(float3 f_avg, float roughness, float ndv) {
    float r = clamp(roughness, 0.0f, 1.0f);
    float2 ab = kiln_split_sum(r, ndv);
    float e = clamp(ab.x + ab.y, 0.05f, 1.0f);
    float miss_avg = clamp(r * r * (-0.2527f + 2.0683f * r - 1.2255f * r * r), 0.0f, 0.75f);
    return float3(1.0f) + f_avg * ((1.0f - miss_avg) * (1.0f - e) / e) / (float3(1.0f) - f_avg * miss_avg);
}

inline void kiln_eval_principled(Surface sp, float3 wo, float3 wi, thread float3& out_diff, thread float3& out_spec) {
    float ndl = dot(sp.n, wi);
    if (ndl < -1e-5f) {
        out_diff = float3(0.0f);
        out_spec = float3(0.0f);
        float tpdf = 0.0f;
        eval_rough_transmission_gpu(sp, wo, wi, out_spec, tpdf);
        return;
    }
    float ndv = max(dot(sp.n, wo), 0.01f);
    if (ndl <= 0.0f) { out_diff = float3(0.0f); out_spec = float3(0.0f); return; }
    float3 h = normalize(wo + wi);
    float ndh = max(dot(sp.n, h), 0.0f);
    float voh = clamp(dot(wo, h), 0.0f, 1.0f);

    float D = ggx_d_aniso(sp, h);
    float vis = ggx_vis_aniso(sp, wo, wi, ndv, ndl);
    float f0_d = pow((sp.ior - 1.0f) / (sp.ior + 1.0f), 2.0f);
    float om = 1.0f - voh;
    float om5 = om * om * om * om * om;
    // kiln patch k103: the true curve for every dielectric, as Cycles; Schlick is a fifth too dark at 50 degrees
    bool leaving = sp.trans_w > 1e-4f && !sp.front && (sp.material_flags & 4u) == 0u; // from inside glass
    float ior = max(sp.ior, 1.01f);
    float f_diel = fresnel_dielectric_gpu(voh, leaving ? ior : 1.0f, leaving ? 1.0f : ior);
    float3 metal_f = (sp.material_flags & (1u << 13)) ? sp.base_color : mix(sp.base_color, float3(1.0f), om5);
    float3 F = mix(float3(sp.spec_w * f_diel), metal_f, sp.metalness);
    float back = sp.spec_w * f_diel; // what the matte layer does not get
#ifdef KILN_RICH // kiln patch k223
    if (KILN_ALSO(layers, sp.coat_w > 1e-3f)) F = mix(sp.coat_col * back, metal_f * mix(float3(1.0f), sp.coat_col, om5), sp.metalness);
    if (KILN_ALSO(layers, sp.film.x > 1e-3f)) {
        F = kiln_filmed(sp, voh, leaving ? ior : 1.0f, leaving ? 1.0f : ior, F);
        back = mix(back, sp.spec_w * dot(kiln_film(voh, 1.0f, sp.film.z, float3(ior), sp.film.y), float3(1.0f / 3.0f)), sp.film.x);
    }
#endif
    if (sp.roughness > 0.1f) { // kiln patch k103: below that less than 1 % is missing
        float r = (abs(sp.alpha_x - sp.alpha_y) <= 1e-4f) ? sp.roughness : sqrt(sqrt(sp.alpha_x * sp.alpha_y));
        float3 f0 = mix(float3(f0_d), sp.base_color, sp.metalness);
        F *= kiln_facet_gain((sp.material_flags & (1u << 13)) ? f0 : mix(f0, float3(1.0f), 1.0f / 21.0f), r, ndv);
    }
    if (sp.material_flags & (1u << 15)) {
        out_diff = sp.base_color * ((1.0f - sp.metalness) * INV_PI);
        out_spec = sp.specular_color * (sp.metalness * D * vis);
        return;
    }
    float spec_ao = specular_ao_lagarde_gpu(ndv, sp.micro_ao, sp.roughness);
    float3 spec = F * (D * vis * spec_ao);

    float3 coat = float3(0.0f);
    float coat_atten = 1.0f;
    float3 coat_darken = float3(1.0f);
    if (sp.coat_w > 1e-3f) {
        float ca = max(sp.coat_r * sp.coat_r, 0.004f);
        float Dc = ggx_d_iso(sp.n, h, ca);
        float visc = 0.5f / max(ndl * (ndv * (1.0f - ca) + ca) + ndv * (ndl * (1.0f - ca) + ca), 1e-5f);
        float Fc = kiln_coat_f(sp, om5);
#ifdef KILN_COAT_N
        if (dot(sp.coat_n, sp.coat_n) > 0.0f) {
        // the caller multiplies by dot(n, wi)
        float cl = max(dot(sp.coat_n, wi), 0.0f), cv = max(dot(sp.coat_n, wo), 0.01f);
        Dc = ggx_d_iso(sp.coat_n, h, ca) * cl / ndl;
        visc = 0.5f / max(cl * (cv * (1.0f - ca) + ca) + cv * (cl * (1.0f - ca) + ca), 1e-5f);
        }
#endif
        coat = float3(sp.coat_w * Fc * Dc * visc);
        coat_atten = kiln_coat_keep(sp, wo);
        float3 dark_target = clamp(sp.base_color * 0.65f + 0.12f, 0.08f, 1.0f);
        coat_darken = mix(float3(1.0f), dark_target, clamp(sp.coat_w * sp.coat_darkening * (1.0f - sp.metalness), 0.0f, 1.0f));
    }

    float3 sheen = float3(0.0f);
    if (sp.fuzz_w > 1e-3f && (sp.material_flags & (1u << 14))) {
        float sin2 = max(1.0f - ndh * ndh, 1e-6f);
        float sigma2 = sp.fuzz_r * sp.fuzz_r;
        float velvet_d = exp(-ndh * ndh / (sin2 * sigma2)) / (PI * sigma2 * sin2 * sin2);
        float velvet_g = min(1.0f, 2.0f * ndh * min(ndl, ndv) / max(voh, 1e-5f));
        sheen = sp.fuzz_col * (sp.fuzz_w * velvet_d * velvet_g / max(4.0f * ndl * ndv, 1e-6f));
#ifdef KILN_RICH // kiln patch k223
    } else if (KILN_ALSO(layers, sp.fuzz_w > 1e-3f)) {
        sheen = sp.fuzz_col * (sp.fuzz_w * kiln_sheen_eval(sp.n, wo, wi, sp.fuzz_r));
        float keep = kiln_fuzz_keep(sp, wo);
        coat_atten *= keep;
        coat *= keep;
#endif
    } else if (sp.fuzz_w > 1e-3f) {
        float rim = (1.0f - ndv) * (1.0f - ndv);
        sheen = sp.fuzz_col * (sp.fuzz_w * (0.30f + 0.70f * rim) * INV_PI * 0.85f);
    }

    // kiln patch k35: Principled layering (Blender EEVEE/Cycles): the metallic lobe takes `metalness` of the weight and the
    // lower layers keep (1 - metalness); the diffuse is then attenuated by the DIELECTRIC reflectance only. `1 - F` with
    // the metal-tinted F tinted partial metals' diffuse with the complement of the base colour (brass -> teal).
    float kd = (1.0f - back) * (1.0f - sp.metalness) * (1.0f - sp.trans_w) * (1.0f - sp.sss_w); // kiln patch k83
    float3 mb_ao = multi_bounce_ao_gpu(sp.base_color, sp.micro_ao);
    float3 diff = sp.base_color * (kd * INV_PI) * mb_ao;
#ifdef KILN_RICH // kiln patch k223
    if (KILN_ALSO(layers, sp.matte_r > 1e-5f)) diff = kiln_matte(sp.base_color, sp.matte_r, ndv, ndl, dot(wi, wo)) * kd * mb_ao;
#endif
    out_diff = diff * coat_atten * coat_darken + sheen;
    out_spec = spec * coat_atten + coat;
}

// kiln patch k82: light through thin surfaces (leaves, paper, cloth): Blender's Mix Shader of Principled and Translucent
// BSDF. The translucent part is a white-noise diffuser on the far side: colour / pi, cosine-sampled about -N.
inline void eval_bsdf_pbr_split(Surface sp, float3 wo, float3 wi, thread float3& out_diff, thread float3& out_spec) {
#ifdef KILN_RICH // kiln patch k87: the callers multiply by |cos|, the hair BSDF has its cosine inside
    if (KILN_ALSO(hair, sp.hair > 0.0f)) {
        float pdf = 0.0f;
        KilnHair h = kiln_hair_setup(sp, wo);
        out_diff = kiln_hair_eval(h, wi, pdf) / max(abs(dot(sp.n, wi)), 1e-5f);
        out_spec = float3(0.0f);
        return;
    }
#endif
    kiln_eval_principled(sp, wo, wi, out_diff, out_spec);
    if (sp.transl_w > 0.0f) {
        out_diff *= 1.0f - sp.transl_w;
        out_spec *= 1.0f - sp.transl_w;
        if (dot(sp.n, wi) < -1e-5f) out_diff += sp.transl_col * (sp.transl_w * INV_PI);
    }
}

inline float3 eval_bsdf_pbr(Surface sp, float3 wo, float3 wi) {
    float3 d, s;
    eval_bsdf_pbr_split(sp, wo, wi, d, s);
    return d + s;
}

// kiln patch k107: 1 for pure metal, which has no matte layer. The rays that went there brought nothing and the others counted
// 5 to 8 % more for it: a pixel without such a ray among its first ones looked calm, was finished early and stayed too bright.
inline float specular_pick_probability(Surface sp) {
    if (sp.metalness >= 0.999f) return 1.0f;
    if (sp.coat_w == 0.0f && sp.spec_w == 0.0f && sp.metalness == 0.0f) return 0.0f;
    if (sp.material_flags & (1u << 15)) return sp.metalness;
    if (sp.trans_w >= 0.999f) return 1.0f;
    return clamp(mix(0.25f, 0.92f, sp.metalness + (1.0f - sp.roughness) * 0.35f), 0.1f, 0.95f);
}


// kiln patch m16: the clear coat's share of the path tracer's glossy samples (0 = no coat). Before, only the lobe under it was
// sampled, so a smooth coat met the world and other objects by chance: too dark, and noisy.
inline float kiln_coat_pick(Surface sp, float ndv) {
    if (sp.coat_w <= 1e-3f || (sp.material_flags & (1u << 15)) != 0u) return 0.0f;
    float om = 1.0f - clamp(ndv, 0.0f, 1.0f);
    float f = kiln_coat_f(sp, om * om * om * om * om);
    float base = mix(sp.spec_w * f, max(max(sp.base_color.x, sp.base_color.y), sp.base_color.z), sp.metalness);
    return clamp(sp.coat_w * f / max(sp.coat_w * f + base, 1e-5f), 0.1f, 0.9f);
}

// kiln patch k103: which facet a glossy ray meets. Only facets the eye sees are drawn, and of those hardly any that send the
// ray below the surface (Eto & Tokuyoshi 2023, "Bounded VNDF Sampling for Smith-GGX Reflections"). With all facets, as
// before, half of the rays at roughness 1 were lost. `v`: the direction to the eye in the axes tangent, bitangent, normal.
inline float kiln_facet_bound(float3 v, float2 a) {
    float m2 = min(a.x, a.y) * min(a.x, a.y), q = 1.0f + length(v.xy);
    return v.z >= 0.0f ? (1.0f - m2) * q * q / (q * q + m2 * v.z * v.z) : 1.0f;
}

inline float3 kiln_facet_draw(float3 v, float2 a, float2 u) {
    float3 s = normalize(float3(v.xy * a, v.z));
    float b = kiln_facet_bound(v, a) * s.z;
    float z = (1.0f - u.y) * (1.0f + b) - b, r = sqrt(clamp(1.0f - z * z, 0.0f, 1.0f));
    float3 h = float3(r * cos(TAU * u.x), r * sin(TAU * u.x), z) + s;
    return normalize(float3(h.xy * a, max(h.z, 1e-6f)));
}

// The density of the reflected ray; `d` = the share of facets turned that way.
inline float kiln_facet_pdf(float3 v, float2 a, float d) {
    float l2 = dot(v.xy * a, v.xy * a), t = sqrt(l2 + v.z * v.z);
    return v.z >= 0.0f ? d / max(2.0f * (kiln_facet_bound(v, a) * v.z + t), 1e-7f) : d * (t - v.z) / max(2.0f * l2, 1e-7f);
}

inline float kiln_pdf_principled(Surface sp, float3 wo, float3 wi) {
    float ndl = dot(sp.n, wi);
    if (ndl < -1e-5f) {
        float3 tf = float3(0.0f);
        float tpdf = 0.0f;
        eval_rough_transmission_gpu(sp, wo, wi, tf, tpdf);
        return tpdf;
    }
    if (ndl <= 0.0f) return 0.0f;
    float3 h = normalize(wo + wi);
    float voh = max(dot(wo, h), 1e-4f);
    float p_trans = gpu_trans_pick_prob(sp, max(dot(sp.n, wo), 1e-5f));
    float p_refl = 1.0f - p_trans;
    float p_spec = specular_pick_probability(sp);
    float pdf_diff = ndl * INV_PI;
    float vz = clamp(dot(sp.n, wo), -1.0f, 1.0f);
    float3 v = abs(sp.alpha_x - sp.alpha_y) <= 1e-4f ? float3(sqrt(1.0f - vz * vz), 0.0f, vz)
                                                     : float3(dot(sp.tangent, wo), dot(sp.bitangent, wo), vz);
    float pdf_spec = kiln_facet_pdf(v, float2(sp.alpha_x, sp.alpha_y), ggx_d_aniso(sp, h));
    float pc = kiln_coat_pick(sp, dot(sp.n, wo));
    if (pc > 0.0f) {
        float3 cn = kiln_coat_normal(sp);
        float pdf_coat = ggx_d_iso(cn, h, max(sp.coat_r * sp.coat_r, 0.004f)) * max(dot(cn, h), 0.0f) / max(4.0f * voh, 1e-5f);
        pdf_spec = mix(pdf_spec, pdf_coat, pc);
    }
    return p_refl * (p_spec * pdf_spec + (1.0f - p_spec) * (1.0f - sp.sss_w) * pdf_diff); // kiln patch k83
}

inline float eval_bsdf_pdf_pbr(Surface sp, float3 wo, float3 wi) { // kiln patch k82
#ifdef KILN_RICH
    if (KILN_ALSO(hair, sp.hair > 0.0f)) {
        float hpdf = 0.0f;
        KilnHair h = kiln_hair_setup(sp, wo);
        kiln_hair_eval(h, wi, hpdf);
        return hpdf;
    }
#endif
    float pdf = kiln_pdf_principled(sp, wo, wi);
    if (sp.transl_w > 0.0f) pdf = pdf * (1.0f - sp.transl_w) + sp.transl_w * max(-dot(sp.n, wi), 0.0f) * INV_PI;
    return pdf;
}

inline float power_heuristic(float a, float b) {
    float m = max(a, b);
    if (m <= 0.0f) return 0.0f;
    float ra = a / m;
    float rb = b / m;
    float a2 = ra * ra;
    return a2 / (a2 + rb * rb);
}

// kiln patch k93: panoramic lenses. Formulas from Cycles' kernel/camera/projection.h (BSD-3-Clause, 2009-2010 Sony
// Pictures Imageworks Inc., et al.; 2011-2022 Blender Foundation), in the axes right, up, forward. (0, 0, 0): the lens
// shows nothing there. `u`, `v` = 0..1 from the left and the bottom.
inline float3 kiln_round_dir(float2 q, float angle) {
    float r = max(length(q), 1e-9f);
    return float3(q / r * sin(angle), cos(angle));
}

inline float3 kiln_lens_ray(uint kind, float4 a, float4 b, float u, float v) {
    if (kind == 1u || kind == 6u) {
        float lon = a.x + (a.y - a.x) * u;
        float h = a.z + (a.w - a.z) * v;
        if (kind == 6u) return normalize(float3(sin(lon), h, cos(lon)));
        return float3(sin(lon) * cos(h), sin(h), cos(lon) * cos(h));
    }
    if (kind == 7u) return normalize(float3(tan((u - 0.5f) * (0.5f * PI)), tan((v - 0.5f) * (0.5f * PI)), 1.0f));
    float2 q = float2(2.0f * u - 1.0f, 2.0f * v - 1.0f);
    if (kind == 5u) {
        float rest = 1.0f - dot(q, q);
        if (rest < 0.0f) return float3(0.0f);
        float y = sqrt(rest);
        return float3(2.0f * y * q.x, 2.0f * y * q.y, 2.0f * rest - 1.0f);
    }
    if (kind == 2u) {
        float r = length(q);
        return r > 1.0f ? float3(0.0f) : kiln_round_dir(q, r * a.x * 0.5f);
    }
    if (kind == 3u) {
        q *= 0.5f * a.zw;
        float r = length(q);
        if (r > 2.0f * a.y * sin(a.x * 0.25f)) return float3(0.0f);
        return kiln_round_dir(q, 2.0f * asin(min(r / (2.0f * a.y), 1.0f)));
    }
    q *= 0.5f * b.zw;
    float r = length(q);
    float t = -(a.y + r * (a.z + r * (a.w + r * (b.x + r * b.y))));
    return abs(t) > 0.5f * a.x ? float3(0.0f) : kiln_round_dir(q, t);
}

// The inverse: where in the picture (0..1) direction `d` is.
inline float2 kiln_lens_point(uint kind, float4 a, float4 b, float3 d) {
    d = normalize(d);
    if (kind == 1u || kind == 6u) {
        float lon = atan2(d.x, d.z);
        float lo = min(a.x, a.y), hi = max(a.x, a.y);
        if (lon < lo && lon + TAU <= hi) lon += TAU;
        if (lon > hi && lon - TAU >= lo) lon -= TAU;
        float h = kind == 1u ? asin(clamp(d.y, -1.0f, 1.0f)) : d.y / max(length(d.xz), 1e-9f);
        return float2((lon - a.x) / (a.y - a.x), (h - a.z) / (a.w - a.z));
    }
    if (kind == 7u) return float2(atan2(d.x, d.z), atan2(d.y, d.z)) / (0.5f * PI) + 0.5f;
    if (kind == 5u) {
        float k = 2.0f * sqrt(max(0.5f * (1.0f + d.z), 1e-9f));
        return d.xy / k * 0.5f + 0.5f;
    }
    float angle = atan2(length(d.xy), d.z);
    float2 q = d.xy / max(length(d.xy), 1e-9f);
    if (kind == 2u) return q * (angle / a.x) + 0.5f;
    if (kind == 3u) return q * (2.0f * a.y * sin(angle * 0.5f)) / a.zw + 0.5f;
    float r = (-angle - a.y) / a.z;
    for (int i = 0; i < 6; i++) {
        float f = a.y + r * (a.z + r * (a.w + r * (b.x + r * b.y))) + angle;
        r -= f / (a.z + r * (2.0f * a.w + r * (3.0f * b.x + r * 4.0f * b.y)));
    }
    return q * r / b.zw + 0.5f;
}

// Spherical stereo (Cycles' spherical_stereo_transform): the eye beside the view direction, turned towards the
// convergence distance; between the pole latitudes the eyes meet.
inline float3 kiln_eye(thread float3& d, float4 s) {
    float off = s.x;
    if (off == 0.0f) return float3(0.0f);
    if (s.w > 0.0f) {
        float alt = abs(asin(clamp(d.y, -1.0f, 1.0f)));
        if (alt > s.w) off = 0.0f;
        else if (alt > s.z) off *= cos((alt - s.z) / (s.w - s.z) * (0.5f * PI));
    }
    float3 side = float3(d.z, 0.0f, -d.x);
    float3 o = side / max(length(side), 1e-9f) * off;
    if (s.y > 0.0f) d = normalize(d * s.y - o);
    return o;
}

inline float3 generate_primary_dir(uint2 gid, thread const GpuFrameParams& fp, float2 u_pix, thread float3& out_o) {
    float w = float(fp.dims_spp_bounces.x);
    float h = float(fp.dims_spp_bounces.y);
    float sx = (float(gid.x) + u_pix.x - fp.shift_jit.z) / w;
    float sy = (float(gid.y) + u_pix.y - fp.shift_jit.w) / h;
    float ndc_x = 2.0f * sx - 1.0f + 2.0f * fp.shift_jit.x;
    float ndc_y = 1.0f - 2.0f * sy + 2.0f * fp.shift_jit.y;
    if (fp.opts.z == 1u) {
        float ortho_s = as_type<float>(fp.opts.w);
        float hw = ortho_s * 0.5f;
        float hh = hw * (h / max(w, 1.0f));
        out_o = fp.cam_pos_near.xyz + fp.cam_right_hw.xyz * (ndc_x * hw) + fp.cam_up_hh.xyz * (ndc_y * hh);
        return fp.cam_fwd_far.xyz;
    }
    out_o = fp.cam_pos_near.xyz;
    if (fp.opts.z >= 2u) {
        float3 d = kiln_lens_ray(fp.opts.w, fp.kiln_lens0, fp.kiln_lens1, 0.5f * ndc_x + 0.5f, 0.5f * ndc_y + 0.5f);
        if (all(d == 0.0f)) return d;
        float3 o = kiln_eye(d, fp.kiln_lens2);
        out_o += fp.cam_right_hw.xyz * o.x + fp.cam_up_hh.xyz * o.y + fp.cam_fwd_far.xyz * o.z;
        return normalize(fp.cam_right_hw.xyz * d.x + fp.cam_up_hh.xyz * d.y + fp.cam_fwd_far.xyz * d.z);
    }
    return normalize(fp.cam_fwd_far.xyz + fp.cam_right_hw.xyz * (ndc_x * fp.cam_right_hw.w) + fp.cam_up_hh.xyz * (ndc_y * fp.cam_up_hh.w));
}

// kiln patch k93: the same with a custom camera's ray table, which lies behind the textures.
inline float4 kiln_table(device const uchar* heap, uint at) {
    float4 r;
    for (uint c = 0u; c < 4u; c++) {
        uint o = at + 4u * c;
        r[c] = as_type<float>(uint(heap[o]) | (uint(heap[o + 1u]) << 8u) | (uint(heap[o + 2u]) << 16u) | (uint(heap[o + 3u]) << 24u));
    }
    return r;
}

inline float3 kiln_primary_ray(uint2 gid, thread const GpuFrameParams& fp, float2 u_pix, device const uchar* heap, thread float3& out_o) {
    // kiln patch k140: the sample that shows what a tile needs. One place in the pixel for all would miss a thing, a shadow or
    // a reflection thinner than a pixel over its whole length where it runs level or upright: 16 of them along each row and
    // column of a tile, in another order next door.
    // No `if` here (k148): with one, NVIDIA's compiler (595) made code that never ends in kernel_kiln_mat_surf.
    uint2 turn = uint2(9u * gid.x + 7u * gid.y + 5u * (gid.x / 16u) + 3u * (gid.y / 16u), gid.x);
    u_pix += float((fp.opts.x >> 20u) & 1u) * ((float2(float(reverse_bits(turn.x & 15u) >> 28u), float(reverse_bits(turn.y & 15u) >> 28u)) + 0.5f) / 16.0f - 0.5f);
    if (fp.opts.z != 3u) return generate_primary_dir(gid, fp, u_pix, out_o);
    out_o = fp.cam_pos_near.xyz;
    uint first = as_type<uint>(fp.kiln_lens0.x);
    uint2 n = uint2(as_type<uint>(fp.kiln_lens0.y), as_type<uint>(fp.kiln_lens0.z));
    float2 uv = float2((float(gid.x) + u_pix.x - fp.shift_jit.z) / float(fp.dims_spp_bounces.x) + fp.shift_jit.x,
                       1.0f - (float(gid.y) + u_pix.y - fp.shift_jit.w) / float(fp.dims_spp_bounces.y) + fp.shift_jit.y);
    float2 g = clamp(uv, 0.0f, 1.0f) * float2(n - 1u);
    uint2 c = min(uint2(g), n - 2u);
    float2 f = g - float2(c);
    float3 o = float3(0.0f), d = float3(0.0f);
    float ok = 1.0f;
    for (uint k = 0u; k < 4u; k++) {
        uint2 q = c + uint2(k & 1u, k >> 1u);
        float w = ((k & 1u) != 0u ? f.x : 1.0f - f.x) * ((k >> 1u) != 0u ? f.y : 1.0f - f.y);
        uint at = first + 32u * (q.y * n.x + q.x);
        o += kiln_table(heap, at).xyz * w;
        float4 e = kiln_table(heap, at + 16u);
        d += e.xyz * w;
        ok = min(ok, e.w);
    }
    if (ok < 0.5f || dot(d, d) < 1e-12f) return float3(0.0f);
    out_o += fp.cam_right_hw.xyz * o.x + fp.cam_up_hh.xyz * o.y + fp.cam_fwd_far.xyz * o.z;
    return normalize(fp.cam_right_hw.xyz * d.x + fp.cam_up_hh.xyz * d.y + fp.cam_fwd_far.xyz * d.z);
}

inline float dispersed_ior(float ior, float dispersion, uint channel) {
    return max(1.0f, ior + (float(channel) - 1.0f) * (ior - 1.0f) * 0.025f * dispersion);
}

inline void sample_lens(thread const GpuFrameParams& fp, float2 sample_xy,
                        thread float3& origin, thread float3& dir) {
    float2 disk;
    if (fp.lens.z >= 3.0f) {
        float sector = sample_xy.x * fp.lens.z;
        float step = TAU / fp.lens.z;
        float angle = fp.lens.w + (floor(sector) - 0.5f) * step;
        float2 left = float2(cos(angle), sin(angle));
        float2 right = float2(cos(angle + step), sin(angle + step));
        disk = sqrt(fract(sector)) * mix(left, right, sample_xy.y);
    } else {
        float2 s = 2.0f * sample_xy - 1.0f;
        if (all(s == 0.0f)) return;
        bool horizontal = abs(s.x) > abs(s.y);
        float angle = horizontal ? (PI * 0.25f) * (s.y / s.x)
                                 : PI * 0.5f - (PI * 0.25f) * (s.x / s.y);
        disk = (horizontal ? s.x : s.y) * float2(cos(angle), sin(angle));
    }
    if (fp.opts.z >= 2u) { // kiln patch k93: Cycles' panoramas focus on a sphere, the lens faces every ray
        float3 at = origin + dir * fp.lens.y;
        float3 a = normalize(fp.cam_fwd_far.xyz - dir * dot(dir, fp.cam_fwd_far.xyz) + 1e-6f * fp.cam_up_hh.xyz);
        origin += fp.lens.x * (a * disk.x * fp.aperture_scale.x + cross(dir, a) * disk.y);
        dir = normalize(at - origin);
        return;
    }
    float3 focus = origin + dir * (fp.lens.y / max(dot(dir, fp.cam_fwd_far.xyz), 0.05f));
    origin += fp.lens.x * (fp.cam_right_hw.xyz * disk.x * fp.aperture_scale.x + fp.cam_up_hh.xyz * disk.y);
    dir = normalize(focus - origin);
}

// ── Light Sampling Helper ────────────────────────────────────────────────────
inline float3 area_radiance(GpuLight light, float3 direction,
                            device const GpuTexDesc* descs, device const uchar* pixels) {
    int id = int(light.profile.x);
    if (id < 0) return light.color_sy.xyz;
    float3 n = light.dir_power.xyz;
    float3 axis = abs(n.z) < 0.99f ? float3(0, 0, 1) : float3(1, 0, 0);
    float3 t = normalize(cross(n, axis));
    float u = atan2(dot(direction, cross(n, t)), dot(direction, t)) / TAU;
    float cos_l = saturate(dot(n, direction));
    float half_texel = 0.5f / float(descs[id].height);
    float v = clamp(1.0f - cos_l * cos_l, half_texel, 1.0f - half_texel);
    return sample_tex_bilinear(id, float2(u, v), descs, pixels).xyz * light.profile.y;
}

// kiln patch k105: the grid of a soft box, as Blender Cycles has it (kernel/light/area.h
// area_light_spread_attenuation, scene/light.cpp). SPDX-FileCopyrightText: 2011-2022 Blender Foundation,
// SPDX-License-Identifier: Apache-2.0. The power stays the same; nothing leaves outside half the angle.
inline float kiln_half_spread(float spread_rad) { return 0.5f * max(spread_rad, 0.01f); }

inline float eval_spread_shaping_gpu(float spread_rad, float cos_l) {
    if (spread_rad >= PI - 1e-4f) return 1.0f;
    float h = kiln_half_spread(spread_rad);
    float tan_h = tan(h);
    float c = clamp(cos_l, 1e-4f, 1.0f);
    float tan_a = sqrt(max(1.0f - c * c, 0.0f)) / c;
    return max((tan_h - tan_a) * (h > 0.05f ? 1.0f / (tan_h - h) : 3.0f / (h * h * h)), 0.0f);
}

// kiln patch k105: the part of an area light whose beam reaches `p`, so that no sample is lost on the rest.
// `part`: middle and half sides in the light's axes; for a disk the radius is part.z. False: it is dark at `p`.
inline bool kiln_beam_part(GpuLight l, float3 p, bool disk, thread float4& part, thread float& area) {
    float2 h = disk ? float2(l.up_sx.w) : 0.5f * float2(l.up_sx.w, l.color_sy.w);
    float3 v = p - l.pos_kind.xyz;
    float r = dot(v, l.dir_power.xyz) * tan(kiln_half_spread(l.shape.y));
    float2 c = float2(dot(v, l.up_sx.xyz), dot(v, l.extra.xyz));
    part = float4(0.0f, 0.0f, h);
    area = disk ? l.color_sy.w : 4.0f * h.x * h.y;
    if (r <= 0.0f) return false;
    if (disk) {
        if (length(c) >= h.x + r) return false;
        if (r < h.x) {
            part = float4(c, r, r);
            area = PI * r * r;
        }
        return true;
    }
    float2 lo = max(c - r, -h), hi = min(c + r, h);
    if (any(lo >= hi)) return false;
    part = float4(0.5f * (lo + hi), 0.5f * (hi - lo));
    area = 4.0f * part.z * part.w;
    return true;
}

inline float eval_rect_shaping_gpu(GpuLight l, float u_norm, float v_norm, float cos_l) {
    float ang = eval_spread_shaping_gpu(l.shape.y, cos_l);
    float f = clamp(l.shape.x, 0.0f, 0.98f);
    if (f <= 1e-4f) return ang;
    float rx = clamp((1.0f - abs(u_norm)) / f, 0.0f, 1.0f);
    float ry = clamp((1.0f - abs(v_norm)) / f, 0.0f, 1.0f);
    float wx = rx * rx * (3.0f - 2.0f * rx);
    float wy = ry * ry * (3.0f - 2.0f * ry);
    float mean_1d = max(1.0f - 0.5f * f, 0.05f);
    return ang * (wx * wy) / (mean_1d * mean_1d);
}

inline float eval_disk_shaping_gpu(GpuLight l, float r_norm, float cos_l) {
    float ang = eval_spread_shaping_gpu(l.shape.y, cos_l);
    float f = clamp(l.shape.x, 0.0f, 0.98f);
    if (f <= 1e-4f) return ang;
    float rt = clamp((1.0f - clamp(r_norm, 0.0f, 1.0f)) / f, 0.0f, 1.0f);
    float wr = rt * rt * (3.0f - 2.0f * rt);
    float mean_d = max(1.0f - f + 0.3f * f * f, 0.05f);
    return ang * wr / mean_d;
}

// kiln patch k105: light samples follow the soft edge (shape.x), so that each carries the same light. Along an axis of a
// rectangle, x in -1..1: the brightness, its integral from the middle, and the way back.
inline float kiln_soft_w(float f, float x) {
    float t = clamp((1.0f - abs(x)) / f, 0.0f, 1.0f);
    return t * t * (3.0f - 2.0f * t);
}
inline float kiln_soft_sum(float f, float x) {
    float a = min(abs(x), 1.0f);
    float t = min((1.0f - a) / f, 1.0f);
    float y = a <= 1.0f - f ? a : 1.0f - 0.5f * f - f * t * t * t * (1.0f - 0.5f * t);
    return x < 0.0f ? -y : y;
}
inline float kiln_soft_at(float f, float y) {
    float a = abs(y);
    if (a > 1.0f - f) {
        float s = clamp((1.0f - 0.5f * f - a) / f, 1e-6f, 0.5f);
        float t = pow(s, 1.0f / 3.0f);
        for (uint i = 0u; i < 3u; ++i) t = clamp(t - (t * t * t * (1.0f - 0.5f * t) - s) / (t * t * (3.0f - 2.0f * t)), 1e-3f, 1.0f);
        a = 1.0f - f * t;
    }
    return y < 0.0f ? -a : a;
}
// A point of the lamp between 0 and 1 in `u`, from its `part` (kiln_beam_part), in the light's axes.
inline float2 kiln_soft_pick(GpuLight l, float4 part, float2 u) {
    float f = min(l.shape.x, 0.98f);
    float2 h = 0.5f * float2(l.up_sx.w, l.color_sy.w);
    float2 lo = (part.xy - part.zw) / h, hi = (part.xy + part.zw) / h;
    float2 a = float2(kiln_soft_sum(f, lo.x), kiln_soft_sum(f, lo.y));
    float2 y = mix(a, float2(kiln_soft_sum(f, hi.x), kiln_soft_sum(f, hi.y)), u);
    return h * float2(kiln_soft_at(f, y.x), kiln_soft_at(f, y.y));
}
// One over the density of kiln_soft_pick at a point.
inline float kiln_soft_area(GpuLight l, float4 part, float2 at) {
    float f = min(l.shape.x, 0.98f);
    float2 h = 0.5f * float2(l.up_sx.w, l.color_sy.w);
    float2 lo = (part.xy - part.zw) / h, hi = (part.xy + part.zw) / h;
    float x = kiln_soft_sum(f, hi.x) - kiln_soft_sum(f, lo.x), y = kiln_soft_sum(f, hi.y) - kiln_soft_sum(f, lo.y);
    return h.x * h.y * x * y / max(kiln_soft_w(f, at.x / h.x) * kiln_soft_w(f, at.y / h.y), 1e-6f);
}
// The same for a whole disk: how far out, 0 to 1, and one over the density as a part of the disk's area.
inline float kiln_soft_ring(float f, float u) {
    float whole = 0.5f * (1.0f - f + 0.3f * f * f);
    float y = u * whole;
    if (y <= 0.5f * (1.0f - f) * (1.0f - f)) return sqrt(2.0f * y);
    float s = max((whole - y) / f, 1e-6f);
    float t = min(pow(s, 1.0f / 3.0f), 1.0f);
    for (uint i = 0u; i < 4u; ++i) {
        float g = t * t * t * (1.0f - 0.5f * t - f * t * (0.75f - 0.4f * t)) - s;
        t = clamp(t - g / (t * t * (3.0f - 2.0f * t) * (1.0f - f * t)), 1e-3f, 1.0f);
    }
    return 1.0f - f * t;
}
inline float kiln_soft_ring_area(float f, float r) {
    return (1.0f - f + 0.3f * f * f) / max(kiln_soft_w(f, r), 1e-6f);
}

// kiln patch k104: does the light shine on an object with these sets? 0 = the light is for everything.
inline bool kiln_lit(GpuLight l, uint sets) {
    uint s = uint(l.cdf_info.w + 0.5f);
    return s == 0u || ((sets >> (s - 1u)) & 1u) != 0u;
}

// BSDF rays can reach a native area light even when it has no mesh in the BVH.
// An area light on a ray, between t_min and t_max: how far, its light, and the density of a light sample there. A lamp that
// sends nothing this way (spread, soft edge) is not met: it was a black card in mirrors.
inline bool kiln_lamp_on_ray(GpuLight l, float3 o, float3 d, float t_min, float t_max, thread float& t, thread float3& radiance,
                             thread float& pdf, device const GpuTexDesc* descs, device const uchar* pixels) {
    if (l.pos_kind.w != 3.0f && l.pos_kind.w != 4.0f) return false;
    float cos_l = -dot(d, l.dir_power.xyz);
    if (cos_l <= 1e-5f) return false;
    t = dot(o - l.pos_kind.xyz, l.dir_power.xyz) / cos_l;
    if (t <= t_min || t >= t_max) return false;
    float3 v = o + t * d - l.pos_kind.xyz;
    float2 uv = float2(dot(v, l.up_sx.xyz), dot(v, l.extra.xyz));
    float area;
    float shape_mul = 1.0f;
    if (l.pos_kind.w == 3.0f) {
        if (any(abs(uv) > 0.5f * float2(l.up_sx.w, l.color_sy.w))) return false;
        area = l.up_sx.w * l.color_sy.w;
        shape_mul = eval_rect_shaping_gpu(l, uv.x / max(0.5f * l.up_sx.w, 1e-5f), uv.y / max(0.5f * l.color_sy.w, 1e-5f), cos_l);
    } else {
        if (dot(uv, uv) > l.up_sx.w * l.up_sx.w) return false;
        area = l.color_sy.w;
        shape_mul = eval_disk_shaping_gpu(l, length(uv) / max(l.up_sx.w, 1e-5f), cos_l);
    }
    if (l.shape.y < PI - 1e-4f || l.shape.x > 1e-4f) {  // kiln patch k105: as sample_gpu_light picks its point
        bool disk = l.pos_kind.w == 4.0f, all_of_it = l.shape.y >= PI - 1e-4f;
        float4 part = float4(0.0f, 0.0f, 0.5f * float2(l.up_sx.w, l.color_sy.w));
        if (!all_of_it && !kiln_beam_part(l, o, disk, part, area)) return false;
        if (l.shape.x > 1e-4f && !disk) area = kiln_soft_area(l, part, uv);
        else if (l.shape.x > 1e-4f && all_of_it) area *= kiln_soft_ring_area(min(l.shape.x, 0.98f), length(uv) / max(l.up_sx.w, 1e-5f));
        if (shape_mul <= 0.0f) return false;
    }
    radiance = area_radiance(l, -d, descs, pixels) * shape_mul;
    pdf = (t * t * l.cdf_info.x) / max(area * cos_l, 1e-6f);
    return true;
}

// The nearest lamp that the camera sees (Blender: Ray Visibility > Camera).
inline bool intersect_area_lights(device const GpuLight* lights, uint count, float3 o, float3 d,
                                  float t_min, thread float& t_max, thread float3& radiance,
                                  device const GpuTexDesc* descs, device const uchar* pixels) {
    bool found = false;
    for (uint i = 0; i < count; ++i) {
        float t, pdf;
        float3 rad;
        if (!bool(lights[i].profile.z) || !kiln_lamp_on_ray(lights[i], o, d, t_min, t_max, t, rad, pdf, descs, pixels)) continue;
        t_max = t;
        radiance = rad;
        found = true;
    }
    return found;
}

// kiln patch k109: the light of all lamps on a bounced ray. Lamps stop nothing, as in Cycles and as for shadow rays.
inline float3 kiln_lamps_on_ray(device const GpuLight* lights, uint count, float3 o, float3 d, float t_min, float t_max,
                                bool delta, float ray_pdf, uint sets, device const GpuTexDesc* descs, device const uchar* pixels) {
    float3 sum = float3(0.0f);
    for (uint i = 0; i < count; ++i) {
        float t, pdf;
        float3 rad;
        if (kiln_lit(lights[i], sets) && kiln_lamp_on_ray(lights[i], o, d, t_min, t_max, t, rad, pdf, descs, pixels))
            sum += rad * (delta ? 1.0f : power_heuristic(ray_pdf, pdf));
    }
    return sum;
}

inline uint pick_light_cdf(device const GpuLight* lights, uint n_lights, float u) {
    if (n_lights <= 1u) return 0u;
    uint lo = 0u, hi = n_lights - 1u;
    while (lo < hi) {
        uint mid = (lo + hi) >> 1u;
        if (lights[mid].cdf_info.y < u) lo = mid + 1u; else hi = mid;
    }
    return lo;
}

inline float light_proxy_weight(GpuLight l, float3 pos, float3 n, uint sets) {
    if (!kiln_lit(l, sets)) return 0.0f;
    int kind = int(l.pos_kind.w + 0.5f);
    float pick_p = max(l.cdf_info.x, 1e-6f);
    float col_l = max(luma(l.color_sy.xyz), 1e-5f);
    if (kind == 0) {
        float ndl = max(dot(n, normalize(-l.dir_power.xyz)), 0.02f);
        return (col_l * ndl) / pick_p;
    }
    float3 to_l = l.pos_kind.xyz - pos;
    float d2 = max(dot(to_l, to_l), 1e-4f);
    float inv_d = rsqrt(d2);
    float3 dir = to_l * inv_d;
    if (kind <= 2) {
        float ndl = max(dot(n, dir), 0.02f);
        if (kind == 2) { // kiln patch k122
            // nothing outside its cone, which the radius of the lamp widens: less and less over that rim
            float3 ax = normalize(l.dir_power.xyz);
            float co = cos(l.color_sy.w * 0.5f), r = l.up_sx.w;
            float past = dot(-dir, ax) - co, rim = 1.6f * r * inv_d;
            if (past + rim <= 0.0f) return 0.0f;
            float in_cone = clamp(past / max((1.0f - co) * l.extra.x, 1e-5f), 0.0f, 1.0f);
            float in_rim = rim > 0.0f ? clamp(0.5f + 0.5f * past / rim, 0.0f, 1.0f) : 0.0f;
            // no ray of the cone meets the surface more steeply than this, wherever on the lamp it starts
            float turn = acos(clamp(dot(-ax, n), -1.0f, 1.0f)) - l.color_sy.w * 0.5f;
            ndl = max(min(ndl, cos(max(turn, 0.0f))), 0.02f) * max(max(in_cone, in_rim * in_rim), 1e-3f);
            d2 = max(d2, r * r);
        }
        return (col_l * ndl) / ((d2 + l.profile.w) * pick_p);
    }
    if (dot(to_l, l.dir_power.xyz) >= 0.0f) return 0.0f; // kiln patch k122: behind a flat lamp
    float area = (kind == 4) ? max(l.color_sy.w, 1e-4f) : max(l.up_sx.w * l.color_sy.w, 1e-4f);
    if (l.shape.y < PI - 1e-4f) { // kiln patch k122: the part of a narrow lamp that shines here
        float4 part = float4(0.0f, 0.0f, 0.5f * float2(l.up_sx.w, l.color_sy.w));
        if (!kiln_beam_part(l, pos, kind == 4, part, area)) return 0.0f;
        area = max(area, 1e-9f);
    }
    float ndl = max(dot(n, dir), 0.08f);
    float cos_l = max(dot(-dir, l.dir_power.xyz), 0.05f);
    return (col_l * area * ndl * cos_l) / ((d2 + area) * pick_p);
}

// kiln patch k118: window glass with `shadow=clear`. Light rays and the rays of matt and glossy bounces go straight through it,
// as through Blender's Mix Shader of the glass and a Transparent BSDF; the camera and sharp reflections see the glass.
#define KILN_CLEAR 32768u     // opts.x: the scene has such glass
#define KILN_WATER 0x1000000u // kiln patch k110: in `opts.x`, some material is water
#define KILN_SOLID 0x80000000u // with it in the flags of a light ray: the ray starts inside glass, whose own far side stops it
#define KILN_PASSES 0x80000000u // in `last_sets`: a light ray was asked at the last surface, so this ray passes clear glass

// What one face leaves: the tint, less what it mirrors (unpolarised Fresnel, the same from both sides on a straight way).
inline float3 kiln_clear_tint(GpuMaterial m, float cos_i) {
    float c = clamp(abs(cos_i), 1e-4f, 1.0f), g2 = m.spec_rough_ior_w.y * m.spec_rough_ior_w.y - 1.0f + c * c;
    if (g2 <= 0.0f) return float3(0.0f);
    float g = sqrt(g2), a = (g - c) / (g + c), b = (c * (g + c) - 1.0f) / (c * (g - c) + 1.0f);
    return m.trans_col_w.xyz * (m.trans_col_w.w * clamp(1.0f - 0.5f * a * a * (1.0f + b * b), 0.0f, 1.0f));
}

// The tint of all clear glass on the way of a light ray that nothing else stops; .w = how many faces. `seen`: the groups of things
// that throw shadows here (k117); glass that the camera does not see is in one of its own (k186).
inline float4 kiln_clear_walk(instance_acceleration_structure accel, bool masked, device const GpuVertex* verts,
                                 device const uint* tri_indices, device const uint* tri_mats, device const GpuInstance* instances,
                                 device const GpuMaterial* mats, device const GpuTexDesc* descs, device const uchar* pixels,
                                 float3 o, float3 d, float t_min, float t_max, uint seen = MASK_ALL_BOUNCE) {
    float4 keep = float4(1.0f, 1.0f, 1.0f, 0.0f);
    for (uint i = 0u; i < 16u && t_min < t_max; ++i) {
        HitInfo h;
        // -2: cut-out and blended things are let pass, so a picture right on the glass does not hide it (k188)
        if (!hw_closest(accel, masked, verts, tri_indices, tri_mats, instances, mats, descs, pixels, o, d, t_min, t_max, h, false, (MASK_ALPHA_SHADOW | MASK_FLAG_SHADOW) & seen, -2.0f)) break;
        GpuInstance inst = instances[h.inst_id];
        GpuMaterial m = mats[resolve_mat_idx(inst, h.prim_id, tri_mats)];
        bool clear = (as_type<uint>(m.tex_ids_b.w) & 524288u) != 0u;
        if (clear) {
            uint vo = as_type<uint>(inst.nrm_r0.w), ib = (as_type<uint>(inst.nrm_r1.w) + h.prim_id) * 3u;
            float3 p0 = verts[vo + tri_indices[ib]].pos_u.xyz;
            float3 n_o = cross(verts[vo + tri_indices[ib + 1u]].pos_u.xyz - p0, verts[vo + tri_indices[ib + 2u]].pos_u.xyz - p0);
            float3 n_w = float3(dot(inst.nrm_r0.xyz, n_o), dot(inst.nrm_r1.xyz, n_o), dot(inst.nrm_r2.xyz, n_o));
            keep.xyz *= kiln_clear_tint(m, dot(d, n_w) / max(length(n_w), 1e-20f));
            keep.w += 1.0f;
        }
        t_min = clear ? kiln_beyond(o, h.t) : kiln_behind(h.t);
    }
    return keep;
}

// kiln patch k144: the same for kernel_realtime
KILN_CALL float4 kiln_clear_through(instance_acceleration_structure accel, bool masked, device const GpuVertex* verts,
                                 device const uint* tri_indices, device const uint* tri_mats, device const GpuInstance* instances,
                                 device const GpuMaterial* mats, device const GpuTexDesc* descs, device const uchar* pixels,
                                 float3 o, float3 d, float t_min, float t_max, uint seen = MASK_ALL_BOUNCE) {
    return kiln_clear_walk(accel, masked, verts, tri_indices, tri_mats, instances, mats, descs, pixels, o, d, t_min, t_max, seen);
}

inline float3 shadow_transmittance(instance_acceleration_structure accel, uint flags,
                                   device const GpuVertex* verts, device const uint* tri_indices,
                                   device const uint* tri_mats, device const GpuInstance* instances,
                                   device const GpuMaterial* mats,
                                   device const GpuTexDesc* descs, device const uchar* pixels,
                                   float3 o, float3 d, float max_t, uint seen = MASK_ALL_BOUNCE, bool paste = false) { // `seen`: k117, `paste`: k144
    bool masked = (flags & 2u) != 0u;
    // kiln patch k07: BLEND surfaces block shadow rays stochastically (probability alpha), per shading point.
    float bxi = kiln_hash01(as_type<uint>(o.x) * 73856093u ^ as_type<uint>(o.y) * 19349663u
                            ^ as_type<uint>(o.z) * 83492791u ^ as_type<uint>(d.x) * 2654435761u);
    if (KILN_SURE(tinted_shadow, (flags & 1u) == 0u)) {
        if (hw_occluded(accel, masked, verts, tri_indices, tri_mats, instances, mats, descs, pixels, o, d, 1e-4f, max_t, MASK_ALL_SHADOW & seen, bxi)) return float3(0.0f);
        if ((flags & KILN_CLEAR) == 0u) return float3(1.0f);
        float4 keep;
        if (paste) keep = kiln_clear_walk(accel, masked, verts, tri_indices, tri_mats, instances, mats, descs, pixels, o, d, 1e-4f, max_t, seen);
        else keep = kiln_clear_through(accel, masked, verts, tri_indices, tri_mats, instances, mats, descs, pixels, o, d, 1e-4f, max_t, seen); // k118
        return ((flags & KILN_SOLID) != 0u && keep.w > 0.0f) ? float3(0.0f) : keep.xyz;
    }
    // Stage 1: Fast any-hit reject against pure opaque blockers + camera-invisible flag cards.
    if (hw_occluded(accel, masked, verts, tri_indices, tri_mats, instances, mats, descs, pixels, o, d, 1e-4f, max_t, (MASK_OPAQUE_SHADOW | MASK_FLAG_SHADOW) & seen, bxi)) {
        return float3(0.0f);
    }
    // Stage 2: Only traverse transmissive (and alpha-masked) instances if no opaque blocker hit.
    uint rem_mask = MASK_TRANS_SHADOW | (masked ? MASK_ALPHA_SHADOW : 0u);
    float3 transmission = 1.0f;
    float min_t = 1e-4f;
    for (uint step = 0u; step < 8u; ++step) {
        HitInfo hit;
        if (!hw_closest(accel, masked, verts, tri_indices, tri_mats, instances, mats, descs, pixels, o, d, min_t, max_t, hit, true, rem_mask, bxi)) return transmission;
        GpuInstance inst = instances[hit.inst_id];
        if ((inst.meta.y & 8u) == 0u) return float3(0.0f);
        GpuMaterial m = mats[resolve_mat_idx(inst, hit.prim_id, tri_mats)];
        if (m.trans_col_w.w <= 0.3f) return float3(0.0f);
        transmission *= m.trans_col_w.xyz * (0.88f * m.trans_col_w.w);
        if (all(transmission < 0.02f)) return float3(0.0f);
        min_t = kiln_beyond(o, hit.t);
        if (min_t >= max_t) return transmission;
    }
    return float3(0.0f);
}

inline bool sample_gpu_light(
    GpuLight l,
    uint sets, // of the lit object (k104)
    float3 pos,
    float2 u,
    thread float3& wi,
    thread float& dist,
    thread float3& rad,
    thread float& pdf,
    thread bool& is_delta, device const GpuTexDesc* descs, device const uchar* pixels
) {
    if (!kiln_lit(l, sets)) return false;
    int kind = int(l.pos_kind.w + 0.5f);
    if (kind == 0) { // Sun
        float3 to_sun = normalize(-l.dir_power.xyz);
        float ang = l.extra.x * 0.5f;
        float3 t, b;
        make_onb(to_sun, t, b);
        float r = sqrt(u.x) * sin(ang);
        float phi = u.y * TAU;
        wi = normalize(to_sun + t * (r * cos(phi)) + b * (r * sin(phi)));
        dist = 1e6f;
        rad = l.color_sy.xyz;
        pdf = 1.0f;
        is_delta = true;
        return true;
    } else if (kind == 1) { // Point
        float z = 1.0f - 2.0f*u.x;
        float r = sqrt(max(0.0f, 1.0f-z*z));
        float3 offset = l.up_sx.w * float3(r*cos(TAU*u.y), r*sin(TAU*u.y), z);
        float3 to_l = l.pos_kind.xyz + offset - pos;
        float d2 = max(dot(to_l, to_l), 1e-6f);
        dist = sqrt(d2);
        wi = to_l / dist;
        rad = l.color_sy.xyz / (d2 + l.profile.w);
        pdf = 1.0f;
        is_delta = true;
        return true;
    } else if (kind == 2) { // Spot
        float z = 1.0f - 2.0f*u.x;
        float r = sqrt(max(0.0f, 1.0f-z*z));
        float3 offset = l.up_sx.w * float3(r*cos(TAU*u.y), r*sin(TAU*u.y), z);
        float3 to_l = l.pos_kind.xyz + offset - pos;
        float d2 = max(dot(to_l, to_l), 1e-6f);
        dist = sqrt(d2);
        wi = to_l / dist;
        float cs = dot(-wi, normalize(l.dir_power.xyz));
        float co = cos(l.color_sy.w * 0.5f);
        // kiln patch k105: the edge as Blender Cycles (kernel/light/spot.h spot_light_attenuation, Apache-2.0) and EEVEE
        float att = clamp((cs - co) / max((1.0f - co) * l.extra.x, 1e-5f), 0.0f, 1.0f);
        if (att <= 0.0f) return false;
        rad = (l.color_sy.xyz / (d2 + l.profile.w)) * (att * att * (3.0f - 2.0f * att));
        pdf = 1.0f;
        is_delta = true;
        return true;
    } else if (kind == 3 || kind == 5) { // AreaRect or emissive quad
        float3 lr = l.up_sx.xyz;
        float3 lu = l.extra.xyz;
        float3 ln = l.dir_power.xyz;
        float sx = l.up_sx.w, sy = l.color_sy.w;
        float2 at = (u - 0.5f) * float2(sx, sy);
        float area = max(sx * sy, 1e-6f);
        if (l.shape.y < PI - 1e-4f || l.shape.x > 1e-4f) {  // kiln patch k105
            float4 part = float4(0.0f, 0.0f, 0.5f * float2(sx, sy));
            if (l.shape.y < PI - 1e-4f && !kiln_beam_part(l, pos, false, part, area)) return false;
            at = part.xy + (2.0f * u - 1.0f) * part.zw;
            if (l.shape.x > 1e-4f) {
                at = kiln_soft_pick(l, part, u);
                area = kiln_soft_area(l, part, at);
            }
            area = max(area, 1e-9f);
            u = at / float2(sx, sy) + 0.5f;
        }
        float3 lp = l.pos_kind.xyz + lr * at.x + lu * at.y;
        float3 to_l = lp - pos;
        float d2 = max(dot(to_l, to_l), 1e-6f);
        dist = sqrt(d2);
        wi = to_l / dist;
        float cos_l = dot(-wi, ln);
        if (cos_l <= 1e-5f) return false;
        pdf = max(d2 / (area * cos_l), 1e-6f);
        float shape_mul = eval_rect_shaping_gpu(l, 2.0f * u.x - 1.0f, 2.0f * u.y - 1.0f, cos_l);
        rad = area_radiance(l, -wi, descs, pixels) * (shape_mul * d2 / (d2 + l.profile.w));
        is_delta = false;
        return true;
    } else { // AreaDisk
        float3 lr = l.up_sx.xyz;
        float3 lu = l.extra.xyz;
        float3 ln = l.dir_power.xyz;
        float rad_d = l.up_sx.w;
        float r_norm = sqrt(u.x);
        float r = r_norm * rad_d;
        float phi = u.y * TAU;
        float2 at = float2(r * cos(phi), r * sin(phi));
        float area = max(l.color_sy.w, 1e-6f);
        if (l.shape.y >= PI - 1e-4f && l.shape.x > 1e-4f) {  // kiln patch k105
            float f = min(l.shape.x, 0.98f);
            r_norm = kiln_soft_ring(f, u.x);
            at = r_norm * rad_d * float2(cos(phi), sin(phi));
            area *= kiln_soft_ring_area(f, r_norm);
        }
        if (l.shape.y < PI - 1e-4f) {  // kiln patch k105
            float4 part;
            if (!kiln_beam_part(l, pos, true, part, area)) return false;
            at = part.xy + r_norm * part.z * float2(cos(phi), sin(phi));
            r_norm = length(at) / max(rad_d, 1e-6f);
            if (r_norm > 1.0f) return false;
            area = max(area, 1e-9f);
        }
        float3 lp = l.pos_kind.xyz + lr * at.x + lu * at.y;
        float3 to_l = lp - pos;
        float d2 = max(dot(to_l, to_l), 1e-6f);
        dist = sqrt(d2);
        wi = to_l / dist;
        float cos_l = dot(-wi, ln);
        if (cos_l <= 1e-5f) return false;
        pdf = max(d2 / (area * cos_l), 1e-6f);
        float shape_mul = eval_disk_shaping_gpu(l, r_norm, cos_l);
        rad = l.color_sy.xyz * (shape_mul * d2 / (d2 + l.profile.w));
        is_delta = false;
        return true;
    }
}

// ── KERNEL 1: GPU Real-Time Mode (Metal 3 Hardware BVH + Soft Shadows + RTAO + MS-IBL + Exact MVs) ──
inline float2 project_prev_mv(float3 pos, uint2 gid, thread const GpuFrameParams& fp) {
    float w = float(fp.dims_spp_bounces.x);
    float h = float(fp.dims_spp_bounces.y);
    float2 curr_uv = (float2(gid) + 0.5f) / float2(w, h);
    float3 rel = pos - fp.prev_pos_taa.xyz;
    float pz = dot(rel, fp.prev_fwd_still.xyz);
    if (pz <= 1e-4f) return float2(0.0f);
    float ndc_x = dot(rel, fp.prev_right_hw.xyz) / (pz * max(fp.prev_right_hw.w, 1e-5f));
    float ndc_y = dot(rel, fp.prev_up_hh.xyz) / (pz * max(fp.prev_up_hh.w, 1e-5f));
    float2 prev_uv = float2(0.5f * (ndc_x + 1.0f), 0.5f * (1.0f - ndc_y));
    return (prev_uv - curr_uv) * float2(w, h);
}

inline float2 vogel_light_uv(int kind, uint s, uint n, float ign1, float ign2) {
    if (kind == 3 || kind == 5) {
        // R2 quasi-random blue-noise stratification for rectangular area lights
        return fract(float2(ign1, ign2) + float(s) * float2(0.754877666f, 0.569840291f));
    }
    // Golden-angle Vogel disk / Fibonacci sphere for radial lights (sun, point, spot, disk)
    float r_sq = (float(s) + 0.5f) / float(max(n, 1u));
    float phi = fract(ign1 + float(s) * 0.381966011f);
    return float2(r_sq, phi);
}

// kiln patch k39: isotropic GGX visible-normal sample (spherical caps, Dupuy & Benyoub 2023) in the local frame
// (z = normal); `wo_l` the local view direction, `a` the GGX alpha.
inline float3 kiln_ggx_vndf(float3 wo_l, float a, float2 u) {
    float3 v = normalize(float3(wo_l.xy * a, wo_l.z));
    float phi = TAU * u.x;
    float z = (1.0f - u.y) * (1.0f + v.z) - v.z;
    float s = sqrt(clamp(1.0f - z * z, 0.0f, 1.0f));
    float3 hm = float3(s * cos(phi), s * sin(phi), z) + v;
    return normalize(float3(hm.xy * a, max(hm.z, 1e-6f)));
}

// kiln patch m10: light shapes in smooth surfaces. Points taken on the light meet a narrow lobe in a few dots, so the fast
// mode also follows the lobe and asks what it finds of the light, each direction shared by the power heuristic. The shadow
// is the light sample's (as in EEVEE, where the highlight is analytic), so it costs no ray.

// Radiance of the light seen from `pos` along `wi`, the counterpart of `sample_gpu_light`; `pdf` = density of that
// function's directions there, as if the light were a flat shape facing `pos`.
inline float3 kiln_light_along(GpuLight l, float3 pos, float3 wi, thread float& pdf, device const GpuTexDesc* descs, device const uchar* pixels) {
    int kind = int(l.pos_kind.w + 0.5f);
    float3 c = l.pos_kind.xyz - pos;
    float3 rad = float3(0.0f);
    pdf = 0.0f;
    if (kind == 0) {
        float s = sin(l.extra.x * 0.5f);
        float3 to_sun = normalize(-l.dir_power.xyz);
        float3 x = cross(wi, to_sun);
        if (dot(wi, to_sun) > 0.0f && dot(x, x) < s * s) {
            pdf = 1.0f / (PI * s * s);
            rad = l.color_sy.xyz * pdf;
        }
    } else if (kind == 1 || kind == 2) {
        float r2 = l.up_sx.w * l.up_sx.w, d2 = dot(c, c), along = dot(c, wi);
        if (along > 0.0f && d2 - along * along < r2) {
            pdf = d2 / (PI * r2);
            rad = l.color_sy.xyz * (pdf / (d2 + l.profile.w));
            if (kind == 2) {
                float co = cos(l.color_sy.w * 0.5f), ci = cos(l.color_sy.w * 0.5f * (1.0f - clamp(l.extra.x, 0.0f, 0.99f)));
                float att = clamp((-dot(wi, normalize(l.dir_power.xyz)) - co) / max(ci - co, 1e-4f), 0.0f, 1.0f);
                rad *= att * att;
            }
        }
    } else {
        float3 lr = l.up_sx.xyz, lu = l.extra.xyz;
        float cos_l = -dot(wi, l.dir_power.xyz);
        float t = (cos_l > 1e-5f) ? -dot(c, l.dir_power.xyz) / cos_l : 0.0f;
        float3 p = wi * t - c;
        float2 half_size = (kind == 4) ? float2(l.up_sx.w) : 0.5f * float2(l.up_sx.w, l.color_sy.w);
        float2 q = float2(dot(p, lr) / dot(lr, lr), dot(p, lu) / dot(lu, lu)) / max(half_size, float2(1e-6f));
        bool hit = t > 0.0f && ((kind == 4) ? dot(q, q) < 1.0f : max(abs(q.x), abs(q.y)) < 1.0f);
        if (hit) {
            rad = (kind == 4) ? l.color_sy.xyz * eval_disk_shaping_gpu(l, length(q), cos_l)
                              : area_radiance(l, -wi, descs, pixels) * eval_rect_shaping_gpu(l, q.x, q.y, cos_l);
            rad *= t * t / (t * t + l.profile.w);
            pdf = t * t / (max((kind == 4) ? l.color_sy.w : l.up_sx.w * l.color_sy.w, 1e-6f) * cos_l);
        }
    }
    return rad;
}

// Density of `kiln_lobe_light`'s directions.
inline float kiln_lobe_pdf(float3 n, float3 wo, float3 wi, float a) {
    float cv = max(dot(n, wo), 1e-3f);
    return ggx_g1_iso(cv, a) * ggx_d_iso(n, normalize(wo + wi), a) / (4.0f * cv);
}

inline float kiln_share(float mine, float other) {
    float r = other / max(mine, 1e-12f);
    return 1.0f / (1.0f + r * r);
}

// The light in one GGX lobe (normal `n`, alpha `a`) by one visible-normal sample, weighted against the light samples;
// `voh` for the caller's Fresnel.
inline float3 kiln_lobe_light(GpuLight l, float3 pos, float3 n, float3 wo, float a, float2 u, thread float& voh,
                              device const GpuTexDesc* descs, device const uchar* pixels) {
    float3 t, b;
    make_onb(n, t, b);
    float3 v = normalize(float3(dot(wo, t), dot(wo, b), max(dot(wo, n), 1e-3f)));
    float3 m = kiln_ggx_vndf(v, a, u);
    float3 r = reflect(-v, m);
    voh = clamp(dot(v, m), 0.0f, 1.0f);
    float3 rad = float3(0.0f);
    if (r.z > 1e-4f) {
        float3 wi = normalize(t * r.x + b * r.y + n * r.z);
        float pdf;
        rad = kiln_light_along(l, pos, wi, pdf, descs, pixels);
        if (pdf > 0.0f) rad *= kiln_share(kiln_lobe_pdf(n, wo, wi, a), pdf) * ggx_g2_iso(v.z, r.z, a) / ggx_g1_iso(v.z, a);
    }
    return rad;
}

// One light sample on a surface: `rad_in` its radiance, `pdf` its density, `size` the angle the light fills (0 = a point), `u` the lobe's
// random numbers, `gain` = `kiln_bounce_gain` of the base lobe.
inline float3 kiln_direct_light(Surface sp, float3 wo, float3 wi, float ndl, GpuLight l, float size, float pdf, float3 rad_in, float3 gain,
                                float2 u, device const GpuTexDesc* descs, device const uchar* pixels) {
    float3 fd, fs;
    eval_bsdf_pbr_split(sp, wo, wi, fd, fs);
    float keep = 1.0f - sp.transl_w;
    float ca = max(sp.coat_r * sp.coat_r, 0.004f);
    bool plain = (sp.material_flags & (1u << 15)) == 0u;
    // kiln patch k215: the wide lamp of the sky lights only what is matt: the sky that a surface mirrors, sharp or soft, holds its light
    bool shines = l.shape.w > -0.5f;
    // a light much smaller than the lobe is all light samples
    bool lb = plain && shines && abs(sp.alpha_x - sp.alpha_y) <= 1e-4f && size > 0.1f * sp.alpha_x;
    bool lc = plain && shines && sp.coat_w > 1e-3f && size > 0.1f * ca;
    float3 e = rad_in / max(pdf, 1e-5f);
    if (int(l.pos_kind.w + 0.5f) <= 2) pdf = 1.0f / max(PI * size * size, 1e-9f);
    float3 cn = kiln_coat_normal(sp);
    float coat = 0.0f;
    if (plain && sp.coat_w > 1e-3f && ndl > 0.0f) {
        float3 h = normalize(wo + wi);
        float cl = max(dot(cn, wi), 0.0f), cv = max(dot(cn, wo), 0.01f);
        float om = 1.0f - clamp(dot(wo, h), 0.0f, 1.0f);
        coat = keep * kiln_fuzz_keep(sp, wo) * sp.coat_w * kiln_coat_f(sp, om * om * om * om * om) * ggx_d_iso(cn, h, ca) * cl / ndl
             * 0.5f / max(cl * (cv * (1.0f - ca) + ca) + cv * (cl * (1.0f - ca) + ca), 1e-5f);
    }
    float3 base = max(fs - float3(coat), float3(0.0f)) * gain;
    if (lb) base *= kiln_share(pdf, kiln_lobe_pdf(sp.n, wo, wi, sp.alpha_x));
    if (lc) coat *= kiln_share(pdf, kiln_lobe_pdf(cn, wo, wi, ca));
    float3 col = (shines ? fd + base + float3(coat) : fd) * e * ndl;
    float voh;
    if (lb) {
        float3 rad = kiln_lobe_light(l, sp.pos, sp.n, wo, sp.alpha_x, u, voh, descs, pixels);
        float om = 1.0f - voh;
        float om5 = om * om * om * om * om;
        float f_d = (sp.trans_w > 1e-4f) ? fresnel_dielectric_gpu(voh, 1.0f, max(sp.ior, 1.01f))
                                         : mix(pow((sp.ior - 1.0f) / (sp.ior + 1.0f), 2.0f), 1.0f, om5);
        float3 f_m = (sp.material_flags & (1u << 13)) ? sp.base_color : mix(sp.base_color, float3(1.0f), om5);
        float3 f_b = mix(float3(sp.spec_w * f_d), f_m, sp.metalness);
#ifdef KILN_RICH // kiln patch k223
        if (KILN_ALSO(layers, sp.coat_w > 1e-3f)) f_b = mix(sp.coat_col * (sp.spec_w * f_d), f_m, sp.metalness);
        f_b = kiln_filmed(sp, voh, 1.0f, max(sp.ior, 1.01f), f_b) * kiln_fuzz_keep(sp, wo);
#endif
        col += rad * f_b * gain * (keep * kiln_coat_keep(sp, wo));
    }
    if (lc) {
        float3 rad = kiln_lobe_light(l, sp.pos, cn, wo, ca, u.yx, voh, descs, pixels);
        float om = 1.0f - voh;
        col += rad * (keep * kiln_fuzz_keep(sp, wo) * sp.coat_w * kiln_coat_f(sp, om * om * om * om * om));
    }
    return col;
}

// kiln patch k49, m07, m12: how EEVEE sees through a refractive surface: two events on a sphere of the object's thickness
// (0 = one event), along the dominant transmission direction.
struct KilnRefract {
    float3 o;    // where the ray leaves
    float3 d;    // its direction
    float3 n;    // the normal there, on the side of `d`
    float rough; // perceived roughness
};

inline KilnRefract kiln_refract(Surface sp, float3 wo, float thick, float start) { // `start`: kiln_through
    KilnRefract r;
    float ior = max(sp.ior, 1.0001f);
    r.rough = sp.roughness * sqrt(1.0f - 1.0f / ior);
    float m2 = r.rough * r.rough, sm = 1.0f - m2;
    float3 l1 = refract(-wo, sp.n, 1.0f / ior);
    l1 = normalize(mix(-sp.n, l1, sm * (sqrt(sm) + m2)));
    r.o = sp.pos - sp.geom_n * start;
    r.d = l1;
    r.n = -sp.n;
    if (thick > 0.0f) {
        float ca = dot(l1, -sp.n);
        r.n = normalize(sp.n + l1 * (ca * 2.0f));
        // a little before the far side: what stands right behind it would lie behind the start (k188)
        r.o += l1 * max(ca * thick - 4.0f * start, 0.0f);
        r.d = refract(l1, -r.n, ior);
        if (dot(r.d, r.d) < 1e-6f) r.d = reflect(l1, -r.n);
    }
    if (dot(r.n, r.d) < 0.0f) r.n = -r.n;
    return r;
}

// One direction of the refracted lobe for this pixel and frame, so that rough glass blurs what is behind it.
inline float3 kiln_refract_ray(KilnRefract r, uint2 gid, float frame_f) {
    float2 u = fract(float2(fract(52.9829189f * fract(0.06711056f * float(gid.x + 13u) + 0.00583715f * float(gid.y + 43u))),
                            fract(52.9829189f * fract(0.06711056f * float(gid.x + 67u) + 0.00583715f * float(gid.y + 3u))))
                     + frame_f * float2(0.7548777f, 0.5698403f));
    float3 t, b;
    make_onb(r.n, t, b);
    // a mirror with normal `n` would send `v` to `d`: the lobe around `d`
    float3 v = normalize(float3(-dot(r.d, t), -dot(r.d, b), max(dot(r.d, r.n), 1e-3f)));
    float3 m = kiln_ggx_vndf(v, max(r.rough * r.rough, 1e-4f), u);
    float3 d = reflect(-v, m);
    return (d.z > 1e-4f) ? normalize(t * d.x + b * d.y + r.n * d.z) : r.d;
}

inline float light_soft_radius(GpuLight l) {
    int kind = int(l.pos_kind.w + 0.5f);
    if (kind == 0) return sin(l.extra.x * 0.5f); // sun half-angle sine
    if (kind == 1 || kind == 2 || kind == 4) return l.up_sx.w; // sphere or disk radius (m)
    return 0.5f * sqrt(l.up_sx.w * l.up_sx.w + l.color_sy.w * l.color_sy.w); // rect half-diagonal (m)
}

// ── World Participating Media (Homogeneous / Exponential Height Fog, Henyey-Greenstein, God Rays) ──
#ifdef KILN_RICH
// kiln patch k125: clouds with depth (Kiln `world clouds=`). The same layer, light and steps as `march` in
// crates/kiln-io/src/clouds.rs, which draws them into the picture of the sky; numbers and sources are there.
constant float KILN_CLOUD_LOST = 0.032f; // THICK
constant float KILN_CLOUD_BITE = 0.9f;   // BITE
constant float KILN_CLOUD_CREASE = 6.0f; // CREASE
constant float KILN_EARTH = 6.36e6f;
inline bool kiln_clouds_on(device const GpuEnvHeader& eh) { return KILN_ALSO(clouds, as_type<uint>(eh.cloud.x) != 0u); }

// Shape and depth towards the sun at `p`, `h` = 0 to 1 through the layer.
inline float2 kiln_cloud_at(float2 p, float h, device const GpuEnvHeader& eh, device const float4* env_pix) {
    float2 q = (p - eh.cloud_drift.xy) * (256.0f / eh.cloud.w);
    float2 f = floor(q);
    float2 t = q - f;
    f -= 256.0f * floor(f * (1.0f / 256.0f));
    float z = clamp(h * 32.0f - 0.5f, 0.0f, 31.0f);
    uint z0 = min(uint(z), 30u);
    float tz = z - float(z0);
    uint2 a = uint2(f) & 255u;
    uint2 b = (a + 1u) & 255u;
    uint at = as_type<uint>(eh.cloud.x) * 4u;
    float2 sum = float2(0.0f);
    for (uint k = 0u; k < 8u; ++k) {
        uint x = (k & 1u) != 0u ? b.x : a.x, y = (k & 2u) != 0u ? b.y : a.y, l = z0 + (k >> 2u);
        float s = ((k & 1u) != 0u ? t.x : 1.0f - t.x) * ((k & 2u) != 0u ? t.y : 1.0f - t.y) * ((k & 4u) != 0u ? tz : 1.0f - tz);
        uint i = at + ((l << 16u) | (y << 8u) | x);
        uint c = as_type<uint>(env_pix[i >> 2u][i & 3u]);
        sum += s * float2(float(c & 65535u), float(c >> 16u));
    }
    return max(sum - float2(0.0f, 128.0f), float2(0.0f)) * float2(1.0f / 65535.0f, 64.0f / 32511.0f);
}

inline float kiln_cloud_fine(float3 p, device const GpuEnvHeader& eh, device const float4* env_pix) {
    float3 q = (p - float3(eh.cloud_drift.xy, 0.0f)) * (32.0f / eh.cloud_above.w);
    float3 f = floor(q);
    float3 t = q - f;
    f -= 32.0f * floor(f * (1.0f / 32.0f));
    uint3 a = uint3(f) & 31u;
    uint3 b = (a + 1u) & 31u;
    uint at = as_type<uint>(eh.cloud_sun.w) * 4u;
    float sum = 0.0f;
    for (uint k = 0u; k < 8u; ++k) {
        uint x = (k & 1u) != 0u ? b.x : a.x, y = (k & 2u) != 0u ? b.y : a.y, z = (k & 4u) != 0u ? b.z : a.z;
        float s = ((k & 1u) != 0u ? t.x : 1.0f - t.x) * ((k & 2u) != 0u ? t.y : 1.0f - t.y) * ((k & 4u) != 0u ? t.z : 1.0f - t.z);
        uint i = at + ((z << 10u) | (y << 5u) | x);
        sum += s * env_pix[i >> 2u][i & 3u];
    }
    return sum;
}

// Light lost per metre where the shape is `s`.
inline float kiln_cloud_lost(float s, float h) { return KILN_CLOUD_LOST * smoothstep(0.0f, 1.0f / 3.0f, s) * (0.4f + 0.6f * h); }

inline float kiln_cloud_lobe(float c, float g) {
    float b = max(1.0f + g * g - 2.0f * g * c, 1e-4f);
    return (1.0f - g * g) / (4.0f * PI * b * sqrt(b));
}

// The clear sky behind the clouds, from its table of 97 angles from the sun's side by 256 heights.
inline float3 kiln_clear_sky(float3 d, device const GpuEnvHeader& eh, device const float4* env_pix) {
    float up = asin(clamp(d.z, -1.0f, 1.0f)) * (2.0f * INV_PI);
    float v = clamp((sign(up) * sqrt(abs(up)) + 1.0f) * 128.0f - 0.5f, 0.0f, 255.0f);
    float2 e = d.xy, s = eh.cloud_sun.xy;
    float l = length(e) * length(s);
    float around = l > 1e-9f ? acos(clamp(dot(e, s) / l, -1.0f, 1.0f)) : 0.0f;
    float u = clamp(sqrt(around * INV_PI) * 96.0f, 0.0f, 96.0f);
    uint i = min(uint(u), 95u), j = min(uint(v), 254u);
    float2 f = float2(u - float(i), v - float(j));
    uint at = as_type<uint>(eh.cloud_light.w) + j * 97u + i;
    return mix(mix(env_pix[at].xyz, env_pix[at + 1u].xyz, f.x), mix(env_pix[at + 97u].xyz, env_pix[at + 98u].xyz, f.x), f.y);
}

// Where a ray from height `z` that climbs by `up` is lower than `h` over the round Earth: from .x to .y.
inline float2 kiln_cloud_below(float z, float up, float h, float far) {
    float a = max(1.0f - up * up, 1e-12f) / (2.0f * KILN_EARTH), c = z - h;
    float d = up * up - 4.0f * a * c;
    float q = -0.5f * (up + (up < 0.0f ? -1.0f : 1.0f) * sqrt(max(d, 0.0f)));
    float r = q / a, s = q == 0.0f ? 0.0f : c / q;
    return d <= 0.0f ? float2(0.0f) : clamp(float2(min(r, s), max(r, s)), 0.0f, far);
}

struct KilnCloud {
    float3 rgb;
    float tr;
};

// What the clouds before `far` add to a ray and what they leave of the light behind them.
inline KilnCloud kiln_clouds(float3 o, float3 d, float far, uint steps, float jitter, device const GpuEnvHeader& eh, device const float4* env_pix) {
    KilnCloud r;
    r.rgb = float3(0.0f);
    r.tr = 1.0f;
    float base = eh.cloud.y, thick = eh.cloud.z;
    float2 top = kiln_cloud_below(o.z, d.z, base + thick, far), low = kiln_cloud_below(o.z, d.z, base, far), land = kiln_cloud_below(o.z, d.z, 0.0f, far);
    bool under = low.y > low.x, ends = land.y > land.x && land.x > 0.0f;
    float2 a = under ? float2(top.x, low.x) : top;
    float2 b = (under && !ends) ? float2(low.y, top.y) : float2(0.0f);
    float cs = dot(d, eh.cloud_sun.xyz);
    float4 ph = 0.88f * float4(kiln_cloud_lobe(cs, 0.8f), kiln_cloud_lobe(cs, 0.5f), kiln_cloud_lobe(cs, 0.25f), kiln_cloud_lobe(cs, 0.0f))
              + 0.12f * float4(kiln_cloud_lobe(cs, -0.24f), kiln_cloud_lobe(cs, -0.15f), kiln_cloud_lobe(cs, -0.075f), kiln_cloud_lobe(cs, 0.0f));
    ph *= float4(1.0f, 0.8f, 0.7f, 0.7f);
    float at = 0.0f, all = 0.0f;
    uint n = min(steps, 128u);
    // both pieces of the ray in one loop
    float la = max(a.y - a.x, 0.0f), lb = max(b.y - b.x, 0.0f);
    uint na = (la > 0.0f && lb > 0.0f) ? max(n / 2u, 1u) : (la > 0.0f ? n : 0u);
    float da = la / float(max(na, 1u)), db = lb / float(max(n - na, 1u));
    for (uint i = 0u; i < n && r.tr > 0.004f; ++i) {
        bool first = i < na;
        float dt = first ? da : db;
        float t = first ? a.x + (float(i) + jitter) * da : b.x + (float(i - na) + jitter) * db;
        if (dt > 0.0f) {
            float3 p = o + d * t;
            float h = (p.z + t * t * (1.0f - d.z * d.z) / (2.0f * KILN_EARTH) - base) / thick;
            float2 c = kiln_cloud_at(p.xy, h, eh, env_pix);
            if (c.x > 0.0f) {
                float near = 1.0f - min(t / (60.0f * base), 1.0f);
                float fine = near > 0.0f ? mix(0.35f, kiln_cloud_fine(p, eh, env_pix), near) : 0.35f;
                float lost = kiln_cloud_lost(c.x - KILN_CLOUD_BITE * fine * (1.0f - c.x), h);
                float tr = exp(-lost * dt);
                float part = r.tr * (1.0f - tr);
                float deep = c.y + KILN_CLOUD_CREASE * max(fine - 0.25f, 0.0f) * near;
                float sun = dot(ph, exp(-deep * float4(1.0f, 0.4f, 0.13f, 0.025f)));
                float hc = clamp(h, 0.0f, 1.0f);
                r.rgb += part * (eh.cloud_light.xyz * sun + eh.cloud_above.xyz * (0.25f + 0.75f * hc) + eh.cloud_below.xyz * ((1.0f - hc) * 0.6f));
                at += part * t;
                all += part;
                r.tr *= tr;
            }
        }
    }
    if (r.tr <= 0.004f) r.tr = 0.0f;
    if (all > 0.0f) { // far clouds sink into the sky before them
        float3 clear = exp(-eh.cloud_air.xyz * (at / all));
        r.rgb = r.rgb * clear + kiln_clear_sky(d, eh, env_pix) * (all * (1.0f - clear));
    }
    return r;
}

// The sky with its clouds along a ray that meets nothing else; `behind` is what else shines there.
inline float3 kiln_cloudy_sky(float3 o, float3 d, float3 behind, uint steps, float jitter, device const GpuEnvHeader& eh, device const float4* env_pix) {
    KilnCloud c = kiln_clouds(o, d, 1e9f, steps, jitter, eh, env_pix);
    return (c.rgb + c.tr * kiln_clear_sky(d, eh, env_pix)) * as_type<float>(eh._pad.y) + c.tr * behind;
}

// What the clouds leave of the light of lamp `l` that comes from `s` to `p`: only suns shine through them. `s` is a direction
// to any part of the sun, so that far clouds have soft shadows.
inline float kiln_cloud_shade(GpuLight l, float3 p, float3 s, device const GpuEnvHeader& eh, device const float4* env_pix) {
    float tr = 1.0f;
    if (kiln_clouds_on(eh) && int(l.pos_kind.w + 0.5f) == 0 && s.z > 0.0f && p.z < eh.cloud.y + eh.cloud.z) {
        float2 q = p.xy + s.xy * (max(eh.cloud.y - p.z, 0.0f) / max(s.z, 0.1f));
        float depth = kiln_cloud_at(q, clamp((p.z - eh.cloud.y) / eh.cloud.z, 0.0f, 1.0f), eh, env_pix).y;
        tr = 0.7f * exp(-depth) + 0.3f * exp(-0.3f * depth);
    }
    return tr;
}

// kiln patch k123: haze by height above the ground (Kiln `world fog_over=`). Behind the pixels of the sky lies a map of
// 128 x 128 heights (crates/kiln-render/src/fog.rs), with straight lines between them and the edge's height outside.
#define KILN_LAND 128u
#define KILN_LAND_PIECES 64u
inline bool kiln_land_on(device const GpuEnvHeader& eh) { return KILN_ALSO(land, as_type<uint>(eh.land.x) != 0u); }

// Height of `p` above the ground.
inline float kiln_above(float3 p, device const GpuEnvHeader& eh, device const float4* env_pix) {
    float2 q = clamp((p.xy - eh.land_map.xy) * eh.land_map.zw, float2(0.0f), float2(float(KILN_LAND - 1u)));
    uint2 a = min(uint2(q), uint2(KILN_LAND - 2u));
    float2 f = q - float2(a);
    uint i = as_type<uint>(eh.land.x) * 4u + a.y * KILN_LAND + a.x, j = i + KILN_LAND;
    float lo = mix(env_pix[i >> 2u][i & 3u], env_pix[(i + 1u) >> 2u][(i + 1u) & 3u], f.x);
    float hi = mix(env_pix[j >> 2u][j & 3u], env_pix[(j + 1u) >> 2u][(j + 1u) & 3u], f.x);
    return p.z - mix(lo, hi, f.y);
}

// The optical depth of a piece of a ray, `len` long, over which the height above the ground goes evenly from `ha` to `hb`,
// and in `at` where it reaches `want`, if it does.
inline float kiln_land_piece(float ha, float hb, float len, float want, device const GpuEnvHeader& eh, thread float& at) {
    float d0 = eh.vol_sigma.w, k = eh.vol_params.z, z0 = eh.vol_params.w;
    float xa = max(ha - z0, 0.0f), xb = max(hb - z0, 0.0f);
    bool from_low = ha <= z0;
    // the share of it that lies where the haze thins out; the rest has the full density
    float up = clamp((xa + xb) / max(abs(hb - ha), 1e-6f), 0.0f, 1.0f) * len;
    up = (from_low != (hb <= z0)) ? up : from_low ? 0.0f : len;
    float low = len - up;
    float kd = k * (xb - xa), ra = d0 * exp(-k * xa);
    float thin = (abs(kd) < 1e-3f) ? ra * (1.0f - 0.5f * kd) * up : up * (ra - d0 * exp(-k * xb)) / kd;
    float full = d0 * low;
    // the same the other way round
    float w = from_low ? want - full : want;
    float slope = kd / max(up, 1e-6f);
    float back = (abs(kd) < 1e-3f) ? w / max(ra, 1e-12f) : -log(max(1.0f - w * slope / max(ra, 1e-12f), 1e-7f)) / slope;
    float x = clamp(back, 0.0f, up);
    at = from_low ? ((want <= full) ? want / d0 : low + x) : ((want <= thin) ? x : up + (want - thin) / d0);
    return full + thin;
}

// Which part of the ray lies below the height where there is no haze left above the highest ground, and in how many pieces
// to look at it: one for two cells of the map.
inline uint kiln_land_clip(float3 o, float3 d, device const GpuEnvHeader& eh, thread float& a, thread float& b) {
    float z = eh.land.y - o.z;
    if (d.z > 1e-7f) b = min(b, z / d.z);
    else if (d.z < -1e-7f) a = max(a, z / d.z);
    else if (z < 0.0f) b = a;
    b = max(b, a);
    return clamp(uint(min(0.5f * length(d.xy * eh.land_map.zw) * (b - a), 1e3f)) + 1u, 2u, KILN_LAND_PIECES);
}

// The optical depth of the haze from `a` to `b`, and in `at` where it reaches `want` (`b` if it does not).
inline float kiln_land_depth(float3 o, float3 d, float a, float b, float want, device const GpuEnvHeader& eh, device const float4* env_pix, thread float& at) {
    float tau = 0.0f;
    at = b;
    uint n = kiln_land_clip(o, d, eh, a, b);
    if (b > a) {
        float dt = (b - a) / float(n), h0 = kiln_above(o + d * a, eh, env_pix);
        bool open = true;
        for (uint i = 0u; i < KILN_LAND_PIECES && i < n && open; ++i) {
            float s = a + dt * float(i), x = 0.0f;
            float h1 = kiln_above(o + d * (s + dt), eh, env_pix);
            float part = kiln_land_piece(h0, h1, dt, want - tau, eh, x);
            open = tau + part < want;
            if (!open) at = s + min(x, dt);
            tau = open ? tau + part : want;
            h0 = h1;
        }
    }
    return tau;
}

struct KilnSteps { float at[24]; };

// Fast mode: the ends of `steps` steps from `a` to `b` that hold equal shares of `all`, the light the haze scatters.
inline void kiln_land_shares(float3 o, float3 d, float a, float b, uint steps, float all, device const GpuEnvHeader& eh, device const float4* env_pix, thread KilnSteps& ends) {
    for (uint s = 0u; s < 24u; ++s) ends.at[s] = b;
    uint n = kiln_land_clip(o, d, eh, a, b);
    if (b > a) {
        float dt = (b - a) / float(n), h0 = kiln_above(o + d * a, eh, env_pix), h1 = kiln_above(o + d * (a + dt), eh, env_pix), tau = 0.0f;
        uint i = 0u, s = 0u;
        for (uint g = 0u; g < KILN_LAND_PIECES + 24u && i < n && s + 1u < steps && s < 24u; ++g) {
            float want = -log(1.0f - 0.999f * all * float(s + 1u) / float(steps)), x = 0.0f;
            float part = kiln_land_piece(h0, h1, dt, want - tau, eh, x);
            if (tau + part >= want) {
                ends.at[s] = a + dt * float(i) + clamp(x, 0.0f, dt);
                s += 1u;
            } else {
                tau += part;
                i += 1u;
                h0 = h1;
                h1 = kiln_above(o + d * (a + dt * float(i + 1u)), eh, env_pix);
            }
        }
    }
}
#endif

inline float vol_density_at(float3 p, device const GpuEnvHeader& eh, device const float4* env_pix) {
    float d0 = eh.vol_sigma.w;
    float k = eh.vol_params.z;
    if (k <= 1e-5f) return d0;
    float z = p.z;
#ifdef KILN_RICH
    if (kiln_land_on(eh)) z = kiln_above(p, eh, env_pix);
#endif
    float h = max(z - eh.vol_params.w, 0.0f);
    return d0 * exp(-k * h);
}

inline float vol_optical_depth_above(float z_start, float z_end, float len, float d0, float k, float z0) {
    float dz_k = k * (z_end - z_start);
    if (abs(dz_k) < 1e-4f) {
        float zm = 0.5f * (z_start + z_end);
        return d0 * exp(-k * max(zm - z0, 0.0f)) * len;
    }
    float ea = exp(-k * max(z_start - z0, 0.0f));
    float eb = exp(-k * max(z_end - z0, 0.0f));
    return d0 * len * (ea - eb) / dz_k;
}

// kiln patch k72: the fog box (Kiln `world fog_min= fog_max=`, Blender's Principled Volume cube). The ray segment
// [0, t] is clipped to the box (slab test); outside it the air is clear. Unbounded media keep [0, t].
inline bool vol_clip(float3 o, float3 d, float t, device const GpuEnvHeader& eh, thread float& t0, thread float& t1) {
    t0 = 0.0f;
    t1 = min(t, eh.vol_params.y); // kiln patch k86: how far this fog reaches; bodies of fog have ends of their own
    if (eh.vol_box_min.w < 0.5f) return t1 > t0;
    float3 dd = float3(abs(d.x) < 1e-12f ? 1e-12f : d.x, abs(d.y) < 1e-12f ? 1e-12f : d.y,
                       abs(d.z) < 1e-12f ? 1e-12f : d.z);
    float3 a = (eh.vol_box_min.xyz - o) / dd;
    float3 b = (eh.vol_box_max.xyz - o) / dd;
    float3 lo = min(a, b);
    float3 hi = max(a, b);
    t0 = max(t0, max(max(lo.x, lo.y), lo.z));
    t1 = min(t1, min(min(hi.x, hi.y), hi.z));
    return t1 > t0;
}

inline float vol_optical_depth_seg(float3 o, float3 d, float t, device const GpuEnvHeader& eh) {
    float d0 = eh.vol_sigma.w;
    if (d0 <= 1e-6f || t <= 0.0f) return 0.0f;
    float k = eh.vol_params.z;
    if (k <= 1e-5f) return d0 * t;
    float z0 = eh.vol_params.w;
    float za = o.z;
    float zb = o.z + d.z * t;
    if (za <= z0 && zb <= z0) return d0 * t;
    if (za >= z0 && zb >= z0) return vol_optical_depth_above(za, zb, t, d0, k, z0);
    float t_cross = clamp((z0 - za) / d.z, 0.0f, t);
    if (za < z0) {
        return d0 * t_cross + vol_optical_depth_above(z0, zb, t - t_cross, d0, k, z0);
    }
    return vol_optical_depth_above(za, z0, t_cross, d0, k, z0) + d0 * (t - t_cross);
}

inline float vol_optical_depth(float3 o, float3 d, float t, device const GpuEnvHeader& eh, device const float4* env_pix) {
    float t0, t1;
    if (eh.vol_sigma.w <= 1e-6f || !vol_clip(o, d, t, eh, t0, t1)) return 0.0f;
#ifdef KILN_RICH
    float at = 0.0f;
    if (kiln_land_on(eh)) return kiln_land_depth(o, d, t0, t1, 1e9f, eh, env_pix, at); // k123
#endif
    return vol_optical_depth_seg(o + d * t0, d, t1 - t0, eh);
}

inline float vol_invert_above(float z_start, float dz, float target_tau, float max_len, float d0, float k, float z0) {
    float rho_a = d0 * exp(-k * max(z_start - z0, 0.0f));
    if (rho_a <= 1e-9f) return max_len;
    float kd = k * dz;
    if (abs(kd) < 1e-5f) return clamp(target_tau / rho_a, 1e-5f, max_len);
    float arg = max(1.0f - target_tau * kd / rho_a, 1e-7f);
    return clamp(-log(arg) / kd, 1e-5f, max_len);
}

inline bool vol_sample_free_flight_seg(
    float3 o,
    float3 d,
    float t_seg,
    float u,
    device const GpuEnvHeader& eh,
    thread float& t_vol
) {
    float d0 = eh.vol_sigma.w;
    if (d0 <= 1e-6f || t_seg <= 1e-6f) return false;
    float xi = -log(max(1.0f - clamp(u, 0.0f, 0.999999f), 1e-7f));
    float tau_tot = vol_optical_depth_seg(o, d, t_seg, eh);
    if (xi >= tau_tot) return false;
    float k = eh.vol_params.z;
    if (k <= 1e-5f) {
        t_vol = clamp(xi / d0, 1e-5f, t_seg);
        return true;
    }
    float z0 = eh.vol_params.w;
    float za = o.z;
    float zb = o.z + d.z * t_seg;
    float tv;
    if (za <= z0 && zb <= z0) {
        tv = xi / d0;
    } else if (za >= z0 && zb >= z0) {
        tv = vol_invert_above(za, d.z, xi, t_seg, d0, k, z0);
    } else {
        float t_cross = clamp((z0 - za) / d.z, 0.0f, t_seg);
        if (za < z0) {
            float tau1 = d0 * t_cross;
            tv = (xi <= tau1)
                ? (xi / d0)
                : (t_cross + vol_invert_above(z0, d.z, xi - tau1, t_seg - t_cross, d0, k, z0));
        } else {
            float tau1 = vol_optical_depth_above(za, z0, t_cross, d0, k, z0);
            tv = (xi <= tau1)
                ? vol_invert_above(za, d.z, xi, t_cross, d0, k, z0)
                : (t_cross + (xi - tau1) / d0);
        }
    }
    t_vol = clamp(tv, 1e-5f, t_seg);
    return true;
}

inline bool vol_sample_free_flight(
    float3 o,
    float3 d,
    float t_seg,
    float u,
    device const GpuEnvHeader& eh, device const float4* env_pix,
    thread float& t_vol
) {
    float t0, t1;
    if (eh.vol_sigma.w <= 1e-6f || !vol_clip(o, d, t_seg, eh, t0, t1)) return false;
#ifdef KILN_RICH
    if (kiln_land_on(eh)) { // k123
        float want = -log(max(1.0f - clamp(u, 0.0f, 0.999999f), 1e-7f));
        return kiln_land_depth(o, d, t0, t1, want, eh, env_pix, t_vol) >= want;
    }
#endif
    if (!vol_sample_free_flight_seg(o + d * t0, d, t1 - t0, u, eh, t_vol)) return false;
    t_vol += t0;
    return true;
}

inline bool vol_sample_truncated(
    float3 o,
    float3 d,
    float t_seg,
    float u,
    device const GpuEnvHeader& eh, device const float4* env_pix,
    thread float& t_vol,
    thread float& out_tr
) {
    float d0 = eh.vol_sigma.w;
    if (d0 <= 1e-6f || t_seg <= 1e-6f) {
        out_tr = 1.0f;
        return false;
    }
    float tau_tot = vol_optical_depth(o, d, t_seg, eh, env_pix);
    out_tr = exp(-tau_tot);
    float scatter_prob = 1.0f - out_tr;
    if (scatter_prob <= 1e-6f) return false;
    // Sample truncated exponential conditioned on scattering in [0, t_seg]
    float u_eff = clamp(u, 0.0f, 0.999999f) * scatter_prob;
    return vol_sample_free_flight(o, d, t_seg, u_eff, eh, env_pix, t_vol);
}

inline float vol_eval_hg(float cos_theta, float g) {
    float gc = clamp(g, -0.95f, 0.95f);
    float g2 = gc * gc;
    float denom = max(1.0f + g2 - 2.0f * gc * clamp(cos_theta, -1.0f, 1.0f), 1e-5f);
    return (1.0f - g2) / (4.0f * PI * denom * sqrt(denom));
}

inline float3 vol_sample_hg(float3 ray_d, float g, float2 u) {
    float gc = clamp(g, -0.95f, 0.95f);
    float cos_t;
    if (abs(gc) < 1e-3f) {
        cos_t = 1.0f - 2.0f * u.x;
    } else {
        float s = (1.0f - gc * gc) / max(1.0f - gc + 2.0f * gc * u.x, 1e-5f);
        cos_t = clamp((1.0f + gc * gc - s * s) / (2.0f * gc), -1.0f, 1.0f);
    }
    float sin_t = sqrt(max(1.0f - cos_t * cos_t, 0.0f));
    float phi = TAU * u.y;
    float3 t_b, b_b;
    make_onb(ray_d, t_b, b_b);
    return normalize(t_b * (sin_t * cos(phi)) + b_b * (sin_t * sin(phi)) + ray_d * cos_t);
}

// ---- kiln patch k86: fog bodies, uneven fog, height fog -------------------------------------------------------------
// Trace half (needs the ray and the rng): kiln_vol_event, kiln_vol_camera, kiln_vol_tr. Shade half (needs the event):
// kiln_vol_light. The path carries one more value: how often it has scattered in fog.
//
struct KilnVolEvent {
    float t;       // distance of the scatter event
    float w;       // weight of the sample (1 for tracked events)
    float g;       // anisotropy there
    float3 albedo; // scattering colour there
    float3 emit;   // emitted radiance per extinction
    bool lamp;     // kiln patch s03: a lamp of its own lights the scene with this light
};

inline void kiln_vol_world_event(float t, device const GpuEnvHeader& eh, thread KilnVolEvent& ev) {
    ev.t = t;
    ev.g = eh.vol_params.x;
    ev.albedo = eh.vol_sigma.xyz;
    ev.emit = eh.vol_emit.xyz / max(eh.vol_sigma.w, 1e-6f);
    ev.lamp = false;
}

#ifdef KILN_RICH
// kv_final .. kv_perlin adapted from Cycles (util/hash.h, kernel/svm/noise.h):
//   SPDX-FileCopyrightText: 2009-2010 Sony Pictures Imageworks Inc., et al. All Rights Reserved.
//   SPDX-FileCopyrightText: 2011-2022 Blender Foundation
//   SPDX-License-Identifier: BSD-3-Clause (adapted code from Open Shading Language; text in LICENSES)
inline uint kv_rot(uint x, uint k) { return (x << k) | (x >> (32u - k)); }

inline uint kv_hash3(uint kx, uint ky, uint kz) {
    uint a = 0xdeadbeefu + (3u << 2u) + 13u, b = a, c = a;
    c += kz; b += ky; a += kx;
    c ^= b; c -= kv_rot(b, 14u);
    a ^= c; a -= kv_rot(c, 11u);
    b ^= a; b -= kv_rot(a, 25u);
    c ^= b; c -= kv_rot(b, 16u);
    a ^= c; a -= kv_rot(c, 4u);
    b ^= a; b -= kv_rot(a, 14u);
    c ^= b; c -= kv_rot(b, 24u);
    return c;
}

inline float kv_grad3(uint hash, float x, float y, float z) {
    uint h = hash & 15u;
    float u = h < 8u ? x : y;
    float vt = ((h == 12u) || (h == 14u)) ? x : z;
    float v = h < 4u ? y : vt;
    return ((h & 1u) != 0u ? -u : u) + ((h & 2u) != 0u ? -v : v);
}

inline float kv_perlin(float3 p) {
    float3 fl = floor(p);
    float3 f = p - fl;
    uint x = uint(int(fl.x)), y = uint(int(fl.y)), z = uint(int(fl.z));
    float3 u = f * f * f * (f * (f * 6.0f - 15.0f) + 10.0f);
    float a = mix(kv_grad3(kv_hash3(x, y, z), f.x, f.y, f.z), kv_grad3(kv_hash3(x + 1u, y, z), f.x - 1.0f, f.y, f.z), u.x);
    float b = mix(kv_grad3(kv_hash3(x, y + 1u, z), f.x, f.y - 1.0f, f.z), kv_grad3(kv_hash3(x + 1u, y + 1u, z), f.x - 1.0f, f.y - 1.0f, f.z), u.x);
    float c = mix(kv_grad3(kv_hash3(x, y, z + 1u), f.x, f.y, f.z - 1.0f), kv_grad3(kv_hash3(x + 1u, y, z + 1u), f.x - 1.0f, f.y, f.z - 1.0f), u.x);
    float d = mix(kv_grad3(kv_hash3(x, y + 1u, z + 1u), f.x, f.y - 1.0f, f.z - 1.0f), kv_grad3(kv_hash3(x + 1u, y + 1u, z + 1u), f.x - 1.0f, f.y - 1.0f, f.z - 1.0f), u.x);
    return 0.982f * mix(mix(a, b, u.y), mix(c, d, u.y), u.z);
}

// Density factor: Blender's Noise Texture (fBM, detail 2, roughness 0.5, lacunarity 2, normalized) through a smooth
// Map Range 0.35..0.65 -> 0..2; mean about 1, at most 1 + amount.
inline float kv_noise(float3 p, float3 drift, float inv_size, float amount) {
    float n = 1.0f;
    if (amount > 0.0f) {
        float3 q = (p - drift) * inv_size;
        float sum = kv_perlin(q) + 0.5f * kv_perlin(2.0f * q) + 0.25f * kv_perlin(4.0f * q);
        float f = clamp((0.5f * sum / 1.75f + 0.5f - 0.35f) / 0.3f, 0.0f, 1.0f);
        n = mix(1.0f, 2.0f * f * f * (3.0f - 2.0f * f), amount);
    }
    return n;
}

inline bool kiln_vol_on(device const GpuEnvHeader& eh) { return eh.vol_sigma.w > 1e-6f || KILN_ALSO(bodies, eh.vol_more.y > 0.5f); }
// Only an even or height fog in the world: jolteon's analytic code does it all.
inline bool kiln_vol_plain(device const GpuEnvHeader& eh) { return KILN_SURE(bodies, eh.vol_more.y < 0.5f) && KILN_SURE(uneven, eh.vol_noise.w <= 0.0f); }

inline float kiln_world_noise(float3 p, device const GpuEnvHeader& eh) {
    if (!KILN_PART(uneven)) return 1.0f;
    return kv_noise(p, eh.vol_noise.xyz, eh.vol_more.x, eh.vol_noise.w);
}

inline float3 kiln_body_unit(uint i, float3 p, float w, device const GpuEnvHeader& eh) {
    return float3(dot(eh.vol_body[i].r0.xyz, p) + w * eh.vol_body[i].r0.w,
                  dot(eh.vol_body[i].r1.xyz, p) + w * eh.vol_body[i].r1.w,
                  dot(eh.vol_body[i].r2.xyz, p) + w * eh.vol_body[i].r2.w);
}

// kiln patch s03: a body of shape 4 is a box of cells with smoke and heat (`KilnGrid`). They follow the environment
// block in its buffer, which Vulkan binds a second time as words.
inline uint kv_word(uint i, device const GpuEnvHeader& eh) {
#if defined(KV_TAIL)
    return kv_tail[476u + i];
#elif defined(KV_NO_TAIL)
    return 0u;
#else
    return ((device const uint*)&eh)[476u + i];
#endif
}

inline bool kiln_body_grid(uint i, device const GpuEnvHeader& eh) { return eh.vol_body[i].par.y > 3.5f; }

// Extinction of the smoke (1/m) and heat at a point in the box.
inline float2 kiln_grid_at(uint i, float3 p, device const GpuEnvHeader& eh) {
    uint at = uint(eh.vol_body[i].nse.x) + 48u, size = uint(eh.vol_body[i].nse.y);
    uint3 n = uint3(size & 255u, (size >> 8u) & 255u, size >> 16u) + 1u;
    float3 x = clamp((kiln_body_unit(i, p, 1.0f, eh) * 0.5f + 0.5f) * float3(n) - 0.5f, float3(0.0f), float3(n - 1u));
    uint3 a = min(uint3(x), n - 1u), b = min(a + 1u, n - 1u);
    float3 f = x - float3(a);
    float2 sum = float2(0.0f);
    for (uint c = 0u; c < 8u; ++c) {
        uint3 q = uint3((c & 1u) != 0u ? b.x : a.x, (c & 2u) != 0u ? b.y : a.y, (c & 4u) != 0u ? b.z : a.z);
        float w = ((c & 1u) != 0u ? f.x : 1.0f - f.x) * ((c & 2u) != 0u ? f.y : 1.0f - f.y) * ((c & 4u) != 0u ? f.z : 1.0f - f.z);
        uint k = (q.z * n.y + q.y) * n.x + q.x;
        uint v = kv_word(at + (k >> 1u), eh) >> ((k & 1u) * 16u);
        float2 s = float2(float(v & 255u), float((v >> 8u) & 255u)) / 255.0f;
        sum += w * s * s;
    }
    return sum * eh.vol_body[i].nse.zw;
}

// Light per metre of gas so hot.
inline float3 kiln_grid_glow(uint i, float heat, device const GpuEnvHeader& eh) {
    float h = clamp(heat, 0.0f, 1.0f) * 15.0f;
    uint k = min(uint(h), 14u), at = uint(eh.vol_body[i].nse.x) + 3u * k;
    float3 a = float3(as_type<float>(kv_word(at, eh)), as_type<float>(kv_word(at + 1u, eh)), as_type<float>(kv_word(at + 2u, eh)));
    float3 b = float3(as_type<float>(kv_word(at + 3u, eh)), as_type<float>(kv_word(at + 4u, eh)), as_type<float>(kv_word(at + 5u, eh)));
    return mix(a, b, h - float(k));
}

// Extinction at a point, the share of the light it scatters and the light it sends per extinction.
inline float kiln_grid_mix(uint i, float3 p, device const GpuEnvHeader& eh, thread float3& albedo, thread float3& emit) {
    float2 v = kiln_grid_at(i, p, eh);
    float sigma = v.x + v.y * eh.vol_body[i].par.z;
    float inv = 1.0f / max(sigma, 1e-6f);
    albedo = eh.vol_body[i].col.xyz * (v.x * inv);
    emit = kiln_grid_glow(i, v.y, eh) * inv;
    return sigma;
}

// The part t0..t1 of the ray inside body `i`.
inline bool kiln_body_clip(uint i, float3 o, float3 d, float t, device const GpuEnvHeader& eh, thread float& t0, thread float& t1) {
    float3 qo = kiln_body_unit(i, o, 1.0f, eh);
    float3 qd = kiln_body_unit(i, d, 0.0f, eh);
    float shape = eh.vol_body[i].par.y;
    t0 = 0.0f;
    t1 = t;
    float3 dd = float3(abs(qd.x) < 1e-9f ? 1e-9f : qd.x, abs(qd.y) < 1e-9f ? 1e-9f : qd.y, abs(qd.z) < 1e-9f ? 1e-9f : qd.z);
    float3 a = (-1.0f - qo) / dd;
    float3 b = (1.0f - qo) / dd;
    float3 lo = min(a, b);
    float3 hi = max(a, b);
    bool box = shape < 0.5f || shape > 2.5f;
    if (box) {
        t0 = max(t0, max(lo.x, lo.y));
        t1 = min(t1, min(hi.x, hi.y));
    }
    if (box || shape > 1.5f) {
        t0 = max(t0, lo.z);
        t1 = min(t1, hi.z);
    }
    if (!box) {
        float mz = (shape > 1.5f) ? 0.0f : 1.0f;
        float3 mo = float3(qo.x, qo.y, qo.z * mz);
        float3 md = float3(qd.x, qd.y, qd.z * mz);
        float A = max(dot(md, md), 1e-18f);
        float B = dot(mo, md);
        float disc = B * B - A * (dot(mo, mo) - 1.0f);
        float r = sqrt(max(disc, 0.0f));
        t0 = max(t0, (-B - r) / A);
        t1 = (disc > 0.0f) ? min(t1, (-B + r) / A) : -1.0f;
    }
    return t1 > t0 + 1e-6f;
}

// kiln patch k102: the density in a grid (particles drawn as fog), 0..1, at `q` in -1..1. Cells lie x fastest, four to a
// float4, behind the pixels of the sky; between their middles the density is trilinear, as in Blender's volumes.
inline float kiln_grid_cell(uint at, device const float4* env_pix) { return env_pix[at >> 2u][at & 3u]; }

#ifdef KILN_RICH
// kiln patch k120: Gaussian splats. The CPU has projected and sorted them for this camera and listed them per tile
// (crates/kiln-render/src/splats.rs); behind the pixels of the sky lie a head, where each tile's list starts, the splats
// and the lists.
struct KilnSplats {
    float3 rgb;  // what they add, linear
    float tr;    // the share of what is behind them that is still seen
    float depth; // along the camera's axis
};

inline uint kiln_word(device const float4* env_pix, uint at, uint i) { return as_type<uint>(env_pix[at + (i >> 2u)][i & 3u]); }

// The share of a bell curve that lies below `x` standard deviations.
inline float kiln_below(float x) { return 1.0f / (1.0f + exp(-1.702f * clamp(x, -20.0f, 20.0f))); }

inline bool kiln_splats_on(device const GpuEnvHeader& eh) { return KILN_ALSO(splats, as_type<uint>(eh.glow_info.w) != 0u); }

// The splats at `p` (px of the picture) whose depth lies between z0 and z1.
inline KilnSplats kiln_splats(device const GpuEnvHeader& eh, device const float4* env_pix, float2 p, float z0, float z1) {
    KilnSplats o;
    uint at = as_type<uint>(eh.glow_info.w);
    uint2 n = uint2(kiln_word(env_pix, at, 0u), kiln_word(env_pix, at, 1u));
    uint splats = at + kiln_word(env_pix, at, 2u), lists = at + kiln_word(env_pix, at, 3u);
    uint2 t = min(uint2(max(p, float2(0.0f))) / 8u, n - 1u);
    uint tile = t.y * n.x + t.x;
    uint first = kiln_word(env_pix, at + 1u, tile), last = kiln_word(env_pix, at + 1u, tile + 1u);
    float3 c = float3(0.0f);
    float tr = 1.0f, z_sum = 0.0f;
    for (uint i = first; i < last && tr > 0.002f; ++i) {
        uint k = splats + 3u * kiln_word(env_pix, lists, i);
        float4 a = env_pix[k], b = env_pix[k + 1u], e = env_pix[k + 2u];
        float2 d = p - a.xy;
        float q = a.z * d.x * d.x + 2.0f * a.w * d.x * d.y + b.x * d.y * d.y;
        if (q < e.y) {
            uint rg = as_type<uint>(e.z), ba = as_type<uint>(e.w);
            float z = b.y + dot(b.zw, d);
            float w = float(ba >> 16u) * (1.0f / 65535.0f) * exp(-0.5f * q) * max(kiln_below((z1 - z) / e.x) - kiln_below((z0 - z) / e.x), 0.0f);
            c += (tr * w) * float3(float(rg & 0xFFFFu), float(rg >> 16u), float(ba & 0xFFFFu));
            z_sum += tr * w * z;
            tr *= 1.0f - w;
        }
    }
    float full = 1.0f - tr;
    // they were trained to be laid over each other in display values
    float3 s = c * (4.0f / 65535.0f) / max(full, 1e-6f);
    s = float3(s.x <= 0.04045f ? s.x / 12.92f : pow((s.x + 0.055f) / 1.055f, 2.4f),
               s.y <= 0.04045f ? s.y / 12.92f : pow((s.y + 0.055f) / 1.055f, 2.4f),
               s.z <= 0.04045f ? s.z / 12.92f : pow((s.z + 0.055f) / 1.055f, 2.4f));
    o.rgb = s * full;
    o.tr = tr;
    o.depth = z_sum / max(full, 1e-6f);
    return o;
}
#endif

inline float kiln_grid(uint i, float3 q, device const GpuEnvHeader& eh, device const float4* env_pix) {
    uint c = uint(eh.vol_body[i].par.z);
    uint3 n = uint3((c & 63u) + 1u, ((c >> 6u) & 63u) + 1u, ((c >> 12u) & 63u) + 1u);
    float3 p = clamp((q * 0.5f + 0.5f) * float3(n) - 0.5f, float3(0.0f), float3(n - 1u));
    uint3 a = min(uint3(p), n - 1u);
    uint3 b = min(a + 1u, n - 1u);
    float3 f = p - float3(a);
    uint base = uint(eh.vol_box_max.w) * 4096u + (c >> 18u) * 262144u;
    uint y0 = base + n.x * (a.y + n.y * a.z), y1 = base + n.x * (b.y + n.y * a.z);
    uint z0 = base + n.x * (a.y + n.y * b.z), z1 = base + n.x * (b.y + n.y * b.z);
    float lo = mix(mix(kiln_grid_cell(y0 + a.x, env_pix), kiln_grid_cell(y0 + b.x, env_pix), f.x),
                   mix(kiln_grid_cell(y1 + a.x, env_pix), kiln_grid_cell(y1 + b.x, env_pix), f.x), f.y);
    float hi = mix(mix(kiln_grid_cell(z0 + a.x, env_pix), kiln_grid_cell(z0 + b.x, env_pix), f.x),
                   mix(kiln_grid_cell(z1 + a.x, env_pix), kiln_grid_cell(z1 + b.x, env_pix), f.x), f.y);
    return mix(lo, hi, f.z);
}

inline bool kiln_body_even(uint i, device const GpuEnvHeader& eh) {
    return eh.vol_body[i].par.y < 2.5f && eh.vol_body[i].par.z <= 0.0f && eh.vol_body[i].par.w <= 0.0f;
}

// Density at a point known to lie inside.
inline float kiln_body_density(uint i, float3 p, device const GpuEnvHeader& eh, device const float4* env_pix) {
    if (kiln_body_grid(i, eh)) {
        float2 v = kiln_grid_at(i, p, eh);
        return v.x + v.y * eh.vol_body[i].par.z;
    }
    float s = 1.0f, soft = eh.vol_body[i].par.z, shape = eh.vol_body[i].par.y;
    if (shape > 2.5f) {
        s = kiln_grid(i, kiln_body_unit(i, p, 1.0f, eh), eh, env_pix);
    } else if (soft > 0.0f) {
        float3 q = abs(kiln_body_unit(i, p, 1.0f, eh));
        float e = (shape < 0.5f) ? 1.0f - max(max(q.x, q.y), q.z)
                : (shape < 1.5f) ? 1.0f - length(q)
                                 : min(1.0f - length(q.xy), 1.0f - q.z);
        s = smoothstep(0.0f, soft, e);
    }
    return eh.vol_body[i].col.w * s * kv_noise(p, eh.vol_body[i].nse.xyz, eh.vol_body[i].nse.w, eh.vol_body[i].par.w);
}

// kiln patch k102: a grid is mostly empty, so its light is looked for in 24 steps between `t0` and `t1`. Returns about the
// share of light it scatters towards the ray; `t` = a distance picked by `u` where that light comes from, `inv` = 1 / pdf.
inline float kiln_grid_walk(uint i, float3 o, float3 d, float t0, float t1, float jit, float u, device const GpuEnvHeader& eh, device const float4* env_pix, thread float& t, thread float& inv) {
    float w[24];
    float dt = (t1 - t0) / 24.0f, tr = 1.0f, sum = 0.0f;
    for (uint k = 0u; k < 24u; ++k) {
        float a = exp(-kiln_body_density(i, o + d * (t0 + (float(k) + jit) * dt), eh, env_pix) * dt);
        w[k] = tr * (1.0f - a);
        sum += w[k];
        tr *= a;
    }
    float least = 0.05f * sum / 24.0f + 1e-6f, all = sum + 24.0f * least; // no step is left out: smoke can lie between two looks
    float x = u * all, part = least + w[23], left = 0.5f;
    uint at = 23u;
    bool open = true;
    for (uint k = 0u; k < 24u; ++k) {
        float p = w[k] + least;
        if (open && x < p) {
            open = false;
            at = k;
            part = p;
            left = x / p;
        }
        x -= p;
    }
    t = t0 + (float(at) + left) * dt;
    inv = dt * all / part;
    return sum;
}

// Steps for a ray of length `len` through a grid: one a cell. Tracking with the grid's peak density takes hundreds of them where
// smoke is dense in one place, and what lay behind the last allowed one cast no shadow.
inline uint kiln_grid_steps(uint i, float3 d, float len, device const GpuEnvHeader& eh) {
    uint c = uint(eh.vol_body[i].par.z), s = uint(eh.vol_body[i].nse.y);
    float3 n = float3(float((c & 63u) + 1u), float(((c >> 6u) & 63u) + 1u), float(((c >> 12u) & 63u) + 1u));
    if (kiln_body_grid(i, eh)) n = float3(float((s & 255u) + 1u), float(((s >> 8u) & 255u) + 1u), float((s >> 16u) + 1u)); // s03
    return clamp(uint(ceil(length(kiln_body_unit(i, d, 0.0f, eh) * n) * 0.5f * len)), 4u, 112u);
}

// Transmittance, unbiased: analytic where the density is even, ratio tracking elsewhere; a grid is summed up cell by cell.
inline float kiln_vol_tr(float3 o, float3 d, float t, device const GpuEnvHeader& eh, device const float4* env_pix, thread uint& rng) {
    float tr = 1.0f;
    if (eh.vol_sigma.w > 1e-6f) {
        if (KILN_SURE(uneven, eh.vol_noise.w <= 0.0f)) {
            tr = exp(-vol_optical_depth(o, d, t, eh, env_pix));
        } else {
            float s = 1.0f + eh.vol_noise.w, at = 0.0f, tv = 0.0f, end = min(t, eh.vol_params.y);
            bool go = true;
            for (uint k = 0u; k < 128u && go; ++k) {
                go = vol_sample_free_flight(o + d * at, d, end - at, 1.0f - pow(1.0f - min(rng_f32(rng), 0.999999f), 1.0f / s), eh, env_pix, tv);
                if (go) {
                    at += tv;
                    tr *= 1.0f - kiln_world_noise(o + d * at, eh) / s;
                    go = tr > 1e-4f;
                }
            }
        }
    }
    uint n = (KILN_PART(bodies) ? min(uint(eh.vol_more.y + 0.5f), uint(KILN_BODIES)) : 0u);
    for (uint i = 0u; i < n; ++i) {
        float t0, t1;
        if (tr > 1e-4f && kiln_body_clip(i, o, d, t, eh, t0, t1)) {
            if (kiln_body_even(i, eh)) {
                tr *= exp(-eh.vol_body[i].col.w * (t1 - t0));
            } else if (eh.vol_body[i].par.y > 2.5f) {
                uint m = kiln_grid_steps(i, d, t1 - t0, eh);
                float dt = (t1 - t0) / float(m), jit = rng_f32(rng), tau = 0.0f;
                for (uint k = 0u; k < 112u && k < m; ++k) tau += kiln_body_density(i, o + d * (t0 + (float(k) + jit) * dt), eh, env_pix);
                tr *= exp(-tau * dt);
            } else {
                float mu = eh.vol_body[i].col.w * (1.0f + eh.vol_body[i].par.w);
                float at = t0;
                for (uint k = 0u; k < 256u && at < t1 && tr > 1e-4f; ++k) {
                    at -= log(max(1.0f - rng_f32(rng), 1e-7f)) / mu;
                    if (at < t1) tr *= 1.0f - kiln_body_density(i, o + d * at, eh, env_pix) / mu;
                }
            }
        }
    }
    return tr;
}

inline void kiln_vol_body_event(uint i, float3 o, float3 d, float t, device const GpuEnvHeader& eh, thread KilnVolEvent& ev) {
    ev.t = t;
    ev.g = eh.vol_body[i].par.x;
    ev.albedo = eh.vol_body[i].col.xyz;
    ev.emit = float3(0.0f);
    ev.lamp = false;
    if (kiln_body_grid(i, eh)) {
        float3 albedo, emit;
        kiln_grid_mix(i, o + d * t, eh, albedo, emit);
        ev.albedo = albedo;
        ev.emit = emit;
        ev.lamp = true;
    }
}

#define KV_CUTS 24
// Camera rays: how much of the picture the part `cut` (of KV_CUTS) of the ray in a grid makes: its smoke and its light.
inline float kiln_grid_cut(uint i, float3 o, float3 d, float t0, float dt, uint cut, float jit, device const GpuEnvHeader& eh) {
    float3 albedo, emit;
    float sigma = kiln_grid_mix(i, o + d * (t0 + dt * (float(cut) + jit)), eh, albedo, emit);
    // a little everywhere, as the look at one point may miss some
    return dt * (sigma * (0.3f + min(max(emit.x, max(emit.y, emit.z)), 1e4f)) + 0.02f * eh.vol_body[i].col.w);
}

// First scatter or absorption event on the ray before `t_seg`: every medium is tracked on its own, the nearest wins.
inline bool kiln_vol_event(float3 o, float3 d, float t_seg, device const GpuEnvHeader& eh, device const float4* env_pix, thread uint& rng, thread KilnVolEvent& ev) {
    bool found = false;
    float best = t_seg;
    ev.w = 1.0f;
    if (eh.vol_sigma.w > 1e-6f) {
        float at = 0.0f, tv = 0.0f, s = 1.0f + eh.vol_noise.w, end = min(t_seg, eh.vol_params.y);
        bool go = true;
        for (uint k = 0u; k < 128u && go; ++k) {
            float u = rng_f32(rng);
            go = vol_sample_free_flight(o + d * at, d, end - at, (s > 1.0f) ? 1.0f - pow(1.0f - min(u, 0.999999f), 1.0f / s) : u, eh, env_pix, tv);
            if (go) {
                at += tv;
                found = (s <= 1.0f) || rng_f32(rng) * s < kiln_world_noise(o + d * at, eh);
                go = !found;
            }
        }
        if (found) {
            best = at;
            kiln_vol_world_event(at, eh, ev);
        }
    }
    uint n = (KILN_PART(bodies) ? min(uint(eh.vol_more.y + 0.5f), uint(KILN_BODIES)) : 0u);
    for (uint i = 0u; i < n; ++i) {
        float t0, t1;
        if (kiln_body_clip(i, o, d, best, eh, t0, t1)) {
            bool even = kiln_body_even(i, eh);
            float mu = eh.vol_body[i].col.w * (1.0f + eh.vol_body[i].par.w);
            float at = t0;
            bool hit = false;
            if (eh.vol_body[i].par.y > 2.5f) { // the depth at which it scatters, met cell by cell
                uint m = kiln_grid_steps(i, d, t1 - t0, eh);
                float dt = (t1 - t0) / float(m), jit = rng_f32(rng), left = -log(max(1.0f - rng_f32(rng), 1e-7f));
                for (uint k = 0u; k < 112u && k < m && !hit; ++k) {
                    float a = kiln_body_density(i, o + d * (t0 + (float(k) + jit) * dt), eh, env_pix) * dt;
                    hit = a > left;
                    if (hit) at = t0 + (float(k) + left / a) * dt;
                    left -= a;
                }
                if (!hit) at = t1;
            }
            for (uint k = 0u; k < 256u && at < t1 && !hit; ++k) {
                at -= log(max(1.0f - rng_f32(rng), 1e-7f)) / mu;
                if (at < t1) hit = even || rng_f32(rng) * mu < kiln_body_density(i, o + d * at, eh, env_pix);
            }
            if (hit) {
                best = at;
                found = true;
                kiln_vol_body_event(i, o, d, at, eh, ev);
            }
        }
    }
    return found;
}

// Camera rays: always one event where there is fog, weighted by its light share, and the transmittance to the surface
// (every sample keeps its surface, so the denoiser's buffers stay whole).
inline bool kiln_vol_camera(float3 o, float3 d, float t_seg, device const GpuEnvHeader& eh, device const float4* env_pix, thread uint& rng, thread KilnVolEvent& ev, thread float& out_tr) {
    bool found = false;
    if (kiln_vol_plain(eh)) {
        float t = 0.0f;
        found = vol_sample_truncated(o, d, t_seg, rng_f32(rng), eh, env_pix, t, out_tr);
        kiln_vol_world_event(t, eh, ev);
        ev.w = 1.0f - out_tr;
    } else {
        // Pick a medium by the light it is likely to scatter, then a distance as if its density were even.
        uint n = (KILN_PART(bodies) ? min(uint(eh.vol_more.y + 0.5f), uint(KILN_BODIES)) : 0u);
        float pw = (eh.vol_sigma.w > 1e-6f) ? 1.0f - exp(-vol_optical_depth(o, d, t_seg, eh, env_pix)) : 0.0f;
        float sum = pw, t0, t1, jit = 0.5f, g_t = 0.0f, g_inv = 0.0f;
        for (uint i = 0u; i < n; ++i) if (eh.vol_body[i].par.y > 2.5f) jit = -1.0f;
        if (jit < 0.0f) jit = rng_f32(rng); // k102: only with a grid, other scenes keep their random numbers
        for (uint i = 0u; i < n; ++i) {
            if (kiln_body_clip(i, o, d, t_seg, eh, t0, t1)) {
                sum += (eh.vol_body[i].par.y > 2.5f && !kiln_body_grid(i, eh)) ? kiln_grid_walk(i, o, d, t0, t1, jit, 0.5f, eh, env_pix, g_t, g_inv)
                                                     : 1.0f - exp(-eh.vol_body[i].col.w * (t1 - t0));
            }
        }
        float pick = rng_f32(rng) * sum, u = rng_f32(rng);
        ev.w = 0.0f;
        ev.t = 0.0f;
        if (sum > 1e-7f) {
            if (pick < pw) {
                float t = 0.0f, tr = 1.0f;
                if (vol_sample_truncated(o, d, t_seg, u, eh, env_pix, t, tr)) {
                    found = true;
                    kiln_vol_world_event(t, eh, ev);
                    // density / pdf = noise x (sum / pw) x pw / analytic transmittance
                    ev.w = kiln_world_noise(o + d * t, eh) * sum * exp(vol_optical_depth(o, d, t, eh, env_pix));
                }
            } else {
                pick -= pw;
                for (uint i = 0u; i < n; ++i) {
                    if (!found && kiln_body_clip(i, o, d, t_seg, eh, t0, t1)) {
                        float rho = eh.vol_body[i].col.w;
                        bool grid = eh.vol_body[i].par.y > 2.5f && !kiln_body_grid(i, eh); // k102; smoke has cells of its own (s03)
                        float pi = grid ? kiln_grid_walk(i, o, d, t0, t1, jit, u, eh, env_pix, g_t, g_inv) : 1.0f - exp(-rho * (t1 - t0));
                        if (pick < pi || i + 1u == n) {
                            float x = -log(max(1.0f - u * pi, 1e-7f));
                            found = true;
                            if (kiln_body_grid(i, eh)) { // where the gas is, found by looking along the ray
                                float cuts[KV_CUTS];
                                float all = 0.0f, dt = (t1 - t0) / float(KV_CUTS);
                                for (uint k = 0u; k < uint(KV_CUTS); ++k) {
                                    cuts[k] = kiln_grid_cut(i, o, d, t0, dt, k, jit, eh);
                                    all += cuts[k];
                                }
                                float go = u * all;
                                uint k = 0u;
                                while (k + 1u < uint(KV_CUTS) && go >= cuts[k]) {
                                    go -= cuts[k];
                                    k += 1u;
                                }
                                kiln_vol_body_event(i, o, d, t0 + dt * (float(k) + clamp(go / max(cuts[k], 1e-20f), 0.0f, 1.0f)), eh, ev);
                                ev.w = kiln_body_density(i, o + d * ev.t, eh, env_pix) * dt * all / max(cuts[k], 1e-20f) * sum / max(pi, 1e-7f);
                            } else {
                                kiln_vol_body_event(i, o, d, grid ? g_t : min(t0 + x / rho, t1), eh, ev);
                                ev.w = grid ? kiln_body_density(i, o + d * ev.t, eh, env_pix) * sum / max(pi, 1e-7f) * g_inv
                                            : kiln_body_density(i, o + d * ev.t, eh, env_pix) / rho * sum * exp(x);
                            }
                        }
                        pick -= pi;
                    }
                }
            }
            if (found) ev.w *= kiln_vol_tr(o, d, ev.t, eh, env_pix, rng);
            found = found && ev.w > 0.0f;
        }
        out_tr = kiln_vol_tr(o, d, t_seg, eh, env_pix, rng);
    }
    return found;
}

#else // scenes with an even or height fog in the world, or none: jolteon's analytic code
inline bool kiln_vol_on(device const GpuEnvHeader& eh) { return eh.vol_sigma.w > 1e-6f; }

inline float kiln_vol_tr(float3 o, float3 d, float t, device const GpuEnvHeader& eh, device const float4* env_pix, thread uint& rng) {
    return exp(-vol_optical_depth(o, d, t, eh, env_pix));
}

inline bool kiln_vol_event(float3 o, float3 d, float t_seg, device const GpuEnvHeader& eh, device const float4* env_pix, thread uint& rng, thread KilnVolEvent& ev) {
    float t = 0.0f;
    bool found = vol_sample_free_flight(o, d, t_seg, rng_f32(rng), eh, env_pix, t);
    kiln_vol_world_event(t, eh, ev);
    ev.w = 1.0f;
    return found;
}

inline bool kiln_vol_camera(float3 o, float3 d, float t_seg, device const GpuEnvHeader& eh, device const float4* env_pix, thread uint& rng, thread KilnVolEvent& ev, thread float& out_tr) {
    float t = 0.0f;
    bool found = vol_sample_truncated(o, d, t_seg, rng_f32(rng), eh, env_pix, t, out_tr);
    kiln_vol_world_event(t, eh, ev);
    ev.w = 1.0f - out_tr;
    return found;
}
#endif

// kiln patch k115: fog lit by glowing meshes. They are in no list of lights, a path has to meet them, and in fog most paths
// end at once (`fog_bounces=0`, as Cycles' volume bounces). As in Cycles the last ray from fog still finds what glows
// (PATH_RAY_TERMINATE_ON_NEXT_SURFACE), and rays from fog aim at the spheres around the glowing objects.
// Sphere `i` seen from `p`: the way to its middle, and 1 - cos of the cone it fills (2 inside of it).
inline float4 kiln_glow_cone(uint i, float3 p, device const GpuEnvHeader& eh) {
    float4 b = eh.glow[2u * i];
    float3 c = b.xyz - p;
    float x = (b.w * b.w) / max(dot(c, c), 1e-12f);
    return float4(c, x < 0.9999f ? x / (1.0f + sqrt(1.0f - x)) : 2.0f);
}

inline uint kiln_glows(device const GpuEnvHeader& eh) { return min(uint(eh.glow_info.x + 0.5f), uint(KILN_GLOWS)); }

// A direction to one of the spheres (`pick`): half of the picks are even, half go by the light they give here.
inline float3 kiln_glow_dir(float3 p, device const GpuEnvHeader& eh, thread uint& rng, thread uint& pick) {
    uint n = kiln_glows(eh);
    bool even = rng_f32(rng) < 0.5f;
    float u = rng_f32(rng), sum = 0.0f;
    pick = min(uint(u * float(n)), max(n, 1u) - 1u);
    for (uint i = 0u; i < n; ++i) {
        float w = even ? 0.0f : eh.glow[2u * i + 1u].x * kiln_glow_cone(i, p, eh).w;
        sum += w;
        bool take = u * sum < w; // each one takes over with the chance w / sum, and `u` is as good as new
        if (take) pick = i;
        float v = take ? u * sum / max(w, 1e-20f) : (u * sum - w) / max(sum - w, 1e-20f);
        u = sum > 0.0f ? clamp(v, 0.0f, 0.999999f) : u;
    }
    float4 c = kiln_glow_cone(pick, p, eh);
    float len = length(c.xyz);
    float3 a = len > 1e-6f ? c.xyz / len : float3(0.0f, 0.0f, 1.0f), t, b;
    make_onb(a, t, b);
    float2 v = rng_f32_2(rng);
    float h = v.x * c.w, s = sqrt(max(h * (2.0f - h), 0.0f)), phi = TAU * v.y;
    return normalize(a * (1.0f - h) + (t * cos(phi) + b * sin(phi)) * s);
}

// The density of the directions a path in fog takes, from the one of the phase function: half of the rays aim at the
// spheres, of last rays (`!more`) seven in eight; the others still find what is outside of them. `pick`: this sphere was aimed at.
inline float kiln_vol_dir_pdf(float3 p, float3 d, float phase, bool more, uint pick, device const GpuEnvHeader& eh) {
    uint n = kiln_glows(eh);
    float sum = 0.0f, even = 0.0f, lit = 0.0f;
    for (uint i = 0u; i < n; ++i) {
        float4 c = kiln_glow_cone(i, p, eh);
        float w = eh.glow[2u * i + 1u].x, r = eh.glow[2u * i].w;
        float3 off = cross(c.xyz, d);
        bool in = i == pick || c.w >= 2.0f || (dot(c.xyz, d) > 0.0f && dot(off, off) <= r * r);
        sum += w * c.w;
        even += in ? 1.0f / c.w : 0.0f;
        lit += in ? w : 0.0f;
    }
    float aimed = (0.5f / TAU) * (even / max(float(n), 1.0f) + lit / max(sum, 1e-20f));
    return n == 0u ? phase : mix(phase, aimed, more ? 0.5f : 0.875f);
}

// kiln patch k117: what the object at a camera hit is: 0 = drawn, 1 = holdout, 2 = shadow catcher.
inline uint kiln_matte(HitInfo h, device const uint* tri_mats, device const GpuInstance* instances) {
    GpuInstance inst = instances[h.inst_id];
    uint id = (inst.meta.y & 16u) != 0u ? instances[tri_mats[as_type<uint>(inst.nrm_r1.w) + h.prim_id] >> 16u].meta.x : inst.meta.x;
    return id >> 30u;
}

// The part of the light of all lamps and the world that reaches a shadow catcher past the objects of the scene, as on a matte
// white surface. Other catchers cast no shadow there: they stand for things in the footage, which has their shadows.
// Light that the objects themselves throw on it is left out. `sky`: the light of the world, `sky_d`: a direction of it, picked by the
// light from there.
inline float kiln_catch_in(
    float3 p, float3 n, float sky, float3 sky_d, uint rays, uint shadow_flags,
    instance_acceleration_structure accel,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    device const GpuLight* lights,
    uint n_lights,
    device const GpuEnvHeader& eh,
    thread uint& rng
) {
    float3 o = p + n * 2e-4f;
    float all = 0.0f, open = 0.0f;
    bool each = n_lights <= 8u; // more than that: eight picks
    uint picks = min(n_lights, 8u) * rays;
    for (uint i = 0u; i < min(picks, 64u); ++i) {
        uint li = each ? i / max(rays, 1u) : pick_light_cdf(lights, n_lights, rng_f32(rng));
        float3 wi, lrad;
        float ldist, lpdf;
        bool is_d;
        if (sample_gpu_light(lights[li], 0u, o, rng_f32_2(rng), wi, ldist, lrad, lpdf, is_d, tex_descs, tex_pixels)) {
            float e = luma(lrad) * max(dot(n, wi), 0.0f) / max(lpdf * (each ? 1.0f : lights[li].cdf_info.x), 1e-6f);
            if (e > 0.0f) {
                float v = 1.0f;
                if (lights[li].shape.z < 0.5f) v = luma(shadow_transmittance(accel, shadow_flags, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, wi, ldist - 1e-4f, ~MASK_FLAG_SHADOW));
                all += e;
                open += e * v;
            }
        }
    }
    float scale = each ? 1.0f / float(max(rays, 1u)) : 1.0f / float(max(picks, 1u));
    float sky_v = 1.0f;
    if (sky > 1e-6f && dot(sky_d, n) > 0.0f) sky_v = luma(shadow_transmittance(accel, shadow_flags, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, sky_d, 1e6f, ~MASK_FLAG_SHADOW));
    all = all * scale + sky;
    return all > 1e-9f ? (open * scale + sky * sky_v) / all : 1.0f;
}

// kiln patch k144: the same for kernel_realtime
KILN_CALL float kiln_catch(
    float3 p, float3 n, float3 sky_d, uint rays, uint shadow_flags,
    instance_acceleration_structure accel,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    device const GpuLight* lights,
    uint n_lights,
    device const GpuEnvHeader& eh,
    thread uint& rng
) {
    float sky = luma(eval_env_sh(n, eh, (shadow_flags & 32u) != 0u ? 0.0f : 1.0f));
    return kiln_catch_in(p, n, sky, sky_d, rays, shadow_flags, accel, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, n_lights, eh, rng);
}

// Light at an event: one light and one direction of the world, shadowed by meshes and fog. `mis`: the path goes on
// from here and may meet the same light.
inline float3 kiln_vol_light(
    KilnVolEvent ev, float3 p, float3 ray_d, float3 thru, bool mis, uint shadow_flags, float4 path_clamp, uint bounce,
    instance_acceleration_structure accel,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    device const GpuLight* lights,
    uint n_lights,
    device const GpuEnvHeader& eh,
    device const float4* env_pix,
    device const float* env_row_cdf,
    device const float* env_cond_cdf,
    thread uint& rng
#ifdef KM_PAUSE
    , device uint4* km_sh, uint km_slot, thread uint& km_n, bool km_cut, uint km_kind
#endif
) {
    // kiln patch m15: where graphs cut holes, the light rays wait for kernel_kiln_mat_trace
#ifdef KM_PAUSE
#define KV_LATER(max_t, light) if (km_cut) km_light(km_sh, km_slot, km_n, p, max_t, wi, shadow_flags, bounce, km_kind, false, light, float3(0.0f)); else
#else
#define KV_LATER(max_t, light)
#endif
    float3 sum = float3(0.0f);
    if (n_lights > 0u) {
        uint li = pick_light_cdf(lights, n_lights, rng_f32(rng));
        float3 wi, lrad;
        float ldist, lpdf;
        bool is_d;
        if (sample_gpu_light(lights[li], 0u, p, rng_f32_2(rng), wi, ldist, lrad, lpdf, is_d, tex_descs, tex_pixels)) {
            float phase = vol_eval_hg(dot(ray_d, wi), ev.g);
            float p_src = max(lpdf * lights[li].cdf_info.x, 1e-6f);
            float3 unocc = thru * lrad * (phase / p_src);
#ifdef KILN_RICH
            unocc *= kiln_cloud_shade(lights[li], p, wi, eh, env_pix); // kiln patch k125
#endif
            if (max(max(unocc.x, unocc.y), unocc.z) > 1e-4f) {
                float w_mis = (mis && !is_d) ? power_heuristic(p_src, kiln_vol_dir_pdf(p, wi, phase, true, 99u, eh)) : 1.0f; // k115
                KV_LATER(lights[li].shape.z < 0.5f ? ldist - 1e-4f : KM_NO_SHADOW, unocc * (kiln_vol_tr(p, wi, ldist, eh, env_pix, rng) * w_mis))
                {
                float3 tr = float3(1.0f);
                if (lights[li].shape.z < 0.5f) tr = shadow_transmittance(accel, shadow_flags, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, wi, ldist - 1e-4f, MASK_ALL_BOUNCE, true); // k100
                if (any(tr > 0.0f)) {
                    tr *= kiln_vol_tr(p, wi, ldist, eh, env_pix, rng);
                    sum += clamp_path(unocc * tr * w_mis, bounce, path_clamp);
                }
                }
            }
        }
    }
    if (as_type<float>(eh.dims.z) > 1e-6f) {
        float3 wi, erad;
        float epdf;
        sample_env(rng_f32_2(rng), eh, env_pix, env_row_cdf, env_cond_cdf, wi, erad, epdf);
        float phase = vol_eval_hg(dot(ray_d, wi), ev.g);
        float3 unocc = thru * erad * (phase / max(epdf, 1e-6f));
        if (max(max(unocc.x, unocc.y), unocc.z) > 1e-4f) {
            float w_mis = mis ? power_heuristic(epdf, kiln_vol_dir_pdf(p, wi, phase, true, 99u, eh)) : 1.0f; // k115
            KV_LATER(1e6f, unocc * (kiln_vol_tr(p, wi, 1e6f, eh, env_pix, rng) * w_mis))
            {
            float3 tr = shadow_transmittance(accel, shadow_flags, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, wi, 1e6f, MASK_ALL_BOUNCE, true);
            if (any(tr > 0.0f)) {
                tr *= kiln_vol_tr(p, wi, 1e6f, eh, env_pix, rng);
                sum += clamp_path(unocc * tr * w_mis, bounce, path_clamp);
            }
            }
        }
    } else if (!mis) {
        // a plain world is not in the sky's sampling table: one direction of the phase function (a path that goes on
        // meets the sky by itself)
        float3 wi = vol_sample_hg(ray_d, ev.g, rng_f32_2(rng));
        float3 unocc = thru * eval_env_dir(wi, eh, env_pix);
        if (max(max(unocc.x, unocc.y), unocc.z) > 1e-4f) {
            KV_LATER(1e6f, unocc * kiln_vol_tr(p, wi, 1e6f, eh, env_pix, rng))
            {
            float3 tr = shadow_transmittance(accel, shadow_flags, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, wi, 1e6f, MASK_ALL_BOUNCE, true);
            if (any(tr > 0.0f)) sum += clamp_path(unocc * tr * kiln_vol_tr(p, wi, 1e6f, eh, env_pix, rng), bounce, path_clamp);
            }
        }
    }
#undef KV_LATER
    return sum;
}

// Fast mode, light that scatters more than once (`fog_bounces`), without a path: a photon that scattered at a point does
// so again with the chance 1 - exp(-1.44 x density x reach) x colour, the light keeps about three quarters of its way
// through the fog, and its direction spreads with every scattering. The two numbers were fitted to path-traced cubes of
// fog (density 1 to 8, 0 to 12 bounces, anisotropy 0 and 0.6: 4 % rms).
inline float3 kv_again(float3 albedo, float tau_reach) { return albedo * (0.75f * (1.0f - exp(-1.44f * tau_reach))); }

// The phase function summed over the bounces; `x` = kv_again.
inline float3 kv_phases(float cos_l, float g, float3 x, uint more) {
    float3 w = float3(1.0f), sum = float3(0.0f);
    float gn = g;
    for (uint n = 0u; n < 4u && n <= more; ++n) {
        if (n == 3u) w *= (1.0f - pow(max(x, float3(1e-6f)), float3(float(more) - 2.0f))) / (1.0f - x);
        sum += w * vol_eval_hg(cos_l, gn);
        w *= x;
        gn *= g;
    }
    return sum;
}

inline float3 kv_skies(float3 x, uint more) { return (1.0f - pow(max(x, float3(1e-6f)), float3(float(more) + 1.0f))) / (1.0f - x); }

#ifdef KILN_RICH
// Half the size of a body of fog, for light that leaves it in any direction.
inline float kiln_body_reach(uint i, device const GpuEnvHeader& eh) {
    return 3.0f / max(length(eh.vol_body[i].r0.xyz) + length(eh.vol_body[i].r1.xyz) + length(eh.vol_body[i].r2.xyz), 1e-6f);
}

// Fast mode: transmittance with four jittered density samples where the fog is uneven. Without the medium `skip`: 0 = the
// world's fog, then the bodies.
inline float kiln_vol_tr_but(float3 o, float3 d, float t, float jit, uint skip, device const GpuEnvHeader& eh, device const float4* env_pix) {
    float tau = 0.0f, t0, t1;
    if (skip != 0u && eh.vol_sigma.w > 1e-6f) {
        tau = vol_optical_depth(o, d, t, eh, env_pix);
        if (KILN_ALSO(uneven, eh.vol_noise.w > 0.0f) && tau > 1e-4f && vol_clip(o, d, t, eh, t0, t1)) {
            float a = 0.0f, b = 0.0f;
            for (uint k = 0u; k < 4u; ++k) {
                float3 p = o + d * mix(t0, t1, (float(k) + jit) * 0.25f);
                float rho = vol_density_at(p, eh, env_pix);
                a += rho * kiln_world_noise(p, eh);
                b += rho;
            }
            tau *= a / max(b, 1e-9f);
        }
    }
    uint n = (KILN_PART(bodies) ? min(uint(eh.vol_more.y + 0.5f), uint(KILN_BODIES)) : 0u);
    for (uint i = 0u; i < n; ++i) {
        if (skip != i + 1u && kiln_body_clip(i, o, d, t, eh, t0, t1)) {
            float rho = eh.vol_body[i].col.w;
            if (!kiln_body_even(i, eh)) {
                rho = 0.0f;
                uint m = (eh.vol_body[i].par.y > 2.5f) ? 12u : 4u; // k102: smoke in a grid has holes
                float part = 1.0f / float(m);
                for (uint k = 0u; k < 12u && k < m; ++k) rho += part * kiln_body_density(i, o + d * mix(t0, t1, (float(k) + jit) * part), eh, env_pix);
            }
            tau += rho * (t1 - t0);
        }
    }
    return exp(-tau);
}

inline float kiln_vol_tr_fast(float3 o, float3 d, float t, float jit, device const GpuEnvHeader& eh, device const float4* env_pix) {
    return kiln_vol_tr_but(o, d, t, jit, 99u, eh, env_pix);
}
#define KILN_MEDIA (KILN_BODIES + 1)

#else
#define KILN_MEDIA 1
inline float kiln_vol_tr_fast(float3 o, float3 d, float t, float jit, device const GpuEnvHeader& eh, device const float4* env_pix) {
    return exp(-vol_optical_depth(o, d, t, eh, env_pix));
}
#endif

// kiln patch k86: fast mode's light in fog along a ray, single scattering with shadows; `out_tr` = what is left of the
// surface behind it. Took the place of jolteon's 16-step march, whose sky light was four times too dark and unshadowed
// and whose steps were too long in fog that reaches far. Even and height fog in the world: the steps hold equal shares of
// the light that the fog scatters towards the camera. Every body of fog has steps of its own along the part of the ray
// inside it, so a small dense one is met as surely as a large thin one; the other fog on the way dims them.
// More than one bounce (`fog_bounces`): kv_again.
KILN_CALL float3 kiln_vol_fast(
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    device const GpuLight* lights,
    uint n_lights,
    device const GpuEnvHeader& eh, device const float4* env_pix,
    float3 ray_o, float3 ray_d, float t_march, float jit,
    thread uint& rng, thread float& out_tr
) {
    // The part of the ray inside each fog: 0 = the world's, then the bodies.
    float ta[KILN_MEDIA], tb[KILN_MEDIA], part[KILN_MEDIA];
    float t0, t1, world_tr = 1.0f, parts = 0.0f;
    uint n_media = 1u, n_steps = 16u;
    part[0] = 0.0f;
    if (eh.vol_sigma.w > 1e-6f && vol_clip(ray_o, ray_d, t_march, eh, t0, t1)) {
        ta[0] = t0;
        tb[0] = t1;
        // nothing behind the last thousandth of the light is worth a step
        float far = 0.0f;
        if (vol_sample_truncated(ray_o, ray_d, t_march, 0.999f, eh, env_pix, far, world_tr)) tb[0] = min(t1, far);
        part[0] = max(1.0f - world_tr, 1e-6f);
        parts = part[0];
    }
#ifdef KILN_RICH
    n_media += (KILN_PART(bodies) ? min(uint(eh.vol_more.y + 0.5f), uint(KILN_BODIES)) : 0u);
    if (KILN_ALSO(uneven, eh.vol_noise.w > 0.0f)) n_steps = 24u;
    for (uint m = 1u; m < n_media; ++m) {
        part[m] = 0.0f;
        if (kiln_body_clip(m - 1u, ray_o, ray_d, t_march, eh, t0, t1)) {
            ta[m] = t0;
            tb[m] = t1;
            part[m] = max(1.0f - exp(-eh.vol_body[m - 1u].col.w * (t1 - t0)), 1e-6f);
            parts += part[m];
            n_steps = 24u;
        }
    }
#endif
    float3 sum = float3(0.0f);
    out_tr = 1.0f;
    uint light_n = min(n_lights, 8u);
    uint more = uint(eh.vol_more.z + 0.5f);
    for (uint m = 0u; m < KILN_MEDIA && m < n_media; ++m) {
        float lo = 0.0f, len = 0.0f, prev = 0.0f, tau = 0.0f, even_tr = world_tr;
        bool even = true;
        uint steps = 0u;
        float3 amb = float3(0.0f);
        bool have_amb = false;
        if (part[m] > 0.0f) {
            lo = ta[m];
            len = max(tb[m] - lo, 0.0f);
            steps = clamp(uint(float(n_steps) * part[m] / parts + 0.5f), 4u, n_steps);
        }
#ifdef KILN_RICH
        KilnSteps land_ends; // kiln patch k123: where the steps end, found in one go
        bool land = m == 0u && len > 0.0f && kiln_land_on(eh);
        if (land) kiln_land_shares(ray_o, ray_d, lo, lo + len, steps, 1.0f - world_tr, eh, env_pix, land_ends);
        if (m == 0u) {
            even = KILN_SURE(uneven, eh.vol_noise.w <= 0.0f);
        } else {
            even = kiln_body_even(m - 1u, eh);
            even_tr = 1.0f - part[m];
        }
#endif
        for (uint s = 0u; s < 24u && s < steps && len > 1e-4f && tau < 7.0f; ++s) {
            float u1 = float(s + 1u) / float(steps);
            float next = len;
            if (s + 1u < steps) { // equal shares of the light where the fog is even, else equal lengths
                next = len * u1;
                if (m == 0u) {
                    float at = 0.0f, unused = 0.0f;
                    next *= sqrt(u1);
#ifdef KILN_RICH
                    if (land) next = clamp(land_ends.at[s] - lo, prev, len); else
#endif
                    if (vol_sample_truncated(ray_o, ray_d, t_march, u1 * 0.999f, eh, env_pix, at, unused)) next = clamp(at - lo, prev, len);
                }
#ifdef KILN_RICH
                else if (even) next = min(-log(1.0f - u1 * part[m]) / eh.vol_body[m - 1u].col.w, len);
#endif
            }
            float dt = next - prev;
            float t = lo + prev + dt * jit;
            prev = next;
            float3 p = ray_o + ray_d * t;
            float rho = 0.0f, g = 0.0f, reach = 0.0f, other_tr = 1.0f;
            float3 albedo = float3(0.0f), emit = float3(0.0f);
            if (m == 0u) {
                rho = vol_density_at(p, eh, env_pix);
#ifdef KILN_RICH
                rho *= kiln_world_noise(p, eh);
#endif
                albedo = eh.vol_sigma.xyz;
                emit = eh.vol_emit.xyz / max(eh.vol_sigma.w, 1e-6f);
                g = eh.vol_params.x;
                reach = eh.vol_sigma.w * eh.vol_more.w;
            }
#ifdef KILN_RICH
            else {
                if (kiln_body_grid(m - 1u, eh)) {
                    rho = kiln_grid_mix(m - 1u, p, eh, albedo, emit);
                } else {
                    rho = kiln_body_density(m - 1u, p, eh, env_pix);
                    albedo = eh.vol_body[m - 1u].col.xyz;
                }
                g = eh.vol_body[m - 1u].par.x;
                reach = rho * kiln_body_reach(m - 1u, eh);
            }
            if (parts > part[m]) { // more fog on the ray: it dims this one, and light scatters again where they overlap
                other_tr = kiln_vol_tr_but(ray_o, ray_d, t, jit, m, eh, env_pix);
                for (uint i = 0u; i < n_media; ++i) {
                    if (i != m && part[i] > 0.0f && t > ta[i] && t < tb[i])
                        reach += (i == 0u) ? eh.vol_sigma.w * eh.vol_more.w : eh.vol_body[i - 1u].col.w * kiln_body_reach(i - 1u, eh);
                }
            }
#endif
            if (rho > 1e-7f) {
                float3 again = kv_again(albedo, reach);
                // sky light: one direction from one point for four steps, shadowed
                if (s % 4u == 0u || !have_amb) {
                    float3 wa = vol_sample_hg(ray_d, g, rng_f32_2(rng));
                    float3 pa = ray_o + ray_d * min(t + dt * (4.0f * rng_f32(rng) - jit), lo + len);
                    amb = max(eval_env_sh(wa, eh) * INV_PI, float3(0.0f));
                    have_amb = true;
                    if (max(max(amb.x, amb.y), amb.z) > 1e-4f) {
                        amb *= hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, pa, wa, 1e-3f, 1e4f)
                            ? 0.0f : kiln_vol_tr_fast(pa, wa, 1e6f, jit, eh, env_pix);
                        if (eh.glow_info.y > 0.0f) amb *= kiln_clear_through(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, pa, wa, 1e-3f, 1e4f).xyz; // k118
                    }
                }
                float3 l_sum = amb * kv_skies(again, more);
                for (uint ti = 0u; ti < light_n; ++ti) {
                    uint li = (n_lights <= 8u) ? ti : pick_light_cdf(lights, n_lights, rng_f32(rng));
                    float w_pick = (n_lights <= 8u) ? 1.0f : (1.0f / max(float(light_n) * lights[li].cdf_info.x, 1e-5f));
                    float3 wi, lrad;
                    float ldist, lpdf;
                    bool is_d;
                    if (sample_gpu_light(lights[li], 0u, p, rng_f32_2(rng), wi, ldist, lrad, lpdf, is_d, tex_descs, tex_pixels)) {
                        float3 unocc = lrad * (w_pick / max(lpdf, 1e-5f));
#ifdef KILN_RICH
                        unocc *= kiln_cloud_shade(lights[li], p, wi, eh, env_pix); // kiln patch k125
#endif
                        float cos_l = dot(ray_d, wi);
                        if (max(max(unocc.x, unocc.y), unocc.z) * vol_eval_hg(cos_l, g) > 1e-5f &&
                            (lights[li].shape.z > 0.5f || !hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, wi, 1e-3f, ldist - 1e-3f))) {
                            float l_tr = kiln_vol_tr_fast(p, wi, ldist, jit, eh, env_pix);
                            if (eh.glow_info.y > 0.0f) unocc *= kiln_clear_through(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, wi, 1e-3f, ldist - 1e-3f).xyz; // k118
                            l_sum += unocc * l_tr * kv_phases(cos_l, g, again, more);
                        }
                    }
                }
                // light gathered over the step, dimmed inside it (exact where the density is even)
                float step_tau = rho * dt;
                sum += other_tr * exp(-tau) * (1.0f - exp(-step_tau)) * (albedo * l_sum + emit);
                tau += step_tau;
            }
        }
        if (part[m] > 0.0f) out_tr *= even ? even_tr : exp(-tau);
    }
    return sum;
}

// kiln patch k86: the light that the world's fog in front of a surface sends onto it (bodies of fog only dim: they are
// met by too few directions to be free of noise here), seen along one direction `d` of the
// hemisphere: one point in the fog up to the next surface, lit by the lights and the sky. `sky_tr` = what the fog leaves
// of the sky light along `d`. `hair`: seen from a hair, the way goes on past other hairs (kiln_hair_fast dims it). One
// call per kernel: it is large.
inline float3 kiln_vol_glow(
    float3 o, float3 d, float jit, float3 xi, bool hair,
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts, device const uint* tri_indices, device const uint* tri_mats,
    device const GpuInstance* instances, device const GpuMaterial* mats, device const GpuTexDesc* tex_descs, device const uchar* tex_pixels,
    device const GpuLight* lights, uint n_lights, device const GpuEnvHeader& eh, device const float4* env_pix, thread uint& rng, thread float& sky_tr
) {
    float far = eh.vol_params.y, tr = 1.0f, t = 0.0f;
    float3 sum = float3(0.0f);
    sky_tr = kiln_vol_tr_fast(o, d, 1e6f, jit, eh, env_pix);
    float t_seg = far, t_min = 1e-4f;
    bool fog = eh.vol_sigma.w > 1e-6f, look = fog;
    for (uint i = 0u; i < 6u && look; ++i) {
        HitInfo h;
        look = hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, d, t_min, far, h, true, MASK_ALL_BOUNCE);
        if (look) {
#ifdef KILN_RICH
            look = hair && (instances[h.inst_id].meta.y & 67584u) == 2048u;
#else
            look = false;
#endif
            if (look) t_min = kiln_beyond(o, h.t);
            else t_seg = h.t;
        }
    }
    if (fog && vol_sample_truncated(o, d, t_seg, xi.x, eh, env_pix, t, tr)) {
        KilnVolEvent ev;
        kiln_vol_world_event(t, eh, ev);
        float3 p = o + d * t;
        // the distance was drawn as if the fog were even: density / pdf, and what the uneven fog on the way leaves
        ev.w = (1.0f - tr) * exp(vol_optical_depth(o, d, t, eh, env_pix)) * kiln_vol_tr_fast(o, d, t, jit, eh, env_pix);
#ifdef KILN_RICH
        ev.w *= kiln_world_noise(p, eh);
#endif
        float3 wa = vol_sample_hg(d, ev.g, xi.yz);
        uint more = uint(eh.vol_more.z + 0.5f);
        float3 again = kv_again(ev.albedo, eh.vol_sigma.w * eh.vol_more.w);
        float3 l_sum = max(eval_env_sh(wa, eh) * INV_PI, float3(0.0f)) * kv_skies(again, more);
        if (max(max(l_sum.x, l_sum.y), l_sum.z) > 1e-4f) {
            l_sum *= hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, wa, 1e-3f, 1e4f)
                ? 0.0f : kiln_vol_tr_fast(p, wa, 1e6f, jit, eh, env_pix);
            if (eh.glow_info.y > 0.0f) l_sum *= kiln_clear_through(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, wa, 1e-3f, 1e4f).xyz; // k118
        }
        uint light_n = min(n_lights, 4u);
        for (uint ti = 0u; ti < light_n; ++ti) {
            uint li = (n_lights <= 4u) ? ti : pick_light_cdf(lights, n_lights, rng_f32(rng));
            float w_pick = (n_lights <= 4u) ? 1.0f : (0.25f / max(lights[li].cdf_info.x, 1e-5f));
            float3 wi, lrad;
            float ldist, lpdf;
            bool is_d;
            if (sample_gpu_light(lights[li], 0u, p, rng_f32_2(rng), wi, ldist, lrad, lpdf, is_d, tex_descs, tex_pixels)) {
                float3 un = lrad * kv_phases(dot(d, wi), ev.g, again, more) * (w_pick / max(lpdf, 1e-5f));
#ifdef KILN_RICH
                un *= kiln_cloud_shade(lights[li], p, wi, eh, env_pix); // kiln patch k125
#endif
                if (max(max(un.x, un.y), un.z) > 1e-5f &&
                    (lights[li].shape.z > 0.5f || !hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, wi, 1e-3f, ldist - 1e-3f))) {
                    if (eh.glow_info.y > 0.0f) un *= kiln_clear_through(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, wi, 1e-3f, ldist - 1e-3f).xyz; // k118
                    l_sum += un * kiln_vol_tr_fast(p, wi, ldist, jit, eh, env_pix);
                }
            }
        }
        sum = ev.w * (ev.emit + ev.albedo * l_sum);
    }
    return sum;
}

// kiln patch k07/k20: one BLEND layer's colour: emission, direct lights with hard shadows, SH diffuse +
// sphere-probe specular IBL; unlit (k17) layers show their base colour. (kiln patch k49: defined above
// kernel_realtime, which shades the opaque surfaces its raytraced refraction reaches with it.)
// kiln patch k52: Blender EEVEE renders a local light's shadow map from the light's centre, so a surface whose plane
// passes through that centre is seen edge-on there and casts no shadow from that light: a light placed against or
// half inside a wall lights the room with its whole shape (product_pbr's key light, centre on the side wall's face:
// EEVEE's back wall ~20% brighter than Cycles). Cycles and the path tracer keep the physical shadow.
inline bool kiln_edge_on(HitInfo hit, float3 hp, float3 c,
    device const GpuVertex* verts, device const uint* tri_indices, device const GpuInstance* instances) {
    GpuInstance inst = instances[hit.inst_id];
    uint vert_off = as_type<uint>(inst.nrm_r0.w);
    uint ib = (as_type<uint>(inst.nrm_r1.w) + hit.prim_id) * 3u;
    float3 p0 = verts[vert_off + tri_indices[ib]].pos_u.xyz;
    float3 de1 = verts[vert_off + tri_indices[ib + 1u]].pos_u.xyz - p0;
    float3 de2 = verts[vert_off + tri_indices[ib + 2u]].pos_u.xyz - p0;
    bool is_static = (inst.meta.y & 16u) != 0u;
    float3 gn = cross(is_static ? de1 : inst_xform_dir(inst, de1), is_static ? de2 : inst_xform_dir(inst, de2));
    float gl = length(gn);
    if (gl < 1e-20f) return false;
    // Within ~0.06 degrees of edge-on as seen from the light centre.
    return abs(dot(gn / gl, c - hp)) <= 1e-3f * length(c - hp) + 1e-5f;
}

// kiln patch k52: shadow ray to a local light (centre `c`) that passes through blockers seen edge-on from `c`.
inline bool kiln_light_blocked(
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    float3 o, float3 d, float t_max, float3 c, thread HitInfo& hit
) {
    float t0 = 1e-4f;
    for (int k = 0; k < 4; ++k) {
        if (!hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, d, t0, t_max, hit, true, MASK_ALL_BOUNCE)) {
            return false;
        }
        if (!kiln_edge_on(hit, o + d * hit.t, c, verts, tri_indices, instances)) return true;
        t0 = kiln_beyond(o, hit.t);
        if (t0 >= t_max) return false;
    }
    return true;
}

#if defined(KM_HOOK) || defined(__METAL_VERSION__) // Metal compiles kernel_realtime in every library
inline HitInfo km_hit(GpuPixelOut r) {
    HitInfo h;
    h.t = r.beauty_alpha.x; h.u = r.beauty_alpha.y; h.v = r.beauty_alpha.z;
    h.prim_id = as_type<uint>(r.beauty_alpha.w);
    h.inst_id = as_type<uint>(r.albedo_rough.x);
    return h;
}

// What the graph wrote, into a surface that resolve_surface made from the material's constants and textures.
inline void km_apply(thread Surface& sp, GpuMaterial m, GpuPixelOut r, float3 wo) {
    uint on = as_type<uint>(r.meta.w);
    float2 a = km_unhalf2(as_type<uint>(r.albedo_rough.y)), b = km_unhalf2(as_type<uint>(r.albedo_rough.z));
    float2 c = km_unhalf2(as_type<uint>(r.albedo_rough.w)), d = km_unhalf2(as_type<uint>(r.normal_depth.x));
    float2 e = km_unhalf2(as_type<uint>(r.normal_depth.y)), f = km_unhalf2(as_type<uint>(r.normal_depth.z));
    float2 g = km_unhalf2(as_type<uint>(r.normal_depth.w)), h = km_unhalf2(as_type<uint>(r.meta.x));
    float2 an = km_unhalf2(as_type<uint>(r.meta.y));
    if ((on & 1u) != 0u) {
        sp.base_color = float3(a.x, a.y, b.x);
        if ((m.det10.z & 1u) != 0u) sp.transl_col = sp.base_color; // kiln patch k82
        if ((sp.material_flags & (1u << 18)) != 0u) sp.trans_col = sqrt(saturate(sp.base_color)); // kiln patch m20
    }
    if ((on & 2u) != 0u) sp.metalness = d.y;
    if ((on & 4u) != 0u) sp.roughness = b.y;
    if ((on & 32u) != 0u) sp.emission = float3(c.x, c.y, d.x) * (1.0f - sp.transl_w);
    if ((on & 256u) != 0u) sp.coat_w = g.x;
    if ((on & 512u) != 0u) sp.coat_r = g.y;
    if ((on & 1024u) != 0u) sp.trans_w = h.x;
    if ((on & 2048u) != 0u) sp.ior = h.y;
    if ((on & 4096u) != 0u) sp.spec_w = f.y;
    if ((on & 8192u) != 0u) sp.specular_color = float3(e.x, e.y, f.x);
    if ((on & 8u) != 0u) {
        if (dot(sp.coat_n, sp.coat_n) == 0.0f) sp.coat_n = sp.n;
        sp.n = decode_oct_u32(as_type<uint>(r.meta.z));
        sp.n = kiln_seen(sp.n, sp.geom_n, wo); // as in resolve_surface
    }
#ifdef KILN_RICH
    if (KILN_ALSO(layers, m.det13.w > 0.0f)) kiln_layers(sp, m.det13, m.det14, m.det6.w, wo); // kiln patch k223
#endif
    float aniso = ((on & 16384u) != 0u) ? clamp(an.x, -0.98f, 0.98f) : clamp(m.det6.y, -0.98f, 0.98f);
    float rot = ((on & 32768u) != 0u) ? (an.y - m.det6.z) * TAU : 0.0f;
    float3 t = sp.tangent - sp.n * dot(sp.tangent, sp.n), bt;
    if (dot(t, t) > 1e-8f) { t = normalize(t); bt = cross(sp.n, t); } else make_onb(sp.n, t, bt);
    float aa = max(sp.roughness * sp.roughness, 0.004f), asp = sqrt(max(1.0f - 0.9f * abs(aniso), 0.05f));
    sp.tangent = t * cos(rot) + bt * sin(rot);
    sp.bitangent = cross(sp.n, sp.tangent);
    sp.alpha_x = (aniso >= 0.0f) ? max(aa / asp, 0.002f) : max(aa * asp, 0.002f);
    sp.alpha_y = (aniso >= 0.0f) ? max(aa * asp, 0.002f) : max(aa / asp, 0.002f);
}

inline void km_apply_small(thread Surface& sp, uint4 r) {
    float3 b = float3(float(r.x & 2047u) / 2047.0f, float((r.x >> 11u) & 2047u) / 2047.0f, float(r.x >> 22u) / 1023.0f);
    sp.base_color = b * b;
    sp.emission = float3(float(r.y & 255u), float((r.y >> 8u) & 255u), float((r.y >> 16u) & 255u)) * exp2(float(r.y >> 24u) - 136.0f);
    sp.n = decode_oct_u32(r.z);
    sp.coat_n = sp.n;
    sp.roughness = max(float(r.w & 255u) / 255.0f, 0.015f);
    sp.metalness = float((r.w >> 8u) & 63u) / 63.0f;
    sp.spec_w = float((r.w >> 14u) & 63u) / 31.5f;
    sp.ior = 1.0f + float((r.w >> 20u) & 255u) * (3.0f / 255.0f);
    sp.coat_w = float(r.w >> 28u) / 15.0f;
    make_onb(sp.n, sp.tangent, sp.bitangent);
    sp.alpha_x = max(sp.roughness * sp.roughness, 0.004f);
    sp.alpha_y = sp.alpha_x;
}
#endif
// kiln patch k83: subsurface scattering (skin, wax, ears), Blender's Principled Subsurface.
//
// The path tracer walks through the shape: `kiln_sss_walk` is a port of Cycles' subsurface_random_walk.h and the entry
// bounce of subsurface.h (Blender 5.3, method "Random Walk"; SPDX-FileCopyrightText: 2011-2022 Blender Foundation;
// SPDX-License-Identifier: Apache-2.0), with Dwivedi guiding towards both walls and MIS over the colour channels.
// Differences: jolteon's rng, no legacy albedo mapping, and paths that already had a diffuse bounce get a plain diffuse.

// Share of the light that the reflecting layers leave for the body (Cycles scales by the layers' albedo).
inline float3 kiln_sss_layer(Surface sp, float3 wo) {
    float nov = clamp(dot(sp.n, wo), 0.01f, 1.0f);
    float f0 = pow((sp.ior - 1.0f) / (sp.ior + 1.0f), 2.0f);
    float keep = (1.0f - min(sp.spec_w * env_brdf_approx(float3(f0), sp.roughness, nov).x, 1.0f)) * (1.0f - sp.metalness) * (1.0f - sp.trans_w);
    float3 col = float3(keep);
    if (sp.coat_w > 1e-3f) {
        float3 dark = clamp(sp.base_color * 0.65f + 0.12f, 0.08f, 1.0f);
        col *= (1.0f - sp.coat_w * env_brdf_approx(float3(kiln_coat_f0(sp)), sp.coat_r, nov).x)
            * mix(float3(1.0f), dark, clamp(sp.coat_w * sp.coat_darkening * (1.0f - sp.metalness), 0.0f, 1.0f));
    }
    return col * kiln_fuzz_keep(sp, wo);
}

// Nearest hit on one instance (Cycles' scene_intersect_local); surfaces of other objects are passed.
inline bool kiln_hit_local(
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    uint inst, float3 o, float3 d, float t_max, thread HitInfo& h
) {
    bool found = false;
    float t0 = 0.0f;
    for (uint i = 0u; i < 8u && !found && t0 < t_max; ++i) {
        if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, d, t0, t_max, h, true, MASK_ALL_BOUNCE)) {
            found = h.inst_id == inst;
            t0 = h.t + max(1e-6f, h.t * 1e-6f);
        } else {
            t0 = t_max;
        }
    }
    return found;
}

inline float kiln_sss_phase(float v, float phase_log, float cos_t) { return 1.0f / ((v - cos_t) * phase_log); }

// Walks from `p` along `d` (both change) until the ray leaves the instance through `h`; `thru` gets the walk's weight.
inline bool kiln_sss_walk(
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    uint inst, float3 n, float3 albedo, float3 radius, float aniso,
    thread uint& rng, thread float3& p, thread float3& d, thread float3& thru, thread HitInfo& h
) {
    // Single-scattering albedo from the surface colour: "A Hitchhiker's Guide to Multiple Scattering", d'Eon, Eq. 53.7.
    float g = clamp(aniso, -0.95f, 0.95f);
    float3 sq = 4.20863f * albedo - sqrt(9.59217f + 41.6808f * albedo + 17.7126f * albedo * albedo) + 4.09712f;
    sq *= sq;
    float3 alpha = clamp((1.0f - sq) / max(1.0f - g * sq, float3(1e-6f)), float3(0.0f), float3(0.999999f));
    float3 sig_t = 1.0f / max(radius, float3(1e-6f));
    float3 w = thru / max(albedo, float3(1e-6f));
    w *= min(alpha / 0.2f, float3(1.0f));
    alpha = max(alpha, float3(0.2f));
    float3 sig_s = sig_t * alpha;
    float am = max(max(alpha.x, alpha.y), alpha.z);
    float v = 1.0f / sqrt(max(1.0f - pow(am, 2.44294f - 0.0215813f * am + 0.578637f / am), 1e-7f));
    float phase_log = log((v + 1.0f) / max(v - 1.0f, 1e-6f));
    float guide = 1.0f - max(0.5f, pow(abs(g), 0.125f));
    float3 p0 = p;
    bool have_far = false, hit = false, alive = true;
    float far_d = 0.0f;
    for (uint b = 0u; b < 256u && alive && !hit; ++b) {
        if (b == 10u) { // similarity relation: isotropic from here on
            float3 s_star = sig_s * (1.0f - g);
            sig_t = sig_t - sig_s + s_star;
            sig_s = s_star;
            g = 0.0f;
            guide = 0.75f;
        }
        float3 cw = abs(w * alpha);
        float cs = cw.x + cw.y + cw.z;
        cw = (cs > 1e-20f) ? cw / cs : float3(1.0f / 3.0f);
        float uc = rng_f32(rng);
        float st = (uc < cw.x) ? sig_t.x : ((uc < cw.x + cw.y) ? sig_t.y : sig_t.z);
        float back = 0.0f, f_pdf = 0.0f, b_pdf = 0.0f, f_str = 1.0f, b_str = 1.0f;
        if (b > 0u) {
            bool guided = rng_f32(rng) < guide;
            bool to_far = false;
            if (have_far) {
                float x = clamp(dot(p0 - p, n), 0.0f, far_d);
                back = 1.0f / (1.0f + exp(clamp((far_d - 2.0f * x) / v, -60.0f, 60.0f)));
                to_far = rng_f32(rng) < back;
            }
            float2 u = rng_f32_2(rng);
            float ct;
            float3 nd;
            if (guided) {
                ct = v - (v + 1.0f) * exp(-u.x * phase_log);
                if (to_far) ct = -ct;
                float3 t_b, b_b;
                make_onb(n, t_b, b_b);
                float s_t = sqrt(max(1.0f - ct * ct, 0.0f));
                nd = normalize(t_b * (s_t * cos(TAU * u.y)) + b_b * (s_t * sin(TAU * u.y)) + n * ct);
            } else {
                nd = vol_sample_hg(d, g, u);
                ct = dot(nd, n);
            }
            float hg = max(vol_eval_hg(dot(d, nd), g), 1e-7f);
            d = nd;
            f_pdf = 0.5f * INV_PI * kiln_sss_phase(v, phase_log, ct) / hg;
            b_pdf = 0.5f * INV_PI * kiln_sss_phase(v, phase_log, -ct) / hg;
            f_str = 1.0f - ct / v;
            b_str = 1.0f + ct / v;
            if (guided) st *= to_far ? b_str : f_str;
        }
        float t = -log(max(1.0f - rng_f32(rng), 1e-12f)) / st;
        float t_max = (b == 0u) ? max(t, 10.0f / min(min(sig_t.x, sig_t.y), sig_t.z)) : t;
        HitInfo lh;
        hit = kiln_hit_local(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, inst, p, d, t_max, lh);
        if (b == 0u && hit) {
            have_far = true;
            far_d = max(dot(p + d * lh.t - p0, -n), 0.0f);
            hit = lh.t < t;
        }
        if (hit) {
            t = lh.t;
            h = lh;
        }
        p += d * t;
        float3 tr = exp(-sig_t * t);
        float3 pdf = hit ? tr : sig_t * tr;
        if (b > 0u) {
            float3 fs = sig_t * f_str;
            float3 gp = exp(-fs * t);
            if (!hit) gp *= fs;
            gp *= f_pdf;
            if (have_far) {
                float3 bs = sig_t * b_str;
                float3 bp = exp(-bs * t);
                if (!hit) bp *= bs;
                gp = mix(gp, bp * b_pdf, back);
            }
            pdf = mix(pdf, gp, guide);
        }
        w *= (hit ? tr : sig_s * tr) / max(dot(cw, pdf), 1e-30f);
        alive = max(max(w.x, w.y), w.z) > 1e-6f;
    }
    thru = w;
    return hit && alive && all(isfinite(w));
}

// kiln patch k110: what the inside of a water does to light, a metre of way (`kiln_sss` weight -1 marks its material).
struct KilnWater {
    float3 lost, spread; // taken away, scattered
    float g, ior;
};
inline KilnWater kiln_water_in(uint inst, device const uint* tri_mats, device const GpuInstance* instances, device const GpuMaterial* mats) {
    GpuMaterial m = mats[resolve_mat_idx(instances[inst], 0u, tri_mats)];
    KilnWater w;
    w.lost = -log(clamp(m.trans_col_w.xyz, 0.01f, 1.0f)) / max(as_type<float>(m.shader_range.z), 1e-3f);
    w.spread = max(m.det11.xyz, float3(0.0f));
    w.g = as_type<float>(m.det10.w);
    w.ior = max(m.spec_rough_ior_w.y, 1.01f);
    return w;
}

#ifdef KILN_RICH
// kiln patch k110: share of a water surface under foam at a hit.
inline float kiln_foam(HitInfo h, device const GpuVertex* verts, device const uint* tri_indices, device const GpuInstance* instances) {
    GpuInstance inst = instances[h.inst_id];
    uint vo = as_type<uint>(inst.nrm_r0.w);
    uint i = (as_type<uint>(inst.nrm_r1.w) + h.prim_id) * 3u;
    float a = as_type<float>(verts[vo + tri_indices[i]].attr.w);
    float b = as_type<float>(verts[vo + tri_indices[i + 1u]].attr.w);
    float c = as_type<float>(verts[vo + tri_indices[i + 2u]].attr.w);
    return clamp(a + (b - a) * h.u + (c - a) * h.v, 0.0f, 1.0f);
}

// kiln patch k110: a surface under foam.
inline void kiln_foam_look(thread Surface& sp) {
    sp.foamy = true;
    sp.base_color = float3(0.93f, 0.95f, 0.96f);
    sp.trans_w = 0.0f;
    sp.transl_w = 0.32f;
    sp.transl_col = float3(0.90f, 0.95f, 0.95f);
    sp.roughness = 0.75f;
    sp.alpha_x = sp.alpha_y = 0.56f;
    sp.spec_w = 0.25f;
}

// kiln patch k112: the water that a camera at `p` is in: the nearest one straight above it decides, seen from inside.
KILN_CALL uint kiln_water_above(
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    float3 p
) {
    const float3 up = float3(0.0f, 0.0f, 1.0f);
    float t_min = 1e-4f;
    for (uint k = 0u; k < 16u; ++k) {
        HitInfo h;
        if (!hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, up, t_min, 1e6f, h, true, MASK_ALL_BOUNCE)) return INVALID_PRIM;
        if (mats[resolve_mat_idx(instances[h.inst_id], h.prim_id, tri_mats)].det11.w < 0.0f)
            return dot(kiln_hit_geom_n(h, verts, tri_indices, instances), up) > 0.0f ? h.inst_id : INVALID_PRIM;
        t_min = kiln_beyond(p, h.t);
    }
    return INVALID_PRIM;
}

// kiln patch k110: lamp light that goes straight on through water in its way (a lip, a crest), as a factor. Every way in and
// out costs what is mirrored there, foam holds back its share, the water takes and scatters the rest away; the bend at
// the surface is left out. Anything else in the way blocks.
KILN_CALL float3 kiln_through_water(
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    float3 o, float3 wi, float t_max, bool sky = false
) {
    float3 tr = float3(1.0f);
    float t_min = 1e-4f, t_in = 0.0f; // `t_in`: where the light came into this water
    bool under = false;
    float bxi = kiln_hash01(as_type<uint>(o.x) * 73856093u ^ as_type<uint>(o.y) * 19349663u ^ as_type<uint>(o.z) * 83492791u);
    for (uint k = 0u; k < 24u; ++k) {
        HitInfo b;
        if (t_min >= t_max || !hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, wi, t_min, t_max, b, true, MASK_ALL_BOUNCE & ~MASK_ALPHA_SHADOW, bxi))
            return tr * hw_mist(accel, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, wi, 1e-4f, t_max, bxi);
        if ((instances[b.inst_id].meta.y & 1056u) == 1056u) { // mist (quads marked as a closed body) scatters nearly all of it forward
            tr *= 0.8f;
        } else {
            if (mats[resolve_mat_idx(instances[b.inst_id], b.prim_id, tri_mats)].det11.w >= 0.0f) return float3(0.0f);
            bool enters = dot(kiln_hit_geom_n(b, verts, tri_indices, instances), wi) < 0.0f;
            if (enters && under) return float3(0.0f);
            if (!enters) {
                KilnWater w = kiln_water_in(b.inst_id, tri_mats, instances, mats);
                tr *= exp(-(b.t - t_in) * (w.lost + w.spread * (sky ? 1.0f - w.g : 1.0f))); // k233: most of what is turned goes on nearly as before, and the sky is wide
            }
            tr *= 0.96f * (1.0f - 0.62f * kiln_foam(b, verts, tri_indices, instances));
            under = enters;
            t_in = b.t;
        }
        if (all(tr < 1e-3f)) return float3(0.0f);
        t_min = kiln_beyond(o, b.t);
    }
    return float3(0.0f);
}

// kiln patch k110: how much a rippled surface gathers the light that comes in at `h` by the time it is at `p`: the triangle there
// against the patch its light falls on, each corner bent by its own normal. 1 = calm water. Folds beyond a focus count
// once, and the sun is no point: at most 7 times.
inline float kiln_water_focus(HitInfo h, device const GpuVertex* verts, device const uint* tri_indices, device const GpuInstance* instances,
                              float3 p, float3 q, float3 wi, float3 din, float ior) {
    GpuInstance inst = instances[h.inst_id];
    if ((inst.meta.y & 1u) == 0u) return 1.0f;
    uint vo = as_type<uint>(inst.nrm_r0.w);
    uint i = (as_type<uint>(inst.nrm_r1.w) + h.prim_id) * 3u;
    bool is_static = (inst.meta.y & 16u) != 0u;
    GpuVertex v0 = verts[vo + tri_indices[i]], v1 = verts[vo + tri_indices[i + 1u]], v2 = verts[vo + tri_indices[i + 2u]];
    float3 at[3] = { v0.pos_u.xyz, v1.pos_u.xyz, v2.pos_u.xyz };
    float3 up_l[3] = { decode_oct_u32(v0.attr.x), decode_oct_u32(v1.attr.x), decode_oct_u32(v2.attr.x) };
    float3 mid = at[0] * (1.0f - h.u - h.v) + at[1] * h.u + at[2] * h.v;
    float3 a[3], b[3];
    for (uint k = 0u; k < 3u; ++k) {
        float3 e = at[k] - mid, n = up_l[k];
        if (!is_static) {
            e = inst_xform_dir(inst, e);
            n = inst_xform_normal(inst, n);
        }
        n = normalize(n);
        if (dot(n, din) < 0.0f) n = -n;
        float c = dot(wi, n);
        if (c <= 0.02f) return 1.0f;
        float3 side = (wi - n * c) / ior;
        float3 bent = side + n * sqrt(max(1.0f - dot(side, side), 1e-4f));
        // onto the plane through p across the light
        float gap = dot(q + e - p, din);
        a[k] = e - din * dot(e, din);
        b[k] = e - bent * (gap / max(dot(bent, din), 0.2f));
    }
    float whole = abs(dot(cross(a[1] - a[0], a[2] - a[0]), din));
    float now = abs(dot(cross(b[1] - b[0], b[2] - b[0]), din));
    return whole > 1e-12f ? whole / max(now, whole / 7.0f) : 1.0f;
}

// kiln patch k110: light of a distant or near lamp that reaches a point inside water, as a factor. The way in is a straight
// line bent once at the surface (some steps towards the right place), with what the water takes (`sig` a metre) and Fresnel at the
// surface; above it, water in the way (a lip) only takes its share, anything else blocks. `gather`: ripples gather and spread the
// light, for floors and things. A ray that leaves the water carries its light on unchanged here, though what comes out is spread over a cone
// ior^2 as wide: so that part is taken off on the way in, as it is for the sky, whose light a path finds by itself.
// Not for the water itself (shafts of light): not tested enough yet. `din` = where the light comes from down here.
KILN_CALL float3 kiln_water_light(
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    uint inst, float3 p, float3 wi, float dist, float3 sig, float ior, bool gather, thread float3& din
) {
    float3 n = float3(0.0f, 0.0f, 1.0f);
    HitInfo h;
    float3 q = p;
    float cos_o = 0.0f, cos_i = 1.0f;
    for (uint it = 0u; it < (gather ? 3u : 2u); ++it) {
        cos_o = dot(wi, n);
        if (cos_o <= 0.02f) {
            if (it > 0u) return float3(0.0f);
            din = wi;
        } else {
            float3 side = (wi - n * cos_o) / ior;
            din = normalize(side + n * sqrt(max(1.0f - dot(side, side), 1e-4f)));
        }
        if (!hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, din, 1e-4f, 1e6f, h, true, MASK_ALL_BOUNCE)) return float3(0.0f);
        if (h.inst_id != inst) return float3(0.0f);
        q = p + din * h.t;
        float3 sn;
        resolve_hit_oid_and_normal(h, verts, tri_indices, tri_mats, instances, sn);
        n = (dot(sn, din) < 0.0f) ? -sn : sn;
    }
    cos_o = dot(wi, n);
    cos_i = dot(din, n);
    if (cos_o <= 1e-3f || cos_i <= 1e-3f) return float3(0.0f);
    float3 tr = (1.0f - kiln_foam(h, verts, tri_indices, instances)) * exp(-sig * h.t) * ((1.0f - fresnel_dielectric_gpu(cos_o, 1.0f, ior)) * min(cos_o / cos_i, 1.0f) / (ior * ior));
    if (gather) tr *= kiln_water_focus(h, verts, tri_indices, instances, p, q, wi, din, ior);
    return tr * kiln_through_water(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, q + wi * 2e-3f, wi, dist - h.t);
}
#endif

#ifdef KILN_RICH
// kiln patch k221: what a deep sea sends back up of light that comes through its surface, times pi: all of it for an even sky, and for a
// lamp what was turned more than once. `w` is the share of the light taken from a ray that is turned, not swallowed. Fitted within 0.5 % to a
// simulation (`kiln_water_in`'s way of turning: Henyey-Greenstein 0.6), as the mean over the directions that light has in water.
inline float3 kiln_water_sky(float3 w) { return w * (0.0301f + w * (0.0109f + w * 0.0109f)) / (1.0f - 0.95f * w); }
inline float3 kiln_water_many(float3 w) { return w * w * (0.0403f + w * (0.0080f + w * 0.0023f)) / (1.0f - 0.95f * w); }

// kiln patch k221: the light of the water itself along `way` metres of a ray of `fast` from `o` to `d`. What is turned once is worked out as in
// `pt`, at one place of the ray and for one lamp a sample, with all that keeps the light from there; the rest comes from the two lines above.
KILN_CALL float3 kiln_water_glow(
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    device const GpuLight* lights, uint n_lights,
    device const GpuEnvHeader& eh, device const float4* env_pix,
    uint inst, KilnWater w, float3 o, float3 d, float way, float sh_l2w, float ao, float4 u
) {
    float3 c = max(w.lost + w.spread, float3(1e-5f)), turned = w.spread / c;
    float3 deep = (1.0f - exp(-2.0f * way * (w.lost + w.spread * (1.0f - w.g)))) * INV_PI; // of a sea without a floor
    // a slanted way meets more light near the surface; not so where the light goes round for long
    float3 even = 0.65f * turned * turned * turned * turned;
    float3 slant = mix(float3(0.84f / max(-d.z, 0.4f)), float3(1.0f), even);
    float3 sum = eval_env_sh(float3(0.0f, 0.0f, 1.0f), eh, sh_l2w) * kiln_water_sky(turned) * slant * deep * (0.934f * ao / (w.ior * w.ior));
    if (n_lights == 0u) return sum;
    GpuLight l = lights[pick_light_cdf(lights, n_lights, u.x)];
    // the place: where one of the three colours still has light after the way there and back
    float3 far = max(1.0f - exp(-2.0f * c * way), float3(1e-9f));
    uint k = min(uint(u.y * 3.0f), 2u);
    float t = min(-log(max(1.0f - u.z * far[k], 1e-12f)) / (2.0f * c[k]), way);
    float3 at = 2.0f * c * exp(-2.0f * c * t) / far;
    float3 p = o + d * t, wi, lrad, din = d;
    float dist, lpdf;
    bool is_d;
    if (!sample_gpu_light(l, KILN_PASSES, p, float2(fract(u.y * 3.0f), u.w), wi, dist, lrad, lpdf, is_d, tex_descs, tex_pixels)) return sum;
    float3 tr = kiln_water_light(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, inst, p, wi, dist, c, w.ior, false, din);
    if (!any(tr > 0.0f)) return sum;
    lrad *= kiln_cloud_shade(l, p, wi, eh, env_pix) / max(lpdf * l.cdf_info.x, 1e-6f);
    if (kiln_vol_on(eh)) lrad *= kiln_vol_tr_fast(p, wi, dist, u.w, eh, env_pix);
    sum += lrad * tr * w.spread * exp(-c * t) * (3.0f * vol_eval_hg(dot(d, din), w.g) / max(at.x + at.y + at.z, 1e-12f));
    float up = max(wi.z, 0.0f);
    return sum + lrad * kiln_water_many(turned) * slant * mix(float3(0.84f / max(din.z, 0.4f)), float3(1.0f), even) * deep * (up * (1.0f - fresnel_dielectric_gpu(up, 1.0f, w.ior)) / (w.ior * w.ior));
}
// kiln patch k227: what a mirror shows of a wave: water `h` seen from `o` along `d`. Returned: the sky that wave mirrors where that is open, and
// the sky through a wall so thin that the way in it ends. For its own light (`kiln_water_glow`): a ray from `p` along `down` for `way`, which counts `share`.
KILN_CALL float3 kiln_water_look(
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    device const GpuEnvHeader& eh, device const float4* env_pix,
    HitInfo h, float3 o, float3 d, KilnWater w, thread float3& p, thread float3& down, thread float& way, thread float& share
) {
    float3 n, bn, sum = float3(0.0f);
    resolve_hit_oid_and_normal(h, verts, tri_indices, tri_mats, instances, n);
    if (dot(n, d) > 0.0f) n = -n;
    float c = clamp(-dot(n, d), 1e-3f, 1.0f);
    float3 side = (d + n * c) / w.ior, up = reflect(d, n);
    share = 1.0f - fresnel_dielectric_gpu(c, 1.0f, w.ior);
    p = o + d * h.t;
    down = normalize(side - n * sqrt(max(1.0f - dot(side, side), 1e-4f)));
    way = 1e5f;
    if (!hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p + n * 2e-3f, up, 1e-4f, 1e6f)) sum = eval_env_mip(up, 0.0f, eh, env_pix) * (1.0f - share);
    HitInfo b;
    if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, p, down, 2e-3f, 1e5f, b, false, MASK_ALL_BOUNCE)) {
        way = b.t;
        resolve_hit_oid_and_normal(b, verts, tri_indices, tri_mats, instances, bn);
        float bc = dot(bn, down), k = 1.0f - w.ior * w.ior * (1.0f - bc * bc);
        if (b.inst_id == h.inst_id && bc > 0.0f && k > 0.0f) {
            sum += eval_env_mip(normalize((down - bn * bc) * w.ior + bn * sqrt(k)), 0.0f, eh, env_pix) *
                   (share * (1.0f - fresnel_dielectric_gpu(bc, w.ior, 1.0f)) * exp(-way * (w.lost + w.spread * (1.0f - w.g))));
        }
    }
    return sum;
}
#endif

// Fast mode: the diffusion profile of the same medium (Christensen and Burley 2015, "Approximate Reflectance Profiles
// for Efficient Subsurface Scattering"): R(r) = (e^(-r/d) + e^(-r/3d)) / (8 pi d r), d = mean free path / s(albedo).
inline float3 kiln_sss_d(Surface sp) {
    float3 a = clamp(sp.base_color, 0.0f, 1.0f);
    float3 k = abs(a - 0.8f);
    return max(sp.sss_radius, float3(1e-7f)) / (1.85f - a + 7.0f * k * k * k);
}

// Light a sheet of thickness `t` sends back and lets through (Kubelka and Munk 1931), with the base colour as the
// reflectance of an endless one. KILN_SSS_KM: scattering per mean free path, fits the walk above within some percent.
constant float KILN_SSS_KM = 0.55f;

inline void kiln_sss_sheet(Surface sp, float t, thread float3& refl, thread float3& trans) {
    float3 al = clamp(sp.base_color, 0.001f, 0.999f);
    float3 a = 0.5f * (1.0f / al + al), b = 0.5f * (1.0f / al - al);
    float3 x = min(b * (KILN_SSS_KM * (1.0f - sp.sss_g) * t) / max(sp.sss_radius, float3(1e-7f)), float3(20.0f));
    float3 e = exp(-2.0f * x);
    float3 k = 2.0f / (a * (1.0f - e) + b * (1.0f + e));
    float3 dk = 1.0f - al; // light enters refracted, so dark colours come back a little darker (as from the walk)
    refl = 0.5f * (1.0f - e) * k * (1.0f - 0.25f * dk * sqrt(dk));
    trans = b * exp(-x) * k;
}

#ifdef KILN_RICH
// What a hair of this colour sends on (returned) and back (`ab`), averaged over the places a ray can cross it.
inline float3 kiln_hair_pass(float3 col, float rough, thread float3& ab) {
    float r = clamp(rough, 0.03f, 1.0f);
    float fac = (((((0.245f * r + 5.574f) * r - 10.73f) * r + 2.532f) * r - 0.215f) * r + 5.969f);
    float3 sg = log(clamp(col, 1e-4f, 0.9999f)) / fac;
    float3 tm = exp(-sg * sg * 1.7f);
    ab = 0.09f + 0.0745f * tm * tm;
    return min(0.8281f * tm + 0.01f, float3(0.97f));
}

// How much of the light along `wi` the hairs on its way let by; `n` = hairs crossed (up to 6), `solid` = then a surface.
inline float3 kiln_hair_cross(
    float3 o, float3 wi, float dist, thread uint& n, thread bool& solid,
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts, device const uint* tri_indices, device const uint* tri_mats,
    device const GpuInstance* instances, device const GpuMaterial* mats, device const GpuTexDesc* tex_descs, device const uchar* tex_pixels
) {
    float3 tr = float3(1.0f), ab = float3(0.0f);
    float t = 1e-5f;
    bool go = true;
    n = 0u;
    solid = false;
    for (uint i = 0u; i < 6u && go; ++i) {
        HitInfo b;
        go = hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, wi, t, dist, b, true, MASK_ALL_SHADOW);
        if (go) {
            GpuInstance bi = instances[b.inst_id];
            bool hair = (bi.meta.y & 67584u) == 2048u;
            if (hair) {
                GpuMaterial m = mats[resolve_mat_idx(bi, b.prim_id, tri_mats)];
                tr *= kiln_hair_pass(m.base_color_metal.xyz, m.spec_rough_ior_w.x, ab);
                n += 1u;
            } else {
                solid = true;
            }
            t = kiln_beyond(o, b.t);
            go = hair && t < dist;
        }
    }
    if (go) { // still inside: as many again
        tr *= tr;
        n *= 2u;
    }
    return tr;
}

// The same with nothing left behind a solid surface.
inline float3 kiln_hair_through(
    float3 o, float3 wi, float dist, thread uint& n,
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts, device const uint* tri_indices, device const uint* tri_mats,
    device const GpuInstance* instances, device const GpuMaterial* mats, device const GpuTexDesc* tex_descs, device const uchar* tex_pixels
) {
    bool solid = false;
    float3 tr = kiln_hair_cross(o, wi, dist, n, solid, accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels);
    return solid ? float3(0.0f) : tr;
}
#endif

// Light that reaches the skin at `p`, times what a sheet of the local thickness sends back or lets through.
inline float3 kiln_sss_lit(
    Surface sp, uint inst, float3 p, float3 ng, float3 n, float t_far, uint n_lights, uint sh_spp, float2 l_ign, float sh_l2w, float3 ao, float4 fog,
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    device const GpuLight* lights,
    device const GpuEnvHeader& eh,
    device const float4* env_pix
) {
    // `fog`: the light that fog in front of the skin sends onto it (irradiance), and what it leaves of the sky's.
    // What a thin part lets through is missing on the lit side.
    HitInfo bh;
    bool have_back = kiln_hit_local(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, inst, p - ng * 2e-5f, -ng, t_far, bh);
    float thick = have_back ? bh.t : t_far;
    float3 refl, trans;
    kiln_sss_sheet(sp, thick, refl, trans);
    float3 e = (eval_env_sh(n, eh, sh_l2w) * refl + eval_env_sh(-n, eh, sh_l2w) * trans) * ao * fog.w + fog.xyz * (refl + trans);
    bool in_fog = kiln_vol_on(eh);
    uint loop_n = min(n_lights, 16u);
    for (uint li = 0u; li < loop_n; ++li) {
        GpuLight l = lights[li];
        int lkind = int(l.pos_kind.w + 0.5f);
        uint taps = (light_soft_radius(l) > 1e-4f) ? sh_spp : 1u;
        float2 li_ign = fract(l_ign + float(li) * float2(0.61803399f, 0.32471796f));
        for (uint tap = 0u; tap < taps; ++tap) {
            float3 wi, lrad;
            float ldist, lpdf;
            bool is_d;
            if (sample_gpu_light(l, sp.light_sets, p, vogel_light_uv(lkind, tap, taps, li_ign.x, li_ign.y), wi, ldist, lrad, lpdf, is_d, tex_descs, tex_pixels)) {
                float ndl = dot(n, wi);
                float3 share = refl;
                float3 o = p + ng * 2e-4f;
                if (ndl <= 0.0f || dot(ng, wi) <= 0.0f) {
                    HitInfo fh;
                    ndl = 0.0f;
                    if (kiln_hit_local(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, inst, p - ng * 2e-5f, wi, min(t_far, ldist), fh)) {
                        ndl = abs(dot(kiln_hit_geom_n(fh, verts, tri_indices, instances), wi));
                        float3 r_l;
                        kiln_sss_sheet(sp, min(fh.t, thick), r_l, share);
                        o = p + wi * (fh.t + 2e-4f);
                    }
                }
                float3 to = wi; // k188
                float end = kiln_to_lamp(p, o, to, ldist);
                float3 c = lrad * share * (ndl / (float(taps) * max(lpdf, 1e-5f)));
                if (max(max(c.x, c.y), c.z) > 1e-4f) {
                    if (in_fog) c *= kiln_vol_tr_fast(o, to, end, l_ign.x, eh, env_pix);
                    if (eh.glow_info.y > 0.0f && l.shape.z < 0.5f) c *= kiln_clear_through(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, to, 1e-4f, end).xyz; // k118
                    if (l.shape.z > 0.5f || !hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, to, 1e-4f, end)) {
                        e += c;
                    }
#ifdef KILN_RICH
                    else if (eh.vol_emit.w > 0.0f) { // kiln patch k87: hair on the skin lets a share of the light by
                        uint crossed = 0u;
                        e += c * kiln_hair_through(o, to, end, crossed, accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels);
                    }
#endif
                }
            }
        }
    }
    return e;
}

// The profile is sampled with one point per frame sample. The estimate is the light at the shaded point plus the
// weighted difference to that point, so even light and probes that miss at an edge add no noise. Specular light keeps
// the sharp point and normal.
inline float3 kiln_sss_fast(
    Surface sp, HitInfo hit, float3 wo, float3 u3, float px_m, uint n_lights, uint sh_spp, float2 l_ign, float sh_l2w, float3 ao, float4 fog,
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    device const GpuLight* lights,
    device const GpuEnvHeader& eh, device const float4* env_pix,
    device const uint4* shader_ops
) {
    float3 d = kiln_sss_d(sp);
    float dm = max(max(d.x, d.y), d.z);
    float3 p = sp.pos, ng = sp.geom_n, n = sp.n, w = float3(1.0f), e = float3(0.0f);
    bool go = true;
    for (uint i = 0u; i < 2u && go; ++i) { // one call of kiln_sss_lit: half the code for the driver to compile
        if (i == 1u) {
            float dc = (u3.z < 1.0f / 3.0f) ? d.x : ((u3.z < 2.0f / 3.0f) ? d.y : d.z);
            float ur = clamp((u3.x < 0.25f) ? 1.0f - 4.0f * u3.x : 1.0f - (u3.x - 0.25f) / 0.75f, 1e-4f, 1.0f);
            float r = -log(ur) * ((u3.x < 0.25f) ? dc : 3.0f * dc);
            float3 k = (exp(-r / d) + exp(-r / (3.0f * d))) / d;
            w = k * (3.0f / max(k.x + k.y + k.z, 1e-20f));
            float3 t_b, b_b;
            make_onb(sp.geom_n, t_b, b_b);
            float lift = max(r, 2e-4f);
            float3 o = sp.pos + (t_b * cos(TAU * u3.y) + b_b * sin(TAU * u3.y)) * r + sp.geom_n * lift;
            HitInfo ph;
            go = dm > 0.1f * px_m &&
                kiln_hit_local(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, hit.inst_id, o, -sp.geom_n, 2.0f * lift, ph);
            if (go) {
                Surface q = resolve_surface(ph, o, -sp.geom_n, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, shader_ops, 1u, 0.0f);
                p = q.pos;
                ng = q.geom_n;
                n = q.n;
            }
        }
        if (go) {
            e += w * (kiln_sss_lit(sp, hit.inst_id, p, ng, n, 24.0f * dm, n_lights, sh_spp, l_ign, sh_l2w, ao, fog,
                                   accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, eh, env_pix) - e);
        }
    }
    return e * kiln_sss_layer(sp, wo) * (sp.sss_w * INV_PI);
}

#ifdef KILN_RICH
// kiln patch k87: hair in the fast mode after dual scattering (Zinke, Yuksel, Weber, Keyser 2008): light that crosses
// n hairs on its way arrives n times weakened by what a hair passes on, spread out, and the hairs around the one hit
// send a coloured share of it back. The crossed hairs are counted along the shadow ray, so tufts shade each other.

// Weights fitted to the path tracer (fur patches of three colours under sky, high and low sun).
constant float KILN_FUR_BLUR = 0.300f; // light that crossed hairs, one more scattering
constant float KILN_FUR_MANY = 1.150f; // many scatterings
constant float KILN_FUR_TINT = 1.050f;
constant float KILN_FUR_DEEP = 0.650f; // of that light, left per hair on its way in

// The direction in which a hair looks for the sky: all round in half of the frame samples (`wide`), else after its lobes
// (`f` = what it scatters from there).
inline float3 kiln_hair_sky(KilnHair h, float4 u, thread bool& wide, thread float3& f, thread float& pdf) {
    wide = u.w < 0.5f;
    f = float3(0.0f);
    float z = 1.0f - 2.0f * u.x, q = sqrt(max(1.0f - z * z, 0.0f));
    float3 wi = float3(q * cos(TAU * u.y), q * sin(TAU * u.y), z);
    pdf = 0.25f * INV_PI;
    if (!wide) {
        uint lobe = 0u;
        wi = kiln_hair_sample(h, u.x, u.yz, fract(u.w * 2.0f), lobe);
        f = kiln_hair_eval(h, wi, pdf);
    }
    return wi;
}

// Where light along `wi` leaves or reaches a hair.
inline float3 kiln_hair_from(Surface sp, float3 wi) {
    float h_e = kiln_hair_step(sp.pos);
    return sp.pos + sp.geom_n * (dot(sp.geom_n, wi) >= 0.0f ? h_e : -h_e);
}

// `sky_tr`, `glow`: kiln_vol_glow along kiln_hair_sky.
inline float3 kiln_hair_fast(
    Surface sp, float3 wo, float4 u, uint n_lights, float sh_l2w, float sky_tr, float3 glow, thread uint& rng,
    instance_acceleration_structure accel, bool has_mask,
    device const GpuVertex* verts, device const uint* tri_indices, device const uint* tri_mats,
    device const GpuInstance* instances, device const GpuMaterial* mats, device const GpuTexDesc* tex_descs, device const uchar* tex_pixels,
    device const GpuLight* lights, device const GpuEnvHeader& eh, device const float4* env_pix
) {
    KilnHair h = kiln_hair_setup(sp, wo);
    float3 ab, af = kiln_hair_pass(sp.base_color, sp.roughness, ab);
    float v_wide = 4.0f * h.v + 0.15f;
    // Light scattered many times: nearly diffuse, in the colour the fur has as a whole (Karis 2016, "Physically Based
    // Hair Shading in Unreal"), with a normal across the hair on the viewer's side.
    float3 nf = normalize(wo - h.x * dot(wo, h.x) + float3(0.0f, 0.0f, 1e-6f));
    float3 many = pow(clamp(sp.base_color, 0.0f, 1.0f), float3(KILN_FUR_TINT)) * INV_PI;
    float3 sum = float3(0.0f);
    uint loop_n = min(n_lights, 16u);
    bool in_fog = kiln_vol_on(eh);
    bool wide_sky = false; // the sky lights one kind of scattering per frame sample, in turns
    for (uint i = 0u; i <= loop_n; ++i) { // the lights, then one direction of the world light
        bool sky = i == loop_n;
        float3 wi = float3(0.0f, 0.0f, 1.0f), rad = float3(0.0f), f = float3(0.0f);
        float dist = 1e6f, pdf = 1.0f;
        bool is_d, ok = true;
        uint li = 0u;
        if (sky) {
            wi = kiln_hair_sky(h, u, wide_sky, f, pdf);
            rad = eval_env_sh(wi, eh, sh_l2w) * (2.0f * INV_PI);
        } else {
            li = (n_lights <= 16u) ? i : pick_light_cdf(lights, n_lights, rng_f32(rng));
            float mul = (n_lights <= 16u) ? 1.0f : (1.0f / (16.0f * max(lights[li].cdf_info.x, 1e-6f)));
            ok = sample_gpu_light(lights[li], sp.light_sets, sp.pos, rng_f32_2(rng), wi, dist, rad, pdf, is_d, tex_descs, tex_pixels);
            float unused = 0.0f;
            if (ok) f = kiln_hair_eval(h, wi, unused);
            rad *= mul;
        }
        ok = ok && pdf > 1e-7f && ((sky && in_fog) || max(max(rad.x, rad.y), rad.z) > 1e-6f);
        if (ok) {
            uint n = 0u;
            bool solid = false, open = !sky && lights[li].shape.z > 0.5f; // k100: a light without shadows
            float3 tr = float3(1.0f);
            float3 o = kiln_hair_from(sp, wi);
            if (!open) tr = kiln_hair_cross(o, wi, dist - 1e-4f, n, solid, accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels);
            float fog = 1.0f;
            if (in_fog && sky) { // what the fog leaves of the sky, and the light it sends itself
                rad = rad * (solid ? 0.0f : sky_tr) + glow * 2.0f;
                solid = false;
            } else if (in_fog) {
                fog = kiln_vol_tr_fast(sp.pos, wi, dist, 0.5f, eh, env_pix);
            }
            if (!solid) {
                float3 one = tr * f;
                if (n > 0u && !sky) { // light that crossed hairs is spread out: one forward and one backward lobe are left
                    float si = clamp(dot(wi, h.x), -1.0f, 1.0f);
                    float cphi = cos(atan2(dot(wi, h.z), dot(wi, h.y)) - h.phi_o);
                    float wide = kiln_hair_mp(si, kiln_cos_of(si), h.sin_o, h.cos_o, v_wide) * (0.5f * INV_PI);
                    one = tr * (ab * (1.0f + cphi) + af * (1.0f - cphi)) * (wide * KILN_FUR_BLUR);
                }
                if (!sky || wide_sky) one += many * (KILN_FUR_MANY * 0.25f * (dot(nf, wi) + 1.0f) * pow(KILN_FUR_DEEP, float(n)));
                sum += rad * one * (fog / pdf);
            }
        }
    }
    return sum;
}
#endif

// kiln patch k51: Metal compiles kiln_shade_blend as a function of its own. Inlined into
// kernel_kiln_transparent's layer loop, Apple's compiler (macOS 27, Apple M6) made blended surfaces come out with
// random 8x4-pixel blocks (one SIMD group each) that changed from run to run on the same frame (motion_graphics
// frames 30 / 59; Vulkan exact and stable). Zero-initialising the kernel's locals did not help; any change to the
// inlined body moved or removed the blocks. Costs ~0.1 ms at 1080p. slangc (Vulkan) still inlines it.
#if defined(__METAL_VERSION__)
#define KILN_SHADE_BLEND_FN __attribute__((noinline)) float3
#else
#define KILN_SHADE_BLEND_FN inline float3
#endif
KILN_SHADE_BLEND_FN kiln_shade_blend(
    HitInfo hit, float3 ray_o, float3 ray_d, float cone_spread, uint n_lights, bool has_mask, float sh_l2w,
    float2 l_ign, uint sh_spp, bool iso,
    instance_acceleration_structure accel,
    device const GpuVertex* verts,
    device const uint* tri_indices,
    device const uint* tri_mats,
    device const GpuInstance* instances,
    device const GpuMaterial* mats,
    device const GpuTexDesc* tex_descs,
    device const uchar* tex_pixels,
    device const GpuLight* lights,
    device const GpuEnvHeader& eh,
    device const float4* env_pix,
    device const uint4* shader_ops
#ifdef KM_HOOK
    , uint4 km_rec = uint4(0u)
#endif
#ifdef KILN_RICH
    , uint w_inst = INVALID_PRIM, float w_deep = 0.0f // kiln patch k221: the water this lies in, and how many metres of it lie above
#endif
) {
    float3 wo = -ray_d;
    Surface sp = resolve_surface(hit, ray_o, ray_d, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, shader_ops, 0u, cone_spread);
#ifdef KM_HOOK
    if (km_rec.w != 0u) km_apply_small(sp, km_rec);
#endif
#ifdef KILN_RICH
    bool wet = KILN_ALSO(water, w_inst != INVALID_PRIM); // kiln patch k221
    float3 w_sig = float3(0.0f);
    float w_ior = 1.33f;
    if (wet) {
        KilnWater w = kiln_water_in(w_inst, tri_mats, instances, mats);
        w_sig = w.lost + w.spread * (1.0f - w.g); // most of what is turned goes on nearly as before
        w_ior = w.ior;
    }
#endif
    if ((sp.material_flags & 256u) != 0u) return sp.base_color;
    kiln_round_edges(sp, hit, normalize(-ray_d), hit.t * max(cone_spread, 0.0f), true, as_type<uint>(eh.glow_info.z), verts, tri_indices, tri_mats, instances, mats); // k119
    bool soft = (instances[hit.inst_id].meta.y & 256u) != 0u; // kiln patch k90
#if defined(KILN_RICH) && !defined(KILN_MAT)
    bool mist = soft && (instances[hit.inst_id].meta.y & 1056u) == 1056u;
#endif
    sp.sss_w = 0.0f; // kiln patch k83: a layer seen through others is lit without subsurface scattering
    // kiln patch k38: isotropic specular (Blender EEVEE has no anisotropy).
    if (iso) {
        sp.alpha_x = max(sp.roughness * sp.roughness, 0.004f);
        sp.alpha_y = sp.alpha_x;
    }
    float3 col = sp.emission;
    float3 sh_o = sp.pos + sp.geom_n * 2e-4f;
    // kiln patch k37: lights are sampled like kernel_realtime does (stratified Vogel / R2 taps rotated by the
    // per-pixel, per-frame IGN `l_ign`), so blended surfaces get soft shadows and area-light shapes over the
    // accumulated samples. One fixed sample (u = 0.5) gave hard shadows from a tilted sun direction.
    // kiln patch k90: one shadow ray for a group of lights, as in kernel_realtime
    float3 grp_sum = float3(0.0f), grp_wi = float3(0.0f), grp_o = float3(0.0f);
    float grp_w = 0.0f, grp_end = 0.0f, grp_u = fract(l_ign.y + float(hit.prim_id & 1023u) * 0.75487767f);
    // kiln patch m09, m10
    float3 m_f0 = mix(float3(pow((sp.ior - 1.0f) / (sp.ior + 1.0f), 2.0f) * sp.spec_w), sp.base_color, sp.metalness);
    float3 m_gain = kiln_bounce_gain(m_f0, kiln_split_sum(sp.roughness, clamp(dot(sp.n, wo), 0.01f, 1.0f)));
    for (uint li = 0u; li < n_lights; ++li) {
        GpuLight l = lights[li];
        int lkind = int(l.pos_kind.w + 0.5f);
        uint l_taps = (light_soft_radius(l) > 1e-4f) ? sh_spp : 1u;
        float inv_taps = 1.0f / float(l_taps);
        float l_ign1 = fract(l_ign.x + float(li) * 0.61803399f);
        float l_ign2 = fract(l_ign.y + float(li) * 0.32471796f);
        for (uint tap = 0u; tap < l_taps; ++tap) {
            float3 wi, lrad;
            float ldist, lpdf;
            bool is_d;
            float2 u = vogel_light_uv(lkind, tap, l_taps, l_ign1, l_ign2);
            if (!sample_gpu_light(l, sp.light_sets, sp.pos, u, wi, ldist, lrad, lpdf, is_d, tex_descs, tex_pixels)) continue;
#ifdef KILN_RICH
            lrad *= kiln_cloud_shade(l, sp.pos, wi, eh, env_pix); // kiln patch k233: as on solid things
            if (KILN_ALSO(water, wet)) { // kiln patch k221: under water a lamp's light comes bent, gathered by the ripples and weaker, as in `pt`
                float3 din = wi, tr = exp(-w_sig * w_deep);
                if (l.shape.z < 0.5f) tr = kiln_water_light(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, w_inst, sh_o, wi, ldist, w_sig, w_ior, true, din);
                float down = dot(sp.n, din);
                if (down > 1e-4f && any(tr > 0.0f)) {
                    col += kiln_direct_light(sp, wo, din, down, l, 0.0f, lpdf, lrad * tr, m_gain, fract(l_ign + float2(0.37f, 0.71f)), tex_descs, tex_pixels) * inv_taps;
                }
                continue;
            }
#endif
            float ndl = dot(sp.n, wi);
            bool behind = sp.transl_w > 0.0f && ndl < 0.0f; // kiln patch k82
            if (behind && !soft) ndl = -ndl;
            float3 sh_p = soft ? sp.pos + wi * 2e-4f : behind ? (sp.pos - sp.geom_n * 2e-4f) : sh_o + sp.geom_n * kiln_lift(sp, wi);
            float m_size = behind ? 0.0f : ((lkind == 0) ? light_soft_radius(l) : light_soft_radius(l) / ldist);
            float2 m_u = fract(l_ign + float2(0.37f, 0.71f) + float(tap) * float2(inv_taps, 0.61803399f));
            float3 to = wi; // k188
            float end = kiln_to_lamp(sp.pos, sh_p, to, ldist);
            if (eh.glow_info.y > 0.0f && l.shape.z < 0.5f) lrad *= kiln_clear_through(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, to, 1e-4f, end).xyz; // k118
            if (l.shape.w > 0.5f) { // kiln patch k90
                if (!soft && ndl <= 1e-4f) continue;
                float3 c = soft ? sp.base_color * lrad * (0.5f * INV_PI * abs(ndl) / max(lpdf, 1e-5f))
                                : kiln_direct_light(sp, wo, wi, ndl, l, m_size, lpdf, lrad, m_gain, m_u, tex_descs, tex_pixels);
                c *= inv_taps;
                float gw = luma(c);
                grp_w += gw;
                grp_sum += c;
                if (gw > 0.0f && grp_u * grp_w < gw) {
                    grp_wi = to;
                    grp_end = end;
                    grp_o = sh_p;
                    grp_u *= grp_w / gw; // still even in 0..1 after the choice
                } else if (grp_w > gw) {
                    grp_u = (grp_u * grp_w - gw) / (grp_w - gw);
                }
                continue;
            }
            if (soft) { // kiln patch k90: half diffuse, half translucent
#if defined(KILN_RICH) && !defined(KILN_MAT) // beside the graphs NVIDIA's compiler (595) finds no end with this loop of rays
                if (KILN_ALSO(water, mist)) { // kiln patch k227: drops, mist and water let light on; k233: every puff in the way takes its share
                    if (l.shape.z < 0.5f) lrad *= kiln_through_water(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, to, end);
                } else
#endif
                if (l.shape.z < 0.5f && hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, to, 1e-4f, end)) continue;
                col += sp.base_color * lrad * (0.5f * INV_PI * abs(ndl) * inv_taps / max(lpdf, 1e-5f));
                continue;
            }
            if (ndl <= 1e-4f) continue;
            if (l.shape.z < 0.5f && hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, to, 1e-4f, end)) continue;
            col += kiln_direct_light(sp, wo, wi, ndl, l, m_size, lpdf, lrad, m_gain, m_u, tex_descs, tex_pixels) * inv_taps;
        }
    }
    if (grp_w > 0.0f && !hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, grp_o, grp_wi, 1e-4f, grp_end)) {
        col += grp_sum;
    }
    float3 open = float3(1.0f);
#if defined(KILN_RICH) && !defined(KILN_MAT)
    if (KILN_ALSO(water, mist)) { // kiln patch k233: a puff in the tube of a wave sees little of the sky: one ray a sample asks for it
        float2 u = fract(l_ign.yx + float(hit.prim_id & 1023u) * float2(0.7548777f, 0.5698403f));
        float3 t1, t2, side = u.x < 0.5f ? sp.n : -sp.n;
        make_onb(side, t1, t2);
        float r2 = fract(u.x * 2.0f), phi = 2.0f * PI * u.y;
        float3 d = normalize((t1 * cos(phi) + t2 * sin(phi)) * sqrt(r2) + side * sqrt(max(1.0f - r2, 0.0f)));
        d.z = abs(d.z); // down there is the sea
        open = kiln_through_water(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sp.pos + d * 2e-4f, d, 1e6f, true);
    }
#endif
    if (soft) return col + open * (eval_env_sh(sp.n, eh, sh_l2w) + eval_env_sh(-sp.n, eh, sh_l2w)) * sp.base_color * (0.5f * INV_PI); // k90
    float nov = clamp(dot(sp.n, wo), 0.01f, 1.0f);
    float f0_d = pow((sp.ior - 1.0f) / (sp.ior + 1.0f), 2.0f) * sp.spec_w;
    float3 f0 = mix(float3(f0_d), sp.base_color, sp.metalness);
#ifdef KILN_RICH // kiln patch k223
    if (KILN_ALSO(layers, sp.coat_w > 1e-3f)) f0 = mix(sp.coat_col * f0_d, sp.base_color, sp.metalness);
    f0 = kiln_filmed_front(sp, nov, f0);
#endif
    float3 f_spec = kiln_reflectance(f0, sp.roughness, nov);
    float3 world = kiln_probe_spec(sp.n, wo, sp.roughness, eh, env_pix, sh_l2w) * f_spec;
    float f_spec_d = kiln_reflectance(float3(f0_d), sp.roughness, nov).x;   // kiln patch k35
    world += eval_env_sh(sp.n, eh, sh_l2w) * sp.base_color * ((1.0f - f_spec_d) * (1.0f - sp.metalness) * INV_PI);
    if (sp.coat_w > 1e-3f) { // kiln patch m11
        float3 cn = kiln_coat_normal(sp);
        float rc = sp.coat_w * kiln_reflectance(float3(kiln_coat_f0(sp)), sp.coat_r, clamp(dot(cn, wo), 0.01f, 1.0f)).x;
        world = world * (1.0f - rc) + kiln_probe_spec(cn, wo, sp.coat_r, eh, env_pix, sh_l2w) * rc;
    }
#ifdef KILN_RICH // kiln patch k223
    if (KILN_ALSO(layers, sp.fuzz_w > 1e-3f && (sp.material_flags & (1u << 14)) == 0u))
        world = world * kiln_fuzz_keep(sp, wo) + eval_env_sh(sp.n, eh, sh_l2w) * sp.fuzz_col * (sp.fuzz_w * kiln_sheen(nov, sp.fuzz_r).z * INV_PI);
#endif
#ifdef KILN_RICH
    if (KILN_ALSO(water, wet)) world *= 0.934f / (w_ior * w_ior) * exp(-1.2f * w_deep * w_sig); // k221
#endif
    return col + world;
}

kernel void kernel_realtime(
    instance_acceleration_structure accel [[buffer(0)]],
    device const GpuVertex* verts [[buffer(1)]],
    device const uint* tri_indices [[buffer(2)]],
    device const uint* tri_mats [[buffer(3)]],
    device const GpuInstance* instances [[buffer(4)]],
    device const GpuMaterial* mats [[buffer(5)]],
    device const GpuTexDesc* tex_descs [[buffer(6)]],
    device const uchar* tex_pixels [[buffer(7)]],
    device const GpuLight* lights [[buffer(8)]],
    device const GpuEnvHeader* env_hdr [[buffer(9)]],
    device const float4* env_pix [[buffer(10)]],
    device const GpuFrameParams* fp_ptr [[buffer(11)]],
    device GpuPixelOut* out_buf [[buffer(12)]],
    device float4* history_hdr [[buffer(13)]],
    device float2* mv_buf [[buffer(14)]],
    device const uint4* shader_ops [[buffer(15)]],
    device half4* shadow_vis_out [[buffer(16)]],
    device half4* direct_unocc_out [[buffer(17)]],
    device const float4* kiln_ssr [[buffer(18)]],
    device const uint4* km_aux [[buffer(19)]], // kiln patch m03
    uint2 gid [[thread_position_in_grid]]
) {
    GpuFrameParams fp = *fp_ptr;
    uint w = fp.dims_spp_bounces.x, h = fp.dims_spp_bounces.y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;
    if ((fp.opts.x & 2097152u) != 0u && out_buf[kiln_tile(gid, w, h)].beauty_alpha.x > 0.0f) return; // kiln patch k140

    uint rng = (gid.x * 1973u ^ gid.y * 9277u ^ (fp.flags_seed.w * 26699u + fp.flags_seed.z * 911u)) | 1u;
    float3 ray_o;
    float3 ray_d = kiln_primary_ray(gid, fp, float2(0.5f, 0.5f), tex_pixels, ray_o);
    bool no_ray = all(ray_d == 0.0f); // kiln patch k93: black outside the lens
    if (no_ray) ray_d = fp.cam_fwd_far.xyz;

    // Screen-space Interleaved Gradient Noise (IGN) with temporal frame offset for blue-noise soft shadows, RTAO, and god rays
    float frame_f = float(fp.flags_seed.w & 31u);
    float ign = fract(52.9829189f * fract(0.06711056f * float(gid.x) + 0.00583715f * float(gid.y) + 0.137f * frame_f));
    float ign2 = fract(52.9829189f * fract(0.06711056f * float(gid.x + 17u) + 0.00583715f * float(gid.y + 31u) + 0.293f * frame_f));
    // kiln patch k225: `ign` moves with the sample, and times 5 or 11 its steps fight those of a sequence. Where a sequence is
    // added, the noise of the pixel stays and the sequence goes on past 32: foam, fog and water had grain that no sample took away.
    float2 px = float2(fract(52.9829189f * fract(0.06711056f * float(gid.x) + 0.00583715f * float(gid.y))),
                       fract(52.9829189f * fract(0.06711056f * float(gid.x + 17u) + 0.00583715f * float(gid.y + 31u))));
    float sample_n = float(fp.flags_seed.w);

    HitInfo hit;
    GpuPixelOut po;
    bool has_mask = (fp.opts.x & 2u) != 0u;
    uint n_lights = fp.flags_seed.y;
    // kiln patch k07: with opts.x bit 3 the translucent BLEND layers are skipped here and composited by kernel_kiln_transparent.
    // kiln patch k20: with opts.x bit 6 every BLEND surface is left to kernel_kiln_transparent (EEVEE draw order).
    float prim_bxi = ((fp.opts.x & 8u) != 0u) ? (((fp.opts.x & 64u) != 0u) ? 2.5f : 1.995f) : -1.0f;
    bool kiln_edge = (fp.opts.x & 1024u) != 0u; // kiln patch k52
    // kiln patch k15: pixel cone angle for texture LOD when `opts.x` bit 4 is set (perspective cameras).
    float cone_spread = ((fp.opts.x & 16u) != 0u && fp.opts.z != 1u) ? 2.0f * fp.cam_up_hh.w / float(h) : 0.0f;
    // kiln patch k142: this ray stops at no surface of the two alpha groups when all they hold is BLEND
    bool blend_only = (fp.opts.x & 524288u) != 0u;
    uint groups = blend_only ? (MASK_ALL_VISIBLE & ~(MASK_ALPHA_SHADOW | MASK_ALPHA_NOSHADOW)) : MASK_ALL_VISIBLE;
    // kiln patch m03: with material graphs the camera ray and what graphs feed were done by the kernels before this one
    uint km_on = env_hdr->_pad.w;
    if (km_on != 0u) hit = km_hit(out_buf[idx]);
    bool miss = no_ray || (km_on != 0u ? hit.inst_id == INVALID_PRIM : !hw_closest(accel, has_mask && !blend_only, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, ray_o, ray_d, fp.cam_pos_near.w, fp.cam_fwd_far.w, hit, false, groups, prim_bxi, cone_spread, true));
    // kiln patch k117: holdouts and shadow catchers show the world too, or nothing
    uint matte = miss ? 0u : kiln_matte(hit, tri_mats, instances);
    if (miss || matte != 0u) {
        bool clear = fp.opts.y != 0u; // kiln patch k116: no world behind the objects, only what fog adds in front of it
        float sky_a = clear ? 0.0f : 1.0f;
        float3 disc = kiln_sun_disc(ray_d, lights, *env_hdr); // kiln patch k128
        float3 bg = (no_ray || clear || matte == 1u) ? float3(0.0f) : eval_env_bg(ray_d, *env_hdr, env_pix) + disc;
#ifdef KILN_RICH
        if (kiln_clouds_on(*env_hdr) && !(no_ray || clear || matte == 1u)) { // kiln patch k125
            bg = kiln_cloudy_sky(ray_o, ray_d, disc, 64u, fract(ign + float(fp.flags_seed.w) * 0.61803399f), *env_hdr, env_pix);
        }
#endif
        float keep = 1.0f;
        if (matte >= 2u) {
            float3 c_n, c_t, c_b;
            resolve_hit_oid_and_normal(hit, verts, tri_indices, tri_mats, instances, c_n);
            if (dot(c_n, ray_d) > 0.0f) c_n = -c_n;
            make_onb(c_n, c_t, c_b);
            keep = 0.0f;
            for (uint i = 0u; i < 4u; ++i) {
                float3 sky_d = c_n;
                float w_sum = 0.0f;
                for (uint k = 0u; k < 4u; ++k) {
                    float2 u = rng_f32_2(rng);
                    float r = sqrt(u.x), phi = TAU * u.y;
                    float3 d = normalize(c_t * (r * cos(phi)) + c_b * (r * sin(phi)) + c_n * sqrt(max(1.0f - u.x, 0.0f)));
                    float w = luma(eval_env_dir(d, *env_hdr, env_pix));
                    w_sum += w;
                    if (w > 0.0f && rng_f32(rng) * w_sum <= w) sky_d = d;
                }
                keep += 0.25f * kiln_catch(ray_o + ray_d * hit.t, c_n, sky_d, 1u, fp.opts.x, accel, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, n_lights, *env_hdr, rng);
            }
            bg *= keep;
            if (clear) sky_a = 1.0f - keep;
        }
        float far = miss ? 1e30f : hit.t, seen = 1000.0f;
#ifdef KILN_RICH
        if (!no_ray && kiln_splats_on(*env_hdr)) { // kiln patch k120
            float zc = dot(ray_d, fp.cam_fwd_far.xyz);
            KilnSplats g = kiln_splats(*env_hdr, env_pix, float2(gid) + 0.5f - fp.shift_jit.zw, -1e30f, miss ? 1e30f : hit.t * zc);
            bg = bg * g.tr + g.rgb;
            keep *= g.tr;
            if (clear) sky_a = 1.0f - keep;
            if (g.tr < 0.5f) {
                far = g.depth / max(zc, 1e-4f);
                seen = far;
            }
        }
#endif
        if (!no_ray && kiln_vol_on(*env_hdr)) {
            float vol_jit = fract(ign + float(fp.flags_seed.w) * 0.61803399f);
            float vol_tr = 1.0f;
            float3 vol_in = kiln_vol_fast(
                accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels,
                lights, n_lights, *env_hdr, env_pix, ray_o, ray_d, miss ? fp.cam_fwd_far.w : hit.t, vol_jit, rng, vol_tr
            );
            bg = bg * vol_tr + vol_in;
            if (clear) sky_a = 1.0f - vol_tr * keep;
            float taa_a = fp.prev_pos_taa.w;
            if (taa_a > 0.0f && fp.prev_fwd_still.w > 0.5f) {
                float4 prev = history_hdr[idx];
                float w_c = taa_a / (1.0f + luma(bg));
                float w_h = (1.0f - taa_a) / (1.0f + luma(prev.xyz));
                bg = (bg * w_c + prev.xyz * w_h) / max(w_c + w_h, 1e-6f);
            }
        }
        po.beauty_alpha = float4(bg, sky_a);
        po.albedo_rough = float4(1.0f);
        if (!miss && (fp.opts.x & 65536u) != 0u) po.albedo_rough = float4(as_type<float>(hit.inst_id), as_type<float>(hit.prim_id), hit.u, hit.v); // k142
        po.normal_depth = float4(0.0f, 0.0f, 0.0f, far);
        po.meta = float4(0.0f);
        out_buf[idx] = po;
        if ((fp.opts.x & 131072u) == 0u) { // kiln patch k142: a sample before the last: nobody reads its history
            history_hdr[idx] = float4(bg, seen < 1000.0f ? seen : 1e30f);
            mv_buf[idx] = project_prev_mv(ray_o + ray_d * seen, gid, fp);
        }
        shadow_vis_out[idx] = half4(1.0h, 1.0h, 1.0h, 0.0h);
        direct_unocc_out[idx] = half4(0.0h);
        return;
    }

    Surface sp = resolve_surface(hit, ray_o, ray_d, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, shader_ops, 0u, cone_spread);
    if (km_on != 0u) {
        GpuMaterial km_m = mats[resolve_mat_idx(instances[hit.inst_id], hit.prim_id, tri_mats)];
        if ((km_m.shader_range.y & 0x80000000u) != 0u) km_apply(sp, km_m, out_buf[idx], normalize(-ray_d));
    }
    kiln_round_edges(sp, hit, normalize(-ray_d), hit.t * max(cone_spread, 0.0f), true, as_type<uint>(env_hdr->glow_info.z), verts, tri_indices, tri_mats, instances, mats); // k119
#ifdef KILN_RICH
    // kiln patch k221: foam as in `pt`: this sample meets it or the water.
    if (KILN_ALSO(water, sp.foam > 0.0f) && fract(px.x * 5.17f + px.y * 2.39f + sample_n * 0.61803399f) < sp.foam) kiln_foam_look(sp);
#endif
    // kiln patch k38: isotropic specular with `opts.x` bit 7 (Blender EEVEE has no anisotropy).
    if ((fp.opts.x & 128u) != 0u) {
        sp.alpha_x = max(sp.roughness * sp.roughness, 0.004f);
        sp.alpha_y = sp.alpha_x;
    }
    // kiln patch k141: an unlit surface, or one that returns no light (a photo backdrop: black, no specular, only
    // emission), has its colour already: no lights, no world, no shadow to filter.
    if ((sp.material_flags & 256u) != 0u ||
        (all(sp.base_color == 0.0f) && sp.metalness == 0.0f && sp.spec_w == 0.0f && sp.coat_w == 0.0f && sp.fuzz_w == 0.0f &&
         sp.trans_w == 0.0f && sp.transl_w == 0.0f && sp.sss_w == 0.0f && sp.hair == 0.0f &&
         as_type<uint>(mats[resolve_mat_idx(instances[hit.inst_id], hit.prim_id, tri_mats)].det8.w) == 0u)) {
        bool front = kiln_vol_on(*env_hdr) && (sp.material_flags & 1048576u) == 0u; // something lies between the camera and the surface (k133: not before a picture that holds its fog)
#ifdef KILN_RICH
        front = front || kiln_clouds_on(*env_hdr) || kiln_splats_on(*env_hdr);
#endif
        if (!front && fp.prev_pos_taa.w <= 0.0f) {
            float3 glow = (sp.material_flags & 256u) != 0u ? sp.base_color : sp.emission;
            po.beauty_alpha = float4(glow, 1.0f);
            po.albedo_rough = float4(sp.base_color, sp.roughness);
            po.normal_depth = float4(sp.n, hit.t);
            po.meta = float4(0.0f, as_type<float>(sp.obj_id), 0.0f, 0.0f);
            if ((fp.opts.x & 65536u) != 0u) po.albedo_rough = float4(as_type<float>(hit.inst_id), as_type<float>(hit.prim_id), hit.u, hit.v); // k142
            out_buf[idx] = po;
            if ((fp.opts.x & 131072u) == 0u) {
                history_hdr[idx] = float4(glow, hit.t);
                mv_buf[idx] = project_prev_mv(sp.pos, gid, fp);
            }
            shadow_vis_out[idx] = half4(1.0h, 1.0h, 1.0h, 0.0h);
            direct_unocc_out[idx] = half4(0.0h);
            return;
        }
    }
    float3 wo = normalize(-ray_d);
    float3 sh_o = sp.pos + sp.geom_n * 2e-4f;
    // kiln patch k82: a closed translucent shape (instance flag 32: an ear, a balloon) has two walls. With `t` through and
    // `r` back into the shape at each, parallel walls pass t^2 / (1 - r^2) and send t^2 r / (1 - r^2) back to the lit side.
    bool solid = sp.transl_w > 0.0f && (instances[hit.inst_id].meta.y & 1024u) != 0u;
    if (solid) {
        float3 t = sp.transl_col * sp.transl_w;
        float3 r = min(sp.base_color * ((1.0f - sp.transl_w) * (1.0f - sp.metalness)), float3(0.95f));
        float3 both = t * t / (1.0f - r * r);
        sp.base_color += both * r * ((1.0f - sp.metalness) / max(1.0f - sp.transl_w, 0.05f));
        sp.transl_col = both / sp.transl_w;
    }
    // kiln patch k14: toon ramp texture of the hit material (det8.w = id + 1; 0 = none) and its diffuse irradiance.
    uint hit_mat = resolve_mat_idx(instances[hit.inst_id], hit.prim_id, tri_mats);
    // kiln patch k66: det8.w bits = ramp tex id + 1 (low 16 bits) | rim width x 255 (bits 16..23).
    uint toon_bits = as_type<uint>(mats[hit_mat].det8.w);
    int toon_tex = int(toon_bits & 0xFFFFu) - 1;
    float3 toon_e = float3(0.0f);

    // Direct lights with IGN Vogel-disk soft shadows + physical contact-hardening blocker distance
    float3 direct_occ = float3(0.0f);
    float3 direct_unocc = float3(0.0f);
    uint sh_spp = clamp(uint(fp.aperture_scale.y + 0.5f), 1u, 16u);
    float inv_sh_spp = 1.0f / float(sh_spp);
    float px_per_m = float(h) / max(2.0f * hit.t * fp.cam_up_hh.w, 1e-4f);
    float penumbra_px = 0.0f;
    float sh_occ_sum = 0.0f;
    float sh_den = 0.0f;
    // kiln patch k90: the lights of a group share one shadow ray, sent to one of them picked by what each would add.
    float3 grp_sum = float3(0.0f), grp_toon = float3(0.0f), grp_wi = float3(0.0f), grp_c = float3(0.0f), grp_o = float3(0.0f);
    float grp_w = 0.0f, grp_dist = 0.0f, grp_r = 0.0f;
    // kiln patch m09, m10
    float3 m_f0 = mix(float3(pow((sp.ior - 1.0f) / (sp.ior + 1.0f), 2.0f) * sp.spec_w), sp.base_color, sp.metalness);
    float3 m_gain = kiln_bounce_gain(m_f0, kiln_split_sum(sp.roughness, clamp(dot(sp.n, wo), 0.01f, 1.0f)));
    float2 m_u = fract(float2(fract(52.9829189f * fract(0.06711056f * float(gid.x + 37u) + 0.00583715f * float(gid.y + 11u))),
                              fract(52.9829189f * fract(0.06711056f * float(gid.x + 5u) + 0.00583715f * float(gid.y + 61u))))
                       + frame_f * float2(0.7548777f, 0.5698403f));
    // kiln patch k21: unlit surfaces (k17) skip the lights and their shadow rays.
    uint loop_n = ((sp.material_flags & 256u) != 0u || sp.hair > 0.0f) ? 0u : ((n_lights <= 16u) ? n_lights : 4u);
    for (uint ti = 0u; ti < loop_n; ++ti) {
        uint li = (n_lights <= 16u) ? ti : pick_light_cdf(lights, n_lights, rng_f32(rng));
        float weight_mul = (n_lights <= 16u) ? 1.0f : (0.25f / max(lights[li].cdf_info.x, 1e-6f));
        GpuLight l = lights[li];
        int lkind = int(l.pos_kind.w + 0.5f);
        float soft_r = light_soft_radius(l);
        // Only trace multiple stratified rays when the light actually has finite size (`soft_r > 1e-4`)
        uint l_taps = (soft_r > 1e-4f) ? sh_spp : 1u;
        float inv_taps = 1.0f / float(l_taps);
        // Measure exact blocker hit distance for contact hardening on primary soft lights
        bool measure_blocker = (soft_r > 1e-4f) && (n_lights <= 4u || ti < 2u);
        float l_ign1 = fract(ign + float(ti) * 0.61803399f);
        float l_ign2 = fract(ign2 + float(ti) * 0.32471796f);

        for (uint tap = 0u; tap < l_taps; ++tap) {
            float3 wi, lrad;
            float ldist, lpdf;
            bool is_d;
            float2 u = vogel_light_uv(lkind, tap, l_taps, l_ign1, l_ign2);
            if (sample_gpu_light(l, sp.light_sets, sp.pos, u, wi, ldist, lrad, lpdf, is_d, tex_descs, tex_pixels)) {
                float ndl = dot(sp.n, wi);
                bool behind = sp.transl_w > 0.0f && ndl < 0.0f; // kiln patch k82: light from the far side
                if (behind) ndl = -ndl;
                float3 sh_p = behind ? (sp.pos - sp.geom_n * 2e-4f) : sh_o + sp.geom_n * kiln_lift(sp, wi);
                float lamp_d = ldist;
                if (behind && solid) { // the light enters at the far wall: shadow and cosine are taken there
                    HitInfo wall;
                    if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, wi, 1e-4f, ldist - 1e-4f, wall, true, MASK_ALL_BOUNCE) && wall.inst_id == hit.inst_id) {
                        ndl = abs(dot(kiln_hit_geom_n(wall, verts, tri_indices, instances), wi));
                        sh_p += wi * (wall.t + 2e-4f);
                        ldist -= wall.t + 2e-4f;
                    }
                }
                if (ndl > 1e-4f && max(max(lrad.x, lrad.y), lrad.z) * ndl > 1e-3f) {
                    // kiln patch m10
                    float3 contrib = kiln_direct_light(sp, wo, wi, ndl, l, behind ? 0.0f : ((lkind == 0) ? soft_r : soft_r / ldist),
                                                       lpdf, lrad, m_gain, fract(m_u + float(tap) * float2(inv_taps, 0.61803399f)),
                                                       tex_descs, tex_pixels) * (weight_mul * inv_taps);
                    if (kiln_vol_on(*env_hdr)) {
                        contrib *= kiln_vol_tr_fast(sh_p, wi, ldist, ign, *env_hdr, env_pix);
                    }
#ifdef KILN_RICH
                    contrib *= kiln_cloud_shade(l, sh_p, wi, *env_hdr, env_pix); // kiln patch k125
#endif
                    float3 to = wi; // kiln patch k188: for the rays that do not go through kiln_light_blocked
                    float end = kiln_to_lamp(sp.pos, sh_p, to, lamp_d);
                    if ((fp.opts.x & KILN_CLEAR) != 0u && l.shape.z < 0.5f) contrib *= kiln_clear_through(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, to, 1e-4f, end).xyz; // k118
                    direct_unocc += contrib;
                    // kiln patch k90; m03: with cut-outs by graph every light has its own ray, in kernel_kiln_mat_rays
                    if (l.shape.w > 0.5f && ((km_on & 4u) == 0u || ti * sh_spp + tap >= 128u)) {
                        float gw = luma(contrib);
                        grp_w += gw;
                        grp_sum += contrib;
                        if (!behind) grp_toon += lrad * ((ndl * weight_mul * inv_taps) / max(lpdf, 1e-5f));
                        if (rng_f32(rng) * grp_w < gw) {
                            grp_wi = wi;
                            grp_dist = ldist;
                            grp_r = soft_r;
                            grp_c = l.pos_kind.xyz;
                            grp_o = sh_p;
                        }
                        continue;
                    }
                    sh_den += inv_taps;
                    bool occ;
                    // kiln patch k52: EEVEE's light-centre shadow map (point, spot and area lights).
                    bool edge = kiln_edge && lkind >= 1 && lkind <= 4;
                    uint km_slot = ti * sh_spp + tap; // kiln patch m03
                    if (l.shape.z > 0.5f) { // kiln patch k100
                        occ = false;
                    } else if ((km_on & 4u) != 0u && km_slot < 128u) {
                        occ = ((km_aux[idx * 4u][km_slot >> 5u] >> (km_slot & 31u)) & 1u) != 0u;
                    } else if (measure_blocker) {
                        HitInfo bhit;
                        occ = edge
                            ? kiln_light_blocked(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, wi, ldist - 1e-4f, l.pos_kind.xyz, bhit)
                            : hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, wi, 1e-4f, ldist - 1e-4f, bhit, true, MASK_ALL_BOUNCE); // kiln patch k55: camera-hidden casters too
                        if (occ) {
                            float r_world = (lkind == 0)
                                ? (bhit.t * soft_r)
                                : ((bhit.t / max(ldist - bhit.t, 1e-3f)) * soft_r);
                            penumbra_px = max(penumbra_px, clamp(r_world * px_per_m, 0.0f, 10.0f));
                        }
                    } else {
                        HitInfo ehit;
                        occ = edge
                            ? kiln_light_blocked(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, wi, ldist - 1e-4f, l.pos_kind.xyz, ehit)
                            : hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, wi, 1e-4f, ldist - 1e-4f);
                        if (occ && soft_r > 1e-4f) {
                            penumbra_px = max(penumbra_px, clamp(soft_r * 0.25f * px_per_m, 0.0f, 4.0f));
                        }
                    }
#ifdef KILN_RICH
                    if (occ && env_hdr->vol_emit.w > 0.0f) { // kiln patch k87: hair lets a share of the light by
                        uint crossed = 0u;
                        float3 tint = kiln_hair_through(sh_p, to, end, crossed, accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels);
                        direct_occ += contrib * tint;
                        sh_occ_sum -= inv_taps * dot(tint, float3(1.0f / 3.0f));
                    }
                    if (KILN_ALSO(water, occ && (fp.opts.x & KILN_WATER) != 0u)) { // kiln patch k227: a lamp shines on through a lip or a crest, as in `pt` (k110)
                        float3 tint = kiln_through_water(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, to, end);
                        direct_occ += contrib * tint;
                        sh_occ_sum -= inv_taps * dot(tint, float3(1.0f / 3.0f));
                    }
#endif
                    if (!occ) {
                        direct_occ += contrib;
                        if (!behind) toon_e += lrad * ((ndl * weight_mul * inv_taps) / max(lpdf, 1e-5f));
                    } else {
                        sh_occ_sum += inv_taps;
                    }
                }
            }
        }
    }
    if (grp_w > 0.0f) { // kiln patch k90
        HitInfo ghit;
        sh_den += 1.0f;
        bool occ = kiln_edge
            ? kiln_light_blocked(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, grp_o, grp_wi, grp_dist - 1e-4f, grp_c, ghit)
            : hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, grp_o, grp_wi, 1e-4f, grp_dist - 1e-4f, ghit, true, MASK_ALL_BOUNCE);
        if (occ) {
            sh_occ_sum += 1.0f;
            float r_world = (ghit.t / max(grp_dist - ghit.t, 1e-3f)) * grp_r;
            penumbra_px = max(penumbra_px, clamp(r_world * px_per_m, 0.0f, 10.0f));
        } else {
            direct_occ += grp_sum;
            toon_e += grp_toon;
        }
    }
#ifdef KILN_RICH
    // k221: next to nothing of the sky comes up through foam from the water; k227: but lamps behind the wave shine through it
    if (KILN_ALSO(water, sp.foamy)) {
        sp.base_color *= 1.0f - sp.transl_w;
        sp.transl_w = 0.0f;
    }
#endif
    float3 direct = sp.emission + direct_occ;
    // kiln patch m03
    uint4 km_1 = ((km_on & 6u) != 0u) ? km_aux[idx * 4u + 1u] : uint4(0u);
    if ((km_on & 4u) != 0u) penumbra_px = max(penumbra_px, as_type<float>(km_1.x));

    // 2-tap hardware-rate Ray-Traced AO (IGN-rotated golden spiral) + Jimenez multi-bounce AO + Lagarde Specular AO
    float3 t_b, b_b;
    make_onb(sp.n, t_b, b_b);
    float ao_vis = 0.0f;
    // kiln patch k12: AO reach and floor from aperture_scale.zw when set (else upstream 1.8 m / 0.32);
    // a floor >= 1 turns AO off and skips its rays.
    float ao_dist = (fp.aperture_scale.z > 0.0f) ? fp.aperture_scale.z : 1.8f;
    float ao_min = (fp.aperture_scale.z > 0.0f) ? fp.aperture_scale.w : 0.32f;
    uint ao_taps = (ao_min < 1.0f) ? 2u : 0u;
    if (ao_taps == 0u) ao_vis = 1.0f;
    for (uint a = 0u; a < ao_taps; ++a) {
        float r1 = clamp((float(a) + 0.5f) * 0.45f, 0.05f, 0.92f);
        float sr = sqrt(r1);
        float phi = (ign + float(a) * 0.5f) * TAU;
        float3 ad = normalize(t_b * (sr * cos(phi)) + b_b * (sr * sin(phi)) + sp.n * sqrt(max(1.0f - r1, 0.0f)));
        if ((km_on & 4u) != 0u ? (km_1.y & (2u << a)) == 0u :
            !hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_o, ad, 1e-4f, ao_dist)) {
            ao_vis += 0.5f;
        }
#ifdef KILN_RICH
        else if (env_hdr->vol_emit.w > 0.0f && !(sp.hair > 0.0f)) { // kiln patch k87
            uint crossed = 0u;
            float3 tint = kiln_hair_through(sh_o, ad, ao_dist, crossed, accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels);
            ao_vis += 0.5f * dot(tint, float3(1.0f / 3.0f));
        }
#endif
    }
    float ao = mix(ao_min, 1.0f, ao_vis) * sp.baked_ao;
    // Jimenez multi-bounce AO
    float3 a_j = 2.0404f * sp.base_color - 0.3324f;
    float3 b_j = -4.7951f * sp.base_color + 0.6417f;
    float3 c_j = 2.7552f * sp.base_color + 0.6903f;
    float3 mb_ao = clamp(ao * (c_j + ao * (b_j + ao * a_j)), float3(0.25f), float3(1.0f));

    // Split-Sum MS-IBL (Trilinear Prefiltered GGX Specular Mips + Karis BRDF Fit) + Charlie Sheen + Snell Glass
    float nov = clamp(dot(sp.n, wo), 0.01f, 1.0f);
    float f0_d = pow((sp.ior - 1.0f) / (sp.ior + 1.0f), 2.0f) * sp.spec_w;
    float3 f0 = mix(float3(f0_d), sp.base_color, sp.metalness);
#ifdef KILN_RICH // kiln patch k223
    if (KILN_ALSO(layers, sp.coat_w > 1e-3f)) f0 = mix(sp.coat_col * f0_d, sp.base_color, sp.metalness);
    f0 = kiln_filmed_front(sp, nov, f0);
#endif
    float3 f_spec = kiln_reflectance(f0, sp.roughness, nov);
    // kiln patch k16: L1 world irradiance when `opts.x` bit 5 is set.
    float sh_l2w = ((fp.opts.x & 32u) != 0u) ? 0.0f : 1.0f;
    float3 env_spec = kiln_probe_spec(sp.n, wo, sp.roughness, *env_hdr, env_pix, sh_l2w);
    // kiln patch k39: Blender EEVEE with Raytracing on (opts.x bit 8; screen tracing, max roughness 0.5, fast GI).
    // Reflection closures up to roughness 0.5 (fading out by 0.7) trace one GGX visible-normal ray per sample: a hit
    // that is visible on screen takes the previous sample's lit radiance there (`kiln_ssr`, EEVEE's radiance
    // feedback), anything else the sphere probe in the ray direction at the LOD of min(roughness, 0.6)
    // (`eval_direction`). Rougher closures get the fast-GI path: the world SH in the dominant direction.
    if ((fp.opts.x & 256u) != 0u) {
        float m2 = sp.roughness * sp.roughness;
        float sm = 1.0f - m2;
        float3 d_dom = normalize(mix(sp.n, reflect(-wo, sp.n), sm * (sqrt(sm) + m2)));
        float3 fast_gi = eval_env_sh(d_dom, *env_hdr, sh_l2w, KILN_WHOLE_SKY) * INV_PI;
        float rt_mix = clamp(sp.roughness * 5.0f - 2.5f, 0.0f, 1.0f);
        float3 traced = fast_gi;
        if (rt_mix < 1.0f) {
            float3 wo_l = float3(dot(wo, t_b), dot(wo, b_b), max(dot(wo, sp.n), 1e-4f));
            // Stratified over the final's samples: an R2 sequence in the sample index, rotated per pixel by a
            // sample-independent IGN offset (white-noise rays left visible grain on rough metals at 48 samples).
            float2 u_px = float2(fract(52.9829189f * fract(0.06711056f * float(gid.x) + 0.00583715f * float(gid.y))),
                                 fract(52.9829189f * fract(0.06711056f * float(gid.x + 59u) + 0.00583715f * float(gid.y + 83u))));
            float2 u_r = fract(u_px + frame_f * float2(0.7548777f, 0.5698403f));
            float3 m_l = kiln_ggx_vndf(wo_l, max(m2, 1e-4f), u_r);
            float3 rl = reflect(-wo, normalize(t_b * m_l.x + b_b * m_l.y + sp.n * m_l.z));
            if (dot(rl, sp.n) <= 1e-4f) rl = d_dom;
            float pr = min(sp.roughness, 0.6f) / 0.7f;
            // kiln patch k132: in a room a ray that is not followed, or that hits something that is not on screen, takes the room's
            // 360 picture (what was hit is looked up where it stands, seen from the place of the picture); one that hits nothing
            // left through a window and takes the world.
            uint room = as_type<uint>(env_hdr->lit.x);
            bool follow = (fp.opts.x & 512u) != 0u && fp.opts.z == 0u && dot(rl, sp.geom_n) > 0.0f;
            bool inside = room != 0u && !follow;
            bool on_screen = false;
            float3 look = rl;
            HitInfo rh;
            if (follow &&
                ((km_on & 4u) != 0u ? (km_1.y & 8u) != 0u :
                hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_o, rl, 1e-4f, fp.cam_fwd_far.w, rh, false, MASK_ALL_VISIBLE, prim_bxi, 0.0f))) {
                if ((km_on & 4u) != 0u) rh.t = as_type<float>(km_1.z); // kiln patch m03
                if (room != 0u) {
                    inside = true;
                    look = normalize(sh_o + rl * rh.t - env_pix[room].xyz);
                }
                float3 rel = sh_o + rl * rh.t - fp.cam_pos_near.xyz;
                float pz = dot(rel, fp.cam_fwd_far.xyz);
                if (pz > fp.cam_pos_near.w) {
                    float nx = dot(rel, fp.cam_right_hw.xyz) / (pz * fp.cam_right_hw.w);
                    float ny = dot(rel, fp.cam_up_hh.xyz) / (pz * fp.cam_up_hh.w);
                    float fx = (0.5f * (nx + 1.0f) - fp.shift_jit.x) * float(w) + fp.shift_jit.z;
                    float fy = (0.5f * (1.0f - ny) + fp.shift_jit.y) * float(h) + fp.shift_jit.w;
                    if (fx >= 0.0f && fy >= 0.0f && fx < float(w) && fy < float(h)) {
                        float4 s = kiln_ssr[min(uint(fy), h - 1u) * w + min(uint(fx), w - 1u)];
                        float dist = length(rel);
                        if (abs(s.w - dist) < 0.02f + 0.02f * dist) {
                            traced = s.xyz;
                            on_screen = true;
                        }
                    }
                }
            }
            if (!on_screen) {
                float pl = pr * 0.6f + sqrt(pr) * 0.4f;
                if (inside) {
                    traced = eval_room(look, pl, *env_hdr, env_pix);
                } else {
                    traced = eval_env_mip(rl, pl, *env_hdr, env_pix);
                }
            }
            // EEVEE clamps traced radiance at clamp_surface_indirect (10, Blender's default).
            float tm = max(max(traced.x, traced.y), traced.z);
            if (tm > 10.0f) traced *= 10.0f / tm;
        }
        env_spec = mix(traced, fast_gi, rt_mix);
    }
#ifdef KILN_RICH
    // kiln patch k227: water mirrors what stands in front of it, a boat or the next wave, where only the sky was seen. That ray goes through the
    // same lines as the one that enters the water, further down.
    bool mirror = KILN_ALSO(water, sp.water && sp.front && !sp.foamy) && (fp.opts.x & (256u | 4096u)) == 4096u;
    float3 m_d = float3(0.0f), m_look = float3(0.0f);
    float m_t = -1.0f; // how far it goes until it meets something
    if (mirror) {
        float3 m_l = kiln_ggx_vndf(float3(dot(wo, t_b), dot(wo, b_b), max(dot(wo, sp.n), 1e-4f)), max(sp.roughness * sp.roughness, 1e-4f), fract(px + sample_n * float2(0.7548777f, 0.5698403f)));
        m_d = reflect(-wo, normalize(t_b * m_l.x + b_b * m_l.y + sp.n * m_l.z));
        mirror = dot(m_d, sp.geom_n) > 1e-3f;
    }
#endif
    float spec_ao = clamp(pow(nov + ao, exp2(-16.0f * sp.roughness - 1.0f)) - 1.0f + ao, 0.25f, 1.0f);
#ifdef KILN_RICH
    if (mirror) spec_ao = 1.0f; // k227: that ray knows what is in its way
#endif
    float3 spec_ibl = env_spec * f_spec * spec_ao;
    float f_spec_d = kiln_reflectance(float3(f0_d), sp.roughness, nov).x;   // kiln patch k35: dielectric reflectance only
    float3 diff_ibl = eval_env_sh(sp.n, *env_hdr, sh_l2w) * sp.base_color * ((1.0f - f_spec_d) * (1.0f - sp.metalness) * (1.0f - sp.trans_w) * INV_PI) * mb_ao;
    float3 sheen_ibl = (sp.fuzz_w > 1e-3f)
        ? eval_env_sh(sp.n, *env_hdr, sh_l2w) * sp.fuzz_col * (sp.fuzz_w * (0.28f + 0.72f * pow(1.0f - nov, 3.0f)) * INV_PI) * mb_ao
        : float3(0.0f);
#ifdef KILN_RICH // kiln patch k223
    float fuzz_keep = kiln_fuzz_keep(sp, wo);
    if (KILN_ALSO(layers, sp.fuzz_w > 1e-3f && (sp.material_flags & (1u << 14)) == 0u))
        sheen_ibl = eval_env_sh(sp.n, *env_hdr, sh_l2w) * sp.fuzz_col * (sp.fuzz_w * kiln_sheen(nov, sp.fuzz_r).z * INV_PI) * mb_ao;
#endif
    float3 trans_ibl = float3(0.0f);
    if (sp.trans_w > 1e-3f) {
        float eta = 1.0f / max(sp.ior, 1.01f);
        float k = max(1.0f - eta * eta * (1.0f - nov * nov), 0.0f);
        float3 refr_d = normalize(ray_d * eta + sp.n * (eta * nov - sqrt(k)));
        float3 transmitted = eval_probe(refr_d, sp.roughness, *env_hdr, env_pix);
        if (sp.dispersion > 0.0f) {
            for (uint ch = 0u; ch < 3u; ch += 2u) {
                float ratio = 1.0f / dispersed_ior(sp.ior, sp.dispersion, ch);
                float root = sqrt(max(1.0f - ratio * ratio * (1.0f - nov * nov), 0.0f));
                float3 dir = normalize(ray_d * ratio + sp.n * (ratio * nov - root));
                transmitted[ch] = eval_probe(dir, sp.roughness, *env_hdr, env_pix)[ch];
            }
        }
        // kiln patch k49, m17: EEVEE raytraced refraction (opts.x bit 12). EEVEE draws refractive
        // materials in a layer over the opaque scene and traces the refracted ray against that scene: two
        // refraction events on a sphere of the object's thickness (`specular_color.w`, see
        // `kiln_refraction_thickness`; 0 = one event). The ray enters along the dominant transmission direction
        // and leaves at the far side of the sphere. Here it is traced past refractive surfaces to the first opaque
        // one, which is shaded like a blended layer (EEVEE reads the lit screen radiance there); a miss reads the
        // sphere probe in the exit direction (`eval_direction`).
        // kiln patch m07: without raytracing EEVEE reads the probe after the same two events.
        if (sp.front && sp.dispersion <= 0.0f) {
            float t0 = kiln_through(hit, sp.pos, verts, tri_indices, instances);
            KilnRefract rt = kiln_refract(sp, wo, KILN_ALSO(water, sp.water) ? 0.0f : kiln_hit_thickness(instances[hit.inst_id], hit.prim_id, mats[hit_mat].specular_color.w, tri_mats, instances), t0); // k221: a sea has no far side
            float3 r_o = rt.o;
            float3 r_d = ((fp.opts.x & 4096u) != 0u) ? kiln_refract_ray(rt, gid, frame_f) : rt.d;
            float pq = min(rt.rough, 0.6f) / 0.7f;
            float3 met = float3(0.0f);
            bool any = false;
            float2 l_px = float2(fract(52.9829189f * fract(0.06711056f * float(gid.x) + 0.00583715f * float(gid.y))),
                                 fract(52.9829189f * fract(0.06711056f * float(gid.x + 17u) + 0.00583715f * float(gid.y + 31u))));
            float2 l_ign = fract(l_px + frame_f * float2(0.7548777f, 0.5698403f));
#ifdef KILN_RICH
            float way = 1e5f; // kiln patch k221: how far the ray goes in this water, unless it has `left` it again
            bool left = false, back = false; // kiln patch k227: `back`: a crest threw it back into the deep where it wanted out
            float3 w_o = r_o, w_d = r_d, w_n = rt.n; // the ray in the water, and the surface where it leaves
            float w_out = 1.0f;
#endif
            // kiln patch k212: past four faces of glass: the first is mostly the far side of this one, right behind the start (`kiln_refract`)
#ifdef KILN_RICH
            HitInfo m_hit;
            bool m_wave = false; // k227: the mirrored ray, layer 0, meets water at `m_hit`
            for (uint layer = mirror ? 0u : 1u; layer < 6u && (fp.opts.x & 4096u) != 0u; ++layer) {
                bool mir = layer == 0u;
#else
            for (uint layer = 0u; layer < 5u && (fp.opts.x & 4096u) != 0u; ++layer) {
                const bool mir = false;
                const float3 m_d = float3(0.0f);
#endif
                HitInfo th;
                uint4 km_rec = uint4(0u); // kiln patch m03
                if (!mir && (km_on & 6u) != 0u) {
                    if ((km_1.y & 1u) == 0u) break;
                    uint4 km_2 = km_aux[idx * 4u + 2u];
                    th.t = as_type<float>(km_2.x); th.u = as_type<float>(km_2.y); th.v = as_type<float>(km_2.z);
                    th.prim_id = km_2.w; th.inst_id = km_1.w;
                    km_rec = km_aux[idx * 4u + 3u];
                } else if (!hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, mir ? sh_o : r_o, mir ? m_d : r_d, mir ? 1e-3f : t0, fp.cam_fwd_far.w, th, false, MASK_ALL_VISIBLE, prim_bxi, 0.0f)) {
                    if (mir) continue;
                    break;
                }
#ifdef KILN_RICH
                if (mir) {
                    m_t = th.t;
                    m_hit = th;
                    m_wave = mats[resolve_mat_idx(instances[th.inst_id], th.prim_id, tri_mats)].det11.w < 0.0f && fract(px.y * 6.71f + px.x * 4.9f + sample_n * 0.6180340f) >= kiln_foam(th, verts, tri_indices, instances);
                    if (m_wave) continue;
                }
#endif
                if (!mir && (km_on & 6u) == 0u && mats[resolve_mat_idx(instances[th.inst_id], th.prim_id, tri_mats)].trans_col_w.w > 1e-3f) {
#ifdef KILN_RICH
                    if (KILN_ALSO(water, sp.water && th.inst_id == hit.inst_id)) {
                        if (left) { // into the next wave as if there was no gap
                            left = false;
                            way = 1e5f;
                        } else if (dot(kiln_hit_geom_n(th, verts, tri_indices, instances), r_d) > 0.0f) { // out of a crest, bent; a fold of the surface inside the water is nothing
                            resolve_hit_oid_and_normal(th, verts, tri_indices, tri_mats, instances, w_n);
                            float w_c = max(dot(w_n, r_d), 1e-3f), w_k = 1.0f - sp.ior * sp.ior * (1.0f - w_c * w_c);
                            back = w_k <= 0.0f;
                            if (back) break;
                            left = true;
                            way = th.t;
                            w_out = 1.0f - fresnel_dielectric_gpu(w_c, sp.ior, 1.0f);
                            r_o += r_d * th.t;
                            r_d = normalize((r_d - w_n * w_c) * sp.ior + w_n * sqrt(w_k));
                            t0 = 2e-3f;
                            continue;
                        }
                    }
#endif
                    t0 = kiln_beyond(r_o, th.t);
                    continue;
                }
#ifdef KILN_RICH
                if (!left && !mir) way = th.t;
#endif
                float3 c = kiln_shade_blend(th, mir ? sh_o : r_o, mir ? m_d : r_d, 0.0f, min(n_lights, 16u), has_mask, sh_l2w, l_ign, sh_spp, (fp.opts.x & 128u) != 0u,
                                            accel, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, *env_hdr, env_pix, shader_ops
#ifdef KM_HOOK
                                            , km_rec
#endif
#ifdef KILN_RICH
                                            , (KILN_ALSO(water, sp.water) && !left && !mir) ? hit.inst_id : INVALID_PRIM, way * max(-r_d.z, 0.0f)
#endif
                                            );
                float cm = max(max(c.x, c.y), c.z);
                met = (cm > 10.0f) ? c * (10.0f / cm) : c;
#ifdef KILN_RICH
                if (mir) {
                    m_look = met;
                    continue;
                }
#endif
                any = true;
                break;
            }
            // k132: a ray that is followed and hits nothing takes the world, also in a room
#ifdef KILN_RICH
            if (KILN_ALSO(water, back)) any = true;
#endif
            if (any) {
                transmitted = met;
            } else if ((fp.opts.x & 4096u) != 0u) {
                transmitted = eval_env_mip(r_d, pq * 0.6f + sqrt(pq) * 0.4f, *env_hdr, env_pix);
            } else {
                transmitted = eval_probe(r_d, pq * 0.6f + sqrt(pq) * 0.4f, *env_hdr, env_pix);
            }
            // kiln patch m12: the lights in the refracted lobe, with their shadows from where the ray leaves (the glass itself
            // casts none there)
            float a_t = max(rt.rough * rt.rough, 0.004f);
            float3 out_n = rt.n, in_d = reflect(-rt.d, out_n); // a mirror there would send `in_d` to `rt.d`
            uint n_seen = min(n_lights, 16u);
#ifdef KILN_RICH
            if (KILN_ALSO(water, sp.water)) { // k221: none of them stands in the sea; k227: but the sun glitters through a crest
                n_seen = left ? n_seen : 0u;
                out_n = w_n;
                in_d = reflect(-r_d, out_n);
            }
#endif
            for (uint li = 0u; li < n_seen; ++li) {
                GpuLight l = lights[li];
                if (l.shape.w < -0.5f) continue; // kiln patch k215: the world behind the glass holds it
                int lkind = int(l.pos_kind.w + 0.5f);
                float soft_r = light_soft_radius(l);
                uint l_taps = (soft_r > 1e-4f) ? sh_spp : 1u;
                for (uint tap = 0u; tap < l_taps; ++tap) {
                    float3 wi, lrad;
                    float ldist, lpdf, voh;
                    bool is_d;
                    float2 u = vogel_light_uv(lkind, tap, l_taps, fract(ign + float(li) * 0.61803399f), fract(ign2 + float(li) * 0.32471796f));
                    if (!sample_gpu_light(l, sp.light_sets, r_o, u, wi, ldist, lrad, lpdf, is_d, tex_descs, tex_pixels)) continue;
                    float size = (lkind == 0) ? soft_r : soft_r / ldist;
                    float cv = max(dot(out_n, in_d), 1e-3f), cl = dot(out_n, wi);
                    float in_lobe = (cl > 1e-4f) ? kiln_lobe_pdf(out_n, in_d, wi, a_t) : 0.0f;
                    float3 c = lrad * (in_lobe * ggx_g2_iso(cv, cl, a_t) / (ggx_g1_iso(cv, a_t) * max(lpdf, 1e-5f)));
                    if (size > 0.1f * a_t) {
                        c *= kiln_share((lkind <= 2) ? 1.0f / max(PI * size * size, 1e-9f) : lpdf, in_lobe);
                        c += kiln_lobe_light(l, r_o, out_n, in_d, a_t, fract(m_u.yx + float(tap) * float2(1.0f / float(l_taps), 0.61803399f)), voh, tex_descs, tex_pixels);
                    }
#ifdef KILN_RICH
                    c *= kiln_cloud_shade(l, r_o, wi, *env_hdr, env_pix); // kiln patch k233: a cloud before the sun: nothing glitters
#endif
                    if (max(max(c.x, c.y), c.z) <= 1e-3f) continue;
                    float t_s = 1e-4f;
                    bool open = true;
#ifdef KILN_RICH
                    if (KILN_ALSO(water, sp.water)) c *= kiln_through_water(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, r_o + out_n * 2e-3f, wi, ldist);
#endif
                    for (uint k = 0u; k < (KILN_ALSO(water, sp.water) ? 0u : 4u) && open; ++k) {
                        HitInfo b;
                        if (!hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, r_o, wi, t_s, ldist - 1e-4f, b, true, MASK_ALL_BOUNCE)) break;
                        open = resolve_mat_idx(instances[b.inst_id], b.prim_id, tri_mats) == hit_mat;
                        t_s = kiln_beyond(r_o, b.t);
                    }
                    if (open) transmitted += c * (1.0f / float(l_taps));
                }
            }
#ifdef KILN_RICH
            if (KILN_ALSO(water, sp.water)) { // kiln patch k221: what the water takes on the way, and its own light
                KilnWater w_in = kiln_water_in(hit.inst_id, tri_mats, instances, mats);
                float4 w_u = fract(float4(px, fract(px.x * 7.13f + px.y * 3.7f), fract(px.y * 5.31f + px.x * 11.7f)) + sample_n * float4(0.8566749f, 0.7338919f, 0.6287067f, 0.5385973f));
                transmitted *= exp(-way * (w_in.lost + w_in.spread * (1.0f - w_in.g))) * w_out;
                for (uint g = 0u; g < (m_wave ? 2u : 1u); ++g) { // kiln patch k227: and that of the wave it mirrors
                    float share = 1.0f;
                    if (g == 1u) m_look = kiln_water_look(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, *env_hdr, env_pix, m_hit, sh_o, m_d, w_in, w_o, w_d, way, share);
                    float3 own = share * kiln_water_glow(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, n_lights, *env_hdr, env_pix,
                                                         hit.inst_id, w_in, w_o, w_d, way, sh_l2w, ao, w_u);
                    if (g == 0u) transmitted += own;
                    else m_look += own;
                    w_u = fract(w_u.wzyx + float4(0.37f, 0.71f, 0.13f, 0.53f));
                }
                if (m_t >= 0.0f) {
                    float clear = kiln_vol_on(*env_hdr) ? kiln_vol_tr_fast(sh_o, m_d, m_t, w_u.w, *env_hdr, env_pix) : 1.0f;
                    spec_ibl = mix(spec_ibl, m_look * f_spec, clear);
                }
            }
#endif
        }
        // kiln patch m20: EEVEE squares the tint of an object with a thickness, whose far side the ray crosses too
        float3 tint = mats[hit_mat].specular_color.w > 0.0f && sp.transmission_depth <= 0.0f ? sp.trans_col * sp.trans_col : sp.trans_col;
        if (KILN_ALSO(water, sp.water)) tint = float3(1.0f);
        trans_ibl = transmitted * tint * (sp.trans_w * (1.0f - fresnel_schlick_s(nov, f0_d)) * (1.0f - sp.metalness));
    }

    // kiln patch k86: fog in front of the surface dims the world light and glows itself
    float sky_tr = 1.0f;
    float3 glow = float3(0.0f);
#ifdef KILN_RICH
    bool hair = sp.hair > 0.0f;
    float4 h_u = fract(float4(px, fract(px.x * 7.13f + px.y * 3.7f), fract(px.y * 5.31f + px.x * 11.7f)) + sample_n * float4(0.8566749f, 0.7338919f, 0.6287067f, 0.5385973f));
#else
    bool hair = false;
#endif
    if (kiln_vol_on(*env_hdr) && (sp.material_flags & 256u) == 0u) {
        float2 g_u = fract(float2(px.y * 3.7f + px.x, px.x * 5.3f + px.y * 2.1f) + sample_n * float2(0.7548777f, 0.5698403f));
        float g_r = sqrt(g_u.x);
        float3 g_d = normalize(t_b * (g_r * cos(TAU * g_u.y)) + b_b * (g_r * sin(TAU * g_u.y)) + sp.n * sqrt(max(1.0f - g_u.x, 1e-4f)));
        float3 g_x = fract(float3(px.x * 9.1f + px.y, px.y * 7.7f + px.x * 1.9f, px.x * 2.3f + px.y * 11.9f) + sample_n * float3(0.8191725f, 0.6710436f, 0.5497005f));
        float3 g_o = sh_o;
#ifdef KILN_RICH
        if (hair) {
            bool wide = false;
            float3 f_u = float3(0.0f);
            float pdf_u = 1.0f;
            g_d = kiln_hair_sky(kiln_hair_setup(sp, wo), h_u, wide, f_u, pdf_u);
            g_o = kiln_hair_from(sp, g_d);
        }
#endif
        glow = kiln_vol_glow(g_o, g_d, ign, g_x, hair, accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, n_lights, *env_hdr, env_pix, rng, sky_tr);
        diff_ibl = diff_ibl * sky_tr + glow * (sp.base_color * ((1.0f - f_spec_d) * (1.0f - sp.metalness) * (1.0f - sp.trans_w)));
        spec_ibl = spec_ibl * sky_tr + glow * f_spec;
        sheen_ibl *= sky_tr;
    }
#ifdef KILN_RICH
    if (sp.sss_w > 0.0f && (sp.material_flags & 256u) == 0u) { // kiln patch k83
        float2 s_px = float2(fract(52.9829189f * fract(0.06711056f * float(gid.x + 23u) + 0.00583715f * float(gid.y + 7u))),
                             fract(52.9829189f * fract(0.06711056f * float(gid.x + 71u) + 0.00583715f * float(gid.y + 13u))));
        float3 s_u = fract(float3(s_px, s_px.x + s_px.y) + frame_f * float3(0.8191725f, 0.6710436f, 0.5497005f));
        diff_ibl = diff_ibl * (1.0f - sp.sss_w)
            + kiln_sss_fast(sp, hit, wo, s_u, 1.0f / px_per_m, n_lights, sh_spp, float2(ign, ign2), sh_l2w, mb_ao, float4(glow / INV_PI, sky_tr),
                            accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, *env_hdr, env_pix, shader_ops);
    }
#endif
    if (sp.transl_w > 0.0f) { // kiln patch k82: world light from behind
        float keep = 1.0f - sp.transl_w;
        diff_ibl = diff_ibl * keep + (eval_env_sh(-sp.n, *env_hdr, sh_l2w) * (INV_PI * ao * sky_tr) + glow) * sp.transl_col * sp.transl_w;
        spec_ibl *= keep;
        sheen_ibl *= keep;
        trans_ibl *= keep;
    }

    // kiln patch m11: the clear coat reflects the world too, and what it reflects does not reach the layers below
    float3 coat_ibl = float3(0.0f);
    if (sp.coat_w > 1e-3f) {
        float3 cn = kiln_coat_normal(sp);
        float rc = sp.coat_w * kiln_reflectance(float3(kiln_coat_f0(sp)), sp.coat_r, clamp(dot(cn, wo), 0.01f, 1.0f)).x;
        coat_ibl = kiln_probe_spec(cn, wo, sp.coat_r, *env_hdr, env_pix, sh_l2w) * (rc * spec_ao * (1.0f - sp.transl_w));
        diff_ibl *= 1.0f - rc;
        spec_ibl *= 1.0f - rc;
        trans_ibl *= 1.0f - rc;
    }

#ifdef KILN_RICH // kiln patch k223
    diff_ibl *= fuzz_keep;
    spec_ibl *= fuzz_keep;
    trans_ibl *= fuzz_keep;
    coat_ibl *= fuzz_keep;
#endif
    float3 col = direct + diff_ibl + spec_ibl + sheen_ibl + trans_ibl + coat_ibl;
#ifdef KILN_RICH
    if (sp.hair > 0.0f && (sp.material_flags & 256u) == 0u) { // kiln patch k87
        col = sp.emission + kiln_hair_fast(sp, wo, h_u, n_lights, sh_l2w, sky_tr, glow, rng, accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, *env_hdr, env_pix);
    }
#endif
    // kiln patch k14: toon shading, Blender's Diffuse BSDF (0.8) -> Shader to RGB -> Color Ramp, times the material
    // colour (carried as emission): ramp(luminance of the lit white diffuse) x emission. Lighting is final here, so
    // the shadow denoiser gets nothing to re-light.
    if (toon_tex >= 0) {
        float3 l_diff = (0.8f * INV_PI) * (toon_e + eval_env_sh(sp.n, *env_hdr, sh_l2w));
        // kiln patch k68: the ramp spans 0..top stop (k42 clamp inside kiln_toon_ramp).
        float fac = dot(l_diff, float3(0.2126f, 0.7152f, 0.0722f));
        col = kiln_toon_ramp(toon_tex, fac, tex_descs, tex_pixels) * sp.emission;
        // kiln patch k66: toon rim as kiln-cycles' graph: Layer Weight (blend 0.5) facing 1 - |N.V| > 1 - rim
        // adds 0.5 grey (Mix Add) to ramp x colour.
        float toon_rim = float((toon_bits >> 16) & 0xFFu) * (1.0f / 255.0f);
        if (toon_rim > 0.0f && 1.0f - abs(dot(sp.n, wo)) > 1.0f - toon_rim) col += float3(0.5f);
        direct_unocc = float3(0.0f);
    }
    // kiln patch k17: KHR_materials_unlit (LOBE_UNLIT, 1 << 8) is Blender importer's Emission-for-camera-rays graph:
    // the surface shows its base colour (texture x factor x vertex colour), unlit and final.
    if ((sp.material_flags & 256u) != 0u) {
        col = sp.base_color;
        direct_unocc = float3(0.0f);
    }

    // Single-scattering shadowed volumetric raymarch & distance haze (zero overhead when density == 0)
    float vol_surf_tr = 1.0f;
#ifdef KILN_RICH
    if (kiln_clouds_on(*env_hdr) && max(ray_o.z, sp.pos.z) > env_hdr->cloud.y) { // kiln patch k125: clouds before a surface
        KilnCloud c = kiln_clouds(ray_o, ray_d, hit.t, 32u, fract(ign + float(fp.flags_seed.w) * 0.61803399f), *env_hdr, env_pix);
        col = col * c.tr + c.rgb;
    }
#endif
    if (kiln_vol_on(*env_hdr) && (sp.material_flags & 1048576u) == 0u) { // kiln patch k133: not before a picture that holds its fog
        float vol_jit = fract(ign + float(fp.flags_seed.w) * 0.61803399f);
        float3 vol_in = kiln_vol_fast(
            accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels,
            lights, n_lights, *env_hdr, env_pix, ray_o, ray_d, hit.t, vol_jit, rng, vol_surf_tr
        );
        col = col * vol_surf_tr + vol_in;
    }
#ifdef KILN_RICH
    if (kiln_splats_on(*env_hdr)) { // kiln patch k120
        float zc = dot(ray_d, fp.cam_fwd_far.xyz);
        KilnSplats g = kiln_splats(*env_hdr, env_pix, float2(gid) + 0.5f - fp.shift_jit.zw, -1e30f, hit.t * zc);
        col = col * g.tr + g.rgb;
        vol_surf_tr *= g.tr;
        if (g.tr < 0.5f) {
            hit.t = g.depth / max(zc, 1e-4f);
            sp.pos = ray_o + ray_d * hit.t;
        }
    }
#endif

    // Stationary/running-average GPU TAA blend when taa_alpha > 0
    float taa_a = fp.prev_pos_taa.w;
    float taa_cur_w = 1.0f;
    if (taa_a > 0.0f && fp.prev_fwd_still.w > 0.5f) {
        float4 prev = history_hdr[idx];
        float w_c = taa_a / (1.0f + luma(col));
        float w_h = (1.0f - taa_a) / (1.0f + luma(prev.xyz));
        float denom = max(w_c + w_h, 1e-6f);
        col = (col * w_c + prev.xyz * w_h) / denom;
        taa_cur_w = w_c / denom;
    }
    bool keep = (fp.opts.x & 131072u) == 0u; // kiln patch k142
    if (keep) history_hdr[idx] = float4(col, hit.t);

    po.beauty_alpha = float4(col, 1.0f);
    po.albedo_rough = float4(sp.base_color, sp.roughness);
    if ((fp.opts.x & 65536u) != 0u) { // kiln patch k142: this ray's hit, for kernel_kiln_mb_velocity
        po.albedo_rough = float4(as_type<float>(hit.inst_id), as_type<float>(hit.prim_id), hit.u, hit.v);
    }
    po.normal_depth = float4(sp.n, hit.t);
    po.meta = float4(0.0f, as_type<float>(sp.obj_id), 0.0f, sh_den > 0.0f ? (sh_occ_sum / sh_den) : 0.0f);
    out_buf[idx] = po;
    if (keep) mv_buf[idx] = project_prev_mv(sp.pos, gid, fp);

    // Export per-channel RGB shadow visibility + contact-hardening penumbra radius (px) for `kernel_shadow_denoise`
    float3 vis_rgb = float3(
        (direct_unocc.x > 1e-5f) ? clamp(direct_occ.x / direct_unocc.x, 0.0f, 1.0f) : 1.0f,
        (direct_unocc.y > 1e-5f) ? clamp(direct_occ.y / direct_unocc.y, 0.0f, 1.0f) : 1.0f,
        (direct_unocc.z > 1e-5f) ? clamp(direct_occ.z / direct_unocc.z, 0.0f, 1.0f) : 1.0f
    );
    shadow_vis_out[idx] = half4(half3(vis_rgb), half(penumbra_px));
    float has_dir = any(direct_unocc > float3(1e-5f)) ? taa_cur_w : 0.0f;
    direct_unocc_out[idx] = half4(half3(clamp(direct_unocc * vol_surf_tr, 0.0f, 65000.0f)), half(has_dir));
}

// kiln patch k39: snapshot of the lit opaque frame (shadow-denoised beauty + camera distance) taken before the
// blended layers, read by the next sample's traced reflections (EEVEE's radiance feedback).
kernel void kernel_kiln_ssr_copy(
    device const GpuFrameParams* fp_ptr [[buffer(0)]],
    device const GpuPixelOut* out_buf [[buffer(1)]],
    device float4* kiln_ssr [[buffer(2)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuFrameParams fp = *fp_ptr;
    uint w = fp.dims_spp_bounces.x, h = fp.dims_spp_bounces.y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;
    kiln_ssr[idx] = float4(out_buf[idx].beauty_alpha.xyz, out_buf[idx].normal_depth.w);
}

// kiln patch k53: compositor passes as Blender's Normal and Depth: per pixel the opaque first hit's world shading
// normal and camera-space Z, 0 and 1e10 where nothing was hit. Run after one sample's realtime pass (EEVEE writes the
// data passes from the sample nearest the pixel centre, not anti-aliased; blended surfaces write none).
kernel void kernel_kiln_passes(
    device const GpuFrameParams* fp_ptr [[buffer(0)]],
    device const GpuPixelOut* out_buf [[buffer(1)]],
    device float4* passes [[buffer(2)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuFrameParams fp = *fp_ptr;
    uint w = fp.dims_spp_bounces.x, h = fp.dims_spp_bounces.y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;
    float4 nd = out_buf[idx].normal_depth;
    if (nd.w >= 1e20f) {
        passes[idx] = float4(0.0f, 0.0f, 0.0f, 1e10f);
        return;
    }
    float3 o;
    float3 d = generate_primary_dir(gid, fp, float2(0.5f, 0.5f), o);
    passes[idx] = float4(nd.xyz, fp.opts.z >= 2u ? nd.w : nd.w * dot(d, fp.cam_fwd_far.xyz)); // panoramas: distance (k93)
}

// kiln patch k81: fast motion blur without visible steps. Every accumulated sample shows one moment (k80), so an edge
// that moves 8 px between two samples left copies 8 px apart. Each sample is now smeared over its own slice of the
// shutter, along the screen motion since the previous slice, before it is accumulated (EEVEE blurs its accumulation
// steps the same way). Passes per sample: velocity (one camera ray: the hit's position now and one slice earlier, with
// deformed vertices), longest velocity per 16 px tile, smear + accumulate; after the last sample, resolve.
struct GpuKilnPrev {
    float4 r0; // object-to-world rows one slice earlier
    float4 r1;
    float4 r2;
    uint4 meta; // x = 1: deformed, y = first vertex in `prev_pos`, z = first vertex in `verts`
};

struct GpuKilnStrands { // matches KilnStrandParams in upload.rs
    uint4 counts;  // strands, segments, first vertex in `verts`, first vertex of the mesh they follow
    uint4 flags;   // x: 1 = blades, 2 = the mesh deforms, 4 = thin out where strands are finer than a pixel, 8 = turn any way
    float4 cam;    // camera, seen from the object's origin; w = width of a pixel at distance 1 (orthographic: xyz = direction, w = 0)
    float4 light;  // main light, seen from there too; w = 0 none, 1 position, 2 direction
    float4 look;   // colour factor at the root and the tip, smallest width in pixels, orthographic pixel width
    float4 m0;     // rows of the object's 3x3 matrix, then of its inverse transpose; m0.w = its scale (geometric mean)
    float4 m1;
    float4 m2;
    float4 n0;
    float4 n1;
    float4 n2;
};

inline uint kiln_oct_u32(float3 n) { // the inverse of decode_oct_u32
    n /= max(abs(n.x) + abs(n.y) + abs(n.z), 1e-12f);
    float x = n.x, y = n.y;
    if (n.z < 0.0f) {
        x = (1.0f - abs(n.y)) * (n.x >= 0.0f ? 1.0f : -1.0f);
        y = (1.0f - abs(n.x)) * (n.y >= 0.0f ? 1.0f : -1.0f);
    }
    int ix = int(round(clamp(x, -1.0f, 1.0f) * 32767.0f)), iy = int(round(clamp(y, -1.0f, 1.0f) * 32767.0f));
    return (uint(ix) & 0xFFFFu) | (uint(iy) << 16u);
}

// Vertices of the ribbons, facing half way between the camera and the main light (both see the strand's full width;
// the ribbon is widened by 1 / cos of the angle to either). In the path tracer light crosses the fur in every direction,
// so thin strands face anywhere there, pi / 2 wider: seen from any side they cover on average what a round one does. The ribbons are made in the scene's axes: a stretched object does not stretch
// the width of its hairs. points: segments + 1 per strand, in object space or, on a
// deforming mesh, in the root triangle's frame; points[0].w = width, points[1].w = brightness. roots: the triangle's
// corners and the place on it (two 16 bit fractions). A strand turns by its number in the whole coat, also when others of
// it were left out (kiln patch k181: the last point's w, plus 1).
kernel void kernel_kiln_strands(
    device const GpuKilnStrands* params [[buffer(0)]],
    device GpuVertex* verts [[buffer(1)]],
    device const float4* points [[buffer(2)]],
    device const uint4* roots [[buffer(3)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuKilnStrands p = params[0];
    uint segs = p.counts.y, per = 2u * segs + 1u;
    uint v = gid.y * 1024u + gid.x;
    if (gid.x >= 1024u || v >= p.counts.x * per) return;
    uint s = v / per, l = v - s * per, k = l >> 1u, b = s * (segs + 1u);
    float4 q0 = points[b], q1 = points[b + 1u], qt = points[b + segs];
    float3 P = points[b + k].xyz, A = points[b + (k > 0u ? k - 1u : 0u)].xyz, B = points[b + min(k + 1u, segs)].xyz;
    uint id = (segs > 1u && qt.w > 0.5f) ? uint(qt.w) - 1u : s;
    float3 R = q0.xyz, R1 = q1.xyz, E = qt.xyz;
    if ((p.flags.x & 2u) != 0u) {
        uint4 r = roots[s];
        float3 c0 = verts[p.counts.w + r.x].pos_u.xyz;
        float3 e1 = verts[p.counts.w + r.y].pos_u.xyz - c0, e2 = verts[p.counts.w + r.z].pos_u.xyz - c0;
        float3 fn = cross(e1, e2);
        fn *= rsqrt(max(dot(fn, fn), 1e-30f));
        float3 ft = e1 * rsqrt(max(dot(e1, e1), 1e-30f)), fb = cross(fn, ft);
        float3 o = c0 + e1 * (float(r.w & 0xFFFFu) * (1.0f / 65535.0f)) + e2 * (float(r.w >> 16u) * (1.0f / 65535.0f));
        P = o + ft * P.x + fb * P.y + fn * P.z;
        A = o + ft * A.x + fb * A.y + fn * A.z;
        B = o + ft * B.x + fb * B.y + fn * B.z;
        R1 = o + ft * R1.x + fb * R1.y + fn * R1.z;
        E = o + ft * E.x + fb * E.y + fn * E.z;
        R = o;
    }
    P = float3(dot(p.m0.xyz, P), dot(p.m1.xyz, P), dot(p.m2.xyz, P));
    A = float3(dot(p.m0.xyz, A), dot(p.m1.xyz, A), dot(p.m2.xyz, A));
    B = float3(dot(p.m0.xyz, B), dot(p.m1.xyz, B), dot(p.m2.xyz, B));
    R = float3(dot(p.m0.xyz, R), dot(p.m1.xyz, R), dot(p.m2.xyz, R));
    R1 = float3(dot(p.m0.xyz, R1), dot(p.m1.xyz, R1), dot(p.m2.xyz, R1));
    E = float3(dot(p.m0.xyz, E), dot(p.m1.xyz, E), dot(p.m2.xyz, E));
    float3 T = B - A;
    T *= rsqrt(max(dot(T, T), 1e-30f));
    float3 side, F;
    float widen = 1.0f;
    float width = q0.w * p.m0.w;
    float px = (p.cam.w > 0.0f) ? p.cam.w * length(p.cam.xyz - R) : p.look.w;
    if ((p.flags.x & 1u) != 0u) {
        // A blade bends over its flat side; a straight one faces anywhere.
        float3 g = R1 - R;
        float3 d = cross(g, E - R);
        float a = float((id * 2654435769u) >> 16u) * (TAU / 65536.0f);
        float3 u, w;
        make_onb(g * rsqrt(max(dot(g, g), 1e-30f)), u, w);
        float bent = dot(d, d) / max(dot(g, g) * dot(E - R, E - R), 1e-30f);
        side = (bent > 1e-4f) ? d : u * cos(a) + w * sin(a);
        side -= T * dot(side, T);
        side *= rsqrt(max(dot(side, side), 1e-30f));
        F = cross(side, T);
    } else {
        float3 V = (p.cam.w > 0.0f) ? p.cam.xyz - P : p.cam.xyz;
        V -= T * dot(V, T);
        float vl = dot(V, V);
        float3 u, w;
        make_onb(T, u, w);
        V = (vl > 1e-20f) ? V * rsqrt(vl) : u;
        F = V;
        if (p.light.w > 0.5f) {
            float3 L = (p.light.w < 1.5f) ? p.light.xyz - P : p.light.xyz;
            L -= T * dot(L, T);
            float ll = dot(L, L);
            if (ll > 1e-20f) {
                L *= rsqrt(ll);
                F = V + (dot(L, V) < 0.0f ? -L : L);
                F *= rsqrt(max(dot(F, F), 1e-30f));
                widen = 1.0f / max(dot(F, V), 0.7f);
            }
        }
        float turn = float((id * 2246822519u) >> 8u) * (1.0f / 16777216.0f);
        if ((p.flags.x & 8u) != 0u && turn < 1.0f - smoothstep(2.0f, 5.0f, width / max(px, 1e-12f))) {
            float3 g = E - R;
            float a = float((id * 3266489917u) >> 16u) * (TAU / 65536.0f);
            make_onb(g * rsqrt(max(dot(g, g), 1e-30f)), u, w);
            u = u * cos(a) + w * sin(a);
            u -= T * dot(u, T);
            if (dot(u, u) > 1e-6f) {
                F = u * rsqrt(dot(u, u));
                widen = 0.5f * PI;
            }
        }
        side = cross(T, F);
    }
    float t = float(k) / float(segs);
    float least = p.look.z * px;
    if ((p.flags.x & 4u) != 0u && width < least) {
        // Finer than a pixel: fewer strands, each as wide as that, cover the same share of it.
        width = (float((id * 2654435769u) >> 8u) * (1.0f / 16777216.0f) < width / least) ? least : 0.0f;
    }
    float h = 0.5f * width * widen * (1.0f - pow(t, 3.2f));
    float3 at = (width > 0.0f) ? P + side * (((l & 1u) != 0u) ? h : -h) : R;
    float c = q1.w * mix(p.look.x, p.look.y, smoothstep(0.0f, 0.8f, t));
    uint i = p.counts.z + v;
    float4 pu = verts[i].pos_u;
    uint4 at4 = verts[i].attr;
    pu.xyz = p.n0.xyz * at.x + p.n1.xyz * at.y + p.n2.xyz * at.z;
    at4.x = kiln_oct_u32(p.m0.xyz * F.x + p.m1.xyz * F.y + p.m2.xyz * F.z);
    at4.z = kiln_oct_u32(p.n0.xyz * T.x + p.n1.xyz * T.y + p.n2.xyz * T.z);
    at4.w = uint(clamp(c, 0.0f, 15.9f) * 4096.0f) << 16u;
    verts[i].pos_u = pu;
    verts[i].attr = at4;
}

// Positions of a deforming mesh before it is posed again. params[0] = vertex count, first in `verts`, first in `prev_pos`.
kernel void kernel_kiln_mb_save(
    device const uint4* params [[buffer(0)]],
    device const GpuVertex* verts [[buffer(1)]],
    device float4* prev_pos [[buffer(2)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint v = gid.y * 1024u + gid.x;
    if (gid.x >= 1024u || v >= params[0].x) return;
    prev_pos[params[0].z + v] = verts[params[0].y + v].pos_u;
}

// kiln patch k91: particles move while the shutter is open. The CPU writes them once, for the middle of the shutter
// (s = 0), with two steps each: from the opening (s = -1) to the middle, and from there to the closing (s = 1). Every
// pose of the frame adds the piece of that path since the last one, and keeps where it was for the velocity pass.
struct GpuKilnMover {
    uint4 n; // count, 0 = quads / 1 = copies, first vertex / instance, vertices per particle
    uint4 o; // first instance record, 1 = Metal's column order, first saved vertex, 1 = keep the last place
    float4 s; // from, to
};

inline float4 kiln_step(float4 open, float4 close, float4 s) {
    float4 b = s.y < 0.0f ? open * s.y : close * s.y;
    float4 a = s.x < 0.0f ? open * s.x : close * s.x;
    return b - a;
}

kernel void kernel_kiln_particle_move(
    device const GpuKilnMover* mover [[buffer(0)]],
    device const float4* steps [[buffer(1)]], // quads: 2 a particle; copies: 2 x 3 matrix rows
    device GpuVertex* verts [[buffer(2)]],
    device GpuInstance* inst [[buffer(3)]],
    device float* tlas [[buffer(4)]], // 16 words a record, the matrix first
    device float4* prev_pos [[buffer(5)]],
    device GpuKilnPrev* prev_inst [[buffer(6)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuKilnMover m = mover[0];
    uint i = gid.y * 1024u + gid.x;
    if (gid.x >= 1024u || i >= m.n.x) return;
    if (m.n.y == 0u) {
        float3 d = kiln_step(steps[2u * i], steps[2u * i + 1u], m.s).xyz;
        for (uint k = 0u; k < m.n.w; k++) {
            uint v = i * m.n.w + k;
            float4 p = verts[m.n.z + v].pos_u;
            if (m.o.w != 0u) prev_pos[m.o.z + v] = p;
            verts[m.n.z + v].pos_u = float4(p.xyz + d, p.w);
        }
        return;
    }
    uint at = m.n.z + i;
    GpuInstance g = inst[at];
    if (m.o.w != 0u) {
        prev_inst[at].r0 = g.xform_r0;
        prev_inst[at].r1 = g.xform_r1;
        prev_inst[at].r2 = g.xform_r2;
    }
    float4 r0 = g.xform_r0 + kiln_step(steps[6u * i], steps[6u * i + 3u], m.s);
    float4 r1 = g.xform_r1 + kiln_step(steps[6u * i + 1u], steps[6u * i + 4u], m.s);
    float4 r2 = g.xform_r2 + kiln_step(steps[6u * i + 2u], steps[6u * i + 5u], m.s);
    inst[at].xform_r0 = r0;
    inst[at].xform_r1 = r1;
    inst[at].xform_r2 = r2;
    // rows of the transposed inverse
    float3 a = cross(r1.xyz, r2.xyz), b = cross(r2.xyz, r0.xyz), c = cross(r0.xyz, r1.xyz);
    float det = dot(r0.xyz, a);
    float k = abs(det) > 1e-30f ? 1.0f / det : 0.0f;
    inst[at].nrm_r0 = float4(a * k, g.nrm_r0.w);
    inst[at].nrm_r1 = float4(b * k, g.nrm_r1.w);
    inst[at].nrm_r2 = float4(c * k, g.nrm_r2.w);
    uint t = (m.o.x + i) * 16u;
    for (uint q = 0u; q < 4u; q++) {
        if (m.o.y == 0u) {
            tlas[t + q] = r0[q];
            tlas[t + 4u + q] = r1[q];
            tlas[t + 8u + q] = r2[q];
        } else {
            tlas[t + 3u * q] = r0[q];
            tlas[t + 3u * q + 1u] = r1[q];
            tlas[t + 3u * q + 2u] = r2[q];
        }
    }
}

// kiln patch k94: the instance and the acceleration structure record of every mesh copy, from 64 bytes each: a frame of
// a million copies is written once and small by the CPU, and its matrices are inverted here.
struct GpuKilnCopy {
    float4 r0; // object-to-world rows
    float4 r1;
    float4 r2;
    uint4 what; // prototype (all bits set = none), colour, look
};

kernel void kernel_kiln_copies(
    device const uint4* params [[buffer(0)]], // copies, first instance, first record, 1 = Metal's record
    device const GpuKilnCopy* copies [[buffer(1)]],
    device const GpuInstance* looks [[buffer(2)]], // one a prototype
    device const uint* recs [[buffer(3)]], // 16 words a prototype
    device GpuInstance* inst [[buffer(4)]],
    device uint* tlas [[buffer(5)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint4 n = params[0];
    uint i = gid.y * 1024u + gid.x;
    if (gid.x >= 1024u || i >= n.x) return;
    GpuKilnCopy c = copies[i];
    bool none = c.what.x == 0xffffffffu;
    uint p = none ? 0u : c.what.x;
    uint at = n.y + i;
    GpuInstance g = looks[p];
    g.xform_r0 = c.r0;
    g.xform_r1 = c.r1;
    g.xform_r2 = c.r2;
    // rows of the transposed inverse
    float3 u = cross(c.r1.xyz, c.r2.xyz), v = cross(c.r2.xyz, c.r0.xyz), w = cross(c.r0.xyz, c.r1.xyz);
    float det = dot(c.r0.xyz, u);
    float k = abs(det) > 1e-30f ? 1.0f / det : 0.0f;
    g.nrm_r0 = float4(u * k, g.nrm_r0.w);
    g.nrm_r1 = float4(v * k, g.nrm_r1.w);
    g.nrm_r2 = float4(w * k, g.nrm_r2.w);
    g.meta = uint4(g.meta.x, g.meta.y, c.what.y, c.what.z);
    inst[at] = g;
    uint t = (n.z + i) * 16u, r = p * 16u;
    uint a = recs[r + 12u], b = recs[r + 13u];
    if (n.w == 0u) {
        for (uint q = 0u; q < 4u; q++) {
            tlas[t + q] = as_type<uint>(c.r0[q]);
            tlas[t + 4u + q] = as_type<uint>(c.r1[q]);
            tlas[t + 8u + q] = as_type<uint>(c.r2[q]);
        }
        a = (none ? 0u : a & 0xff000000u) | (at & 0xffffffu); // ray mask, instance number
    } else {
        for (uint q = 0u; q < 4u; q++) {
            tlas[t + 3u * q] = as_type<uint>(c.r0[q]);
            tlas[t + 3u * q + 1u] = as_type<uint>(c.r1[q]);
            tlas[t + 3u * q + 2u] = as_type<uint>(c.r2[q]);
        }
        b = none ? 0u : b; // ray mask
    }
    tlas[t + 12u] = a;
    tlas[t + 13u] = b;
    tlas[t + 14u] = recs[r + 14u];
    tlas[t + 15u] = recs[r + 15u];
}

// Pixel offset from the picture's centre of the point at `rel` from the camera.
inline float2 kiln_mb_px(float3 rel, float3 fwd, float4 right_hw, float4 up_hh, thread const GpuFrameParams& fp, thread bool& ok) {
    float w = float(fp.dims_spp_bounces.x), h = float(fp.dims_spp_bounces.y);
    float z = dot(rel, fwd);
    float2 ndc;
    if (fp.opts.z >= 2u) { // kiln patch k93
        ok = fp.opts.z == 2u && dot(rel, rel) > 1e-12f;
        if (!ok) return float2(0.0f);
        float3 d = float3(dot(rel, right_hw.xyz), dot(rel, up_hh.xyz), z);
        float2 q = kiln_lens_point(fp.opts.w, fp.kiln_lens0, fp.kiln_lens1, d) - 0.5f;
        return float2(q.x * w, -q.y * h);
    }
    if (fp.opts.z != 0u) {
        float hw = as_type<float>(fp.opts.w) * 0.5f;
        ok = true;
        ndc = float2(dot(rel, right_hw.xyz) / hw, dot(rel, up_hh.xyz) / (hw * h / w));
    } else {
        ok = z > 1e-4f;
        z = max(z, 1e-4f);
        ndc = float2(dot(rel, right_hw.xyz) / (z * right_hw.w), dot(rel, up_hh.xyz) / (z * up_hh.w));
    }
    return float2(0.5f * ndc.x * w, -0.5f * ndc.y * h);
}

// Screen motion over the slice (px, at most 32 long) of what the camera ray of this pixel met, and its distance (1e30:
// background).
inline float4 kiln_mb_motion(bool found, HitInfo hit, float3 ray_d, GpuFrameParams fp, device const GpuVertex* verts,
                             device const uint* tri_indices, device const GpuInstance* instances,
                             device const GpuKilnPrev* prev_inst, device const float4* prev_pos) {
    uint w = fp.dims_spp_bounces.x;
    float3 rel1 = ray_d;
    float3 rel0 = ray_d;
    float z = 1e30f;
    if (found) {
        GpuInstance inst = instances[hit.inst_id];
        GpuKilnPrev prev = prev_inst[hit.inst_id];
        uint vert_off = as_type<uint>(inst.nrm_r0.w);
        uint base = (as_type<uint>(inst.nrm_r1.w) + hit.prim_id) * 3u;
        uint i0 = vert_off + tri_indices[base];
        uint i1 = vert_off + tri_indices[base + 1u];
        uint i2 = vert_off + tri_indices[base + 2u];
        float b0 = 1.0f - hit.u - hit.v;
        float3 p1 = verts[i0].pos_u.xyz * b0 + verts[i1].pos_u.xyz * hit.u + verts[i2].pos_u.xyz * hit.v;
        float3 p0 = p1;
        if (prev.meta.x != 0u) {
            uint o = prev.meta.y - prev.meta.z;
            p0 = prev_pos[i0 + o].xyz * b0 + prev_pos[i1 + o].xyz * hit.u + prev_pos[i2 + o].xyz * hit.v;
        }
        if ((inst.meta.y & 16u) == 0u) { // not the merged world-space mesh
            float4 q1 = float4(p1, 1.0f);
            float4 q0 = float4(p0, 1.0f);
            p1 = float3(dot(inst.xform_r0, q1), dot(inst.xform_r1, q1), dot(inst.xform_r2, q1));
            p0 = float3(dot(prev.r0, q0), dot(prev.r1, q0), dot(prev.r2, q0));
        }
        rel1 = p1 - fp.cam_pos_near.xyz;
        rel0 = p0 - fp.prev_pos_taa.xyz;
        z = hit.t;
    }
    bool ok1 = false;
    bool ok0 = false;
    float2 a = kiln_mb_px(rel1, fp.cam_fwd_far.xyz, fp.cam_right_hw, fp.cam_up_hh, fp, ok1);
    float2 b = kiln_mb_px(rel0, fp.prev_fwd_still.xyz, fp.prev_right_hw, fp.prev_up_hh, fp, ok0);
    float2 v = (ok1 && ok0) ? (a - b) : float2(0.0f, 0.0f);
    if (fp.opts.z == 2u && abs(v.x) > 0.5f * float(w)) v = float2(0.0f); // over the seam of a panorama
    float l = length(v);
    if (l > 32.0f) v *= 32.0f / l;
    return float4(v, z, 0.0f);
}

// kiln patch k142: the camera ray's hit that kernel_realtime left in the G-buffer.
inline bool kiln_kept_hit(device const GpuPixelOut& pix, thread HitInfo& hit) {
    float4 kept = pix.albedo_rough;
    hit.t = pix.normal_depth.w;
    hit.inst_id = as_type<uint>(kept.x);
    hit.prim_id = as_type<uint>(kept.y);
    hit.u = kept.z;
    hit.v = kept.w;
    return hit.t < 1e20f;
}

// vel = `kiln_mb_motion` of every pixel. hdr = the picture alone, for the smear (kiln patch k142). Where there are
// see-through surfaces kernel_kiln_transparent writes both.
kernel void kernel_kiln_mb_velocity(
    instance_acceleration_structure accel [[buffer(0)]],
    device const GpuVertex* verts [[buffer(1)]],
    device const uint* tri_indices [[buffer(2)]],
    device const uint* tri_mats [[buffer(3)]],
    device const GpuInstance* instances [[buffer(4)]],
    device const GpuMaterial* mats [[buffer(5)]],
    device const GpuTexDesc* tex_descs [[buffer(6)]],
    device const uchar* tex_pixels [[buffer(7)]],
    device const GpuFrameParams* fp_ptr [[buffer(8)]],
    device const GpuKilnPrev* prev_inst [[buffer(9)]],
    device const float4* prev_pos [[buffer(10)]],
    device float4* vel [[buffer(11)]],
    device const GpuPixelOut* pix [[buffer(12)]],
    device float4* hdr [[buffer(13)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuFrameParams fp = *fp_ptr;
    uint w = fp.dims_spp_bounces.x, h = fp.dims_spp_bounces.y;
    if (gid.x >= w || gid.y >= h) return;
    if ((fp.opts.x & 2097152u) != 0u && vel[kiln_tile(gid, w, h)].x > 0.0f) return; // k140
    float3 ray_o;
    float3 ray_d = kiln_primary_ray(gid, fp, float2(0.5f, 0.5f), tex_pixels, ray_o);
    uint idx = gid.y * w + gid.x;
    HitInfo hit;
    bool found = false;
    if ((fp.opts.x & 65536u) != 0u && pix[idx].meta.x == 0.0f) { // no blended layer lies in front of it
        found = kiln_kept_hit(pix[idx], hit);
    } else if (any(ray_d != 0.0f)) {
        float cone_spread = ((fp.opts.x & 16u) != 0u && fp.opts.z != 1u) ? 2.0f * fp.cam_up_hh.w / float(h) : 0.0f;
        found = hw_closest(accel, (fp.opts.x & 2u) != 0u, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, ray_o, ray_d, fp.cam_pos_near.w, fp.cam_fwd_far.w, hit, false, MASK_ALL_VISIBLE, 0.5f, cone_spread, true);
    }
    vel[idx] = kiln_mb_motion(found, hit, ray_d, fp, verts, tri_indices, instances, prev_inst, prev_pos);
    hdr[idx] = pix[idx].beauty_alpha;
}

// params[0] = width, height. tiles = longest velocity in the 16 x 16 px tile, its length.
kernel void kernel_kiln_mb_tile(
    device const uint4* params [[buffer(0)]],
    device const float4* vel [[buffer(1)]],
    device float4* tiles [[buffer(2)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = params[0].x, h = params[0].y;
    uint tw = (w + 15u) / 16u, th = (h + 15u) / 16u;
    if (gid.x >= tw || gid.y >= th) return;
    // kiln patch k142: tiles that left this sample out moved as before
    if (params[1].x != 0u && params[1].y != 0u && vel[w * h + gid.y * tw + gid.x].x > 0.0f) return;
    float3 best = float3(0.0f, 0.0f, 0.0f);
    for (uint y = gid.y * 16u; y < min(gid.y * 16u + 16u, h); ++y) {
        for (uint x = gid.x * 16u; x < min(gid.x * 16u + 16u, w); ++x) {
            float2 v = vel[y * w + x].xy;
            float l = length(v);
            if (l > best.z) best = float3(v, l);
        }
    }
    tiles[gid.y * tw + gid.x] = float4(best, 0.0f);
}

// How much of a point moving by `v` during the slice passes over a pixel `d` px away from its middle position.
inline float kiln_mb_cover(float2 d, float2 v) {
    float l = length(v);
    float2 n = l > 1e-4f ? v / l : float2(1.0f, 0.0f);
    float along = abs(dot(d, n));
    float across = length(d - n * dot(d, n));
    return clamp(0.5f * l - along + 0.5f, 0.0f, 1.0f) * clamp(1.5f - across, 0.0f, 1.0f);
}

// params[0] = width, height, sample index, sample count. Adds the smeared sample to `acc`.
kernel void kernel_kiln_mb_accum(
    device const uint4* params [[buffer(0)]],
    device const GpuPixelOut* pix [[buffer(1)]],
    device const float4* vel [[buffer(2)]],
    device const float4* tiles [[buffer(3)]],
    device float4* acc [[buffer(4)]],
    device const float4* hdr [[buffer(5)]], // kiln patch k142
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = params[0].x, h = params[0].y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;
    uint tw = (w + 15u) / 16u, th = (h + 15u) / 16u;
    int2 tc = int2(gid / 16u);
    // kiln patch k140: with fewer samples each one counts more and is smeared over more of the shutter
    bool few = params[1].x != 0u && pix[kiln_tile(gid, w, h)].beauty_alpha.x > 0.0f;
    if (few && params[1].y != 0u) return;
    float longer = few ? as_type<float>(params[1].z) : 1.0f;
    float3 best = float3(0.0f, 0.0f, 0.0f);
    for (int y = max(tc.y - 1, 0); y <= min(tc.y + 1, int(th) - 1); ++y) {
        for (int x = max(tc.x - 1, 0); x <= min(tc.x + 1, int(tw) - 1); ++x) {
            float3 t = tiles[uint(y) * tw + uint(x)].xyz;
            if (t.z > best.z) best = t;
        }
    }
    best *= min(longer, 32.0f / max(best.z, 1e-3f));
    float4 c = hdr[idx];
    float4 res = c;
    if (best.z >= 1.0f) { // kiln patch k142: shorter, every tap is the pixel itself
        float4 vc = vel[idx] * float4(longer, longer, 1.0f, 1.0f);
        float2 own = length(vc.xy) > 0.6f ? vc.xy : best.xy;
        uint m = clamp(uint(ceil(best.z)) + 1u, 4u, 16u);
        float jit = fract(52.9829189f * fract(0.06711056f * float(gid.x) + 0.00583715f * float(gid.y) + 0.137f * float(params[0].z & 31u)));
        float4 sum = float4(0.0f, 0.0f, 0.0f, 0.0f);
        for (uint i = 0u; i < m; ++i) {
            // Half the taps along the strongest motion nearby, half along the pixel's own.
            float2 dir = (i & 1u) != 0u ? own : best.xy;
            float2 d = floor(dir * ((float(i) + jit) / float(m) - 0.5f) + 0.5f);
            if (d.x == 0.0f && d.y == 0.0f) {
                sum += c;
                continue;
            }
            int2 q = int2(gid) + int2(d);
            float4 s = c;
            if (q.x >= 0 && q.y >= 0 && q.x < int(w) && q.y < int(h)) {
                uint qi = uint(q.y) * w + uint(q.x);
                float4 vq = vel[qi] * float4(longer, longer, 1.0f, 1.0f);
                // Something at this depth or nearer covers the pixel while it passes; something farther shows while the
                // pixel's own surface has moved away.
                float front = clamp(1.0f - (vq.z - vc.z) / (0.02f * max(min(vq.z, vc.z), 1e-3f)), 0.0f, 1.0f);
                float cover = mix(kiln_mb_cover(d, vc.xy), kiln_mb_cover(d, vq.xy), front);
                if (cover > 0.0f) s = mix(c, hdr[qi], cover);
            }
            sum += s;
        }
        res = sum / float(m);
    }
    res *= longer; // a mean of all the poses
    acc[idx] = params[0].z == 0u ? res : acc[idx] + res;
}

// params[0] = width, height, -, sample count: the mean beauty.
kernel void kernel_kiln_mb_resolve(
    device const uint4* params [[buffer(0)]],
    device const float4* acc [[buffer(1)]],
    device GpuPixelOut* pix [[buffer(2)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = params[0].x, h = params[0].y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;
    pix[idx].beauty_alpha = acc[idx] / float(params[0].w);
}

// kiln patch k135: as `accum`, for a path-traced pose with noise in it: every pixel takes one of the points that pass over
// it instead of the mean of 16, chosen anew for each pose. Pixels next to each other then share no noise, and the denoiser
// can tell it from the picture. The mean over the poses is the same. params[0].w = seed.
kernel void kernel_kiln_mb_pick(
    device const uint4* params [[buffer(0)]],
    device const GpuPixelOut* pix [[buffer(1)]],
    device const float4* vel [[buffer(2)]],
    device const float4* tiles [[buffer(3)]],
    device float4* acc [[buffer(4)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = params[0].x, h = params[0].y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;
    uint tw = (w + 15u) / 16u, th = (h + 15u) / 16u;
    int2 tc = int2(gid / 16u);
    float3 best = float3(0.0f, 0.0f, 0.0f);
    for (int y = max(tc.y - 1, 0); y <= min(tc.y + 1, int(th) - 1); ++y) {
        for (int x = max(tc.x - 1, 0); x <= min(tc.x + 1, int(tw) - 1); ++x) {
            float3 t = tiles[uint(y) * tw + uint(x)].xyz;
            if (t.z > best.z) best = t;
        }
    }
    float4 res = pix[idx].beauty_alpha;
    if (best.z > 0.6f) {
        float4 vc = vel[idx];
        uint r = hash_u32(idx ^ hash_u32(params[0].z * 0x9e3779b9u ^ params[0].w));
        float2 dir = ((r & 1u) != 0u && length(vc.xy) > 0.6f) ? vc.xy : best.xy;
        float2 d = floor(dir * (float((r >> 1u) & 0x7fffu) / 32768.0f - 0.5f) + 0.5f);
        int2 q = int2(gid) + int2(d);
        if (q.x >= 0 && q.y >= 0 && q.x < int(w) && q.y < int(h)) {
            uint qi = uint(q.y) * w + uint(q.x);
            float4 vq = vel[qi];
            float front = clamp(1.0f - (vq.z - vc.z) / (0.02f * max(min(vq.z, vc.z), 1e-3f)), 0.0f, 1.0f);
            float cover = mix(kiln_mb_cover(d, vc.xy), kiln_mb_cover(d, vq.xy), front);
            if ((float(r >> 16u) + 0.5f) / 65536.0f < cover) res = pix[qi].beauty_alpha;
        }
    }
    acc[idx] = params[0].z == 0u ? res : acc[idx] + res;
}

// kiln patch k135: swap the beauty with the albedo (params[0].z = 1) or with the normal (2), so that the accum and resolve
// kernels, which work on the beauty, reach those too; 0 = multiply all three by params[0].w. The depth stays.
kernel void kernel_kiln_mb_swap(
    device const uint4* params [[buffer(0)]],
    device GpuPixelOut* pix [[buffer(1)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = params[0].x, h = params[0].y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;
    float4 b = pix[idx].beauty_alpha;
    float4 a = pix[idx].albedo_rough;
    float4 n = pix[idx].normal_depth;
    if (params[0].z == 1u) {
        pix[idx].beauty_alpha = a;
        pix[idx].albedo_rough = b;
    } else if (params[0].z == 2u) {
        pix[idx].beauty_alpha = float4(n.xyz, b.w);
        pix[idx].normal_depth = float4(b.xyz, n.w);
    } else {
        float k = as_type<float>(params[0].w);
        pix[idx].beauty_alpha = b * k;
        pix[idx].albedo_rough = a * k;
        pix[idx].normal_depth = float4(n.xyz * k, n.w);
    }
}

// kiln patch k43: Blender Line Art (Grease Pencil LINEART modifier) as a screen-space line pass, per final-quality
// sample before accumulation (the sample jitter antialiases it). Params `la` (lib.rs `kiln_lineart_params`): 0..3
// linear RGB + alpha, 4 width factor (2 radius f_px; ortho: the width), 5 cos(pi - crease threshold), 6 flags
// (1 contour, 2 crease, 4 intersection, 16 orthographic), 7 search radius, 8 w, 9 h.
// Edge between pixels a and b: view depth of the nearer side, 0 = none. Line Art's contour = front / back face
// change: here a hit next to the background, another object (also its intersection lines), or a jump off both
// pixels' surface planes (self-occlusion). Crease = the two shading normals bent past the threshold (Line Art
// creases only sharp faces; smooth shading has no normal jump).
inline float kiln_la_edge(uint a, uint b, uint2 pa, uint2 pb, device const GpuPixelOut* out_buf,
                          thread const GpuFrameParams& fp, uint flags, float crease_cos) {
    float4 na = out_buf[a].normal_depth;
    float4 nb = out_buf[b].normal_depth;
    bool ha = na.w < 1e20f;
    bool hb = nb.w < 1e20f;
    if (!ha && !hb) return 0.0f;
    float3 oa = float3(0.0f);
    float3 ob = float3(0.0f);
    float3 da = generate_primary_dir(pa, fp, float2(0.5f), oa);
    float3 db = generate_primary_dir(pb, fp, float2(0.5f), ob);
    float3 fwd = fp.cam_fwd_far.xyz;
    float za = ha ? max(na.w * dot(da, fwd), 1e-4f) : 1e30f;
    float zb = hb ? max(nb.w * dot(db, fwd), 1e-4f) : 1e30f;
    float z = min(za, zb);
    if (ha != hb) return ((flags & 1u) != 0u) ? z : 0.0f;
    uint ia = as_type<uint>(out_buf[a].meta.y) & 0x3fffffffu;
    uint ib = as_type<uint>(out_buf[b].meta.y) & 0x3fffffffu;
    if (ia != ib) return ((flags & 5u) != 0u) ? z : 0.0f;
    float3 pa_w = oa + da * na.w;
    float3 pb_w = ob + db * nb.w;
    float off_plane = min(abs(dot(pb_w - pa_w, na.xyz)), abs(dot(pa_w - pb_w, nb.xyz)));
    if (off_plane > 0.02f * z) return ((flags & 1u) != 0u) ? z : 0.0f;
    if ((flags & 2u) != 0u && dot(na.xyz, nb.xyz) < crease_cos) return z;
    return 0.0f;
}

kernel void kernel_kiln_lineart_edges(
    device const GpuFrameParams* fp_ptr [[buffer(0)]],
    device const GpuPixelOut* out_buf [[buffer(1)]],
    device const uint* la [[buffer(2)]],
    device float2* edges [[buffer(3)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuFrameParams fp = *fp_ptr;
    uint w = la[8];
    uint h = la[9];
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;
    uint flags = la[6];
    float crease_cos = as_type<float>(la[5]);
    float2 e = float2(0.0f);
    if (gid.x + 1u < w) e.x = kiln_la_edge(idx, idx + 1u, gid, uint2(gid.x + 1u, gid.y), out_buf, fp, flags, crease_cos);
    if (gid.y + 1u < h) e.y = kiln_la_edge(idx, idx + w, gid, uint2(gid.x, gid.y + 1u), out_buf, fp, flags, crease_cos);
    edges[idx] = e;
}

// Coverage of a pixel by the lines of the edges within the search radius: an edge sits on the boundary between
// its two pixels; a line `width` pixels wide covers clamp(width / 2 + 0.5 - distance, 0, 1).
kernel void kernel_kiln_lineart_draw(
    device const uint* la [[buffer(0)]],
    device const float2* edges [[buffer(1)]],
    device GpuPixelOut* out_buf [[buffer(2)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = la[8];
    uint h = la[9];
    if (gid.x >= w || gid.y >= h) return;
    int r = int(la[7]);
    float wk = as_type<float>(la[4]);
    bool ortho = (la[6] & 16u) != 0u;
    float wmax = float(2 * r) - 1.0f;
    float cov = 0.0f;
    for (int dy = -r; dy <= r; ++dy) {
        int py = int(gid.y) + dy;
        if (py < 0 || py >= int(h)) continue;
        for (int dx = -r; dx <= r; ++dx) {
            int px = int(gid.x) + dx;
            if (px < 0 || px >= int(w)) continue;
            float2 e = edges[uint(py) * w + uint(px)];
            if (e.x > 0.0f) {
                float lw = min(ortho ? wk : wk / e.x, wmax);
                float d = length(float2(float(dx) + 0.5f, float(dy)));
                cov = max(cov, clamp(0.5f * lw + 0.5f - d, 0.0f, 1.0f));
            }
            if (e.y > 0.0f) {
                float lw = min(ortho ? wk : wk / e.y, wmax);
                float d = length(float2(float(dx), float(dy) + 0.5f));
                cov = max(cov, clamp(0.5f * lw + 0.5f - d, 0.0f, 1.0f));
            }
        }
    }
    if (cov <= 0.0f) return;
    uint idx = gid.y * w + gid.x;
    float a = cov * as_type<float>(la[3]);
    float3 c = float3(as_type<float>(la[0]), as_type<float>(la[1]), as_type<float>(la[2]));
    float4 b = out_buf[idx].beauty_alpha;
    out_buf[idx].beauty_alpha = float4(mix(b.xyz, c, a), max(b.w, a));
}

// kiln patch k20: is fragment `a` (object sort key `ka`) drawn before `b` by EEVEE? Blended objects go back to
// front by the depth of their origin along the view axis, each object's triangles in index order.
// kiln patch k30: object slot `sa` with origin depth `ka` and triangle `pa` is drawn before (sb, kb, pb).
inline bool kiln_drawn_before(float ka, uint sa, uint pa, float kb, uint sb, uint pb) {
    if (sa == sb) return pa < pb;
    if (ka != kb) return ka > kb;
    return sa < sb;
}

// kiln patch k30: the object a hit belongs to (its instance, or its per-object record when the hit is in the
// merged static world-space BLAS) and that object's origin depth along `fwd` (EEVEE's blend sort key).
inline uint kiln_hit_object(GpuInstance inst, HitInfo hit, device const uint* tri_mats,
                            device const GpuInstance* instances, float3 fwd, thread float& key) {
    uint slot = hit.inst_id;
    float3 o = float3(inst.xform_r0.w, inst.xform_r1.w, inst.xform_r2.w);
    if ((inst.meta.y & 16u) != 0u) {
        slot = tri_mats[as_type<uint>(inst.nrm_r1.w) + hit.prim_id] >> 16u;
        GpuInstance rec = instances[slot];
        o = float3(rec.xform_r0.w, rec.xform_r1.w, rec.xform_r2.w);
    }
    key = dot(o, fwd);
    return slot;
}

// kiln patch m06: the blended layers of a pixel that EEVEE draws last, in draw order.
struct KilnLayers {
    HitInfo hit[4];
    float alpha[4];
    float key[4];
    uint slot[4];
    uint n;
    HitInfo first; // kiln patch k142: the nearest one the velocity ray (alpha > 0.5 + noise) stops at
};

// Take a candidate triangle in: which ones stay does not depend on the order they come in.
inline void kiln_layer(uint inst_id, uint prim_id, float t, float2 bary, device const GpuVertex* verts, device const uint* tri_indices,
                       device const uint* tri_mats, device const GpuInstance* instances, device const GpuMaterial* mats,
                       device const GpuTexDesc* tex_descs, device const uchar* tex_pixels, float3 ray_d, float cone_spread, float3 fwd,
                       thread KilnLayers& top) {
    GpuInstance inst = instances[inst_id];
    GpuMaterial m = mats[resolve_mat_idx(inst, prim_id, tri_mats)];
    if ((as_type<uint>(m.tex_ids_b.w) & 2048u) == 0u || (inst.meta.y & 256u) != 0u) return; // soft particles are drawn by their depth
    HitInfo hit;
    hit.t = t; hit.u = bary.x; hit.v = bary.y; hit.inst_id = inst_id; hit.prim_id = prim_id;
    float key = 0.0f;
    uint slot = kiln_hit_object(inst, hit, tri_mats, instances, fwd, key);
    uint n = top.n, j = 0u;
    while (j < n && kiln_drawn_before(top.key[j], top.slot[j], top.hit[j].prim_id, key, slot, prim_id)) ++j;
    if (n == 4u && j == 0u && t >= top.first.t) return; // drawn before all of the four
    if (j < n && top.slot[j] == slot && top.hit[j].prim_id == prim_id) return; // a triangle may be reported twice
    if ((inst.meta.y & 4u) != 0u) { // as `tri_passes_alpha_mask` with 1.004 (is it there) and with 0.5 (the velocity ray)
        float seen = kiln_tri_alpha(m, inst, prim_id, bary, verts, tri_indices, tex_descs, tex_pixels KM_PASS(inst_id, tri_mats, ray_d), t * cone_spread, ray_d);
        if (!(seen > 1.004f - 1.0f) || seen > 1.5f) return; // above that it stopped the ray itself
        if (t < top.first.t && seen > fract(0.5f + kiln_hash01(inst_id * 2654435769u + prim_id))) top.first = hit;
    } else if (t < top.first.t) {
        top.first = hit;
    }
    if (n == 4u && j == 0u) return;
    float a = kiln_tri_alpha(m, inst, prim_id, bary, verts, tri_indices, tex_descs, tex_pixels KM_PASS(inst_id, tri_mats, ray_d));
    if (n == 4u) {
        j -= 1u;
        for (uint q = 0u; q < j; ++q) { top.hit[q] = top.hit[q + 1u]; top.alpha[q] = top.alpha[q + 1u]; top.key[q] = top.key[q + 1u]; top.slot[q] = top.slot[q + 1u]; }
    } else {
        for (uint q = n; q > j; --q) { top.hit[q] = top.hit[q - 1u]; top.alpha[q] = top.alpha[q - 1u]; top.key[q] = top.key[q - 1u]; top.slot[q] = top.slot[q - 1u]; }
        top.n = n + 1u;
    }
    top.hit[j] = hit;
    top.alpha[j] = a;
    top.key[j] = key;
    top.slot[j] = slot;
}

// Every blended triangle between t_min and t_max, in one traversal: peeling them one by one returned only one of
// several triangles at the same depth, and which one changed with the way the GPU had built its tree.
inline void kiln_blend_layers(instance_acceleration_structure accel, device const GpuVertex* verts, device const uint* tri_indices,
                              device const uint* tri_mats, device const GpuInstance* instances, device const GpuMaterial* mats,
                              device const GpuTexDesc* tex_descs, device const uchar* tex_pixels, float3 o, float3 d, float t_min,
                              float t_max, float cone_spread, float3 fwd, uint seen, thread KilnLayers& top) {
#if defined(__METAL_VERSION__)
    ray r;
    r.origin = o;
    r.direction = d;
    r.min_distance = t_min;
    r.max_distance = t_max;
    intersection_params p;
    p.assume_geometry_type(geometry_type::triangle);
    p.force_opacity(forced_opacity::non_opaque);
    intersection_query<triangle_data, instancing> query;
    query.reset(r, accel, seen, p);
    while (query.next()) {
        uint inst = query.get_candidate_instance_id(), prim = query.get_candidate_primitive_id();
        if (tri_faces_away(inst, prim, d, verts, tri_indices, tri_mats, instances, mats)) continue;
        kiln_layer(inst, prim, query.get_candidate_triangle_distance(), query.get_candidate_triangle_barycentric_coord(), verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, d, cone_spread, fwd, top);
    }
#else
    RayDesc ray = {o, t_min, d, t_max};
    RayQuery<RAY_FLAG_NONE> query;
    query.TraceRayInline(accel, RAY_FLAG_FORCE_NON_OPAQUE, seen, ray);
    while (query.Proceed()) {
        uint inst = query.CandidateInstanceIndex(), prim = query.CandidatePrimitiveIndex();
        if (tri_culled_backface(inst, prim, query.CandidateObjectRayDirection(), verts, tri_indices, tri_mats, instances, mats)) continue;
        kiln_layer(inst, prim, query.CandidateTriangleRayT(), query.CandidateTriangleBarycentrics(), verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, d, cone_spread, fwd, top);
    }
#endif
}

// kiln patch k140: which tiles look the same with a few samples: flat ones (no step between two pixels in the first
// sample) and ones the focus blur spreads over many pixels. A tile that needs every sample also marks the ones around it
// that its content can reach while the shutter is open. Soft shadows mark tiles for the denoiser in the same way.
// That first sample looks at another place in every pixel (`kiln_primary_ray`); busy tiles then get the real one.
// params: [w, h, samples, -], [-, focus blur, dark level, most slices
// one sample stands for], [largest step, least blur radius, longest way of anything in px, -]
constant uint KILN_MARK = 0x4B1D6E35u; // fresh memory does not hold it by chance

kernel void kernel_kiln_tiles_measure(
    device const uint4* params [[buffer(0)]],
    device GpuPixelOut* pix [[buffer(1)]],
    device const half4* shadow [[buffer(2)]],
    device const float4* tiles [[buffer(3)]],
    device const uint4* dof [[buffer(4)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = params[0].x, h = params[0].y;
    uint tw = (w + 15u) / 16u, th = (h + 15u) / 16u;
    if (gid.x >= tw || gid.y >= th) return;
    float dark = as_type<float>(params[1].z);
    bool blurred = params[1].y != 0u;
    float lens_r = 0.0f, zf = 1.0f, hw = 1.0f, hh = 1.0f, sx = 0.0f, sy = 0.0f;
    uint kind = 0u;
    if (blurred) { // as kernel_kiln_dof_coc
        lens_r = as_type<float>(dof[1].x);
        zf = max(as_type<float>(dof[1].y), 1e-4f);
        hw = as_type<float>(dof[1].z);
        hh = as_type<float>(dof[1].w);
        kind = dof[2].y;
        sx = as_type<float>(dof[2].z);
        sy = as_type<float>(dof[2].w);
    }
    float step_max = 0.0f; // relative to the level of the two pixels
    float jump = 0.0f;     // in scene light
    float cut = 0.0f;      // of alpha: the outline of a transparent picture, the shadow on a catcher
    float pen = 0.0f;
    float blur = blurred ? 1e6f : 0.0f;
    uint x1 = min(gid.x * 16u + 16u, w), y1 = min(gid.y * 16u + 16u, h);
    // one pixel more to the right and below: the other side of a step on the tile's border can be the sharp one
    for (uint y = gid.y * 16u; y < min(y1 + 1u, h); ++y) {
        for (uint x = gid.x * 16u; x < min(x1 + 1u, w); ++x) {
            uint i = y * w + x;
            if (blurred) {
                float t = min(pix[i].normal_depth.w, 1e6f);
                float nx = (2.0f * (float(x) + 0.5f) / float(w) - 1.0f + 2.0f * sx) * hw;
                float ny = (1.0f - 2.0f * (float(y) + 0.5f) / float(h) + 2.0f * sy) * hh;
                float z = kind == 0u ? t / sqrt(1.0f + nx * nx + ny * ny) : t;
                float per = float(w) / (2.0f * hw * zf);
                blur = min(blur, abs(lens_r * (z - zf) / (kind == 1u ? 1.0f : max(z, 1e-4f)) * per));
            }
            if (x >= x1 || y >= y1) continue;
            float4 c = max(pix[i].beauty_alpha, float4(0.0f));
            float4 r = max(pix[y * w + min(x + 1u, w - 1u)].beauty_alpha, float4(0.0f));
            float4 d = max(pix[min(y + 1u, h - 1u) * w + x].beauty_alpha, float4(0.0f));
            float3 er = abs(r.xyz - c.xyz), ed = abs(d.xyz - c.xyz);
            float3 e = max(er / (0.5f * (r.xyz + c.xyz) + dark), ed / (0.5f * (d.xyz + c.xyz) + dark));
            step_max = max(step_max, max(e.x, max(e.y, e.z)));
            cut = max(cut, max(abs(r.w - c.w), abs(d.w - c.w)));
            er = max(er, ed);
            jump = max(jump, max(er.x, max(er.y, er.z)));
            pen = max(pen, float(shadow[i].w));
        }
    }
    float2 v = tiles[gid.y * tw + gid.x].xy;
    bool fast = tiles[gid.y * tw + gid.x].z * as_type<float>(params[1].w) > 32.0f; // a smear for several poses would leave gaps
    // Blur hides a rough edge, but a lamp many times brighter than white (50 x `dark`) still shows how often it was hit.
    bool hidden = blur >= as_type<float>(params[2].y) && jump <= 7.5f * blur * blur * dark && !fast;
    float lim = as_type<float>(params[2].x);
    bool busy = (!(step_max <= lim) && !hidden) || !(cut <= lim); // the focus blur leaves alpha as it is
    bool soft = pen >= 0.25f;
    float2 s = v * (float(params[0].z) / 32.0f); // tiles from the middle of the shutter to its end
    int n = int(ceil(max(abs(s.x), abs(s.y))));
    // What comes in over the border by the end of the shutter was not there to be marked.
    float edge = 0.5f * as_type<float>(params[2].z);
    if (edge >= 2.0f && (float(min(gid.x, gid.y) * 16u) < edge || float(x1) > float(w) - edge || float(y1) > float(h) - edge)) busy = true;
    if (!busy && !soft) return;
    int ring = 1;
    for (int k = -n; k <= n; ++k) {
        float2 o = n > 0 ? s * (float(k) / float(n)) : float2(0.0f, 0.0f);
        int2 q = int2(gid) + int2(floor(o + 0.5f));
        for (int qy = max(q.y - ring, 0); qy <= min(q.y + ring, int(th) - 1); ++qy) {
            for (int qx = max(q.x - ring, 0); qx <= min(q.x + ring, int(tw) - 1); ++qx) {
                uint t = w * h + uint(qy) * tw + uint(qx);
                if (busy) pix[t].meta.x = as_type<float>(KILN_MARK);
                if (soft) pix[t].meta.y = as_type<float>(KILN_MARK);
            }
        }
    }
}

// The marks of `kernel_kiln_tiles_measure` -> `kiln_tile`, and cleared for the next frame.
kernel void kernel_kiln_tiles_decide(
    device const uint4* params [[buffer(0)]],
    device GpuPixelOut* pix [[buffer(1)]],
    device const float4* tiles [[buffer(2)]],
    device float4* vel [[buffer(3)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = params[0].x, h = params[0].y;
    uint tw = (w + 15u) / 16u, th = (h + 15u) / 16u;
    if (gid.x >= tw || gid.y >= th) return;
    uint i = gid.y * tw + gid.x;
    uint t = w * h + i;
    bool few = as_type<uint>(pix[t].meta.x) != KILN_MARK;
    if (tiles[i].z * as_type<float>(params[1].w) > 32.0f) few = false; // the longer smear still has a tap every two pixels
    vel[t] = float4(few ? 1.0f : 0.0f, 0.0f, 0.0f, 0.0f);
    float crisp = as_type<uint>(pix[t].meta.y) != KILN_MARK ? 1.0f : 0.0f;
    pix[t].beauty_alpha = float4(few ? 1.0f : 0.0f, crisp, 0.0f, 0.0f);
    pix[t].meta = float4(0.0f);
}

// ── KERNEL 1B: Contact-Hardening Penumbra-Adaptive Edge-Stopping Shadow Denoiser (2-pass À-Trous) ──
// kiln patch k07: fast-mode alpha blending. With opts.x bit 3, kernel_realtime skips BLEND surfaces whose alpha is
// below 0.995; this pass walks up to four translucent layers in front of the opaque hit, shades each one (emission,
// direct lights with hard shadows, SH diffuse + prefiltered specular IBL) and composites them front to back over
// the denoised beauty (the "over" operator, as EEVEE blended materials do).
kernel void kernel_kiln_transparent(
    instance_acceleration_structure accel [[buffer(0)]],
    device const GpuVertex* verts [[buffer(1)]],
    device const uint* tri_indices [[buffer(2)]],
    device const uint* tri_mats [[buffer(3)]],
    device const GpuInstance* instances [[buffer(4)]],
    device const GpuMaterial* mats [[buffer(5)]],
    device const GpuTexDesc* tex_descs [[buffer(6)]],
    device const uchar* tex_pixels [[buffer(7)]],
    device const GpuLight* lights [[buffer(8)]],
    device const GpuEnvHeader* env_hdr [[buffer(9)]],
    device const float4* env_pix [[buffer(10)]],
    device const GpuFrameParams* fp_ptr [[buffer(11)]],
    device GpuPixelOut* out_buf [[buffer(12)]],
    device const uint4* shader_ops [[buffer(13)]],
    device const GpuKilnPrev* prev_inst [[buffer(14)]],
    device const float4* prev_pos [[buffer(15)]],
    device float4* vel [[buffer(16)]],
    device float4* hdr [[buffer(17)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuFrameParams fp = *fp_ptr;
    uint w = fp.dims_spp_bounces.x, h = fp.dims_spp_bounces.y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;
    if ((fp.opts.x & 2097152u) != 0u && out_buf[kiln_tile(gid, w, h)].beauty_alpha.x > 0.0f) return; // kiln patch k140
    // kiln patch k142: this ray is also the one of kernel_kiln_mb_velocity: write what that writes
    bool vel_too = (fp.opts.x & 262144u) != 0u;
    float3 ray_o;
    float3 ray_d = kiln_primary_ray(gid, fp, float2(0.5f, 0.5f), tex_pixels, ray_o);
    bool no_ray = all(ray_d == 0.0f); // kiln patch k93
    if (no_ray && !vel_too) return;

    float4 base = out_buf[idx].beauty_alpha;
    float t_solid = min(out_buf[idx].normal_depth.w, fp.cam_fwd_far.w), t_opaque = t_solid * 0.9999f;
    float t_min = fp.cam_pos_near.w;
    bool has_mask = (fp.opts.x & 2u) != 0u;
    uint n_lights = min(fp.flags_seed.y, 16u);
    float3 accum = float3(0.0f);
    float cone_spread = ((fp.opts.x & 16u) != 0u && fp.opts.z != 1u) ? 2.0f * fp.cam_up_hh.w / float(h) : 0.0f;
#ifdef KILN_MAT
    cone_spread = km_cone(fp, cone_spread);
#endif
    float sh_l2w = ((fp.opts.x & 32u) != 0u) ? 0.0f : 1.0f;
    // kiln patch k37: kernel_realtime's light jitter (same IGN, same shadow taps) for the blended layers.
    float frame_f = float(fp.flags_seed.w & 31u);
    // Light taps stratified over a final's samples: an R2 sequence in the sample index, rotated by a per-pixel IGN
    // offset that stays fixed between samples. Blended layers are composited after the shadow denoiser, so the
    // per-sample IGN taps of kernel_realtime left visible grain on blended surfaces at 24 samples.
    float2 l_px = float2(fract(52.9829189f * fract(0.06711056f * float(gid.x) + 0.00583715f * float(gid.y))),
                         fract(52.9829189f * fract(0.06711056f * float(gid.x + 17u) + 0.00583715f * float(gid.y + 31u))));
    float2 l_ign = fract(l_px + frame_f * float2(0.7548777f, 0.5698403f));
    uint sh_spp = clamp(uint(fp.aperture_scale.y + 0.5f), 1u, 16u);
    bool iso = (fp.opts.x & 128u) != 0u;
    bool deep = (fp.opts.x & 2048u) != 0u; // kiln patch k90: particles are sorted by depth, many layers deep
    if (deep) sh_spp = 1u;
    if ((fp.opts.x & 64u) != 0u) {
        // kiln patch k20: EEVEE draws BLENDED materials with Transparency Overlap (Blender's default) unsorted:
        // no depth write, objects back to front by origin depth, triangles in index order, each fragment "over"
        // the result. Keep the 4 drawn last of all the layers in front of the opaque hit (ascending draw order) and
        // composite them in draw order; with alpha ~1 the last-drawn fragment wins, as in EEVEE.
        KilnLayers top;
        top.n = 0u;
        top.first.t = (fp.opts.x & 65536u) != 0u ? 1e30f : -1.0f; // only a velocity that uses the kept hit asks for it
        // kiln patch k142: what blends is in the alpha groups, or a shadow catcher (k117; none with BLEND_ONLY). The camera's ray stops at
        // no layer here (but at one of an alpha above 1.5, which is left out), so a label right on a wall is told to lie over it: up to a
        // little behind the hit. k188: with particles only the last stretch before the hit is done like this, for such labels.
        uint seen = MASK_ALPHA_SHADOW | MASK_ALPHA_NOSHADOW | ((fp.opts.x & 524288u) != 0u ? 0u : MASK_OPAQUE_NOSHADOW);
        if (!no_ray) kiln_blend_layers(accel, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, ray_o, ray_d, deep ? max(t_min, t_opaque) : t_min, kiln_beyond(ray_o, t_solid), cone_spread, fp.cam_fwd_far.xyz, seen, top);
        if (top.n > 0u) {
            float3 c = base.xyz;
            float tr = 1.0f;
            for (uint q = 0u; q < top.n; ++q) {
                float3 col = kiln_shade_blend(top.hit[q], ray_o, ray_d, cone_spread, n_lights, has_mask, sh_l2w, l_ign, sh_spp, iso, accel, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, *env_hdr, env_pix, shader_ops);
                c = col * top.alpha[q] + c * (1.0f - top.alpha[q]);
                tr *= 1.0f - top.alpha[q];
            }
            base = float4(c, 1.0f - tr * (1.0f - base.w));
            out_buf[idx].beauty_alpha = base;
            if (deep) out_buf[idx].meta.x = 1.0f;
        }
        if (!deep) {
            // kiln patch k142: what kernel_kiln_mb_velocity sees first: one of the layers, or what lies behind them
            bool first = top.first.t >= 0.0f && top.first.t < 1e20f;
            if (first) out_buf[idx].meta.x = 1.0f;
            if (vel_too) {
                HitInfo hit;
                bool found = kiln_kept_hit(out_buf[idx], hit) || first;
                if (first) hit = top.first;
                vel[idx] = kiln_mb_motion(found, hit, ray_d, fp, verts, tri_indices, instances, prev_inst, prev_pos);
                hdr[idx] = base;
            }
            return;
        }
    }
    float trans = 1.0f;
    for (uint layer = 0u; layer < (deep ? 96u : 4u); ++layer) {
        if (t_min >= t_opaque) break;
        HitInfo hit;
        if (!hw_closest(accel, true, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, ray_o, ray_d, t_min, t_opaque, hit, false, MASK_ALL_VISIBLE, 1.004f, cone_spread, true)) break;
        GpuInstance inst = instances[hit.inst_id];
        GpuMaterial m = mats[resolve_mat_idx(inst, hit.prim_id, tri_mats)];
        if ((as_type<uint>(m.tex_ids_b.w) & 2048u) == 0u) break;
        float a = kiln_tri_alpha(m, inst, hit.prim_id, float2(hit.u, hit.v), verts, tri_indices, tex_descs, tex_pixels KM_PASS(hit.inst_id, tri_mats, ray_d));
        if (a >= 0.995f && !deep) break;
        if ((inst.meta.y & 256u) != 0u) { // kiln patch k90: soft where it meets a surface or the camera
            float fw = 0.35f * kiln_card_width(inst, hit.prim_id, verts, tri_indices);
            a *= smoothstep(0.0f, 1.0f, (t_opaque - hit.t) / max(fw, 1e-5f)) * smoothstep(0.0f, 1.0f, hit.t / max(fw, 1e-5f));
        }
        float3 col = kiln_shade_blend(hit, ray_o, ray_d, cone_spread, n_lights, has_mask, sh_l2w, l_ign, sh_spp, iso, accel, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, *env_hdr, env_pix, shader_ops);
        accum += col * (trans * a);
        trans *= 1.0f - a;
        if (trans < 0.004f) break;
        t_min = kiln_beyond(ray_o, hit.t);
    }
    if (trans >= 1.0f) return;
    out_buf[idx].meta.x = 1.0f; // kiln patch k142
    out_buf[idx].beauty_alpha = float4(accum + base.xyz * trans, 1.0f - trans * (1.0f - base.w));
}

kernel void kernel_shadow_denoise(
    constant GpuNeuralParams& u [[buffer(0)]],
    device GpuPixelOut* out_buf [[buffer(1)]],
    device const half4* shadow_in [[buffer(2)]],
    device half4* shadow_out [[buffer(3)]],
    device const half4* direct_unocc [[buffer(4)]],
    device const half4* shadow_raw [[buffer(5)]],
    device float4* history_hdr [[buffer(6)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = u.dims.x, h = u.dims.y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;

    uint step_sz = max(u.dims.z, 1u);
    bool resolve = (u.dims.w & 1u) != 0u;
    // kiln patch k140: bit 1: leave tiles without a soft shadow alone, bit 2: and the ones that skip this sample
    if ((u.dims.w & 6u) != 0u) {
        float2 need = out_buf[kiln_tile(gid, w, h)].beauty_alpha.xy;
        if (need.y > 0.0f || ((u.dims.w & 4u) != 0u && need.x > 0.0f)) {
            // kiln patch k142: such a tile has them from the last sample that every tile got
            bool there = (u.dims.w & 4u) != 0u && need.x > 0.0f && need.y > 0.0f;
            if (!resolve && !there) shadow_out[idx] = shadow_in[idx];
            return;
        }
    }

    if (resolve && direct_unocc[idx].w <= 0.0h) return; // kiln patch k142: no light there to correct
    half4 c_sh = shadow_in[idx];
    float4 nd_c = out_buf[idx].normal_depth;
    float z_c = nd_c.w;
    if (z_c >= 1e20f) {
        if (!resolve) shadow_out[idx] = c_sh;
        return;
    }

    float3 n_c = nd_c.xyz;
    uint oid_c = as_type<uint>(out_buf[idx].meta.y);
    float3 vis_c = float3(c_sh.xyz);
    float pen_c = float(c_sh.w);

    // Propagate physical penumbra radius from occluded neighbors into adjacent lit penumbra boundary
    // while keeping tight contact shadows (`pen_q -> 0`) razor-sharp!
    float pen_eff = pen_c;
    if (pen_eff < 0.25f) {
        for (int dy = -1; dy <= 1; ++dy) {
            int ny = clamp(int(gid.y) + dy * int(step_sz), 0, int(h) - 1);
            for (int dx = -1; dx <= 1; ++dx) {
                if (dx == 0 && dy == 0) continue;
                int nx = clamp(int(gid.x) + dx * int(step_sz), 0, int(w) - 1);
                uint q = uint(ny) * w + uint(nx);
                float4 nd_q = out_buf[q].normal_depth;
                if (nd_q.w >= 1e20f) continue;
                if (abs(nd_q.w - z_c) > max(0.025f * z_c, 0.01f)) continue;
                if (dot(n_c, nd_q.xyz) < 0.85f) continue;
                pen_eff = max(pen_eff, float(shadow_in[q].w));
            }
        }
    }

    float3 vis_out = vis_c;
    if (pen_eff >= 0.35f) {
        float inv_2sig2 = 1.0f / max(2.0f * pen_eff * pen_eff, 0.5f);
        float z_tol = max(0.02f * z_c, 0.005f);
        float3 acc = vis_c;
        float w_sum = 1.0f;
        for (int dy = -1; dy <= 1; ++dy) {
            int ny = clamp(int(gid.y) + dy * int(step_sz), 0, int(h) - 1);
            for (int dx = -1; dx <= 1; ++dx) {
                if (dx == 0 && dy == 0) continue;
                int nx = clamp(int(gid.x) + dx * int(step_sz), 0, int(w) - 1);
                uint q = uint(ny) * w + uint(nx);
                float4 nd_q = out_buf[q].normal_depth;
                if (nd_q.w >= 1e20f) continue;
                float dz = abs(nd_q.w - z_c) / z_tol;
                if (dz > 4.0f) continue;
                float nd = max(dot(n_c, nd_q.xyz), 0.0f);
                if (nd < 0.7f) continue;
                float d2 = float((dx * dx + dy * dy) * int(step_sz * step_sz));
                float w_s = exp(-d2 * inv_2sig2);
                float w_z = exp(-dz * dz);
                float w_n = pow(nd, 16.0f);
                float w_o = (as_type<uint>(out_buf[q].meta.y) == oid_c) ? 1.0f : 0.25f;
                float wt = w_s * w_z * w_n * w_o;
                acc += float3(shadow_in[q].xyz) * wt;
                w_sum += wt;
            }
        }
        vis_out = clamp(acc / max(w_sum, 1e-5f), 0.0f, 1.0f);
    }

    if (!resolve) {
        shadow_out[idx] = half4(half3(vis_out), half(pen_eff));
    } else {
        half4 du = direct_unocc[idx];
        float w_taa = float(du.w);
        if (w_taa > 0.0f) {
            float3 raw_vis = float3(shadow_raw[idx].xyz);
            float3 delta = float3(du.xyz) * (vis_out - raw_vis) * w_taa;
            float3 new_col = max(out_buf[idx].beauty_alpha.xyz + delta, float3(0.0f));
            out_buf[idx].beauty_alpha.xyz = new_col;
            if ((u.dims.w & 8u) == 0u) history_hdr[idx].xyz = new_col; // kiln patch k142: only of the last sample
        }
    }
}

// ── KERNEL 2: GPU Cycles-Lite Unbiased Path Tracer (2-Level HW-BVH + ZSobol + Power-CDF/RIS + Adaptive + Hero Dispersion) ──
kernel void kernel_pathtrace(
    instance_acceleration_structure accel [[buffer(0)]],
    device const GpuVertex* verts [[buffer(1)]],
    device const uint* tri_indices [[buffer(2)]],
    device const uint* tri_mats [[buffer(3)]],
    device const GpuInstance* instances [[buffer(4)]],
    device const GpuMaterial* mats [[buffer(5)]],
    device const GpuTexDesc* tex_descs [[buffer(6)]],
    device const uchar* tex_pixels [[buffer(7)]],
    device const GpuLight* lights [[buffer(8)]],
    device const GpuEnvHeader* env_hdr [[buffer(9)]],
    device const float4* env_pix [[buffer(10)]],
    device const float* env_row_cdf [[buffer(11)]],
    device const float* env_cond_cdf [[buffer(12)]],
    device const GpuFrameParams* fp_ptr [[buffer(13)]],
    device GpuPixelOut* out_buf [[buffer(14)]],
    device half4* rr_diff_out [[buffer(15)]],   // rgb = diff_irrad, a = spp
    device half4* rr_spec_out [[buffer(16)]],   // rgb = spec_irrad, a = hit_dist
    device half4* rr_diff_alb [[buffer(17)]],   // rgb = diff_albedo, a = valid (1/0)
    device half4* rr_spec_alb [[buffer(18)]],   // rgb = spec_albedo, a = bypass (1/0)
    device float4* rr_wpos [[buffer(19)]],      // xyz = world hit pos, w = emit_luma_flag
    device half4* rr_emit_out [[buffer(20)]],   // rgb = primary emission, a = 0
    device const uint4* shader_ops [[buffer(21)]],
    device const GpuDecal* decals [[buffer(22)]],
#ifdef KM_PAUSE
    device uint4* km_st [[buffer(23)]],
    device const uint4* km_ch [[buffer(24)]],
    device const uint* km_round [[buffer(25)]],
    device uint* km_left [[buffer(26)]],
    device uint4* km_sh [[buffer(27)]],
#endif
    uint2 gid [[thread_position_in_grid]]
) {
#ifdef KM_PAUSE
    // kiln patch m15: run 0 starts the pixels, every later run goes on with those that wait. Where graphs cut holes
    // (`km_cut`) every ray to a surface or a light waits as well, for kernel_kiln_mat_trace.
    uint km_slot = km_path_slot(gid), km_at = km_slot * KM_STATE;
    bool km_on = km_round[0] != 0u;
    uint4 km_0 = km_st[km_at];
    if (km_on && (km_0.x & KM_WAITS) == 0u) return;
    km_st[km_at] = uint4(0u);
    bool km_cut = km_round[1] != 0u;
    uint km_n = 0u; // light rays since the last stop
#define KM_FROM(on, start) (km_on ? (on) : (start))
#define KM_NEW && !km_back
#define KM_BACK || km_back
// Leave the path at bounce `at_bounce` with the hit (or the ray to trace) `way`, `prim`, `inst`, and stop.
#define KM_SAVE(why, at_bounce, way, prim, inst, seg) { \
    uint f = KM_WAITS | uint((why) == KM_FOR_GRAPH) | ((why) << 27u) | (pass << 1u) | (pass_limit << 6u) | (uint(sss_exit) << 11u) | (uint(last_delta) << 12u) | (uint(last_glossy) << 13u) \
        | (uint(first_is_spec) << 14u) | (uint(on_prim) << 15u) | (uint(term_next) << 16u) | (uint(sample_hit_surf) << 17u) \
        | (uint(saw_surface) << 18u) | (uint(probe_cache.valid) << 19u) | (uint(prim_valid > 0.5f) << 20u) | ((prim_bypass & 1u) << 21u) \
        | (min(kiln_skips, 31u) << 22u); \
    km_st[km_at] = uint4(f, (at_bounce) | (min(n_d, 127u) << 10u) | (min(n_g, 127u) << 17u) | (min(n_t, 127u) << 24u), s | (min(vol_n, 255u) << 24u), rng); \
    km_st[km_at + 1u] = uint4(path_seed, next_seed, prim, inst); \
    km_st[km_at + 2u] = km_bits(way); \
    km_st[km_at + 3u] = km_bits(float4(ray_o, kiln_min_pdf)); \
    km_st[km_at + 4u] = km_bits(float4(ray_d, min_r)); \
    km_st[km_at + 5u] = km_bits(float4(rad, alpha_acc)); \
    km_st[km_at + 6u] = km_bits(float4(s_diff, w_mean)); \
    km_st[km_at + 7u] = km_bits(float4(s_spec, w_m2)); \
    km_st[km_at + 8u] = km_bits(float4(thru, prim_z)); \
    km_st[km_at + 9u] = km_bits(float4(sum_rad, prim_r)); \
    km_st[km_at + 10u] = km_bits(float4(sum_diff, prim_cnt)); \
    km_st[km_at + 11u] = km_bits(float4(sum_spec, refl_dist_acc)); \
    km_st[km_at + 12u] = km_bits(float4(prim_alb, refl_dist_cnt)); \
    km_st[km_at + 13u] = uint4(km_bits(float4(prim_diff_a, 0.0f)).xyz, prim_oid); \
    km_st[km_at + 14u] = km_bits(float4(prim_spec_a, sh_hits_f)); \
    km_st[km_at + 15u] = km_bits(float4(prim_pos, sh_tests_f)); \
    km_st[km_at + 16u] = uint4(km_bits(float4(prim_n, 0.0f)).xyz, probe_cache.obj_id); \
    km_st[km_at + 17u] = km_bits(float4(probe_cache.pos, probe_cache.ray_convexity)); \
    km_st[km_at + 18u] = km_bits(float4(probe_cache.gn, probe_cache.concavity)); \
    km_st[km_at + 19u] = km_bits(float4(probe_cache.beveled_n, probe_cache.joint_prox)); \
    if (pass > 0u) { \
        km_st[km_at + 20u] = km_bits(float4(sample_rad, sample_alpha)); \
        km_st[km_at + 21u] = uint4(km_bits(float4(sample_diff, 0.0f)).xyz, last_sets); /* k104 */ \
        km_st[km_at + 22u] = km_bits(float4(sample_spec, ray_past)); /* k118 */ \
        km_st[km_at + 23u] = km_bits(float4(middle_rad, 0.0f)); \
        km_st[km_at + 24u] = km_bits(float4(middle_diff, 0.0f)); \
        km_st[km_at + 25u] = km_bits(float4(middle_spec, 0.0f)); \
    } else { \
        km_st[km_at + 21u] = uint4(0u, 0u, 0u, last_sets); \
        km_st[km_at + 22u] = km_bits(float4(0.0f, 0.0f, 0.0f, ray_past)); \
    } \
    if (KILN_PART(water)) km_st[km_at + 23u].w = (w_inst & 0xffffffu) | (uint(w_lit) << 24u) | (uint(w_seen) << 25u) | (uint(w_nee) << 26u); /* k110 */ \
    if (km_cut) km_sh[km_slot * KM_RAYS] = uint4(km_n, seg, 0u, 0u); \
    km_left[km_round[0]] = 1u; \
    return; \
    }
#else
#define KM_FROM(on, start) (start)
#define KM_NEW
#define KM_BACK
#endif
    GpuFrameParams fp = *fp_ptr;
    uint w = fp.dims_spp_bounces.x, h = fp.dims_spp_bounces.y;
    gid.y += fp.flags_seed.w; // first scanline of this path-tracing dispatch
    uint spp = max(fp.dims_spp_bounces.z, 1u);
    // kiln patch k80: motion blur. The scene is posed at many times across the shutter and every pose traces a slice of
    // the frame's samples into running means, so a blurred frame costs one frame's samples and one denoise. With more
    // poses than samples (R > 1) a pose traces one pixel of every R-pixel tile, in an order hashed per tile and sample:
    // each pixel then sees `spp` stratified times and neighbours see the ones between. (kiln patch k85: a still frame of
    // many samples comes in slices the same way when the built-in denoiser follows.)
    bool mb = fp.kiln_mb.w != 0u;
    uint s_beg = mb ? fp.kiln_mb.x : 0u;
    uint s_end = mb ? fp.kiln_mb.y : spp;
    if (mb && (fp.kiln_mb.z & 0xFFFFu) > 1u) {
        uint r = fp.kiln_mb.z & 0xFFFFu;
        uint lr = 0u;
        while ((1u << (lr + 1u)) <= r) lr += 1u;
        uint tx = 1u << ((lr + 1u) / 2u), ty = 1u << (lr / 2u);
        uint k = (fp.kiln_mb.z >> 16u) ^ (hash_u32(gid.x ^ (gid.y << 16u) ^ (fp.flags_seed.z + s_beg * 0x9e3779b9u)) & (r - 1u));
        gid = uint2(gid.x * tx + (k % tx), gid.y * ty + k / tx);
    }
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;

    // kiln patch k50: bits 0-9 the total bounce limit; bits 10-16 / 17-23 / 24-30 Cycles' kernel diffuse / glossy /
    // transmission limits (setting + 1, 0 = none; `CyclesSampling::packed_bounces`).
    uint max_b = fp.dims_spp_bounces.w & 1023u;
#ifdef KM_PAUSE
    max_b = min(max_b, 1022u); // a path that has ended is kept as max_b + 1 in 10 bits
#endif
    uint lim_d = (fp.dims_spp_bounces.w >> 10) & 127u;
    uint lim_g = (fp.dims_spp_bounces.w >> 17) & 127u;
    uint lim_t = (fp.dims_spp_bounces.w >> 24) & 127u;
    uint num_decals = fp.flags_seed.x;
    uint n_lights = fp.flags_seed.y;
    float pix_ign = fract(52.9829189f * fract(0.06711056f * float(gid.x) + 0.00583715f * float(gid.y)));
    bool has_mask = (fp.opts.x & 2u) != 0u;
    bool has_area_lights = (fp.opts.x & 4u) != 0u;
    // kiln patch k132: the picture of a room's soft light: its rays start as if they had left a surface that asked for the light of
    // the lamps already. They go through clear glass, find no lamp and no sun, and meet what is hidden from the camera only.
    uint eye = (fp.opts.x >> 22u) & 1u;
    // kiln patch k109: in fog most samples meet no light, and eight dark ones in a row look finished: beams came out dark
    float adaptive_thr = KILN_ALSO(fog, kiln_vol_on(*env_hdr)) ? 0.0f : fp.path_clamp.w;
    uint log2_spp = 0u;
    {
        uint t_spp = 1u;
        while (t_spp < spp && log2_spp < 12u) {
            t_spp <<= 1u;
            log2_spp += 1u;
        }
    }
    uint rng = (gid.x * 1973u ^ gid.y * 9277u ^ (fp.flags_seed.z * 26699u + 911u)) | 1u;
    if (s_beg > 0u) rng = hash_u32(rng + s_beg * 0x9e3779b9u) | 1u; // kiln patch k80
    uint pix_hash = hash_u32(gid.x ^ (gid.y << 16u) ^ fp.flags_seed.z);

    float3 sum_rad = float3(0.0f);
    float3 sum_diff = float3(0.0f);
    float3 sum_spec = float3(0.0f);
    float alpha_acc = 0.0f;
    float w_mean = 0.0f, w_m2 = 0.0f;
    bool saw_surface = false;
    uint samples_taken = 0u;

    float3 prim_alb = float3(1.0f);
    float3 prim_diff_a = float3(1.0f);
    float3 prim_spec_a = float3(0.04f);
    float3 prim_pos = float3(0.0f);
    float3 prim_n = float3(0.0f);
    float prim_z = 1e30f;
    float prim_r = 1.0f;
    float prim_valid = 0.0f;
    // kiln patch k85: samples whose first hit is the primary object. A pixel on an outline also sees what is behind it.
    float prim_cnt = 0.0f;
    // kiln patch k98: colour and normal of every sample's first hit (white and 0 where it finds nothing).
    bool aux_avg = KILN_ALSO(trial, (fp.opts.x & 16384u) != 0u);
    float3 sum_alb = float3(0.0f), sum_n = float3(0.0f);
    float aux_cnt = 0.0f;
    float refl_dist_acc = 0.0f;
    float refl_dist_cnt = 0.0f;
    uint prim_oid = 0u;
    uint prim_bypass = 0u;
    float sh_hits_f = 0.0f, sh_tests_f = 0.0f;

    uint n_bands = sizeof(path_spectrum) / sizeof(path_spectrum[0]);
    bool use_hero_cv = (spp >= 4u);
    GpuProbeCache probe_cache;
    probe_cache.valid = false;
    probe_cache.obj_id = 0u;
    probe_cache.pos = float3(0.0f);
    probe_cache.gn = float3(0.0f, 0.0f, 1.0f);
    probe_cache.beveled_n = float3(0.0f, 0.0f, 1.0f);
    probe_cache.ray_convexity = 0.0f;
    probe_cache.concavity = 0.0f;
    probe_cache.joint_prox = 0.0f;

    uint cam_inst = INVALID_PRIM; // kiln patch k112: a camera under water, all its paths start in there
    KilnWater cam_in = {float3(0.0f), float3(0.0f), 0.0f, 1.333f};
#ifdef KILN_RICH
    if (KILN_ALSO(water, (fp.opts.x & KILN_WATER) != 0u)) {
        cam_inst = kiln_water_above(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, fp.cam_pos_near.xyz);
        if (cam_inst != INVALID_PRIM) cam_in = kiln_water_in(cam_inst, tri_mats, instances, mats);
    }
#endif

#ifdef KM_PAUSE
    if (km_on) {
        float4 v = km_floats(km_st[km_at + 5u]);
        alpha_acc = v.w;
        w_mean = as_type<float>(km_st[km_at + 6u].w);
        w_m2 = as_type<float>(km_st[km_at + 7u].w);
        prim_z = as_type<float>(km_st[km_at + 8u].w);
        v = km_floats(km_st[km_at + 9u]); sum_rad = v.xyz; prim_r = v.w;
        v = km_floats(km_st[km_at + 10u]); sum_diff = v.xyz; prim_cnt = v.w;
        v = km_floats(km_st[km_at + 11u]); sum_spec = v.xyz; refl_dist_acc = v.w;
        v = km_floats(km_st[km_at + 12u]); prim_alb = v.xyz; refl_dist_cnt = v.w;
        uint4 i = km_st[km_at + 13u]; prim_diff_a = km_floats(i).xyz; prim_oid = i.w;
        v = km_floats(km_st[km_at + 14u]); prim_spec_a = v.xyz; sh_hits_f = v.w;
        v = km_floats(km_st[km_at + 15u]); prim_pos = v.xyz; sh_tests_f = v.w;
        i = km_st[km_at + 16u]; prim_n = km_floats(i).xyz; probe_cache.obj_id = i.w;
        v = km_floats(km_st[km_at + 17u]); probe_cache.pos = v.xyz; probe_cache.ray_convexity = v.w;
        v = km_floats(km_st[km_at + 18u]); probe_cache.gn = v.xyz; probe_cache.concavity = v.w;
        v = km_floats(km_st[km_at + 19u]); probe_cache.beveled_n = v.xyz; probe_cache.joint_prox = v.w;
        saw_surface = (km_0.x & (1u << 18u)) != 0u;
        probe_cache.valid = (km_0.x & (1u << 19u)) != 0u;
        prim_valid = (km_0.x & (1u << 20u)) != 0u ? 1.0f : 0.0f;
        prim_bypass = (km_0.x >> 21u) & 1u;
        samples_taken = (km_0.z & 0xffffffu) - s_beg;
    }
#endif
    for (uint s = KM_FROM(km_0.z & 0xffffffu, s_beg); s < s_end; ++s) {
        float2 u_pix = float2(0.5f);
        float2 u_lens = float2(0.0f);
        {
            // Owen-scrambled ZSobol for blue-noise pixel AA + lens bokeh (zero live registers inside bounce loop).
            ZSobolState zs = zsobol_init(gid.x, gid.y, s, log2_spp, fp.flags_seed.z);
            if (spp > 1u) u_pix = zsobol_next_2d(zs);
            u_lens = zsobol_lens_sample(zs, fp.lens.x > 0.0f);
        }
        float3 ray_o;
        float3 ray_d = kiln_primary_ray(gid, fp, u_pix, tex_pixels, ray_o);
        bool no_ray = all(ray_d == 0.0f); // kiln patch k93: black outside the lens
        if (no_ray) ray_d = fp.cam_fwd_far.xyz;
        if (fp.lens.x > 0.0f) {
            sample_lens(fp, u_lens, ray_o, ray_d);
        }
        float3 camera_origin = ray_o, camera_dir = ray_d;
        uint path_seed = rng, next_seed = rng;
        uint pass_limit = no_ray ? 0u : 1u;
        uint hero_band = 1u + ((s + pix_hash) % (n_bands - 1u));
        float3 sample_rad = 0.0f, sample_diff = 0.0f, sample_spec = 0.0f;
        float sample_alpha = 1.0f;
        bool sample_hit_surf = false;
        float3 middle_rad = 0, middle_diff = 0, middle_spec = 0;

#ifdef KM_PAUSE
        if (km_on) {
            uint4 i = km_st[km_at + 1u];
            path_seed = i.x; next_seed = i.y;
            pass_limit = (km_0.x >> 6u) & 31u;
            sample_hit_surf = (km_0.x & (1u << 17u)) != 0u;
            if (((km_0.x >> 1u) & 31u) != 0u) {
                float4 v = km_floats(km_st[km_at + 20u]);
                sample_rad = v.xyz; sample_alpha = v.w;
                sample_diff = km_floats(km_st[km_at + 21u]).xyz; sample_spec = km_floats(km_st[km_at + 22u]).xyz;
                middle_rad = km_floats(km_st[km_at + 23u]).xyz; middle_diff = km_floats(km_st[km_at + 24u]).xyz;
                middle_spec = km_floats(km_st[km_at + 25u]).xyz;
            }
        }
#endif
        // Control-variate hero-wavelength spectral dispersion (unbiased 2-pass for spp>=4, exact for dispersion=0/1e-8).
        for (uint pass = KM_FROM((km_0.x >> 1u) & 31u, 0u); pass < pass_limit; ++pass) {
            uint band = (pass == 0u) ? 0u : (use_hero_cv ? hero_band : pass);
            rng = path_seed;
            ray_o = camera_origin;
            ray_d = camera_dir;
            float t_min = fp.cam_pos_near.w;
            float t_max = fp.cam_fwd_far.w;

            float3 rad = float3(0.0f);
            float3 s_diff = float3(0.0f);
            float3 s_spec = float3(0.0f);
            float3 thru = float3(1.0f);
            float last_pdf = eye != 0u ? INV_PI : 1.0f;
            uint last_sets = eye != 0u ? KILN_PASSES : 0u; // kiln patch k104; bit 31: k118
            float ray_past = 0.0f; // kiln patch k118: how far along this ray the last surface is that let it pass; the ray keeps its start (k182)
            bool last_delta = eye == 0u;
            float kiln_min_pdf = 1e30f; // kiln patch k75: Cycles' min_ray_pdf (smallest BSDF / phase pdf on the path)
            bool last_glossy = false; // kiln patch k48: the last bounce was glossy reflection / transmission
            uint kiln_skips = 0u; // kiln patch k90: soft particles passed close to a surface; k101: unlit surfaces
            uint n_d = 0u, n_g = 0u, n_t = 0u; // kiln patch k50: diffuse / glossy / transmission bounces so far
            bool term_next = false;            // kiln patch k50: past a per-type limit, emission only from here
            uint vol_n = 0u;                   // kiln patch k86: how often the path scattered in fog
            bool sss_exit = false;             // kiln patch k83: the last event was a walk; `sss_hit` is where it came out
            HitInfo sss_hit;
            uint w_inst = cam_inst; // kiln patch k110: the path is in the water of this instance
            KilnWater w_in = cam_in;
            bool w_lit = false;     // it scattered there last: the lamps were asked then
            bool w_seen = false;    // a surface on it asked the lamps, through the water in the way
            bool w_nee = false;     // where it comes from in the water all lamps were asked: its ray does not count them again
            bool first_is_spec = false;
            bool on_prim = false; // k85
            float min_r = 0.0f;
            float s_alpha = 1.0f;

#ifdef KM_PAUSE
            if (km_on) {
                float4 v = km_floats(km_st[km_at + 3u]); ray_o = v.xyz; kiln_min_pdf = v.w;
                v = km_floats(km_st[km_at + 4u]); ray_d = v.xyz; min_r = v.w;
                last_pdf = as_type<float>(km_st[km_at + 2u].w);
                rad = km_floats(km_st[km_at + 5u]).xyz;
                s_diff = km_floats(km_st[km_at + 6u]).xyz;
                s_spec = km_floats(km_st[km_at + 7u]).xyz;
                thru = km_floats(km_st[km_at + 8u]).xyz;
                rng = km_0.w;
                n_d = (km_0.y >> 10u) & 127u; n_g = (km_0.y >> 17u) & 127u; n_t = (km_0.y >> 24u) & 127u;
                sss_exit = (km_0.x & (1u << 11u)) != 0u;
                last_delta = (km_0.x & (1u << 12u)) != 0u;
                last_glossy = (km_0.x & (1u << 13u)) != 0u;
                last_sets = km_st[km_at + 21u].w; // k104
                ray_past = as_type<float>(km_st[km_at + 22u].w); // k118
                first_is_spec = (km_0.x & (1u << 14u)) != 0u;
                on_prim = (km_0.x & (1u << 15u)) != 0u;
                term_next = (km_0.x & (1u << 16u)) != 0u;
                kiln_skips = (km_0.x >> 22u) & 31u;
                vol_n = km_0.z >> 24u;
                if (KILN_PART(water)) { // k110
                    uint i = km_st[km_at + 23u].w;
                    w_inst = (i & 0xffffffu) == 0xffffffu ? INVALID_PRIM : (i & 0xffffffu);
                    w_lit = (i & (1u << 24u)) != 0u;
                    w_seen = (i & (1u << 25u)) != 0u;
                    w_nee = (i & (1u << 26u)) != 0u;
                    if (w_inst != INVALID_PRIM) w_in = kiln_water_in(w_inst, tri_mats, instances, mats);
                }
            }
#endif
            uint kiln_last = (fp.path_clamp.z != 0.0f) ? max_b + 1u : max_b; // kiln patch k50: as past a per-type limit, the last ray still finds emission and the world
            for (uint bounce = KM_FROM(km_0.y & 1023u, eye); bounce <= kiln_last; ++bounce) {
                uint ray_mask = (bounce == 0u) ? MASK_ALL_VISIBLE : MASK_ALL_BOUNCE;
                HitInfo hit;
                bool mesh_hit = sss_exit;
                if (sss_exit) hit = sss_hit;
#ifdef KM_PAUSE
                bool km_back = km_on && ((km_0.x >> 27u) & 3u) == KM_FOR_GRAPH;
                bool km_ray = km_on && !km_back; // the ray's answer is here, and the graph's where it ends
                bool km_have = km_on, km_met = (km_0.x & KM_HIT) != 0u;
                uint km_seg = 0u;
                if (km_on) {
                    km_on = false;
                    uint4 i = km_st[km_at + 1u];
                    float4 v = km_floats(km_st[km_at + 2u]);
                    hit.t = v.x; hit.u = v.y; hit.v = v.z; hit.prim_id = i.z; hit.inst_id = i.w;
                    mesh_hit = true;
                    if (km_ray) {
                        km_seg = km_sh[km_slot * KM_RAYS].y;
                        t_min = (ray_past > 0.0f) ? kiln_beyond(ray_o, ray_past) : (bounce == 0u) ? fp.cam_pos_near.w : 1e-4f;
                        t_max = (bounce == 0u) ? fp.cam_fwd_far.w : 1e6f;
                    }
                }
#define KM_SEG km_seg
#else
#define KM_SEG 0u
#endif
                for (uint cseg = (sss_exit KM_BACK) ? 6u : KM_SEG; cseg < 6u; ++cseg) {
                    // kiln patch k07: stochastic BLEND coverage (converges to alpha blending over spp). Camera rays
                    // use a per-pixel golden-ratio sequence over the samples (stratified), later bounces a hash.
                    float bxi = (bounce == 0u)
                        ? float(((s & 4095u) << 12u) | uint(kiln_hash01(pix_hash ^ hash_u32((s >> 4u) * 64u + cseg + 57u)) * 4096.0f)) * (1.0f / 16777216.0f)
                        : kiln_hash01(pix_hash ^ hash_u32(s * 64u + bounce * 8u + cseg));
#ifdef KM_PAUSE
                    if (km_ray) {
                        km_ray = false;
                        mesh_hit = km_met;
                    } else if (km_cut) {
                        KM_SAVE(KM_FOR_RAY, bounce, float4(t_min, t_max, bxi, last_pdf), 0u, 0u, cseg)
                    } else
#endif
                    mesh_hit = hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, ray_o, ray_d, t_min, t_max, hit, false, ray_mask, bxi, 0.0f, bounce == 0u);
                    if (!mesh_hit) break;
                    GpuInstance c_inst = instances[hit.inst_id];
                    uint c_mid = resolve_mat_idx(c_inst, hit.prim_id, tri_mats);
                    GpuMaterial c_mat = mats[c_mid];
                    float3 c_ax = c_mat.det7.xyz;
                    if (KILN_SURE(hologram, dot(c_ax, c_ax) <= 0.25f)) break;
                    // Volume-Bragg collimated holographic optical element: emit inside eyebox, pass straight through.
                    float3 hit_p = ray_o + ray_d * hit.t;
                    float cos_a = dot(-ray_d, c_ax);
                    float eye_cos = c_mat.det7.w;
                    if (cos_a > eye_cos) {
                        float edge = clamp((cos_a - eye_cos) / max(1.0f - eye_cos, 1e-4f), 0.0f, 1.0f);
                        float gain = edge * edge * (3.0f - 2.0f * edge);
                        gain *= eval_laser_speckle_gain_gpu(hit_p, c_mat.det8.x, c_mat.det8.y);
                        float3 em_c = clamp_met(thru * c_mat.emit_coat_fuzz_r.xyz * gain, bounce, fp.path_clamp);
                        rad += em_c;
                        if (bounce == 0u && max(max(em_c.x, em_c.y), em_c.z) > 1e-4f) {
                            prim_bypass = 1u;
                        } else if (bounce > 0u) {
                            if (first_is_spec) s_spec += em_c; else s_diff += em_c;
                        }
                    }
                    ray_past = hit.t;
                    t_min = kiln_beyond(ray_o, hit.t);
                    mesh_hit = false;
                }
                float t_best = mesh_hit ? hit.t : t_max;
                float t_ends = mesh_hit ? kiln_beyond(ray_o, hit.t) : t_max; // kiln patch k188: a lamp set in a ceiling lies before it, as for light rays
                float3 seg_o = ray_o + ray_d * ray_past; // splats, fog and clouds before this place are counted already
#ifdef KILN_RICH
                // kiln patch k120: the splats between the camera and what this sample hits
                if (bounce == 0u && !sss_exit && kiln_splats_on(*env_hdr) KM_NEW) {
                    float3 ahead = fp.cam_fwd_far.xyz;
                    float zo = dot(seg_o - fp.cam_pos_near.xyz, ahead);
                    KilnSplats g = kiln_splats(*env_hdr, env_pix, float2(gid) + u_pix - fp.shift_jit.zw,
                                               ray_past > 0.0f ? zo : -1e30f, mesh_hit ? zo + dot(ray_d, ahead) * (t_best - ray_past) : 1e30f);
                    rad += thru * g.rgb;
                    thru *= g.tr;
                    if (aux_avg && pass == 0u) { // colour for the denoiser; a surface behind adds its share below
                        sum_alb += clamp(g.rgb, 0.0f, 1.0f) + ((mesh_hit && g.tr > 0.004f) ? 0.0f : g.tr);
                        if (!(mesh_hit && g.tr > 0.004f)) aux_cnt += 1.0f;
                    }
                    if (g.tr <= 0.004f) {
                        if (pass == 0u) sample_hit_surf = true;
                        break;
                    }
                }
#endif
                // kiln patch k115: the last ray of a path in fog only looks for what glows (lights and sky are counted there)
                bool fog_last = KILN_ALSO(fog, vol_n > uint(env_hdr->vol_more.z + 0.5f));
                bool area_hit = false, lamps = has_area_lights && !sss_exit && !fog_last KM_NEW;
                float3 area_emission = float3(0.0f);
                if (KILN_PART(water)) lamps = lamps && !w_nee; // kiln patch k110
                if (lamps && bounce == 0u) {
                    float t_lamp = t_ends;
                    area_hit = intersect_area_lights(lights, n_lights, ray_o, ray_d, t_min, t_lamp, area_emission, tex_descs, tex_pixels);
                    if (area_hit) t_best = min(t_best, t_lamp);
                }

#ifdef KILN_RICH
                // kiln patch k110: the way through water. Free flight with the colours' own rates (one is picked by what the
                // path still carries, all are weighed), light sampling through the surface, then on in a new direction.
                if (KILN_ALSO(water, w_inst != INVALID_PRIM && !sss_exit KM_NEW)) {
                    // a path that slipped out past the edge of a hole is not in the water any more (down there is no bottom: it fades)
                    if ((t_best > 1e5f && ray_d.z > 0.0f) || (mesh_hit && hit.inst_id == w_inst && dot(kiln_hit_geom_n(hit, verts, tri_indices, instances), ray_d) < 0.0f)) w_inst = INVALID_PRIM;
                }
                if (KILN_ALSO(water, w_inst != INVALID_PRIM && !sss_exit KM_NEW)) {
                    float3 w_t = max(w_in.lost + w_in.spread, float3(1e-5f));
                    float3 cw = max(thru, float3(0.0f));
                    float cs = cw.x + cw.y + cw.z;
                    cw = (cs > 1e-20f) ? cw / cs : float3(1.0f / 3.0f);
                    float uc = rng_f32(rng);
                    float st = (uc < cw.x) ? w_t.x : ((uc < cw.x + cw.y) ? w_t.y : w_t.z);
                    float t_w = -log(max(1.0f - rng_f32(rng), 1e-12f)) / st;
                    float way_w = t_best - ray_past; // up to there the water is counted already (k182)
                    float t_seg = min(t_w, min(way_w, 1e5f));
                    float3 tr_w = exp(-w_t * t_seg);
                    if (t_w >= way_w) {
                        thru *= tr_w / max(dot(cw, tr_w), 1e-20f);
                    } else {
                        thru *= w_in.spread * tr_w / max(dot(cw, w_t * tr_w), 1e-20f);
                        float3 p_w = ray_o + ray_d * (ray_past + t_seg);
                        if (n_lights > 0u) {
                            uint li = pick_light_cdf(lights, n_lights, rng_f32(rng));
                            float3 wi_w, lrad_w, din_w = ray_d;
                            float ldist_w, lpdf_w;
                            bool d_w;
                            if (sample_gpu_light(lights[li], KILN_PASSES, p_w, rng_f32_2(rng), wi_w, ldist_w, lrad_w, lpdf_w, d_w, tex_descs, tex_pixels)) {
                                float3 tr_l = kiln_water_light(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels,
                                                               w_inst, p_w, wi_w, ldist_w, w_t, w_in.ior, false, din_w);
                                tr_l *= kiln_cloud_shade(lights[li], p_w, wi_w, *env_hdr, env_pix); // k125
                                if (KILN_ALSO(fog, kiln_vol_on(*env_hdr))) tr_l *= kiln_vol_tr(p_w, wi_w, ldist_w, *env_hdr, env_pix, rng);
                                float3 c = thru * lrad_w * tr_l * (vol_eval_hg(dot(ray_d, din_w), w_in.g) / max(lpdf_w * lights[li].cdf_info.x, 1e-6f));
                                c = clamp_path(c, bounce, fp.path_clamp);
                                rad += c;
                                if (first_is_spec) s_spec += c; else s_diff += c;
                            }
                        }
                        if (bounce >= max_b) break;
                        float mt = max(max(thru.x, thru.y), thru.z);
                        float live = clamp(mt * 1.5f, 0.05f, 1.0f);
                        if (rng_f32(rng) > live) break;
                        thru /= live;
                        float3 was = ray_d;
                        ray_d = vol_sample_hg(was, w_in.g, rng_f32_2(rng));
                        ray_o = p_w;
                        t_min = 0.0f;
                        t_max = 1e6f;
                        last_delta = false;
                        last_glossy = false;
                        last_pdf = max(vol_eval_hg(dot(was, ray_d), w_in.g), 1e-5f);
                        kiln_min_pdf = min(kiln_min_pdf, last_pdf);
                        w_lit = true;
                        w_nee = true;
                        ray_past = 0.0f;
                        last_sets = KILN_PASSES;
                        continue;
                    }
                }
#endif
                // Physically based participating media:
                // - Bounce 0 (camera ray): variance-reduced transmittance split (deterministic T on surface +
                //   truncated-CDF single-scattering NEE weighted by 1 - T on every sample, keeping MetalRR G-buffer 100% intact).
                // - Bounce >= 1: full free-flight volumetric multi-scattering with Henyey-Greenstein phase sampling.
                bool in_air = KILN_SURE(water, w_inst == INVALID_PRIM); // kiln patch k112: no fog in water
                if (in_air && fog_last KM_NEW) thru *= kiln_vol_tr(seg_o, ray_d, t_best - ray_past, *env_hdr, env_pix, rng);
                bool in_fog = KILN_ALSO(fog, kiln_vol_on(*env_hdr)) && in_air && !sss_exit && !fog_last KM_NEW, scat = false; // kiln patch k86
                if (in_fog && bounce == 0u && mesh_hit) { // kiln patch k133: not before a picture that holds its fog
                    in_fog = (as_type<uint>(mats[resolve_mat_idx(instances[hit.inst_id], hit.prim_id, tri_mats)].tex_ids_b.w) & 1048576u) == 0u;
                }
                float tr_seg = 1.0f;
                KilnVolEvent ev;
                if (in_fog) {
                    scat = (bounce == 0u) ? kiln_vol_camera(seg_o, ray_d, t_best - ray_past, *env_hdr, env_pix, rng, ev, tr_seg)
                                          : kiln_vol_event(seg_o, ray_d, t_best - ray_past, *env_hdr, env_pix, rng, ev);
                    if (scat) ev.t += ray_past;
                }
                if (lamps && bounce > eye) { // up to where the ray ends or turns
                    float3 c = kiln_lamps_on_ray(lights, n_lights, ray_o, ray_d, t_min, scat ? ev.t : t_ends, last_delta, last_pdf, last_sets, tex_descs, tex_pixels);
                    c = clamp_met(thru * c, bounce, fp.path_clamp);
                    rad += c;
                    if (first_is_spec) s_spec += c; else s_diff += c;
                }
                if (in_fog) {
                    bool go_on = false;
                    if (scat) {
                        float3 v_thru = thru * ev.w;
                        // kiln patch s03: its lamps did it. Only sharp reflections see the flames themselves; on a rough
                        // surface the lamps light the glossy part too.
                        if (ev.lamp && bounce > 0u && !last_delta && (!last_glossy || min_r > 0.2f)) ev.emit = float3(0.0f);
                        float3 v_col = clamp_met(v_thru * ev.emit, bounce, fp.path_clamp);
                        v_thru *= ev.albedo;
                        bool more = vol_n < uint(env_hdr->vol_more.z + 0.5f) && bounce < max_b;
                        v_col += kiln_vol_light(ev, ray_o + ray_d * ev.t, ray_d, v_thru, more, (bounce >= 2u) ? (fp.opts.x & ~1u) : fp.opts.x, fp.path_clamp, bounce,
                                                accel, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, n_lights, *env_hdr,
                                                env_pix, env_row_cdf, env_cond_cdf, rng
#ifdef KM_PAUSE
                                                , km_sh, km_slot, km_n, km_cut, (bounce > 0u && first_is_spec) ? 2u : 1u
#endif
                                                );
                        rad += v_col;
                        if (bounce > 0u && first_is_spec) s_spec += v_col; else s_diff += v_col;
                        bool glows = env_hdr->glow_info.x > 0.5f && bounce < max_b;
                        go_on = more || glows;
                        if (bounce == 0u && go_on) { // on into the fog, or to the surface behind it
                            float q = clamp(ev.w / (ev.w + tr_seg), 0.1f, 0.9f), n_s = float(s_end - s_beg);
                            if (s == s_beg && n_s > 1.5f) { // this one always sees the surface, for the denoiser's pictures
                                go_on = false;
                            } else {
                                go_on = rng_f32(rng) < q;
                                v_thru *= ((n_s > 1.5f) ? n_s / (n_s - 1.0f) : 1.0f) / q; // the others go for it
                                thru /= 1.0f - q;
                            }
                        }
                        if (bounce > 0u && !go_on) break;
                        if (go_on) {
                            if (bounce == 0u) first_is_spec = false;
                            thru = v_thru;
                            vol_n += 1u;
                            float3 old_d = ray_d;
                            ray_o = ray_o + old_d * ev.t;
                            uint aim = 99u;
                            if (glows && rng_f32(rng) < (more ? 0.5f : 0.875f)) ray_d = kiln_glow_dir(ray_o, *env_hdr, rng, aim);
                            else ray_d = vol_sample_hg(old_d, ev.g, rng_f32_2(rng));
                            t_min = 1e-4f;
                            ray_past = 0.0f;
                            last_delta = false;
                            last_glossy = false;
                            float phase = vol_eval_hg(dot(old_d, ray_d), ev.g);
                            last_pdf = max(phase, 1e-5f);
                            kiln_min_pdf = min(kiln_min_pdf, last_pdf); // kiln patch k75
                            // before the weight of an aimed ray: it is small for a small bulb, and a survivor of the draw
                            // below would come out so bright that `path_clamp` cuts it
                            float max_thru = max(max(thru.x, thru.y), thru.z);
                            if (glows) {
                                last_pdf = max(kiln_vol_dir_pdf(ray_o, ray_d, phase, more, aim, *env_hdr), 1e-5f);
                                thru *= phase / last_pdf;
                            }
                            last_sets = KILN_PASSES;
                            if (bounce >= 2u || max_thru < 0.95f) {
                                float p_surv = clamp(max_thru, 0.05f, 0.95f);
                                if (rng_f32(rng) > p_surv) break;
                                thru *= (1.0f / p_surv);
                            }
                            continue;
                        }
                    }
                    if (bounce == 0u) thru *= tr_seg;
                }
#ifdef KILN_RICH
                // kiln patch k125: clouds before a surface
                if (bounce == 0u && mesh_hit && kiln_clouds_on(*env_hdr) && max(seg_o.z, ray_o.z + ray_d.z * hit.t) > env_hdr->cloud.y KM_NEW) {
                    KilnCloud c = kiln_clouds(seg_o, ray_d, hit.t - ray_past, 24u, rng_f32(rng), *env_hdr, env_pix);
                    rad += thru * c.rgb;
                    thru *= c.tr;
                }
#endif

                if (fog_last && !mesh_hit) break;
                if (area_hit) { // the camera sees a lamp
                    float3 c = clamp_met(thru * area_emission, bounce, fp.path_clamp);
                    rad += c;
                    if (first_is_spec) s_spec += c; else s_diff += c;
                    break;
                }
                // kiln patch k117: holdouts and shadow catchers
                uint matte = KILN_ALSO(matte, mesh_hit && bounce == 0u KM_NEW) ? kiln_matte(hit, tri_mats, instances) : 0u;
                if (matte != 0u) {
                    float keep = 1.0f;
                    if (matte >= 2u) {
                        float3 c_n;
                        resolve_hit_oid_and_normal(hit, verts, tri_indices, tri_mats, instances, c_n);
                        if (dot(c_n, ray_d) > 0.0f) c_n = -c_n;
                        // one of four directions of the world by the light from there: two from its table, if it has one
                        float3 c_t, c_b, sky_d = c_n;
                        make_onb(c_n, c_t, c_b);
                        bool table = as_type<float>(env_hdr->dims.z) > 1e-6f;
                        float w_sum = 0.0f;
                        for (uint i = 0u; i < 4u; ++i) {
                            float3 d, er;
                            float pd = 0.0f;
                            if (table && i >= 2u) {
                                sample_env(rng_f32_2(rng), *env_hdr, env_pix, env_row_cdf, env_cond_cdf, d, er, pd);
                            } else {
                                float2 u = rng_f32_2(rng);
                                float r = sqrt(u.x), phi = TAU * u.y;
                                d = normalize(c_t * (r * cos(phi)) + c_b * (r * sin(phi)) + c_n * sqrt(max(1.0f - u.x, 0.0f)));
                                er = eval_env_dir(d, *env_hdr, env_pix);
                                if (table) pd = env_pdf_dir(d, *env_hdr, env_pix);
                            }
                            float nd = max(dot(d, c_n), 0.0f);
                            float w = luma(er) * nd / max(table ? 0.5f * (pd + nd * INV_PI) : nd * INV_PI, 1e-6f);
                            w_sum += w;
                            if (w > 0.0f && rng_f32(rng) * w_sum <= w) sky_d = d;
                        }
                        float sky = luma(eval_env_sh(c_n, *env_hdr, 0.0f, KILN_WHOLE_SKY));
                        keep = kiln_catch_in(ray_o + ray_d * hit.t, c_n, sky, sky_d, 1u, fp.opts.x, accel, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, lights, n_lights, *env_hdr, rng);
                    }
                    if (fp.opts.y != 0u) s_alpha = 1.0f - thru.x * keep;
                    else if (matte >= 2u) rad += thru * eval_env_bg(ray_d, *env_hdr, env_pix) * keep;
                    break;
                }
                if (!mesh_hit) {
                    if (bounce == 0u && fp.opts.y != 0u) { // kiln patch k116: no world behind the objects; fog covers a part
                        s_alpha = 1.0f - thru.x;
                        break;
                    }
                    float3 disc = (bounce == 0u) ? kiln_sun_disc(ray_d, lights, *env_hdr) : float3(0.0f); // kiln patch k128
                    float3 er = (bounce == 0u)
                        ? eval_env_bg(ray_d, *env_hdr, env_pix) + disc
                        : eval_env_dir(ray_d, *env_hdr, env_pix);
                    // kiln patch k132: the sun of a sky photo is a lamp in `fast` (k19), so the room's picture shows it as dim as
                    // the light of the world does
                    float sun_from = env_hdr->sh_l2[0].w, top = max(max(er.x, er.y), er.z);
                    if (eye != 0u && bounce == eye && sun_from > 0.0f && top > sun_from) er *= sun_from / top;
#ifdef KILN_RICH
                    if (bounce == 0u && kiln_clouds_on(*env_hdr)) er = kiln_cloudy_sky(seg_o, ray_d, disc, 32u, rng_f32(rng), *env_hdr, env_pix); // kiln patch k125
#endif
                    // kiln patch k48: glossy rays escape into the world's reflect sky (Cycles Is Glossy Ray; light
                    // sampling keeps the plain colour, as Cycles' PATH_RAY_EMISSION evaluation does).
                    if (bounce > 0u && last_glossy && as_type<float>(env_hdr->_pad.z) > 0.0f) {
                        er = kiln_reflect_sky(ray_d, as_type<float>(env_hdr->_pad.z));
                    }
                    float env_tw = as_type<float>(env_hdr->dims.z);
                    float3 c = (bounce == eye || last_delta || env_tw <= 1e-6f)
                        ? (thru * er)
                        : (thru * er * power_heuristic(last_pdf, env_pdf_dir(ray_d, *env_hdr, env_pix)));
                    c = clamp_met(c, bounce, fp.path_clamp);
                    rad += c;
                    if (bounce > 0u) {
                        if (first_is_spec) s_spec += c; else s_diff += c;
                    }
                    break;
                }

#ifdef KILN_PARTICLES
                // kiln patch k90: soft particles fade where they meet a surface: the closer it is behind, the more rays pass.
                uint kiln_pm = instances[hit.inst_id].meta.y;
                if (KILN_ALSO(particles, (kiln_pm & 256u) != 0u && kiln_skips < 16u KM_NEW)) {
                    float fw = 0.35f * kiln_card_width(instances[hit.inst_id], hit.prim_id, verts, tri_indices);
                    float3 at = ray_o + ray_d * hit.t; // from the card: the next one fades by its distance to this one (k90)
                    HitInfo behind;
                    if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, at, ray_d, 1e-4f, fw, behind)
                        && (instances[behind.inst_id].meta.y & 256u) == 0u
                        && rng_f32(rng) > smoothstep(0.0f, 1.0f, behind.t / max(fw, 1e-5f))) {
                        ray_past = hit.t;
                        t_min = kiln_beyond(ray_o, hit.t);
                        kiln_skips += 1u;
                        bounce -= 1u; // the loop adds it back
                        continue;
                    }
                }
#endif
                if (pass == 0u && bounce == 0u) sample_hit_surf = true;
#ifdef KM_PAUSE
                KmChan km_c = km_no_chan();
                if (km_have) {
                    uint c = km_slot * KM_CHAN;
                    km_c.a = km_floats(km_ch[c]); km_c.b = km_floats(km_ch[c + 1u]); km_c.c = km_floats(km_ch[c + 2u]);
                    km_c.d = km_floats(km_ch[c + 3u]); km_c.e = km_floats(km_ch[c + 4u]); km_c.f = km_floats(km_ch[c + 5u]);
                } else if (mats[resolve_mat_idx(instances[hit.inst_id], hit.prim_id, tri_mats)].shader_range.y >= 0x80000000u) {
                    KM_SAVE(KM_FOR_GRAPH, bounce, float4(hit.t, hit.u, hit.v, last_pdf), hit.prim_id, hit.inst_id, 0u)
                }
                Surface sp = resolve_surface_ch(km_c, hit, ray_o, ray_d, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, shader_ops, bounce
#else
                Surface sp = resolve_surface(hit, ray_o, ray_d, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, shader_ops, bounce
#endif
#ifdef KILN_MAT
                    , km_cone(fp, 0.0f)
#endif
                );
                // kiln patch k65: toon ramp texture of the hit material (det8.w = id + 1; 0 = none), as k14 in fast.
                uint toon_bits = as_type<uint>(mats[resolve_mat_idx(instances[hit.inst_id], hit.prim_id, tri_mats)].det8.w);
                int toon_tex = int(toon_bits & 0xFFFFu) - 1; // kiln patch k66: low 16 bits; rim in bits 16..23
                bool from_sss = sss_exit;
                if (sss_exit) { // kiln patch k83: a white diffuse at the exit point (subsurface_shader_data_setup)
                    sss_exit = false;
                    toon_tex = -1;
                    sp.base_color = float3(1.0f);
                    sp.metalness = 0.0f;
                    sp.spec_w = 0.0f;
                    sp.coat_w = 0.0f;
                    sp.fuzz_w = 0.0f;
#ifdef KILN_RICH
                    sp.film.x = 0.0f; // k223
                    sp.matte_r = 0.0f;
#endif
                    sp.trans_w = 0.0f;
                    sp.transl_w = 0.0f;
                    sp.sss_w = 0.0f;
                    sp.dispersion = 0.0f;
                    sp.emission = float3(0.0f);
                    sp.baked_ao = 1.0f;
                    sp.micro_ao = 1.0f;
                    sp.material_flags = 0u;
                }
                if (n_d > 0u) sp.sss_w = 0.0f;
#ifdef KILN_RICH
                // kiln patch k110: foam is a layer of bubbles: white, rough, and it lets a part of the light through.
                float water_foam = KILN_ALSO(water, sp.water) ? sp.foam : -1.0f;
                if (KILN_ALSO(water, sp.foam > 0.0f) && rng_f32(rng) < sp.foam) kiln_foam_look(sp);
#endif
                if (!KILN_PART(detail) && bounce <= 1u && !from_sss) kiln_align(sp, ray_d);
                if (KILN_ALSO(detail, bounce <= 1u && !from_sss)) {
                    GpuInstance s_inst = instances[hit.inst_id];
                    GpuMaterial s_mat = mats[resolve_mat_idx(s_inst, hit.prim_id, tri_mats)];
                    float px_fp = 0.0f;
                    if (bounce == 0u) {
                        px_fp = (fp.opts.z == 1u)
                            ? (as_type<float>(fp.opts.w) / max(float(w), 1.0f))
                            : ((2.0f * hit.t * fp.cam_up_hh.w) / max(float(h), 1.0f));
                    }
                    apply_surface_detail_and_decals(
                        sp, s_mat, ray_d, bounce, px_fp, probe_cache,
                        accel, has_mask, verts, tri_indices, tri_mats, instances, mats,
                        tex_descs, tex_pixels, decals, num_decals
                    );
                }
                // kiln patch k75: Cycles' Bevel node (Kiln `mat bevel=`): camera rays, and paths whose bounces all had a
                // BSDF pdf of at least 8 (Cycles skips it after blurry bounces: min_ray_pdf < 8). The node's normal input
                // (a normal map) keeps its detail: N_map + (bevel - N), as svm_node_bevel.
                if (bounce > 0u && !last_delta) kiln_min_pdf = min(kiln_min_pdf, last_pdf);
#ifdef KILN_RICH
                if (KILN_ALSO(hair, sp.hair > 0.0f)) sp.hair_b = 0.5f * sqrt(max(1.0f - kiln_min_pdf, 0.0f)); // kiln patch k87: Cycles' filter glossy (1.0)
#endif
                float kiln_bev = mats[resolve_mat_idx(instances[hit.inst_id], hit.prim_id, tri_mats)].det0.x;
                if (KILN_ALSO(bevel, kiln_bev < 0.0f && kiln_min_pdf >= 8.0f && !from_sss)) {
                    float3 n_sm;
                    resolve_hit_oid_and_normal(hit, verts, tri_indices, tri_mats, instances, n_sm);
                    if (!sp.front) n_sm = -n_sm;
                    float3 bn = kiln_cycles_bevel(sp.pos, sp.geom_n, n_sm, !sp.front, sp.obj_id, -kiln_bev, rng,
                        accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels);
                    kiln_turn_normal(sp, n_sm, bn);
                }
                if (!from_sss) kiln_round_edges(sp, hit, normalize(-ray_d), 0.0f, false, as_type<uint>(env_hdr->glow_info.z), verts, tri_indices, tri_mats, instances, mats); // k119
                if (!sp.front && sp.transmission_depth > 1e-4f && sp.trans_w > 0.01f && !KILN_ALSO(water, sp.water)) { // k110: water took its share on the way
                    // k182: a ray that went on through the front face has its start before the glass
                    float inside = ((sp.material_flags & 524288u) != 0u && (last_sets & KILN_PASSES) != 0u) ? hit.t - ray_past : hit.t;
                    thru *= pow(clamp(sp.trans_col, 0.01f, 1.0f), float3(inside / sp.transmission_depth));
                }
                if (sp.dispersion > 0.0f && sp.trans_w > 0.0f) {
                    pass_limit = use_hero_cv ? 2u : n_bands;
                    float offset = path_spectrum[band].x;
                    sp.ior = max(1.0f, sp.ior + (sp.ior - 1.0f) * sp.dispersion * offset);
                }
                if (bounce > 0u && min_r > sp.roughness) sp.roughness = min_r;
                float3 wo = normalize(-ray_d);
                // kiln patch k58: Cycles' glass closure uses the corrected normal (Bump Map Correction, on by default).
                if (sp.trans_w > 1e-4f) sp.n = kiln_valid_reflection_n(sp.geom_n, wo, sp.n);
#ifdef KILN_PARTICLES
                // kiln patch k90: soft particles send half of the light through (seen from the lit side, as a diffuse
                // surface looks the same from everywhere).
                if (KILN_ALSO(particles, (instances[hit.inst_id].meta.y & 256u) != 0u) && rng_f32(rng) < 0.5f) {
                    wo = wo - sp.n * (2.0f * dot(sp.n, wo));
                    sp.n = -sp.n;
                    sp.geom_n = -sp.geom_n;
                    sp.smooth_n = -sp.smooth_n;
                }
#endif

                if (bounce == 1u && first_is_spec) {
                    refl_dist_acc += min(hit.t, 12.0f);
                    refl_dist_cnt += 1.0f;
                }

                // kiln patch k07: with alpha-tested/blended materials sample 0 can miss a stochastic BLEND surface;
                // take the primary features from the first sample that hits one (they demodulate the RR inputs).
                // k132: from a surface (`eye`) the first thing behind clear glass and unlit pictures
                bool prim_here = bounce == eye && (eye == 0u || (sp.material_flags & (256u | 524288u)) == 0u);
                if (pass == 0u && prim_here && prim_valid < 0.5f && (s == s_beg || has_mask)) {
                    prim_alb = KILN_ALSO(toon, toon_tex >= 0) ? sp.emission : sp.base_color; // kiln patch k65: a toon surface's colour
#ifdef KILN_RICH
                    if (KILN_ALSO(water, water_foam >= 0.0f)) prim_alb = mix(float3(0.15f), float3(0.95f), water_foam); // k110: the same for every sample
#endif
                    prim_n = ((sp.material_flags & 256u) != 0u) ? float3(0.0f) : sp.n; // k101
                    prim_z = hit.t;
                    prim_r = sp.roughness;
                    prim_pos = sp.pos;
                    prim_valid = 1.0f;
                    prim_oid = sp.obj_id;
                    prim_bypass = (prim_bypass != 0u || sp.roughness < 0.05f || sp.trans_w > 0.5f || max(max(sp.emission.x, sp.emission.y), sp.emission.z) > 1e-4f || (sp.material_flags & 256u) != 0u) ? 1u : 0u;
                }
                if (bounce == 0u) on_prim = prim_valid > 0.5f && sp.obj_id == prim_oid; // k85
                // kiln patch k146: the denoiser's albedos are the mean of all samples whose light it divides by them. With those of
                // the first sample alone, a pixel half on a red brick and half on a grey joint came out in a wrong colour.
                if (pass == 0u && bounce == 0u && on_prim && !from_sss) {
                    float f0_d = pow((sp.ior - 1.0f) / (sp.ior + 1.0f), 2.0f) * sp.spec_w;
                    float3 a_d = mix(sp.base_color * ((1.0f - sp.metalness) * (1.0f - sp.trans_w)), sp.transl_col, sp.transl_w);
                    // 0.04 for black, and where light comes back in another colour (sheen, glass). A dark channel of a colour keeps its
                    // own value: with 0.04 a red brick's green and blue were too low, and the filter mixed that into a grey joint.
                    bool other = sp.fuzz_w > 1e-3f || sp.trans_w > 1e-3f;
                    a_d = max(a_d, float3(other ? 0.04f : clamp(0.04f - max(max(a_d.x, a_d.y), a_d.z), 0.002f, 0.04f)));
                    float3 a_s = max(mix(float3(f0_d), sp.base_color, sp.metalness), float3(0.04f));
                    float part = 1.0f / (prim_cnt + 1.0f);
                    prim_diff_a = a_d * part + prim_diff_a * (1.0f - part);
                    prim_spec_a = a_s * part + prim_spec_a * (1.0f - part);
                }
                if (aux_avg && pass == 0u && bounce == 0u && !from_sss) {
                    float seen = 1.0f;
#ifdef KILN_RICH
                    if (kiln_splats_on(*env_hdr)) seen = thru.x; // kiln patch k120
#endif
                    float3 c_alb = KILN_ALSO(toon, toon_tex >= 0) ? sp.emission : sp.base_color;
#ifdef KILN_RICH
                    if (KILN_ALSO(water, water_foam >= 0.0f)) c_alb = mix(float3(0.15f), float3(0.95f), water_foam); // k110: as `prim_alb`
#endif
                    sum_alb += seen * c_alb;
                    if ((sp.material_flags & 256u) == 0u) sum_n += seen * sp.n; // unlit (k101): no normal
                    aux_cnt += 1.0f;
                }

                // kiln patch k101: unlit surfaces (k17) as Blender's importer builds them: Emission of the base colour for
                // camera rays, Transparent for all others, also for those that come out of glass. Shaded like any other
                // surface before, so a painted sky took the light of the sun.
                if ((sp.material_flags & 256u) != 0u) {
                    if (bounce == 0u) rad += thru * sp.base_color;
                    if (bounce == 0u || kiln_skips >= 32u) break;
                    ray_past = hit.t;
                    t_min = kiln_beyond(ray_o, hit.t);
                    kiln_skips += 1u;
                    bounce -= 1u; // the loop adds it back
                    continue;
                }
                // kiln patch k118: the light that this ray could find behind clear glass has been asked for by a light ray too
                if ((sp.material_flags & 524288u) != 0u && (last_sets & KILN_PASSES) != 0u && kiln_skips < 31u) {
                    thru *= kiln_clear_tint(mats[resolve_mat_idx(instances[hit.inst_id], hit.prim_id, tri_mats)], dot(ray_d, sp.geom_n));
                    ray_past = hit.t;
                    t_min = kiln_beyond(ray_o, hit.t);
                    kiln_skips += 1u;
                    bounce -= 1u;
                    continue;
                }

                // kiln patch k65: toon shading in the path tracer, as k14 in fast: Blender's Diffuse BSDF (0.8) -> Shader to
                // RGB -> Color Ramp -> Mix(MULTIPLY) -> Emission. Fac = luminance of a white 0.8 diffuse lit by every light (one
                // light sample per path sample, shadow rays as fast's, so unlit ink is transparent: k42) plus the world's L1
                // irradiance (EEVEE's world diffuse, k16). The surface emits ramp(Fac) x its colour and scatters nothing (an
                // Emission shader); averaging ramp(Fac) over the samples softens band edges in penumbrae as EEVEE's
                // per-TAA-sample soft shadows do. Before, pt kept the glTF shading: the flat toon colour, no bands.
                if (KILN_ALSO(toon, toon_tex >= 0)) {
                    float3 toon_e = float3(0.0f);
                    float3 toon_o = sp.pos + sp.geom_n * 2e-4f;
                    for (uint li = 0u; li < min(n_lights, 16u); ++li) {
                        float3 wi_t, lrad_t;
                        float ldist_t, lpdf_t;
                        bool d_t;
                        if (!sample_gpu_light(lights[li], sp.light_sets, toon_o, rng_f32_2(rng), wi_t, ldist_t, lrad_t, lpdf_t, d_t, tex_descs, tex_pixels)) continue;
                        float ndl_t = dot(sp.n, wi_t);
                        if (ndl_t <= 1e-4f) continue;
                        if (lights[li].shape.z < 0.5f && hw_occluded(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, toon_o, wi_t, 1e-4f, ldist_t - 1e-4f)) continue;
                        toon_e += lrad_t * (ndl_t / max(lpdf_t, 1e-5f));
                    }
                    float3 l_diff = (0.8f * INV_PI) * (toon_e + eval_env_sh(sp.n, *env_hdr, 0.0f, KILN_WHOLE_SKY));
                    float fac_t = dot(l_diff, float3(0.2126f, 0.7152f, 0.0722f));
                    float3 tcol = kiln_toon_ramp(toon_tex, fac_t, tex_descs, tex_pixels) * sp.emission; // kiln patch k68
                    // kiln patch k66: toon rim, as in fast.
                    float rim_t = float((toon_bits >> 16) & 0xFFu) * (1.0f / 255.0f);
                    if (rim_t > 0.0f && 1.0f - abs(dot(sp.n, normalize(-ray_d))) > 1.0f - rim_t) tcol += float3(0.5f);
                    float3 em = thru * tcol;
                    em = clamp_met(em, bounce, fp.path_clamp);
                    rad += em;
                    if (bounce > 0u) {
                        if (first_is_spec) s_spec += em; else s_diff += em;
                    }
                    break;
                }
#ifdef KILN_PARTICLES
                // kiln patch k90: point lights carry this glow already (kiln-phys lamps); k131: on rough surfaces their glossy part too
                if (KILN_ALSO(particles, (kiln_pm & 512u) != 0u) && bounce > 0u && !last_delta && (!last_glossy || min_r > 0.2f)) sp.emission = float3(0.0f);
#endif
                if (max(max(sp.emission.x, sp.emission.y), sp.emission.z) > 0.0f) {
                    float3 em = thru * sp.emission;
                    if (bounce > 0u && (!last_delta || KILN_ALSO(water, w_nee)) && has_area_lights) {
                        for (uint i = 0u; i < n_lights; ++i) {
                            GpuLight l = lights[i];
                            if (l.pos_kind.w != 5.0f) continue;
                            float3 offset = sp.pos - l.pos_kind.xyz;
                            float cosine = dot(-ray_d, l.dir_power.xyz);
                            if (cosine <= 0.0f || abs(dot(offset, l.dir_power.xyz)) > 0.0002f ||
                                abs(dot(offset, l.up_sx.xyz)) > 0.5f * l.up_sx.w ||
                                abs(dot(offset, l.extra.xyz)) > 0.5f * l.color_sy.w) continue;
                            float pdf = (hit.t * hit.t * l.cdf_info.x) / max(cosine * l.up_sx.w * l.color_sy.w, 1e-6f);
                            em *= KILN_ALSO(water, w_nee) ? 0.0f : power_heuristic(fog_last ? 0.0f : last_pdf, pdf); // k110: that lamp was asked in the water
                            break;
                        }
                    }
                    em = clamp_met(em, bounce, fp.path_clamp);
                    rad += em;
                    if (bounce > 0u) {
                        if (first_is_spec) s_spec += em; else s_diff += em;
                    }
                }
                if (bounce == max_b && fp.path_clamp.z == 0.0f) break;
                if (term_next || fog_last || bounce > max_b) break; // kiln patch k50: Cycles' PATH_RAY_TERMINATE_ON_NEXT_SURFACE

                // kiln patch k97: 8 dimensions per bounce (light point, sky, direction, lobe + light choice) for the first
                // three. The exit of a subsurface walk is the same bounce again: plain numbers there, not the same points.
                bool qmc = KILN_ALSO(trial, (fp.opts.x & 8192u) != 0u && bounce < 3u && !from_sss);
                uint q_dim = 4u + bounce * 8u;
                float2 u_pick = 0.0f;
                if (qmc) u_pick = kiln_u2(true, gid, s, log2_spp, fp.flags_seed.z, q_dim + 6u, rng);
                float3 sh_o = sp.pos + sp.geom_n * 2e-4f;
                uint shadow_flags = (bounce >= 2u) ? (fp.opts.x & ~1u) : fp.opts.x;
                uint clear_bit = (sp.front || sp.trans_w <= 0.0f) ? KILN_PASSES : 0u; // kiln patch k118: not from inside glass
                bool nee_transmits = ((sp.trans_w > 1e-4f) && (sp.metalness < 0.9999f) && (sp.roughness >= 0.04f)) || sp.transl_w > 0.0f; // kiln patch k82

                // Light asked for at this point: one lamp (four candidates by weight at the first bounce, else by power), then one direction
                // of the sky (MIS). kiln patch k156: both in one loop; the surface and the light ray stood here twice.
                bool sky_on = as_type<float>(env_hdr->dims.z) > 1e-6f;
                bool nee = n_lights > 0u;
                if (KILN_PART(water)) { // kiln patch k110: the lamps were asked where the light scattered, or at the surface before, through the water
                    if ((w_lit || w_seen) && sp.water && !sp.front && !sp.foamy) nee = false;
                    if (!sp.water || sp.foamy) w_seen = true;
                }
                for (uint way = nee ? 0u : 1u; way < (sky_on ? 2u : 1u); ++way) {
                    float3 wi = float3(0.0f), scale = float3(0.0f), w_tr = float3(-1.0f);
                    float ldist = 1e6f, p_src = 1.0f;
                    bool is_d = false, shadow = true, found = false;
                    if (way == 0u) {
                        float u_li = u_pick.y;
                        if (!qmc) u_li = rng_f32(rng);
                        uint li = pick_light_cdf(lights, n_lights, u_li);
                        float ris_mul = 1.0f;
                        if (bounce == 0u && n_lights > 1u && n_lights <= 8u) {
                            // kiln patch k122: few lamps are all weighed; four random ones often missed the only lamp that shines here
                            float w[8];
                            float w_all = 0.0f;
                            for (uint i = 0u; i < n_lights; ++i) {
                                w[i] = light_proxy_weight(lights[i], sh_o, sp.n, sp.light_sets) * max(lights[i].cdf_info.x, 1e-6f);
                                w_all += w[i];
                            }
                            if (w_all > 0.0f) {
                                float left = u_li * w_all;
                                for (uint i = 0u; i < n_lights; ++i) {
                                    if (w[i] <= 0.0f) continue;
                                    li = i;
                                    if (left < w[i]) break;
                                    left -= w[i];
                                }
                                ris_mul = max(lights[li].cdf_info.x, 1e-6f) * w_all / w[li];
                            }
                        } else if (bounce == 0u && n_lights > 2u) {
                            uint ris_m = min(n_lights, 4u);
                            float win_w = light_proxy_weight(lights[li], sh_o, sp.n, sp.light_sets);
                            float w_sum = win_w;
                            for (uint c_i = 1u; c_i < ris_m; ++c_i) {
                                uint cand = pick_light_cdf(lights, n_lights, rng_f32(rng));
                                float cw = light_proxy_weight(lights[cand], sh_o, sp.n, sp.light_sets);
                                w_sum += cw;
                                if (rng_f32(rng) * w_sum <= cw) {
                                    li = cand;
                                    win_w = cw;
                                }
                            }
                            if (win_w > 1e-9f) {
                                ris_mul = (w_sum / float(ris_m)) / win_w;
                            }
                        }
                        float l_pick_pdf = lights[li].cdf_info.x;
                        float3 lrad;
                        float lpdf;
                        float2 u_l = kiln_u2(qmc, gid, s, log2_spp, fp.flags_seed.z, q_dim, rng);
                        found = sample_gpu_light(lights[li], sp.light_sets, sh_o, u_l, wi, ldist, lrad, lpdf, is_d, tex_descs, tex_pixels);
                        if (found) {
#ifdef KILN_RICH
                            float3 to_lamp = wi;
                            // kiln patch k110: things in the water (its mist is none): the light comes in bent, and gathered by the ripples
                            if (KILN_ALSO(water, w_inst != INVALID_PRIM && !sp.water && !from_sss && lights[li].shape.z < 0.5f && (instances[hit.inst_id].meta.y & 1056u) != 1056u)) {
                                w_tr = kiln_water_light(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels,
                                                        w_inst, sh_o, to_lamp, ldist, w_in.lost + w_in.spread, w_in.ior, true, wi);
                            }
#endif
                            p_src = max(lpdf * l_pick_pdf, 1e-6f);
                            scale = thru * lrad * ((abs(dot(sp.n, wi)) * ris_mul) / p_src);
                            shadow = lights[li].shape.z < 0.5f;
#ifdef KILN_RICH
                            scale *= kiln_cloud_shade(lights[li], sh_o, to_lamp, *env_hdr, env_pix); // kiln patch k125
#endif
                        }
                    } else {
                        float3 erad;
                        float2 u_e = kiln_u2(qmc, gid, s, log2_spp, fp.flags_seed.z, q_dim + 2u, rng);
                        sample_env(u_e, *env_hdr, env_pix, env_row_cdf, env_cond_cdf, wi, erad, p_src);
                        scale = thru * erad * (abs(dot(sp.n, wi)) / p_src);
                        found = true;
                    }
                    float ndl = dot(sp.n, wi);
                    if (found && (ndl > 1e-5f || (nee_transmits && ndl < -1e-5f))) {
                        float3 fd, fs;
                        eval_bsdf_pbr_split(sp, wo, wi, fd, fs);
                        float3 unocc = (fd + fs) * scale;
                        if (max(max(unocc.x, unocc.y), unocc.z) > 1e-4f) {
                            if (way == 0u) sh_tests_f += 1.0f;
                            float up = kiln_lift(sp, wi); // kiln patch k229
                            bool below = up == 0.0f && dot(sp.geom_n, wi) < 0.0f;
                            float3 sh_o_use = below ? (sp.pos - sp.geom_n * 2e-4f) : sh_o + sp.geom_n * up;
#ifdef KILN_RICH
                            if (KILN_ALSO(hair, sp.hair > 0.0f)) sh_o_use = kiln_hair_shadow_o(sp, wi); // kiln patch k87
#endif
                            uint sh_flags_use = (below && sp.transl_w == 0.0f) ? ((shadow_flags & ~1u) | KILN_SOLID) : (shadow_flags | (clear_bit ^ KILN_PASSES));
                            float sh_max_t = (way == 0u) ? max(ldist - 1e-4f, 1e-4f) : 1e6f;
                            float3 to = wi; // k188: the lamp was picked from the other side
                            if (way == 0u && below) sh_max_t = kiln_to_lamp(sh_o, sh_o_use, to, ldist);
                            // kiln patch k110: under water this lamp is asked here alone (`w_nee`); `known`: what comes in of its light, already
                            bool alone = KILN_ALSO(water, way == 0u && w_inst != INVALID_PRIM && (!sp.water || sp.foamy));
                            bool known = KILN_ALSO(water, w_tr.x >= 0.0f);
                            if (known) shadow = false;
#ifdef KM_PAUSE
                            if (km_cut) {
                                if (known) scale *= w_tr;
                                float w_mis = (is_d || alone) ? 1.0f : power_heuristic(p_src, eval_bsdf_pdf_pbr(sp, wo, wi));
                                if (KILN_ALSO(fog, kiln_vol_on(*env_hdr))) w_mis *= kiln_vol_tr(sh_o_use, wi, ldist, *env_hdr, env_pix, rng);
                                km_light(km_sh, km_slot, km_n, sh_o_use, shadow ? sh_max_t : KM_NO_SHADOW, to, sh_flags_use, bounce, bounce == 0u ? 0u : (first_is_spec ? 2u : 1u), way == 0u,
                                         fd * scale * w_mis, fs * scale * w_mis);
                            } else
#endif
                            {
                                float3 tr = known ? w_tr : float3(1.0f);
                                if (shadow) tr = shadow_transmittance(accel, sh_flags_use, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_o_use, to, sh_max_t, MASK_ALL_BOUNCE, true);
#ifdef KILN_RICH
                                // kiln patch k110: a lamp's light goes on through a lip or a crest; that of the sky finds its way by bent rays
                                if (KILN_ALSO(water, shadow && way == 0u && (fp.opts.x & KILN_WATER) != 0u) && !any(tr > 0.0f)) {
                                    tr = kiln_through_water(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_o_use, to, sh_max_t);
                                }
#endif
                                if (any(tr > 0.0f)) {
                                    if (KILN_ALSO(fog, kiln_vol_on(*env_hdr))) tr *= kiln_vol_tr(sh_o_use, wi, ldist, *env_hdr, env_pix, rng);
                                    float w_mis = (is_d || alone) ? 1.0f : power_heuristic(p_src, eval_bsdf_pdf_pbr(sp, wo, wi));
                                    float3 c = clamp_path(unocc * tr * w_mis, bounce, fp.path_clamp);
                                    rad += c;
                                    if (bounce == 0u) {
                                        scale *= tr;
                                        s_diff += fd * scale * w_mis;
                                        s_spec += fs * scale * w_mis;
                                    } else if (first_is_spec) {
                                        s_spec += c;
                                    } else {
                                        s_diff += c;
                                    }
                                } else if (way == 0u) {
                                    sh_hits_f += 1.0f;
                                }
                            }
                        }
                    }
                }

                if (bounce == kiln_last) break;

                // Sample next BSDF direction (GGX specular vs cosine diffuse vs glass transmission)
                float3 t_b, b_b;
                make_onb(sp.n, t_b, b_b);
                float u_lobe = u_pick.x;
                if (!qmc) u_lobe = rng_f32(rng);
                float2 u_b = kiln_u2(qmc, gid, s, log2_spp, fp.flags_seed.z, q_dim + 4u, rng);
                float ndv_s = max(dot(sp.n, wo), 1e-5f);
                float p_trans = gpu_trans_pick_prob(sp, ndv_s);
                float p_spec = (1.0f - p_trans) * specular_pick_probability(sp);

                float3 wi;
                float start = 1e-4f; // of the next ray, from `ray_o` on
                bool one = false; // kiln patch k155: weighed below, in one place for the lobes that need it
                bool transl = u_lobe < sp.transl_w; // kiln patch k82
                if (transl) u_lobe = 2.0f;
                else if (sp.transl_w > 0.0f) u_lobe = min((u_lobe - sp.transl_w) / (1.0f - sp.transl_w), 0.9999999f);
                last_glossy = (u_lobe < p_trans + p_spec); // kiln patch k48
                uint lobe_kind = (transl || u_lobe < p_trans) ? 2u : ((u_lobe < p_trans + p_spec) ? 1u : 0u); // kiln patch k50
#ifdef KILN_RICH
                if (KILN_ALSO(hair, sp.hair > 0.0f)) { // kiln patch k87
                    if (bounce == 0u) first_is_spec = false;
                    KilnHair hb = kiln_hair_setup(sp, wo);
                    uint h_lobe = 0u;
                    wi = kiln_hair_sample(hb, rng_f32(rng), u_b, rng_f32(rng), h_lobe);
                    float pdf = 0.0f;
                    float3 f = kiln_hair_eval(hb, wi, pdf);
                    if (pdf <= 1e-7f) break;
                    thru *= f / pdf;
                    last_glossy = h_lobe == 0u;
                    lobe_kind = (h_lobe == 0u) ? 1u : 2u; // Cycles: glossy reflection, else transmission
                    last_delta = false;
                    last_pdf = pdf;
                    last_sets = sp.light_sets | clear_bit;
                    min_r = max(min_r, min(sp.roughness, 0.35f));
                    float h_e = kiln_hair_step(sp.pos);
                    ray_o = sp.pos + sp.geom_n * (dot(sp.geom_n, wi) >= 0.0f ? h_e : -h_e);
                } else
#endif
                if (transl) {
                    if (bounce == 0u) first_is_spec = false;
                    float r = sqrt(u_b.x);
                    float phi = u_b.y * TAU;
                    wi = normalize(t_b * (r * cos(phi)) + b_b * (r * sin(phi)) - sp.n * sqrt(max(1.0f - u_b.x, 0.0f)));
                    float ndl = -dot(sp.n, wi);
                    if (ndl <= 1e-5f || dot(sp.geom_n, wi) >= 0.0f) break;
                    one = true;
                    min_r = max(min_r, min(sp.roughness, 0.35f));
                    start = kiln_through(hit, sp.pos, verts, tri_indices, instances);
                    ray_o = sp.pos - sp.geom_n * start;
#ifdef KILN_RICH
                } else if (KILN_ALSO(skin, sp.sss_w > 0.0f) && u_lobe >= p_trans + p_spec &&
                           u_lobe - (p_trans + p_spec) < sp.sss_w * (1.0f - p_trans - p_spec)) {
                    // kiln patch k83: refract into the shape, walk, and go on from the exit point as the same bounce.
                    if (bounce == 0u) first_is_spec = false;
                    float cos_n = dot(sp.n, wo);
                    if (cos_n <= 0.0f) break;
                    float3 hl = kiln_ggx_vndf(float3(dot(wo, t_b), dot(wo, b_b), cos_n), max(sp.roughness * sp.roughness, 1e-4f), u_b);
                    float3 hm = t_b * hl.x + b_b * hl.y + sp.n * hl.z;
                    float eta_s = 1.0f / clamp(sp.ior, 1.01f, 3.8f);
                    float cos_h = dot(hm, wo);
                    float3 sd = normalize(hm * (eta_s * cos_h - sqrt(max(1.0f - eta_s * eta_s * (1.0f - cos_h * cos_h), 1e-7f))) - wo * eta_s);
                    if (dot(sp.geom_n, sd) >= 0.0f) break;
                    thru *= sp.base_color * kiln_sss_layer(sp, wo) / max(1.0f - p_trans - p_spec, 1e-5f);
                    float3 s_p = sp.pos - sp.geom_n * 1e-5f;
                    if (!kiln_sss_walk(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels,
                                       hit.inst_id, sp.n, clamp(sp.base_color, 0.0f, 1.0f), sp.sss_radius, sp.sss_g, rng, s_p, sd, thru, sss_hit)) break;
                    // As if the ray came from outside: the exit is a front face.
                    sss_hit.t = 0.01f;
                    ray_o = s_p + sd * 0.01f;
                    ray_d = -sd;
                    ray_past = 0.0f;
                    sss_exit = true;
                    bounce -= 1u; // the walk is no bounce of its own (one per path: `n_d` ends it)
                    continue;
#endif
                } else if (u_lobe < p_trans) {
                    if (bounce == 0u) first_is_spec = true;
                    bool thin_walled = (sp.material_flags & 4u) != 0u;
                    float eta_i = (sp.front || thin_walled) ? 1.0f : max(sp.ior, 1.01f);
                    float eta_t = (sp.front || thin_walled) ? max(sp.ior, 1.01f) : 1.0f;
                    float eta = eta_i / eta_t;
                    bool rough_t = sp.roughness >= 0.04f;
                    float3 h = sp.n;
                    if (rough_t) {
                        // Sample the same visible GGX normal distribution as the CPU dielectric.
                        float a = sp.roughness * sp.roughness;
                        float3 v = normalize(float3(dot(wo, t_b) * a, dot(wo, b_b) * a, ndv_s));
                        float z = (1.0f - u_b.y) * (1.0f + v.z) - v.z;
                        float r = sqrt(max(0.0f, 1.0f - z * z));
                        float3 cap = v + float3(r * cos(TAU * u_b.x), r * sin(TAU * u_b.x), z);
                        h = normalize(t_b * (a * cap.x) + b_b * (a * cap.y) + sp.n * max(cap.z, 1e-5f));
                    }
                    float cosi = clamp(dot(wo, h), 0.0f, 1.0f);
                    bool did_tir = false;
                    if (thin_walled) {
                        float3 r_vec = normalize(reflect(-wo, h));
                        float r_nd = dot(sp.n, r_vec);
                        if (r_nd <= 1e-5f) break;
                        wi = r_vec - sp.n * (2.0f * r_nd);
                    } else {
                        float sin2_t = eta * eta * max(1.0f - cosi * cosi, 0.0f);
                        if (sin2_t >= 1.0f) {
                            did_tir = true;
                            lobe_kind = 1u; // kiln patch k50: total internal reflection is a glossy bounce
                            wi = normalize(reflect(-wo, h));
                            if (dot(sp.n, wi) <= 1e-5f) break;
                            float coat_atten = kiln_glass_keep(sp, wo, ndv_s);
                            float tir_w = min(coat_atten * (1.0f - sp.metalness) * sp.trans_w / max(p_trans, 1e-5f), 4.0f);
                            thru *= tir_w;
                            last_delta = true;
                            last_pdf = 1.0f;
                            last_sets = sp.light_sets;
                            ray_o = sp.pos + sp.geom_n * 2e-4f;
                        } else {
                            float cos_t = sqrt(max(1.0f - sin2_t, 0.0f));
                            wi = normalize(h * (eta * cosi - cos_t) - wo * eta);
                        }
                    }
                    if (!did_tir) {
                        float ndl_t = dot(sp.n, wi);
                        if (ndl_t >= -1e-5f) break;
                        if (rough_t) {
                            float3 tf = float3(0.0f);
                            float tpdf = 0.0f;
                            if (!eval_rough_transmission_gpu(sp, wo, wi, tf, tpdf) || tpdf <= 1e-7f) break;
                            float3 w_raw = tf * (-ndl_t / tpdf);
                            thru *= select(float3(0.0f), max(w_raw, float3(0.0f)), isfinite(w_raw));
                            last_delta = false;
                            last_pdf = tpdf;
                            last_sets = sp.light_sets;
                            min_r = max(min_r, min(sp.roughness, 0.35f));
                        } else {
                            float fr = fresnel_dielectric_gpu(cosi, eta_i, eta_t);
                            float coat_atten = kiln_glass_keep(sp, wo, ndv_s);
                            float3 tint = (sp.transmission_depth > 0.0f) ? float3(1.0f) : sp.trans_col;
                            float trans_num = coat_atten * (1.0f - sp.metalness) * sp.trans_w * (1.0f - fr);
                            thru *= tint * min(trans_num / max(p_trans, 1e-5f), 4.0f);
                            last_delta = true;
                            last_pdf = p_trans;
                            last_sets = sp.light_sets;
                        }
                        start = kiln_through(hit, sp.pos, verts, tri_indices, instances);
                        ray_o = sp.pos - sp.geom_n * start;
                    }
                } else if (u_lobe < p_trans + p_spec) {
                    if (bounce == 0u) first_is_spec = true;
                    float3 H;
                    bool on_coat = u_lobe - p_trans < p_spec * kiln_coat_pick(sp, dot(sp.n, wo)); // kiln patch m16
                    if (on_coat) {
                        float a = max(sp.coat_r * sp.coat_r, 0.004f);
                        float phi = u_b.x * TAU;
                        float cos_t = sqrt((1.0f - u_b.y) / max(1.0f + (a * a - 1.0f) * u_b.y, 1e-6f));
                        float sin_t = sqrt(max(1.0f - cos_t * cos_t, 0.0f));
                        float3 cn = kiln_coat_normal(sp), c_t, c_b;
                        make_onb(cn, c_t, c_b);
                        H = normalize(c_t * (sin_t * cos(phi)) + c_b * (sin_t * sin(phi)) + cn * cos_t);
                    } else {
                        bool even = abs(sp.alpha_x - sp.alpha_y) <= 1e-4f;
                        float3 ax = even ? t_b : sp.tangent, ay = even ? b_b : sp.bitangent;
                        float3 hl = kiln_facet_draw(float3(dot(ax, wo), dot(ay, wo), dot(sp.n, wo)), float2(sp.alpha_x, sp.alpha_y), u_b);
                        H = normalize(ax * hl.x + ay * hl.y + sp.n * hl.z);
                    }
                    wi = normalize(reflect(-wo, H));
                    float ndl = dot(sp.n, wi);
                    if (ndl <= 1e-5f || dot(sp.geom_n, wi) <= 0.0f) break; // k119: as Cycles, a bent normal sends no ray into its own surface
                    one = true;
                    min_r = max(min_r, min(on_coat ? sp.coat_r : sp.roughness, 0.35f));
                    ray_o = sp.pos + sp.geom_n * 2e-4f;
                } else {
                    if (bounce == 0u) first_is_spec = false;
                    float r = sqrt(u_b.x);
                    float phi = u_b.y * TAU;
                    wi = normalize(t_b * (r * cos(phi)) + b_b * (r * sin(phi)) + sp.n * sqrt(max(1.0f - u_b.x, 0.0f)));
                    float ndl = dot(sp.n, wi);
                    if (ndl <= 1e-5f || dot(sp.geom_n, wi) <= 0.0f) break; // k119
                    one = true;
                    min_r = max(min_r, min(sp.roughness, 0.35f));
                    ray_o = sp.pos + sp.geom_n * 2e-4f;
                }

                // kiln patch k155: neighbours whose paths took different lobes do this together. It stood in each lobe before.
                if (one) {
                    float pdf = max(eval_bsdf_pdf_pbr(sp, wo, wi), 1e-5f);
                    thru *= eval_bsdf_pbr(sp, wo, wi) * (abs(dot(sp.n, wi)) / pdf);
                    if (bounce == 0u && lobe_kind == 0u) thru *= sp.baked_ao;
                    last_delta = false;
                    last_pdf = pdf;
                    last_sets = sp.light_sets | clear_bit;
                }

                // kiln patch k50: Cycles' per-type bounce limits (`path_state_next`): the direction that reaches a
                // limit still finds its next surface for emission (MIS), then the path ends there.
                if (lobe_kind == 2u) {
                    n_t += 1u;
                    if (lim_t != 0u && n_t >= lim_t) term_next = true;
                } else if (lobe_kind == 1u) {
                    n_g += 1u;
                    if (lim_g != 0u && n_g >= lim_g) term_next = true;
                } else {
                    n_d += 1u;
                    if (lim_d != 0u && n_d >= lim_d) term_next = true;
                }

                // Unbiased Russian Roulette at bounce >= 1 when throughput drops below 0.95 (keeps mirrors/glass intact)
                if (bounce >= 1u) {
                    float max_thru = max(max(thru.x, thru.y), thru.z);
                    if (bounce >= 2u || max_thru < 0.95f) {
                        float p_surv = clamp(max_thru, 0.05f, 0.95f);
                        if (rng_f32(rng) > p_surv) break;
                        thru *= (1.0f / p_surv);
                    }
                }
#ifdef KILN_RICH
                if (KILN_PART(water)) { // kiln patch k110
                    if (sp.water && lobe_kind == 2u && dot(sp.geom_n, wi) < 0.0f) { // through the surface
                        w_inst = sp.front ? hit.inst_id : INVALID_PRIM;
                        if (sp.front) w_in = kiln_water_in(hit.inst_id, tri_mats, instances, mats);
                        w_lit = false;
                    }
                    if (!sp.water || sp.foamy) w_nee = w_inst != INVALID_PRIM && !last_delta;
                }
#endif
                ray_d = wi;
                t_min = start;
                ray_past = 0.0f;
#ifdef KILN_RICH
                if (KILN_ALSO(hair, sp.hair > 0.0f)) t_min = kiln_hair_step(sp.pos); // kiln patch k87
#endif
                t_max = 1e6f;
            }
#ifdef KM_PAUSE
            if (km_on) { // only its light rays were left
                km_on = false;
                s_alpha = as_type<float>(km_st[km_at + 2u].x);
            } else if (km_n > 0u) {
                KM_SAVE(KM_FOR_END, kiln_last + 1u, float4(s_alpha, 0.0f, 0.0f, last_pdf), 0u, 0u, 0u)
            }
#endif

            rad = select(float3(0.0f), max(rad, float3(0.0f)), isfinite(rad));
            s_diff = select(float3(0.0f), max(s_diff, float3(0.0f)), isfinite(s_diff));
            s_spec = select(float3(0.0f), max(s_spec, float3(0.0f)), isfinite(s_spec));
            // kiln patch k85: the two lobes hold the light of the primary object only; the rest (the world or another
            // object behind an outline) stays in the emission term below, which the built-in denoiser does not filter.
            if (!on_prim) { s_diff = float3(0.0f); s_spec = float3(0.0f); }
            if (pass == 0u) {
                prim_cnt += on_prim ? 1.0f : 0.0f;
                middle_rad = sample_rad = rad;
                middle_diff = sample_diff = s_diff;
                middle_spec = sample_spec = s_spec;
                sample_alpha = s_alpha;
                next_seed = rng;
            } else {
                float3 response = path_spectrum[band].yzw * (use_hero_cv ? float(n_bands - 1u) : 1.0f);
                sample_rad += response * (rad - middle_rad);
                sample_diff += response * (s_diff - middle_diff);
                sample_spec += response * (s_spec - middle_spec);
            }
        }
        rng = next_seed;
        sum_rad += sample_rad;
        sum_diff += sample_diff;
        sum_spec += sample_spec;
        alpha_acc += sample_alpha;
        saw_surface = saw_surface || sample_hit_surf;
        samples_taken += 1u;

        float lum = luma(sample_rad) + (fp.opts.y != 0u ? sample_alpha : 0.0f); // k116: also until the outline is calm
        float delta = lum - w_mean;
        w_mean += delta / float(samples_taken);
        w_m2 += delta * (lum - w_mean);

        // Zero-extra-register adaptive stopping every 8 samples using Welford luminance SE.
        // kiln patch k154: not before as many samples as Cycles takes first (52 at the usual 0.02): a pixel that a thin wire or
        // a small light covers by a few percent may have missed it until then.
        // kiln patch k107: rough metal loses the few rays that its facets send down; pixels that had none of them yet look calm
        // and are too bright, so it takes 64 samples to call one calm.
        bool lossy = max(max(prim_diff_a.x, prim_diff_a.y), prim_diff_a.z) < 0.041f && max(max(prim_spec_a.x, prim_spec_a.y), prim_spec_a.z) > 0.3f && prim_r > 0.1f;
        if (adaptive_thr > 0.0f && samples_taken >= max(lossy ? 64u : 8u, uint(ceil(16.0f / pow(adaptive_thr, 0.3f)))) && (samples_taken & 7u) == 0u && samples_taken < spp) {
            if (!(saw_surface && w_mean <= 1e-6f)) {
                float se = sqrt(max(w_m2, 0.0f) / float(samples_taken * (samples_taken - 1u)));
                float limit = (samples_taken == 8u && saw_surface) ? (adaptive_thr * 0.25f) : adaptive_thr;
                bool ok = !(samples_taken == 8u && saw_surface && w_m2 <= 0.0f);
                if (ok && (se / max(w_mean, 1e-5f)) < limit) {
                    break;
                }
            }
        }
    }

    float inv_n = 1.0f / float(max(samples_taken, 1u));
    if (aux_avg) {
        prim_alb = (sum_alb + float3(max(float(samples_taken) - aux_cnt, 0.0f))) * inv_n;
        prim_n = sum_n * inv_n;
    }
    GpuPixelOut po;
    po.beauty_alpha = float4(max(sum_rad * inv_n, float3(0.0f)), clamp(alpha_acc * inv_n, 0.0f, 1.0f));
    po.albedo_rough = float4(prim_alb, prim_r);
    po.normal_depth = float4(prim_n, prim_z);
    // kiln patch k80: running means over the poses. Albedo and normal are averaged as Cycles' denoising passes are, so the
    // denoiser sees the blurred features; depth and object id come from the pose at the middle of the shutter. `meta.x`
    // holds the squared luminance deviations until the last visit. The built-in denoiser's inputs stay radiance, with
    // everything outside the diffuse and specular lobes in the emission term, and are demodulated by the mean albedo last.
    if (mb) {
        bool first = s_beg == 0u;
        bool last = (fp.kiln_mb.w & 2u) != 0u;
        float n0 = float(s_beg), n1 = float(s_end - s_beg);
        // k85: a slice of a still frame may stop early; it still counts as a whole slice, with its larger variance
        float early = n1 / float(max(samples_taken, 1u));
        float s_m2 = w_m2 * early * early;
        float a = n1 / (n0 + n1);
        float v = (prim_valid > 0.5f) ? 1.0f : 0.0f;
        float3 r_mean = max(sum_rad * inv_n, float3(0.0f));
        float4 n_beauty = float4(r_mean, clamp(alpha_acc * inv_n, 0.0f, 1.0f));
        float4 n_alb = float4(prim_alb, prim_r);
        float3 n_nrm = prim_n;
        float4 n_diff = float4(sum_diff * inv_n, 24.0f);
        float4 n_spec = float4(sum_spec * inv_n, (refl_dist_cnt > 0.5f) ? (refl_dist_acc / refl_dist_cnt) : 2.0f);
        float4 n_dalb = float4(prim_diff_a * (prim_cnt * inv_n), v);
        float4 n_salb = float4(prim_spec_a * (prim_cnt * inv_n), prim_bypass != 0u ? 1.0f : 0.0f);
        float3 n_emit = max(r_mean - n_diff.xyz - n_spec.xyz, float3(0.0f));
        float m2 = s_m2;
        float2 zid = float2(prim_z, as_type<float>(prim_oid));
        float4 n_wpos = float4(prim_pos, prim_valid);
        if (!first) {
            GpuPixelOut old = out_buf[idx];
            float d = w_mean - luma(old.beauty_alpha.xyz) - (fp.opts.y != 0u ? old.beauty_alpha.w : 0.0f);
            m2 = old.meta.x + s_m2 + d * d * n0 * n1 / (n0 + n1);
            n_beauty = mix(old.beauty_alpha, n_beauty, a);
            n_alb = mix(old.albedo_rough, n_alb, a);
            n_nrm = mix(old.normal_depth.xyz, n_nrm, a);
            n_diff = mix(float4(rr_diff_out[idx]), n_diff, a);
            n_spec = mix(float4(rr_spec_out[idx]), n_spec, a);
            n_dalb = mix(float4(rr_diff_alb[idx]), n_dalb, a);
            n_salb = mix(float4(rr_spec_alb[idx]), n_salb, a);
            n_emit = mix(float3(rr_emit_out[idx].rgb), n_emit, a);
            if (s_beg > spp / 2u) {
                zid = float2(old.normal_depth.w, old.meta.y);
                n_wpos = rr_wpos[idx];
            }
        }
        if (last) {
            float n = n0 + n1;
            m2 = (n > 1.5f) ? (m2 / (n * (n - 1.0f))) : 0.0f;
            float3 n_d = n_diff.xyz, n_s = n_spec.xyz;
            n_diff.xyz = clamp(n_diff.xyz / max(n_dalb.xyz, float3(1e-3f)), 0.0f, 24.0f);
            n_spec.xyz = clamp(n_spec.xyz / max(n_salb.xyz, float3(1e-3f)), 0.0f, 24.0f);
            n_emit += max(n_d - n_diff.xyz * n_dalb.xyz, float3(0.0f)) + max(n_s - n_spec.xyz * n_salb.xyz, float3(0.0f)); // k146, below
            n_dalb.w = n_dalb.w > 0.0f ? 1.0f : 0.0f;
            n_salb.w = n_salb.w > 0.5f ? 1.0f : 0.0f;
            n_wpos.w = n_dalb.w;
        }
        po.beauty_alpha = n_beauty;
        po.albedo_rough = n_alb;
        po.normal_depth = float4(n_nrm, zid.x);
        po.meta = float4(m2, zid.y, as_type<float>(n_salb.w > 0.5f ? 1u : 0u), 0.0f);
        out_buf[idx] = po;
        rr_diff_out[idx] = half4(min(n_diff, float4(60000.0f)));
        rr_spec_out[idx] = half4(min(n_spec, float4(60000.0f)));
        rr_diff_alb[idx] = half4(n_dalb);
        rr_spec_alb[idx] = half4(n_salb);
        rr_wpos[idx] = n_wpos;
        rr_emit_out[idx] = half4(half3(clamp(n_emit, 0.0f, 60000.0f)), half(0.0h));
        return;
    }
    float var = (samples_taken > 1u) ? (w_m2 / float(samples_taken * (samples_taken - 1u))) : 0.0f;
    po.meta = float4(var, as_type<float>(prim_oid), as_type<float>(prim_bypass), sh_tests_f > 0.0f ? (sh_hits_f / sh_tests_f) : 0.0f);
    out_buf[idx] = po;

    // kiln patch k85: the irradiance of the primary object (per sample that hit it, so an outline pixel matches its
    // neighbours inside), its albedos times its share of the pixel, and all other light as emission. Before, only the
    // first sample's emission was kept: an outline pixel whose first sample hit the object lost the light of the
    // background, one whose first sample missed kept it (dark dots along every outline).
    float inv_c = 1.0f / max(prim_cnt, 1.0f);
    float cover = prim_cnt * inv_n;
    float3 d_irr = (prim_valid > 0.5f) ? clamp((sum_diff * inv_c) / prim_diff_a, 0.0f, 24.0f) : float3(0.0f);
    float3 s_irr = (prim_valid > 0.5f) ? clamp((sum_spec * inv_c) / prim_spec_a, 0.0f, 24.0f) : float3(0.0f);
    float3 other = max((sum_rad - sum_diff - sum_spec) * inv_n, float3(0.0f));
    // kiln patch k146: what is over 24 times the albedo passes by the filter. It was lost: water (albedo 0.04) showed nothing brighter
    // than 0.96 in each colour, so a bright sky in it turned grey, then turquoise.
    if (prim_valid > 0.5f) other += max(sum_diff * inv_n - d_irr * prim_diff_a * cover, float3(0.0f)) + max(sum_spec * inv_n - s_irr * prim_spec_a * cover, float3(0.0f));
    float avg_rdist = (refl_dist_cnt > 0.5f) ? (refl_dist_acc / refl_dist_cnt) : 2.0f;
    rr_diff_out[idx] = half4(half3(d_irr), half(min(float(samples_taken), 24.0f)));
    rr_spec_out[idx] = half4(half3(s_irr), half(avg_rdist));
    rr_diff_alb[idx] = half4(half3(prim_diff_a * cover), half(prim_valid));
    rr_spec_alb[idx] = half4(half3(prim_spec_a * cover), half(prim_bypass != 0u ? 1.0f : 0.0f));
    rr_wpos[idx] = float4(prim_pos, prim_valid);
    rr_emit_out[idx] = half4(half3(clamp(other, 0.0f, 60000.0f)), half(0.0h));
}
#undef KM_FROM
#undef KM_NEW
#undef KM_BACK
#undef KM_SAVE

// ── KERNEL 3: GPU-Native AgX / PBR Neutral / ACES Tonemap + Bilinear Upscale + CAS ──
struct GpuPostParams {
    uint4 dims;       // src_w, src_h, dst_w, dst_h
    float4 tone_opts; // exposure_scale, sharpen, transparent_bg (0/1), tonemap_mode (0=Agx,1=AgxPunchy,2=AgxHC,3=PbrNeutral,4=Aces,5=Std)
};

inline float agx_sig(float val) {
    float x = clamp((log2(max(val, 2e-10f)) + 12.4739312f) / 16.5f, 0.0f, 1.0f);
    const float XP = 0.60606061f;
    const float YP = 0.48943709f;
    float a = (x < XP) ? -1.144175f : 0.904968f;
    float b = (x < XP) ? 35.355953f : -27.964273f;
    float cc = (x < XP) ? -58.337322f : 46.141050f;
    float denom = pow(max(abs(1.0f + a * (x - XP) * sqrt(abs(b + cc * x))), 1e-6f), 1.0f / 1.5f);
    float y = clamp(YP + (-1.45454545f + 2.4f * x) / denom, 0.0f, 1.0f);
    return pow(y, 2.4f);
}

inline float3 filmic_tonemap(float3 c, device const uint* filmic_table) {
    float3 x = clamp((log2(max(c, 1e-10f)) + 12.473931f) * (32.0f / 25.0f), 0.0f, 32.0f);
    float peak = max(max(x.x, x.y), x.z);
    uint row = min(uint(peak), 31u);
    float fy = peak - row;
    for (uint k=0; k<3; ++k) {
        uint col = min(uint(x[k]), 31u);
        float fx = x[k] - col;
        uint i = row * 33 + col;
        float level = fy >= fx
            ? (1-fy)*filmic_table[i] + (fy-fx)*filmic_table[i+33] + fx*filmic_table[i+34]
            : (1-fx)*filmic_table[i] + (fx-fy)*filmic_table[i+1] + fy*filmic_table[i+34];
        float t = clamp(level * (512.0f / (65535.0f * 0.66f)), 0.0f, 512.0f);
        uint j = min(uint(t), 511u);
        float s = mix(float(filmic_table[1089+j]), float(filmic_table[1090+j]), t-j) / 65535.0f;
        c[k] = s <= 0.04045f ? s / 12.92f : pow((s+0.055f) / 1.055f, 2.4f);
    }
    return c;
}

// kiln patch k09: Blender 5.3.1's AgX view (display sRGB) exactly: scene-linear Rec.709 -> Linear E-Gamut matrix,
// lg2 allocation [-12.47393, 12.5260688], AgX_Base_sRGB.cube (57^3, tetrahedral like OCIO), Rec.1886 2.4 decode;
// the caller encodes sRGB. Data (kiln_agx.rs): table[1602..1611) = matrix rows, then the cube, red fastest.
inline float3 kiln_agx_lut_at(device const uint* t, uint r, uint g, uint b) {
    uint i = 1611u + ((b * 57u + g) * 57u + r) * 3u;
    return float3(as_type<float>(t[i]), as_type<float>(t[i + 1u]), as_type<float>(t[i + 2u]));
}

inline float3 kiln_agx_exact(float3 c, device const uint* t) {
    float3 e = float3(
        as_type<float>(t[1602u]) * c.x + as_type<float>(t[1603u]) * c.y + as_type<float>(t[1604u]) * c.z,
        as_type<float>(t[1605u]) * c.x + as_type<float>(t[1606u]) * c.y + as_type<float>(t[1607u]) * c.z,
        as_type<float>(t[1608u]) * c.x + as_type<float>(t[1609u]) * c.y + as_type<float>(t[1610u]) * c.z);
    float3 p = clamp((log2(max(e, float3(1e-10f))) + 12.47393f) / 24.9999988f, 0.0f, 1.0f) * 56.0f;
    uint3 i0 = min(uint3(p), uint3(55u));
    float3 f = p - float3(i0);
    uint r = i0.x, g = i0.y, b = i0.z;
    float3 c000 = kiln_agx_lut_at(t, r, g, b);
    float3 c111 = kiln_agx_lut_at(t, r + 1u, g + 1u, b + 1u);
    float3 o;
    if (f.x > f.y) {
        if (f.y > f.z) {
            o = (1.0f - f.x) * c000 + (f.x - f.y) * kiln_agx_lut_at(t, r + 1u, g, b)
              + (f.y - f.z) * kiln_agx_lut_at(t, r + 1u, g + 1u, b) + f.z * c111;
        } else if (f.x > f.z) {
            o = (1.0f - f.x) * c000 + (f.x - f.z) * kiln_agx_lut_at(t, r + 1u, g, b)
              + (f.z - f.y) * kiln_agx_lut_at(t, r + 1u, g, b + 1u) + f.y * c111;
        } else {
            o = (1.0f - f.z) * c000 + (f.z - f.x) * kiln_agx_lut_at(t, r, g, b + 1u)
              + (f.x - f.y) * kiln_agx_lut_at(t, r + 1u, g, b + 1u) + f.y * c111;
        }
    } else {
        if (f.z > f.y) {
            o = (1.0f - f.z) * c000 + (f.z - f.y) * kiln_agx_lut_at(t, r, g, b + 1u)
              + (f.y - f.x) * kiln_agx_lut_at(t, r, g + 1u, b + 1u) + f.x * c111;
        } else if (f.z > f.x) {
            o = (1.0f - f.y) * c000 + (f.y - f.z) * kiln_agx_lut_at(t, r, g + 1u, b)
              + (f.z - f.x) * kiln_agx_lut_at(t, r, g + 1u, b + 1u) + f.x * c111;
        } else {
            o = (1.0f - f.y) * c000 + (f.y - f.x) * kiln_agx_lut_at(t, r, g + 1u, b)
              + (f.x - f.z) * kiln_agx_lut_at(t, r + 1u, g + 1u, b) + f.z * c111;
        }
    }
    return pow(max(o, float3(0.0f)), float3(2.4f));
}

inline float3 gpu_tonemap(float3 c, int mode, device const uint* filmic_table) {
    c = max(c, float3(0.0f));
    if (mode == 6) return filmic_tonemap(c, filmic_table);
    if (mode == 0) return kiln_agx_exact(c, filmic_table); // kiln patch k09
    if (mode == 3) { // Khronos PBR Neutral
        float x = min(min(c.x, c.y), c.z);
        float off = (x < 0.08f) ? (x - 6.25f * x * x) : 0.04f;
        c -= off;
        float peak = max(max(c.x, c.y), c.z);
        if (peak < 0.76f) return clamp(c, 0.0f, 1.0f);
        float d = 0.24f;
        float np = 1.0f - (d * d) / (peak + d - 0.76f);
        float g = 1.0f - 1.0f / (0.15f * (peak - np) + 1.0f);
        return clamp(c * ((np / peak) * (1.0f - g)) + np * g, 0.0f, 1.0f);
    }
    if (mode == 4) { // ACESFitted; kiln patch s01: with its two matrices, as on the CPU
        float3 v = float3(
            0.59719f * c.x + 0.35458f * c.y + 0.04823f * c.z,
            0.07600f * c.x + 0.90834f * c.y + 0.01566f * c.z,
            0.02840f * c.x + 0.13383f * c.y + 0.83777f * c.z);
        float3 a = v * (v + 0.0245786f) - 0.000090537f;
        float3 b = v * (0.983729f * v + 0.4329510f) + 0.238081f;
        v = a / b;
        return clamp(float3(
            1.60475f * v.x - 0.53108f * v.y - 0.07367f * v.z,
           -0.10208f * v.x + 1.10813f * v.y - 0.00605f * v.z,
           -0.00327f * v.x - 0.07276f * v.y + 1.07602f * v.z), 0.0f, 1.0f);
    }
    if (mode == 5) { // Standard
        return clamp(c, 0.0f, 1.0f);
    }
    // EaryChow Blender AgX
    float v0 = 0.544814746f * c.x + 0.373787398f * c.y + 0.081397855f * c.z;
    float v1 = 0.140416948f * c.x + 0.754137555f * c.y + 0.105445497f * c.z;
    float v2 = 0.088810420f * c.x + 0.178871756f * c.y + 0.732317824f * c.z;
    float3 s = float3(agx_sig(v0), agx_sig(v1), agx_sig(v2));
    float3 mapped = clamp(float3(
        1.964887412f * s.x - 0.855988496f * s.y - 0.108898916f * s.z,
       -0.299313365f * s.x + 1.326397965f * s.y - 0.027084600f * s.z,
       -0.164352743f * s.x - 0.238183969f * s.y + 1.402536712f * s.z
    ), 0.0f, 1.0f);
    if (mode == 1) {
        mapped = pow(mapped, float3(1.22f));
        float l2 = luma(mapped);
        mapped = clamp(mix(float3(l2), mapped, 1.25f), 0.0f, 1.0f);
    } else if (mode == 2) {
        mapped = pow(mapped, float3(1.38f));
        float l2 = luma(mapped);
        mapped = clamp(mix(float3(l2), mapped, 1.35f), 0.0f, 1.0f);
    }
    return mapped;
}

inline float3 lin_to_srgb3(float3 c) {
    float3 lo = c * 12.92f;
    float3 hi = 1.055f * pow(max(c, float3(1e-6f)), float3(1.0f / 2.4f)) - 0.055f;
    return select(hi, lo, c <= 0.0031308f);
}

// kiln patch s02: a colour table (.cube) on the display colours, after the view. Data (kiln_agx.rs): the word after the
// AgX cube is its size (0 = none), then size^3 colours, red fastest. Tetrahedral, like kiln_files::cube.
inline float3 kiln_lut_at(device const uint* t, uint n, uint3 i) {
    uint k = 557191u + ((i.z * n + i.y) * n + i.x) * 3u;
    return float3(as_type<float>(t[k]), as_type<float>(t[k + 1u]), as_type<float>(t[k + 2u]));
}

inline float3 kiln_lut(float3 c, device const uint* t) {
    uint n = t[557190u];
    if (n < 2u) return c;
    float3 p = clamp(c, 0.0f, 1.0f) * float(n - 1u);
    uint3 i = min(uint3(p), uint3(n - 2u));
    float3 f = p - float3(i);
    // from the near corner to the far one, first along the axis with the largest part, last along the smallest
    uint3 first = (f.x >= f.y && f.x >= f.z) ? uint3(1u, 0u, 0u) : (f.y >= f.z ? uint3(0u, 1u, 0u) : uint3(0u, 0u, 1u));
    uint3 last = (f.z <= f.x && f.z <= f.y) ? uint3(0u, 0u, 1u) : (f.y <= f.x ? uint3(0u, 1u, 0u) : uint3(1u, 0u, 0u));
    float hi = max(f.x, max(f.y, f.z));
    float lo = min(f.x, min(f.y, f.z));
    float mid = f.x + f.y + f.z - hi - lo;
    return (1.0f - hi) * kiln_lut_at(t, n, i)
        + (hi - mid) * kiln_lut_at(t, n, i + first)
        + (mid - lo) * kiln_lut_at(t, n, i + uint3(1u, 1u, 1u) - last)
        + lo * kiln_lut_at(t, n, i + uint3(1u, 1u, 1u));
}

// Scene colour to display colour: tone mapping, sRGB curve, colour table.
inline float3 kiln_view(float3 c, int mode, device const uint* t) {
    return kiln_lut(lin_to_srgb3(gpu_tonemap(c, mode, t)), t);
}

inline float4 fetch_rt_hdr(device const GpuPixelOut* src, uint sw, uint sh, int x, int y) {
    uint cx = uint(clamp(x, 0, int(sw) - 1));
    uint cy = uint(clamp(y, 0, int(sh) - 1));
    return src[cy * sw + cx].beauty_alpha;
}

kernel void kernel_tonemap_cas(
    device const GpuPixelOut* src [[buffer(0)]],
    device const GpuPostParams* pp_ptr [[buffer(1)]],
    device uchar4* dst_rgba [[buffer(2)]],
    device const uint* filmic_table [[buffer(3)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuPostParams pp = *pp_ptr;
    uint sw = pp.dims.x, sh = pp.dims.y, dw = pp.dims.z, dh = pp.dims.w;
    if (gid.x >= dw || gid.y >= dh) return;
    float exp_s = pp.tone_opts.x;
    float sharp = pp.tone_opts.y;
    int mode = int(pp.tone_opts.w + 0.5f);

    // Map dst pixel -> src coordinate (bilinear if scaled, exact if 1:1)
    float u = (float(gid.x) + 0.5f) * (float(sw) / float(dw)) - 0.5f;
    float v = (float(gid.y) + 0.5f) * (float(sh) / float(dh)) - 0.5f;
    int sx = int(round(u));
    int sy = int(round(v));

    float4 c4;
    if (sw == dw && sh == dh) {
        c4 = src[gid.y * sw + gid.x].beauty_alpha;
    } else {
        int x0 = int(floor(u)), y0 = int(floor(v));
        float tx = clamp(u - float(x0), 0.0f, 1.0f);
        float ty = clamp(v - float(y0), 0.0f, 1.0f);
        float4 a = mix(fetch_rt_hdr(src, sw, sh, x0, y0), fetch_rt_hdr(src, sw, sh, x0 + 1, y0), tx);
        float4 b = mix(fetch_rt_hdr(src, sw, sh, x0, y0 + 1), fetch_rt_hdr(src, sw, sh, x0 + 1, y0 + 1), tx);
        c4 = mix(a, b, ty);
    }

    // kiln patch k116: files hold the colour by itself, not mixed with black by its alpha (Blender's PNG)
    if (pp.tone_opts.z > 0.5f && c4.w > 1e-4f) c4.xyz /= min(c4.w, 1.0f);
    float3 col = kiln_view(c4.xyz * exp_s, mode, filmic_table);

    // Optional Contrast-Adaptive Sharpening (AMD FidelityFX CAS 5-tap in sRGB space)
    if (sharp > 1e-3f) {
        float3 n_c = kiln_view(fetch_rt_hdr(src, sw, sh, sx, sy - 1).xyz * exp_s, mode, filmic_table);
        float3 s_c = kiln_view(fetch_rt_hdr(src, sw, sh, sx, sy + 1).xyz * exp_s, mode, filmic_table);
        float3 w_c = kiln_view(fetch_rt_hdr(src, sw, sh, sx - 1, sy).xyz * exp_s, mode, filmic_table);
        float3 e_c = kiln_view(fetch_rt_hdr(src, sw, sh, sx + 1, sy).xyz * exp_s, mode, filmic_table);
        float3 mn = min(col, min(min(n_c, s_c), min(w_c, e_c)));
        float3 mx = max(col, max(max(n_c, s_c), max(w_c, e_c)));
        float3 amp = clamp(min(mn, 1.0f - mx) / max(mx, float3(1e-4f)), 0.0f, 1.0f);
        float3 w_cas = sqrt(amp) * (-mix(0.125f, 0.20f, clamp(sharp, 0.0f, 1.0f)));
        col = clamp((col + (n_c + s_c + w_c + e_c) * w_cas) / max(1.0f + 4.0f * w_cas, float3(1e-4f)), 0.0f, 1.0f);
    }

    float a_out = (pp.tone_opts.z > 0.5f) ? clamp(c4.w, 0.0f, 1.0f) : 1.0f;
    float ign = fract(52.9829189f * fract(0.06711056f * float(gid.x) + 0.00583715f * float(gid.y))) - 0.5f;
    float4 q = clamp(float4(col, a_out) * 255.0f + float4(ign, ign, ign, 0.5f), 0.0f, 255.0f);
    dst_rgba[gid.y * dw + gid.x] = uchar4(uchar(q.x), uchar(q.y), uchar(q.z), uchar(q.w));
}

// ── KERNEL 4 & 5: MetalSR v6 Neural Super Resolution (`552 B` trained half4 MLP + Wronski + Jimenez + Hasinoff + Edge Lock) ──
inline half4 sr_silu4(half4 x) {
    return x / (half4(1.0h) + exp(-clamp(x, half4(-8.0h), half4(8.0h))));
}

inline float3 rgb_to_ycocg(float3 c) {
    return float3(
         0.25f * c.r + 0.5f * c.g + 0.25f * c.b,
         0.5f  * c.r              - 0.5f * c.b,
        -0.25f * c.r + 0.5f * c.g - 0.25f * c.b
    );
}

inline float3 ycocg_to_rgb(float3 ycc) {
    float t = ycc.x - ycc.z;
    return float3(t + ycc.y, ycc.x + ycc.z, t - ycc.y);
}

inline float3 karis_fwd(float3 c) { return c / (1.0f + max(luma(c), 0.0f)); }
inline float3 karis_inv(float3 c) { return c / max(1.0f - max(luma(c), 0.0f), 1e-4f); }
inline float3 safe_log_hdr(float3 x) { return log2(1.0f + clamp(x, float3(0.0f), float3(1024.0f))); }

inline float4 sample_h4_bilinear(device const half4* buf, uint w, uint h, float2 uv) {
    float2 p = uv * float2(w, h) - 0.5f;
    int2 i0 = clamp(int2(floor(p)), int2(0), int2(w - 1u, h - 1u));
    int2 i1 = min(i0 + int2(1), int2(w - 1u, h - 1u));
    float2 fr = clamp(p - float2(i0), 0.0f, 1.0f);
    float4 c00 = float4(buf[uint(i0.y) * w + uint(i0.x)]);
    float4 c10 = float4(buf[uint(i0.y) * w + uint(i1.x)]);
    float4 c01 = float4(buf[uint(i1.y) * w + uint(i0.x)]);
    float4 c11 = float4(buf[uint(i1.y) * w + uint(i1.x)]);
    return mix(mix(c00, c10, fr.x), mix(c01, c11, fr.x), fr.y);
}

inline float4 sample_h4_catmull_rom(device const half4* buf, uint w, uint h, float2 uv) {
    float2 sz = float2(w, h);
    float2 sp = uv * sz;
    float2 tc1 = floor(sp - 0.5f) + 0.5f;
    float2 f = sp - tc1;
    float2 f2 = f * f, f3 = f2 * f;
    float2 w0 = f2 - 0.5f * (f3 + f);
    float2 w1 = 1.5f * f3 - 2.5f * f2 + 1.0f;
    float2 w3 = 0.5f * (f3 - f2);
    float2 w2 = 1.0f - w0 - w1 - w3;
    float2 w12 = w1 + w2;
    float2 tc0 = (tc1 - 1.0f) / sz;
    float2 tc3 = (tc1 + 2.0f) / sz;
    float2 tc12 = (tc1 + w2 / max(w12, float2(1e-5f))) / sz;
    float4 r = sample_h4_bilinear(buf, w, h, float2(tc12.x, tc0.y))  * (w12.x * w0.y)
             + sample_h4_bilinear(buf, w, h, float2(tc0.x,  tc12.y)) * (w0.x  * w12.y)
             + sample_h4_bilinear(buf, w, h, float2(tc12.x, tc12.y)) * (w12.x * w12.y)
             + sample_h4_bilinear(buf, w, h, float2(tc3.x,  tc12.y)) * (w3.x  * w12.y)
             + sample_h4_bilinear(buf, w, h, float2(tc12.x, tc3.y))  * (w12.x * w3.y);
    float ws = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return max(r / max(ws, 1e-5f), float4(0.0f));
}

inline float3 sample_po_karis_bilinear(device const GpuPixelOut* buf, uint w, uint h, float2 pos_px) {
    float2 p = pos_px - 0.5f;
    int2 i0 = clamp(int2(floor(p)), int2(0), int2(w - 1u, h - 1u));
    int2 i1 = min(i0 + int2(1), int2(w - 1u, h - 1u));
    float2 fr = clamp(p - float2(i0), 0.0f, 1.0f);
    float3 c00 = karis_fwd(buf[uint(i0.y) * w + uint(i0.x)].beauty_alpha.xyz);
    float3 c10 = karis_fwd(buf[uint(i0.y) * w + uint(i1.x)].beauty_alpha.xyz);
    float3 c01 = karis_fwd(buf[uint(i1.y) * w + uint(i0.x)].beauty_alpha.xyz);
    float3 c11 = karis_fwd(buf[uint(i1.y) * w + uint(i1.x)].beauty_alpha.xyz);
    return mix(mix(c00, c10, fr.x), mix(c01, c11, fr.x), fr.y);
}

kernel void kernel_sr_analysis(
    constant GpuNeuralParams& u [[buffer(0)]],
    constant SRControllerWeights& W [[buffer(1)]],
    device const GpuPixelOut* curr_po [[buffer(2)]],
    device const float2* curr_mv [[buffer(3)]],
    device const half4* prev_hist [[buffer(4)]],
    device const float4* prev_nd [[buffer(5)]],
    device half4* out_ctrl0 [[buffer(6)]],
    device half4* out_ctrl1 [[buffer(7)]],
    device half4* out_ycc_m1 [[buffer(8)]],
    device half4* out_ycc_sig [[buffer(9)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint iw = u.dims.x, ih = u.dims.y, ow = u.dims.z, oh = u.dims.w;
    if (gid.x >= iw || gid.y >= ih) return;
    uint idx = gid.y * iw + gid.x;
    int2 mx = int2(int(iw) - 1, int(ih) - 1);
    int2 base = int2(gid);
    float2 inSize = float2(iw, ih);
    float2 uv = (float2(gid) + 0.5f) / inSize;

    float tapL[9];
    float3 centerHDR = curr_po[idx].beauty_alpha.xyz;
    float3 centerK = karis_fwd(centerHDR);
    float bestD = 1e30f, worstD = 0.0f;
    int2 bestC = base;
    float3 yccM1 = float3(0.0f), yccM2 = float3(0.0f);
    float yMin = 1e9f, yMax = -1e9f;

    int k = 0;
    for (int dy = -1; dy <= 1; ++dy) {
        for (int dx = -1; dx <= 1; ++dx) {
            int2 p = clamp(base + int2(dx, dy), int2(0), mx);
            GpuPixelOut po = curr_po[uint(p.y) * iw + uint(p.x)];
            float d = min(po.normal_depth.w, 1e6f);
            if (d < bestD) { bestD = d; bestC = p; }
            worstD = max(worstD, d);
            float3 ck = karis_fwd(po.beauty_alpha.xyz);
            tapL[k] = luma(ck);
            float3 yc = rgb_to_ycocg(ck);
            yccM1 += yc; yccM2 += yc * yc;
            yMin = min(yMin, yc.x);
            yMax = max(yMax, yc.x);
            k++;
        }
    }
    yccM1 /= 9.0f;
    float3 yccSig = sqrt(max(yccM2 / 9.0f - yccM1 * yccM1, float3(0.0f)));

    // Wronski 2x2 Luminance Structure Tensor J
    float gx0 = (tapL[2] + 2.0f * tapL[5] + tapL[8]) - (tapL[0] + 2.0f * tapL[3] + tapL[6]);
    float gy0 = (tapL[6] + 2.0f * tapL[7] + tapL[8]) - (tapL[0] + 2.0f * tapL[1] + tapL[2]);
    float gxL = tapL[4] - tapL[3], gxR = tapL[5] - tapL[4];
    float gyT = tapL[4] - tapL[1], gyB = tapL[7] - tapL[4];
    float Jxx = 0.25f * gx0 * gx0 + 0.5f * (gxL * gxL + gxR * gxR);
    float Jyy = 0.25f * gy0 * gy0 + 0.5f * (gyT * gyT + gyB * gyB);
    float Jxy = 0.25f * gx0 * gy0 + 0.25f * ((gxL + gxR) * (gyT + gyB));

    float tr = Jxx + Jyy;
    float disc = sqrt(max((Jxx - Jyy) * (Jxx - Jyy) + 4.0f * Jxy * Jxy, 0.0f));
    float lam1 = 0.5f * (tr + disc);
    float lam2 = max(0.5f * (tr - disc), 0.0f);
    float aniso = clamp((lam1 - lam2) / (lam1 + lam2 + 1e-4f), 0.0f, 1.0f);
    float anisoEff = aniso * smoothstep(0.0015f, 0.035f, lam1);
    float2 eigDir = (disc > 1e-6f)
        ? normalize(float2(2.0f * Jxy, (lam1 - Jxx) * 2.0f + select(1e-7f, -1e-7f, lam1 < Jxx)))
        : float2(1.0f, 0.0f);
    if (abs(Jxy) < 1e-6f) eigDir = (Jxx >= Jyy) ? float2(1.0f, 0.0f) : float2(0.0f, 1.0f);
    if (eigDir.x < 0.0f || (abs(eigDir.x) < 1e-4f && eigDir.y < 0.0f)) eigDir = -eigDir;

    bool isEdge = (worstD - bestD) > max(0.14f * bestD, 0.08f);
    uint bestIdx = uint(bestC.y) * iw + uint(bestC.x);
    float2 mvPx = curr_mv[isEdge ? bestIdx : idx];
    float2 prevUV = uv + mvPx / inSize;
    float dCenter = isEdge ? bestD : min(curr_po[idx].normal_depth.w, 1e6f);
    float3 nCenter = normalize(curr_po[isEdge ? bestIdx : idx].normal_depth.xyz + float3(1e-5f));

    bool valid = (u.jit_flags.z < 0.5f) && all(prevUV >= 0.0f) && all(prevUV <= 1.0f);
    float3 histHDR = centerHDR;
    float histConf = 0.0f, depthDisocc = 2.0f, normDisocc = 1.0f;
    if (valid) {
        float4 h4 = sample_h4_bilinear(prev_hist, ow, oh, prevUV);
        histHDR = h4.rgb;
        histConf = clamp(h4.a, 0.0f, 16.0f);
        int2 pi = clamp(int2(floor(prevUV * inSize)), int2(0), mx);
        float4 pnd = prev_nd[uint(pi.y) * iw + uint(pi.x)];
        float pd = min(pnd.w, 1e6f);
        float3 pn = normalize(pnd.xyz + float3(1e-5f));
        depthDisocc = clamp((abs(dCenter - pd) / max(0.12f * dCenter, 0.05f)) - 0.50f, 0.0f, 4.0f);
        normDisocc = clamp((1.0f - dot(nCenter, pn)) - 0.06f, 0.0f, 2.0f);
    }

    // Exact trained 12 -> 16 -> 4 half4 Neural TSR Controller (`metal_sr_kpcn.bin`, 552 B)
    float3 currLog = safe_log_hdr(centerHDR);
    float3 histLog = safe_log_hdr(histHDR);
    float3 diffLog = abs(currLog - histLog);
    float mvMag = clamp(length(mvPx) / 8.0f, 0.0f, 4.0f);

    half4 x0 = half4(half(luma(currLog)), half(luma(histLog)), half(luma(diffLog)), half(luma(yccSig)));
    half4 x1 = half4(0.55h, 0.50h, half(histConf / 16.0f), half(anisoEff));
    half4 x2 = half4(half(depthDisocc), half(normDisocc), half(mvMag), half(diffLog.r + diffLog.g + diffLog.b));

    half4 h[4];
    for (int g = 0; g < 4; ++g) {
        int r = g * 4;
        half4 acc;
        acc.x = dot(W.W1[r + 0][0], x0) + dot(W.W1[r + 0][1], x1) + dot(W.W1[r + 0][2], x2);
        acc.y = dot(W.W1[r + 1][0], x0) + dot(W.W1[r + 1][1], x1) + dot(W.W1[r + 1][2], x2);
        acc.z = dot(W.W1[r + 2][0], x0) + dot(W.W1[r + 2][1], x1) + dot(W.W1[r + 2][2], x2);
        acc.w = dot(W.W1[r + 3][0], x0) + dot(W.W1[r + 3][1], x1) + dot(W.W1[r + 3][2], x2);
        h[g] = sr_silu4(acc + W.B1[g]);
    }
    half4 out4;
    out4.x = dot(W.W2[0][0], h[0]) + dot(W.W2[0][1], h[1]) + dot(W.W2[0][2], h[2]) + dot(W.W2[0][3], h[3]);
    out4.y = dot(W.W2[1][0], h[0]) + dot(W.W2[1][1], h[1]) + dot(W.W2[1][2], h[2]) + dot(W.W2[1][3], h[3]);
    out4.z = dot(W.W2[2][0], h[0]) + dot(W.W2[2][1], h[1]) + dot(W.W2[2][2], h[2]) + dot(W.W2[2][3], h[3]);
    out4.w = dot(W.W2[3][0], h[0]) + dot(W.W2[3][1], h[1]) + dot(W.W2[3][2], h[2]) + dot(W.W2[3][3], h[3]);
    out4 += W.B2;

    float alphaScale = mix(0.65f, 1.35f, 1.0f / (1.0f + exp(-float(out4.x))));
    float clampGamma = mix(1.20f, 2.40f, 1.0f / (1.0f + exp(-float(out4.y))));
    float hfWienerK = mix(0.35f, 1.25f, 1.0f / (1.0f + exp(-float(out4.z))));

    float disocc = clamp(depthDisocc * 0.65f + normDisocc * 0.90f, 0.0f, 1.0f);
    float lCurr = max(luma(centerK), 0.04f);
    float lHist = max(luma(karis_fwd(histHDR)), 0.04f);
    float relL = abs(lCurr - lHist) / max(lCurr, lHist);
    float reactiveReset = clamp(max(disocc, smoothstep(0.20f, 0.55f, relL) * 0.85f), 0.0f, 1.0f);

    // MetalSR v6 Sub-Pixel Thin-Edge Lock cue
    float2 mvL = curr_mv[uint(base.y) * iw + uint(max(base.x - 1, 0))];
    float2 mvR = curr_mv[uint(base.y) * iw + uint(min(base.x + 1, mx.x))];
    float2 mvT = curr_mv[uint(max(base.y - 1, 0)) * iw + uint(base.x)];
    float2 mvB = curr_mv[uint(min(base.y + 1, mx.y)) * iw + uint(base.x)];
    float mvVar = length(mvL - mvPx) + length(mvR - mvPx) + length(mvT - mvPx) + length(mvB - mvPx);
    float edgeCue = max(smoothstep(0.0020f, 0.028f, lam1), smoothstep(0.032f, 0.13f, yccSig.x));
    float geoSum = depthDisocc + normDisocc;
    float geoLock = (valid && geoSum < 0.25f) ? (1.0f - smoothstep(0.04f, 0.25f, geoSum)) : 0.0f;
    float meanRelL = abs(max(yccM1.x, 0.04f) - lHist) / max(max(yccM1.x, 0.04f), lHist);
    float edgeLock = clamp(edgeCue * geoLock * (1.0f - smoothstep(0.55f, 2.60f, mvVar)) * (1.0f - smoothstep(0.18f, 0.42f, meanRelL)), 0.0f, 1.0f);

    out_ctrl0[idx] = half4(half(eigDir.x), half(eigDir.y), half(anisoEff), half(alphaScale));
    out_ctrl1[idx] = half4(half(clampGamma), half(hfWienerK), half(reactiveReset), half(edgeLock));
    out_ycc_m1[idx] = half4(half(yccM1.x), half(yccM1.y), half(yccM1.z), half(yMin));
    out_ycc_sig[idx] = half4(half(yccSig.x), half(yccSig.y), half(yccSig.z), half(yMax));
}

kernel void kernel_sr_resolve(
    constant GpuNeuralParams& u [[buffer(0)]],
    device const GpuPixelOut* curr_po [[buffer(1)]],
    device const float2* curr_mv [[buffer(2)]],
    device const half4* ctrl0_buf [[buffer(3)]],
    device const half4* ctrl1_buf [[buffer(4)]],
    device const half4* ycc_m1_buf [[buffer(5)]],
    device const half4* ycc_sig_buf [[buffer(6)]],
    device const half4* prev_hist [[buffer(7)]],
    device const float4* prev_nd [[buffer(8)]],
    device half4* out_hist [[buffer(9)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint iw = u.dims.x, ih = u.dims.y, ow = u.dims.z, oh = u.dims.w;
    if (gid.x >= ow || gid.y >= oh) return;

    float2 outSize = float2(ow, oh);
    float2 inSize = float2(iw, ih);
    float2 scale = outSize / inSize;
    int2 mx = int2(int(iw) - 1, int(ih) - 1);

    float2 uv = (float2(gid) + 0.5f) / outSize;
    float2 unjitPos = uv * inSize - u.jit_flags.xy;
    float2 unjitUV = unjitPos / inSize;
    int2 base = clamp(int2(floor(unjitPos)), int2(0), mx);

    float4 ctrl0 = sample_h4_bilinear(ctrl0_buf, iw, ih, unjitUV);
    float4 ctrl1 = sample_h4_bilinear(ctrl1_buf, iw, ih, unjitUV);
    float4 yccM1Min = sample_h4_bilinear(ycc_m1_buf, iw, ih, unjitUV);
    float4 yccSigMax = sample_h4_bilinear(ycc_sig_buf, iw, ih, unjitUV);

    float2 edgeNormal = ctrl0.xy;
    float enLen = length(edgeNormal);
    edgeNormal = (enLen > 1e-4f) ? (edgeNormal / enLen) : float2(1.0f, 0.0f);
    float2 edgeTangent = float2(-edgeNormal.y, edgeNormal.x);
    float anisoEff = clamp(ctrl0.z, 0.0f, 1.0f);
    float alphaScale = clamp(ctrl0.w, 0.50f, 1.55f);
    float clampGamma = clamp(ctrl1.x, 1.10f, 2.50f);
    float hfWienerK = clamp(ctrl1.y, 0.30f, 1.35f);
    float ctrlReset = clamp(ctrl1.z, 0.0f, 1.0f);
    float edgeLock = clamp(ctrl1.w, 0.0f, 1.0f);

    float3 yccM1 = yccM1Min.xyz;
    float yMin = min(yccM1Min.w, yccM1.x);
    float3 yccSig = max(yccSigMax.xyz, float3(0.0f));
    float yMax = max(yccSigMax.w, yccM1.x);

    // Jimenez 5-Tap Catmull-Rom in Karis-weighted HDR space
    float2 tc1 = floor(unjitPos - 0.5f) + 0.5f;
    float2 f = unjitPos - tc1;
    float2 f2 = f * f, f3 = f2 * f;
    float2 w0 = f2 - 0.5f * (f3 + f);
    float2 w1 = 1.5f * f3 - 2.5f * f2 + 1.0f;
    float2 w3 = 0.5f * (f3 - f2);
    float2 w2 = 1.0f - w0 - w1 - w3;
    float2 w12 = w1 + w2;
    float2 tc0Px = tc1 - 1.0f, tc3Px = tc1 + 2.0f;
    float2 tc12Px = tc1 + w2 / max(w12, float2(1e-5f));

    float3 cN = sample_po_karis_bilinear(curr_po, iw, ih, float2(tc12Px.x, tc0Px.y));
    float3 cW = sample_po_karis_bilinear(curr_po, iw, ih, float2(tc0Px.x,  tc12Px.y));
    float3 cC = sample_po_karis_bilinear(curr_po, iw, ih, float2(tc12Px.x, tc12Px.y));
    float3 cE = sample_po_karis_bilinear(curr_po, iw, ih, float2(tc3Px.x,  tc12Px.y));
    float3 cS = sample_po_karis_bilinear(curr_po, iw, ih, float2(tc12Px.x, tc3Px.y));
    float wN = w12.x * w0.y, wW = w0.x * w12.y, wC = w12.x * w12.y, wE = w3.x * w12.y, wS = w12.x * w3.y;
    float3 crK = (cN * wN + cW * wW + cC * wC + cE * wE + cS * wS) / max(wN + wW + wC + wE + wS, 1e-5f);

    float3 crMin = float3(yMin, yccM1.y - 1.8f * yccSig.y, yccM1.z - 1.8f * yccSig.z);
    float3 crMax = float3(yMax, yccM1.y + 1.8f * yccSig.y, yccM1.z + 1.8f * yccSig.z);
    float3 polyK = max(ycocg_to_rgb(clamp(rgb_to_ycocg(max(crK, float3(0.0f))), crMin, crMax)), float3(0.0f));

    // 3-Tap Wronski Directional Edge-Tangent Refinement
    float2 tangStepPx = edgeTangent * 0.52f;
    float3 cT1 = sample_po_karis_bilinear(curr_po, iw, ih, unjitPos + tangStepPx);
    float3 cT2 = sample_po_karis_bilinear(curr_po, iw, ih, unjitPos - tangStepPx);
    float3 tangK = 0.50f * cC + 0.25f * (cT1 + cT2);
    float tangMix = 0.42f * anisoEff * clamp((scale.x - 0.65f) / 0.85f, 0.38f, 1.0f);
    float3 currSpatialK = mix(polyK, tangK, tangMix);
    float3 currSpatial = karis_inv(currSpatialK);

    // Anisotropic Lorentzian sub-pixel proximity weight
    float2 phaseOff = (unjitPos - (floor(unjitPos) + 0.5f)) * scale;
    float dPerp = dot(phaseOff, edgeNormal);
    float dTang = dot(phaseOff, edgeTangent);
    float anisoDist2 = dPerp * dPerp * 1.45f + dTang * dTang * (1.45f / (1.0f + 0.70f * anisoEff));
    float outHitWeight = 1.0f / (1.0f + 1.85f * anisoDist2);

    // 5-tap foreground depth dilation for crisp silhouette MVs
    float bestD = min(curr_po[uint(base.y) * iw + uint(base.x)].normal_depth.w, 1e6f);
    float worstD = bestD;
    int2 bestC = base;
    const int2 offs[4] = { int2(-1, 0), int2(1, 0), int2(0, -1), int2(0, 1) };
    for (int i = 0; i < 4; ++i) {
        int2 p = clamp(base + offs[i], int2(0), mx);
        float d = min(curr_po[uint(p.y) * iw + uint(p.x)].normal_depth.w, 1e6f);
        if (d < bestD) { bestD = d; bestC = p; }
        worstD = max(worstD, d);
    }
    bool isEdge = (worstD - bestD) > max(0.14f * bestD, 0.08f);
    float2 mvPx = curr_mv[uint(bestC.y) * iw + uint(bestC.x)];
    float2 prevUV = uv + mvPx / inSize;
    float dCenter = isEdge ? bestD : min(curr_po[uint(base.y) * iw + uint(base.x)].normal_depth.w, 1e6f);

    bool valid = (u.jit_flags.z < 0.5f) && all(prevUV >= 0.0f) && all(prevUV <= 1.0f);
    float3 finalHDR = currSpatial;
    float newConf = max(outHitWeight, 0.25f);

    if (valid) {
        float4 h4 = sample_h4_catmull_rom(prev_hist, ow, oh, prevUV);
        float3 histHDR = h4.rgb;
        float histConf = clamp(h4.a, 0.0f, 16.0f);

        int2 pi = clamp(int2(floor(prevUV * inSize)), int2(0), mx);
        float pd = min(prev_nd[uint(pi.y) * iw + uint(pi.x)].w, 1e6f);
        float depthDisocc = clamp((abs(dCenter - pd) / max(0.12f * dCenter, 0.05f)) - 0.50f, 0.0f, 1.0f);

        float3 cYcc = rgb_to_ycocg(currSpatialK);
        float3 hYccRaw = rgb_to_ycocg(karis_fwd(histHDR));
        float lumaCurr = max(cYcc.x, 0.04f), lumaHist = max(hYccRaw.x, 0.04f), lumaMean = max(yccM1.x, 0.04f);
        float relDiff = abs(lumaCurr - lumaHist) / max(lumaCurr, lumaHist);
        float meanRelDiff = abs(lumaMean - lumaHist) / max(lumaMean, lumaHist);

        float preDisocc = max(depthDisocc, ctrlReset * 0.85f);
        float lockW = 0.0f;
        if (edgeLock > 0.15f && preDisocc < 0.25f) {
            float confGain = mix(0.45f, 1.0f, clamp((histConf - 0.5f) / 6.0f, 0.0f, 1.0f));
            lockW = smoothstep(0.15f, 0.65f, edgeLock) * (1.0f - smoothstep(0.05f, 0.25f, preDisocc))
                  * (1.0f - smoothstep(0.15f, 0.32f, meanRelDiff)) * confGain;
        }

        // Livingstone asymmetric Y/CoCg clamp + Hasinoff 2-band Wiener temporal merge
        float effGamma = clampGamma + 0.35f * lockW;
        float3 gammaVec = float3(effGamma, effGamma * 1.25f, effGamma * 1.25f);
        float3 vMin = yccM1 - gammaVec * yccSig;
        float3 vMax = yccM1 + gammaVec * yccSig;
        vMin.x = min(max(vMin.x, yMin), yccM1.x);
        vMax.x = max(min(vMax.x, yMax), yccM1.x);
        float3 hYccClamped = clamp(hYccRaw, vMin, vMax);

        float clampDist = length(hYccRaw - hYccClamped);
        float effRelDiff = mix(relDiff, meanRelDiff, 0.72f * lockW);
        float reactive = clamp(smoothstep(0.16f, 0.50f, effRelDiff) + smoothstep(0.05f, 0.22f, clampDist), 0.0f, 1.0f);
        float resetW = clamp(max(preDisocc, reactive * 0.88f), 0.0f, 1.0f);
        float effConf = histConf * (1.0f - resetW);

        float wSample = max(outHitWeight, max(0.07f, resetW * 0.92f)) * alphaScale;
        newConf = min(effConf + wSample, 14.0f);
        float alphaLow = clamp(wSample / max(newConf, 1e-4f), 0.035f, 0.96f);

        float3 currHF = cYcc - yccM1;
        float3 histHF = hYccClamped - yccM1;
        float hfDiff2 = dot(currHF - histHF, currHF - histHF);
        float wienerHF = clamp(hfDiff2 / (hfDiff2 + max(dot(yccSig, yccSig), 1e-4f) * hfWienerK), 0.0f, 0.75f);
        float alphaHigh = clamp(max(alphaLow, wienerHF * max(outHitWeight, 0.25f)), 0.04f, 0.96f);

        float activeLock = (edgeLock > 0.15f && resetW < 0.25f) ? (lockW * (1.0f - resetW * 4.0f)) : 0.0f;
        float lumaSpike = abs(cYcc.x - yccM1.x) / max(yccSig.x + 0.035f, 0.035f);
        float antiFlick = 1.0f - 0.26f * smoothstep(1.10f, 2.35f, lumaSpike) * (1.0f - resetW);
        alphaLow  = clamp(alphaLow  * (1.0f - 0.45f * activeLock) * antiFlick, 0.022f, 0.96f);
        alphaHigh = clamp(alphaHigh * (1.0f - 0.55f * activeLock) * antiFlick, 0.025f, 0.96f);

        float3 mergedLow = mix(hYccClamped, cYcc, alphaLow);
        float3 mergedHigh = mix(histHF, currHF, alphaHigh);
        float3 mergedYcc = clamp(yccM1 + mix(mergedLow - yccM1, mergedHigh, 0.55f), min(cYcc, hYccClamped), max(cYcc, hYccClamped));
        finalHDR = karis_inv(max(ycocg_to_rgb(mergedYcc), float3(0.0f)));
    }

    out_hist[gid.y * ow + gid.x] = half4(half3(clamp(finalHDR, 0.0f, 32.0f)), half(newConf));
}

kernel void kernel_copy_prev_nd(
    constant GpuNeuralParams& u [[buffer(0)]],
    device const GpuPixelOut* curr_po [[buffer(1)]],
    device float4* prev_nd [[buffer(2)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint iw = u.dims.x, ih = u.dims.y;
    if (gid.x >= iw || gid.y >= ih) return;
    uint idx = gid.y * iw + gid.x;
    prev_nd[idx] = curr_po[idx].normal_depth;
}

kernel void kernel_tonemap_cas_sr(
    device const half4* src_sr [[buffer(0)]],
    device const GpuPostParams* pp_ptr [[buffer(1)]],
    device uchar4* dst_rgba [[buffer(2)]],
    device const uint* filmic_table [[buffer(3)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuPostParams pp = *pp_ptr;
    uint dw = pp.dims.z, dh = pp.dims.w;
    if (gid.x >= dw || gid.y >= dh) return;
    float exp_s = pp.tone_opts.x;
    float sharp = pp.tone_opts.y;
    int mode = int(pp.tone_opts.w + 0.5f);
    int ix = int(gid.x), iy = int(gid.y);
    int mw = int(dw) - 1, mh = int(dh) - 1;

    float3 col = kiln_view(float3(src_sr[gid.y * dw + gid.x].rgb) * exp_s, mode, filmic_table);
    if (sharp > 1e-3f) {
        float3 n_c = kiln_view(float3(src_sr[uint(max(iy - 1, 0)) * dw + gid.x].rgb) * exp_s, mode, filmic_table);
        float3 s_c = kiln_view(float3(src_sr[uint(min(iy + 1, mh)) * dw + gid.x].rgb) * exp_s, mode, filmic_table);
        float3 w_c = kiln_view(float3(src_sr[gid.y * dw + uint(max(ix - 1, 0))].rgb) * exp_s, mode, filmic_table);
        float3 e_c = kiln_view(float3(src_sr[gid.y * dw + uint(min(ix + 1, mw))].rgb) * exp_s, mode, filmic_table);
        float3 mn = min(col, min(min(n_c, s_c), min(w_c, e_c)));
        float3 mx = max(col, max(max(n_c, s_c), max(w_c, e_c)));
        float3 amp = clamp(min(mn, 1.0f - mx) / max(mx, float3(1e-4f)), 0.0f, 1.0f);
        float3 w_cas = sqrt(amp) * (-mix(0.125f, 0.20f, clamp(sharp, 0.0f, 1.0f)));
        col = clamp((col + (n_c + s_c + w_c + e_c) * w_cas) / max(1.0f + 4.0f * w_cas, float3(1e-4f)), 0.0f, 1.0f);
    }
    float ign = fract(52.9829189f * fract(0.06711056f * float(gid.x) + 0.00583715f * float(gid.y))) - 0.5f;
    float3 q = clamp(col * 255.0f + ign, 0.0f, 255.0f);
    dst_rgba[gid.y * dw + gid.x] = uchar4(uchar(q.x), uchar(q.y), uchar(q.z), 255u);
}

// ── KERNELS 6–9: MetalRR v7 Ray Reconstruction (`7,080 B` 5-Bank Multi-Scale Diffuse + Specular KPCN + `65,536`-slot SHaRC) ──
inline void eval_kpcn_mlp(
    constant KPCNWeights& W,
    half4 x0, half4 x1, half4 x2, half4 x3,
    thread float outF[12]
) {
    half4 h[6];
    for (int g = 0; g < 6; ++g) {
        int r = g * 4;
        half4 acc;
        acc.x = dot(W.W1[r+0][0], x0) + dot(W.W1[r+0][1], x1) + dot(W.W1[r+0][2], x2) + dot(W.W1[r+0][3], x3);
        acc.y = dot(W.W1[r+1][0], x0) + dot(W.W1[r+1][1], x1) + dot(W.W1[r+1][2], x2) + dot(W.W1[r+1][3], x3);
        acc.z = dot(W.W1[r+2][0], x0) + dot(W.W1[r+2][1], x1) + dot(W.W1[r+2][2], x2) + dot(W.W1[r+2][3], x3);
        acc.w = dot(W.W1[r+3][0], x0) + dot(W.W1[r+3][1], x1) + dot(W.W1[r+3][2], x2) + dot(W.W1[r+3][3], x3);
        h[g] = sr_silu4(acc + W.B1[g]);
    }
    for (int g = 0; g < 3; ++g) {
        int r = g * 4;
        half4 acc;
        acc.x = dot(W.W2[r+0][0], h[0]) + dot(W.W2[r+0][1], h[1]) + dot(W.W2[r+0][2], h[2]) + dot(W.W2[r+0][3], h[3]) + dot(W.W2[r+0][4], h[4]) + dot(W.W2[r+0][5], h[5]);
        acc.y = dot(W.W2[r+1][0], h[0]) + dot(W.W2[r+1][1], h[1]) + dot(W.W2[r+1][2], h[2]) + dot(W.W2[r+1][3], h[3]) + dot(W.W2[r+1][4], h[4]) + dot(W.W2[r+1][5], h[5]);
        acc.z = dot(W.W2[r+2][0], h[0]) + dot(W.W2[r+2][1], h[1]) + dot(W.W2[r+2][2], h[2]) + dot(W.W2[r+2][3], h[3]) + dot(W.W2[r+2][4], h[4]) + dot(W.W2[r+2][5], h[5]);
        acc.w = dot(W.W2[r+3][0], h[0]) + dot(W.W2[r+3][1], h[1]) + dot(W.W2[r+3][2], h[2]) + dot(W.W2[r+3][3], h[3]) + dot(W.W2[r+3][4], h[4]) + dot(W.W2[r+3][5], h[5]);
        acc += W.B2[g];
        outF[r+0] = float(acc.x); outF[r+1] = float(acc.y);
        outF[r+2] = float(acc.z); outF[r+3] = float(acc.w);
    }
}

kernel void kernel_rr_sharc_pre(
    constant GpuNeuralParams& u [[buffer(0)]],
    device half4* world_hash [[buffer(1)]],
    device const GpuPixelOut* curr_po [[buffer(2)]],
    device const half4* in_diff [[buffer(3)]],
    device const half4* in_spec [[buffer(4)]],
    device const float4* wpos [[buffer(5)]],
    device half4* out_diff [[buffer(6)]],
    device half4* out_spec [[buffer(7)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = u.dims.x, h = u.dims.y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;
    int2 mx = int2(int(w) - 1, int(h) - 1);
    int2 base = int2(gid);

    float4 d0f = float4(in_diff[idx]);
    float4 s0f = float4(in_spec[idx]);
    float3 diffIrr = d0f.rgb;
    float3 specIrr = s0f.rgb;
    float rough = clamp(curr_po[idx].albedo_rough.w, 0.0f, 1.0f);

    float3 dm1 = float3(0.0f), dm2 = float3(0.0f);
    float3 sm1 = float3(0.0f), sm2 = float3(0.0f);
    for (int dy = -1; dy <= 1; ++dy) {
        for (int dx = -1; dx <= 1; ++dx) {
            int2 p = clamp(base + int2(dx, dy), int2(0), mx);
            uint pi = uint(p.y) * w + uint(p.x);
            float3 dv = float3(in_diff[pi].rgb);
            float3 sv = float3(in_spec[pi].rgb);
            dm1 += dv; dm2 += dv * dv;
            sm1 += sv; sm2 += sv * sv;
        }
    }
    dm1 /= 9.0f; sm1 /= 9.0f;
    float3 dsd = sqrt(max(dm2 / 9.0f - dm1 * dm1, float3(0.0f)));
    float3 ssd = sqrt(max(sm2 / 9.0f - sm1 * sm1, float3(0.0f)));

    // 3x3 firefly clamp before KPCN & specular filter
    diffIrr = min(diffIrr, dm1 + 3.2f * dsd + 0.30f);
    float sk = mix(3.2f, 2.0f, smoothstep(0.08f, 0.35f, rough));
    specIrr = min(specIrr, sm1 + sk * ssd + 0.22f);

    // 65,536-slot World-Space 3D Hash Irradiance Cache (`SHaRC`-lite, active in multi-frame temporal mode only)
    float4 wp = wpos[idx];
    if (u.jit_flags.z < 0.5f && wp.w > 0.5f) {
        float3 n0 = normalize(curr_po[idx].normal_depth.xyz + float3(1e-5f));
        uint hIdx = world_hash_key(wp.xyz, n0);
        float4 cached = float4(world_hash[hIdx]);
        float spp = max(d0f.a, 1.0f);
        if (cached.a > 1.5f && spp <= 8.0f) {
            float cw = clamp((cached.a / 12.0f) * (1.0f - spp / 12.0f), 0.0f, 0.45f);
            diffIrr = mix(diffIrr, cached.rgb, cw);
        }
        float nw = min(cached.a + 1.0f, 16.0f);
        float upd = (cached.a < 0.5f) ? 1.0f : (1.0f / nw);
        world_hash[hIdx] = half4(half3(clamp(mix(cached.rgb, diffIrr, upd), 0.0f, 24.0f)), half(nw));
    }

    out_diff[idx] = half4(half3(clamp(diffIrr, 0.0f, 24.0f)), half(d0f.a));
    out_spec[idx] = half4(half3(clamp(specIrr, 0.0f, 24.0f)), half(s0f.a));
}

kernel void kernel_rr_kpcn_diffuse(
    constant GpuNeuralParams& u [[buffer(0)]],
    constant KPCNWeights* W [[buffer(1)]],
    device const GpuPixelOut* curr_po [[buffer(2)]],
    device const half4* in_irrad [[buffer(3)]],
    device half4* out_irrad [[buffer(4)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = u.dims.x, h = u.dims.y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;

    int stepSize = max(int(u.jit_flags.w + 0.5f), 1);
    int passIdx = (stepSize <= 1) ? 0 : ((stepSize <= 2) ? 1 : 2);
    float4 c0Full = float4(in_irrad[idx]);
    float3 c0 = c0Full.rgb;
    float histN = c0Full.a;
    GpuPixelOut po0 = curr_po[idx];
    float d0 = min(po0.normal_depth.w, 1e6f);
    if (d0 >= 1e5f) {
        out_irrad[idx] = half4(half3(c0), half(histN));
        return;
    }
    float3 n0 = normalize(po0.normal_depth.xyz + float3(1e-5f));
    float rough = clamp(po0.albedo_rough.w, 0.0f, 1.0f);
    float var0 = max(po0.meta.x, 0.0025f);
    uint oid0 = as_type<uint>(po0.meta.y);

    int2 base = int2(gid);
    int2 mx = int2(int(w) - 1, int(h) - 1);
    float3 tapYcc[9];
    float tapGeo[9], tapDLum[9];
    float3 m1Log = float3(0.0f), m2Log = float3(0.0f);

    float3 c0Ycc = rgb_to_ycocg(c0);
    float l0 = c0Ycc.x;

    int k = 0;
    for (int dy = -1; dy <= 1; ++dy) {
        for (int dx = -1; dx <= 1; ++dx) {
            int2 p = clamp(base + int2(dx, dy) * stepSize, int2(0), mx);
            uint pi = uint(p.y) * w + uint(p.x);
            float3 c1 = float3(in_irrad[pi].rgb);
            GpuPixelOut po1 = curr_po[pi];
            float d1 = min(po1.normal_depth.w, 1e6f);
            float3 n1 = normalize(po1.normal_depth.xyz + float3(1e-5f));
            uint oid1 = as_type<uint>(po1.meta.y);

            float3 ycc1 = rgb_to_ycocg(c1);
            float wD = exp(-abs(d0 - d1) / max(0.06f * d0 * float(stepSize), 0.015f));
            float wN = pow(max(dot(n0, n1), 0.0f), 32.0f);
            float wId = (oid0 == oid1) ? 1.0f : 0.15f;

            tapYcc[k] = ycc1;
            tapGeo[k] = (dx == 0 && dy == 0) ? 1.0f : max(wD * wN * wId, 1e-4f);
            tapDLum[k] = (dx == 0 && dy == 0) ? 0.0f : abs(l0 - ycc1.x);
            float3 lv = safe_log_hdr(c1);
            m1Log += lv; m2Log += lv * lv;
            k++;
        }
    }
    m1Log /= 9.0f;
    float3 sdLog = sqrt(max(m2Log / 9.0f - m1Log * m1Log, float3(0.0f)));

    // Per-scale trained 16 -> 24 -> 12 half4 KPCN (banks 0, 1, 2 for step 1, 2, 4)
    float3 lCurr = safe_log_hdr(c0);
    half4 x0 = half4(half(lCurr.r), half(lCurr.g), half(lCurr.b), half(sqrt(var0)));
    half4 x1 = half4(half(min(histN / 24.0f, 16.0f)), half(float(passIdx) * 0.5f), half(m1Log.r), half(m1Log.g));
    half4 x2 = half4(half(m1Log.b), half(sdLog.r), half(sdLog.g), half(sdLog.b));
    half4 x3 = half4(half(rough), 1.0h, half(min(d0 * 0.1f, 100.0f)), half(min(l0, 24.0f)));

    float outF[12];
    eval_kpcn_mlp(W[passIdx], x0, x1, x2, x3, outF);

    float sigmaLum = max(1.85f * sqrt(var0), 0.09f) * exp(clamp(outF[9], -2.0f, 2.5f));
    float sigmaChr = sigmaLum * 2.3f * exp(clamp(outF[10], -1.5f, 2.0f));
    float geoPow = exp(clamp(outF[11], -1.5f, 1.5f));

    float maxLogit = outF[0];
    for (int i = 1; i < 9; ++i) maxLogit = max(maxLogit, outF[i]);

    float lumOut = 0.0f, lumWSum = 0.0f, chrWSum = 0.0f;
    float2 chrOut = float2(0.0f);
    for (int i = 0; i < 9; ++i) {
        float kPred = exp(clamp(outF[i] - maxLogit, -10.0f, 0.0f));
        float wG = (i == 4) ? 1.0f : pow(tapGeo[i], geoPow);
        float wL = (i == 4) ? 1.0f : exp(-tapDLum[i] / sigmaLum);
        float wC = (i == 4) ? 1.0f : exp(-tapDLum[i] / sigmaChr);
        float wl = kPred * wG * wL;
        float wc = kPred * wG * wC;
        lumOut += tapYcc[i].x * wl;  lumWSum += wl;
        chrOut += tapYcc[i].yz * wc; chrWSum += wc;
    }

    float3 filtered = max(ycocg_to_rgb(float3(lumOut / max(lumWSum, 1e-5f), chrOut / max(chrWSum, 1e-5f))), float3(0.0f));
    out_irrad[idx] = half4(half3(clamp(filtered, 0.0f, 24.0f)), half(histN));
}

kernel void kernel_rr_spec_filter(
    constant GpuNeuralParams& u [[buffer(0)]],
    constant KPCNWeights* W [[buffer(1)]],
    device const GpuPixelOut* curr_po [[buffer(2)]],
    device const half4* in_spec [[buffer(3)]],
    device half4* out_spec [[buffer(4)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = u.dims.x, h = u.dims.y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;

    float4 c0Full = float4(in_spec[idx]);
    float3 c0 = c0Full.rgb;
    float hitDist = c0Full.a;
    GpuPixelOut po0 = curr_po[idx];
    float d0 = min(po0.normal_depth.w, 1e6f);
    float rough = clamp(po0.albedo_rough.w, 0.0f, 1.0f);
    int stepSize = max(int(u.jit_flags.w + 0.5f), 1);
    int passIdx = (stepSize <= 1) ? 3 : 4;

    // Keep mirrors razor-sharp!
    if (d0 >= 1e5f || rough < 0.08f) {
        out_spec[idx] = half4(c0Full);
        return;
    }

    float3 n0 = normalize(po0.normal_depth.xyz + float3(1e-5f));
    float var0 = max(po0.meta.x, 0.002f);
    float physFoot = clamp(rough * rough * (0.45f + 0.55f * min(hitDist, 4.0f)), 0.05f, 1.0f);
    float baseSigmaL = max(1.5f * sqrt(var0) * (0.6f + 1.2f * physFoot), 0.08f);
    float nPow = mix(96.0f, 20.0f, rough);
    float l0 = luma(c0);

    int2 base = int2(gid);
    int2 mx = int2(int(w) - 1, int(h) - 1);
    float3 tapYcc[9];
    float tapGeo[9], tapDLum[9];
    float3 m1Log = float3(0.0f), m2Log = float3(0.0f);

    int k = 0;
    for (int dy = -1; dy <= 1; ++dy) {
        for (int dx = -1; dx <= 1; ++dx) {
            int2 p = clamp(base + int2(dx, dy) * stepSize, int2(0), mx);
            uint pi = uint(p.y) * w + uint(p.x);
            float3 s1 = float3(in_spec[pi].rgb);
            GpuPixelOut po1 = curr_po[pi];
            float d1 = min(po1.normal_depth.w, 1e6f);
            float3 n1 = normalize(po1.normal_depth.xyz + float3(1e-5f));
            float r1 = clamp(po1.albedo_rough.w, 0.0f, 1.0f);
            float wD = exp(-abs(d0 - d1) / max(0.05f * d0 * float(stepSize), 0.015f));
            float wN = pow(max(dot(n0, n1), 0.0f), nPow);
            float wR = exp(-abs(rough - r1) / 0.12f);
            tapYcc[k] = rgb_to_ycocg(s1);
            tapGeo[k] = (dx == 0 && dy == 0) ? 1.0f : max(wD * wN * wR, 1e-4f);
            tapDLum[k] = (dx == 0 && dy == 0) ? 0.0f : abs(l0 - luma(s1));
            float3 lv = safe_log_hdr(s1);
            m1Log += lv; m2Log += lv * lv;
            k++;
        }
    }
    m1Log /= 9.0f;
    float3 sdLog = sqrt(max(m2Log / 9.0f - m1Log * m1Log, float3(0.0f)));

    // Per-scale trained 16 -> 24 -> 12 half4 Specular KPCN (banks 3, 4 for step 1, 2)
    float3 lCurr = safe_log_hdr(c0);
    half4 x0 = half4(half(lCurr.r), half(lCurr.g), half(lCurr.b), half(sqrt(var0)));
    half4 x1 = half4(half(min(hitDist, 8.0f) * 0.125f), half(physFoot), half(m1Log.r), half(m1Log.g));
    half4 x2 = half4(half(m1Log.b), half(sdLog.r), half(sdLog.g), half(sdLog.b));
    half4 x3 = half4(half(rough), half(float(stepSize) * 0.5f), half(min(d0 * 0.1f, 100.0f)), half(min(l0, 24.0f)));

    float outF[12];
    eval_kpcn_mlp(W[passIdx], x0, x1, x2, x3, outF);

    float sigmaL = baseSigmaL * exp(clamp(outF[9], -2.0f, 2.5f));
    float geoPow = exp(clamp(outF[10], -1.5f, 1.5f));
    float sigmaC = sigmaL * exp(clamp(outF[11], -1.5f, 2.5f));

    float maxLogit = outF[0];
    for (int i = 1; i < 9; ++i) maxLogit = max(maxLogit, outF[i]);

    float lumOut = 0.0f, lumWSum = 0.0f, chrWSum = 0.0f;
    float2 chrOut = float2(0.0f);
    for (int i = 0; i < 9; ++i) {
        float kPred = exp(clamp(outF[i] - maxLogit, -10.0f, 0.0f));
        float wG = (i == 4) ? 1.0f : pow(tapGeo[i], geoPow);
        float wL = (i == 4) ? 1.0f : exp(-tapDLum[i] / sigmaL);
        float wC = (i == 4) ? 1.0f : exp(-tapDLum[i] / sigmaC);
        float wl = kPred * wG * wL;
        float wc = kPred * wG * wC;
        lumOut += tapYcc[i].x * wl;  lumWSum += wl;
        chrOut += tapYcc[i].yz * wc; chrWSum += wc;
    }

    float3 filtered = max(ycocg_to_rgb(float3(lumOut / max(lumWSum, 1e-5f), chrOut / max(chrWSum, 1e-5f))), float3(0.0f));
    out_spec[idx] = half4(half3(clamp(filtered, 0.0f, 24.0f)), half(hitDist));
}

kernel void kernel_rr_remod(
    constant GpuNeuralParams& u [[buffer(0)]],
    device const half4* diff_irrad [[buffer(1)]],
    device const half4* spec_irrad [[buffer(2)]],
    device const half4* diff_alb [[buffer(3)]],
    device const half4* spec_alb [[buffer(4)]],
    device const half4* emit_buf [[buffer(5)]],
    device GpuPixelOut* out_buf [[buffer(6)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint w = u.dims.x, h = u.dims.y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;

    float4 da = float4(diff_alb[idx]);
    float4 sa = float4(spec_alb[idx]);
    // Sky/background or delta-lobe (pure mirror/glass/emissive) bypasses denoising verbatim!
    if (da.a < 0.5f || sa.a > 0.5f) return;

    float3 dIrr = float3(diff_irrad[idx].rgb);
    float3 sIrr = float3(spec_irrad[idx].rgb);
    float3 em = float3(emit_buf[idx].rgb);
    float3 beauty = max(dIrr * da.rgb + sIrr * sa.rgb + em, float3(0.0f));
    out_buf[idx].beauty_alpha.xyz = beauty;
}

//@include kiln_mat_eval.metal
//@include kiln_mat_hits.metal
#ifdef KM_PATH
#define KM_PART 3
//@include kiln_mat_path.metal
#undef KM_PART
#endif

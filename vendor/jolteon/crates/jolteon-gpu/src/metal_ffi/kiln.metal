// kiln patch k02/k06: Kiln's own Metal kernels, line-for-line ports of vulkan/kiln/kernel_kiln_deform.slang and
// vulkan/kiln/kernel_kiln_fxaa.slang. Compiled into a separate library with fast math off (metal_ffi/kiln.rs).
// Buffer indices match the Vulkan bindings; dispatches are 2D grids (dispatchThreads) over the same extents.

#include <metal_stdlib>
using namespace metal;

// ---- kernel_kiln_deform: GPU morph targets + linear blend skinning for resident scenes ----
// One dispatch per deformable mesh over a params.dispatch.x-wide grid (vertex = y * width + x).
// Reads the rest pose, adds weighted morph deltas, skins with up to 8 joints, and rewrites the mesh's
// GpuVertex records in place (position, oct-encoded normal / tangent; uv and handedness lanes are kept).

struct KilnVertex {
    float4 pos_u;
    uint4 attr;
};

struct KilnDeformParams {
    uint4 counts;       // vert_count, dst_offset, rest_offset, joint_base
    uint4 morph_flags;  // morph_targets, morph_weight_base, morph_delta_base, flags (1 skinned, 2 normals, 4 tangents)
    uint4 dispatch;     // row width
    uint4 pad;
};

// Same octahedral snorm16x2 packing as upload.rs `oct_encode_snorm16x2` (f32::round = half away from zero).
static uint kiln_oct_encode(float3 n) {
    float l1 = fabs(n.x) + fabs(n.y) + fabs(n.z);
    float inv = l1 > 1e-12f ? 1.0f / l1 : 0.0f;
    float x = n.x * inv;
    float y = n.y * inv;
    if (n.z < 0.0f) {
        float ox = (1.0f - fabs(y)) * (x >= 0.0f ? 1.0f : -1.0f);
        float oy = (1.0f - fabs(x)) * (y >= 0.0f ? 1.0f : -1.0f);
        x = ox;
        y = oy;
    }
    int ix = int(round(clamp(x, -1.0f, 1.0f) * 32767.0f));
    int iy = int(round(clamp(y, -1.0f, 1.0f) * 32767.0f));
    return (uint(ix) & 0xffffu) | ((uint(iy) & 0xffffu) << 16);
}

kernel void kernel_kiln_deform(
    device const KilnDeformParams* params [[buffer(0)]],
    device KilnVertex* verts [[buffer(1)]],
    device const float4* rest [[buffer(2)]],
    device const uint4* joints [[buffer(3)]],
    device const float4* weights [[buffer(4)]],
    device const float4* joint_mats [[buffer(5)]],
    device const float* morph_weights [[buffer(6)]],
    device const float4* morph_deltas [[buffer(7)]],
    uint2 tid [[thread_position_in_grid]])
{
    KilnDeformParams p = params[0];
    uint width = p.dispatch.x;
    if (tid.x >= width) return;
    uint v = tid.y * width + tid.x;
    uint count = p.counts.x;
    if (v >= count) return;
    uint r = p.counts.z + v;
    float3 pos = rest[r * 3 + 0].xyz;
    float3 nrm = rest[r * 3 + 1].xyz;
    float4 tng = rest[r * 3 + 2];
    uint targets = p.morph_flags.x;
    for (uint t = 0; t < targets; t++) {
        float w = morph_weights[p.morph_flags.y + t];
        if (w != 0.0f) {
            uint d = (p.morph_flags.z + t * count + v) * 3;
            pos += w * morph_deltas[d + 0].xyz;
            nrm += w * morph_deltas[d + 1].xyz;
            tng.xyz += w * morph_deltas[d + 2].xyz;
        }
    }
    uint flags = p.morph_flags.w;
    if ((flags & 1u) != 0u) {
        float4 r0 = float4(0.0f);
        float4 r1 = float4(0.0f);
        float4 r2 = float4(0.0f);
        for (uint k = 0; k < 2; k++) {
            uint4 j = joints[r * 2 + k];
            float4 w = weights[r * 2 + k];
            for (uint c = 0; c < 4; c++) {
                if (w[c] != 0.0f) {
                    uint jb = (p.counts.w + j[c]) * 3;
                    r0 += w[c] * joint_mats[jb + 0];
                    r1 += w[c] * joint_mats[jb + 1];
                    r2 += w[c] * joint_mats[jb + 2];
                }
            }
        }
        float4 hp = float4(pos, 1.0f);
        pos = float3(dot(r0, hp), dot(r1, hp), dot(r2, hp));
        nrm = float3(dot(r0.xyz, nrm), dot(r1.xyz, nrm), dot(r2.xyz, nrm));
        tng.xyz = float3(dot(r0.xyz, tng.xyz), dot(r1.xyz, tng.xyz), dot(r2.xyz, tng.xyz));
    }
    uint dst = p.counts.y + v;
    KilnVertex gv = verts[dst];
    gv.pos_u.xyz = pos;
    if ((flags & 2u) != 0u && dot(nrm, nrm) > 1e-20f) {
        gv.attr.x = kiln_oct_encode(normalize(nrm));
    }
    if ((flags & 4u) != 0u && dot(tng.xyz, tng.xyz) > 1e-20f) {
        gv.attr.z = kiln_oct_encode(normalize(tng.xyz));
    }
    verts[dst] = gv;
}

// ---- kernel_kiln_fxaa: FXAA after tonemap + CAS in the resident realtime step ----
// Port of jolteon-cpu `realtime::apply_fxaa_rgba8` (same luma weights, thresholds, sub-pixel blend, u8 rounding).
// src / dst: RGBA8 packed little-endian in one uint per pixel. One thread per pixel over (w, h).

constant float KILN_EDGE_THRESHOLD_MIN = 0.0312f;
constant float KILN_EDGE_THRESHOLD = 0.125f;
constant float KILN_SUBPIX_QUALITY = 0.75f;

static float4 kiln_unpack(uint p) {
    return float4(float(p & 255u), float((p >> 8) & 255u), float((p >> 16) & 255u), float(p >> 24));
}

static float kiln_luma_at(device const uint* src, int x, int y, int w) {
    float4 c = kiln_unpack(src[uint(y * w + x)]);
    return (0.299f * c.x + 0.587f * c.y + 0.114f * c.z) * (1.0f / 255.0f);
}

static uint kiln_sample_bilin(device const uint* src, float fx, float fy, int w, int h) {
    int x0 = clamp(int(floor(fx)), 0, w - 1);
    int y0 = clamp(int(floor(fy)), 0, h - 1);
    int x1 = min(x0 + 1, w - 1);
    int y1 = min(y0 + 1, h - 1);
    float tx = clamp(fx - floor(fx), 0.0f, 1.0f);
    float ty = clamp(fy - floor(fy), 0.0f, 1.0f);
    float4 a = kiln_unpack(src[uint(y0 * w + x0)]) * (1.0f - tx) + kiln_unpack(src[uint(y0 * w + x1)]) * tx;
    float4 b = kiln_unpack(src[uint(y1 * w + x0)]) * (1.0f - tx) + kiln_unpack(src[uint(y1 * w + x1)]) * tx;
    uint4 o = uint4(clamp(a * (1.0f - ty) + b * ty + 0.5f, 0.0f, 255.0f));
    return o.x | (o.y << 8) | (o.z << 16) | (o.w << 24);
}

kernel void kernel_kiln_fxaa(
    device const uint* src [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device uint* dst [[buffer(2)]],
    uint2 tid [[thread_position_in_grid]])
{
    int w = int(params[0].x);
    int h = int(params[0].y);
    int x = int(tid.x);
    int y = int(tid.y);
    if (x >= w || y >= h) return;
    uint i = uint(y * w + x);
    if (w < 4 || h < 4 || x == 0 || y == 0 || x + 1 >= w || y + 1 >= h) {
        dst[i] = src[i];
        return;
    }
    float lm = kiln_luma_at(src, x, y, w);
    float ln = kiln_luma_at(src, x, y - 1, w);
    float ls = kiln_luma_at(src, x, y + 1, w);
    float lw = kiln_luma_at(src, x - 1, y, w);
    float le = kiln_luma_at(src, x + 1, y, w);
    float l_min = min(min(lm, min(ln, ls)), min(lw, le));
    float l_max = max(max(lm, max(ln, ls)), max(lw, le));
    float range = l_max - l_min;
    if (range < max(KILN_EDGE_THRESHOLD_MIN, l_max * KILN_EDGE_THRESHOLD)) {
        dst[i] = src[i];
        return;
    }
    float lnw = kiln_luma_at(src, x - 1, y - 1, w);
    float lne = kiln_luma_at(src, x + 1, y - 1, w);
    float lsw = kiln_luma_at(src, x - 1, y + 1, w);
    float lse = kiln_luma_at(src, x + 1, y + 1, w);
    float edge_h = fabs(lnw - 2.0f * ln + lne) + 2.0f * fabs(lw - 2.0f * lm + le) + fabs(lsw - 2.0f * ls + lse);
    float edge_v = fabs(lnw - 2.0f * lw + lsw) + 2.0f * fabs(ln - 2.0f * lm + ls) + fabs(lne - 2.0f * le + lse);
    bool is_horiz = edge_h >= edge_v;
    float l1 = is_horiz ? ln : lw;
    float l2 = is_horiz ? ls : le;
    float step_sign = fabs(l1 - lm) >= fabs(l2 - lm) ? -1.0f : 1.0f;
    float l_avg = (2.0f * (ln + ls + lw + le) + lnw + lne + lsw + lse) * (1.0f / 12.0f);
    float subpix = clamp(fabs(l_avg - lm) / range, 0.0f, 1.0f);
    float subpix_s = (-2.0f * subpix + 3.0f) * subpix * subpix;
    float offset = subpix_s * subpix_s * KILN_SUBPIX_QUALITY * step_sign;
    float sx = is_horiz ? float(x) : float(x) + offset;
    float sy = is_horiz ? float(y) + offset : float(y);
    dst[i] = kiln_sample_bilin(src, sx, sy, w, h);
}

// ---------------------------------------------------------------------------------------------------------------
// kiln patch k10: final-quality accumulation (vulkan/kiln/kernel_kiln_accum.slang). pix = GpuPixelOut (4 float4,
// beauty first); params[0] = w, h, sample index, sample count; acc = HDR sum.
kernel void kernel_kiln_accum(
    device float4* pix [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device float4* acc [[buffer(2)]],
    uint2 tid [[thread_position_in_grid]]
) {
    uint w = params[0].x;
    uint h = params[0].y;
    if (tid.x >= w || tid.y >= h) return;
    uint i = tid.y * w + tid.x;
    uint s = params[0].z;
    uint n = params[0].w;
    float4 b = pix[i * 4u];
    float4 a = (s == 0u) ? b : acc[i] + b;
    if (s + 1u >= n) {
        pix[i * 4u] = a / float(n);
    } else {
        acc[i] = a;
    }
}

// ---------------------------------------------------------------------------------------------------------------
// kiln patch k08: Blender compositor Glare (Bloom, High) on the HDR beauty (vulkan/kiln/kernel_kiln_bloom_*.slang).

// Bilinear sample with clamp-to-edge at normalised (u, v), as jolteon-cpu postfx::p11_sample.
static inline float3 kiln_bloom_samp(device const float4* src, float u, float v, uint w, uint h) {
    float x = u * float(w) - 0.5f;
    float y = v * float(h) - 0.5f;
    float x0 = floor(x);
    float y0 = floor(y);
    float fx = x - x0;
    float fy = y - y0;
    uint xa = min(uint(max(x0, 0.0f)), w - 1u);
    uint xb = min(uint(max(x0 + 1.0f, 0.0f)), w - 1u);
    uint ya = min(uint(max(y0, 0.0f)), h - 1u);
    uint yb = min(uint(max(y0 + 1.0f, 0.0f)), h - 1u);
    float3 a = src[ya * w + xa].xyz;
    float3 b = src[ya * w + xb].xyz;
    float3 c = src[yb * w + xa].xyz;
    float3 e = src[yb * w + xb].xyz;
    return mix(mix(a, b, fx), mix(c, e, fx), fy);
}

// kiln patch k62: Blender's polynomial smooth minimum (kiln-comp `smooth_min`).
static inline float kiln_smooth_min(float x, float y, float s) {
    if (s == 0.0f) return min(x, y);
    float h = max(s - fabs(x - y), 0.0f) / s;
    return min(x, y) - h * h * s * 0.25f;
}

// Step 1: highlights at full resolution (smooth threshold, optional clamp). params[0].xy = w, h;
// params[1].xyz = threshold, smoothness, maximum (f32 bits).
kernel void kernel_kiln_bloom_prefilter(
    device const float4* pix [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device float4* dst [[buffer(2)]],
    uint2 tid [[thread_position_in_grid]]
) {
    uint w = params[0].x;
    uint h = params[0].y;
    if (tid.x >= w || tid.y >= h) return;
    uint i = tid.y * w + tid.x;
    float3 rgb = max(pix[i * 4u].xyz, float3(0.0f));
    float v = max(rgb.x, max(rgb.y, rgb.z));
    float3 o = float3(0.0f);
    if (v > 0.0f) {
        // kiln patch k62: Blender's highlights (compositor_glare_highlights, kiln-comp `highlights`): the HSV value
        // through an adaptive smooth clamp to [threshold, threshold + maximum], minus the threshold; the smoothness
        // is capped by |threshold| and the clamp range (was a fixed soft knee and a hard maximum).
        float lo = as_type<float>(params[1].x);
        float sm = max(as_type<float>(params[1].y), 0.0f);
        float mx = as_type<float>(params[1].z);
        float hi = (mx > 0.0f) ? lo + mx : 3.0e38f;
        float range = fabs(hi - lo);
        float nv = kiln_smooth_min(hi, -kiln_smooth_min(-lo, -v, min(sm, min(fabs(lo), range))),
                                   min(sm, min(fabs(hi), range))) - lo;
        o = rgb * (nv / v);
    }
    dst[i] = float4(o, 0.0f);
}

static inline float kiln_max3(float3 c) { return max(c.x, max(c.y, c.z)); }

// kiln patch k62: Karis brightness-weighted mean of four taps (alpha 1, so the weight is at most 1/2).
static inline float3 kiln_karis4(float3 a, float3 b, float3 c, float3 d) {
    float4 w = 1.0f / (max(float4(kiln_max3(a), kiln_max3(b), kiln_max3(c), kiln_max3(d)), float4(1.0f)) + 1.0f);
    return (a * w.x + b * w.y + c * w.z + d * w.w) / (w.x + w.y + w.z + w.w);
}

// Step 2: 13-tap downsample (five weighted 4-tap groups, Karis-weighted on the first level).
// params[0] = src w, src h, dst w, dst h; params[1].x = karis.
kernel void kernel_kiln_bloom_down(
    device const float4* src [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device float4* dst [[buffer(2)]],
    uint2 tid [[thread_position_in_grid]]
) {
    uint sw = params[0].x;
    uint sh = params[0].y;
    uint dw = params[0].z;
    uint dh = params[0].w;
    if (tid.x >= dw || tid.y >= dh) return;
    bool karis = params[1].x != 0u;
    float px = 1.0f / float(sw);
    float py = 1.0f / float(sh);
    float u = (float(tid.x) + 0.5f) / float(dw);
    float v = (float(tid.y) + 0.5f) / float(dh);
    float3 c = kiln_bloom_samp(src, u, v, sw, sh);
    float3 uln = kiln_bloom_samp(src, u - px, v + py, sw, sh);
    float3 urn = kiln_bloom_samp(src, u + px, v + py, sw, sh);
    float3 lln = kiln_bloom_samp(src, u - px, v - py, sw, sh);
    float3 lrn = kiln_bloom_samp(src, u + px, v - py, sw, sh);
    float3 lf = kiln_bloom_samp(src, u - 2.0f * px, v, sw, sh);
    float3 rf = kiln_bloom_samp(src, u + 2.0f * px, v, sw, sh);
    float3 uf = kiln_bloom_samp(src, u, v + 2.0f * py, sw, sh);
    float3 df = kiln_bloom_samp(src, u, v - 2.0f * py, sw, sh);
    float3 ulf = kiln_bloom_samp(src, u - 2.0f * px, v + 2.0f * py, sw, sh);
    float3 urf = kiln_bloom_samp(src, u + 2.0f * px, v + 2.0f * py, sw, sh);
    float3 llf = kiln_bloom_samp(src, u - 2.0f * px, v - 2.0f * py, sw, sh);
    float3 lrf = kiln_bloom_samp(src, u + 2.0f * px, v - 2.0f * py, sw, sh);
    // kiln patch k62: Blender's first-level Karis average weighs each tap inside its 4-tap group by
    // 1 / (1 + max(r, g, b, a)) with the highlights' alpha 1 (compositor_glare_bloom_downsample,
    // karis_brightness_weighted_sum; kiln-comp `bloom_down`); the groups mix 1/2 + 4 x 1/8 as they are (was one
    // weight per group average, renormalised).
    float3 g[5];
    if (karis) {
        g[0] = kiln_karis4(uln, urn, lrn, lln);
        g[1] = kiln_karis4(ulf, uf, c, lf);
        g[2] = kiln_karis4(uf, urf, rf, c);
        g[3] = kiln_karis4(c, rf, lrf, df);
        g[4] = kiln_karis4(lf, c, df, llf);
    } else {
        g[0] = (uln + urn + lln + lrn) * 0.25f;
        g[1] = (ulf + uf + lf + c) * 0.25f;
        g[2] = (urf + uf + rf + c) * 0.25f;
        g[3] = (llf + df + lf + c) * 0.25f;
        g[4] = (lrf + df + rf + c) * 0.25f;
    }
    float3 acc = 0.5f * g[0] + 0.125f * (g[1] + g[2] + g[3] + g[4]);
    dst[tid.y * dw + tid.x] = float4(acc, 0.0f);
}

// Step 3: 3x3 tent upsample of the smaller level added onto the bigger one. params[0] = small w, small h, big w,
// big h.
kernel void kernel_kiln_bloom_up(
    device const float4* src [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device float4* dst [[buffer(2)]],
    uint2 tid [[thread_position_in_grid]]
) {
    uint sw = params[0].x;
    uint sh = params[0].y;
    uint bw = params[0].z;
    uint bh = params[0].w;
    if (tid.x >= bw || tid.y >= bh) return;
    // kiln patch k62: tent taps one OUTPUT pixel apart, as Blender's compositor_glare_bloom_upsample (was one
    // pixel of the smaller level: a glow twice as wide per level).
    float px = 1.0f / float(bw);
    float py = 1.0f / float(bh);
    float u = (float(tid.x) + 0.5f) / float(bw);
    float v = (float(tid.y) + 0.5f) / float(bh);
    float3 acc = float3(0.0f);
    for (int dy = -1; dy <= 1; ++dy) {
        for (int dx = -1; dx <= 1; ++dx) {
            float wt = float((2 - abs(dx)) * (2 - abs(dy))) / 16.0f;
            acc += kiln_bloom_samp(src, u + float(dx) * px, v + float(dy) * py, sw, sh) * wt;
        }
    }
    uint i = tid.y * bw + tid.x;
    dst[i] = float4(dst[i].xyz + acc, 0.0f);
}

// Step 4: last up-add (level 1 onto level 0) fused with the normalise, saturation, tint and strength, added onto the
// beauty. params[0] = w, h, level-1 w, level-1 h (0 = no level 1); params[1].xyz = strength, saturation, 1/chain;
// params[2].xyz = tint.
kernel void kernel_kiln_bloom_apply(
    device const float4* src [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device float4* pix [[buffer(2)]],
    device const float4* lo [[buffer(3)]],
    uint2 tid [[thread_position_in_grid]]
) {
    uint w = params[0].x;
    uint h = params[0].y;
    if (tid.x >= w || tid.y >= h) return;
    uint i = tid.y * w + tid.x;
    float3 q = src[i].xyz;
    uint sw = params[0].z;
    uint sh = params[0].w;
    if (sw > 0u && sh > 0u) {
        // kiln patch k62: taps one output pixel apart (Blender's upsample).
        float px = 1.0f / float(w);
        float py = 1.0f / float(h);
        float u = (float(tid.x) + 0.5f) / float(w);
        float v = (float(tid.y) + 0.5f) / float(h);
        for (int dy = -1; dy <= 1; ++dy) {
            for (int dx = -1; dx <= 1; ++dx) {
                float wt = float((2 - abs(dx)) * (2 - abs(dy))) / 16.0f;
                q += kiln_bloom_samp(lo, u + float(dx) * px, v + float(dy) * py, sw, sh) * wt;
            }
        }
    }
    q *= as_type<float>(params[1].z);
    float sat = as_type<float>(params[1].y);
    if (fabs(sat - 1.0f) > 1e-6f) {
        float mx = max(q.x, max(q.y, q.z));
        q = mx - (mx - q) * sat;
    }
    float3 tint = float3(as_type<float>(params[2].x), as_type<float>(params[2].y), as_type<float>(params[2].z));
    float4 b = pix[i * 4u];
    b.xyz += q * tint * as_type<float>(params[1].x);
    pix[i * 4u] = b;
}

// ---------------------------------------------------------------------------------------------------------------
// kiln patch k11: post-process depth of field (vulkan/kiln/kernel_kiln_dof_*.slang).

// CoC: rgb + signed circle-of-confusion radius in pixels. params[0].xy = w, h; params[1] = lens radius, focus
// distance, half width and half height at distance 1 (f32 bits); params[2].x = max radius px.
kernel void kernel_kiln_dof_coc(
    device const float4* pix [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device float4* prep [[buffer(2)]],
    uint2 tid [[thread_position_in_grid]]
) {
    uint w = params[0].x;
    uint h = params[0].y;
    if (tid.x >= w || tid.y >= h) return;
    uint i = tid.y * w + tid.x;
    float lens_r = as_type<float>(params[1].x);
    float zf = max(as_type<float>(params[1].y), 1e-4f);
    float hw = as_type<float>(params[1].z);
    float hh = as_type<float>(params[1].w);
    float max_r = as_type<float>(params[2].x);
    float t = min(pix[i * 4u + 2u].w, 1e6f);
    // kiln patch k93: params[2].y = 0 perspective, 1 orthographic (hw = half width in m), else a lens that focuses at
    // a distance; .zw = shift
    uint kind = params[2].y;
    float nx = (2.0f * (float(tid.x) + 0.5f) / float(w) - 1.0f + 2.0f * as_type<float>(params[2].z)) * hw;
    float ny = (1.0f - 2.0f * (float(tid.y) + 0.5f) / float(h) + 2.0f * as_type<float>(params[2].w)) * hh;
    float z = kind == 0u ? t / sqrt(1.0f + nx * nx + ny * ny) : t;
    // blur radius in the focus plane (world units) -> pixels at the focus distance
    float per = float(w) / (2.0f * hw * zf);
    float coc = lens_r * (z - zf) / (kind == 1u ? 1.0f : max(z, 1e-4f)) * per;
    coc = clamp(coc, -max_r, max_r);
    // kiln patch k88: an anti-aliased edge pixel holds some light of the surface next to it but only one depth. With
    // the blur radius of the background it would throw the light of a sharp bright object around as a dotted ring:
    // it takes the radius of the nearest surface in its 3 x 3 pixels when that is sharper.
    float zn = z;
    for (int k = 0; k < 9; ++k) {
        int x = clamp(int(tid.x) + k % 3 - 1, 0, int(w) - 1);
        int y = clamp(int(tid.y) + k / 3 - 1, 0, int(h) - 1);
        zn = min(zn, pix[(uint(y) * w + uint(x)) * 4u + 2u].w / (kind == 0u ? sqrt(1.0f + nx * nx + ny * ny) : 1.0f));
    }
    float coc_n = clamp(lens_r * (zn - zf) / (kind == 1u ? 1.0f : max(zn, 1e-4f)) * per, -max_r, max_r);
    if (fabs(coc_n) < fabs(coc)) coc = coc_n;
    prep[i] = float4(pix[i * 4u].xyz, coc);
}

// Tile max of |CoC| over 16 x 16 pixels. params[0] = w, h, tiles x, tiles y.
kernel void kernel_kiln_dof_tile(
    device const float4* prep [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device float4* tiles [[buffer(2)]],
    uint2 tid [[thread_position_in_grid]]
) {
    uint w = params[0].x;
    uint h = params[0].y;
    uint tw = params[0].z;
    uint th = params[0].w;
    if (tid.x >= tw || tid.y >= th) return;
    float m = 0.0f;
    uint y1 = min(tid.y * 16u + 16u, h);
    uint x1 = min(tid.x * 16u + 16u, w);
    for (uint y = tid.y * 16u; y < y1; ++y) {
        for (uint x = tid.x * 16u; x < x1; ++x) {
            m = max(m, fabs(prep[y * w + x].w));
        }
    }
    tiles[tid.y * tw + tid.x] = float4(m, 0.0f, 0.0f, 0.0f);
}

// kiln patch k93: `o` (right, up) as a part of an aperture of radius 1 with `blades` straight edges: 1 on its edge.
// The first edge faces `turn` (Cycles' regular_polygon_sample).
static inline float aperture_edge(float2 o, float r, uint blades, float turn) {
    if (blades < 3u) return r;
    float s = 6.28318531f / float(blades);
    float t = atan2(o.y, o.x) - turn;
    t -= s * rint(t / s);
    return r * cos(t) / cos(0.5f * s);
}

// kiln patch k142: cos and sin of q * 2.39996323 (the golden angle)
constant float2 KILN_SPIRAL[96] = {
    float2(1.0f, 0.0f), float2(-0.737368822f, 0.675490379f), float2(0.087425545f, -0.996171057f), float2(0.608439267f, 0.79360044f),
    float2(-0.984713554f, -0.174181595f), float2(0.843755186f, -0.536728203f), float2(-0.259603322f, 0.965715349f), float2(-0.460907787f, -0.887448013f),
    float2(0.939321518f, 0.343037963f), float2(-0.924345315f, 0.381556928f), float2(0.423845619f, -0.90573442f), float2(0.29928413f, 0.954164028f),
    float2(-0.865212202f, -0.501405835f), float2(0.976675391f, -0.214721262f), float2(-0.575128019f, 0.818063438f), float2(-0.128512248f, -0.991707921f),
    float2(0.764649928f, 0.644445896f), float2(-0.999145985f, 0.041319102f), float2(0.708828628f, -0.705380738f), float2(-0.046190467f, 0.99893266f),
    float2(-0.640709758f, -0.767783165f), float2(0.991069496f, 0.133346319f), float2(-0.820858061f, 0.571132302f), float2(0.219480991f, -0.975616753f),
    float2(0.497184396f, 0.867644906f), float2(-0.952693939f, -0.303931266f), float2(0.907789588f, -0.419425935f), float2(-0.386057764f, 0.922474623f),
    float2(-0.338455528f, -0.940982401f), float2(0.885190964f, 0.465227842f), float2(-0.966969192f, 0.254893243f), float2(0.540835202f, -0.841128588f),
    float2(0.169378981f, 0.985551f), float2(-0.790624857f, -0.612300873f), float2(0.996585488f, -0.082567632f), float2(-0.679077566f, 0.734066486f),
    float2(0.004876018f, -0.999988139f), float2(0.671886742f, 0.740653932f), float2(-0.995732903f, -0.092282332f), float2(0.796558321f, -0.604561687f),
    float2(-0.178981945f, 0.983852386f), float2(-0.5326069f, -0.84636277f), float2(0.964437544f, 0.264310926f), float2(-0.88968575f, 0.456573397f),
    float2(0.347615808f, -0.937637031f), float2(0.377043515f, 0.926195562f), float2(-0.903656185f, -0.428258687f), float2(0.9556126f, -0.294626206f),
    float2(-0.505615354f, 0.862758994f), float2(-0.209960148f, -0.977709949f), float2(0.815251589f, 0.579106987f), float2(-0.992322266f, 0.123678923f),
    float2(0.648163795f, -0.761500955f), float2(0.036450572f, 0.999335468f), float2(-0.70191884f, -0.712256968f), float2(0.998695731f, 0.051056921f),
    float2(-0.77089572f, 0.636961401f), float2(0.138173416f, -0.990408063f), float2(0.567126095f, 0.823630989f), float2(-0.974535823f, -0.224231794f),
    float2(0.870058894f, -0.492947817f), float2(-0.308573008f, 0.951200664f), float2(-0.414994538f, -0.909823895f), float2(0.920581222f, 0.39055118f),
    float2(-0.942621529f, 0.333863258f), float2(0.46953851f, -0.88291198f), float2(0.250175238f, 0.968200564f), float2(-0.838481426f, -0.54493016f),
    float2(0.986365199f, -0.164571404f), float2(-0.61614871f, 0.787629843f), float2(-0.077707283f, -0.996976197f), float2(0.730746567f, 0.682648838f),
    float2(-0.999952435f, -0.009751921f), float2(0.74392122f, -0.66826731f), float2(-0.097136445f, 0.995271087f), float2(-0.600670457f, -0.79949671f),
    float2(0.982967913f, 0.183777109f), float2(-0.848949671f, 0.528473675f), float2(0.269010395f, -0.963137269f), float2(0.452229857f, 0.891901433f),
    float2(-0.935930908f, -0.35218361f), float2(0.928022981f, -0.372522861f), float2(-0.432659835f, 0.901557267f), float2(-0.289963126f, -0.957037807f),
    float2(0.860279441f, 0.509822726f), float2(-0.978723645f, 0.20518285f), float2(0.583081484f, -0.812413692f), float2(0.118831299f, 0.992914438f),
    float2(-0.758326471f, -0.651874959f), float2(0.999501526f, -0.031569734f), float2(-0.715676367f, 0.698432028f), float2(0.055933591f, -0.998434484f),
    float2(0.633189023f, 0.773997188f), float2(-0.989721477f, -0.143008575f), float2(0.826390803f, -0.56309706f), float2(-0.228988409f, 0.973429143f),
};

// Gather: the disc of pixels sized by the 3 x 3 tile max, scatter-as-gather weights; replaces the beauty rgb.
// params[0] = w, h, tiles x, tiles y; [1] = blades, their turn, width / height of the blur.
kernel void kernel_kiln_dof_gather(
    device const float4* prep [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device float4* pix [[buffer(2)]],
    device const float4* tiles [[buffer(3)]],
    uint2 tid [[thread_position_in_grid]]
) {
    uint w = params[0].x;
    uint h = params[0].y;
    uint tw = params[0].z;
    uint th = params[0].w;
    if (tid.x >= w || tid.y >= h) return;
    uint i = tid.y * w + tid.x;
    float4 c = prep[i];
    float coc_c = fabs(c.w);
    int tx = int(tid.x / 16u);
    int ty = int(tid.y / 16u);
    float reach = coc_c;
    for (int dy = -1; dy <= 1; ++dy) {
        for (int dx = -1; dx <= 1; ++dx) {
            int x = clamp(tx + dx, 0, int(tw) - 1);
            int y = clamp(ty + dy, 0, int(th) - 1);
            reach = max(reach, tiles[uint(y) * tw + uint(x)].x);
        }
    }
    if (reach < 0.5f) return;
    // kiln patch k93: the blur has the shape of the aperture, `wide` times as wide as high
    uint blades = params[1].x;
    float turn = as_type<float>(params[1].y);
    float wide = as_type<float>(params[1].z);
    float area = wide * (blades < 3u ? 3.14159265f : 0.5f * float(blades) * sin(6.28318531f / float(blades)));
    // kiln patch k88: every pixel within 5, then up to 96 taps in the ring outside (each stands for its share of the
    // ring's area); three layers by depth, so a sharp object keeps its edge and a blurred one lets the scene behind
    // it through where it covers a pixel only in part.
    int g = min(int(ceil(reach * max(wide, 1.0f))), 5);
    int side = 2 * g + 1;
    int inner = side * side;
    float rg = (float(g) + 0.5f) / max(wide, 1.0f);
    float ring = max(reach * reach - rg * rg, 0.0f);
    int outer = ring > 0.0f ? clamp(int(ring * 3.2f) + 4, 4, 96) : 0;
    float ring_px = 3.14159265f * wide * ring / float(max(outer, 1));
    float4 near = float4(0.0f);
    float4 same = float4(0.0f);
    float4 far = float4(0.0f);
    bool plain = wide == 1.0f && blades < 3u; // kiln patch k142: a round aperture needs no shape
    int ix = 0, iy = 0;
    for (int k = 0; k < min(inner + outer, 217); ++k) {
        int ox = ix - g;
        int oy = iy - g;
        if (++ix == side) {
            ix = 0;
            ++iy;
        }
        float px = 1.0f;
        if (k >= inner) {
            float q = float(k - inner);
            float r = sqrt(rg * rg + ring * (q + 0.5f) / float(outer));
            float2 a = KILN_SPIRAL[k - inner];
            ox = int(rint(r * a.x * wide));
            oy = int(rint(r * a.y));
            // an oval ring reaches into the pixels already taken
            if (wide != 1.0f && max(abs(ox), abs(oy)) <= g) continue;
            px = ring_px;
        }
        float d = sqrt(float(ox * ox + oy * oy));
        if (plain && reach - d + 0.5f <= 0.0f) continue; // kiln patch k142: no blur here is that wide
        int sx = clamp(int(tid.x) + ox, 0, int(w) - 1);
        int sy = clamp(int(tid.y) + oy, 0, int(h) - 1);
        float4 s = prep[uint(sy) * w + uint(sx)];
        float coc_s = fabs(s.w);
        // the blur of a point is the aperture, upside down in front of the focus
        float f = 1.0f; // pixels in one step across the aperture, this way
        float ds = d;
        float dc = d;
        if (!plain) {
            float2 o = float2(-float(ox) / wide, float(oy));
            float r = length(o);
            f = d / max(r, 1e-6f);
            ds = aperture_edge(s.w < 0.0f ? -o : o, r, blades, turn);
            dc = aperture_edge(c.w < 0.0f ? -o : o, r, blades, turn);
        }
        float ws = (d < 0.5f ? 1.0f : saturate((coc_s - ds) * f + 0.5f)) * px / max(max(area * coc_s * coc_s, 1.0f), px);
        float kn = saturate(c.w - s.w - 0.5f);
        float kf = saturate(s.w - c.w - 0.5f);
        near += float4(s.xyz, 1.0f) * (ws * kn);
        same += float4(s.xyz, 1.0f) * (ws * (1.0f - kn - kf));
        far += float4(s.xyz, 1.0f) * ((d < 0.5f ? 1.0f : saturate((coc_c - dc) * f + 0.5f)) * px * kf);
    }
    float3 col = same.xyz / max(same.w, 1e-6f);
    if (far.w > 0.0f) col = mix(far.xyz / far.w, col, saturate(same.w));
    col = col * (1.0f - saturate(near.w)) + near.xyz / max(near.w, 1.0f);
    float4 b = pix[i * 4u];
    b.xyz = col;
    pix[i * 4u] = b;
}

// ---- kernel_kiln_film: kiln patch k34, reconstruction filter for the one-sample preview ----
// Port of vulkan/kiln/kernel_kiln_film.slang: normalised separable 5x5 Gaussian (weights from the host) over the
// final RGBA8 frame, after tonemap and FXAA. One thread per pixel over (w, h).

kernel void kernel_kiln_film(
    device const uint* src [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device uint* dst [[buffer(2)]],
    uint2 tid [[thread_position_in_grid]])
{
    int w = int(params[0].x);
    int h = int(params[0].y);
    int x = int(tid.x);
    int y = int(tid.y);
    if (x >= w || y >= h) return;
    float w1 = as_type<float>(params[0].z);
    float w2 = as_type<float>(params[0].w);
    float k[5] = { w2, w1, 1.0f - 2.0f * (w1 + w2), w1, w2 };
    float4 acc = float4(0.0f);
    for (int dy = -2; dy <= 2; dy++) {
        int yy = clamp(y + dy, 0, h - 1);
        float4 row = float4(0.0f);
        for (int dx = -2; dx <= 2; dx++) {
            int xx = clamp(x + dx, 0, w - 1);
            row += kiln_unpack(src[uint(yy * w + xx)]) * k[dx + 2];
        }
        acc += row * k[dy + 2];
    }
    uint4 o = uint4(clamp(acc + 0.5f, 0.0f, 255.0f));
    dst[uint(y * w + x)] = o.x | (o.y << 8) | (o.z << 16) | (o.w << 24);
}

// ---- kernel_kiln_linear_out / _in: kiln patch e01, the final linear beauty to and from the caller's hook ----
// Ports of vulkan/kiln/kernel_kiln_linear_{out,in}.slang. One thread per pixel over (w, h).

kernel void kernel_kiln_linear_out(
    device const float4* pix [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device float4* lin [[buffer(2)]],
    device uint* ids [[buffer(3)]],
    uint2 tid [[thread_position_in_grid]])
{
    uint w = params[0].x;
    if (tid.x >= w || tid.y >= params[0].y) return;
    uint i = tid.y * w + tid.x;
    lin[i] = pix[i * 4u];
    ids[i] = as_type<uint>(pix[i * 4u + 3u].y);
}

kernel void kernel_kiln_linear_in(
    device const float4* lin [[buffer(0)]],
    device const uint4* params [[buffer(1)]],
    device float4* pix [[buffer(2)]],
    uint2 tid [[thread_position_in_grid]])
{
    uint w = params[0].x;
    if (tid.x >= w || tid.y >= params[0].y) return;
    uint i = tid.y * w + tid.x;
    pix[i * 4u] = lin[i];
}

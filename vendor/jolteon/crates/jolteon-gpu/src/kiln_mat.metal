// Kiln material graphs (`mat X { ... }`): a small register machine run before the BSDF. kiln-mat compiles a graph to
// the word stream read here; op numbers are KM_* below (crates/kiln-mat/src/ops.rs mirrors them, checked by its tests).
// Shared source: Metal compiles this file, vulkan/compile.py translates it to Slang (only the *_mat kernels).
//
// The noise, Voronoi, wave, magic, gradient, checker, brick, white noise, colour mixing, HSV, map range, fresnel and
// bump code is a port of Blender Cycles (intern/cycles/kernel/svm/*.h, util/hash.h):
//   SPDX-FileCopyrightText: 2011-2022 Blender Foundation
//   SPDX-License-Identifier: Apache-2.0 (text: LICENSES/Apache-2.0.txt)
//   Changed for Kiln: rewritten in Metal for this register machine, with limits on loops and guards against bad numbers.
// Perlin noise there is adapted from Open Shading Language:
//   Copyright (c) 2009-2010 Sony Pictures Imageworks Inc., et al. All Rights Reserved.
//   SPDX-License-Identifier: BSD-3-Clause (text: LICENSES/BSD-3-Clause-Cycles.txt)

#define KM_REGS 24
#define KM_MAX_OPS 4096u

// One exit per function in this file: Slang turns an early `return` into a one-case OpSwitch left by `break`, and on
// NVIDIA (driver 595) such a switch inside the octave loop of Voronoi hung the GPU. A test counts them (imp/kiln_mat.rs).
struct KmCtx {
    float3 pos;   // world, Blender axes (Z up), as every vector here
    float3 lpos;  // object space
    float3 gen;   // generated (0..1 in the rest bounding box)
    float3 n;     // shading normal, towards the viewer side as Cycles sd->N
    float3 on;    // the same in object space
    float3 gn;
    float3 tan;
    float3 bitan;
    float3 wo;
    float3 oloc;
    float4 px;    // how wide a pixel is in uv, gen, lpos and pos; 0 = do not fade fine detail (pt, parity with Blender)
    float slant;  // how many times longer the pixel is on the surface than wide
    float many;   // samples a pixel gets
    float2 uv;    // Blender orientation (v up)
    float lod;
    float rnd;
    float front;
    float3 base;  // the material's own values, textures included
    float metal;
    float rough;
    float alpha;
    float3 emit;
};

struct KmOut {
    uint mask;
    float3 base;
    float3 emit;
    float3 normal;
    float3 spec_tint;
    float metal;
    float rough;
    float emit_strength;
    float alpha;
    float coat;
    float coat_rough;
    float trans;
    float ior;
    float spec;
    float aniso;
    float aniso_rot;
    float bump;
    float translucent; // reserved: the render worker's translucency lobe reads this slot
};

// Where a run reads after its first turn: the bump's height, at the point and at two points beside it.
struct KmPlace {
    float3 pos;
    float3 lpos;
    float3 gen;
    float2 uv;
    float3 base;
    float metal;
    float rough;
    float alpha;
    float3 emit;
};
struct KmTurns {
    uint n; // turns, 1 = the program and nothing else
    uint pc;
    uint count;
    KmPlace at[3];
    float h[3]; // out: the heights
};

inline float3 km_zup(float3 v) { return float3(v.x, -v.z, v.y); }

// ---- hashes (util/hash.h) ----
inline uint km_rot(uint x, uint k) { return (x << k) | (x >> (32u - k)); }
inline uint km_final(uint a, uint b, uint c) {
    c ^= b; c -= km_rot(b, 14u);
    a ^= c; a -= km_rot(c, 11u);
    b ^= a; b -= km_rot(a, 25u);
    c ^= b; c -= km_rot(b, 16u);
    a ^= c; a -= km_rot(c, 4u);
    b ^= a; b -= km_rot(a, 14u);
    c ^= b; c -= km_rot(b, 24u);
    return c;
}
// Jenkins lookup3 of the first `n` words of k
KM_FN uint km_hash(uint4 k, uint n) {
    uint a = 0xdeadbeefu + (n << 2u) + 13u;
    uint b = a, c = a;
    if (n == 4u) {
        a += k.x; b += k.y; c += k.z;
        a -= c; a ^= km_rot(c, 4u); c += b;
        b -= a; b ^= km_rot(a, 6u); a += c;
        c -= b; c ^= km_rot(b, 8u); b += a;
        a -= c; a ^= km_rot(c, 16u); c += b;
        b -= a; b ^= km_rot(a, 19u); a += c;
        c -= b; c ^= km_rot(b, 4u); b += a;
        a += k.w;
    } else {
        a += k.x;
        b += n > 1u ? k.y : 0u;
        c += n > 2u ? k.z : 0u;
    }
    return km_final(a, b, c);
}
inline float km_hashf(float4 k, uint n) {
    return float(km_hash(uint4(as_type<uint>(k.x), as_type<uint>(k.y), as_type<uint>(k.z), as_type<uint>(k.w)), n)) / 4294967295.0f;
}
// what the 2nd and 3rd channel (i = 1, 2) hash: the vector with a 1 / 2 behind it (4D: shuffled)
inline float4 km_behind(float4 k, uint n, uint i) {
    float e = float(i);
    float4 a = i == 1u ? float4(k.z, k.x, k.w, k.y) : float4(k.w, k.z, k.y, k.x);
    a = n == 3u ? float4(k.xyz, e) : a;
    a = n == 2u ? float4(k.xy, e, 0.0f) : a;
    return n == 1u ? float4(k.x, e, 0.0f, 0.0f) : a;
}
inline float3 km_hash3(float4 k, uint n) {
    uint m = min(n + 1u, 4u);
    return float3(km_hashf(k, n), km_hashf(km_behind(k, n, 1u), m), km_hashf(km_behind(k, n, 2u), m));
}
// integer cell hash of Voronoi: pcg2d / pcg3d / pcg4d; `color` = the float3 variant (2D hashes (x, y, 0) in 3D)
inline float4 km_cell(int4 v, uint dim, bool color) {
    float s = 1.0f / 2147483647.0f;
    float4 o = float4(0.0f);
    uint4 u = uint4(v) * 1664525u + 1013904223u;
    switch ((dim == 2u) & color ? 3u : dim) {
        case 1u: {
            float4 k = float4(float(v.x), 0.0f, 0.0f, 0.0f);
            o.x = km_hashf(k, 1u);
            if (color) o.yz = float2(km_hashf(km_behind(k, 1u, 1u), 2u), km_hashf(km_behind(k, 1u, 2u), 2u));
            break;
        }
        case 2u:
            u.x += u.y * 1664525u; u.y += u.x * 1664525u;
            u = uint4(int4(u) ^ (int4(u) >> 16));
            u.x += u.y * 1664525u; u.y += u.x * 1664525u;
            o.xy = float2(u.xy & 0x7FFFFFFFu) * s;
            break;
        case 4u:
            u.x += u.y * u.w; u.y += u.z * u.x; u.z += u.x * u.y; u.w += u.y * u.z;
            u = uint4(int4(u) ^ (int4(u) >> 16));
            u.x += u.y * u.w; u.y += u.z * u.x; u.z += u.x * u.y; u.w += u.y * u.z;
            o = float4(u & 0x7FFFFFFFu) * s;
            break;
        default:
            u.z = dim == 2u ? 1013904223u : u.z;
            u.x += u.y * u.z; u.y += u.z * u.x; u.z += u.x * u.y;
            u = uint4(int4(u) ^ (int4(u) >> 16));
            u.x += u.y * u.z; u.y += u.z * u.x; u.z += u.x * u.y;
            o.xyz = float3(u.xyz & 0x7FFFFFFFu) * s;
            break;
    }
    return o;
}

// ---- Perlin noise (svm/noise.h), dimension 1..4 ----
inline float km_neg(float v, uint c) { return c != 0u ? -v : v; }
inline float km_grad(uint h, float4 p, uint dim) {
    float r;
    switch (dim) {
        case 1u:
            h &= 15u;
            r = km_neg(1.0f + float(h & 7u), h & 8u) * p.x;
            break;
        case 2u:
            h &= 7u;
            r = km_neg(h < 4u ? p.x : p.y, h & 1u) + km_neg(2.0f * (h < 4u ? p.y : p.x), h & 2u);
            break;
        case 4u:
            h &= 31u;
            r = km_neg(h < 24u ? p.x : p.y, h & 1u) + km_neg(h < 16u ? p.y : p.z, h & 2u) + km_neg(h < 8u ? p.z : p.w, h & 4u);
            break;
        default: {
            h &= 15u;
            float vt = (h == 12u) | (h == 14u) ? p.x : p.z;
            r = km_neg(h < 8u ? p.x : p.y, h & 1u) + km_neg(h < 4u ? p.y : vt, h & 2u);
            break;
        }
    }
    return r;
}
// svm/fractal_noise.h; type 0 fbm, 1 multifractal, 2 hybrid, 3 ridged, 4 hetero terrain
// How much of a noise to keep where a pixel is `px.x` of its cells wide, `px.y` times as long, and gets `px.z` samples:
// `one`, the part of it that is still there when averaged over the pixel, is the best weight for one sample (least mean
// square error); many samples average by themselves and need less.
inline float km_fade(float3 px, float f) {
    float a = px.x * f, b = a * px.y, one = exp(-0.5f * a * a) / sqrt(1.0f + 0.5f * b * b);
    return px.x > 0.0f ? one / (one + (1.0f - one) / px.z) : 1.0f;
}
inline float4 km_axis(uint i) {
    return float4(i == 0u ? 1.0f : 0.0f, i == 1u ? 1.0f : 0.0f, i == 2u ? 1.0f : 0.0f, i == 3u ? 1.0f : 0.0f);
}
inline float4 km_noise_off(float seed, uint dim) {
    uint n = dim == 1u ? 1u : 2u;
    float4 h = float4(km_hashf(float4(seed, 0.0f, 0.0f, 0.0f), n), km_hashf(float4(seed, 1.0f, 0.0f, 0.0f), n),
                      km_hashf(float4(seed, 2.0f, 0.0f, 0.0f), n), km_hashf(float4(seed, 3.0f, 0.0f, 0.0f), n));
    h = 100.0f + h * 100.0f;
    return float4(h.x, dim > 1u ? h.y : 0.0f, dim > 2u ? h.z : 0.0f, dim > 3u ? h.w : 0.0f);
}
// svm/noisetex.h: w = fac, xyz = colour (only computed when `color`).
// Written twice (kiln patch k148). NVIDIA's compiler (driver 595) makes code that never ends of loops inside loops in here, so
// the kernels have all of it in ONE loop with one exit: first the distortion, one noise per dimension; then the channels, each
// a sum of octaves, each octave the corners of a cell. On the see-through kernels the same compiler then needs more than 7 GB
// and does not get done; they are fine with a loop for each (KM_APART, set in vulkan/compile.py). The results are the same.
#ifdef KM_APART
KM_FN float km_snoise(float4 p, uint dim) {
    float4 pc = float4(abs(p.x) >= 1000000.0f ? 0.5f : 0.0f, abs(p.y) >= 1000000.0f ? 0.5f : 0.0f,
                       abs(p.z) >= 1000000.0f ? 0.5f : 0.0f, abs(p.w) >= 1000000.0f ? 0.5f : 0.0f);
    p = fmod(p, float4(100000.0f)) + pc;
    float4 fl = floor(p);
    uint4 c = uint4(int4(fl));
    float4 f = p - fl;
    float4 t = f * f * f * (f * (f * 6.0f - 15.0f) + 10.0f);
    float r = 0.0f;
    uint corners = 1u << min(dim, 4u);
    for (uint i = 0u; i < corners; ++i) {
        uint4 o = uint4(i & 1u, (i >> 1u) & 1u, (i >> 2u) & 1u, (i >> 3u) & 1u);
        float4 fo = float4(o);
        float w = o.x != 0u ? t.x : 1.0f - t.x;
        float3 more = float3(o.y != 0u ? t.y : 1.0f - t.y, o.z != 0u ? t.z : 1.0f - t.z, o.w != 0u ? t.w : 1.0f - t.w);
        w *= dim > 1u ? more.x : 1.0f;
        w *= dim > 2u ? more.y : 1.0f;
        w *= dim > 3u ? more.z : 1.0f;
        r += w * km_grad(km_hash(c + o, dim), f - fo, dim);
    }
    return r * (dim == 3u ? 0.9820f : dim == 2u ? 0.6616f : dim == 4u ? 0.8344f : 0.2500f);
}
KM_FN float km_fractal(float4 p, uint dim, uint type, bool norm, float detail, float rough, float lac, float offset, float gain, float3 px) {
    int oct = clamp(int(detail), 0, 15);
    float rmd = detail - floor(detail);
    // one loop and one noise call for all five types: the drivers inline every call, and this one sits in every kernel
    int turns = oct + ((rmd != 0.0f) & (type != 3u) ? 2 : 1);
    float4 p0 = p;
    float value = type == 1u ? 1.0f : 0.0f, pwr = 1.0f, maxamp = 0.0f, weight = 1.0f, fscale = 1.0f;
    for (int i = 0; i < turns; ++i) {
        bool part = i > oct;
        float k = part ? rmd : 1.0f; // the last turn counts by the fraction of `detail`
        float fade = km_fade(px, fscale), n = 0.0f;
        if (fade > 0.004f) n = km_snoise(p, dim) * fade;
        switch (type) {
            case 0u: {
                float sum = value + n * pwr, m = maxamp + pwr, unit = 0.5f * sum / m + 0.5f;
                float some = norm ? mix(0.5f * value / maxamp + 0.5f, unit, rmd) : mix(value, sum, rmd);
                float all = norm & (i == turns - 1) ? unit : sum;
                value = part ? some : all;
                maxamp = part ? maxamp : m;
                break;
            }
            case 1u:
                value *= k * pwr * n + 1.0f;
                break;
            case 2u: {
                weight = weight > 0.001f ? min(weight, 1.0f) : 0.0f;
                float signal = (n + offset) * pwr;
                value += k * weight * signal;
                weight *= gain * signal;
                break;
            }
            case 3u: {
                float signal = offset - (abs(n) + 0.2f * (1.0f - fade)); // the mean of |n| is not 0
                signal *= signal;
                signal *= weight;
                value += signal * pwr;
                weight = saturate(signal * gain);
                break;
            }
            default:
                value = i == 0 ? offset + n : value + k * ((n + offset) * pwr * value);
                break;
        }
        pwr *= rough;
        fscale *= lac;
        p = type == 0u ? p0 * fscale : p * lac; // as Cycles rounds each of them
    }
    return value;
}
KM_FN float4 km_noise_tex(float4 p, uint dim, uint type, bool norm, bool color, float detail, float rough, float lac,
                          float distort, float offset, float gain, float3 px) {
    if (distort != 0.0f) {
        float4 d = float4(0.0f);
        for (uint i = 0u; i < min(dim, 4u); ++i) {
            d += km_snoise(p + km_noise_off(float(i), dim), dim) * km_axis(i);
        }
        p += d * (distort * km_fade(px, 1.0f));
    }
    float4 r = float4(0.0f);
    int n = color ? 3 : 1;
    // the colour's offsets: seeds 1..2 in 1D, else after the distortion seeds (dim, dim + 1)
    float s0 = dim == 1u ? 0.0f : float(dim) - 1.0f;
    for (int i = 0; i < n; ++i) {
        float4 q = i == 0 ? p : p + km_noise_off(s0 + float(i), dim);
        float v = km_fractal(q, dim, type, norm, detail, rough, lac, offset, gain, px);
        r = float4(i == 0 ? v : r.x, i == 1 ? v : r.y, i == 2 ? v : r.z, i == 0 ? v : r.w);
    }
    return r;
}
#else
KM_FN float4 km_noise_tex(float4 p, uint dim, uint type, bool norm, bool color, float detail, float rough, float lac,
                          float distort, float offset, float gain, float3 px) {
    int oct = clamp(int(detail), 0, 15);
    float rmd = detail - floor(detail);
    uint bits = min(dim, 4u), corners = 1u << bits, warps = distort != 0.0f ? bits : 0u;
    uint turns = uint(oct) + ((rmd != 0.0f) & (type != 3u) ? 2u : 1u);
    uint steps = (warps + (color ? 3u : 1u) * turns) << bits;
    float size = dim == 3u ? 0.9820f : dim == 2u ? 0.6616f : dim == 4u ? 0.8344f : 0.2500f;
    // the colour's offsets: seeds 1..2 in 1D, else after the distortion seeds (dim, dim + 1)
    float s0 = dim == 1u ? 0.0f : float(dim) - 1.0f;
    float4 r = float4(0.0f), bend = float4(0.0f), start = p, at = p;
    float value = 0.0f, pwr = 1.0f, maxamp = 0.0f, weight = 1.0f, fscale = 1.0f; // of a channel
    float4 f = float4(0.0f), t = float4(0.0f);                                   // of a cell
    uint4 c = uint4(0u);
    float fade = 1.0f, sum = 0.0f;
    uint go = 1u;
    for (uint j = 0u; j < steps; j += go) {
        uint place = j >> bits, corner = j & (corners - 1u), k = place - warps;
        bool warp = place < warps;
        uint i = k % turns, channel = k / turns;
        if (corner == 0u) {
            bool begins = !warp & (i == 0u);
            float4 off = float4(0.0f);
            if (warp | (begins & (channel > 0u))) off = km_noise_off(warp ? float(place) : s0 + float(channel), dim);
            start = begins ? (channel > 0u ? p + off : p) : start;
            at = begins ? start : at;
            value = begins ? (type == 1u ? 1.0f : 0.0f) : value;
            pwr = begins ? 1.0f : pwr;
            maxamp = begins ? 0.0f : maxamp;
            weight = begins ? 1.0f : weight;
            fscale = begins ? 1.0f : fscale;
            fade = warp ? 1.0f : km_fade(px, fscale);
            float4 q = warp ? p + off : at;
            float4 pc = float4(abs(q.x) >= 1000000.0f ? 0.5f : 0.0f, abs(q.y) >= 1000000.0f ? 0.5f : 0.0f,
                               abs(q.z) >= 1000000.0f ? 0.5f : 0.0f, abs(q.w) >= 1000000.0f ? 0.5f : 0.0f);
            q = fmod(q, float4(100000.0f)) + pc;
            float4 fl = floor(q);
            c = uint4(int4(fl));
            f = q - fl;
            t = f * f * f * (f * (f * 6.0f - 15.0f) + 10.0f);
            sum = 0.0f;
        }
        bool live = fade > 0.004f; // else the whole octave is left out
        if (live) {
            uint4 o = uint4(corner & 1u, (corner >> 1u) & 1u, (corner >> 2u) & 1u, (corner >> 3u) & 1u);
            float4 w = float4(o.x != 0u ? t.x : 1.0f - t.x, o.y != 0u ? t.y : 1.0f - t.y, o.z != 0u ? t.z : 1.0f - t.z, o.w != 0u ? t.w : 1.0f - t.w);
            w.x *= dim > 1u ? w.y : 1.0f;
            w.x *= dim > 2u ? w.z : 1.0f;
            w.x *= dim > 3u ? w.w : 1.0f;
            sum += w.x * km_grad(km_hash(c + o, dim), f - float4(o), dim);
        }
        go = live ? 1u : corners;
        if (!live | (corner == corners - 1u)) { // the octave is done
            float whole = sum * size, n = live ? whole * fade : 0.0f;
            bend += warp ? whole * km_axis(place) : float4(0.0f);
            p = warp & (place + 1u == warps) ? p + bend * (distort * km_fade(px, 1.0f)) : p;
            bool part = int(i) > oct, last = i == turns - 1u;
            float share = part ? rmd : 1.0f; // the last turn counts by the fraction of `detail`
            switch (type) {
                case 0u: {
                    float upto = value + n * pwr, m = maxamp + pwr, unit = 0.5f * upto / m + 0.5f;
                    float some = norm ? mix(0.5f * value / maxamp + 0.5f, unit, rmd) : mix(value, upto, rmd);
                    value = part ? some : norm & last ? unit : upto;
                    maxamp = part ? maxamp : m;
                    break;
                }
                case 1u:
                    value *= share * pwr * n + 1.0f;
                    break;
                case 2u: {
                    weight = weight > 0.001f ? min(weight, 1.0f) : 0.0f;
                    float signal = (n + offset) * pwr;
                    value += share * weight * signal;
                    weight *= gain * signal;
                    break;
                }
                case 3u: {
                    float signal = offset - (abs(n) + 0.2f * (1.0f - fade)); // the mean of |n| is not 0
                    signal *= signal;
                    signal *= weight;
                    value += signal * pwr;
                    weight = saturate(signal * gain);
                    break;
                }
                default:
                    value = i == 0u ? offset + n : value + share * ((n + offset) * pwr * value);
                    break;
            }
            pwr *= rough;
            fscale *= lac;
            at = type == 0u ? start * fscale : at * lac; // as Cycles rounds each of them
            bool out = !warp & last;
            r = float4(out & (channel == 0u) ? value : r.x, out & (channel == 1u) ? value : r.y, out & (channel == 2u) ? value : r.z, out & (channel == 0u) ? value : r.w);
        }
    }
    return r;
}
#endif

// ---- Voronoi (svm/voronoi.h), dimension 1..4 ----
struct KmVoro { float dist; float3 color; float4 pos; };
inline float km_vdist(float4 a, float4 b, uint metric, float e, bool bound) {
    float4 d = abs(a - b);
    float s = metric == 1u ? d.x + d.y + d.z + d.w : max(max(d.x, d.y), max(d.z, d.w));
    if (metric == 3u) {
        s = pow(d.x, e) + pow(d.y, e) + pow(d.z, e) + pow(d.w, e);
        s = bound ? s : pow(s, 1.0f / e);
    }
    float q = dot(d, d);
    q = bound ? q : sqrt(q);
    return metric == 0u ? q : s;
}
inline int4 km_cell_off(int i, int r, uint dim) {
    int w = 2 * r + 1;
    int4 o = int4(i % w, (i / w) % w, (i / (w * w)) % w, (i / (w * w * w)) % w) - r;
    return int4(o.x, dim > 1u ? o.y : 0, dim > 2u ? o.z : 0, dim > 3u ? o.w : 0);
}
// feature 0 F1, 1 F2, 2 smooth F1, 3 distance to edge, 4 n-sphere radius
// w = distance / radius; xyz = colour, or position when `want_pos`
KM_FN float4 km_voronoi(float4 p, uint dim, uint feature, uint metric, bool norm, bool want_pos, float scale, float detail,
                        float rough, float lac, float smth, float e, float rnd) {
    detail = clamp(detail, 0.0f, 15.0f);
    rough = saturate(rough);
    rnd = saturate(rnd);
    smth = clamp(smth * 0.5f, 0.0f, 0.5f);
    if (feature == 2u && smth == 0.0f) feature = 0u;
    bool ball = feature == 4u; // the n-sphere radius has no octaves
    if (ball) detail = 0.0f;
    float4 ext = float4(0.5f + 0.5f * rnd, dim > 1u ? 0.5f + 0.5f * rnd : 0.0f, dim > 2u ? 0.5f + 0.5f * rnd : 0.0f, dim > 3u ? 0.5f + 0.5f * rnd : 0.0f);
    float maxd = feature == 3u ? 0.5f + 0.5f * rnd : km_vdist(float4(0.0f), ext, metric, e, false) * (feature == 1u ? 2.0f : 1.0f);
    float amp = 1.0f, s = 1.0f;
    float maxa = feature == 3u ? maxd : 0.0f;
    KmVoro o;
    o.dist = feature == 3u ? 8.0f : 0.0f; o.color = float3(0.0f); o.pos = float4(0.0f);
    bool zero = (detail == 0.0f) | (rough == 0.0f);
    float rem = detail - floor(detail); // the last octave counts by the fraction of `detail`
    int n = zero ? 1 : clamp(int(floor(detail)), 0, 15) + 1;
    int turns = min(!zero & (rem > 0.0f) ? n + 1 : n, 17);
    bool soft = feature == 2u, f2 = feature == 1u, nearest = feature <= 1u, edge = feature == 3u;
    int r = soft ? 2 : 1, w = 2 * r + 1;
    int cells = w * (dim > 1u ? w : 1) * (dim > 2u ? w : 1) * (dim > 3u ? w : 1);
    int per = feature >= 3u ? 2 * cells : cells; // edge and radius look at the cells a second time
    float corr2 = 1.0f + 3.0f * smth;
    // one octave: its place, the two nearest points so far, its result
    float4 cf = float4(0.0f), lp = float4(0.0f), p1 = float4(0.0f), p2 = float4(0.0f);
    int4 cell = int4(0), o1 = int4(0), o2 = int4(0);
    float d1 = 0.0f, d2 = 0.0f, md = 0.0f;
    KmVoro v;
    v.dist = 0.0f; v.color = float3(0.0f); v.pos = float4(0.0f);
    // Octaves and cells in ONE loop with one exit, and values chosen instead of ways taken: NVIDIA's compiler (driver 595) made
    // code that never ends of a loop in a loop here, and of ten nested branches, depending on the code around it (kiln patch k148).
    int steps = turns * per;
    for (int j = 0; j < steps; ++j) {
        int i = j % per;
        bool first = i == 0, last = i == per - 1, again = i >= cells;
        if (first) {
            float4 co = p * s;
            cf = floor(co);
            lp = co - cf;
            cell = int4(cf);
            d1 = 3.402823466e+38f; d2 = d1; md = d1;
            o1 = int4(0); o2 = int4(0);
            p1 = float4(0.0f); p2 = float4(0.0f);
            v.dist = 0.0f; v.color = float3(0.0f); v.pos = float4(0.0f);
        }
        int4 off = km_cell_off(again ? i - cells : i, r, dim);
        int4 at = again & (feature == 4u) ? off + o1 : off;
        float4 pp = float4(at) + km_cell(cell + at, dim, false) * rnd;
        float dp = km_vdist(pp, lp, feature >= 3u ? 0u : metric, e, !f2 & !soft);
        // the two nearest points
        bool look = !soft & !again, one = look & (dp < d1), two = look & !one & (dp < d2);
        d2 = one ? d1 : two ? dp : d2; o2 = one ? o1 : two ? off : o2; p2 = one ? p1 : two ? pp : p2;
        d1 = one ? dp : d1; o1 = one ? off : o1; p1 = one ? pp : p1;
        // the second time: the border to a neighbour of the nearest point, or how far it is from that point
        float4 vp = pp - lp, vc = p1 - lp, pe = vp - vc;
        float l2 = dot(pe, pe), side = dot((vc + vp) * 0.5f, pe / sqrt(max(l2, 0.0001f))), apart = dot(p1 - pp, p1 - pp);
        bool counts = again & (edge ? l2 > 0.0001f : any(off != int4(0)));
        md = counts ? min(md, edge ? side : apart) : md;
        float3 tint = float3(0.0f);
        if (soft | (last & nearest)) tint = km_cell(cell + (soft ? off : f2 ? o2 : o1), dim, true).xyz;
        if (soft) {
            float hx = saturate(0.5f + 0.5f * (v.dist - dp) / smth);
            float h = first ? 1.0f : hx * hx * (3.0f - 2.0f * hx);
            float k = smth * h * (1.0f - h);
            v.dist = mix(v.dist, dp, h) - k;
            k /= corr2;
            v.color = mix(v.color, tint, h) - k;
            v.pos = mix(v.pos, pp, h) - k;
        }
        if (last) { // the octave is done
            float far = km_vdist(p1, lp, metric, e, false);
            v.dist = soft ? v.dist : nearest ? (f2 ? d2 : far) : edge ? md : sqrt(md) * 0.5f;
            v.color = nearest ? tint : v.color;
            v.pos = nearest ? (f2 ? p2 : p1) : v.pos;
            v.pos = feature <= 2u ? v.pos + cf : v.pos;
            float k = j / per < n ? 1.0f : rem;
            float near = min(o.dist, mix(o.dist, min(o.dist, v.dist / s), amp));
            maxa = edge ? mix(maxa, mix(maxa, maxd / s, amp), k) : maxa + amp * k;
            o.dist = edge ? mix(o.dist, near, k) : o.dist + v.dist * amp * k;
            o.color += v.color * amp * k;
            o.pos = edge ? o.pos : mix(o.pos, mix(o.pos, v.pos / s, amp), k);
            s *= lac;
            amp *= rough;
        }
    }
    if (norm && !ball) {
        if (feature == 3u) o.dist /= maxa;
        else { o.dist /= maxa * maxd; o.color /= maxa; }
    }
    o.pos = scale != 0.0f ? o.pos / scale : float4(0.0f);
    return float4(want_pos ? o.pos.xyz : o.color, o.dist);
}

// ---- the other textures ----
KM_FN float km_wave(float3 p, uint type, uint dir, uint profile, float distort, float detail, float dscale, float drough, float phase, float3 px) {
    p = (p + 0.000001f) * 0.999999f;
    float n;
    if (type == 0u) {
        n = dir == 0u ? p.x * 20.0f : dir == 1u ? p.y * 20.0f : dir == 2u ? p.z * 20.0f : (p.x + p.y + p.z) * 10.0f;
    } else {
        float3 rp = p;
        if (dir == 0u) rp.x = 0.0f; else if (dir == 1u) rp.y = 0.0f; else if (dir == 2u) rp.z = 0.0f;
        n = length(rp) * 20.0f;
    }
    n += phase;
    if (distort != 0.0f) {
#ifdef KM_APART
        n += distort * (km_fractal(float4(p * dscale, 0.0f), 3u, 0u, true, clamp(detail, 0.0f, 15.0f), drough, 2.0f, 0.0f, 0.0f, px * float3(dscale, 1.0f, 1.0f)) * 2.0f - 1.0f);
#else
        n += distort * (km_noise_tex(float4(p * dscale, 0.0f), 3u, 0u, true, false, clamp(detail, 0.0f, 15.0f), drough, 2.0f, 0.0f, 0.0f, 0.0f, px * float3(dscale, 1.0f, 1.0f)).w * 2.0f - 1.0f);
#endif
    }
    float t = n / 6.283185307179586f;
    float v = profile == 0u ? 0.5f + 0.5f * sin(n - 1.5707963267948966f) : profile == 1u ? t - floor(t) : abs(t - floor(t + 0.5f)) * 2.0f;
    // a band is 0.31 wide, a noise's wave about 1.4; bands may run along the pixel, so its length does not count
    return px.x > 0.0f ? 0.5f + (v - 0.5f) * km_fade(float3(px.x, 1.0f, px.z), 4.5f) : v;
}
KM_FN float4 km_magic(float3 p, int depth, float d) {
    float3 q = float3(fmod(p.x, 6.283185307179586f), fmod(p.y, 6.283185307179586f), fmod(p.z, 6.283185307179586f));
    float x = sin((q.x + q.y + q.z) * 5.0f);
    float y = cos((-q.x + q.y - q.z) * 5.0f);
    float z = -cos((-q.x - q.y + q.z) * 5.0f);
    if (depth > 0) {
        x *= d; y *= d; z *= d;
        y = -cos(x - y + z);
        y *= d;
        if (depth > 1) { x = cos(x - y - z); x *= d; }
        if (depth > 2) { z = sin(-x - y - z); z *= d; }
        if (depth > 3) { x = -cos(-x + y - z); x *= d; }
        if (depth > 4) { y = -sin(-x + y + z); y *= d; }
        if (depth > 5) { y = -cos(-x + y + z); y *= d; }
        if (depth > 6) { x = cos(x + y + z); x *= d; }
        if (depth > 7) { z = sin(x + y - z); z *= d; }
        if (depth > 8) { x = -cos(-x - y + z); x *= d; }
        if (depth > 9) { y = -sin(x - y + z); y *= d; }
    }
    if (d != 0.0f) { d *= 2.0f; x /= d; y /= d; z /= d; }
    float3 c = float3(0.5f - x, 0.5f - y, 0.5f - z);
    return float4(c, (c.x + c.y + c.z) / 3.0f);
}
inline float km_gradient(float3 p, uint type) {
    float r = p.x;
    if (type == 1u) { r = max(p.x, 0.0f); r *= r; }
    else if (type == 2u) { r = saturate(p.x); r = 3.0f * r * r - 2.0f * r * r * r; }
    else if (type == 3u) r = (p.x + p.y) * 0.5f;
    else if (type == 4u) r = atan2(p.y, p.x) / 6.283185307179586f + 0.5f;
    else if (type >= 5u) {
        r = max(0.999999f - length(p), 0.0f);
        if (type == 5u) r *= r;
    }
    return r;
}
inline float km_checker(float3 p) {
    p = (p + 0.000001f) * 0.999999f;
    uint3 i = uint3(abs(int3(floor(p))));
    return ((i.x % 2u == i.y % 2u) == (i.z % 2u != 0u)) ? 1.0f : 0.0f;
}
// x = tint, y = mortar
KM_FN float2 km_brick(float3 p, float msize, float msmooth, float bias, float bw, float rh, float offs, int ofreq, float squash, int sfreq) {
    float offset = 0.0f;
    int row = int(floor(p.y / rh));
    if (ofreq != 0 && sfreq != 0) {
        uint ar = uint(abs(row)); // Vulkan leaves % of a negative number undefined
        bw *= ar % uint(abs(sfreq)) != 0u ? 1.0f : squash;
        offset = ar % uint(abs(ofreq)) != 0u ? 0.0f : bw * offs;
    }
    int num = int(floor((p.x + offset) / bw));
    float x = (p.x + offset) - bw * float(num);
    float y = p.y - rh * float(row);
    uint n = uint((row << 16) + (num & 0xFFFF));
    n = (n + 1013u) & 0x7fffffffu;
    n = (n >> 13u) ^ n;
    uint nn = (n * (n * n * 60493u + 19990303u) + 1376312589u) & 0x7fffffffu;
    float tint = saturate(0.5f * (float(nn) / 1073741824.0f) + bias);
    float md = min(min(x, y), min(bw - x, rh - y));
    float m = 0.0f;
    if (md < msize) {
        if (msmooth == 0.0f) m = 1.0f;
        else {
            float t = saturate((1.0f - md / msize) / msmooth);
            m = t * t * (3.0f - 2.0f * t);
        }
    }
    return float2(tint, m);
}

// ---- colour (util/color.h, svm/color_util.h) ----
inline float3 km_to_hsv(float3 c) {
    float mx = max(c.x, max(c.y, c.z)), mn = min(c.x, min(c.y, c.z));
    float d = mx - mn, h = 0.0f, s = mx != 0.0f ? d / mx : 0.0f;
    if (s != 0.0f) {
        float3 k = (float3(mx) - c) / d;
        h = c.x == mx ? k.z - k.y : c.y == mx ? 2.0f + k.x - k.z : 4.0f + k.y - k.x;
        h /= 6.0f;
        if (h < 0.0f) h += 1.0f;
    }
    return float3(h, s, mx);
}
inline float3 km_from_hsv(float3 c) {
    float h = c.x == 1.0f ? 0.0f : c.x;
    h *= 6.0f;
    float i = floor(h), f = h - i;
    float p = c.z * (1.0f - c.y), q = c.z * (1.0f - c.y * f), t = c.z * (1.0f - c.y * (1.0f - f));
    float3 r = float3(c.z, p, q);
    if (i == 0.0f) r = float3(c.z, t, p);
    if (i == 1.0f) r = float3(q, c.z, p);
    if (i == 2.0f) r = float3(p, c.z, t);
    if (i == 3.0f) r = float3(p, q, c.z);
    if (i == 4.0f) r = float3(t, p, c.z);
    return c.y == 0.0f ? float3(c.z) : r;
}
inline float km_burn(float a, float b, float t) {
    float m = 1.0f - t + t * b;
    return m <= 0.0f ? 0.0f : saturate(1.0f - (1.0f - a) / m);
}
inline float km_dodge(float a, float b, float t) {
    float m = 1.0f - t * b;
    return a == 0.0f ? 0.0f : m <= 0.0f ? 1.0f : min(a / m, 1.0f);
}
inline float km_overlay(float a, float b, float t) {
    return a < 0.5f ? a * (1.0f - t + 2.0f * t * b) : 1.0f - (1.0f - t + 2.0f * t * (1.0f - b)) * (1.0f - a);
}
KM_FN float3 km_blend(uint mode, float3 a, float3 b, float t) {
    float tm = 1.0f - t;
    float3 r = a;
    switch (mode) {
        case 1u: r = mix(a, a + b, t); break;
        case 2u: r = mix(a, a * b, t); break;
        case 3u: r = mix(a, a - b, t); break;
        case 4u: r = float3(1.0f) - (float3(tm) + t * (float3(1.0f) - b)) * (float3(1.0f) - a); break;
        case 5u: r = float3(b.x != 0.0f ? tm * a.x + t * a.x / b.x : a.x, b.y != 0.0f ? tm * a.y + t * a.y / b.y : a.y,
                               b.z != 0.0f ? tm * a.z + t * a.z / b.z : a.z); break;
        case 6u: r = mix(a, abs(a - b), t); break;
        case 7u: r = mix(a, min(a, b), t); break;
        case 8u: r = mix(a, max(a, b), t); break;
        case 9u: r = float3(km_overlay(a.x, b.x, t), km_overlay(a.y, b.y, t), km_overlay(a.z, b.z, t)); break;
        case 10u: r = float3(km_dodge(a.x, b.x, t), km_dodge(a.y, b.y, t), km_dodge(a.z, b.z, t)); break;
        case 11u: r = float3(km_burn(a.x, b.x, t), km_burn(a.y, b.y, t), km_burn(a.z, b.z, t)); break;
        case 12u: {
            float3 s = float3(1.0f) - (float3(1.0f) - b) * (float3(1.0f) - a);
            r = tm * a + t * ((float3(1.0f) - a) * b * a + a * s); break;
        }
        case 13u: r = a + t * (2.0f * b - 1.0f); break;
        case 14u: r = max(mix(a, a + b - 2.0f * a * b, t), float3(0.0f)); break;
        case 15u: {
            float3 hb = km_to_hsv(b);
            float3 ha = km_to_hsv(a);
            if (hb.y != 0.0f) r = mix(a, km_from_hsv(float3(hb.x, ha.y, ha.z)), t);
            break;
        }
        case 16u: {
            float3 ha = km_to_hsv(a);
            if (ha.y != 0.0f) r = km_from_hsv(float3(ha.x, tm * ha.y + t * km_to_hsv(b).y, ha.z));
            break;
        }
        case 17u: {
            float3 ha = km_to_hsv(a);
            ha.z = tm * ha.z + t * km_to_hsv(b).z;
            r = km_from_hsv(ha); break;
        }
        case 18u: {
            float3 hb = km_to_hsv(b);
            float3 ha = km_to_hsv(a);
            if (hb.y != 0.0f) r = mix(a, km_from_hsv(float3(hb.x, hb.y, ha.z)), t);
            break;
        }
        default: r = mix(a, b, t); break;
    }
    return r;
}
inline float km_spow(float a, float b) {
    float r = a == 0.0f ? 0.0f : pow(max(abs(a), 1.17549435e-38f), b);
    if (a < 0.0f && fract(b * 0.5f) != 0.0f) r = -r;
    if (b == 0.0f) r = 1.0f;
    return a < 0.0f && b != floor(b) ? 0.0f : r;
}
inline float km_slog(float a, float b) {
    bool ok = a > 0.0f && b > 0.0f && b != 1.0f;
    return ok ? log(ok ? a : 1.0f) / log(ok ? b : 2.0f) : 0.0f;
}
inline float km_fresnel(float c, float eta) {
    c = abs(c);
    float g2 = eta * eta - 1.0f + c * c;
    float g = sqrt(max(g2, 0.0f));
    float a = (g - c) / (g + c);
    float b = (c * (g + c) - 1.0f) / (c * (g - c) + 1.0f);
    return g2 <= 0.0f ? 1.0f : 0.5f * a * a * (1.0f + b * b);
}
inline float4 km_div(float4 a, float4 b) {
    return float4(b.x != 0.0f ? a.x / b.x : 0.0f, b.y != 0.0f ? a.y / b.y : 0.0f, b.z != 0.0f ? a.z / b.z : 0.0f, b.w != 0.0f ? a.w / b.w : 0.0f);
}
inline float km_smin(float a, float b, float k) {
    float h = k == 0.0f ? 0.0f : max(k - abs(a - b), 0.0f) / k;
    return min(a, b) - h * h * h * k * (1.0f / 6.0f);
}
inline float3 km_map_range(uint mode, float3 x, float3 a, float3 b, float3 c, float3 d, float3 steps) {
    uint type = mode & 3u;
    float3 f = km_div(float4(x - a, 0.0f), float4(b - a, 1.0f)).xyz;
    if (type == 1u) f = km_div(float4(floor(f * (steps + 1.0f)), 0.0f), float4(steps, 1.0f)).xyz;
    if (type >= 2u) {
        f = saturate(f);
        f = type == 2u ? f * f * (3.0f - 2.0f * f) : f * f * f * (f * (f * 6.0f - 15.0f) + 10.0f);
    }
    float3 r = c + f * (d - c);
    if ((mode & 4u) != 0u && type < 2u) r = clamp(r, min(c, d), max(c, d));
    return r;
}

// `sample_tex_lod` / `sample_tex_nearest` with one exit
KM_FN float4 km_image(int id, float2 uv, float lod_uv, bool nearest, device const GpuTexDesc* descs, device const uchar* pixels) {
    float4 r = float4(1.0f);
    if (id >= 0) {
        GpuTexDesc d = descs[id];
        uint w = d.width, h = d.height, off = d.offset, srgb = d.is_srgb & 1u;
        if (w != 0u && h != 0u) {
            uint levels = nearest ? 1u : clamp(d.is_srgb >> 8u, 1u, 16u);
            float lod = clamp(lod_uv + 0.5f * log2(float(w) * float(h)), 0.0f, float(levels - 1u));
            uint l0 = uint(lod);
            float t = lod - float(l0);
            for (uint k = 0u; k < 16u; ++k) {
                if (k >= l0) break;
                off += w * h * 4u;
                w = max(w >> 1u, 1u);
                h = max(h >> 1u, 1u);
            }
            if (nearest) {
                float2 f = uv - floor(uv);
                r = fetch_texel(off, w, min(uint(f.x * float(w)), w - 1u), min(uint(f.y * float(h)), h - 1u), srgb, pixels);
            } else {
                r = kiln_bilinear_level(off, w, h, srgb, uv, pixels);
                if (t > 0.0f && l0 + 1u < levels) r = mix(r, kiln_bilinear_level(off + w * h * 4u, max(w >> 1u, 1u), max(h >> 1u, 1u), srgb, uv, pixels), t);
            }
        }
    }
    return r;
}

#define KM_K 1u
#define KM_IN 2u
#define KM_OUT 3u
#define KM_ADD 4u
#define KM_SUB 5u
#define KM_MUL 6u
#define KM_DIV 7u
#define KM_MAD 8u
#define KM_POW 9u
#define KM_LOG 10u
#define KM_SQRT 11u
#define KM_ISQRT 12u
#define KM_ABS 13u
#define KM_EXP 14u
#define KM_MIN 15u
#define KM_MAX 16u
#define KM_LT 17u
#define KM_GT 18u
#define KM_SIGN 19u
#define KM_CMP 20u
#define KM_SMIN 21u
#define KM_SMAX 22u
#define KM_ROUND 23u
#define KM_FLOOR 24u
#define KM_CEIL 25u
#define KM_TRUNC 26u
#define KM_FRACT 27u
#define KM_MOD 28u
#define KM_FMOD 29u
#define KM_WRAP 30u
#define KM_SNAP 31u
#define KM_PINGPONG 32u
#define KM_SIN 33u
#define KM_COS 34u
#define KM_TAN 35u
#define KM_ASIN 36u
#define KM_ACOS 37u
#define KM_ATAN 38u
#define KM_ATAN2 39u
#define KM_SINH 40u
#define KM_COSH 41u
#define KM_TANH 42u
#define KM_DOT 43u
#define KM_CROSS 44u
#define KM_LEN 45u
#define KM_DIST 46u
#define KM_NORM 47u
#define KM_REFLECT 48u
#define KM_REFRACT 49u
#define KM_FACEFWD 50u
#define KM_PROJECT 51u
#define KM_COMB 52u
#define KM_MIX 53u
#define KM_BLEND 54u
#define KM_HSV 55u
#define KM_GAMMA 56u
#define KM_BRICON 57u
#define KM_INVERT 58u
#define KM_TOHSV 59u
#define KM_FROMHSV 60u
#define KM_BW 61u
#define KM_LUT 62u
#define KM_MAPR 63u
#define KM_MTX 64u
#define KM_VROT 65u
#define KM_NMAP 66u
#define KM_FRESNEL 67u
#define KM_FACING 68u
#define KM_NOISE 69u
#define KM_VORONOI 70u
#define KM_WAVE 71u
#define KM_MAGIC 72u
#define KM_GRADIENT 73u
#define KM_CHECKER 74u
#define KM_BRICK 75u
#define KM_WHITE 76u
#define KM_IMAGE 77u
#define KM_CLAMP 78u

// One argument: an inline float, or register | component << 8 (0 = xyz, 1..4 = splat of x y z w).
inline float4 km_sel(uint w, bool imm, float4 v) {
    uint c = imm ? 0u : w >> 8u;
    float4 r = c == 0u ? v : float4(c == 1u ? v.x : c == 2u ? v.y : c == 3u ? v.z : v.w);
    return imm ? float4(as_type<float>(w)) : r;
}
#define KM_ARG(i) km_sel(prog[ap + (i)], (imm & (1u << (i))) != 0u, r[min(prog[ap + (i)] & 255u, uint(KM_REGS - 1))])

// Pixels per unit of the place a texture reads: its last two arguments (kiln-mat `stretch`) against the pixel here.
// Input + 4: the use of the texture is bent (kiln-mat `Use`), so its mean is a little off. Calm is worth that with few
// samples; from 16 on the picture is the exact one.
inline float3 km_wide(thread const KmCtx& cx, float k, float src) {
    if (src > 3.5f) { src -= 4.0f; k *= saturate((16.0f - cx.many) * (1.0f / 15.0f)); }
    return float3(abs(k) * (src < 0.5f ? cx.px.x : src < 1.5f ? cx.px.y : src < 2.5f ? cx.px.z : cx.px.w), cx.slant, cx.many);
}

// Run `count` instructions at `prog[pc]`, then `tn.count` at `tn.pc` for each further turn (the bump's height at three points),
// all in one loop; with KM_APART (see km_noise_tex) the caller runs each turn. Bounded: no jumps, every loop inside an op has a
// fixed limit; a non-finite result becomes 0.
#ifdef KM_APART
KM_FN void km_run(device const uint* prog, uint pc, uint count, thread const KmCtx& cx, thread KmOut& ko,
#else
KM_FN void km_run(device const uint* prog, uint pc, uint count, thread KmCtx& cx, thread KmOut& ko, thread KmTurns& tn,
#endif
                  device const GpuTexDesc* tex_descs, device const uchar* tex_pixels) {
    float4 r[KM_REGS];
    uint base = pc;
#ifdef KM_APART
    count = min(count, KM_MAX_OPS);
    for (uint n = 0u; n < count; ++n) {
#else
    uint left = min(count, KM_MAX_OPS), each = min(tn.count, KM_MAX_OPS), turn = 0u;
    uint total = left + (tn.n - 1u) * each;
    for (uint n = 0u; n < total; ++n) {
        if (left == 0u) { // the next turn
            tn.h[max(turn, 1u) - 1u] = ko.bump;
            KmPlace q = tn.at[min(turn, 2u)];
            cx.pos = q.pos; cx.lpos = q.lpos; cx.gen = q.gen; cx.uv = q.uv;
            cx.base = q.base; cx.metal = q.metal; cx.rough = q.rough; cx.alpha = q.alpha; cx.emit = q.emit;
            ko.bump = 0.0f;
            pc = tn.pc;
            base = pc;
            left = each;
            ++turn;
        }
        --left;
#endif
        uint w0 = prog[pc], imm = prog[pc + 1u];
        uint op = w0 & 255u, dst = min((w0 >> 8u) & 255u, uint(KM_REGS - 1)), mode = (w0 >> 16u) & 255u, na = w0 >> 24u;
        uint ap = pc + 2u;
        pc = ap + na;
        float4 v = float4(0.0f);
        if (op == KM_K) {
            v.xyz = float3(as_type<float>(prog[ap]), as_type<float>(prog[ap + 1u]), as_type<float>(prog[ap + 2u]));
            v.w = v.x;
            r[dst] = v;
        } else {
        bool keep = true; // no `continue` inside the switch: NVIDIA's compiler can lose the loop's step there
        float4 a = na > 0u ? KM_ARG(0u) : float4(0.0f);
        float4 b = na > 1u ? KM_ARG(1u) : float4(0.0f);
        float4 c = na > 2u ? KM_ARG(2u) : float4(0.0f);
        // extra scalar arguments of the texture ops
        float x[8];
        for (uint i = 0u; i < 8u; ++i) x[i] = i + 3u < na ? KM_ARG(3u + i).x : 0.0f;
        switch (op) {
            case KM_IN:
                switch (mode) {
                    case 0u: v.xyz = float3(cx.uv, 0.0f); break;
                    case 1u: v.xyz = cx.gen; break;
                    case 2u: v.xyz = cx.lpos; break;
                    case 3u: v.xyz = cx.pos; break;
                    case 4u: v.xyz = cx.n; break;
                    case 5u: v.xyz = cx.gn; break;
                    case 6u: v.xyz = cx.tan; break;
                    case 7u: v.xyz = cx.wo; break;
                    case 8u: v = float4(cx.rnd); break;
                    case 9u: v.xyz = cx.oloc; break;
                    case 10u: v = float4(1.0f - cx.front); break;
                    case 11u: v.xyz = cx.base; break;
                    case 12u: v = float4(cx.metal); break;
                    case 13u: v = float4(cx.rough); break;
                    case 14u: v = float4(cx.alpha); break;
                    case 15u: v.xyz = cx.emit; break;
                    case 16u: v.xyz = cx.on; break;
                }
                break;
            case KM_OUT:
                if (!all(isfinite(a))) a = float4(0.0f);
                ko.mask |= 1u << mode;
                switch (mode) {
                    case 0u: ko.base = a.xyz; break;
                    case 1u: ko.metal = a.x; break;
                    case 2u: ko.rough = a.x; break;
                    case 3u: ko.normal = a.xyz; break;
                    case 4u: ko.bump = a.x; break;
                    case 5u: ko.emit = a.xyz; break;
                    case 6u: ko.emit_strength = a.x; break;
                    case 7u: ko.alpha = a.x; break;
                    case 8u: ko.coat = a.x; break;
                    case 9u: ko.coat_rough = a.x; break;
                    case 10u: ko.trans = a.x; break;
                    case 11u: ko.ior = a.x; break;
                    case 12u: ko.spec = a.x; break;
                    case 13u: ko.spec_tint = a.xyz; break;
                    case 14u: ko.aniso = a.x; break;
                    case 15u: ko.aniso_rot = a.x; break;
                    case 16u: ko.translucent = a.x; break;
                }
                keep = false;
                break;
            case KM_ADD: v = a + b; break;
            case KM_SUB: v = a - b; break;
            case KM_MUL: v = a * b; break;
            case KM_DIV: v = km_div(a, b); break;
            case KM_MAD: v = a * b + c; break;
            case KM_POW: v = float4(km_spow(a.x, b.x), km_spow(a.y, b.y), km_spow(a.z, b.z), km_spow(a.w, b.w)); break;
            case KM_LOG: v = float4(km_slog(a.x, b.x)); break;
            case KM_SQRT: v = float4(a.x > 0.0f ? sqrt(a.x) : 0.0f); break;
            case KM_ISQRT: v = float4(a.x > 0.0f ? 1.0f / sqrt(a.x) : 0.0f); break;
            case KM_ABS: v = abs(a); break;
            case KM_EXP: v = float4(exp(a.x)); break;
            case KM_MIN: v = min(a, b); break;
            case KM_MAX: v = max(a, b); break;
            case KM_LT: v = float4(a.x < b.x ? 1.0f : 0.0f); break;
            case KM_GT: v = float4(a.x > b.x ? 1.0f : 0.0f); break;
            case KM_SIGN: v = sign(a); break;
            case KM_CMP: v = float4((a.x == b.x || abs(a.x - b.x) <= max(c.x, 1e-5f)) ? 1.0f : 0.0f); break;
            case KM_SMIN: v = float4(km_smin(a.x, b.x, c.x)); break;
            case KM_SMAX: v = float4(-km_smin(-a.x, -b.x, c.x)); break;
            case KM_ROUND: v = floor(a + 0.5f); break;
            case KM_FLOOR: v = floor(a); break;
            case KM_CEIL: v = ceil(a); break;
            case KM_TRUNC: v = trunc(a); break;
            case KM_FRACT: v = a - floor(a); break;
            case KM_MOD: v = float4(b.x != 0.0f ? fmod(a.x, b.x) : 0.0f, b.y != 0.0f ? fmod(a.y, b.y) : 0.0f, b.z != 0.0f ? fmod(a.z, b.z) : 0.0f, b.w != 0.0f ? fmod(a.w, b.w) : 0.0f); break;
            case KM_FMOD: v = float4(b.x != 0.0f ? a.x - floor(a.x / b.x) * b.x : 0.0f); break;
            case KM_WRAP: { // a value, b max, c min
                float4 d = b - c;
                float4 q = km_div(a - c, d);
                v = float4(d.x != 0.0f ? a.x - d.x * floor(q.x) : c.x, d.y != 0.0f ? a.y - d.y * floor(q.y) : c.y,
                           d.z != 0.0f ? a.z - d.z * floor(q.z) : c.z, d.w != 0.0f ? a.w - d.w * floor(q.w) : c.w);
                break;
            }
            case KM_SNAP: v = floor(km_div(a, b)) * b; break;
            case KM_PINGPONG: {
                float s = b.x * 2.0f;
                float f = s != 0.0f ? (a.x - b.x) / s : 0.0f;
                v = float4(b.x != 0.0f ? abs((f - floor(f)) * s - b.x) : 0.0f);
                break;
            }
            case KM_SIN: v = sin(a); break;
            case KM_COS: v = cos(a); break;
            case KM_TAN: v = tan(a); break;
            case KM_ASIN: v = float4(asin(clamp(a.x, -1.0f, 1.0f))); break;
            case KM_ACOS: v = float4(acos(clamp(a.x, -1.0f, 1.0f))); break;
            case KM_ATAN: v = float4(atan(a.x)); break;
            case KM_ATAN2: v = float4((a.x == 0.0f && b.x == 0.0f) ? 0.0f : atan2(a.x, b.x)); break;
            case KM_SINH: v = float4(sinh(a.x)); break;
            case KM_COSH: v = float4(cosh(a.x)); break;
            case KM_TANH: v = float4(tanh(clamp(a.x, -40.0f, 40.0f))); break;
            case KM_DOT: v = float4(dot(a.xyz, b.xyz)); break;
            case KM_CROSS: v.xyz = cross(a.xyz, b.xyz); break;
            case KM_LEN: v = float4(length(a.xyz)); break;
            case KM_DIST: v = float4(length(a.xyz - b.xyz)); break;
            case KM_NORM: { float l = length(a.xyz); v.xyz = l != 0.0f ? a.xyz / l : float3(0.0f); break; }
            case KM_REFLECT: { float l = length(b.xyz); float3 m = l != 0.0f ? b.xyz / l : float3(0.0f); v.xyz = a.xyz - 2.0f * m * dot(a.xyz, m); break; }
            case KM_REFRACT: {
                float l = length(b.xyz);
                float3 m = l != 0.0f ? b.xyz / l : float3(0.0f);
                float d = dot(m, a.xyz);
                float k = 1.0f - c.x * c.x * (1.0f - d * d);
                v.xyz = k < 0.0f ? float3(0.0f) : c.x * a.xyz - (c.x * d + sqrt(k)) * m;
                break;
            }
            case KM_FACEFWD: v.xyz = dot(c.xyz, b.xyz) < 0.0f ? a.xyz : -a.xyz; break;
            case KM_PROJECT: { float l = dot(b.xyz, b.xyz); v.xyz = l != 0.0f ? dot(a.xyz, b.xyz) / l * b.xyz : float3(0.0f); break; }
            case KM_COMB: v.xyz = float3(a.x, b.x, c.x); break;
            case KM_MIX: v = a + (b - a) * c.x; break;
            case KM_BLEND: v.xyz = km_blend(mode, a.xyz, b.xyz, c.x); break;
            case KM_HSV: { // c, hue, sat, val, fac
                float3 h = km_to_hsv(a.xyz);
                h.x = fract(h.x + b.x + 0.5f);
                h.y = saturate(h.y * c.x);
                h.z *= x[0];
                h = km_from_hsv(h);
                v.xyz = max(mix(a.xyz, h, x[1]), float3(0.0f));
                break;
            }
            case KM_GAMMA: v.xyz = b.x == 0.0f ? float3(1.0f) : float3(a.x > 0.0f ? pow(a.x, b.x) : a.x, a.y > 0.0f ? pow(a.y, b.x) : a.y, a.z > 0.0f ? pow(a.z, b.x) : a.z); break;
            case KM_BRICON: v.xyz = max((1.0f + c.x) * a.xyz + (b.x - c.x * 0.5f), float3(0.0f)); break;
            case KM_INVERT: v.xyz = mix(a.xyz, float3(1.0f) - a.xyz, b.x); break;
            case KM_TOHSV: v.xyz = km_to_hsv(a.xyz); break;
            case KM_FROMHSV: v.xyz = km_from_hsv(a.xyz); break;
            case KM_BW: v = float4(dot(a.xyz, float3(0.2126390059f, 0.7151686788f, 0.0721923154f))); break;
            case KM_LUT: { // a = fac; words: table offset (from the program start), then x min, 1 / range (curves)
                uint t = base + prog[ap + 1u];
                float f = saturate((a.x - as_type<float>(prog[ap + 2u])) * as_type<float>(prog[ap + 3u])) * 255.0f;
                uint i0 = min(uint(f), 255u), i1 = min(i0 + 1u, 255u);
                float k = mode != 0u ? 0.0f : f - float(i0);
                float3 l0 = float3(as_type<float>(prog[t + i0 * 3u]), as_type<float>(prog[t + i0 * 3u + 1u]), as_type<float>(prog[t + i0 * 3u + 2u]));
                float3 l1 = float3(as_type<float>(prog[t + i1 * 3u]), as_type<float>(prog[t + i1 * 3u + 1u]), as_type<float>(prog[t + i1 * 3u + 2u]));
                v.xyz = mix(l0, l1, k);
                break;
            }
            case KM_MAPR: v.xyz = km_map_range(mode, a.xyz, b.xyz, c.xyz, KM_ARG(3u).xyz, KM_ARG(4u).xyz, float3(x[2])); break;
            case KM_MTX: { // nine raw words after a: rows of a constant matrix
                float3 m0 = float3(as_type<float>(prog[ap + 1u]), as_type<float>(prog[ap + 2u]), as_type<float>(prog[ap + 3u]));
                float3 m1 = float3(as_type<float>(prog[ap + 4u]), as_type<float>(prog[ap + 5u]), as_type<float>(prog[ap + 6u]));
                float3 m2 = float3(as_type<float>(prog[ap + 7u]), as_type<float>(prog[ap + 8u]), as_type<float>(prog[ap + 9u]));
                v.xyz = float3(dot(m0, a.xyz), dot(m1, a.xyz), dot(m2, a.xyz));
                break;
            }
            case KM_VROT: { // p, axis, angle
                float l = length(b.xyz);
                float3 ax = l != 0.0f ? b.xyz / l : float3(0.0f);
                float cs = cos(c.x), sn = sin(c.x);
                v.xyz = l != 0.0f ? a.xyz * cs + cross(ax, a.xyz) * sn + ax * dot(ax, a.xyz) * (1.0f - cs) : a.xyz;
                break;
            }
            case KM_NMAP: { // colour, strength (tangent space; svm/tex_coord.h svm_node_normal_map)
                float3 m = 2.0f * (a.xyz - 0.5f);
                float s = max(b.x, 0.0f);
                m.x *= s; m.y *= s;
                m.z = mix(1.0f, m.z, saturate(s));
                float back = cx.front > 0.5f ? 1.0f : -1.0f; // Cycles turns the finished normal; cx.n is turned already
                float3 nn = back * (cx.tan * m.x + cx.bitan * m.y) + cx.n * m.z;
                float l = length(nn);
                v.xyz = l > 0.0f ? nn / l : cx.n;
                break;
            }
            case KM_FRESNEL: {
                float eta = max(a.x, 1e-5f);
                v = float4(km_fresnel(dot(cx.wo, cx.n), cx.front > 0.5f ? eta : 1.0f / eta));
                break;
            }
            case KM_FACING: { // Layer Weight > Facing
                float f = abs(dot(cx.wo, cx.n));
                float bl = a.x;
                if (bl != 0.5f) {
                    bl = clamp(bl, 0.0f, 1.0f - 1e-5f);
                    f = pow(f, bl < 0.5f ? 2.0f * bl : 0.5f / (1.0f - bl));
                }
                v = float4(1.0f - f);
                break;
            }
            // p, w, scale, detail, rough, lac, distort, offset, gain, stretch, input
            case KM_NOISE: {
                uint dim = (mode >> 5u) + 1u;
                float4 p = float4(a.xyz, b.x) * c.x;
                if (dim == 1u) p = float4(p.w, 0.0f, 0.0f, 0.0f);
                else if (dim == 2u) p = float4(p.xy, 0.0f, 0.0f);
                else if (dim == 3u) p.w = 0.0f;
                v = km_noise_tex(p, dim, mode & 7u, (mode & 8u) != 0u, (mode & 16u) != 0u, clamp(x[0], 0.0f, 15.0f), max(x[1], 0.0f), x[2], x[3], x[4], x[5],
                                 km_wide(cx, x[6] * c.x, x[7]));
                break;
            }
            // p, w, scale, detail, rough, lac, smooth, exp, rand; imm bit 31 = position, bit 30 = normalize
            case KM_VORONOI: {
                uint dim = (mode >> 5u) + 1u;
                float4 p = float4(a.xyz, b.x) * c.x;
                if (dim == 1u) p = float4(p.w, 0.0f, 0.0f, 0.0f);
                else if (dim == 2u) p = float4(p.xy, 0.0f, 0.0f);
                else if (dim == 3u) p.w = 0.0f;
                v = km_voronoi(p, dim, mode & 7u, (mode >> 3u) & 3u, (imm & 0x40000000u) != 0u, (imm & 0x80000000u) != 0u, c.x, x[0], x[1], x[2], x[3], x[4], x[5]);
                break;
            }
            // p, scale, distort, detail, dscale, drough, phase, stretch, input
            case KM_WAVE: v = float4(km_wave(a.xyz * b.x, mode & 1u, (mode >> 1u) & 3u, (mode >> 3u) & 3u, c.x, x[0], x[1], x[2], x[3], km_wide(cx, x[4] * b.x, x[5]))); break;
            case KM_MAGIC: v = km_magic(a.xyz * b.x, int(mode), c.x); break;
            case KM_GRADIENT: v = float4(saturate(km_gradient(a.xyz, mode))); break;
            case KM_CHECKER: { float f = km_checker(a.xyz * b.x); v = float4(f); break; }
            // p, scale, size, smooth, bias, width, height, offset, freq, squash, sfreq -> x tint, w mortar
            case KM_BRICK: {
                float2 t = km_brick(a.xyz * b.x, c.x, x[0], x[1], x[2], x[3], x[4], int(mode & 15u), x[5], int(mode >> 4u));
                v = float4(t.x, t.x, t.x, t.y);
                break;
            }
            case KM_WHITE: {
                float4 p = float4(a.xyz, b.x);
                uint dim = mode + 1u;
                if (dim == 1u) p = float4(p.w, 0.0f, 0.0f, 0.0f);
                v = float4(km_hash3(p, dim), km_hashf(p, dim));
                break;
            }
            // uv; mode bit 0 clamp, bit 1 nearest; word 1 = texture id
            case KM_IMAGE: {
                float2 uv = float2(a.x, 1.0f - a.y);
                int id = int(prog[ap + 1u]);
                if ((mode & 1u) != 0u) uv = clamp(uv, float2(0.0f), float2(0.99999f));
                v = km_image(id, uv, cx.lod, (mode & 2u) != 0u, tex_descs, tex_pixels);
                break;
            }
            case KM_CLAMP: v = min(max(a, b), c); break;
        }
        if (keep) r[dst] = float4(isfinite(v.x) ? v.x : 0.0f, isfinite(v.y) ? v.y : 0.0f, isfinite(v.z) ? v.z : 0.0f, isfinite(v.w) ? v.w : 0.0f);
        }
    }
#ifndef KM_APART
    tn.h[max(turn, 1u) - 1u] = ko.bump;
#endif
}

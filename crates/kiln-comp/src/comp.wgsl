// SPDX-License-Identifier: GPL-2.0-or-later
// Kiln compositor kernels. The node formulas are ported from Blender's compositor
// (source/blender/compositor, source/blender/nodes/composite, blenlib math_color.cc,
// blenkernel material.cc ramp_blend), Copyright Blender Authors, GPL-2.0-or-later.
// Kiln as a whole is GPL-3.0-or-later.
//
// Images are storage buffers of vec4<f32> (scene-linear RGBA), rows stored top-down. Texel coordinates
// follow Blender (y up from the bottom row), so every formula reads exactly as in Blender; `idx` flips.
// Sampling matches Blender's CPU compositor: bilinear at u = uv * size - 0.5 with an extend (clamp) or
// zero border.

struct P {
    sa: vec2<i32>,
    sb: vec2<i32>,
    sc: vec2<i32>,
    so: vec2<i32>,
    mode: i32,
    flag: i32,
    n: i32,
    k: i32,
    f0: vec4<f32>,
    f1: vec4<f32>,
    f2: vec4<f32>,
    f3: vec4<f32>,
    f4: vec4<f32>,
    f5: vec4<f32>,
    f6: vec4<f32>,
    // Constant inputs for a, b, c (flag bits 1, 2, 4).
    ka: vec4<f32>,
    kb: vec4<f32>,
    kc: vec4<f32>,
};

@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> a: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> b: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> c: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> o: array<vec4<f32>>;

const LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);
const FLT_MAX = 3.40282347e38;

fn idx(t: vec2<i32>, s: vec2<i32>) -> i32 {
    return (s.y - 1 - t.y) * s.x + t.x;
}

fn inside(t: vec2<i32>, s: vec2<i32>) -> bool {
    return t.x >= 0 && t.y >= 0 && t.x < s.x && t.y < s.y;
}

fn ld_a(t: vec2<i32>) -> vec4<f32> {
    return a[idx(clamp(t, vec2<i32>(0), p.sa - 1), p.sa)];
}
fn ldz_a(t: vec2<i32>) -> vec4<f32> {
    if (!inside(t, p.sa)) {
        return vec4<f32>(0.0);
    }
    return a[idx(t, p.sa)];
}
fn ld_b(t: vec2<i32>) -> vec4<f32> {
    return b[idx(clamp(t, vec2<i32>(0), p.sb - 1), p.sb)];
}
fn ldz_b(t: vec2<i32>) -> vec4<f32> {
    if (!inside(t, p.sb)) {
        return vec4<f32>(0.0);
    }
    return b[idx(t, p.sb)];
}
fn ld_o(t: vec2<i32>) -> vec4<f32> {
    return o[idx(t, p.so)];
}
fn ldz_o(t: vec2<i32>) -> vec4<f32> {
    if (!inside(t, p.so)) {
        return vec4<f32>(0.0);
    }
    return o[idx(t, p.so)];
}
fn st_o(t: vec2<i32>, v: vec4<f32>) {
    o[idx(t, p.so)] = v;
}

// Inputs that may be constants.
fn in_a(t: vec2<i32>) -> vec4<f32> {
    if ((p.flag & 1) != 0) {
        return p.ka;
    }
    return ld_a(t);
}
fn in_b(t: vec2<i32>) -> vec4<f32> {
    if ((p.flag & 2) != 0) {
        return p.kb;
    }
    return ld_b(t);
}
fn in_c(t: vec2<i32>) -> vec4<f32> {
    if ((p.flag & 4) != 0) {
        return p.kc;
    }
    return c[idx(clamp(t, vec2<i32>(0), p.sc - 1), p.sc)];
}
// Colour -> float socket conversion (IMB_colormanagement_get_luminance, Rec.709 luma).
fn lum(v: vec4<f32>) -> f32 {
    return dot(v.rgb, LUMA);
}
// Float socket read of input a, b or c: flag bits 5-6 / 7-8 / 9-10 give the source socket type:
// 0 colour (luminance), 1 float (stored as v,v,v,1), 2 vector (average of x, y, z).
fn fl(v: vec4<f32>, shift: u32) -> f32 {
    let m = (p.flag >> shift) & 3;
    if (m == 1) {
        return v.x;
    }
    if (m == 2) {
        return (v.x + v.y + v.z) * (1.0 / 3.0);
    }
    return lum(v);
}
fn fa(v: vec4<f32>) -> f32 {
    return fl(v, 5u);
}
fn fb(v: vec4<f32>) -> f32 {
    return fl(v, 7u);
}
fn fc(v: vec4<f32>) -> f32 {
    return fl(v, 9u);
}

fn bil_a(uv: vec2<f32>, zero: bool) -> vec4<f32> {
    let u = uv * vec2<f32>(p.sa) - 0.5;
    let f = floor(u);
    let t = vec2<i32>(f);
    let w = u - f;
    var c00: vec4<f32>;
    var c10: vec4<f32>;
    var c01: vec4<f32>;
    var c11: vec4<f32>;
    if (zero) {
        c00 = ldz_a(t);
        c10 = ldz_a(t + vec2<i32>(1, 0));
        c01 = ldz_a(t + vec2<i32>(0, 1));
        c11 = ldz_a(t + vec2<i32>(1, 1));
    } else {
        c00 = ld_a(t);
        c10 = ld_a(t + vec2<i32>(1, 0));
        c01 = ld_a(t + vec2<i32>(0, 1));
        c11 = ld_a(t + vec2<i32>(1, 1));
    }
    return mix(mix(c00, c10, w.x), mix(c01, c11, w.x), w.y);
}

fn bil_b(uv: vec2<f32>, zero: bool) -> vec4<f32> {
    let u = uv * vec2<f32>(p.sb) - 0.5;
    let f = floor(u);
    let t = vec2<i32>(f);
    let w = u - f;
    var c00: vec4<f32>;
    var c10: vec4<f32>;
    var c01: vec4<f32>;
    var c11: vec4<f32>;
    if (zero) {
        c00 = ldz_b(t);
        c10 = ldz_b(t + vec2<i32>(1, 0));
        c01 = ldz_b(t + vec2<i32>(0, 1));
        c11 = ldz_b(t + vec2<i32>(1, 1));
    } else {
        c00 = ld_b(t);
        c10 = ld_b(t + vec2<i32>(1, 0));
        c01 = ld_b(t + vec2<i32>(0, 1));
        c11 = ld_b(t + vec2<i32>(1, 1));
    }
    return mix(mix(c00, c10, w.x), mix(c01, c11, w.x), w.y);
}

// blenlib math_color.cc
fn rgb_to_hsv(col: vec3<f32>) -> vec3<f32> {
    var r = col.x;
    var g = col.y;
    var bb = col.z;
    var k = 0.0;
    if (g < bb) {
        let t = g;
        g = bb;
        bb = t;
        k = -1.0;
    }
    var min_gb = bb;
    if (r < g) {
        let t = r;
        r = g;
        g = t;
        k = -2.0 / 6.0 - k;
        min_gb = min(g, bb);
    }
    let chroma = r - min_gb;
    return vec3<f32>(abs(k + (g - bb) / (6.0 * chroma + 1e-20)), chroma / (r + 1e-20), r);
}

fn hsv_to_rgb(hsv: vec3<f32>) -> vec3<f32> {
    let h = hsv.x;
    let n = clamp(vec3<f32>(abs(h * 6.0 - 3.0) - 1.0, 2.0 - abs(h * 6.0 - 2.0), 2.0 - abs(h * 6.0 - 4.0)), vec3<f32>(0.0), vec3<f32>(1.0));
    return ((n - 1.0) * hsv.y + 1.0) * hsv.z;
}

fn gid2(gid: vec3<u32>) -> vec2<i32> {
    return vec2<i32>(gid.xy);
}

// ---------------------------------------------------------------- utility

// o = a (same size).
@compute @workgroup_size(16, 16)
fn copy(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    st_o(t, in_a(t));
}

// o = f0.
@compute @workgroup_size(16, 16)
fn fill(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    st_o(t, p.f0);
}

// ---------------------------------------------------------------- glare (node_composite_glare.cc)

fn smooth_min(x: f32, y: f32, s: f32) -> f32 {
    if (s == 0.0) {
        return min(x, y);
    }
    let h = max(s - abs(x - y), 0.0) / s;
    return min(x, y) - h * h * s * (1.0 / 4.0);
}
fn smooth_max(x: f32, y: f32, s: f32) -> f32 {
    return -smooth_min(-x, -y, s);
}
fn adaptive_smooth_clamp(x: f32, lo: f32, hi: f32, s: f32) -> f32 {
    let range = abs(hi - lo);
    let smin = min(s, min(abs(lo), range));
    let smax = min(s, min(abs(hi), range));
    return smooth_min(hi, smooth_max(lo, x, smin), smax);
}

// mode = quality (0 high, 1 medium, 2 low); f0 = (threshold, max brightness, smoothness).
@compute @workgroup_size(16, 16)
fn highlights(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let tf = vec2<f32>(t);
    let isz = vec2<f32>(p.sa);
    var col: vec4<f32>;
    if (p.mode == 0) {
        col = ld_a(t);
    } else if (p.mode == 1) {
        col = bil_a((tf * 2.0 + 1.0) / isz, false);
    } else {
        col = (bil_a((tf * 4.0 + vec2<f32>(1.0, 1.0)) / isz, false) + bil_a((tf * 4.0 + vec2<f32>(3.0, 1.0)) / isz, false)
            + bil_a((tf * 4.0 + vec2<f32>(1.0, 3.0)) / isz, false) + bil_a((tf * 4.0 + vec2<f32>(3.0, 3.0)) / isz, false)) / 4.0;
    }
    var hsv = rgb_to_hsv(col.rgb);
    let v = adaptive_smooth_clamp(hsv.z, p.f0.x, p.f0.y, p.f0.z);
    hsv.z = v - p.f0.x;
    st_o(t, vec4<f32>(hsv_to_rgb(hsv), 1.0));
}

fn karis(c1: vec4<f32>, c2: vec4<f32>, c3: vec4<f32>, c4: vec4<f32>) -> vec4<f32> {
    let br = vec4<f32>(max(max(c1.x, c1.y), max(c1.z, c1.w)), max(max(c2.x, c2.y), max(c2.z, c2.w)),
                       max(max(c3.x, c3.y), max(c3.z, c3.w)), max(max(c4.x, c4.y), max(c4.z, c4.w)));
    let w = 1.0 / (br + 1.0);
    return (c1 * w.x + c2 * w.y + c3 * w.z + c4 * w.w) / (w.x + w.y + w.z + w.w);
}

// a -> o at half size; flag & 8: Karis average (first pass).
@compute @workgroup_size(16, 16)
fn bloom_down(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let uv = (vec2<f32>(t) + 0.5) / vec2<f32>(p.so);
    let px = 1.0 / vec2<f32>(p.sa);
    let center = bil_a(uv, false);
    let uln = bil_a(uv + px * vec2<f32>(-1.0, 1.0), false);
    let urn = bil_a(uv + px * vec2<f32>(1.0, 1.0), false);
    let lln = bil_a(uv + px * vec2<f32>(-1.0, -1.0), false);
    let lrn = bil_a(uv + px * vec2<f32>(1.0, -1.0), false);
    let lf = bil_a(uv + px * vec2<f32>(-2.0, 0.0), false);
    let rf = bil_a(uv + px * vec2<f32>(2.0, 0.0), false);
    let uf = bil_a(uv + px * vec2<f32>(0.0, 2.0), false);
    let dfar = bil_a(uv + px * vec2<f32>(0.0, -2.0), false);
    let ulf = bil_a(uv + px * vec2<f32>(-2.0, 2.0), false);
    let urf = bil_a(uv + px * vec2<f32>(2.0, 2.0), false);
    let llf = bil_a(uv + px * vec2<f32>(-2.0, -2.0), false);
    let lrf = bil_a(uv + px * vec2<f32>(2.0, -2.0), false);
    var r: vec4<f32>;
    if ((p.flag & 8) != 0) {
        let cw = karis(uln, urn, lrn, lln);
        let ul = karis(ulf, uf, center, lf);
        let ur = karis(uf, urf, rf, center);
        let lr = karis(center, rf, lrf, dfar);
        let ll = karis(lf, center, dfar, llf);
        r = (4.0 / 8.0) * cw + (1.0 / 8.0) * (ul + ur + ll + lr);
    } else {
        r = (4.0 / 32.0) * center + (4.0 / 32.0) * (uln + urn + lln + lrn) + (2.0 / 32.0) * (lf + rf + uf + dfar)
            + (1.0 / 32.0) * (ulf + urf + llf + lrf);
    }
    st_o(t, r);
}

// o (larger) += 3x3 tent upsample of a (smaller); alpha 1.
@compute @workgroup_size(16, 16)
fn bloom_up(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let uv = (vec2<f32>(t) + 0.5) / vec2<f32>(p.so);
    let px = 1.0 / vec2<f32>(p.so);
    var u = (4.0 / 16.0) * bil_a(uv, false);
    u += (2.0 / 16.0) * bil_a(uv + px * vec2<f32>(-1.0, 0.0), false);
    u += (2.0 / 16.0) * bil_a(uv + px * vec2<f32>(0.0, 1.0), false);
    u += (2.0 / 16.0) * bil_a(uv + px * vec2<f32>(1.0, 0.0), false);
    u += (2.0 / 16.0) * bil_a(uv + px * vec2<f32>(0.0, -1.0), false);
    u += (1.0 / 16.0) * bil_a(uv + px * vec2<f32>(-1.0, -1.0), false);
    u += (1.0 / 16.0) * bil_a(uv + px * vec2<f32>(-1.0, 1.0), false);
    u += (1.0 / 16.0) * bil_a(uv + px * vec2<f32>(1.0, -1.0), false);
    u += (1.0 / 16.0) * bil_a(uv + px * vec2<f32>(1.0, 1.0), false);
    let s = ld_o(t) + u;
    st_o(t, vec4<f32>(s.rgb, 1.0));
}

// out = max(0, a) + saturate(glare b) * tint; f0 = (tint * strength / normalization, saturation).
@compute @workgroup_size(16, 16)
fn glare_mix(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let inp = max(vec4<f32>(0.0), ld_a(t));
    let g = bil_b((vec2<f32>(t) + 0.5) / vec2<f32>(p.so), false);
    var hsv = rgb_to_hsv(g.rgb);
    hsv.y = clamp(hsv.y * p.f0.w, 0.0, 1.0);
    var gr = hsv_to_rgb(hsv);
    if ((p.flag & 8) != 0) {
        gr *= dirt(t);
    }
    st_o(t, vec4<f32>(inp.rgb + gr * p.f0.rgb, inp.a));
}

// Streak filter iteration: f0 = (vector.xy in pixels, colour modulator), f1 = fade factors.
@compute @workgroup_size(16, 16)
fn streak_filter(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let size = vec2<f32>(p.so);
    let uv = (vec2<f32>(t) + 0.5) / size;
    let v = p.f0.xy / size;
    let cm = p.f0.z;
    let n0 = bil_a(uv + v, true) * vec4<f32>(1.0, cm, cm, 1.0);
    let n1 = bil_a(uv + v * 2.0, true) * vec4<f32>(cm, cm, 1.0, 1.0);
    let n2 = bil_a(uv + v * 3.0, true) * vec4<f32>(cm, 1.0, cm, 1.0);
    let s = p.f1.x * n0 + p.f1.y * n1 + p.f1.z * n2;
    st_o(t, (bil_a(uv, true) + s) / 2.0);
}

// o += a * f0.x; alpha 1.
@compute @workgroup_size(16, 16)
fn accumulate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let s = ld_o(t) + ld_a(t) * p.f0.x;
    st_o(t, vec4<f32>(s.rgb, 1.0));
}

// Ghost base: a = small blurred ghost, b = big blurred ghost.
@compute @workgroup_size(16, 16)
fn ghost_base(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let uv = (vec2<f32>(t) + 0.5) / vec2<f32>(p.so);
    let small_scale = 2.13;
    let big_scale = -0.97;
    let d = distance(uv, vec2<f32>(0.5)) * 2.0;
    let sa = max(0.0, 1.0 - d * small_scale);
    let ba = max(0.0, 1.0 - d * abs(big_scale));
    let sg = bil_a((uv - 0.5) * small_scale + 0.5, true) * sa;
    let bg = bil_b((uv - 0.5) * big_scale + 0.5, true) * ba;
    st_o(t, sg + bg);
}

// Ghost accumulation: f0 = 4 scales, f1..f4 = colour modulators.
@compute @workgroup_size(16, 16)
fn ghost_acc(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let uv = (vec2<f32>(t) + 0.5) / vec2<f32>(p.so);
    let d = distance(uv, vec2<f32>(0.5)) * 2.0;
    var acc = vec4<f32>(0.0);
    let mods = array<vec4<f32>, 4>(p.f1, p.f2, p.f3, p.f4);
    for (var i = 0; i < 4; i++) {
        let s = p.f0[i];
        let att = max(0.0, 1.0 - d * abs(s)) / 4.0;
        acc += bil_a((uv - 0.5) * s + 0.5, true) * (att * mods[i]);
    }
    let r = ld_o(t) + acc;
    st_o(t, vec4<f32>(r.rgb, 1.0));
}

// Simple star: sequential causal / anti-causal scans along a line, in place in o.
// One invocation per line. mode: 0 rows, 1 columns, 2 diagonals, 3 anti-diagonals.
// n = iterations, f0.x = fade. Lines other than rows add a (the previous pass) at the end.
fn star_line(start: vec2<i32>, dir: vec2<i32>, len: i32) {
    let fade = p.f0.x;
    let end = start + (len - 1) * dir;
    for (var i = 0; i < p.n; i++) {
        for (var j = 0; j < len; j++) {
            let t = start + j * dir;
            let prev = ldz_o(t - i * dir);
            let cur = ld_o(t);
            let next = ldz_o(t + i * dir);
            st_o(t, mix(cur, (prev + next) / 2.0, fade));
        }
        for (var j = 0; j < len; j++) {
            let t = end - j * dir;
            let prev = ldz_o(t + i * dir);
            let cur = ld_o(t);
            let next = ldz_o(t - i * dir);
            st_o(t, mix(cur, (prev + next) / 2.0, fade));
        }
    }
    if (p.mode == 1 || p.mode == 3) {
        for (var j = 0; j < len; j++) {
            let t = start + j * dir;
            let s = ld_a(t) + ld_o(t);
            st_o(t, vec4<f32>(s.rgb, 1.0));
        }
    }
}

@compute @workgroup_size(64)
fn simple_star(@builtin(global_invocation_id) gid: vec3<u32>) {
    let index = i32(gid.x);
    let size = p.so;
    if (p.mode == 0) {
        if (index >= size.y) {
            return;
        }
        star_line(vec2<i32>(0, index), vec2<i32>(1, 0), size.x);
    } else if (p.mode == 1) {
        if (index >= size.x) {
            return;
        }
        star_line(vec2<i32>(index, 0), vec2<i32>(0, 1), size.y);
    } else {
        let count = size.x + size.y - 1;
        if (index >= count) {
            return;
        }
        let len = min(min(size.x, size.y), min(index + 1, count - index));
        if (p.mode == 2) {
            star_line(vec2<i32>(max(0, index - (size.y - 1)), max(0, (size.y - 1) - index)), vec2<i32>(1, 1), len);
        } else {
            star_line(vec2<i32>(min(size.x - 1, index), max(0, index - (size.x - 1))), vec2<i32>(-1, 1), len);
        }
    }
}

// ---------------------------------------------------------------- blur (symmetric_separable_blur.cc)

// One separable pass: a (sa) -> o (transposed, so = sa.yx). b[i].x = normalised weights, n = count.
// flag & 8: zero border (Extend Bounds) instead of extend.
@compute @workgroup_size(16, 16)
fn blur_pass(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.sa)) {
        return;
    }
    let zero = (p.flag & 8) != 0;
    var acc: vec4<f32>;
    if (zero) {
        acc = ldz_a(t) * b[0].x;
        for (var i = 1; i < p.n; i++) {
            acc += (ldz_a(t + vec2<i32>(i, 0)) + ldz_a(t - vec2<i32>(i, 0))) * b[i].x;
        }
    } else {
        acc = ld_a(t) * b[0].x;
        for (var i = 1; i < p.n; i++) {
            acc += (ld_a(t + vec2<i32>(i, 0)) + ld_a(t - vec2<i32>(i, 0))) * b[i].x;
        }
    }
    st_o(vec2<i32>(t.y, t.x), acc);
}

// Half the size, each pixel from 4 x 4 with weights 1 3 3 1 (flag & 8: zero border). The result begins n pixels of a before it.
@compute @workgroup_size(16, 16)
fn blur_half(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let zero = (p.flag & 8) != 0;
    let w = vec4<f32>(0.125, 0.375, 0.375, 0.125);
    var acc = vec4<f32>(0.0);
    for (var j = 0; j < 4; j++) {
        for (var i = 0; i < 4; i++) {
            let q = 2 * t + vec2<i32>(i, j) - 1 - p.n;
            if (zero) {
                acc += ldz_a(q) * (w[i] * w[j]);
            } else {
                acc += ld_a(q) * (w[i] * w[j]);
            }
        }
    }
    st_o(t, acc);
}

// Back to full size, n times as large, by a cubic B-spline. The picture begins k pixels inside a.
@compute @workgroup_size(16, 16)
fn blur_full(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let at = (vec2<f32>(t) + 0.5) / f32(p.n) - 0.5 + f32(p.k);
    let base = floor(at);
    let f = at - base;
    let g = 1.0 - f;
    let w = array<vec2<f32>, 4>(
        g * g * g / 6.0,
        (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0,
        (4.0 - 6.0 * g * g + 3.0 * g * g * g) / 6.0,
        f * f * f / 6.0,
    );
    var acc = vec4<f32>(0.0);
    for (var j = 0; j < 4; j++) {
        for (var i = 0; i < 4; i++) {
            acc += ld_a(vec2<i32>(base) + vec2<i32>(i, j) - 1) * (w[i].x * w[j].y);
        }
    }
    st_o(t, acc);
}

// ---------------------------------------------------------------- filter (node_composite_filter.cc)

// f0..f2 = kernel rows (kernel[j][i], j = y offset + 1); mode 1 = edge (X and transposed Y magnitude).
// Factor from c.
@compute @workgroup_size(16, 16)
fn filter3(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let ker = array<vec4<f32>, 3>(p.f0, p.f1, p.f2);
    let fac = fc(in_c(t));
    let center = ld_a(t);
    if (p.mode == 1) {
        var cx = vec3<f32>(0.0);
        var cy = vec3<f32>(0.0);
        for (var j = 0; j < 3; j++) {
            for (var i = 0; i < 3; i++) {
                let col = ld_a(t + vec2<i32>(i - 1, j - 1)).rgb;
                cx += col * ker[j][i];
                cy += col * ker[i][j];
            }
        }
        let m = sqrt(cx * cx + cy * cy);
        st_o(t, vec4<f32>(mix(center.rgb, m, fac), center.a));
    } else {
        var col = vec4<f32>(0.0);
        for (var j = 0; j < 3; j++) {
            for (var i = 0; i < 3; i++) {
                col += ld_a(t + vec2<i32>(i - 1, j - 1)) * ker[j][i];
            }
        }
        st_o(t, max(mix(center, col, fac), vec4<f32>(0.0)));
    }
}

// ---------------------------------------------------------------- per-pixel colour nodes

fn curve_eval(ch: i32, v: f32) -> f32 {
    // b = curves LUT (curves.rs): [0..=256] tables, then min, max, ext_in.xy, ext_out.xy.
    let mn = b[257][ch];
    let mx = b[258][ch];
    let range = 256.0 / (mx - mn);
    let fi = (v - mn) * range;
    let i = i32(fi);
    if (fi < 0.0 || fi > 256.0) {
        let extrapolate = p.n != 0;
        let fy = b[0][ch];
        let ly = b[256][ch];
        if (v <= mn) {
            if (!extrapolate) {
                return fy;
            }
            let ex = b[259][ch];
            let ey = b[260][ch];
            if (ex == 0.0) {
                return fy + ey * 10000.0;
            }
            return fy + ey * (v - mn) / ex;
        }
        if (v >= mx) {
            if (!extrapolate) {
                return ly;
            }
            let ex = b[261][ch];
            let ey = b[262][ch];
            if (ex == 0.0) {
                return ly - ey * 10000.0;
            }
            return ly + ey * (v - mx) / ex;
        }
        return 0.0;
    }
    if (i >= 256) {
        return b[256][ch];
    }
    let f = fi - f32(i);
    return (1.0 - f) * b[i][ch] + f * b[i + 1][ch];
}

fn whitepoint_matrix(col: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(p.f0.xyz, col), dot(p.f1.xyz, col), dot(p.f2.xyz, col));
}

// mode: 0 exposure, 1 brightness/contrast, 2 hue/saturation/value, 3 lift/gamma/gain, 4 offset/power/slope,
// 5 3x3 matrix (white point), 6 RGB curves. Factor from c.
@compute @workgroup_size(16, 16)
fn color(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let col = in_a(t);
    var r = col;
    switch p.mode {
        case 0: {
            r = vec4<f32>(col.rgb * exp2(p.f0.x), col.a);
        }
        case 1: {
            let bright = p.f0.x / 100.0;
            var delta = p.f0.y / 200.0;
            var m: f32;
            var off: f32;
            if (p.f0.y > 0.0) {
                m = 1.0 / max(1.0 - delta * 2.0, 1.192092896e-07);
                off = m * (bright - delta);
            } else {
                delta = -delta;
                m = max(1.0 - delta * 2.0, 0.0);
                off = m * bright + delta;
            }
            r = vec4<f32>(col.rgb * m + off, col.a);
        }
        case 2: {
            var hsv = rgb_to_hsv(col.rgb);
            hsv.x = fract(hsv.x + p.f0.x + 0.5);
            hsv.y = hsv.y * p.f0.y;
            hsv.z = hsv.z * p.f0.z;
            let rgb = max(hsv_to_rgb(hsv), vec3<f32>(0.0));
            r = vec4<f32>(mix(col.rgb, rgb, fc(in_c(t))), col.a);
        }
        case 3: {
            let lift = p.f0.x + p.f1.rgb;
            let lb = (col.rgb - 1.0) * (2.0 - lift) + 1.0;
            let gain = p.f0.z * p.f3.rgb;
            let gb = max(vec3<f32>(0.0), lb * gain);
            let gamma = p.f0.y * p.f2.rgb;
            let res = pow(gb, 1.0 / max(gamma, vec3<f32>(1e-6)));
            r = vec4<f32>(mix(col.rgb, res, min(fc(in_c(t)), 1.0)), col.a);
        }
        case 4: {
            let slope = p.f0.z * p.f3.rgb;
            let offset = p.f0.x + p.f1.rgb;
            let power = p.f0.y * p.f2.rgb;
            let res = pow(max(col.rgb * slope + offset, vec3<f32>(0.0)), power);
            r = vec4<f32>(mix(col.rgb, res, min(fc(in_c(t)), 1.0)), col.a);
        }
        case 5: {
            r = vec4<f32>(mix(col.rgb, whitepoint_matrix(col.rgb), min(fc(in_c(t)), 1.0)), col.a);
        }
        default: {
            // RGB curves: f3 = black level, f4 = 1 / (white - black); k = film-like.
            let v = (col.rgb - p.f3.rgb) * p.f4.rgb;
            var res: vec3<f32>;
            if (p.k != 0) {
                let mn = min(v.x, min(v.y, v.z));
                let mxv = max(v.x, max(v.y, v.z));
                let med = max(min(v.x, v.y), min(v.z, max(v.x, v.y)));
                let nmin = curve_eval(3, mn);
                let nmax = curve_eval(3, mxv);
                let ratio = (nmax - nmin) / (mxv - mn);
                let nmed = nmin + (med - mn) * ratio;
                let mo = select(vec3<f32>(nmed), vec3<f32>(nmin), v == vec3<f32>(mn));
                res = select(mo, vec3<f32>(nmax), v == vec3<f32>(mxv));
            } else {
                res = vec3<f32>(curve_eval(0, curve_eval(3, v.x)), curve_eval(1, curve_eval(3, v.y)), curve_eval(2, curve_eval(3, v.z)));
            }
            r = vec4<f32>(mix(col.rgb, res, clamp(fc(in_c(t)), 0.0, 1.0)), col.a);
        }
    }
    st_o(t, r);
}

// ---------------------------------------------------------------- mix (blenkernel material.cc ramp_blend)

fn blend(mode: i32, fac: f32, c1: vec4<f32>, c2: vec4<f32>) -> vec4<f32> {
    let facm = 1.0 - fac;
    var r = c1;
    switch mode {
        case 0: {
            r = facm * c1 + fac * c2;
        }
        case 1: {
            r = vec4<f32>(c1.rgb + fac * c2.rgb, c1.a);
        }
        case 2: {
            r = vec4<f32>(c1.rgb * (facm + fac * c2.rgb), c1.a);
        }
        case 3: {
            r = vec4<f32>(1.0 - (facm + fac * (1.0 - c2.rgb)) * (1.0 - c1.rgb), c1.a);
        }
        case 4: {
            for (var i = 0; i < 3; i++) {
                if (c1[i] < 0.5) {
                    r[i] = c1[i] * (facm + 2.0 * fac * c2[i]);
                } else {
                    r[i] = 1.0 - (facm + 2.0 * fac * (1.0 - c2[i])) * (1.0 - c1[i]);
                }
            }
        }
        case 5: {
            r = vec4<f32>(c1.rgb - fac * c2.rgb, c1.a);
        }
        case 6: {
            for (var i = 0; i < 3; i++) {
                if (c2[i] != 0.0) {
                    r[i] = facm * c1[i] + fac * c1[i] / c2[i];
                }
            }
        }
        case 7: {
            r = vec4<f32>(facm * c1.rgb + fac * abs(c1.rgb - c2.rgb), c1.a);
        }
        case 8: {
            r = vec4<f32>(max(facm * c1.rgb + fac * (c1.rgb + c2.rgb - 2.0 * c1.rgb * c2.rgb), vec3<f32>(0.0)), c1.a);
        }
        case 9: {
            r = vec4<f32>(min(c1.rgb, c2.rgb) * fac + c1.rgb * facm, c1.a);
        }
        case 10: {
            r = vec4<f32>(max(c1.rgb, c2.rgb) * fac + c1.rgb * facm, c1.a);
        }
        case 11: {
            for (var i = 0; i < 3; i++) {
                if (c1[i] != 0.0) {
                    let tmp = 1.0 - fac * c2[i];
                    if (tmp <= 0.0) {
                        r[i] = 1.0;
                    } else if (c1[i] / tmp > 1.0) {
                        r[i] = 1.0;
                    } else {
                        r[i] = c1[i] / tmp;
                    }
                }
            }
        }
        case 12: {
            for (var i = 0; i < 3; i++) {
                let tmp = facm + fac * c2[i];
                if (tmp <= 0.0) {
                    r[i] = 0.0;
                } else {
                    let v = 1.0 - (1.0 - c1[i]) / tmp;
                    r[i] = clamp(v, 0.0, 1.0);
                }
            }
        }
        case 13: {
            let h2 = rgb_to_hsv(c2.rgb);
            if (h2.y != 0.0) {
                let h1 = rgb_to_hsv(c1.rgb);
                r = vec4<f32>(facm * c1.rgb + fac * hsv_to_rgb(vec3<f32>(h2.x, h1.y, h1.z)), c1.a);
            }
        }
        case 14: {
            let h1 = rgb_to_hsv(c1.rgb);
            if (h1.y != 0.0) {
                let h2 = rgb_to_hsv(c2.rgb);
                r = vec4<f32>(hsv_to_rgb(vec3<f32>(h1.x, facm * h1.y + fac * h2.y, h1.z)), c1.a);
            }
        }
        case 15: {
            let h1 = rgb_to_hsv(c1.rgb);
            let h2 = rgb_to_hsv(c2.rgb);
            r = vec4<f32>(hsv_to_rgb(vec3<f32>(h1.x, h1.y, facm * h1.z + fac * h2.z)), c1.a);
        }
        case 16: {
            let h2 = rgb_to_hsv(c2.rgb);
            if (h2.y != 0.0) {
                let h1 = rgb_to_hsv(c1.rgb);
                r = vec4<f32>(facm * c1.rgb + fac * hsv_to_rgb(vec3<f32>(h2.x, h2.y, h1.z)), c1.a);
            }
        }
        case 17: {
            let scr = 1.0 - (1.0 - c2.rgb) * (1.0 - c1.rgb);
            r = vec4<f32>(facm * c1.rgb + fac * ((1.0 - c1.rgb) * c2.rgb * c1.rgb + c1.rgb * scr), c1.a);
        }
        default: {
            for (var i = 0; i < 3; i++) {
                if (c2[i] > 0.5) {
                    r[i] = c1[i] + fac * (2.0 * (c2[i] - 0.5));
                } else {
                    r[i] = c1[i] + fac * (2.0 * c2[i] - 1.0);
                }
            }
        }
    }
    return r;
}

// a = colour 1, b = colour 2, c = factor; mode = blend; flag & 8 clamp factor, flag & 16 clamp result.
@compute @workgroup_size(16, 16)
fn mix_node(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    var fac = fc(in_c(t));
    if ((p.flag & 8) != 0) {
        fac = clamp(fac, 0.0, 1.0);
    }
    var r = blend(p.mode, fac, in_a(t), in_b(t));
    if ((p.flag & 16) != 0) {
        r = clamp(r, vec4<f32>(0.0), vec4<f32>(1.0));
    }
    st_o(t, r);
}

// ---------------------------------------------------------------- alpha over (node_composite_alpha_over.cc)

fn safe_div4(x: vec4<f32>, y: f32) -> vec4<f32> {
    if (y == 0.0) {
        return vec4<f32>(0.0);
    }
    return x / y;
}

// a = background, b = foreground, c = factor; mode = over / disjoint / conjoint; flag & 8 straight alpha.
@compute @workgroup_size(16, 16)
fn alpha_over(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let bg = in_a(t);
    let fg = in_b(t);
    let fac = fc(in_c(t));
    let fa = clamp(fg.a, 0.0, 1.0);
    var fgc = fg;
    if ((p.flag & 8) != 0) {
        fgc = vec4<f32>(fg.rgb * fa, fa);
    }
    let ba = clamp(bg.a, 0.0, 1.0);
    var m: vec4<f32>;
    if (p.mode == 0) {
        m = fgc + bg * (1.0 - fa);
    } else if (p.mode == 1) {
        if (fa + ba < 1.0) {
            m = fgc + bg;
        } else {
            m = fgc + safe_div4(bg, ba) * (1.0 - fa);
        }
    } else {
        if (fa > ba) {
            m = fgc;
        } else {
            var ratio = 0.0;
            if (ba != 0.0) {
                ratio = fa / ba;
            }
            m = fgc + bg * (1.0 - ratio);
        }
    }
    st_o(t, mix(bg, m, fac));
}

// ---------------------------------------------------------------- lens distortion (node_composite_lens_distortion.cc)

fn dist_scale(d: f32, d2: f32) -> f32 {
    return 1.0 / (1.0 + sqrt(max(0.0, 1.0 - d * d2)));
}

fn distorted_uv(uv: vec2<f32>, s: f32) -> vec2<f32> {
    return (uv * s + 0.5) * vec2<f32>(p.sa);
}

fn steps_for(d: f32) -> i32 {
    return i32(d + 1.0);
}

fn integrate(start: i32, end: i32, d2: f32, uv: vec2<f32>, steps: i32) -> vec4<f32> {
    let cd = p.f0.xyz;
    var acc = vec4<f32>(0.0);
    let amount = cd[end] - cd[start];
    for (var i = 0; i < steps; i++) {
        let inc = (f32(i) + 0.5) / f32(steps);
        let d = cd[start] + inc * amount;
        let duv = distorted_uv(uv, dist_scale(d, d2));
        let col = bil_a(duv / vec2<f32>(p.sa), true);
        acc[start] += (1.0 - inc) * col[start];
        acc[end] += inc * col[end];
        acc.w += col.w;
    }
    return acc;
}

// mode 0 radial: f0 = chromatic distortion (r, g, b) and scale in w. mode 1 horizontal: f0.x = dispersion.
@compute @workgroup_size(16, 16)
fn lens(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    if (p.mode == 1) {
        let uv = (vec2<f32>(t) + 0.5) / vec2<f32>(p.sa);
        let red = bil_a(uv + vec2<f32>(p.f0.x, 0.0), true);
        let green = ld_a(t);
        let blue = bil_a(uv - vec2<f32>(p.f0.x, 0.0), true);
        st_o(t, vec4<f32>(red.r, green.g, blue.b, (red.a + green.a + blue.a) / 3.0));
        return;
    }
    let cd = p.f0.xyz;
    let center = vec2<f32>(p.sa) / 2.0;
    let uv = p.f0.w * (vec2<f32>(t) + 0.5 - center) / center;
    let d2 = dot(uv, uv);
    let bound = cd * d2;
    if (bound.x > 1.0 || bound.y > 1.0 || bound.z > 1.0) {
        st_o(t, vec4<f32>(0.0));
        return;
    }
    let ds = vec3<f32>(dist_scale(cd.x, d2), dist_scale(cd.y, d2), dist_scale(cd.z, d2));
    let ur = distorted_uv(uv, ds.x);
    let ug = distorted_uv(uv, ds.y);
    let ub = distorted_uv(uv, ds.z);
    let sr = steps_for(distance(ur, ug));
    let sb = steps_for(distance(ug, ub));
    let steps = vec4<f32>(f32(sr), f32(sr + sb), f32(sb), f32(sr + sb));
    var col = integrate(0, 1, d2, uv, sr) + integrate(1, 2, d2, uv, sb);
    col *= vec4<f32>(2.0, 2.0, 2.0, 1.0) / steps;
    st_o(t, col);
}

// ---------------------------------------------------------------- masks (node_composite_ellipse_mask.cc / box_mask.cc)

// a = base mask, c = value; mode 0 ellipse, 1 box; k = op (add, subtract, multiply, not);
// f0 = (position, half size), f1 = (cos, sin).
@compute @workgroup_size(16, 16)
fn mask(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    var uv = vec2<f32>(t) / vec2<f32>(p.so - vec2<i32>(1));
    uv -= p.f0.xy;
    uv.y *= f32(p.so.y) / f32(p.so.x);
    let cs = p.f1.x;
    let sn = p.f1.y;
    uv = vec2<f32>(cs * uv.x + sn * uv.y, -sn * uv.x + cs * uv.y);
    var ins: bool;
    if (p.mode == 0) {
        ins = length(uv / p.f0.zw) < 1.0;
    } else {
        ins = abs(uv.x) < p.f0.z && abs(uv.y) < p.f0.w;
    }
    let base = fa(in_a(t));
    let v = fc(in_c(t));
    var r: f32;
    if (p.k == 0) {
        r = select(base, max(base, v), ins);
    } else if (p.k == 1) {
        r = select(base, clamp(base - v, 0.0, 1.0), ins);
    } else if (p.k == 2) {
        r = select(0.0, base * v, ins);
    } else {
        r = select(base, select(v, 0.0, base > 0.0), ins);
    }
    st_o(t, vec4<f32>(r, r, r, 1.0));
}

// ---------------------------------------------------------------- math, vector math, map range
// (gpu_shader_common_math.glsl, gpu_shader_material_vector_math.glsl, node_shader_map_range.cc,
// math_base_safe_inline.cc)

fn safe_divide(a: f32, b: f32) -> f32 {
    if (b != 0.0) {
        return a / b;
    }
    return 0.0;
}
fn compatible_pow(x: f32, y: f32) -> f32 {
    if (y == 0.0) {
        return 1.0;
    }
    if (x < 0.0) {
        if ((-y) - 2.0 * floor(-y / 2.0) == 0.0) {
            return pow(-x, y);
        }
        return -pow(-x, y);
    } else if (x == 0.0) {
        return 0.0;
    }
    return pow(x, y);
}
fn compatible_mod(a: f32, b: f32) -> f32 {
    if (b != 0.0) {
        return a - trunc(a / b) * b;
    }
    return 0.0;
}
fn wrapf(a: f32, b: f32, c: f32) -> f32 {
    let range = b - c;
    let s = select(1.0, floor((a - c) / range), a != b);
    return select(c, a - range * s, range != 0.0);
}
fn math_smooth_min(a: f32, b: f32, c: f32) -> f32 {
    if (c != 0.0) {
        let h = max(c - abs(a - b), 0.0) / c;
        return min(a, b) - h * h * h * c * (1.0 / 6.0);
    }
    return min(a, b);
}

// Math operation, in `MathOp` order.
fn math_op(op: i32, a: f32, b: f32, c: f32) -> f32 {
    switch op {
        case 0: { return a + b; }
        case 1: { return a - b; }
        case 2: { return a * b; }
        case 3: { return safe_divide(a, b); }
        case 4: { return a * b + c; }
        case 5: {
            if (a >= 0.0) {
                return compatible_pow(a, b);
            }
            let fr = abs(b) - floor(abs(b));
            if (fr > 0.999 || fr < 0.001) {
                return compatible_pow(a, floor(b + 0.5));
            }
            return 0.0;
        }
        case 6: {
            if (a > 0.0 && b > 0.0) {
                return safe_divide(log(a), log(b));
            }
            return 0.0;
        }
        case 7: { return select(0.0, sqrt(a), a > 0.0); }
        case 8: { return select(0.0, inverseSqrt(a), a > 0.0); }
        case 9: { return abs(a); }
        case 10: { return exp(a); }
        case 11: { return min(a, b); }
        case 12: { return max(a, b); }
        case 13: { return select(0.0, 1.0, a < b); }
        case 14: { return select(0.0, 1.0, a > b); }
        case 15: { return sign(a); }
        case 16: { return select(0.0, 1.0, abs(a - b) <= max(c, 1e-5)); }
        case 17: { return math_smooth_min(a, b, c); }
        case 18: { return -math_smooth_min(-a, -b, c); }
        case 19: { return floor(a + 0.5); }
        case 20: { return floor(a); }
        case 21: { return ceil(a); }
        case 22: { return trunc(a); }
        case 23: { return a - floor(a); }
        case 24: { return compatible_mod(a, b); }
        case 25: { return select(0.0, a - floor(a / b) * b, b != 0.0); }
        case 26: { return wrapf(a, b, c); }
        case 27: { return floor(safe_divide(a, b)) * b; }
        case 28: {
            if (b != 0.0) {
                return abs(fract((a - b) / (b * 2.0)) * b * 2.0 - b);
            }
            return 0.0;
        }
        case 29: { return sin(a); }
        case 30: { return cos(a); }
        case 31: { return tan(a); }
        case 32: { return select(0.0, asin(a), a <= 1.0 && a >= -1.0); }
        case 33: { return select(0.0, acos(a), a <= 1.0 && a >= -1.0); }
        case 34: { return atan(a); }
        case 35: { return select(atan2(a, b), 0.0, a == 0.0 && b == 0.0); }
        case 36: { return sinh(a); }
        case 37: { return cosh(a); }
        case 38: { return tanh(a); }
        case 39: { return a * 0.017453292519943295; }
        case 40: { return a * 57.29577951308232; }
        default: { return 0.0; }
    }
}

// a, b, c = float sockets; mode = MathOp; flag & 8 clamp to 0..1. Output (v, v, v, 1).
@compute @workgroup_size(16, 16)
fn math(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    var r = math_op(p.mode, fa(in_a(t)), fb(in_b(t)), fc(in_c(t)));
    if ((p.flag & 8) != 0) {
        r = clamp(r, 0.0, 1.0);
    }
    st_o(t, vec4<f32>(r, r, r, 1.0));
}

fn safe_divide3(a: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(safe_divide(a.x, b.x), safe_divide(a.y, b.y), safe_divide(a.z, b.z));
}
fn safe_normalize3(a: vec3<f32>) -> vec3<f32> {
    let l2 = dot(a, a);
    return select(vec3<f32>(0.0), a * inverseSqrt(l2), l2 > 1e-35);
}

// Vector math operation, in `VecOp` order; scalar results (dot, distance, length) are splatted.
fn vector_op(op: i32, a: vec3<f32>, b: vec3<f32>, c: vec3<f32>, s: f32) -> vec3<f32> {
    switch op {
        case 0: { return a + b; }
        case 1: { return a - b; }
        case 2: { return a * b; }
        case 3: { return safe_divide3(a, b); }
        case 4: { return a * b + c; }
        case 5: { return cross(a, b); }
        case 6: {
            let l2 = dot(b, b);
            return select(vec3<f32>(0.0), (dot(a, b) / l2) * b, l2 != 0.0);
        }
        case 7: { return reflect(a, safe_normalize3(b)); }
        case 8: { return refract(a, safe_normalize3(b), s); }
        case 9: { return faceForward(a, b, c); }
        case 10: { return vec3<f32>(dot(a, b)); }
        case 11: { return vec3<f32>(distance(a, b)); }
        case 12: { return vec3<f32>(length(a)); }
        case 13: { return a * s; }
        case 14: {
            let l2 = dot(a, a);
            return select(a, a * inverseSqrt(l2), l2 > 0.0);
        }
        case 15: { return abs(a); }
        case 16: {
            return vec3<f32>(compatible_pow(a.x, b.x), compatible_pow(a.y, b.y), compatible_pow(a.z, b.z));
        }
        case 17: { return sign(a); }
        case 18: { return min(a, b); }
        case 19: { return max(a, b); }
        case 20: { return floor(a); }
        case 21: { return ceil(a); }
        case 22: { return fract(a); }
        case 23: {
            return vec3<f32>(compatible_mod(a.x, b.x), compatible_mod(a.y, b.y), compatible_mod(a.z, b.z));
        }
        case 24: { return vec3<f32>(wrapf(a.x, b.x, c.x), wrapf(a.y, b.y, c.y), wrapf(a.z, b.z, c.z)); }
        case 25: { return floor(safe_divide3(a, b)) * b; }
        case 26: { return floor(a + 0.5); }
        case 27: { return sin(a); }
        case 28: { return cos(a); }
        case 29: { return tan(a); }
        default: { return vec3<f32>(0.0); }
    }
}

// a, b, c = vector sockets (x, y, z of the source); mode = VecOp; scale is c read as a float socket
// (flag & 8: the op takes Scale, not Vector_002). Output (x, y, z, 1).
@compute @workgroup_size(16, 16)
fn vector_math(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let kc = in_c(t);
    let s = fc(kc);
    let r = vector_op(p.mode, in_a(t).xyz, in_b(t).xyz, kc.xyz, s);
    st_o(t, vec4<f32>(r, 1.0));
}

fn clamp_range(v: f32, a: f32, b: f32) -> f32 {
    if (a > b) {
        return clamp(v, b, a);
    }
    return clamp(v, a, b);
}

// One Map Range component: f0..f4 = from_min, from_max, to_min, to_max, steps (per component i);
// mode = interpolation; flag & 8 clamp.
fn map_range1(v: f32, i: i32) -> f32 {
    let fmin = p.f0[i];
    let fmax = p.f1[i];
    let tmin = p.f2[i];
    let tmax = p.f3[i];
    let steps = p.f4[i];
    let clamp_on = (p.flag & 8) != 0;
    switch p.mode {
        case 0: {
            let f = safe_divide(v - fmin, fmax - fmin);
            var r = tmin + f * (tmax - tmin);
            if (clamp_on) {
                r = clamp_range(r, tmin, tmax);
            }
            return r;
        }
        case 1: {
            var f = safe_divide(v - fmin, fmax - fmin);
            f = safe_divide(floor(f * (steps + 1.0)), steps);
            var r = tmin + f * (tmax - tmin);
            if (clamp_on) {
                r = clamp_range(r, tmin, tmax);
            }
            return r;
        }
        case 2: {
            var f = clamp(safe_divide(v - fmin, fmax - fmin), 0.0, 1.0);
            f = (3.0 - 2.0 * f) * (f * f);
            return tmin + f * (tmax - tmin);
        }
        default: {
            var f = clamp(safe_divide(v - fmin, fmax - fmin), 0.0, 1.0);
            f = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
            return tmin + f * (tmax - tmin);
        }
    }
}

// a = value (float socket) or vector; n = 1 for the vector type. Output (v, v, v, 1) or (x, y, z, 1).
@compute @workgroup_size(16, 16)
fn map_range(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let x = in_a(t);
    if (p.n == 1) {
        st_o(t, vec4<f32>(map_range1(x.x, 0), map_range1(x.y, 1), map_range1(x.z, 2), 1.0));
    } else {
        let r = map_range1(fa(x), 0);
        st_o(t, vec4<f32>(r, r, r, 1.0));
    }
}

// kiln patch k08: Blender 5.x compositor Glare (type Bloom, Quality High) on the GPU for the resident realtime
// step, a port of jolteon-cpu postfx::apply_blender_glare_bloom (kiln-phase0 port-02). Step 2: 13-tap downsample
// (five weighted 4-tap groups, Karis-weighted on the first level), as postfx::p11_downsample.

[[vk::binding(0, 0)]] StructuredBuffer<float4> src;
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // [0] = src w, src h, dst w, dst h; [1].x = karis
[[vk::binding(2, 0)]] RWStructuredBuffer<float4> dst;

// Bilinear sample with clamp-to-edge at normalised (u, v), as jolteon-cpu postfx::p11_sample.
float3 samp(float u, float v, uint w, uint h) {
    float x = u * float(w) - 0.5;
    float y = v * float(h) - 0.5;
    float x0 = floor(x);
    float y0 = floor(y);
    float fx = x - x0;
    float fy = y - y0;
    uint xa = min(uint(max(x0, 0.0)), w - 1u);
    uint xb = min(uint(max(x0 + 1.0, 0.0)), w - 1u);
    uint ya = min(uint(max(y0, 0.0)), h - 1u);
    uint yb = min(uint(max(y0 + 1.0, 0.0)), h - 1u);
    float3 a = src[ya * w + xa].xyz;
    float3 b = src[ya * w + xb].xyz;
    float3 c = src[yb * w + xa].xyz;
    float3 e = src[yb * w + xb].xyz;
    return lerp(lerp(a, b, fx), lerp(c, e, fx), fy);
}

float max3(float3 c) { return max(c.x, max(c.y, c.z)); }

// kiln patch k62: Karis brightness-weighted mean of four taps (alpha 1, so the weight is at most 1/2).
float3 kiln_karis4(float3 a, float3 b, float3 c, float3 d) {
    float4 w = 1.0 / (max(float4(max3(a), max3(b), max3(c), max3(d)), float4(1.0)) + 1.0);
    return (a * w.x + b * w.y + c * w.z + d * w.w) / (w.x + w.y + w.z + w.w);
}

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    uint sw = params[0].x;
    uint sh = params[0].y;
    uint dw = params[0].z;
    uint dh = params[0].w;
    if (tid.x >= dw || tid.y >= dh) return;
    bool karis = params[1].x != 0u;
    float px = 1.0 / float(sw);
    float py = 1.0 / float(sh);
    float u = (float(tid.x) + 0.5) / float(dw);
    float v = (float(tid.y) + 0.5) / float(dh);
    float3 c = samp(u, v, sw, sh);
    float3 uln = samp(u - px, v + py, sw, sh);
    float3 urn = samp(u + px, v + py, sw, sh);
    float3 lln = samp(u - px, v - py, sw, sh);
    float3 lrn = samp(u + px, v - py, sw, sh);
    float3 lf = samp(u - 2.0 * px, v, sw, sh);
    float3 rf = samp(u + 2.0 * px, v, sw, sh);
    float3 uf = samp(u, v + 2.0 * py, sw, sh);
    float3 df = samp(u, v - 2.0 * py, sw, sh);
    float3 ulf = samp(u - 2.0 * px, v + 2.0 * py, sw, sh);
    float3 urf = samp(u + 2.0 * px, v + 2.0 * py, sw, sh);
    float3 llf = samp(u - 2.0 * px, v - 2.0 * py, sw, sh);
    float3 lrf = samp(u + 2.0 * px, v - 2.0 * py, sw, sh);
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
        g[0] = (uln + urn + lln + lrn) * 0.25;
        g[1] = (ulf + uf + lf + c) * 0.25;
        g[2] = (urf + uf + rf + c) * 0.25;
        g[3] = (llf + df + lf + c) * 0.25;
        g[4] = (lrf + df + rf + c) * 0.25;
    }
    float3 acc = 0.5 * g[0] + 0.125 * (g[1] + g[2] + g[3] + g[4]);
    dst[tid.y * dw + tid.x] = float4(acc, 0.0);
}

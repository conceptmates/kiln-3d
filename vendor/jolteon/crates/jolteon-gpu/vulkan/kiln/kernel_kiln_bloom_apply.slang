// kiln patch k08: Blender 5.x compositor Glare (type Bloom, Quality High) on the GPU for the resident realtime
// step, a port of jolteon-cpu postfx::apply_blender_glare_bloom (kiln-phase0 port-02). Step 4: the last upsample
// (level 1 tent-added onto the level-0 highlights, fused here to skip a full-size write), chain normalisation,
// saturation, tint and strength, added to the HDR beauty (before exposure + view transform).

[[vk::binding(0, 0)]] StructuredBuffer<float4> src;   // level 0 highlights
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // [0] = w, h, level-1 w, level-1 h (0 = no level 1);
                                                      // [1].xyz = strength, saturation, 1/chain; [2].xyz = tint
[[vk::binding(2, 0)]] RWStructuredBuffer<float4> pix; // GpuPixelOut (4 float4, beauty first)
[[vk::binding(3, 0)]] StructuredBuffer<float4> lo;    // level 1 after its own up-adds

// Bilinear sample of `lo` with clamp-to-edge at normalised (u, v), as jolteon-cpu postfx::p11_sample.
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
    float3 a = lo[ya * w + xa].xyz;
    float3 b = lo[ya * w + xb].xyz;
    float3 c = lo[yb * w + xa].xyz;
    float3 e = lo[yb * w + xb].xyz;
    return lerp(lerp(a, b, fx), lerp(c, e, fx), fy);
}

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    uint w = params[0].x;
    uint h = params[0].y;
    if (tid.x >= w || tid.y >= h) return;
    uint i = tid.y * w + tid.x;
    float3 q = src[i].xyz;
    uint sw = params[0].z;
    uint sh = params[0].w;
    if (sw > 0u && sh > 0u) {
        // kiln patch k62: taps one output pixel apart (Blender's upsample).
        float px = 1.0 / float(w);
        float py = 1.0 / float(h);
        float u = (float(tid.x) + 0.5) / float(w);
        float v = (float(tid.y) + 0.5) / float(h);
        for (int dy = -1; dy <= 1; ++dy) {
            for (int dx = -1; dx <= 1; ++dx) {
                float wt = float((2 - abs(dx)) * (2 - abs(dy))) / 16.0;
                q += samp(u + float(dx) * px, v + float(dy) * py, sw, sh) * wt;
            }
        }
    }
    q *= asfloat(params[1].z);
    float sat = asfloat(params[1].y);
    if (abs(sat - 1.0) > 1e-6) {
        float mx = max(q.x, max(q.y, q.z));
        q = mx - (mx - q) * sat;
    }
    float3 tint = asfloat(params[2].xyz);
    float4 b = pix[i * 4u];
    b.xyz += q * tint * asfloat(params[1].x);
    pix[i * 4u] = b;
}

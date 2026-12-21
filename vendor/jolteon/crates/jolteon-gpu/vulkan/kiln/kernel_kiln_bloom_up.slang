// kiln patch k08: Blender 5.x compositor Glare (type Bloom, Quality High) on the GPU for the resident realtime
// step, a port of jolteon-cpu postfx::apply_blender_glare_bloom (kiln-phase0 port-02). Step 3: 3x3 tent upsample of
// level i+1 added into level i, as postfx::p11_upsample_add.

[[vk::binding(0, 0)]] StructuredBuffer<float4> src;
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // [0] = small w, small h, big w, big h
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

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    uint sw = params[0].x;
    uint sh = params[0].y;
    uint bw = params[0].z;
    uint bh = params[0].w;
    if (tid.x >= bw || tid.y >= bh) return;
    // kiln patch k62: tent taps one OUTPUT pixel apart, as Blender's compositor_glare_bloom_upsample (was one
    // pixel of the smaller level: a glow twice as wide per level).
    float px = 1.0 / float(bw);
    float py = 1.0 / float(bh);
    float u = (float(tid.x) + 0.5) / float(bw);
    float v = (float(tid.y) + 0.5) / float(bh);
    float3 acc = float3(0.0);
    for (int dy = -1; dy <= 1; ++dy) {
        for (int dx = -1; dx <= 1; ++dx) {
            float wt = float((2 - abs(dx)) * (2 - abs(dy))) / 16.0;
            acc += samp(u + float(dx) * px, v + float(dy) * py, sw, sh) * wt;
        }
    }
    uint i = tid.y * bw + tid.x;
    dst[i] = float4(dst[i].xyz + acc, 0.0);
}

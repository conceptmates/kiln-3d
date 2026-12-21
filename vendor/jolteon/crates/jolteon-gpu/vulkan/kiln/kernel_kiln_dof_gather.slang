// kiln patch k11: post-process depth of field for the resident realtime step (EEVEE's default DOF is a filter, not
// lens jitter). Step 3: scatter-as-gather over a Vogel disk sized to the larger of
// the pixel's CoC and the 3x3 tile neighbourhood's; each tap counts if its own CoC reaches the pixel (soft edge),
// weighted by 1/area like a scatter; taps behind the pixel cannot blur over it more than its own CoC.

[[vk::binding(0, 0)]] StructuredBuffer<float4> prep;
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // [0] = w, h, tiles x, tiles y
[[vk::binding(2, 0)]] RWStructuredBuffer<float4> pix; // GpuPixelOut: beauty rgb replaced
[[vk::binding(3, 0)]] StructuredBuffer<float4> tiles;

float tap_weight(float coc, float r) {
    return saturate(coc - r + 0.5) / max(coc * coc, 0.25);
}

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    uint w = params[0].x;
    uint h = params[0].y;
    uint tw = params[0].z;
    uint th = params[0].w;
    if (tid.x >= w || tid.y >= h) return;
    uint i = tid.y * w + tid.x;
    float4 c = prep[i];
    float coc_c = abs(c.w);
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
    if (reach < 0.5) return;
    float w0 = tap_weight(coc_c, 0.0);
    float3 acc = c.xyz * w0;
    float wsum = w0;
    int n = clamp(int(reach * reach * 0.6) + 8, 8, 96);
    for (int k = 0; k < n; ++k) {
        float r = reach * sqrt((float(k) + 0.5) / float(n));
        float a = float(k) * 2.39996323;
        int sx = clamp(int(tid.x) + int(round(r * cos(a))), 0, int(w) - 1);
        int sy = clamp(int(tid.y) + int(round(r * sin(a))), 0, int(h) - 1);
        float4 s = prep[uint(sy) * w + uint(sx)];
        float coc_s = abs(s.w);
        if (s.w > c.w) coc_s = min(coc_s, coc_c);
        float ws = tap_weight(coc_s, r);
        acc += s.xyz * ws;
        wsum += ws;
    }
    float4 b = pix[i * 4u];
    b.xyz = acc / max(wsum, 1e-6);
    pix[i * 4u] = b;
}

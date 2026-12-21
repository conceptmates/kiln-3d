// kiln patch k11: post-process depth of field for the resident realtime step (EEVEE's default DOF is a filter, not
// lens jitter). Step 2: largest |CoC| per 16x16 tile, so the gather knows how far
// blurred neighbours (foreground bleeding onto sharp pixels) can reach.

[[vk::binding(0, 0)]] StructuredBuffer<float4> prep;
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // [0].xy = w, h; [0].zw = tiles x, tiles y
[[vk::binding(2, 0)]] RWStructuredBuffer<float4> tiles; // x = max |CoC| px

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    uint w = params[0].x;
    uint h = params[0].y;
    uint tw = params[0].z;
    uint th = params[0].w;
    if (tid.x >= tw || tid.y >= th) return;
    float m = 0.0;
    uint y1 = min(tid.y * 16u + 16u, h);
    uint x1 = min(tid.x * 16u + 16u, w);
    for (uint y = tid.y * 16u; y < y1; ++y) {
        for (uint x = tid.x * 16u; x < x1; ++x) {
            m = max(m, abs(prep[y * w + x].w));
        }
    }
    tiles[tid.y * tw + tid.x] = float4(m, 0.0, 0.0, 0.0);
}

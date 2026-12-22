// kiln patch e01: the final linear beauty (after accumulation and depth of field, before bloom and the view
// transform) and the object ids out of the pixel buffer, tightly packed, for the caller's linear hook.

[[vk::binding(0, 0)]] RWStructuredBuffer<float4> pix; // GpuPixelOut (4 float4: beauty, ..., meta last)
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // [0] = w, h, 0, 0
[[vk::binding(2, 0)]] RWStructuredBuffer<float4> lin;
[[vk::binding(3, 0)]] RWStructuredBuffer<uint> ids;

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    uint w = params[0].x;
    if (tid.x >= w || tid.y >= params[0].y) return;
    uint i = tid.y * w + tid.x;
    lin[i] = pix[i * 4u];
    ids[i] = asuint(pix[i * 4u + 3u].y);
}

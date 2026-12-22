// kiln patch e01: the caller's linear beauty back into the pixel buffer.

[[vk::binding(0, 0)]] StructuredBuffer<float4> lin;
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // [0] = w, h, 0, 0
[[vk::binding(2, 0)]] RWStructuredBuffer<float4> pix; // GpuPixelOut (4 float4, beauty first)

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    uint w = params[0].x;
    if (tid.x >= w || tid.y >= params[0].y) return;
    uint i = tid.y * w + tid.x;
    pix[i * 4u] = lin[i];
}

// kiln patch k10: final-quality accumulation in the resident realtime step. Sample s adds the HDR beauty (after
// the shadow denoise and the transparent pass) into `acc`; the last sample writes the mean back into the beauty
// (alpha too), so bloom and tonemap run once on the converged image, as Blender's compositor and view transform do.

[[vk::binding(0, 0)]] RWStructuredBuffer<float4> pix; // GpuPixelOut (4 float4, beauty first)
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // [0] = w, h, sample index, sample count
[[vk::binding(2, 0)]] RWStructuredBuffer<float4> acc;

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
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

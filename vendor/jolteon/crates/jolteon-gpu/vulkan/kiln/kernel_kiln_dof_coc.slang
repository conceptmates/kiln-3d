// kiln patch k11: post-process depth of field for the resident realtime step (EEVEE's default DOF is a filter, not
// lens jitter). Step 1: signed circle of confusion per pixel (thin lens, pixels; < 0 in front of
// the focus plane) next to the HDR colour. Depth is GpuPixelOut.normal_depth.w (primary ray distance).

[[vk::binding(0, 0)]] StructuredBuffer<float4> pix;   // GpuPixelOut (beauty, albedo, normal_depth, meta)
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // [0].xy = w, h; [1] = lens radius, focus distance, half
                                                      // width and half height at distance 1 (f32 bits); [2].x = max radius px
[[vk::binding(2, 0)]] RWStructuredBuffer<float4> prep; // rgb + signed CoC radius (px)

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    uint w = params[0].x;
    uint h = params[0].y;
    if (tid.x >= w || tid.y >= h) return;
    uint i = tid.y * w + tid.x;
    float lens_r = asfloat(params[1].x);
    float zf = max(asfloat(params[1].y), 1e-4);
    float hw = asfloat(params[1].z);
    float hh = asfloat(params[1].w);
    float max_r = asfloat(params[2].x);
    float t = min(pix[i * 4u + 2u].w, 1e6);
    float nx = (2.0 * (float(tid.x) + 0.5) / float(w) - 1.0) * hw;
    float ny = (1.0 - 2.0 * (float(tid.y) + 0.5) / float(h)) * hh;
    float z = t / sqrt(1.0 + nx * nx + ny * ny);
    // blur radius in the focus plane (world units) -> pixels at the focus distance
    float coc = lens_r * (z - zf) / max(z, 1e-4) * (float(w) / (2.0 * hw * zf));
    prep[i] = float4(pix[i * 4u].xyz, clamp(coc, -max_r, max_r));
}

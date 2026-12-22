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
    // kiln patch k93: params[2].y = 0 perspective, 1 orthographic (hw = half width in m), else a lens that focuses at
    // a distance; .zw = shift
    uint kind = params[2].y;
    float nx = (2.0 * (float(tid.x) + 0.5) / float(w) - 1.0 + 2.0 * asfloat(params[2].z)) * hw;
    float ny = (1.0 - 2.0 * (float(tid.y) + 0.5) / float(h) + 2.0 * asfloat(params[2].w)) * hh;
    float z = kind == 0u ? t / sqrt(1.0 + nx * nx + ny * ny) : t;
    // blur radius in the focus plane (world units) -> pixels at the focus distance
    float per = float(w) / (2.0 * hw * zf);
    float coc = lens_r * (z - zf) / (kind == 1u ? 1.0 : max(z, 1e-4)) * per;
    coc = clamp(coc, -max_r, max_r);
    // kiln patch k88: an anti-aliased edge pixel holds some light of the surface next to it but only one depth. With
    // the blur radius of the background it would throw the light of a sharp bright object around as a dotted ring:
    // it takes the radius of the nearest surface in its 3 x 3 pixels when that is sharper.
    float zn = z;
    for (int k = 0; k < 9; ++k) {
        int x = clamp(int(tid.x) + k % 3 - 1, 0, int(w) - 1);
        int y = clamp(int(tid.y) + k / 3 - 1, 0, int(h) - 1);
        zn = min(zn, pix[(uint(y) * w + uint(x)) * 4u + 2u].w / (kind == 0u ? sqrt(1.0 + nx * nx + ny * ny) : 1.0));
    }
    float coc_n = clamp(lens_r * (zn - zf) / (kind == 1u ? 1.0 : max(zn, 1e-4)) * per, -max_r, max_r);
    if (abs(coc_n) < abs(coc)) coc = coc_n;
    prep[i] = float4(pix[i * 4u].xyz, coc);
}

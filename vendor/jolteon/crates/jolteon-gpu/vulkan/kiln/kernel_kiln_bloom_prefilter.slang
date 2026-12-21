// kiln patch k08: Blender 5.x compositor Glare (type Bloom, Quality High) on the GPU for the resident realtime
// step, a port of jolteon-cpu postfx::apply_blender_glare_bloom (kiln-phase0 port-02). Step 1: highlights at full
// resolution from the HDR beauty (smooth threshold, optional clamp). pix = GpuPixelOut (4 float4, beauty first).

[[vk::binding(0, 0)]] StructuredBuffer<float4> pix;
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // [0].xy = w, h; [1].xyz = threshold, smoothness, maximum (f32 bits)
[[vk::binding(2, 0)]] RWStructuredBuffer<float4> dst;

// kiln patch k62: Blender's polynomial smooth minimum (kiln-comp `smooth_min`).
float kiln_smooth_min(float x, float y, float s) {
    if (s == 0.0) return min(x, y);
    float h = max(s - abs(x - y), 0.0) / s;
    return min(x, y) - h * h * s * 0.25;
}

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    uint w = params[0].x;
    uint h = params[0].y;
    if (tid.x >= w || tid.y >= h) return;
    uint i = tid.y * w + tid.x;
    float3 rgb = max(pix[i * 4u].xyz, float3(0.0));
    float v = max(rgb.x, max(rgb.y, rgb.z));
    float3 o = float3(0.0);
    if (v > 0.0) {
        // kiln patch k62: Blender's highlights (compositor_glare_highlights, kiln-comp `highlights`): the HSV value
        // through an adaptive smooth clamp to [threshold, threshold + maximum], minus the threshold; the smoothness
        // is capped by |threshold| and the clamp range (was a fixed soft knee and a hard maximum).
        float lo = asfloat(params[1].x);
        float sm = max(asfloat(params[1].y), 0.0);
        float mx = asfloat(params[1].z);
        float hi = (mx > 0.0) ? lo + mx : 3.0e38;
        float range = abs(hi - lo);
        float nv = kiln_smooth_min(hi, -kiln_smooth_min(-lo, -v, min(sm, min(abs(lo), range))),
                                   min(sm, min(abs(hi), range))) - lo;
        o = rgb * (nv / v);
    }
    dst[i] = float4(o, 0.0);
}

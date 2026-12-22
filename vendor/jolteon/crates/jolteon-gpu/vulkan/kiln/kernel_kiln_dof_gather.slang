// kiln patch k11: post-process depth of field for the resident realtime step (EEVEE's default DOF is a filter, not
// lens jitter). Step 3: scatter-as-gather: each pixel in reach counts if its own CoC reaches this one (soft edge),
// weighted by 1/area like a scatter; k88: all pixels within 5, a ring of taps outside, three layers by depth.

[[vk::binding(0, 0)]] StructuredBuffer<float4> prep;
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // [0] = w, h, tiles x, tiles y; [1] = blades, their turn, width / height of the blur
[[vk::binding(2, 0)]] RWStructuredBuffer<float4> pix; // GpuPixelOut: beauty rgb replaced
[[vk::binding(3, 0)]] StructuredBuffer<float4> tiles;

// kiln patch k93: `o` (right, up) as a part of an aperture of radius 1 with `blades` straight edges: 1 on its edge.
// The first edge faces `turn` (Cycles' regular_polygon_sample).
float aperture_edge(float2 o, float r, uint blades, float turn) {
    if (blades < 3u) return r;
    float s = 6.28318531 / float(blades);
    float t = atan2(o.y, o.x) - turn;
    t -= s * round(t / s);
    return r * cos(t) / cos(0.5 * s);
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
    // kiln patch k93: the blur has the shape of the aperture, `wide` times as wide as high
    uint blades = params[1].x;
    float turn = asfloat(params[1].y);
    float wide = asfloat(params[1].z);
    float area = wide * (blades < 3u ? 3.14159265 : 0.5 * float(blades) * sin(6.28318531 / float(blades)));
    // kiln patch k88: every pixel within 5, then up to 96 taps in the ring outside (each stands for its share of the
    // ring's area); three layers by depth, so a sharp object keeps its edge and a blurred one lets the scene behind
    // it through where it covers a pixel only in part.
    int g = min(int(ceil(reach * max(wide, 1.0))), 5);
    int side = 2 * g + 1;
    int inner = side * side;
    float rg = (float(g) + 0.5) / max(wide, 1.0);
    float ring = max(reach * reach - rg * rg, 0.0);
    int outer = ring > 0.0 ? clamp(int(ring * 3.2) + 4, 4, 96) : 0;
    float ring_px = 3.14159265 * wide * ring / float(max(outer, 1));
    float4 near = float4(0.0, 0.0, 0.0, 0.0);
    float4 same = float4(0.0, 0.0, 0.0, 0.0);
    float4 far = float4(0.0, 0.0, 0.0, 0.0);
    for (int k = 0; k < min(inner + outer, 217); ++k) {
        int ox = k % side - g;
        int oy = k / side - g;
        float px = 1.0;
        if (k >= inner) {
            float q = float(k - inner);
            float r = sqrt(rg * rg + ring * (q + 0.5) / float(outer));
            float a = q * 2.39996323;
            ox = int(round(r * cos(a) * wide));
            oy = int(round(r * sin(a)));
            // an oval ring reaches into the pixels already taken
            if (wide != 1.0 && max(abs(ox), abs(oy)) <= g) continue;
            px = ring_px;
        }
        int sx = clamp(int(tid.x) + ox, 0, int(w) - 1);
        int sy = clamp(int(tid.y) + oy, 0, int(h) - 1);
        float4 s = prep[uint(sy) * w + uint(sx)];
        float d = sqrt(float(ox * ox + oy * oy));
        float coc_s = abs(s.w);
        // the blur of a point is the aperture, upside down in front of the focus
        float2 o = float2(-float(ox) / wide, float(oy));
        float r = length(o);
        float f = d / max(r, 1e-6); // pixels in one step across the aperture, this way
        float ds = aperture_edge(s.w < 0.0 ? -o : o, r, blades, turn);
        float dc = aperture_edge(c.w < 0.0 ? -o : o, r, blades, turn);
        float ws = (d < 0.5 ? 1.0 : saturate((coc_s - ds) * f + 0.5)) * px / max(max(area * coc_s * coc_s, 1.0), px);
        float kn = saturate(c.w - s.w - 0.5);
        float kf = saturate(s.w - c.w - 0.5);
        near += float4(s.xyz, 1.0) * (ws * kn);
        same += float4(s.xyz, 1.0) * (ws * (1.0 - kn - kf));
        far += float4(s.xyz, 1.0) * ((d < 0.5 ? 1.0 : saturate((coc_c - dc) * f + 0.5)) * px * kf);
    }
    float3 col = same.xyz / max(same.w, 1e-6);
    if (far.w > 0.0) col = lerp(far.xyz / far.w, col, saturate(same.w));
    col = col * (1.0 - saturate(near.w)) + near.xyz / max(near.w, 1.0);
    float4 b = pix[i * 4u];
    b.xyz = col;
    pix[i * 4u] = b;
}

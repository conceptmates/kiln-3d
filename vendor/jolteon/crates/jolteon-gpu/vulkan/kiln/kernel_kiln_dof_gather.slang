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

// kiln patch k142: cos and sin of q * 2.39996323 (the golden angle)
static const float2 KILN_SPIRAL[96] = {
    float2(1.0, 0.0), float2(-0.737368822, 0.675490379), float2(0.087425545, -0.996171057), float2(0.608439267, 0.79360044),
    float2(-0.984713554, -0.174181595), float2(0.843755186, -0.536728203), float2(-0.259603322, 0.965715349), float2(-0.460907787, -0.887448013),
    float2(0.939321518, 0.343037963), float2(-0.924345315, 0.381556928), float2(0.423845619, -0.90573442), float2(0.29928413, 0.954164028),
    float2(-0.865212202, -0.501405835), float2(0.976675391, -0.214721262), float2(-0.575128019, 0.818063438), float2(-0.128512248, -0.991707921),
    float2(0.764649928, 0.644445896), float2(-0.999145985, 0.041319102), float2(0.708828628, -0.705380738), float2(-0.046190467, 0.99893266),
    float2(-0.640709758, -0.767783165), float2(0.991069496, 0.133346319), float2(-0.820858061, 0.571132302), float2(0.219480991, -0.975616753),
    float2(0.497184396, 0.867644906), float2(-0.952693939, -0.303931266), float2(0.907789588, -0.419425935), float2(-0.386057764, 0.922474623),
    float2(-0.338455528, -0.940982401), float2(0.885190964, 0.465227842), float2(-0.966969192, 0.254893243), float2(0.540835202, -0.841128588),
    float2(0.169378981, 0.985551), float2(-0.790624857, -0.612300873), float2(0.996585488, -0.082567632), float2(-0.679077566, 0.734066486),
    float2(0.004876018, -0.999988139), float2(0.671886742, 0.740653932), float2(-0.995732903, -0.092282332), float2(0.796558321, -0.604561687),
    float2(-0.178981945, 0.983852386), float2(-0.5326069, -0.84636277), float2(0.964437544, 0.264310926), float2(-0.88968575, 0.456573397),
    float2(0.347615808, -0.937637031), float2(0.377043515, 0.926195562), float2(-0.903656185, -0.428258687), float2(0.9556126, -0.294626206),
    float2(-0.505615354, 0.862758994), float2(-0.209960148, -0.977709949), float2(0.815251589, 0.579106987), float2(-0.992322266, 0.123678923),
    float2(0.648163795, -0.761500955), float2(0.036450572, 0.999335468), float2(-0.70191884, -0.712256968), float2(0.998695731, 0.051056921),
    float2(-0.77089572, 0.636961401), float2(0.138173416, -0.990408063), float2(0.567126095, 0.823630989), float2(-0.974535823, -0.224231794),
    float2(0.870058894, -0.492947817), float2(-0.308573008, 0.951200664), float2(-0.414994538, -0.909823895), float2(0.920581222, 0.39055118),
    float2(-0.942621529, 0.333863258), float2(0.46953851, -0.88291198), float2(0.250175238, 0.968200564), float2(-0.838481426, -0.54493016),
    float2(0.986365199, -0.164571404), float2(-0.61614871, 0.787629843), float2(-0.077707283, -0.996976197), float2(0.730746567, 0.682648838),
    float2(-0.999952435, -0.009751921), float2(0.74392122, -0.66826731), float2(-0.097136445, 0.995271087), float2(-0.600670457, -0.79949671),
    float2(0.982967913, 0.183777109), float2(-0.848949671, 0.528473675), float2(0.269010395, -0.963137269), float2(0.452229857, 0.891901433),
    float2(-0.935930908, -0.35218361), float2(0.928022981, -0.372522861), float2(-0.432659835, 0.901557267), float2(-0.289963126, -0.957037807),
    float2(0.860279441, 0.509822726), float2(-0.978723645, 0.20518285), float2(0.583081484, -0.812413692), float2(0.118831299, 0.992914438),
    float2(-0.758326471, -0.651874959), float2(0.999501526, -0.031569734), float2(-0.715676367, 0.698432028), float2(0.055933591, -0.998434484),
    float2(0.633189023, 0.773997188), float2(-0.989721477, -0.143008575), float2(0.826390803, -0.56309706), float2(-0.228988409, 0.973429143),
};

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
    bool plain = wide == 1.0 && blades < 3u; // kiln patch k142: a round aperture needs no shape
    int ix = 0, iy = 0;
    for (int k = 0; k < min(inner + outer, 217); ++k) {
        int ox = ix - g;
        int oy = iy - g;
        if (++ix == side) {
            ix = 0;
            ++iy;
        }
        float px = 1.0;
        if (k >= inner) {
            float q = float(k - inner);
            float r = sqrt(rg * rg + ring * (q + 0.5) / float(outer));
            float2 a = KILN_SPIRAL[k - inner];
            ox = int(round(r * a.x * wide));
            oy = int(round(r * a.y));
            // an oval ring reaches into the pixels already taken
            if (wide != 1.0 && max(abs(ox), abs(oy)) <= g) continue;
            px = ring_px;
        }
        float d = sqrt(float(ox * ox + oy * oy));
        if (plain && reach - d + 0.5 <= 0.0) continue; // kiln patch k142: no blur here is that wide
        int sx = clamp(int(tid.x) + ox, 0, int(w) - 1);
        int sy = clamp(int(tid.y) + oy, 0, int(h) - 1);
        float4 s = prep[uint(sy) * w + uint(sx)];
        float coc_s = abs(s.w);
        // the blur of a point is the aperture, upside down in front of the focus
        float f = 1.0; // pixels in one step across the aperture, this way
        float ds = d;
        float dc = d;
        if (!plain) {
            float2 o = float2(-float(ox) / wide, float(oy));
            float r = length(o);
            f = d / max(r, 1e-6);
            ds = aperture_edge(s.w < 0.0 ? -o : o, r, blades, turn);
            dc = aperture_edge(c.w < 0.0 ? -o : o, r, blades, turn);
        }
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

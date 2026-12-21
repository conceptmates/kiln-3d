// kiln patch k06: FXAA on the GPU for the resident realtime step. A port of jolteon-cpu
// `realtime::apply_fxaa_rgba8` (same luma weights, thresholds, sub-pixel blend and u8 rounding) so the step's
// single-frame output gets the anti-aliasing the one-shot path applies on the CPU. Runs after tonemap + CAS.
// src / dst: RGBA8 packed little-endian in one uint per pixel. One thread per pixel, 8x8 groups over (w, h).

[[vk::binding(0, 0)]] StructuredBuffer<uint> src;
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // x = width, y = height
[[vk::binding(2, 0)]] RWStructuredBuffer<uint> dst;

static const float EDGE_THRESHOLD_MIN = 0.0312;
static const float EDGE_THRESHOLD = 0.125;
static const float SUBPIX_QUALITY = 0.75;

float4 unpack(uint p) {
    return float4(float(p & 255u), float((p >> 8) & 255u), float((p >> 16) & 255u), float(p >> 24));
}

float luma_at(int x, int y, int w) {
    float4 c = unpack(src[uint(y * w + x)]);
    return (0.299 * c.x + 0.587 * c.y + 0.114 * c.z) * (1.0 / 255.0);
}

uint sample_bilin(float fx, float fy, int w, int h) {
    int x0 = clamp(int(floor(fx)), 0, w - 1);
    int y0 = clamp(int(floor(fy)), 0, h - 1);
    int x1 = min(x0 + 1, w - 1);
    int y1 = min(y0 + 1, h - 1);
    float tx = clamp(fx - floor(fx), 0.0, 1.0);
    float ty = clamp(fy - floor(fy), 0.0, 1.0);
    float4 a = unpack(src[uint(y0 * w + x0)]) * (1.0 - tx) + unpack(src[uint(y0 * w + x1)]) * tx;
    float4 b = unpack(src[uint(y1 * w + x0)]) * (1.0 - tx) + unpack(src[uint(y1 * w + x1)]) * tx;
    uint4 o = uint4(clamp(a * (1.0 - ty) + b * ty + 0.5, 0.0, 255.0));
    return o.x | (o.y << 8) | (o.z << 16) | (o.w << 24);
}

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    int w = int(params[0].x);
    int h = int(params[0].y);
    int x = int(tid.x);
    int y = int(tid.y);
    if (x >= w || y >= h) return;
    uint i = uint(y * w + x);
    if (w < 4 || h < 4 || x == 0 || y == 0 || x + 1 >= w || y + 1 >= h) {
        dst[i] = src[i];
        return;
    }
    float lm = luma_at(x, y, w);
    float ln = luma_at(x, y - 1, w);
    float ls = luma_at(x, y + 1, w);
    float lw = luma_at(x - 1, y, w);
    float le = luma_at(x + 1, y, w);
    float l_min = min(min(lm, min(ln, ls)), min(lw, le));
    float l_max = max(max(lm, max(ln, ls)), max(lw, le));
    float range = l_max - l_min;
    if (range < max(EDGE_THRESHOLD_MIN, l_max * EDGE_THRESHOLD)) {
        dst[i] = src[i];
        return;
    }
    float lnw = luma_at(x - 1, y - 1, w);
    float lne = luma_at(x + 1, y - 1, w);
    float lsw = luma_at(x - 1, y + 1, w);
    float lse = luma_at(x + 1, y + 1, w);
    float edge_h = abs(lnw - 2.0 * ln + lne) + 2.0 * abs(lw - 2.0 * lm + le) + abs(lsw - 2.0 * ls + lse);
    float edge_v = abs(lnw - 2.0 * lw + lsw) + 2.0 * abs(ln - 2.0 * lm + ls) + abs(lne - 2.0 * le + lse);
    bool is_horiz = edge_h >= edge_v;
    float l1 = is_horiz ? ln : lw;
    float l2 = is_horiz ? ls : le;
    float step_sign = abs(l1 - lm) >= abs(l2 - lm) ? -1.0 : 1.0;
    float l_avg = (2.0 * (ln + ls + lw + le) + lnw + lne + lsw + lse) * (1.0 / 12.0);
    float subpix = clamp(abs(l_avg - lm) / range, 0.0, 1.0);
    float subpix_s = (-2.0 * subpix + 3.0) * subpix * subpix;
    float offset = subpix_s * subpix_s * SUBPIX_QUALITY * step_sign;
    float sx = is_horiz ? float(x) : float(x) + offset;
    float sy = is_horiz ? float(y) + offset : float(y);
    dst[i] = sample_bilin(sx, sy, w, h);
}

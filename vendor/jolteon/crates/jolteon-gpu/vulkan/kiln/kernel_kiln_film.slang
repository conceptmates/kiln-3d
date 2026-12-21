// kiln patch k34: reconstruction filter for the one-sample preview. Final quality is filtered by the jitter of its
// accumulated samples (k23); a one-sample frame has no filter at all, so it is sharper and more aliased than EEVEE,
// whose film accumulation gathers every pixel's neighbours with its Gaussian film filter even at one sample. This
// applies a normalised separable 5x5 Gaussian (weights from the host) to the final RGBA8 frame, after tonemap and
// FXAA. src / dst: RGBA8 packed little-endian in one uint per pixel. One thread per pixel, 8x8 groups over (w, h).

[[vk::binding(0, 0)]] StructuredBuffer<uint> src;
[[vk::binding(1, 0)]] StructuredBuffer<uint4> params; // x = width, y = height, z / w = f32 bits of the 1 / 2 px weights
[[vk::binding(2, 0)]] RWStructuredBuffer<uint> dst;

float4 unpack(uint p) {
    return float4(float(p & 255u), float((p >> 8) & 255u), float((p >> 16) & 255u), float(p >> 24));
}

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    int w = int(params[0].x);
    int h = int(params[0].y);
    int x = int(tid.x);
    int y = int(tid.y);
    if (x >= w || y >= h) return;
    float w1 = asfloat(params[0].z);
    float w2 = asfloat(params[0].w);
    float k[5] = { w2, w1, 1.0 - 2.0 * (w1 + w2), w1, w2 };
    float4 acc = float4(0.0);
    for (int dy = -2; dy <= 2; dy++) {
        int yy = clamp(y + dy, 0, h - 1);
        float4 row = float4(0.0);
        for (int dx = -2; dx <= 2; dx++) {
            int xx = clamp(x + dx, 0, w - 1);
            row += unpack(src[uint(yy * w + xx)]) * k[dx + 2];
        }
        acc += row * k[dy + 2];
    }
    uint4 o = uint4(clamp(acc + 0.5, 0.0, 255.0));
    dst[uint(y * w + x)] = o.x | (o.y << 8) | (o.z << 16) | (o.w << 24);
}

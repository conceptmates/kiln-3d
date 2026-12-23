// Test kernel: run one graph program on a list of inputs (node parity against Blender, kiln-render tests).
// ins: 2 float4 per item: position xyz + u, normal xyz + v. params: x = items, y = program offset. outs: base rgb, alpha.
kernel void kernel_kiln_mat_eval(
    device const uint* words [[buffer(0)]],
    device const float4* ins [[buffer(1)]],
    device const uint4* params [[buffer(2)]],
    device const GpuTexDesc* tex_descs [[buffer(3)]],
    device const uchar* tex_pixels [[buffer(4)]],
    device float4* outs [[buffer(5)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint i = gid.y * 256u + gid.x;
    uint off = params[0].y;
    if (gid.x < 256u && i < params[0].x) {
        KmCtx c;
        c.pos = ins[i * 2u].xyz; c.lpos = c.pos; c.gen = c.pos;
        c.n = ins[i * 2u + 1u].xyz; c.gn = c.n; c.on = c.n;
        c.tan = float3(1.0f, 0.0f, 0.0f); c.bitan = cross(c.n, c.tan);
        c.wo = float3(0.0f, 0.0f, 1.0f); c.oloc = float3(0.0f);
        c.uv = float2(ins[i * 2u].w, ins[i * 2u + 1u].w);
        c.lod = -64.0f; c.px = float4(0.0f); c.slant = 1.0f; c.many = 1.0f; c.rnd = 0.5f; c.front = 1.0f;
        c.base = float3(0.8f); c.metal = 0.0f; c.rough = 0.5f; c.alpha = 1.0f; c.emit = float3(0.0f);
        KmOut o;
        o.mask = 0u; o.base = c.base; o.alpha = 1.0f;
        KmTurns tn;
        tn.n = 1u; tn.pc = 0u; tn.count = 0u;
        km_run(words, off + words[off + 6u], words[off], c, o, tn, tex_descs, tex_pixels);
        outs[i] = float4(o.base, o.alpha);
    }
}

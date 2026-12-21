// kiln patch k02: GPU morph targets + linear blend skinning for resident scenes.
// One dispatch per deformable mesh, 8x8 groups over a params.dispatch.x-wide grid (vertex = y * width + x).
// Reads the rest pose, adds weighted morph deltas, skins with up to 8 joints, and rewrites the mesh's
// GpuVertex records in place (position, oct-encoded normal / tangent; uv and handedness lanes are kept).

struct GpuVertex {
    float4 pos_u;
    uint4 attr;
};

struct KilnDeformParams {
    uint4 counts;       // vert_count, dst_offset, rest_offset, joint_base
    uint4 morph_flags;  // morph_targets, morph_weight_base, morph_delta_base, flags (1 skinned, 2 normals, 4 tangents)
    uint4 dispatch;     // row width
    uint4 pad;
};

[[vk::binding(0, 0)]] StructuredBuffer<KilnDeformParams> params;
[[vk::binding(1, 0)]] RWStructuredBuffer<GpuVertex> verts;
[[vk::binding(2, 0)]] StructuredBuffer<float4> rest;
[[vk::binding(3, 0)]] StructuredBuffer<uint4> joints;
[[vk::binding(4, 0)]] StructuredBuffer<float4> weights;
[[vk::binding(5, 0)]] StructuredBuffer<float4> joint_mats;
[[vk::binding(6, 0)]] StructuredBuffer<float> morph_weights;
[[vk::binding(7, 0)]] StructuredBuffer<float4> morph_deltas;

// Same octahedral snorm16x2 packing as upload.rs `oct_encode_snorm16x2`.
uint oct_encode(float3 n) {
    float l1 = abs(n.x) + abs(n.y) + abs(n.z);
    float inv = l1 > 1e-12 ? 1.0 / l1 : 0.0;
    float x = n.x * inv;
    float y = n.y * inv;
    if (n.z < 0.0) {
        float ox = (1.0 - abs(y)) * (x >= 0.0 ? 1.0 : -1.0);
        float oy = (1.0 - abs(x)) * (y >= 0.0 ? 1.0 : -1.0);
        x = ox;
        y = oy;
    }
    int ix = int(round(clamp(x, -1.0, 1.0) * 32767.0));
    int iy = int(round(clamp(y, -1.0, 1.0) * 32767.0));
    return (uint(ix) & 0xffffu) | ((uint(iy) & 0xffffu) << 16);
}

[shader("compute")]
[numthreads(8, 8, 1)]
void main(uint3 tid: SV_DispatchThreadID) {
    KilnDeformParams p = params[0];
    uint width = p.dispatch.x;
    if (tid.x >= width) return;
    uint v = tid.y * width + tid.x;
    uint count = p.counts.x;
    if (v >= count) return;
    uint r = p.counts.z + v;
    float3 pos = rest[r * 3 + 0].xyz;
    float3 nrm = rest[r * 3 + 1].xyz;
    float4 tng = rest[r * 3 + 2];
    uint targets = p.morph_flags.x;
    for (uint t = 0; t < targets; t++) {
        float w = morph_weights[p.morph_flags.y + t];
        if (w != 0.0) {
            uint d = (p.morph_flags.z + t * count + v) * 3;
            pos += w * morph_deltas[d + 0].xyz;
            nrm += w * morph_deltas[d + 1].xyz;
            tng.xyz += w * morph_deltas[d + 2].xyz;
        }
    }
    uint flags = p.morph_flags.w;
    if ((flags & 1u) != 0u) {
        float4 r0 = float4(0.0, 0.0, 0.0, 0.0);
        float4 r1 = float4(0.0, 0.0, 0.0, 0.0);
        float4 r2 = float4(0.0, 0.0, 0.0, 0.0);
        for (uint k = 0; k < 2; k++) {
            uint4 j = joints[r * 2 + k];
            float4 w = weights[r * 2 + k];
            for (uint c = 0; c < 4; c++) {
                if (w[c] != 0.0) {
                    uint jb = (p.counts.w + j[c]) * 3;
                    r0 += w[c] * joint_mats[jb + 0];
                    r1 += w[c] * joint_mats[jb + 1];
                    r2 += w[c] * joint_mats[jb + 2];
                }
            }
        }
        float4 hp = float4(pos, 1.0);
        pos = float3(dot(r0, hp), dot(r1, hp), dot(r2, hp));
        nrm = float3(dot(r0.xyz, nrm), dot(r1.xyz, nrm), dot(r2.xyz, nrm));
        tng.xyz = float3(dot(r0.xyz, tng.xyz), dot(r1.xyz, tng.xyz), dot(r2.xyz, tng.xyz));
    }
    uint dst = p.counts.y + v;
    GpuVertex gv = verts[dst];
    gv.pos_u.xyz = pos;
    if ((flags & 2u) != 0u && dot(nrm, nrm) > 1e-20) {
        gv.attr.x = oct_encode(normalize(nrm));
    }
    if ((flags & 4u) != 0u && dot(tng.xyz, tng.xyz) > 1e-20) {
        gv.attr.z = oct_encode(normalize(tng.xyz));
    }
    verts[dst] = gv;
}

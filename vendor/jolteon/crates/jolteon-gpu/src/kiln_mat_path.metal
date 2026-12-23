// kiln patch m15: material graphs in the path tracer. kernel_pathtrace, built once more with KM_PAUSE, stops a path in front
// of a surface with a graph and keeps its state in `km_st`; kernel_kiln_mat_path below runs the graph there and leaves the
// surface in `km_ch`; the next run of kernel_pathtrace goes on from that point. Random numbers and arithmetic are those of
// one kernel with the interpreter inside, but the interpreter compiles without the path tracer around it.
#if KM_PART == 1
#define KM_SIDE 512u  // paths in flight: a tile of 512 x 512 (imp/kiln_mat.rs SIDE)
#define KM_STATE 26u  // uint4 per path in km_st
#define KM_CHAN 6u    // uint4 per path in km_ch
#define KM_RAYS 25u   // uint4 per path in km_sh: how many light rays and the cut of the segment, then 4 per ray
#define KM_LIGHTS 6u  // light rays between two stops: a lamp and the sky each from fog, a surface, and where light leaves skin
#define KM_NO_SHADOW 2e-4f // how far the ray of a light without shadows (k100) goes
#define KM_HIT (1u << 29u)   // the ray met a surface
#define KM_WAITS (1u << 30u) // the path waits; bit 0 = for a graph, bits 27 and 28 = KM_FOR_*
#define KM_FOR_GRAPH 0u
#define KM_FOR_RAY 1u
#define KM_FOR_END 2u

// What a graph sets on a surface: the fields km_shade writes, after its limits.
struct KmChan {
    float4 a; // base colour, metalness
    float4 b; // emission, roughness
    float4 c; // specular colour, specular
    float4 d; // normal, coat
    float4 e; // smooth normal (for the coat), coat roughness
    float4 f; // transmission, ior, anisotropy, its rotation
};

inline uint4 km_bits(float4 v) { return uint4(as_type<uint>(v.x), as_type<uint>(v.y), as_type<uint>(v.z), as_type<uint>(v.w)); }
inline float4 km_floats(uint4 v) { return float4(as_type<float>(v.x), as_type<float>(v.y), as_type<float>(v.z), as_type<float>(v.w)); }

inline uint km_path_slot(uint2 gid) { return (gid.y & (KM_SIDE - 1u)) * KM_SIDE + (gid.x & (KM_SIDE - 1u)); }

// Cut-outs by graph: kernel_kiln_mat_trace follows this light ray and adds `a` + `b`, what arrives without shadows, to the
// path. `kind` 0 = `a` is diffuse and `b` glossy light of the first surface, 1 = all diffuse, 2 = all glossy.
inline void km_light(device uint4* km_sh, uint slot, thread uint& n, float3 o, float max_t, float3 d, uint flags, uint bounce, uint kind,
                     bool count, float3 a, float3 b) {
    if (n >= KM_LIGHTS) return;
    uint at = slot * KM_RAYS + 1u + n * 4u;
    km_sh[at] = km_bits(float4(o, max_t));
    km_sh[at + 1u] = uint4(km_bits(float4(d, 0.0f)).xyz, (flags & 0x80000001u) | (kind << 1u) | (uint(count) << 3u) | (bounce << 4u));
    km_sh[at + 2u] = km_bits(float4(a, 0.0f));
    km_sh[at + 3u] = km_bits(float4(b, 0.0f));
    n += 1u;
}

inline KmChan km_no_chan() {
    KmChan c;
    c.a = float4(0.0f); c.b = float4(0.0f); c.c = float4(0.0f); c.d = float4(0.0f); c.e = float4(0.0f); c.f = float4(0.0f);
    return c;
}

#elif KM_PART == 2
inline KmChan km_grab(Surface sp, GpuMaterial m) {
    KmChan c;
    c.a = float4(sp.base_color, sp.metalness);
    c.b = float4(sp.emission, sp.roughness);
    c.c = float4(sp.specular_color, sp.spec_w);
    c.d = float4(sp.n, sp.coat_w);
    c.e = float4(sp.coat_n, sp.coat_r);
    c.f = float4(sp.trans_w, sp.ior, m.det6.y, m.det6.z);
    return c;
}

inline void km_put(thread Surface& sp, thread GpuMaterial& m, KmChan c) {
    sp.base_color = c.a.xyz; sp.metalness = c.a.w;
    if ((m.det10.z & 1u) != 0u) sp.transl_col = sp.base_color; // kiln patch k82
    sp.emission = c.b.xyz; sp.roughness = c.b.w;
    sp.specular_color = c.c.xyz; sp.spec_w = c.c.w;
    sp.n = c.d.xyz; sp.coat_w = c.d.w;
    sp.coat_n = c.e.xyz; sp.coat_r = c.e.w;
    sp.trans_w = c.f.x; sp.ior = c.f.y;
    m.det6.y = c.f.z; m.det6.z = c.f.w;
}
#elif defined(KILN_MAT)
// The graph where a path waits. Arguments 0 to 22 are kernel_pathtrace's.
kernel void kernel_kiln_mat_path(
    instance_acceleration_structure accel [[buffer(0)]],
    device const GpuVertex* verts [[buffer(1)]],
    device const uint* tri_indices [[buffer(2)]],
    device const uint* tri_mats [[buffer(3)]],
    device const GpuInstance* instances [[buffer(4)]],
    device const GpuMaterial* mats [[buffer(5)]],
    device const GpuTexDesc* tex_descs [[buffer(6)]],
    device const uchar* tex_pixels [[buffer(7)]],
    device const GpuLight* lights [[buffer(8)]],
    device const GpuEnvHeader* env_hdr [[buffer(9)]],
    device const float4* env_pix [[buffer(10)]],
    device const float* env_row_cdf [[buffer(11)]],
    device const float* env_cond_cdf [[buffer(12)]],
    device const GpuFrameParams* fp_ptr [[buffer(13)]],
    device GpuPixelOut* out_buf [[buffer(14)]],
    device half4* rr_diff_out [[buffer(15)]],
    device half4* rr_spec_out [[buffer(16)]],
    device half4* rr_diff_alb [[buffer(17)]],
    device half4* rr_spec_alb [[buffer(18)]],
    device float4* rr_wpos [[buffer(19)]],
    device half4* rr_emit_out [[buffer(20)]],
    device const uint4* shader_ops [[buffer(21)]],
    device const GpuDecal* decals [[buffer(22)]],
    device const uint4* km_st [[buffer(23)]],
    device uint4* km_ch [[buffer(24)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint slot = km_path_slot(gid), at = slot * KM_STATE;
    uint4 s0 = km_st[at];
    if ((s0.x & 1u) != 0u) {
        GpuFrameParams fp = *fp_ptr;
        uint4 s1 = km_st[at + 1u];
        float4 s2 = km_floats(km_st[at + 2u]);
        HitInfo hit;
        hit.t = s2.x; hit.u = s2.y; hit.v = s2.z; hit.prim_id = s1.z; hit.inst_id = s1.w;
        float3 o = km_floats(km_st[at + 3u]).xyz, d = km_floats(km_st[at + 4u]).xyz;
        KmChan c = km_no_chan();
        Surface sp = resolve_surface_ch(c, hit, o, d, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, shader_ops, s0.y & 1023u, km_cone(fp, 0.0f));
        uint to = slot * KM_CHAN;
        km_ch[to] = km_bits(c.a); km_ch[to + 1u] = km_bits(c.b); km_ch[to + 2u] = km_bits(c.c);
        km_ch[to + 3u] = km_bits(c.d); km_ch[to + 4u] = km_bits(c.e); km_ch[to + 5u] = km_bits(c.f);
    }
}
#ifdef KM_ALPHA
// The rays of a path in a scene with cut-outs by graph: its light rays, then the way to the next surface.
kernel void kernel_kiln_mat_trace(
    instance_acceleration_structure accel [[buffer(0)]],
    device const GpuVertex* verts [[buffer(1)]],
    device const uint* tri_indices [[buffer(2)]],
    device const uint* tri_mats [[buffer(3)]],
    device const GpuInstance* instances [[buffer(4)]],
    device const GpuMaterial* mats [[buffer(5)]],
    device const GpuTexDesc* tex_descs [[buffer(6)]],
    device const uchar* tex_pixels [[buffer(7)]],
    device const GpuLight* lights [[buffer(8)]],
    device const GpuEnvHeader* env_hdr [[buffer(9)]],
    device const float4* env_pix [[buffer(10)]],
    device const float* env_row_cdf [[buffer(11)]],
    device const float* env_cond_cdf [[buffer(12)]],
    device const GpuFrameParams* fp_ptr [[buffer(13)]],
    device GpuPixelOut* out_buf [[buffer(14)]],
    device half4* rr_diff_out [[buffer(15)]],
    device half4* rr_spec_out [[buffer(16)]],
    device half4* rr_diff_alb [[buffer(17)]],
    device half4* rr_spec_alb [[buffer(18)]],
    device float4* rr_wpos [[buffer(19)]],
    device half4* rr_emit_out [[buffer(20)]],
    device const uint4* shader_ops [[buffer(21)]],
    device const GpuDecal* decals [[buffer(22)]],
    device uint4* km_st [[buffer(23)]],
    device const uint4* km_sh [[buffer(24)]],
    uint2 gid [[thread_position_in_grid]]
) {
    uint slot = km_path_slot(gid), at = slot * KM_STATE;
    uint4 s0 = km_st[at];
    if ((s0.x & KM_WAITS) != 0u) {
        GpuFrameParams fp = *fp_ptr;
        uint n = min(km_sh[slot * KM_RAYS].x, KM_LIGHTS);
        if (n > 0u) {
            float4 rad = km_floats(km_st[at + 5u]), s_diff = km_floats(km_st[at + 6u]), s_spec = km_floats(km_st[at + 7u]);
            float hits = 0.0f;
            for (uint i = 0u; i < n; ++i) {
                uint r = slot * KM_RAYS + 1u + i * 4u;
                float4 o = km_floats(km_sh[r]), d = km_floats(km_sh[r + 1u]);
                uint f = km_sh[r + 1u].w, kind = (f >> 1u) & 3u;
                float3 tr = shadow_transmittance(accel, (fp.opts.x & ~1u) | (f & 0x80000001u), verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o.xyz, d.xyz, o.w);
                if (any(tr > 0.0f)) {
                    float3 a = km_floats(km_sh[r + 2u]).xyz * tr, b = km_floats(km_sh[r + 3u]).xyz * tr;
                    float3 c = clamp_path(a + b, (f & 0x7fffffffu) >> 4u, fp.path_clamp);
                    rad.xyz += c;
                    if (kind == 0u) { s_diff.xyz += a; s_spec.xyz += b; }
                    else if (kind == 1u) s_diff.xyz += c;
                    else s_spec.xyz += c;
                } else if ((f & 8u) != 0u) {
                    hits += 1.0f;
                }
            }
            km_st[at + 5u] = km_bits(rad);
            km_st[at + 6u] = km_bits(s_diff);
            km_st[at + 7u] = km_bits(s_spec);
            float4 v = km_floats(km_st[at + 14u]);
            v.w += hits;
            km_st[at + 14u] = km_bits(v);
        }
        if (((s0.x >> 27u) & 3u) == KM_FOR_RAY) {
            float4 v = km_floats(km_st[at + 2u]); // t_min, t_max, the share of blended layers, last_pdf
            float3 o = km_floats(km_st[at + 3u]).xyz, d = km_floats(km_st[at + 4u]).xyz;
            bool first = (s0.y & 1023u) == 0u;
            HitInfo hit;
            if (hw_closest(accel, (fp.opts.x & 2u) != 0u, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, d, v.x, v.y, hit, false, first ? MASK_ALL_VISIBLE : MASK_ALL_BOUNCE, v.z, 0.0f, first)) {
                uint4 s1 = km_st[at + 1u];
                km_st[at + 1u] = uint4(s1.xy, hit.prim_id, hit.inst_id);
                km_st[at + 2u] = km_bits(float4(hit.t, hit.u, hit.v, v.w));
                bool graph = mats[resolve_mat_idx(instances[hit.inst_id], hit.prim_id, tri_mats)].shader_range.y >= 0x80000000u;
                km_st[at] = uint4(s0.x | KM_HIT | uint(graph), s0.yzw);
            }
        }
    }
}
#endif
#endif

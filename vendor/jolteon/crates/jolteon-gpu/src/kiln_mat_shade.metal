// Kiln material graphs: gathering the inputs of a hit and applying the outputs. Included twice in shaders.metal, before
// the alpha test (KM_PART 1) and before resolve_surface (KM_PART 2). Program header (words at the material's offset):
// 0 main count, 1 alpha pc, 2 alpha count, 3 bump pc, 4 bump count, 5 object table (absolute word), 6 main pc,
// 7 the material's own values it reads (1 base, 2 metal, 4 rough, 8 alpha, 16 emit).
// Object table, 8 words per object: rest box min xyz, 1 / size xyz, random, rest positions (absolute word, 0 = none).
#if KM_PART == 1
struct KmTri { float3 e1; float3 e2; float3 l1; float3 l2; float3 g1; float3 g2; float2 t1; float2 t2; };

inline float3 km_f3(device const uint* w, uint i) {
    return float3(as_type<float>(w[i]), as_type<float>(w[i + 1u]), as_type<float>(w[i + 2u]));
}

// Everything the graph can read at barycentrics (b1, b2) of a triangle; `d` = ray direction (unit, any for shadows).
KM_FN KmCtx km_gather(GpuInstance inst, uint inst_id, uint prim_id, float2 bary, float3 d, uint table,
                      device const GpuVertex* verts, device const uint* tri_indices, device const uint* words, thread KmTri& t) {
    uint vo = as_type<uint>(inst.nrm_r0.w);
    uint ib = (as_type<uint>(inst.nrm_r1.w) + prim_id) * 3u;
    uint i0 = tri_indices[ib], i1 = tri_indices[ib + 1u], i2 = tri_indices[ib + 2u];
    GpuVertex v0 = verts[vo + i0], v1 = verts[vo + i1], v2 = verts[vo + i2];
    float wb = max(1.0f - bary.x - bary.y, 0.0f);
    KmCtx c;
    float3 p0 = v0.pos_u.xyz;
    t.l1 = v1.pos_u.xyz - p0;
    t.l2 = v2.pos_u.xyz - p0;
    t.e1 = inst_xform_dir(inst, t.l1);
    t.e2 = inst_xform_dir(inst, t.l2);
    float3 lp = p0 + t.l1 * bary.x + t.l2 * bary.y;
    // the render world is Z-up like Blender's; mesh data is glTF's Y-up
    c.oloc = float3(inst.xform_r0.w, inst.xform_r1.w, inst.xform_r2.w);
    c.pos = inst_xform_dir(inst, lp) + c.oloc;
    c.lpos = km_zup(lp);
    t.l1 = km_zup(t.l1);
    t.l2 = km_zup(t.l2);
    float3 l1 = t.e1 / max(length(t.e1), 1e-18f), l2 = t.e2 / max(length(t.e2), 1e-18f);
    float3 gn = cross(l1, l2);
    if (kiln_mirrors(inst)) gn = -gn; // kiln patch m13
    float gl = length(gn);
    gn = gl > 1e-7f ? gn / gl : float3(0.0f, 0.0f, 1.0f);
    bool front = dot(d, gn) <= 0.0f;
    float flip = front ? 1.0f : -1.0f;
    c.gn = gn * flip;
    float3 n = gn;
    if ((inst.meta.y & 1u) != 0u) {
        float3 nw = inst_xform_normal(inst, decode_oct_u32(v0.attr.x) * wb + decode_oct_u32(v1.attr.x) * bary.x + decode_oct_u32(v2.attr.x) * bary.y);
        float nl = length(nw);
        if (nl > 1e-6f) n = nw / nl;
    }
    c.n = n * flip;
    // how large the object is along its own axes: `obj` is in metres, whatever the scale of the thing or of its parents (m24)
    float3 size = max(float3(length(float3(inst.xform_r0.x, inst.xform_r1.x, inst.xform_r2.x)),
                             length(float3(inst.xform_r0.z, inst.xform_r1.z, inst.xform_r2.z)),
                             length(float3(inst.xform_r0.y, inst.xform_r1.y, inst.xform_r2.y))), 1e-18f);
    c.on = normalize(km_zup(inst.xform_r0.xyz * c.n.x + inst.xform_r1.xyz * c.n.y + inst.xform_r2.xyz * c.n.z) / size);
    float3 tn = float3(0.0f);
    float ts = 1.0f;
    if ((inst.meta.y & 2u) != 0u) {
        tn = inst_xform_dir(inst, decode_oct_u32(v0.attr.z) * wb + decode_oct_u32(v1.attr.z) * bary.x + decode_oct_u32(v2.attr.z) * bary.y);
        ts = (v0.attr.w & 1u) != 0u ? -1.0f : 1.0f;
    }
    float tl = length(tn);
    float3 tv = tl > 1e-6f ? tn / tl : float3(1.0f, 0.0f, 0.0f);
    c.tan = tv;
    c.bitan = cross(n, tv) * ts;
    c.wo = -d;
    c.front = front ? 1.0f : 0.0f;
    float2 uv0 = float2(v0.pos_u.w, 1.0f - as_type<float>(v0.attr.y));
    t.t1 = float2(v1.pos_u.w, 1.0f - as_type<float>(v1.attr.y)) - uv0;
    t.t2 = float2(v2.pos_u.w, 1.0f - as_type<float>(v2.attr.y)) - uv0;
    c.uv = uv0 + t.t1 * bary.x + t.t2 * bary.y;
    c.lod = -64.0f;
    c.px = float4(0.0f); c.slant = 1.0f; c.many = 1.0f;
    // generated coordinates from the undeformed mesh
    uint o = table + ((inst.meta.y & 64u) != 0u ? inst.meta.y >> 12u : inst_id) * 8u; // k90: a copy uses its prototype's row
    float3 mn = km_f3(words, o), sz = km_f3(words, o + 3u);
    c.rnd = as_type<float>(words[o + 6u]);
    uint rest = words[o + 7u];
    float3 q0 = km_zup(p0), q1 = t.l1, q2 = t.l2;
    if (rest != 0u) {
        q0 = km_zup(km_f3(words, rest + i0 * 3u));
        q1 = km_zup(km_f3(words, rest + i1 * 3u)) - q0;
        q2 = km_zup(km_f3(words, rest + i2 * 3u)) - q0;
    }
    t.g1 = q1 * sz;
    t.g2 = q2 * sz;
    c.gen = (q0 - mn) * sz + t.g1 * bary.x + t.g2 * bary.y;
    c.lpos *= size; t.l1 *= size; t.l2 *= size;
    c.base = float3(0.8f); c.metal = 0.0f; c.rough = 0.5f; c.alpha = 1.0f; c.emit = float3(0.0f);
    return c;
}

// The material's own values at `c.uv` for a graph that reads them: the constants (emission without its strength, see
// kiln-render matgraph.rs) times their textures and the mesh's colours.
KM_FN void km_own(thread KmCtx& c, GpuMaterial m, GpuInstance inst, uint prim_id, float2 bary, device const GpuVertex* verts,
                  device const uint* tri_indices, device const GpuTexDesc* tex_descs, device const uchar* tex_pixels) {
    float4 base = float4(m.base_color_metal.xyz, m.alpha_uv_rot.x), mr = float4(0.0f, m.spec_rough_ior_w.x, m.base_color_metal.w, 0.0f);
    float4 emit = float4(m.emit_coat_fuzz_r.xyz, 0.0f);
    float2 uv = apply_uv_xform(float2(c.uv.x, 1.0f - c.uv.y), m.uv_xform, m.alpha_uv_rot.z);
    KM_LOOP for (uint i = 0u; i < 3u; ++i) {
        int id = i == 0u ? m.tex_ids_a.x : (i == 1u ? m.tex_ids_a.y : int(as_type<uint>(m.tex_ids_b.x)));
        if (id >= 0) {
            float4 t = sample_tex_lod(id, uv, c.lod, tex_descs, tex_pixels);
            if (i == 0u) base *= t;
            else if (i == 1u) mr *= t;
            else emit *= t;
        }
    }
    if ((as_type<uint>(m.tex_ids_b.w) & (1u << 17)) != 0u && (inst.meta.y & 32u) == 0u) { // kiln patch c01
        uint vo = as_type<uint>(inst.nrm_r0.w), ib = (as_type<uint>(inst.nrm_r1.w) + prim_id) * 3u;
        base.xyz *= kiln_hit_color(verts[vo + tri_indices[ib]].attr.w, verts[vo + tri_indices[ib + 1u]].attr.w, verts[vo + tri_indices[ib + 2u]].attr.w,
                                   1.0f - bary.x - bary.y, bary.x, bary.y);
    }
    c.base = base.xyz; c.alpha = base.w; c.metal = mr.z; c.rough = mr.y; c.emit = emit.xyz;
}

// A particle's colour (1 = not a particle), and in `look` its opacity and glow (kiln patch k90).
inline float3 km_tint(GpuInstance inst, uint prim_id, device const GpuVertex* verts, device const uint* tri_indices, thread float2& look) {
    float3 tint = float3(1.0f);
    look = float2(1.0f, 0.0f);
    if ((inst.meta.y & 96u) != 0u) {
        uint4 at = verts[as_type<uint>(inst.nrm_r0.w) + tri_indices[(as_type<uint>(inst.nrm_r1.w) + prim_id) * 3u]].attr;
        uint2 v = (inst.meta.y & 64u) != 0u ? inst.meta.zw : at.zw;
        tint = kiln_rgb9e5(v.x);
        look = float2(float(v.y & 65535u) / 65535.0f, kiln_glow(v.y));
    }
    return tint;
}

// How wide a pixel is where its ray hits, for bump: an angle, negative when textures must stay at mip 0; with an
// orthographic camera -(2 + width).
inline float km_cone(thread const GpuFrameParams& fp, float cone) {
    if (fp.opts.z == 1u) return -2.0f - as_type<float>(fp.opts.w) / float(max(fp.dims_spp_bounces.x, 1u));
    return cone > 0.0f ? cone : -2.0f * fp.cam_up_hh.w / float(max(fp.dims_spp_bounces.y, 1u));
}

#ifdef KM_ALPHA
inline float kiln_tri_opacity(GpuInstance inst, uint prim_id, float2 bary, device const GpuVertex* verts, device const uint* tri_indices) {
    uint vo = as_type<uint>(inst.nrm_r0.w), ib = (as_type<uint>(inst.nrm_r1.w) + prim_id) * 3u;
    return kiln_particle_alpha(inst, verts[vo + tri_indices[ib]], verts[vo + tri_indices[ib + 1u]], verts[vo + tri_indices[ib + 2u]], bary);
}
// The graph's alpha at a candidate hit (any-hit tests, blend layers); `alpha` = the material's own value there.
KM_FN float km_alpha(GpuMaterial m, GpuInstance inst, uint inst_id, uint prim_id, float2 bary, float3 d, float alpha, float lod,
                     device const GpuVertex* verts, device const uint* tri_indices, device const uint* words,
                     device const GpuTexDesc* tex_descs, device const uchar* tex_pixels) {
    uint off = m.shader_range.x;
    uint cnt = words[off + 2u];
    if (cnt != 0u) {
    KmTri t;
    KmCtx c = km_gather(inst, inst_id, prim_id, bary, d, words[off + 5u], verts, tri_indices, words, t);
    // a particle's opacity goes on top of what the graph says
    float seen = kiln_tri_opacity(inst, prim_id, bary, verts, tri_indices);
    alpha /= max(seen, 1e-4f);
    c.lod = lod;
    if ((words[off + 7u] & ~8u) != 0u) km_own(c, m, inst, prim_id, bary, verts, tri_indices, tex_descs, tex_pixels);
    c.alpha = alpha;
    KmOut o;
    o.mask = 0u;
    o.alpha = alpha;
#ifndef KM_APART
    KmTurns tn;
    tn.n = 1u; tn.pc = 0u; tn.count = 0u;
    km_run(words, off + words[off + 1u], cnt, c, o, tn, tex_descs, tex_pixels);
#else
    km_run(words, off + words[off + 1u], cnt, c, o, tex_descs, tex_pixels);
#endif
    alpha = saturate(o.alpha) * seen;
    }
    return alpha;
}
#endif
#else
// Run the graph of material `m`: its channels into `o` (which holds the defaults), the normal into `n` (in: the one the
// graph starts from, zero = the smooth normal); returns the smooth normal. `foot` = ray footprint radius at the hit:
// Cycles' compact ray differential, which the bump offsets follow. `lod_foot` > 0: textures' mip from that footprint,
// and noise finer than it fades, less the more samples (`many`) a pixel gets.
KM_FN float3 km_surface(GpuMaterial m, GpuInstance inst, uint inst_id, uint prim_id, float2 bary, float3 d, float foot, float lod,
                        float lod_foot, float many, thread KmOut& o, thread float3& n, device const GpuVertex* verts, device const uint* tri_indices,
                        device const uint* words, device const GpuTexDesc* tex_descs, device const uchar* tex_pixels) {
    uint off = m.shader_range.x;
    KmTri t;
    KmCtx c = km_gather(inst, inst_id, prim_id, bary, d, words[off + 5u], verts, tri_indices, words, t);
    c.lod = lod;
    if (lod_foot > 0.0f) { // fast: textures have mips, noise fades
        c.slant = 1.0f / max(abs(dot(d, c.gn)), 1e-3f);
        c.many = many;
        c.lod = kiln_lod_uv(t.e1, t.e2, t.t1, t.t2, m.uv_xform, lod_foot * max(1.0f, 0.5f * c.slant));
        float area = max(length(cross(t.e1, t.e2)), 1e-24f);
        c.px = lod_foot * float4(sqrt(abs(t.t1.x * t.t2.y - t.t1.y * t.t2.x) / area), sqrt(length(cross(t.g1, t.g2)) / area),
                           sqrt(length(cross(t.l1, t.l2)) / area), 1.0f);
    }
    if (dot(n, n) == 0.0f) {
        n = c.n;
        if (int(m.tex_ids_a.z) >= 0 && (inst.meta.y & 2u) != 0u) {
            float3 T = c.tan - n * dot(c.tan, n), nm = sample_tex_lod(m.tex_ids_a.z, float2(c.uv.x, 1.0f - c.uv.y), c.lod, tex_descs, tex_pixels).xyz * 2.0f - 1.0f;
            nm.xy *= m.tex_ids_b.y;
            if (dot(T, T) > 1e-8f) n = normalize(normalize(T) * nm.x + normalize(c.bitan) * nm.y + n * max(nm.z, 0.05f));
        }
    }
    o.normal = n;
    // svm/displace.h svm_node_set_bump with the compact differential, filter width 0.1, distance 1, strength 1
    uint bc = words[off + 4u];
    float3 ng = c.gn;
    float3 dx = (ng.x != ng.y || ng.x != ng.z) ? float3(ng.z - ng.y, ng.x - ng.z, ng.y - ng.x) : float3(ng.z - ng.y, ng.x + ng.z, -ng.y - ng.x);
    dx = normalize(dx);
    float3 dy = cross(ng, dx);
    dx *= max(foot, 1e-7f);
    dy *= max(foot, 1e-7f);
    float3 e1 = t.e1, e2 = t.e2;
    float a = dot(e1, e1), b = dot(e1, e2), g = dot(e2, e2);
    float det2 = a * g - b * b;
    // the surface, then the height at the point and at two points beside it: where each of them reads, then one run for all.
    // With KM_APART (see km_noise_tex) a run for each: one call site, and a loop drivers must not unroll, since they inline
    // the interpreter.
    uint turns = bc == 0u ? 1u : 4u;
#ifdef KM_APART
    float h[3];
#else
    KmCtx first = c;
    KmTurns tn;
    tn.n = turns; tn.pc = off + words[off + 3u]; tn.count = bc;
#endif
    KM_LOOP for (uint i = 0u; i < turns; ++i) {
        KmCtx s = c;
        float2 at = bary;
        if (i > 1u && det2 > 0.0f) {
            float3 dp = (i == 2u ? dx : dy) * 0.1f;
            float p1 = dot(dp, e1), p2 = dot(dp, e2);
            float u = (g * p1 - b * p2) / det2, v = (a * p2 - b * p1) / det2;
            s.pos += dp;
            s.lpos += t.l1 * u + t.l2 * v;
            s.gen += t.g1 * u + t.g2 * v;
            s.uv += t.t1 * u + t.t2 * v;
            at += float2(u, v);
        }
        if (words[off + 7u] != 0u) km_own(s, m, inst, prim_id, at, verts, tri_indices, tex_descs, tex_pixels);
#ifndef KM_APART
        if (i == 0u) {
            first = s;
        } else {
            KmPlace q;
            q.pos = s.pos; q.lpos = s.lpos; q.gen = s.gen; q.uv = s.uv;
            q.base = s.base; q.metal = s.metal; q.rough = s.rough; q.alpha = s.alpha; q.emit = s.emit;
            tn.at[i - 1u] = q;
        }
#else
        o.bump = 0.0f;
        km_run(words, off + words[off + (i == 0u ? 6u : 3u)], i == 0u ? words[off] : bc, s, o, tex_descs, tex_pixels);
        if (i > 0u) h[i - 1u] = o.bump;
#endif
    }
#ifndef KM_APART
    o.bump = 0.0f;
    km_run(words, off + words[off + 6u], words[off], first, o, tn, tex_descs, tex_pixels);
#endif
    n = o.normal;
    float nl = length(n);
    n = nl > 1e-6f ? n / nl : c.n;
    if (bc > 0u) {
        float3 rx = cross(dy, n), ry = cross(n, dx);
        float det = dot(dx, rx);
#ifndef KM_APART
        float3 grad = (tn.h[1] - tn.h[0]) * rx + (tn.h[2] - tn.h[0]) * ry;
#else
        float3 grad = (h[1] - h[0]) * rx + (h[2] - h[0]) * ry;
#endif
        float3 nn = 0.1f * abs(det) * n - (det < 0.0f ? -1.0f : 1.0f) * grad;
        float l = length(nn);
        if (l > 0.0f) n = nn / l;
    }
    if (bc > 0u) o.mask |= 8u;
    float2 look;
    float3 tint = km_tint(inst, prim_id, verts, tri_indices, look);
    if ((o.mask & 1u) != 0u) o.base *= tint;
    if ((o.mask & 32u) != 0u) o.emit = o.emit * tint + tint * look.y;
    return c.n;
}

#ifndef KM_HOOK
// The graph's channels into the surface (and `m`, for values read after this).
KM_FN void km_shade(thread Surface& sp, thread GpuMaterial& m, GpuInstance inst, uint inst_id, uint prim_id, float2 bary, float3 d,
                    float foot, float lod, device const GpuVertex* verts, device const uint* tri_indices, device const uint* words,
                    device const GpuTexDesc* tex_descs, device const uchar* tex_pixels) {
    KmOut o;
    o.mask = 0u; o.alpha = 1.0f; o.bump = 0.0f; o.translucent = 0.0f; o.emit_strength = 1.0f;
    o.base = sp.base_color; o.emit = sp.emission; o.spec_tint = sp.specular_color; o.metal = sp.metalness; o.rough = sp.roughness;
    o.coat = sp.coat_w; o.coat_rough = sp.coat_r; o.trans = sp.trans_w; o.ior = sp.ior;
    o.spec = sp.spec_w; o.aniso = m.det6.y; o.aniso_rot = m.det6.z;
    float3 n = sp.n;
    sp.coat_n = km_surface(m, inst, inst_id, prim_id, bary, d, foot, lod, 0.0f, 1.0f, o, n, verts, tri_indices, words, tex_descs, tex_pixels);
    sp.base_color = saturate(o.base);
    if ((m.det10.z & 1u) != 0u) sp.transl_col = sp.base_color; // kiln patch k82
    sp.metalness = saturate(o.metal);
    sp.roughness = clamp(o.rough, 0.015f, 1.0f);
    sp.emission = max(o.emit, float3(0.0f)) * ((o.mask & 32u) != 0u ? 1.0f - sp.transl_w : 1.0f); // the material's own is scaled
    sp.specular_color = max(o.spec_tint, float3(0.0f));
    sp.coat_w = saturate(o.coat);
    sp.coat_r = clamp(o.coat_rough, 0.01f, 1.0f);
    sp.trans_w = saturate(o.trans);
    sp.ior = clamp(o.ior, 1.0f, 4.0f);
    sp.spec_w = max(o.spec, 0.0f);
    m.det6.y = o.aniso;
    m.det6.z = o.aniso_rot;
    if ((o.mask & 8u) != 0u) sp.n = n;
}
#endif
#endif

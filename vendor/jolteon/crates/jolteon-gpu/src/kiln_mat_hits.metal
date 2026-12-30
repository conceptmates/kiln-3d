// kiln patch m03: material graphs in fast mode, in kernels small enough for a driver to compile in a second or two. They
// run right before kernel_realtime with its arguments (imp/kiln_mat.rs with_graphs); the layout is at KM_HOOK in shaders.metal:
//   kernel_kiln_mat_hits: the camera ray;  kernel_kiln_mat_surf: the graph at that hit;
// and in scenes that need it
//   kernel_kiln_mat_rays: the other rays graphs matter to;  kernel_kiln_mat_surf again: the graph at the refracted hit.
inline uint km_oct(float3 n) {
    float s = max(abs(n.x) + abs(n.y) + abs(n.z), 1e-20f);
    float x = n.x / s, y = n.y / s;
    if (n.z < 0.0f) {
        float ox = (1.0f - abs(y)) * (x >= 0.0f ? 1.0f : -1.0f);
        y = (1.0f - abs(x)) * (y >= 0.0f ? 1.0f : -1.0f);
        x = ox;
    }
    return (uint(int(rint(x * 32767.0f))) & 0xFFFFu) | (uint(int(rint(y * 32767.0f))) << 16u);
}

inline uint km_unorm(float v, float bits) { return uint(saturate(v) * bits + 0.5f); }

// The channels at a refracted hit in 16 bytes: it is seen through glass.
inline uint4 km_pack_small(float3 base, float rough, float metal, float spec, float ior, float coat, float3 emission, float3 n) {
    float m = max(max(emission.x, emission.y), emission.z);
    float e = clamp(floor(log2(max(m, 1e-30f))) + 1.0f, -127.0f, 127.0f);
    float3 em = emission * exp2(8.0f - e), b = sqrt(saturate(base));
    return uint4(km_unorm(b.x, 2047.0f) | (km_unorm(b.y, 2047.0f) << 11u) | (km_unorm(b.z, 1023.0f) << 22u),
                 min(uint(em.x), 255u) | (min(uint(em.y), 255u) << 8u) | (min(uint(em.z), 255u) << 16u) | (uint(e + 128.0f) << 24u),
                 km_oct(n),
                 max(km_unorm(rough, 255.0f), 1u) | (km_unorm(metal, 63.0f) << 8u) | (km_unorm(spec * 0.5f, 63.0f) << 14u)
                     | (km_unorm((ior - 1.0f) / 3.0f, 255.0f) << 20u) | (km_unorm(coat, 15.0f) << 28u));
}

// The camera ray exactly as kernel_realtime traces it.
kernel void kernel_kiln_mat_hits(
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
    device const GpuFrameParams* fp_ptr [[buffer(11)]],
    device GpuPixelOut* out_buf [[buffer(12)]],
    device float4* history_hdr [[buffer(13)]],
    device float2* mv_buf [[buffer(14)]],
    device const uint4* shader_ops [[buffer(15)]],
    device half4* shadow_vis_out [[buffer(16)]],
    device half4* direct_unocc_out [[buffer(17)]],
    device const float4* kiln_ssr [[buffer(18)]],
    device uint4* km_aux [[buffer(19)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuFrameParams fp = *fp_ptr;
    uint w = fp.dims_spp_bounces.x, h = fp.dims_spp_bounces.y;
    if (gid.x < w && gid.y < h) {
        uint idx = gid.y * w + gid.x;
        float prim_bxi = ((fp.opts.x & 8u) != 0u) ? (((fp.opts.x & 64u) != 0u) ? 2.5f : 1.995f) : -1.0f;
        float cone = km_cone(fp, ((fp.opts.x & 16u) != 0u && fp.opts.z != 1u) ? 2.0f * fp.cam_up_hh.w / float(h) : 0.0f);
        float3 o;
        float3 d = kiln_primary_ray(gid, fp, float2(0.5f, 0.5f), tex_pixels, o);
        HitInfo hit;
        if (all(d == 0.0f) || !hw_closest(accel, (fp.opts.x & 2u) != 0u, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, d, fp.cam_pos_near.w, fp.cam_fwd_far.w, hit, false, MASK_ALL_VISIBLE, prim_bxi, cone, true))
            hit.inst_id = INVALID_PRIM;
        out_buf[idx].beauty_alpha = float4(hit.t, hit.u, hit.v, as_type<float>(hit.prim_id));
        out_buf[idx].albedo_rough = float4(as_type<float>(hit.inst_id), 0.0f, 0.0f, 0.0f);
        if ((env_hdr->_pad.w & 6u) != 0u) km_aux[idx * 4u + 1u] = uint4(0u);
    }
}

// The graph at the camera hit, or at the refracted hit when kernel_kiln_mat_rays left one. No rays, no lights.
kernel void kernel_kiln_mat_surf(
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
    device const GpuFrameParams* fp_ptr [[buffer(11)]],
    device GpuPixelOut* out_buf [[buffer(12)]],
    device float4* history_hdr [[buffer(13)]],
    device float2* mv_buf [[buffer(14)]],
    device const uint4* shader_ops [[buffer(15)]],
    device half4* shadow_vis_out [[buffer(16)]],
    device half4* direct_unocc_out [[buffer(17)]],
    device const float4* kiln_ssr [[buffer(18)]],
    device uint4* km_aux [[buffer(19)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuFrameParams fp = *fp_ptr;
    uint w = fp.dims_spp_bounces.x, h = fp.dims_spp_bounces.y;
    if (gid.x < w && gid.y < h) {
        uint idx = gid.y * w + gid.x;
        uint parts = env_hdr->_pad.w;
        GpuPixelOut r = out_buf[idx];
        HitInfo hit = km_hit(r);
        float3 o;
        float3 d = kiln_primary_ray(gid, fp, float2(0.5f, 0.5f), tex_pixels, o);
        uint4 a1 = ((parts & 6u) != 0u) ? km_aux[idx * 4u + 1u] : uint4(0u);
        bool second = (a1.y & 32u) != 0u, thru = (a1.y & 16u) != 0u;
        if (thru) {
            uint4 a2 = km_aux[idx * 4u + 2u], a3 = km_aux[idx * 4u + 3u];
            hit.t = as_type<float>(a2.x); hit.u = as_type<float>(a2.y); hit.v = as_type<float>(a2.z);
            hit.prim_id = a2.w; hit.inst_id = a1.w;
            d = float3(as_type<float>(a3.x), as_type<float>(a3.y), as_type<float>(a3.z));
        }
        if (hit.inst_id != INVALID_PRIM && (thru || !second)) {
            GpuInstance inst = instances[hit.inst_id];
            GpuMaterial m = mats[resolve_mat_idx(inst, hit.prim_id, tri_mats)];
            uint4 small = uint4(0u);
            if ((m.shader_range.y & 0x80000000u) != 0u) {
                float cone = ((fp.opts.x & 16u) != 0u && fp.opts.z != 1u && !thru) ? 2.0f * fp.cam_up_hh.w / float(h) : 0.0f;
                float wide = km_cone(fp, cone);
                KmOut k;
                k.mask = 0u; k.alpha = 1.0f; k.bump = 0.0f; k.translucent = 0.0f; k.emit_strength = 1.0f;
                float2 look;
                float3 tint = km_tint(inst, hit.prim_id, verts, tri_indices, look);
                k.base = m.base_color_metal.xyz * tint; k.metal = m.base_color_metal.w; k.rough = m.spec_rough_ior_w.x; k.ior = m.spec_rough_ior_w.y;
                k.spec = m.spec_rough_ior_w.z; k.coat = m.spec_rough_ior_w.w; k.coat_rough = m.emit_coat_fuzz_r.w; k.trans = m.trans_col_w.w;
                k.emit = m.emit_coat_fuzz_r.xyz * tint + tint * look.y; k.spec_tint = m.specular_color.xyz; k.aniso = 0.0f; k.aniso_rot = 0.0f;
                float3 n = float3(0.0f);
                km_surface(m, inst, hit.inst_id, hit.prim_id, float2(hit.u, hit.v), d, wide <= -2.0f ? -2.0f - wide : hit.t * abs(wide), -64.0f, hit.t * cone, float(max(fp.dims_spp_bounces.z, 1u)), k, n, verts, tri_indices, tri_mats, tex_descs, tex_pixels);
                float3 em = clamp(k.emit, 0.0f, 65000.0f), st = clamp(k.spec_tint, 0.0f, 65000.0f);
                k.base = saturate(k.base); k.metal = saturate(k.metal); k.rough = clamp(k.rough, 0.015f, 1.0f); k.coat = saturate(k.coat);
                k.ior = clamp(k.ior, 1.0f, 4.0f); k.spec = clamp(k.spec, 0.0f, 65000.0f);
                small = km_pack_small(k.base, k.rough, k.metal, k.spec, k.ior, k.coat, em, n);
                r.albedo_rough = float4(as_type<float>(hit.inst_id), as_type<float>(km_half2(k.base.x, k.base.y)),
                                        as_type<float>(km_half2(k.base.z, k.rough)), as_type<float>(km_half2(em.x, em.y)));
                r.normal_depth = float4(as_type<float>(km_half2(em.z, k.metal)), as_type<float>(km_half2(st.x, st.y)),
                                        as_type<float>(km_half2(st.z, k.spec)), as_type<float>(km_half2(k.coat, clamp(k.coat_rough, 0.01f, 1.0f))));
                r.meta = float4(as_type<float>(km_half2(saturate(k.trans), k.ior)), as_type<float>(km_half2(clamp(k.aniso, -1.0f, 1.0f), clamp(k.aniso_rot, -1000.0f, 1000.0f))),
                                as_type<float>(km_oct(n)), as_type<float>(k.mask));
                if (!thru) out_buf[idx] = r;
            }
            if (thru) km_aux[idx * 4u + 3u] = small;
        }
    }
}

// From the camera hit: the refracted ray (k49), past refractive surfaces to the first opaque one; with KM_ALPHA also the
// light, ambient occlusion and reflection rays, for graphs that cut holes: kernel_realtime's directions, one bit each.
// Fog (vol_raymarch_single_scatter) is not among them: there such a material casts the shadow of its constant alpha.
kernel void kernel_kiln_mat_rays(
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
    device const GpuFrameParams* fp_ptr [[buffer(11)]],
    device GpuPixelOut* out_buf [[buffer(12)]],
    device float4* history_hdr [[buffer(13)]],
    device float2* mv_buf [[buffer(14)]],
    device const uint4* shader_ops [[buffer(15)]],
    device half4* shadow_vis_out [[buffer(16)]],
    device half4* direct_unocc_out [[buffer(17)]],
    device const float4* kiln_ssr [[buffer(18)]],
    device uint4* km_aux [[buffer(19)]],
    uint2 gid [[thread_position_in_grid]]
) {
    GpuFrameParams fp = *fp_ptr;
    uint w = fp.dims_spp_bounces.x, h = fp.dims_spp_bounces.y;
    if (gid.x >= w || gid.y >= h) return;
    uint idx = gid.y * w + gid.x;
    HitInfo prim = km_hit(out_buf[idx]);
    if (prim.inst_id == INVALID_PRIM) return;
    bool has_mask = (fp.opts.x & 2u) != 0u;
    float prim_bxi = ((fp.opts.x & 8u) != 0u) ? (((fp.opts.x & 64u) != 0u) ? 2.5f : 1.995f) : -1.0f;
    float3 o;
    float3 d = kiln_primary_ray(gid, fp, float2(0.5f, 0.5f), tex_pixels, o);
    float3 wo = normalize(-d);
    GpuMaterial m = mats[resolve_mat_idx(instances[prim.inst_id], prim.prim_id, tri_mats)];
    Surface sp = resolve_surface(prim, o, d, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, shader_ops, 0u, 0.0f);
    if ((m.shader_range.y & 0x80000000u) != 0u) km_apply(sp, m, out_buf[idx], wo);
    uint4 aux1 = uint4(0u);
    uint fl = 32u; // the camera hit's graph is done
#ifdef KM_ALPHA
    uint aux0[4];
    aux0[0] = 0u; aux0[1] = 0u; aux0[2] = 0u; aux0[3] = 0u;
    float3 sh_o = sp.pos + sp.geom_n * 2e-4f;
    bool solid = sp.transl_w > 0.0f && (instances[prim.inst_id].meta.y & 1024u) != 0u; // kiln patch k82
    float frame_f = float(fp.flags_seed.w & 31u);
    float ign = fract(52.9829189f * fract(0.06711056f * float(gid.x) + 0.00583715f * float(gid.y) + 0.137f * frame_f));
    float ign2 = fract(52.9829189f * fract(0.06711056f * float(gid.x + 17u) + 0.00583715f * float(gid.y + 31u) + 0.293f * frame_f));
    uint rng = (gid.x * 1973u ^ gid.y * 9277u ^ (fp.flags_seed.w * 26699u + fp.flags_seed.z * 911u)) | 1u;
    uint n_lights = fp.flags_seed.y;
    uint sh_spp = clamp(uint(fp.aperture_scale.y + 0.5f), 1u, 16u);
    float px_per_m = float(h) / max(2.0f * prim.t * fp.cam_up_hh.w, 1e-4f);
    float penumbra_px = 0.0f;
    uint loop_n = ((sp.material_flags & 256u) != 0u) ? 0u : ((n_lights <= 16u) ? n_lights : 4u);
    for (uint ti = 0u; ti < loop_n; ++ti) {
        uint li = (n_lights <= 16u) ? ti : pick_light_cdf(lights, n_lights, rng_f32(rng));
        GpuLight l = lights[li];
        int lkind = int(l.pos_kind.w + 0.5f);
        float soft_r = light_soft_radius(l);
        uint l_taps = (soft_r > 1e-4f) ? sh_spp : 1u;
        bool measure = (soft_r > 1e-4f) && (n_lights <= 4u || ti < 2u);
        bool edge = (fp.opts.x & 1024u) != 0u && lkind >= 1 && lkind <= 4;
        for (uint tap = 0u; tap < l_taps && ti * sh_spp + tap < 128u; ++tap) {
            float3 wi, lrad;
            float ldist, lpdf;
            bool is_d;
            float2 u = vogel_light_uv(lkind, tap, l_taps, fract(ign + float(ti) * 0.61803399f), fract(ign2 + float(ti) * 0.32471796f));
            if (!sample_gpu_light(l, sp.light_sets, sp.pos, u, wi, ldist, lrad, lpdf, is_d, tex_descs, tex_pixels)) continue;
            // kiln patch k82: light from the far side of a translucent surface, shadowed at the far wall of a closed shape
            bool behind = sp.transl_w > 0.0f && dot(sp.n, wi) < 0.0f;
            if (!(abs(dot(sp.n, wi)) > 1e-4f) || (dot(sp.n, wi) < 0.0f && !behind)) continue;
            float3 sh_p = behind ? (sp.pos - sp.geom_n * 2e-4f) : sh_o + sp.geom_n * kiln_lift(sp, wi);
            // one trace site for both kinds: kiln_light_blocked passes blockers seen edge-on from the light's centre
            HitInfo b;
            float t = 1e-4f;
            bool occ = false;
            bool wall = behind && solid;
            for (uint k = 0u; k < 5u; ++k) {
                occ = hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_p, wi, t, ldist - 1e-4f, b, true, MASK_ALL_BOUNCE);
                if (wall) {
                    wall = false;
                    if (occ && b.inst_id == prim.inst_id) {
                        sh_p += wi * (b.t + 2e-4f);
                        ldist -= b.t + 2e-4f;
                        continue;
                    }
                }
                if (!occ || !edge || !kiln_edge_on(b, sh_p + wi * b.t, l.pos_kind.xyz, verts, tri_indices, instances)) break;
                t = kiln_beyond(sh_p, b.t);
                if (t >= ldist - 1e-4f) { occ = false; break; }
            }
            if (!occ) continue;
            uint slot = ti * sh_spp + tap;
            aux0[slot >> 5u] |= 1u << (slot & 31u);
            if (measure) {
                float r_world = (lkind == 0) ? (b.t * soft_r) : ((b.t / max(ldist - b.t, 1e-3f)) * soft_r);
                penumbra_px = max(penumbra_px, clamp(r_world * px_per_m, 0.0f, 10.0f));
            } else if (soft_r > 1e-4f) {
                penumbra_px = max(penumbra_px, clamp(soft_r * 0.25f * px_per_m, 0.0f, 4.0f));
            }
        }
    }
    float3 t_b, b_b;
    make_onb(sp.n, t_b, b_b);
    float ao_dist = (fp.aperture_scale.z > 0.0f) ? fp.aperture_scale.z : 1.8f;
    float ao_min = (fp.aperture_scale.z > 0.0f) ? fp.aperture_scale.w : 0.32f;
    float m2 = sp.roughness * sp.roughness;
    float sm = 1.0f - m2;
    // rays 0 and 1: ambient occlusion; ray 2: k39's traced reflection
    for (uint a = (ao_min < 1.0f) ? 0u : 2u; a < 3u; ++a) {
        float3 rd;
        if (a < 2u) {
            float r1 = clamp((float(a) + 0.5f) * 0.45f, 0.05f, 0.92f);
            float sr = sqrt(r1);
            float phi = (ign + float(a) * 0.5f) * TAU;
            rd = normalize(t_b * (sr * cos(phi)) + b_b * (sr * sin(phi)) + sp.n * sqrt(max(1.0f - r1, 0.0f)));
        } else {
            if ((fp.opts.x & 768u) != 768u || fp.opts.z != 0u || sp.roughness * 5.0f - 2.5f >= 1.0f) break;
            float3 wo_l = float3(dot(wo, t_b), dot(wo, b_b), max(dot(wo, sp.n), 1e-4f));
            float2 u_px = float2(fract(52.9829189f * fract(0.06711056f * float(gid.x) + 0.00583715f * float(gid.y))),
                                 fract(52.9829189f * fract(0.06711056f * float(gid.x + 59u) + 0.00583715f * float(gid.y + 83u))));
            float3 m_l = kiln_ggx_vndf(wo_l, max(m2, 1e-4f), fract(u_px + frame_f * float2(0.7548777f, 0.5698403f)));
            rd = reflect(-wo, normalize(t_b * m_l.x + b_b * m_l.y + sp.n * m_l.z));
            if (dot(rd, sp.n) <= 1e-4f) rd = normalize(mix(sp.n, reflect(-wo, sp.n), sm * (sqrt(sm) + m2)));
            if (!(dot(rd, sp.geom_n) > 0.0f)) break;
        }
        HitInfo b;
        if (hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, sh_o, rd, 1e-4f, a < 2u ? ao_dist : fp.cam_fwd_far.w, b, a < 2u, a < 2u ? MASK_ALL_BOUNCE : MASK_ALL_VISIBLE, a < 2u ? -1.0f : prim_bxi, 0.0f)) {
            fl |= 2u << a;
            if (a == 2u) aux1.z = as_type<uint>(b.t);
        }
    }
    aux1.x = as_type<uint>(penumbra_px);
    km_aux[idx * 4u] = uint4(aux0[0], aux0[1], aux0[2], aux0[3]);
#endif
    if ((fp.opts.x & 4096u) != 0u && sp.trans_w > 1e-3f && sp.front && sp.dispersion <= 0.0f && (sp.material_flags & 256u) == 0u) {
        float t0 = kiln_through(prim, sp.pos, verts, tri_indices, instances);
        KilnRefract rt = kiln_refract(sp, wo, KILN_ALSO(water, sp.water) ? 0.0f : kiln_hit_thickness(instances[prim.inst_id], prim.prim_id, m.specular_color.w, tri_mats, instances), t0); // k221
        o = rt.o;
        d = kiln_refract_ray(rt, gid, float(fp.flags_seed.w & 31u));
        for (uint layer = 0u; layer < 5u; ++layer) { // k212, as in kernel_realtime
            HitInfo th;
            if (!hw_closest(accel, has_mask, verts, tri_indices, tri_mats, instances, mats, tex_descs, tex_pixels, o, d, t0, fp.cam_fwd_far.w, th, false, MASK_ALL_VISIBLE, prim_bxi, 0.0f)) break;
            // kiln patch k188: glass by a graph has no transmission among its constants. Is it glass all over (LOBE_ALL_GLASS = 1 << 22), the ray
            // goes on through its own far walls as through those of any glass. If only a part of it is, it goes on through a far wall right where it
            // starts (`kiln_refract`: a ball, a bottle at the height of the camera, a pane seen nearly head-on) and ends at any other.
            // All of this is read behind the call above: two values more kept over it left 54 to 62 blocks of 8 x 4 pixels wrong (see `KILN_CALL`).
            uint own_mat = resolve_mat_idx(instances[prim.inst_id], prim.prim_id, tri_mats), th_mat = resolve_mat_idx(instances[th.inst_id], th.prim_id, tri_mats);
            bool own = th.inst_id == prim.inst_id && th_mat == own_mat &&
                       ((as_type<uint>(mats[own_mat].tex_ids_b.w) & 4194304u) != 0u || (layer == 0u && th.t < 24.0f * t0));
            if (mats[th_mat].trans_col_w.w <= 1e-3f && !own) {
                fl |= 17u;
                aux1.w = th.inst_id;
                km_aux[idx * 4u + 2u] = uint4(as_type<uint>(th.t), as_type<uint>(th.u), as_type<uint>(th.v), th.prim_id);
                km_aux[idx * 4u + 3u] = uint4(as_type<uint>(d.x), as_type<uint>(d.y), as_type<uint>(d.z), 0u);
                break;
            }
            t0 = kiln_beyond(o, th.t);
        }
    }
    aux1.y = fl;
    km_aux[idx * 4u + 1u] = aux1;
}

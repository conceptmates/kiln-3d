// kiln-phase0 patch: glTF single-sided materials (LOBE_CULL_BACK = 1 << 16) drop back-facing hits on
// camera and bounce rays, so inverted-hull outlines work. Shadow rays keep both faces (Blender default).
bool tri_culled_backface(uint inst_id, uint prim_id, float3 obj_dir,
                         StructuredBuffer<GpuVertex> verts, StructuredBuffer<uint> tri_indices,
                         StructuredBuffer<uint> tri_mats, StructuredBuffer<GpuInstance> instances,
                         StructuredBuffer<GpuMaterial> mats) {
    GpuInstance inst = instances[inst_id];
    if ((inst.meta.y & 4u) == 0u) return false;
    uint mat_idx = resolve_mat_idx(inst, prim_id, tri_mats);
    uint flags = asuint(mats[mat_idx].tex_ids_b.w);
    if ((flags & 65536u) == 0u) return false;
    uint vert_off = asuint(inst.nrm_r0.w);
    uint tri_off = asuint(inst.nrm_r1.w);
    uint idx_base = (tri_off + prim_id) * 3u;
    float3 p0 = verts[vert_off + tri_indices[idx_base]].pos_u.xyz;
    float3 p1 = verts[vert_off + tri_indices[idx_base + 1u]].pos_u.xyz;
    float3 p2 = verts[vert_off + tri_indices[idx_base + 2u]].pos_u.xyz;
    return dot(cross(p1 - p0, p2 - p0), obj_dir) > 0.0f;
}

// kiln patch k42: shadow rays skip unlit candidates (`tri_unlit`, translated from shaders.metal).
// 2-level BLAS/TLAS instanced traversal with hardware visibility masks and per-instance opacity flags.
bool hw_closest(RaytracingAccelerationStructure accel, bool has_alpha_mask,
                StructuredBuffer<GpuVertex> verts, StructuredBuffer<uint> tri_indices,
                StructuredBuffer<uint> tri_mats, StructuredBuffer<GpuInstance> instances,
                StructuredBuffer<GpuMaterial> mats,
                StructuredBuffer<GpuTexDesc> descs, StructuredBuffer<uint8_t> pixels,
                float3 origin, float3 direction, float t_min, float t_max,
                out HitInfo best, bool shadow_ray = false, uint ray_mask = MASK_ALL_VISIBLE,
                float blend_xi = -1.0f, float cone_spread = 0.0f, bool camera_ray = false) {
    RayDesc ray = {origin, t_min, direction, t_max};
    RayQuery<RAY_FLAG_NONE> query;
    uint mask = shadow_ray ? (ray_mask & MASK_ALL_SHADOW) : ray_mask;
    uint flags = has_alpha_mask ? RAY_FLAG_NONE : RAY_FLAG_FORCE_OPAQUE;
    query.TraceRayInline(accel, flags, mask, ray);
    while (query.Proceed()) {
        if (!shadow_ray && tri_culled_backface(query.CandidateInstanceIndex(), query.CandidatePrimitiveIndex(),
                                               query.CandidateObjectRayDirection(),
                                               verts, tri_indices, tri_mats, instances, mats)) {
            continue;
        }
        if (shadow_ray && tri_unlit(query.CandidateInstanceIndex(), query.CandidatePrimitiveIndex(), tri_mats, instances, mats)) {
            continue;
        }
        // kiln patch k61: outline ink is camera-only (`tri_ink`, shaders.metal).
        if (!shadow_ray && !camera_ray && tri_ink(query.CandidateInstanceIndex(), query.CandidatePrimitiveIndex(), tri_mats, instances, mats)) {
            continue;
        }
        // kiln patch k15: alpha at the pixel footprint's mip level (cone_spread = pixel angle; 0 = mip 0).
        if (tri_passes_alpha_mask(query.CandidateInstanceIndex(), query.CandidatePrimitiveIndex(),
                                  query.CandidateTriangleBarycentrics(),
                                  verts, tri_indices, tri_mats, instances, mats, descs, pixels, blend_xi,
                                  query.CandidateTriangleRayT() * cone_spread, direction,
                                  camera_ray ? -1.0f : query.CandidateTriangleRayT())) {
            query.CommitNonOpaqueTriangleHit();
        }
    }
    best = {};
    best.inst_id = INVALID_PRIM;
    best.prim_id = INVALID_PRIM;
    if (query.CommittedStatus() != COMMITTED_TRIANGLE_HIT) return false;
    best.t = query.CommittedRayT();
    best.inst_id = query.CommittedInstanceIndex();
    best.prim_id = query.CommittedPrimitiveIndex();
    float2 bary = query.CommittedTriangleBarycentrics();
    best.u = bary.x;
    best.v = bary.y;
    return true;
}

bool hw_occluded(RaytracingAccelerationStructure accel, bool has_alpha_mask,
                 StructuredBuffer<GpuVertex> verts, StructuredBuffer<uint> tri_indices,
                 StructuredBuffer<uint> tri_mats, StructuredBuffer<GpuInstance> instances,
                 StructuredBuffer<GpuMaterial> mats,
                 StructuredBuffer<GpuTexDesc> descs, StructuredBuffer<uint8_t> pixels,
                 float3 origin, float3 direction, float t_min, float t_max,
                 uint ray_mask = MASK_ALL_SHADOW, float blend_xi = -1.0f) {
    RayDesc ray = {origin, t_min, direction, t_max};
    if (!has_alpha_mask) {
        RayQuery<RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH | RAY_FLAG_FORCE_OPAQUE> query;
        query.TraceRayInline(accel, RAY_FLAG_FORCE_OPAQUE, ray_mask, ray);
        query.Proceed();
        return query.CommittedStatus() == COMMITTED_TRIANGLE_HIT;
    }
    // Two-stage mask-aware reject: solid blockers terminate on first hit without touching alpha-masked instances.
    uint solid_mask = ray_mask & (MASK_OPAQUE_SHADOW | MASK_TRANS_SHADOW | MASK_FLAG_SHADOW);
    if (solid_mask != 0u) {
        RayQuery<RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH | RAY_FLAG_FORCE_OPAQUE> q_solid;
        q_solid.TraceRayInline(accel, RAY_FLAG_FORCE_OPAQUE, solid_mask, ray);
        q_solid.Proceed();
        if (q_solid.CommittedStatus() == COMMITTED_TRIANGLE_HIT) return true;
    }
    uint alpha_mask = ray_mask & MASK_ALPHA_SHADOW;
    if (alpha_mask == 0u) return false;
    RayQuery<RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH> query;
    query.TraceRayInline(accel, RAY_FLAG_NONE, alpha_mask, ray);
    while (query.Proceed()) {
        if (tri_unlit(query.CandidateInstanceIndex(), query.CandidatePrimitiveIndex(), tri_mats, instances, mats)) {
            continue;
        }
        if (tri_passes_alpha_mask(query.CandidateInstanceIndex(), query.CandidatePrimitiveIndex(),
                                  query.CandidateTriangleBarycentrics(),
                                  verts, tri_indices, tri_mats, instances, mats, descs, pixels, blend_xi, 0.0f, KM_DIR(direction),
                                  query.CandidateTriangleRayT())) {
            query.CommitNonOpaqueTriangleHit();
            break;
        }
    }
    return query.CommittedStatus() == COMMITTED_TRIANGLE_HIT;
}

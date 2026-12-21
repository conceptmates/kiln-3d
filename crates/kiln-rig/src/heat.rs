// SPDX-License-Identifier: GPL-2.0-or-later
// Ported from Blender's editors/armature (meshlaplacian.cc: heat_bone_weighting and the Laplacian
// system; armature_skinning.cc: add_verts_to_dgroups) and blenkernel (mesh_tessellate.cc: quad
// split; blenlib polyfill_2d.cc: n-gon ear clipping, itself based on LibGDX, Apache-2.0),
// Copyright Blender Authors, GPL-2.0-or-later. The method is Baran & Popović, "Automatic
// Rigging and Animation of 3D Characters", SIGGRAPH 2007. Kiln as a whole is GPL-3.0-or-later.

//! Automatic weights: Blender's bone heat ("With Automatic Weights").
//!
//! Each deform bone is a heat source along its segment. A vertex is attached to the nearest bones
//! it can see (no back-facing triangle in between), and the heat equilibrium
//! `(Δ + H) w = H p` over the mesh's cotangent Laplacian spreads those weights. Same distances,
//! visibility test, Laplacian, weight limit and quad split as Blender; the sparse system is solved
//! with preconditioned conjugate gradients in f64 (Blender: Eigen least squares).
//!
//! Gaps: B-bone segments (one segment per bone here), subdivision limit positions (pass them in
//! `verts` yourself), X-mirror, selection masks.

use crate::bmath::*;
use crate::deform::Weights;
use crate::rig::Armature;
use crate::{Error, Result};
use std::collections::HashMap;

const C_WEIGHT: f32 = 1.0;
const WEIGHT_LIMIT_START: f32 = 0.05;
const WEIGHT_LIMIT_END: f32 = 0.025;
const DISTANCE_EPSILON: f32 = 1e-4;

/// Triangles of polygons the way Blender tessellates them (`corner_tris_calc`): triangles as
/// they are, quads split along 0-2 unless that diagonal folds (`is_quad_flip_v3_first_third_fast`,
/// then 1-3), larger polygons by Blender's ear clipping (`BLI_polyfill_calc`) in the plane of
/// their Newell normal.
pub fn triangulate(verts: &[V3], polys: &[Vec<u32>]) -> Vec<[u32; 3]> {
    let mut out = Vec::new();
    for p in polys {
        match p.len() {
            0..=2 => {}
            3 => out.push([p[0], p[1], p[2]]),
            4 => {
                let v = |i: usize| verts[p[i] as usize];
                let d12 = sub(v(1), v(0));
                let d13 = sub(v(2), v(0));
                let d14 = sub(v(3), v(0));
                let flip = dot(cross(d12, d13), cross(d14, d13)) > 0.0;
                if flip {
                    out.push([p[0], p[1], p[3]]);
                    out.push([p[1], p[2], p[3]]);
                } else {
                    out.push([p[0], p[1], p[2]]);
                    out.push([p[0], p[2], p[3]]);
                }
            }
            n => {
                // Newell normal, flipped (mesh_calc_tessellation_for_face_impl).
                let mut nor = [0.0f32; 3];
                let mut prev = verts[p[n - 1] as usize];
                for &i in p.iter() {
                    let cur = verts[i as usize];
                    nor[0] += (prev[1] - cur[1]) * (prev[2] + cur[2]);
                    nor[1] += (prev[2] - cur[2]) * (prev[0] + cur[0]);
                    nor[2] += (prev[0] - cur[0]) * (prev[1] + cur[1]);
                    prev = cur;
                }
                let (mut nor, l) = normalize(nor);
                if l == 0.0 {
                    nor = [0.0, 0.0, 1.0];
                }
                let (n1, n2) = ortho_basis(scale(nor, -1.0));
                let co: Vec<[f32; 2]> = p
                    .iter()
                    .map(|&i| {
                        let v = verts[i as usize];
                        [dot(n1, v), dot(n2, v)]
                    })
                    .collect();
                for t in polyfill(&co) {
                    out.push(t.map(|k| p[k]));
                }
            }
        }
    }
    out
}

/// `ortho_basis_v3v3_v3`.
fn ortho_basis(n: V3) -> (V3, V3) {
    let f = n[0] * n[0] + n[1] * n[1];
    if f > f32::EPSILON {
        let d = 1.0 / f.sqrt();
        let n1 = [n[1] * d, -n[0] * d, 0.0];
        let n2 = [-n[2] * n1[1], n[2] * n1[0], n[0] * n1[1] - n[1] * n1[0]];
        (n1, n2)
    } else {
        let n1 = [if n[2] < 0.0 { -1.0 } else { 1.0 }, 0.0, 0.0];
        (n1, [0.0, 1.0, 0.0])
    }
}

const CONCAVE: i8 = -1;
const TANGENTIAL: i8 = 0;
const CONVEX: i8 = 1;

/// `span_tri_v2_sign`.
fn tri_sign(v1: [f32; 2], v2: [f32; 2], v3: [f32; 2]) -> i8 {
    // area_tri_signed_v2_alt_2x(v3, v2, v1)
    let d2 = [v2[0] - v3[0], v2[1] - v3[1]];
    let d3 = [v1[0] - v3[0], v1[1] - v3[1]];
    let a = d2[0] * d3[1] - d3[0] * d2[1];
    if a > 0.0 {
        CONVEX
    } else if a == 0.0 {
        TANGENTIAL
    } else {
        CONCAVE
    }
}

/// `BLI_polyfill_calc` with `coords_sign = 1` (USE_CLIP_EVEN, USE_CLIP_SWEEP, USE_CONVEX_SKIP;
/// the k-d tree is replaced by a scan of the same points). Triangles index `co`.
fn polyfill(co: &[[f32; 2]]) -> Vec<[usize; 3]> {
    let n = co.len();
    let mut next: Vec<usize> = (0..n).map(|i| (i + 1) % n).collect();
    let mut prev: Vec<usize> = (0..n).map(|i| (i + n - 1) % n).collect();
    let mut alive = vec![true; n];
    let mut head = 0usize;
    let mut count = n;
    let mut sign = vec![0i8; n];
    let mut concave = 0usize;
    for i in 0..n {
        sign[i] = tri_sign(co[prev[i]], co[i], co[next[i]]);
        if sign[i] != CONVEX {
            concave += 1;
        }
    }
    let mut tris = Vec::with_capacity(n.saturating_sub(2));
    let ear_check = |tip: usize,
                     accept: i8,
                     sign: &[i8],
                     next: &[usize],
                     prev: &[usize],
                     alive: &[bool],
                     concave: usize|
     -> bool {
        if concave == 0 {
            return true;
        }
        if sign[tip] != accept {
            return false;
        }
        let (a, b, c) = (tip, next[tip], prev[tip]);
        let (ta, tb, tc) = (co[a], co[b], co[c]);
        for k in 0..n {
            if !alive[k] || sign[k] == CONVEX || k == a || k == b || k == c {
                continue;
            }
            let v = co[k];
            if tri_sign(ta, tb, v) != CONCAVE
                && tri_sign(tb, tc, v) != CONCAVE
                && tri_sign(tc, ta, v) != CONCAVE
            {
                return false;
            }
        }
        true
    };
    let mut ear_init = head;
    let mut reverse = false;
    while count > 3 {
        // pf_ear_tip_find
        let mut found = None;
        'pass: for accept in [CONVEX, TANGENTIAL] {
            let mut e = ear_init;
            for _ in 0..count {
                if ear_check(e, accept, &sign, &next, &prev, &alive, concave) {
                    found = Some(e);
                    break 'pass;
                }
                e = if reverse { prev[e] } else { next[e] };
            }
        }
        let ear = found.unwrap_or_else(|| {
            let mut e = ear_init;
            for _ in 0..count {
                if sign[e] != CONCAVE {
                    return e;
                }
                e = next[e];
            }
            e
        });
        if sign[ear] != CONVEX {
            concave -= 1;
        }
        let (pp, nn) = (prev[ear], next[ear]);
        // pf_ear_tip_cut
        tris.push([pp, ear, nn]);
        next[pp] = nn;
        prev[nn] = pp;
        alive[ear] = false;
        if head == ear {
            head = nn;
        }
        count -= 1;
        for v in [pp, nn] {
            if sign[v] != CONVEX {
                sign[v] = tri_sign(co[prev[v]], co[v], co[next[v]]);
                if sign[v] == CONVEX {
                    concave -= 1;
                }
            }
        }
        ear_init = if reverse { prev[pp] } else { next[nn] };
        if sign[ear_init] != CONVEX {
            ear_init = if reverse {
                prev[ear_init]
            } else {
                next[ear_init]
            };
            reverse = !reverse;
        }
    }
    if count == 3 {
        let a = head;
        let b = next[a];
        tris.push([a, b, next[b]]);
    }
    tris
}

/// `normalize_v3` (Blender): unit vector and length; zero below 1e-35.
fn nrm(a: V3) -> (V3, f32) {
    normalize(a)
}

/// `angle_normalized_v3v3` on normalised inputs (`angle_v3v3`).
fn angle_v3v3(a: V3, b: V3) -> f32 {
    let (a, _) = nrm(a);
    let (b, _) = nrm(b);
    if dot(a, b) >= 0.0 {
        2.0 * (len(sub(a, b)) / 2.0).clamp(-1.0, 1.0).asin()
    } else {
        std::f32::consts::PI - 2.0 * (len(add(a, b)) / 2.0).clamp(-1.0, 1.0).asin()
    }
}

/// `angle_v3v3v3`: the angle at `b`.
fn angle3(a: V3, b: V3, c: V3) -> f32 {
    angle_v3v3(sub(a, b), sub(c, b))
}

/// `cotangent_tri_weight_v3`: cotangent of the angle at `v1`.
fn cot(v1: V3, v2: V3, v3: V3) -> f32 {
    let a = sub(v2, v1);
    let b = sub(v3, v1);
    let c = len(cross(a, b));
    if c > f32::EPSILON {
        dot(a, b) / c
    } else {
        0.0
    }
}

/// `cross_tri_v3` / `normal_tri_v3` / `area_tri_v3`.
fn cross_tri(v1: V3, v2: V3, v3: V3) -> V3 {
    cross(sub(v1, v2), sub(v2, v3))
}

/// `closest_to_line_segment_v3`.
fn closest_on_segment(p: V3, l1: V3, l2: V3) -> V3 {
    if l1 == l2 {
        return l1;
    }
    let u = sub(l2, l1);
    let h = sub(p, l1);
    let lambda = dot(u, h) / dot(u, u);
    if lambda <= 0.0 {
        l1
    } else if lambda >= 1.0 {
        l2
    } else {
        add(l1, scale(u, lambda))
    }
}

/// `isect_ray_tri_watertight_v3_precalc`: shear constants for a ray direction.
#[derive(Clone, Copy)]
struct RayPre {
    k: [usize; 3],
    s: V3,
}

fn ray_pre(d: V3) -> RayPre {
    let (xn, yn, zn) = (d[0].abs(), d[1].abs(), d[2].abs());
    let kz = if xn > yn {
        if xn > zn {
            0
        } else {
            2
        }
    } else if yn > zn {
        1
    } else {
        2
    };
    let mut kx = if kz != 2 { kz + 1 } else { 0 };
    let mut ky = if kx != 2 { kx + 1 } else { 0 };
    if d[kz] < 0.0 {
        std::mem::swap(&mut kx, &mut ky);
    }
    let inv = 1.0 / d[kz];
    RayPre {
        k: [kx, ky, kz],
        s: [d[kx] * inv, d[ky] * inv, inv],
    }
}

/// `isect_ray_tri_watertight_v3` (Blender's BVH ray casts use it): distance along a unit ray.
fn ray_tri(o: V3, pre: &RayPre, v0: V3, v1: V3, v2: V3) -> Option<f32> {
    let [kx, ky, kz] = pre.k;
    let [sx, sy, sz] = pre.s;
    let a = sub(v0, o);
    let b = sub(v1, o);
    let c = sub(v2, o);
    let ax = a[kx] - sx * a[kz];
    let ay = a[ky] - sy * a[kz];
    let bx = b[kx] - sx * b[kz];
    let by = b[ky] - sy * b[kz];
    let cx = c[kx] - sx * c[kz];
    let cy = c[ky] - sy * c[kz];
    let u = cx * by - cy * bx;
    let v = ax * cy - ay * cx;
    let w = bx * ay - by * ax;
    if (u < 0.0 || v < 0.0 || w < 0.0) && (u > 0.0 || v > 0.0 || w > 0.0) {
        return None;
    }
    let det = u + v + w;
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let t = (u * a[kz] + v * b[kz] + w * c[kz]) * sz;
    // xor_fl(t, sign(det)): t with det's sign bit flipped in.
    let sign_t = f32::from_bits(t.to_bits() ^ (det.to_bits() & 0x8000_0000));
    if sign_t < 0.0 {
        return None;
    }
    Some(t * (1.0 / det))
}

/// A small bounding-volume hierarchy over triangles for the visibility rays.
struct Bvh {
    nodes: Vec<BvhNode>,
    order: Vec<u32>,
}

struct BvhNode {
    lo: V3,
    hi: V3,
    /// Leaf: `start..start+count` into `order`; inner: children at `start`, `start + 1`.
    start: u32,
    count: u32,
}

impl Bvh {
    fn new(tris: &[[V3; 3]]) -> Bvh {
        let mut b = Bvh {
            nodes: Vec::new(),
            order: (0..tris.len() as u32).collect(),
        };
        let cent: Vec<V3> = tris
            .iter()
            .map(|t| scale(add(add(t[0], t[1]), t[2]), 1.0 / 3.0))
            .collect();
        b.nodes.push(BvhNode {
            lo: [0.0; 3],
            hi: [0.0; 3],
            start: 0,
            count: tris.len() as u32,
        });
        b.split(0, tris, &cent);
        b
    }

    fn split(&mut self, ni: usize, tris: &[[V3; 3]], cent: &[V3]) {
        let (s, c) = (self.nodes[ni].start as usize, self.nodes[ni].count as usize);
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        let (mut clo, mut chi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for &t in &self.order[s..s + c] {
            for v in tris[t as usize] {
                for k in 0..3 {
                    lo[k] = lo[k].min(v[k]);
                    hi[k] = hi[k].max(v[k]);
                }
            }
            let m = cent[t as usize];
            for k in 0..3 {
                clo[k] = clo[k].min(m[k]);
                chi[k] = chi[k].max(m[k]);
            }
        }
        self.nodes[ni].lo = lo;
        self.nodes[ni].hi = hi;
        if c <= 4 {
            return;
        }
        let ext = sub(chi, clo);
        let ax = if ext[0] >= ext[1] && ext[0] >= ext[2] {
            0
        } else if ext[1] >= ext[2] {
            1
        } else {
            2
        };
        let slice = &mut self.order[s..s + c];
        slice.sort_by(|a, b| cent[*a as usize][ax].total_cmp(&cent[*b as usize][ax]));
        let half = c / 2;
        let l = self.nodes.len();
        self.nodes.push(BvhNode {
            lo,
            hi,
            start: s as u32,
            count: half as u32,
        });
        self.nodes.push(BvhNode {
            lo,
            hi,
            start: (s + half) as u32,
            count: (c - half) as u32,
        });
        self.nodes[ni].start = l as u32;
        self.nodes[ni].count = 0;
        self.split(l, tris, cent);
        self.split(l + 1, tris, cent);
    }

    /// Does a back-facing triangle cut the ray within `dist`? (Blender `bvh_callback`.)
    fn blocked(&self, tris: &[[V3; 3]], fnor: &[V3], o: V3, d: V3, dist: f32) -> bool {
        let inv = [1.0 / d[0], 1.0 / d[1], 1.0 / d[2]];
        let pre = ray_pre(d);
        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            let n = &self.nodes[ni];
            let (mut t0, mut t1) = (0.0f32, dist);
            let mut miss = false;
            for k in 0..3 {
                let a = (n.lo[k] - o[k]) * inv[k];
                let b = (n.hi[k] - o[k]) * inv[k];
                let (a, b) = if a <= b { (a, b) } else { (b, a) };
                if a.is_nan() || b.is_nan() {
                    // d[k] == 0 and the origin sits on the slab plane: keep the node.
                    if o[k] < n.lo[k] || o[k] > n.hi[k] {
                        miss = true;
                    }
                    continue;
                }
                t0 = t0.max(a);
                t1 = t1.min(b);
            }
            if miss || t0 > t1 * (1.0 + 1e-6) + 1e-6 {
                continue;
            }
            if n.count == 0 {
                stack.push(n.start as usize);
                stack.push(n.start as usize + 1);
                continue;
            }
            for &t in &self.order[n.start as usize..(n.start + n.count) as usize] {
                let v = &tris[t as usize];
                if let Some(l) = ray_tri(o, &pre, v[0], v[1], v[2]) {
                    if l < dist && dot(fnor[t as usize], d) < -1e-5 {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// The heat system for one mesh and its bone segments.
struct Heat<'a> {
    verts: &'a [V3],
    roots: &'a [V3],
    tips: &'a [V3],
    tris: Vec<[V3; 3]>,
    fnor: Vec<V3>,
    bvh: Bvh,
    in_tri: Vec<bool>,
    vnor: Vec<V3>,
    mindist: Vec<f32>,
}

impl Heat<'_> {
    fn distance(&self, v: usize, j: usize) -> f32 {
        let c = closest_on_segment(self.verts[v], self.roots[j], self.tips[j]);
        let (d, dist) = nrm(sub(self.verts[v], c));
        let cosine = dot(d, self.vnor[v]);
        dist / (0.5 * (cosine + 1.001))
    }

    fn visible(&self, v: usize, j: usize) -> bool {
        if !self.in_tri[v] {
            return true;
        }
        let mut start = self.verts[v];
        let end = closest_on_segment(start, self.roots[j], self.tips[j]);
        let mut vec = sub(end, start);
        start = add(start, scale(vec, 1e-5));
        vec = scale(vec, 1.0 - 2e-5);
        let (d, dist) = nrm(vec);
        !self.bvh.blocked(&self.tris, &self.fnor, start, d, dist)
    }

    fn closest(&self, v: usize, j: usize) -> bool {
        self.distance(v, j) <= self.mindist[v] * (1.0 + DISTANCE_EPSILON) && self.visible(v, j)
    }
}

/// `heat_limit_weight`.
pub fn limit_weight(w: f32) -> f32 {
    if w < WEIGHT_LIMIT_END {
        0.0
    } else if w < WEIGHT_LIMIT_START {
        (w - WEIGHT_LIMIT_END) / (WEIGHT_LIMIT_START - WEIGHT_LIMIT_END) * WEIGHT_LIMIT_START
    } else {
        w
    }
}

/// Symmetric sparse matrix in CSR (f64).
struct Csr {
    row: Vec<usize>,
    col: Vec<usize>,
    val: Vec<f64>,
    diag: Vec<f64>,
}

impl Csr {
    fn mul(&self, x: &[f64], y: &mut [f64]) {
        for i in 0..self.diag.len() {
            let mut s = 0.0;
            for k in self.row[i]..self.row[i + 1] {
                s += self.val[k] * x[self.col[k]];
            }
            y[i] = s;
        }
    }
}

/// Jacobi-preconditioned conjugate gradients. Returns false if it did not converge.
fn cg(a: &Csr, b: &[f64], x: &mut [f64]) -> bool {
    let n = b.len();
    let bn = b.iter().map(|v| v * v).sum::<f64>().sqrt();
    if bn == 0.0 {
        x.iter_mut().for_each(|v| *v = 0.0);
        return true;
    }
    let mut r = vec![0.0; n];
    a.mul(x, &mut r);
    for i in 0..n {
        r[i] = b[i] - r[i];
    }
    let pre: Vec<f64> = a
        .diag
        .iter()
        .map(|d| if *d != 0.0 { 1.0 / d } else { 1.0 })
        .collect();
    let mut z: Vec<f64> = (0..n).map(|i| r[i] * pre[i]).collect();
    let mut p = z.clone();
    let mut rz: f64 = (0..n).map(|i| r[i] * z[i]).sum();
    let mut ap = vec![0.0; n];
    for _ in 0..(10 * n).max(100) {
        let rn = r.iter().map(|v| v * v).sum::<f64>().sqrt();
        if rn <= 1e-12 * bn {
            return true;
        }
        a.mul(&p, &mut ap);
        let pap: f64 = (0..n).map(|i| p[i] * ap[i]).sum();
        if pap == 0.0 {
            return false;
        }
        let alpha = rz / pap;
        for i in 0..n {
            x[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
            z[i] = r[i] * pre[i];
        }
        let rz2: f64 = (0..n).map(|i| r[i] * z[i]).sum();
        let beta = rz2 / rz;
        rz = rz2;
        for i in 0..n {
            p[i] = z[i] + beta * p[i];
        }
    }
    r.iter().map(|v| v * v).sum::<f64>().sqrt() <= 1e-9 * bn
}

/// Bone heat weights. `verts` and the segments (`roots[j]`, `tips[j]`) share one space (Blender:
/// world). Returns `w[j][v]`, already limited like Blender (below 0.025 → 0, ramp to 0.05).
pub fn bone_heat(
    verts: &[V3],
    tris: &[[u32; 3]],
    roots: &[V3],
    tips: &[V3],
) -> Result<Vec<Vec<f32>>> {
    let n = verts.len();
    let nb = roots.len().min(tips.len());
    for t in tris {
        if t.iter().any(|&i| i as usize >= n) {
            return Err(Error::new(
                "E_RIG_MESH",
                format!("triangle {t:?} indexes past {n} vertices"),
                "pass the mesh's own vertex list",
            ));
        }
    }
    let tri_co: Vec<[V3; 3]> = tris
        .iter()
        .map(|t| {
            [
                verts[t[0] as usize],
                verts[t[1] as usize],
                verts[t[2] as usize],
            ]
        })
        .collect();
    let fnor: Vec<V3> = tri_co
        .iter()
        .map(|t| nrm(cross_tri(t[0], t[1], t[2])).0)
        .collect();
    let mut in_tri = vec![false; n];
    let mut vnor = vec![[0.0f32; 3]; n];
    for (t, f) in tris.iter().zip(&fnor) {
        for &i in t {
            in_tri[i as usize] = true;
            vnor[i as usize] = add(vnor[i as usize], *f);
        }
    }
    vnor.iter_mut().for_each(|v| *v = nrm(*v).0);
    let mut h = Heat {
        verts,
        roots,
        tips,
        bvh: Bvh::new(&tri_co),
        tris: tri_co,
        fnor,
        in_tri,
        vnor,
        mindist: vec![0.0; n],
    };

    // heat_set_H
    let mut hh = vec![0.0f32; n];
    let mut pp = vec![0.0f32; n];
    for v in 0..n {
        let mut mind = 1e10f32;
        for j in 0..nb {
            mind = mind.min(h.distance(v, j));
        }
        h.mindist[v] = mind;
        let num = (0..nb).filter(|&j| h.closest(v, j)).count();
        pp[v] = if num > 0 { 1.0 / num as f32 } else { 0.0 };
        hh[v] = if num > 0 {
            let m = mind.max(1e-4);
            num as f32 * C_WEIGHT / (m * m)
        } else {
            0.0
        };
    }

    // laplacian_system_construct_end: edge face counts, Voronoi areas, cotangent weights.
    let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
    let key = |a: u32, b: u32| if a < b { (a, b) } else { (b, a) };
    for t in tris {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *edges.entry(key(a, b)).or_insert(0) += 1;
        }
    }
    let mut varea = vec![0.0f32; n];
    for t in tris {
        let [i1, i2, i3] = t.map(|i| i as usize);
        let (v1, v2, v3) = (verts[i1], verts[i2], verts[i3]);
        let (mut t1, mut t2, mut t3) = (cot(v1, v2, v3), cot(v2, v3, v1), cot(v3, v1, v2));
        let right = 90f32.to_radians();
        let obtuse = if angle3(v2, v1, v3) > right {
            1
        } else if angle3(v1, v2, v3) > right {
            2
        } else if angle3(v1, v3, v2) > right {
            3
        } else {
            0
        };
        if obtuse > 0 {
            let area = len(cross_tri(v1, v2, v3)) * 0.5;
            varea[i1] += if obtuse == 1 { area } else { area * 0.5 };
            varea[i2] += if obtuse == 2 { area } else { area * 0.5 };
            varea[i3] += if obtuse == 3 { area } else { area * 0.5 };
        } else {
            let (l1, l2, l3) = (len(sub(v2, v3)), len(sub(v1, v3)), len(sub(v1, v2)));
            t1 *= l1 * l1;
            t2 *= l2 * l2;
            t3 *= l3 * l3;
            varea[i1] += (t2 + t3) * 0.25;
            varea[i2] += (t1 + t3) * 0.25;
            varea[i3] += (t1 + t2) * 0.25;
        }
    }
    for a in varea.iter_mut() {
        if *a != 0.0 {
            *a = 0.5 / *a;
        }
    }
    // Blender's row i is varea_i·L_i + H_i e_i (least squares on a square system = exact solve).
    // Dividing row i by varea_i gives the symmetric L + diag(H / varea).
    let mut ent: HashMap<(usize, usize), f64> = HashMap::new();
    for t in tris {
        let [i1, i2, i3] = t.map(|i| i as usize);
        let (v1, v2, v3) = (verts[i1], verts[i2], verts[i3]);
        let t1 = cot(v1, v2, v3) / edges[&key(t[1], t[2])] as f32;
        let t2 = cot(v2, v3, v1) / edges[&key(t[2], t[0])] as f32;
        let t3 = cot(v3, v1, v2) / edges[&key(t[0], t[1])] as f32;
        let (t1, t2, t3) = (t1 as f64, t2 as f64, t3 as f64);
        for (i, j, w) in [(i1, i2, t3), (i2, i3, t1), (i3, i1, t2)] {
            *ent.entry((i, i)).or_insert(0.0) += w;
            *ent.entry((j, j)).or_insert(0.0) += w;
            *ent.entry((i, j)).or_insert(0.0) -= w;
            *ent.entry((j, i)).or_insert(0.0) -= w;
        }
    }
    // A connected part where no vertex sees a bone (one hidden inside another) has a zero
    // right-hand side for every bone, so Blender's LU solve gives it zero weights; when its
    // pivots come out exactly zero Blender fails instead ("failed to find solution") and keeps
    // no weights at all. Kiln always gives such parts zero weights.
    let mut comp: Vec<usize> = (0..n).collect();
    fn find(c: &mut [usize], mut x: usize) -> usize {
        while c[x] != x {
            c[x] = c[c[x]];
            x = c[x];
        }
        x
    }
    for t in tris {
        for k in 1..3 {
            let (ra, rb) = (
                find(&mut comp, t[0] as usize),
                find(&mut comp, t[k] as usize),
            );
            comp[ra] = rb;
        }
    }
    let mut heated = vec![false; n];
    for i in 0..n {
        if hh[i] > 0.0 {
            let r = find(&mut comp, i);
            heated[r] = true;
        }
    }
    let cold: Vec<bool> = (0..n).map(|i| !heated[find(&mut comp, i)]).collect();
    // Rows with no area are just H_i x_i = b_i: solved directly, removed from the system.
    let free: Vec<bool> = (0..n).map(|i| varea[i] != 0.0 && !cold[i]).collect();
    for i in 0..n {
        if free[i] {
            *ent.entry((i, i)).or_insert(0.0) += hh[i] as f64 / varea[i] as f64;
        }
    }
    let mut rows: Vec<Vec<(usize, f64)>> = vec![vec![]; n];
    for ((i, j), w) in ent {
        if free[i] && free[j] {
            rows[i].push((j, w));
        }
    }
    let mut a = Csr {
        row: vec![0],
        col: vec![],
        val: vec![],
        diag: vec![0.0; n],
    };
    for (i, r) in rows.iter_mut().enumerate() {
        r.sort_by_key(|e| e.0);
        for &(j, w) in r.iter() {
            if j == i {
                a.diag[i] = w;
            }
            a.col.push(j);
            a.val.push(w);
        }
        if !free[i] {
            a.col.push(i);
            a.val.push(1.0);
            a.diag[i] = 1.0;
        }
        a.row.push(a.col.len());
    }

    let mut out = Vec::with_capacity(nb);
    let mut x = vec![0.0f64; n];
    for j in 0..nb {
        let mut b = vec![0.0f64; n];
        let mut fixed = vec![0.0f64; n];
        for v in 0..n {
            if h.closest(v, j) {
                let rhs = hh[v] as f64 * pp[v] as f64;
                if free[v] {
                    b[v] = rhs / varea[v] as f64;
                } else if hh[v] != 0.0 {
                    fixed[v] = rhs / hh[v] as f64;
                }
            }
        }
        x.iter_mut().for_each(|v| *v = 0.0);
        if !cg(&a, &b, &mut x) {
            return Err(Error::new(
                "E_RIG_HEAT",
                format!("bone heat: no solution for bone {j}"),
                "the mesh may have degenerate or disconnected parts",
            ));
        }
        out.push(
            (0..n)
                .map(|v| {
                    limit_weight(if free[v] {
                        x[v] as f32
                    } else {
                        fixed[v] as f32
                    })
                })
                .collect(),
        );
    }
    Ok(out)
}

/// Blender's "With Automatic Weights" for one mesh: deform bones of `arm` (placed by
/// `arm_world`) against `verts` (world space) and `tris`. Bone indices are `arm.bones` indices.
pub fn auto_weights(
    arm: &Armature,
    arm_world: &M4,
    verts: &[V3],
    tris: &[[u32; 3]],
) -> Result<Weights> {
    let deform: Vec<usize> = (0..arm.bones.len())
        .filter(|&b| arm.bones[b].def.deform)
        .collect();
    let roots: Vec<V3> = deform
        .iter()
        .map(|&b| xform(arm_world, arm.bones[b].def.head))
        .collect();
    let tips: Vec<V3> = deform
        .iter()
        .map(|&b| xform(arm_world, arm.bones[b].def.tail))
        .collect();
    let w = bone_heat(verts, tris, &roots, &tips)?;
    let mut out: Weights = vec![vec![]; verts.len()];
    for (k, &b) in deform.iter().enumerate() {
        for (v, &x) in w[k].iter().enumerate() {
            if x > 0.0 {
                out[v].push((b as u32, x));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::BoneDef;

    /// A closed box tube along Z with `rings` rings of 4 vertices.
    fn column(rings: usize) -> (Vec<V3>, Vec<[u32; 3]>) {
        let mut v = vec![];
        for r in 0..rings {
            let z = r as f32 / (rings - 1) as f32 * 2.0;
            for (x, y) in [(-0.2, -0.2), (0.2, -0.2), (0.2, 0.2), (-0.2, 0.2)] {
                v.push([x, y, z]);
            }
        }
        let mut polys = vec![];
        for r in 0..rings - 1 {
            for k in 0..4u32 {
                let a = (r * 4) as u32 + k;
                let b = (r * 4) as u32 + (k + 1) % 4;
                polys.push(vec![a, b, b + 4, a + 4]);
            }
        }
        polys.push(vec![3, 2, 1, 0]);
        let top = ((rings - 1) * 4) as u32;
        polys.push(vec![top, top + 1, top + 2, top + 3]);
        let t = triangulate(&v, &polys);
        (v, t)
    }

    #[test]
    fn two_bones_split_a_column() {
        let (v, t) = column(11);
        let mut lower = BoneDef::new("lower", [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        lower.deform = true;
        let mut upper = BoneDef::new("upper", [0.0, 0.0, 1.0], [0.0, 0.0, 2.0]);
        upper.parent = Some("lower".into());
        let arm = Armature::new(vec![lower, upper]).unwrap();
        let w = auto_weights(&arm, &UNIT4, &v, &t).unwrap();
        // Bottom ring: all lower. Top ring: all upper. The middle blends.
        let get = |vi: usize, b: u32| w[vi].iter().find(|e| e.0 == b).map(|e| e.1).unwrap_or(0.0);
        assert!(get(0, 0) > 0.95 && get(0, 1) < 0.05, "{:?}", w[0]);
        assert!(get(40, 1) > 0.95 && get(40, 0) < 0.05, "{:?}", w[40]);
        let mid = 20;
        assert!(get(mid, 0) > 0.2 && get(mid, 1) > 0.2, "{:?}", w[mid]);
        // Symmetric around the middle ring.
        assert!((get(12, 0) - get(28, 1)).abs() < 1e-3);
    }

    #[test]
    fn limit_matches_blender() {
        assert_eq!(limit_weight(0.02), 0.0);
        assert!((limit_weight(0.0375) - 0.025).abs() < 1e-7);
        assert_eq!(limit_weight(0.3), 0.3);
    }
}

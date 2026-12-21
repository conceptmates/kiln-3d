// SPDX-FileCopyrightText: 2016-2026 Blender Authors
// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported from Blender 5.3.1: source/blender/blenlib/intern/polyfill_2d.cc (ear clipping with
// USE_CLIP_EVEN, USE_CLIP_SWEEP and USE_CONVEX_SKIP; the KD-tree is replaced by the equivalent
// linear scan) and the n-gon branch of blenkernel/intern/mesh_tessellate.cc
// (`axis_dominant_v3_to_m3_negate` projection, `ortho_basis_v3v3_v3`).
//! N-gon triangulation in Blender's order, so per-triangle seeds match on n-gon faces.
use crate::geom::{norm, V3};

const CONCAVE: i8 = -1;
const TANGENTIAL: i8 = 0;
const CONVEX: i8 = 1;

#[inline]
fn area2(v1: [f32; 2], v2: [f32; 2], v3: [f32; 2]) -> f32 {
    let d2 = [v2[0] - v1[0], v2[1] - v1[1]];
    let d3 = [v3[0] - v1[0], v3[1] - v1[1]];
    (d2[0] * d3[1]) - (d3[0] * d2[1])
}

/// `span_tri_v2_sign`.
#[inline]
fn span(v1: [f32; 2], v2: [f32; 2], v3: [f32; 2]) -> i8 {
    let a = area2(v3, v2, v1);
    if a > 0.0 {
        CONVEX
    } else if a == 0.0 {
        TANGENTIAL
    } else {
        CONCAVE
    }
}

/// `BLI_polyfill_calc` with `coords_sign = 1`: triangles as indices into `co`.
pub fn polyfill(co: &[[f32; 2]]) -> Vec<[u32; 3]> {
    let n = co.len();
    let mut tris = Vec::with_capacity(n.saturating_sub(2));
    if n < 3 {
        return tris;
    }
    let mut next: Vec<usize> = (0..n).map(|i| (i + 1) % n).collect();
    let mut prev: Vec<usize> = (0..n).map(|i| (i + n - 1) % n).collect();
    let calc = |prev: &[usize], next: &[usize], i: usize| span(co[prev[i]], co[i], co[next[i]]);
    let mut sign: Vec<i8> = (0..n).map(|i| calc(&prev, &next, i)).collect();
    let mut concave = sign.iter().filter(|s| **s != CONVEX).count();
    let mut head = 0usize;
    let mut num = n;
    let mut ear_init = head;
    let mut reverse = false;
    let check = |tip: usize,
                 accept: i8,
                 sign: &[i8],
                 prev: &[usize],
                 next: &[usize],
                 concave: usize|
     -> bool {
        if concave == 0 {
            return true;
        }
        if sign[tip] != accept {
            return false;
        }
        let (v1, v2, v3) = (co[prev[tip]], co[tip], co[next[tip]]);
        let mut checked = 0;
        let mut cur = next[next[tip]];
        while cur != prev[tip] {
            if sign[cur] != CONVEX {
                let v = co[cur];
                if span(v3, v1, v) != CONCAVE
                    && span(v1, v2, v) != CONCAVE
                    && span(v2, v3, v) != CONCAVE
                {
                    return false;
                }
                checked += 1;
                if checked == concave {
                    break;
                }
            }
            cur = next[cur];
        }
        true
    };
    while num > 3 {
        // pf_ear_tip_find
        let mut ear = None;
        'find: for accept in [CONVEX, TANGENTIAL] {
            let mut pi = ear_init;
            for _ in 0..num {
                if check(pi, accept, &sign, &prev, &next, concave) {
                    ear = Some(pi);
                    break 'find;
                }
                pi = if reverse { prev[pi] } else { next[pi] };
            }
        }
        let ear = ear.unwrap_or_else(|| {
            let mut pi = ear_init;
            for _ in 0..num {
                if sign[pi] != CONCAVE {
                    return pi;
                }
                pi = next[pi];
            }
            pi
        });
        if sign[ear] != CONVEX {
            concave -= 1;
        }
        let (p, nx) = (prev[ear], next[ear]);
        tris.push([p as u32, ear as u32, nx as u32]);
        next[p] = nx;
        prev[nx] = p;
        if head == ear {
            head = nx;
        }
        num -= 1;
        for k in [p, nx] {
            if sign[k] != CONVEX {
                sign[k] = calc(&prev, &next, k);
                if sign[k] == CONVEX {
                    concave -= 1;
                }
            }
        }
        ear_init = if reverse { prev[p] } else { next[nx] };
        if sign[ear_init] != CONVEX {
            ear_init = if reverse {
                prev[ear_init]
            } else {
                next[ear_init]
            };
            reverse = !reverse;
        }
    }
    if num == 3 {
        let a = head;
        let b = next[a];
        let c = next[b];
        tris.push([a as u32, b as u32, c as u32]);
    }
    tris
}

/// Triangulate a 3D polygon like `mesh_calc_tessellation_for_face_impl` (n > 4).
pub fn ngon(pts: &[V3]) -> Vec<[u32; 3]> {
    let mut nrm = [0.0f32; 3];
    let mut prev = pts[pts.len() - 1];
    for &cur in pts {
        nrm[0] += (prev[1] - cur[1]) * (prev[2] + cur[2]);
        nrm[1] += (prev[2] - cur[2]) * (prev[0] + cur[0]);
        nrm[2] += (prev[0] - cur[0]) * (prev[1] + cur[1]);
        prev = cur;
    }
    let mut nrm = norm(nrm);
    if nrm == [0.0; 3] {
        nrm = [0.0, 0.0, 1.0];
    }
    // axis_dominant_v3_to_m3_negate: basis of -normal
    let n = [-nrm[0], -nrm[1], -nrm[2]];
    let f = n[0] * n[0] + n[1] * n[1];
    let (n1, n2) = if f > f32::EPSILON {
        let d = 1.0 / f.sqrt();
        let n1 = [n[1] * d, -n[0] * d, 0.0];
        let n2 = [-n[2] * n1[1], n[2] * n1[0], n[0] * n1[1] - n[1] * n1[0]];
        (n1, n2)
    } else {
        (
            [if n[2] < 0.0 { -1.0 } else { 1.0 }, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        )
    };
    let co: Vec<[f32; 2]> = pts
        .iter()
        .map(|p| {
            [
                n1[0] * p[0] + n1[1] * p[1] + n1[2] * p[2],
                n2[0] * p[0] + n2[1] * p[1] + n2[2] * p[2],
            ]
        })
        .collect();
    polyfill(&co)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regular_polygons_match_blender() {
        // Blender 5.3.1 `loop_triangles` of regular n-gons in XY
        let reg = |n: usize| -> Vec<V3> {
            (0..n)
                .map(|i| {
                    let a = 2.0 * std::f32::consts::PI * i as f32 / n as f32;
                    [a.cos(), a.sin(), 0.0]
                })
                .collect()
        };
        assert_eq!(ngon(&reg(5)), vec![[4, 0, 1], [1, 2, 3], [1, 3, 4]]);
        assert_eq!(
            ngon(&reg(8)),
            vec![
                [7, 0, 1],
                [1, 2, 3],
                [3, 4, 5],
                [5, 6, 7],
                [7, 1, 3],
                [3, 5, 7]
            ]
        );
        // irregular 12-gon (radius 1, 1.3, 1.6 in x)
        let irr: Vec<V3> = (0..12)
            .map(|i| {
                let a = 2.0 * std::f32::consts::PI * i as f32 / 12.0;
                [a.cos() * (1.0 + 0.3 * (i % 3) as f32), a.sin(), 0.0]
            })
            .collect();
        assert_eq!(
            ngon(&irr),
            vec![
                [0, 1, 2],
                [2, 3, 4],
                [4, 5, 6],
                [6, 7, 8],
                [8, 9, 10],
                [10, 11, 0],
                [0, 2, 4],
                [4, 6, 8],
                [8, 10, 0],
                [0, 4, 8]
            ]
        );
    }
}

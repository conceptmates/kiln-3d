// SPDX-FileCopyrightText: 2011-2026 Blender Authors
// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported from Blender 5.3.1: source/blender/geometry/intern/mesh_primitive_{grid,cuboid,
// uv_sphere,cylinder_cone,line}.cc and source/blender/nodes/geometry/nodes/
// node_geo_mesh_primitive_circle.cc, node_geo_curve_primitive_{line,circle}.cc.
//! Geometry Nodes primitives with Blender's vertex and face order, so face-indexed hashes
//! (Distribute Points on Faces seeds) give the same points.
use crate::geom::{Curve, Curves, Mesh, V3};
use std::f32::consts::PI;

/// `create_grid_mesh`: `vx * vy` vertices, x-major.
pub fn grid(size_x: f32, size_y: f32, vx: i32, vy: i32) -> Mesh {
    let (vx, vy) = (vx.max(1), vy.max(1));
    let (ex, ey) = (vx - 1, vy - 1);
    let dx = if ex == 0 { 0.0 } else { size_x / ex as f32 };
    let dy = if ey == 0 { 0.0 } else { size_y / ey as f32 };
    let (xs, ys) = (ex as f32 / 2.0, ey as f32 / 2.0);
    let mut m = Mesh::default();
    for x in 0..vx {
        for y in 0..vy {
            m.pos
                .push([(x as f32 - xs) * dx, (y as f32 - ys) * dy, 0.0]);
        }
    }
    for x in 0..ex {
        for y in 0..ey {
            let v = (x * vy + y) as u32;
            let vy = vy as u32;
            m.push_face(&[v, v + vy, v + vy + 1, v + 1]);
        }
    }
    if ex == 0 || ey == 0 {
        // a line of vertices: edges only
        for i in 1..m.pos.len() as u32 {
            m.edges.push([i - 1, i]);
        }
    }
    m
}

/// `create_cuboid_mesh` (needs at least 2 vertices per axis).
pub fn cuboid(size: V3, vx: i32, vy: i32, vz: i32) -> Mesh {
    let (vx, vy, vz) = (vx.max(2), vy.max(2), vz.max(2));
    let (ex, ey, ez) = (vx - 1, vy - 1, vz - 1);
    let mut m = Mesh::default();
    let zb = -size[2] / 2.0;
    let zd = size[2] / ez as f32;
    let xl = -size[0] / 2.0;
    let xd = size[0] / ex as f32;
    let yf = -size[1] / 2.0;
    let yd = size[1] / ey as f32;
    for z in 0..vz {
        if z == 0 || z == ez {
            let zp = zb + zd * z as f32;
            for y in 0..vy {
                let yp = yf + yd * y as f32;
                for x in 0..vx {
                    m.pos.push([xl + xd * x as f32, yp, zp]);
                }
            }
        } else {
            for y in 0..vy {
                let yp = yf + yd * y as f32;
                let zp = zb + zd * z as f32;
                if y == 0 || y == ey {
                    for x in 0..vx {
                        m.pos.push([xl + xd * x as f32, yp, zp]);
                    }
                } else {
                    m.pos.push([xl, yp, zp]);
                    m.pos.push([xl + xd * ex as f32, yp, zp]);
                }
            }
        }
    }
    let q = |m: &mut Mesh, a: i32, b: i32, c: i32, d: i32| {
        m.push_face(&[a as u32, b as u32, c as u32, d as u32]);
    };
    let xy_cross = vx * vy - (vx - 2) * (vy - 2);
    // bottom
    let mut v1s = 0;
    for _ in 0..ey {
        for x in 0..ex {
            let v1 = v1s + x;
            let v2 = v1s + vx + x;
            q(&mut m, v1, v2, v2 + 1, v1 + 1);
        }
        v1s += vx;
    }
    // front
    v1s = 0;
    let mut v2s = vx * vy;
    for _ in 0..ez {
        for x in 0..ex {
            q(&mut m, v1s + x, v1s + x + 1, v2s + x + 1, v2s + x);
        }
        v1s = v2s;
        v2s += vx * vy - (vx - 2) * (vy - 2);
    }
    // top
    v1s = vx * vy + (vz - 2) * (vx * vy - (vx - 2) * (vy - 2));
    v2s = v1s + vx;
    for _ in 0..ey {
        for x in 0..ex {
            q(&mut m, v1s + x, v1s + x + 1, v2s + x + 1, v2s + x);
        }
        v2s += vx;
        v1s += vx;
    }
    // back
    v1s = vx * ey;
    v2s = v1s + xy_cross;
    for z in 0..ez {
        if z == ez - 1 {
            v2s += (vx - 2) * (vy - 2);
        }
        for x in 0..ex {
            q(&mut m, v1s + x, v2s + x, v2s + x + 1, v1s + x + 1);
        }
        v2s += xy_cross;
        v1s += xy_cross;
    }
    // left
    v1s = 0;
    v2s = vx * vy;
    for z in 0..ez {
        for y in 0..ey {
            let (v1, v4) = if z == 0 || y == 0 {
                let v1 = v1s + vx * y;
                (v1, v1 + vx)
            } else {
                let v1 = v1s + 2 * y + vx - 2;
                (v1, v1 + 2)
            };
            let (v2, v3) = if y == 0 || z == ez - 1 {
                let v2 = v2s + vx * y;
                (v2, v2 + vx)
            } else {
                let v2 = v2s + 2 * y + vx - 2;
                (v2, v2 + 2)
            };
            q(&mut m, v1, v2, v3, v4);
        }
        if z == 0 {
            v1s += vx * vy;
        } else {
            v1s += xy_cross;
        }
        v2s += xy_cross;
    }
    // right
    v1s = ex;
    v2s = v1s + vx * vy;
    for z in 0..ez {
        for y in 0..ey {
            let (v1, mut v4) = if z == 0 {
                let v1 = v1s + vx * y;
                (v1, v1 + vx)
            } else {
                let v1 = v1s + 2 * y;
                (v1, v1 + 2)
            };
            let (v2, mut v3) = if z == ez - 1 {
                let v2 = v2s + vx * y;
                (v2, v2 + vx)
            } else {
                let v2 = v2s + 2 * y;
                (v2, v2 + 2)
            };
            if y == ey - 1 {
                v3 = v2 + vx;
                v4 = v1 + vx;
            }
            q(&mut m, v1, v4, v3, v2);
        }
        if z == 0 {
            v1s += vx * vy;
        } else {
            v1s += xy_cross;
        }
        v2s += xy_cross;
    }
    m
}

/// `create_uv_sphere_mesh`.
pub fn uv_sphere(radius: f32, segments: i32, rings: i32) -> Mesh {
    let (seg, rings) = (segments.max(3), rings.max(2));
    // `mesh_smooth_set(false)`: flat like every GN mesh primitive
    let mut m = Mesh::default();
    let dt = PI / rings as f32;
    let dp = (2.0 * PI) / seg as f32;
    let cos: Vec<f32> = (0..=seg).map(|s| (s as f32 * dp).cos()).collect();
    let sin: Vec<f32> = (0..=seg).map(|s| (s as f32 * dp).sin()).collect();
    m.pos.push([0.0, 0.0, radius]);
    for ring in 1..rings {
        let th = ring as f32 * dt;
        let (st, z) = (th.sin(), th.cos());
        for s in 1..=seg {
            let (x, y) = (st * cos[s as usize], st * sin[s as usize]);
            m.pos.push([x * radius, y * radius, z * radius]);
        }
    }
    m.pos.push([0.0, 0.0, -radius]);
    let next = |s: i32| if s == seg - 1 { 0 } else { s + 1 };
    for s in 0..seg {
        m.push_face(&[0, (1 + s) as u32, (1 + next(s)) as u32]);
    }
    for ring in 1..rings - 1 {
        let rs = 1 + (ring - 1) * seg;
        let ns = rs + seg;
        for s in 0..seg {
            m.push_face(&[
                (rs + s) as u32,
                (ns + s) as u32,
                (ns + next(s)) as u32,
                (rs + next(s)) as u32,
            ]);
        }
    }
    let last = m.pos.len() as i32 - 1;
    let lrs = last - seg;
    for s in 0..seg {
        m.push_face(&[last as u32, (lrs + next(s)) as u32, (lrs + s) as u32]);
    }
    m
}

/// Cap fill of cylinders, cones and circles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    None,
    Ngon,
    Tris,
}

impl Fill {
    pub fn parse(s: &str) -> Option<Fill> {
        Some(match s {
            "none" => Fill::None,
            "ngon" => Fill::Ngon,
            "tris" | "triangles" | "fan" => Fill::Tris,
            _ => return None,
        })
    }
}

/// `create_cylinder_or_cone_mesh`.
#[allow(clippy::too_many_arguments)]
pub fn cone(
    r_top: f32,
    r_bottom: f32,
    depth: f32,
    circle: i32,
    side: i32,
    fill_seg: i32,
    fill: Fill,
) -> Mesh {
    let (n, side, fill_seg) = (circle.max(3), side.max(1), fill_seg.max(1));
    let h = 0.5 * depth;
    let top_pt = r_top == 0.0;
    let bot_pt = r_bottom == 0.0;
    let top_c = top_pt || fill == Fill::Tris;
    let bot_c = bot_pt || fill == Fill::Tris;
    let mut m = Mesh::default();
    if top_pt && bot_pt {
        // a line of side+1 vertices
        for i in 0..=side {
            m.pos.push([0.0, 0.0, h - depth * i as f32 / side as f32]);
        }
        for i in 0..side as u32 {
            m.edges.push([i, i + 1]);
        }
        return m;
    }
    let ad = 2.0 * (PI / n as f32);
    let mut ang = 0.0f32;
    let mut circ = vec![[0.0f32; 2]; n as usize];
    for c in circ.iter_mut() {
        *c = [ang.cos(), ang.sin()];
        ang += ad;
    }
    if top_c {
        m.pos.push([0.0, 0.0, h]);
    }
    if !top_pt {
        let d = r_top / fill_seg as f32;
        for i in 0..fill_seg {
            let r = d * (i + 1) as f32;
            for c in &circ {
                m.pos.push([c[0] * r, c[1] * r, h]);
            }
        }
    }
    let srd = (r_bottom - r_top) / side as f32;
    let hd = 2.0 * h / side as f32;
    for i in 0..side - 1 {
        let r = r_top + srd * (i + 1) as f32;
        let z = h - hd * (i + 1) as f32;
        for c in &circ {
            m.pos.push([c[0] * r, c[1] * r, z]);
        }
    }
    if !bot_pt {
        let d = r_bottom / fill_seg as f32;
        for i in 0..fill_seg {
            let r = r_bottom - i as f32 * d;
            for c in &circ {
                m.pos.push([c[0] * r, c[1] * r, -h]);
            }
        }
    }
    if bot_c {
        m.pos.push([0.0, 0.0, -h]);
    }
    let mut quad_rings = 0;
    if !top_pt {
        quad_rings += fill_seg - 1;
    }
    quad_rings += if !top_pt && !bot_pt { side } else { side - 1 };
    if !bot_pt {
        quad_rings += fill_seg - 1;
    }
    let first_ring = if top_c { 1 } else { 0 };
    let last_vert = m.pos.len() as i32 - 1;
    let last_ring = last_vert - n;
    if top_c {
        for i in 0..n {
            m.push_face(&[
                (first_ring + i) as u32,
                (first_ring + (i + 1) % n) as u32,
                0,
            ]);
        }
    } else if fill == Fill::Ngon {
        let f: Vec<u32> = (0..n as u32).collect();
        m.push_face(&f);
    }
    for i in 0..quad_rings {
        let this = first_ring + i * n;
        let nx = this + n;
        for j in 0..n {
            m.push_face(&[
                (this + j) as u32,
                (nx + j) as u32,
                (nx + (j + 1) % n) as u32,
                (this + (j + 1) % n) as u32,
            ]);
        }
    }
    if bot_c {
        for i in 0..n {
            m.push_face(&[
                (last_ring + i) as u32,
                last_vert as u32,
                (last_ring + (i + 1) % n) as u32,
            ]);
        }
    } else if fill == Fill::Ngon {
        let f: Vec<u32> = (0..n).map(|i| (last_vert - i) as u32).collect();
        m.push_face(&f);
    }
    m
}

/// Mesh Circle node.
pub fn circle(radius: f32, verts: i32, fill: Fill) -> Mesh {
    let n = verts.max(3);
    let ad = 2.0 * (PI / n as f32);
    let mut m = Mesh::default();
    for i in 0..n {
        let a = i as f32 * ad;
        m.pos.push([a.cos() * radius, a.sin() * radius, 0.0]);
    }
    let nu = n as u32;
    match fill {
        Fill::None => {
            for i in 0..nu {
                m.edges.push([i, (i + 1) % nu]);
            }
        }
        Fill::Ngon => {
            let f: Vec<u32> = (0..nu).collect();
            m.push_face(&f);
        }
        Fill::Tris => {
            m.pos.push([0.0; 3]);
            for i in 0..nu {
                m.push_face(&[i, (i + 1) % nu, nu]);
            }
        }
    }
    m
}

/// `create_line_mesh`: `count` vertices `start + delta * i`.
pub fn line(start: V3, delta: V3, count: i32) -> Mesh {
    let mut m = Mesh::default();
    for i in 0..count.max(0) {
        let f = i as f32;
        m.pos.push([
            start[0] + delta[0] * f,
            start[1] + delta[1] * f,
            start[2] + delta[2] * f,
        ]);
    }
    for i in 1..m.pos.len() as u32 {
        m.edges.push([i - 1, i]);
    }
    m
}

/// Curve Line node (points mode).
pub fn curve_line(start: V3, end: V3) -> Curves {
    Curves {
        curves: vec![Curve {
            pts: vec![start, end],
            cyclic: false,
        }],
    }
}

/// Curve Circle node (radius mode).
pub fn curve_circle(res: i32, radius: f32) -> Curves {
    let n = res.max(3);
    let step = (2.0 * std::f32::consts::PI) / n as f32;
    let pts = (0..n)
        .map(|i| {
            let t = step * i as f32;
            [radius * t.cos(), radius * t.sin(), 0.0]
        })
        .collect();
    Curves {
        curves: vec![Curve { pts, cyclic: true }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_match_blender() {
        let g = grid(1.0, 1.0, 3, 3);
        assert_eq!((g.pos.len(), g.faces()), (9, 4));
        let c = cuboid([1.0; 3], 2, 2, 2);
        assert_eq!((c.pos.len(), c.faces()), (8, 6));
        let c = cuboid([1.0; 3], 3, 4, 5);
        assert_eq!(c.pos.len(), 3 * 4 * 5 - 2 * 3);
        assert_eq!(c.faces(), 2 * (2 * 3 + 3 * 4 + 4 * 2));
        assert!(c.corner_verts.iter().all(|v| (*v as usize) < c.pos.len()));
        let s = uv_sphere(1.0, 32, 16);
        assert_eq!((s.pos.len(), s.faces()), (32 * 15 + 2, 32 * 16));
        let cy = cone(1.0, 1.0, 2.0, 32, 1, 1, Fill::Ngon);
        assert_eq!((cy.pos.len(), cy.faces()), (64, 34));
        let co = cone(0.0, 1.0, 2.0, 32, 1, 1, Fill::Ngon);
        assert_eq!((co.pos.len(), co.faces()), (33, 33));
    }

    #[test]
    fn cuboid_faces_are_closed() {
        // every edge of a closed quad mesh is used twice
        let c = cuboid([1.0, 2.0, 3.0], 3, 3, 3);
        let mut e = std::collections::HashMap::new();
        for f in 0..c.faces() {
            let vs = c.face(f);
            for i in 0..vs.len() {
                let (a, b) = (vs[i], vs[(i + 1) % vs.len()]);
                *e.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            }
        }
        assert!(e.values().all(|n| *n == 2), "{e:?}");
    }
}

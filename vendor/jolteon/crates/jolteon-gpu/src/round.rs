//! kiln patch k119: rounded edges without rays. Every triangle near a sharp edge gets a list of the edges in reach and of the
//! normals on their other side, behind the triangle materials; `kiln_round_edges` in shaders.metal bends the shading normal over
//! them. Outer edges only: a corner of a room stays sharp.

use crate::upload::InstancedScenePlan;
use jolteon_ir::{Mat4, Scene, Vec3};
use std::collections::HashMap;

/// Meshes with more triangles have their detail in the shape.
const MAX_TRIS: usize = 100_000;
/// Edges a triangle keeps, the nearest ones.
const MAX_EDGES: usize = 8;
/// Faces that meet flatter than this (cosine of 25 degrees) are one surface.
const FLAT: f32 = 0.906;

/// The radius for an object of this size (m): 0.8 % of it, on large things 5 mm and 0.2 %.
///
/// ```
/// use jolteon_gpu::round::radius;
/// assert_eq!((radius(0.0, 0.125), radius(0.0, 2.0), radius(0.002, 2.0)), (0.001, 0.009, 0.002));
/// ```
pub fn radius(fixed: f32, size: f32) -> f32 {
    if fixed > 0.0 { fixed } else { (0.008 * size).min(0.005 + 0.002 * size) }
}

/// A sharp edge as the triangles beside it see it: its ends and the normals of the other side there.
#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub ends: [Vec3; 2],
    pub other: [Vec3; 2],
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    a - b
}

/// Smallest distance of two line pieces (Ericson, Real-Time Collision Detection, 5.1.9).
fn gap(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> f32 {
    let (d1, d2, r) = (sub(q1, p1), sub(q2, p2), sub(p1, p2));
    let (a, e, f) = (d1.dot(d1), d2.dot(d2), d2.dot(r));
    let (b, c) = (d1.dot(d2), d1.dot(r));
    let den = a * e - b * b;
    let mut s = if den > 1e-12 * a * e { ((b * f - c * e) / den).clamp(0.0, 1.0) } else { 0.0 };
    let mut t = if e > 0.0 { (b * s + f) / e } else { 0.0 };
    if !(0.0..=1.0).contains(&t) {
        t = t.clamp(0.0, 1.0);
        s = if a > 0.0 { ((b * t - c) / a).clamp(0.0, 1.0) } else { 0.0 };
    }
    ((p1 + d1 * s) - (p2 + d2 * t)).len()
}

/// For every triangle the sharp outer edges of its surface that are nearer than `reach`.
pub fn sharp_edges(pos: &[Vec3], normals: &[Vec3], tris: &[[u32; 3]], reach: f32) -> Vec<Vec<Edge>> {
    let mut out = vec![Vec::new(); tris.len()];
    if tris.len() > MAX_TRIS || reach <= 0.0 {
        return out;
    }
    let mut seen: HashMap<[u32; 3], u32> = HashMap::with_capacity(pos.len());
    let weld: Vec<u32> = pos
        .iter()
        .map(|p| {
            let n = seen.len() as u32;
            *seen.entry([p.x, p.y, p.z].map(|v| (v + 0.0).to_bits())).or_insert(n)
        })
        .collect();
    let at = |t: usize, k: usize| pos[tris[t][k % 3] as usize];
    let flat: Vec<Vec3> = (0..tris.len()).map(|t| sub(at(t, 1), at(t, 0)).cross(sub(at(t, 2), at(t, 0))).normalize()).collect();
    let own = normals.len() == pos.len();
    let normal = |t: usize, k: usize| if own { normals[tris[t][k % 3] as usize] } else { flat[t] };
    // the two sides of every edge; edges of three and more faces are left alone
    let mut sides: HashMap<[u32; 2], (u32, [(u32, u8); 2])> = HashMap::with_capacity(tris.len() * 3 / 2);
    for (t, v) in tris.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (weld[v[k] as usize], weld[v[(k + 1) % 3] as usize]);
            if a == b {
                continue;
            }
            let s = sides.entry([a.min(b), a.max(b)]).or_insert((0, [(0, 0); 2]));
            if s.0 < 2 {
                s.1[s.0 as usize] = (t as u32, k as u8);
            }
            s.0 += 1;
        }
    }
    // neighbours over smooth edges, and the sharp ones of every triangle
    let mut smooth = vec![[u32::MAX; 3]; tris.len()];
    let mut sharp: Vec<(u32, Edge)> = Vec::new();
    for (n, two) in sides.values() {
        if *n != 2 {
            continue;
        }
        let [(t0, k0), (t1, k1)] = two.map(|(t, k)| (t as usize, k as usize));
        // corners of the edge on the other triangle, end by end
        let same = weld[tris[t0][k0] as usize] == weld[tris[t1][k1] as usize];
        let (m0, m1) = if same { (k1, k1 + 1) } else { (k1 + 1, k1) };
        let (a, b) = ([normal(t0, k0), normal(t0, k0 + 1)], [normal(t1, m0), normal(t1, m1)]);
        if flat[t0].dot(flat[t1]) > FLAT || a[0].dot(b[0]) > FLAT && a[1].dot(b[1]) > FLAT {
            smooth[t0][k0] = t1 as u32;
            smooth[t1][k1] = t0 as u32;
            continue;
        }
        let ends = [at(t0, k0), at(t0, k0 + 1)];
        // an outer edge: the other side falls away behind the face
        let far = sub(at(t1, k1 + 2), ends[0]);
        if flat[t0].dot(far) > -1e-3 * far.len() {
            continue;
        }
        sharp.push((t0 as u32, Edge { ends, other: b }));
        sharp.push((t1 as u32, Edge { ends, other: a }));
    }
    sharp.sort_by_key(|(t, e)| (*t, e.ends[0].x.to_bits(), e.ends[0].y.to_bits(), e.ends[0].z.to_bits()));
    // each edge goes to its triangle and to the ones around it on the same surface that are in reach
    let mut round: Vec<u32> = Vec::new();
    for (first, e) in sharp {
        round.clear();
        round.push(first);
        let mut i = 0;
        while i < round.len() && round.len() < 64 {
            for n in smooth[round[i] as usize] {
                let near = |n: usize| (0..3).any(|k| gap(at(n, k), at(n, k + 1), e.ends[0], e.ends[1]) < reach);
                if n != u32::MAX && !round.contains(&n) && near(n as usize) {
                    round.push(n);
                }
            }
            i += 1;
        }
        round.iter().for_each(|&t| out[t as usize].push(e));
    }
    for (t, list) in out.iter_mut().enumerate().filter(|(_, l)| l.len() > MAX_EDGES) {
        let far = |e: &Edge| (0..3).map(|k| gap(at(t, k), at(t, k + 1), e.ends[0], e.ends[1])).fold(f32::MAX, f32::min);
        list.sort_by(|a, b| far(a).total_cmp(&far(b)));
        list.truncate(MAX_EDGES);
    }
    out
}

fn axes(m: &Mat4) -> [f32; 3] {
    [0, 1, 2].map(|k| Vec3::new(m.cols[k][0], m.cols[k][1], m.cols[k][2]).len())
}

/// The table: number of triangles, the fixed radius (0 = by size), for each triangle where its list is (0 = none; from the start of
/// the table), then lists: how many, where the size of the mesh is (three sides), and 8 words for each edge.
pub fn pack(scene: &Scene, plan: &InstancedScenePlan, deform: &[bool]) -> Vec<u32> {
    let Some(fixed) = scene.kiln_round else { return Vec::new() };
    let mut words = vec![0u32; 2 + plan.total_tris];
    words[0] = plan.total_tris as u32;
    words[1] = fixed.to_bits();
    for s in &plan.pack_slices {
        let Some(mesh) = scene.meshes.get(s.scene_mesh_idx) else { continue };
        let size = mesh.bounds.max - mesh.bounds.min;
        let (mut reach, mut ext, mut place) = (0.0f32, size, None);
        if let Some(oi) = s.static_obj_idx {
            let b = scene.object_bounds(oi);
            ext = b.max - b.min;
            place = Some(scene.objects[oi].transform);
            reach = radius(fixed, ext.max_elem());
        } else {
            let users = || scene.objects.iter().enumerate().filter(|(_, o)| o.mesh_idx == s.scene_mesh_idx);
            if users().any(|(i, _)| deform.get(i).copied().unwrap_or(false)) {
                continue;
            }
            for (_, o) in users() {
                let a = axes(&o.transform);
                let r = radius(fixed, (size.x * a[0]).max(size.y * a[1]).max(size.z * a[2]));
                reach = reach.max(r / a[0].min(a[1]).min(a[2]).max(1e-9));
            }
        }
        let moved: Vec<Vec3>;
        let turned: Vec<Vec3>;
        let (pos, nor) = match place {
            Some(m) => {
                let inv = m.inverse();
                moved = mesh.positions.iter().map(|p| m.transform_point(*p)).collect();
                turned = mesh.normals.iter().map(|n| Mat4::transform_normal_with_inv(inv, *n).normalize()).collect();
                (&moved[..], &turned[..])
            }
            None => (&mesh.positions[..], &mesh.normals[..]),
        };
        let lists = sharp_edges(pos, nor, &mesh.indices, reach);
        if lists.iter().all(Vec::is_empty) {
            continue;
        }
        let size_at = words.len() as u32;
        words.extend([ext.x, ext.y, ext.z].map(f32::to_bits));
        for (i, list) in lists.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
            words[2 + s.tri_offset + i] = words.len() as u32;
            words.extend([list.len() as u32, size_at]);
            for e in list {
                words.extend(e.ends.iter().flat_map(|p| [p.x, p.y, p.z]).map(f32::to_bits));
                words.extend(e.other.map(crate::upload::kiln_oct_encode));
            }
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box of 2 x 2 x 2 with corners of its own on every face, as exports have them.
    fn cube(at: Vec3) -> (Vec<Vec3>, Vec<Vec3>, Vec<[u32; 3]>) {
        let (mut p, mut n, mut t) = (vec![], vec![], vec![]);
        for axis in 0..3 {
            for s in [-1.0f32, 1.0] {
                let mut to = |u: f32, v: f32| {
                    let mut c = [0.0; 3];
                    (c[axis], c[(axis + 1) % 3], c[(axis + 2) % 3]) = (s, u * s, v);
                    p.push(Vec3::new(c[0], c[1], c[2]) + at);
                };
                [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].iter().for_each(|(u, v)| to(*u, *v));
                let mut d = [0.0; 3];
                d[axis] = s;
                n.extend([Vec3::new(d[0], d[1], d[2]); 4]);
                let b = p.len() as u32 - 4;
                t.extend([[b, b + 1, b + 2], [b, b + 2, b + 3]]);
            }
        }
        (p, n, t)
    }

    #[test]
    fn a_box_has_its_edges_and_a_room_has_none() {
        let (p, n, t) = cube(Vec3::ZERO);
        let e = sharp_edges(&p, &n, &t, 0.01);
        // each triangle has two edges of the box and touches the two others at its corners
        assert!(e.iter().all(|l| l.len() == 4), "{:?}", e.iter().map(Vec::len).collect::<Vec<_>>());
        for (tri, list) in t.iter().zip(&e) {
            let own = n[tri[0] as usize];
            assert!(list.iter().all(|e| e.other.iter().all(|o| o.dot(own).abs() < 1e-6)));
        }
        // turned inside out it is a room: every edge is an inner one
        let inside: Vec<[u32; 3]> = t.iter().map(|v| [v[0], v[2], v[1]]).collect();
        let back: Vec<Vec3> = n.iter().map(|v| *v * -1.0).collect();
        assert!(sharp_edges(&p, &back, &inside, 0.01).iter().all(Vec::is_empty));
        // a box shaded smooth has no sharp edge in its picture, and without normals it has
        let soft: Vec<Vec3> = p.iter().map(|v| v.normalize()).collect();
        assert!(sharp_edges(&p, &soft, &t, 0.01).iter().all(Vec::is_empty));
        assert!(sharp_edges(&p, &[], &t, 0.01).iter().all(|l| l.len() == 4));
        // two boxes side by side do not touch each other's lists
        let (p2, n2, t2) = cube(Vec3::new(5.0, 0.0, 0.0));
        let all: Vec<[u32; 3]> = t.iter().copied().chain(t2.iter().map(|v| v.map(|i| i + p.len() as u32))).collect();
        let e = sharp_edges(&[p, p2].concat(), &[n, n2].concat(), &all, 0.01);
        assert!(e.iter().all(|l| l.len() == 4));
    }

    #[test]
    fn a_line_piece_knows_its_distance() {
        let v = Vec3::new;
        assert!((gap(v(0.0, 0.0, 0.0), v(1.0, 0.0, 0.0), v(0.5, 1.0, 0.0), v(0.5, 3.0, 0.0)) - 1.0).abs() < 1e-6);
        assert!((gap(v(0.0, 0.0, 0.0), v(1.0, 0.0, 0.0), v(2.0, 1.0, 0.0), v(3.0, 1.0, 0.0)) - 2f32.sqrt()).abs() < 1e-6);
        assert!(gap(v(0.0, 0.0, 0.0), v(1.0, 0.0, 0.0), v(0.5, -1.0, 0.0), v(0.5, 1.0, 0.0)) < 1e-6);
    }
}

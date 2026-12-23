//! kiln patch k174: leaves, litter and paper of many models are two sheets at one place, wound both ways, that share one normal.
//!
//! Which of the two a ray meets is up to the card, and on the sheet wound against its normal the light was reckoned from the
//! far side: dark, and not the same on every card. Here the sheet that is wound against its normals is turned round, so that
//! both are one and the same triangle. A triangle without such a partner stays as it is: in the fold of a bent body some are
//! turned over, and lit from the side of the eye they were bright specks in a dark crease.
use jolteon_ir::{Mesh, Vec3};
use std::collections::HashMap;

/// 1: all three normals are on the side the triangle is wound to, -1: on the other side, 0: neither.
fn side(m: &Mesh, t: [u32; 3]) -> i8 {
    let [Some(a), Some(b), Some(c)] = t.map(|i| m.positions.get(i as usize).copied()) else { return 0 };
    let wound = (b - a).cross(c - a);
    let d = t.map(|i| m.normals[i as usize].dot(wound));
    if d.iter().all(|d| *d > 0.0) {
        1
    } else if d.iter().all(|d| *d < 0.0) {
        -1
    } else {
        0
    }
}

/// The three points of a triangle, whatever its first one and its winding.
fn place(m: &Mesh, t: [u32; 3]) -> [[u32; 3]; 3] {
    let bits = |v: Vec3| [v.x, v.y, v.z].map(|x| (x + 0.0).to_bits()); // + 0.0: -0 and 0 are one place
    let mut p = t.map(|i| bits(m.positions[i as usize]));
    p.sort_unstable();
    p
}

/// Turns the triangles round that are wound against their normals and lie on one that is wound with its own.
pub(crate) fn turn_twins(m: &mut Mesh) {
    if m.normals.len() != m.positions.len() {
        return;
    }
    let sides: Vec<i8> = m.indices.iter().map(|t| side(m, *t)).collect();
    // most meshes have none: then this is all it costs
    let mut found: HashMap<_, bool> = m.indices.iter().zip(&sides).filter(|(_, s)| **s < 0).map(|(t, _)| (place(m, *t), false)).collect();
    if found.is_empty() {
        return;
    }
    for (t, _) in m.indices.iter().zip(&sides).filter(|(_, s)| **s > 0) {
        if let Some(f) = found.get_mut(&place(m, *t)) {
            *f = true;
        }
    }
    for i in (0..sides.len()).filter(|i| sides[*i] < 0) {
        if found[&place(m, m.indices[i])] {
            m.indices[i].swap(1, 2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square with its normals up and the triangles `t`; a third of it lies apart, on points of its own.
    fn turned(t: &[[u32; 3]]) -> Vec<[u32; 3]> {
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| Vec3::new(x, y, -0.0));
        let again = corners.map(|p| Vec3::new(p.x, p.y, 0.0));
        let positions = [corners, again].concat();
        let mut m = Mesh { normals: vec![Vec3::Z; positions.len()], positions, indices: t.to_vec(), ..Mesh::default() };
        turn_twins(&mut m);
        m.indices
    }

    #[test]
    fn the_twin_wound_against_its_normals_is_turned() {
        // in both orders, on the same points or on others at the same place, whatever its first corner is
        assert_eq!(turned(&[[0, 1, 2], [0, 2, 1]]), [[0, 1, 2], [0, 1, 2]]);
        assert_eq!(turned(&[[0, 2, 1], [0, 1, 2]]), [[0, 1, 2], [0, 1, 2]]);
        assert_eq!(turned(&[[0, 1, 2], [6, 5, 4]]), [[0, 1, 2], [6, 4, 5]]);
    }

    #[test]
    fn a_triangle_without_a_twin_stays() {
        // turned over in a fold, beside a neighbour that is not; a sheet that is wound the wrong way as a whole
        for t in [vec![[0, 1, 2], [0, 3, 2]], vec![[0, 2, 1], [0, 3, 2]], vec![[0, 1, 2], [0, 2, 3]]] {
            assert_eq!(turned(&t), t);
        }
    }

    #[test]
    fn two_sheets_with_a_normal_each_stay() {
        let up = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]].map(|[x, y]| Vec3::new(x, y, 0.0));
        let (n, t) = ([[Vec3::Z; 3], [-Vec3::Z; 3]].concat(), vec![[0, 1, 2], [3, 5, 4]]);
        let mut m = Mesh { positions: [up, up].concat(), normals: n, indices: t.clone(), ..Mesh::default() };
        turn_twins(&mut m);
        assert_eq!(m.indices, t);
    }
}

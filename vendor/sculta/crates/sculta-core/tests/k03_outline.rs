//! Kiln k03: one thin helper triangle of a flat face does not shrink every bevel of a solid.
use sculta_core::boolean::{boolean_op, BoolOp};
use sculta_core::invariants::MeshInvariants;
use sculta_core::math::Vec3;
use sculta_core::mesh::PolyMesh;
use sculta_core::ops::bevel_edges_with_warning;
use sculta_core::primitives::{make_box, make_cylinder};
use sculta_core::selector::EdgeSelector;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The triangles of each plane as one face, as Kiln hands a solid over.
fn flat_faces(m: &PolyMesh) -> PolyMesh {
    let mut planes: BTreeMap<[i64; 4], Vec<usize>> = BTreeMap::new();
    for (fi, f) in m.faces.iter().enumerate() {
        let n = m.face_normal(fi);
        let d = n.dot(m.verts[f.verts[0]]);
        let key = [n.x, n.y, n.z, d].map(|x| (x * 1e5).round() as i64);
        planes.entry(key).or_default().push(fi);
    }
    let mut out = PolyMesh::new();
    m.verts.iter().for_each(|v| {
        out.add_vert(*v);
    });
    for fs in planes.values() {
        let mut sides: HashSet<(usize, usize)> = HashSet::new();
        for &fi in fs {
            let v = &m.faces[fi].verts;
            for i in 0..v.len() {
                let (a, b) = (v[i], v[(i + 1) % v.len()]);
                if !sides.remove(&(b, a)) {
                    sides.insert((a, b));
                }
            }
        }
        let next: HashMap<usize, usize> = sides.iter().copied().collect();
        assert_eq!(next.len(), sides.len(), "an outline touches itself");
        let mut left: Vec<usize> = next.keys().copied().collect();
        left.sort_unstable();
        while let Some(&start) = left.first() {
            let mut ring = vec![start];
            while next[ring.last().unwrap()] != start {
                ring.push(next[ring.last().unwrap()]);
            }
            left.retain(|v| !ring.contains(v));
            out.add_face(ring, 0, None);
        }
    }
    out
}

#[test]
fn a_bevel_after_a_union_keeps_its_width() {
    let mut post = make_cylinder(0.2, 1.0, 64, 0);
    post.translate(Vec3::new(0.0, 0.0, 0.5));
    let mut arm = make_box(0.8, 0.2, 0.2, 0);
    arm.translate(Vec3::new(0.0, 0.0, 0.9));
    let m = boolean_op(&post, &arm, BoolOp::Union, None, 1).unwrap();
    let m = flat_faces(&m);
    let before = MeshInvariants::compute(&m);
    let sel = EdgeSelector::Sharp { min_deg: 30.0 };
    // one step of the round post beside the arm is 6.7 mm: 5 mm fits, 20 mm would fold it
    let bevel = |w: f64| {
        let (b, warn) = bevel_edges_with_warning(&m, &sel, w, 3, 1).unwrap();
        let after = MeshInvariants::compute(&b);
        assert_eq!((after.boundary_edges, after.non_manifold_edges), (0, 0));
        (before.signed_volume - after.signed_volume, warn)
    };
    let (small, _) = bevel(0.005);
    let (large, warn) = bevel(0.02);
    let got: f64 = warn
        .as_deref()
        .and_then(|w| {
            w.split("clamped to ")
                .nth(1)?
                .split(' ')
                .next()?
                .parse()
                .ok()
        })
        .unwrap_or(0.02);
    println!("{small:.7} {large:.7} {got}");
    assert!(got > 0.007, "{warn:?}");
    // a round edge takes the square of its width: a sliver of a bevel would take next to nothing
    assert!(small > 1e-5 && large > 2.0 * small, "{small} {large}");
}

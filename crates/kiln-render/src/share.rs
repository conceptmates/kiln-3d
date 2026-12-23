//! Copies in other colours share one shape. glTF binds a material to a mesh, so an object with its own materials
//! reaches us as a copy of the mesh; here copies that differ in material alone become one mesh and a material per
//! object, and the GPU keeps one set of vertices and one BLAS for all of them.
use crate::source::SceneSnapshot;
use jolteon_ir::{Mesh, Scene};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

fn hash(m: &Mesh) -> u64 {
    let mut h = m.positions.len() as u64 ^ (m.indices.len() as u64) << 32;
    let mut add = |x: u64| h = (h ^ x).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
    for p in &m.positions {
        add(u64::from(p.x.to_bits()) << 32 | u64::from(p.y.to_bits()));
        add(u64::from(p.z.to_bits()));
    }
    for t in &m.indices {
        add(u64::from(t[0]) << 32 | u64::from(t[1]));
        add(u64::from(t[2]));
    }
    h
}

fn same(a: &Mesh, b: &Mesh) -> bool {
    a.positions == b.positions
        && a.indices == b.indices
        && a.normals == b.normals
        && a.uvs == b.uvs
        && a.tangents == b.tangents
        && a.colors == b.colors
}

/// The one material of a mesh.
fn one(m: &Mesh) -> Option<u32> {
    let f = *m.tri_materials.first()?;
    m.tri_materials.iter().all(|x| *x == f).then_some(f)
}

/// Point objects at the first mesh of the same shape; meshes keep their numbers, unused ones are emptied. Skinned and
/// morphing meshes stay as they are. Returns how many meshes went.
pub(crate) fn share(snap: &mut SceneSnapshot) -> usize {
    let s = &mut snap.scene;
    let deform = snap.deform.meshes.iter();
    let own: HashSet<usize> = deform.map(|m| s.objects[m.object].mesh_idx).collect();
    merge(s, &own)
}

fn merge(s: &mut Scene, own: &HashSet<usize>) -> usize {
    let mut first: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut to: HashMap<usize, (usize, u32)> = HashMap::new();
    for (i, m) in s.meshes.iter().enumerate() {
        // small ones gain nothing
        if m.indices.len() < 64 || own.contains(&i) {
            continue;
        }
        let Some(mat) = one(m) else { continue };
        let v = first.entry(hash(m)).or_default();
        match v.iter().find(|j| same(&s.meshes[**j], m)) {
            Some(j) => {
                to.insert(i, (*j, mat));
            }
            None => v.push(i),
        }
    }
    for o in &mut s.objects {
        if let Some((j, mat)) = to.get(&o.mesh_idx) {
            o.mesh_idx = *j;
            o.material_override.get_or_insert(*mat);
        }
    }
    for i in to.keys() {
        s.meshes[*i] = Arc::new(Mesh {
            name: s.meshes[*i].name.clone(),
            ..Mesh::default()
        });
    }
    to.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolteon_ir::{SceneObject, Vec3};

    fn strip(mat: u32, z: f32) -> Arc<Mesh> {
        let n = 100;
        Arc::new(Mesh {
            positions: (0..n + 2)
                .map(|i| Vec3::new(i as f32, (i % 2) as f32, z))
                .collect(),
            indices: (0..n).map(|i| [i, i + 1, i + 2]).collect(),
            tri_materials: vec![mat; n as usize],
            ..Mesh::default()
        })
    }

    #[test]
    fn copies_in_other_materials_become_one_mesh() {
        // two colours of one shape, another shape, and one that moves on its own
        let mut s = Scene {
            meshes: vec![strip(1, 0.0), strip(2, 0.0), strip(2, 1.0), strip(3, 0.0)],
            ..Scene::default()
        };
        for i in 0..4 {
            s.objects.push(SceneObject::new(i, "o", i as usize));
        }
        assert_eq!(merge(&mut s, &HashSet::from([3])), 1);
        let on: Vec<_> = s
            .objects
            .iter()
            .map(|o| (o.mesh_idx, o.material_override))
            .collect();
        assert_eq!(on, [(0, None), (0, Some(2)), (2, None), (3, None)]);
        assert!(s.meshes[1].indices.is_empty());
    }
}

//! Bounding boxes only (no BVH, no vertex arrays for glTF meshes): world AABBs of mesh objects
//! for layout tools (plugins, align / scatter) that need bounds but not ray queries.
use crate::glb::Assets;
use crate::load;
use kiln_ir::math::{mat4_point, Mat4};
use kiln_ir::{Id, MeshSrc, ObjKind, Scene};
use std::collections::HashMap;

/// An axis-aligned box `[min, max]` in metres (Z-up).
pub type Aabb = [[f64; 3]; 2];

/// Local bounds of a mesh source: glTF accessor min/max, built primitives, inline positions.
fn local(assets: &mut Assets, src: &MeshSrc) -> Option<[[f32; 3]; 2]> {
    let of = |pts: &mut dyn Iterator<Item = [f32; 3]>| {
        pts.fold(None, |acc: Option<[[f32; 3]; 2]>, v| {
            let mut o = acc.unwrap_or([v, v]);
            for k in 0..3 {
                o[0][k] = o[0][k].min(v[k]);
                o[1][k] = o[1][k].max(v[k]);
            }
            Some(o)
        })
    };
    match src {
        MeshSrc::Ref(r) => load::mesh_bounds(assets, r).ok().flatten(),
        MeshSrc::Prim(p) => {
            let d = crate::prim::build(p);
            of(&mut d.prims.iter().flat_map(|p| p.positions.iter().copied()))
        }
        MeshSrc::Inline(d) => of(&mut d.prims.iter().flat_map(|p| p.positions.iter().copied())),
    }
}

/// World AABB of each visible mesh object, from `world` matrices (e.g.
/// [`Scene::world_matrices`] for the rest pose, or an animation pose). Rest geometry: skins and
/// morph targets are not applied. Objects whose mesh cannot be read are left out.
///
/// ```
/// use kiln_ir::*;
/// let mut s = Scene::new("s");
/// let m = s.alloc_id();
/// s.meshes.push(Mesh { id: m, name: "box".into(), src: MeshSrc::Prim(Prim::Cube { size: 2.0 }), mats: vec![], targets: vec![], extras: Extras::new() });
/// let mut o = Object::new(Id(0), "Box");
/// o.kind = ObjKind::Mesh(MeshInst { mesh: m, skin: None, morph: vec![], outline: None });
/// o.xf.pos = [0.0, 0.0, 1.0];
/// let id = s.add_object(o);
/// let mut a = kiln_io::glb::Assets::new(".");
/// let b = kiln_io::bounds::bounds_with(&s, &mut a, &s.world_matrices());
/// assert_eq!(b[&id], [[-1.0, -1.0, 0.0], [1.0, 1.0, 2.0]]);
/// ```
pub fn bounds_with(s: &Scene, assets: &mut Assets, world: &HashMap<Id, Mat4>) -> HashMap<Id, Aabb> {
    bounds_list(s, assets, world).into_iter().collect()
}

/// [`bounds_with`] in the order of the objects.
pub(crate) fn bounds_list(s: &Scene, assets: &mut Assets, world: &HashMap<Id, Mat4>) -> Vec<(Id, Aabb)> {
    let mut cache: HashMap<Id, Option<[[f32; 3]; 2]>> = HashMap::new();
    let mut out = vec![];
    let files = s.meshes.iter().filter_map(|m| match &m.src {
        MeshSrc::Ref(r) => Some(r.file.as_str()),
        _ => None,
    });
    assets.open(&files.collect::<Vec<_>>());
    for o in s.objects.iter().filter(|o| o.visible) {
        let ObjKind::Mesh(mi) = &o.kind else { continue };
        let lb = *cache
            .entry(mi.mesh)
            .or_insert_with(|| s.mesh(mi.mesh).and_then(|m| local(assets, &m.src)));
        let (Some(lb), Some(w)) = (lb, world.get(&o.id)) else {
            continue;
        };
        let mut bb: Option<Aabb> = None;
        for corner in 0..8 {
            let p = [0, 1, 2].map(|k| lb[(corner >> k) & 1][k] as f64);
            let v = mat4_point(w, p);
            let b = bb.get_or_insert([v, v]);
            for k in 0..3 {
                b[0][k] = b[0][k].min(v[k]);
                b[1][k] = b[1][k].max(v[k]);
            }
        }
        if let Some(b) = bb {
            out.push((o.id, b));
        }
    }
    out
}

/// [`bounds_with`] at the rest pose, assets resolved against `dir`.
///
/// ```
/// let s = kiln_ir::Scene::new("s");
/// assert!(kiln_io::bounds::bounds(&s, std::path::Path::new(".")).is_empty());
/// ```
pub fn bounds(s: &Scene, dir: &std::path::Path) -> HashMap<Id, Aabb> {
    let mut a = Assets::new(dir);
    bounds_with(s, &mut a, &s.world_matrices())
}

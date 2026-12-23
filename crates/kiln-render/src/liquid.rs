//! Liquid (`liquid` lines): the surface of the current frame, written into a mesh with room for the largest one.
use crate::source::SceneSnapshot;
use jolteon_gpu::upload::{kiln_oct_encode, GpuVertex, KILN_WHITE};
use jolteon_gpu::ResidentScene;
use jolteon_ir::{Mesh, Vec2, Vec3, LOBE_CLEAR_SHADOW};
use kiln_io::liquid::Flow;
use std::sync::Arc;

/// A liquid and the renderer's object that stands for it.
pub(crate) struct Bound {
    flow: Flow,
    pub object: usize,
    /// The renderer's objects of real glass it touches, and the film that `fast` draws in place of each.
    pub films: Vec<(usize, usize)>,
    /// Its material when light goes through it and nothing else has it.
    clear: Option<usize>,
}

impl Bound {
    /// Whether the surface on the GPU is the one of `f`.
    pub fn is(&self, f: &Flow) -> bool {
        self.flow.same(f)
    }

    /// The object of the scene that holds its surface.
    pub fn surface(&self) -> kiln_ir::Id {
        self.flow.object
    }

    /// The object of its `liquid` line.
    pub fn line(&self) -> kiln_ir::Id {
        self.flow.line
    }
}

/// Smallest side of the box of a liquid, m. `fast` lets a bent ray leave this far on; with the whole box, jug and glass and
/// all, it came out under the table, and a puddle is thin.
const THIN: f32 = 0.0002;

/// Give every liquid that is seen room for the quads of its largest frame.
pub(crate) fn bind(snap: &mut SceneSnapshot, all: Vec<Flow>, objects_of: impl Fn(kiln_ir::Id) -> Vec<usize>) -> Vec<Bound> {
    let mut out = vec![];
    for flow in all {
        snap.warnings.extend(flow.note.clone());
        let Some(&object) = objects_of(flow.object).first() else { continue };
        if !snap.scene.objects[object].visible {
            continue; // hidden all the time: it has no place on the GPU
        }
        let films: Vec<(usize, usize)> = flow.films.iter().flat_map(|(g, f)| objects_of(*g).into_iter().zip(objects_of(*f))).collect();
        let s = &mut snap.scene;
        for &(g, f) in &films {
            s.objects[f].id = s.objects[g].id; // one thing in the picture's masks
            (snap.dynamic[g], snap.dynamic[f]) = (true, true);
        }
        let old = &s.meshes[s.objects[object].mesh_idx];
        let mut bounds = old.bounds;
        let mat = old.tri_materials.first().map_or(0, |m| *m as usize);
        let alone = s.meshes.iter().filter(|m| m.tri_materials.iter().any(|t| *t as usize == mat)).count() == 1 && s.objects.iter().all(|o| o.material_override != Some(mat as u32));
        let clear = s.materials.get(mat).filter(|m| alone && m.pbr.transmission_weight >= 0.5).map(|_| mat);
        if let Some(m) = clear {
            s.materials[m].pbr.flags |= LOBE_CLEAR_SHADOW; // the renderer has to know at the start that it can be
        }
        let mid = (bounds.min.x + bounds.max.x) * 0.5;
        (bounds.min.x, bounds.max.x) = (mid - 0.5 * THIN, mid + 0.5 * THIN);
        let n = flow.frames.iter().map(|f| f.quads.len()).max().unwrap_or(0).max(1);
        let m = Mesh {
            name: old.name.clone(),
            positions: vec![Vec3::ZERO; 4 * n],
            normals: vec![Vec3::Z; 4 * n],
            uvs: vec![Vec2::default(); 4 * n],
            indices: (0..n as u32).flat_map(|q| [[4 * q, 4 * q + 1, 4 * q + 2], [4 * q, 4 * q + 2, 4 * q + 3]]).collect(),
            tri_materials: vec![mat as u32; 2 * n],
            bounds,
            ..Mesh::default()
        };
        s.objects[object].mesh_idx = s.meshes.len();
        s.meshes.push(Arc::new(m));
        s.mesh_convex_edges.resize_with(s.meshes.len(), Default::default);
        snap.dynamic[object] = true;
        out.push(Bound { flow, object, films, clear });
    }
    out
}

/// Show the films in `fast` and the real glass in `pt`, as far as the glass is to be seen.
pub(crate) fn show(all: &[Bound], r: &mut ResidentScene, scene: &jolteon_ir::Scene, fast: bool) -> Result<(), String> {
    all.iter().flat_map(|b| &b.films).try_for_each(|&(g, f)| {
        let seen = scene.objects[g].visible;
        r.set_object_visible(g, seen && !fast)?;
        r.set_object_visible(f, seen && fast)
    })
}

/// Whether [`show`] or [`light`] make a difference between the modes.
pub(crate) fn differs(all: &[Bound]) -> bool {
    all.iter().any(|b| b.clear.is_some() || !b.films.is_empty())
}

/// In `fast` light goes straight through clear liquid: its bent rays bring none, so a puddle would lie in its own shadow.
/// `pt` finds the way by itself.
pub(crate) fn light(all: &[Bound], scene: &mut jolteon_ir::Scene, fast: bool) {
    for m in all.iter().filter_map(|b| b.clear) {
        let flags = &mut scene.materials[m].pbr.flags;
        *flags = if fast { *flags | LOBE_CLEAR_SHADOW } else { *flags & !LOBE_CLEAR_SHADOW };
    }
}

/// Write the surfaces of `frame`.
pub(crate) fn write(all: &[Bound], r: &mut ResidentScene, scene: &jolteon_ir::Scene, frame: f64) -> Result<(), String> {
    for b in all {
        // the object's own space (glTF's axes)
        let inv = scene.objects[b.object].transform.inverse();
        let f = b.flow.at(frame);
        let corner = |i: u32| {
            let (p, n) = (f.pos[i as usize], f.normal[i as usize]);
            let p = inv.transform_point(Vec3::new(p[0], p[1], p[2]));
            let n = inv.transform_vector(Vec3::new(n[0], n[1], n[2]));
            GpuVertex { pos_u: [p.x, p.y, p.z, 0.0], attr: [kiln_oct_encode(n), 0, 0, KILN_WHITE] }
        };
        r.write_particle_quads(b.object, |out| {
            out.as_chunks_mut::<4>().0.iter_mut().zip(&f.quads).for_each(|(o, q)| *o = q.map(corner));
            Ok(f.quads.len())
        })
        .map_err(|e| format!("liquid '{}': {e}", b.flow.name))?;
    }
    Ok(())
}

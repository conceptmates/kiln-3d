//! Liquid (`liquid` lines): the surface of the current frame, written into a mesh with room for the largest one.
use crate::motion::{Around, Thing};
use crate::source::SceneSnapshot;
use jolteon_gpu::upload::{kiln_oct_encode, GpuVertex, KILN_WHITE};
use jolteon_gpu::{GpuContext, ResidentScene};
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
        let n = flow.frames.most().max(1);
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

/// Moves smaller than this within a shutter are none, m: still water trembles a little.
const STILL: f32 = 0.0002;

fn v3(v: &[f32; 3]) -> Vec3 {
    Vec3::new(v[0], v[1], v[2])
}

/// Places (opening, middle, closing) of at most `max` points of each surface in a shutter of `len` seconds, where one moves.
pub(crate) fn paths(all: &[Bound], frame: f64, len: f64, max: usize) -> Result<Vec<[Vec3; 3]>, String> {
    let mut out = vec![];
    for b in all {
        let f = b.flow.at(frame).map_err(|e| e.to_string())?;
        let every = f.pos.len().div_ceil(max).max(1);
        out.extend(f.pos.iter().zip(&f.vel).step_by(every).filter_map(|(p, v)| {
            let (p, d) = (v3(p), v3(v) * (0.5 * len as f32));
            (2.0 * d.len() > STILL).then(|| [p - d, p, p + d])
        }));
    }
    Ok(out)
}

/// Let every point of the surfaces of `frame`, just written, move on its way while the shutter is open for `len` seconds.
pub(crate) fn blur(ctx: &GpuContext, all: &[Bound], r: &mut ResidentScene, scene: &jolteon_ir::Scene, frame: f64, len: f64) -> Result<(), String> {
    for b in all {
        let f = b.flow.at(frame).map_err(|e| e.to_string())?;
        if !f.vel.iter().any(|v| v3(v).len() * len as f32 > STILL) {
            continue; // at rest: its tree stays as it is
        }
        let inv = scene.objects[b.object].transform.inverse();
        let step = |i: &u32| {
            let d = f.vel.get(*i as usize).map_or(Vec3::ZERO, |v| inv.transform_vector(v3(v) * (0.5 * len as f32)));
            [[d.x, d.y, d.z, 0.0]; 2]
        };
        let steps: Vec<_> = f.quads.iter().flatten().map(step).collect();
        r.set_quad_steps(ctx, b.object, 1, &steps)?;
    }
    Ok(())
}

/// The surfaces of `frame` as things that change (`render still=auto`), behind `things`, those of the renderer's objects: a
/// liquid stays where it is and only its mesh is another one. The glass it touches shows it bent, so all of that changes too.
/// While the shutter is `open` (seconds) its points move on ([`blur`]).
pub(crate) fn changes(all: &[Bound], things: &mut Vec<Thing>, around: &Around<'_>, frame: f64, open: f64) -> Result<(), String> {
    use std::hash::{Hash, Hasher};
    for b in all {
        let f = b.flow.at(frame).map_err(|e| e.to_string())?;
        let mut key = std::hash::DefaultHasher::new();
        // hidden by its keys it has no box, and does not change
        let n = if things.get(b.object).is_some_and(|t| t.rect.is_some()) { f.pos.len() } else { 0 };
        let ends = f.pos[..n].iter().enumerate().flat_map(|(i, p)| {
            let d = f.vel.get(i).map_or(Vec3::ZERO, v3) * (0.5 * open as f32);
            [v3(p) - d, v3(p) + d]
        });
        ends.clone().flat_map(|p| p.to_array()).for_each(|v| v.to_bits().hash(&mut key));
        let state = key.finish();
        let rect = ends.fold(None, |r, p| Some(around.with(r, p)));
        let glass: Vec<Thing> = b.films.iter().filter_map(|(g, _)| Some(Thing { state, rect: things.get(*g)?.rect })).collect();
        things.push(Thing { state, rect });
        things.extend(glass);
    }
    Ok(())
}

/// Write the surfaces of `frame`.
pub(crate) fn write(all: &[Bound], r: &mut ResidentScene, scene: &jolteon_ir::Scene, frame: f64) -> Result<(), String> {
    for b in all {
        // the object's own space (glTF's axes)
        let inv = scene.objects[b.object].transform.inverse();
        let f = b.flow.at(frame).map_err(|e| e.to_string())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `render still=auto`: another surface is another state, of the liquid and of the glass around it; hidden it has none.
    #[test]
    fn a_surface_that_changes_is_another_state() {
        let dir = std::env::temp_dir().join(format!("kiln-liquid-changes-{}", std::process::id()));
        let s = kiln_lang::parse("kiln 1\nscene s\ntimeline fps=24 frames=0..3\nliquid W pos=0,0,0.2 pour=0.01 time=0,0.1 drops=1000\n").unwrap();
        let mut a = kiln_io::glb::Assets::new(&dir);
        kiln_io::phys::lowered_all(&s, &mut a).unwrap();
        let all = [Bound { flow: a.liquid.remove(0), object: 0, films: vec![(1, 2)], clear: None }];
        let cam = jolteon_ir::Camera::default();
        let glass = Some([1.0, 2.0, 3.0, 4.0]);
        let open = |frame: f64, seen: bool, open: f64| {
            let mut t = vec![Thing { state: 0, rect: seen.then_some([0.0; 4]) }, Thing { state: 0, rect: glass }];
            changes(&all, &mut t, &Around::new(&cam, 100, 100), frame, open).unwrap();
            t.split_off(2)
        };
        let at = |frame, seen| open(frame, seen, 0.0);
        let (one, two) = (at(1.0, true), at(2.0, true));
        assert!(one.len() == 2 && one[0].rect.is_some() && one[1].rect == glass);
        assert!(one[0].state != two[0].state && one[1].state != two[1].state);
        assert_eq!(one, at(1.0, true));
        assert_eq!(at(1.0, false), at(2.0, false));
        assert!(at(1.0, false)[0].rect.is_none());
        // it falls while the shutter is open
        assert!(open(3.0, true, 0.02)[0].state != at(3.0, true)[0].state);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

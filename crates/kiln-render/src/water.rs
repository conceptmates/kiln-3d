//! Seas on the GPU: the mesh of each is written anew for every time and camera (`kiln-water` makes its points), into
//! the vertices of the object that stands for it.

use crate::error::{input_err, Result};
use crate::source::SceneSnapshot;
use jolteon_gpu::upload::{kiln_oct_encode, GpuVertex};
use jolteon_gpu::ResidentScene;
use jolteon_ir::{Camera, Mesh, Vec3};
use kiln_io::cloud::{pack_look, pack_rgb};
use kiln_io::water::SeaHost;
use kiln_water::sheet::{Eye, Grid, Sea};
use rayon::prelude::*;
use std::sync::Arc;

/// A sea and the snapshot object that holds its mesh.
pub(crate) struct Bound {
    /// What it was made from.
    pub(crate) from: SeaHost,
    pub(crate) object: usize,
    grid: Grid,
    sea: Sea,
    /// The object that holds the quads of its spray, and room for how many.
    pub(crate) spray: Option<(usize, usize)>,
}

/// Give every sea its mesh in the snapshot. `objects_of` = the snapshot objects of an IR object.
pub(crate) fn bind(
    snap: &mut SceneSnapshot,
    seas: Vec<SeaHost>,
    objects_of: impl Fn(kiln_ir::Id) -> Vec<usize>,
) -> Vec<Bound> {
    let mut out = vec![];
    for h in seas {
        // (hidden all the time: it has no place on the card)
        let Some(object) = objects_of(h.host).first().copied().filter(|o| snap.scene.objects[*o].visible) else {
            continue;
        };
        let w = &h.water;
        let s = &mut snap.scene;
        let old = &s.meshes[s.objects[object].mesh_idx];
        let mat = old.tri_materials.first().copied().unwrap_or(0);
        let grid = Grid::new(w.detail);
        let n = grid.points();
        let indices = grid.triangles();
        let mesh = Mesh {
            name: old.name.clone(),
            positions: vec![Vec3::ZERO; n],
            tri_materials: vec![mat; indices.len()],
            indices,
            bounds: old.bounds,
            ..Mesh::default()
        };
        s.objects[object].mesh_idx = s.meshes.len();
        s.meshes.push(Arc::new(mesh));
        s.mesh_convex_edges
            .resize_with(s.meshes.len(), Default::default);
        snap.dynamic[object] = true;
        // jolteon k110: absorption as a colour one metre deep, scattering in the subsurface slot with weight -1
        let (absorb, scatter) = w.color.medium();
        let (absorb, scatter) = (w.absorb.unwrap_or(absorb), w.scatter.unwrap_or(scatter));
        if let Some(m) = s.materials.get_mut(mat as usize) {
            m.pbr.transmission_color = absorb.map(|a| (-a.min(4.0)).exp());
            m.pbr.transmission_depth = 1.0;
            m.textures.kiln_sss = [scatter[0], scatter[1], scatter[2], -1.0, 0.6];
        }
        let mut sea = kiln_io::water::sea(w);
        sea.hulls = h.hulls.clone();
        let spray = h.spray.and_then(|id| {
            let oi = *objects_of(id).first()?;
            let n = sea.most_spray().max(1);
            crate::particles::quad_mesh(snap, oi, n);
            Some((oi, n))
        });
        out.push(Bound {
            from: h,
            object,
            grid,
            sea,
            spray,
        });
    }
    out
}

fn eye(c: &Camera, aspect: f32) -> Eye {
    let f = (c.target - c.pos).normalize();
    let v = (c.fov_y_deg.to_radians() * 0.5).tan();
    let half = match c.projection {
        jolteon_ir::CameraProjection::Perspective => {
            (v * v * (1.0 + aspect * aspect)).sqrt().atan()
        }
        _ => std::f32::consts::PI, // parallel rays and panoramas: all around
    };
    Eye {
        pos: [c.pos.x, c.pos.y, c.pos.z],
        fwd: [f.x, f.y, f.z],
        half,
    }
}

/// Let go of the meshes of `objects`; their names and bounds stay.
pub(crate) fn forget(s: &mut jolteon_ir::Scene, objects: &[usize]) {
    if objects.is_empty() {
        return;
    }
    for &o in objects {
        let m = &mut s.meshes[s.objects[o].mesh_idx];
        *m = Arc::new(Mesh {
            name: m.name.clone(),
            bounds: m.bounds,
            tri_materials: m.tri_materials.first().copied().into_iter().collect(),
            ..Mesh::default()
        });
    }
    jolteon_gpu::give_back_memory();
}

/// Places (opening, middle, closing) of some water and drops in a shutter of `len` seconds around `time`.
pub(crate) fn paths(all: &[Bound], time: f64, len: f64, cam: &Camera, aspect: f32) -> Vec<[Vec3; 3]> {
    let v = |p: [f32; 3]| Vec3::new(p[0], p[1], p[2]);
    let mut out = vec![];
    for b in all {
        let pts = b.sea.at(time).mesh(Grid { cols: 60, rows: 60 }, eye(cam, aspect));
        let (from, to) = (b.sea.at(time - 0.5 * len).places(&pts), b.sea.at(time + 0.5 * len).places(&pts));
        out.extend(pts.iter().zip(from.iter().zip(&to)).map(|(p, (a, c))| [v(*a), v(p.pos), v(*c)]));
        let h = 0.5 * len as f32;
        let some = b.sea.spray(time);
        out.extend(some.iter().step_by(some.len() / 2000 + 1).map(|d| [v(d.pos) - v(d.vel) * h, v(d.pos), v(d.pos) + v(d.vel) * h]));
    }
    out
}

/// Write the seas of `time` (seconds) as `cam` sees them. With a `shutter` (seconds) water and drops get their steps
/// for [`ResidentScene::move_particles`] too; the caller has cleared the old ones.
#[allow(clippy::too_many_arguments)]
pub(crate) fn update(
    ctx: &jolteon_gpu::GpuContext,
    all: &[Bound],
    r: &mut ResidentScene,
    scene: &jolteon_ir::Scene,
    time: f64,
    shutter: Option<f64>,
    cam: &Camera,
    aspect: f32,
) -> Result<()> {
    let half = shutter.map(|s| 0.5 * s);
    let flat = |v: Vec3| [v.x, v.y, v.z, 0.0];
    for b in all {
        let t = std::time::Instant::now();
        let pts = b.sea.at(time).mesh(b.grid, eye(cam, aspect));
        crate::particles::split("sea", t);
        let inv = scene.objects[b.object].transform.inverse();
        r.write_particle_quads(b.object, |out| {
            if out.len() != pts.len() {
                return Err(format!("{} points for {} vertices", pts.len(), out.len()));
            }
            out.par_iter_mut()
                .zip(&pts)
                .with_min_len(4096)
                .for_each(|(o, p)| {
                    let q = inv.transform_point(Vec3::new(p.pos[0], p.pos[1], p.pos[2]));
                    let n = inv.transform_vector(Vec3::new(p.normal[0], p.normal[1], p.normal[2]));
                    *o = GpuVertex {
                        pos_u: [q.x, q.y, q.z, p.rest[0]],
                        attr: [
                            kiln_oct_encode(n),
                            p.rest[1].to_bits(),
                            p.rough.to_bits(),
                            p.foam.to_bits(),
                        ],
                    };
                });
            Ok(b.grid.cols * (b.grid.rows - 1))
        })
        .map_err(|e| input_err(format!("water '{}': {e}", b.from.name)))?;
        r.cut_triangles(b.object, &b.grid.holes(&pts)).map_err(input_err)?;
        if let Some(h) = half {
            // the shutter is short: straight on, as fast as in its second half
            let to = b.sea.at(time + h).places(&pts);
            let steps: Vec<_> = pts
                .par_iter()
                .zip(&to)
                .with_min_len(4096)
                .map(|(p, q)| {
                    [flat(inv.transform_vector(Vec3::new(q[0] - p.pos[0], q[1] - p.pos[1], q[2] - p.pos[2]))); 2]
                })
                .collect();
            r.set_quad_steps(ctx, b.object, 1, &steps).map_err(input_err)?;
        }
        crate::particles::split("sea+upload", t);
        let Some((oi, room)) = b.spray else { continue };
        let drops = b.sea.spray(time);
        let inv = scene.objects[oi].transform.inverse();
        let (white, v) = (pack_rgb([0.94; 3]), crate::particles::view(cam));
        r.write_particle_quads(oi, |out| {
            let n = drops.len().min(room).min(out.len() / 4);
            out.par_chunks_mut(4).zip(&drops[..n]).with_min_len(1024).for_each(|(q, d)| {
                let look = pack_look(d.dense, 0.0);
                let to = Vec3::new(v.pos[0] - d.pos[0], v.pos[1] - d.pos[1], v.pos[2] - d.pos[2]);
                let n = kiln_oct_encode(inv.transform_vector(to.normalize()));
                for (o, (a, b)) in q.iter_mut().zip([(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]) {
                    let p: [f32; 3] = std::array::from_fn(|c| d.pos[c] + d.size * (a * v.right[c] + b * v.up[c]));
                    let p = inv.transform_point(Vec3::new(p[0], p[1], p[2]));
                    *o = GpuVertex {
                        pos_u: [p.x, p.y, p.z, 0.5 + 0.5 * a],
                        attr: [n, (0.5 + 0.5 * b).to_bits(), white, look],
                    };
                }
            });
            Ok(n)
        })
        .map_err(|e| input_err(format!("water '{}': {e}", b.from.name)))?;
        if let Some(h) = half {
            let steps: Vec<_> = drops
                .iter()
                .take(room)
                .map(|d| [flat(inv.transform_vector(Vec3::new(d.vel[0], d.vel[1], d.vel[2]) * h as f32)); 2])
                .collect();
            r.set_quad_steps(ctx, oi, 4, &steps).map_err(input_err)?;
        }
        crate::particles::split("spray", t);
    }
    jolteon_gpu::give_back_memory();
    Ok(())
}

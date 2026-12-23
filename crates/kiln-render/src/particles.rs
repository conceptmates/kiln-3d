//! Baked particle systems on the GPU: `kiln-phys` hands over each frame's particles, this turns them into camera-facing
//! quads (one mesh per system, its vertices rewritten and its BLAS rebuilt) or mesh copies (TLAS instances that share
//! the source mesh, or a coarser version of it far away). No scene object per particle.

use crate::error::{input_err, Result};
use crate::source::SceneSnapshot;
use jolteon_gpu::upload::{kiln_oct_encode, GpuVertex};
use jolteon_gpu::{GpuContext, MeshCopy, ResidentScene};
use jolteon_ir::{Camera, Mesh, SceneObject, Vec2, Vec3};
use kiln_io::cloud::{Cloud, FrameOut, InstanceStep, View};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

/// A baked system and the snapshot objects that stand for it.
pub(crate) struct Bound {
    pub cloud: Cloud,
    draw: Draw,
}

enum Draw {
    /// The object whose mesh holds the quads.
    Quads(usize),
    /// Per source object: its versions, fine to coarse.
    Copies(Vec<Vec<Level>>),
    /// The object that stands for a grid of densities (`draw=fog`).
    Smoke(usize),
}

/// One version of a source object.
struct Level {
    objects: Vec<usize>,
    /// Largest distance between this version's surface and the original's, in the object's units (0 = original).
    error: f32,
}

/// Detail is dropped when it is smaller than this on screen (pixels).
const PIXEL: f32 = 0.75;
/// Cells along the longest side of the coarser versions.
const CELLS: [f32; 3] = [96.0, 32.0, 12.0];
/// Meshes below this many triangles have no coarser version.
const MIN_TRIS: usize = 200;

/// Give every cloud its place in the snapshot: room for the quads of the fullest frame, or coarser versions of the
/// meshes that are copied. `objects_of` = the snapshot objects of an IR object.
pub(crate) fn bind(
    snap: &mut SceneSnapshot,
    clouds: Vec<Cloud>,
    objects_of: impl Fn(kiln_ir::Id) -> Vec<usize>,
) -> Vec<Bound> {
    let mut out = vec![];
    for cloud in clouds {
        for l in &mut snap.scene.lights {
            l.shadow_group |= cloud.lamps.contains(&l.name);
        }
        let draw = if cloud.p.draw == kiln_ir::particles::Draw::Fog {
            let Some(&oi) = objects_of(cloud.host).first() else {
                continue; // hidden
            };
            Draw::Smoke(oi)
        } else if cloud.protos.is_empty() {
            let Some(&oi) = objects_of(cloud.host).first() else {
                continue; // hidden
            };
            let s = &mut snap.scene;
            let old = &s.meshes[s.objects[oi].mesh_idx];
            let mat = old.tri_materials.first().copied().unwrap_or(0);
            let n = (cloud.quads_each() * cloud.peak()).max(1);
            let mut m = Mesh {
                name: old.name.clone(),
                positions: vec![Vec3::ZERO; 4 * n],
                normals: vec![Vec3::Z; 4 * n],
                uvs: vec![Vec2::default(); 4 * n],
                indices: Vec::with_capacity(2 * n),
                tri_materials: vec![mat; 2 * n],
                ..Mesh::default()
            };
            for q in 0..n as u32 {
                let a = 4 * q;
                m.indices.extend([[a, a + 1, a + 2], [a, a + 2, a + 3]]);
            }
            m.bounds = old.bounds;
            s.objects[oi].mesh_idx = push(s, m);
            snap.dynamic[oi] = true;
            Draw::Quads(oi)
        } else {
            let mut all = vec![];
            for p in &cloud.protos {
                let objs = objects_of(*p);
                objs.iter().for_each(|&o| snap.dynamic[o] = true);
                let mut levels = vec![Level {
                    objects: objs.clone(),
                    error: 0.0,
                }];
                let s = &mut snap.scene;
                let tris: usize = objs
                    .iter()
                    .map(|&o| s.meshes[s.objects[o].mesh_idx].indices.len())
                    .sum();
                let mut last = tris;
                for cells in CELLS {
                    if tris < MIN_TRIS {
                        break;
                    }
                    let (meshes, error) = coarser(
                        &objs
                            .iter()
                            .map(|&o| s.meshes[s.objects[o].mesh_idx].clone())
                            .collect::<Vec<_>>(),
                        cells,
                    );
                    let n: usize = meshes.iter().map(|m| m.indices.len()).sum();
                    if n * 2 > last {
                        continue; // not worth a version
                    }
                    last = n;
                    let mut objects = vec![];
                    for (&o, m) in objs.iter().zip(meshes) {
                        if m.indices.is_empty() {
                            continue;
                        }
                        let mesh_idx = push(s, m);
                        let q = SceneObject {
                            mesh_idx,
                            ..s.objects[o].clone()
                        };
                        objects.push(s.objects.len());
                        s.objects.push(q);
                        snap.dynamic.push(true);
                    }
                    if !objects.is_empty() {
                        levels.push(Level { objects, error });
                    }
                }
                all.push(levels);
            }
            if all.iter().all(|l| l[0].objects.is_empty()) {
                continue;
            }
            Draw::Copies(all)
        };
        out.push(Bound { cloud, draw });
    }
    out
}

fn push(s: &mut jolteon_ir::Scene, m: Mesh) -> usize {
    let i = s.meshes.len();
    s.meshes.push(Arc::new(m));
    s.mesh_convex_edges.resize_with(i + 1, Default::default);
    i
}

/// Merge the vertices of each grid cell that face the same way and share a part of the texture; returns the meshes
/// and how far a vertex can have moved. Corners keep the normal, UV and tangent of a real vertex.
fn coarser(src: &[Arc<Mesh>], cells: f32) -> (Vec<Mesh>, f32) {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in src.iter().flat_map(|m| &m.positions) {
        for (a, v) in [p.x, p.y, p.z].into_iter().enumerate() {
            (lo[a], hi[a]) = (lo[a].min(v), hi[a].max(v));
        }
    }
    let cell = (0..3).map(|a| hi[a] - lo[a]).fold(0.0, f32::max) / cells;
    let cell = cell.max(1e-12);
    let mut worst = 0.0f32;
    let out = src
        .iter()
        .map(|m| {
            // cell, facing octant, texture tile -> new vertex
            let mut map: HashMap<[i32; 6], u32> = HashMap::new();
            // cell -> the place its corners share (so versions of one cell stay welded)
            let mut place: HashMap<[i32; 3], Vec3> = HashMap::new();
            let mut new = Mesh {
                name: m.name.clone(),
                bounds: m.bounds,
                ..Mesh::default()
            };
            let to: Vec<u32> = (0..m.positions.len())
                .map(|i| {
                    let p = m.positions[i];
                    let c = [p.x - lo[0], p.y - lo[1], p.z - lo[2]].map(|v| (v / cell) as i32);
                    let q = *place.entry(c).or_insert(p);
                    worst = worst.max((q - p).len());
                    let side = m.normals.get(i).map_or(0, |n| {
                        i32::from(n.x > 0.3) - i32::from(n.x < -0.3)
                            + 3 * (i32::from(n.y > 0.3) - i32::from(n.y < -0.3))
                            + 9 * (i32::from(n.z > 0.3) - i32::from(n.z < -0.3))
                    });
                    let t = m.uvs.get(i).map_or([0, 0], |u| {
                        [(u.x * 4.0).floor() as i32, (u.y * 4.0).floor() as i32]
                    });
                    *map.entry([c[0], c[1], c[2], side, t[0], t[1]])
                        .or_insert_with(|| {
                            new.positions.push(q);
                            m.normals.get(i).iter().for_each(|n| new.normals.push(**n));
                            m.uvs.get(i).iter().for_each(|u| new.uvs.push(**u));
                            m.tangents
                                .get(i)
                                .iter()
                                .for_each(|t| new.tangents.push(**t));
                            new.positions.len() as u32 - 1
                        })
                })
                .collect();
            for (k, t) in m.indices.iter().enumerate() {
                let q = t.map(|i| to[i as usize]);
                let [a, b, c] = q.map(|i| new.positions[i as usize]);
                if a == b || b == c || a == c {
                    continue;
                }
                new.indices.push(q);
                if let Some(mi) = m.tri_materials.get(k) {
                    new.tri_materials.push(*mi);
                }
            }
            new
        })
        .collect();
    (out, worst)
}

/// Objects with quads: their BLAS is rewritten (the `deform` mark of the upload).
pub(crate) fn quads(all: &[Bound]) -> impl Iterator<Item = usize> + '_ {
    all.iter().filter_map(|b| match b.draw {
        Draw::Quads(o) => Some(o),
        Draw::Copies(_) | Draw::Smoke(_) => None,
    })
}

/// Objects that stand for particles drawn as fog.
pub(crate) fn smoke(all: &[Bound]) -> impl Iterator<Item = usize> + '_ {
    all.iter().filter_map(|b| match b.draw {
        Draw::Smoke(o) => Some(o),
        _ => None,
    })
}

/// Fill the grids of the particles drawn as fog for `time` (seconds) and put their bodies in place.
pub(crate) fn fill(all: &[Bound], r: &mut ResidentScene, fog: &mut jolteon_ir::KilnFog, time: f64) -> Result<bool> {
    let mut any = false;
    for b in all {
        let Draw::Smoke(o) = b.draw else { continue };
        let Some(body) = fog.bodies.iter_mut().find(|f| f.object == o) else { continue };
        let Some(g) = &mut body.grid else { continue };
        let bad = |e| input_err(format!("particles '{}': {e}", b.cloud.name));
        let t = Instant::now();
        match kiln_io::smoke::grid(&b.cloud, time * b.cloud.fps as f64).map_err(bad)? {
            Some(n) => {
                r.write_fog_grid(g.slot, &n.values).map_err(bad)?;
                (g.peak, g.rgb, g.dims) = (n.peak, n.rgb, n.dims.map(|d| d as u32));
                let half = n.dims.map(|d| 0.5 * d as f32 * n.cell);
                body.half = Vec3::new(half[0], half[1], half[2]);
                body.center = Vec3::new(n.lo[0], n.lo[1], n.lo[2]) + body.half;
            }
            None => g.peak = 0.0,
        }
        any = true;
        split("smoke", t);
    }
    Ok(any)
}

/// Mesh copies the fullest frames can need.
pub(crate) fn pool(all: &[Bound]) -> usize {
    all.iter()
        .map(|b| match &b.draw {
            Draw::Quads(_) | Draw::Smoke(_) => 0,
            Draw::Copies(p) => {
                b.cloud.peak() * p.iter().map(|l| l[0].objects.len()).max().unwrap_or(0)
            }
        })
        .sum()
}

/// After the upload: flag the quads, and hide the objects that are only copied.
pub(crate) fn prepare(
    all: &[Bound],
    r: &mut ResidentScene,
    scene: &mut jolteon_ir::Scene,
) -> std::result::Result<(), String> {
    for b in all {
        match &b.draw {
            Draw::Smoke(_) => {}
            Draw::Quads(o) => r.set_particle_quads(*o, b.cloud.round(), b.cloud.p.soft, b.cloud.lit)?,
            Draw::Copies(p) => {
                for o in p.iter().flatten().flat_map(|l| &l.objects) {
                    r.set_object_visible(*o, false)?;
                    scene.objects[*o].visible = false;
                }
            }
        }
    }
    Ok(())
}

/// The copies of one system in this frame.
struct Set<'a> {
    cloud: &'a Cloud,
    now: Arc<FrameOut>,
    steps: Vec<InstanceStep>,
    /// Per source object, fine to coarse: error, first prototype, how many.
    versions: Vec<Vec<(f32, usize, usize)>>,
    /// First slot, and slots for each particle (the most objects any source has).
    first: usize,
    width: usize,
}

/// `JOLTEON_PROFILE=1`: where the time of a frame's particles goes.
pub(crate) fn split(what: &str, t: Instant) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("JOLTEON_PROFILE").is_some()) {
        eprintln!("PROFILE[particles]: {what}={:.1}ms", t.elapsed().as_secs_f64() * 1e3);
    }
}

/// What the quads and the detail of the copies were made for: time, camera, picture height.
pub(crate) type Seen = (f64, [Vec3; 3], [f32; 2], u32);

pub(crate) fn seen(time: f64, c: &Camera, height: u32) -> Seen {
    let flat = matches!(c.projection, jolteon_ir::CameraProjection::Perspective);
    (
        time,
        [c.pos, c.target, c.up],
        [c.fov_y_deg, f32::from(u8::from(flat))],
        height,
    )
}

fn view(c: &Camera) -> View {
    let fwd = (c.target - c.pos).normalize();
    let mut right = fwd.cross(c.up).normalize();
    if !right.x.is_finite() || right.len_sq() < 0.5 {
        right = Vec3::X;
    }
    let up = right.cross(fwd);
    let v = |a: Vec3| [a.x, a.y, a.z];
    // parallel rays: seen from very far away
    let pos = match c.projection {
        jolteon_ir::CameraProjection::Perspective => c.pos,
        _ => c.pos - fwd * 1e5,
    };
    View {
        pos: v(pos),
        right: v(right),
        up: v(up),
        fwd: v(fwd),
    }
}

/// Places (opening, middle, closing) of at most `max` particles of each system in a shutter of `len` seconds around
/// `time`, and whether any particle moves.
pub(crate) fn paths(all: &[Bound], time: f64, len: f64, max: usize) -> Result<Vec<[Vec3; 3]>> {
    let mut out = vec![];
    // fog keeps the shape it has in the middle of the shutter: it is blurred enough
    for b in all.iter().filter(|b| !matches!(b.draw, Draw::Smoke(_))) {
        let fps = b.cloud.fps as f64;
        let bad = |e| input_err(format!("particles '{}': {e}", b.cloud.name));
        let now = b.cloud.at(time * fps).map_err(bad)?;
        let every = now.len().div_ceil(max).max(1);
        let s = b.cloud.steps(time * fps, len * 0.5 * fps, every).map_err(bad)?;
        out.extend(s.iter().enumerate().filter(|(_, s)| s.iter().flatten().any(|v| *v != 0.0)).map(|(k, [a, c])| {
            let i = k * every;
            let x = Vec3::new(now.pos[0][i], now.pos[1][i], now.pos[2][i]);
            [x - Vec3::new(a[0], a[1], a[2]), x, x + Vec3::new(c[0], c[1], c[2])]
        }));
    }
    Ok(out)
}

/// Write the particles of `time` (seconds) as `cam` sees them in a picture `height` pixels high. With a `shutter`
/// (seconds) they get their steps for [`ResidentScene::move_particles`] too.
#[allow(clippy::too_many_arguments)]
pub(crate) fn update(
    ctx: &GpuContext,
    all: &[Bound],
    r: &mut ResidentScene,
    scene: &jolteon_ir::Scene,
    time: f64,
    shutter: Option<f64>,
    cam: &Camera,
    height: u32,
) -> Result<()> {
    let v = view(cam);
    r.clear_steps();
    let mut protos: Vec<usize> = vec![];
    let mut sets: Vec<Set> = vec![];
    let mut slots = 0;
    // metres one pixel covers, one metre away
    let pixel = 2.0 * (cam.fov_y_deg.to_radians() * 0.5).tan() / height.max(1) as f32;
    for b in all {
        let f = time * b.cloud.fps as f64;
        match &b.draw {
            Draw::Smoke(_) => {}
            Draw::Quads(o) => {
                // the object's own space (glTF's axes)
                let inv = scene.objects[*o].transform.inverse();
                let t = Instant::now();
                r.write_particle_quads(*o, |out| {
                    b.cloud.quads(f, &v, out, |c| {
                        let p = inv.transform_point(Vec3::new(c.pos[0], c.pos[1], c.pos[2]));
                        let n =
                            inv.transform_vector(Vec3::new(c.normal[0], c.normal[1], c.normal[2]));
                        GpuVertex {
                            pos_u: [p.x, p.y, p.z, c.uv[0]],
                            attr: [kiln_oct_encode(n), c.uv[1].to_bits(), c.rgb, c.look],
                        }
                    })
                })
                .map_err(|e| input_err(format!("particles '{}': {e}", b.cloud.name)))?;
                split("quads", t);
                if let Some(s) = shutter {
                    let s = b
                        .cloud
                        .steps(f, s * 0.5 * b.cloud.fps as f64, 1)
                        .map_err(|e| input_err(format!("particles '{}': {e}", b.cloud.name)))?;
                    let own = |v: [f32; 3]| {
                        let v = inv.transform_vector(Vec3::new(v[0], v[1], v[2]));
                        [v.x, v.y, v.z, 0.0]
                    };
                    let s: Vec<_> = s.iter().map(|s| s.map(own)).collect();
                    r.set_quad_steps(ctx, *o, 4 * b.cloud.quads_each() as u32, &s)
                        .map_err(input_err)?;
                }
            }
            Draw::Copies(levels) => {
                let bad = |e| input_err(format!("particles '{}': {e}", b.cloud.name));
                let t = Instant::now();
                let now = b.cloud.at(f).map_err(bad)?;
                split("read", t);
                let steps = match shutter {
                    Some(s) => b
                        .cloud
                        .instance_steps(f, s * 0.5 * b.cloud.fps as f64)
                        .map_err(bad)?,
                    None => vec![],
                };
                let first = protos.len();
                let versions: Vec<Vec<_>> = levels
                    .iter()
                    .map(|l| {
                        l.iter()
                            .map(|l| {
                                let at = protos.len();
                                protos.extend(&l.objects);
                                (l.error, at, l.objects.len())
                            })
                            .collect()
                    })
                    .collect();
                let width = versions.iter().flatten().map(|v| v.2).max().unwrap_or(0);
                if width == 0 {
                    protos.truncate(first);
                    continue;
                }
                let n = now.len();
                sets.push(Set {
                    cloud: &b.cloud,
                    now,
                    steps,
                    versions,
                    first: slots,
                    width,
                });
                slots += n * width;
            }
        }
    }
    if protos.is_empty() {
        return Ok(());
    }
    // which copy is slot `i`: a set, the particle, the source object and its version
    let find = |i: usize| {
        let s = &sets[sets.partition_point(|s| s.first <= i) - 1];
        let (k, part) = ((i - s.first) / s.width, (i - s.first) % s.width);
        let c = s.cloud.instance(&s.now, k);
        let m = &c.mat;
        let d = [m[0][3] - v.pos[0], m[1][3] - v.pos[1], m[2][3] - v.pos[2]];
        let far = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let size = (0..3)
            .map(|k| m[0][k] * m[0][k] + m[1][k] * m[1][k] + m[2][k] * m[2][k])
            .fold(0.0, f32::max)
            .sqrt();
        let ok = PIXEL * pixel * far;
        let proto = s.versions.get(c.which as usize).and_then(|l| {
            let (_, at, n) = l.iter().rev().find(|(e, ..)| e * size <= ok).or(l.first())?;
            (part < *n).then_some(at + part)
        });
        (s, k, c, proto)
    };
    // copy x (mesh -> source object)
    let own = |m: &[[f32; 4]; 3], proto: usize| -> [[f32; 4]; 3] {
        let t = &scene.objects[protos[proto]].transform.cols;
        std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                m[i][0] * t[j][0]
                    + m[i][1] * t[j][1]
                    + m[i][2] * t[j][2]
                    + if j == 3 { m[i][3] } else { 0.0 }
            })
        })
    };
    let t = Instant::now();
    r.write_copies(ctx, &protos, slots, |i| {
        let (_, _, c, proto) = find(i);
        MeshCopy {
            proto: proto.map_or(MeshCopy::NONE, |p| p as u32),
            mat: proto.map_or(c.mat, |p| own(&c.mat, p)),
            rgb: c.rgb,
            look: c.look,
        }
    })
    .map_err(input_err)?;
    split("copies", t);
    if shutter.is_some() {
        let step = |i: usize| {
            let (s, k, _, proto) = find(i);
            match (s.steps.get(k), proto) {
                (Some(m), Some(p)) => m.each_ref().map(|m| own(m, p)),
                _ => Default::default(),
            }
        };
        let steps: Vec<_> = (0..slots).into_par_iter().with_min_len(1024).map(step).collect();
        r.set_copy_steps(ctx, &steps).map_err(input_err)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A coarser version stays within the distance it states, keeps its materials and loses most triangles.
    #[test]
    fn coarser_versions_stay_close() {
        let n = 200u32;
        let mut m = Mesh::default();
        for i in 0..=n {
            for j in 0..=n {
                let (a, b) = (
                    i as f32 / n as f32 * std::f32::consts::PI,
                    j as f32 / n as f32 * std::f32::consts::TAU,
                );
                let p = Vec3::new(a.sin() * b.cos(), a.sin() * b.sin(), a.cos());
                m.positions.push(p);
                m.normals.push(p);
                m.uvs
                    .push(Vec2::new(j as f32 / n as f32, i as f32 / n as f32));
            }
        }
        for i in 0..n {
            for j in 0..n {
                let a = i * (n + 1) + j;
                m.indices
                    .extend([[a, a + n + 1, a + 1], [a + 1, a + n + 1, a + n + 2]]);
                m.tri_materials.extend([3, 3]);
            }
        }
        let (full, src) = (m.indices.len(), vec![Arc::new(m)]);
        // at 96 cells the sphere's own quads are about one cell wide, so few merge (measured 0.62)
        for (cells, most) in [(96.0, 0.7), (32.0, 0.12), (12.0, 0.03)] {
            let (o, e) = coarser(&src, cells);
            let o = &o[0];
            assert!(e <= 2.0 / cells * 1.7321 + 1e-6, "{cells}: {e}");
            assert!(
                (o.indices.len() as f32) < most * full as f32,
                "{cells}: {}",
                o.indices.len()
            );
            assert!(o.indices.len() > 100 && o.tri_materials.iter().all(|&t| t == 3));
            // every corner is a point of the sphere with that point's normal, nearly
            for (p, q) in o.positions.iter().zip(&o.normals) {
                assert!((p.len() - 1.0).abs() < 1e-5 && (*p - *q).len() <= 2.0 * e + 1e-5);
            }
        }
    }
}

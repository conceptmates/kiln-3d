//! Cloth meshes: subdivision, welding of render vertices into simulated points, pins, normals.
use crate::setup::{soup, vec, weld, ClothSet, Follow, Geo, Hier, Setup, SoftSet, V3};
use crate::{Host, PhysError};
use kiln_ir::math::{self, Mat4};
use kiln_ir::phys::{BodyKind, Cloth};
use kiln_ir::{Id, Mesh, MeshData, MeshInst, ObjKind, PrimData, Scene};
use rapier3d_f64::prelude::Pose;
use std::collections::HashMap;

/// Most simulated points per cloth.
pub const MAX_POINTS: usize = 100_000;
/// Cells along the diagonal of a cloth with no `detail=`.
pub const CELLS: f64 = 60.0;

/// The render mesh of a cloth and how it maps to simulated points.
#[derive(Default)]
pub struct ClothMesh {
    /// Subdivided mesh, object space, start pose.
    pub data: MeshData,
    /// Render vertex (all primitives in order) -> simulated point.
    pub of: Vec<u32>,
    /// Triangles over simulated points.
    pub tris: Vec<[u32; 3]>,
    /// World matrices without physics, per rigid substep (one when it never moves): the cloth object's, then
    /// each followed object's. Only for the cache key.
    pub motion: Vec<Mat4>,
    /// Mean edge length, m.
    pub cell: f64,
}

fn mix<const N: usize>(v: &mut Vec<[f32; N]>, n: usize, e: &[(u32, u32)], unit: usize) {
    if v.len() != n {
        return;
    }
    for &(a, b) in e {
        let (a, b) = (v[a as usize], v[b as usize]);
        let mut m: [f32; N] = std::array::from_fn(|i| (a[i] + b[i]) / 2.0);
        if unit > 0 {
            let l = m[..unit]
                .iter()
                .map(|x| x * x)
                .sum::<f32>()
                .sqrt()
                .max(1e-12);
            m[..unit].iter_mut().for_each(|x| *x /= l);
        }
        v.push(m);
    }
}

/// Split the edges `long` picks at their middle: a triangle becomes two, three or four. `w`: extra per-vertex weights
/// carried along.
fn split(p: &mut PrimData, w: &mut [Vec<[f32; 1]>], long: impl Fn([f32; 3], [f32; 3]) -> bool) {
    let n = p.positions.len();
    let mut mid: HashMap<(u32, u32), Option<u32>> = HashMap::new();
    let mut edges = vec![];
    let mut out = Vec::with_capacity(p.indices.len() * 4);
    for t in p.indices.as_chunks::<3>().0 {
        let m: [Option<u32>; 3] = std::array::from_fn(|k| {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let e = (a.min(b), a.max(b));
            *mid.entry(e).or_insert_with(|| {
                long(p.positions[e.0 as usize], p.positions[e.1 as usize]).then(|| {
                    edges.push(e);
                    (n + edges.len() - 1) as u32
                })
            })
        });
        // the triangle turned so that its edges come in the order of the pattern
        let turn = |k: usize| std::array::from_fn::<u32, 3, _>(|i| t[(k + i) % 3]);
        match m {
            [Some(x), Some(y), Some(z)] => {
                out.extend([t[0], x, z, x, t[1], y, z, y, t[2], x, y, z])
            }
            [None, None, None] => out.extend(t),
            _ => {
                let one = m.iter().flatten().count() == 1;
                let k = (0..3)
                    .find(|&k| m[k].is_some() && (one || m[(k + 1) % 3].is_some()))
                    .unwrap_or(0);
                let [a, b, c] = turn(k);
                match (m[k], m[(k + 1) % 3]) {
                    (Some(x), Some(y)) => out.extend([x, b, y, a, x, y, a, y, c]),
                    (Some(x), None) => out.extend([a, x, c, x, b, c]),
                    _ => {}
                }
            }
        }
    }
    p.indices = out;
    mix(&mut p.positions, n, &edges, 0);
    mix(&mut p.normals, n, &edges, 3);
    mix(&mut p.tangents, n, &edges, 3);
    mix(&mut p.uv0, n, &edges, 0);
    mix(&mut p.uv1, n, &edges, 0);
    p.uv_extra.iter_mut().for_each(|u| mix(u, n, &edges, 0));
    mix(&mut p.colors, n, &edges, 0);
    w.iter_mut().for_each(|w| mix(w, n, &edges, 0));
}

/// Per vertex of `d`, the weight of vertex group `name` (a skin joint of the mesh).
pub(crate) fn group(
    s: &Scene,
    m: &Mesh,
    mi: &MeshInst,
    p: &PrimData,
    name: &str,
) -> Option<Vec<[f32; 1]>> {
    // names in joint order: the skin's joints, or the list a Blender import keeps on the mesh
    let names: Vec<String> = match mi.skin.and_then(|k| s.skins.iter().find(|x| x.id == k)) {
        Some(k) => k
            .joints
            .iter()
            .map(|j| s.object(*j).map(|o| o.name.clone()).unwrap_or_default())
            .collect(),
        None => m
            .extras
            .get("kiln_joints")?
            .as_array()?
            .iter()
            .map(|x| x.as_str().unwrap_or("").to_string())
            .collect(),
    };
    let g = names
        .iter()
        .position(|n| n == name || n.rsplit('.').next() == Some(name))? as u16;
    Some(
        p.joints
            .iter()
            .zip(&p.weights)
            .map(|(j, w)| [(0..4).filter(|&k| j[k] == g).map(|k| w[k]).sum::<f32>()])
            .collect(),
    )
}

fn side(name: &str) -> Option<(usize, f64)> {
    Some(match name {
        "left" => (0, -1.0),
        "right" => (0, 1.0),
        "front" => (1, -1.0),
        "back" => (1, 1.0),
        "bottom" => (2, -1.0),
        "top" => (2, 1.0),
        _ => return None,
    })
}

/// Resolves an `@Obj` pin: the object and the vertices inside it.
type Near<'a> = dyn FnMut(&str) -> Result<(Id, Vec<u32>), PhysError> + 'a;

fn pin(spec: &str, x: &[V3], cell: f64, near: &mut Near) -> Result<(Follow, Vec<u32>), PhysError> {
    if let Some(o) = spec.strip_prefix('@') {
        return near(o).map(|(id, v)| (Follow::Obj(id), v));
    }
    let lo = x
        .iter()
        .fold(V3::splat(f64::MAX), |a, b| a.min(*b))
        .to_array();
    let hi = x
        .iter()
        .fold(V3::splat(f64::MIN), |a, b| a.max(*b))
        .to_array();
    let ext: [f64; 3] = std::array::from_fn(|i| hi[i] - lo[i]);
    let mut ax = [0, 1, 2];
    ax.sort_by(|a, b| ext[*b].total_cmp(&ext[*a]));
    let best = |f: &dyn Fn(&V3) -> f64, of: &mut dyn Iterator<Item = u32>| {
        of.fold(None, |m: Option<(f64, u32)>, i| {
            let v = f(&x[i as usize]);
            if m.is_none_or(|m| v < m.0 - 1e-9) {
                Some((v, i))
            } else {
                m
            }
        })
        .map(|m| m.1)
    };
    let all = || 0..x.len() as u32;
    if spec == "corners" {
        let mut v: Vec<u32> = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
            .iter()
            .filter_map(|(a, b)| {
                best(
                    &|p| a * p.to_array()[ax[0]] + b * p.to_array()[ax[1]],
                    &mut all(),
                )
            })
            .collect();
        v.dedup();
        return Ok((Follow::Own, v));
    }
    let (name, n) = spec
        .split_once('/')
        .map_or((spec, None), |(a, b)| (a, b.parse::<usize>().ok()));
    let Some((a, sg)) = side(name) else {
        return Err(PhysError::new(
            format!("bad pin '{spec}'"),
            "pin=top | top/8 | corners | @Obj | group:name",
        ));
    };
    if ext[a] < 0.5 * cell {
        return Err(PhysError::new(
            format!(
                "pin={name}: the cloth is flat in that direction, every vertex would be pinned"
            ),
            "name a side the cloth extends along (top/bottom = Z, left/right = X, front/back = Y)",
        ));
    }
    let edge = if sg > 0.0 { hi[a] } else { lo[a] };
    let row: Vec<u32> = all()
        .filter(|i| (x[*i as usize].to_array()[a] - edge).abs() < 0.3 * cell)
        .collect();
    let Some(n) = n else {
        return Ok((Follow::Own, row));
    };
    // N points evenly along the side's longer direction
    let u = if ax[0] == a { ax[1] } else { ax[0] };
    let mut v: Vec<u32> = (0..n)
        .filter_map(|k| {
            let t = if n == 1 {
                0.5
            } else {
                k as f64 / (n - 1) as f64
            };
            let at = lo[u] + t * ext[u];
            best(&|p| (p.to_array()[u] - at).abs(), &mut row.iter().copied())
        })
        .collect();
    v.dedup();
    Ok((Follow::Own, v))
}

/// Fill `set.cloths`.
pub fn prepare(s: &Scene, host: &mut Host, h: &Hier, set: &mut Setup) -> Result<(), PhysError> {
    let none = |_: Id| None;
    let t0 = set.start as f64;
    for o in s.objects.iter().filter(|o| !crate::setup::worn(o)) {
        let Some(p) = &o.phys else { continue };
        let soft = p.body.as_ref().filter(|b| b.kind == BodyKind::Soft);
        let c = match (&p.cloth, soft) {
            (Some(c), _) => c.clone(),
            (None, Some(_)) => Cloth::default(),
            _ => continue,
        };
        let kind = if soft.is_some() { "soft body" } else { "cloth" };
        let err = |m: String, hint: &str| PhysError::new(format!("{kind} '{}': {m}", o.name), hint);
        let ObjKind::Mesh(mi) = &o.kind else {
            return Err(err("has no mesh".into(), "it goes on an obj with mesh="));
        };
        let Some(m) = s.mesh(mi.mesh) else { continue };
        let mut d = (host.mesh)(m).map_err(|e| err(e, "check the mesh reference"))?;
        d.prims.retain(|p| p.mode == 4 && !p.positions.is_empty());
        let groups: Vec<&str> = c
            .pin
            .iter()
            .filter_map(|p| p.strip_prefix("group:"))
            .collect();
        let mut gw: Vec<Vec<Vec<[f32; 1]>>> = vec![];
        for p in &mut d.prims {
            let mut w = vec![];
            for g in &groups {
                w.push(group(s, m, mi, p, g).ok_or_else(|| {
                    err(
                        format!("no vertex group '{g}'"),
                        "groups are the mesh's skin joints; or pin a side: pin=top",
                    )
                })?);
            }
            gw.push(w);
            if p.indices.is_empty() {
                p.indices = (0..p.positions.len() as u32).collect();
            }
            p.joints.clear();
            p.weights.clear();
            p.targets.clear();
        }
        let w0 = h.world(o.id, t0, &none);
        let at = |v: [f32; 3]| vec(math::mat4_point(&w0, v.map(|x| x as f64)));
        let longest = |d: &MeshData| {
            let mut m = 0f64;
            for p in &d.prims {
                for t in p.indices.as_chunks::<3>().0 {
                    let q = t.map(|i| at(p.positions[i as usize]));
                    m = m
                        .max((q[0] - q[1]).length())
                        .max((q[1] - q[2]).length())
                        .max((q[2] - q[0]).length());
                }
            }
            m
        };
        let pts: Vec<V3> = d
            .prims
            .iter()
            .flat_map(|p| p.positions.iter().map(|v| at(*v)))
            .collect();
        let lo = pts.iter().fold(V3::splat(f64::MAX), |a, b| a.min(*b));
        let hi = pts.iter().fold(V3::splat(f64::MIN), |a, b| a.max(*b));
        let detail = match soft {
            Some(b) => crate::soft::edge(hi - lo, b.detail),
            None => c
                .detail
                .map_or((hi - lo).length() / CELLS * 1.5, |x| x as f64),
        }
        .max(1e-5);
        // `detail` is the longest edge; the diagonal of a square cell is the longest one
        let limit = detail * 1.001;
        loop {
            let n: usize = d.prims.iter().map(|p| p.positions.len()).sum();
            let more = longest(&d) > limit;
            let most = if soft.is_some() { n } else { 4 * n };
            if (more || soft.is_some()) && most > MAX_POINTS {
                return Err(err(
                    format!("detail={detail} needs more than {MAX_POINTS} points"),
                    "use a larger detail= (0.02 suits a blanket)",
                ));
            }
            if !more {
                break;
            }
            for (p, w) in d.prims.iter_mut().zip(&mut gw) {
                // cloth stretches along its triangles and wants them even; a soft body only carries them
                split(p, w, |a, b| {
                    soft.is_none() || (at(a) - at(b)).length() > limit
                });
            }
        }
        // weld render vertices that share a position
        let mut ix: HashMap<[i64; 3], u32> = HashMap::new();
        let (mut x, mut of, mut tris): (Vec<V3>, Vec<u32>, Vec<[u32; 3]>) =
            (vec![], vec![], vec![]);
        let q = 1e3 / detail;
        for p in &d.prims {
            let base = of.len();
            for v in &p.positions {
                let w = at(*v);
                let k = w.to_array().map(|x| (x * q).round() as i64);
                of.push(*ix.entry(k).or_insert_with(|| {
                    x.push(w);
                    x.len() as u32 - 1
                }));
            }
            tris.extend(
                p.indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|t| t.map(|i| of[base + i as usize])),
            );
        }
        tris.retain(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0]);
        if tris.is_empty() {
            return Err(err(
                "the mesh has no triangles".into(),
                "cloth needs a surface",
            ));
        }
        let cell = tris
            .iter()
            .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
            .map(|(a, b)| (x[a as usize] - x[b as usize]).length())
            .sum::<f64>()
            / (3 * tris.len()) as f64;
        let thick = c.values().thickness as f64;
        let mut pins: Vec<(u32, Follow)> = vec![];
        let mut ids = vec![o.id];
        let mut k = 0;
        for spec in &c.pin {
            let (f, v) = if spec.starts_with("group:") {
                let all: Vec<[f32; 1]> = gw.iter().flat_map(|w| w[k].iter().copied()).collect();
                k += 1;
                let v = (0..of.len())
                    .filter(|i| all.get(*i).is_some_and(|w| w[0] >= 0.5))
                    .map(|i| of[i])
                    .collect();
                (Follow::Own, v)
            } else {
                let mut near = |n: &str| -> Result<(Id, Vec<u32>), PhysError> {
                    let Some(t) = s.objects.iter().find(|t| t.name == n) else {
                        return Err(err(
                            format!("pin=@{n}: no such obj"),
                            "name an obj of the scene",
                        ));
                    };
                    let mut hit = vec![];
                    let mut subtree = vec![t.id];
                    let mut i = 0;
                    while i < subtree.len() {
                        let p = Some(subtree[i]);
                        subtree.extend(
                            s.objects
                                .iter()
                                .filter(|c| c.parent == p && c.id != o.id)
                                .map(|c| c.id),
                        );
                        i += 1;
                    }
                    for id in subtree {
                        let Some(ObjKind::Mesh(mi)) = s.object(id).map(|o| &o.kind) else {
                            continue;
                        };
                        let Some(tm) = s.mesh(mi.mesh) else { continue };
                        let (p, t) =
                            soup(&(host.mesh)(tm).map_err(|e| err(e, "check the mesh reference"))?);
                        let w = h.world(id, t0, &none);
                        let p: Vec<V3> = p
                            .iter()
                            .map(|v| vec(math::mat4_point(&w, v.map(|x| x as f64))))
                            .collect();
                        // inside counts as touching
                        let (pts, tris, closed) = weld(&p, &t);
                        if tris.is_empty() {
                            continue;
                        }
                        let sh = Geo::Mesh {
                            pts,
                            tris,
                            closed,
                            parts: false,
                        }
                        .shape()
                        .1;
                        let r = (2.0 * thick).max(0.005);
                        hit.extend((0..x.len() as u32).filter(|i| {
                            let v = x[*i as usize];
                            let q = sh.project_local_point(v, false);
                            q.is_inside || (q.point - v).length() <= r
                        }));
                    }
                    Ok((t.id, hit))
                };
                pin(spec, &x, cell, &mut near).map_err(|e| err(e.msg, &e.hint))?
            };
            if v.is_empty() {
                return Err(err(
                    format!("pin={spec} matches no vertex"),
                    "move the cloth to the object, or pin a side: pin=top",
                ));
            }
            if let Follow::Obj(i) = f {
                ids.push(i);
            }
            for i in v {
                if !pins.iter().any(|p| p.0 == i) {
                    pins.push((i, f));
                }
            }
        }
        pins.sort_by_key(|p| p.0);
        let body = |id: Id| set.bodies.iter().any(|b| b.id == id);
        let n = (set.frames() - 1) * set.world.substeps.max(1) as usize;
        let mut motion = vec![];
        for id in ids {
            let n = if h.moves(id, &body) { n } else { 0 };
            motion.extend(
                (0..=n)
                    .map(|k| h.world(id, t0 + k as f64 / set.world.substeps.max(1) as f64, &none)),
            );
        }
        // in a film a cloth without a pin falls from the first frame on, also when another one settles before
        let film = s.timeline.start < s.timeline.end;
        let falls = film && c.pin.is_empty() && set.world.frames.is_none();
        let release = match falls {
            true => (s.timeline.start - set.start).max(0) as usize,
            false => 0,
        };
        let base = ClothSet {
            id: o.id,
            name: o.name.clone(),
            cloth: c,
            mesh: ClothMesh {
                data: d,
                of,
                tris,
                motion,
                cell,
            },
            x,
            release,
            pins,
        };
        let Some(b) = soft else {
            set.cloths.push(base);
            continue;
        };
        crate::soft::check(&base.x, &base.mesh.tris, b)
            .map_err(|e| err(e, "use a larger detail= (its cells, in metres)"))?;
        let last = set.frames() as i32;
        let release = b
            .start
            .or(set.world.frames.is_none().then_some(s.timeline.start))
            .map_or(0, |f| (f - set.start).clamp(0, last) as usize);
        set.softs.push(SoftSet {
            base,
            body: b.clone(),
            release,
        });
    }
    Ok(())
}

impl ClothMesh {
    /// Smooth normals of the render vertices for `pos` (object space). Vertices that share a point and a rest normal
    /// share the result; a crease in the source mesh stays a crease.
    pub fn normals(&self, pos: &[[f32; 3]]) -> Vec<[f32; 3]> {
        let mut key: HashMap<(u32, [i32; 3]), u32> = HashMap::new();
        let mut grp = Vec::with_capacity(pos.len());
        let mut at = 0;
        for p in &self.data.prims {
            for i in 0..p.positions.len() {
                let n = p
                    .normals
                    .get(i)
                    .map_or([0; 3], |n| n.map(|v| (v * 50.0).round() as i32));
                let k = key.len() as u32;
                grp.push(*key.entry((self.of[at + i], n)).or_insert(k));
            }
            at += p.positions.len();
        }
        let mut acc = vec![V3::ZERO; key.len()];
        let v = |i: usize| vec(pos[i].map(|x| x as f64));
        at = 0;
        for p in &self.data.prims {
            for t in p.indices.as_chunks::<3>().0 {
                let i = t.map(|i| at + i as usize);
                let q = i.map(v);
                let n = (q[1] - q[0]).cross(q[2] - q[0]).normalize_or_zero();
                for k in 0..3 {
                    let (a, b) = (q[(k + 1) % 3] - q[k], q[(k + 2) % 3] - q[k]);
                    acc[grp[i[k]] as usize] += n * a.cross(b).length().atan2(a.dot(b));
                }
            }
            at += p.positions.len();
        }
        grp.iter()
            .map(|g| {
                let n = acc[*g as usize].normalize_or(V3::Z);
                n.to_array().map(|x| x as f32)
            })
            .collect()
    }

    /// Tangents (xyz) of the render vertices for `pos`, from the first UV set; empty without UVs.
    pub fn tangents(&self, pos: &[[f32; 3]], nrm: &[[f32; 3]]) -> Vec<[f32; 3]> {
        let mut acc = vec![V3::ZERO; pos.len()];
        let mut at = 0;
        for p in &self.data.prims {
            if p.uv0.len() != p.positions.len() {
                return vec![];
            }
            for t in p.indices.as_chunks::<3>().0 {
                let i = t.map(|i| at + i as usize);
                let q = i.map(|i| vec(pos[i].map(|x| x as f64)));
                let uv = t.map(|i| p.uv0[i as usize].map(|x| x as f64));
                let (e1, e2) = (q[1] - q[0], q[2] - q[0]);
                let (du1, dv1) = (uv[1][0] - uv[0][0], uv[1][1] - uv[0][1]);
                let (du2, dv2) = (uv[2][0] - uv[0][0], uv[2][1] - uv[0][1]);
                let det = du1 * dv2 - du2 * dv1;
                if det.abs() > 1e-18 {
                    let t = (e1 * dv2 - e2 * dv1) * det.signum();
                    i.iter().for_each(|i| acc[*i] += t);
                }
            }
            at += p.positions.len();
        }
        acc.iter()
            .zip(nrm)
            .map(|(t, n)| {
                let n = vec(n.map(|x| x as f64));
                let t = (*t - n * n.dot(*t)).normalize_or(n.any_orthonormal_vector());
                t.to_array().map(|x| x as f32)
            })
            .collect()
    }
}

/// World matrix from a pose with no scale.
pub fn rigid_mat(p: &Pose) -> Mat4 {
    crate::setup::mat_of(p, &[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit square with two thin rims, as a bevel leaves them.
    #[test]
    fn only_long_edges_are_split() {
        let at = [0.0f32, 0.001, 0.003, 0.997, 0.999, 1.0];
        let n = at.len() as u32;
        let mut p = PrimData::default();
        for y in at {
            p.positions.extend(at.map(|x| [x, y, 0.0]));
        }
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let [a, b, c, d] = [y * n + x, y * n + x + 1, y * n + n + x + 1, y * n + n + x];
                p.indices.extend([a, b, c, a, c, d]);
            }
        }
        let len = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[1] - b[1]);
        let (limit, mut all) = (0.06, p.clone());
        let mut rounds = 0;
        loop {
            let q = &p.positions;
            let (mut area, mut worst, mut edges) = (0.0, 0f32, HashMap::new());
            for t in p.indices.as_chunks::<3>().0 {
                let [a, b, c] = t.map(|i| q[i as usize]);
                let twice = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
                assert!(twice > 0.0, "turned over or flat: {a:?} {b:?} {c:?}");
                area += f64::from(twice) / 2.0;
                for k in 0..3 {
                    let (i, j) = (t[k], t[(k + 1) % 3]);
                    worst = worst.max(len(q[i as usize], q[j as usize]));
                    *edges.entry((i.min(j), i.max(j))).or_insert(0) += 1;
                }
            }
            assert!((area - 1.0).abs() < 1e-5, "{area}");
            // no gaps: only the outline has edges with one triangle
            let rim: f32 = edges
                .iter()
                .filter(|e| *e.1 == 1)
                .map(|(e, _)| len(q[e.0 as usize], q[e.1 as usize]))
                .sum();
            assert!((rim - 4.0).abs() < 1e-3, "{rim}");
            if worst <= limit {
                break;
            }
            rounds += 1;
            assert!(rounds < 12);
            split(&mut p, &mut [], |a, b| len(a, b) > limit);
            split(&mut all, &mut [], |_, _| true);
        }
        // the rims stay as they are: splitting every edge as often takes many times the points
        let (few, many) = (p.positions.len(), all.positions.len());
        assert!(few * 5 < many, "{few} {many}");
    }
}

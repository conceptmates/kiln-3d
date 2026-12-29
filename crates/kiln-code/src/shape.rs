//! Calls that change a shape a block already made: `cut`, `fuse`, `common`, `bevel`, `shell`, `inset`, `remesh`.
//! The solid work is done by sculta-core. What a face looked like before (UVs, normals, colours, material) is taken
//! back from the surface it lies on, so a wall keeps its texture around a new door.
//!
//! All of it happens in metres in the frame of the object: its rotation and place, with the scale multiplied in.
use kiln_ir::math::*;
use kiln_ir::{Id, MeshData, PrimData};
use sculta_core::boolean::{boolean_batch, BoolOp};
use sculta_core::math::Vec3;
use sculta_core::mesh::PolyMesh;
use sculta_core::selector::{EdgeSelector, FaceSelector};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex};

mod brush;
pub(crate) use brush::{blob, Brush, Warp};
mod made;
pub(crate) use made::{gear, hull, Gear};

pub(crate) type V3 = [f64; 3];
/// Message and hint.
pub(crate) type R<T> = Result<T, (String, String)>;

fn no<T>(m: impl Into<String>, h: impl Into<String>) -> R<T> {
    Err((m.into(), h.into()))
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V3, k: f64) -> V3 {
    a.map(|x| x * k)
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: V3) -> V3 {
    let l = len(a);
    if l > 0.0 {
        mul(a, 1.0 / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// What a corner of a triangle carries.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Corner {
    n: [f32; 3],
    uv: [f32; 2],
    uv1: [f32; 2],
    col: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Tri {
    v: [u32; 3],
    c: [Corner; 3],
    slot: u16,
    /// Triangles next to each other with the same number are one flat polygon.
    poly: u32,
}

/// A mesh in work space.
#[derive(Clone, Debug, Default)]
pub(crate) struct Body {
    vs: Vec<V3>,
    ts: Vec<Tri>,
    pub mats: Vec<Option<Id>>,
    uv: bool,
    uv1: bool,
    col: bool,
    /// Hash of everything that made it.
    key: u64,
}

fn hash(f: impl FnOnce(&mut std::collections::hash_map::DefaultHasher)) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    f(&mut h);
    h.finish()
}

/// The frame shapes are worked on in: rotation and place of `world`, and the way from the mesh into it.
pub(crate) fn frame(world: &Mat4) -> Option<(Mat4, Mat4)> {
    let (t, q, s) = mat4_decompose(world);
    if s.iter().any(|x| x.abs() < 1e-9) {
        return None;
    }
    let f = trs_to_mat4(t, q, [1.0; 3]);
    let l = mat4_mul(&mat4_affine_inverse(&f)?, world);
    Some((f, l))
}

impl Body {
    /// `mats`: the material of each primitive. `to`: from the mesh into work space.
    pub fn new(d: &MeshData, mats: &[Option<Id>], to: &Mat4) -> R<Body> {
        let mut b = Body {
            key: hash(|h| {
                for p in &d.prims {
                    p.indices.hash(h);
                    p.faces.hash(h);
                    for v in p.positions.iter().chain(&p.normals) {
                        v.map(f32::to_bits).hash(h);
                    }
                    for v in p.uv0.iter().chain(&p.uv1) {
                        v.map(f32::to_bits).hash(h);
                    }
                    for v in &p.colors {
                        v.map(f32::to_bits).hash(h);
                    }
                }
                mats.hash(h);
                to.map(|r| r.map(f64::to_bits)).hash(h);
            }),
            ..Body::default()
        };
        // normals turn with the inverse transpose
        let Some(inv) = mat4_affine_inverse(to) else {
            return no("its scale is 0", "give it a size");
        };
        let nor = |n: [f32; 3]| {
            let n = n.map(f64::from);
            unit([0, 1, 2].map(|i| (0..3).map(|j| inv[j][i] * n[j]).sum())).map(|x| x as f32)
        };
        let det = dot(
            [to[0][0], to[1][0], to[2][0]],
            cross(
                [to[0][1], to[1][1], to[2][1]],
                [to[0][2], to[1][2], to[2][2]],
            ),
        );
        let mut size = 0.0f64;
        for p in &d.prims {
            if p.mode != 4 {
                return no("it is made of lines or points", "this needs faces");
            }
            if !p.targets.is_empty() || !p.joints.is_empty() {
                return no(
                    "it has bones or shape keys",
                    "shape it first, then add them",
                );
            }
            for v in &p.positions {
                size = v.iter().fold(size, |s, x| s.max(x.abs() as f64));
            }
        }
        // one vertex per place: seams of UVs and normals are kept by the corners
        let grid = 1.0 / (size * 1e-6).max(1e-9);
        let mut at: HashMap<[i64; 3], u32> = HashMap::new();
        for (i, p) in d.prims.iter().enumerate() {
            let slot = mats.get(i).or(mats.last()).copied().flatten();
            let slot = b.slot(slot);
            b.uv |= !p.uv0.is_empty();
            b.uv1 |= !p.uv1.is_empty();
            b.col |= !p.colors.is_empty();
            let id: Vec<u32> = p
                .positions
                .iter()
                .map(|v| {
                    let q = v.map(|x| (x as f64 * grid).round() as i64);
                    *at.entry(q).or_insert_with(|| {
                        b.vs.push(mat4_point(to, v.map(f64::from)));
                        b.vs.len() as u32 - 1
                    })
                })
                .collect();
            let all: Vec<u32> = if p.indices.is_empty() {
                (0..p.positions.len() as u32).collect()
            } else {
                p.indices.clone()
            };
            // which polygon a triangle is of
            let n = all.len() / 3;
            let mut of: Vec<u32> = (0..n as u32).collect();
            if p.faces.iter().map(|x| *x as usize).sum::<usize>() == n {
                let mut k = 0;
                for (f, c) in p.faces.iter().enumerate() {
                    (0..*c).for_each(|_| {
                        of[k] = f as u32;
                        k += 1;
                    });
                }
            }
            let base = b.ts.last().map_or(0, |t| t.poly + 1);
            for (k, t) in all.as_chunks::<3>().0.iter().enumerate() {
                let mut t = *t;
                if det < 0.0 {
                    t.swap(1, 2);
                }
                let v = t.map(|x| id[x as usize]);
                if v[0] == v[1] || v[1] == v[2] || v[0] == v[2] {
                    continue;
                }
                let g = unit(cross(
                    sub(b.vs[v[1] as usize], b.vs[v[0] as usize]),
                    sub(b.vs[v[2] as usize], b.vs[v[0] as usize]),
                ))
                .map(|x| x as f32);
                let c = t.map(|x| {
                    let x = x as usize;
                    Corner {
                        n: p.normals.get(x).map_or(g, |n| nor(*n)),
                        uv: p.uv0.get(x).copied().unwrap_or_default(),
                        uv1: p.uv1.get(x).copied().unwrap_or_default(),
                        col: p.colors.get(x).copied().unwrap_or([1.0; 4]),
                    }
                });
                b.ts.push(Tri {
                    v,
                    c,
                    slot,
                    poly: base + of[k],
                });
            }
        }
        if b.ts.is_empty() {
            return no("it has no faces", "this needs a mesh");
        }
        Ok(b)
    }

    fn slot(&mut self, m: Option<Id>) -> u16 {
        let i = self.mats.iter().position(|x| *x == m).unwrap_or_else(|| {
            self.mats.push(m);
            self.mats.len() - 1
        });
        i as u16
    }
    pub fn triangles(&self) -> usize {
        self.ts.len()
    }
    /// Moves it into another work space (`m` has no scale).
    pub fn moved(&self, m: &Mat4) -> Body {
        let mut b = self.clone();
        for v in &mut b.vs {
            *v = mat4_point(m, *v);
        }
        for c in b.ts.iter_mut().flat_map(|t| &mut t.c) {
            let n = c.n.map(f64::from);
            c.n = [0, 1, 2].map(|i| (0..3).map(|j| m[i][j] * n[j]).sum::<f64>() as f32);
        }
        b.key = hash(|h| {
            self.key.hash(h);
            m.map(|r| r.map(f64::to_bits)).hash(h);
        });
        b
    }
    fn place(&self, t: &Tri) -> [V3; 3] {
        t.v.map(|v| self.vs[v as usize])
    }
    fn normal(&self, t: &Tri) -> V3 {
        let [a, b, c] = self.place(t);
        cross(sub(b, a), sub(c, a))
    }
    fn bounds(&self) -> (V3, V3) {
        let mut lo = [f64::MAX; 3];
        let mut hi = [f64::MIN; 3];
        for t in &self.ts {
            for p in self.place(t) {
                for i in 0..3 {
                    lo[i] = lo[i].min(p[i]);
                    hi[i] = hi[i].max(p[i]);
                }
            }
        }
        (lo, hi)
    }
    fn size(&self) -> f64 {
        let (lo, hi) = self.bounds();
        len(sub(hi, lo))
    }

    /// The mesh again: a primitive per material, back through `to`.
    pub fn data(&self, to: &Mat4) -> R<(MeshData, Vec<Id>)> {
        let Some(back) = mat4_affine_inverse(to) else {
            return no("its scale is 0", "give it a size");
        };
        let flip = {
            let c = |j: usize| [to[0][j], to[1][j], to[2][j]];
            dot(c(0), cross(c(1), c(2))) < 0.0
        };
        // faces without a material come last: a mesh lists materials from its first primitive on
        let mut order: Vec<u16> = (0..self.mats.len() as u16)
            .filter(|s| self.ts.iter().any(|t| t.slot == *s))
            .collect();
        order.sort_by_key(|s| self.mats[*s as usize].is_none());
        let mut d = MeshData { prims: vec![] };
        for s in &order {
            let mut p = PrimData::default();
            let mut seen: HashMap<(u32, [u32; 11]), u32> = HashMap::new();
            let mut last = None;
            let mut first = 0;
            for t in self.ts.iter().filter(|t| t.slot == *s) {
                let mut ix = [0; 3];
                for (k, (ix, c)) in ix.iter_mut().zip(&t.c).enumerate() {
                    let bits: Vec<u32> =
                        c.n.iter()
                            .map(|x| (x * 1e4).round().to_bits())
                            .chain(c.uv.iter().chain(&c.uv1).chain(&c.col).map(|x| x.to_bits()))
                            .collect();
                    let id = (t.v[k], bits.try_into().expect("11 numbers"));
                    *ix = *seen.entry(id).or_insert_with(|| {
                        let v = mat4_point(&back, self.vs[t.v[k] as usize]);
                        p.positions.push(v.map(|x| x as f32));
                        let n = c.n.map(f64::from);
                        p.normals.push(
                            unit([0, 1, 2].map(|i| (0..3).map(|j| to[j][i] * n[j]).sum()))
                                .map(|x| x as f32),
                        );
                        p.uv0.push(c.uv);
                        if self.uv1 {
                            p.uv1.push(c.uv1);
                        }
                        if self.col {
                            p.colors.push(c.col);
                        }
                        p.positions.len() as u32 - 1
                    });
                }
                // a polygon is kept where its triangles are a fan from one corner
                let more = last == Some(t.poly)
                    && !flip
                    && ix[0] == first
                    && p.indices.len() >= 3
                    && p.indices[p.indices.len() - 1] == ix[1];
                if more {
                    *p.faces.last_mut().expect("a face") += 1;
                } else {
                    p.faces.push(1);
                }
                (last, first) = (Some(t.poly), ix[0]);
                if flip {
                    ix.swap(1, 2);
                }
                p.indices.extend(ix);
            }
            d.prims.push(p);
        }
        let mats: Vec<Id> = order.iter().map_while(|s| self.mats[*s as usize]).collect();
        if !mats.is_empty() && mats.len() < order.len() {
            return no(
                "one of the shapes has no material",
                "give both a material: mat=Name or color=",
            );
        }
        Ok((d, mats))
    }

    /// The triangles of each polygon. `flat`: flat neighbours of one material become one polygon too.
    fn groups(&self, flat: bool) -> Vec<Vec<u32>> {
        let n = self.ts.len();
        let unit_n: Vec<V3> = self.ts.iter().map(|t| unit(self.normal(t))).collect();
        let mut up: Vec<u32> = (0..n as u32).collect();
        fn root(up: &mut [u32], mut i: u32) -> u32 {
            while up[i as usize] != i {
                up[i as usize] = up[up[i as usize] as usize];
                i = up[i as usize];
            }
            i
        }
        let eps = self.size() * 1e-6;
        let mut edge: HashMap<(u32, u32), u32> = HashMap::with_capacity(n * 2);
        for (i, t) in self.ts.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (t.v[k], t.v[(k + 1) % 3]);
                let Some(j) = edge.insert((a.min(b), a.max(b)), i as u32) else {
                    continue;
                };
                let o = &self.ts[j as usize];
                if o.slot != t.slot || !(flat || o.poly == t.poly) {
                    continue;
                }
                if dot(unit_n[i], unit_n[j as usize]) < 1.0 - 1e-9 {
                    continue;
                }
                // the group stays in the plane of its first triangle
                let r = root(&mut up, j) as usize;
                let p = self.vs[self.ts[r].v[0] as usize];
                if self
                    .place(t)
                    .iter()
                    .any(|v| dot(sub(*v, p), unit_n[r]).abs() > eps)
                {
                    continue;
                }
                let me = root(&mut up, i as u32);
                up[me as usize] = r as u32;
            }
        }
        let mut of: HashMap<u32, usize> = HashMap::new();
        let mut out: Vec<Vec<u32>> = vec![];
        for i in 0..n as u32 {
            let r = root(&mut up, i);
            let g = *of.entry(r).or_insert_with(|| {
                out.push(vec![]);
                out.len() - 1
            });
            out[g].push(i);
        }
        out
    }

    /// The outline of a group of triangles; `None` with holes or when it touches itself.
    fn outline(&self, g: &[u32]) -> Option<Vec<usize>> {
        if let [t] = g {
            return Some(self.ts[*t as usize].v.map(|v| v as usize).to_vec());
        }
        let mut next: HashMap<u32, u32> = HashMap::new();
        let mut all: std::collections::HashSet<(u32, u32)> = Default::default();
        for t in g {
            let v = self.ts[*t as usize].v;
            for k in 0..3 {
                all.insert((v[k], v[(k + 1) % 3]));
            }
        }
        for (a, b) in &all {
            if !all.contains(&(*b, *a)) && next.insert(*a, *b).is_some() {
                return None;
            }
        }
        let v = self.ts[g[0] as usize].v;
        let start = v.into_iter().find(|v| next.contains_key(v))?;
        let start = start.min(*next.keys().min()?);
        let (mut at, mut o) = (start, vec![]);
        loop {
            o.push(at as usize);
            at = *next.get(&at)?;
            if at == start {
                break;
            }
            if o.len() > next.len() {
                return None;
            }
        }
        (o.len() == next.len() && o.len() > 2).then_some(o)
    }

    /// For sculta.
    fn poly(&self, flat: bool) -> PolyMesh {
        let mut m = PolyMesh::new();
        for v in &self.vs {
            m.add_vert(Vec3::new(v[0], v[1], v[2]));
        }
        let mut face = |v: Vec<usize>, slot: u16| {
            let f = m.add_face(v, 0, None);
            m.faces[f].mat_id = slot;
        };
        for g in self.groups(flat) {
            let slot = self.ts[g[0] as usize].slot;
            match self.outline(&g) {
                Some(o) => face(o, slot),
                None => {
                    for t in g {
                        face(self.ts[t as usize].v.map(|v| v as usize).to_vec(), slot);
                    }
                }
            }
        }
        m.compact_unused_verts();
        m
    }

    /// The mesh sculta gave back. Faces on the surface of `from` keep what that surface carried; new ones get the
    /// material of the nearest face, UVs in metres and normals smooth below `deg`.
    fn take(m: &PolyMesh, from: &[&Body], deg: f64, key: u64) -> Body {
        let mut b = Body {
            vs: m.verts.iter().map(|v| [v.x, v.y, v.z]).collect(),
            uv: true,
            uv1: from.iter().any(|b| b.uv1),
            col: from.iter().any(|b| b.col),
            key,
            ..Body::default()
        };
        // materials, the first body's first; a body without any takes the first one of the others' target
        let own = from[0].mats.first().copied().flatten();
        let maps: Vec<Vec<u16>> = from
            .iter()
            .map(|f| f.mats.iter().map(|m| b.slot(m.or(own))).collect())
            .collect();
        let trees: Vec<Tree> = from.iter().map(|f| Tree::new(f)).collect();
        let eps = from[0].size() * 2e-6;
        let mut fresh = vec![];
        for (fi, f) in m.faces.iter().enumerate() {
            for c in m.triangulate_face_corners(fi) {
                let v = c.map(|k| f.verts[k] as u32);
                if v[0] == v[1] || v[1] == v[2] || v[0] == v[2] {
                    continue;
                }
                let p = v.map(|x| b.vs[x as usize]);
                let g = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                let mid = mul(add(add(p[0], p[1]), p[2]), 1.0 / 3.0);
                let un = unit(g);
                let mut best: Option<(f64, usize, u32, bool)> = None;
                for (i, t) in trees.iter().enumerate() {
                    let near = t.near(mid, un, eps);
                    if let Some((d, k, on)) = near {
                        // on the surface wins, then the nearer one
                        if best.is_none_or(|o| (on && !o.3) || (on == o.3 && d + eps < o.0)) {
                            best = Some((d, i, k, on));
                        }
                    }
                }
                let (_, i, k, on) = best.expect("a body has faces");
                let s = &from[i].ts[k as usize];
                let slot = maps[i][s.slot as usize];
                let c = if on {
                    let q = from[i].place(s);
                    let side = if dot(from[i].normal(s), g) < 0.0 {
                        -1.0
                    } else {
                        1.0
                    };
                    p.map(|p| {
                        let mut c = blend(&s.c, bary(p, &q));
                        c.n = c.n.map(|x| x * side);
                        c
                    })
                } else {
                    fresh.push(b.ts.len() as u32);
                    p.map(|p| Corner {
                        n: un.map(|x| x as f32),
                        uv: box_uv(p, un),
                        uv1: box_uv(p, un),
                        col: s.c[0].col,
                    })
                };
                if on && !from[i].uv {
                    // this shape had no UVs
                    b.ts.push(Tri {
                        v,
                        c: [0, 1, 2].map(|k| Corner {
                            uv: box_uv(p[k], un),
                            ..c[k]
                        }),
                        slot,
                        poly: fi as u32,
                    });
                } else {
                    b.ts.push(Tri {
                        v,
                        c,
                        slot,
                        poly: fi as u32,
                    });
                }
            }
        }
        b.smooth(&fresh, deg);
        b
    }

    /// New normals for these triangles, smooth where faces meet at less than `deg`.
    fn smooth(&mut self, which: &[u32], deg: f64) {
        if which.is_empty() {
            return;
        }
        let lim = deg.to_radians().cos() - 1e-6;
        let g: Vec<V3> = self.ts.iter().map(|t| self.normal(t)).collect();
        let mut at: Vec<Vec<u32>> = vec![vec![]; self.vs.len()];
        for (i, t) in self.ts.iter().enumerate() {
            for v in t.v {
                at[v as usize].push(i as u32);
            }
        }
        for i in which {
            let t = self.ts[*i as usize];
            let me = unit(g[*i as usize]);
            for k in 0..3 {
                let s = at[t.v[k] as usize]
                    .iter()
                    .map(|j| g[*j as usize])
                    .filter(|n| dot(unit(*n), me) >= lim)
                    .fold([0.0; 3], add);
                self.ts[*i as usize].c[k].n = unit(s).map(|x| x as f32);
            }
        }
    }

    /// Edges with a face on one side only.
    pub fn open(&self) -> usize {
        let mut e: HashMap<(u32, u32), i32> = HashMap::with_capacity(self.ts.len() * 2);
        for t in &self.ts {
            for k in 0..3 {
                let (a, b) = (t.v[k], t.v[(k + 1) % 3]);
                *e.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
            }
        }
        e.values().filter(|x| **x != 0).count()
    }
    pub fn volume(&self) -> f64 {
        self.ts
            .iter()
            .map(|t| {
                let [a, b, c] = self.place(t);
                dot(a, cross(b, c)) / 6.0
            })
            .sum()
    }
}

/// UVs of a new face: 1 is one metre, seen along the axis it faces most.
fn box_uv(p: V3, n: V3) -> [f32; 2] {
    let a = n.map(f64::abs);
    let (u, v) = if a[2] >= a[0] && a[2] >= a[1] {
        (p[0], p[1] * n[2].signum())
    } else if a[0] >= a[1] {
        (p[1] * n[0].signum(), p[2])
    } else {
        (-p[0] * n[1].signum(), p[2])
    };
    // glTF counts v from the top
    [u as f32, (1.0 - v) as f32]
}

fn bary(p: V3, q: &[V3; 3]) -> V3 {
    let (a, b, c) = (sub(q[1], q[0]), sub(q[2], q[0]), sub(p, q[0]));
    let (d00, d01, d11) = (dot(a, a), dot(a, b), dot(b, b));
    let (d20, d21) = (dot(c, a), dot(c, b));
    let k = d00 * d11 - d01 * d01;
    if k.abs() < 1e-300 {
        return [1.0, 0.0, 0.0];
    }
    let v = (d11 * d20 - d01 * d21) / k;
    let w = (d00 * d21 - d01 * d20) / k;
    [1.0 - v - w, v, w]
}

fn blend(c: &[Corner; 3], w: V3) -> Corner {
    let w = w.map(|x| x as f32);
    let mix = |f: &dyn Fn(&Corner) -> f32| w[0] * f(&c[0]) + w[1] * f(&c[1]) + w[2] * f(&c[2]);
    let n = [0, 1, 2].map(|i| mix(&|c| c.n[i]) as f64);
    Corner {
        n: unit(n).map(|x| x as f32),
        uv: [0, 1].map(|i| mix(&|c| c.uv[i])),
        uv1: [0, 1].map(|i| mix(&|c| c.uv1[i])),
        col: [0, 1, 2, 3].map(|i| mix(&|c| c.col[i])),
    }
}

/// Finds the nearest triangle of a body.
struct Tree {
    /// lo, hi, first child or first triangle, number of triangles (0 = two children)
    nodes: Vec<(V3, V3, u32, u32)>,
    ids: Vec<u32>,
    tri: Vec<([V3; 3], V3)>,
}

impl Tree {
    fn new(b: &Body) -> Tree {
        let tri: Vec<([V3; 3], V3)> =
            b.ts.iter()
                .map(|t| (b.place(t), unit(b.normal(t))))
                .collect();
        let mut t = Tree {
            nodes: vec![([0.0; 3], [0.0; 3], 0, 0)],
            ids: (0..tri.len() as u32).collect(),
            tri,
        };
        let mut todo = vec![(0usize, 0usize, t.ids.len())];
        while let Some((n, from, to)) = todo.pop() {
            let mut lo = [f64::MAX; 3];
            let mut hi = [f64::MIN; 3];
            for i in &t.ids[from..to] {
                for p in t.tri[*i as usize].0 {
                    for k in 0..3 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
            }
            if to - from <= 4 {
                t.nodes[n] = (lo, hi, from as u32, (to - from) as u32);
                continue;
            }
            let d = sub(hi, lo);
            let ax = (0..3)
                .max_by(|a, b| d[*a].total_cmp(&d[*b]))
                .expect("three");
            let mid = (from + to) / 2;
            let tri = &t.tri;
            let c = |i: &u32| tri[*i as usize].0.iter().map(|p| p[ax]).sum::<f64>();
            t.ids[from..to].select_nth_unstable_by(mid - from, |a, b| c(a).total_cmp(&c(b)));
            let kid = t.nodes.len();
            t.nodes.extend([([0.0; 3], [0.0; 3], 0, 0); 2]);
            t.nodes[n] = (lo, hi, kid as u32, 0);
            todo.push((kid, from, mid));
            todo.push((kid + 1, mid, to));
        }
        t
    }

    /// Distance, triangle, and whether `p` with normal `n` (either way round) lies on it.
    fn near(&self, p: V3, n: V3, eps: f64) -> Option<(f64, u32, bool)> {
        let gap = |lo: &V3, hi: &V3| {
            (0..3)
                .map(|k| (lo[k] - p[k]).max(p[k] - hi[k]).max(0.0).powi(2))
                .sum::<f64>()
        };
        let mut best: Option<(f64, u32)> = None;
        let mut on: Option<(f64, u32)> = None;
        let mut todo = vec![0usize];
        while let Some(i) = todo.pop() {
            let (lo, hi, a, count) = self.nodes[i];
            let d = gap(&lo, &hi);
            if d > best.map_or(f64::MAX, |b| b.0) && d > eps * eps {
                continue;
            }
            if count == 0 {
                let (x, y) = (a as usize, a as usize + 1);
                let far = gap(&self.nodes[x].0, &self.nodes[x].1)
                    > gap(&self.nodes[y].0, &self.nodes[y].1);
                todo.extend(if far { [x, y] } else { [y, x] });
                continue;
            }
            for t in &self.ids[a as usize..(a + count) as usize] {
                let (q, m) = &self.tri[*t as usize];
                let c = sub(p, closest(p, q));
                let d = dot(c, c);
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, *t));
                }
                let same = dot(*m, n).abs();
                if d <= eps * eps && same > 0.99999 && on.is_none_or(|o| same > o.0) {
                    on = Some((same, *t));
                }
            }
        }
        match (on, best) {
            (Some((_, t)), _) => Some((0.0, t, true)),
            (None, Some((d, t))) => Some((d.sqrt(), t, false)),
            _ => None,
        }
    }
}

/// The point of triangle `q` nearest to `p`.
fn closest(p: V3, q: &[V3; 3]) -> V3 {
    let w = bary(p, q);
    if w.iter().all(|x| *x >= 0.0) {
        return add(add(mul(q[0], w[0]), mul(q[1], w[1])), mul(q[2], w[2]));
    }
    let mut best = (f64::MAX, q[0]);
    for k in 0..3 {
        let (a, b) = (q[k], q[(k + 1) % 3]);
        let e = sub(b, a);
        let t = (dot(sub(p, a), e) / dot(e, e).max(1e-300)).clamp(0.0, 1.0);
        let c = add(a, mul(e, t));
        let d = sub(p, c);
        if dot(d, d) < best.0 {
            best = (dot(d, d), c);
        }
    }
    best.1
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Solid {
    Cut,
    Fuse,
    Common,
}

/// Which faces `inset` takes.
pub(crate) const SIDES: &[&str] = &[
    "all", "top", "bottom", "front", "back", "left", "right", "sides",
];

#[derive(Clone, Debug)]
pub(crate) enum Op {
    Solid(Solid),
    Bevel {
        width: f64,
        seg: usize,
        angle: f64,
    },
    Shell {
        wall: f64,
        open: bool,
    },
    Inset {
        by: f64,
        depth: f64,
        side: &'static str,
    },
    Remesh {
        size: f64,
    },
    /// `at`, `dir`: in the space of the shape.
    Brush {
        kind: Brush,
        at: Vec<V3>,
        r: f64,
        by: f64,
        dir: Option<V3>,
    },
    Warp(Warp, usize),
    /// One skin stretched around all of them.
    Hull,
    /// Laid on the surface of the second shape, `by` metres off it: straight along `dir`, or bent around `around`.
    Wrap {
        by: f64,
        dir: Option<V3>,
        around: Option<V3>,
    },
}

impl Op {
    /// A brush is told in world space: into the space of the shape.
    pub fn within(&self, back: &Mat4) -> Op {
        let mut o = self.clone();
        let turn = |d: &mut V3| *d = sub(mat4_point(back, *d), mat4_point(back, [0.0; 3]));
        match &mut o {
            Op::Brush { at, dir, .. } => {
                at.iter_mut().for_each(|p| *p = mat4_point(back, *p));
                dir.iter_mut().for_each(turn);
            }
            Op::Wrap { dir, around, .. } => dir.iter_mut().chain(around).for_each(turn),
            _ => {}
        }
        o
    }
}

/// The shape, and one line where something is worth knowing.
type Done = (Arc<Body>, Option<String>);
/// What was made last: a block runs again at every change of the scene.
static KEPT: LazyLock<Mutex<Vec<(u64, Done)>>> = LazyLock::new(Default::default);
const KEEP: usize = 256;
/// Triangles kept in all.
const KEEP_TRIS: usize = 4_000_000;

/// Faces below this angle are shaded as one round surface.
const ROUND: f64 = 40.0;

/// `a` after `op`; `tools` are in the same space.
pub(crate) fn run(a: &Arc<Body>, op: &Op, tools: &[Arc<Body>]) -> R<Done> {
    let key = hash(|h| {
        a.key.hash(h);
        format!("{op:?}").hash(h);
        tools.iter().for_each(|t| t.key.hash(h));
    });
    if let Some(x) = KEPT
        .lock()
        .expect("no panic inside")
        .iter()
        .find(|x| x.0 == key)
    {
        return Ok(x.1.clone());
    }
    let done = fresh(a, op, tools, key)?;
    let mut k = KEPT.lock().expect("no panic inside");
    k.push((key, done.clone()));
    while k.len() > KEEP
        || k.len() > 1 && k.iter().map(|x| x.1 .0.triangles()).sum::<usize>() > KEEP_TRIS
    {
        k.remove(0);
    }
    Ok(done)
}

/// Moves the inner faces of an inset straight in or out, with walls around them.
fn sink(m: &mut PolyMesh, depth: f64) {
    for i in 0..m.faces.len() {
        if !m.faces[i].has_tag("inner") {
            continue;
        }
        let d = m.face_normal(i) * depth;
        let old: Vec<usize> = m.faces[i].verts.to_vec();
        let new: Vec<usize> = old.iter().map(|v| m.add_vert(m.verts[*v] + d)).collect();
        let slot = m.faces[i].mat_id;
        for k in 0..old.len() {
            let n = (k + 1) % old.len();
            let f = m.add_face(vec![old[k], old[n], new[n], new[k]], 1, None);
            m.faces[f].mat_id = slot;
        }
        m.faces[i].verts = new.into();
    }
}

const CLOSE: &str =
    "a cut needs closed shapes: shell(A, 0.01) gives a surface a wall, remesh(A, 0.02) closes one";

fn fresh(a: &Arc<Body>, op: &Op, tools: &[Arc<Body>], key: u64) -> R<Done> {
    let was = a.open();
    let mut note = None;
    let hint = |e: &str| {
        let e = e.to_lowercase();
        if e.contains("watertight") || e.contains("open") || e.contains("boundary") {
            CLOSE.to_string()
        } else {
            "move one of them by a millimetre, or remesh(A, 0.02) first".into()
        }
    };
    let out = match op {
        Op::Solid(kind) => {
            for t in tools {
                if t.open() > 0 {
                    return no(
                        format!("the second shape is open ({} loose edges)", t.open()),
                        CLOSE,
                    );
                }
            }
            if was > 0 {
                return no(
                    format!("the first shape is open ({was} loose edges)"),
                    CLOSE,
                );
            }
            let k = match kind {
                Solid::Cut => BoolOp::Difference,
                Solid::Fuse => BoolOp::Union,
                Solid::Common => BoolOp::Intersect,
            };
            // the cut keeps what comes from different faces apart, also on one plane, and every further cut goes through the
            // splinters: for it all faces are one, and `take` finds what a new triangle lay on
            let one = |b: &Body| {
                let mut m = b.poly(false);
                m.faces.iter_mut().for_each(|f| f.lineage = 1);
                m
            };
            let ts: Vec<PolyMesh> = tools.iter().map(|t| one(t)).collect();
            let m = one(a);
            let r = match kind {
                // what all of them share: one after the other
                Solid::Common => ts.iter().try_fold(m, |m, t| {
                    boolean_batch(&m, std::slice::from_ref(t), k, None, 1)
                }),
                _ => boolean_batch(&m, &ts, k, None, 1),
            };
            let r = r.map_err(|e| {
                let h = hint(&e);
                (e, h)
            })?;
            let all: Vec<&Body> = std::iter::once(&**a)
                .chain(tools.iter().map(|t| &**t))
                .collect();
            let b = Body::take(&r, &all, ROUND, key);
            if b.ts.is_empty() {
                return no(
                    match kind {
                        Solid::Common => "the shapes do not touch: nothing is left",
                        _ => "nothing is left of it",
                    },
                    "check pos= and size= of both",
                );
            }
            let (x, y) = (a.volume(), b.volume());
            if (x - y).abs() <= x.abs() * 1e-9 {
                note = Some(match kind {
                    Solid::Cut => "nothing was cut: the shapes do not touch",
                    Solid::Fuse => "nothing was added: the second shape is inside the first",
                    Solid::Common => "nothing changed: the first shape is inside the second",
                });
            }
            b
        }
        Op::Bevel { width, seg, angle } => {
            let sel = EdgeSelector::Sharp { min_deg: *angle };
            let (m, warn) =
                sculta_core::ops::bevel_edges_with_warning(&a.poly(true), &sel, *width, *seg, 1)
                    .map_err(|e| {
                        if e.contains("0 edges") {
                            (
                                format!("no edge is sharper than {angle} degrees"),
                                "angle=20 takes softer edges too".to_string(),
                            )
                        } else {
                            (
                                e.trim_start_matches("bevel: ").to_string(),
                                "a smaller width, or bevel before cutting fine detail".into(),
                            )
                        }
                    })?;
            // a chamfer is flat; the strips of a round edge are shaded as one
            let deg = if *seg == 1 {
                30.0
            } else {
                130.0 / *seg as f64 + 5.0
            };
            let b = Body::take(&m, &[a], deg, key);
            return Ok((Arc::new(b), warn.map(|w| w.replace("bevel: ", ""))));
        }
        Op::Shell { wall, open } => {
            let m = a.poly(true);
            let r = sculta_core::deform::solidify_mesh(&m, *wall, -1.0, *open, 1).map_err(|e| {
                if e.contains("inside out") {
                    return (
                        format!("a wall of {wall} m does not fit in it"),
                        "a thinner wall".to_string(),
                    );
                }
                let h = if e.contains("open_top") {
                    "open=true takes the flat top away; without it the shape stays closed"
                } else {
                    "a thinner wall"
                };
                (e, h.to_string())
            })?;
            let b = Body::take(&r, &[a], ROUND, key);
            let (x, y) = (a.volume(), b.volume());
            use sculta_core::boolean::{check_self_intersections as meets, OverlapCheck};
            let through = |m: &PolyMesh| meets(m, 4_000_000) == OverlapCheck::Overlap;
            if was == 0 && (!(y > 0.0 && y < x) || through(&r) && !through(&m)) {
                return no(
                    format!("a wall of {wall} m does not fit in it"),
                    "a thinner wall",
                );
            }
            b
        }
        Op::Inset { by, depth, side } => {
            let sel = FaceSelector::parse_simple(side).map_err(|e| (e, String::new()))?;
            let mut r =
                sculta_core::ops::inset_faces(&a.poly(true), &sel, *by, 0.0, 1).map_err(|e| {
                    (
                        e.trim_start_matches("inset: ").to_string(),
                        "a smaller border, or side=top for one side".to_string(),
                    )
                })?;
            if *depth != 0.0 {
                sink(&mut r, *depth);
                use sculta_core::boolean::{check_self_intersections as meets, OverlapCheck};
                if *depth < 0.0 && meets(&r, 4_000_000) == OverlapCheck::Overlap {
                    return no(
                        format!("sunk by {} m the faces run into each other", -depth),
                        "less depth, or side=top for one side",
                    );
                }
            }
            Body::take(&r, &[a], ROUND, key)
        }
        Op::Brush {
            kind,
            at,
            r,
            by,
            dir,
        } => {
            let (b, n) = brush::brush(a, *kind, at, *r, *by, *dir, key)?;
            note = n;
            b
        }
        Op::Warp(w, axis) => brush::warp(a, w, *axis, key)?,
        Op::Wrap { by, dir, around } => made::wrap(a, &tools[0], *by, *dir, *around, key)?,
        Op::Hull => {
            let all: Vec<&Body> = std::iter::once(&**a).chain(tools.iter().map(|t| &**t)).collect();
            let ps: Vec<V3> = all.iter().flat_map(|b| b.vs.iter().copied()).collect();
            Body::take(&made::around(&ps)?, &all, ROUND, key)
        }
        Op::Remesh { size } => {
            let r = sculta_core::remesh::remesh_voxel(&a.poly(false), *size, 1)
                .map_err(|e| (e, "a size in metres: remesh(A, 0.02)".to_string()))?;
            let (lo, hi) = a.bounds();
            let d = sub(hi, lo);
            let least = d[0].max(d[1]).max(d[2]) / 128.0;
            if *size > 0.0 && least > *size {
                note = Some("remesh: finer than 128 cells, 128 were used");
            }
            Body::take(&r, &[a], 60.0, key)
        }
    };
    let now = out.open();
    if now > 0 && was == 0 {
        return Ok((
            Arc::new(out),
            Some(format!("the result is open: {now} loose edges")),
        ));
    }
    Ok((Arc::new(out), note.map(str::to_string)))
}

//! Meshes from arrays, and smooth normals.
use crate::run::{num_text, Val};
use kiln_ir::code::CodeError;
use kiln_ir::{MeshData, PrimData};
use rayon::prelude::*;

type R<T> = Result<T, CodeError>;

fn bad<X>(at: usize, m: impl Into<String>, h: impl Into<String>) -> R<X> {
    Err(CodeError::new(at, m, h))
}

/// Faces whose normals differ by more than this keep a hard edge, unless `smooth=` says otherwise.
const SMOOTH: f64 = 40.0;

pub(crate) fn points(v: Option<(&Val, usize)>, what: &str) -> R<Vec<[f32; 3]>> {
    Ok(match v {
        None => vec![],
        Some((Val::Vecs(v), _)) => v.clone(),
        Some((Val::Vec(v), _)) => vec![v.map(|x| x as f32)],
        Some((Val::List(v), _)) if v.is_empty() => vec![],
        Some((Val::Nums(v), _)) if v.len() % 3 == 0 => v
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| [c[0] as f32, c[1] as f32, c[2] as f32])
            .collect(),
        Some((_, at)) => {
            return bad(
                at,
                format!("{what}= needs a list of points"),
                format!("{what}=[[0, 0, 0], [1, 0, 0], [0, 1, 0]]"),
            )
        }
    })
}

/// The mesh of `verts faces uvs normals colors slots smooth`, one primitive per material slot.
pub(crate) fn build<'a>(get: &dyn Fn(&str) -> Option<(&'a Val, usize)>, at: usize) -> R<MeshData> {
    let g = |k: &str| get(k);
    let Some((_, vat)) = g("verts") else {
        return bad(
            at,
            "a mesh needs verts and faces",
            "mesh(verts=[[0, 0, 0], [1, 0, 0], [0, 1, 0]], faces=[[0, 1, 2]])",
        );
    };
    let vs = points(g("verts"), "verts")?;
    let nv = vs.len();
    let fat = g("faces").map_or(at, |x| x.1);
    let index = |x: f64, face: usize| -> R<u32> {
        if x < 0.0 || x >= nv as f64 || x.fract() != 0.0 {
            return bad(
                fat,
                format!("face {face} uses vertex {}, there are {nv}", num_text(x)),
                "vertices count from 0",
            );
        }
        Ok(x as u32)
    };
    // triangles, and the face each came from
    let (mut tri, mut of): (Vec<u32>, Vec<u32>) = (vec![], vec![]);
    let faces = match g("faces") {
        None => {
            return bad(
                at,
                "a mesh needs faces",
                "faces=[[0, 1, 2]] or a flat list, three per triangle",
            )
        }
        Some((Val::Nums(v), _)) => {
            if v.len() % 3 != 0 {
                return bad(
                    fat,
                    format!("{} numbers are no whole triangles", v.len()),
                    "three per triangle, or a list per face",
                );
            }
            tri = v
                .iter()
                .enumerate()
                .map(|(i, x)| index(*x, i / 3))
                .collect::<R<_>>()?;
            of = (0..v.len() as u32 / 3).collect();
            v.len() / 3
        }
        Some((Val::Vecs(v), _)) => {
            tri = v
                .iter()
                .flatten()
                .enumerate()
                .map(|(i, x)| index(*x as f64, i / 3))
                .collect::<R<_>>()?;
            of = (0..v.len() as u32).collect();
            v.len()
        }
        Some((Val::List(v), _)) => {
            for (i, f) in v.iter().enumerate() {
                let c: Vec<f64> = match f {
                    Val::Nums(c) => c.clone(),
                    Val::Vec(c) => c.to_vec(),
                    _ => {
                        return bad(
                            fat,
                            format!("face {i} is no list of vertex numbers"),
                            "faces=[[0, 1, 2, 3]]",
                        )
                    }
                };
                if c.len() < 3 {
                    return bad(
                        fat,
                        format!("face {i} has {} vertices", c.len()),
                        "three or more",
                    );
                }
                let c = c.iter().map(|x| index(*x, i)).collect::<R<Vec<_>>>()?;
                for k in 1..c.len() - 1 {
                    tri.extend([c[0], c[k], c[k + 1]]);
                    of.push(i as u32);
                }
            }
            v.len()
        }
        Some((_, at)) => {
            return bad(
                at,
                "faces= needs lists of vertex numbers",
                "faces=[[0, 1, 2], [2, 3, 0]]",
            )
        }
    };
    if vs.is_empty() || tri.is_empty() {
        return bad(vat, "this mesh is empty", "it needs at least one face");
    }
    let per = |k: &str| -> R<Vec<[f32; 3]>> {
        let v = points(g(k), k)?;
        if !v.is_empty() && v.len() != nv {
            return bad(
                g(k).map_or(at, |x| x.1),
                format!("{k}= has {} items for {nv} vertices", v.len()),
                "one per vertex",
            );
        }
        Ok(v)
    };
    let (uv, mut nor, col) = (per("uvs")?, per("normals")?, per("colors")?);
    let mut keep: Vec<u32> = (0..nv as u32).collect();
    if nor.is_empty() {
        let deg = match g("smooth") {
            None => SMOOTH,
            Some((Val::Num(v), _)) => *v,
            Some((_, at)) => {
                return bad(
                    at,
                    "smooth= is an angle",
                    "smooth=40; 0 = flat faces, 180 = all smooth",
                )
            }
        };
        (tri, keep, nor) = normals(&vs, &tri, deg);
    }
    let slots: Vec<u32> = match g("slots") {
        None => vec![0; faces],
        Some((Val::Nums(v), _))
            if v.len() == faces && v.iter().all(|x| (0.0..64.0).contains(x)) =>
        {
            v.iter().map(|x| *x as u32).collect()
        }
        Some((Val::Nums(v), at)) => {
            return bad(
                at,
                format!("slots= has {} items for {faces} faces", v.len()),
                "one material number (0 to 63) per face",
            )
        }
        Some((_, at)) => return bad(at, "slots= needs a number per face", "slots=[0, 0, 1]"),
    };
    let runs = |of: &mut dyn Iterator<Item = u32>| -> Vec<u32> {
        let (mut o, mut last): (Vec<u32>, _) = (vec![], None);
        for f in of {
            if last == Some(f) {
                *o.last_mut().expect("a face") += 1;
            } else {
                o.push(1);
                last = Some(f);
            }
        }
        o
    };
    let pick = |ix: Vec<u32>, all: bool| -> PrimData {
        // only the vertices these faces use
        let (mut map, mut used) = (vec![], vec![]);
        let indices = if all {
            used = keep.clone();
            ix
        } else {
            map.resize(keep.len(), u32::MAX);
            let mut o = Vec::with_capacity(ix.len());
            for i in ix {
                let m = &mut map[i as usize];
                if *m == u32::MAX {
                    *m = used.len() as u32;
                    used.push(i);
                }
                o.push(*m);
            }
            o
        };
        let n = if all {
            nor.clone()
        } else {
            used.iter().map(|i| nor[*i as usize]).collect()
        };
        let src: Vec<u32> = if all {
            used
        } else {
            used.iter().map(|i| keep[*i as usize]).collect()
        };
        PrimData {
            positions: src.iter().map(|i| vs[*i as usize]).collect(),
            normals: n,
            uv0: if uv.is_empty() {
                vec![]
            } else {
                src.iter()
                    .map(|i| [uv[*i as usize][0], 1.0 - uv[*i as usize][1]])
                    .collect()
            },
            colors: if col.is_empty() {
                vec![]
            } else {
                src.iter()
                    .map(|i| {
                        [
                            col[*i as usize][0],
                            col[*i as usize][1],
                            col[*i as usize][2],
                            1.0,
                        ]
                    })
                    .collect()
            },
            indices,
            ..Default::default()
        }
    };
    let top = slots.iter().max().copied().unwrap_or(0);
    let prims = if top == 0 {
        let mut p = pick(tri, true);
        p.faces = runs(&mut of.iter().copied());
        vec![p]
    } else {
        (0..=top)
            .map(|s| {
                let t = tri
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .zip(&of)
                    .filter(|x| slots[*x.1 as usize] == s)
                    .flat_map(|x| x.0.iter().copied())
                    .collect();
                let mut p = pick(t, false);
                p.faces = runs(&mut of.iter().copied().filter(|f| slots[*f as usize] == s));
                p
            })
            .collect()
    };
    Ok(MeshData { prims })
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt();
    if l > 0.0 {
        a.map(|x| x / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// Corners by vertex: `at[v]..at[v + 1]` of the second list.
fn corners(n: usize, key: impl Fn(usize) -> usize, count: usize) -> (Vec<u32>, Vec<u32>) {
    let mut at = vec![0u32; n + 1];
    (0..count).for_each(|c| at[key(c) + 1] += 1);
    (0..n).for_each(|i| at[i + 1] += at[i]);
    let mut fill = at.clone();
    let mut list = vec![0u32; count];
    for c in 0..count {
        let f = &mut fill[key(c)];
        list[*f as usize] = c as u32;
        *f += 1;
    }
    (at, list)
}

/// Normals that are smooth where faces meet at less than `deg`; vertices on harder edges are split. Gives the
/// triangles, the source of every vertex, and the normals.
fn normals(vs: &[[f32; 3]], tri: &[u32], deg: f64) -> (Vec<u32>, Vec<u32>, Vec<[f32; 3]>) {
    // area weighted face normals
    let f: Vec<[f32; 3]> = tri
        .par_chunks_exact(3)
        .map(|t| {
            let [a, b, c] = [0, 1, 2].map(|k| vs[t[k] as usize]);
            cross(sub(b, a), sub(c, a))
        })
        .collect();
    let (at, list) = corners(vs.len(), |c| tri[c] as usize, tri.len());
    let lim = if deg >= 180.0 {
        -2.0
    } else {
        deg.max(0.0).to_radians().cos() as f32 - 1e-4
    };
    let sum = |it: &mut dyn Iterator<Item = [f32; 3]>| {
        it.fold([0.0; 3], |s: [f32; 3], n| {
            [s[0] + n[0], s[1] + n[1], s[2] + n[2]]
        })
    };
    // per vertex: its different normals, and which one each corner uses
    let per: Vec<(Vec<[f32; 3]>, Vec<u8>)> = (0..vs.len())
        .into_par_iter()
        .map(|v| {
            let cs = &list[at[v] as usize..at[v + 1] as usize];
            let ns: Vec<[f32; 3]> = cs.iter().map(|c| f[*c as usize / 3]).collect();
            let us: Vec<[f32; 3]> = ns.iter().map(|n| unit(*n)).collect();
            if lim < -1.0
                || us.iter().all(|u| us.iter().all(|w| dot(*u, *w) >= lim))
                || cs.len() > 200
            {
                return (vec![unit(sum(&mut ns.iter().copied()))], vec![0; cs.len()]);
            }
            let mut out: Vec<[f32; 3]> = vec![];
            let which = us
                .iter()
                .map(|u| {
                    let n = unit(sum(&mut ns
                        .iter()
                        .zip(&us)
                        .filter(|x| dot(*u, *x.1) >= lim)
                        .map(|x| *x.0)));
                    match out.iter().position(|o| dot(*o, n) > 0.9999) {
                        Some(i) => i as u8,
                        None => {
                            out.push(n);
                            out.len() as u8 - 1
                        }
                    }
                })
                .collect();
            (out, which)
        })
        .collect();
    let (mut src, mut nor) = (Vec::with_capacity(vs.len()), Vec::with_capacity(vs.len()));
    let mut t = tri.to_vec();
    for (v, (ns, which)) in per.iter().enumerate() {
        let first = src.len() as u32;
        for n in ns {
            src.push(v as u32);
            nor.push(*n);
        }
        for (c, w) in list[at[v] as usize..at[v + 1] as usize].iter().zip(which) {
            t[*c as usize] = first + *w as u32;
        }
    }
    (t, src, nor)
}

/// Recomputes normals after vertices moved: vertices that shared a point and a normal keep sharing one.
pub struct Smooth {
    group: Vec<u32>,
    at: Vec<u32>,
    list: Vec<u32>,
    tri: Vec<u32>,
    pub used: bool,
}

impl Smooth {
    pub fn new(p: &PrimData) -> Smooth {
        let n = p.positions.len();
        let tri = if p.indices.is_empty() {
            (0..n as u32).collect()
        } else {
            p.indices.clone()
        };
        let mut seen = std::collections::HashMap::with_capacity(n);
        let group: Vec<u32> = (0..n)
            .map(|i| {
                let q = |v: f32| (v * 1e5).round() as i64;
                let nn = p.normals.get(i).copied().unwrap_or([0.0; 3]);
                let k = (p.positions[i].map(q), nn.map(|v| (v * 1e3).round() as i32));
                let m = seen.len() as u32;
                *seen.entry(k).or_insert(m)
            })
            .collect();
        let (at, list) = corners(seen.len(), |c| group[tri[c] as usize] as usize, tri.len());
        Smooth {
            group,
            at,
            list,
            tri,
            used: p.mode == 4 && !p.normals.is_empty(),
        }
    }
    pub fn normals(&self, pos: &[[f32; 3]]) -> Vec<[f32; 3]> {
        let f: Vec<[f32; 3]> = self
            .tri
            .par_chunks_exact(3)
            .with_min_len(4096)
            .map(|t| {
                let [a, b, c] = [0, 1, 2].map(|k| pos[t[k] as usize]);
                cross(sub(b, a), sub(c, a))
            })
            .collect();
        let g: Vec<[f32; 3]> = (0..self.at.len() - 1)
            .into_par_iter()
            .with_min_len(4096)
            .map(|v| {
                let mut s = [0.0f32; 3];
                for c in &self.list[self.at[v] as usize..self.at[v + 1] as usize] {
                    let n = f[*c as usize / 3];
                    s = [s[0] + n[0], s[1] + n[1], s[2] + n[2]];
                }
                unit(s)
            })
            .collect();
        self.group
            .par_iter()
            .with_min_len(8192)
            .map(|i| g[*i as usize])
            .collect()
    }
}

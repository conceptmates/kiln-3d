//! Google's GNM body model (github.com/google, Apache-2.0): 37,105 points that 349 numbers shape, and 64 joints.
//!
//! It comes as two files of numpy arrays, 112 MB. What is used of them is kept in one file of 53 MB that is read at once.
//! Places are in Kiln's axes from here on: metres, z up, the person looks along -y, its left is +x.
use crate::geo::*;
use crate::npz::Npz;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::Path;

/// A way the points can go: `v * k` metres for each, from point `from` on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Way {
    pub name: String,
    pub from: u32,
    pub k: f32,
    pub v: Vec<[i16; 3]>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    /// The mean person, standing with the arms a little out.
    pub rest: Vec<V>,
    pub joints: Vec<V>,
    pub names: Vec<String>,
    /// The joint each one hangs on; the first is its own.
    pub up: Vec<u32>,
    pub quads: Vec<[u32; 4]>,
    /// Places in the picture of the skin, v from the top; four for each quad.
    pub uvs: Vec<[f32; 2]>,
    /// The groups each point is in, one bit each, and their names.
    pub groups: Vec<u64>,
    pub group_names: Vec<String>,
    pub bind: Vec<[(u32, f32); 4]>,
    /// 61 lengths of bones, 100 bodies, 100 faces, 8 hands.
    pub shape: Vec<Way>,
    /// What each of them does to the joints.
    pub shape_joints: Vec<V>,
    /// Turns 61 plain numbers into the lengths of bones that go together.
    pub skel: Vec<f32>,
    /// Named movements of the face (OpenXR's list).
    pub faces: Vec<Way>,
}

pub const BONES: usize = 61;
pub const BODIES: usize = 100;
pub const FACES: usize = 100;
const MAGIC: &[u8] = b"kiln people 1\n";

/// The model's picture gives the face a tenth of its room. Here it gets a third: columns and rows through it grow wider,
/// the others narrower, and no two places fall together.
fn spread(t: [f32; 2]) -> [f32; 2] {
    let u = crate::zones::line(t[0], &[(0.0, 0.0), (0.085, 0.050), (0.405, 0.660), (0.495, 0.720), (1.0, 1.0)]);
    let v = crate::zones::line(t[1], &[(0.0, 0.0), (0.095, 0.050), (0.355, 0.640), (0.485, 0.745), (1.0, 1.0)]);
    [u, v]
}

fn kiln(p: &[f32]) -> V {
    [p[0], -p[2], p[1]]
}

fn way(name: &str, v: &[f32]) -> Way {
    let p: Vec<V> = v.as_chunks::<3>().0.iter().map(|p| kiln(p)).collect();
    let k = p.iter().flatten().fold(0.0f32, |a, v| a.max(v.abs())) / 32767.0;
    let on = |p: &V| p.iter().any(|v| v.abs() > 1e-6);
    let (from, to) = (p.iter().position(on).unwrap_or(0), p.iter().rposition(on).map_or(0, |i| i + 1));
    let v = p[from..to.max(from)].iter().map(|p| p.map(|v| (v / k.max(1e-30)).round() as i16)).collect();
    Way { name: name.into(), from: from as u32, k, v }
}

/// Which point of the body each point of the head alone is. Eyes, teeth and tongue have their faces in the same order; over
/// the skin the pairs spread from the tip of the nose, face by face.
fn partners(head: &[[u32; 4]], alone: &[V], skin: &[bool], body: &[[u32; 4]], rest: &[V]) -> Option<Vec<u32>> {
    if head.len() != body.len() {
        return None;
    }
    let is_skin = |q: &[u32; 4]| skin[q[0] as usize];
    let mut to = vec![u32::MAX; alone.len()];
    let (mut off, mut n) = ([0.0f64; 3], 0.0);
    for (q, b) in head.iter().zip(body).filter(|(q, _)| !is_skin(q)) {
        for (p, t) in q.iter().zip(b) {
            to[*p as usize] = *t;
            (0..3).for_each(|k| off[k] += f64::from(rest[*t as usize][k]) - f64::from(alone[*p as usize][k]));
            n += 1.0;
        }
    }
    let off = off.map(|v| (v / n) as f32);
    let edges = |list: &[[u32; 4]]| -> HashMap<(u32, u32), (usize, usize)> { list.iter().enumerate().filter(|(i, _)| is_skin(&head[*i])).flat_map(|(i, q)| (0..4).map(move |k| ((q[k], q[(k + 1) % 4]), (i, k)))).collect() };
    let (from, into) = (edges(head), edges(body));
    let front = |q: &[u32; 4]| q.iter().map(|i| -alone[*i as usize][1]).sum::<f32>();
    let first = (0..head.len()).filter(|i| is_skin(&head[*i])).max_by(|a, b| front(&head[*a]).total_cmp(&front(&head[*b])))?;
    let near = |p: u32| {
        let p = add(alone[p as usize], off);
        let far = |i: &u32| len(sub(rest[*i as usize], p));
        into.keys().map(|e| e.0).min_by(|a, b| far(a).total_cmp(&far(b))).filter(|i| far(i) < 1e-5)
    };
    let mut done = vec![false; head.len()];
    let mut next = vec![(first, 0, *into.get(&(near(head[first][0])?, near(head[first][1])?))?)];
    done[first] = true;
    while let Some((i, a, (j, b))) = next.pop() {
        for r in 0..4 {
            let (p, t) = (head[i][(a + r) % 4], body[j][(b + r) % 4]);
            let old = std::mem::replace(&mut to[p as usize], t);
            if old != u32::MAX && old != t {
                return None;
            }
            // the face on the other side of this edge
            let (q, u) = (head[i][(a + r + 1) % 4], body[j][(b + r + 1) % 4]);
            match (from.get(&(q, p)), into.get(&(u, t))) {
                (Some((i, a)), Some(b)) if !std::mem::replace(&mut done[*i], true) => next.push((*i, *a, *b)),
                (Some(_), Some(_)) | (None, None) => {}
                _ => return None,
            }
        }
    }
    to.iter().all(|t| *t != u32::MAX).then_some(to)
}

impl Model {
    /// From the bytes of `gnm_body.npz` and `gnm_openxr_head.npz`.
    pub fn read(body: &[u8], head: &[u8]) -> Result<Model, String> {
        let z = Npz::new(body)?;
        let v3 = |v: Vec<f32>| -> Vec<V> { v.as_chunks::<3>().0.iter().map(|p| kiln(p)).collect() };
        let mut m = Model {
            rest: v3(z.get("template_vertex_positions")?.f32s()?),
            joints: v3(z.get("template_joint_positions")?.f32s()?),
            names: z.get("joint_names")?.words()?,
            group_names: z.get("vertex_group_names")?.words()?,
            uvs: z.get("quad_uvs")?.f32s()?.as_chunks::<2>().0.iter().map(|t| [t[0], 1.0 - t[1]]).collect(),
            quads: z.get("quads")?.whole()?.as_chunks::<4>().0.to_vec(),
            skel: z.get("skeletal_pca_mapping")?.f32s()?,
            ..Model::default()
        };
        m.up = z.get("joint_parent_indices")?.whole()?.iter().enumerate().map(|(i, u)| if *u as usize >= m.names.len() { i as u32 } else { *u }).collect();
        let n = m.rest.len();
        let g = z.get("vertex_groups")?.f32s()?;
        m.groups = (0..n).map(|i| (0..m.group_names.len()).filter(|k| g[k * n + i] > 0.5).fold(0, |a, k| a | 1 << k)).collect();
        let w = z.get("skinning_weights")?.f32s()?;
        m.bind = (0..n)
            .map(|i| {
                let mut b: Vec<(u32, f32)> = (0..m.names.len()).map(|j| (j as u32, w[j * n + i])).collect();
                b.sort_by(|a, b| b.1.total_cmp(&a.1));
                let all: f32 = b[..4].iter().map(|b| b.1).sum();
                std::array::from_fn(|k| (b[k].0, b[k].1 / all))
            })
            .collect();
        let names = z.get("identity_names")?.words()?;
        let used: Vec<usize> = (0..names.len()).filter(|i| ["skel_", "body_", "face_", "hand_"].iter().any(|p| names[*i].starts_with(p))).collect();
        let v = z.get("vertex_identity_basis")?.f32s()?;
        m.shape = used.par_iter().map(|&i| way(&names[i], &v[i * n * 3..][..n * 3])).collect();
        drop(v);
        let j = z.get("joint_identity_basis")?.f32s()?;
        m.shape_joints = used.iter().flat_map(|i| v3(j[i * m.names.len() * 3..][..m.names.len() * 3].to_vec())).collect();
        // the head alone is the same mesh with its points, and the faces of its skin, in another order
        let h = Npz::new(head)?;
        let bit = m.bit("head")?;
        let of: Vec<[u32; 4]> = m.quads.iter().filter(|q| q.iter().all(|i| m.groups[*i as usize] & bit != 0)).copied().collect();
        let alone = v3(h.get("template_vertex_positions")?.f32s()?);
        let k = alone.len();
        let at = h.get("vertex_group_names")?.words()?.iter().position(|g| g == "skin").ok_or("no skin in the head")?;
        let skin: Vec<bool> = h.get("vertex_groups")?.f32s()?[at * k..][..k].iter().map(|g| *g > 0.5).collect();
        let to = partners(h.get("quads")?.whole()?.as_chunks::<4>().0, &alone, &skin, &of, &m.rest).ok_or("the head of gnm_openxr_head.npz is another one")?;
        let e = h.get("expression_basis")?.f32s()?;
        m.faces = h.get("expression_names")?.words()?.iter().enumerate().map(|(i, name)| {
            let mut all = vec![0.0f32; n * 3];
            for (p, t) in to.iter().enumerate() {
                all[*t as usize * 3..][..3].copy_from_slice(&e[(i * k + p) * 3..][..3]);
            }
            way(name, &all)
        }).collect();
        Ok(m)
    }

    fn bit(&self, group: &str) -> Result<u64, String> {
        self.group_names.iter().position(|g| g == group).map(|i| 1 << i).ok_or_else(|| format!("no group {group}"))
    }
    /// The bits of some groups together. The names are the model's own: a wrong one is a mistake in this crate.
    pub fn bits(&self, groups: &[&str]) -> u64 {
        groups.iter().map(|g| self.bit(g).expect("a group of the model")).fold(0, |a, b| a | b)
    }
    pub fn joint(&self, name: &str) -> usize {
        self.names.iter().position(|n| n == name).expect("a joint of the model")
    }
    pub fn tris(&self) -> Vec<[u32; 3]> {
        self.quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect()
    }

    /// The points and joints of the person with the numbers `z`, one for each way of [`Model::shape`].
    pub fn figure(&self, z: &[f32]) -> (Vec<V>, Vec<V>) {
        const PART: usize = 1024;
        let mut v = self.rest.clone();
        v.par_chunks_mut(PART).enumerate().for_each(|(c, part)| {
            let first = c * PART;
            for (w, z) in self.shape.iter().zip(z).filter(|w| *w.1 != 0.0) {
                let from = w.from as usize;
                let (a, b) = (from.max(first), (from + w.v.len()).min(first + part.len()));
                for i in a..b {
                    let d = w.v[i - from];
                    (0..3).for_each(|k| part[i - first][k] += f32::from(d[k]) * w.k * z);
                }
            }
        });
        let mut j = self.joints.clone();
        for (w, z) in self.shape_joints.chunks_exact(j.len()).zip(z) {
            j.iter_mut().zip(w).for_each(|(j, d)| *j = on(*j, *d, *z));
        }
        (v, j)
    }

    /// Adds a movement of the face.
    pub fn pull(&self, v: &mut [V], name: &str, k: f32) -> bool {
        let Some(w) = self.faces.iter().find(|w| w.name == name) else { return false };
        for (p, d) in v[w.from as usize..].iter_mut().zip(&w.v) {
            (0..3).for_each(|a| p[a] += f32::from(d[a]) * w.k * k);
        }
        true
    }

    /// Turns joints: `turns` holds a joint, an axis and degrees, in the axes of the person, about the joint and on top of
    /// what the joints above it do.
    pub fn pose(&self, v: &mut [V], j: &mut [V], turns: &[(usize, V, f32)]) {
        let n = j.len();
        // Each joint as three turned axes and a place.
        let mut at: Vec<([V; 3], V)> = Vec::with_capacity(n);
        let go = |m: &([V; 3], V), p: V| on(on(on(m.1, m.0[0], p[0]), m.0[1], p[1]), m.0[2], p[2]);
        let way = |m: &([V; 3], V), p: V| on(on(mul(m.0[0], p[0]), m.0[1], p[1]), m.0[2], p[2]);
        for i in 0..n {
            let mut own = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            for (_, axis, deg) in turns.iter().filter(|t| t.0 == i) {
                own = own.map(|a| turn(a, unit(*axis), *deg));
            }
            let m = if self.up[i] as usize == i {
                (own, sub(j[i], way(&(own, [0.0; 3]), j[i])))
            } else {
                let up = &at[self.up[i] as usize];
                let r = own.map(|a| way(up, a));
                (r, sub(go(up, j[i]), way(&(r, [0.0; 3]), j[i])))
            };
            at.push(m);
        }
        v.par_iter_mut().zip(&self.bind).for_each(|(p, b)| {
            *p = b.iter().filter(|b| b.1 > 0.0).fold([0.0; 3], |a, (k, w)| on(a, go(&at[*k as usize], *p), *w));
        });
        for (j, m) in j.iter_mut().zip(&at) {
            *j = go(m, *j);
        }
    }

    pub fn save(&self, to: &Path) -> Result<(), String> {
        let mut b = MAGIC.to_vec();
        let mut put = |v: &[u8]| {
            b.extend((v.len() as u64).to_le_bytes());
            b.extend(v);
        };
        let f = |v: &[f32]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        let u = |v: &[u32]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        put(&f(self.rest.as_flattened()));
        put(&f(self.joints.as_flattened()));
        put(self.names.join("\n").as_bytes());
        put(self.group_names.join("\n").as_bytes());
        put(&u(&self.up));
        put(&u(self.quads.as_flattened()));
        put(&f(self.uvs.as_flattened()));
        put(&self.groups.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>());
        put(&u(&self.bind.iter().flatten().map(|b| b.0).collect::<Vec<_>>()));
        put(&f(&self.bind.iter().flatten().map(|b| b.1).collect::<Vec<_>>()));
        put(&f(self.shape_joints.as_flattened()));
        put(&f(&self.skel));
        for ways in [&self.shape, &self.faces] {
            put(ways.iter().map(|w| w.name.as_str()).collect::<Vec<_>>().join("\n").as_bytes());
            put(&u(&ways.iter().map(|w| w.from).collect::<Vec<_>>()));
            put(&f(&ways.iter().map(|w| w.k).collect::<Vec<_>>()));
            for w in ways {
                put(&w.v.as_flattened().iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>());
            }
        }
        let part = to.with_extension(format!("part{}", std::process::id()));
        let say = |e: std::io::Error| format!("{}: {e}", to.display());
        std::fs::write(&part, &b).map_err(say)?;
        std::fs::rename(&part, to).map_err(say)
    }

    pub fn open(from: &Path) -> Result<Model, String> {
        let b = std::fs::read(from).map_err(|e| format!("{}: {e}", from.display()))?;
        Self::unpack(&b).ok_or_else(|| format!("{} is broken: delete it, it is made anew", from.display()))
    }
    fn unpack(b: &[u8]) -> Option<Model> {
        let mut at = b.starts_with(MAGIC).then_some(MAGIC.len())?;
        let mut take = || -> Option<&[u8]> {
            let n = u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?) as usize;
            let v = b.get(at + 8..(at + 8).checked_add(n)?)?;
            at += 8 + n;
            Some(v)
        };
        let f = |b: &[u8]| b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect::<Vec<f32>>();
        let u = |b: &[u8]| b.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect::<Vec<u32>>();
        let v3 = |b: &[u8]| f(b).as_chunks::<3>().0.to_vec();
        let words = |b: &[u8]| String::from_utf8_lossy(b).split('\n').map(String::from).collect::<Vec<_>>();
        let mut m = Model { rest: v3(take()?), joints: v3(take()?), names: words(take()?), group_names: words(take()?), up: u(take()?), ..Model::default() };
        m.quads = u(take()?).as_chunks::<4>().0.to_vec();
        m.uvs = f(take()?).as_chunks::<2>().0.iter().map(|t| spread(*t)).collect();
        m.groups = take()?.as_chunks::<8>().0.iter().map(|c| u64::from_le_bytes(*c)).collect();
        let (i, w) = (u(take()?), f(take()?));
        m.bind = i.as_chunks::<4>().0.iter().zip(w.as_chunks::<4>().0).map(|(i, w)| std::array::from_fn(|k| (i[k], w[k]))).collect();
        m.shape_joints = v3(take()?);
        m.skel = f(take()?);
        for ways in [&mut m.shape, &mut m.faces] {
            let (names, from, k) = (words(take()?), u(take()?), f(take()?));
            for ((name, from), k) in names.into_iter().zip(from).zip(k) {
                let v = take()?.as_chunks::<6>().0.iter().map(|c| std::array::from_fn(|a| i16::from_le_bytes([c[2 * a], c[2 * a + 1]]))).collect();
                ways.push(Way { name, from, k, v });
            }
        }
        Some(m)
    }
}

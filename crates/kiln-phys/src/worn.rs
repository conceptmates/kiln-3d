//! Clothes on a body that moves: a cloth whose object hangs on a skeleton.
//!
//! * The body is the skin of that skeleton, posed [`per_frame`] times a frame. Between two poses each place of it goes
//!   straight.
//! * Once a pose, each point of the cloth looks for the skin nearest to it. Until the next pose that place carries it
//!   along (friction) and keeps it outside. It looks at its own part of the body and, before that, at all the others: a
//!   sleeve lies on its arm and only then on the trunk beside it.
//! * In itself an edge keeps its length, two triangles lie flat across their edge, a hem keeps its curve, and no point is
//!   farther from where the piece rests (shoulders, waistband) than the cloth is long (Kim, Chentanez and Müller 2012).
//! * What lies over another piece is simulated after it, and lies on it too.
//! * Before the film the body goes from the pose the piece was made in to its first one.
//!
//! What is drawn may have two layers, hems and pockets: each of its points is held by a face of the simulated mesh
//! ([`kiln_ir::worn`]).
use crate::cache::Hash;
use crate::mesh::ClothMesh;
use crate::setup::{ClothSet, Hier, Setup, V3};
use crate::{ClothReport, Host, PhysError};
use kiln_ir::math::{self, Mat4};
use kiln_ir::phys::FabricValues;
use kiln_ir::worn::{normals, Faces, Held, V};
use kiln_ir::{Id, MeshData, Scene};
use rayon::prelude::*;
use std::cmp::Reverse;

/// The two points of an edge and those opposite it.
type Edge = (u32, u32, [u32; 2]);
use std::collections::{BinaryHeap, HashMap};

/// The first three rows of a matrix.
type M = [[f32; 4]; 3];
/// The joints that move a point, and their shares.
pub type Bind = [(u16, f32); 4];
/// Where the points of a garment lie in each picture, and what there is to say about it.
pub type Done = (Vec<Vec<V>>, ClothReport);

/// Poses of the body a second, at least, and steps of the cloth from one to the next.
const RATE: f64 = 96.0;
const SUB: usize = 6;
/// Poses before the film: on the way to its first one, and in that one. For a single picture it hangs longer.
const WAY: usize = 72;
const STAY: usize = 36;
const STILL: usize = 144;
/// How far from a point it looks for skin, and the size of the cells it looks in, m.
const REACH: f32 = 0.04;
/// Skin farther than this from a piece as it was made is not its business, m.
const FAR: f32 = 0.12;
const CELL: f32 = 0.02;
/// Share of its speed against the skin next to it that a point loses in a second.
const DRAG: f32 = 3.0;
/// How far another part of the body can push a point in a step for it to hold on to that part, m: a thigh that swings by
/// does not take the other trouser leg along.
const PRESS: f32 = 5e-4;
/// How firmly cloth goes along with the skin where it is caught between two parts of the body, 0..1, and how much of its way
/// back to the place its joints give it goes in a step there.
const GRIP: f32 = 0.6;
const HOME: f32 = 0.02;
/// Most points of a simulated mesh.
pub const MOST: usize = 40_000;

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V, k: f32) -> V {
    [a[0] * k, a[1] * k, a[2] * k]
}
/// From `a` on along `b`, `k` times.
fn on(a: V, b: V, k: f32) -> V {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}
fn mix(a: V, b: V, k: f32) -> V {
    on(a, sub(b, a), k)
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len(a: V) -> f32 {
    dot(a, a).sqrt()
}
fn unit(a: V) -> V {
    mul(a, 1.0 / len(a).max(1e-12))
}

fn go(m: &M, p: V) -> V {
    std::array::from_fn(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3])
}

/// Points where their joints take them.
fn posed(v: &[V], bind: &[Bind], joints: &[M]) -> Vec<V> {
    v.par_iter()
        .zip(bind)
        .with_min_len(1024)
        .map(|(v, b)| {
            b.iter().filter(|b| b.1 > 0.0).fold([0.0; 3], |a, (j, w)| {
                joints.get(*j as usize).map_or(a, |m| on(a, go(m, *v), *w))
            })
        })
        .collect()
}

/// Edges with the corners opposite to them (`u32::MAX`: none), in the order they first come.
fn edges(f: &[[u32; 3]]) -> Vec<Edge> {
    let mut at: HashMap<(u32, u32), usize> = HashMap::new();
    let mut out: Vec<Edge> = vec![];
    for t in f {
        for k in 0..3 {
            let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            let key = (a.min(b), a.max(b));
            match at.get(&key) {
                Some(e) if out[*e].2[1] == u32::MAX => out[*e].2[1] = c,
                Some(_) => {}
                None => {
                    at.insert(key, out.len());
                    out.push((key.0, key.1, [c, u32::MAX]));
                }
            }
        }
    }
    out
}

/// The rims of a mesh, point after point.
fn rims(f: &[[u32; 3]]) -> Vec<Vec<u32>> {
    let half: std::collections::HashSet<(u32, u32)> = f
        .iter()
        .flat_map(|t| (0..3).map(|k| (t[k], t[(k + 1) % 3])))
        .collect();
    let mut next: std::collections::BTreeMap<u32, u32> = half
        .iter()
        .filter(|(a, b)| !half.contains(&(*b, *a)))
        .copied()
        .collect();
    let mut out = vec![];
    while let Some((&first, _)) = next.first_key_value() {
        let (mut rim, mut at) = (vec![first], first);
        while let Some(n) = next.remove(&at).filter(|n| *n != first) {
            rim.push(n);
            at = n;
        }
        out.push(rim);
    }
    out
}

/// For each point the place nearest along the cloth where the piece rests, and how far that is.
fn ropes(e: &[(u32, u32, f32)], from: &[bool]) -> Vec<(u32, f32)> {
    let mut by: Vec<Vec<(u32, f32)>> = vec![vec![]; from.len()];
    for (a, b, l) in e {
        by[*a as usize].push((*b, *l));
        by[*b as usize].push((*a, *l));
    }
    let mut out = vec![(u32::MAX, f32::MAX); from.len()];
    let mut heap = BinaryHeap::new();
    for i in (0..from.len()).filter(|i| from[*i]) {
        out[i] = (i as u32, 0.0);
        heap.push((Reverse(0u32), i as u32));
    }
    let micro = |l: f32| (l * 1e6) as u32;
    while let Some((Reverse(d), i)) = heap.pop() {
        let (to, l) = out[i as usize];
        if micro(l) != d {
            continue;
        }
        for (j, s) in &by[i as usize] {
            if l + s < out[*j as usize].1 {
                out[*j as usize] = (to, l + s);
                heap.push((Reverse(micro(l + s)), *j));
            }
        }
    }
    out
}

/// Points with the joints that move them, each place once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skinned {
    pub v: Vec<V>,
    pub bind: Vec<Bind>,
    pub f: Vec<[u32; 3]>,
}

impl Skinned {
    /// The triangles of `d`, and which point each of its points became. `own`: the joint of points that no joint moves.
    pub fn new(d: &MeshData, own: u16) -> (Skinned, Vec<u32>) {
        let (mut s, mut of) = (Skinned::default(), vec![]);
        let mut at: HashMap<[i32; 3], u32> = HashMap::new();
        for p in &d.prims {
            let first = of.len();
            for (i, v) in p.positions.iter().enumerate() {
                of.push(
                    *at.entry(v.map(|x| (x * 1e5).round() as i32))
                        .or_insert_with(|| {
                            let mut b: Bind = [(own, 0.0); 4];
                            if let (Some(j), Some(w)) = (p.joints.get(i), p.weights.get(i)) {
                                let all: f32 = w.iter().sum();
                                if all > 1e-4 {
                                    b = std::array::from_fn(|k| (j[k], w[k] / all));
                                }
                            }
                            if b.iter().all(|b| b.1 == 0.0) {
                                b[0].1 = 1.0;
                            }
                            s.v.push(*v);
                            s.bind.push(b);
                            s.v.len() as u32 - 1
                        }),
                );
            }
            if p.mode != 4 {
                continue;
            }
            let one = |k: u32| of[first + k as usize];
            let n = p.positions.len() as u32;
            let mut put = |t: [u32; 3]| {
                let t = t.map(one);
                if t[0] != t[1] && t[1] != t[2] && t[2] != t[0] {
                    s.f.push(t);
                }
            };
            if p.indices.is_empty() {
                (0..n / 3).for_each(|k| put([3 * k, 3 * k + 1, 3 * k + 2]));
            } else {
                p.indices.as_chunks::<3>().0.iter().for_each(|t| put(*t));
            }
        }
        (s, of)
    }
}

/// A body: its skin in the pose it was made in, and how its joints move. The last joint is the object itself.
#[derive(Clone, Debug, Default)]
pub struct Figure {
    pub skin: Skinned,
    pub parent: Vec<Option<usize>>,
    /// Where each joint is in the pose the meshes were made in, in their axes.
    pub bind: Vec<Mat4>,
    /// From there into the world, for each joint, [`per_frame`] times a frame from the first frame on.
    pub poses: Vec<Vec<Mat4>>,
}

/// What a host knows about one piece of clothing.
#[derive(Clone, Debug, Default)]
pub struct Dress {
    pub id: Id,
    /// Whose body it is on, in [`crate::Host::figures`].
    pub figure: usize,
    /// The mesh that is drawn, in the pose and the axes the skin of the figure was made in, with the shares of its joints.
    pub data: MeshData,
    /// The mesh that is simulated in its place, one layer of cloth. A shape key says where its points lie before they hang:
    /// from there the edges have their lengths. Its colours: red goes with the skin (a waistband), green rests on it and carries
    /// what hangs from it (shoulders), blue is how much more room it needs, cm.
    pub cage: Option<MeshData>,
}

/// Poses of the body a frame.
pub fn per_frame(fps: f64) -> usize {
    (RATE / fps.max(1.0)).ceil().max(1.0) as usize
}

/// Which part of the body each joint belongs to: 0 the trunk with neck and head, 1 and more the limbs, each in the pieces
/// between its hinges: a thigh, a shin, a foot.
fn limbs(parent: &[Option<usize>], at: &[V]) -> Vec<u8> {
    let n = parent.len();
    let mut kids = vec![vec![]; n];
    for (j, p) in parent.iter().enumerate() {
        if let Some(p) = p {
            kids[*p].push(j);
        }
    }
    fn far(j: usize, kids: &[Vec<usize>], at: &[V], out: &mut [f32]) -> f32 {
        let l = kids[j]
            .iter()
            .map(|c| len(sub(at[*c], at[j])) + far(*c, kids, at, out))
            .fold(0.0, f32::max);
        out[j] = l;
        l
    }
    let mut reach = vec![0.0; n];
    let tops: Vec<usize> = (0..n).filter(|j| parent[*j].is_none()).collect();
    tops.iter().for_each(|j| {
        far(*j, &kids, at, &mut reach);
    });
    let mut of = vec![0u8; n];
    let Some(root) = tops
        .into_iter()
        .max_by(|a, b| reach[*a].total_cmp(&reach[*b]))
    else {
        return of;
    };
    // a head is not far from the chest, an arm is
    let small = 0.4 * reach[root];
    let bone = |a: usize, b: usize| len(sub(at[b], at[a]));
    let heavy = |j: usize| -> Vec<usize> {
        let l = |c: &usize| bone(j, *c) + reach[*c] > small;
        kids[j].iter().copied().filter(l).collect()
    };
    // on from a joint to where the body parts, or to its end
    let on = |j: usize| {
        let mut way = vec![j];
        loop {
            match heavy(way[way.len() - 1])[..] {
                [] => return (way, false),
                [k] => way.push(k),
                _ => return (way, true),
            }
        }
    };
    let mut trunk = on(root).0;
    let hip = trunk[trunk.len() - 1];
    // the way to where it parts again is the spine
    let spine = heavy(hip).into_iter().map(on).filter(|w| w.1);
    if let Some(w) = spine.max_by(|a, b| reach[a.0[0]].total_cmp(&reach[b.0[0]])) {
        trunk.extend(w.0);
    }
    let mut next = 1u8;
    for t in &trunk {
        for c in heavy(*t) {
            if trunk.contains(&c) {
                continue;
            }
            // a collar bone is part of the trunk
            let from = match heavy(c)[..] {
                [d] => match heavy(d).first() {
                    Some(e) if bone(c, d) < 0.75 * bone(d, *e) => d,
                    _ => c,
                },
                _ => c,
            };
            // on along its long bones: a knee, an ankle; the fingers go with the hand
            let mut way = vec![from];
            let mut long = 0.0;
            while let [.., j] = way[..] {
                let far = |c: &usize| bone(j, *c) + reach[*c];
                let kid = kids[j].iter().copied().max_by(|a, b| far(a).total_cmp(&far(b)));
                let Some(k) = kid.filter(|k| way.len() < 3 && bone(j, *k) >= 0.5 * long) else { break };
                long = f32::max(long, bone(j, k));
                way.push(k);
            }
            for j in way {
                if next > 15 {
                    break;
                }
                let mut all = vec![j];
                while let Some(j) = all.pop() {
                    of[j] = next;
                    all.extend(&kids[j]);
                }
                next += 1;
            }
        }
    }
    of
}

/// How much a cloth is caught between two things, 0 to 1, and how far it stays off them then. Each is told by how far off it is
/// and what looks outwards there. Where they face each other and leave no room for `gap` on both sides, or even press into each
/// other as the arm and the chest of a skinned body do in the armpit, it lies half way between them.
fn caught(gap: f32, a: (f32, V), b: (f32, V)) -> (f32, f32) {
    let mid = (0.5 * (a.0 + b.0)).min(gap);
    let facing = (0.8 - 2.0 * dot(a.1, b.1)).clamp(0.0, 1.0);
    let w = facing * ((gap - mid) / gap).min(1.0);
    (w, gap + w * (mid - gap))
}

/// How much each part of the body moves a point.
fn shares(b: &Bind, limb: &[u8]) -> [f32; 16] {
    let mut s = [0.0; 16];
    b.iter()
        .for_each(|(j, w)| s[limb.get(*j as usize).copied().unwrap_or(0) as usize & 15] += w);
    s
}

/// What a cloth lies on: its faces, the parts of the body each belongs to, a bit for each, and the parts that go on all
/// round each point.
#[derive(Default)]
struct Floor {
    f: Vec<[u32; 3]>,
    part: Vec<u16>,
    goes: Vec<u16>,
}

impl Floor {
    fn new(bind: &[Bind], f: Vec<[u32; 3]>, limb: &[u8]) -> Floor {
        let share: Vec<[f32; 16]> = bind.iter().map(|b| shares(b, limb)).collect();
        let part: Vec<u16> = f
            .iter()
            .map(|t| {
                let s: [f32; 16] =
                    std::array::from_fn(|k| t.iter().map(|i| share[*i as usize][k]).sum());
                let most = s.iter().copied().fold(0.0, f32::max);
                let is = |k: &usize| s[*k] >= 0.75 || s[*k] == most;
                (0..16).filter(is).fold(0, |a, k| a | 1 << k)
            })
            .collect();
        let mut goes = vec![0xffffu16; bind.len()];
        for (t, p) in f.iter().zip(&part) {
            t.iter().for_each(|i| goes[*i as usize] &= p);
        }
        for (a, b, o) in edges(&f) {
            if o[1] == u32::MAX {
                (goes[a as usize], goes[b as usize]) = (0, 0);
            }
        }
        Floor { f, part, goes }
    }
    /// One part that ends nowhere.
    fn plain(n: usize, f: Vec<[u32; 3]>) -> Floor {
        Floor {
            part: vec![1; f.len()],
            f,
            goes: vec![1; n],
        }
    }
}

/// How much of what moves a point does not move three others, 0 to 1.
fn apart(a: &Bind, b: [&Bind; 3]) -> f32 {
    let of = |j: u16| b.iter().flat_map(|b| b.iter()).filter(|b| b.0 == j).map(|b| b.1).sum::<f32>() / 3.0;
    1.0 - a.iter().map(|(j, s)| s.min(of(*j))).sum::<f32>()
}

/// A floor in one pose, its faces by cells.
struct Posed<'a> {
    on: &'a Floor,
    v: Vec<V>,
    n: Vec<V>,
    lo: V,
    dim: [i32; 3],
    start: Vec<u32>,
    list: Vec<u32>,
}

/// The place of the triangle `a b c` nearest to `p`: the weights of its corners (Ericson, Real-Time Collision Detection,
/// 5.1.5).
fn nearest(p: V, a: V, b: V, c: V) -> V {
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return [0.0, 1.0, 0.0];
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return [1.0 - v, v, 0.0];
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return [0.0, 0.0, 1.0];
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return [1.0 - w, 0.0, w];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [0.0, 1.0 - w, w];
    }
    let s = 1.0 / (va + vb + vc);
    [va * s, vb * s, vc * s]
}

impl<'a> Posed<'a> {
    fn new(on: &'a Floor, v: Vec<V>) -> Posed<'a> {
        let n = normals(&v, &on.f);
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for i in on.f.iter().flatten() {
            let p = v[*i as usize];
            (0..3).for_each(|k| (lo[k], hi[k]) = (lo[k].min(p[k]), hi[k].max(p[k])));
        }
        if on.f.is_empty() {
            (lo, hi) = ([0.0; 3], [0.0; 3]);
        }
        let lo = lo.map(|x| x - 0.5 * CELL);
        // a body that flies apart must not take all memory
        let dim: [i32; 3] =
            std::array::from_fn(|k| (((hi[k] - lo[k]) / CELL) as i32 + 1).clamp(1, 400));
        let cells = (dim[0] * dim[1] * dim[2]) as usize;
        let mut s = Posed {
            on,
            v,
            n,
            lo,
            dim,
            start: vec![0; cells + 1],
            list: vec![],
        };
        let boxes: Vec<[[i32; 3]; 2]> = on
            .f
            .iter()
            .map(|t| {
                let c = t.map(|i| s.cell(s.v[i as usize]));
                [
                    std::array::from_fn(|k| c[0][k].min(c[1][k]).min(c[2][k])),
                    std::array::from_fn(|k| c[0][k].max(c[1][k]).max(c[2][k])),
                ]
            })
            .collect();
        let each = |b: &[[i32; 3]; 2], put: &mut dyn FnMut(usize)| {
            for z in b[0][2]..=b[1][2] {
                for y in b[0][1]..=b[1][1] {
                    for x in b[0][0]..=b[1][0] {
                        put(((z * dim[1] + y) * dim[0] + x) as usize);
                    }
                }
            }
        };
        boxes
            .iter()
            .for_each(|b| each(b, &mut |c| s.start[c + 1] += 1));
        (0..cells).for_each(|c| s.start[c + 1] += s.start[c]);
        s.list = vec![0; s.start[cells] as usize];
        let mut at = s.start.clone();
        for (i, b) in boxes.iter().enumerate() {
            each(b, &mut |c| {
                s.list[at[c] as usize] = i as u32;
                at[c] += 1;
            });
        }
        s
    }

    fn cell(&self, p: V) -> [i32; 3] {
        std::array::from_fn(|k| {
            (((p[k] - self.lo[k]) / CELL).floor() as i32).clamp(0, self.dim[k] - 1)
        })
    }

    /// The place nearest to `p` on the parts `parts`, as a face and the weights of its corners. None where it is only the
    /// line at which they end, or too far.
    fn near(&self, p: V, parts: u16) -> Option<(u32, V)> {
        self.near_from(p, parts, &mut u32::MAX.clone())
    }

    /// The same, quicker: `first` is the face it was a moment ago, and becomes the one it is now.
    fn near_from(&self, p: V, parts: u16, first: &mut u32) -> Option<(u32, V)> {
        let (t, w) = self.least(p, first, |t| {
            (self.on.part[t as usize] & parts != 0).then_some(0.0)
        })?;
        let f = self.on.f[t as usize];
        let end: f32 = (0..3)
            .filter(|k| self.on.goes[f[*k] as usize] & parts == 0)
            .map(|k| w[k])
            .sum();
        (end < 0.99).then_some((t, w))
    }

    /// The place with the least square of its distance to `p` plus what `more` says of its face; not one where that is None.
    fn least(
        &self,
        p: V,
        first: &mut u32,
        more: impl Fn(u32) -> Option<f32>,
    ) -> Option<(u32, V)> {
        let mut best = (REACH * REACH, u32::MAX, [0.0; 3]);
        let look = |t: u32, best: &mut (f32, u32, V)| {
            let Some(more) = more(t) else { return };
            let q = self.on.f[t as usize].map(|i| self.v[i as usize]);
            let w = nearest(p, q[0], q[1], q[2]);
            let d = sub(p, on(on(mul(q[0], w[0]), q[1], w[1]), q[2], w[2]));
            let d = dot(d, d) + more;
            if d < best.0 || (d == best.0 && t < best.1) {
                *best = (d, t, w);
            }
        };
        if *first != u32::MAX {
            look(*first, &mut best);
        }
        let far = [best.0.sqrt() + 1e-6; 3];
        let (a, b) = (self.cell(sub(p, far)), self.cell(add(p, far)));
        for z in a[2]..=b[2] {
            for y in a[1]..=b[1] {
                for x in a[0]..=b[0] {
                    let low: V =
                        std::array::from_fn(|k| self.lo[k] + [x, y, z][k] as f32 * CELL);
                    let off: V = std::array::from_fn(|k| {
                        (low[k] - p[k]).max(0.0) + (p[k] - low[k] - CELL).max(0.0)
                    });
                    if dot(off, off) > best.0 {
                        continue;
                    }
                    let c = ((z * self.dim[1] + y) * self.dim[0] + x) as usize;
                    for &t in &self.list[self.start[c] as usize..self.start[c + 1] as usize] {
                        look(t, &mut best);
                    }
                }
            }
        }
        let (_, t, w) = best;
        *first = t;
        (t != u32::MAX).then_some((t, w))
    }

    /// Where a place of a face is, and what looks outwards there.
    fn at(&self, t: u32, w: V) -> (V, V) {
        let f = self.on.f[t as usize].map(|i| i as usize);
        let sum = |v: &[V]| (0..3).fold([0.0; 3], |a, k| on(a, v[f[k]], w[k]));
        (sum(&self.v), unit(sum(&self.n)))
    }
}

/// A piece of clothing before it moves.
pub struct Piece {
    pub skin: Skinned,
    /// Where its points lie before they hang.
    cut: Vec<V>,
    /// Goes with the skin; rests on it and carries what hangs from it; how much more room it needs.
    pin: Vec<bool>,
    rest: Vec<bool>,
    room: Vec<f32>,
    /// What is drawn over it.
    pub held: Vec<Held>,
}

impl Piece {
    /// `own`: the joint that stands for the object itself.
    pub fn new(d: &Dress, body: &Skinned, own: u16) -> Result<Piece, String> {
        let cage = d.cage.as_ref().unwrap_or(&d.data);
        let (skin, of) = Skinned::new(cage, own);
        if skin.f.is_empty() {
            return Err("the mesh has no triangles".into());
        }
        if skin.v.len() > MOST {
            return Err(format!(
                "{} points are too many to simulate on a body, {MOST} is the most",
                skin.v.len()
            ));
        }
        let n = skin.v.len();
        let mut cut = skin.v.clone();
        let (mut pin, mut rest, mut room) = (vec![false; n], vec![false; n], vec![0.0; n]);
        let mut at = 0;
        let mut said = false;
        for p in &cage.prims {
            for i in 0..p.positions.len() {
                let k = of[at + i] as usize;
                if let Some(m) = p.targets.first().and_then(|t| t.positions.get(i)) {
                    cut[k] = add(skin.v[k], *m);
                }
                if let Some(c) = p.colors.get(i).filter(|_| d.cage.is_some()) {
                    said = true;
                    (pin[k], rest[k], room[k]) = (c[0] > 0.5, c[1] > 0.5, c[2] * 0.01);
                }
            }
            at += p.positions.len();
        }
        if !said {
            // it rests where it lies on something that carries it; without such a place its upper edge holds it
            let f = Floor::plain(body.v.len(), body.f.clone());
            let s = Posed::new(&f, body.v.clone());
            for (i, v) in skin.v.iter().enumerate() {
                rest[i] = s.near(*v, 1).is_some_and(|(t, w)| {
                    let (q, n) = s.at(t, w);
                    n[2] > 0.5 && len(sub(*v, q)) < 0.015
                });
            }
            if rest.iter().filter(|r| **r).count() * 200 < n {
                let top = skin.v.iter().map(|v| v[2]).fold(f32::MIN, f32::max);
                pin.iter_mut()
                    .zip(&skin.v)
                    .for_each(|(p, v)| *p = v[2] > top - 0.025);
            }
        }
        let floor = Floor::plain(n, skin.f.clone());
        let made = Posed::new(&floor, skin.v.clone());
        let faces = Faces {
            v: &made.v,
            f: &skin.f,
            n: &made.n,
        };
        let (drawn, place) = Skinned::new(&d.data, own);
        let looks = normals(&drawn.v, &drawn.f);
        let given = d.data.prims.iter().flat_map(|p| {
            let n = |i: usize| p.normals.get(i).copied();
            p.positions.iter().enumerate().map(move |(i, v)| (*v, n(i)))
        });
        let all: Vec<(V, V, &Bind)> = given
            .zip(place.iter().map(|k| *k as usize))
            .map(|((v, n), k)| (v, n.unwrap_or(looks[k]), &drawn.bind[k]))
            .collect();
        // As made a sleeve lies on the waist and one trouser leg on the other, so the nearest face is often one of the other
        // part. That goes with other joints, and counts as farther.
        let held: Option<Vec<Held>> = all
            .par_iter()
            .map(|(p, n, bind)| {
                let near = made.least(*p, &mut u32::MAX.clone(), |t| {
                    let away = REACH * apart(bind, skin.f[t as usize].map(|i| &skin.bind[i as usize]));
                    Some(away * away)
                });
                let (f, w) = near.or_else(|| made.near(*p, 1))?;
                Some(faces.hold(f, w, *p, *n))
            })
            .collect();
        let held = held.ok_or("the simulated mesh does not lie along the drawn one")?;
        Ok(Piece {
            skin,
            cut,
            pin,
            rest,
            room,
            held,
        })
    }

    pub fn digest(&self, h: &mut Hash) {
        let put = |h: &mut Hash, v: &[V]| {
            h.u64(v.len() as u64);
            v.as_flattened()
                .iter()
                .for_each(|x| h.bytes(&(x + 0.0).to_le_bytes()));
        };
        put(h, &self.skin.v);
        put(h, &self.cut);
        for b in self.skin.bind.iter().flatten() {
            h.bytes(&b.0.to_le_bytes());
            h.bytes(&b.1.to_le_bytes());
        }
        let f = self.skin.f.as_flattened();
        f.iter().for_each(|i| h.bytes(&i.to_le_bytes()));
        for ((p, r), g) in self.pin.iter().zip(&self.rest).zip(&self.room) {
            h.bytes(&[u8::from(*p), u8::from(*r)]);
            h.bytes(&g.to_le_bytes());
        }
    }
}

impl Figure {
    pub fn digest(&self, h: &mut Hash) {
        h.u64(self.skin.v.len() as u64);
        let v = self.skin.v.as_flattened();
        v.iter().for_each(|x| h.bytes(&(x + 0.0).to_le_bytes()));
        for b in self.skin.bind.iter().flatten() {
            h.bytes(&b.0.to_le_bytes());
            h.bytes(&b.1.to_le_bytes());
        }
        let f = self.skin.f.as_flattened();
        f.iter().for_each(|i| h.bytes(&i.to_le_bytes()));
        for p in &self.parent {
            h.u64(p.map_or(u64::MAX, |p| p as u64));
        }
        for m in self.bind.iter().chain(self.poses.iter().flatten()) {
            h.f64s(m[..3].iter().flatten());
        }
    }
}

/// A figure ready to be simulated on.
struct Stage<'a> {
    skin: &'a Skinned,
    limb: Vec<u8>,
    /// All poses, those before the film first, against `zero`.
    poses: Vec<Vec<M>>,
    before: usize,
    zero: [f64; 3],
}

impl<'a> Stage<'a> {
    fn new(f: &'a Figure) -> Stage<'a> {
        let first = &f.poses[0];
        let zero = first
            .last()
            .map_or([0.0; 3], |m| std::array::from_fn(|k| m[k][3].round()));
        // each joint against the one above it: as made, and in the first pose
        let stand = |m: &[Mat4]| -> Vec<Mat4> {
            let up = |j: usize| f.parent[j].and_then(|p| math::mat4_affine_inverse(&m[p]));
            let one = |j: usize| up(j).map_or(m[j], |i| math::mat4_mul(&i, &m[j]));
            (0..m.len()).map(one).collect()
        };
        let place = first.last().copied().unwrap_or(math::IDENTITY);
        let made: Vec<Mat4> = f.bind.iter().map(|b| math::mat4_mul(&place, b)).collect();
        let there: Vec<Mat4> = first
            .iter()
            .zip(&f.bind)
            .map(|(m, b)| math::mat4_mul(m, b))
            .collect();
        let (from, to) = (stand(&made), stand(&there));
        let back: Vec<Mat4> = f
            .bind
            .iter()
            .map(|b| math::mat4_affine_inverse(b).unwrap_or(math::IDENTITY))
            .collect();
        let way = |u: f64| -> Vec<Mat4> {
            let mut w: Vec<Option<Mat4>> = vec![None; from.len()];
            fn get(
                j: usize,
                w: &mut Vec<Option<Mat4>>,
                parent: &[Option<usize>],
                local: &dyn Fn(usize) -> Mat4,
            ) -> Mat4 {
                if let Some(m) = w[j] {
                    return m;
                }
                let l = local(j);
                let m = match parent[j] {
                    Some(p) => math::mat4_mul(&get(p, w, parent, local), &l),
                    None => l,
                };
                w[j] = Some(m);
                m
            }
            let local = |j: usize| {
                let (a, b) = (
                    math::mat4_decompose(&from[j]),
                    math::mat4_decompose(&to[j]),
                );
                let l = |a: [f64; 3], b: [f64; 3]| {
                    std::array::from_fn::<f64, 3, _>(|k| a[k] + (b[k] - a[k]) * u)
                };
                let (p, q) = (math::quat_normalize(a.1), math::quat_normalize(b.1));
                let s = if (0..4).map(|k| p[k] * q[k]).sum::<f64>() < 0.0 {
                    -1.0
                } else {
                    1.0
                };
                let q = std::array::from_fn(|k| p[k] + (s * q[k] - p[k]) * u);
                math::trs_to_mat4(l(a.0, b.0), math::quat_normalize(q), l(a.2, b.2))
            };
            (0..from.len())
                .map(|j| math::mat4_mul(&get(j, &mut w, &f.parent, &local), &back[j]))
                .collect()
        };
        let small = |m: &Mat4| -> M {
            std::array::from_fn(|r| {
                std::array::from_fn(|c| (m[r][c] - if c == 3 { zero[r] } else { 0.0 }) as f32)
            })
        };
        let stay = if f.poses.len() == 1 { STILL } else { STAY };
        let mut poses: Vec<Vec<M>> = (0..WAY)
            .map(|k| {
                let u = k as f64 / WAY as f64;
                way(u * u * (3.0 - 2.0 * u)).iter().map(small).collect()
            })
            .collect();
        let start: Vec<M> = first.iter().map(small).collect();
        poses.extend(vec![start; stay]);
        let before = poses.len();
        poses.extend(f.poses.iter().map(|p| p.iter().map(small).collect()));
        let at: Vec<V> = f
            .bind
            .iter()
            .map(|b| std::array::from_fn(|k| b[k][3] as f32))
            .collect();
        Stage {
            skin: &f.skin,
            limb: limbs(&f.parent, &at),
            poses,
            before,
            zero,
        }
    }
}

/// The way of one piece: its points at every pose if another piece lies over it, and as they are shown at every frame of the film.
struct Way {
    all: Vec<Vec<V>>,
    /// And at the last one.
    x: Vec<V>,
    film: Vec<Vec<V>>,
    /// Deepest under the skin at any frame's end, and points that touch it at the last.
    depth: f32,
    touching: usize,
}

/// The air's push on a point with `n` outwards that goes `v` through it, m/s²: as much as the cloth weighs little.
fn drag(v: V, n: V, weight: f32, most: f32) -> V {
    let s = dot(v, n);
    let a = 0.5 * 1.2 * 1.2 / weight.max(0.02) * s.abs();
    mul(n, -s * a.min(most))
}

/// The cells of [`FAR`] around some points.
struct Close(std::collections::HashSet<[i32; 3]>);

impl Close {
    fn cell(v: V) -> [i32; 3] {
        v.map(|x| (x / FAR).floor() as i32)
    }
    fn new(v: &[V]) -> Close {
        let own: std::collections::HashSet<[i32; 3]> = v.iter().map(|v| Close::cell(*v)).collect();
        let round = |c: &[i32; 3]| {
            let c = *c;
            (0..27).map(move |k| [c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1])
        };
        Close(own.iter().flat_map(round).collect())
    }
    fn has(&self, v: V) -> bool {
        self.0.contains(&Close::cell(v))
    }
}

/// What a piece lies on besides the skin: another piece and its way.
type Below<'a> = (&'a Piece, &'a Way);

struct Run<'a> {
    p: &'a Piece,
    stage: &'a Stage<'a>,
    under: Vec<Below<'a>>,
    cloth: FabricValues,
    per: usize,
    fps: f64,
    /// Another piece lies over this one and has to know its way.
    keep: bool,
    /// Speed of the air at a place and a time.
    wind: &'a (dyn Fn(V, f64) -> V + Sync),
}

impl Run<'_> {
    /// The skin that no piece below covers, and those pieces.
    fn floor(&self) -> Floor {
        let skin = self.stage.skin;
        let mut hidden = vec![false; skin.v.len()];
        let n = normals(&skin.v, &skin.f);
        for (u, _) in &self.under {
            let f = Floor::new(&u.skin.bind, u.skin.f.clone(), &[]);
            let s = Posed::new(&f, u.skin.v.clone());
            hidden.par_iter_mut().enumerate().for_each(|(i, h)| {
                let v = skin.v[i];
                *h |= s.near(v, 0xff).is_some_and(|(t, w)| {
                    let (q, m) = s.at(t, w);
                    dot(m, n[i]) > 0.3 && dot(sub(q, v), n[i]) > -0.002
                });
            });
        }
        let close = Close::new(&self.p.skin.v);
        let far: Vec<bool> = skin.v.par_iter().map(|v| !close.has(*v)).collect();
        let mut f: Vec<[u32; 3]> = skin.f.clone();
        f.retain(|t| !t.iter().all(|i| hidden[*i as usize] || far[*i as usize]));
        let mut bind = skin.bind.clone();
        for (u, _) in &self.under {
            let first = bind.len() as u32;
            bind.extend(&u.skin.bind);
            f.extend(u.skin.f.iter().map(|t| t.map(|i| i + first)));
        }
        Floor::new(&bind, f, &self.stage.limb)
    }

    fn go(&self) -> Way {
        let (p, stage) = (self.p, self.stage);
        let n = p.skin.v.len();
        let dt = (1.0 / (self.fps * (self.per * SUB) as f64)) as f32;
        let floor = self.floor();
        let body = |k: usize| {
            let mut v = posed(&stage.skin.v, &stage.skin.bind, &stage.poses[k]);
            self.under.iter().for_each(|(_, w)| v.extend(&w.all[k]));
            Posed::new(&floor, v)
        };
        // two coarse meshes on each other need room
        let gap: Vec<f32> = p
            .room
            .iter()
            .map(|r| 0.0017 + 0.4 * self.cloth.thickness + r)
            .collect();
        let e = edges(&p.skin.f);
        let long = |a: u32, b: u32| len(sub(p.cut[a as usize], p.cut[b as usize]));
        let pull: Vec<(u32, u32, f32)> = e.iter().map(|e| (e.0, e.1, long(e.0, e.1))).collect();
        // two triangles laid flat: how far apart are the corners across their edge
        let bend: Vec<(u32, u32, f32)> = e
            .iter()
            .filter(|e| e.2[1] != u32::MAX)
            .map(|&(a, b, [x, y])| {
                let [a, b, p, q] = [a, b, x, y].map(|i| p.cut[i as usize]);
                let u = unit(sub(b, a));
                let flat = |p: V| {
                    let d = sub(p, a);
                    let s = dot(d, u);
                    (s, len(on(d, u, -s)))
                };
                let ((s, h), (t, k)) = (flat(p), flat(q));
                (x, y, ((s - t) * (s - t) + (h + k) * (h + k)).sqrt())
            })
            .collect();
        // from silk (0) to heavy denim (1)
        let stiff = ((self.cloth.bend as f64 / 1.5e-6).ln() / 100f64.ln()).clamp(0.0, 1.0);
        let soft = (4.0e-5 * 0.012f64.powf(stiff)) as f32 / (dt * dt);
        // a hem is sewn double: it keeps its curve, a short one all round, a long one from hand to hand
        let mut hems: Vec<(u32, u32, f32)> = vec![];
        for l in rims(&p.skin.f) {
            let n = l.len();
            let round: f32 = (0..n).map(|i| long(l[i], l[(i + 1) % n])).sum();
            for o in [2, 3, 5, 8, 13] {
                if o * 3 < n && (round < 0.6 || o < 6) {
                    hems.extend((0..n).map(|i| {
                        let (a, b) = (l[i], l[(i + o) % n]);
                        (a, b, long(a, b))
                    }));
                }
            }
        }
        let from: Vec<bool> = p.pin.iter().zip(&p.rest).map(|(a, b)| a | b).collect();
        let rope: Vec<(u32, u32, f32)> = ropes(&pull, &from)
            .into_iter()
            .enumerate()
            .filter(|(i, r)| r.0 != u32::MAX && r.0 as usize != *i)
            .map(|(i, r)| (i as u32, r.0, r.1 * 1.01))
            .collect();
        // its own part of the body, and all the others
        let parts: Vec<[u16; 2]> = p
            .skin
            .bind
            .iter()
            .map(|b| {
                let s = shares(b, &stage.limb);
                let most = (1..16).max_by(|a, b| s[*a].total_cmp(&s[*b]).then(b.cmp(a)));
                let own = 1u16 << if s[0] >= 0.4 { 0 } else { most.unwrap_or(0) };
                [!own, own]
            })
            .collect();
        let mut rim = vec![false; n];
        for e in e.iter().filter(|e| e.2[1] == u32::MAX) {
            (rim[e.0 as usize], rim[e.1 as usize]) = (true, true);
        }
        let mut own = posed(&p.skin.v, &p.skin.bind, &stage.poses[0]);
        let mut x = own.clone();
        let mut old = x.clone();
        let mut now = body(0);
        // the face each point was over, on its own part of the body and on the others
        let mut last = vec![[u32::MAX; 2]; n];
        let damp = 1.0 - DRAG * dt;
        let fall = [0.0, 0.0, -9.81 * dt * dt];
        let part = 1.0 / SUB as f32;
        let mut out = Way {
            all: if self.keep { vec![x.clone()] } else { vec![] },
            x: vec![],
            film: vec![],
            depth: 0.0,
            touching: 0,
        };
        for k in 1..stage.poses.len() {
            let next = body(k);
            let mine = posed(&p.skin.v, &p.skin.bind, &stage.poses[k]);
            if k == stage.before + 1 {
                // the film begins, and what moves in it is on its way already
                for i in 0..n {
                    old[i] = on(old[i], sub(mine[i], own[i]), -part);
                }
            }
            let touch: Vec<[Option<[V; 4]>; 2]> = x
                .par_iter()
                .zip(&parts)
                .zip(&mut last)
                .with_min_len(256)
                .map(|((x, q), last)| {
                    std::array::from_fn(|i| {
                        let (t, w) = now.near_from(*x, q[i], &mut last[i])?;
                        let ((p0, n0), (p1, n1)) = (now.at(t, w), next.at(t, w));
                        Some([p0, n0, p1, n1])
                    })
                })
                .collect();
            let time = (k as f64 - stage.before as f64) / (self.fps * self.per as f64);
            let face = normals(&x, &p.skin.f);
            // air next to the body goes along with it
            let push: Vec<V> = (0..n)
                .into_par_iter()
                .with_min_len(512)
                .map(|i| {
                    let skin = mul(sub(mine[i], own[i]), part / dt);
                    let v = mul(sub(x[i], old[i]), 1.0 / dt);
                    let air = on((self.wind)(x[i], time), skin, 0.6);
                    let most = 0.5 / (dt * SUB as f32);
                    mul(drag(sub(v, air), face[i], self.cloth.density, most), dt * dt)
                })
                .collect();
            for s in 0..SUB {
                let t = (s + 1) as f32 * part;
                for i in 0..n {
                    let with = mul(sub(mine[i], own[i]), part);
                    let v = on(with, sub(sub(x[i], old[i]), with), damp);
                    old[i] = x[i];
                    x[i] = add(add(x[i], v), add(fall, push[i]));
                }
                let one = |x: &mut [V], (a, b, l): &(u32, u32, f32)| {
                    let (a, b) = (*a as usize, *b as usize);
                    let d = sub(x[b], x[a]);
                    let n = len(d).max(1e-9);
                    // cloth gives way when it is pushed together: it folds
                    let k = 0.5 * (n - l) / n * if n < *l { 0.6 } else { 1.0 };
                    (x[a], x[b]) = (on(x[a], d, k), on(x[b], d, -k));
                };
                pull.iter().for_each(|e| one(&mut x, e));
                pull.iter().rev().for_each(|e| one(&mut x, e));
                for (a, b, l) in &bend {
                    let (a, b) = (*a as usize, *b as usize);
                    let d = sub(x[b], x[a]);
                    let n = len(d).max(1e-9);
                    let k = (n - l) / n / (2.0 + soft * 50.0 * l);
                    (x[a], x[b]) = (on(x[a], d, k), on(x[b], d, -k));
                }
                for (a, b, l) in &hems {
                    let (a, b) = (*a as usize, *b as usize);
                    let d = sub(x[b], x[a]);
                    let n = len(d).max(1e-9);
                    let k = (n - l) / n * 0.12;
                    (x[a], x[b]) = (on(x[a], d, k), on(x[b], d, -k));
                }
                for (i, to, l) in &rope {
                    let d = sub(x[*i as usize], x[*to as usize]);
                    let n = len(d);
                    if n > *l {
                        x[*i as usize] = on(x[*i as usize], d, -0.5 * (n - l) / n);
                    }
                }
                for i in 0..n {
                    let hold = if p.pin[i] {
                        0.7
                    } else if p.rest[i] {
                        0.004
                    } else {
                        continue;
                    };
                    x[i] = mix(x[i], mix(own[i], mine[i], t), hold);
                }
                for i in 0..n {
                    let at = |[p0, n0, p1, n1]: &[V; 4]| (mix(*p0, *p1, t), unit(mix(*n0, *n1, t)));
                    let before = old[i];
                    let (held, gap) = match &touch[i] {
                        [Some(a), Some(b)] => {
                            let off = |(q, m): (V, V)| (dot(sub(x[i], q), m), m);
                            caught(gap[i], off(at(a)), off(at(b)))
                        }
                        _ => (0.0, gap[i]),
                    };
                    for (which, c) in touch[i].iter().enumerate() {
                        let Some(c) = c else { continue };
                        let ((q, m), [p0, _, p1, _]) = (at(c), c);
                        let deep = gap - dot(sub(x[i], q), m);
                        if deep <= 0.0 {
                            continue;
                        }
                        x[i] = on(x[i], m, deep);
                        // pushed out, not thrown out
                        old[i] = on(old[i], m, (deep - 2e-4).max(0.0));
                        // it sticks a little to what it lies on
                        let slide = sub(sub(x[i], old[i]), mul(sub(*p1, *p0), part));
                        let slide = on(slide, m, -dot(slide, m));
                        let l = len(slide);
                        if l > 1e-9 {
                            // pinched between two parts that go two ways it would tear
                            let press = if which == 0 { deep.min(PRESS) } else { deep };
                            let k = (0.6 * self.cloth.friction * press / l).min(1.0);
                            x[i] = on(x[i], slide, -k);
                        }
                    }
                    if let ([_, Some(c)], true) = (&touch[i], held > 0.0) {
                        // it cannot get out of there: along the skin it goes where its bones go
                        let with = mul(sub(mine[i], own[i]), part);
                        let to = mix(add(before, with), mix(own[i], mine[i], t), HOME);
                        let (d, m) = (sub(to, x[i]), at(c).1);
                        x[i] = on(x[i], on(d, m, -dot(d, m)), held * GRIP);
                        old[i] = mix(old[i], sub(x[i], with), held);
                    }
                }
            }
            (now, own) = (next, mine);
            if self.keep {
                out.all.push(x.clone());
            }
            out.x.clone_from(&x);
            if k >= stage.before && (k - stage.before).is_multiple_of(self.per) {
                let (shown, depth, touching) = self.shown(&x, &now, (&e, &rim), &parts, &gap, &last);
                (out.depth, out.touching) = (out.depth.max(depth), touching);
                out.film.push(shown);
            }
        }
        out
    }

    /// The points as they are shown: the last zigzags of a coarse mesh go, the folds stay, and nothing lies in the body.
    fn shown(
        &self,
        x: &[V],
        now: &Posed,
        (e, rim): (&[Edge], &[bool]),
        parts: &[[u16; 2]],
        gap: &[f32],
        last: &[[u32; 2]],
    ) -> (Vec<V>, f32, usize) {
        let mut x = x.to_vec();
        for k in 0..8 {
            let mut sum = vec![([0.0f32; 3], 0.0f32); x.len()];
            for (a, b, across) in e {
                let (a, b) = (*a as usize, *b as usize);
                let edge = across[1] == u32::MAX;
                for (i, j) in [(a, b), (b, a)] {
                    if edge || !rim[i] {
                        sum[i] = (add(sum[i].0, x[j]), sum[i].1 + 1.0);
                    }
                }
            }
            // there and back, so that it does not shrink
            let w = if k % 2 == 0 { 0.5 } else { -0.52 };
            for (x, s) in x.iter_mut().zip(sum).filter(|(_, s)| s.1 > 0.0) {
                *x = mix(*x, mul(s.0, 1.0 / s.1), w);
            }
        }
        let deep: Vec<Option<(f32, f32)>> = x
            .par_iter_mut()
            .zip(parts)
            .zip(gap)
            .zip(last)
            .map(|(((x, q), gap), last)| {
                let mut last = *last;
                let mut far = |x: V, i: usize| {
                    let (t, w) = now.near_from(x, q[i], &mut last[i])?;
                    let (p, n) = now.at(t, w);
                    Some((dot(sub(x, p), n), n))
                };
                // twice: in the bend of an elbow one part of the body pushes it into the other
                let mut off = *gap;
                for i in [0, 1, 0, 1] {
                    if i == 0 {
                        off = match (far(*x, 0), far(*x, 1)) {
                            (Some(a), Some(b)) => caught(*gap, a, b).1,
                            _ => *gap,
                        };
                    }
                    if let Some((d, n)) = far(*x, i).filter(|h| h.0 < off) {
                        *x = on(*x, n, off - d);
                    }
                }
                // how far off it is, and how much farther in than it must be
                let d = (0..2).filter_map(|i| Some(far(*x, i)?.0)).reduce(f32::min)?;
                Some((d, off.min(0.0) - d))
            })
            .collect();
        let depth = deep.iter().flatten().fold(0f32, |a, d| a.max(d.1));
        let touching = deep
            .iter()
            .zip(gap)
            .filter(|(d, g)| d.is_some_and(|d| d.0 < 1.5 * *g))
            .count();
        (x, depth, touching)
    }
}

/// A piece in a scene.
pub struct WornSet {
    /// The drawn mesh. It has no simulated points of its own.
    pub base: ClothSet,
    pub piece: Piece,
    pub figure: usize,
}

/// Fills `set.worn` with what the host knows of the clothes ([`Host::dress`]).
pub(crate) fn prepare(
    s: &Scene,
    host: &Host,
    h: &Hier,
    set: &mut Setup,
) -> Result<(), PhysError> {
    for o in s.objects.iter().filter(|o| crate::setup::worn(o)) {
        let Some(c) = o.phys.as_ref().and_then(|p| p.cloth.clone()) else {
            continue;
        };
        let err = |m: &str, hint: &str| PhysError::new(format!("cloth '{}': {m}", o.name), hint);
        let other = [
            ("pin", !c.pin.is_empty()),
            ("detail", c.detail.is_some()),
            ("stretch", c.stretch.is_some()),
            ("shear", c.shear.is_some()),
            ("damping", c.damping.is_some()),
            ("substeps", c.substeps.is_some()),
            ("self", c.no_self),
        ];
        if let Some((k, _)) = other.iter().find(|k| k.1) {
            return Err(err(
                &format!("clothes on a skeleton have no {k}="),
                "they rest on the body as they were modelled; they take density bend thickness friction",
            ));
        }
        let known = host.dress.iter().find(|d| d.id == o.id);
        let Some((d, body)) = known.and_then(|d| Some((d, set.figures.get(d.figure)?))) else {
            return Err(err(
                "its skeleton or its mesh cannot be read",
                "it goes on an obj with mesh= and armature=, and the mesh has the bones of that armature as joints",
            ));
        };
        let own = body.bind.len().saturating_sub(1) as u16;
        let piece = Piece::new(d, &body.skin, own)
            .map_err(|m| err(&m, "a simpler mesh, or no cloth line: it goes with the bones then"))?;
        let at = |f: usize| h.world(o.id, set.start as f64 + f as f64, &|_| None);
        set.worn.push(WornSet {
            base: ClothSet {
                id: o.id,
                name: o.name.clone(),
                cloth: c,
                mesh: ClothMesh {
                    motion: (0..set.frames()).map(at).collect(),
                    ..Default::default()
                },
                x: vec![],
                pins: vec![],
                release: 0,
            },
            piece,
            figure: d.figure,
        });
    }
    Ok(())
}

/// Which pieces each of `list` lies over: where both are near each other, most of its points are farther out.
fn over(list: &[&Piece]) -> Vec<Vec<usize>> {
    let floors: Vec<Floor> = list
        .iter()
        .map(|p| Floor::new(&p.skin.bind, p.skin.f.clone(), &[]))
        .collect();
    let all: Vec<Posed> = list
        .iter()
        .zip(&floors)
        .map(|(p, f)| Posed::new(f, p.skin.v.clone()))
        .collect();
    let out = |a: usize, b: usize| -> (usize, f32) {
        let d: Vec<f32> = all[a]
            .v
            .par_iter()
            .zip(&all[a].n)
            .filter_map(|(v, n)| {
                let (t, w) = all[b].near(*v, 0xff)?;
                let (q, m) = all[b].at(t, w);
                (dot(*n, m) > 0.3).then(|| dot(sub(*v, q), m))
            })
            .collect();
        (d.len(), d.iter().sum())
    };
    (0..list.len())
        .map(|a| {
            (0..list.len())
                .filter(|b| *b != a)
                .filter(|b| {
                    let (n, s) = out(a, *b);
                    n >= 10 && s > 0.0
                })
                .collect()
        })
        .collect()
}

/// Moves all clothes: for each the simulated points at every frame, in the axes of its object, and what happened.
pub fn simulate(set: &Setup) -> Vec<Done> {
    let (sets, figures, fps) = (&set.worn[..], &set.figures[..], set.fps);
    let blows = set.world.wind.map(f64::from);
    let speed = blows.iter().map(|w| w * w).sum::<f64>().sqrt();
    // the wind that all cloth feels ([`crate::cloth`])
    let wind = |p: [f64; 3], t: f64| -> [f64; 3] {
        if speed == 0.0 {
            return [0.0; 3];
        }
        let w = V3::new(blows[0], blows[1], blows[2]);
        let mut air = w;
        if set.world.gust > 0.0 {
            let p = V3::new(p[0], p[1], p[2]);
            air += crate::cloth::gust(p - w * t, t, set.world.seed) * (speed * set.world.gust as f64);
        }
        air.to_array()
    };
    let per = per_frame(fps);
    // people know nothing of each other: side by side
    let one = |k: usize, figure: &Figure| {
        let mine: Vec<usize> = (0..sets.len()).filter(|i| sets[*i].figure == k).collect();
        let mut done: Vec<(usize, Done)> = vec![];
        if mine.is_empty() || figure.poses.is_empty() {
            return done;
        }
        let stage = Stage::new(figure);
        let pieces: Vec<&Piece> = mine.iter().map(|i| &sets[*i].piece).collect();
        let below = over(&pieces);
        let mut ways: Vec<Option<Way>> = mine.iter().map(|_| None).collect();
        for _ in 0..mine.len() {
            let open = |i: &usize| ways[*i].is_none();
            let free = |i: &usize| below[*i].iter().all(|b| ways[*b].is_some());
            let Some(i) = (0..mine.len())
                .filter(open)
                .find(free)
                .or_else(|| (0..mine.len()).find(open))
            else {
                break;
            };
            let zero = stage.zero;
            let air = |p: V, t: f64| -> V {
                wind(std::array::from_fn(|k| p[k] as f64 + zero[k]), t).map(|v| v as f32)
            };
            let base = &sets[mine[i]].base;
            let run = Run {
                p: pieces[i],
                stage: &stage,
                under: below[i]
                    .iter()
                    .filter_map(|b| Some((pieces[*b], ways[*b].as_ref()?)))
                    .collect(),
                cloth: base.cloth.values(),
                per,
                fps,
                keep: below.iter().any(|b| b.contains(&i)),
                wind: &air,
            };
            let way = run.go();
            let p = pieces[i];
            let last = &way.x[..];
            // how much longer all threads together are than they were cut, and the worst one: not of the slivers, there a
            // tenth of a millimetre is half their length
            let list = edges(&p.skin.f);
            let of = |v: &[V]| -> Vec<f64> { list.iter().map(|(a, b, _)| len(sub(v[*a as usize], v[*b as usize])) as f64).collect() };
            let (now, cut) = (of(last), of(&p.cut));
            let all = cut.iter().sum::<f64>().max(1e-9);
            let longer = now.iter().zip(&cut).map(|(n, c)| (n - c).max(0.0)).sum::<f64>();
            let short = all / cut.len().max(1) as f64 / 3.0;
            let far = (0..list.len()).filter(|k| cut[*k] > short).max_by(|a, b| (now[*a] / cut[*a]).total_cmp(&(now[*b] / cut[*b])));
            let worst = far.map_or(0.0, |k| (now[k] / cut[k] - 1.0).max(0.0));
            let tight = far.map_or_else(Default::default, |k| {
                let (a, b) = (last[list[k].0 as usize], last[list[k].1 as usize]);
                (std::array::from_fn(|i| f64::from(a[i] + b[i]) / 2.0), cut[k])
            });
            let stretch = [longer / all, worst];
            let report = ClothReport {
                name: base.name.clone(),
                verts: p.skin.v.len(),
                tris: p.skin.f.len(),
                substeps: (per * SUB) as u32,
                pinned: p.pin.iter().filter(|p| **p).count(),
                stretch,
                tight,
                depth: way.depth as f64,
                touching: way.touching,
                ..Default::default()
            };
            let film = way
                .film
                .iter()
                .zip(&base.mesh.motion)
                .map(|(x, m)| {
                    let back = math::mat4_affine_inverse(m).unwrap_or(math::IDENTITY);
                    x.par_iter()
                        .map(|p| {
                            let p = std::array::from_fn(|k| p[k] as f64 + zero[k]);
                            math::mat4_point(&back, p).map(|v| v as f32)
                        })
                        .collect()
                })
                .collect();
            done.push((mine[i], (film, report)));
            ways[i] = Some(way);
        }
        done
    };
    let done: Vec<_> = figures.par_iter().enumerate().map(|(k, f)| one(k, f)).collect();
    let mut out: Vec<Done> = vec![Default::default(); sets.len()];
    for (i, d) in done.into_iter().flatten() {
        out[i] = d;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_ir::PrimData;

    /// A pipe along X from 0 to `long`, bent by joint 1 at the middle: `r` thick, open at both ends, closed around.
    fn pipe(long: f32, r: f32, n: u32, round: u32, joint: impl Fn(f32) -> f32) -> MeshData {
        let mut p = PrimData {
            mode: 4,
            ..Default::default()
        };
        for i in 0..=n {
            let x = long * i as f32 / n as f32;
            for k in 0..round {
                let a = std::f32::consts::TAU * k as f32 / round as f32;
                p.positions.push([x, -r * a.sin(), 1.0 + r * a.cos()]);
                p.joints.push([0, 1, 0, 0]);
                p.weights.push([1.0 - joint(x), joint(x), 0.0, 0.0]);
                if i < n {
                    let (a, b) = (i * round + k, i * round + (k + 1) % round);
                    p.indices
                        .extend([a, b, b + round, a, b + round, a + round]);
                }
            }
        }
        MeshData { prims: vec![p] }
    }

    fn turn(deg: f64, at: [f64; 3]) -> Mat4 {
        let (s, c) = deg.to_radians().sin_cos();
        // about Y through `at`
        [
            [c, 0.0, s, at[0] - c * at[0] - s * at[2]],
            [0.0, 1.0, 0.0, 0.0],
            [-s, 0.0, c, at[2] + s * at[0] - c * at[2]],
            [0.0, 0.0, 0.0, 1.0],
        ]
    }

    fn step(x: f32, a: f32, b: f32) -> f32 {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// An arm that bends by 70 degrees in half a second, and a sleeve on it.
    fn arm() -> (Figure, Dress) {
        let joint = |x: f32| step(x, 0.27, 0.33);
        let body = pipe(0.6, 0.04, 60, 24, joint);
        let mut joints = vec![math::IDENTITY; 3];
        joints[1][0][3] = 0.3;
        joints[1][2][3] = 1.0;
        let poses = (0..=48)
            .map(|k| {
                let u = step(k as f32, 0.0, 48.0) as f64;
                vec![
                    math::IDENTITY,
                    turn(-70.0 * u, [0.3, 0.0, 1.0]),
                    math::IDENTITY,
                ]
            })
            .collect();
        let figure = Figure {
            skin: Skinned::new(&body, 2).0,
            parent: vec![None, Some(0), None],
            bind: joints,
            poses,
        };
        let mut data = pipe(0.4, 0.052, 40, 32, joint);
        for v in &mut data.prims[0].positions {
            v[0] += 0.1;
        }
        let p = &mut data.prims[0];
        p.weights = p
            .positions
            .iter()
            .map(|v| [1.0 - joint(v[0]), joint(v[0]), 0.0, 0.0])
            .collect();
        (
            figure,
            Dress {
                data,
                ..Default::default()
            },
        )
    }

    fn set(figure: Figure, d: &Dress) -> Setup {
        let mut base = ClothSet {
            id: Id(0),
            name: "Sleeve".into(),
            cloth: Default::default(),
            mesh: Default::default(),
            x: vec![],
            pins: vec![],
            release: 0,
        };
        base.mesh.motion = vec![math::IDENTITY; 13];
        let piece = Piece::new(d, &figure.skin, 2).unwrap();
        Setup {
            fps: 24.0,
            start: 1,
            end: 13,
            world: Default::default(),
            bodies: vec![],
            joints: vec![],
            cloths: vec![],
            softs: vec![],
            notes: vec![],
            worn: vec![WornSet {
                base,
                piece,
                figure: 0,
            }],
            figures: vec![std::sync::Arc::new(figure)],
        }
    }

    #[test]
    fn a_sleeve_goes_with_its_arm() {
        let (figure, dress) = arm();
        let set = set(figure, &dress);
        let r = simulate(&set);
        let (film, report) = &r[0];
        assert_eq!(film.len(), 13);
        assert!(report.depth < 0.002, "{} m under the skin", report.depth);
        assert!(report.stretch[0] < 0.02, "{:?}", report.stretch);
        // the end of the sleeve went up with the arm, the other stayed
        let mid = |x: &[V], from: f32| {
            let v: Vec<V> = set.worn[0]
                .piece
                .skin
                .v
                .iter()
                .zip(x)
                .filter(|(v, _)| (v[0] - from).abs() < 0.03)
                .map(|p| *p.1)
                .collect();
            mul(v.iter().fold([0.0; 3], |a, b| add(a, *b)), 1.0 / v.len() as f32)
        };
        let (a, b) = (mid(&film[0], 0.48), mid(&film[12], 0.48));
        assert!(b[2] - a[2] > 0.12, "{a:?} {b:?}");
        let (a, b) = (mid(&film[0], 0.12), mid(&film[12], 0.12));
        assert!(len(sub(a, b)) < 0.03, "{a:?} {b:?}");
        // the same again, to the bit
        assert_eq!(*film, simulate(&set)[0].0);
    }

    #[test]
    fn cloth_lies_half_way_between_two_parts_that_press_into_each_other() {
        let (up, down) = ([0.0, 0.0, 1.0], [0.0, 0.0, -1.0]);
        // room on both sides: free, and off by the whole gap
        assert_eq!(caught(0.002, (0.005, up), (0.005, down)), (0.0, 0.002));
        // they overlap by 6 mm: 3 mm deep in both
        let (held, off) = caught(0.002, (-0.004, up), (-0.002, down));
        assert!(held == 1.0 && (off + 0.003).abs() < 1e-6, "{held} {off}");
        // two places of one smooth skin catch nothing
        assert_eq!(caught(0.002, (-0.004, up), (-0.002, up)), (0.0, 0.002));
    }

    /// An arm lies down on a trunk, 2 cm into it as skinned bodies do, slides on it and goes up again. The sleeve between them goes
    /// with it and is not squeezed out thread by thread.
    #[test]
    fn a_sleeve_is_not_torn_between_arm_and_trunk() {
        let mut body = pipe(0.6, 0.04, 60, 24, |_| 1.0);
        let mut trunk = pipe(0.6, 0.12, 60, 48, |_| 0.0).prims.remove(0);
        trunk.positions.iter_mut().for_each(|v| v[2] -= 0.19);
        body.prims.push(trunk);
        let at = [[0.3, 0.0, 0.5], [0.0, 0.0, 1.0], [0.6, 0.0, 1.0], [0.0, 0.0, 0.0], [0.6, 0.0, 0.0]];
        let bind = at.map(|p: [f64; 3]| math::trs_to_mat4(p, [0.0, 0.0, 0.0, 1.0], [1.0; 3])).to_vec();
        let poses = (0..=96).map(|k| {
            let t = k as f32;
            let down = step(t, 0.0, 16.0) - step(t, 80.0, 96.0);
            let along = 0.05 * (std::f32::consts::TAU * t / 48.0).sin() * down;
            let arm = math::trs_to_mat4([along as f64, 0.0, -0.05 * down as f64], [0.0, 0.0, 0.0, 1.0], [1.0; 3]);
            vec![math::IDENTITY, arm, arm, math::IDENTITY, math::IDENTITY]
        });
        let parent = vec![None, Some(0), Some(1), Some(0), Some(3)];
        let figure = Figure { skin: Skinned::new(&body, 5).0, parent, bind, poses: poses.collect() };
        let mut data = pipe(0.4, 0.047, 40, 32, |_| 1.0);
        data.prims[0].positions.iter_mut().for_each(|v| v[0] += 0.1);
        let mut set = set(figure, &Dress { data, ..Default::default() });
        (set.end, set.worn[0].base.mesh.motion) = (25, vec![math::IDENTITY; 25]);
        let (film, report) = &simulate(&set)[0];
        let p = &set.worn[0].piece;
        let list = edges(&p.skin.f);
        let long = |v: &[V], e: &Edge| len(sub(v[e.0 as usize], v[e.1 as usize]));
        let worst = |v: &Vec<V>| list.iter().map(|e| long(v, e) / long(&p.cut, e) - 1.0).fold(0.0, f32::max);
        let all: Vec<f32> = film.iter().map(worst).collect();
        eprintln!("worst thread in every picture: {:.2?}, {:.1} mm deep", all, 1e3 * report.depth);
        assert!(film.len() == 25 && all.iter().all(|w| *w < 0.5), "{all:?}");
    }

    /// Two trouser legs as they are made, a millimetre apart and drawn thicker than that: every thread goes with its own leg.
    #[test]
    fn a_thread_goes_with_its_own_leg() {
        let legs = |r: f32| {
            let mut d = pipe(0.4, r, 20, 24, |_| 0.0);
            let mut b = pipe(0.4, r, 20, 24, |_| 1.0).prims.remove(0);
            b.positions.iter_mut().for_each(|v| v[1] += 0.101);
            d.prims.push(b);
            d
        };
        let body = Skinned::new(&pipe(0.4, 0.03, 20, 24, |_| 0.0), 2).0;
        let dress = Dress { data: legs(0.052), cage: Some(legs(0.05)), ..Default::default() };
        let p = Piece::new(&dress, &body, 2).unwrap();
        let first = |i: usize, all: usize| 2 * i < all;
        let other = |h: &(usize, &Held)| first(h.0, p.held.len()) != first(h.1.f as usize, p.skin.f.len());
        assert_eq!(p.held.iter().enumerate().filter(other).count(), 0);
    }

    #[test]
    fn a_body_has_a_trunk_and_four_limbs_with_hinges() {
        // hips, spine, chest, neck, head, then collar, arm, elbow, hand and thigh, knee, foot on both sides
        let mut parent = vec![None, Some(0), Some(1), Some(2), Some(3)];
        let mut at = vec![
            [0.0, 0.0, 0.95],
            [0.0, 0.0, 1.1],
            [0.0, 0.0, 1.3],
            [0.0, 0.0, 1.45],
            [0.0, 0.0, 1.55],
        ];
        for s in [1.0, -1.0] {
            let n = parent.len();
            parent.extend([Some(2), Some(n), Some(n + 1), Some(n + 2)]);
            at.extend([
                [0.03 * s, 0.0, 1.4],
                [0.18 * s, 0.0, 1.4],
                [0.20 * s, 0.0, 1.13],
                [0.21 * s, 0.0, 0.88],
            ]);
            parent.extend([Some(0), Some(n + 4), Some(n + 5)]);
            at.extend([
                [0.09 * s, 0.0, 0.9],
                [0.10 * s, 0.0, 0.5],
                [0.10 * s, 0.0, 0.08],
            ]);
        }
        let of = limbs(&parent, &at);
        assert_eq!(of[..5], [0; 5]);
        // the collar bone stays with the trunk
        assert_eq!((of[5], of[12]), (0, 0));
        // every piece between two hinges is a part of its own
        let mut all: Vec<u8> = [6, 7, 8, 9, 10, 11, 13, 14, 15, 16, 17, 18].map(|j| of[j]).to_vec();
        all.sort_unstable();
        assert_eq!(all, (1..=12).collect::<Vec<u8>>(), "{of:?}");
    }
}

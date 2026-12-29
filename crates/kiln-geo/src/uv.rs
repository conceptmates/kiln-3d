//! UVs for meshes that have none, or need others: the `uv=` key of an object.
//!
//! [`boxed`] looks at every face along the axis it faces most, one picture per so many metres: for tiling pictures.
//! [`apart`] gives every face its own place in one picture: for painting, baking and decals. It cuts the surface into
//! pieces that are nearly flat, lays each one down along its mean normal and packs them. [`dense`] does the same at a
//! given number of texels per metre: `paint` lines use it.
use crate::geom::{add, cross, dot, len, mul, norm, sub, V3};
use kiln_ir::{MeshData, PrimData};
use std::collections::{BinaryHeap, HashMap};

/// Cosine of the most a face may lean away from its piece's normal: lengths shrink to this at worst.
const LEAN: f32 = 0.6;
/// Texels across the picture that [`apart`] reckons with, and those left free around a piece.
const GRID: f32 = 1024.0;
const FREE: f32 = 3.0;

/// Where a point lies on a picture seen along the axis that `n` faces most; v up.
pub fn along(p: V3, n: V3) -> [f32; 2] {
    let a = n.map(f32::abs);
    if a[2] >= a[0] && a[2] >= a[1] {
        [p[0], p[1] * n[2].signum()]
    } else if a[0] >= a[1] {
        [p[1] * n[0].signum(), p[2]]
    } else {
        [-p[0] * n[1].signum(), p[2]]
    }
}

fn tris(p: &PrimData) -> Vec<[u32; 3]> {
    if p.mode != 4 {
        return vec![];
    }
    let n = p.positions.len() as u32;
    if p.indices.is_empty() {
        return (0..n / 3).map(|t| [0, 1, 2].map(|k| t * 3 + k)).collect();
    }
    let t = p.indices.as_chunks::<3>().0.iter();
    t.filter(|t| t.iter().all(|i| *i < n)).copied().collect()
}

/// `p` with other UVs per triangle corner; corners that agree in vertex and UV stay one vertex.
fn split(p: &PrimData, t: &[[u32; 3]], uv: impl Fn(usize, usize) -> ([f32; 2], u32)) -> PrimData {
    let mut id: HashMap<(u32, u32), u32> = HashMap::new();
    let (mut from, mut uvs, mut idx) = (vec![], vec![], Vec::with_capacity(t.len() * 3));
    for (k, t) in t.iter().enumerate() {
        for (c, i) in t.iter().enumerate() {
            let (at, piece) = uv(k, c);
            idx.push(*id.entry((*i, piece)).or_insert_with(|| {
                from.push(*i as usize);
                uvs.push(at);
                from.len() as u32 - 1
            }));
        }
    }
    fn take<T: Copy>(v: &[T], from: &[usize]) -> Vec<T> {
        if v.is_empty() {
            return vec![];
        }
        from.iter().filter_map(|i| v.get(*i).copied()).collect()
    }
    let mut o = p.clone();
    o.positions = take(&p.positions, &from);
    o.normals = take(&p.normals, &from);
    o.tangents = vec![];
    o.uv1 = take(&p.uv1, &from);
    o.uv_extra = p.uv_extra.iter().map(|u| take(u, &from)).collect();
    o.colors = take(&p.colors, &from);
    o.pivot = take(&p.pivot, &from);
    o.sway = take(&p.sway, &from);
    o.joints = take(&p.joints, &from);
    o.weights = take(&p.weights, &from);
    for m in &mut o.targets {
        m.positions = take(&m.positions, &from);
        m.normals = take(&m.normals, &from);
        m.tangents = take(&m.tangents, &from);
    }
    o.uv0 = uvs;
    o.indices = idx;
    o
}

/// How much of its length a picture may be stretched to fit a whole number of times round a building.
const STRETCH: f32 = 0.08;
/// A corner is round where neighbouring faces turn by less than about 50 degrees: the cosine.
const ROUND: f32 = 0.63;

/// Every face seen along the axis it faces most; a picture covers `size` metres (as big as the object is in the world:
/// `scale` per axis). Where an upright corner is rounded it runs on without a break: [`corners`].
pub fn boxed(d: &MeshData, size: f32, scale: V3) -> MeshData {
    let parts: Vec<Vec<[u32; 3]>> = d.prims.iter().map(tris).collect();
    let mut all: Vec<([V3; 3], V3)> = vec![];
    for (p, t) in d.prims.iter().zip(&parts) {
        all.extend(t.iter().map(|t| {
            let at = t.map(|i| [0, 1, 2].map(|k| p.positions[i as usize][k] * scale[k]));
            let n = cross(sub(at[1], at[0]), sub(at[2], at[0]));
            let k = (0..3).fold(2, |m, k| if n[k].abs() > n[m].abs() { k } else { m });
            let mut o = [0.0; 3];
            o[k] = if n[k] < 0.0 { -1.0 } else { 1.0 };
            (at, o)
        }));
    }
    let slide = corners(&all, size);
    let mut from = 0;
    let prims = d.prims.iter().zip(&parts).map(|(p, t)| {
        let (all, slide) = (&all[from..], &slide[from..]);
        from += t.len();
        if t.is_empty() {
            return p.clone();
        }
        split(p, t, |k, c| {
            let (at, n) = &all[k];
            let ([u, v], (off, wide)) = (along(at[c], *n), slide[k]);
            // vertices of one side share a UV only where the picture has slid as far
            let piece = (n[0] + 3.0 * n[1] + 9.0 * n[2] + 13.0) as u32 ^ (off.to_bits() << 5) ^ (off.to_bits() >> 27);
            ([(u + off) * wide / size, 1.0 - v / size], piece)
        })
    });
    MeshData {
        prims: prims.collect(),
    }
}

/// Upright sides that go over into each other in a rounded corner; a sharp one keeps its break, and with it every picture
/// somebody put on one side of a box its place. How far the picture of each triangle
/// slides along its side so that half a brick at a corner goes on as the other half round it, and how much it is
/// stretched there so that it fits a whole number of times round, as long as that is within [`STRETCH`]. Else one corner
/// keeps the break. Slanted borders, as on a rock, have no such place and stay.
fn corners(all: &[([V3; 3], V3)], size: f32) -> Vec<(f32, f32)> {
    let mut slide = vec![(0.0, 1.0); all.len()];
    // upright triangles with one side in common edges: (triangle, u at both ends) per edge
    type Sides = Vec<(u32, [f32; 2])>;
    let mut edges: HashMap<[[u32; 3]; 2], Sides> = HashMap::new();
    for (k, (at, n)) in all.iter().enumerate().filter(|(_, t)| t.1[2] == 0.0) {
        for e in 0..3 {
            let mut ends = [at[e], at[(e + 1) % 3]].map(|p| (p.map(|x| (x + 0.0).to_bits()), along(p, *n)[0]));
            ends.sort_by_key(|e| e.0);
            edges.entry(ends.map(|e| e.0)).or_default().push((k as u32, ends.map(|e| e.1)));
        }
    }
    // triangles of one side that hang together
    let mut root: Vec<u32> = (0..all.len() as u32).collect();
    fn find(root: &mut [u32], mut i: u32) -> u32 {
        while root[i as usize] != i {
            root[i as usize] = root[root[i as usize] as usize];
            i = root[i as usize];
        }
        i
    }
    for t in edges.values() {
        for w in t.windows(2).filter(|w| all[w[0].0 as usize].1 == all[w[1].0 as usize].1) {
            let (a, b) = (find(&mut root, w[0].0), find(&mut root, w[1].0));
            root[a.max(b) as usize] = a.min(b);
        }
    }
    // where two of them meet: the least and the most the second has to slide, and the length of the border
    let mut meet: HashMap<[u32; 2], [f32; 3]> = HashMap::new();
    for (e, t) in &edges {
        let [(a, ua), (b, ub)] = t[..] else { continue };
        let out = |k: u32| {
            let t = all[k as usize].0;
            norm(cross(sub(t[1], t[0]), sub(t[2], t[0])))
        };
        if all[a as usize].1 == all[b as usize].1 || dot(out(a), out(b)) < ROUND {
            continue;
        }
        let (a, b) = (find(&mut root, a), find(&mut root, b));
        let sign = if a < b { 1.0 } else { -1.0 };
        let m = meet.entry([a.min(b), a.max(b)]).or_insert([f32::MAX, f32::MIN, 0.0]);
        for i in 0..2 {
            let by = (ua[i] - ub[i]) * sign;
            (m[0], m[1]) = (m[0].min(by), m[1].max(by));
        }
        m[2] += len(sub(e[0].map(f32::from_bits), e[1].map(f32::from_bits)));
    }
    let mut meet: Vec<([u32; 2], f32, f32)> = (meet.into_iter())
        .filter(|(_, m)| m[1] - m[0] < 0.002 * size)
        .map(|(k, m)| (k, (m[0] + m[1]) * 0.5, m[2]))
        .collect();
    // the longest borders first, so that a round that does not close breaks at the shortest
    meet.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));
    // `at[piece]` = the group it slides with, and how far; `group` = who is in it
    let mut at: HashMap<u32, (u32, f32)> = HashMap::new();
    let mut group: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut wide: HashMap<u32, f32> = HashMap::new();
    let mut left = vec![];
    for ([a, b], by, _) in meet {
        let mut of = |p: u32| {
            group.entry(at.get(&p).map_or(p, |a| a.0)).or_insert_with(|| vec![p]);
            *at.entry(p).or_insert((p, 0.0))
        };
        let ((ga, oa), (gb, ob)) = (of(a), of(b));
        if ga == gb {
            left.push((ga, oa + by - ob));
            continue;
        }
        // the bigger group stays
        let (keep, go, by) = if group[&ga].len() >= group[&gb].len() { (ga, gb, oa + by - ob) } else { (gb, ga, ob - by - oa) };
        let go = group.remove(&go).unwrap_or_default();
        for p in &go {
            at.insert(*p, (keep, at[p].1 + by));
        }
        group.entry(keep).or_default().extend(go);
    }
    for (g, round) in left {
        let n = (round.abs() / size).round();
        let w = n * size / round.abs();
        if n > 0.0 && (w - 1.0).abs() < STRETCH {
            wide.entry(g).or_insert(w);
        }
    }
    for (k, s) in slide.iter_mut().enumerate().filter(|(k, _)| all[*k].1[2] == 0.0) {
        if let Some((g, off)) = at.get(&find(&mut root, k as u32)) {
            *s = (*off, wide.get(g).copied().unwrap_or(1.0));
        }
    }
    slide
}

/// A piece of the surface, laid flat.
struct Piece {
    tris: Vec<u32>,
    /// Places in metres, per corner of `tris`.
    at: Vec<[[f32; 2]; 3]>,
    size: [f32; 2],
}

/// Every face has its own place in 0 to 1, all at the same scale, with room between the pieces.
pub fn apart(d: &MeshData, scale: V3) -> MeshData {
    // one list of triangles over all primitives, points welded by place
    let parts: Vec<Vec<[u32; 3]>> = d.prims.iter().map(tris).collect();
    let mut weld: HashMap<[u32; 3], u32> = HashMap::new();
    let mut pos: Vec<V3> = vec![];
    let mut all: Vec<[u32; 3]> = vec![];
    for (p, t) in d.prims.iter().zip(&parts) {
        all.extend(t.iter().map(|t| {
            t.map(|i| {
                let q = p.positions[i as usize];
                *weld
                    .entry(q.map(|x| (x + 0.0).to_bits()))
                    .or_insert_with(|| {
                        pos.push([0, 1, 2].map(|k| q[k] * scale[k]));
                        pos.len() as u32 - 1
                    })
            })
        }));
    }
    if all.is_empty() {
        return d.clone();
    }
    let (pieces, texel) = flat(&all, &pos);
    let place = pack(&pieces, texel * FREE);
    let side = span(&pieces, &place) + texel * FREE;
    let uv = spread(&pieces, &place, side, all.len());
    let mut first = 0;
    let prims = d.prims.iter().zip(&parts).map(|(p, t)| {
        if t.is_empty() {
            return p.clone();
        }
        let of = &uv[first..first + t.len()];
        first += t.len();
        split(p, t, |k, c| (of[k].0[c], of[k].1))
    });
    MeshData {
        prims: prims.collect(),
    }
}

/// The same for one part alone and with a given density: `dense` texels per metre and `free` texels between pieces, in
/// a square of a power of two texels, 256 to `max` wide. Gives the part, that width, and the density: less than asked
/// where the widest square is too small.
pub fn dense(p: &PrimData, scale: V3, dense: f32, free: usize, max: usize) -> (PrimData, usize, f32) {
    let t = tris(p);
    let mut weld: HashMap<[u32; 3], u32> = HashMap::new();
    let mut pos: Vec<V3> = vec![];
    let id: Vec<u32> = (p.positions.iter())
        .map(|q| {
            *weld
                .entry(q.map(|x| (x + 0.0).to_bits()))
                .or_insert_with(|| {
                    pos.push([0, 1, 2].map(|k| q[k] * scale[k]));
                    pos.len() as u32 - 1
                })
        })
        .collect();
    let all: Vec<[u32; 3]> = t.iter().map(|t| t.map(|i| id[i as usize])).collect();
    let (pieces, _) = flat(&all, &pos);
    let (place, n, k) = fit(&pieces, dense, 1e-6, free, max);
    let n = (n.ceil() as usize).next_power_of_two().clamp(256.min(max), max);
    let uv = spread(&pieces, &place, n as f32 / k, all.len());
    (split(p, &t, |t, c| (uv[t].0[c], uv[t].1)), n, k)
}

/// Where the pieces lie on a picture `max` texels wide, how far they reach on it, and the density: less than `dense` where
/// it is too small, down to `least`, where it is what it is.
fn fit(pieces: &[Piece], dense: f32, least: f32, free: usize, max: usize) -> (Vec<[f32; 2]>, f32, f32) {
    let mut k = dense;
    // half a texel on every side of a piece belongs to it too
    let free = free as f32 + 1.0;
    loop {
        let place = pack(pieces, free / k);
        let n = (span(pieces, &place) + free / k) * k;
        if n <= max as f32 || k < least {
            return (place, n, k);
        }
        k *= (max as f32 / n * 0.995).min(0.995);
    }
}

/// UVs of a triangle and the number of its piece.
pub type Laid = ([[f32; 2]; 3], u32);

/// Several meshes on one picture `n` texels wide, each cut into pieces for itself: its triangles and their corners in metres.
/// At most `dense` texels per metre, fewer where the picture is too small for that, and `free` texels between pieces, fewer
/// where many small pieces would fill it with nothing else. Gives the triangles of every mesh with the number of their piece,
/// which is one of its own over all meshes, and the density.
///
/// ```
/// let square = (vec![[0, 1, 2], [0, 2, 3]], vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]]);
/// let (uv, dense) = kiln_geo::uv::together(&[square.clone(), square], 100.0, 2, 128);
/// assert_eq!((uv[0][0].1, uv[0][1].1, uv[1][0].1), (0, 0, 1));
/// assert!(dense > 50.0 && dense < 64.0);
/// ```
pub fn together(all: &[(Vec<[u32; 3]>, Vec<V3>)], dense: f32, free: usize, n: usize) -> (Vec<Vec<Laid>>, f32) {
    use rayon::prelude::*;
    let cut: Vec<Vec<Piece>> = all.par_iter()
        .map(|(tris, at)| {
            let mut weld: HashMap<[u32; 3], u32> = HashMap::new();
            let mut pos: Vec<V3> = vec![];
            let id = |q: &V3| {
                *weld.entry(q.map(|x| (x + 0.0).to_bits())).or_insert_with(|| {
                    pos.push(*q);
                    pos.len() as u32 - 1
                })
            };
            let id: Vec<u32> = at.iter().map(id).collect();
            let tris: Vec<[u32; 3]> = tris.iter().map(|t| t.map(|i| id[i as usize])).collect();
            flat(&tris, &pos).0
        })
        .collect();
    let mut first = 0;
    let mut pieces = vec![];
    for (p, (tris, _)) in cut.into_iter().zip(all) {
        pieces.extend(p.into_iter().map(|p| Piece { tris: p.tris.iter().map(|t| t + first).collect(), ..p }));
        first += tris.len() as u32;
    }
    let mut free = free;
    let (place, k) = loop {
        let (place, wide, k) = fit(&pieces, dense, if free > 0 { dense * 0.1 } else { 1e-6 }, free, n);
        if wide <= n as f32 || free == 0 {
            break (place, k);
        }
        free -= 1;
    };
    let uv = spread(&pieces, &place, n as f32 / k, first as usize);
    let mut rest = &uv[..];
    let uv = all.iter().map(|(tris, _)| rest.split_off(..tris.len()).unwrap_or_default().to_vec()).collect();
    (uv, k)
}

/// The surface in flat pieces, and the texel that was reckoned with. Few triangles alone are laid on the narrow side,
/// so rows of them pack well.
fn flat(all: &[[u32; 3]], pos: &[V3]) -> (Vec<Piece>, f32) {
    let cut: Vec<V3> = (all.iter())
        .map(|t| {
            let [a, b, c] = t.map(|i| pos[i as usize]);
            mul(cross(sub(b, a), sub(c, a)), 0.5)
        })
        .collect();
    let area: f32 = cut.iter().map(|n| len(*n)).sum();
    let texel = (area.max(1e-12)).sqrt() / GRID;
    let mut pieces = pieces(all, pos, &cut, &beside(all), texel);
    pieces.iter_mut().for_each(turn);
    (pieces, texel)
}

/// How far the placed pieces reach.
fn span(pieces: &[Piece], place: &[[f32; 2]]) -> f32 {
    (pieces.iter().zip(place))
        .map(|(p, at)| (at[0] + p.size[0]).max(at[1] + p.size[1]))
        .fold(0.0, f32::max)
}

/// UVs of every triangle and the piece it is in, for a square `side` metres wide.
fn spread(pieces: &[Piece], place: &[[f32; 2]], side: f32, n: usize) -> Vec<([[f32; 2]; 3], u32)> {
    let mut uv = vec![([[0f32; 2]; 3], 0u32); n];
    for (k, (p, at)) in pieces.iter().zip(place).enumerate() {
        for (t, q) in p.tris.iter().zip(&p.at) {
            let q = q.map(|q| [(q[0] + at[0]) / side, 1.0 - (q[1] + at[1]) / side]);
            uv[*t as usize] = (q, k as u32);
        }
    }
    uv
}

const NONE: u32 = u32::MAX;

/// The triangle over each edge, where exactly two meet.
fn beside(all: &[[u32; 3]]) -> Vec<[u32; 3]> {
    let mut edge: HashMap<(u32, u32), [u32; 3]> = HashMap::with_capacity(all.len() * 2);
    for (k, t) in all.iter().enumerate() {
        for c in 0..3 {
            let (a, b) = (t[c], t[(c + 1) % 3]);
            let e = edge.entry((a.min(b), a.max(b))).or_insert([NONE, NONE, 0]);
            if e[2] < 2 {
                e[e[2] as usize] = k as u32;
            }
            e[2] += 1;
        }
    }
    let over = |k: usize, a: u32, b: u32| match edge[&(a.min(b), a.max(b))] {
        [x, y, 2] if x == k as u32 => y,
        [x, _, 2] => x,
        _ => NONE,
    };
    let of = |(k, t): (usize, &[u32; 3])| [0, 1, 2].map(|c| over(k, t[c], t[(c + 1) % 3]));
    all.iter().enumerate().map(of).collect()
}

fn pieces(all: &[[u32; 3]], pos: &[V3], cut: &[V3], next: &[[u32; 3]], texel: f32) -> Vec<Piece> {
    let face: Vec<V3> = cut.iter().map(|n| norm(*n)).collect();
    // the largest first
    let mut order: Vec<u32> = (0..all.len() as u32).collect();
    let size = |k: u32| len(cut[k as usize]);
    order.sort_by(|a, b| size(*b).total_cmp(&size(*a)).then(a.cmp(b)));
    let mut of = vec![NONE; all.len()];
    let mut out: Vec<Piece> = vec![];
    // grows from `seed` over free triangles that lean less than the limit from `axis`, the flattest first
    let grow = |seed: u32, axis: V3, of: &[u32]| -> Vec<u32> {
        let mut got = vec![];
        let mut seen = std::collections::HashSet::from([seed]);
        let mut heap = BinaryHeap::from([(u32::MAX, std::cmp::Reverse(seed))]);
        while let Some((_, std::cmp::Reverse(k))) = heap.pop() {
            got.push(k);
            for n in next[k as usize] {
                if n != NONE && of[n as usize] == NONE && !seen.contains(&n) {
                    // faces without an area go along with their neighbours
                    let c = if size(n) > 0.0 {
                        dot(face[n as usize], axis)
                    } else {
                        1.0
                    };
                    if c >= LEAN {
                        seen.insert(n);
                        heap.push(((c * 1e6) as u32, std::cmp::Reverse(n)));
                    }
                }
            }
        }
        got
    };
    for seed in order {
        if of[seed as usize] != NONE {
            continue;
        }
        let mut axis = face[seed as usize];
        if len(axis) == 0.0 {
            axis = [0.0, 0.0, 1.0];
        }
        let mut got = grow(seed, axis, &of);
        if got.len() > 1 {
            // again from the mean normal of what was found
            let mean = norm(got.iter().fold([0.0; 3], |s, k| add(s, cut[*k as usize])));
            if dot(mean, axis) >= LEAN {
                axis = mean;
                got = grow(seed, axis, &of);
            }
        }
        let side = if axis[0].abs() < 0.8 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let u = norm(cross(side, axis));
        let v = cross(axis, u);
        let flat = |k: u32| {
            all[k as usize].map(|i| {
                let p = pos[i as usize];
                [dot(p, u), dot(p, v)]
            })
        };
        // a surface that winds over itself lies on itself when flat: what covers another waits for a later piece
        let mut taken: HashMap<[i32; 2], u32> = HashMap::new();
        let mut keep = vec![];
        for k in got {
            let q = flat(k);
            let cells = inside(&q, texel);
            if k != seed && cells.iter().any(|c| taken.contains_key(c)) {
                continue;
            }
            for c in cells {
                taken.insert(c, k);
            }
            of[k as usize] = out.len() as u32;
            keep.push(k);
        }
        let mut at: Vec<[[f32; 2]; 3]> = keep.iter().map(|k| flat(*k)).collect();
        let size = settle(&mut at);
        out.push(Piece {
            tris: keep,
            at,
            size,
        });
    }
    out
}

/// Grid points strictly inside a triangle.
fn inside(q: &[[f32; 2]; 3], step: f32) -> Vec<[i32; 2]> {
    let q = q.map(|p| p.map(|x| f64::from(x) / f64::from(step)));
    let lo = [0, 1].map(|k| q.iter().map(|p| p[k]).fold(f64::MAX, f64::min).ceil() as i32);
    let hi = [0, 1].map(|k| q.iter().map(|p| p[k]).fold(f64::MIN, f64::max).floor() as i32);
    let side = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
        let l = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-12);
        ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / l
    };
    let mut o = vec![];
    for y in lo[1]..=hi[1] {
        for x in lo[0]..=hi[0] {
            let p = [f64::from(x), f64::from(y)];
            if (0..3).all(|k| side(q[k], q[(k + 1) % 3], p) > 1e-3) {
                o.push([x, y]);
            }
        }
    }
    o
}

/// Moves a piece to the origin; gives its size.
fn settle(at: &mut [[[f32; 2]; 3]]) -> [f32; 2] {
    let each = || at.iter().flatten();
    let lo = [0, 1].map(|k| each().map(|p| p[k]).fold(f32::MAX, f32::min));
    let hi = [0, 1].map(|k| each().map(|p| p[k]).fold(f32::MIN, f32::max));
    for p in at.iter_mut().flatten() {
        *p = [p[0] - lo[0], p[1] - lo[1]];
    }
    [hi[0] - lo[0], hi[1] - lo[1]]
}

/// Turns a piece so that the box around it is smallest, lying.
fn turn(p: &mut Piece) {
    let mut best = (f32::MAX, 0.0f32);
    for i in 0..24 {
        let a = i as f32 * std::f32::consts::FRAC_PI_2 / 24.0;
        let (s, c) = a.sin_cos();
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for q in p.at.iter().flatten() {
            let q = [q[0] * c - q[1] * s, q[0] * s + q[1] * c];
            lo = [lo[0].min(q[0]), lo[1].min(q[1])];
            hi = [hi[0].max(q[0]), hi[1].max(q[1])];
        }
        let box_ = (hi[0] - lo[0]) * (hi[1] - lo[1]);
        // straight ones stay as they are
        if box_ < best.0 * 0.98 {
            best = (box_, a);
        }
    }
    let quarter = |q: [f32; 2]| [q[1], -q[0]];
    let (s, c) = best.1.sin_cos();
    for q in p.at.iter_mut().flatten() {
        *q = [q[0] * c - q[1] * s, q[0] * s + q[1] * c];
    }
    p.size = settle(&mut p.at);
    if p.size[1] > p.size[0] {
        p.at.iter_mut().flatten().for_each(|q| *q = quarter(*q));
        p.size = settle(&mut p.at);
    }
}

/// Lower left corners of boxes in a square that is as small as a few tries find: each box where it lies lowest.
fn pack(p: &[Piece], free: f32) -> Vec<[f32; 2]> {
    let mut order: Vec<usize> = (0..p.len()).collect();
    order.sort_by(|a, b| p[*b].size[1].total_cmp(&p[*a].size[1]).then(a.cmp(b)));
    let boxes: f32 = p
        .iter()
        .map(|p| (p.size[0] + free) * (p.size[1] + free))
        .sum();
    let widest = p.iter().map(|p| p.size[0]).fold(0.0, f32::max) + free;
    let tries = if p.len() > 4000 { 1 } else { 8 };
    let mut best = (f32::MAX, vec![]);
    for i in 0..tries {
        let w = (boxes.sqrt() * (1.05 + 0.05 * i as f32)).max(widest) + free;
        // the upper edge of what lies there: from x on, this high
        let mut line: Vec<[f32; 2]> = vec![[free, free]];
        let mut at = vec![[0.0; 2]; p.len()];
        let mut top = 0.0f32;
        for k in &order {
            let (bw, bh) = (p[*k].size[0] + free, p[*k].size[1] + free);
            let mut spot = (f32::MAX, 0usize);
            for i in 0..line.len() {
                if line[i][0] + bw > w * 1.000_01 {
                    break;
                }
                let end = line[i][0] + bw;
                let under = line[i..].iter().take_while(|l| l[0] < end - 1e-9);
                let y = under.map(|l| l[1]).fold(0.0, f32::max);
                if y < spot.0 {
                    spot = (y, i);
                }
            }
            let (y, i) = spot;
            let (x, end) = (line[i][0], line[i][0] + bw);
            at[*k] = [x, y];
            top = top.max(y + bh);
            // the line behind the box goes on as high as it was
            let last = line.iter().rposition(|l| l[0] <= end + 1e-9).unwrap_or(i);
            let after = line[last][1];
            line.splice(i..=last, [[x, y + bh], [end, after]]);
        }
        let side = top.max(w);
        if side < best.0 {
            best = (side, at);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ball(n: usize, m: usize) -> PrimData {
        let mut p = PrimData::default();
        for i in 0..=n {
            for j in 0..=m {
                let (a, b) = (
                    i as f32 / n as f32 * std::f32::consts::PI,
                    j as f32 / m as f32 * 6.283_185_5,
                );
                // the seam and the poles are the same places to the bit
                let (a_s, b) = (
                    if i == n { 0.0 } else { a.sin() },
                    if j == m { 0.0 } else { b },
                );
                p.positions.push([a_s * b.cos(), a_s * b.sin(), a.cos()]);
                p.normals.push([a_s * b.cos(), a_s * b.sin(), a.cos()]);
            }
        }
        let at = |i: usize, j: usize| (i * (m + 1) + j) as u32;
        for i in 0..n {
            for j in 0..m {
                let q = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                if i + 1 < n {
                    p.indices.extend([q[0], q[1], q[2]]);
                }
                if i > 0 {
                    p.indices.extend([q[0], q[2], q[3]]);
                }
            }
        }
        p
    }

    /// Two turns of a ramp: seen from above it lies over itself.
    fn ramp() -> PrimData {
        let mut p = PrimData::default();
        for i in 0..=80 {
            let a = i as f32 / 80.0 * 4.0 * std::f32::consts::PI;
            for r in [1.0, 2.0] {
                p.positions.push([r * a.cos(), r * a.sin(), a * 0.1]);
            }
        }
        for i in 0..80u32 {
            let k = i * 2;
            p.indices.extend([k, k + 1, k + 3, k, k + 3, k + 2]);
        }
        p
    }

    fn check(d: &MeshData) -> (f32, usize) {
        let o = apart(d, [1.0; 3]);
        let (mut used, mut pieces) = (0.0, 0);
        let mut taken: HashMap<[i32; 2], usize> = HashMap::new();
        let mut scales = vec![];
        for (a, b) in d.prims.iter().zip(&o.prims) {
            let (ta, tb) = (tris(a), tris(b));
            assert_eq!(ta.len(), tb.len());
            let next = beside(&tb);
            pieces += next.iter().flatten().filter(|n| **n == NONE).count();
            for (k, (s, t)) in ta.iter().zip(&tb).enumerate() {
                let p = s.map(|i| a.positions[i as usize]);
                assert_eq!(p, t.map(|i| b.positions[i as usize]));
                let q = t.map(|i| b.uv0[i as usize]).map(|q| [q[0], 1.0 - q[1]]);
                assert!(q.iter().flatten().all(|x| (0.0..=1.0).contains(x)), "{q:?}");
                let flat = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1])
                    - (q[1][1] - q[0][1]) * (q[2][0] - q[0][0]);
                let real = len(cross(sub(p[1], p[0]), sub(p[2], p[0])));
                assert!(flat > 0.0, "a face lies on its back");
                scales.push(flat / real);
                used += flat / 2.0;
                for c in inside(&q, 1.0 / 512.0) {
                    if let Some(old) = taken.insert(c, k) {
                        panic!("triangles {old} and {k} lie on each other at {c:?}");
                    }
                }
            }
        }
        let (lo, hi) = scales
            .iter()
            .fold((f32::MAX, 0f32), |(l, h), x| (l.min(*x), h.max(*x)));
        assert!(lo / hi > LEAN * 0.95, "sizes differ too much: {}", lo / hi);
        (used, pieces)
    }

    #[test]
    fn every_face_has_its_own_place() {
        let one = |p: PrimData| MeshData { prims: vec![p] };
        let (used, _) = check(&one(ball(32, 64)));
        assert!(used > 0.45, "ball uses {used}");
        check(&one(ramp()));
        // two materials share the picture
        let mut b = ball(12, 24);
        b.positions.iter_mut().for_each(|p| p[0] += 3.0);
        let (used, _) = check(&MeshData {
            prims: vec![ball(24, 48), b],
        });
        assert!(used > 0.45, "two balls use {used}");
    }

    #[test]
    fn a_picture_runs_round_corners() {
        // an outline seen from above, against the clock, as a wall 3 m high; every wall has points of its own
        let wall = |o: &[[f32; 2]]| {
            let mut p = PrimData { mode: 4, ..Default::default() };
            for (i, a) in o.iter().enumerate() {
                let (b, n) = (o[(i + 1) % o.len()], p.positions.len() as u32);
                p.positions.extend([[a[0], a[1], 0.0], [b[0], b[1], 0.0], [b[0], b[1], 3.0], [a[0], a[1], 3.0]]);
                p.indices.extend([n, n + 1, n + 2, n, n + 2, n + 3]);
            }
            MeshData { prims: vec![p] }
        };
        // corners where u jumps by a part of a picture, and the most a metre of wall is stretched
        let look = |o: &[[f32; 2]], size: f32| {
            let d = boxed(&wall(o), size, [1.0; 3]);
            let uv = &d.prims[0].uv0;
            let u = |wall: usize, end: usize| uv[(wall % o.len()) * 4 + end][0];
            let jumps = (0..o.len()).filter(|i| { let g = u(*i, 1) - u(i + 1, 0); (g - g.round()).abs() > 1e-3 }).count();
            let long = |i: usize| { let (a, b) = (o[i], o[(i + 1) % o.len()]); (b[0] - a[0]).hypot(b[1] - a[1]) };
            // the walls between the corners
            let most = (0..o.len()).filter(|i| o[*i][0] == o[(i + 1) % o.len()][0] || o[*i][1] == o[(i + 1) % o.len()][1]).map(|i| ((u(i, 1) - u(i, 0)) * size / long(i) - 1.0).abs()).fold(0.0, f32::max);
            (jumps, most)
        };
        let sharp = |w: f32, d: f32| [[0.0, 0.0], [w, 0.0], [w, d], [0.0, d]].map(|p: [f32; 2]| [p[0] - w * 0.37, p[1] - d * 0.2]);
        // the same outline with corners of six steps
        let round = |o: &[[f32; 2]], r: f32| {
            let to = |a: [f32; 2], b: [f32; 2]| { let l = (b[0] - a[0]).hypot(b[1] - a[1]); [(b[0] - a[0]) / l, (b[1] - a[1]) / l] };
            let mut all = vec![];
            for (i, p) in o.iter().enumerate() {
                let (from, on) = (to(o[(i + o.len() - 1) % o.len()], *p), to(*p, o[(i + 1) % o.len()]));
                for k in 0..=6 {
                    let (s, c) = (k as f32 * std::f32::consts::FRAC_PI_2 / 6.0).sin_cos();
                    all.push([0, 1].map(|j| p[j] - r * from[j] + r * on[j] - r * on[j] * c + r * from[j] * s));
                }
                // straight walls stay straight to the last bit
                let n = all.len();
                for j in 0..2 {
                    if from[j] == 0.0 { all[n - 7][j] = p[j]; }
                    if on[j] == 0.0 { all[n - 1][j] = p[j]; }
                }
            }
            all
        };
        let rect = |w: f32, d: f32, r: f32| round(&sharp(w, d), r);
        let (jumps, most) = look(&rect(8.0, 6.0, 0.3), 1.4);
        assert!(jumps == 0 && most < STRETCH, "27.3 m = 19 pictures: {jumps} {most}");
        let (jumps, most) = look(&rect(8.0, 0.5, 0.2), 2.5);
        assert!(jumps == 0 && most > 0.03 && most < STRETCH, "16.5 m = 7 pictures, a little wider: {jumps} {most}");
        let (jumps, most) = look(&rect(1.0, 1.0, 0.1), 2.5);
        assert!(jumps == 1 && most < 1e-3, "3.8 m do not fit, three corners do: {jumps} {most}");
        let l = [[0.0, 0.0], [9.0, 0.0], [9.0, 4.0], [5.0, 4.0], [5.0, 8.5], [0.0, 8.5]];
        let (jumps, most) = look(&round(&l, 0.3), 2.0);
        assert!(jumps == 0 && most < STRETCH, "an L of 34 m: {jumps} {most}");
        // sharp corners: every side has its picture where it had it before corners were known, as wide as it was asked for
        for (o, size) in [(&sharp(8.0, 6.0)[..], 1.4), (&sharp(1.0, 1.0)[..], 0.5), (&l[..], 2.0)] {
            let d = wall(o);
            let (b, p) = (boxed(&d, size, [1.0; 3]), &d.prims[0].positions);
            for (k, t) in b.prims[0].uv0.iter().enumerate() {
                let i = k / 4;
                let flat = o[i][1] == o[(i + 1) % o.len()][1];
                assert!((t[0].abs() - p[k][usize::from(!flat)].abs() / size).abs() < 1e-5, "side {i}: {t:?}");
            }
        }
    }

    #[test]
    fn a_box_picture_is_metres() {
        let d = MeshData {
            prims: vec![ball(16, 32)],
        };
        let o = boxed(&d, 0.5, [2.0, 2.0, 2.0]);
        let p = &o.prims[0];
        assert!(p.positions.len() > d.prims[0].positions.len());
        assert_eq!(
            (p.normals.len(), p.uv0.len()),
            (p.positions.len(), p.positions.len())
        );
        for t in tris(p) {
            let q = t.map(|i| p.positions[i as usize]);
            let n = cross(sub(q[1], q[0]), sub(q[2], q[0]));
            if n[2] > n[0].abs() * 1.01 && n[2] > n[1].abs() * 1.01 {
                for i in t {
                    let (q, uv) = (p.positions[i as usize], p.uv0[i as usize]);
                    assert!(
                        (uv[0] - q[0] * 4.0).abs() < 1e-5
                            && (uv[1] - 1.0 + q[1] * 4.0).abs() < 1e-5
                    );
                }
            }
        }
        // pictures are never mirrored: seen from outside, u to the right and v up
        for t in tris(p) {
            let [a, b, c] = t.map(|i| p.uv0[i as usize]);
            assert!((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) < 1e-7);
        }
    }
}

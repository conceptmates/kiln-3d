//! Catmull-Clark subdivision surfaces: the `subsurf=` key of an object, Blender's Subdivision
//! Surface modifier (OpenSubdiv rules: smooth boundaries, uniform creases, limit positions, UVs
//! smooth inside and linear along their seams).
//!
//! A cage is refined `levels` times, then every vertex is moved to its exact limit position. The
//! normals are the exact ones of the limit surface too, not averages of the fine triangles, and
//! they split along creases that stay sharp.
//!
//! ```
//! use kiln_geo::subsurf::{Cage, INF};
//! // one quad: its outline becomes a smooth curve, its flat inside stays flat
//! let mut c = Cage::new(
//!     vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
//!     &[vec![0, 1, 2, 3]],
//! );
//! let f = c.refine(2);
//! assert_eq!((f.pos.len(), f.quads.len()), (25, 16));
//! assert!(f.pos.iter().all(|p| p[2] == 0.0 && p[0] > 0.0));
//! c.corner[0] = true; // this corner stays where it is
//! assert_eq!(c.refine(2).pos[0], [0.0, 0.0, 0.0]);
//! assert!(INF > 9.0);
//! ```
use crate::geom::{cross, dot, sub, V3};
use kiln_ir::{MeshData, MorphData, PrimData};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Sharpness from which an edge stays sharp at every level (OpenSubdiv `SHARPNESS_INFINITE`).
pub const INF: f32 = 10.0;
/// Most quads one object may refine to; `levels` is lowered until it fits.
pub const MAX_QUADS: usize = 8_000_000;
/// Levels Blender looks into a feature before it takes the plain limit (the modifier's Quality).
/// It decides where a crease ends inside a surface; deeper only moves that point, by up to 0.004
/// of a unit cube.
const QUALITY: u32 = 3;
const NO: u32 = u32::MAX;

/// Sharpness of a Blender edge crease (0 to 1).
///
/// ```
/// assert_eq!(kiln_geo::subsurf::sharpness(1.0), 10.0);
/// assert_eq!(kiln_geo::subsurf::sharpness(0.5), 2.5);
/// ```
pub fn sharpness(crease: f32) -> f32 {
    crease * crease * INF
}

/// A polygon mesh to subdivide.
#[derive(Clone, Debug, Default)]
pub struct Cage {
    /// `stride` numbers per vertex, position first.
    data: Vec<f32>,
    stride: usize,
    /// First corner of each face, plus the end.
    off: Vec<u32>,
    fv: Vec<u32>,
    /// Sharpness of the edge from each corner to the next (0 = smooth).
    pub sharp: Vec<f32>,
    /// Vertices that keep their place.
    pub corner: Vec<bool>,
}

/// A refined mesh: limit positions, four corners per quad, a normal per corner.
#[derive(Clone, Debug, Default)]
pub struct Fine {
    pub pos: Vec<V3>,
    pub quads: Vec<[u32; 4]>,
    pub normals: Vec<V3>,
}

/// One refinement level. After the first, every face is a quad and `off` is empty.
struct Lvl {
    depth: u32,
    stride: usize,
    data: Vec<f32>,
    off: Vec<u32>,
    fv: Vec<u32>,
    /// edge of each corner (to the next corner)
    ce: Vec<u32>,
    ev: Vec<[u32; 2]>,
    /// the faces beside each edge
    ef: Vec<[u32; 2]>,
    es: Vec<f32>,
    corner: Vec<bool>,
}

/// Sharp edges at a vertex: how many before and after one refinement, and where they lead.
#[derive(Clone, Copy, Default)]
struct Sharp {
    np: u32,
    nc: u32,
    tsum: f32,
    tn: u32,
    pe: [u32; 2],
    ce: [u32; 2],
}

fn child(s: f32) -> f32 {
    if s >= INF {
        s
    } else {
        (s - 1.0).max(0.0)
    }
}

impl Sharp {
    fn add(&mut self, s: f32, to: u32) {
        if s <= 0.0 {
            return;
        }
        if self.np < 2 {
            self.pe[self.np as usize] = to;
        }
        self.np += 1;
        if child(s) > 0.0 {
            if self.nc < 2 {
                self.ce[self.nc as usize] = to;
            }
            self.nc += 1;
        } else {
            self.tsum += s;
            self.tn += 1;
        }
    }
    /// (weight, rule) before and after: rules 0 smooth, 1 crease, 2 corner.
    fn rules(&self) -> [(f32, u8); 2] {
        let r = |n: u32| match n {
            0 | 1 => 0,
            2 => 1,
            _ => 2,
        };
        let (p, c) = (r(self.np), r(self.nc));
        if p == c || self.tn == 0 {
            return [(1.0, c), (0.0, c)];
        }
        let w = (self.tsum / self.tn as f32).min(1.0);
        [(w, p), (1.0 - w, c)]
    }
}

impl Cage {
    /// Faces as lists of vertex numbers, counter-clockwise seen from outside.
    pub fn new(pos: Vec<V3>, faces: &[Vec<u32>]) -> Cage {
        let mut off = vec![0u32];
        let mut fv = vec![];
        for f in faces {
            fv.extend_from_slice(f);
            off.push(fv.len() as u32);
        }
        Cage {
            corner: vec![false; pos.len()],
            sharp: vec![0.0; fv.len()],
            data: pos.into_iter().flatten().collect(),
            stride: 3,
            off,
            fv,
        }
    }

    /// Set the sharpness of the edge between two vertices.
    pub fn edge(&mut self, a: u32, b: u32, s: f32) {
        for f in 0..self.off.len() - 1 {
            let (s0, e0) = (self.off[f] as usize, self.off[f + 1] as usize);
            for c in s0..e0 {
                let n = if c + 1 == e0 { s0 } else { c + 1 };
                let k = (self.fv[c], self.fv[n]);
                if k == (a, b) || k == (b, a) {
                    self.sharp[c] = s;
                }
            }
        }
    }

    fn level0(&self) -> Lvl {
        let nv = self.corner.len();
        let nc = self.fv.len();
        let mut next = vec![0u32; nc];
        for w in self.off.windows(2) {
            for c in w[0]..w[1] {
                next[c as usize] = if c + 1 == w[1] { w[0] } else { c + 1 };
            }
        }
        // corners in buckets by the lower vertex of their edge
        let key = |c: usize| {
            let (a, b) = (self.fv[c], self.fv[next[c] as usize]);
            (a.min(b), a.max(b))
        };
        let mut start = vec![0u32; nv + 1];
        for c in 0..nc {
            start[key(c).0 as usize + 1] += 1;
        }
        for v in 0..nv {
            start[v + 1] += start[v];
        }
        let mut at = start.clone();
        let mut list = vec![0u32; nc];
        for c in 0..nc {
            let k = key(c).0 as usize;
            list[at[k] as usize] = c as u32;
            at[k] += 1;
        }
        let mut l = Lvl {
            depth: 0,
            stride: self.stride,
            data: self.data.clone(),
            off: self.off.clone(),
            fv: self.fv.clone(),
            ce: vec![0; nc],
            ev: vec![],
            ef: vec![],
            es: vec![],
            corner: self.corner.clone(),
        };
        let mut face = vec![0u32; nc];
        for (f, w) in self.off.windows(2).enumerate() {
            face[w[0] as usize..w[1] as usize].fill(f as u32);
        }
        for v in 0..nv {
            let b = &mut list[start[v] as usize..start[v + 1] as usize];
            b.sort_unstable_by_key(|c| (key(*c as usize).1, *c));
            let mut i = 0;
            while i < b.len() {
                let k = key(b[i] as usize);
                let mut n = 0;
                let mut e = ([NO; 2], 0f32);
                while i < b.len() && key(b[i] as usize) == k {
                    let c = b[i] as usize;
                    if n < 2 {
                        e.0[n] = face[c];
                    }
                    e.1 = e.1.max(self.sharp[c]);
                    l.ce[c] = l.ev.len() as u32;
                    n += 1;
                    i += 1;
                }
                if n != 2 {
                    e.1 = INF;
                    if n > 2 {
                        l.corner[k.0 as usize] = true;
                        l.corner[k.1 as usize] = true;
                    }
                }
                l.ev.push([k.0, k.1]);
                l.ef.push(e.0);
                l.es.push(e.1);
            }
        }
        // so does a vertex with two edges, both creased, as in Blender
        let mut two = vec![(0u32, INF); nv];
        for (c, e) in l.ce.iter().enumerate() {
            let k = 1.0 / l.ef[*e as usize].iter().filter(|f| **f != NO).count() as f32;
            for v in l.ev[*e as usize] {
                // edges are met once per face: count them in sixths
                two[v as usize].0 += (k * 6.0) as u32;
                two[v as usize].1 = two[v as usize].1.min(self.sharp[c]);
            }
        }
        for (v, t) in two.iter().enumerate() {
            l.corner[v] |= t.0 == 12 && t.1 >= INF;
        }
        // and two surfaces that only touch at a vertex hold it in place
        let mut up: Vec<u32> = (0..nc as u32).collect();
        fn root(up: &mut [u32], mut c: u32) -> u32 {
            while up[c as usize] != c {
                up[c as usize] = up[up[c as usize] as usize];
                c = up[c as usize];
            }
            c
        }
        let mut seen = vec![NO; l.ev.len()];
        for c in 0..nc as u32 {
            let e = l.ce[c as usize] as usize;
            let d = std::mem::replace(&mut seen[e], c);
            if d != NO {
                // the edge runs the other way in its second face, unless that one is flipped
                let (c1, d1) = (next[c as usize], next[d as usize]);
                let turned = l.fv[c as usize] == l.fv[d as usize];
                for (a, b) in if turned {
                    [(c, d), (c1, d1)]
                } else {
                    [(c, d1), (c1, d)]
                } {
                    let (a, b) = (root(&mut up, a), root(&mut up, b));
                    up[a as usize] = b;
                }
            }
        }
        let mut fan = vec![NO; nv];
        for c in 0..nc as u32 {
            let (r, v) = (root(&mut up, c), l.fv[c as usize] as usize);
            if fan[v] != NO && fan[v] != r {
                l.corner[v] = true;
            }
            fan[v] = r;
        }
        l
    }

    /// Subdivide `levels` (at least 1) times; positions and normals of the limit surface.
    pub fn refine(&self, levels: u32) -> Fine {
        let mut l = self.level0();
        for _ in 0..levels.max(1) {
            l = l.next();
        }
        let r = l.limit(true);
        Fine {
            pos: r
                .data
                .chunks_exact(self.stride)
                .map(|p| [p[0], p[1], p[2]])
                .collect(),
            quads: l.fv.as_chunks::<4>().0.to_vec(),
            normals: r.normals,
        }
    }
}

/// `out[i*s..]` for every row in parallel.
fn rows(n: usize, s: usize, f: impl Fn(usize, &mut [f32]) + Sync) -> Vec<f32> {
    let mut o = vec![0f32; n * s];
    o.par_chunks_mut(s * 1024).enumerate().for_each(|(b, c)| {
        for (i, r) in c.chunks_mut(s).enumerate() {
            f(b * 1024 + i, r);
        }
    });
    o
}

fn acc(o: &mut [f32], d: &[f32], w: f32) {
    for (o, d) in o.iter_mut().zip(d) {
        *o += d * w;
    }
}

struct Limit {
    data: Vec<f32>,
    normals: Vec<V3>,
    /// which side of the sharp edges at its vertex a corner is on
    sector: Vec<u8>,
}

impl Lvl {
    fn nv(&self) -> usize {
        self.corner.len()
    }
    fn row(&self, v: u32) -> &[f32] {
        &self.data[v as usize * self.stride..][..self.stride]
    }
    fn face(&self, f: usize) -> std::ops::Range<usize> {
        if self.off.is_empty() {
            f * 4..f * 4 + 4
        } else {
            self.off[f] as usize..self.off[f + 1] as usize
        }
    }
    fn faces(&self) -> usize {
        if self.off.is_empty() {
            self.fv.len() / 4
        } else {
            self.off.len() - 1
        }
    }

    fn next(&self) -> Lvl {
        let (s, nv, nf, ne, nc) = (
            self.stride,
            self.nv(),
            self.faces(),
            self.ev.len(),
            self.fv.len(),
        );
        // face points
        let fp = rows(nf, s, |f, o| {
            let r = self.face(f);
            let w = 1.0 / r.len() as f32;
            for c in r {
                acc(o, self.row(self.fv[c]), w);
            }
        });
        let fpr = |f: u32| &fp[f as usize * s..][..s];
        // edge points
        let ep = rows(ne, s, |e, o| {
            let ([a, b], [f, g], sh) = (self.ev[e], self.ef[e], self.es[e]);
            let k = if g == NO { 1.0 } else { sh.min(1.0) };
            let m = 0.25 * (1.0 - k) + 0.5 * k;
            acc(o, self.row(a), m);
            acc(o, self.row(b), m);
            if k < 1.0 {
                acc(o, fpr(f), 0.25 * (1.0 - k));
                acc(o, fpr(g), 0.25 * (1.0 - k));
            }
        });
        // vertex points: sums around each vertex
        let mut sum = vec![0f32; nv * s];
        let mut val = vec![0u32; nv];
        let mut sharp: HashMap<u32, Sharp> = HashMap::new();
        for (e, &[a, b]) in self.ev.iter().enumerate() {
            for (v, o) in [(a, b), (b, a)] {
                val[v as usize] += 1;
                acc(&mut sum[v as usize * s..][..s], self.row(o), 1.0);
                if self.es[e] > 0.0 {
                    sharp.entry(v).or_default().add(self.es[e], o);
                }
            }
        }
        for f in 0..nf {
            for c in self.face(f) {
                acc(&mut sum[self.fv[c] as usize * s..][..s], fpr(f as u32), 1.0);
            }
        }
        let mut data = rows(nv, s, |v, o| {
            let p = self.row(v as u32);
            if self.corner[v] || val[v] == 0 {
                o.copy_from_slice(p);
                return;
            }
            let sh = sharp.get(&(v as u32)).copied().unwrap_or_default();
            let n = val[v] as f32;
            for (k, (w, r)) in sh.rules().into_iter().enumerate() {
                match r {
                    _ if w == 0.0 => {}
                    0 => {
                        acc(o, p, w * (n - 2.0) / n);
                        acc(o, &sum[v * s..][..s], w / (n * n));
                    }
                    1 => {
                        let e = if k == 0 && sh.np == 2 { sh.pe } else { sh.ce };
                        acc(o, p, w * 0.75);
                        acc(o, self.row(e[0]), w * 0.125);
                        acc(o, self.row(e[1]), w * 0.125);
                    }
                    _ => acc(o, p, w),
                }
            }
        });
        data.extend(ep);
        data.extend(fp);
        // topology: vertices, then edge points, then face points; one quad per corner
        let (e0, f0) = (nv as u32, (nv + ne) as u32);
        let mut fv = vec![0u32; nc * 4];
        let mut ce = vec![0u32; nc * 4];
        let half = |e: u32, v: u32| 2 * e + u32::from(self.ev[e as usize][0] != v);
        for f in 0..nf {
            let r = self.face(f);
            for c in r.clone() {
                let p = if c == r.start { r.end - 1 } else { c - 1 };
                let (v, e, ep) = (self.fv[c], self.ce[c], self.ce[p]);
                fv[c * 4..c * 4 + 4].copy_from_slice(&[v, e0 + e, f0 + f as u32, e0 + ep]);
                let inner = 2 * ne as u32;
                ce[c * 4..c * 4 + 4].copy_from_slice(&[
                    half(e, v),
                    inner + c as u32,
                    inner + p as u32,
                    half(ep, v),
                ]);
            }
        }
        let mut ev = vec![[0u32; 2]; ne * 2 + nc];
        let mut es = vec![0f32; ne * 2 + nc];
        for e in 0..ne {
            let m = e0 + e as u32;
            ev[2 * e] = [self.ev[e][0], m];
            ev[2 * e + 1] = [self.ev[e][1], m];
            es[2 * e] = child(self.es[e]);
            es[2 * e + 1] = es[2 * e];
        }
        for f in 0..nf {
            for c in self.face(f) {
                ev[2 * ne + c] = [e0 + self.ce[c], f0 + f as u32];
            }
        }
        let mut ef = vec![[NO; 2]; ev.len()];
        for (c, e) in ce.iter().enumerate() {
            let x = &mut ef[*e as usize];
            let k = usize::from(x[0] != NO);
            x[k] = (c / 4) as u32;
        }
        let mut corner = self.corner.clone();
        corner.resize(nv + ne + nf, false);
        Lvl {
            depth: self.depth + 1,
            stride: s,
            data,
            off: vec![],
            fv,
            ce,
            ev,
            ef,
            es,
            corner,
        }
    }

    /// Every vertex on the limit surface; `normals` also asks for the corner normals.
    fn limit(&self, normals: bool) -> Limit {
        let (nv, nc, s) = (self.nv(), self.fv.len(), self.stride);
        let mut start = vec![0u32; nv + 1];
        for v in &self.fv {
            start[*v as usize + 1] += 1;
        }
        for v in 0..nv {
            start[v + 1] += start[v];
        }
        let mut at = start.clone();
        let mut list = vec![0u32; nc];
        for (c, v) in self.fv.iter().enumerate() {
            list[at[*v as usize] as usize] = c as u32;
            at[*v as usize] += 1;
        }
        let mut data = vec![0f32; nv * s];
        // results in the order of `list`, put back per corner below
        const B: usize = 2048;
        let parts: Vec<Vec<(V3, u8)>> = data
            .par_chunks_mut(s * B)
            .enumerate()
            .map(|(b, out)| {
                let mut o = vec![];
                let mut r = Ring::default();
                for (i, out) in out.chunks_mut(s).enumerate() {
                    let v = b * B + i;
                    let cs = &list[start[v] as usize..start[v + 1] as usize];
                    r.around(self, v as u32, cs, out, normals.then_some(&mut o));
                }
                o
            })
            .collect();
        let (mut n, mut sector) = (vec![], vec![]);
        if normals {
            n = vec![[0f32; 3]; nc];
            sector = vec![0u8; nc];
            for (c, x) in list.iter().zip(parts.into_iter().flatten()) {
                n[*c as usize] = x.0;
                sector[*c as usize] = x.1;
            }
        }
        Limit {
            data,
            normals: n,
            sector,
        }
    }
}

/// The quads around one vertex, in order: spokes `e`, opposite corners `f`, spoke sharpness.
#[derive(Default)]
struct Ring {
    cs: Vec<u32>,
    closed: bool,
    e: Vec<f32>,
    f: Vec<f32>,
    sh: Vec<f32>,
    v: Vec<f32>,
    tmp: [Vec<f32>; 2],
    fan: Vec<u32>,
}

impl Ring {
    /// Limit of vertex `v` into `out`; per corner (in the order of `cs`) its normal and sector.
    fn around(
        &mut self,
        l: &Lvl,
        v: u32,
        cs: &[u32],
        out: &mut [f32],
        mut normals: Option<&mut Vec<(V3, u8)>>,
    ) {
        out.copy_from_slice(l.row(v));
        let base = normals.as_ref().map_or(0, |n| n.len());
        if let Some(n) = normals.as_deref_mut() {
            n.resize(base + cs.len(), ([0.0, 0.0, 1.0], 0));
        }
        let mut left: Vec<u32> = cs.to_vec();
        let at = |c: u32, k: u32| l.fv[(c & !3 | (c + k) & 3) as usize];
        let edge = |c: u32, k: u32| l.ce[(c & !3 | (c + k) & 3) as usize];
        let mut fans = 0;
        let mut sector = 0u8;
        while !left.is_empty() {
            // the first corner of an open fan has no face before its spoke
            let first = left
                .iter()
                .position(|c| !left.iter().any(|d| at(*d, 3) == at(*c, 1)));
            self.closed = first.is_none();
            let mut c = left.swap_remove(first.unwrap_or(0));
            self.cs.clear();
            self.cs.push(c);
            while let Some(i) = left.iter().position(|d| at(*d, 1) == at(c, 3)) {
                c = left.swap_remove(i);
                self.cs.push(c);
            }
            fans += 1;
            self.e.clear();
            self.f.clear();
            self.sh.clear();
            self.fan.clear();
            for c in &self.cs {
                self.e.extend_from_slice(l.row(at(*c, 1)));
                self.f.extend_from_slice(l.row(at(*c, 2)));
                self.sh.push(l.es[edge(*c, 0) as usize]);
            }
            if !self.closed {
                self.e.extend_from_slice(l.row(at(c, 3)));
                self.sh.push(l.es[edge(c, 3) as usize]);
            }
            self.v.clear();
            self.v.extend_from_slice(l.row(v));
            let fixed = l.corner[v as usize] || fans > 1 || !left.is_empty();
            self.settle(fixed, QUALITY.saturating_sub(l.depth));
            if !fixed {
                self.limit(out);
            }
            if let Some(n) = normals.as_deref_mut() {
                sector = self.normals(fixed, sector);
                for (k, c) in self.cs.iter().enumerate() {
                    let i = cs.iter().position(|x| x == c).expect("own corner");
                    let q = &self.tmp[0][k * 3..];
                    n[base + i] = ([q[0], q[1], q[2]], self.fan[k] as u8);
                }
            }
        }
    }

    fn sharp(&self) -> Sharp {
        let mut s = Sharp::default();
        for (i, x) in self.sh.iter().enumerate() {
            s.add(*x, i as u32);
        }
        s
    }

    /// Refine the ring alone, at most `steps` times, until no edge is partly sharp and no crease
    /// ends here (the next ring depends on nothing else).
    fn settle(&mut self, fixed: bool, steps: u32) {
        let s = self.v.len();
        let dart = self.sh.iter().filter(|x| **x >= INF).count() == 1;
        for _ in 0..steps {
            if !dart && !self.tip() && !self.sh.iter().any(|x| *x > 0.0 && *x < INF) {
                break;
            }
            let (n, k) = (self.sh.len(), self.cs.len());
            let sh = self.sharp();
            let [ne, nf] = &mut self.tmp;
            nf.clear();
            nf.resize(k * s, 0.0);
            for i in 0..k {
                let o = &mut nf[i * s..][..s];
                acc(o, &self.v, 0.25);
                acc(o, &self.e[i * s..][..s], 0.25);
                acc(o, &self.f[i * s..][..s], 0.25);
                acc(o, &self.e[(i + 1) % n * s..][..s], 0.25);
            }
            ne.clear();
            ne.resize(n * s, 0.0);
            for i in 0..n {
                let o = &mut ne[i * s..][..s];
                let w = self.sh[i].min(1.0);
                let m = 0.25 * (1.0 - w) + 0.5 * w;
                acc(o, &self.v, m);
                acc(o, &self.e[i * s..][..s], m);
                if w < 1.0 {
                    acc(o, &nf[(i + k - 1) % k * s..][..s], 0.25 * (1.0 - w));
                    acc(o, &nf[i % k * s..][..s], 0.25 * (1.0 - w));
                }
            }
            if !fixed {
                let old = self.v.clone();
                self.v.fill(0.0);
                let nn = n as f32;
                for (j, (w, r)) in sh.rules().into_iter().enumerate() {
                    match r {
                        _ if w == 0.0 => {}
                        0 => {
                            acc(&mut self.v, &old, w * (nn - 2.0) / nn);
                            for x in self.e.chunks(s).chain(nf.chunks(s)) {
                                acc(&mut self.v, x, w / (nn * nn));
                            }
                        }
                        1 => {
                            let e = if j == 0 && sh.np == 2 { sh.pe } else { sh.ce };
                            acc(&mut self.v, &old, w * 0.75);
                            acc(&mut self.v, &self.e[e[0] as usize * s..][..s], w * 0.125);
                            acc(&mut self.v, &self.e[e[1] as usize * s..][..s], w * 0.125);
                        }
                        _ => acc(&mut self.v, &old, w),
                    }
                }
            }
            std::mem::swap(&mut self.e, ne);
            std::mem::swap(&mut self.f, nf);
            for x in &mut self.sh {
                *x = child(*x);
            }
        }
        // what is left by now counts as smooth, as in Blender
        for x in &mut self.sh {
            if *x < INF {
                *x = 0.0;
            }
        }
    }

    /// An outline vertex with one face.
    fn tip(&self) -> bool {
        !self.closed && self.cs.len() == 1
    }

    fn limit(&self, out: &mut [f32]) {
        let s = self.v.len();
        let sh = self.sharp();
        if self.tip() {
            // Blender takes this one as it is after QUALITY levels
            out.copy_from_slice(&self.v);
            return;
        }
        out.fill(0.0);
        match sh.np {
            0 | 1 => {
                let n = self.sh.len() as f32;
                let d = 1.0 / (n * (n + 5.0));
                acc(out, &self.v, n * n * d);
                for x in self.e.chunks(s) {
                    acc(out, x, 4.0 * d);
                }
                for x in self.f.chunks(s) {
                    acc(out, x, d);
                }
            }
            2 => {
                acc(out, &self.v, 4.0 / 6.0);
                acc(out, &self.e[sh.pe[0] as usize * s..][..s], 1.0 / 6.0);
                acc(out, &self.e[sh.pe[1] as usize * s..][..s], 1.0 / 6.0);
            }
            _ => out.copy_from_slice(&self.v),
        }
    }

    /// Normals per face of the fan into `tmp[0]`, sector numbers into `fan`; the next free number.
    fn normals(&mut self, fixed: bool, mut sector: u8) -> u8 {
        use std::f64::consts::PI;
        let s = self.v.len();
        let (n, k) = (self.sh.len(), self.cs.len());
        let p3 = |a: &[f32], i: usize| [a[i * s] as f64, a[i * s + 1] as f64, a[i * s + 2] as f64];
        let (v, e, f) = (
            p3(&self.v, 0),
            |i: usize| p3(&self.e, i % n),
            |i: usize| p3(&self.f, i % k),
        );
        let add = |o: &mut [f64; 3], x: [f64; 3], w: f64| {
            for j in 0..3 {
                o[j] += x[j] * w;
            }
        };
        let crs = |a: [f64; 3], b: [f64; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let unit = |a: [f64; 3]| {
            let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            (l > 1e-30).then(|| a.map(|x| (x / l) as f32))
        };
        // average of the corner normals, for corners and folds the formulas do not cover
        let mean = |a: usize, m: usize| {
            let mut o = [0f64; 3];
            for i in a..a + m {
                let (mut x, mut y) = (e(i), e(i + 1));
                for j in 0..3 {
                    x[j] -= v[j];
                    y[j] -= v[j];
                }
                let c = crs(x, y);
                let l = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt().max(1e-300);
                let d = x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
                add(&mut o, c, l.atan2(d) / l);
            }
            unit(o)
        };
        self.tmp[0].clear();
        self.tmp[0].resize(k * 3, 0.0);
        self.fan.resize(k, 0);
        let sharp: Vec<usize> = (0..n).filter(|i| self.sh[*i] >= INF).collect();
        let mut put = |a: usize, m: usize, nn: Option<V3>, sec: u8| {
            let nn = nn.unwrap_or([0.0, 0.0, 1.0]);
            for i in a..a + m {
                self.tmp[0][i % k * 3..][..3].copy_from_slice(&nn);
                self.fan[i % k] = u32::from(sec);
            }
        };
        if self.closed && sharp.len() < 2 {
            let mut t = [[0f64; 3]; 2];
            let (n, th) = (n as f64, 2.0 * PI / n as f64);
            let a = 1.0 + th.cos() + (PI / n).cos() * (2.0 * (9.0 + th.cos())).sqrt();
            for i in 0..k {
                let (x, y) = (th * i as f64, th * (i + 1) as f64);
                add(&mut t[0], e(i), a * x.cos());
                add(&mut t[1], e(i), a * x.sin());
                add(&mut t[0], f(i), x.cos() + y.cos());
                add(&mut t[1], f(i), x.sin() + y.sin());
            }
            let nn = if fixed { None } else { unit(crs(t[0], t[1])) };
            put(0, k, nn.or_else(|| mean(0, k)), sector);
            return sector.wrapping_add(1);
        }
        let crease = sharp.len() == 2 && !fixed;
        for (j, &a) in sharp.iter().enumerate() {
            let b = match sharp.get(j + 1) {
                Some(b) => *b,
                None if self.closed => sharp[0] + n,
                None => break,
            };
            let m = b - a;
            let mut nn = None;
            if crease && m > 1 {
                // OpenSubdiv's crease tangents: along the edge, and across the sector
                let th = PI / m as f64;
                let (co, si) = (th.cos(), th.sin());
                let d = 1.0 / (m as f64 * (3.0 + co));
                let r = (co + 1.0) / si;
                let (mut along, mut over) = (e(a), [0f64; 3]);
                add(&mut along, e(b), -1.0);
                add(&mut over, v, 4.0 * r * (co - 1.0) * d);
                add(&mut over, e(a), -r * (1.0 + 2.0 * co) * d);
                add(&mut over, e(b), -r * (1.0 + 2.0 * co) * d);
                for i in 1..m {
                    add(&mut over, e(a + i), 4.0 * (th * i as f64).sin() * d);
                }
                for i in 0..m {
                    let w = (th * i as f64).sin() + (th * (i + 1) as f64).sin();
                    add(&mut over, f(a + i), w * d);
                }
                nn = unit(crs(along, over));
            }
            put(a, m, nn.or_else(|| mean(a, m)), sector);
            sector = sector.wrapping_add(1);
        }
        sector
    }
}

// ---------------------------------------------------------------- mesh data in and out

/// What `subsurf=` and `crease=` say.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Opts {
    pub levels: u32,
    /// Edges folded more than this many degrees are creased (180 = none).
    pub angle: f32,
    /// How much (Blender's edge crease, 0 to 1).
    pub crease: f32,
}

impl From<&kiln_ir::Subsurf> for Opts {
    fn from(s: &kiln_ir::Subsurf) -> Opts {
        Opts {
            levels: s.levels.into(),
            angle: s.angle,
            crease: s.crease,
        }
    }
}

/// Corner attributes in one row: UV sets, then colours.
struct Loops {
    stride: usize,
    uvs: usize,
    color: bool,
}

/// Vertex numbers with equal places joined (`eps` apart), `extra` numbers compared exactly.
fn weld(pos: &[V3], extra: &dyn Fn(usize) -> u64, eps: f32) -> (Vec<u32>, usize) {
    let mut cells: HashMap<[i64; 3], Vec<u32>> = HashMap::with_capacity(pos.len());
    let mut id = Vec::with_capacity(pos.len());
    let mut n = 0;
    let q = 1.0 / (f64::from(eps) * 4.0);
    let mut rep: Vec<u32> = vec![];
    for (i, p) in pos.iter().enumerate() {
        let g = p.map(|x| f64::from(x) * q);
        let c = g.map(|x| x.floor() as i64);
        let near = |k: usize| {
            let f = g[k] - c[k] as f64;
            if f < 0.25 {
                -1
            } else if f > 0.75 {
                1
            } else {
                0
            }
        };
        let d = [near(0), near(1), near(2)];
        let mut found = None;
        'cell: for m in 0..8 {
            let mut k = c;
            for a in 0..3 {
                if m >> a & 1 == 1 {
                    if d[a] == 0 {
                        continue 'cell;
                    }
                    k[a] += d[a];
                }
            }
            for &r in cells.get(&k).into_iter().flatten() {
                let o = pos[rep[r as usize] as usize];
                if (0..3).all(|a| (o[a] - p[a]).abs() <= eps)
                    && extra(rep[r as usize] as usize) == extra(i)
                {
                    found = Some(r);
                    break 'cell;
                }
            }
        }
        id.push(found.unwrap_or_else(|| {
            cells.entry(c).or_default().push(n);
            rep.push(i as u32);
            n += 1;
            n - 1
        }));
    }
    (id, n as usize)
}

/// Numbers for the places of `pos`, equal ones joined; how many there are.
pub(crate) fn weld_places(pos: &[V3]) -> (Vec<u32>, usize) {
    let (lo, hi) = pos
        .iter()
        .fold(([f32::MAX; 3], [f32::MIN; 3]), |(l, h), p| {
            (
                [0, 1, 2].map(|k| l[k].min(p[k])),
                [0, 1, 2].map(|k| h[k].max(p[k])),
            )
        });
    let size = (0..3).map(|k| hi[k] - lo[k]).fold(1e-20f32, f32::max);
    weld(pos, &|_| 0, size * 2e-6)
}

pub(crate) fn bits(h: &mut u64, x: u64) {
    *h = (*h ^ x).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    *h ^= *h >> 29;
}

/// The polygons of a triangle list: `tris` triangles each, a fan from the first corner. Where the
/// source did not say, two triangles in a row that share an edge and lie nearly flat are a quad.
fn polygons(p: &PrimData, id: &[u32], pos: &[V3]) -> Vec<Vec<u32>> {
    let idx: Vec<u32> = if p.indices.is_empty() {
        (0..p.positions.len() as u32).collect()
    } else {
        p.indices.clone()
    };
    let t = idx.as_chunks::<3>().0;
    let mut o: Vec<Vec<u32>> = vec![];
    if p.faces.iter().map(|x| *x as usize).sum::<usize>() == t.len() && !t.is_empty() {
        let mut i = 0;
        for &k in &p.faces {
            let mut f = vec![t[i][0], t[i][1]];
            f.extend(t[i..i + k as usize].iter().map(|x| x[2]));
            i += k as usize;
            o.push(f);
        }
        return o;
    }
    let nor = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| pos[i as usize]);
        crate::geom::norm(cross(sub(b, a), sub(c, a)))
    };
    let mut i = 0;
    while i < t.len() {
        if let Some(b) = t.get(i + 1) {
            if let Some(q) = quad(&t[i], b, id, pos) {
                if dot(nor(&t[i]), nor(b)) > 0.8 {
                    o.push(q.to_vec());
                    i += 2;
                    continue;
                }
            }
        }
        o.push(t[i].to_vec());
        i += 1;
    }
    o
}

/// Two triangles with one shared edge as a convex quad.
fn quad(a: &[u32; 3], b: &[u32; 3], id: &[u32], pos: &[V3]) -> Option<[u32; 4]> {
    let w = |i: u32| id[i as usize];
    for i in 0..3 {
        for j in 0..3 {
            let (p, q) = (a[i], a[(i + 1) % 3]);
            // the same vertices, not only the same places: a seam or a hard edge is no diagonal
            if p != b[(j + 1) % 3] || q != b[j] {
                continue;
            }
            let (r, s) = (a[(i + 2) % 3], b[(j + 2) % 3]);
            if w(r) == w(s) {
                return None;
            }
            let o = [p, s, q, r];
            let x = o.map(|k| pos[k as usize]);
            let n = cross(sub(x[2], x[0]), sub(x[3], x[1]));
            let ok = (0..4).all(|k| {
                let e = sub(x[(k + 1) % 4], x[k]);
                let g = sub(x[(k + 2) % 4], x[(k + 1) % 4]);
                let c = dot(cross(e, g), n);
                c > 0.02 * crate::geom::len(e) * crate::geom::len(g) * crate::geom::len(n)
            });
            return ok.then_some(o);
        }
    }
    None
}

/// Subdivide mesh data (triangles; quads are recovered). UVs, colours, morph targets and skin
/// weights follow. Returns the levels used (fewer than asked when the result would pass
/// [`MAX_QUADS`]).
pub fn mesh(d: &MeshData, o: Opts) -> (MeshData, u32) {
    let tri: Vec<&PrimData> = d
        .prims
        .iter()
        .filter(|p| p.mode == 4 && !p.positions.is_empty())
        .collect();
    let pos: Vec<V3> = tri
        .iter()
        .flat_map(|p| p.positions.iter().copied())
        .collect();
    if pos.is_empty() || o.levels == 0 {
        return (d.clone(), 0);
    }
    let (lo, hi) = pos
        .iter()
        .fold(([f32::MAX; 3], [f32::MIN; 3]), |(l, h), p| {
            (
                [0, 1, 2].map(|k| l[k].min(p[k])),
                [0, 1, 2].map(|k| h[k].max(p[k])),
            )
        });
    let size = (0..3)
        .map(|k| hi[k] - lo[k])
        .fold(0f32, f32::max)
        .max(1e-20);
    let base: Vec<usize> = tri
        .iter()
        .scan(0, |n, p| {
            let b = *n;
            *n += p.positions.len();
            Some(b)
        })
        .collect();
    let of = |i: usize| {
        let p = base.partition_point(|b| *b <= i) - 1;
        (tri[p], i - base[p])
    };
    // smooth numbers per vertex: position, morph targets, skin weights (one column per joint)
    let targets = tri.iter().map(|p| p.targets.len()).max().unwrap_or(0);
    let mut joints: Vec<u16> = tri
        .iter()
        .flat_map(|p| p.joints.iter().zip(&p.weights))
        .flat_map(|(j, w)| (0..4).filter(|k| w[*k] > 0.0).map(|k| j[k]))
        .collect();
    joints.sort_unstable();
    joints.dedup();
    let morph = |i: usize, t: usize| -> V3 {
        let (p, i) = of(i);
        p.targets
            .get(t)
            .and_then(|m| m.positions.get(i))
            .copied()
            .unwrap_or_default()
    };
    let extra = |i: usize| {
        let mut h = 0;
        for t in 0..targets {
            for x in morph(i, t) {
                bits(&mut h, u64::from((x + 0.0).to_bits()));
            }
        }
        h
    };
    let (id, nv) = weld(&pos, &extra, size * 2e-6);
    let stride = 3 + targets * 3 + joints.len();
    let mut data = vec![0f32; nv * stride];
    let mut seen = vec![false; nv];
    for (i, v) in id.iter().enumerate() {
        if std::mem::replace(&mut seen[*v as usize], true) {
            continue;
        }
        let r = &mut data[*v as usize * stride..][..stride];
        r[..3].copy_from_slice(&pos[i]);
        for t in 0..targets {
            r[3 + t * 3..][..3].copy_from_slice(&morph(i, t));
        }
        let (p, k) = of(i);
        if let (Some(j), Some(w)) = (p.joints.get(k), p.weights.get(k)) {
            for (j, w) in j.iter().zip(w) {
                if let Ok(c) = joints.binary_search(j) {
                    r[3 + targets * 3 + c] += w;
                }
            }
        }
    }
    // attributes per corner
    let uvs = tri
        .iter()
        .map(|p| match (p.uv0.is_empty(), p.uv1.is_empty()) {
            _ if !p.uv_extra.is_empty() => 2 + p.uv_extra.len(),
            (_, false) => 2,
            (false, _) => 1,
            _ => 0,
        })
        .max()
        .unwrap_or(0);
    let color = tri.iter().any(|p| !p.colors.is_empty());
    let lo = Loops {
        stride: uvs * 2 + if color { 4 } else { 0 },
        uvs,
        color,
    };
    let row = |i: usize| -> Vec<f32> {
        let (p, i) = of(i);
        let mut r = Vec::with_capacity(lo.stride);
        for u in 0..uvs {
            let set = match u {
                0 => Some(&p.uv0),
                1 => Some(&p.uv1),
                _ => p.uv_extra.get(u - 2),
            };
            r.extend(set.and_then(|s| s.get(i)).copied().unwrap_or_default());
        }
        if color {
            r.extend(p.colors.get(i).copied().unwrap_or([1.0; 4]));
        }
        r
    };
    let mut lids: HashMap<(u32, Vec<u32>), u32> = HashMap::new();
    let mut ldata: Vec<f32> = vec![];
    let mut loop_of = vec![0u32; if lo.stride > 0 { pos.len() } else { 0 }];
    for (i, l) in loop_of.iter_mut().enumerate() {
        let r = row(i);
        // a hair of rounding is no seam
        let k = r
            .iter()
            .map(|x| ((x * 1e5).round() + 0.0).to_bits())
            .collect();
        let n = lids.len() as u32;
        *l = *lids.entry((id[i], k)).or_insert_with(|| {
            ldata.extend(&r);
            n
        });
    }
    // faces
    let (mut off, mut fv, mut lv, mut fprim) = (vec![0u32], vec![], vec![], vec![]);
    for (pi, p) in tri.iter().enumerate() {
        let b = base[pi];
        let n = p.positions.len();
        for f in polygons(p, &id[b..b + n], &pos[b..b + n]) {
            let at = fv.len();
            for i in f {
                let v = id[b + i as usize];
                if fv.len() > at && fv.last() == Some(&v) {
                    continue;
                }
                fv.push(v);
                if lo.stride > 0 {
                    lv.push(loop_of[b + i as usize]);
                }
            }
            while fv.len() > at + 1 && fv.last() == Some(&fv[at]) {
                fv.pop();
                if lo.stride > 0 {
                    lv.pop();
                }
            }
            if fv.len() - at < 3 {
                fv.truncate(at);
                lv.truncate(if lo.stride > 0 { at } else { 0 });
                continue;
            }
            off.push(fv.len() as u32);
            fprim.push(pi as u32);
        }
    }
    let mut levels = o.levels;
    while levels > 1 && fv.len() * 4usize.pow(levels - 1) > MAX_QUADS {
        levels -= 1;
    }
    let mut cage = Cage {
        data,
        stride,
        sharp: vec![0.0; fv.len()],
        corner: vec![false; nv],
        off,
        fv,
    };
    crease(&mut cage, o);
    let mut l = cage.level0();
    let mut a = (lo.stride > 0).then(|| {
        // the same faces over the attribute vertices: seams are boundaries, and stay straight
        let mut c = Cage {
            data: ldata,
            stride: lo.stride,
            sharp: cage.sharp.clone(),
            corner: vec![false; lids.len()],
            off: cage.off.clone(),
            fv: lv,
        };
        for (v, a) in cage.fv.iter().zip(&c.fv) {
            c.corner[*a as usize] |= l.corner[*v as usize];
        }
        let t = c.level0();
        for (e, f) in t.ev.iter().zip(&t.ef) {
            if f[1] == NO {
                c.corner[e[0] as usize] = true;
                c.corner[e[1] as usize] = true;
            }
        }
        c.level0()
    });
    for k in 0..levels {
        if k == 0 {
            let mut n = Vec::with_capacity(l.fv.len());
            for (f, p) in fprim.iter().enumerate() {
                n.extend(l.face(f).map(|_| *p));
            }
            fprim = n;
        }
        l = l.next();
        a = a.map(|a| a.next());
    }
    let lim = l.limit(true);
    let la = a.as_ref().map(|a| a.limit(false));
    // out: a vertex per (place, attributes, side of a crease), per primitive
    let per = 4usize.pow(levels - 1);
    let prims = (0..tri.len())
        .into_par_iter()
        .map(|pi| {
            // the faces of one primitive are in one run
            let from = fprim.partition_point(|p| (*p as usize) < pi) * per;
            let to = fprim.partition_point(|p| (*p as usize) <= pi) * per;
            let at = |v: u32| &lim.data[v as usize * stride..][..stride];
            let mut p = PrimData::default();
            let mut first = vec![NO; l.nv()];
            let mut chain: Vec<(u32, u32, u8)> = vec![]; // next, attribute vertex, sector
            let mut src: Vec<u32> = vec![];
            p.indices.reserve((to - from) * 6);
            for q in from..to {
                let mut c4 = [0u32; 4];
                for (k, o) in c4.iter_mut().enumerate() {
                    let c = q * 4 + k;
                    let v = l.fv[c];
                    let key = (a.as_ref().map_or(0, |a| a.fv[c]), lim.sector[c]);
                    let mut i = first[v as usize];
                    while i != NO && (chain[i as usize].1, chain[i as usize].2) != key {
                        i = chain[i as usize].0;
                    }
                    if i == NO {
                        i = chain.len() as u32;
                        chain.push((first[v as usize], key.0, key.1));
                        first[v as usize] = i;
                        src.push(v);
                        p.normals.push(lim.normals[c]);
                    }
                    *o = i;
                }
                // split along the shorter diagonal
                let x = c4.map(|i| {
                    let r = at(src[i as usize]);
                    [r[0], r[1], r[2]]
                });
                let d = |a: V3, b: V3| dot(sub(a, b), sub(a, b));
                let [a, b, c, e] = c4;
                p.indices.extend(if d(x[1], x[3]) < d(x[0], x[2]) * 0.999 {
                    [b, c, e, b, e, a]
                } else {
                    [a, b, c, a, c, e]
                });
            }
            p.faces = vec![2; to - from];
            p.positions = src
                .iter()
                .map(|v| [at(*v)[0], at(*v)[1], at(*v)[2]])
                .collect();
            p.targets = (0..tri[pi].targets.len())
                .map(|t| MorphData {
                    positions: src
                        .iter()
                        .map(|v| {
                            let r = &at(*v)[3 + t * 3..];
                            [r[0], r[1], r[2]]
                        })
                        .collect(),
                    ..Default::default()
                })
                .collect();
            if !tri[pi].joints.is_empty() {
                for v in &src {
                    let w = &at(*v)[3 + targets * 3..];
                    let mut k: Vec<usize> = (0..w.len()).filter(|i| w[*i] > 1e-6).collect();
                    k.sort_by(|a, b| w[*b].total_cmp(&w[*a]).then(a.cmp(b)));
                    k.truncate(4);
                    let sum: f32 = k.iter().map(|i| w[*i]).sum::<f32>().max(1e-20);
                    let (mut j4, mut w4) = ([0u16; 4], [0f32; 4]);
                    for (n, i) in k.iter().enumerate() {
                        (j4[n], w4[n]) = (joints[*i], w[*i] / sum);
                    }
                    p.joints.push(j4);
                    p.weights.push(w4);
                }
            }
            if let Some(la) = &la {
                let r = |i: usize| &la.data[chain[i].1 as usize * lo.stride..][..lo.stride];
                let set = |u: usize| -> Vec<[f32; 2]> {
                    (0..src.len())
                        .map(|i| [r(i)[u * 2], r(i)[u * 2 + 1]])
                        .collect()
                };
                let t = tri[pi];
                if !t.uv0.is_empty() {
                    p.uv0 = set(0);
                }
                if !t.uv1.is_empty() {
                    p.uv1 = set(1);
                }
                p.uv_extra = (0..t.uv_extra.len()).map(|u| set(u + 2)).collect();
                if lo.color && !t.colors.is_empty() {
                    p.colors = (0..src.len())
                        .map(|i| {
                            let c = &r(i)[lo.uvs * 2..];
                            [c[0], c[1], c[2], c[3]]
                        })
                        .collect();
                }
            }
            p
        })
        .collect::<Vec<_>>();
    // primitives this does not touch (lines, points) keep their slots
    let mut it = prims.into_iter();
    let prims = d
        .prims
        .iter()
        .map(|p| {
            if p.mode == 4 && !p.positions.is_empty() {
                it.next().expect("one per triangle primitive")
            } else {
                p.clone()
            }
        })
        .collect();
    (MeshData { prims }, levels)
}

/// Crease the edges folded more than the angle, and keep outline corners that turn more than it.
fn crease(c: &mut Cage, o: Opts) {
    let s = sharpness(o.crease.clamp(0.0, 1.0));
    if o.angle >= 180.0 || s <= 0.0 {
        return;
    }
    let l = c.level0();
    let limit = o.angle.to_radians().cos();
    let p = |v: u32| {
        let r = &c.data[v as usize * c.stride..];
        [r[0], r[1], r[2]]
    };
    // Newell: right for polygons that are not flat too
    let n: Vec<V3> = (0..l.faces())
        .map(|f| {
            let r = l.face(f);
            let o = p(c.fv[r.start]);
            let mut n = [0f32; 3];
            for k in r.start + 1..r.end - 1 {
                let x = cross(sub(p(c.fv[k]), o), sub(p(c.fv[k + 1]), o));
                n = crate::geom::add(n, x);
            }
            crate::geom::norm(n)
        })
        .collect();
    let mut rim: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut es = vec![0f32; l.ev.len()];
    for (e, [f, g]) in l.ef.iter().enumerate() {
        if *g == NO {
            let [a, b] = l.ev[e];
            rim.entry(a).or_default().push(b);
            rim.entry(b).or_default().push(a);
        } else if dot(n[*f as usize], n[*g as usize]) < limit {
            es[e] = s;
        }
    }
    let keep: Vec<u32> = rim
        .iter()
        .filter(|(v, to)| {
            let u = |a, b| crate::geom::norm(sub(p(b), p(a)));
            s >= INF && to.len() == 2 && dot(u(to[0], **v), u(**v, to[1])) < limit
        })
        .map(|(v, _)| *v)
        .collect();
    for (k, e) in l.ce.iter().enumerate() {
        c.sharp[k] = es[*e as usize];
    }
    for v in keep {
        c.corner[v as usize] = true;
    }
}

/// [`mesh`] with the last results kept: a scene is lowered many times between edits.
pub fn cached(d: &MeshData, o: Opts) -> (Arc<MeshData>, u32) {
    let mut h = u64::from(o.levels);
    bits(&mut h, u64::from(o.angle.to_bits()));
    bits(&mut h, u64::from(o.crease.to_bits()));
    kept(hash(d, h), || mesh(d, o))
}

/// Number of a mesh's contents.
pub(crate) fn hash(d: &MeshData, seed: u64) -> u64 {
    let mut h = seed;
    let mut run = |x: &[f32]| {
        bits(&mut h, x.len() as u64);
        for c in x.chunks(2) {
            let b = c.get(1).map_or(0, |y| u64::from(y.to_bits()));
            bits(&mut h, u64::from(c[0].to_bits()) | b << 32);
        }
    };
    for p in &d.prims {
        run(p.positions.as_flattened());
        run(p.normals.as_flattened());
        run(p.uv0.as_flattened());
        run(p.uv1.as_flattened());
        run(p.colors.as_flattened());
        run(p.weights.as_flattened());
        for u in &p.uv_extra {
            run(u.as_flattened());
        }
        for t in &p.targets {
            run(t.positions.as_flattened());
        }
    }
    for p in &d.prims {
        bits(&mut h, u64::from(p.mode));
        for i in p.indices.iter().chain(&p.faces) {
            bits(&mut h, u64::from(*i));
        }
        for j in p.joints.as_flattened() {
            bits(&mut h, u64::from(*j));
        }
    }
    h
}

/// The result for `key`, made once and kept while the last results fit in half a gigabyte.
pub(crate) fn kept(key: u64, make: impl FnOnce() -> (MeshData, u32)) -> (Arc<MeshData>, u32) {
    type Item = (u64, Arc<MeshData>, u32, usize);
    static KEPT: Mutex<Vec<Item>> = Mutex::new(vec![]);
    const BYTES: usize = 512 << 20;
    let lock = || KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = lock().iter().find(|i| i.0 == key) {
        return (i.1.clone(), i.2);
    }
    let (m, n) = make();
    let m = Arc::new(m);
    let size = m
        .prims
        .iter()
        .map(|p| p.positions.len() * (32 + p.targets.len() * 12) + p.indices.len() * 4)
        .sum();
    let mut k = lock();
    k.push((key, m.clone(), n, size));
    while k.len() > 1 && k.iter().map(|i| i.3).sum::<usize>() > BYTES {
        k.remove(0);
    }
    (m, n)
}

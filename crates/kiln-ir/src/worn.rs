//! Clothes that were simulated on a moving body ([`Worn`]): a coarse mesh at every frame, and where each point of the drawn
//! one is held on it. `kiln-phys` makes it, whoever poses the scene for a frame ([`Worn::at`]) draws it.
//!
//! ```
//! use kiln_ir::worn::*;
//! let tri = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
//! let up = tri.map(|p: V| [p[0], p[1], p[2] + 2.0]);
//! // a button 1 cm above the middle of the triangle
//! let f = Faces { v: &tri, f: &[[0, 1, 2]], n: &normals(&tri, &[[0, 1, 2]]) };
//! let held = vec![f.hold(0, [1. / 3.; 3], [1. / 3., 1. / 3., 0.01], [0., 0., 1.])];
//! let w = Worn { start: 1, frames: vec![tri.to_vec(), up.to_vec()], tris: vec![[0, 1, 2]], held };
//! let (p, n) = w.at(1.5)[0];
//! assert!((p[2] - 1.01).abs() < 1e-5 && n[2] > 0.999);
//! ```
pub type V = [f32; 3];

/// Where a point of the drawn mesh is held: a face of the simulated one, a place on it (the weights of its corners), and the
/// way from there and the normal, both in the axes of that place.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    pub f: u32,
    pub w: V,
    pub off: V,
    pub n: V,
}

/// A mesh at one moment, with the normals of its points.
#[derive(Clone, Copy)]
pub struct Faces<'a> {
    pub v: &'a [V],
    pub f: &'a [[u32; 3]],
    pub n: &'a [V],
}

/// The simulated points of one piece, frame by frame, and what is drawn over them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Worn {
    /// Frame of the first entry of `frames`.
    pub start: i32,
    /// In the axes of the object.
    pub frames: Vec<Vec<V>>,
    pub tris: Vec<[u32; 3]>,
    /// All points of the drawn mesh, one primitive after the other.
    pub held: Vec<Held>,
}

fn on(a: V, b: V, k: f32) -> V {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(a: V) -> V {
    let k = 1.0 / dot(a, a).sqrt().max(1e-12);
    a.map(|x| x * k)
}

/// The normal of each point: of the faces around it, large ones count more.
pub fn normals(v: &[V], f: &[[u32; 3]]) -> Vec<V> {
    let mut n = vec![[0.0; 3]; v.len()];
    for t in f {
        let [a, b, c] = t.map(|i| v[i as usize]);
        let d = cross(on(b, a, -1.0), on(c, a, -1.0));
        t.iter().for_each(|i| n[*i as usize] = on(n[*i as usize], d, 1.0));
    }
    n.into_iter().map(unit).collect()
}

impl Faces<'_> {
    /// A place on face `f` and its axes: along the first edge of the face, across it, outwards.
    pub fn axes(&self, f: u32, w: V) -> (V, [V; 3]) {
        let t = self.f[f as usize].map(|i| i as usize);
        let sum = |v: &[V]| (0..3).fold([0.0; 3], |a, k| on(a, v[t[k]], w[k]));
        let (p, n) = (sum(self.v), unit(sum(self.n)));
        let e = on(self.v[t[1]], self.v[t[0]], -1.0);
        let a = unit(on(e, n, -dot(e, n)));
        (p, [a, cross(n, a), n])
    }

    /// Holds the point `p` with the normal `n` at the place `w` of face `f`.
    pub fn hold(&self, f: u32, w: V, p: V, n: V) -> Held {
        let (q, a) = self.axes(f, w);
        let d = on(p, q, -1.0);
        Held { f, w, off: a.map(|a| dot(a, d)), n: a.map(|a| dot(a, n)) }
    }

    /// Where a point is that was held on another moment of the mesh, and its normal.
    pub fn show(&self, h: &Held) -> (V, V) {
        let (p, a) = self.axes(h.f, h.w);
        let sum = |p: V, d: V| (0..3).fold(p, |p, k| on(p, a[k], d[k]));
        (sum(p, h.off), unit(sum([0.0; 3], h.n)))
    }
}

impl Worn {
    /// Every drawn point at `frame`, with its normal; between two frames on the straight way, before the first and after the
    /// last one as there.
    pub fn at(&self, frame: f32) -> Vec<(V, V)> {
        let Some(last) = self.frames.len().checked_sub(1) else { return vec![] };
        let f = (frame - self.start as f32).clamp(0.0, last as f32);
        let (a, t) = (f as usize, f - f.floor());
        let v: Vec<V> = match self.frames.get(a + 1).filter(|_| t > 0.0) {
            Some(b) => self.frames[a].iter().zip(b).map(|(a, b)| on(*a, on(*b, *a, -1.0), t)).collect(),
            None => self.frames[a].clone(),
        };
        let n = normals(&v, &self.tris);
        let now = Faces { v: &v, f: &self.tris, n: &n };
        self.held.iter().map(|h| now.show(h)).collect()
    }
}

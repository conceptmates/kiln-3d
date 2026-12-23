// SPDX-FileCopyrightText: 2011-2026 Blender Authors
// SPDX-License-Identifier: GPL-2.0-or-later
//
// Parts ported from Blender 5.3.1: source/blender/blenlib/intern/math_rotation.cc (`eul_to_mat3`,
// `mat3_normalized_to_eul`), math_geom.cc (`is_quad_flip_v3_first_third_fast`) and
// source/blender/blenkernel/intern/mesh_normals.cc, mesh_tessellate.cc (vertex normals, corner tris),
// BLI_math_base.hh (`safe_acos_approx`) and math_vector.cc (`angle_normalized_v3v3`).
//! Geometry sets: mesh, point cloud, poly curves and instances, with per-element attributes.
//! `f32` throughout, like Blender, so hashes of positions match.
use std::collections::BTreeMap;
use std::sync::Arc;

pub type V3 = [f32; 3];
/// Column-major 4x4 (`m[col][row]`), Blender's `float4x4` layout.
pub type M4 = [[f32; 4]; 4];

pub const IDENT: M4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

#[inline]
pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
pub fn mul(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
#[inline]
pub fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}
#[inline]
pub fn norm(a: V3) -> V3 {
    let l = len(a);
    if l > 1e-35 {
        mul(a, 1.0 / l)
    } else {
        [0.0; 3]
    }
}

/// `m * p` (point).
pub fn xform(m: &M4, p: V3) -> V3 {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

/// `m * d` (direction, no translation).
pub fn xdir(m: &M4, d: V3) -> V3 {
    [
        m[0][0] * d[0] + m[1][0] * d[1] + m[2][0] * d[2],
        m[0][1] * d[0] + m[1][1] * d[1] + m[2][1] * d[2],
        m[0][2] * d[0] + m[1][2] * d[1] + m[2][2] * d[2],
    ]
}

/// `a * b`.
pub fn mmul(a: &M4, b: &M4) -> M4 {
    let mut r = [[0.0f32; 4]; 4];
    for (c, rc) in r.iter_mut().enumerate() {
        for (row, v) in rc.iter_mut().enumerate() {
            *v = (0..4).map(|k| a[k][row] * b[c][k]).sum();
        }
    }
    r
}

/// Rotation matrix (3x3, column-major) from Blender XYZ euler (`eul_to_mat3`).
pub fn euler_m3(e: V3) -> [[f32; 3]; 3] {
    let (ci, cj, ch) = (e[0].cos(), e[1].cos(), e[2].cos());
    let (si, sj, sh) = (e[0].sin(), e[1].sin(), e[2].sin());
    let (cc, cs, sc, ss) = (ci * ch, ci * sh, si * ch, si * sh);
    [
        [cj * ch, cj * sh, -sj],
        [sj * sc - cs, sj * ss + cc, cj * si],
        [sj * cc + ss, sj * cs - sc, cj * ci],
    ]
}

/// Rotation matrix from a unit quaternion `[w, x, y, z]`.
pub fn quat_m3(q: [f32; 4]) -> [[f32; 3]; 3] {
    let (w, x, y, z) = (q[0] as f64, q[1] as f64, q[2] as f64, q[3] as f64);
    let m = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + w * z),
            2.0 * (x * z - w * y),
        ],
        [
            2.0 * (x * y - w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + w * x),
        ],
        [
            2.0 * (x * z + w * y),
            2.0 * (y * z - w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    m.map(|c| c.map(|v| v as f32))
}

/// XYZ euler of a rotation matrix (`mat3_normalized_to_eul`, the closer of Blender's two).
pub fn m3_euler(m: &[[f32; 3]; 3]) -> V3 {
    let cy = (m[0][0] * m[0][0] + m[0][1] * m[0][1]).sqrt();
    if cy > 16.0 * f32::EPSILON {
        let e1 = [
            m[1][2].atan2(m[2][2]),
            (-m[0][2]).atan2(cy),
            m[0][1].atan2(m[0][0]),
        ];
        let e2 = [
            (-m[1][2]).atan2(-m[2][2]),
            (-m[0][2]).atan2(-cy),
            (-m[0][1]).atan2(-m[0][0]),
        ];
        let s1: f32 = e1.iter().map(|v| v.abs()).sum();
        let s2: f32 = e2.iter().map(|v| v.abs()).sum();
        if s1 > s2 {
            e2
        } else {
            e1
        }
    } else {
        [(-m[2][1]).atan2(m[1][1]), (-m[0][2]).atan2(cy), 0.0]
    }
}

/// `from_loc_rot_scale`.
pub fn loc_rot_scale(loc: V3, rot: &[[f32; 3]; 3], scale: V3) -> M4 {
    let mut m = IDENT;
    for c in 0..3 {
        for r in 0..3 {
            m[c][r] = rot[c][r] * scale[c];
        }
    }
    m[3] = [loc[0], loc[1], loc[2], 1.0];
    m
}

/// Per-element attribute values.
#[derive(Clone, Debug, PartialEq)]
pub enum Col {
    F(Vec<f32>),
    I(Vec<i32>),
    V(Vec<V3>),
    B(Vec<bool>),
}

impl Col {
    pub fn len(&self) -> usize {
        match self {
            Col::F(v) => v.len(),
            Col::I(v) => v.len(),
            Col::V(v) => v.len(),
            Col::B(v) => v.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Values at `idx` (gather).
    pub fn gather(&self, idx: &[usize]) -> Col {
        match self {
            Col::F(v) => Col::F(idx.iter().map(|&i| v[i]).collect()),
            Col::I(v) => Col::I(idx.iter().map(|&i| v[i]).collect()),
            Col::V(v) => Col::V(idx.iter().map(|&i| v[i]).collect()),
            Col::B(v) => Col::B(idx.iter().map(|&i| v[i]).collect()),
        }
    }
    /// `n` default values of the same type.
    pub fn zeros(&self, n: usize) -> Col {
        match self {
            Col::F(_) => Col::F(vec![0.0; n]),
            Col::I(_) => Col::I(vec![0; n]),
            Col::V(_) => Col::V(vec![[0.0; 3]; n]),
            Col::B(_) => Col::B(vec![false; n]),
        }
    }
    /// Append `o` (same type; a different type appends defaults).
    pub fn extend(&mut self, o: &Col) {
        match (self, o) {
            (Col::F(a), Col::F(b)) => a.extend_from_slice(b),
            (Col::I(a), Col::I(b)) => a.extend_from_slice(b),
            (Col::V(a), Col::V(b)) => a.extend_from_slice(b),
            (Col::B(a), Col::B(b)) => a.extend_from_slice(b),
            (a, b) => {
                let z = a.zeros(b.len());
                a.extend(&z);
            }
        }
    }
}

pub type Attrs = BTreeMap<String, Col>;

/// Append attribute columns of `b` (length `nb`) to `a` (length `na`): columns missing on one
/// side are filled with defaults.
pub fn join_attrs(a: &mut Attrs, na: usize, b: &Attrs, nb: usize) {
    for (k, cb) in b {
        match a.get_mut(k) {
            Some(ca) => ca.extend(cb),
            None => {
                let mut c = cb.zeros(na);
                c.extend(cb);
                a.insert(k.clone(), c);
            }
        }
    }
    for (k, ca) in a.iter_mut() {
        if !b.contains_key(k) {
            let z = ca.zeros(nb);
            ca.extend(&z);
        }
    }
}

/// Blender's `math::safe_acos_approx` (vertex normal weights use it; max error 4.5e-5).
pub fn safe_acos_approx(x: f32) -> f32 {
    let f = x.abs();
    let m = if f < 1.0 { 1.0 - (1.0 - f) } else { 1.0 };
    let a = (1.0 - m).sqrt()
        * (std::f32::consts::FRAC_PI_2
            + m * (-0.213_300_99 + m * (0.077_980_48 + m * -0.021_640_95)));
    if x < 0.0 {
        std::f32::consts::PI - a
    } else {
        a
    }
}

/// Blender's `angle_normalized_v3v3`: the angle of two unit vectors, accurate near 0 and pi.
pub fn angle_normalized(a: V3, b: V3) -> f32 {
    let asin = |x: f32| x.clamp(-1.0, 1.0).asin();
    if dot(a, b) >= 0.0 {
        2.0 * asin(len(sub(a, b)) / 2.0)
    } else {
        std::f32::consts::PI - 2.0 * asin(len(add(a, b)) / 2.0)
    }
}

/// Polygon mesh (face offsets + corner vertices, Blender's layout).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub pos: Vec<V3>,
    /// `faces[i]..faces[i+1]` are face `i`'s corners; length `faces + 1` (or empty).
    pub face_off: Vec<u32>,
    pub corner_verts: Vec<u32>,
    /// Loose edges / wire (lines, circles without fill): vertex pairs.
    pub edges: Vec<[u32; 2]>,
    /// Smooth shading (vertex normals); false = flat (face normals), the GN primitive default.
    pub smooth: bool,
    /// Values of the faces.
    pub face_attrs: Attrs,
    /// Per-corner normals when known (meshes from assets): used instead of face/vertex normals.
    pub corner_normals: Option<Vec<V3>>,
    /// Point-domain attributes (e.g. `id`).
    pub attrs: Attrs,
}

impl Mesh {
    pub fn faces(&self) -> usize {
        self.face_off.len().saturating_sub(1)
    }
    pub fn face(&self, f: usize) -> &[u32] {
        &self.corner_verts[self.face_off[f] as usize..self.face_off[f + 1] as usize]
    }
    /// Push a face.
    pub fn push_face(&mut self, verts: &[u32]) {
        if self.face_off.is_empty() {
            self.face_off.push(0);
        }
        self.corner_verts.extend_from_slice(verts);
        self.face_off.push(self.corner_verts.len() as u32);
    }

    /// Corner triangles in Blender's order (`corner_tris_calc`): triangles as corner indices.
    /// Quads use the 0-2 split unless `is_quad_flip_v3_first_third_fast`; n-gons use Blender's
    /// polyfill ([`crate::polyfill`]).
    pub fn corner_tris(&self) -> Vec<[u32; 3]> {
        let mut out = Vec::with_capacity(self.corner_verts.len());
        for f in 0..self.faces() {
            let s = self.face_off[f];
            let n = self.face_off[f + 1] - s;
            match n {
                0..=2 => {}
                3 => out.push([s, s + 1, s + 2]),
                4 => {
                    let p = |c: u32| self.pos[self.corner_verts[c as usize] as usize];
                    let (v1, v2, v3, v4) = (p(s), p(s + 1), p(s + 2), p(s + 3));
                    let (d12, d13, d14) = (sub(v2, v1), sub(v3, v1), sub(v4, v1));
                    let flip = dot(cross(d12, d13), cross(d14, d13)) > 0.0;
                    if flip {
                        out.push([s, s + 1, s + 3]);
                        out.push([s + 1, s + 2, s + 3]);
                    } else {
                        out.push([s, s + 1, s + 2]);
                        out.push([s, s + 2, s + 3]);
                    }
                }
                _ => {
                    let pts: Vec<V3> = (s..s + n)
                        .map(|c| self.pos[self.corner_verts[c as usize] as usize])
                        .collect();
                    for t in crate::polyfill::ngon(&pts) {
                        out.push([s + t[0], s + t[1], s + t[2]]);
                    }
                }
            }
        }
        out
    }

    /// Face normal (Newell, like `bke::mesh::face_normal_calc`).
    pub fn face_normal(&self, f: usize) -> V3 {
        let vs = self.face(f);
        let mut n = [0.0f32; 3];
        let mut prev = self.pos[vs[vs.len() - 1] as usize];
        for &v in vs {
            let cur = self.pos[v as usize];
            n[0] += (prev[1] - cur[1]) * (prev[2] + cur[2]);
            n[1] += (prev[2] - cur[2]) * (prev[0] + cur[0]);
            n[2] += (prev[0] - cur[0]) * (prev[1] + cur[1]);
            prev = cur;
        }
        let n = norm(n);
        if n == [0.0; 3] {
            [0.0, 0.0, 1.0]
        } else {
            n
        }
    }

    /// Vertex normals: angle-weighted face normals (Blender's `vert_normals`).
    pub fn vert_normals(&self) -> Vec<V3> {
        let mut acc = vec![[0.0f32; 3]; self.pos.len()];
        for f in 0..self.faces() {
            let fn_ = self.face_normal(f);
            let vs = self.face(f);
            let n = vs.len();
            for i in 0..n {
                let p = self.pos[vs[(i + n - 1) % n] as usize];
                let c = self.pos[vs[i] as usize];
                let nx = self.pos[vs[(i + 1) % n] as usize];
                let a = norm(sub(p, c));
                let b = norm(sub(nx, c));
                let ang = safe_acos_approx(dot(a, b));
                acc[vs[i] as usize] = add(acc[vs[i] as usize], mul(fn_, ang));
            }
        }
        acc.iter()
            .zip(&self.pos)
            .map(|(n, p)| {
                let l = len(*n);
                if l > 0.0 {
                    mul(*n, 1.0 / l)
                } else {
                    norm(*p)
                }
            })
            .collect()
    }

    /// Face index of each corner.
    pub fn corner_faces(&self) -> Vec<u32> {
        let mut out = vec![0u32; self.corner_verts.len()];
        for f in 0..self.faces() {
            for c in self.face_off[f]..self.face_off[f + 1] {
                out[c as usize] = f as u32;
            }
        }
        out
    }

    /// Apply a transform (positions, corner normals).
    pub fn transform(&mut self, m: &M4) {
        for p in &mut self.pos {
            *p = xform(m, *p);
        }
        if let Some(cn) = &mut self.corner_normals {
            let nm = normal_matrix(m);
            for n in cn.iter_mut() {
                *n = norm(xdir(&nm, *n));
            }
        }
    }

    /// Append `o`.
    pub fn join(&mut self, o: &Mesh) {
        let base = self.pos.len() as u32;
        let (na, nb) = (self.pos.len(), o.pos.len());
        let nf = self.faces();
        join_attrs(&mut self.face_attrs, nf, &o.face_attrs, o.faces());
        let had_faces = self.faces() > 0;
        if self.corner_normals.is_some() || o.corner_normals.is_some() {
            let own = self
                .corner_normals
                .take()
                .unwrap_or_else(|| self.corner_normals_flat());
            let other = o
                .corner_normals
                .clone()
                .unwrap_or_else(|| o.corner_normals_flat());
            let mut cn = own;
            cn.extend(other);
            self.corner_normals = Some(cn);
        }
        self.pos.extend_from_slice(&o.pos);
        let coff = self.corner_verts.len() as u32;
        if self.face_off.is_empty() && o.faces() > 0 {
            self.face_off.push(0);
        }
        self.face_off
            .extend(o.face_off.iter().skip(1).map(|c| c + coff));
        self.corner_verts
            .extend(o.corner_verts.iter().map(|v| v + base));
        self.edges
            .extend(o.edges.iter().map(|e| [e[0] + base, e[1] + base]));
        self.smooth = if had_faces {
            self.smooth && o.smooth
        } else {
            o.smooth
        };
        join_attrs(&mut self.attrs, na, &o.attrs, nb);
    }

    /// Corner normals from flat or smooth shading.
    pub fn corner_normals_flat(&self) -> Vec<V3> {
        let mut out = vec![[0.0, 0.0, 1.0]; self.corner_verts.len()];
        if self.smooth {
            let vn = self.vert_normals();
            for (c, v) in self.corner_verts.iter().enumerate() {
                out[c] = vn[*v as usize];
            }
        } else {
            for f in 0..self.faces() {
                let n = self.face_normal(f);
                for c in self.face_off[f]..self.face_off[f + 1] {
                    out[c as usize] = n;
                }
            }
        }
        out
    }
}

/// Inverse-transpose of the 3x3 part (as an M4 without translation).
pub fn normal_matrix(m: &M4) -> M4 {
    let a = [
        [m[0][0], m[0][1], m[0][2]],
        [m[1][0], m[1][1], m[1][2]],
        [m[2][0], m[2][1], m[2][2]],
    ];
    // cofactor matrix = det * inverse-transpose (columns: crosses of the other two columns);
    // the scale is dropped by the normalize after
    let mut r = IDENT;
    let x = cross(a[1], a[2]);
    let y = cross(a[2], a[0]);
    let z = cross(a[0], a[1]);
    r[0] = [x[0], x[1], x[2], 0.0];
    r[1] = [y[0], y[1], y[2], 0.0];
    r[2] = [z[0], z[1], z[2], 0.0];
    r
}

/// Point cloud.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Points {
    pub pos: Vec<V3>,
    pub radius: Vec<f32>,
    pub attrs: Attrs,
}

impl Points {
    pub fn join(&mut self, o: &Points) {
        let (na, nb) = (self.pos.len(), o.pos.len());
        self.pos.extend_from_slice(&o.pos);
        self.radius.extend_from_slice(&o.radius);
        join_attrs(&mut self.attrs, na, &o.attrs, nb);
    }
}

/// One poly curve.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Curve {
    pub pts: Vec<V3>,
    pub cyclic: bool,
}

/// Poly curves.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Curves {
    pub curves: Vec<Curve>,
}

impl Curves {
    pub fn points(&self) -> usize {
        self.curves.iter().map(|c| c.pts.len()).sum()
    }
}

/// What an instance shows: an object's own mesh (shared, so renderers can instance it) or a
/// generated geometry.
#[derive(Clone, Debug, PartialEq)]
pub enum InstRef {
    Object(String),
    Geo(Arc<Geometry>),
}

/// Instances: transforms pointing into `refs`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Instances {
    pub refs: Vec<InstRef>,
    pub refi: Vec<u32>,
    pub xf: Vec<M4>,
    pub attrs: Attrs,
}

impl Instances {
    pub fn len(&self) -> usize {
        self.xf.len()
    }
    pub fn is_empty(&self) -> bool {
        self.xf.is_empty()
    }
    pub fn join(&mut self, o: &Instances) {
        let (na, nb) = (self.len(), o.len());
        let base = self.refs.len() as u32;
        self.refs.extend(o.refs.iter().cloned());
        self.refi.extend(o.refi.iter().map(|r| r + base));
        self.xf.extend_from_slice(&o.xf);
        join_attrs(&mut self.attrs, na, &o.attrs, nb);
    }
}

/// A geometry set (Blender's `GeometrySet`): any of the four components.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    pub mesh: Option<Mesh>,
    pub points: Option<Points>,
    pub curves: Option<Curves>,
    pub inst: Option<Instances>,
    /// Set when this is exactly an object's mesh in its own space (Object Info, Original), so
    /// instancing it can reuse the object's mesh.
    pub object: Option<String>,
}

impl Geometry {
    pub fn mesh(m: Mesh) -> Geometry {
        Geometry {
            mesh: Some(m),
            ..Default::default()
        }
    }
    pub fn is_empty(&self) -> bool {
        self.mesh.as_ref().is_none_or(|m| m.pos.is_empty())
            && self.points.as_ref().is_none_or(|p| p.pos.is_empty())
            && self.curves.as_ref().is_none_or(|c| c.curves.is_empty())
            && self.inst.as_ref().is_none_or(|i| i.is_empty())
    }
    /// Join `o` into `self` (component-wise).
    pub fn join(&mut self, o: &Geometry) {
        self.object = None;
        if let Some(m) = &o.mesh {
            match &mut self.mesh {
                Some(a) => a.join(m),
                None => self.mesh = Some(m.clone()),
            }
        }
        if let Some(p) = &o.points {
            match &mut self.points {
                Some(a) => a.join(p),
                None => self.points = Some(p.clone()),
            }
        }
        if let Some(c) = &o.curves {
            match &mut self.curves {
                Some(a) => a.curves.extend(c.curves.iter().cloned()),
                None => self.curves = Some(c.clone()),
            }
        }
        if let Some(i) = &o.inst {
            match &mut self.inst {
                Some(a) => a.join(i),
                None => self.inst = Some(i.clone()),
            }
        }
    }
    /// Transform every component (instances get `m * xf`).
    pub fn transform(&mut self, m: &M4) {
        self.object = None;
        if let Some(me) = &mut self.mesh {
            me.transform(m);
        }
        if let Some(p) = &mut self.points {
            for v in &mut p.pos {
                *v = xform(m, *v);
            }
        }
        if let Some(c) = &mut self.curves {
            for cu in &mut c.curves {
                for v in &mut cu.pts {
                    *v = xform(m, *v);
                }
            }
        }
        if let Some(i) = &mut self.inst {
            for x in &mut i.xf {
                *x = mmul(m, x);
            }
        }
    }
    /// Axis-aligned bounds of everything (instances expanded via `bounds_of`).
    pub fn bounds(&self, bounds_of: &dyn Fn(&InstRef) -> Option<[V3; 2]>) -> Option<[V3; 2]> {
        let mut b: Option<[V3; 2]> = None;
        let mut put = |p: V3| {
            b = Some(match b {
                None => [p, p],
                Some([lo, hi]) => [
                    [lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])],
                    [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])],
                ],
            })
        };
        if let Some(m) = &self.mesh {
            m.pos.iter().for_each(|p| put(*p));
        }
        if let Some(p) = &self.points {
            p.pos.iter().for_each(|v| put(*v));
        }
        if let Some(c) = &self.curves {
            c.curves
                .iter()
                .flat_map(|c| c.pts.iter())
                .for_each(|v| put(*v));
        }
        if let Some(i) = &self.inst {
            for (k, x) in i.xf.iter().enumerate() {
                if let Some([lo, hi]) = bounds_of(&i.refs[i.refi[k] as usize]) {
                    for c in 0..8 {
                        let p = [
                            if c & 1 == 0 { lo[0] } else { hi[0] },
                            if c & 2 == 0 { lo[1] } else { hi[1] },
                            if c & 4 == 0 { lo[2] } else { hi[2] },
                        ];
                        put(xform(x, p));
                    }
                }
            }
        }
        b
    }
}

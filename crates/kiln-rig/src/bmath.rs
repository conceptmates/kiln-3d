// SPDX-License-Identifier: GPL-2.0-or-later
// Ported from Blender's blenlib (math_matrix_c.cc, math_rotation_c.cc, math_vector_inline.cc),
// Copyright Blender Authors, GPL-2.0-or-later. Kiln as a whole is GPL-3.0-or-later.

//! Blender-convention f32 math. Matrices are stored like Blender's `float[4][4]`: `m[i]` is column i
//! (the i-th axis), `m[3]` the translation; `mul(a, b)` is the matrix product A·B. Operations keep
//! Blender's f32 / f64 precision choices so results match Blender to float rounding.

pub type V3 = [f32; 3];
pub type M3 = [[f32; 3]; 3];
pub type M4 = [[f32; 4]; 4];
pub type Quat = [f32; 4]; // w, x, y, z (Blender order)

pub const UNIT3: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
pub const UNIT4: M4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn scale(a: V3, f: f32) -> V3 {
    [a[0] * f, a[1] * f, a[2] * f]
}
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}
pub fn lerp(a: V3, b: V3, t: f32) -> V3 {
    let s = 1.0 - t;
    [
        s * a[0] + t * b[0],
        s * a[1] + t * b[1],
        s * a[2] + t * b[2],
    ]
}

/// `normalize_v3_v3_length`: returns (unit_length-scaled vector, original length); zero below 1e-35.
pub fn normalize_len(a: V3, unit: f32) -> (V3, f32) {
    let d = dot(a, a);
    if d > 1.0e-35 {
        let d = d.sqrt();
        (scale(a, unit / d), d)
    } else {
        ([0.0; 3], 0.0)
    }
}
pub fn normalize(a: V3) -> (V3, f32) {
    normalize_len(a, 1.0)
}
pub fn norm(a: V3) -> V3 {
    normalize(a).0
}

/// `project_v3_v3v3`.
pub fn project(p: V3, v: V3) -> V3 {
    let m = dot(p, v) / dot(v, v);
    scale(v, m)
}

pub fn col3(m: &M4, i: usize) -> V3 {
    [m[i][0], m[i][1], m[i][2]]
}
pub fn set_col3(m: &mut M4, i: usize, v: V3) {
    m[i][0] = v[0];
    m[i][1] = v[1];
    m[i][2] = v[2];
}
pub fn loc(m: &M4) -> V3 {
    col3(m, 3)
}

pub fn m3_of(m: &M4) -> M3 {
    [col3(m, 0), col3(m, 1), col3(m, 2)]
}
/// `copy_m4_m3`: 3x3 into a unit 4x4.
pub fn m4_of(m: &M3) -> M4 {
    [
        [m[0][0], m[0][1], m[0][2], 0.0],
        [m[1][0], m[1][1], m[1][2], 0.0],
        [m[2][0], m[2][1], m[2][2], 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// `mul_m4_m4m4`: A·B.
pub fn mul4(a: &M4, b: &M4) -> M4 {
    let mut r = [[0.0f32; 4]; 4];
    for j in 0..4 {
        for i in 0..4 {
            r[j][i] = b[j][0] * a[0][i] + b[j][1] * a[1][i] + b[j][2] * a[2][i] + b[j][3] * a[3][i];
        }
    }
    r
}
/// `mul_m3_m3m3`: A·B.
pub fn mul3(a: &M3, b: &M3) -> M3 {
    let mut r = [[0.0f32; 3]; 3];
    for j in 0..3 {
        for i in 0..3 {
            r[j][i] = b[j][0] * a[0][i] + b[j][1] * a[1][i] + b[j][2] * a[2][i];
        }
    }
    r
}
/// `mul_m4_m3m4`: 3x3 part = A·B3, translation and 4th row of B kept.
pub fn mul_m4_m3m4(a: &M3, b: &M4) -> M4 {
    let r3 = mul3(a, &m3_of(b));
    let mut r = *b;
    for c in 0..3 {
        set_col3(&mut r, c, r3[c]);
    }
    r
}
/// `mul_v3_m4v3`: point transform.
pub fn xform(m: &M4, v: V3) -> V3 {
    let mut r = [0.0f32; 3];
    for (i, ri) in r.iter_mut().enumerate() {
        *ri = v[0] * m[0][i] + v[1] * m[1][i] + v[2] * m[2][i] + m[3][i];
    }
    r
}
/// `mul_mat3_m4_v3` / `mul_m3_v3`: direction transform.
pub fn xform_dir(m: &M4, v: V3) -> V3 {
    let mut r = [0.0f32; 3];
    for (i, ri) in r.iter_mut().enumerate() {
        *ri = v[0] * m[0][i] + v[1] * m[1][i] + v[2] * m[2][i];
    }
    r
}
pub fn mul3v(m: &M3, v: V3) -> V3 {
    let mut r = [0.0f32; 3];
    for (i, ri) in r.iter_mut().enumerate() {
        *ri = v[0] * m[0][i] + v[1] * m[1][i] + v[2] * m[2][i];
    }
    r
}
pub fn transpose3(m: &M3) -> M3 {
    let mut r = [[0.0f32; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = m[j][i];
        }
    }
    r
}

pub fn det3(m: &M3) -> f32 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[1][0] * (m[0][1] * m[2][2] - m[0][2] * m[2][1])
        + m[2][0] * (m[0][1] * m[1][2] - m[0][2] * m[1][1])
}

/// `invert_m3_m3` (adjoint / determinant); identity-ish zero on failure.
pub fn inv3(m: &M3) -> M3 {
    let mut adj = [[0.0f32; 3]; 3];
    adj[0][0] = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    adj[0][1] = -m[0][1] * m[2][2] + m[0][2] * m[2][1];
    adj[0][2] = m[0][1] * m[1][2] - m[0][2] * m[1][1];
    adj[1][0] = -m[1][0] * m[2][2] + m[1][2] * m[2][0];
    adj[1][1] = m[0][0] * m[2][2] - m[0][2] * m[2][0];
    adj[1][2] = -m[0][0] * m[1][2] + m[0][2] * m[1][0];
    adj[2][0] = m[1][0] * m[2][1] - m[1][1] * m[2][0];
    adj[2][1] = -m[0][0] * m[2][1] + m[0][1] * m[2][0];
    adj[2][2] = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    let det = det3(m);
    if det != 0.0 {
        for c in adj.iter_mut() {
            for x in c.iter_mut() {
                *x /= det;
            }
        }
    }
    adj
}

/// 4x4 inverse (Blender uses Eigen's cofactor inverse; computed here in f64 and rounded).
pub fn inv4(m: &M4) -> M4 {
    let a: Vec<f64> = (0..16).map(|k| m[k / 4][k % 4] as f64).collect();
    // a[c*4+r] column-major; general inverse via cofactors.
    let g = |r: usize, c: usize| a[c * 4 + r];
    let mut inv = [[0.0f64; 4]; 4]; // inv[r][c]
    let minor = |r0: usize, c0: usize| -> f64 {
        let rows: Vec<usize> = (0..4).filter(|&r| r != r0).collect();
        let cols: Vec<usize> = (0..4).filter(|&c| c != c0).collect();
        let e = |i: usize, j: usize| g(rows[i], cols[j]);
        e(0, 0) * (e(1, 1) * e(2, 2) - e(1, 2) * e(2, 1))
            - e(0, 1) * (e(1, 0) * e(2, 2) - e(1, 2) * e(2, 0))
            + e(0, 2) * (e(1, 0) * e(2, 1) - e(1, 1) * e(2, 0))
    };
    let mut det = 0.0;
    for c in 0..4 {
        let cof = if c % 2 == 0 { 1.0 } else { -1.0 } * minor(0, c);
        det += g(0, c) * cof;
    }
    let mut out = [[0.0f32; 4]; 4];
    if det == 0.0 {
        return out;
    }
    for (r, row) in inv.iter_mut().enumerate() {
        for (c, x) in row.iter_mut().enumerate() {
            let s = if (r + c) % 2 == 0 { 1.0 } else { -1.0 };
            *x = s * minor(c, r) / det;
        }
    }
    for (c, col) in out.iter_mut().enumerate() {
        for (r, x) in col.iter_mut().enumerate() {
            *x = inv[r][c] as f32;
        }
    }
    out
}

/// `mat4_to_size`.
pub fn size4(m: &M4) -> V3 {
    [len(col3(m, 0)), len(col3(m, 1)), len(col3(m, 2))]
}
pub fn size3(m: &M3) -> V3 {
    [len(m[0]), len(m[1]), len(m[2])]
}
/// `normalize_m3`: unit columns.
pub fn normalize3(m: &M3) -> M3 {
    [norm(m[0]), norm(m[1]), norm(m[2])]
}
/// `normalize_m4_ex`: unit axis columns (4th element divided too); returns the lengths.
pub fn normalize4_ex(m: &mut M4) -> V3 {
    let mut s = [0.0f32; 3];
    for (i, si) in s.iter_mut().enumerate() {
        let (n, l) = normalize(col3(m, i));
        set_col3(m, i, n);
        *si = l;
        if l != 0.0 {
            m[i][3] /= l;
        }
    }
    s
}
pub fn normalize4(m: &M4) -> M4 {
    let mut r = *m;
    normalize4_ex(&mut r);
    r
}
/// `normalize_v3_length` on an axis column.
pub fn set_axis_len(m: &mut M4, i: usize, l: f32) {
    let (n, _) = normalize_len(col3(m, i), l);
    set_col3(m, i, n);
}
pub fn rescale4(m: &mut M4, s: V3) {
    for i in 0..3 {
        for r in 0..3 {
            m[i][r] *= s[i];
        }
    }
}
pub fn det4_m3(m: &M4) -> f32 {
    det3(&m3_of(m))
}
/// `mat4_to_size_fix_shear`.
pub fn size_fix_shear(m: &M4) -> V3 {
    let s = size4(m);
    let vol = s[0] * s[1] * s[2];
    if vol != 0.0 {
        scale(s, (det4_m3(m) / vol).abs().cbrt())
    } else {
        s
    }
}

fn orthogonalize_stable(v1: &mut V3, v2: &mut V3, v3: &mut V3, normalize_: bool) {
    let len_sq_v1 = dot(*v1, *v1);
    if len_sq_v1 > 0.0 {
        let f2 = -dot(*v2, *v1) / len_sq_v1;
        *v2 = add(*v2, scale(*v1, f2));
        let f3 = -dot(*v3, *v1) / len_sq_v1;
        *v3 = add(*v3, scale(*v1, f3));
        if normalize_ {
            *v1 = scale(*v1, 1.0 / len_sq_v1.sqrt());
        }
    }
    let (mut n2, l2) = normalize(*v2);
    let (mut n3, l3) = normalize(*v3);
    let cos_angle = dot(n2, n3);
    let abs_cos = cos_angle.abs();
    if abs_cos > 1e-4 && abs_cos < 1.0 - f32::EPSILON {
        let angle = cos_angle.acos();
        let target = angle + (std::f32::consts::FRAC_PI_2 - angle) / 2.0;
        n2 = add(n2, scale(n3, -cos_angle));
        n2 = scale(n2, target.sin() / len(n2));
        n2 = add(n2, scale(n3, target.cos()));
        let tmp = cross(n2, n3);
        n3 = norm(cross(tmp, n2));
        if !normalize_ {
            let f = angle.sin().sqrt();
            *v2 = scale(n2, l2 * f);
            *v3 = scale(n3, l3 * f);
        }
    }
    if normalize_ {
        *v2 = n2;
        *v3 = n3;
    }
}

/// `orthogonalize_m4_stable`.
pub fn orthogonalize4_stable(m: &mut M4, axis: usize, normalize_: bool) {
    let (mut c0, mut c1, mut c2) = (col3(m, 0), col3(m, 1), col3(m, 2));
    match axis {
        0 => orthogonalize_stable(&mut c0, &mut c1, &mut c2, normalize_),
        1 => orthogonalize_stable(&mut c1, &mut c0, &mut c2, normalize_),
        _ => orthogonalize_stable(&mut c2, &mut c0, &mut c1, normalize_),
    }
    set_col3(m, 0, c0);
    set_col3(m, 1, c1);
    set_col3(m, 2, c2);
}

// ---------------------------------------------------------------- rotations

/// Euler rotation order (Blender `rotation_mode` XYZ..ZYX).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EulerOrder {
    Xyz,
    Xzy,
    Yxz,
    Yzx,
    Zxy,
    Zyx,
}

impl EulerOrder {
    fn info(self) -> ([usize; 3], bool) {
        match self {
            EulerOrder::Xyz => ([0, 1, 2], false),
            EulerOrder::Xzy => ([0, 2, 1], true),
            EulerOrder::Yxz => ([1, 0, 2], true),
            EulerOrder::Yzx => ([1, 2, 0], false),
            EulerOrder::Zxy => ([2, 0, 1], false),
            EulerOrder::Zyx => ([2, 1, 0], true),
        }
    }
    pub fn parse(s: &str) -> Option<EulerOrder> {
        Some(match s.to_ascii_uppercase().as_str() {
            "XYZ" => EulerOrder::Xyz,
            "XZY" => EulerOrder::Xzy,
            "YXZ" => EulerOrder::Yxz,
            "YZX" => EulerOrder::Yzx,
            "ZXY" => EulerOrder::Zxy,
            "ZYX" => EulerOrder::Zyx,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        ["XYZ", "XZY", "YXZ", "YZX", "ZXY", "ZYX"][self as usize]
    }
}

/// `eulO_to_mat3`.
pub fn euler_to_m3(e: V3, order: EulerOrder) -> M3 {
    let ([i, j, k], parity) = order.info();
    let (ti, tj, th) = if parity {
        (-(e[i] as f64), -(e[j] as f64), -(e[k] as f64))
    } else {
        (e[i] as f64, e[j] as f64, e[k] as f64)
    };
    let (ci, cj, ch) = (ti.cos(), tj.cos(), th.cos());
    let (si, sj, sh) = (ti.sin(), tj.sin(), th.sin());
    let (cc, cs, sc, ss) = (ci * ch, ci * sh, si * ch, si * sh);
    let mut m = [[0.0f32; 3]; 3];
    m[i][i] = (cj * ch) as f32;
    m[j][i] = (sj * sc - cs) as f32;
    m[k][i] = (sj * cc + ss) as f32;
    m[i][j] = (cj * sh) as f32;
    m[j][j] = (sj * ss + cc) as f32;
    m[k][j] = (sj * cs - sc) as f32;
    m[i][k] = (-sj) as f32;
    m[j][k] = (cj * si) as f32;
    m[k][k] = (cj * ci) as f32;
    m
}

/// `normalize_qt`.
pub fn quat_normalize(q: Quat) -> Quat {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l != 0.0 {
        let f = 1.0 / l;
        [q[0] * f, q[1] * f, q[2] * f, q[3] * f]
    } else {
        [0.0, 1.0, 0.0, 0.0]
    }
}

/// `quat_to_mat3` (computed in f64 as Blender does).
pub fn quat_to_m3(q: Quat) -> M3 {
    let s2 = std::f64::consts::SQRT_2;
    let (q0, q1, q2, q3) = (
        s2 * q[0] as f64,
        s2 * q[1] as f64,
        s2 * q[2] as f64,
        s2 * q[3] as f64,
    );
    let (qda, qdb, qdc) = (q0 * q1, q0 * q2, q0 * q3);
    let (qaa, qab, qac) = (q1 * q1, q1 * q2, q1 * q3);
    let (qbb, qbc, qcc) = (q2 * q2, q2 * q3, q3 * q3);
    [
        [
            (1.0 - qbb - qcc) as f32,
            (qdc + qab) as f32,
            (-qdb + qac) as f32,
        ],
        [
            (-qdc + qab) as f32,
            (1.0 - qaa - qcc) as f32,
            (qda + qbc) as f32,
        ],
        [
            (qdb + qac) as f32,
            (-qda + qbc) as f32,
            (1.0 - qaa - qbb) as f32,
        ],
    ]
}

/// `axis_angle_normalized_to_mat3`.
pub fn axis_angle_n_to_m3(axis: V3, angle: f32) -> M3 {
    let (s, c) = (angle.sin(), angle.cos());
    let ico = 1.0 - c;
    let nsi = [axis[0] * s, axis[1] * s, axis[2] * s];
    let n00 = (axis[0] * axis[0]) * ico;
    let n01 = (axis[0] * axis[1]) * ico;
    let n11 = (axis[1] * axis[1]) * ico;
    let n02 = (axis[0] * axis[2]) * ico;
    let n12 = (axis[1] * axis[2]) * ico;
    let n22 = (axis[2] * axis[2]) * ico;
    [
        [n00 + c, n01 + nsi[2], n02 - nsi[1]],
        [n01 - nsi[2], n11 + c, n12 + nsi[0]],
        [n02 + nsi[1], n12 - nsi[0], n22 + c],
    ]
}
/// `axis_angle_to_mat3`.
pub fn axis_angle_to_m3(axis: V3, angle: f32) -> M3 {
    let (n, l) = normalize(axis);
    if l == 0.0 {
        return UNIT3;
    }
    axis_angle_n_to_m3(n, angle)
}

/// `mat3_normalized_to_quat_fast` (input already normalized, positive determinant).
fn m3n_to_quat_fast(m: &M3) -> Quat {
    let mut q = [0.0f32; 4];
    if m[2][2] < 0.0 {
        if m[0][0] > m[1][1] {
            let trace = 1.0 + m[0][0] - m[1][1] - m[2][2];
            let mut s = 2.0 * trace.sqrt();
            if m[1][2] < m[2][1] {
                s = -s;
            }
            q[1] = 0.25 * s;
            s = 1.0 / s;
            q[0] = (m[1][2] - m[2][1]) * s;
            q[2] = (m[0][1] + m[1][0]) * s;
            q[3] = (m[2][0] + m[0][2]) * s;
            if trace == 1.0 && q[0] == 0.0 && q[2] == 0.0 && q[3] == 0.0 {
                q[1] = 1.0;
            }
        } else {
            let trace = 1.0 - m[0][0] + m[1][1] - m[2][2];
            let mut s = 2.0 * trace.sqrt();
            if m[2][0] < m[0][2] {
                s = -s;
            }
            q[2] = 0.25 * s;
            s = 1.0 / s;
            q[0] = (m[2][0] - m[0][2]) * s;
            q[1] = (m[0][1] + m[1][0]) * s;
            q[3] = (m[1][2] + m[2][1]) * s;
            if trace == 1.0 && q[0] == 0.0 && q[1] == 0.0 && q[3] == 0.0 {
                q[2] = 1.0;
            }
        }
    } else if m[0][0] < -m[1][1] {
        let trace = 1.0 - m[0][0] - m[1][1] + m[2][2];
        let mut s = 2.0 * trace.sqrt();
        if m[0][1] < m[1][0] {
            s = -s;
        }
        q[3] = 0.25 * s;
        s = 1.0 / s;
        q[0] = (m[0][1] - m[1][0]) * s;
        q[1] = (m[2][0] + m[0][2]) * s;
        q[2] = (m[1][2] + m[2][1]) * s;
        if trace == 1.0 && q[0] == 0.0 && q[1] == 0.0 && q[2] == 0.0 {
            q[3] = 1.0;
        }
    } else {
        let trace = 1.0 + m[0][0] + m[1][1] + m[2][2];
        let mut s = 2.0 * trace.sqrt();
        q[0] = 0.25 * s;
        s = 1.0 / s;
        q[1] = (m[1][2] - m[2][1]) * s;
        q[2] = (m[2][0] - m[0][2]) * s;
        q[3] = (m[0][1] - m[1][0]) * s;
        if trace == 1.0 && q[1] == 0.0 && q[2] == 0.0 && q[3] == 0.0 {
            q[0] = 1.0;
        }
    }
    let l2 = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if (l2 - 1.0).abs() >= 0.0002 * 3.0 {
        q = quat_normalize(q);
    }
    q
}

/// `mat3_to_quat` (normalizes the axes first, flips negative matrices).
pub fn m3_to_quat(m: &M3) -> Quat {
    let mut u = normalize3(m);
    let d = det3(&u);
    if !d.is_finite() {
        u = UNIT3;
    } else if d < 0.0 {
        for c in u.iter_mut() {
            for x in c.iter_mut() {
                *x = -*x;
            }
        }
    }
    m3n_to_quat_fast(&u)
}

/// `interp_qt_qtqt`.
pub fn quat_slerp(a: Quat, b: Quat, t: f32) -> Quat {
    let mut cosom = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let qa = if cosom < 0.0 {
        cosom = -cosom;
        [-a[0], -a[1], -a[2], -a[3]]
    } else {
        a
    };
    let (w0, w1) = if cosom.abs() < 1.0 - 1e-4 {
        let omega = cosom.acos();
        let sinom = omega.sin();
        (((1.0 - t) * omega).sin() / sinom, (t * omega).sin() / sinom)
    } else {
        (1.0 - t, t)
    };
    [
        w0 * qa[0] + w1 * b[0],
        w0 * qa[1] + w1 * b[1],
        w0 * qa[2] + w1 * b[2],
        w0 * qa[3] + w1 * b[3],
    ]
}

// ---------------------------------------------------------------- SVD / interpolation

/// 3x3 SVD in f64 (one-sided Jacobi): M = W·diag(s)·Vᵀ with column-major `[col][row]` matrices.
pub fn svd3(m: &[[f64; 3]; 3]) -> ([[f64; 3]; 3], [f64; 3], [[f64; 3]; 3]) {
    // Work on columns of A = M (a[c] is column c); rotate columns until orthogonal.
    let mut a = *m;
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..60 {
        let mut off = 0.0f64;
        for p in 0..2 {
            for q in p + 1..3 {
                let alpha: f64 = (0..3).map(|i| a[p][i] * a[p][i]).sum();
                let beta: f64 = (0..3).map(|i| a[q][i] * a[q][i]).sum();
                let gamma: f64 = (0..3).map(|i| a[p][i] * a[q][i]).sum();
                if gamma.abs() <= 1e-300 {
                    continue;
                }
                off = off.max(gamma.abs() / (alpha * beta).sqrt().max(1e-300));
                let zeta = (beta - alpha) / (2.0 * gamma);
                let t = zeta.signum() / (zeta.abs() + (1.0 + zeta * zeta).sqrt());
                let t = if zeta == 0.0 { 1.0 } else { t };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = c * t;
                for i in 0..3 {
                    let (x, y) = (a[p][i], a[q][i]);
                    a[p][i] = c * x - s * y;
                    a[q][i] = s * x + c * y;
                    let (x, y) = (v[p][i], v[q][i]);
                    v[p][i] = c * x - s * y;
                    v[q][i] = s * x + c * y;
                }
            }
        }
        if off < 1e-15 {
            break;
        }
    }
    let mut s = [0.0f64; 3];
    let mut w = [[0.0f64; 3]; 3];
    for c in 0..3 {
        s[c] = (0..3).map(|i| a[c][i] * a[c][i]).sum::<f64>().sqrt();
        for i in 0..3 {
            w[c][i] = if s[c] > 1e-300 { a[c][i] / s[c] } else { 0.0 };
        }
    }
    // Complete W for zero singular values (keep it orthonormal).
    for c in 0..3 {
        if s[c] <= 1e-300 {
            let (o1, o2) = ((c + 1) % 3, (c + 2) % 3);
            let x = [
                w[o1][1] * w[o2][2] - w[o1][2] * w[o2][1],
                w[o1][2] * w[o2][0] - w[o1][0] * w[o2][2],
                w[o1][0] * w[o2][1] - w[o1][1] * w[o2][0],
            ];
            w[c] = x;
        }
    }
    (w, s, v)
}

/// `mat3_polar_decompose`: M = U·P (U closest orthogonal, P symmetric).
pub fn polar3(m: &M3) -> (M3, M3) {
    let md = [
        [m[0][0] as f64, m[0][1] as f64, m[0][2] as f64],
        [m[1][0] as f64, m[1][1] as f64, m[1][2] as f64],
        [m[2][0] as f64, m[2][1] as f64, m[2][2] as f64],
    ];
    let (w, s, v) = svd3(&md);
    let mut u = [[0.0f32; 3]; 3];
    let mut p = [[0.0f32; 3]; 3];
    for c in 0..3 {
        for r in 0..3 {
            // U = W Vᵀ ; P = V S Vᵀ
            let mut x = 0.0;
            let mut y = 0.0;
            for k in 0..3 {
                x += w[k][r] * v[k][c];
                y += v[k][r] * s[k] * v[k][c];
            }
            u[c][r] = x as f32;
            p[c][r] = y as f32;
        }
    }
    (u, p)
}

/// `interp_m3_m3m3`.
pub fn interp3(a: &M3, b: &M3, t: f32) -> M3 {
    let (mut ua, mut pa) = polar3(a);
    let (mut ub, mut pb) = polar3(b);
    let neg = |m: &mut M3| {
        m.iter_mut()
            .for_each(|c| c.iter_mut().for_each(|x| *x = -*x))
    };
    if det3(&ua) < 0.0 {
        neg(&mut ua);
        neg(&mut pa);
    }
    if det3(&ub) < 0.0 {
        neg(&mut ub);
        neg(&mut pb);
    }
    let q = quat_slerp(m3_to_quat(&ua), m3_to_quat(&ub), t);
    let u = quat_to_m3(q);
    let p = [
        lerp(pa[0], pb[0], t),
        lerp(pa[1], pb[1], t),
        lerp(pa[2], pb[2], t),
    ];
    mul3(&u, &p)
}

/// `interp_m4_m4m4`.
pub fn interp4(a: &M4, b: &M4, t: f32) -> M4 {
    let l = lerp(loc(a), loc(b), t);
    let mut r = m4_of(&interp3(&m3_of(a), &m3_of(b), t));
    set_col3(&mut r, 3, l);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_roundtrip() {
        let mut m = m4_of(&euler_to_m3([0.3, -0.7, 1.1], EulerOrder::Xyz));
        rescale4(&mut m, [1.5, 0.5, 2.0]);
        set_col3(&mut m, 3, [1.0, 2.0, 3.0]);
        let p = mul4(&m, &inv4(&m));
        for (c, col) in p.iter().enumerate() {
            for (r, x) in col.iter().enumerate() {
                assert!((x - UNIT4[c][r]).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn quat_matrix_roundtrip() {
        let m = euler_to_m3([0.3, -2.7, 1.1], EulerOrder::Zxy);
        let q = m3_to_quat(&m);
        let m2 = quat_to_m3(q);
        for c in 0..3 {
            for r in 0..3 {
                assert!((m[c][r] - m2[c][r]).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn polar_of_rotation_scale() {
        let r = euler_to_m3([0.2, 0.4, -0.9], EulerOrder::Xyz);
        let s = [[2.0, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 1.0]];
        let (u, _p) = polar3(&mul3(&r, &s));
        for c in 0..3 {
            for k in 0..3 {
                assert!((u[c][k] - r[c][k]).abs() < 1e-5, "{u:?} {r:?}");
            }
        }
    }
}

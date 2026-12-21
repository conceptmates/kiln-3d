//! Small f64 transform math, dependency free.
//!
//! Conventions: quaternions are `[x, y, z, w]`; matrices are row-major `m[row][col]`
//! and act on column vectors; Euler angles are Blender's `XYZ` order (`R = Rz * Ry * Rx`), radians.

/// Quaternion `[x, y, z, w]`.
pub type Quat = [f64; 4];
/// Row-major 3x3 matrix.
pub type Mat3 = [[f64; 3]; 3];
/// Row-major 4x4 matrix.
pub type Mat4 = [[f64; 4]; 4];

/// Identity 4x4 matrix.
pub const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Hamilton product `a * b` (apply `b` first, then `a`).
///
/// ```
/// let q = kiln_ir::math::quat_mul([0.0, 0.0, 0.0, 1.0], [1.0, 0.0, 0.0, 0.0]);
/// assert_eq!(q, [1.0, 0.0, 0.0, 0.0]);
/// ```
pub fn quat_mul(a: Quat, b: Quat) -> Quat {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

/// Unit-length copy of `q` (identity for a zero quaternion).
///
/// ```
/// assert_eq!(kiln_ir::math::quat_normalize([0.0, 0.0, 0.0, 2.0]), [0.0, 0.0, 0.0, 1.0]);
/// ```
pub fn quat_normalize(q: Quat) -> Quat {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if n < 1e-300 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    [q[0] / n, q[1] / n, q[2] / n, q[3] / n]
}

/// Rotation matrix of a unit quaternion.
///
/// ```
/// let m = kiln_ir::math::quat_to_mat3([0.0, 0.0, 0.0, 1.0]);
/// assert_eq!(m[1][1], 1.0);
/// ```
pub fn quat_to_mat3(q: Quat) -> Mat3 {
    let [x, y, z, w] = q;
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

/// Quaternion of a pure rotation matrix (Shepperd's method, `w >= 0`).
///
/// ```
/// use kiln_ir::math::*;
/// let q = quat_normalize([0.1, 0.2, 0.3, 0.9]);
/// let r = mat3_to_quat(&quat_to_mat3(q));
/// assert!((0..4).all(|i| (q[i] - r[i]).abs() < 1e-12));
/// ```
pub fn mat3_to_quat(m: &Mat3) -> Quat {
    let tr = m[0][0] + m[1][1] + m[2][2];
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [
            (m[2][1] - m[1][2]) / s,
            (m[0][2] - m[2][0]) / s,
            (m[1][0] - m[0][1]) / s,
            0.25 * s,
        ]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [
            0.25 * s,
            (m[0][1] + m[1][0]) / s,
            (m[0][2] + m[2][0]) / s,
            (m[2][1] - m[1][2]) / s,
        ]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [
            (m[0][1] + m[1][0]) / s,
            0.25 * s,
            (m[1][2] + m[2][1]) / s,
            (m[0][2] - m[2][0]) / s,
        ]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [
            (m[0][2] + m[2][0]) / s,
            (m[1][2] + m[2][1]) / s,
            0.25 * s,
            (m[1][0] - m[0][1]) / s,
        ]
    };
    let q = quat_normalize(q);
    if q[3] < 0.0 {
        [-q[0], -q[1], -q[2], -q[3]]
    } else {
        q
    }
}

/// Blender `XYZ` Euler (radians) to quaternion.
///
/// ```
/// let q = kiln_ir::math::euler_to_quat([0.0, 0.0, std::f64::consts::FRAC_PI_2]);
/// assert!((q[2] - 0.5f64.sqrt()).abs() < 1e-12);
/// ```
pub fn euler_to_quat(e: [f64; 3]) -> Quat {
    let h = |a: f64| ((a * 0.5).sin(), (a * 0.5).cos());
    let (sx, cx) = h(e[0]);
    let (sy, cy) = h(e[1]);
    let (sz, cz) = h(e[2]);
    quat_mul(
        quat_mul([0.0, 0.0, sz, cz], [0.0, sy, 0.0, cy]),
        [sx, 0.0, 0.0, cx],
    )
}

/// Rotation matrix to Blender `XYZ` Euler (radians).
///
/// ```
/// use kiln_ir::math::*;
/// let e = mat3_to_euler(&quat_to_mat3(euler_to_quat([0.1, 0.2, 0.3])));
/// assert!((e[0] - 0.1).abs() < 1e-12 && (e[2] - 0.3).abs() < 1e-12);
/// ```
pub fn mat3_to_euler(m: &Mat3) -> [f64; 3] {
    let cy = (m[0][0] * m[0][0] + m[1][0] * m[1][0]).sqrt();
    if cy > 16.0 * f64::EPSILON {
        [
            m[2][1].atan2(m[2][2]),
            (-m[2][0]).atan2(cy),
            m[1][0].atan2(m[0][0]),
        ]
    } else {
        [(-m[1][2]).atan2(m[1][1]), (-m[2][0]).atan2(cy), 0.0]
    }
}

/// Quaternion to Blender `XYZ` Euler (radians).
///
/// ```
/// let e = kiln_ir::math::quat_to_euler([0.0, 0.0, 0.0, 1.0]);
/// assert_eq!(e, [0.0, 0.0, 0.0]);
/// ```
pub fn quat_to_euler(q: Quat) -> [f64; 3] {
    mat3_to_euler(&quat_to_mat3(quat_normalize(q)))
}

/// `T * R * S` as a 4x4 matrix.
///
/// ```
/// let m = kiln_ir::math::trs_to_mat4([1.0, 2.0, 3.0], [0.0, 0.0, 0.0, 1.0], [2.0, 2.0, 2.0]);
/// assert_eq!((m[0][3], m[0][0]), (1.0, 2.0));
/// ```
pub fn trs_to_mat4(t: [f64; 3], q: Quat, s: [f64; 3]) -> Mat4 {
    let r = quat_to_mat3(q);
    let mut m = IDENTITY;
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = r[i][j] * s[j];
        }
        m[i][3] = t[i];
    }
    m
}

/// Split an affine matrix into translation, rotation and scale (negative determinant flips x scale).
///
/// ```
/// use kiln_ir::math::*;
/// let (t, q, s) = mat4_decompose(&trs_to_mat4([1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 2.0, 3.0]));
/// assert_eq!((t[0], s[2]), (1.0, 3.0));
/// assert!((q[3] - 1.0).abs() < 1e-12);
/// ```
pub fn mat4_decompose(m: &Mat4) -> ([f64; 3], Quat, [f64; 3]) {
    let t = [m[0][3], m[1][3], m[2][3]];
    let col = |j: usize| [m[0][j], m[1][j], m[2][j]];
    let len = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let (c0, c1, c2) = (col(0), col(1), col(2));
    let det = c0[0] * (c1[1] * c2[2] - c1[2] * c2[1]) - c1[0] * (c0[1] * c2[2] - c0[2] * c2[1])
        + c2[0] * (c0[1] * c1[2] - c0[2] * c1[1]);
    let mut s = [len(c0), len(c1), len(c2)];
    if det < 0.0 {
        s[0] = -s[0];
    }
    let mut r = [[0.0; 3]; 3];
    for (j, c) in [c0, c1, c2].iter().enumerate() {
        let k = if s[j].abs() < 1e-300 { 1.0 } else { s[j] };
        for i in 0..3 {
            r[i][j] = c[i] / k;
        }
    }
    (t, mat3_to_quat(&r), s)
}

/// Matrix product `a * b`.
///
/// ```
/// use kiln_ir::math::*;
/// assert_eq!(mat4_mul(&IDENTITY, &IDENTITY), IDENTITY);
/// ```
pub fn mat4_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut m = [[0.0; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            m[i][j] = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

/// Inverse of an affine matrix (any invertible upper-left 3x3: rotation, scale, shear, plus a
/// translation); `None` when it is singular.
///
/// ```
/// use kiln_ir::math::*;
/// let m = trs_to_mat4([1.0, 2.0, 3.0], euler_to_quat([0.3, -0.2, 1.0]), [2.0, 0.5, 1.5]);
/// let p = mat4_mul(&mat4_affine_inverse(&m).unwrap(), &m);
/// for i in 0..4 { for j in 0..4 { assert!((p[i][j] - IDENTITY[i][j]).abs() < 1e-12); } }
/// assert!(mat4_affine_inverse(&trs_to_mat4([0.0; 3], [0.0, 0.0, 0.0, 1.0], [0.0, 1.0, 1.0])).is_none());
/// ```
pub fn mat4_affine_inverse(m: &Mat4) -> Option<Mat4> {
    let a = |i: usize, j: usize| m[i][j];
    let c00 = a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1);
    let c01 = a(1, 2) * a(2, 0) - a(1, 0) * a(2, 2);
    let c02 = a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0);
    let det = a(0, 0) * c00 + a(0, 1) * c01 + a(0, 2) * c02;
    if det.abs() < 1e-300 {
        return None;
    }
    let k = 1.0 / det;
    let inv3 = [
        [
            c00 * k,
            (a(0, 2) * a(2, 1) - a(0, 1) * a(2, 2)) * k,
            (a(0, 1) * a(1, 2) - a(0, 2) * a(1, 1)) * k,
        ],
        [
            c01 * k,
            (a(0, 0) * a(2, 2) - a(0, 2) * a(2, 0)) * k,
            (a(0, 2) * a(1, 0) - a(0, 0) * a(1, 2)) * k,
        ],
        [
            c02 * k,
            (a(0, 1) * a(2, 0) - a(0, 0) * a(2, 1)) * k,
            (a(0, 0) * a(1, 1) - a(0, 1) * a(1, 0)) * k,
        ],
    ];
    let mut out = IDENTITY;
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = inv3[i][j];
        }
        out[i][3] = -(0..3).map(|j| inv3[i][j] * m[j][3]).sum::<f64>();
    }
    Some(out)
}

/// Transform a point by an affine matrix.
///
/// ```
/// use kiln_ir::math::*;
/// let m = trs_to_mat4([1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [2.0, 2.0, 2.0]);
/// assert_eq!(mat4_point(&m, [1.0, 1.0, 1.0]), [3.0, 2.0, 2.0]);
/// ```
pub fn mat4_point(m: &Mat4, p: [f64; 3]) -> [f64; 3] {
    let r = |i: usize| m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2] + m[i][3];
    [r(0), r(1), r(2)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn euler_quat_roundtrip() {
        for e in [[0.3, -1.2, 2.5], [1.0, 0.2, -0.4], [-3.0, 1.5, 0.0]] {
            let back = quat_to_euler(euler_to_quat(e));
            let q1 = euler_to_quat(e);
            let q2 = euler_to_quat(back);
            let dot: f64 = (0..4).map(|i| q1[i] * q2[i]).sum();
            assert!((dot.abs() - 1.0).abs() < 1e-12, "{e:?} -> {back:?}");
        }
    }

    #[test]
    fn decompose_roundtrip() {
        let q = quat_normalize([0.2, -0.4, 0.1, 0.8]);
        let m = trs_to_mat4([1.0, 2.0, 3.0], q, [0.5, 2.0, 1.5]);
        let (t, r, s) = mat4_decompose(&m);
        assert_eq!(t, [1.0, 2.0, 3.0]);
        assert!((0..3).all(|i| (s[i] - [0.5, 2.0, 1.5][i]).abs() < 1e-12));
        let dot: f64 = (0..4).map(|i| q[i] * r[i]).sum();
        assert!((dot.abs() - 1.0).abs() < 1e-12);
    }
}

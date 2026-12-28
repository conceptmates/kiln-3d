//! glTF (Y-up, metres, cd/lux) <-> IR (Z-up like Blender, W/lux) conversions.
//!
//! Basis change: `v_ir = C v_gltf` with `C = [[1,0,0],[0,0,-1],[0,1,0]]`. Cameras and lights look down
//! -Z in both, so their nodes also get `* Rx(+90)` and their children `Rx(-90) *` (what Blender's
//! importer does).
use kiln_ir::math::{self, Mat4, Quat};
use kiln_ir::Transform;
use std::f64::consts::{FRAC_1_SQRT_2, PI};

pub(crate) const RX90: Quat = [FRAC_1_SQRT_2, 0.0, 0.0, FRAC_1_SQRT_2];
pub(crate) const RXM90: Quat = [-FRAC_1_SQRT_2, 0.0, 0.0, FRAC_1_SQRT_2];

/// glTF position/direction to IR.
///
/// ```
/// assert_eq!(kiln_io::conv::pos_g2b([1.0, 2.0, 3.0]), [1.0, -3.0, 2.0]);
/// ```
pub fn pos_g2b(v: [f32; 3]) -> [f32; 3] {
    [v[0], -v[2], v[1]]
}

/// IR position/direction to glTF.
///
/// ```
/// assert_eq!(kiln_io::conv::pos_b2g([1.0, -3.0, 2.0]), [1.0, 2.0, 3.0]);
/// ```
pub fn pos_b2g(v: [f32; 3]) -> [f32; 3] {
    [v[0], v[2], -v[1]]
}

/// glTF quaternion to IR (axis transformed by `C`).
///
/// ```
/// assert_eq!(kiln_io::conv::quat_g2b([0.0, 1.0, 0.0, 0.0]), [0.0, -0.0, 1.0, 0.0]);
/// ```
pub fn quat_g2b(q: [f64; 4]) -> Quat {
    [q[0], -q[2], q[1], q[3]]
}

/// IR quaternion to glTF.
///
/// ```
/// assert_eq!(kiln_io::conv::quat_b2g([0.0, 0.0, 1.0, 0.0]), [0.0, 1.0, -0.0, 0.0]);
/// ```
pub fn quat_b2g(q: Quat) -> [f64; 4] {
    [q[0], q[2], -q[1], q[3]]
}

/// Scale (axis swap, same both ways).
///
/// ```
/// assert_eq!(kiln_io::conv::scale_swap([1.0, 2.0, 3.0]), [1.0, 3.0, 2.0]);
/// ```
pub fn scale_swap(s: [f32; 3]) -> [f32; 3] {
    [s[0], s[2], s[1]]
}

pub(crate) fn rotate(q: Quat, v: [f64; 3]) -> [f64; 3] {
    let m = math::quat_to_mat3(q);
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

fn f64x3(v: [f32; 3]) -> [f64; 3] {
    v.map(|x| x as f64)
}

/// Rotation part of a glTF node in IR space (`cl`: the node is a camera/light; `pcl`: its parent is).
pub(crate) fn quat_node_g2b(q: [f64; 4], cl: bool, pcl: bool) -> Quat {
    let mut q = quat_g2b(q);
    if cl {
        q = math::quat_mul(q, RX90);
    }
    if pcl {
        q = math::quat_mul(RXM90, q);
    }
    q
}

/// Inverse of [`quat_node_g2b`].
pub(crate) fn quat_node_b2g(q: Quat, cl: bool, pcl: bool) -> [f64; 4] {
    let mut q = q;
    if pcl {
        q = math::quat_mul(RX90, q);
    }
    if cl {
        q = math::quat_mul(q, RXM90);
    }
    quat_b2g(q)
}

pub(crate) fn pos_node_g2b(t: [f32; 3], pcl: bool) -> [f32; 3] {
    let p = pos_g2b(t);
    if pcl {
        rotate(RXM90, f64x3(p)).map(|x| x as f32)
    } else {
        p
    }
}

pub(crate) fn pos_node_b2g(p: [f32; 3], pcl: bool) -> [f32; 3] {
    let p = if pcl {
        rotate(RX90, f64x3(p)).map(|x| x as f32)
    } else {
        p
    };
    pos_b2g(p)
}

/// Quaternion to IR Euler (rad), snapping conversion noise: a component within 2e-5° of a value with
/// at most 4 decimals in degrees is set to that value.
///
/// ```
/// let e = kiln_io::conv::euler_snapped(kiln_ir::math::euler_to_quat([0.0, 0.0, 55f64.to_radians()]));
/// assert_eq!(e, [0.0, 0.0, 55f32.to_radians()]);
/// ```
pub fn euler_snapped(q: Quat) -> [f32; 3] {
    math::quat_to_euler(q).map(|r| {
        let deg = r.to_degrees();
        let s = (deg * 1e4).round() / 1e4;
        if (deg - s).abs() < 2e-5 {
            s.to_radians() as f32
        } else {
            r as f32
        }
    })
}

/// Snap f32 conversion noise: |x| < 1e-6 -> 0, else the shortest decimal (<= 5 places) within
/// 1e-6 relative. Positions and scales only; mesh data is never touched.
///
/// ```
/// use kiln_io::conv::snap;
/// assert_eq!((snap(0.17999995), snap(2.0384434e-8), snap(0.99999994), snap(1.0000049)), (0.18, 0.0, 1.0, 1.0000049));
/// ```
pub fn snap(x: f32) -> f32 {
    if x.abs() < 1e-6 {
        return 0.0;
    }
    let xd = x as f64;
    for d in 0..=5 {
        let p = 10f64.powi(d);
        let r = (xd * p).round() / p;
        if (xd - r).abs() <= 1e-6 * xd.abs().max(1.0) {
            return r as f32;
        }
    }
    x
}

/// glTF node TRS to an IR transform.
///
/// ```
/// let xf = kiln_io::conv::trs_to_ir([0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 2.0, 3.0], false, false);
/// assert_eq!((xf.pos, xf.scale), ([0.0, 0.0, 1.0], [1.0, 3.0, 2.0]));
/// ```
pub fn trs_to_ir(t: [f32; 3], r: [f32; 4], s: [f32; 3], cl: bool, pcl: bool) -> Transform {
    let q = quat_node_g2b(r.map(|x| x as f64), cl, pcl);
    // a mesh in whole numbers has a size of some hundredths of a millimetre, of which rounding would take a part one sees
    let size = |x: f32| if x.abs() < 0.01 { x } else { snap(x) };
    Transform {
        pos: pos_node_g2b(t, pcl).map(snap),
        rot: euler_snapped(q),
        scale: scale_swap(s).map(size),
    }
}

/// IR transform to glTF node TRS (inverse of [`trs_to_ir`]).
///
/// ```
/// use kiln_io::conv::*;
/// let xf = trs_to_ir([0.5, 1.0, -2.0], [0.0, 0.38268343, 0.0, 0.9238795], [1.0, 1.0, 1.0], true, false);
/// let (t, r, _) = ir_to_trs(&xf, true, false);
/// assert!((t[2] + 2.0).abs() < 1e-6 && (r[1].abs() - 0.38268343).abs() < 1e-6);
/// ```
pub fn ir_to_trs(xf: &Transform, cl: bool, pcl: bool) -> ([f32; 3], [f32; 4], [f32; 3]) {
    let q = quat_node_b2g(math::euler_to_quat(f64x3(xf.rot)), cl, pcl);
    let q = math::quat_normalize(q);
    let q = if q[3] < 0.0 { q.map(|x| -x) } else { q };
    (
        pos_node_b2g(xf.pos, pcl),
        q.map(|x| x as f32),
        scale_swap(xf.scale),
    )
}

/// glTF column-major matrix (16 floats) to an IR-space row-major matrix: `C M C^-1`.
///
/// ```
/// let m = kiln_io::conv::mat_g2b(&[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 5.0, 0.0, 1.0]);
/// assert_eq!(m[2][3], 5.0);
/// ```
pub fn mat_g2b(m: &[f32; 16]) -> Mat4 {
    let mut r = [[0.0; 4]; 4];
    for (i, row) in r.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = m[j * 4 + i] as f64;
        }
    }
    let c: Mat4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let ct: Mat4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    math::mat4_mul(&math::mat4_mul(&c, &r), &ct)
}

/// IR row-major matrix to a glTF column-major matrix: `C^-1 M C`.
///
/// ```
/// use kiln_io::conv::*;
/// let g = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 2.0, 3.0, 1.0];
/// assert_eq!(mat_b2g(&mat_g2b(&g)), g);
/// ```
pub fn mat_b2g(m: &Mat4) -> [f32; 16] {
    let c: Mat4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let ct: Mat4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let r = math::mat4_mul(&math::mat4_mul(&ct, m), &c);
    let mut out = [0.0f32; 16];
    for i in 0..4 {
        for j in 0..4 {
            out[j * 4 + i] = r[i][j] as f32;
        }
    }
    out
}

/// glTF point/spot intensity (cd) to Blender watts (exporter `SPEC` mode).
///
/// ```
/// let w = kiln_io::conv::cd_to_w(kiln_io::conv::w_to_cd(1000.0));
/// assert!((w - 1000.0).abs() < 1e-3);
/// ```
pub fn cd_to_w(cd: f32) -> f32 {
    (cd as f64 * 4.0 * PI / 683.0) as f32
}

/// Blender watts to glTF candela.
///
/// ```
/// assert!((kiln_io::conv::w_to_cd(4.0 * std::f32::consts::PI) - 683.0).abs() < 1e-3);
/// ```
pub fn w_to_cd(w: f32) -> f32 {
    (w as f64 / (4.0 * PI) * 683.0) as f32
}

/// Focal length (mm) from a glTF vertical FOV, for a sensor fitted like Blender's `AUTO`.
///
/// ```
/// let lens = kiln_io::conv::yfov_to_lens(0.39959652046304894, 16.0 / 9.0, 36.0);
/// assert!((lens - 50.0).abs() < 1e-3);
/// ```
pub fn yfov_to_lens(yfov: f32, aspect: f32, sensor: f32) -> f32 {
    let t = (yfov as f64 / 2.0).tan();
    let a = if aspect >= 1.0 { aspect as f64 } else { 1.0 };
    (sensor as f64 / 2.0 / (a * t)) as f32
}

/// Whether the sensor spans the frame's width, as Blender fits it (`BKE_camera_sensor_fit`): `Auto` fits the
/// larger side, so a portrait frame is fitted by its height.
///
/// ```
/// use kiln_ir::SensorFit;
/// assert!(kiln_io::conv::fits_width(SensorFit::Auto, 16.0 / 9.0));
/// assert!(!kiln_io::conv::fits_width(SensorFit::Auto, 9.0 / 16.0));
/// assert!(kiln_io::conv::fits_width(SensorFit::Horizontal, 9.0 / 16.0));
/// ```
pub fn fits_width(fit: kiln_ir::SensorFit, aspect: f32) -> bool {
    match fit {
        kiln_ir::SensorFit::Horizontal => true,
        kiln_ir::SensorFit::Vertical => false,
        kiln_ir::SensorFit::Auto => aspect >= 1.0,
    }
}

/// glTF vertical FOV of a perspective camera as Blender frames it (`BKE_camera_params_compute_viewplane`): the
/// sensor size is `sensor_height` for a `Vertical` fit and `sensor` (the width) otherwise, and it spans the side
/// that [`fits_width`] picks. A 9:16 short with `fit=vertical sensor_height=24` gets `2 atan(12 / lens)`.
///
/// ```
/// use kiln_ir::{Camera, SensorFit};
/// let mut c = Camera { lens: 50.0, ..Camera::default() };
/// let auto = kiln_io::conv::camera_yfov(&c, 16.0 / 9.0);
/// assert_eq!(auto, kiln_io::conv::lens_to_yfov(50.0, 16.0 / 9.0, 36.0));
/// c.fit = SensorFit::Vertical;
/// let v = kiln_io::conv::camera_yfov(&c, 9.0 / 16.0);
/// assert!((v - 2.0 * (12.0f32 / 50.0).atan()).abs() < 1e-6);
/// c.fit = SensorFit::Horizontal;
/// let h = kiln_io::conv::camera_yfov(&c, 9.0 / 16.0);
/// assert!(((h / 2.0).tan() - 18.0 / 50.0 * 16.0 / 9.0).abs() < 1e-5);
/// ```
pub fn camera_yfov(c: &kiln_ir::Camera, aspect: f32) -> f32 {
    let size = if c.fit == kiln_ir::SensorFit::Vertical { c.sensor_height } else { c.sensor } as f64;
    let half = size / 2.0 / (c.lens.max(1e-3) as f64);
    let tan_y = if fits_width(c.fit, aspect) { half / aspect.max(1e-6) as f64 } else { half };
    (2.0 * tan_y.atan()) as f32
}

/// glTF `xmag` / `ymag` of an orthographic camera: `ortho_scale` spans the side [`fits_width`] picks.
///
/// ```
/// use kiln_ir::{Camera, SensorFit};
/// let c = Camera { ortho_scale: 6.0, fit: SensorFit::Vertical, ..Camera::default() };
/// assert_eq!(kiln_io::conv::ortho_mag(&c, 16.0 / 9.0), [3.0 * 16.0 / 9.0, 3.0]);
/// ```
pub fn ortho_mag(c: &kiln_ir::Camera, aspect: f32) -> [f32; 2] {
    let h = c.ortho_scale / 2.0;
    if fits_width(c.fit, aspect) {
        [h, h / aspect.max(1e-6)]
    } else {
        [h * aspect, h]
    }
}

/// glTF vertical FOV from a focal length (inverse of [`yfov_to_lens`]).
///
/// ```
/// let y = kiln_io::conv::lens_to_yfov(50.0, 16.0 / 9.0, 36.0);
/// assert!((y - 0.39959652).abs() < 1e-6);
/// ```
pub fn lens_to_yfov(lens: f32, aspect: f32, sensor: f32) -> f32 {
    let a = if aspect >= 1.0 { aspect as f64 } else { 1.0 };
    (2.0 * (sensor as f64 / 2.0 / lens as f64 / a).atan()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_roundtrip_with_corrections() {
        for (cl, pcl) in [(false, false), (true, false), (false, true), (true, true)] {
            let q = math::quat_normalize([0.3, -0.2, 0.5, 0.8]).map(|x| x as f32);
            let xf = trs_to_ir([1.0, 2.0, 3.0], q, [1.0, 2.0, 3.0], cl, pcl);
            let (t, r, s) = ir_to_trs(&xf, cl, pcl);
            assert!(
                (0..3).all(|i| (t[i] - [1.0, 2.0, 3.0][i]).abs() < 1e-5),
                "{t:?}"
            );
            let dot: f32 = (0..4).map(|i| r[i] * q[i]).sum();
            assert!((dot.abs() - 1.0).abs() < 1e-6);
            assert_eq!(s, [1.0, 2.0, 3.0]);
        }
    }
}

//! glTF animation playback math: keyframe sampling (step / linear / cubic spline, quaternion slerp),
//! node TRS and hierarchy world matrices. Pure CPU code; the GPU only receives the results.

use jolteon_ir::{Mat4, Vec3};

/// Keyframe interpolation (glTF `sampler.interpolation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interp {
    Step,
    Linear,
    /// Hermite spline; each key stores `[in-tangent, value, out-tangent]`.
    CubicSpline,
}

/// One keyframe track.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// Key times in seconds, ascending.
    pub times: Vec<f32>,
    /// `width` floats per key (`3 * width` for cubic spline).
    pub values: Vec<f32>,
    /// Floats per sampled value (3 translation / scale, 4 rotation, N morph weights).
    pub width: usize,
    pub interp: Interp,
    /// Values are unit quaternions `[x, y, z, w]` (slerp, renormalize).
    pub quat: bool,
}

impl Track {
    fn key(&self, i: usize) -> &[f32] {
        let w = self.width;
        match self.interp {
            Interp::CubicSpline => &self.values[(3 * i + 1) * w..(3 * i + 2) * w],
            _ => &self.values[i * w..(i + 1) * w],
        }
    }

    fn tangent(&self, i: usize, out_tangent: bool) -> &[f32] {
        let w = self.width;
        let k = 3 * i + if out_tangent { 2 } else { 0 };
        &self.values[k * w..(k + 1) * w]
    }

    /// Time range covered by the keys.
    ///
    /// ```
    /// use kiln_render::anim::{Interp, Track};
    /// let t = Track { times: vec![0.5, 2.0], values: vec![0.0, 1.0], width: 1, interp: Interp::Linear, quat: false };
    /// assert_eq!(t.range(), (0.5, 2.0));
    /// ```
    pub fn range(&self) -> (f32, f32) {
        (
            self.times.first().copied().unwrap_or(0.0),
            self.times.last().copied().unwrap_or(0.0),
        )
    }

    /// Sample at `t` seconds into `out` (`width` floats). Times outside the keys clamp to the end keys.
    ///
    /// ```
    /// use kiln_render::anim::{Interp, Track};
    /// let t = Track { times: vec![0.0, 1.0], values: vec![0.0, 10.0], width: 1, interp: Interp::Linear, quat: false };
    /// let mut v = [0.0];
    /// t.sample(0.25, &mut v);
    /// assert_eq!(v[0], 2.5);
    /// ```
    pub fn sample(&self, t: f32, out: &mut [f32]) {
        let n = self.times.len();
        let w = self.width;
        if n == 0 || out.len() < w {
            return;
        }
        if n == 1 || t <= self.times[0] {
            out[..w].copy_from_slice(self.key(0));
            return;
        }
        if t >= self.times[n - 1] {
            out[..w].copy_from_slice(self.key(n - 1));
            return;
        }
        let i = self
            .times
            .partition_point(|&k| k <= t)
            .saturating_sub(1)
            .min(n - 2);
        let (t0, t1) = (self.times[i], self.times[i + 1]);
        let dt = t1 - t0;
        let u = if dt > 0.0 {
            ((t - t0) / dt).clamp(0.0, 1.0)
        } else {
            0.0
        };
        match self.interp {
            Interp::Step => out[..w].copy_from_slice(self.key(i)),
            Interp::Linear => {
                let (a, b) = (self.key(i), self.key(i + 1));
                if self.quat && w == 4 {
                    let q = slerp([a[0], a[1], a[2], a[3]], [b[0], b[1], b[2], b[3]], u);
                    out[..4].copy_from_slice(&q);
                } else {
                    for k in 0..w {
                        out[k] = a[k] + (b[k] - a[k]) * u;
                    }
                }
            }
            Interp::CubicSpline => {
                let (p0, m0, p1, m1) = (
                    self.key(i),
                    self.tangent(i, true),
                    self.key(i + 1),
                    self.tangent(i + 1, false),
                );
                let (u2, u3) = (u * u, u * u * u);
                let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
                let h10 = u3 - 2.0 * u2 + u;
                let h01 = -2.0 * u3 + 3.0 * u2;
                let h11 = u3 - u2;
                for k in 0..w {
                    out[k] = h00 * p0[k] + h10 * dt * m0[k] + h01 * p1[k] + h11 * dt * m1[k];
                }
                if self.quat && w == 4 {
                    let q = normalize_quat([out[0], out[1], out[2], out[3]]);
                    out[..4].copy_from_slice(&q);
                }
            }
        }
    }
}

/// Unit quaternion (identity for a zero quaternion).
///
/// ```
/// assert_eq!(kiln_render::anim::normalize_quat([0.0, 0.0, 0.0, 2.0]), [0.0, 0.0, 0.0, 1.0]);
/// ```
pub fn normalize_quat(q: [f32; 4]) -> [f32; 4] {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l > 1e-12 {
        [q[0] / l, q[1] / l, q[2] / l, q[3] / l]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Shortest-path spherical interpolation of unit quaternions `[x, y, z, w]`.
///
/// ```
/// let a = [0.0, 0.0, 0.0, 1.0];
/// let b = [0.0, 0.0, 1.0, 0.0]; // 180 degrees about Z
/// let h = kiln_render::anim::slerp(a, b, 0.5);
/// assert!((h[2] - 0.70710677).abs() < 1e-5 && (h[3] - 0.70710677).abs() < 1e-5);
/// ```
pub fn slerp(a: [f32; 4], b: [f32; 4], u: f32) -> [f32; 4] {
    let mut b = b;
    let mut d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if d < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
        d = -d;
    }
    if d > 0.9995 {
        return normalize_quat([
            a[0] + (b[0] - a[0]) * u,
            a[1] + (b[1] - a[1]) * u,
            a[2] + (b[2] - a[2]) * u,
            a[3] + (b[3] - a[3]) * u,
        ]);
    }
    let th = d.clamp(-1.0, 1.0).acos();
    let s = th.sin();
    let (wa, wb) = (((1.0 - u) * th).sin() / s, (u * th).sin() / s);
    [
        wa * a[0] + wb * b[0],
        wa * a[1] + wb * b[1],
        wa * a[2] + wb * b[2],
        wa * a[3] + wb * b[3],
    ]
}

/// Local transform of a node: decomposed TRS (animatable) or a fixed matrix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NodeLocal {
    Trs {
        t: [f32; 3],
        r: [f32; 4],
        s: [f32; 3],
    },
    Matrix(Mat4),
}

impl NodeLocal {
    /// `T * R * S` (same composition as Jolteon's glTF loader).
    ///
    /// ```
    /// use kiln_render::anim::NodeLocal;
    /// let m = NodeLocal::Trs { t: [1.0, 2.0, 3.0], r: [0.0, 0.0, 0.0, 1.0], s: [1.0; 3] }.matrix();
    /// assert_eq!(m.cols[3], [1.0, 2.0, 3.0, 1.0]);
    /// ```
    pub fn matrix(&self) -> Mat4 {
        match *self {
            NodeLocal::Trs { t, r, s } => {
                Mat4::from_translation(Vec3::from_array(t))
                    * Mat4::from_quat(r)
                    * Mat4::from_scale(Vec3::from_array(s))
            }
            NodeLocal::Matrix(m) => m,
        }
    }
}

/// Node hierarchy with parents-first evaluation order.
#[derive(Clone, Debug, Default)]
pub struct NodeGraph {
    pub parent: Vec<Option<usize>>,
    /// Every node, parents before children.
    pub order: Vec<usize>,
}

impl NodeGraph {
    /// Build from each node's children list. Nodes reachable twice keep their first parent.
    ///
    /// ```
    /// let g = kiln_render::anim::NodeGraph::from_children(&[vec![1], vec![], vec![0]]);
    /// assert_eq!(g.parent, vec![Some(2), Some(0), None]);
    /// assert_eq!(g.order, vec![2, 0, 1]);
    /// ```
    pub fn from_children(children: &[Vec<usize>]) -> Self {
        let n = children.len();
        let mut parent = vec![None; n];
        for (p, cs) in children.iter().enumerate() {
            for &c in cs {
                if c < n && parent[c].is_none() && c != p {
                    parent[c] = Some(p);
                }
            }
        }
        let mut order = Vec::with_capacity(n);
        let mut seen = vec![false; n];
        let mut stack: Vec<usize> = (0..n).rev().filter(|&i| parent[i].is_none()).collect();
        while let Some(i) = stack.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            order.push(i);
            for &c in children[i].iter().rev() {
                if c < n && parent[c] == Some(i) && !seen[c] {
                    stack.push(c);
                }
            }
        }
        Self { parent, order }
    }

    /// World matrices (`root * ... * local`) for every node reached from a root.
    ///
    /// ```
    /// use kiln_render::anim::{NodeGraph, NodeLocal};
    /// let g = NodeGraph::from_children(&[vec![1], vec![]]);
    /// let t = |x: f32| NodeLocal::Trs { t: [x, 0.0, 0.0], r: [0.0, 0.0, 0.0, 1.0], s: [1.0; 3] };
    /// let mut world = Vec::new();
    /// g.world(&[t(1.0), t(2.0)], &mut world);
    /// assert_eq!(world[1].cols[3][0], 3.0);
    /// ```
    pub fn world(&self, local: &[NodeLocal], out: &mut Vec<Mat4>) {
        out.clear();
        out.resize(local.len(), Mat4::IDENTITY);
        for &i in &self.order {
            let l = local[i].matrix();
            out[i] = match self.parent[i] {
                Some(p) => out[p] * l,
                None => l,
            };
        }
    }

    /// `marked` plus every descendant of a marked node.
    ///
    /// ```
    /// let g = kiln_render::anim::NodeGraph::from_children(&[vec![1], vec![], vec![]]);
    /// assert_eq!(g.with_descendants(&[true, false, false]), vec![true, true, false]);
    /// ```
    pub fn with_descendants(&self, marked: &[bool]) -> Vec<bool> {
        let mut out = marked.to_vec();
        out.resize(self.parent.len(), false);
        for &i in &self.order {
            if let Some(p) = self.parent[i] {
                if out[p] {
                    out[i] = true;
                }
            }
        }
        out
    }
}

/// The 3 rows of a 3x4 affine matrix (what the GPU skinning kernel reads per joint).
///
/// ```
/// let rows = kiln_render::anim::affine_rows(&jolteon_ir::Mat4::from_translation(jolteon_ir::Vec3::new(1.0, 2.0, 3.0)));
/// assert_eq!(rows[0], [1.0, 0.0, 0.0, 1.0]);
/// assert_eq!(rows[2], [0.0, 0.0, 1.0, 3.0]);
/// ```
pub fn affine_rows(m: &Mat4) -> [[f32; 4]; 3] {
    let c = m.cols;
    [
        [c[0][0], c[1][0], c[2][0], c[3][0]],
        [c[0][1], c[1][1], c[2][1], c[3][1]],
        [c[0][2], c[1][2], c[2][2], c[3][2]],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(interp: Interp, times: &[f32], values: &[f32], width: usize, quat: bool) -> Track {
        Track {
            times: times.to_vec(),
            values: values.to_vec(),
            width,
            interp,
            quat,
        }
    }

    #[test]
    fn step_holds_previous_key() {
        let t = track(Interp::Step, &[0.0, 1.0, 2.0], &[1.0, 2.0, 3.0], 1, false);
        let mut v = [0.0];
        t.sample(1.99, &mut v);
        assert_eq!(v[0], 2.0);
        t.sample(2.0, &mut v);
        assert_eq!(v[0], 3.0);
        t.sample(-5.0, &mut v);
        assert_eq!(v[0], 1.0);
    }

    #[test]
    fn linear_vec3_and_clamp() {
        let t = track(
            Interp::Linear,
            &[1.0, 3.0],
            &[0.0, 0.0, 0.0, 2.0, 4.0, 6.0],
            3,
            false,
        );
        let mut v = [0.0; 3];
        t.sample(2.0, &mut v);
        assert_eq!(v, [1.0, 2.0, 3.0]);
        t.sample(10.0, &mut v);
        assert_eq!(v, [2.0, 4.0, 6.0]);
    }

    #[test]
    fn cubic_spline_hits_keys_and_uses_tangents() {
        // keys: [in, value, out] per key, width 1; zero tangents -> smoothstep between values
        let t = track(
            Interp::CubicSpline,
            &[0.0, 1.0],
            &[0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            1,
            false,
        );
        let mut v = [0.0];
        t.sample(0.0, &mut v);
        assert_eq!(v[0], 0.0);
        t.sample(1.0, &mut v);
        assert_eq!(v[0], 1.0);
        t.sample(0.5, &mut v);
        assert!((v[0] - 0.5).abs() < 1e-6);
        t.sample(0.25, &mut v);
        assert!((v[0] - 0.15625).abs() < 1e-6);
        // out-tangent 1 on key 0 bends the curve up near the start
        let t2 = track(
            Interp::CubicSpline,
            &[0.0, 1.0],
            &[0.0, 0.0, 4.0, 0.0, 1.0, 0.0],
            1,
            false,
        );
        t2.sample(0.25, &mut v);
        assert!(v[0] > 0.15625 + 0.1);
    }

    #[test]
    fn slerp_takes_short_path_and_stays_unit() {
        let a = [0.0, 0.0, 0.0, 1.0];
        let b = [0.0, 0.0, 0.0, -1.0]; // same rotation, opposite sign
        let q = slerp(a, b, 0.5);
        assert!((q[3].abs() - 1.0).abs() < 1e-6);
        let c = [0.0, (0.5f32).sin(), 0.0, (0.5f32).cos()];
        let h = slerp(a, c, 0.5);
        let n = (h[0] * h[0] + h[1] * h[1] + h[2] * h[2] + h[3] * h[3]).sqrt();
        assert!((n - 1.0).abs() < 1e-5);
        assert!((h[1] - (0.25f32).sin()).abs() < 1e-5);
    }

    #[test]
    fn linear_rotation_track_slerps() {
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let t = track(
            Interp::Linear,
            &[0.0, 1.0],
            &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, s, s],
            4,
            true,
        );
        let mut q = [0.0; 4];
        t.sample(0.5, &mut q);
        let expect = (std::f32::consts::FRAC_PI_8).sin();
        assert!((q[2] - expect).abs() < 1e-5, "{q:?}");
    }

    #[test]
    fn world_matrices_compose_parent_first() {
        let g = NodeGraph::from_children(&[vec![], vec![0]]);
        assert_eq!(g.order, vec![1, 0]);
        let rot = NodeLocal::Trs {
            t: [0.0; 3],
            r: [
                0.0,
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
                std::f32::consts::FRAC_1_SQRT_2,
            ],
            s: [1.0; 3],
        };
        let child = NodeLocal::Trs {
            t: [1.0, 0.0, 0.0],
            r: [0.0, 0.0, 0.0, 1.0],
            s: [2.0; 3],
        };
        let mut w = Vec::new();
        g.world(&[child, rot], &mut w);
        let p = w[0].transform_point(Vec3::ZERO);
        assert!((p.x).abs() < 1e-6 && (p.y - 1.0).abs() < 1e-6, "{p:?}");
        let rows = affine_rows(&w[0]);
        assert!((rows[1][3] - 1.0).abs() < 1e-6);
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later
// Port of Blender's standard IK solver (intern/iksolver: IK_QJacobian, IK_QJacobianSolver,
// IK_QSegment, IK_QTask), Copyright 2001-2002 NaN Holding BV, Blender Authors, GPL-2.0-or-later.
// Kiln as a whole is GPL-3.0-or-later.

//! Blender's default ("Standard") IK: a damped Jacobian solver (SDLS) over a chain of spherical
//! segments, in double precision. Only unlimited, unlocked spherical joints for now.

use crate::bmath::{M3, V3};

/// `IK_STRETCH_STIFF_EPS` (a float constant in Blender).
pub const STRETCH_STIFF_EPS: f64 = 0.01f32 as f64;

/// Row-major 3×3 (mathematical `m[row][col]`), f64.
type D3 = [[f64; 3]; 3];
type DV = [f64; 3];

const EPS: f64 = 1e-20;

fn fuzzy_zero(x: f64) -> bool {
    x.abs() < EPS
}

fn d3_from(m: &M3) -> D3 {
    let mut d = [[0.0; 3]; 3];
    for (c, col) in m.iter().enumerate() {
        for (r, x) in col.iter().enumerate() {
            d[r][c] = *x as f64;
        }
    }
    d
}

fn d3_to(d: &D3) -> M3 {
    let mut m = [[0.0f32; 3]; 3];
    for (r, row) in d.iter().enumerate() {
        for (c, x) in row.iter().enumerate() {
            m[c][r] = *x as f32;
        }
    }
    m
}

fn mm(a: &D3, b: &D3) -> D3 {
    let mut o = [[0.0; 3]; 3];
    for (r, orow) in o.iter_mut().enumerate() {
        for (c, x) in orow.iter_mut().enumerate() {
            *x = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    o
}

fn mv(a: &D3, v: DV) -> DV {
    [
        a[0][0] * v[0] + a[0][1] * v[1] + a[0][2] * v[2],
        a[1][0] * v[0] + a[1][1] * v[1] + a[1][2] * v[2],
        a[2][0] * v[0] + a[2][1] * v[1] + a[2][2] * v[2],
    ]
}

fn tr(a: &D3) -> D3 {
    let mut o = [[0.0; 3]; 3];
    for (r, row) in a.iter().enumerate() {
        for (c, x) in row.iter().enumerate() {
            o[c][r] = *x;
        }
    }
    o
}

fn inv(a: &D3) -> D3 {
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
        - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    let i = 1.0 / det;
    [
        [
            (a[1][1] * a[2][2] - a[1][2] * a[2][1]) * i,
            (a[0][2] * a[2][1] - a[0][1] * a[2][2]) * i,
            (a[0][1] * a[1][2] - a[0][2] * a[1][1]) * i,
        ],
        [
            (a[1][2] * a[2][0] - a[1][0] * a[2][2]) * i,
            (a[0][0] * a[2][2] - a[0][2] * a[2][0]) * i,
            (a[0][2] * a[1][0] - a[0][0] * a[1][2]) * i,
        ],
        [
            (a[1][0] * a[2][1] - a[1][1] * a[2][0]) * i,
            (a[0][1] * a[2][0] - a[0][0] * a[2][1]) * i,
            (a[0][0] * a[1][1] - a[0][1] * a[1][0]) * i,
        ],
    ]
}

fn col(a: &D3, c: usize) -> DV {
    [a[0][c], a[1][c], a[2][c]]
}

fn vadd(a: DV, b: DV) -> DV {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn vsub(a: DV, b: DV) -> DV {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn vmul(a: DV, f: f64) -> DV {
    [a[0] * f, a[1] * f, a[2] * f]
}

fn vdot(a: DV, b: DV) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn vcross(a: DV, b: DV) -> DV {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn vnorm(a: DV) -> f64 {
    vdot(a, a).sqrt()
}

/// IK_Math `normalize`: zero for a (fuzzy) zero vector.
fn vnormalize(a: DV) -> DV {
    let l = vnorm(a);
    if fuzzy_zero(l) {
        [0.0; 3]
    } else {
        vmul(a, 1.0 / l)
    }
}

fn dv(v: V3) -> DV {
    [v[0] as f64, v[1] as f64, v[2] as f64]
}

/// A chain segment as `IK_SetTransform` receives it (Blender matrices, column layout).
#[derive(Clone, Copy, Debug)]
pub struct SegmentDef {
    pub start: V3,
    pub rest_basis: M3,
    pub basis: M3,
    pub length: f32,
    /// Per-axis DoF weight (`1 − stiffness`).
    pub weight: [f64; 3],
}

struct Seg {
    start: DV,
    rest: D3,
    basis: D3,
    orig_basis: D3,
    new_basis: D3,
    translation: DV,
    max_ext: f64,
    weight: [f64; 3],
    gstart: DV,
    glin: D3,
    gpos: DV,
}

/// Affine with linear part and translation.
#[derive(Clone, Copy)]
struct Aff {
    lin: D3,
    t: DV,
}

fn update_transform(segs: &mut [Seg], root: &Aff) {
    let mut g = *root;
    for s in segs.iter_mut() {
        s.gstart = vadd(g.t, mv(&g.lin, s.start));
        s.glin = mm(&mm(&g.lin, &s.rest), &s.basis);
        s.gpos = vadd(s.gstart, mv(&s.glin, s.translation));
        g = Aff {
            lin: s.glin,
            t: s.gpos,
        };
    }
}

/// Thin SVD by one-sided Jacobi of `a` (rows ≥ cols), column-major `a[c][r]`.
/// Returns (U rows×cols as `u[c][r]`, singular values, V cols×cols as `v[c][r]`).
#[allow(clippy::type_complexity)]
fn svd_thin(mut a: Vec<Vec<f64>>) -> (Vec<Vec<f64>>, Vec<f64>, Vec<Vec<f64>>) {
    let n = a.len();
    let mut v: Vec<Vec<f64>> = (0..n)
        .map(|c| (0..n).map(|r| if r == c { 1.0 } else { 0.0 }).collect())
        .collect();
    for _sweep in 0..80 {
        let mut off = 0.0f64;
        for p in 0..n {
            for q in p + 1..n {
                let alpha: f64 = a[p].iter().map(|x| x * x).sum();
                let beta: f64 = a[q].iter().map(|x| x * x).sum();
                let gamma: f64 = a[p].iter().zip(&a[q]).map(|(x, y)| x * y).sum();
                if gamma == 0.0 {
                    continue;
                }
                let scale = (alpha * beta).sqrt();
                if scale > 0.0 {
                    off = off.max(gamma.abs() / scale);
                }
                if gamma.abs() <= 1e-300 || (scale > 0.0 && gamma.abs() / scale < 1e-16) {
                    continue;
                }
                let zeta = (beta - alpha) / (2.0 * gamma);
                let t = zeta.signum() / (zeta.abs() + (1.0 + zeta * zeta).sqrt());
                let t = if zeta == 0.0 { 1.0 } else { t };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = c * t;
                for r in 0..a[p].len() {
                    let (x, y) = (a[p][r], a[q][r]);
                    a[p][r] = c * x - s * y;
                    a[q][r] = s * x + c * y;
                }
                for r in 0..n {
                    let (x, y) = (v[p][r], v[q][r]);
                    v[p][r] = c * x - s * y;
                    v[q][r] = s * x + c * y;
                }
            }
        }
        if off < 1e-15 {
            break;
        }
    }
    let w: Vec<f64> = a
        .iter()
        .map(|c| c.iter().map(|x| x * x).sum::<f64>().sqrt())
        .collect();
    let u: Vec<Vec<f64>> = a
        .iter()
        .zip(&w)
        .map(|(c, s)| {
            if *s > 0.0 {
                c.iter().map(|x| x / s).collect()
            } else {
                vec![0.0; c.len()]
            }
        })
        .collect();
    // Sort descending like Eigen (only affects summation order).
    let mut idx: Vec<usize> = (0..n).collect();
    idx.sort_by(|&i, &j| w[j].total_cmp(&w[i]));
    (
        idx.iter().map(|&i| u[i].clone()).collect(),
        idx.iter().map(|&i| w[i]).collect(),
        idx.iter().map(|&i| v[i].clone()).collect(),
    )
}

/// `IK_QJacobian` with SDLS inversion. `jac[row][dof]`.
struct Jacobian {
    dof: usize,
    task: usize,
    jac: Vec<Vec<f64>>,
    beta: Vec<f64>,
    weight: Vec<f64>,
    weight_sqrt: Vec<f64>,
    d_theta: Vec<f64>,
    norm_weight: Vec<f64>,
}

impl Jacobian {
    fn new(dof: usize, task: usize) -> Jacobian {
        Jacobian {
            dof,
            task,
            jac: vec![vec![0.0; dof]; task],
            beta: vec![0.0; task],
            weight: vec![1.0; dof],
            weight_sqrt: vec![1.0; dof],
            d_theta: vec![0.0; dof],
            norm_weight: vec![0.0; dof],
        }
    }

    fn set_betas(&mut self, id: usize, v: DV) {
        self.beta[id..id + 3].copy_from_slice(&v);
    }

    fn set_derivatives(&mut self, id: usize, dof: usize, v: DV, nw: f64) {
        for k in 0..3 {
            self.jac[id + k][dof] = v[k] * self.weight_sqrt[dof];
        }
        self.norm_weight[dof] = nw;
    }

    fn invert(&mut self) {
        let (task, dof) = (self.task, self.dof);
        // svd_u: task × k (u[i][row]), svd_v: dof × k (v[i][dof]).
        let (svd_u, svd_w, svd_v) = if task >= dof {
            let a: Vec<Vec<f64>> = (0..dof)
                .map(|c| (0..task).map(|r| self.jac[r][c]).collect())
                .collect();
            svd_thin(a)
        } else {
            let a: Vec<Vec<f64>> = (0..task).map(|r| self.jac[r].clone()).collect();
            let (u, w, v) = svd_thin(a);
            (v, w, u)
        };
        self.invert_sdls(&svd_u, &svd_w, &svd_v);
    }

    fn invert_sdls(&mut self, svd_u: &[Vec<f64>], svd_w: &[f64], svd_v: &[Vec<f64>]) {
        let max_angle_change = std::f64::consts::FRAC_PI_4;
        let epsilon = 1e-10;
        let (task, dof) = (self.task, self.dof);
        self.d_theta.iter_mut().for_each(|x| *x = 0.0);
        let mut norm = vec![0.0; dof];
        for (i, nrm) in norm.iter_mut().enumerate() {
            let mut j = 0;
            while j < task {
                let n = self.jac[j][i] * self.jac[j][i]
                    + self.jac[j + 1][i] * self.jac[j + 1][i]
                    + self.jac[j + 2][i] * self.jac[j + 2][i];
                *nrm += n.sqrt();
                j += 3;
            }
        }
        let mut tmp = vec![0.0; dof];
        for (i, &w) in svd_w.iter().enumerate() {
            if w <= epsilon {
                continue;
            }
            let w_inv = 1.0 / w;
            let u = &svd_u[i];
            let mut alpha = 0.0;
            let mut nn = 0.0;
            let mut j = 0;
            while j < task {
                alpha += u[j] * self.beta[j];
                alpha += u[j + 1] * self.beta[j + 1];
                alpha += u[j + 2] * self.beta[j + 2];
                let t = u[j] * u[j] + u[j + 1] * u[j + 1] + u[j + 2] * u[j + 2];
                nn += t.sqrt();
                j += 3;
            }
            alpha *= w_inv;
            let mut m = 0.0;
            let mut max_dtheta = 0.0f64;
            for j in 0..dof {
                let v = svd_v[i][j];
                m += v.abs() * norm[j];
                tmp[j] = v * alpha;
                max_dtheta = max_dtheta.max(tmp[j].abs() * self.weight_sqrt[j]);
            }
            m *= w_inv;
            let mut gamma = max_angle_change;
            if nn < m {
                gamma *= nn / m;
            }
            let damp = if gamma < max_dtheta {
                gamma / max_dtheta
            } else {
                1.0
            };
            for j in 0..dof {
                let dofdamp = (damp / self.weight[j]).min(1.0);
                self.d_theta[j] += 0.80 * dofdamp * tmp[j];
            }
        }
        let mut max_angle = 0.0f64;
        for j in 0..dof {
            self.d_theta[j] *= self.weight[j];
            max_angle = max_angle.max(self.d_theta[j].abs());
        }
        if max_angle > max_angle_change {
            let damp = max_angle_change / (max_angle_change + max_angle);
            self.d_theta.iter_mut().for_each(|x| *x *= damp);
        }
    }

    fn angle_update_norm(&self) -> f64 {
        self.d_theta
            .iter()
            .zip(&self.norm_weight)
            .fold(0.0f64, |m, (d, w)| m.max((d * w).abs()))
    }
}

/// Rodrigues rotation (`IK_QSphericalSegment::UpdateAngle`).
fn rot_of(dq: DV) -> Option<D3> {
    let theta = vnorm(dq);
    if fuzzy_zero(theta) {
        return None;
    }
    let w = vmul(dq, 1.0 / theta);
    let (s, c) = theta.sin_cos();
    let ci = 1.0 - c;
    let (xs, ys, zs) = (w[0] * s, w[1] * s, w[2] * s);
    Some([
        [
            c + w[0] * w[0] * ci,
            -zs + w[0] * w[1] * ci,
            ys + w[0] * w[2] * ci,
        ],
        [
            zs + w[0] * w[1] * ci,
            c + w[1] * w[1] * ci,
            -xs + w[1] * w[2] * ci,
        ],
        [
            -ys + w[0] * w[2] * ci,
            xs + w[1] * w[2] * ci,
            c + w[2] * w[2] * ci,
        ],
    ])
}

/// Solve a chain (root first, tip last). `pos` = goal position and weight, `rot` = goal rotation
/// and weight, `pole` = pole position and angle (goal space). Returns the basis change per segment
/// (`IK_GetBasisChange`).
pub fn solve(
    defs: &[SegmentDef],
    pos: Option<(V3, f32)>,
    rot: Option<(M3, f32)>,
    pole: Option<(V3, f32)>,
    iterations: u32,
) -> Vec<M3> {
    let n = defs.len();
    let ident = vec![crate::bmath::UNIT3; n];
    if n == 0 || (pos.is_none() && rot.is_none()) {
        return ident;
    }
    let mut segs: Vec<Seg> = defs
        .iter()
        .map(|d| {
            let start = dv(d.start);
            let b = d3_from(&d.basis);
            Seg {
                start,
                rest: d3_from(&d.rest_basis),
                basis: b,
                orig_basis: b,
                new_basis: b,
                translation: [0.0, d.length as f64, 0.0],
                max_ext: vnorm(start) + d.length as f64,
                weight: d.weight,
                gstart: [0.0; 3],
                glin: [[0.0; 3]; 3],
                gpos: [0.0; 3],
            }
        })
        .collect();
    // Tasks: position (clamp length uses unscaled extensions) and orientation.
    let mut pos_task = pos.map(|(g, w)| {
        let clamp = segs.iter().map(|s| s.max_ext).sum::<f64>() / (2 * n) as f64;
        (dv(g), w as f64, clamp)
    });
    let mut rot_task = rot.map(|(g, w)| (d3_from(&g), w as f64));
    // Setup: weights rescaled by the total primary weight.
    let total: f64 = pos_task.map_or(0.0, |t| t.1) + rot_task.map_or(0.0, |t| t.1);
    if fuzzy_zero(total) {
        return ident;
    }
    // IK_QTask keeps sqrt(weight) and multiplies the Jacobian rows and betas by it.
    if let Some(t) = pos_task.as_mut() {
        t.1 = (t.1 / total).sqrt();
    }
    if let Some(t) = rot_task.as_mut() {
        t.1 = (t.1 / total).sqrt();
    }
    let task = 3 * (pos_task.is_some() as usize + rot_task.is_some() as usize);
    let mut jac = Jacobian::new(3 * n, task);
    for (k, s) in segs.iter().enumerate() {
        for a in 0..3 {
            jac.weight[3 * k + a] = s.weight[a];
            jac.weight_sqrt[3 * k + a] = s.weight[a].sqrt();
        }
    }
    // ComputeScale (stored as float in Blender) and Scale.
    let length: f64 = segs.iter().map(|s| s.max_ext).sum();
    let scale = if length == 0.0 { 1.0 } else { 1.0 / length } as f32 as f64;
    for s in segs.iter_mut() {
        s.start = vmul(s.start, scale);
        s.translation = vmul(s.translation, scale);
        s.max_ext *= scale;
    }
    if let Some(t) = pos_task.as_mut() {
        t.0 = vmul(t.0, scale);
        t.2 *= scale;
    }
    let mut root = Aff {
        lin: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        t: [0.0; 3],
    };
    // ConstrainPoleVector (only with a position task).
    let pole = pole.filter(|_| pos_task.is_some());
    if let (Some((pp, angle)), Some(pt)) = (pole, pos_task) {
        let goal = pt.0;
        let polegoal = vmul(dv(pp), scale);
        let angle = angle as f64;
        update_transform(&mut segs, &root);
        let rootpos = segs[0].gstart;
        let endpos = segs[n - 1].gpos;
        let rb = segs[0].glin;
        let dir = vnormalize(vsub(endpos, rootpos));
        let up = vadd(
            vmul(col(&rb, 0), angle.cos()),
            vmul(col(&rb, 2), angle.sin()),
        );
        let poledir = vnormalize(vsub(goal, rootpos));
        let poleup = vnormalize(vsub(polegoal, rootpos));
        let r0 = vnormalize(vcross(dir, up));
        let mat = [r0, vcross(r0, dir), vmul(dir, -1.0)];
        let p0 = vnormalize(vcross(poledir, poleup));
        let polemat = [p0, vcross(p0, poledir), vmul(poledir, -1.0)];
        let l = mm(&tr(&polemat), &mat);
        root = Aff {
            lin: mm(&l, &root.lin),
            t: mv(&l, root.t),
        };
    }
    for it in 0..iterations {
        update_transform(&mut segs, &root);
        let tip = &segs[n - 1];
        let mut id = 0;
        if let Some((goal, w, clamp)) = pos_task {
            let p = tip.gpos;
            let mut d = vsub(goal, p);
            let l = vnorm(d);
            if l > clamp {
                d = vmul(d, clamp / l);
            }
            jac.set_betas(id, vmul(d, w));
            for k in (0..n).rev() {
                let s = &segs[k];
                let pp = vsub(s.gstart, p);
                for a in 0..3 {
                    let axis = vmul(col(&s.glin, a), w);
                    jac.set_derivatives(id, 3 * k + a, vcross(pp, axis), 1.0);
                }
            }
            id += 3;
        }
        if let Some((goal, w)) = rot_task {
            let r = segs[n - 1].glin;
            let d = tr(&mm(&goal, &tr(&r)));
            let d_rot = vmul(
                [d[2][1] - d[1][2], d[0][2] - d[2][0], d[1][0] - d[0][1]],
                -0.5,
            );
            jac.set_betas(id, vmul(d_rot, w));
            for k in (0..n).rev() {
                for a in 0..3 {
                    let axis = vmul(col(&segs[k].glin, a), w);
                    jac.set_derivatives(id, 3 * k + a, axis, 1.0);
                }
            }
        }
        jac.invert();
        // UpdateAngles: no limits, so never locked; apply all.
        for (k, s) in segs.iter_mut().enumerate() {
            let dq = [
                jac.d_theta[3 * k],
                jac.d_theta[3 * k + 1],
                jac.d_theta[3 * k + 2],
            ];
            s.new_basis = match rot_of(dq) {
                Some(m) => mm(&s.basis, &m),
                None => s.basis,
            };
            s.basis = s.new_basis;
        }
        let norm = jac.angle_update_norm();
        if norm < 1e-3 && it > 10 {
            break;
        }
    }
    if pole.is_some() {
        let s = &mut segs[0];
        s.basis = mm(&mm(&mm(&inv(&s.rest), &root.lin), &s.rest), &s.basis);
    }
    segs.iter()
        .map(|s| d3_to(&mm(&tr(&s.orig_basis), &s.basis)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svd_reconstructs() {
        let a = vec![
            vec![1.0, 2.0, 0.5, -1.0],
            vec![0.0, 1.0, 3.0, 2.0],
            vec![2.0, -1.0, 1.0, 0.0],
        ];
        let (u, w, v) = svd_thin(a.clone());
        for c in 0..3 {
            for r in 0..4 {
                let x: f64 = (0..3).map(|k| u[k][r] * w[k] * v[k][c]).sum();
                assert!((x - a[c][r]).abs() < 1e-12);
            }
        }
        assert!(w[0] >= w[1] && w[1] >= w[2]);
    }
}

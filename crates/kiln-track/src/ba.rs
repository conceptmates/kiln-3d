//! Bundle adjustment: cameras, points, one focal length and one distortion number, all at once.
//!
//! Levenberg-Marquardt with a Cauchy loss. Each point only meets the cameras that see it, so the points are solved away first
//! (Schur complement) and one small dense system is left.

use nalgebra::{DMatrix, DVector, Matrix2x3, Matrix2x6, Matrix3, Matrix6, Matrix6x3, Rotation3, Vector2, Vector3};

/// A camera: `x = r * world + t`, looking along +z, y down.
#[derive(Clone, Copy, Debug)]
pub struct Cam {
    pub r: Matrix3<f64>,
    pub t: Vector3<f64>,
}

impl Cam {
    /// At the origin, not turned.
    pub fn still() -> Cam {
        Cam { r: Matrix3::identity(), t: Vector3::zeros() }
    }

    /// Where it stands.
    pub fn pos(&self) -> Vector3<f64> {
        -(self.r.transpose() * self.t)
    }

    fn moved(&self, w: Vector3<f64>, d: Vector3<f64>) -> Cam {
        let q = Rotation3::new(w).into_inner();
        // back to a clean rotation: thousands of small turns add up
        let r = Rotation3::from_matrix_eps(&(q * self.r), 1e-15, 4, Rotation3::from_matrix_unchecked(q * self.r));
        Cam { r: r.into_inner(), t: q * self.t + d }
    }
}

/// Focal length in pixels and the distortion number: `r' = r (1 + k r^2)` with `r` in focal lengths.
#[derive(Clone, Copy, Debug)]
pub struct Lens {
    pub f: f64,
    pub k: f64,
}

impl Lens {
    /// Pixels from the middle for a point in front of a camera.
    pub fn show(&self, p: Vector3<f64>) -> Option<Vector2<f64>> {
        if p.z <= 1e-9 {
            return None;
        }
        let (x, y) = (p.x / p.z, p.y / p.z);
        let d = 1.0 + self.k * (x * x + y * y);
        Some(Vector2::new(self.f * x * d, self.f * y * d))
    }

    /// The direction seen at `p` pixels from the middle.
    pub fn ray(&self, p: Vector2<f64>) -> Vector3<f64> {
        let q = p / self.f;
        let mut u = q;
        for _ in 0..20 {
            u = q / (1.0 + self.k * u.norm_squared()).max(0.2);
        }
        Vector3::new(u.x, u.y, 1.0)
    }
}

/// Point `pt` is seen by camera `cam` at `at`, pixels from the middle.
#[derive(Clone, Copy, Debug)]
pub struct Obs {
    pub cam: usize,
    pub pt: usize,
    pub at: Vector2<f64>,
}

/// What may change.
#[derive(Clone, Copy, Debug)]
pub struct Free {
    /// Cameras move (else they only turn, and points are directions).
    pub moves: bool,
    pub f: bool,
    pub k: bool,
    pub steps: usize,
}

/// Everything that is solved.
#[derive(Clone, Debug)]
pub struct World {
    pub cams: Vec<Cam>,
    pub pts: Vec<Vector3<f64>>,
    pub lens: Lens,
}

/// Errors of this size (pixels) and less count in full.
pub const SOFT: f64 = 1.0;
/// Pixels of error per unit of distortion: without any reason for it there is none.
const K_PRIOR: f64 = 5.0;

fn rho(e2: f64) -> (f64, f64) {
    let c = SOFT * SOFT;
    (c * (1.0 + e2 / c).ln(), 1.0 / (1.0 + e2 / c))
}

struct Lin {
    e: Vector2<f64>,
    cam: Matrix2x6<f64>,
    pt: Matrix2x3<f64>,
    lens: [Vector2<f64>; 2],
}

fn linear(c: &Cam, l: &Lens, x: Vector3<f64>, at: Vector2<f64>, moves: bool) -> Option<Lin> {
    let turned = c.r * x;
    let p = turned + c.t;
    let e = l.show(p)? - at;
    let (z, u, v) = (1.0 / p.z, p.x / p.z, p.y / p.z);
    let r2 = u * u + v * v;
    let d = 1.0 + l.k * r2;
    let cross = 2.0 * l.f * l.k * u * v;
    let (a, b) = (l.f * (d + 2.0 * l.k * u * u), l.f * (d + 2.0 * l.k * v * v));
    let j = Matrix2x3::new(a * z, cross * z, -(a * u + cross * v) * z, cross * z, b * z, -(cross * u + b * v) * z);
    // exp(w) (R x + t) + d
    let spin = j * -Matrix3::new(0.0, -p.z, p.y, p.z, 0.0, -p.x, -p.y, p.x, 0.0);
    let mut cam = Matrix2x6::zeros();
    cam.fixed_view_mut::<2, 3>(0, 0).copy_from(&spin);
    if moves {
        cam.fixed_view_mut::<2, 3>(0, 3).copy_from(&j);
    }
    let lens = [Vector2::new(u * d, v * d), Vector2::new(l.f * u * r2, l.f * v * r2)];
    Some(Lin { e, cam, pt: j * c.r, lens })
}

/// Sum of the robust errors; points behind a camera cost a lot.
fn cost(w: &World, obs: &[Obs]) -> f64 {
    let one = |o: &Obs| {
        let c = &w.cams[o.cam];
        let e2 = w.lens.show(c.r * w.pts[o.pt] + c.t).map_or(1e6, |p| (p - o.at).norm_squared());
        rho(e2).0
    };
    obs.iter().map(one).sum::<f64>() + (w.lens.k * K_PRIOR).powi(2)
}

/// Error of one sighting, pixels.
pub fn error(w: &World, o: &Obs) -> f64 {
    let c = &w.cams[o.cam];
    w.lens.show(c.r * w.pts[o.pt] + c.t).map_or(f64::INFINITY, |p| (p - o.at).norm())
}

/// The reduced system for cameras and lens, and what is needed to get the points back.
struct Reduced {
    s: DMatrix<f64>,
    g: DVector<f64>,
    back: Vec<(Matrix3<f64>, Vector3<f64>)>,
    /// Per sighting: its lines of the camera-point and lens-point blocks.
    w: Vec<Option<Matrix6x3<f64>>>,
    wl: Vec<Matrix2x3<f64>>,
}

/// Sightings by point.
fn by_point(n: usize, obs: &[Obs]) -> Vec<Vec<usize>> {
    let mut v = vec![vec![]; n];
    for (i, o) in obs.iter().enumerate() {
        v[o.pt].push(i);
    }
    v
}

fn reduce(w: &World, obs: &[Obs], of: &[Vec<usize>], free: Free, damp: f64) -> Reduced {
    let n = w.cams.len() * 6;
    let mut s = DMatrix::<f64>::zeros(n + 2, n + 2);
    let mut g = DVector::<f64>::zeros(n + 2);
    let mut back = vec![(Matrix3::zeros(), Vector3::zeros()); w.pts.len()];
    let mut ws = vec![None; obs.len()];
    let mut wls = vec![Matrix2x3::zeros(); w.pts.len()];
    let mut diag = vec![Matrix6::<f64>::zeros(); w.cams.len()];
    let use_lens = [free.f, free.k];
    for (p, list) in of.iter().enumerate() {
        let (mut v, mut gp, mut wl) = (Matrix3::<f64>::zeros(), Vector3::<f64>::zeros(), Matrix2x3::<f64>::zeros());
        for &i in list {
            let o = &obs[i];
            let Some(l) = linear(&w.cams[o.cam], &w.lens, w.pts[p], o.at, free.moves) else { continue };
            let k = rho(l.e.norm_squared()).1;
            v += k * l.pt.transpose() * l.pt;
            gp += k * l.pt.transpose() * l.e;
            let c = o.cam * 6;
            diag[o.cam] += k * l.cam.transpose() * l.cam;
            let gc = k * l.cam.transpose() * l.e;
            for a in 0..6 {
                g[c + a] += gc[a];
            }
            for (a, on) in use_lens.into_iter().enumerate().filter(|x| x.1) {
                let _ = on;
                g[n + a] += k * l.lens[a].dot(&l.e);
                for b in 0..2 {
                    if use_lens[b] {
                        s[(n + a, n + b)] += k * l.lens[a].dot(&l.lens[b]);
                    }
                }
                let x = k * l.cam.transpose() * l.lens[a];
                for b in 0..6 {
                    s[(c + b, n + a)] += x[b];
                    s[(n + a, c + b)] += x[b];
                }
                let y = k * l.lens[a].transpose() * l.pt;
                for b in 0..3 {
                    wl[(a, b)] += y[b];
                }
            }
            ws[i] = Some(k * l.cam.transpose() * l.pt);
        }
        for a in 0..3 {
            // directions (a camera that only turns) say nothing about distance
            v[(a, a)] += damp * v[(a, a)] + 1e-9 * v.trace() + 1e-12;
        }
        let Some(vi) = v.try_inverse() else { continue };
        for &i in list {
            let Some(wi) = &ws[i] else { continue };
            let ci = obs[i].cam * 6;
            let x = wi * vi;
            let gx = x * gp;
            for a in 0..6 {
                g[ci + a] -= gx[a];
            }
            for &j in list {
                let Some(wj) = &ws[j] else { continue };
                let cj = obs[j].cam * 6;
                if cj < ci {
                    continue;
                }
                let m = x * wj.transpose();
                let mut b = s.fixed_view_mut::<6, 6>(ci, cj);
                b -= m;
            }
            let m = x * wl.transpose();
            for a in 0..6 {
                for b in 0..2 {
                    s[(ci + a, n + b)] -= m[(a, b)];
                    s[(n + b, ci + a)] -= m[(a, b)];
                }
            }
        }
        let x = wl * vi;
        let (m, gx) = (x * wl.transpose(), x * gp);
        for a in 0..2 {
            g[n + a] -= gx[a];
            for b in 0..2 {
                s[(n + a, n + b)] -= m[(a, b)];
            }
        }
        back[p] = (vi, gp);
        wls[p] = wl;
    }
    for (c, d) in diag.iter().enumerate() {
        let mut b = s.fixed_view_mut::<6, 6>(c * 6, c * 6);
        b += d;
        for a in 0..6 {
            s[(c * 6 + a, c * 6 + a)] += damp * d[(a, a)] + 1e-9;
        }
    }
    // the lower half
    for c in 0..n {
        for r in 0..c {
            s[(c, r)] = s[(r, c)];
        }
    }
    if free.k {
        s[(n + 1, n + 1)] += K_PRIOR * K_PRIOR;
        g[n + 1] += K_PRIOR * K_PRIOR * w.lens.k;
    }
    for a in 0..2 {
        s[(n + a, n + a)] *= 1.0 + damp;
        s[(n + a, n + a)] += 1e-12;
    }
    // the first camera holds the world still
    let hold = |s: &mut DMatrix<f64>, g: &mut DVector<f64>, i: usize| {
        s.row_mut(i).fill(0.0);
        s.column_mut(i).fill(0.0);
        s[(i, i)] = 1.0;
        g[i] = 0.0;
    };
    (0..6).for_each(|i| hold(&mut s, &mut g, i));
    if !free.moves {
        (0..w.cams.len()).for_each(|c| (3..6).for_each(|a| hold(&mut s, &mut g, c * 6 + a)));
    }
    for (a, on) in use_lens.into_iter().enumerate() {
        if !on {
            hold(&mut s, &mut g, n + a);
        }
    }
    Reduced { s, g, back, w: ws, wl: wls }
}

/// Make the errors as small as they get. Returns the mean robust cost a sighting.
pub fn adjust(w: &mut World, obs: &[Obs], free: Free) -> f64 {
    let of = by_point(w.pts.len(), obs);
    let n = w.cams.len() * 6;
    let mut now = cost(w, obs);
    let mut damp = 1e-3;
    let mut done = 0;
    while done < free.steps && damp < 1e8 {
        let r = reduce(w, obs, &of, free, damp);
        let Some(ch) = r.s.cholesky() else {
            damp *= 10.0;
            continue;
        };
        let d = -ch.solve(&r.g);
        let mut next = w.clone();
        for (c, cam) in next.cams.iter_mut().enumerate() {
            let v = |a: usize| Vector3::new(d[c * 6 + a], d[c * 6 + a + 1], d[c * 6 + a + 2]);
            if v(0).norm() < 1.0 {
                *cam = cam.moved(v(0), v(3));
            }
        }
        next.lens.f *= (d[n] / w.lens.f).clamp(-0.3, 0.3).exp();
        next.lens.k = (w.lens.k + d[n + 1]).clamp(-0.6, 0.6);
        for (p, x) in next.pts.iter_mut().enumerate() {
            let (vi, gp) = &r.back[p];
            let mut b = *gp;
            for &i in &of[p] {
                if let Some(wi) = &r.w[i] {
                    b += wi.transpose() * d.fixed_rows::<6>(obs[i].cam * 6);
                }
            }
            b += r.wl[p].transpose() * d.fixed_rows::<2>(n);
            *x -= vi * b;
        }
        if !free.moves {
            next.pts.iter_mut().for_each(|x| *x = x.normalize());
        }
        let c = cost(&next, obs);
        if c.is_finite() && c < now {
            let gain = (now - c) / now.max(1e-12);
            *w = next;
            now = c;
            damp = (damp * 0.2).max(1e-9);
            done += 1;
            if gain < 1e-6 {
                break;
            }
        } else {
            damp *= 6.0;
        }
    }
    now / obs.len().max(1) as f64
}

/// How uncertain the focal length is, as a part of it, by the errors that are left.
pub fn focal_error(w: &World, obs: &[Obs], k: bool) -> f64 {
    let of = by_point(w.pts.len(), obs);
    let r = reduce(w, obs, &of, Free { moves: true, f: true, k, steps: 0 }, 1e-9);
    let n = w.cams.len() * 6;
    let mut e = DVector::zeros(n + 2);
    e[n] = 1.0;
    let Some(ch) = r.s.cholesky() else { return f64::INFINITY };
    let var = ch.solve(&e)[n];
    let mut s2: Vec<f64> = obs.iter().map(|o| error(w, o).powi(2)).collect();
    s2.sort_by(f64::total_cmp);
    // from the median, so that points that move by themselves do not count
    let s2 = s2.get(s2.len() / 2).copied().unwrap_or(0.0) / 1.386;
    // errors of one point are alike from frame to frame: one point counts once
    let seen = obs.len() as f64 / of.iter().filter(|l| !l.is_empty()).count().max(1) as f64;
    (var * s2 * seen).max(0.0).sqrt() / w.lens.f
}

/// Place one camera from points that are known. Returns the median error in pixels.
pub fn place(cam: &mut Cam, lens: &Lens, seen: &[(Vector3<f64>, Vector2<f64>)], moves: bool) -> f64 {
    // far off at first: forgive large errors, then less and less
    for soft in [30.0, 6.0, 1.5] {
        let total = |c: &Cam| {
            let s2: f64 = soft * soft;
            seen.iter()
                .map(|(x, at)| lens.show(c.r * x + c.t).map_or(1e6, |p| (p - at).norm_squared()))
                .map(|e2| s2 * (1.0 + e2 / s2).ln())
                .sum::<f64>()
        };
        let mut now = total(cam);
        let mut damp = 1e-4;
        for _ in 0..25 {
            let (mut h, mut g) = (Matrix6::<f64>::zeros(), nalgebra::Vector6::<f64>::zeros());
            for (x, at) in seen {
                let Some(l) = linear(cam, lens, *x, *at, moves) else { continue };
                let k = 1.0 / (1.0 + l.e.norm_squared() / (soft * soft));
                h += k * l.cam.transpose() * l.cam;
                g += k * l.cam.transpose() * l.e;
            }
            for a in 0..6 {
                h[(a, a)] += damp * h[(a, a)] + 1e-9;
                if !moves && a > 2 {
                    h[(a, a)] = 1.0;
                }
            }
            let Some(ch) = h.cholesky() else { break };
            let d = -ch.solve(&g);
            let next = cam.moved(Vector3::new(d[0], d[1], d[2]), Vector3::new(d[3], d[4], d[5]));
            let c = total(&next);
            if c < now {
                let gain = (now - c) / now.max(1e-12);
                *cam = next;
                now = c;
                damp = (damp * 0.2).max(1e-9);
                if gain < 1e-7 {
                    break;
                }
            } else {
                damp *= 8.0;
                if damp > 1e6 {
                    break;
                }
            }
        }
    }
    let mut e: Vec<f64> = seen
        .iter()
        .map(|(x, at)| lens.show(cam.r * x + cam.t).map_or(f64::INFINITY, |p| (p - at).norm()))
        .collect();
    e.sort_by(f64::total_cmp);
    e.get(e.len() / 2).copied().unwrap_or(f64::INFINITY)
}

/// The point that two or more sightings meet at, and the widest angle between them (radians).
pub fn meet(rays: &[(Cam, Vector3<f64>)]) -> Option<(Vector3<f64>, f64)> {
    let (mut a, mut b) = (Matrix3::<f64>::zeros(), Vector3::<f64>::zeros());
    let mut dirs = vec![];
    for (c, d) in rays {
        let d = (c.r.transpose() * d).normalize();
        let m = Matrix3::identity() - d * d.transpose();
        a += m;
        b += m * c.pos();
        dirs.push(d);
    }
    let x = a.try_inverse()? * b;
    let mut wide = 0f64;
    // the ends are enough: the camera goes somewhere
    for d in &dirs {
        for e in [dirs.first()?, dirs.last()?] {
            wide = wide.max(d.cross(e).norm().atan2(d.dot(e)));
        }
    }
    rays.iter().all(|(c, _)| (c.r * x + c.t).z > 1e-6).then_some((x, wide))
}

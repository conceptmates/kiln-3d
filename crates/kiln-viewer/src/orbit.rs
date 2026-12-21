//! Turntable camera in the renderer's Z-up world (the same world as kiln-ir and Blender).

use std::f64::consts::PI;

/// Pitch limit in radians (89 degrees), so the view never flips over a pole.
pub const PITCH_LIMIT: f64 = 89.0 * PI / 180.0;

/// A camera that looks at `target` from `dist` away, at `yaw` around +Z (from +X toward +Y) and `pitch` above
/// the XY plane. Up is always +Z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    pub target: [f64; 3],
    pub dist: f64,
    pub yaw: f64,
    pub pitch: f64,
    /// Vertical field of view, radians.
    pub fov_y: f64,
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// `v` scaled to unit length (`v` itself when it is near zero).
///
/// ```
/// let n = kiln_viewer::orbit::normalize([0.0, 3.0, 4.0]);
/// assert!((n[1] - 0.6).abs() < 1e-12 && (n[2] - 0.8).abs() < 1e-12);
/// ```
pub fn normalize(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-12 {
        v
    } else {
        scale(v, 1.0 / l)
    }
}

impl Orbit {
    /// The orbit that sees what a camera at `pos` looking along `fwd` sees, pivoting `dist` ahead of it.
    ///
    /// ```
    /// let o = kiln_viewer::Orbit::from_pose([0.0, -5.0, 0.0], [0.0, 1.0, 0.0], 5.0, 0.7);
    /// assert!(o.target.iter().all(|v| v.abs() < 1e-9));
    /// assert!((o.eye()[1] + 5.0).abs() < 1e-9 && o.pitch.abs() < 1e-9);
    /// ```
    pub fn from_pose(pos: [f64; 3], fwd: [f64; 3], dist: f64, fov_y: f64) -> Orbit {
        let f = normalize(fwd);
        let dist = dist.max(1e-3);
        Orbit {
            target: add(pos, scale(f, dist)),
            dist,
            yaw: (-f[1]).atan2(-f[0]),
            pitch: (-f[2])
                .clamp(-1.0, 1.0)
                .asin()
                .clamp(-PITCH_LIMIT, PITCH_LIMIT),
            fov_y,
        }
    }

    /// A three-quarter front view (from -Y, slightly right and above) that fits the box `min..max`.
    ///
    /// ```
    /// let o = kiln_viewer::Orbit::framing([-1.0; 3], [1.0; 3], 0.7);
    /// assert_eq!(o.target, [0.0; 3]);
    /// assert!(o.dist > 3.0_f64.sqrt());
    /// ```
    pub fn framing(min: [f64; 3], max: [f64; 3], fov_y: f64) -> Orbit {
        let c = scale(add(min, max), 0.5);
        let d = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
        let r = (0.5 * (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()).max(1e-3);
        Orbit {
            target: c,
            dist: r / (fov_y * 0.5).sin().max(0.05) * 1.05,
            yaw: -PI / 2.0 + 0.5,
            pitch: 0.35,
            fov_y,
        }
    }

    /// Camera position.
    ///
    /// ```
    /// let o = kiln_viewer::Orbit { target: [0.0; 3], dist: 2.0, yaw: 0.0, pitch: 0.0, fov_y: 0.7 };
    /// assert_eq!(o.eye(), [2.0, 0.0, 0.0]);
    /// ```
    pub fn eye(&self) -> [f64; 3] {
        let (cp, sp) = (self.pitch.cos(), self.pitch.sin());
        add(
            self.target,
            scale([cp * self.yaw.cos(), cp * self.yaw.sin(), sp], self.dist),
        )
    }

    /// Unit view direction.
    ///
    /// ```
    /// let o = kiln_viewer::Orbit { target: [0.0; 3], dist: 2.0, yaw: 0.0, pitch: 0.0, fov_y: 0.7 };
    /// assert_eq!(o.forward(), [-1.0, 0.0, 0.0]);
    /// ```
    pub fn forward(&self) -> [f64; 3] {
        let e = self.eye();
        normalize([
            self.target[0] - e[0],
            self.target[1] - e[1],
            self.target[2] - e[2],
        ])
    }

    /// Unit screen-right direction.
    ///
    /// ```
    /// let o = kiln_viewer::Orbit { target: [0.0; 3], dist: 2.0, yaw: 0.0, pitch: 0.0, fov_y: 0.7 };
    /// let r = o.right();
    /// assert!(r[0].abs() < 1e-12 && (r[1] - 1.0).abs() < 1e-12);
    /// ```
    pub fn right(&self) -> [f64; 3] {
        normalize(cross(self.forward(), [0.0, 0.0, 1.0]))
    }

    /// Unit screen-up direction.
    ///
    /// ```
    /// let o = kiln_viewer::Orbit { target: [0.0; 3], dist: 2.0, yaw: 0.0, pitch: 0.0, fov_y: 0.7 };
    /// assert!((o.up()[2] - 1.0).abs() < 1e-12);
    /// ```
    pub fn up(&self) -> [f64; 3] {
        cross(self.right(), self.forward())
    }

    /// Turn around the target by `dyaw` / `dpitch` radians (pitch is clamped to [`PITCH_LIMIT`]).
    ///
    /// ```
    /// let mut o = kiln_viewer::Orbit { target: [0.0; 3], dist: 1.0, yaw: 0.0, pitch: 0.0, fov_y: 0.7 };
    /// o.rotate(std::f64::consts::FRAC_PI_2, 10.0);
    /// assert!((o.eye()[1] - o.pitch.cos()).abs() < 1e-9);
    /// assert_eq!(o.pitch, kiln_viewer::orbit::PITCH_LIMIT);
    /// ```
    pub fn rotate(&mut self, dyaw: f64, dpitch: f64) {
        self.yaw = (self.yaw + dyaw).rem_euclid(2.0 * PI);
        self.pitch = (self.pitch + dpitch).clamp(-PITCH_LIMIT, PITCH_LIMIT);
    }

    /// Slide the target so the scene follows a `dx` / `dy` pixel drag on a `height_px` tall view.
    ///
    /// ```
    /// let mut o = kiln_viewer::Orbit { target: [0.0; 3], dist: 1.0, yaw: 0.0, pitch: 0.0, fov_y: 0.7 };
    /// o.pan(100.0, 0.0, 1000.0);
    /// assert!(o.target[1] < 0.0); // drag right: camera (and target) move left (-Y here)
    /// ```
    pub fn pan(&mut self, dx: f64, dy: f64, height_px: f64) {
        let k = 2.0 * self.dist * (self.fov_y * 0.5).tan() / height_px.max(1.0);
        let r = self.right();
        let u = self.up();
        self.target = add(self.target, add(scale(r, -dx * k), scale(u, dy * k)));
    }

    /// Move toward (`factor` < 1) or away from (`factor` > 1) the target.
    ///
    /// ```
    /// let mut o = kiln_viewer::Orbit { target: [0.0; 3], dist: 2.0, yaw: 0.0, pitch: 0.0, fov_y: 0.7 };
    /// o.zoom(0.5);
    /// assert_eq!(o.dist, 1.0);
    /// ```
    pub fn zoom(&mut self, factor: f64) {
        if factor.is_finite() && factor > 0.0 {
            self.dist = (self.dist * factor).clamp(1e-3, 1e6);
        }
    }
}

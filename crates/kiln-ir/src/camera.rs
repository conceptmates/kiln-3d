//! Cameras beyond a plain lens: panoramas, stereo pairs, sensor and lens names, and rays written by hand. The pixel to
//! ray formulas are Cycles' (`kernel/camera/projection.h`, BSD-3-Clause: 2009-2010 Sony Pictures Imageworks Inc., et
//! al.; 2011-2022 Blender Foundation), so a camera sees the same in every engine. Everything here is in the camera's
//! own axes: x right, y up, -z forward. `u`, `v` run 0..1 from the left and from the bottom of the picture.
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// How a panoramic camera spreads directions over the picture. Angles in rad.
///
/// ```
/// use kiln_ir::camera::Pano;
/// let all = Pano::Equirect { lat: [-1.5707964, 1.5707964], lon: [-3.1415927, 3.1415927] };
/// // the middle looks forward, a quarter to the right looks right
/// let d = all.ray(0.5, 0.5, [36.0, 18.0]).unwrap();
/// assert!((d[2] + 1.0).abs() < 1e-6);
/// let d = all.ray(0.75, 0.5, [36.0, 18.0]).unwrap();
/// assert!((d[0] - 1.0).abs() < 1e-6);
/// // outside the circle of a fisheye there is nothing
/// assert!(Pano::Equidistant { fov: 3.1415927 }.ray(0.01, 0.01, [36.0, 36.0]).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pano {
    /// Longitude over the width, latitude over the height.
    Equirect { lat: [f32; 2], lon: [f32; 2] },
    /// Angle from the axis grows evenly with the distance from the middle.
    Equidistant { fov: f32 },
    /// Real fisheye lenses: `r = 2 lens sin(angle / 2)`, lens in mm on the camera's sensor.
    Equisolid { fov: f32, lens: f32 },
    /// A measured lens: angle = `-(k0 + k1 r + k2 r^2 + k3 r^3 + k4 r^4)`, r in mm on the sensor.
    Poly { fov: f32, k: [f32; 5] },
    /// The picture of a mirrored ball.
    Mirror,
    /// Longitude over the width, height on a cylinder of `radius` over the height.
    Cylinder { lon: [f32; 2], tall: [f32; 2], radius: f32 },
    /// One face of a cube map, 90 degrees, with even angles.
    Face,
}

impl Pano {
    /// `.kiln` names, in the order of the variants.
    pub const NAMES: [&'static str; 7] = ["equirect", "fisheye", "equisolid", "poly", "mirror", "cylinder", "face"];

    /// Blender's defaults for the type called `name`.
    pub fn named(name: &str) -> Option<Pano> {
        let half = std::f32::consts::PI;
        Some(match Self::NAMES.iter().position(|n| *n == name)? {
            0 => Pano::Equirect { lat: [-half / 2.0, half / 2.0], lon: [-half, half] },
            1 => Pano::Equidistant { fov: half },
            2 => Pano::Equisolid { fov: half, lens: 10.5 },
            3 => Pano::Poly { fov: half, k: [-1.1735143e-5, -0.019988732, -3.3525322e-6, 3.0993162e-6, -2.6100555e-8] },
            4 => Pano::Mirror,
            5 => Pano::Cylinder { lon: [-half, half], tall: [-1.0, 1.0], radius: 1.0 },
            _ => Pano::Face,
        })
    }

    pub fn name(&self) -> &'static str {
        Self::NAMES[self.kind() as usize - 1]
    }

    /// 1..=7, the number the shaders use.
    pub fn kind(&self) -> u32 {
        match self {
            Pano::Equirect { .. } => 1,
            Pano::Equidistant { .. } => 2,
            Pano::Equisolid { .. } => 3,
            Pano::Poly { .. } => 4,
            Pano::Mirror => 5,
            Pano::Cylinder { .. } => 6,
            Pano::Face => 7,
        }
    }

    /// The numbers of the shader's `kiln_lens_ray`, for a sensor of `mm` (width, height).
    pub fn numbers(&self, mm: [f32; 2]) -> [f32; 8] {
        match *self {
            Pano::Equirect { lat, lon } => [lon[0], lon[1], lat[0], lat[1], 0.0, 0.0, 0.0, 0.0],
            Pano::Equidistant { fov } => [fov, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            Pano::Equisolid { fov, lens } => [fov, lens, mm[0], mm[1], 0.0, 0.0, 0.0, 0.0],
            Pano::Poly { fov, k } => [fov, k[0], k[1], k[2], k[3], k[4], mm[0], mm[1]],
            Pano::Mirror | Pano::Face => [0.0; 8],
            Pano::Cylinder { lon, tall, radius } => {
                let r = radius.max(1e-5);
                [lon[0], lon[1], tall[0] / r, tall[1] / r, 0.0, 0.0, 0.0, 0.0]
            }
        }
    }

    /// The lens and sensor of [`Pano::kind`] and [`Pano::numbers`].
    pub fn from_numbers(kind: u32, p: [f32; 8]) -> Option<(Pano, [f32; 2])> {
        Some(match kind {
            1 => (Pano::Equirect { lon: [p[0], p[1]], lat: [p[2], p[3]] }, [0.0; 2]),
            2 => (Pano::Equidistant { fov: p[0] }, [0.0; 2]),
            3 => (Pano::Equisolid { fov: p[0], lens: p[1] }, [p[2], p[3]]),
            4 => (Pano::Poly { fov: p[0], k: [p[1], p[2], p[3], p[4], p[5]] }, [p[6], p[7]]),
            5 => (Pano::Mirror, [0.0; 2]),
            6 => (Pano::Cylinder { lon: [p[0], p[1]], tall: [p[2], p[3]], radius: 1.0 }, [0.0; 2]),
            7 => (Pano::Face, [0.0; 2]),
            _ => return None,
        })
    }

    /// Direction of the point (u, v) of the picture; `None` where the lens shows nothing.
    pub fn ray(&self, u: f64, v: f64, mm: [f32; 2]) -> Option<[f64; 3]> {
        let p = self.numbers(mm).map(f64::from);
        let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
        // angle from the axis and direction around it, from the middle of the picture
        let round = |x: f64, y: f64, angle: f64| {
            let r = x.hypot(y).max(1e-12);
            let s = angle.sin();
            [x / r * s, y / r * s, -angle.cos()]
        };
        let d = match self {
            Pano::Equirect { .. } => {
                let (a, b) = (mix(p[0], p[1], u), mix(p[2], p[3], v));
                [a.sin() * b.cos(), b.sin(), -a.cos() * b.cos()]
            }
            Pano::Equidistant { .. } => {
                let (x, y) = (2.0 * u - 1.0, 2.0 * v - 1.0);
                let r = x.hypot(y);
                (r <= 1.0).then(|| round(x, y, r * p[0] * 0.5))?
            }
            Pano::Equisolid { .. } => {
                let (x, y) = ((u - 0.5) * p[2], (v - 0.5) * p[3]);
                let r = x.hypot(y);
                let most = 2.0 * p[1] * (p[0] * 0.25).sin();
                (r <= most).then(|| round(x, y, 2.0 * (r / (2.0 * p[1])).min(1.0).asin()))?
            }
            Pano::Poly { .. } => {
                let (x, y) = ((u - 0.5) * p[6], (v - 0.5) * p[7]);
                let r = x.hypot(y);
                let a = -(p[1] + r * (p[2] + r * (p[3] + r * (p[4] + r * p[5]))));
                (a.abs() <= 0.5 * p[0]).then(|| round(x, y, a))?
            }
            Pano::Mirror => {
                let (x, z) = (2.0 * u - 1.0, 2.0 * v - 1.0);
                let rest = 1.0 - x * x - z * z;
                (rest >= 0.0).then(|| {
                    let y = -rest.sqrt();
                    [-2.0 * y * x, -2.0 * y * z, 1.0 - 2.0 * y * y]
                })?
            }
            Pano::Cylinder { .. } => {
                let (a, z) = (mix(p[0], p[1], u), mix(p[2], p[3], v));
                let l = (1.0 + z * z).sqrt();
                [a.sin() / l, z / l, -a.cos() / l]
            }
            Pano::Face => {
                let (x, y) = (((u - 0.5) * FRAC_PI_2).tan(), ((v - 0.5) * FRAC_PI_2).tan());
                let l = (1.0 + x * x + y * y).sqrt();
                [x / l, y / l, -1.0 / l]
            }
        };
        Some(d)
    }

    /// The point (u, v) of the picture that shows direction `d`, the inverse of [`Pano::ray`].
    pub fn point(&self, d: [f64; 3], mm: [f32; 2]) -> Option<[f64; 2]> {
        let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if l.is_nan() || l <= 0.0 {
            return None;
        }
        let d = d.map(|v| v / l);
        let p = self.numbers(mm).map(f64::from);
        let angle = (-d[2]).clamp(-1.0, 1.0).acos();
        let side = d[0].hypot(d[1]).max(1e-12);
        let flat = |r: f64| [d[0] / side * r, d[1] / side * r];
        // longitude, wrapped into the range if it can be
        let lon = || {
            let a = d[0].atan2(-d[2]);
            let (lo, hi) = (p[0].min(p[1]), p[0].max(p[1]));
            [a, a + TAU, a - TAU].into_iter().find(|a| *a >= lo - 1e-9 && *a <= hi + 1e-9).unwrap_or(a)
        };
        let q = match self {
            Pano::Equirect { .. } => {
                [(lon() - p[0]) / (p[1] - p[0]), (d[1].clamp(-1.0, 1.0).asin() - p[2]) / (p[3] - p[2])]
            }
            Pano::Equidistant { .. } => flat(angle / p[0]).map(|x| x + 0.5),
            Pano::Equisolid { .. } => {
                let q = flat(2.0 * p[1] * (angle * 0.5).sin());
                (angle <= p[0] * 0.5 + 1e-9).then_some([q[0] / p[2] + 0.5, q[1] / p[3] + 0.5])?
            }
            Pano::Poly { .. } => {
                let mut r = (-angle - p[1]) / p[2];
                for _ in 0..20 {
                    let f = p[1] + r * (p[2] + r * (p[3] + r * (p[4] + r * p[5]))) + angle;
                    let df = p[2] + r * (2.0 * p[3] + r * (3.0 * p[4] + r * 4.0 * p[5]));
                    let step = f / df;
                    r -= step;
                    if step.abs() < 1e-9 {
                        break;
                    }
                }
                let q = flat(r);
                (angle <= p[0] * 0.5 + 1e-9).then_some([q[0] / p[6] + 0.5, q[1] / p[7] + 0.5])?
            }
            Pano::Mirror => {
                let k = 2.0 * (0.5 * (1.0 - d[2])).max(0.0).sqrt();
                (k > 1e-9).then(|| [d[0] / k * 0.5 + 0.5, d[1] / k * 0.5 + 0.5])?
            }
            Pano::Cylinder { .. } => {
                let z = d[1] / d[0].hypot(d[2]).max(1e-12);
                [(lon() - p[0]) / (p[1] - p[0]), (z - p[2]) / (p[3] - p[2])]
            }
            Pano::Face => {
                (d[2] < 0.0).then(|| [d[0], d[1]].map(|x| x.atan2(-d[2]) / FRAC_PI_2 + 0.5))?
            }
        };
        q.iter().all(|v| v.is_finite()).then_some(q)
    }
}

/// Two eyes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stereo {
    pub mode: Eyes,
    /// Distance between the eyes, m.
    pub ipd: f32,
    /// Where both pictures agree (the screen), m.
    pub converge: f32,
    /// Which eye sits where the camera is: -1 left, 0 between them, 1 right.
    pub pivot: i8,
    /// 360 degree video: the eyes turn with the direction. Needs a panorama.
    pub spherical: bool,
    /// Let the eyes meet towards the poles, between these latitudes (rad).
    pub poles: Option<[f32; 2]>,
    pub layout: Layout,
}

/// How the eyes look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Eyes {
    /// Parallel axes, frames shifted so they agree at `converge` (no vertical differences).
    Offaxis,
    Parallel,
    /// Both turn towards the point at `converge`.
    Toe,
}

/// Where the pictures of the eyes go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// Side by side, left eye left.
    Sbs,
    /// Left eye above.
    Tb,
    Left,
    Right,
}

impl Default for Stereo {
    fn default() -> Self {
        Stereo { mode: Eyes::Offaxis, ipd: 0.065, converge: 1.95, pivot: 0, spherical: false, poles: None, layout: Layout::Sbs }
    }
}

/// One eye of a pair, as a change to the camera: along its x axis (m), turned around its y axis (rad), shifted
/// (Blender's shift, in widths of the sensor).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Eye {
    pub x: f32,
    pub yaw: f32,
    pub shift: f32,
}

impl Stereo {
    /// The left (`right == false`) or right eye behind a lens of `lens` mm on a `sensor` mm wide sensor; Blender's
    /// formulas (`BKE_camera_multiview_*`).
    ///
    /// ```
    /// use kiln_ir::camera::{Eyes, Stereo};
    /// let s = Stereo::default();
    /// let (l, r) = (s.eye(false, 50.0, 36.0), s.eye(true, 50.0, 36.0));
    /// assert_eq!((l.x, r.x), (-0.0325, 0.0325));
    /// // a point on the axis at 1.95 m is at the same place in both
    /// assert!((l.shift - 0.0325 / 1.95 * 50.0 / 36.0).abs() < 1e-7 && l.shift == -r.shift);
    /// let t = Stereo { mode: Eyes::Toe, ..s };
    /// assert!((t.eye(false, 50.0, 36.0).yaw + (0.0325f32 / 1.95).atan()).abs() < 1e-7);
    /// ```
    pub fn eye(&self, right: bool, lens: f32, sensor: f32) -> Eye {
        let side = if right { 1.0 } else { -1.0 };
        let x = self.ipd * 0.5 * (side - f32::from(self.pivot));
        let near = self.converge.max(1e-5);
        match self.mode {
            Eyes::Parallel => Eye { x, ..Eye::default() },
            Eyes::Toe => Eye { x, yaw: (x / near).atan(), shift: 0.0 },
            Eyes::Offaxis => Eye { x, yaw: 0.0, shift: -x / near * lens / sensor.max(1e-3) },
        }
    }
}

/// Sensor sizes by name: width and height in mm, and the camera preset of Blender 5.3.1 the numbers are from (empty:
/// not one of Blender's; `phone` is the published size of the 1/1.28 inch type).
pub const SENSORS: [(&str, [f32; 2], &str); 15] = [
    ("fullframe", [36.0, 24.0], "Fullframe"),
    ("super35", [24.89, 18.66], "Analog_Super_35"),
    ("35mm", [22.0, 16.0], "Analog_35mm"),
    ("super16", [12.35, 7.42], "Analog_Super_16"),
    ("16mm", [10.26, 7.49], "Analog_16mm"),
    ("65mm", [52.45, 23.01], "Analog_65mm"),
    ("imax", [71.41, 52.63], "Analog_IMAX"),
    ("alexa65", [54.12, 25.58], "Arri_Alexa_65"),
    ("alexa_lf", [36.7, 25.54], "Arri_Alexa_LF"),
    ("medium", [44.0, 33.0], "Medium-format_(Hasselblad)"),
    ("apsc", [23.6, 15.6], "APS-C"),
    ("mft", [17.3, 13.0], "MFT"),
    ("1inch", [13.2, 8.8], "1_inch"),
    ("action", [6.17, 4.55], "1_slash_2.3_inch"),
    ("phone", [9.8, 7.3], ""),
];

/// Lenses by name: the 35 mm equivalent focal length.
pub const LENSES: [(&str, f32); 9] = [
    ("ultrawide", 14.0),
    ("wide", 24.0),
    ("street", 35.0),
    ("normal", 50.0),
    ("portrait", 85.0),
    ("tele", 135.0),
    ("supertele", 400.0),
    ("phone_wide", 13.0),
    ("phone_main", 24.0),
];

/// Width and height of the sensor called `name`, in mm.
///
/// ```
/// assert_eq!(kiln_ir::camera::sensor("super35"), Some([24.89, 18.66]));
/// ```
pub fn sensor(name: &str) -> Option<[f32; 2]> {
    SENSORS.iter().find(|s| s.0 == name).map(|s| s.1)
}

/// Focal length (mm) on a sensor `width` mm wide that sees as much as the lens called `name` on a full frame.
///
/// ```
/// assert_eq!(kiln_ir::camera::lens("portrait", 36.0), Some(85.0));
/// assert_eq!(kiln_ir::camera::lens("portrait", 18.0), Some(42.5));
/// ```
pub fn lens(name: &str, width: f32) -> Option<f32> {
    LENSES.iter().find(|s| s.0 == name).map(|s| s.1 * width / 36.0)
}

/// Focal length (mm) with which `size` mm of sensor see `fov` rad.
///
/// ```
/// assert!((kiln_ir::camera::fov_to_lens(std::f32::consts::FRAC_PI_2, 36.0) - 18.0).abs() < 1e-5);
/// ```
pub fn fov_to_lens(fov: f32, size: f32) -> f32 {
    let mm = 0.5 * f64::from(size) / (0.5 * f64::from(fov).clamp(1e-4, PI - 1e-4)).tan();
    // `fov=90` came as rounded radians
    ((mm * 1e5).round() / 1e5) as f32
}

/// A camera written as code: for every pixel the direction it looks in, and where it looks from. Built from the
/// [expression language](crate::expr): no loops, at most 256 operations, so any text ends in bounded time.
///
/// It reads `u v` (0..1 from the left and the bottom), `x y` (-1..1 over the width, y in the same unit, up),
/// `aspect` (width / height), `lens` and `sensor` (mm), `time` (s) and `frame`; it sets `dir` (x right, y up, -z
/// forward, any length; zero = black) and may set `pos` (m from the camera, same axes).
///
/// ```
/// use kiln_ir::camera::RayCode;
/// let c = RayCode::new("dir = vec3(x, y, -lens/sensor*2)").unwrap();
/// let (o, d) = c.ray(1.0, 0.5, 2.0, 36.0, 36.0, 0.0, 0.0).unwrap();
/// assert!(o == [0.0; 3] && (d[0] - 0.4472136).abs() < 1e-6 && d[1] == 0.0);
/// assert!(RayCode::new("pos = vec3(x, 0, 0)").unwrap_err().to_string().contains("dir"));
/// ```
#[derive(Clone, Debug)]
pub struct RayCode {
    p: crate::expr::Program,
    moves: bool,
}

impl RayCode {
    /// Names it reads.
    pub const VARS: [&'static str; 9] = ["u", "v", "x", "y", "aspect", "lens", "sensor", "time", "frame"];

    pub fn new(src: &str) -> Result<RayCode, crate::expr::ExprError> {
        use crate::expr::Ty;
        let st = crate::expr::parse(src)?;
        let vars = Self::VARS.map(|n| (n, Ty::Num));
        let p = crate::expr::compile(&st, &vars, &[("dir", Ty::Vec), ("pos", Ty::Vec)])?;
        if !p.outs.iter().any(|o| o.target == 0) {
            return Err(crate::expr::ExprError {
                col: 1,
                msg: "a camera needs a direction".into(),
                hint: "set dir, e.g. dir = vec3(x, y, -1.4)".into(),
            });
        }
        // whole words only, so `sometime` does not count
        let word = |w: &str| src.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|x| x == w);
        Ok(RayCode { p, moves: word("time") || word("frame") })
    }

    /// It reads the time.
    pub fn moves(&self) -> bool {
        self.moves
    }

    /// Start and direction (length 1) of the ray through (u, v); `None` = nothing to see there.
    #[allow(clippy::too_many_arguments)]
    pub fn ray(&self, u: f32, v: f32, aspect: f32, lens: f32, sensor: f32, time: f32, frame: f32) -> Option<([f32; 3], [f32; 3])> {
        let xy = [2.0 * u - 1.0, (2.0 * v - 1.0) / aspect.max(1e-6)];
        let vars = [u, v, xy[0], xy[1], aspect, lens, sensor, time, frame].map(|v| [[v]; 3]);
        let mut regs = self.p.regs::<1>();
        self.p.run(&vars, &mut regs);
        let mut out = [[0.0f32; 3]; 2];
        for (i, o) in self.p.outs.iter().enumerate() {
            let r = self.p.out(&regs, i);
            for c in 0..3 {
                let r = r[c][0];
                let q = &mut out[o.target][c];
                *q = match o.assign {
                    crate::expr::Assign::Set => r,
                    crate::expr::Assign::Add => *q + r,
                    crate::expr::Assign::Mul => *q * r,
                };
            }
        }
        let l = out[0].iter().map(|v| v * v).sum::<f32>().sqrt();
        (l > 1e-12 && l.is_finite() && out[1].iter().all(|v| v.is_finite())).then(|| (out[1], out[0].map(|v| v / l)))
    }
}

/// Keys on cameras that change nothing, one sentence each. No engine shows them, so whoever draws the scene says so.
///
/// ```
/// use kiln_ir::*;
/// let mut s = Scene::new("s");
/// let id = s.alloc_id();
/// s.add_object(Object { kind: ObjKind::Camera(Camera::default()), ..Object::new(Id(0), "Cam") });
/// let target = s.objects[0].id;
/// let key = |prop| Track { target, prop, interp: Interp::Linear, times: vec![0.0], values: vec![2.0] };
/// s.clips.push(Clip { id, name: "c".into(), src: None, bind: vec![], tracks: vec![key(Prop::Lens), key(Prop::Focus)], extras: Default::default() });
/// let n = kiln_ir::camera::idle_keys(&s);
/// assert!(n.len() == 1 && n[0].contains("fstop="), "{n:?}");
/// ```
pub fn idle_keys(s: &crate::Scene) -> Vec<String> {
    use crate::{ObjKind, Proj, Prop};
    let mut out = vec![];
    for t in s.clips.iter().flat_map(|c| &c.tracks) {
        let Some(o) = s.object(t.target) else { continue };
        let ObjKind::Camera(c) = &o.kind else { continue };
        let why = match t.prop {
            Prop::Focus | Prop::Fstop if c.dof.is_none() => "the camera has no blur; give it fstop=",
            Prop::Focus if c.dof.as_ref().is_some_and(|d| d.focus_obj.is_some()) => "it focuses on an object; take focus_obj away",
            Prop::Lens if c.proj == Proj::Ortho => "an orthographic camera has no focal length",
            Prop::Lens if c.proj == Proj::Pano && c.dof.is_none() => "a panorama has no focal length",
            _ => continue,
        };
        out.push(format!("cam {}: its {} keys do nothing: {why}", o.name, t.prop.key()));
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_undoes_ray() {
        let mm = [36.0, 20.25];
        for name in Pano::NAMES {
            let p = Pano::named(name).unwrap();
            assert_eq!(p.name(), name);
            let (q, qm) = Pano::from_numbers(p.kind(), p.numbers(mm)).unwrap();
            assert_eq!(q.numbers(qm), p.numbers(mm));
            let mut seen = 0;
            for i in 1..40 {
                for j in 1..40 {
                    let (u, v) = (i as f64 / 40.0, j as f64 / 40.0);
                    let Some(d) = p.ray(u, v, mm) else { continue };
                    let l = d.iter().map(|x| x * x).sum::<f64>();
                    assert!((l - 1.0).abs() < 1e-9, "{name}: length {l}");
                    let q = p.point(d, mm).unwrap();
                    assert!((q[0] - u).abs() + (q[1] - v).abs() < 1e-5, "{name} {u},{v}: {q:?}");
                    seen += 1;
                }
            }
            assert!(seen > 500, "{name}: {seen}");
        }
    }
}

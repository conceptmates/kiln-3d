//! The shape of a big breaking wave.
//!
//! Seen from the side the water surface is a line that can hang over itself. [`KEYS`] holds that line at eight moments
//! (swell, steep, lip starts, lip in the air, lip lands, tube closes, rolling water, low bore), as 27 points that keep
//! their meaning, so any moment between is a blend. The lip's tip falls freely between the moments. Lengths are in wave
//! heights H, times in sqrt(H/g), which makes one table right for every size of wave.
//!
//! Along the crest the same moments follow each other: the place where the lip starts to fall runs along the crest with
//! the peel speed. The surface is a map from the flat sea (the place each bit of water has when there is no wave) to
//! space, and far from the wave it is the identity. That is what joins it to the open sea without a seam.

use crate::noise::{line as noise, plane as noise2, smooth, space, step, web};
use rayon::prelude::*;

type V2 = [f32; 2];
/// Points of a profile.
const P: usize = 27;

/// Moments and their profiles: x along the travel direction (the crest is near 0), z up.
const KEYS: [(f32, [V2; P]); 8] = [
    // steep: no overhang yet, the face at about 60 degrees
    (
        -1.8,
        [
            [-9.0, 0.0],
            [-7.6, 0.0],
            [-6.3, 0.01],
            [-5.1, 0.04],
            [-4.0, 0.12],
            [-3.0, 0.26],
            [-2.1, 0.47],
            [-1.35, 0.69],
            [-0.72, 0.87],
            [-0.28, 0.955],
            [-0.04, 0.965],
            [0.10, 0.93],
            [0.19, 0.87],
            [0.27, 0.79],
            [0.35, 0.69],
            [0.44, 0.57],
            [0.55, 0.45],
            [0.69, 0.33],
            [0.87, 0.215],
            [1.12, 0.115],
            [1.46, 0.035],
            [1.92, -0.02],
            [2.6, -0.045],
            [3.6, -0.035],
            [4.9, -0.01],
            [6.4, 0.0],
            [8.0, 0.0],
        ],
    ),
    // the face is upright and the crest leans out
    (
        0.0,
        [
            [-9.0, 0.0],
            [-7.6, 0.0],
            [-6.3, 0.01],
            [-5.1, 0.04],
            [-4.0, 0.12],
            [-3.0, 0.26],
            [-2.1, 0.47],
            [-1.3, 0.70],
            [-0.62, 0.895],
            [-0.14, 0.99],
            [0.12, 1.0],
            [0.27, 0.965],
            [0.335, 0.915],
            [0.31, 0.865],
            [0.245, 0.80],
            [0.185, 0.71],
            [0.16, 0.595],
            [0.185, 0.47],
            [0.275, 0.33],
            [0.45, 0.20],
            [0.75, 0.085],
            [1.2, 0.0],
            [1.9, -0.05],
            [3.1, -0.045],
            [4.7, -0.01],
            [6.4, 0.0],
            [8.0, 0.0],
        ],
    ),
    // the lip is in the air
    (
        0.75,
        [
            [-9.0, 0.0],
            [-7.6, 0.0],
            [-6.3, 0.01],
            [-5.1, 0.04],
            [-4.0, 0.12],
            [-3.0, 0.26],
            [-2.1, 0.47],
            [-1.28, 0.70],
            [-0.55, 0.895],
            [0.0, 0.985],
            [0.39, 0.985],
            [0.71, 0.87],
            [0.90, 0.685],
            [0.865, 0.665],
            [0.66, 0.80],
            [0.39, 0.855],
            [0.14, 0.79],
            [0.0, 0.635],
            [-0.005, 0.45],
            [0.12, 0.265],
            [0.375, 0.115],
            [0.80, 0.01],
            [1.6, -0.06],
            [3.0, -0.05],
            [4.7, -0.01],
            [6.4, 0.0],
            [8.0, 0.0],
        ],
    ),
    // the lip lands in the trough: the tube
    (
        1.45,
        [
            [-9.0, 0.0],
            [-7.6, 0.0],
            [-6.3, 0.01],
            [-5.1, 0.04],
            [-4.0, 0.12],
            [-3.0, 0.26],
            [-2.1, 0.46],
            [-1.26, 0.68],
            [-0.5, 0.865],
            [0.1, 0.955],
            [0.62, 0.915],
            [1.09, 0.63],
            [1.385, 0.0],
            [1.33, -0.05],
            [1.03, 0.52],
            [0.63, 0.79],
            [0.22, 0.785],
            [-0.06, 0.63],
            [-0.14, 0.42],
            [-0.04, 0.225],
            [0.21, 0.075],
            [0.62, -0.03],
            [1.42, -0.09],
            [2.9, -0.06],
            [4.7, -0.01],
            [6.4, 0.0],
            [8.0, 0.0],
        ],
    ),
    // the roof comes down on the tube
    (
        2.7,
        [
            [-9.0, 0.0],
            [-7.6, 0.0],
            [-6.3, 0.01],
            [-5.1, 0.04],
            [-4.0, 0.12],
            [-3.0, 0.25],
            [-2.1, 0.43],
            [-1.22, 0.62],
            [-0.42, 0.765],
            [0.25, 0.815],
            [0.86, 0.755],
            [1.42, 0.52],
            [1.85, 0.0],
            [1.76, -0.08],
            [1.42, 0.34],
            [1.03, 0.52],
            [0.66, 0.53],
            [0.42, 0.43],
            [0.34, 0.30],
            [0.41, 0.17],
            [0.58, 0.06],
            [0.88, -0.03],
            [1.62, -0.10],
            [3.0, -0.06],
            [4.7, -0.01],
            [6.4, 0.0],
            [8.0, 0.0],
        ],
    ),
    // rolling water, the tube is gone
    (
        5.0,
        [
            [-9.0, 0.0],
            [-7.6, 0.0],
            [-6.3, 0.01],
            [-5.1, 0.04],
            [-4.0, 0.12],
            [-3.0, 0.23],
            [-2.1, 0.37],
            [-1.2, 0.50],
            [-0.3, 0.585],
            [0.55, 0.60],
            [1.3, 0.53],
            [1.88, 0.36],
            [2.18, 0.17],
            [2.30, 0.085],
            [2.36, 0.05],
            [2.41, 0.03],
            [2.46, 0.015],
            [2.51, 0.005],
            [2.57, -0.005],
            [2.64, -0.012],
            [2.74, -0.018],
            [2.88, -0.022],
            [3.12, -0.025],
            [3.7, -0.02],
            [4.9, -0.005],
            [6.4, 0.0],
            [8.0, 0.0],
        ],
    ),
    // the bore that is left
    (
        14.0,
        [
            [-9.0, 0.0],
            [-7.6, 0.0],
            [-6.3, 0.0],
            [-5.1, 0.02],
            [-4.0, 0.06],
            [-3.0, 0.12],
            [-2.1, 0.19],
            [-1.2, 0.26],
            [-0.3, 0.31],
            [0.55, 0.325],
            [1.3, 0.295],
            [1.88, 0.21],
            [2.18, 0.12],
            [2.32, 0.075],
            [2.40, 0.05],
            [2.47, 0.035],
            [2.54, 0.022],
            [2.61, 0.012],
            [2.68, 0.004],
            [2.77, -0.002],
            [2.88, -0.006],
            [3.04, -0.01],
            [3.3, -0.01],
            [3.9, -0.008],
            [5.0, 0.0],
            [6.4, 0.0],
            [8.0, 0.0],
        ],
    ),
    // (the swell is made by `swell`; its time is the first of the table)
    (-11.0, [[0.0; 2]; P]),
];

/// First and last moment of the table and its size.
const T0: f32 = -11.0;
const T1: f32 = 14.0;
const NT: usize = 401;
const NU: usize = 2048;

/// Where the water of each point lies on the flat sea: the landed profile's length, spread evenly between its ends.
fn rest() -> [f32; P] {
    let k = &KEYS[3].1;
    let mut u = [0.0; P];
    for i in 1..P {
        u[i] = u[i - 1] + (k[i][0] - k[i - 1][0]).hypot(k[i][1] - k[i - 1][1]);
    }
    let len = u[P - 1];
    // the outer points stay where they are, so that the map is the identity there
    let (a, b) = (3, P - 4);
    let (ua, ub) = (u[a], u[b]);
    std::array::from_fn(|i| {
        if i <= a || i >= b || len == 0.0 {
            k[i][0]
        } else {
            k[a][0] + (u[i] - ua) / (ub - ua) * (k[b][0] - k[a][0])
        }
    })
}

/// The long hump before the wave feels the ground.
fn swell(u: &[f32; P]) -> [V2; P] {
    // its crest lies between the water that becomes the lip and the face
    let mid = 0.5 * (u[11] + u[13]);
    u.map(|u| {
        let d = (u - mid) / 2.3;
        let z = 0.66 / (d).cosh().powi(2) - 0.05 / ((u - mid - 4.0) / 1.6).cosh().powi(2);
        // nothing left at the ends
        let edge = smooth((u + 9.0) / 3.0) * smooth((8.0 - u) / 3.0);
        [u, z * edge]
    })
}

/// Points at a moment: a curve through the keys with matching speeds (Hermite, uneven steps).
fn points(t: f32, keys: &[(f32, [V2; P])]) -> [V2; P] {
    let n = keys.len();
    let i = (1..n - 1).take_while(|&i| keys[i].0 <= t).count();
    let (a, b) = (&keys[i], &keys[i + 1]);
    let h = b.0 - a.0;
    let s = ((t - a.0) / h).clamp(0.0, 1.0);
    let speed = |k: usize, p: usize, c: usize| {
        if k == 0 || k + 1 == n {
            return 0.0;
        }
        let (l, m, r) = (&keys[k - 1], &keys[k], &keys[k + 1]);
        let (d0, d1) = (
            (m.1[p][c] - l.1[p][c]) / (m.0 - l.0),
            (r.1[p][c] - m.1[p][c]) / (r.0 - m.0),
        );
        if d0 * d1 <= 0.0 {
            return 0.0; // no overshoot
        }
        let (w0, w1) = (
            2.0 * (r.0 - m.0) + (m.0 - l.0),
            (r.0 - m.0) + 2.0 * (m.0 - l.0),
        );
        (w0 + w1) / (w0 / d0 + w1 / d1)
    };
    let (s2, s3) = (s * s, s * s * s);
    std::array::from_fn(|p| {
        std::array::from_fn(|c| {
            (2.0 * s3 - 3.0 * s2 + 1.0) * a.1[p][c]
                + (s3 - 2.0 * s2 + s) * h * speed(i, p, c)
                + (3.0 * s2 - 2.0 * s3) * b.1[p][c]
                + (s3 - s2) * h * speed(i + 1, p, c)
        })
    })
}

/// Uniform cubic B-spline through the control values `v` at `w` (0 = the first point, 1 = the second ...).
fn spline(v: impl Fn(usize) -> f32, w: f32) -> f32 {
    let i = (w.floor() as i32).clamp(0, P as i32 - 2);
    let f = w - i as f32;
    // past the ends the line goes on straight
    let at = |k: i32| match k {
        k if k < 0 => 2.0 * v(0) - v(1),
        k if k >= P as i32 => 2.0 * v(P - 1) - v(P - 2),
        k => v(k as usize),
    };
    let (f2, f3) = (f * f, f * f * f);
    ((1.0 - 3.0 * f + 3.0 * f2 - f3) * at(i - 1)
        + (4.0 - 6.0 * f2 + 3.0 * f3) * at(i)
        + (1.0 + 3.0 * f + 3.0 * f2 - 3.0 * f3) * at(i + 1)
        + f3 * at(i + 2))
        / 6.0
}

/// The profile for every moment and place, ready to look up.
pub struct Shape {
    /// `NT` rows of `NU` points: how far the water is from where it lies on the flat sea.
    tab: Vec<V2>,
    u: [f32; 2],
    /// Where the water of the lip's tip lies on the flat sea.
    tip: f32,
}

impl Default for Shape {
    fn default() -> Self {
        Shape::new()
    }
}

impl Shape {
    pub fn new() -> Shape {
        let u = rest();
        let mut keys = vec![(T0, swell(&u))];
        keys.extend_from_slice(&KEYS[..KEYS.len() - 1]);
        let ends = [u[0], u[P - 1]];
        let tab = (0..NT)
            .into_par_iter()
            .flat_map_iter(|r| {
                let pts = points(T0 + (T1 - T0) * r as f32 / (NT - 1) as f32, &keys);
                let mut w = 0.0f32;
                (0..NU).map(move |i| {
                    let want = ends[0] + (ends[1] - ends[0]) * i as f32 / (NU - 1) as f32;
                    // the place on the curve whose rest position is `want` (it only grows along the curve)
                    let (mut lo, mut hi) = (w, (P - 1) as f32);
                    for _ in 0..26 {
                        let m = 0.5 * (lo + hi);
                        if spline(|k| u[k], m) < want {
                            lo = m;
                        } else {
                            hi = m;
                        }
                    }
                    w = lo;
                    let m = 0.5 * (lo + hi);
                    [spline(|k| pts[k][0], m) - want, spline(|k| pts[k][1], m)]
                })
            })
            .collect();
        Shape {
            tab,
            u: ends,
            tip: 0.5 * (u[12] + u[13]),
        }
    }

    /// Offset `[x, z]` of the water that lies at `u` on the flat sea, at moment `t`; all in wave heights.
    ///
    /// ```
    /// let s = kiln_water::wave::Shape::new();
    /// assert_eq!(s.at(-20.0, 0.0), [0.0, 0.0]); // far away: the flat sea
    /// let z = |t: f32| (0..400).map(|i| s.at(-6.0 + 0.03 * i as f32, t)[1]).fold(0.0, f32::max);
    /// assert!((z(0.0) - 1.0).abs() < 0.03, "{}", z(0.0));
    /// assert!(z(9.0) < 0.6);
    /// ```
    pub fn at(&self, u: f32, t: f32) -> V2 {
        let x = (u - self.u[0]) / (self.u[1] - self.u[0]) * (NU - 1) as f32;
        if x <= 0.0 || x >= (NU - 1) as f32 {
            return [0.0; 2];
        }
        let y = (t.clamp(T0, T1) - T0) / (T1 - T0) * (NT - 1) as f32;
        let (i, j) = ((x as usize).min(NU - 2), (y as usize).min(NT - 2));
        let (f, g) = (x - i as f32, y - j as f32);
        let row = |j: usize| -> V2 {
            // cubic along the profile: its bend must be smooth, or reflections show the steps
            let q =
                |k: isize| self.tab[j * NU + (i as isize + k).clamp(0, NU as isize - 1) as usize];
            let (a, b, c, d) = (q(-1), q(0), q(1), q(2));
            std::array::from_fn(|k| {
                b[k] + 0.5
                    * f
                    * (c[k] - a[k]
                        + f * (2.0 * a[k] - 5.0 * b[k] + 4.0 * c[k] - d[k]
                            + f * (3.0 * (b[k] - c[k]) + d[k] - a[k])))
            })
        };
        let (a, b) = (row(j), row(j + 1));
        [a[0] + g * (b[0] - a[0]), a[1] + g * (b[1] - a[1])]
    }

    /// Ends of the part of the flat sea that the wave moves, in wave heights.
    pub fn ends(&self) -> [f32; 2] {
        self.u
    }
}

/// A big wave: one line of the scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Breaker {
    /// Trough to crest at its highest, metres.
    pub height: f32,
    /// How fast it travels, m/s (0 = from its height, as in water where it breaks).
    pub speed: f32,
    /// Where it goes, radians from +x towards +y.
    pub dir: f32,
    /// How fast the breaking runs along the crest, m/s; negative = to the other side.
    pub peel: f32,
    /// 0 = the lip only tumbles down the face, 1 = a full tube.
    pub tube: f32,
    /// The place its crest passes at `time`, where the lip starts to fall just then.
    pub at: [f32; 2],
    pub time: f32,
    /// Length of the crest, metres; at its ends it runs out into the sea.
    pub width: f32,
    /// White water: 0 = none, 1 = natural.
    pub foam: f32,
    /// Drops and mist: 0 = none, 1 = natural.
    pub spray: f32,
    pub seed: u32,
}

impl Default for Breaker {
    fn default() -> Self {
        Breaker {
            height: 5.0,
            speed: 0.0,
            dir: 0.0,
            peel: 9.0,
            tube: 1.0,
            at: [0.0; 2],
            time: 0.0,
            width: 400.0,
            foam: 1.0,
            spray: 1.0,
            seed: 0,
        }
    }
}

/// A wave at one time.
pub struct Moving<'a> {
    shape: &'a Shape,
    w: Breaker,
    along: V2,
    side: V2,
    /// Seconds since the wave's own time, in its units.
    beat: f32,
    /// Where the crest is, and where the lip starts to fall along it.
    crest: f32,
    peel_at: f32,
}

/// What the wave does to one bit of water.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bend {
    /// Offset from the flat sea, world axes.
    pub off: [f32; 3],
    /// How much of the wave is here: 0 = open sea, 1 = its body. The sea's own long waves give way to it.
    pub body: f32,
    /// Time since the lip started to fall, in sqrt(H/g).
    pub phase: f32,
    /// Place across the wave on the flat sea, in wave heights.
    pub u: f32,
    /// Height of the ribs that run up the face and of boiling white water, metres along the normal.
    pub ribs: f32,
    /// Share of the surface that foam covers.
    pub foam: f32,
    /// 1 = the thin lip, whose two sides must move together: ripples are taken from `twin`, the place on the flat sea
    /// (relative to this one) of the water on its other side, and turned round.
    pub pair: f32,
    pub twin: [f32; 2],
    /// Here the lip is torn: no water.
    pub gone: bool,
}

impl Breaker {
    /// Speed of travel: the given one, or that of a wave about to break (its depth is H / 0.78).
    pub fn pace(&self) -> f32 {
        if self.speed > 0.0 {
            self.speed
        } else {
            (crate::ocean::G * self.height * (1.0 / 0.78 + 0.5)).sqrt()
        }
    }

    pub fn moving<'a>(&self, shape: &'a Shape, t: f64) -> Moving<'a> {
        let dt = (t - f64::from(self.time)) as f32;
        let along = [self.dir.cos(), self.dir.sin()];
        Moving {
            shape,
            w: *self,
            along,
            side: [-along[1], along[0]],
            beat: dt / (self.height / crate::ocean::G).sqrt(),
            crest: self.pace() * dt,
            peel_at: self.peel * dt,
        }
    }
}

impl Moving<'_> {
    /// What the wave does to the water that lies at `x, y` on the flat sea.
    pub fn bend(&self, x: f32, y: f32) -> Bend {
        self.bent::<true>(x, y)
    }

    /// The same without its skin: `ribs` and `foam` stay 0. For all that only asks where the water is, at a third of the time.
    pub(crate) fn lift(&self, x: f32, y: f32) -> Bend {
        self.bent::<false>(x, y)
    }

    fn bent<const SKIN: bool>(&self, x: f32, y: f32) -> Bend {
        let w = &self.w;
        let (dx, dy) = (x - w.at[0], y - w.at[1]);
        let s = dx * self.side[0] + dy * self.side[1];
        let end = smooth((0.5 * w.width - s.abs()) / (0.35 * w.width)).max(0.0);
        if end <= 0.0 {
            return Bend::default();
        }
        let h = w.height;
        let k = s / h;
        // the crest line is not a ruler: it swings a little, and so do the height and the moment it breaks
        let swing = self.swing(k);
        let high =
            1.0 + 0.05 * noise(k / 5.0 + 80.0, w.seed) + 0.02 * noise(k / 1.3 + 11.0, w.seed);
        let phase = self.phase(s, end);
        let a = dx * self.along[0] + dy * self.along[1];
        let u = (a - self.crest) / h - swing;
        let ends = self.shape.ends();
        if u <= ends[0] || u >= ends[1] {
            return Bend {
                phase,
                u,
                ..Bend::default()
            };
        }
        // without a tube the wave stays at the moment the crest leans out, then goes to rolling water
        let to = if w.tube >= 1.0 || phase <= 0.0 {
            phase
        } else {
            w.tube * phase + (1.0 - w.tube) * tumble(phase)
        };
        let [mut ox, mut oz] = self.shape.at(u, to);
        // the lip: minus = its upper side, plus = the side over the tube
        let tip = self.shape.tip;
        let lip = u - tip;
        let d = lip.abs();
        // along the crest the water is drawn apart unevenly
        let kk = k + 0.09 * noise(k / 0.41 + 3.0, w.seed) + 0.03 * noise(k / 0.13 + 5.0, w.seed);
        let air = smooth((phase + 0.1) / 0.5) * smooth((4.2 - phase) / 1.2) * end;
        let (mut pair, mut gone) = (0.0, false);
        if d < 1.1 && air > 0.0 {
            pair = smooth((0.95 - d) / 0.5) * air;
            let on = smooth((1.1 - d) / 0.4) * air;
            let far = self.shape.at(tip - lip, to);
            let mid = [0.5 * (u + ox + tip - lip + far[0]), 0.5 * (oz + far[1])];
            let hold = sheet(kk, d, phase, w.seed);
            gone = air > 0.5 && hold <= 0.0;
            let thin = 1.0 - on * (1.0 - (0.14 + 0.86 * smooth(d / 0.95)) * smooth(hold));
            ox = mid[0] + thin * (u + ox - mid[0]) - u;
            oz = mid[1] + thin * (oz - mid[1]);
        }
        let (ox, oz) = (ox * h * end, oz * h * end * high);
        let body = smooth((u - ends[0]) / 4.0) * smooth((ends[1] - u) / 4.0) * end;
        let bend = Bend {
            off: [ox * self.along[0], ox * self.along[1], oz],
            body,
            phase,
            u,
            pair,
            twin: self.along.map(|v| -2.0 * lip * h * v),
            gone,
            ..Bend::default()
        };
        if !SKIN {
            return bend;
        }
        // water drawn up a steep face runs in ribs: long up the face, narrow along the crest
        let steep = smooth((phase + 5.0) / 4.5)
            * smooth((7.0 - phase) / 4.0)
            * smooth((u + 2.2) / 1.2)
            * smooth((2.0 - u) / 1.6)
            * end;
        let mut ribs = 0.0;
        if steep > 0.0 && pair < 1.0 {
            let at = k + 0.10 * noise(u * 1.3 + 9.0, w.seed);
            let v = u / 1.1;
            ribs = steep
                * (1.0 - pair)
                * (0.0070 * noise2(at / 0.13, v, w.seed)
                    + 0.0035 * noise2(at / 0.05, 1.7 * v + 20.0, w.seed));
        }
        if pair > 0.0 {
            // on the lip they are short and of every width, here strong and there none
            let much = 0.55 + 0.75 * noise2(kk / 0.6 + 7.0, d / 0.5, w.seed);
            let l = much.max(0.0)
                * (0.0100 * noise2(kk / 0.19 + 2.0, d / 0.42, w.seed)
                    + 0.0065 * noise2(kk / 0.067, d / 0.24 + 4.0, w.seed)
                    + 0.0035 * noise2(kk / 0.023, d / 0.13 + 8.0, w.seed));
            ribs += pair * l * if lip > 0.0 { -1.0 } else { 1.0 };
        }
        // white water boils where the lip went in, and rolls on
        let mut white = self.fresh(u, k, phase).max(self.burst(lip, k, phase)) * end;
        if white > 0.0 {
            let t = self.beat;
            let b = 0.62 * space(a / h / 0.30, k / 0.30, 1.1 * t, w.seed)
                + 0.34 * space(a / h / 0.12, k / 0.12, 1.5 * t + 7.0, w.seed)
                + 0.18 * space(a / h / 0.05, k / 0.05, 1.9 * t + 3.0, w.seed)
                + 0.09 * space(a / h / 0.02, k / 0.02, 2.3 * t + 5.0, w.seed);
            let calm = 1.0 / (1.0 + 0.35 * (tip + 0.5 - u).max(0.0));
            let big = space(a / h / 0.75, k / 0.75, 0.6 * t + 9.0, w.seed);
            ribs += white
                * calm
                * (0.085 * (b + 0.25) + 0.06 * big)
                * if lip > 0.0 { 1.0 - pair } else { 1.0 };
            // torn open between the boils: water shows through, more so as it ages
            let open = 0.25 * step(1.6, 2.4, phase) + 0.35 * step(2.6, 6.0, phase);
            white *= 1.0
                - (open + 0.45 * open.min(0.3)) * step(0.15, -0.45, b + 0.8 * big)
                - 0.12 * step(0.2, -0.3, b);
            white = white.max(0.0);
        }
        Bend {
            ribs: ribs * h,
            foam: self.foam(a, s, kk, u, phase, steep, body).max(white) * w.foam.min(1.0),
            ..bend
        }
    }

    fn swing(&self, k: f32) -> f32 {
        0.35 * noise(k / 9.0, self.w.seed) + 0.10 * noise(k / 2.7 + 40.0, self.w.seed)
    }

    /// Time since the lip started to fall at `s` metres along the crest.
    fn phase(&self, s: f32, end: f32) -> f32 {
        let (w, k) = (&self.w, s / self.w.height);
        let late = 0.30 * noise(k / 2.2 + 120.0, w.seed) + 0.10 * noise(k / 0.6 + 7.0, w.seed);
        let since = if w.peel.abs() < 1e-3 {
            0.0
        } else {
            (self.peel_at - s) / w.peel / self.unit()
        };
        // the ends of the crest are lower and break later
        since + late * smooth((since + 6.0) / 4.0) - 9.0 * (1.0 - end)
    }

    /// Seconds in one unit of the table's time.
    pub(crate) fn unit(&self) -> f32 {
        (self.w.height / crate::ocean::G).sqrt()
    }

    /// The water at `u` (wave heights across the wave, 0 = near the crest) and `s` (metres along it): its place on
    /// the flat sea, where it is, and what the wave does to it. `lip` = `u` counts from the lip's tip instead.
    pub(crate) fn place(&self, u: f32, s: f32, lip: bool) -> (V2, [f32; 3], Bend) {
        let w = &self.w;
        let u = if lip { u + self.shape.tip } else { u };
        let a = self.crest + (u + self.swing(s / w.height)) * w.height;
        let x = w.at[0] + a * self.along[0] + s * self.side[0];
        let y = w.at[1] + a * self.along[1] + s * self.side[1];
        let (p, b) = self.moved([x, y]);
        ([x, y], p, b)
    }

    /// The same for the water that lies at `at` on the flat sea.
    pub(crate) fn moved(&self, at: V2) -> ([f32; 3], Bend) {
        let b = self.lift(at[0], at[1]);
        ([at[0] + b.off[0], at[1] + b.off[1], b.off[2]], b)
    }

    /// The wave's own speed, m/s.
    pub(crate) fn run(&self) -> V2 {
        self.along.map(|v| v * self.w.pace())
    }

    pub(crate) fn height(&self) -> f32 {
        self.w.height
    }

    /// Where the wave goes, and the way along its crest.
    pub(crate) fn axes(&self) -> (V2, V2) {
        (self.along, self.side)
    }

    /// Where along the crest the lip started to fall `t` units ago, in metres.
    pub(crate) fn along_at(&self, t: f32) -> f32 {
        self.peel_at - t * self.unit() * self.w.peel
    }

    /// White water of the landed lip: 1 = all white. It stays behind as the wave goes on, and thins out.
    fn fresh(&self, u: f32, k: f32, phase: f32) -> f32 {
        if phase < 1.1 {
            return 0.0;
        }
        let tip = self.shape.tip;
        let ragged = 0.34 * noise2(k / 0.16, 0.8 * self.beat, self.w.seed ^ 41)
            + 0.22 * noise2(k / 0.05, 1.3 * self.beat, self.w.seed ^ 42)
            + 0.12 * noise2(k / 0.018, 1.7 * self.beat, self.w.seed ^ 43);
        let lip = u - tip;
        // on the lip and behind it: from the tip backwards
        let front = tip + 0.35 + 1.1 * smooth((phase - 1.35) / 1.6) + ragged;
        let ago = (front - 0.6 - u).max(0.0) * self.w.height / (self.w.pace() * self.unit());
        let back = step(1.15, 1.75, phase - ago)
            * smooth((0.45 + 0.5 * ragged - lip) / 0.30)
            * step(5.0, 1.2, ago);
        // the splash runs ahead of the place where it lands (that water lies 2.5 from the tip)
        let far = 3.0 + 1.5 * step(1.4, 3.0, phase) + ragged;
        let ahead = step(1.20, 1.60, phase)
            * smooth((far - lip) / 0.30)
            * step(2.05, 2.40, lip + 0.6 * ragged);
        // the tube shuts: white all through
        let shut = step(2.55, 3.3, phase + 0.7 * ragged)
            * smooth((lip - 0.1) / 0.3)
            * smooth((far - lip) / 0.30);
        back.max(ahead).max(shut)
    }

    /// The far end of the tube: thrown up by the landing lip, white water covers its wall and roof down to a ragged edge
    /// above the dark foot.
    fn burst(&self, lip: f32, k: f32, phase: f32) -> f32 {
        if !(0.2..2.4).contains(&lip) || !(1.0..4.5).contains(&phase) {
            return 0.0;
        }
        let (t, seed) = (self.beat, self.w.seed);
        let ragged = 0.30 * noise2(k / 0.21, 0.9 * t, seed ^ 51)
            + 0.20 * noise2(k / 0.07, 1.4 * t + 3.0, seed ^ 52)
            + 0.12 * noise2(k / 0.024, 1.7 * t + 6.0, seed ^ 53);
        let rag2 = 0.22 * noise2(lip / 0.3, k / 0.35 + 0.8 * t, seed ^ 54)
            + 0.12 * noise2(lip / 0.1, k / 0.12 + 1.6 * t, seed ^ 55);
        step(1.35, 1.85, phase + rag2) * step(1.22, 1.10, lip + 0.8 * ragged) * step(0.2, 0.6, lip)
    }

    /// Share of the surface under older foam: streaks, patches and nets, all fixed to the water. `a`, `s` = metres on
    /// the flat sea across and along the crest.
    #[allow(clippy::too_many_arguments)]
    fn foam(&self, a: f32, s: f32, kk: f32, u: f32, phase: f32, steep: f32, body: f32) -> f32 {
        let (w, h) = (&self.w, self.w.height);
        if w.foam <= 0.0 || body <= 0.0 {
            return 0.0;
        }
        let lip = u - self.shape.tip;
        let d = lip.abs();
        // three sizes of patches; the large ones are weak, or a camera that rides along sees foam at one moment and none at
        // the next
        let p = 0.34 * noise2(a / 7.5, s / 5.0, w.seed ^ 11)
            + 0.42 * noise2(a / 2.7 + 5.0, s / 1.9, w.seed ^ 12)
            + 0.24 * noise2(a / 0.8 + 9.0, s / 0.6, w.seed ^ 13);
        // on the face they are drawn out: long up the face, narrow along the crest
        let bent = s + 0.35 * noise2(a / 2.2, s / 1.7, w.seed ^ 14);
        let line = 0.40 * noise2(a / 4.2, bent / 0.47, w.seed ^ 15)
            + 0.46 * noise2(a / 2.3 + 3.0, bent / 0.19, w.seed ^ 16)
            + 0.28 * noise2(a / 1.2 + 6.0, bent / 0.065, w.seed ^ 17);
        // what earlier waves left in front, gathered as the face steepens, and behind the break
        let after = step(0.5, 4.0, phase) * smooth((0.5 - u) / 2.0);
        let much = -0.24 + 0.58 * steep + 0.45 * after + 0.22 * (w.foam - 1.0).max(-1.0);
        let q = much + p * (1.0 - 0.9 * steep) + line * (0.25 + 1.05 * steep);
        let mut c = 0.78 * step(0.02, 0.95, q);
        let thin = step(-0.20, 0.35, q);
        if thin > 0.0 && c < 0.9 {
            // old foam: a net of thin lines around open cells, also drawn out on the face
            let l = 1.0 + 2.2 * steep;
            let x = a / l + 0.16 * noise2(a / 0.5, s / 0.4, w.seed ^ 18);
            let y = bent + 0.16 * noise2(a / 0.5 + 30.0, s / 0.4, w.seed ^ 19);
            // the walls are of every strength, and gone in places
            let torn = 0.10 * noise2(a / 0.33, s / 0.27, w.seed ^ 26);
            let net = step(0.15 + torn, 0.0, web(x / 0.55, y / 0.55, w.seed ^ 20))
                .max(0.85 * step(0.17 - torn, 0.0, web(x / 0.21, y / 0.21, w.seed ^ 21)))
                .max(0.7 * step(0.22 + torn, 0.0, web(x / 0.085, y / 0.085, w.seed ^ 27)));
            c = c.max(thin * net * (0.10 + 0.34 * step(-0.10, 0.55, p)));
        }
        if c > 0.0 {
            // bubbles: the foam's edge is eaten away at every size
            let b = 0.50 * noise2(a / 0.11, bent / 0.075, w.seed ^ 28)
                + 0.42 * noise2(a / 0.042, bent / 0.03, w.seed ^ 29)
                + 0.34 * noise2(a / 0.017, bent / 0.013, w.seed ^ 30);
            c = (c * (1.0 + 0.75 * b) - 0.16 * (1.0 - c) + 0.10 * b).clamp(0.0, 1.0);
        }
        c *= smooth(body * 1.4);
        // the crest turns white from the first moment on: first its edge, then all of the falling sheet, in threads
        let on = step(-0.7, 0.9, phase) * step(9.0, 5.0, phase);
        if on > 0.0 {
            let wide = 0.08 + 0.62 * smooth((phase + 0.5) / 2.2);
            let wide = if lip > 0.0 { 0.45 * wide } else { wide };
            let edge = 1.0 - d / wide;
            if edge > -0.6 {
                // the threads wind about each other
                let kk = kk
                    + 0.050 * noise2(d / 0.22, s / h / 0.30, w.seed ^ 56)
                    + 0.018 * noise2(d / 0.08, s / h / 0.11, w.seed ^ 57);
                let thread = 0.55 * noise2(kk / 0.11, d / 0.30, w.seed ^ 22)
                    + 0.45 * noise2(kk / 0.036, d / 0.16 + 3.0, w.seed ^ 23)
                    + 0.30 * noise2(kk / 0.012, d / 0.07 + 5.0, w.seed ^ 24)
                    + 0.35 * noise(s / h / 0.55 + 8.0, w.seed ^ 25);
                c = c.max(on * step(0.15, 0.95, 0.8 * edge + 0.95 * thread));
            }
        }
        c
    }
}

/// How whole the falling sheet is, `d` wave heights from its tip: 0 and less = torn off, 1 = whole. Fingers of every
/// width at the edge, further in holes with strings between them.
fn sheet(kk: f32, d: f32, phase: f32, seed: u32) -> f32 {
    let reach = 0.40 * smooth((phase - 0.10) / 1.1) * smooth((3.4 - phase) / 1.2);
    if reach < 1e-3 {
        return 1.0;
    }
    let f = 0.40
        + 0.60 * noise(kk / 0.29 + 1.0, seed ^ 31)
        + 0.50 * noise(kk / 0.105 + 9.0, seed ^ 32)
        + 0.32 * noise(kk / 0.040 + 17.0, seed ^ 33)
        + 0.18 * noise(kk / 0.015 + 23.0, seed ^ 34);
    let cut = reach * f.max(0.03);
    let edge = (d - cut) / (0.03 + 0.12 * reach);
    let near = 1.0 - (d - cut) / (1.15 * reach);
    if near <= 0.0 {
        return edge.min(1.0);
    }
    let h = 0.75 * noise2(kk / 0.036, d / 0.15, seed ^ 35)
        + 0.45 * noise2(kk / 0.014, d / 0.075, seed ^ 36);
    edge.min((0.95 - 0.80 * near - h) / 0.28).min(1.0)
}

/// The moment to show for a wave that spills: past the lip as soon as it leans out.
fn tumble(t: f32) -> f32 {
    if t < 0.3 {
        t
    } else {
        0.3 + 4.7 * smooth((t - 0.3) / 3.0) + (t - 0.3).max(0.0) * 0.4
    }
}

//! Things on the water: where a boat floats and how a board rides a breaking wave.

use crate::sheet::{Now, Sea};
use crate::wave::Moving;

type V3 = [f32; 3];

/// A place on the water, for something that lies there.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub pos: V3,
    /// Out of the water.
    pub normal: V3,
    /// How the place itself moves, m/s: a rider goes this way.
    pub vel: V3,
    /// How the water there moves, m/s (0 for the wind sea, which is slow).
    pub flow: V3,
    /// Where this water lies on the flat sea.
    pub rest: [f32; 2],
}

fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] - b[i])
}
fn normal(p: V3, along: V3, across: V3) -> V3 {
    let (a, b) = (sub(along, p), sub(across, p));
    let n = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if l > 1e-12 {
        n.map(|v| v / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// How far across the wave (in wave heights) the face reaches the share `up` of the crest's height at `s` metres along.
fn climb(w: &Moving, s: f32, up: f32) -> f32 {
    let z = |u: f32| w.place(u, s, false).1[2];
    // from the crest, or the lip's edge, down the front to the trough
    const N: usize = 90;
    let u = |i: usize| -1.5 + 4.5 * i as f32 / N as f32;
    let h: Vec<f32> = (0..=N).map(|i| z(u(i))).collect();
    // the lowest place in front, and from there up the face to where it is highest first
    let low = (N / 3..=N).fold(N, |a, i| if h[i] < h[a] { i } else { a });
    let mut top = low;
    while top > 0 && h[top - 1] >= h[top] {
        top -= 1;
    }
    let want = h[low] + up.clamp(0.0, 1.0) * (h[top] - h[low]);
    // it rises all the way from `low` to `top`: halve
    let (mut a, mut b) = (u(top), u(low));
    for _ in 0..24 {
        let m = 0.5 * (a + b);
        if z(m) > want {
            a = m;
        } else {
            b = m;
        }
    }
    0.5 * (a + b)
}

impl Sea {
    /// A rider on big wave number `wave` (0 = the first) at `t` seconds, `ahead` metres along the crest from the place where
    /// the lip starts to fall, `up` of the way from the trough (0) to the top of the face (1). Ripples are left out: a
    /// board cuts through them.
    ///
    /// ```
    /// use kiln_water::{sheet::Sea, wave::Breaker};
    /// let w = Breaker { height: 6.0, peel: -6.0, ..Default::default() };
    /// let sea = Sea::new(Default::default(), vec![w], 0.0);
    /// let (low, high) = (sea.rider(1.0, 0, 9.0, 0.2).unwrap(), sea.rider(1.0, 0, 9.0, 0.8).unwrap());
    /// assert!(high.pos[2] > low.pos[2] + 1.0);
    /// // the face leans back from where the wave goes (+x), and the rider runs with it and away from the break (-y)
    /// assert!(low.normal[0] > 0.1 && low.vel[0] > 8.0 && low.vel[1] < -4.0);
    /// assert!(sea.rider(1.0, 1, 9.0, 0.2).is_none()); // there is no second wave
    /// ```
    pub fn rider(&self, t: f64, wave: usize, ahead: f32, up: f32) -> Option<Spot> {
        let w = self.breakers.get(wave)?;
        let at = |t: f64| {
            let now = w.moving(&self.shape, t);
            let s = now.along_at(0.0) + ahead * w.peel.signum();
            let u = climb(&now, s, up);
            let (rest, mut p, _) = now.place(u, s, false);
            p[2] += self.level;
            (now, s, u, p, rest)
        };
        let (now, s, u, pos, rest) = at(t);
        let e = 0.04;
        let side = |du: f32, ds: f32| {
            let mut p = now.place(u + du, s + ds, false).1;
            p[2] += self.level;
            p
        };
        let dt = 0.02;
        let (a, b) = (at(t - dt).3, at(t + dt).3);
        Some(Spot {
            pos,
            normal: normal(pos, side(e / w.height, 0.0), side(0.0, e)),
            vel: sub(b, a).map(|v| v / (2.0 * dt as f32)),
            flow: {
                let water = |t: f64| w.moving(&self.shape, t).moved(rest).0;
                sub(water(t + dt), water(t - dt)).map(|v| v / (2.0 * dt as f32))
            },
            rest,
        })
    }
}

impl Now<'_> {
    /// The water that is at `x, y` now (not on the flat sea), as something `size` metres long feels it.
    ///
    /// ```
    /// use kiln_water::sheet::Sea;
    /// let sea = Sea::new(Default::default(), vec![], 2.0);
    /// let s = sea.at(3.0).surface(4.0, -7.0, 3.0);
    /// assert!((s.pos[0] - 4.0).abs() < 0.02 && (s.pos[1] + 7.0).abs() < 0.02);
    /// assert!((s.pos[2] - 2.0).abs() < 2.0 && s.normal[2] > 0.8);
    /// ```
    pub fn surface(&self, x: f32, y: f32, size: f32) -> Spot {
        let find = |x: f32, y: f32| {
            let (mut a, mut b) = (x, y);
            let mut p = [x, y, self.level];
            for _ in 0..12 {
                p = self.point(a, b, size).pos;
                let d = [x - p[0], y - p[1]];
                if d[0].abs().max(d[1].abs()) < 1e-3 {
                    break;
                }
                (a, b) = (a + 0.8 * d[0], b + 0.8 * d[1]);
            }
            (p, [a, b])
        };
        let e = 0.5 * size.max(0.02);
        let (l, r, f, k) = (
            find(x - e, y).0,
            find(x + e, y).0,
            find(x, y + e).0,
            find(x, y - e).0,
        );
        let (mut pos, rest) = find(x, y);
        // it lies on all of its length, not on one point
        pos[2] = 0.5 * pos[2] + 0.125 * (l[2] + r[2] + f[2] + k[2]);
        let n = normal([0.0; 3], sub(r, l), sub(f, k));
        Spot {
            pos,
            normal: n,
            vel: [0.0; 3],
            flow: [0.0; 3],
            rest,
        }
    }
}

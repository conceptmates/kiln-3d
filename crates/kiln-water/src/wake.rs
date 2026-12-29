//! What a thing leaves on the water it goes through: churned water behind it, two arms that spread, a clear dark gap
//! along its edge with a thin line of foam outside, drops off the edge that digs in, and in a turn a fan of spray to the
//! outside.
//!
//! The way of the thing is kept on the flat sea ([`Mark::rest`]), so a wave carries the wake with it, up its face too.

use crate::noise::{plane, rand, step, web};
use crate::ocean::G;
use crate::sheet::{Now, Sea};
use crate::spray::Drop;

type V3 = [f32; 3];

/// Seconds a wake can be seen.
pub const LIFE: f64 = 4.0;
/// Seconds between two places of a trail.
const EVERY: f64 = 1.0 / 30.0;

/// Where a thing is at one time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mark {
    /// The place of its water on the flat sea.
    pub rest: [f32; 2],
    pub pos: V3,
    pub vel: V3,
    /// Speed of the water it lies on.
    pub flow: V3,
    /// Its own up, and that of the water.
    pub up: V3,
    pub normal: V3,
}

/// A thing on the water and its way: a mark every `every` seconds from `start` on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hull {
    /// Metres, along its way and across.
    pub long: f32,
    pub wide: f32,
    /// How much of it all, 0 = none, 1 = as is usual.
    pub wake: f32,
    pub seed: u32,
    pub start: f64,
    pub every: f64,
    pub marks: Vec<Mark>,
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] - b[i])
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(a: V3) -> Option<V3> {
    let l = dot(a, a).sqrt();
    (l > 1e-6).then(|| a.map(|v| v / l))
}

impl Hull {
    /// Where it is at `t` seconds; before the first mark and after the last it stands still.
    ///
    /// ```
    /// use kiln_water::wake::{Hull, Mark};
    /// let at = |x: f32| Mark { rest: [x, 0.0], ..Default::default() };
    /// let h = Hull { every: 0.5, marks: vec![at(0.0), at(2.0)], ..Default::default() };
    /// assert_eq!((h.at(0.25).rest[0], h.at(9.0).rest[0]), (1.0, 2.0));
    /// ```
    pub fn at(&self, t: f64) -> Mark {
        let Some(last) = self.marks.len().checked_sub(1) else {
            return Mark::default();
        };
        let k = ((t - self.start) / self.every.max(1e-6)).clamp(0.0, last as f64);
        let i = (k as usize).min(last.saturating_sub(1));
        let (a, b, f) = (
            &self.marks[i],
            &self.marks[(i + 1).min(last)],
            (k - i as f64) as f32,
        );
        let mix = |a: V3, b: V3| std::array::from_fn(|c| a[c] + f * (b[c] - a[c]));
        Mark {
            rest: std::array::from_fn(|c| a.rest[c] + f * (b.rest[c] - a.rest[c])),
            pos: mix(a.pos, b.pos),
            vel: mix(a.vel, b.vel),
            flow: mix(a.flow, b.flow),
            up: mix(a.up, b.up),
            normal: mix(a.normal, b.normal),
        }
    }

    /// Its speed through the water at `t`, m/s.
    fn speed(&self, t: f64) -> f32 {
        let (a, b) = (self.at(t - 0.5 * EVERY).rest, self.at(t + 0.5 * EVERY).rest);
        (b[0] - a[0]).hypot(b[1] - a[1]) / EVERY as f32
    }

    /// How hard it turns in the water at `t`: the pull to its right, in shares of gravity.
    fn turn(&self, t: f64) -> f32 {
        const D: f64 = 0.08;
        let r = [-D, 0.0, D].map(|d| self.at(t + d).rest);
        let go: [f32; 2] = std::array::from_fn(|c| r[2][c] - r[0][c]);
        let pull: [f32; 2] = std::array::from_fn(|c| r[2][c] - 2.0 * r[1][c] + r[0][c]);
        let l = go[0].hypot(go[1]);
        if l < 1e-4 {
            return 0.0;
        }
        (pull[0] * go[1] - pull[1] * go[0]) / l / (D * D) as f32 / G
    }

    /// Half its width `x` metres behind its bow.
    fn half(&self, x: f32) -> f32 {
        let k = (2.0 * x / self.long - 1.0).abs().min(1.0);
        0.5 * self.wide * (1.0 - k.powf(2.7)).powf(0.6)
    }
}

/// How strong a wake is at `v` m/s: a thing that planes cuts a white line.
fn strong(v: f32) -> f32 {
    step(0.7, 4.0, v) * (1.0 + 1.2 * step(6.0, 12.0, v))
}

/// One place of a trail: where that water is now, metres behind the middle, seconds ago, speed then.
#[derive(Clone, Copy, Debug)]
struct Bead {
    pos: V3,
    far: f32,
    age: f32,
    v: f32,
}

/// The wake of one thing at one time.
pub(crate) struct Trail {
    beads: Vec<Bead>,
    /// The way it goes now.
    fwd: V3,
    low: V3,
    high: V3,
    hull: Hull,
}

impl Trail {
    pub(crate) fn new(h: &Hull, now: &Now, t: f64) -> Option<Trail> {
        if h.wake <= 0.0 || h.marks.is_empty() || h.long <= 0.0 {
            return None;
        }
        let mut beads: Vec<Bead> = vec![];
        for k in 0..=(LIFE / EVERY) as usize {
            let ago = k as f64 * EVERY;
            if t - ago < h.start - 1e-9 {
                break;
            }
            let r = h.at(t - ago).rest;
            let pos = now.point(r[0], r[1], h.long).pos;
            let far = beads.last().map_or(0.0, |b| {
                let d = sub(pos, b.pos);
                b.far + dot(d, d).sqrt()
            });
            beads.push(Bead {
                pos,
                far,
                age: ago as f32,
                v: h.speed(t - ago),
            });
        }
        if beads.iter().all(|b| strong(b.v) <= 0.0) {
            return None;
        }
        let fwd = unit(h.at(t).vel).or_else(|| unit(sub(beads[0].pos, beads.get(1)?.pos)))?;
        let wide = h.wide + 0.4 * beads.last()?.far.min(16.0 * h.long) + 0.6 * h.long;
        let edge = |f: fn(f32, f32) -> f32, by: f32| -> V3 {
            std::array::from_fn(|c| beads.iter().map(|b| b.pos[c]).reduce(f).unwrap_or(0.0) + by)
        };
        let (low, high) = (edge(f32::min, -wide), edge(f32::max, wide));
        let hull = Hull {
            marks: vec![],
            ..h.clone()
        };
        Some(Trail {
            beads,
            fwd,
            low,
            high,
            hull,
        })
    }

    /// Share of foam and height of the water at `p`, whose water lies at `rest` on the flat sea.
    pub(crate) fn at(&self, p: V3, rest: [f32; 2]) -> (f32, f32) {
        if (0..3).any(|c| p[c] < self.low[c] || p[c] > self.high[c]) {
            return (0.0, 0.0);
        }
        let h = &self.hull;
        let c = sub(p, self.beads[0].pos);
        let on = dot(c, self.fwd);
        // x = metres behind the bow, d = metres from the middle line
        let (x, d, age, v) = if on > 0.0 {
            let side = sub(c, self.fwd.map(|f| f * on));
            (
                0.5 * h.long - on,
                dot(side, side).sqrt(),
                0.0,
                self.beads[0].v,
            )
        } else {
            let mut best = (f32::MAX, 0.0, 0.0, 0.0);
            for w in self.beads.windows(2) {
                let (a, b) = (w[0], w[1]);
                let (l, q) = (sub(b.pos, a.pos), sub(p, a.pos));
                let ll = dot(l, l);
                let f = if ll > 1e-9 {
                    (dot(q, l) / ll).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let e = sub(q, l.map(|v| v * f));
                let e = dot(e, e);
                if e < best.0 {
                    let mix = |a: f32, b: f32| a + f * (b - a);
                    best = (e, mix(a.far, b.far), mix(a.age, b.age), mix(a.v, b.v));
                }
            }
            if best.0 == f32::MAX {
                return (0.0, 0.0);
            }
            (best.1 + 0.5 * h.long, best.0.sqrt(), best.2, best.3)
        };
        let k = strong(v) * h.wake;
        if x < 0.0 || k <= 0.0 {
            return (0.0, 0.0);
        }
        let old = step(LIFE as f32, 0.6 * LIFE as f32, age);
        let grain = {
            let s = h.wide.clamp(0.3, 2.0);
            let n = |w: f32, i: u32| plane(rest[0] / (w * s), rest[1] / (w * s), h.seed ^ i);
            0.40 * n(0.9, 3) + 0.38 * n(0.33, 5) + 0.42 * n(0.10, 7)
        };
        // foam opens to a net of bubbles as it gets old: `open` 0 = whole, 1 = only the walls are left
        let net = |f: f32, open: f32| {
            let bent = [rest[0] + 0.10 * grain, rest[1] - 0.10 * grain];
            let (a, b) = (
                web(bent[0] / 0.42, bent[1] / 0.42, h.seed ^ 11),
                web(bent[0] / 0.13, bent[1] / 0.13, h.seed ^ 13),
            );
            f * (1.0 - open * (0.75 * step(0.10, 0.40, a) + 0.45 * step(0.12, 0.45, b)).min(1.0))
        };
        let bell = |x: f32| (-x * x).exp();
        let (mut foam, mut up) = (0.0f32, 0.0f32);
        let half = 0.5 * h.wide;
        if x < h.long {
            // along the edge: a clear gap, dark, then a thin line of foam that gets wider towards the stern
            let (e, y) = (d - h.half(x), x / h.long);
            let w = h.wide * (0.10 + 0.25 * y);
            foam = step(0.02, 0.09, e / h.wide)
                * bell((e - w).max(0.0) / w)
                * (0.35 + 0.65 * y + 0.7 * grain);
        } else {
            // churned water behind the stern: white, then in shreds
            let behind = x - h.long;
            let w = half * (0.75 + 0.55 * (behind / h.long).sqrt());
            let much = 1.15 * (-age / 0.9).exp() + 0.25 * (-age / 2.5).exp();
            let churn = step(1.3, 0.45, (d + 0.45 * w * grain) / w)
                * (much + (1.4 - much).max(0.0) * 0.65 * grain);
            foam = foam.max(net(churn, step(0.1, 1.6 + 1.2 * step(6.0, 12.0, v), age)));
        }
        // the arms: as wide as Kelvin's wake for what goes slowly, narrower for what planes
        let froude = v / (G * h.long).sqrt();
        let arm = half + 0.35 * (1.3 / froude.max(1e-3)).min(1.0) * x;
        let w = (0.15 * h.wide + 0.028 * x) * (1.0 + 0.7 * grain).max(0.2);
        let fade = (-x / (7.0 * h.long)).exp() * step(0.0, 0.7 * h.long, x);
        // in pieces, as each little wave of the arm breaks by itself
        let piece = 0.95
            + 0.6
                * plane(
                    rest[0] / (0.35 * h.long),
                    rest[1] / (0.35 * h.long),
                    h.seed ^ 17,
                );
        let crest = bell((d - arm - 0.3 * w * grain) / w) * fade * (piece + 0.8 * grain);
        foam = foam.max(net(crest, 0.8 * step(0.0, 3.0 * h.long, x)));
        let high = (0.14 * h.wide).min(0.05 * v * v / G);
        up += high * fade * bell((d - arm) / (0.24 * h.wide + 0.05 * x));
        up -= 0.8 * high * fade * bell(d / (0.8 * half + 0.02 * x)) * step(0.5 * h.long, h.long, x);
        ((foam * k * old).clamp(0.0, 1.0), up * k.min(1.5) * old)
    }
}

/// How drops leave the edge.
struct Off {
    /// How many a second for each metre at 10 m/s.
    rate: f32,
    /// Seconds they last.
    life: f32,
    size: [f32; 2],
    /// Times its size at the end; more than 1 is mist.
    grow: f32,
    dense: f32,
    drag: f32,
    /// Share of gravity.
    fall: f32,
    /// Only in turns: the fan that the edge throws to the outside.
    fan: bool,
}
const OFF: [Off; 4] = [
    Off {
        rate: 16000.0,
        life: 0.7,
        size: [0.004, 0.030],
        grow: 1.0,
        dense: 0.95,
        drag: 0.7,
        fall: 1.0,
        fan: false,
    },
    Off {
        rate: 3000.0,
        life: 0.8,
        size: [0.03, 0.10],
        grow: 4.5,
        dense: 0.42,
        drag: 1.4,
        fall: 0.5,
        fan: false,
    },
    Off {
        rate: 6000.0,
        life: 1.2,
        size: [0.035, 0.11],
        grow: 5.0,
        dense: 0.50,
        drag: 0.9,
        fall: 0.62,
        fan: true,
    },
    Off {
        rate: 8500.0,
        life: 1.4,
        size: [0.005, 0.034],
        grow: 1.0,
        dense: 0.95,
        drag: 0.40,
        fall: 1.0,
        fan: true,
    },
];
/// How much of a fan there is when a thing turns with `g` times gravity.
fn fan(g: f32) -> f32 {
    step(0.08, 0.65, g.abs())
}
const SLOT: f64 = 1.0 / 60.0;

impl Sea {
    /// The most drops that [`Sea::rails`] can return.
    pub(crate) fn most_rails(&self) -> usize {
        let one = |h: &Hull| {
            let v = h
                .marks
                .windows(2)
                .map(|w| (w[1].rest[0] - w[0].rest[0]).hypot(w[1].rest[1] - w[0].rest[1]));
            let v = v.fold(0.0, f32::max) / h.every.max(1e-6) as f32;
            let n: f32 = OFF
                .iter()
                .map(|k| {
                    (k.rate * h.long * h.wake * strong(v).max(1.0) * 0.1 * v * SLOT as f32 + 1.0)
                        * (k.life / SLOT as f32 + 2.0)
                })
                .sum();
            if h.wake > 0.0 {
                n as usize
            } else {
                0
            }
        };
        self.hulls.iter().map(one).sum()
    }

    /// Drops off the edges of what goes through the water, at `t` seconds.
    pub(crate) fn rails(&self, t: f64, air: V3) -> Vec<Drop> {
        let mut out = vec![];
        for h in self
            .hulls
            .iter()
            .filter(|h| h.wake > 0.0 && !h.marks.is_empty())
        {
            for (i, k) in OFF.iter().enumerate() {
                let first = ((t - f64::from(k.life)) / SLOT).floor() as i64;
                for slot in first..=(t / SLOT).floor() as i64 {
                    let born = slot as f64 * SLOT;
                    if born < h.start {
                        continue;
                    }
                    let (m, v) = (h.at(born), h.speed(born));
                    let turn = h.turn(born);
                    let much = strong(v) * h.wake * if k.fan { fan(turn) } else { 1.0 };
                    let seed =
                        h.seed ^ (i as u32 + 1) << 20 ^ (slot as u32).wrapping_mul(0x9E37_79B1);
                    let many =
                        (k.rate * h.long * much * 0.1 * v * SLOT as f32 + rand(0, seed)) as u32;
                    let (Some(n), Some(f)) = (unit(m.normal), unit(m.vel)) else {
                        continue;
                    };
                    let Some(right) = unit(cross(f, n)) else {
                        continue;
                    };
                    // a face is hollow: the water at its bow and at its stern, from the middle
                    let water = |t: f64, q: [f32; 2]| -> V3 {
                        let mut p = [q[0], q[1], 0.0];
                        for w in &self.breakers {
                            let b = w.moving(&self.shape, t).moved(q).0;
                            p = std::array::from_fn(|c| {
                                p[c] + b[c] - if c < 2 { q[c] } else { 0.0 }
                            });
                        }
                        p
                    };
                    let along =
                        |ahead: f32| water(born, h.at(born + f64::from(ahead / v.max(0.5))).rest);
                    let mid = along(0.0);
                    let (bow, stern) = (
                        sub(along(0.5 * h.long), mid),
                        sub(along(-0.5 * h.long), mid),
                    );
                    // the same water now, and which way it faces
                    let q = m.rest;
                    let here = water(t, q);
                    let (dx, dy) = (water(t, [q[0] + 0.1, q[1]]), water(t, [q[0], q[1] + 0.1]));
                    let faces = unit(cross(sub(dx, here), sub(dy, here))).unwrap_or(n);
                    let gone: V3 = std::array::from_fn(|c| m.pos[c] + here[c] - mid[c]);
                    // the side that leans into the water throws most
                    let lean = (0.5 + 1.5 * dot(sub(m.up, n), right)).clamp(0.08, 0.92);
                    // in a turn the outside does, and there goes the fan
                    let lean = lean + fan(turn) * (if turn > 0.0 { 0.04 } else { 0.96 } - lean);
                    for j in 0..many {
                        let s = seed ^ j.wrapping_mul(0x85EB_CA6B);
                        let r = |i: u32| rand(i, s);
                        let age = (t - born) as f32 - r(1) * SLOT as f32;
                        if !(0.0..k.life).contains(&age) {
                            continue;
                        }
                        // the bow half cuts, the stern leaves
                        let x = h.long * (0.25 + 0.75 * r(2).sqrt());
                        let side = if r(3) < lean { 1.0 } else { -1.0 };
                        let (o, on) = (side * h.half(x.min(0.97 * h.long)), 0.5 * h.long - x);
                        let hard = (0.35 + 0.65 * r(4) * r(5)) * (0.65 + 0.35 * x / h.long) * v;
                        let (away, rise, along) = if k.fan {
                            // rays from behind to well ahead, some longer than others, that come and go with the chop
                            let (up, a) = (0.05 + 1.35 * r(6), -0.80 + 1.85 * r(8));
                            let finger = plane(born as f32 * 7.0 + 1.3 * a, 3.6 * up, h.seed ^ 23);
                            // the long rays are drops, mist stays with the crowd
                            let far = if k.grow > 1.0 { 0.40 } else { 0.85 };
                            let hard = v
                                * (0.95 + far * finger).max(0.2)
                                * (0.60 + 0.40 * r(7).sqrt())
                                * (0.5 + 0.5 * fan(turn));
                            (
                                side * hard * 0.66 * up.cos() * (0.35 + 0.65 * a.cos()),
                                hard * (0.10 + 0.62 * up.sin()) * (0.35 + 0.65 * a.cos()),
                                1.05 * a.sin() * hard / v.max(0.5),
                            )
                        } else {
                            (
                                side * hard * (0.08 + 0.26 * r(6)),
                                hard * (0.25 + 0.75 * r(7)),
                                0.05 + 0.20 * r(8),
                            )
                        };
                        let v0: V3 = std::array::from_fn(|c| {
                            m.flow[c]
                                + along * (m.vel[c] - m.flow[c])
                                + away * right[c]
                                + rise * n[c]
                        });
                        let still = [air[0], air[1], -k.fall * G / k.drag];
                        let e = (-k.drag * age).exp();
                        let g = 2.0 * on / h.long;
                        let from: V3 = std::array::from_fn(|c| {
                            // through stern, middle and bow
                            let bend =
                                0.5 * g * (bow[c] - stern[c]) + 0.5 * g * g * (bow[c] + stern[c]);
                            m.pos[c] + bend + o * right[c] + 0.02 * n[c]
                        });
                        let y = age / k.life;
                        let wide = 1.0 + (k.grow - 1.0) * y.sqrt();
                        let dense = if k.fan && k.grow > 1.0 {
                            // the same water in a wider puff
                            // and none so thin that it is only a grain in the sky
                            k.dense * step(0.0, 0.06, y) * (1.0 - y).powf(1.8) / wide - 0.022
                        } else if k.grow > 1.0 {
                            k.dense * step(0.0, 0.08, y) * (1.0 - y)
                        } else {
                            k.dense * step(1.0, 0.8, y)
                        };
                        let pos: V3 = std::array::from_fn(|c| {
                            from[c] + still[c] * age + (v0[c] - still[c]) * (1.0 - e) / k.drag
                        });
                        if dot(sub(pos, gone), faces) < 0.0 {
                            continue; // back in the water
                        }
                        out.push(Drop {
                            pos,
                            vel: std::array::from_fn(|c| still[c] + (v0[c] - still[c]) * e),
                            size: k.size[0] * (k.size[1] / k.size[0]).powf(r(9) * r(10)) * wide,
                            dense,
                        });
                    }
                }
            }
        }
        out.retain(|d| d.dense > 1e-3);
        out
    }
}

//! Drops and mist of the big waves. Every one is a formula of time: it leaves the water at a moment and a place that its
//! number gives, and flies on a path that needs no steps. So any frame can be made alone, and the drops know their
//! speed for motion blur.

use crate::noise::{rand, step};
use crate::ocean::G;
use crate::sheet::Sea;
use crate::wave::Moving;
use rayon::prelude::*;

type V3 = [f32; 3];

/// One drop, or one soft card of mist.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Drop {
    pub pos: V3,
    pub vel: V3,
    /// Radius, metres.
    pub size: f32,
    /// Share of the light it stops in its middle.
    pub dense: f32,
}

/// Where a kind of spray starts and how it flies. Times are in the wave's units unless they say seconds.
struct Kind {
    /// From, to: time since the lip started to fall.
    when: [f32; 2],
    /// Place across the lip, wave heights from its tip.
    across: [f32; 2],
    /// How many a second for each metre of crest.
    rate: f32,
    /// Seconds one lasts.
    life: f32,
    size: [f32; 2],
    /// Times its size at the end.
    grow: f32,
    dense: f32,
    /// Own speed: on with the wave, up, along the crest towards the open side; and how much each varies.
    kick: V3,
    vary: V3,
    /// Part of the water's own speed it starts with.
    own: f32,
    /// How fast the air takes it along, 1/s.
    drag: f32,
    /// Share of gravity that is left (mist floats).
    fall: f32,
    /// 1 = starts between the lip and the face, in the tube.
    inside: f32,
}

const KINDS: [Kind; 9] = [
    // the veil that the wind tears back from the crest
    Kind {
        when: [-0.45, 1.6],
        across: [-0.55, -0.02],
        rate: 6000.0,
        life: 3.4,
        size: [0.03, 0.18],
        grow: 9.0,
        dense: 0.13,
        kick: [-1.6, 4.4, 0.0],
        vary: [1.8, 4.6, 0.6],
        own: 0.30,
        drag: 1.1,
        fall: 0.07,
        inside: 0.0,
    },
    // and its drops
    Kind {
        when: [-0.30, 1.6],
        across: [-0.40, 0.02],
        rate: 1900.0,
        life: 1.1,
        size: [0.005, 0.016],
        grow: 1.0,
        dense: 0.9,
        kick: [0.3, 2.2, 0.0],
        vary: [1.2, 1.9, 1.0],
        own: 0.85,
        drag: 0.7,
        fall: 0.9,
        inside: 0.0,
    },
    // fingers of the lip that come apart
    Kind {
        when: [0.35, 1.45],
        across: [-0.10, 0.06],
        rate: 9000.0,
        life: 0.8,
        size: [0.006, 0.030],
        grow: 1.0,
        dense: 0.95,
        kick: [0.3, 0.1, 0.0],
        vary: [0.7, 0.7, 0.6],
        own: 1.0,
        drag: 0.15,
        fall: 1.0,
        inside: 0.0,
    },
    // where the lip lands: a wall of white, mist above it, and drops
    Kind {
        when: [1.35, 2.8],
        across: [-0.40, -0.12],
        rate: 2600.0,
        life: 0.7,
        size: [0.03, 0.12],
        grow: 2.4,
        dense: 0.50,
        kick: [4.2, 3.0, 0.3],
        vary: [2.0, 3.0, 1.4],
        own: 0.2,
        drag: 1.2,
        fall: 0.9,
        inside: 0.0,
    },
    Kind {
        when: [1.55, 3.6],
        across: [-0.60, -0.15],
        rate: 1500.0,
        life: 2.0,
        size: [0.10, 0.30],
        grow: 4.0,
        dense: 0.13,
        kick: [2.2, 6.0, -0.6],
        vary: [2.0, 3.4, 1.8],
        own: 0.25,
        drag: 1.4,
        fall: 0.30,
        inside: 0.0,
    },
    Kind {
        when: [1.25, 2.7],
        across: [-0.15, 0.02],
        rate: 6000.0,
        life: 1.3,
        size: [0.006, 0.030],
        grow: 1.0,
        dense: 0.95,
        kick: [3.6, 4.6, 0.3],
        vary: [2.6, 3.4, 1.9],
        own: 0.25,
        drag: 0.3,
        fall: 1.0,
        inside: 0.0,
    },
    // the breath of the tube
    Kind {
        when: [1.6, 2.6],
        across: [0.0, 1.0],
        rate: 60.0,
        life: 0.7,
        size: [0.06, 0.16],
        grow: 2.2,
        dense: 0.16,
        kick: [0.3, 0.5, 2.2],
        vary: [1.0, 1.2, 2.2],
        own: 0.4,
        drag: 1.5,
        fall: 0.3,
        inside: 1.0,
    },
    Kind {
        when: [1.25, 2.4],
        across: [0.0, 1.0],
        rate: 1800.0,
        life: 0.8,
        size: [0.005, 0.020],
        grow: 1.0,
        dense: 0.9,
        kick: [0.5, 1.4, 3.6],
        vary: [1.4, 2.0, 3.0],
        own: 0.4,
        drag: 0.4,
        fall: 1.0,
        inside: 1.0,
    },
    // rolling white water smokes
    Kind {
        when: [2.6, 9.0],
        across: [-1.6, 0.3],
        rate: 600.0,
        life: 1.6,
        size: [0.15, 0.45],
        grow: 3.5,
        dense: 0.12,
        kick: [0.6, 2.6, 0.0],
        vary: [1.4, 1.8, 1.2],
        own: 0.5,
        drag: 1.7,
        fall: 0.25,
        inside: 0.0,
    },
];

/// Of the puffs of mist that are `wide` times as wide as at birth, `1 / (1 + THIN (wide - 1))` stay, and each of these stops the
/// light of those that went. With all of them a thousand lay behind one another where the veil is old, and every ray asked each.
const THIN: f32 = 0.625;
/// From this share of its time on a puff that will not stay fades.
const FADES: f32 = 0.7;

impl Kind {
    /// How many times as wide as at birth its puffs are after the share `x` of their life.
    fn wide(&self, x: f32) -> f32 {
        1.0 + (self.grow - 1.0) * x.sqrt()
    }

    /// The share of them that is left then.
    fn left(&self, x: f32) -> f32 {
        1.0 / (1.0 + THIN * (self.wide(x) - 1.0))
    }

    /// How much there still is then of the puff that drew `by`, 0 to 1. A drop stays whole.
    fn stays(&self, x: f32, by: f32) -> f32 {
        if self.grow > 1.0 {
            1.0 - step(FADES, 1.0, by / self.left(x))
        } else {
            1.0
        }
    }

    /// What a puff stops then that would stop `one` if none had gone: as much light goes through all of them as before.
    fn stops(&self, x: f32, one: f32) -> f32 {
        1.0 - (1.0 - one).powf(2.0 / ((1.0 + FADES) * self.left(x)))
    }

    /// The mean of [`Kind::left`] over a life.
    fn mean_left(&self) -> f32 {
        (0..64).map(|i| self.left((i as f32 + 0.5) / 64.0)).sum::<f32>() / 64.0
    }
}

/// Births are drawn in slots of this many seconds.
const SLOT: f64 = 1.0 / 48.0;

impl Sea {
    /// The most drops [`Sea::spray`] can return.
    pub fn most_spray(&self) -> usize {
        let one = |w: &crate::wave::Breaker| -> f32 {
            let unit = (w.height / G).sqrt();
            // the bursts along the crest, summed up in steps
            let step = 0.1f32;
            let mut sum = vec![0.0f32];
            for i in 0..(w.width / step) as usize {
                sum.push(sum[i] + burst(i as f32 * step - 0.5 * w.width));
            }
            KINDS
                .iter()
                .map(|k| {
                    let m = ((k.when[1] - k.when[0]) * unit * w.peel.abs()).min(w.width);
                    // the stretch of crest with the most of it
                    let n = ((m / step) as usize).clamp(1, sum.len().max(2) - 1);
                    let most = sum
                        .windows(n + 1)
                        .map(|s| (s[n] - s[0]) / n as f32)
                        .fold(0.0, f32::max);
                    let born = k.rate * w.spray * m * (k.life * k.mean_left() + 2.0 * SLOT as f32)
                        + 8.0 * k.life / SLOT as f32;
                    // each is there or not by chance: five times the spread more
                    born * most + 5.0 * born.sqrt()
                })
                .sum()
        };
        self.breakers.iter().map(one).sum::<f32>() as usize + self.most_rails()
    }

    /// The drops and the mist in the air at `t` seconds.
    ///
    /// ```
    /// use kiln_water::{sheet::Sea, wave::Breaker};
    /// let sea = Sea::new(Default::default(), vec![Breaker { peel: -6.0, ..Default::default() }], 0.0);
    /// let all = sea.spray(0.0);
    /// assert!(all.len() > 10_000 && all.len() <= sea.most_spray());
    /// assert!(all == sea.spray(0.0)); // the same time is the same spray
    /// ```
    pub fn spray(&self, t: f64) -> Vec<Drop> {
        let mut out = vec![];
        let wind = &self.ocean.wind;
        // the air close to the water is slower than 10 m up
        let air = [
            0.75 * wind.speed * wind.dir.cos(),
            0.75 * wind.speed * wind.dir.sin(),
            0.0,
        ];
        for (n, w) in self.breakers.iter().enumerate() {
            if w.spray <= 0.0 || w.peel.abs() < 1e-3 {
                continue;
            }
            for (i, k) in KINDS.iter().enumerate() {
                let last = (t / SLOT).floor() as i64;
                let first = ((t - f64::from(k.life)) / SLOT).floor() as i64;
                let part: Vec<Drop> = (first..=last)
                    .into_par_iter()
                    .flat_map_iter(|slot| {
                        let seed = w.seed
                            ^ (n as u32) << 8
                            ^ (i as u32) << 16
                            ^ (slot as u32).wrapping_mul(0x9E37_79B1);
                        let born = slot as f64 * SLOT;
                        let now = w.moving(&self.shape, born);
                        let soon = w.moving(&self.shape, born + 0.02);
                        let half = 0.5 * w.width;
                        let (a, b) = (now.along_at(k.when[0]), now.along_at(k.when[1]));
                        let (a, b) = (a.min(b).clamp(-half, half), a.max(b).clamp(-half, half));
                        let many =
                            (k.rate * w.spray * (b - a) * SLOT as f32 + rand(0, seed)) as u32;
                        (0..many)
                            .filter_map(move |j| {
                                one(
                                    k,
                                    &now,
                                    &soon,
                                    a,
                                    b,
                                    w.peel.signum(),
                                    air,
                                    (t - born) as f32,
                                    seed ^ j.wrapping_mul(0x85EB_CA6B),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
                out.extend(part);
            }
        }
        for d in &mut out {
            d.pos[2] += self.level;
        }
        out.extend(self.rails(t, air));
        out
    }
}

/// Share of the drops that really start at `s` metres along the crest.
fn burst(s: f32) -> f32 {
    use crate::noise::line;
    let b = 0.22 + 0.75 * line(s / 2.6, 3) + 0.45 * line(s / 0.8, 4) + 0.30 * line(s / 0.23, 5);
    b.clamp(0.04, 1.0)
}

#[allow(clippy::too_many_arguments)]
fn one(
    k: &Kind,
    now: &Moving,
    soon: &Moving,
    a: f32,
    b: f32,
    side: f32,
    air: V3,
    age: f32,
    seed: u32,
) -> Option<Drop> {
    let r = |i: u32| rand(i, seed);
    let age = age - r(1) * SLOT as f32;
    if !(0.0..k.life).contains(&age) {
        return None;
    }
    let x = age / k.life;
    let stays = k.stays(x, r(11));
    if stays <= 0.0 {
        return None;
    }
    // it comes in bursts along the crest
    let s = a + (b - a) * r(2);
    if r(3) > burst(s) {
        return None;
    }
    let u = k.across[0] + (k.across[1] - k.across[0]) * r(4);
    let (rest, mut p, at) = now.place(u, s, true);
    // the same water a moment later
    let (q, _) = soon.moved(rest);
    if at.phase < k.when[0] - 0.5 || at.body <= 0.0 {
        return None;
    }
    let mut own: V3 = std::array::from_fn(|c| ((q[c] - p[c]) / 0.02).clamp(-25.0, 25.0));
    if k.inside > 0.0 {
        // between the side of the lip over the tube and the face
        let (_, f, _) = now.place(1.0 + 0.9 * r(5), s, true);
        let m = 0.15 + 0.7 * r(6);
        p = std::array::from_fn(|c| p[c] + m * (f[c] - p[c]));
        let run = now.run();
        own = [run[0], run[1], 0.0];
    }
    p[2] = p[2].max(-0.02 * now.height());
    let g = |i: u32| r(i) + r(i + 20) + r(i + 40) - 1.5;
    let up = g(8);
    let kick = [
        k.kick[0] + k.vary[0] * g(7),
        (k.kick[1] + k.vary[1] * up).max(-1.0),
        k.kick[2] + k.vary[2] * g(9),
    ];
    let (on, across) = now.axes();
    // the open side: where the lip has not fallen yet
    let v0 = [
        k.own * own[0] + kick[0] * on[0] + side * kick[2] * across[0],
        k.own * own[1] + kick[0] * on[1] + side * kick[2] * across[1],
        k.own * own[2] + kick[1],
    ];
    // drag towards the air's speed: v' = -drag (v - air) - fall g
    let e = (-k.drag * age).exp();
    let still = [air[0], air[1], -k.fall * G / k.drag];
    let vel: V3 = std::array::from_fn(|c| still[c] + (v0[c] - still[c]) * e);
    let pos: V3 =
        std::array::from_fn(|c| p[c] + still[c] * age + (v0[c] - still[c]) * (1.0 - e) / k.drag);
    if pos[2] < -0.3 {
        return None; // back in the water
    }
    let size = k.size[0] * (k.size[1] / k.size[0]).powf(r(10)) * k.wide(x);
    // mist thins out, drops only at the end
    let dense = if k.grow > 1.0 {
        // the few puffs that fly out of the cloud hold little water: no lone balls in the sky
        let one = k.dense * step(0.0, 0.06, x) * (1.0 - x) * (1.0 - step(0.35, 0.95, up));
        k.stops(x, one) * stays
    } else {
        k.dense * step(1.0, 0.85, x)
    };
    (dense > 1e-3).then_some(Drop {
        pos,
        vel,
        size,
        dense,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wave::{Breaker, Shape};

    /// Old mist has far fewer puffs, and stops as much light as with all of them.
    #[test]
    fn few_puffs_stop_the_light_of_many() {
        for k in KINDS.iter() {
            for x in [0.05, 0.3, 0.6, 0.95] {
                for one in [0.02, 0.1] {
                    let all = -(1.0f32 - one).ln();
                    let few = (0..4000)
                        .map(|i| -(1.0 - k.stops(x, one) * k.stays(x, (i as f32 + 0.5) / 4000.0)).ln())
                        .sum::<f32>()
                        / 4000.0;
                    let there = (0..4000).filter(|i| k.stays(x, *i as f32 / 4000.0) > 0.0).count();
                    if k.grow > 1.0 {
                        assert!((few / all - 1.0).abs() < 0.12, "{few} of {all}, x {x}, grow {}", k.grow);
                        assert!((there as f32 / 4000.0 - k.left(x)).abs() < 1e-3);
                    } else {
                        assert_eq!((there, k.left(x)), (4000, 1.0));
                    }
                }
            }
        }
    }

    /// The speed a drop reports is the speed it has: motion blur needs it.
    #[test]
    fn speed_is_the_change_of_place() {
        let shape = Shape::new();
        let w = Breaker {
            peel: -6.0,
            ..Breaker::default()
        };
        let (now, soon) = (w.moving(&shape, 0.0), w.moving(&shape, 0.02));
        let mut seen = 0;
        for k in &KINDS {
            let (a, b) = (now.along_at(k.when[0]), now.along_at(k.when[1]));
            for seed in 0..400u32 {
                let at = |t: f32| {
                    one(
                        k,
                        &now,
                        &soon,
                        a.min(b),
                        a.max(b),
                        -1.0,
                        [6.0, 1.0, 0.0],
                        t,
                        seed.wrapping_mul(0x9E37_79B1),
                    )
                };
                let (Some(p), Some(q)) = (at(0.3), at(0.302)) else {
                    continue;
                };
                for c in 0..3 {
                    let v = (q.pos[c] - p.pos[c]) / 0.002;
                    assert!(
                        (v - p.vel[c]).abs() < 0.05 * p.vel[c].abs() + 0.1,
                        "{v} {}",
                        p.vel[c]
                    );
                }
                seen += 1;
            }
        }
        assert!(seen > 500, "{seen}");
    }
}

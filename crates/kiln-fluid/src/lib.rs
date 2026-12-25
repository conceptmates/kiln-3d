//! Smoke and fire: hot gas on a grid of cubic cells, simulated on the CPU (every core, no GPU) and handed over as one
//! small box of cells per frame.
//!
//! A cell holds soot, heat and fuel, its faces hold the speed of the gas. Every step: the sources add gas, fuel burns
//! into heat and soot, hot gas rises, small whirls are kept alive, the pressure makes the flow free of gaps, and the gas
//! carries everything along (MacCormack steps, Selle et al. 2008; whirls after Fedkiw et al. 2001).
pub mod grid;
pub mod puddle;
pub mod liquid;
pub mod surface;
pub mod wall;

use grid::{Field, Pressure};
use rayon::prelude::*;

/// Changes whenever the same input gives another result: part of the key of a stored simulation.
pub const VERSION: u32 = 1;

/// What the gas does. Lengths in metres, times in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Gas {
    /// Cells along the box; rounded up so that they can be halved three times ([`fit`]).
    pub n: [usize; 3],
    pub cell: f32,
    /// Nothing passes below the box.
    pub floor: bool,
    /// Upward pull on gas of heat 1, m/s².
    pub lift: f32,
    /// Downward pull on soot of density 1, m/s².
    pub weight: f32,
    /// How long gas stays hot once its fuel is gone.
    pub cool: f32,
    /// How long soot stays before it has thinned to a third; 0 = it stays.
    pub fade: f32,
    /// How long fuel burns.
    pub burn: f32,
    /// Soot from burnt fuel.
    pub soot: f32,
    /// How much burning gas swells, times its volume per second.
    pub swell: f32,
    /// 0 = calm, 1 = lively small whirls.
    pub swirl: f32,
    pub wind: [f32; 3],
}

impl Default for Gas {
    fn default() -> Self {
        Gas { n: [48, 48, 80], cell: 0.025, floor: true, lift: 9.0, weight: 0.4, cool: 0.35, fade: 4.0, burn: 0.9, soot: 0.6, swell: 1.5, swirl: 0.5, wind: [0.0; 3] }
    }
}

/// Cells the solver can work with: at least `n`, a multiple of 8.
///
/// ```
/// assert_eq!(kiln_fluid::fit([1, 40, 41]), [8, 40, 48]);
/// ```
pub fn fit(n: [usize; 3]) -> [usize; 3] {
    n.map(|x| x.div_ceil(8).max(1) * 8)
}

/// Gas that comes in: a share per cell and what it brings at share 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Source {
    /// Cell number (x fastest) and share, 0 to 1.
    pub cells: Vec<(u32, f32)>,
    pub fuel: f32,
    pub heat: f32,
    pub soot: f32,
    /// Speed it comes in with, m/s.
    pub speed: [f32; 3],
    /// How uneven it is, 0 to 1: patches that come and go.
    pub flicker: f32,
    /// How wide its uneven patches are, in cells; 0 = four.
    pub patch: f32,
}

/// One frame: the cells that hold something.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    /// First cell of the box in the grid, and its size in cells.
    pub lo: [u32; 3],
    pub n: [u32; 3],
    /// Soot and heat at a full byte.
    pub peak: [f32; 2],
    /// Soot, heat per cell, x fastest: the square root of the share of the peak, in 255ths.
    pub cells: Vec<[u8; 2]>,
}

impl Frame {
    /// Soot and heat of a cell of the box.
    ///
    /// ```
    /// let f = kiln_fluid::Frame { lo: [0; 3], n: [1, 1, 1], peak: [2.0, 1.0], cells: vec![[255, 0]] };
    /// assert_eq!(f.at(0), [2.0, 0.0]);
    /// ```
    pub fn at(&self, i: usize) -> [f32; 2] {
        std::array::from_fn(|k| (f32::from(self.cells[i][k]) / 255.0).powi(2) * self.peak[k])
    }

    /// The box of what is at least a 500th of the peak, with one empty cell around it so that it ends softly.
    pub fn pack(n: [usize; 3], soot: &[f32], heat: &[f32]) -> Frame {
        let top = |v: &[f32]| v.par_iter().copied().reduce(|| 0.0, f32::max);
        let peak = [top(soot), top(heat)];
        let least = peak.map(|p| if p > 1e-4 { p / 500.0 } else { f32::MAX });
        let nxy = n[0] * n[1];
        let full = |c: usize| soot[c] > least[0] || heat[c] > least[1];
        let (lo, hi) = (0..n[2])
            .into_par_iter()
            .map(|k| {
                let (mut lo, mut hi) = ([usize::MAX; 3], [0usize; 3]);
                for c in (k * nxy..(k + 1) * nxy).filter(|c| full(*c)) {
                    for (a, x) in [c % n[0], c / n[0] % n[1], k].into_iter().enumerate() {
                        lo[a] = lo[a].min(x);
                        hi[a] = hi[a].max(x + 1);
                    }
                }
                (lo, hi)
            })
            .reduce(|| ([usize::MAX; 3], [0; 3]), |a, b| (std::array::from_fn(|i| a.0[i].min(b.0[i])), std::array::from_fn(|i| a.1[i].max(b.1[i]))));
        if hi[0] == 0 {
            return Frame::default();
        }
        let lo = lo.map(|x| x.saturating_sub(1));
        let hi: [usize; 3] = std::array::from_fn(|a| (hi[a] + 1).min(n[a]));
        let m: [usize; 3] = std::array::from_fn(|a| hi[a] - lo[a]);
        let mut cells = vec![[0u8; 2]; m[0] * m[1] * m[2]];
        let code = |v: f32, p: f32| if p > 1e-4 { ((v / p).clamp(0.0, 1.0).sqrt() * 255.0).round() as u8 } else { 0 };
        cells.par_iter_mut().enumerate().for_each(|(i, x)| {
            let (i, j, k) = (i % m[0], i / m[0] % m[1], i / m[0] / m[1]);
            let c = ((k + lo[2]) * n[1] + j + lo[1]) * n[0] + i + lo[0];
            *x = [code(soot[c], peak[0]), code(heat[c], peak[1])];
        });
        Frame { lo: lo.map(|x| x as u32), n: m.map(|x| x as u32), peak, cells }
    }
}

/// The gas between two frames.
pub struct Sim {
    gas: Gas,
    time: f32,
    /// Speed through the faces, in cells per second: face `i` along the axis lies between the cells `i - 1` and `i`.
    vel: [Field; 3],
    soot: Field,
    heat: Field,
    fuel: Field,
    pressure: Pressure,
    /// Cells inside something solid.
    solid: Vec<bool>,
}

/// Where a place of a field lies, in cells from the corner of the box.
type Off = [f32; 3];
const CELL: Off = [0.5; 3];

fn face(a: usize) -> Off {
    std::array::from_fn(|b| if a == b { 0.0 } else { 0.5 })
}

fn vel_at(vel: &[Field; 3], x: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|a| {
        let o = face(a);
        vel[a].sample(std::array::from_fn(|b| x[b] - o[b]))
    })
}

fn go(x: [f32; 3], v: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|a| x[a] + v[a] * t)
}

/// Blocks of 8 x 8 x 8 cells with gas in them or beside them. The air elsewhere is only moved along, in the cheapest way.
struct Busy {
    n: [usize; 3],
    on: Vec<bool>,
}

impl Busy {
    fn new(of: [&Field; 3]) -> Busy {
        let c = of[0].n;
        let n = c.map(|x| x.div_ceil(8));
        let block = |b: usize| [b % n[0], b / n[0] % n[1], b / (n[0] * n[1])];
        let full = |b: usize| {
            let lo = block(b).map(|x| x * 8);
            let hi: [usize; 3] = std::array::from_fn(|a| (lo[a] + 8).min(c[a]));
            (lo[2]..hi[2]).any(|k| (lo[1]..hi[1]).any(|j| {
                let row = (k * c[1] + j) * c[0];
                of.iter().any(|f| f.v[row + lo[0]..row + hi[0]].iter().any(|v| *v > 1e-5))
            }))
        };
        let count = n[0] * n[1] * n[2];
        let own: Vec<bool> = (0..count).into_par_iter().map(full).collect();
        let near = |b: usize| {
            let x = block(b);
            let r = |a: usize| x[a].saturating_sub(1)..(x[a] + 2).min(n[a]);
            r(2).any(|k| r(1).any(|j| r(0).any(|i| own[(k * n[1] + j) * n[0] + i])))
        };
        Busy { n, on: (0..count).map(near).collect() }
    }

    /// For a cell, or a face of one.
    fn at(&self, i: [usize; 3]) -> bool {
        let b: [usize; 3] = std::array::from_fn(|a| (i[a] / 8).min(self.n[a] - 1));
        self.on[(b[2] * self.n[1] + b[1]) * self.n[0] + b[0]]
    }
}

/// Carries fields that lie in the same places along for `dt`: a step back along the flow, corrected by what a step forth
/// again would get wrong and held between the values around, so they stay sharp without making up new extremes. What
/// comes in from outside is `rim`. Where nothing is `busy`, gas (`gas`) is 0 and speeds are only looked up once.
#[allow(clippy::too_many_arguments)]
fn carry<const N: usize>(fs: [&Field; N], off: Off, vel: &[Field; 3], dt: f32, box_: [usize; 3], floor: bool, rim: f32, busy: &Busy, gas: bool) -> [Field; N] {
    let n = fs[0].n;
    let trace = |i: [usize; 3], t: f32, well: bool| -> [f32; 3] {
        let x = std::array::from_fn(|a| i[a] as f32 + off[a]);
        let v = vel_at(vel, x);
        let y = go(x, if well { vel_at(vel, go(x, v, 0.5 * t)) } else { v }, t);
        let outside = (0..3).any(|a| (y[a] < 0.0 && !(a == 2 && floor)) || y[a] > box_[a] as f32);
        if outside { [f32::NAN; 3] } else { std::array::from_fn(|a| y[a] - off[a]) }
    };
    let ways = (0..n[0] * n[1] * n[2]).into_par_iter().map(|c| {
        let i = [c % n[0], c / n[0] % n[1], c / (n[0] * n[1])];
        match busy.at(i) {
            true => [trace(i, -dt, true), trace(i, dt, true)],
            false if gas => [[0.0; 3]; 2],
            false => [trace(i, -dt, false), [0.0; 3]],
        }
    });
    let ways: Vec<_> = ways.collect();
    let get = |g: &Field, x: [f32; 3]| if x[0].is_nan() { (rim, rim, rim) } else { g.sample_range(x) };
    let at = |[i, j, k]: [usize; 3]| (k * n[1] + j) * n[0] + i;
    fs.map(|f| {
        let mut there = Field::new(n);
        there.each(|i, _| if gas && !busy.at(i) { 0.0 } else { get(f, ways[at(i)][0]).0 });
        let mut out = Field::new(n);
        out.each(|i, _| {
            let c = at(i);
            if !busy.at(i) {
                return there.v[c];
            }
            let (_, lo, hi) = get(f, ways[c][0]);
            let back = get(&there, ways[c][1]).0;
            (there.v[c] + 0.5 * (f.v[c] - back)).clamp(lo, hi)
        });
        out
    })
}

/// A number from 0 to 1 per whole place.
fn hash(x: i32, y: i32, z: i32, w: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ (z as u32).wrapping_mul(0xcb1a_b31f) ^ (w as u32).wrapping_mul(0x1656_67b1);
    h = (h ^ h >> 15).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ h >> 12).wrapping_mul(0x297a_2d39);
    (h ^ h >> 15) as f32 / u32::MAX as f32
}

/// Smooth noise from 0 to 1 in space and time.
fn noise(p: [f32; 4]) -> f32 {
    let f = p.map(f32::floor);
    let w: [f32; 4] = std::array::from_fn(|a| {
        let t = p[a] - f[a];
        t * t * (3.0 - 2.0 * t)
    });
    (0..16)
        .map(|c| {
            let on = |a: usize| (c >> a) & 1;
            let i = |a: usize| f[a] as i32 + on(a);
            let s: f32 = (0..4).map(|a| if on(a) == 1 { w[a] } else { 1.0 - w[a] }).product();
            s * hash(i(0), i(1), i(2), i(3))
        })
        .sum()
}

impl Sim {
    /// Clear air that moves with the wind.
    pub fn new(mut gas: Gas) -> Self {
        gas.n = fit(gas.n);
        let n = gas.n;
        let vel = std::array::from_fn(|a| {
            let mut m = n;
            m[a] += 1;
            let mut f = Field::new(m);
            f.v.fill(gas.wind[a] / gas.cell);
            f
        });
        let cells = Field::new(n);
        Sim {
            vel,
            soot: cells.clone(),
            heat: cells.clone(),
            fuel: cells,
            pressure: Pressure::new(n, gas.floor),
            solid: vec![],
            time: 0.0,
            gas,
        }
    }

    /// Cells the gas flows around: one flag per cell.
    pub fn solids(&mut self, solid: Vec<bool>) {
        self.solid = solid;
    }

    /// `dt` seconds on, in as many steps as the speed asks for.
    pub fn frame(&mut self, dt: f32, sources: &[Source]) -> Frame {
        let fast = self.vel.iter().map(|f| f.v.par_iter().map(|v| v.abs()).reduce(|| 0.0, f32::max)).fold(0.0, f32::max);
        // three cells a step, and not more steps than a viewer would wait for
        let steps = ((fast * dt / 3.0).ceil() as usize).clamp(1, 6);
        (0..steps).for_each(|_| self.step(dt / steps as f32, sources));
        self.pack()
    }

    /// What there is now. It thins out towards the open sides and the top, where a cut through a cloud would show.
    pub fn pack(&self) -> Frame {
        let n = self.gas.n;
        let ease = |cells: f32, over: usize| {
            let t = (cells / over as f32).min(1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let share: [Vec<f32>; 3] = std::array::from_fn(|a| {
            (0..n[a])
                .map(|i| {
                    let (below, above) = (i as f32 + 0.5, (n[a] - i) as f32 - 0.5);
                    let low = if a == 2 && self.gas.floor { 1.0 } else { ease(below, n[a] / 8) };
                    low * ease(above, if a == 2 { n[a] / 4 } else { n[a] / 8 })
                })
                .collect()
        });
        let thin = |f: &Field| {
            let mut f = f.clone();
            f.each(|[i, j, k], v| v * share[0][i] * share[1][j] * share[2][k]);
            f.v
        };
        Frame::pack(n, &thin(&self.soot), &thin(&self.heat))
    }

    fn step(&mut self, dt: f32, sources: &[Source]) {
        let g = self.gas.clone();
        self.time += dt;
        let n = g.n;
        let (nx, nxy) = (n[0], n[0] * n[1]);
        let at = |c: usize| [c % nx, c / nx % n[1], c / nxy];
        for (si, s) in sources.iter().enumerate() {
            let k = 1.0 / if s.patch > 0.0 { s.patch } else { 4.0 };
            let share = |c: usize, w: f32| {
                let x = at(c);
                let q = noise([x[0] as f32 * k, x[1] as f32 * k, x[2] as f32 * k - self.time * 2.4, self.time * 3.0 + 50.0 * si as f32]);
                w * (1.0 - s.flicker * (1.0 - (2.4 * q - 0.7).clamp(0.0, 1.0)))
            };
            for &(c, w) in &s.cells {
                let c = c as usize;
                let w = share(c, w);
                // it fills up within a tenth of a second
                let f = 1.0 - (-dt * 10.0 * w).exp();
                for (field, v) in [(&mut self.fuel, s.fuel), (&mut self.heat, s.heat), (&mut self.soot, s.soot)] {
                    let x = &mut field.v[c];
                    *x += (v * w - *x).max(0.0) * f;
                }
                let x = at(c);
                for a in 0..3 {
                    for side in 0..2 {
                        let mut i = x;
                        i[a] += side;
                        let m = self.vel[a].n;
                        let v = &mut self.vel[a].v[(i[2] * m[1] + i[1]) * m[0] + i[0]];
                        *v += (s.speed[a] / g.cell - *v) * f * 0.5 * w * (s.speed[a] != 0.0) as u32 as f32;
                    }
                }
            }
        }
        // burn, cool, fade
        let burnt = 1.0 - (-dt / g.burn.max(1e-3)).exp();
        let (cold, thin) = (dt / g.cool.max(1e-3), if g.fade > 0.0 { (-dt / g.fade).exp() } else { 1.0 });
        let mut swell = Field::new(n);
        let cells = self.fuel.v.par_iter_mut().zip(&mut self.heat.v).zip(&mut self.soot.v).zip(&mut swell.v);
        cells.for_each(|(((fuel, heat), soot), sw)| {
            // fuel burns down to nothing at an even pace near the end, so flames have tips
            let b = (*fuel * burnt + 0.15 * dt / g.burn.max(1e-3)).min(*fuel);
            *fuel -= b;
            let burning = (*fuel * 4.0).min(1.0);
            *soot = *soot * thin + b * g.soot;
            // hotter gas cools faster; burning gas stays hot
            let left = *heat / (1.0 + cold * (0.4 + 1.6 * *heat * *heat));
            *heat = left.max(burning * (0.75 + 0.25 * fuel.min(1.0)));
            *sw = g.swell * burning * (b > 0.0) as u32 as f32;
        });
        let busy = Busy::new([&self.soot, &self.heat, &self.fuel]);
        self.push(dt, &g, &busy);
        self.project(dt, &g, Some(&swell));
        let old = std::mem::replace(&mut self.vel, std::array::from_fn(|_| Field::new([1; 3])));
        let wind = g.wind.map(|w| w / g.cell);
        let vel = std::array::from_fn(|a| {
            let [f] = carry([&old[a]], face(a), &old, dt, n, g.floor, wind[a], &busy, false);
            f
        });
        [self.soot, self.heat, self.fuel] = carry([&self.soot, &self.heat, &self.fuel], CELL, &old, dt, n, g.floor, 0.0, &busy, true);
        self.vel = vel;
        self.project(dt, &g, None);
    }

    /// Lift, weight and whirls.
    fn push(&mut self, dt: f32, g: &Gas, busy: &Busy) {
        let n = g.n;
        let clamp = |x: [f32; 3]| -> [f32; 3] { std::array::from_fn(|a| x[a].clamp(0.5, n[a] as f32 - 0.5)) };
        let mut whirl: [Field; 3] = std::array::from_fn(|_| Field::new([1; 3]));
        let mut size = Field::new([1; 3]);
        let on = g.swirl > 0.0;
        if on {
            // curl in the middles, from speeds half a cell to each side
            let vel = &self.vel;
            let d = |of: usize, along: usize, x: [f32; 3]| {
                let mut p = x;
                p[along] += 1.0;
                let mut q = x;
                q[along] -= 1.0;
                0.5 * (vel_at(vel, clamp(p))[of] - vel_at(vel, clamp(q))[of])
            };
            whirl = std::array::from_fn(|a| {
                let (b, c) = ((a + 1) % 3, (a + 2) % 3);
                let mut f = Field::new(n);
                f.each(|i, _| {
                    if !busy.at(i) {
                        return 0.0;
                    }
                    let x = i.map(|v| v as f32 + 0.5);
                    d(c, b, x) - d(b, c, x)
                });
                f
            });
            size = Field::new(n);
            size.each(|[i, j, k], _| (0..3).map(|a| whirl[a].at(i, j, k).powi(2)).sum::<f32>().sqrt());
        }
        let (soot, heat) = (&self.soot, &self.heat);
        let force = |x: [f32; 3], a: usize| {
            let c: [f32; 3] = std::array::from_fn(|b| x[b] - 0.5);
            let mut f = 0.0;
            if a == 2 {
                f += (g.lift * heat.sample(c) - g.weight * soot.sample(c)) / g.cell;
            }
            if on {
                // a push towards the middle of the whirl, at a right angle to its axis
                let grad: [f32; 3] = std::array::from_fn(|b| {
                    let (mut p, mut q) = (c, c);
                    p[b] += 1.0;
                    q[b] -= 1.0;
                    size.sample(p) - size.sample(q)
                });
                let len = grad.iter().map(|v| v * v).sum::<f32>().sqrt() + 1e-3;
                let (b, d) = ((a + 1) % 3, (a + 2) % 3);
                // only where there is gas to see: the air around stays calm
                let gas = (4.0 * (heat.sample(c) + soot.sample(c))).min(1.0);
                f += 6.0 * g.swirl * gas * (grad[b] * whirl[d].sample(c) - grad[d] * whirl[b].sample(c)) / len;
            }
            f
        };
        for (a, vel) in self.vel.iter_mut().enumerate() {
            let o = face(a);
            vel.each(|i, v| if busy.at(i) { v + dt * force(std::array::from_fn(|b| i[b] as f32 + o[b]), a) } else { v });
        }
    }

    /// No cell gains or loses gas, but for what swells.
    fn project(&mut self, dt: f32, g: &Gas, swell: Option<&Field>) {
        let n = g.n;
        self.walls();
        let vel = &self.vel;
        let mut rhs = Field::new(n);
        rhs.each(|[i, j, k], _| {
            let out = vel[0].at(i + 1, j, k) - vel[0].at(i, j, k) + vel[1].at(i, j + 1, k) - vel[1].at(i, j, k) + vel[2].at(i, j, k + 1) - vel[2].at(i, j, k);
            out - swell.map_or(0.0, |s| s.at(i, j, k))
        });
        let _ = dt; // the pressure is in units of speed times cells, so the last one is a good first guess at any step
        let p = self.pressure.solve(rhs, 3).0;
        for a in 0..3 {
            self.vel[a].each(|i, v| {
                let get = |i: [usize; 3]| p.at(i[0], i[1], i[2]);
                let mut below = i;
                if i[a] == 0 {
                    return if a == 2 && g.floor { 0.0 } else { v - 2.0 * get(i) };
                }
                below[a] -= 1;
                if i[a] == n[a] { v + 2.0 * get(below) } else { v - (get(i) - get(below)) }
            });
        }
        self.walls();
    }

    /// Nothing moves through the floor and in solid cells.
    fn walls(&mut self) {
        let n = self.gas.n;
        if self.gas.floor {
            self.vel[2].v[..n[0] * n[1]].fill(0.0);
        }
        if self.solid.is_empty() {
            return;
        }
        let solid = &self.solid;
        let is = |i: [usize; 3]| (0..3).all(|a| i[a] < n[a]) && solid[(i[2] * n[1] + i[1]) * n[0] + i[0]];
        for a in 0..3 {
            self.vel[a].each(|i, v| {
                let mut below = i;
                below[a] = below[a].wrapping_sub(1);
                if is(i) || is(below) { 0.0 } else { v }
            });
        }
        for f in [&mut self.soot, &mut self.heat, &mut self.fuel] {
            f.v.par_iter_mut().zip(solid).for_each(|(v, s)| if *s { *v = 0.0 });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ball of cells around `c` (in cells), softer towards its rim.
    fn ball(n: [usize; 3], c: [f32; 3], r: f32) -> Vec<(u32, f32)> {
        let all = 0..n[0] * n[1] * n[2];
        all.filter_map(|i| {
            let x = [i % n[0], i / n[0] % n[1], i / n[0] / n[1]];
            let d = (0..3).map(|a| (x[a] as f32 + 0.5 - c[a]).powi(2)).sum::<f32>().sqrt();
            (d < r).then_some((i as u32, 1.0 - d / r))
        })
        .collect()
    }

    fn middle(f: &Frame, of: usize) -> [f32; 3] {
        let (mut sum, mut at) = (0.0, [0.0; 3]);
        for i in 0..f.cells.len() {
            let v = f.at(i)[of];
            let n = f.n.map(|x| x as usize);
            let x = [i % n[0], i / n[0] % n[1], i / n[0] / n[1]];
            sum += v;
            (0..3).for_each(|a| at[a] += v * (x[a] as f32 + f.lo[a] as f32 + 0.5));
        }
        at.map(|v| v / sum)
    }

    #[test]
    fn hot_smoke_rises_drifts_and_repeats() {
        let gas = Gas { n: [32, 32, 48], fade: 0.0, wind: [0.2, 0.0, 0.0], ..Default::default() };
        let puff = Source { cells: ball(gas.n, [16.0, 16.0, 6.0], 5.0), heat: 1.0, soot: 1.0, ..Default::default() };
        let run = || {
            let mut s = Sim::new(gas.clone());
            // a source takes about a tenth of a second to fill its cells
            let first = (0..4).map(|_| s.frame(0.04, std::slice::from_ref(&puff))).last().unwrap();
            let last = (0..20).map(|_| s.frame(0.04, &[])).last().unwrap();
            (first, last)
        };
        let (a, b) = run();
        let (p, q) = (middle(&a, 0), middle(&b, 0));
        assert!(q[2] > p[2] + 8.0, "rises: {p:?} {q:?}");
        assert!(q[0] > p[0] + 1.0 && (q[1] - p[1]).abs() < 1.0, "with the wind: {p:?} {q:?}");
        assert!(b.peak[0] <= a.peak[0] * 1.001 && b.peak[1] < a.peak[1], "nothing out of nothing, and it cools");
        assert_eq!(run().1, b, "the same again");
    }

    /// `cargo test -p kiln-fluid --release -- --ignored --nocapture speed`: a camp fire's box.
    #[test]
    #[ignore = "prints times"]
    fn speed() {
        let gas = Gas { n: [72, 72, 96], cell: 0.0229, ..Default::default() };
        let logs = Source { cells: ball(gas.n, [36.0, 36.0, 4.0], 11.0), fuel: 1.0, heat: 1.0, flicker: 0.6, ..Default::default() };
        let mut s = Sim::new(gas);
        let t = std::time::Instant::now();
        (0..48).for_each(|_| drop(s.frame(1.0 / 24.0, std::slice::from_ref(&logs))));
        eprintln!("{:.1} ms a frame", t.elapsed().as_secs_f64() * 1e3 / 48.0);
    }

    #[test]
    fn a_fire_stands_and_solids_stop_it() {
        let gas = Gas { n: [32, 32, 48], ..Default::default() };
        let logs = Source { cells: ball(gas.n, [16.0, 16.0, 3.0], 5.0), fuel: 1.0, heat: 1.0, flicker: 0.5, ..Default::default() };
        let run = |lid: bool| {
            let mut s = Sim::new(gas.clone());
            if lid {
                s.solids((0..32 * 32 * 48).map(|c| (16..18).contains(&(c / 1024))).collect());
            }
            (0..30).map(|_| s.frame(0.04, std::slice::from_ref(&logs))).last().unwrap()
        };
        let (free, under) = (run(false), run(true));
        let top = |f: &Frame| f.lo[2] + f.n[2];
        assert!(top(&free) > 25, "{:?} {:?}", free.lo, free.n);
        assert!((0..free.cells.len()).all(|i| free.at(i).iter().all(|v| v.is_finite())));
        assert!(top(&under) <= 17 + 1, "a lid over the whole box keeps it below: {:?} {:?}", under.lo, under.n);
        assert!(free.peak[1] <= 1.01);
    }
}

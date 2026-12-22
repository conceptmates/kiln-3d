//! `swirl`: a galaxy that moves like a fluid, because it is one: a small incompressible 2D solver (semi-Lagrangian
//! advection, vorticity confinement, pressure projection) runs inside the plugin and carries the particles. Arms stir
//! it, density gives the colour. Presets move every particle on its own; here they push each other around.
use serde_json::{json, Value};
use std::cell::RefCell;

// ---- Kiln particle ABI ------------------------------------------------------------------------
// The whole of it; copy it for your own plugin and replace `System`. See docs/PARTICLES.md.

#[derive(Default)]
struct Host {
    input: Vec<u8>,
    output: Vec<u8>,
    block: Vec<f32>,
    system: Option<System>,
}

thread_local! {
    static HOST: RefCell<Host> = RefCell::new(Host::default());
}

#[no_mangle]
pub extern "C" fn kiln_abi() -> i32 {
    1
}

#[no_mangle]
pub extern "C" fn kiln_reserve(len: i32) -> i32 {
    HOST.with_borrow_mut(|h| {
        h.input = vec![0; len.max(0) as usize];
        h.input.as_mut_ptr() as usize as i32
    })
}

/// This plugin only drives particles.
#[no_mangle]
pub extern "C" fn kiln_call(_len: i32) -> i64 {
    HOST.with_borrow_mut(|h| {
        let e = json!({"error": {"code": "E_PLUGIN", "msg": "this plugin drives particles",
            "hint": "particles Name code=<plugin> args={...}"}});
        h.output = e.to_string().into_bytes();
        ((h.output.as_ptr() as usize as i64) << 32) | h.output.len() as i64
    })
}

/// `{"op", "args", "seed", "fps", "dt", "max"}` in; what we need out.
#[no_mangle]
pub extern "C" fn kiln_particles_init(_len: i32) -> i64 {
    HOST.with_borrow_mut(|h| {
        let q: Value = serde_json::from_slice(&h.input).unwrap_or(Value::Null);
        let (s, wants) = System::new(&q["args"], q["seed"].as_u64().unwrap_or(0) as u32, &q);
        h.system = Some(s);
        h.output = wants.to_string().into_bytes();
        ((h.output.as_ptr() as usize as i64) << 32) | h.output.len() as i64
    })
}

#[no_mangle]
pub extern "C" fn kiln_particles_block(bytes: i32) -> i32 {
    HOST.with_borrow_mut(|h| {
        h.block = vec![0.0; (bytes.max(0) as usize).div_ceil(4)];
        h.block.as_mut_ptr() as usize as i32
    })
}

#[no_mangle]
pub extern "C" fn kiln_particles_step(n: i32, cap: i32, time: f64, dt: f64) -> i32 {
    HOST.with_borrow_mut(|h| {
        let Host { block, system, .. } = h;
        let Some(s) = system else { return n };
        let (objects, arrays) = block.split_at_mut(12 * s.objects());
        s.step(
            objects,
            &mut Arrays {
                f: arrays,
                cap: cap as usize,
            },
            n as usize,
            time,
            dt,
        ) as i32
    })
}

/// First component of each array in the block.
#[allow(dead_code)]
mod at {
    pub const POS: usize = 0;
    pub const VEL: usize = 3;
    pub const AGE: usize = 6;
    pub const LIFE: usize = 7;
    pub const SPIN: usize = 8;
    pub const TURN: usize = 9;
    pub const SIZE: usize = 10;
    pub const COLOR: usize = 11;
    pub const GLOW: usize = 14;
    pub const OPACITY: usize = 15;
    pub const USER: usize = 16;
    pub const ID: usize = 20;
}

struct Arrays<'a> {
    f: &'a mut [f32],
    cap: usize,
}

impl Arrays<'_> {
    fn get(&self, c: usize, i: usize) -> f32 {
        self.f[c * self.cap + i]
    }
    fn set(&mut self, c: usize, i: usize, v: f32) {
        self.f[c * self.cap + i] = v;
    }
    fn get3(&self, c: usize, i: usize) -> [f32; 3] {
        [self.get(c, i), self.get(c + 1, i), self.get(c + 2, i)]
    }
    fn set3(&mut self, c: usize, i: usize, v: [f32; 3]) {
        for a in 0..3 {
            self.set(c + a, i, v[a]);
        }
    }
}

/// 0..1 from a particle's number and a channel.
fn rand(seed: u32, id: u32, ch: u32) -> f32 {
    let mut h = id.wrapping_mul(0x9E37_79B1) ^ (ch + 1).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    ((h ^ (h >> 15)) & 0xFF_FFFF) as f32 / (1 << 24) as f32
}

/// A point through an object's 3x4 matrix.
fn place(m: &[f32], p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| m[4 * r] * p[0] + m[4 * r + 1] * p[1] + m[4 * r + 2] * p[2] + m[4 * r + 3])
}

// ---- the effect -------------------------------------------------------------------------------

/// Grid cells along a side; the grid spans 1.25 radii each way.
const N: usize = 96;
const WIDE: f32 = 1.25;

struct System {
    object: bool,
    seed: u32,
    count: usize,
    radius: f32,
    arms: f32,
    speed: f32,
    thick: f32,
    confine: f32,
    size: f32,
    glow: f32,
    /// Velocity in radii/s, its x and y at the cell centres.
    u: Vec<f32>,
    v: Vec<f32>,
    pressure: Vec<f32>,
    density: Vec<f32>,
}

fn cell(x: usize, y: usize) -> usize {
    y * N + x
}

/// Bilinear value at grid position `x, y`.
fn sample(f: &[f32], x: f32, y: f32) -> f32 {
    let m = (N - 1) as f32 - 0.001;
    let (x, y) = (x.clamp(0.0, m), y.clamp(0.0, m));
    let (i, j) = (x as usize, y as usize);
    let (a, b) = (x - i as f32, y - j as f32);
    (f[cell(i, j)] * (1.0 - a) + f[cell(i + 1, j)] * a) * (1.0 - b)
        + (f[cell(i, j + 1)] * (1.0 - a) + f[cell(i + 1, j + 1)] * a) * b
}

impl System {
    fn new(a: &Value, seed: u32, q: &Value) -> (System, Value) {
        let num = |k: &str| a[k].as_f64().unwrap_or(0.0) as f32;
        let at = a["at"].as_str().unwrap_or("");
        let count = a["count"].as_u64().unwrap_or(0).min(q["max"].as_u64().unwrap_or(0)) as usize;
        let s = System {
            object: !at.is_empty(),
            seed,
            count,
            radius: num("radius").max(1e-3),
            arms: num("arms").max(1.0),
            speed: num("speed"),
            thick: num("thick"),
            confine: num("swirl"),
            size: num("size"),
            glow: num("glow"),
            u: vec![0.0; N * N],
            v: vec![0.0; N * N],
            pressure: vec![0.0; N * N],
            density: vec![0.0; N * N],
        };
        (
            s,
            json!({"objects": if at.is_empty() { vec![] } else { vec![at] }, "most": count}),
        )
    }

    fn objects(&self) -> usize {
        self.object as usize
    }

    /// One step of the fluid.
    fn fluid(&mut self, t: f32, dt: f32) {
        let h = 2.0 * WIDE / N as f32;
        let place = |i: usize| (i as f32 + 0.5) * h - WIDE;
        let speed = self.speed / self.radius;
        // carry the velocity along itself
        let (u0, v0) = (self.u.clone(), self.v.clone());
        for y in 0..N {
            for x in 0..N {
                let c = cell(x, y);
                let (bx, by) = (x as f32 - dt / h * u0[c], y as f32 - dt / h * v0[c]);
                self.u[c] = sample(&u0, bx, by);
                self.v[c] = sample(&v0, bx, by);
            }
        }
        // turning arms drag the fluid with them; the rim holds it still
        for y in 0..N {
            for x in 0..N {
                let (px, py) = (place(x), place(y));
                let r = (px * px + py * py).sqrt().max(1e-4);
                let c = cell(x, y);
                let turn = speed / (r + 0.25);
                let phase = self.arms * (py.atan2(px) + 5.0 * r.sqrt() - 0.6 * speed * t);
                let arm = (0.5 + 0.5 * phase.cos()).powi(4);
                let k = 1.0 - (-dt * (0.15 + 5.0 * arm) * (1.0 - r).clamp(0.0, 1.0)).exp();
                self.u[c] += k * (-py * turn - 0.12 * speed * px / r - self.u[c]);
                self.v[c] += k * (px * turn - 0.12 * speed * py / r - self.v[c]);
                let rim = (-dt * 8.0 * ((r - 1.0) * 6.0).clamp(0.0, 1.0)).exp();
                self.u[c] *= rim;
                self.v[c] *= rim;
            }
        }
        // vorticity confinement
        let curl: Vec<f32> = (0..N * N)
            .map(|c| {
                let (x, y) = (c % N, c / N);
                if x == 0 || y == 0 || x == N - 1 || y == N - 1 {
                    return 0.0;
                }
                (self.v[c + 1] - self.v[c - 1] - self.u[c + N] + self.u[c - N]) / (2.0 * h)
            })
            .collect();
        for y in 1..N - 1 {
            for x in 1..N - 1 {
                let c = cell(x, y);
                let g = [
                    curl[c + 1].abs() - curl[c - 1].abs(),
                    curl[c + N].abs() - curl[c - N].abs(),
                ];
                let l = (g[0] * g[0] + g[1] * g[1]).sqrt() + 1e-5;
                let k = dt * self.confine * h * curl[c] / l;
                self.u[c] += k * g[1];
                self.v[c] -= k * g[0];
            }
        }
        // remove the divergence: Gauss-Seidel, warm started
        for _ in 0..30 {
            for y in 1..N - 1 {
                for x in 1..N - 1 {
                    let c = cell(x, y);
                    let div = 0.5 * h * (self.u[c + 1] - self.u[c - 1] + self.v[c + N] - self.v[c - N]);
                    let p = &self.pressure;
                    self.pressure[c] = 0.25 * (p[c - 1] + p[c + 1] + p[c - N] + p[c + N] - div);
                }
            }
        }
        for y in 1..N - 1 {
            for x in 1..N - 1 {
                let c = cell(x, y);
                self.u[c] -= (self.pressure[c + 1] - self.pressure[c - 1]) / (2.0 * h);
                self.v[c] -= (self.pressure[c + N] - self.pressure[c - N]) / (2.0 * h);
            }
        }
    }

    fn step(&mut self, m: &[f32], p: &mut Arrays, mut n: usize, time: f64, dt: f64) -> usize {
        let (t, dt) = (time as f32, (dt as f32).max(1e-6));
        self.fluid(t, dt);
        while n < self.count {
            // place in the disc, kept in `user`: x, y in radii, height, own random number
            let r = |ch| rand(self.seed, n as u32, ch);
            let (q, a) = (r(0).powf(0.7), r(1) * std::f32::consts::TAU);
            let z = (r(2) + r(3) + r(4) - 1.5) * self.thick * (0.4 + 1.6 * (1.0 - q));
            let user = [q * a.cos(), q * a.sin(), z, r(5)];
            for (k, v) in user.into_iter().enumerate() {
                p.set(at::USER + k, n, v);
            }
            p.set3(at::POS, n, [0.0; 3]);
            p.set3(at::VEL, n, [0.0; 3]);
            p.set(at::AGE, n, 0.0);
            p.set(at::LIFE, n, 1e6);
            p.set(at::SPIN, n, 0.0);
            p.set(at::TURN, n, 0.0);
            p.set(at::SIZE, n, self.size * (0.5 + 1.2 * r(6) * r(6)));
            p.set3(at::COLOR, n, [1.0; 3]);
            p.set(at::GLOW, n, self.glow);
            p.set(at::OPACITY, n, 1.0);
            n += 1;
        }
        let h = 2.0 * WIDE / N as f32;
        let grid = |x: f32| (x + WIDE) / h - 0.5;
        self.density.fill(0.0);
        for i in 0..n {
            let [x, y] = [p.get(at::USER, i), p.get(at::USER + 1, i)];
            // midpoint rule through the fluid
            let vel = |s: &System, x: f32, y: f32| (sample(&s.u, grid(x), grid(y)), sample(&s.v, grid(x), grid(y)));
            let (a, b) = vel(self, x, y);
            let (a, b) = vel(self, x + 0.5 * dt * a, y + 0.5 * dt * b);
            let (x1, y1) = (x + dt * a, y + dt * b);
            p.set(at::USER, i, x1);
            p.set(at::USER + 1, i, y1);
            let (gx, gy) = (grid(x1).clamp(0.0, N as f32 - 1.0), grid(y1).clamp(0.0, N as f32 - 1.0));
            self.density[cell(gx as usize, gy as usize)] += 1.0;
            let to = [x1 * self.radius, y1 * self.radius, p.get(at::USER + 2, i)];
            let to = if self.object { place(m, to) } else { to };
            // Kiln moves a particle by vel * dt after this, so aim it there; a new one starts in place
            if p.get(at::AGE, i) == 0.0 {
                p.set3(at::POS, i, to);
            }
            let pos = p.get3(at::POS, i);
            p.set3(at::VEL, i, std::array::from_fn(|a| (to[a] - pos[a]) / dt));
        }
        // crowded = young and blue, thin = old and red; the middle is warm
        let mean = (n as f32 / (0.785 * (N * N) as f32 / (WIDE * WIDE))).max(1e-3);
        for i in 0..n {
            let [x, y, k] = [p.get(at::USER, i), p.get(at::USER + 1, i), p.get(at::USER + 3, i)];
            let d = sample(&self.density, grid(x), grid(y)) / mean;
            let r = (x * x + y * y).sqrt();
            let f = (0.45 * d - 0.2 + 0.4 * (k - 0.5)).clamp(0.0, 1.0);
            let core = (1.0 - 3.0 * r).clamp(0.0, 1.0);
            let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
            let c = [mix(0.9, 0.25, f), mix(0.25, 0.5, f), mix(0.35, 1.0, f)];
            p.set3(
                at::COLOR,
                i,
                [mix(c[0], 1.0, core), mix(c[1], 0.75, core), mix(c[2], 0.45, core)],
            );
            p.set(at::GLOW, i, self.glow * (0.3 + 0.7 * f + core));
        }
        n
    }
}

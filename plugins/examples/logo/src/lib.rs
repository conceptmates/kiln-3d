//! `logo`: particles fly in from a cloud, assemble a word, hold it and burst apart. Every particle knows its own place
//! in the letters and is steered there by a critically damped spring that ends exactly when the word should stand,
//! which no preset or force can do.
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

/// 5x7 letters, one byte per row, bit 4 = left.
const FONT: &[(char, [u8; 7])] = &[
    ('A', [14, 17, 17, 31, 17, 17, 17]),
    ('B', [30, 17, 17, 30, 17, 17, 30]),
    ('C', [14, 17, 16, 16, 16, 17, 14]),
    ('D', [30, 17, 17, 17, 17, 17, 30]),
    ('E', [31, 16, 16, 30, 16, 16, 31]),
    ('F', [31, 16, 16, 30, 16, 16, 16]),
    ('G', [14, 17, 16, 23, 17, 17, 15]),
    ('H', [17, 17, 17, 31, 17, 17, 17]),
    ('I', [14, 4, 4, 4, 4, 4, 14]),
    ('J', [7, 2, 2, 2, 2, 18, 12]),
    ('K', [17, 18, 20, 24, 20, 18, 17]),
    ('L', [16, 16, 16, 16, 16, 16, 31]),
    ('M', [17, 27, 21, 21, 17, 17, 17]),
    ('N', [17, 25, 21, 19, 17, 17, 17]),
    ('O', [14, 17, 17, 17, 17, 17, 14]),
    ('P', [30, 17, 17, 30, 16, 16, 16]),
    ('Q', [14, 17, 17, 17, 21, 18, 13]),
    ('R', [30, 17, 17, 30, 20, 18, 17]),
    ('S', [15, 16, 16, 14, 1, 1, 30]),
    ('T', [31, 4, 4, 4, 4, 4, 4]),
    ('U', [17, 17, 17, 17, 17, 17, 14]),
    ('V', [17, 17, 17, 17, 17, 10, 4]),
    ('W', [17, 17, 17, 21, 21, 27, 17]),
    ('X', [17, 17, 10, 4, 10, 17, 17]),
    ('Y', [17, 17, 10, 4, 4, 4, 4]),
    ('Z', [31, 1, 2, 4, 8, 16, 31]),
    ('0', [14, 17, 19, 21, 25, 17, 14]),
    ('1', [4, 12, 4, 4, 4, 4, 14]),
    ('2', [14, 17, 1, 6, 8, 16, 31]),
    ('3', [30, 1, 1, 14, 1, 1, 30]),
    ('4', [2, 6, 10, 18, 31, 2, 2]),
    ('5', [31, 16, 30, 1, 1, 17, 14]),
    ('6', [14, 16, 16, 30, 17, 17, 14]),
    ('7', [31, 1, 2, 4, 8, 8, 8]),
    ('8', [14, 17, 17, 14, 17, 17, 14]),
    ('9', [14, 17, 17, 15, 1, 1, 14]),
];

struct System {
    /// Lower left corners of the filled squares, in squares, and how wide the word is.
    squares: Vec<[f32; 2]>,
    wide: f32,
    object: bool,
    seed: u32,
    count: usize,
    /// How many were let out so far; each flies once.
    made: usize,
    height: f32,
    depth: f32,
    gather: f32,
    hold: f32,
    burst: f32,
    size: f32,
    glow: f32,
}

impl System {
    fn new(a: &Value, seed: u32, q: &Value) -> (System, Value) {
        let num = |k: &str| a[k].as_f64().unwrap_or(0.0) as f32;
        let mut squares = vec![];
        let mut x = 0.0;
        for c in a["text"].as_str().unwrap_or("").to_uppercase().chars() {
            if let Some((_, rows)) = FONT.iter().find(|(k, _)| *k == c) {
                for (y, row) in rows.iter().enumerate() {
                    for b in 0..5 {
                        if row >> (4 - b) & 1 == 1 {
                            squares.push([x + b as f32, 6.0 - y as f32]);
                        }
                    }
                }
            }
            x += 6.0;
        }
        let at = a["at"].as_str().unwrap_or("");
        let count = (a["count"].as_u64().unwrap_or(0)).min(q["max"].as_u64().unwrap_or(0)) as usize;
        let wants = json!({"objects": if at.is_empty() { vec![] } else { vec![at] }, "most": count});
        let s = System {
            object: !at.is_empty(),
            count: if squares.is_empty() { 0 } else { count },
            wide: (x - 1.0).max(1.0),
            squares,
            made: 0,
            seed,
            height: num("height"),
            depth: num("depth"),
            gather: num("gather").max(0.05),
            hold: num("hold"),
            burst: num("burst"),
            size: num("size"),
            glow: num("glow"),
        };
        (s, wants)
    }

    fn objects(&self) -> usize {
        self.object as usize
    }

    /// Where particle `id` belongs in the word.
    fn home(&self, m: &[f32], id: u32) -> [f32; 3] {
        let r = |ch| rand(self.seed, id, ch);
        let s = self.squares[(id as usize).wrapping_mul(7919) % self.squares.len()];
        let k = self.height / 7.0;
        let p = [
            (s[0] + r(0) - 0.5 * self.wide) * k,
            (r(2) - 0.5) * self.depth,
            (s[1] + r(1)) * k,
        ];
        if self.object {
            place(m, p)
        } else {
            p
        }
    }

    fn step(&mut self, m: &[f32], p: &mut Arrays, mut n: usize, time: f64, dt: f64) -> usize {
        let (t, dt) = (time as f32, dt as f32);
        let end = self.gather + self.hold;
        while self.made < self.count {
            // ids are handed out in order, and nothing dies before all are there
            let id = self.made as u32;
            self.made += 1;
            let r = |ch| rand(self.seed, id, ch);
            let home = self.home(m, id);
            let (a, z) = (r(3) * 6.283, r(4) * 2.0 - 1.0);
            let far = self.height * (1.5 + 2.0 * r(5));
            let c = (1.0 - z * z).sqrt();
            p.set(at::ID, n, f32::from_bits(id)); // the host numbers them the same way
            p.set3(
                at::POS,
                n,
                [
                    home[0] + far * c * a.cos(),
                    home[1] + far * c * a.sin(),
                    (home[2] + far * z).max(0.0),
                ],
            );
            p.set3(at::VEL, n, [-a.sin() * 2.0 * far, a.cos() * 2.0 * far, 0.0]);
            p.set(at::AGE, n, 0.0);
            p.set(at::LIFE, n, end + 1.0 + 1.5 * r(6));
            p.set(at::SPIN, n, 0.0);
            p.set(at::TURN, n, r(7) * 6.283);
            p.set(at::SIZE, n, self.size * (0.6 + 0.8 * r(8)));
            let hue = home[2] / self.height.max(1e-3);
            p.set3(at::COLOR, n, [1.0, 0.25 + 0.45 * hue, 0.05 + 0.3 * hue * hue]);
            p.set(at::GLOW, n, self.glow);
            p.set(at::OPACITY, n, 0.0);
            for k in 0..4 {
                p.set(at::USER + k, n, 0.0);
            }
            n += 1;
        }
        for i in 0..n {
            let id = p.get(at::ID, i).to_bits();
            let (pos, vel) = (p.get3(at::POS, i), p.get3(at::VEL, i));
            p.set(at::OPACITY, i, (4.0 * t / self.gather).min(1.0));
            if t < end {
                // arrive one after another, left to right with some disorder
                let home = self.home(m, id);
                let left = (self.gather * (0.55 + 0.45 * rand(self.seed, id, 9)) - t).max(0.06);
                let w = 4.0 / left.min(0.8);
                // critically damped spring, solved over the step so any stiffness is safe
                let e = (-w * dt).exp();
                p.set3(
                    at::VEL,
                    i,
                    std::array::from_fn(|a| {
                        let x = pos[a] - home[a];
                        let b = vel[a] + w * x;
                        let to = (x + b * dt) * e;
                        (to - x) / dt
                    }),
                );
            } else if t < end + dt * 1.0001 {
                let r = |ch| rand(self.seed, id, ch) * 2.0 - 1.0;
                p.set3(
                    at::VEL,
                    i,
                    [self.burst * r(10), self.burst * r(11), self.burst * (0.5 + r(12))],
                );
            } else {
                let drag = (-0.8 * dt).exp();
                p.set3(at::VEL, i, [vel[0] * drag, vel[1] * drag, vel[2] * drag - 4.0 * dt]);
                let left = p.get(at::LIFE, i) - p.get(at::AGE, i);
                p.set(at::OPACITY, i, (left / 0.6).clamp(0.0, 1.0));
            }
        }
        n
    }
}

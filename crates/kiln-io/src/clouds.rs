//! Clouds with depth (`world sky=true clouds=broken`): a layer of density that repeats over the land, with the way the
//! sun's light has gone through it at every point, and the light a ray takes up in it.
//!
//! The shapes follow what A. Schneider and N. Vos, "The Real-time Volumetric Cloudscapes of Horizon Zero Dawn" (2015),
//! describe (billows cut out of soft noise by coverage and height), the light inside M. Wrenninge, C. Kulla and V. Lund,
//! "Oz: The Great and Volumetric" (2013): several exponentials, each slower and rounder than the one before, stand for
//! light that has scattered more often. Written from the papers, no code taken over.

/// Cells of the layer to each side and in height.
pub const WIDE: usize = 256;
pub const HIGH: usize = 32;
/// Cells of the small billows that eat into the edges, to each side.
pub const FINE: usize = 32;
/// Curved like the Earth, in metres, so that the layer comes down to the horizon.
const EARTH: f64 = 6.36e6;
/// How deep the small billows eat into the shape.
const BITE: f32 = 0.9;
/// The depth they add towards the sun where they bite: creases between the heads are darker.
const CREASE: f32 = 6.0;
/// Light lost per metre in the thickest cloud.
const THICK: f32 = 0.032;

/// The layer over one tile, which repeats to every side.
pub struct Layer {
    /// Side of the tile, height of the underside and thickness, in metres.
    pub tile: f32,
    pub base: f32,
    pub thick: f32,
    /// Side of the tile of `fine`.
    pub fine_tile: f32,
    /// The shape (0 = no cloud, 1 = its middle) and the optical depth towards the sun, `WIDE * WIDE * HIGH`, x first, the
    /// lowest layer first.
    pub cells: Vec<[f32; 2]>,
    /// 0 to 1, `FINE` to each side.
    pub fine: Vec<f32>,
}

fn hash(x: u32, y: u32, z: u32, seed: u32) -> u32 {
    let mut h = seed.wrapping_mul(0x9E37_79B9) ^ x.wrapping_mul(0x85EB_CA6B) ^ y.wrapping_mul(0xC2B2_AE35) ^ z.wrapping_mul(0x27D4_EB2F);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

fn unit(h: u32) -> f32 {
    (h >> 8) as f32 / 16_777_216.0
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Soft noise (gradients on a grid), about -1 to 1; repeats after `every` cells in x and y (and z).
fn soft(p: [f32; 3], every: [u32; 3], seed: u32) -> f32 {
    let f = p.map(f32::floor);
    let t: [f32; 3] = std::array::from_fn(|a| p[a] - f[a]);
    let c: [i32; 3] = f.map(|x| x as i32);
    let s = t.map(|x| x * x * x * (x * (x * 6.0 - 15.0) + 10.0));
    let mut out = 0.0;
    for k in 0..8usize {
        let o = [k & 1, k >> 1 & 1, k >> 2 & 1];
        let at: [u32; 3] = std::array::from_fn(|a| (c[a] + o[a] as i32).rem_euclid(every[a] as i32) as u32);
        let h = hash(at[0], at[1], at[2], seed) >> 5;
        let d: [f32; 3] = std::array::from_fn(|a| t[a] - o[a] as f32);
        // one of the twelve edges of a cube
        let g = match h % 12 {
            0 => d[0] + d[1],
            1 => d[0] - d[1],
            2 => -d[0] + d[1],
            3 => -d[0] - d[1],
            4 => d[0] + d[2],
            5 => d[0] - d[2],
            6 => -d[0] + d[2],
            7 => -d[0] - d[2],
            8 => d[1] + d[2],
            9 => d[1] - d[2],
            10 => -d[1] + d[2],
            _ => -d[1] - d[2],
        };
        out += g * (0..3).map(|a| if o[a] == 1 { s[a] } else { 1.0 - s[a] }).product::<f32>();
    }
    out
}

/// Billows: 1 at the middle of a cell of loose balls, falling to 0 between them.
fn balls(p: [f32; 3], every: [u32; 3], seed: u32) -> f32 {
    let f = p.map(f32::floor);
    let c: [i32; 3] = f.map(|x| x as i32);
    let mut near = 9.0f32;
    for k in 0..27 {
        let o = [k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1];
        let at: [u32; 3] = std::array::from_fn(|a| (c[a] + o[a]).rem_euclid(every[a] as i32) as u32);
        let h = hash(at[0], at[1], at[2], seed);
        let r = [unit(h), unit(hash(h, 1, 0, seed)), unit(hash(h, 2, 0, seed))];
        let d: f32 = (0..3).map(|a| (f[a] + o[a] as f32 + r[a] - p[a]).powi(2)).sum();
        near = near.min(d);
    }
    (1.0 - near.sqrt()).max(0.0)
}

/// Light lost per metre where the shape is `s`, `h` = 0 to 1 through the layer: soft at the edge, thinner below.
fn lost(s: f32, h: f32) -> f32 {
    THICK * smooth(0.0, 1.0 / 3.0, s) * (0.4 + 0.6 * h)
}

/// Every index of `0..n` through `f`, on all threads, in order.
pub(crate) fn each<T: Send + Copy + Default>(n: usize, row: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let mut out = vec![T::default(); n];
    let threads = std::thread::available_parallelism().map_or(4, |t| t.get());
    let next = std::sync::Mutex::new(out.chunks_mut(row).enumerate());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let Some((j, part)) = next.lock().unwrap_or_else(|e| e.into_inner()).next() else { return };
                    part.iter_mut().enumerate().for_each(|(i, x)| *x = f(j * row + i));
                }
            });
        }
    });
    out
}

impl Layer {
    /// `cover`: the share of the sky that has clouds; `base` metres over z = 0; `to_sun` of length 1.
    pub fn new(cover: f32, base: f32, seed: u32, to_sun: [f32; 3]) -> Self {
        // so much of the land has clouds over it that they hide `cover` of the sky; measured, their thin edges hide less
        let cover = cover.clamp(0.0, 1.0).powf(0.66);
        let base = base.max(1.0);
        let (tile, thick) = (12.8 * base, 0.5 * base);
        let w = WIDE as f32;
        // where clouds grow: soft hills over the tile, the highest `cover` of them carry clouds
        let hills = each(WIDE * WIDE, WIDE, |i| {
            let (x, y) = ((i % WIDE) as f32 / w, (i / WIDE) as f32 / w);
            let mut v = 0.0;
            for (n, a) in [(5u32, 1.0f32), (11, 0.6), (23, 0.32), (47, 0.16)] {
                v += a * soft([x * n as f32, y * n as f32, 0.37], [n, n, 64], seed ^ n);
            }
            v
        });
        let mut order = hills.clone();
        order.sort_by(f32::total_cmp);
        let at = ((1.0 - cover) * (order.len() - 1) as f32) as usize;
        let spread = order[order.len() * 9 / 10] - order[order.len() / 10];
        // a closed sky has no lowest hill
        let floor = order[at] - if cover > 0.9 { spread * (cover - 0.9) * 8.0 } else { 0.0 };
        let cell = tile / w;
        let sub = thick / HIGH as f32 / cell;
        let raw = each(WIDE * WIDE * HIGH, WIDE, |i| {
            let (x, y, z) = (i % WIDE, i / WIDE % WIDE, i / (WIDE * WIDE));
            let grow = ((hills[y * WIDE + x] - floor) / (0.55 * spread)).clamp(0.0, 1.0);
            if grow <= 0.0 {
                return 0.0;
            }
            let h = (z as f32 + 0.5) / HIGH as f32;
            let top = 0.3 + 0.7 * grow;
            let shape = smooth(0.0, 0.1, h) * (1.0 - smooth(0.45 * top, top, h));
            let p = [x as f32 / w, y as f32 / w, z as f32 * sub / w];
            let mut n = 0.0;
            for (k, a) in [(20u32, 0.5f32), (45, 0.3), (89, 0.2)] {
                n += a * balls(p.map(|c| c * k as f32), [k, k, 1024], seed ^ k << 8);
            }
            // `n` lies about 0.25 to 0.75
            let n = ((n - 0.15) / 0.55).clamp(0.0, 1.0);
            let edge = 1.0 - grow.sqrt() * shape;
            ((n - edge) / (1.0 - edge).max(0.05)).clamp(0.0, 1.0)
        });
        let mut cells: Vec<[f32; 2]> = raw.iter().map(|d| [*d, 0.0]).collect();
        // from the top down, what lies between each cell and the sun; a sun near the horizon shines in from 6 degrees
        let up = to_sun[2].max(0.1);
        let (dx, dy) = (to_sun[0] / up * thick / HIGH as f32 / cell, to_sun[1] / up * thick / HIGH as f32 / cell);
        let step = thick / HIGH as f32 / up;
        for z in (0..HIGH).rev() {
            // the small billows take away as much as their mean
            let thin = |z: usize, i: usize| {
                let s = cells[z * WIDE * WIDE + i][0];
                lost(s - 0.35 * BITE * (1.0 - s), (z as f32 + 0.5) / HIGH as f32)
            };
            let depth = each(WIDE * WIDE, WIDE, |i| {
                let own = thin(z, i);
                if z + 1 == HIGH {
                    return 0.5 * step * own;
                }
                let (x, y) = ((i % WIDE) as f32 + dx, (i / WIDE) as f32 + dy);
                let (fx, fy) = (x - x.floor(), y - y.floor());
                let at = |a: i32, b: i32| {
                    let (x, y) = ((x.floor() as i32 + a).rem_euclid(WIDE as i32) as usize, (y.floor() as i32 + b).rem_euclid(WIDE as i32) as usize);
                    let i = y * WIDE + x;
                    cells[(z + 1) * WIDE * WIDE + i][1] + 0.5 * step * thin(z + 1, i)
                };
                let far = (at(0, 0) * (1.0 - fx) + at(1, 0) * fx) * (1.0 - fy) + (at(0, 1) * (1.0 - fx) + at(1, 1) * fx) * fy;
                far + 0.5 * step * own
            });
            depth.iter().enumerate().for_each(|(i, d)| cells[z * WIDE * WIDE + i][1] = *d);
        }
        let fine = each(FINE * FINE * FINE, FINE, |i| {
            let p = [i % FINE, i / FINE % FINE, i / (FINE * FINE)].map(|c| c as f32 / FINE as f32);
            // between the balls it bites most, so that round heads stay
            let a = balls(p.map(|c| c * 3.0), [3; 3], seed ^ 77);
            let b = balls(p.map(|c| c * 7.0), [7; 3], seed ^ 78);
            let c = balls(p.map(|c| c * 13.0), [13; 3], seed ^ 79);
            (1.0 - 1.1 * (0.55 * a + 0.3 * b + 0.15 * c)).clamp(0.0, 1.0)
        });
        Self { tile, base, thick, fine_tile: 0.16 * base, cells, fine }
    }

    /// Shape and depth towards the sun at `p`, `h` = 0 to 1 through the layer.
    pub fn at(&self, p: [f32; 2], h: f32) -> [f32; 2] {
        let w = WIDE as f32;
        let q = [p[0] / self.tile * w, p[1] / self.tile * w, h * HIGH as f32 - 0.5];
        let f = q.map(f32::floor);
        let t: [f32; 3] = std::array::from_fn(|a| q[a] - f[a]);
        let mut out = [0.0; 2];
        for k in 0..8usize {
            let o = [k & 1, k >> 1 & 1, k >> 2 & 1];
            let x = (f[0] as i64 + o[0] as i64).rem_euclid(WIDE as i64) as usize;
            let y = (f[1] as i64 + o[1] as i64).rem_euclid(WIDE as i64) as usize;
            let z = (f[2] as i64 + o[2] as i64).clamp(0, HIGH as i64 - 1) as usize;
            let s: f32 = (0..3).map(|a| if o[a] == 1 { t[a] } else { 1.0 - t[a] }).product();
            let c = self.cells[(z * WIDE + y) * WIDE + x];
            out[0] += s * c[0];
            out[1] += s * c[1];
        }
        out
    }

    pub fn fine_at(&self, p: [f32; 3]) -> f32 {
        let q = p.map(|x| x / self.fine_tile * FINE as f32);
        let f = q.map(f32::floor);
        let t: [f32; 3] = std::array::from_fn(|a| q[a] - f[a]);
        (0..8usize)
            .map(|k| {
                let o = [k & 1, k >> 1 & 1, k >> 2 & 1];
                let at: [usize; 3] = std::array::from_fn(|a| (f[a] as i64 + o[a] as i64).rem_euclid(FINE as i64) as usize);
                let s: f32 = (0..3).map(|a| if o[a] == 1 { t[a] } else { 1.0 - t[a] }).product();
                s * self.fine[(at[2] * FINE + at[1]) * FINE + at[0]]
            })
            .sum()
    }

    /// The pieces of a ray inside the layer over a round Earth: up to two, in metres along the ray, empty as `[0, 0]`.
    pub fn pieces(&self, z: f32, up: f32, far: f32) -> [[f32; 2]; 2] {
        let (a, b) = ((1.0 - f64::from(up).powi(2)).max(1e-12) / (2.0 * EARTH), f64::from(up));
        // where the ray is lower than `h`
        let below = |h: f32| {
            let c = f64::from(z) - f64::from(h);
            let d = b * b - 4.0 * a * c;
            if d <= 0.0 {
                return [0.0; 2];
            }
            // the stable pair of roots
            let q = -0.5 * (b + b.signum() * d.sqrt());
            let (r, s) = (q / a, if q == 0.0 { 0.0 } else { c / q });
            [r.min(s), r.max(s)].map(|t| t.clamp(0.0, f64::from(far)) as f32)
        };
        let (under_top, under) = (below(self.base + self.thick), below(self.base));
        if under[1] <= under[0] {
            return [under_top, [0.0; 2]];
        }
        let ground = below(0.0);
        if ground[1] > ground[0] && ground[0] > 0.0 {
            return [[under_top[0], under[0]], [0.0; 2]];
        }
        [[under_top[0], under[0]], [under[1], under_top[1]]]
    }
}

/// The light a cloud gets: the sun's on a plane that faces it, and what comes from the sky above and the ground below.
#[derive(Clone, Debug, PartialEq)]
pub struct Lit {
    pub to_sun: [f32; 3],
    pub sun: [f32; 3],
    pub above: [f32; 3],
    pub below: [f32; 3],
    /// Light lost in clear air per metre, near the ground.
    pub air: [f32; 3],
}

/// How light that has scattered 1, 2, 3 ... times goes on: strength, share of the depth, and how much of it goes ahead.
const TURNS: [[f32; 3]; 4] = [[1.0, 1.0, 0.8], [0.8, 0.4, 0.5], [0.7, 0.13, 0.25], [0.7, 0.025, 0.0]];

fn lobe(cos: f32, g: f32) -> f32 {
    (1.0 - g * g) / (12.566_371 * (1.0 + g * g - 2.0 * g * cos).max(1e-4).powf(1.5))
}

/// The light the clouds send along a ray from `eye` (metres, z up) and what is left of the light behind them; `sky` is
/// the clear sky in that direction, which far clouds sink into. `jitter` 0 to 1 moves the steps.
#[allow(clippy::too_many_arguments)]
pub fn march(l: &Layer, k: &Lit, eye: [f32; 3], dir: [f32; 3], far: f32, sky: [f32; 3], steps: u32, jitter: f32) -> ([f32; 3], f32) {
    let cos: f32 = (0..3).map(|a| dir[a] * k.to_sun[a]).sum();
    // a little light comes back towards the sun: the bright rim seen with it behind the eye
    let phase = TURNS.map(|t| 0.88 * lobe(cos, t[2]) + 0.12 * lobe(cos, -0.3 * t[2]));
    let (mut out, mut left, mut air_sum, mut weight) = ([0.0f32; 3], 1.0f32, 0.0f32, 0.0f32);
    for piece in l.pieces(eye[2], dir[2], far) {
        let len = piece[1] - piece[0];
        if len <= 0.0 {
            continue;
        }
        let dt = len / steps as f32;
        for i in 0..steps {
            let t = piece[0] + (i as f32 + jitter) * dt;
            let p: [f32; 3] = std::array::from_fn(|a| eye[a] + dir[a] * t);
            let z = p[2] + t * t * (1.0 - dir[2] * dir[2]) / (2.0 * EARTH as f32);
            let h = (z - l.base) / l.thick;
            let [shape, depth] = l.at([p[0], p[1]], h);
            if shape <= 0.0 {
                continue;
            }
            // small billows eat into the edges; far away they are smaller than a step
            let near = 1.0 - (t / (60.0 * l.base)).min(1.0);
            let fine = 0.35 + (if near > 0.0 { l.fine_at(p) } else { 0.35 } - 0.35) * near;
            let d = lost(shape - BITE * fine * (1.0 - shape), h);
            if d <= 0.0 {
                continue;
            }
            let tr = (-d * dt).exp();
            let part = left * (1.0 - tr);
            let depth = depth + CREASE * (fine - 0.25).max(0.0) * near;
            let sun: f32 = (0..4).map(|n| TURNS[n][0] * phase[n] * (-TURNS[n][1] * depth).exp()).sum();
            let h = h.clamp(0.0, 1.0);
            for (c, o) in out.iter_mut().enumerate() {
                *o += part
                    * (k.sun[c] * sun
                        + k.above[c] * (0.25 + 0.75 * h)
                        + k.below[c] * (1.0 - h) * 0.6);
            }
            air_sum += part * t;
            weight += part;
            left *= tr;
            if left < 0.004 {
                left = 0.0;
                break;
            }
        }
    }
    if weight > 0.0 {
        let t = air_sum / weight;
        for c in 0..3 {
            let clear = (-k.air[c] * t).exp();
            out[c] = out[c] * clear + sky[c] * weight * (1.0 - clear);
        }
    }
    (out, left)
}

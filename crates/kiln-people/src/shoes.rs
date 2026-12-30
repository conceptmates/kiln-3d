//! Shoes, built around the feet of a person as on a last: the outline of the sole, the opening at the top, and between them
//! a surface that lies as close to the foot as leather does. The foot inside is hidden.
use crate::geo::*;
use crate::model::Model;
use crate::wear::Mesh;
use crate::zones::line;
use std::f32::consts::{PI, TAU};

/// A kind of shoe. Lengths in metres on a foot of 25.4 cm; they grow with the foot.
#[derive(Clone, Copy, Debug)]
pub struct Shoe {
    pub name: &'static str,
    /// How thick the sole is under the foot, how far its front lies off the ground, how far it stands out, and how high its
    /// wall goes up on the shoe.
    pub sole: f32,
    pub spring: f32,
    pub edge: f32,
    pub wall: f32,
    /// How much longer than the foot, and the shape of the box over the toes: 2 is a quarter of a circle, less is flatter.
    pub toe: f32,
    pub full: f32,
    /// How thick the collar is padded, and how much higher or lower it is than usual.
    pub pad: f32,
    pub collar: f32,
    /// Colours of the shoe, its sole, its laces and its lining; how rough the shoe is, and what it is made of.
    pub colours: [V; 4],
    pub rough: f32,
    pub weave: &'static str,
    /// The colour of the socks in it, and how high they reach.
    pub socks: (V, f32),
}

pub const SHOES: [Shoe; 2] = [
    Shoe { name: "sneakers", sole: 0.021, spring: 0.008, edge: 0.0022, wall: 0.0070, toe: 0.012, full: 1.62, pad: 0.0085, collar: 0.0, colours: [[0.72, 0.71, 0.68], [0.76, 0.75, 0.71], [0.78, 0.78, 0.76], [0.42, 0.41, 0.39]], rough: 0.48, weave: "leather", socks: ([0.50, 0.50, 0.49], 0.142) },
    Shoe { name: "shoes", sole: 0.013, spring: 0.007, edge: 0.0045, wall: 0.0015, toe: 0.020, full: 1.55, pad: 0.0040, collar: -0.004, colours: [[0.030, 0.014, 0.008], [0.012, 0.009, 0.008], [0.016, 0.010, 0.008], [0.16, 0.10, 0.06]], rough: 0.30, weave: "leather", socks: ([0.018, 0.020, 0.028], 0.24) },
];

pub fn shoe(name: &str) -> Option<&'static Shoe> {
    SHOES.iter().find(|s| s.name == name)
}

/// One piece of a shoe with its material.
pub struct Part {
    pub name: &'static str,
    pub mesh: Mesh,
    pub colour: V,
    pub rough: f32,
    pub weave: &'static str,
}

/// Points around a shoe, and up its side.
const HALF: usize = 120;
const RING: usize = 2 * HALF;
const UP: usize = 56;
/// The foot all lengths are for.
const LONG: f32 = 0.254;

/// One foot in axes of its own: along from the heel to the toes, out to its outer side, up from the ground it stands on.
pub struct Foot {
    o: V,
    along: V,
    out: V,
    /// Its size against the usual one.
    k: f32,
    /// How far it reaches in each direction, one for each degree from the toes to the outer side.
    reach: Vec<f32>,
    skin: Surface,
    joints: [u32; 2],
}

/// The opening: how far around (0 the heel, 1 the front end of the laces), along, out, up. The outer side, then the inner.
const OPEN: [[[f32; 4]; 13]; 2] = [
    [
        [0.00, 0.004, 0.0, 0.077], [0.06, 0.007, 0.014, 0.0755], [0.12, 0.017, 0.026, 0.070], [0.20, 0.036, 0.0335, 0.0615], [0.28, 0.058, 0.0355, 0.0580], [0.36, 0.080, 0.0325, 0.0660], [0.43, 0.096, 0.0265, 0.0800], [0.48, 0.106, 0.0225, 0.0805],
        [0.58, 0.128, 0.0205, 0.0690], [0.70, 0.150, 0.0185, 0.0585], [0.84, 0.172, 0.0160, 0.0515], [0.94, 0.183, 0.0100, 0.0480], [1.00, 0.187, 0.0, 0.0470],
    ],
    [
        [0.00, 0.004, 0.0, 0.077], [0.06, 0.007, 0.014, 0.0755], [0.12, 0.017, 0.026, 0.071], [0.20, 0.036, 0.0335, 0.0640], [0.28, 0.058, 0.0360, 0.0620], [0.36, 0.080, 0.0320, 0.0690], [0.43, 0.096, 0.0255, 0.0805], [0.48, 0.106, 0.0210, 0.0805],
        [0.58, 0.128, 0.0175, 0.0695], [0.70, 0.150, 0.0155, 0.0590], [0.84, 0.172, 0.0135, 0.0520], [0.94, 0.183, 0.0085, 0.0482], [1.00, 0.187, 0.0, 0.0470],
    ],
];

/// A smooth curve through the points of a table, mirrored at both ends.
fn open(side: usize, f: f32) -> V {
    let t = &OPEN[side];
    let n = t.len();
    let i = t.partition_point(|p| p[0] <= f).clamp(1, n - 1) - 1;
    let at = |i: isize| -> [f32; 4] {
        if i < 0 {
            let p = t[(-i) as usize];
            [-p[0], p[1], -p[2], p[3]]
        } else if i as usize >= n {
            let p = t[2 * (n - 1) - i as usize];
            [2.0 - p[0], p[1], -p[2], p[3]]
        } else {
            t[i as usize]
        }
    };
    let (p, a, b, q) = (at(i as isize - 1), at(i as isize), at(i as isize + 1), at(i as isize + 2));
    let h = b[0] - a[0];
    let x = (f - a[0]) / h;
    std::array::from_fn(|k| {
        let k = k + 1;
        let (m0, m1) = ((b[k] - p[k]) / (b[0] - p[0]) * h, (q[k] - a[k]) / (q[0] - a[0]) * h);
        let (x2, x3) = (x * x, x * x * x);
        (2.0 * x3 - 3.0 * x2 + 1.0) * a[k] + (x3 - 2.0 * x2 + x) * m0 + (3.0 * x2 - 2.0 * x3) * b[k] + (x3 - x2) * m1
    })
}

impl Foot {
    /// `v`: the body as it stands, wherever its ground is.
    pub fn new(m: &Model, v: &[V], f: &[[u32; 3]], side: &str) -> Foot {
        let joints = ["foot", "toe_base"].map(|j| m.joint(&format!("{side}_{j}")) as u32);
        let mine = |i: u32| m.bind[i as usize].iter().filter(|b| joints.contains(&b.0)).map(|b| b.1).sum::<f32>();
        let (from, faces) = part(f, v.len(), |t| t.iter().all(|i| mine(*i) > 0.25));
        let p: Vec<V> = from.iter().map(|i| v[*i as usize]).collect();
        let floor = p.iter().fold(f32::MAX, |a, p| a.min(p[2]));
        let low: Vec<V> = p.iter().copied().filter(|p| p[2] < floor + 0.055).collect();
        let end = |s: f32| low.iter().copied().max_by(|a, b| (a[1] * s).total_cmp(&(b[1] * s))).unwrap_or([0.0; 3]);
        let (heel, toe) = (end(1.0), end(-1.0));
        let along = unit([toe[0] - heel[0], toe[1] - heel[1], 0.0]);
        let out = mul([-along[1], along[0], 0.0], if side == "left" { 1.0 } else { -1.0 });
        let raw: Vec<f32> = (0..360).map(|d| { let (s, c) = (d as f32).to_radians().sin_cos(); low.iter().map(|p| { let q = sub(*p, heel); dot(q, along) * c + dot(q, out) * s }).fold(f32::MIN, f32::max) }).collect();
        // a shoe is rounder than the foot in it
        let reach = (0..360i32).map(|d| { let (mut sum, mut all) = (0.0, 0.0); for k in -30..=30i32 { let w = (-(k as f32 / 11.0).powi(2)).exp(); sum += w * raw[(d + k).rem_euclid(360) as usize]; all += w; } sum / all }).collect();
        let k = dot(sub(toe, heel), along) / LONG;
        Foot { o: [heel[0], heel[1], floor], along, out, k, reach, skin: Surface::new(p, faces, 0.01), joints }
    }
    /// From the foot's axes (along, out, up) to those of the body.
    fn to(&self, p: V) -> V {
        on(on(on(self.o, self.along, p[0]), self.out, p[1]), [0.0, 0.0, 1.0], p[2])
    }
    /// The outline `d` metres outside the foot, from the heel to the toes: along the outer side and along the inner one.
    fn outline(&self, d: f32, toe: f32) -> [Vec<[f32; 2]>; 2] {
        let l = LONG * self.k;
        let at = |deg: i32| {
            let h = |d: i32| self.reach[d.rem_euclid(360) as usize];
            let (s, c) = (deg as f32).to_radians().sin_cos();
            let (r, t) = (h(deg) + d, (h(deg + 1) - h(deg - 1)) / 2.0f32.to_radians());
            let (a, b) = (r * c - t * s, r * s + t * c);
            let waist = (-((a / l - 0.42) / 0.17).powi(2)).exp() * self.k;
            [a + toe * self.k * smooth(0.55 * l, 1.02 * l, a), b - waist * if b > 0.0 { 0.0022 } else { -0.0045 }]
        };
        [1i32, -1].map(|s| {
            let p: Vec<[f32; 2]> = (0..=180).map(|i| at(180 - s * i)).collect();
            let mut way = vec![0.0f32];
            p.windows(2).for_each(|w| way.push(way[way.len() - 1] + (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])));
            (0..=HALF).map(|k| {
                let x = way[180] * k as f32 / HALF as f32;
                let i = way.partition_point(|w| *w <= x).clamp(1, 180);
                let t = (x - way[i - 1]) / (way[i] - way[i - 1]).max(1e-9);
                std::array::from_fn(|a| p[i - 1][a] + (p[i][a] - p[i - 1][a]) * t)
            }).collect()
        })
    }
}

/// How far around place `k` of the ring is, 0 the heel, 1 the toes, and on which side.
fn around(k: usize) -> (f32, usize) {
    if k <= HALF { (k as f32 / HALF as f32, 0) } else { ((RING - k) as f32 / HALF as f32, 1) }
}

/// Out of a closed ring, level.
fn outward(r: &[V], k: usize) -> V {
    let (a, b) = (r[(k + 1) % r.len()], r[(k + r.len() - 1) % r.len()]);
    unit([-(a[1] - b[1]), a[0] - b[0], 0.0])
}

/// A closed grid of rows, `n` points each, that all run round: points, faces and places in the material.
fn rows(foot: &Foot, r: &[Vec<V>], flip: bool) -> Mesh {
    let n = r[0].len();
    let mut g = Mesh::default();
    let mut up = vec![0.0f32; n + 1];
    for (j, row) in r.iter().enumerate() {
        let mut way = 0.0;
        for k in 0..=n {
            let p = row[k % n];
            if k > 0 {
                way += len(sub(r[0][k % n], r[0][k - 1]));
            }
            if j > 0 {
                up[k] += len(sub(p, r[j - 1][k % n]));
            }
            g.v.push(foot.to(p));
            g.uv.push([way / 0.05, up[k] / 0.05]);
        }
    }
    let w = n as u32 + 1;
    for j in 0..r.len() as u32 - 1 {
        for k in 0..n as u32 {
            let a = j * w + k;
            let (q, s) = ([a, a + 1, a + w + 1], [a, a + w + 1, a + w]);
            g.f.extend(if flip { [[q[0], q[2], q[1]], [s[0], s[2], s[1]]] } else { [q, s] });
        }
    }
    g.n = normals(&g.v, &g.f);
    for j in 0..r.len() {
        let (a, b) = (j * (n + 1), j * (n + 1) + n);
        let m = unit(add(g.n[a], g.n[b]));
        (g.n[a], g.n[b]) = (m, m);
    }
    g
}

/// A flat band along a path, `up` out of what it lies on.
fn ribbon(g: &mut Mesh, foot: &Foot, p: &[V], up: &[V], wide: f32, thick: f32) {
    const N: usize = 8;
    let base = g.v.len() as u32;
    let mut way = 0.0;
    for i in 0..p.len() {
        let d = unit(sub(p[(i + 1).min(p.len() - 1)], p[i.max(1) - 1]));
        let n = unit(across(up[i], d));
        let s = cross(d, n);
        if i > 0 {
            way += len(sub(p[i], p[i - 1]));
        }
        for k in 0..N {
            let (sn, cs) = (TAU * k as f32 / N as f32).sin_cos();
            let q = on(on(p[i], s, 0.5 * wide * cs.signum() * cs.abs().powf(0.8)), n, 0.5 * thick * sn);
            g.v.push(foot.to(q));
            g.uv.push([wide * k as f32 / N as f32 / 0.05, way / 0.05]);
        }
    }
    for i in 0..p.len() as u32 - 1 {
        for k in 0..N as u32 {
            let (a, b) = (base + i * N as u32 + k, base + i * N as u32 + (k + 1) % N as u32);
            g.f.extend([[a, b, b + N as u32], [a, b + N as u32, a + N as u32]]);
        }
    }
}

/// A smooth curve through points, `n` pieces between two.
fn through(p: &[V], n: usize) -> Vec<V> {
    let at = |i: isize| p[i.clamp(0, p.len() as isize - 1) as usize];
    let mut out = vec![];
    for i in 0..p.len() as isize - 1 {
        let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        for k in 0..n {
            let t = k as f32 / n as f32;
            out.push(std::array::from_fn(|x| 0.5 * (2.0 * b[x] + (c[x] - a[x]) * t + (2.0 * a[x] - 5.0 * b[x] + 4.0 * c[x] - d[x]) * t * t + (3.0 * b[x] - a[x] - 3.0 * c[x] + d[x]) * t * t * t)));
        }
    }
    out.push(p[p.len() - 1]);
    out
}

/// The shoe on one foot. `colour`: of the upper, if not the usual one.
/// `bow`: whether anybody sees it; long trousers cover it.
pub fn make(s: &Shoe, foot: &Foot, colour: Option<V>, bow: bool) -> (Vec<Part>, Mesh) {
    let k = foot.k;
    let mirrored = dot(cross(foot.along, foot.out), [0.0, 0.0, 1.0]) < 0.0;
    let [outer, inner] = foot.outline(0.0045 * k, s.toe);
    let foothold: Vec<V> = (0..RING).map(|i| { let (_, side) = around(i); let p = if side == 0 { outer[i] } else { inner[RING - i] }; [p[0], p[1], 0.0] }).collect();
    let rim: Vec<V> = (0..RING).map(|i| { let (f, side) = around(i); let p = open(side, f); let shift = 0.0022 * smooth(0.40, 0.60, f); [p[0] * k, (p[1] * if side == 0 { 1.0 } else { -1.0 } + shift) * k, (p[2] + s.collar * smooth(0.5, 0.3, f)) * k] }).collect();
    let pad: Vec<f32> = (0..RING).map(|i| { let f = around(i).0; k * (0.0024 + (s.pad - 0.0024) * smooth(0.455, 0.40, f)) }).collect();
    let top: Vec<V> = (0..RING).map(|i| on(rim[i], outward(&rim, i), 0.5 * pad[i])).collect();
    // from the sole up to the opening, one column for each place around
    let mut p: Vec<Vec<V>> = (0..=UP)
        .map(|j| {
            (0..RING)
                .map(|i| {
                    let f = around(i).0;
                    let e = line(f, &[(0.0, 2.2), (0.30, 2.1), (0.45, 1.5), (0.65, 1.45), (0.85, s.full), (1.0, s.full)]);
                    let (sn, cs) = (0.5 * PI * j as f32 / UP as f32).sin_cos();
                    let (x, z) = (1.0 - cs.max(0.0).powf(2.0 / e), sn.powf(2.0 / e));
                    let (a, b) = (foothold[i], top[i]);
                    let heel = 0.0035 * k * (PI * z).sin() * smooth(0.36, 0.12, f);
                    let q = [a[0] + (b[0] - a[0]) * x, a[1] + (b[1] - a[1]) * x, -0.004 * k + (b[2] + 0.004 * k) * z];
                    on(q, outward(&foothold, i), heel)
                })
                .collect()
        })
        .collect();
    // leather lies on the foot, over the toes it has room
    for round in 0..3 {
        for row in p.iter_mut().take(UP).skip(1) {
            for (i, q) in row.iter_mut().enumerate() {
                let f = around(i).0;
                let w = foot.to(*q);
                if let Some(h) = foot.skin.near(w, 0.04) {
                    let most = k * (0.0050 + 0.030 * smooth(0.66, 0.86, f) + 0.006 * smooth(0.40, 0.25, f));
                    let to = h.d.clamp(0.0036 * k, most);
                    let d = mul(h.n, to - h.d);
                    // beside the sole it stands straight up
                    *q = on(*q, [dot(d, foot.along), dot(d, foot.out), d[2]], smooth(0.010 * k, 0.026 * k, q[2]) * if round == 2 { 0.5 } else { 1.0 });
                }
            }
        }
        for _ in 0..if round == 2 { 5 } else { 14 } {
            let old = p.clone();
            for j in 1..UP {
                for i in 0..RING {
                    let near = add(add(old[j - 1][i], old[j + 1][i]), add(old[j][(i + 1) % RING], old[j][(i + RING - 1) % RING]));
                    p[j][i] = mix(old[j][i], mul(near, 0.25), 0.5);
                }
            }
        }
    }
    // pieces sewn on top: around the eyelets, over the toes, behind the heel
    let mut arc = vec![vec![0.0f32; RING]; UP + 1];
    for j in (0..UP).rev() {
        for i in 0..RING {
            arc[j][i] = arc[j + 1][i] + len(sub(p[j][i], p[j + 1][i]));
        }
    }
    let flat = rows(foot, &p, !mirrored);
    let nrm = |j: usize, i: usize| { let n = flat.n[j * (RING + 1) + i]; [dot(n, foot.along), dot(n, foot.out), n[2]] };
    let mut skin = p.clone();
    for j in 0..=UP {
        for i in 0..RING {
            let (f, q) = (around(i).0, p[j][i]);
            let step = 0.0016 * k;
            let eyes = smooth(0.0150 * k + step, 0.0150 * k, arc[j][i] / line(f, &[(0.0, 1.0), (0.86, 1.0), (1.0, 0.72)])) * smooth(0.392, 0.408, f);
            let toe = smooth(line(f, &[(0.60, 0.0), (0.70, 0.013), (0.86, 0.019), (1.0, 0.0225)]) * k, line(f, &[(0.60, 0.0), (0.70, 0.013), (0.86, 0.019), (1.0, 0.0225)]) * k - step, q[2]) * smooth(0.60, 0.64, f);
            let heel = smooth(0.050 * k + step, 0.050 * k, q[2] / (1.0 - (f / 0.30).powi(2)).max(0.02)) * smooth(0.30, 0.27, f);
            let tab = smooth(0.054 * k, 0.054 * k + step, q[2]) * smooth(0.074, 0.062, f);
            let lift = 0.0011 * eyes.max(toe).max(heel).max(tab) * k;
            // it creases where the toes bend
            let bend = (-((q[0] / (LONG * k) - 0.715) / 0.045).powi(2)).exp() * smooth(0.012, 0.030, q[2] / k);
            let crease = 0.00045 * k * bend * (TAU * (q[0] / k / 0.0085 + 0.35 * (q[1] / k * 55.0).sin())).sin() * (1.0 - toe);
            skin[j][i] = on(q, nrm(j, i), lift + crease);
        }
    }
    // over the edge of the opening and down inside
    for t in 1..=4 {
        let (sn, cs) = (PI * 0.62 * t as f32 / 4.0).sin_cos();
        skin.push((0..RING).map(|i| { let w = outward(&rim, i); on(on(rim[i], w, 0.5 * pad[i] * cs), [0.0, 0.0, 1.0], 0.46 * pad[i] * sn) }).collect());
    }
    let mut lining: Vec<Vec<V>> = vec![skin[skin.len() - 1].clone()];
    for t in 1..=12 {
        let (sn, cs) = (PI * (0.62 + 0.38 * (t.min(4)) as f32 / 4.0)).sin_cos();
        let down = (t as f32 - 4.0).max(0.0) / 8.0;
        lining.push((0..RING).map(|i| { let f = around(i).0; let w = outward(&rim, i); on(on(rim[i], w, 0.5 * pad[i] * cs - 0.0015 * k * down), [0.0, 0.0, 1.0], 0.46 * pad[i] * sn - down * k * if f < 0.44 { 0.026 } else { 0.006 }) }).collect());
    }
    let upper = rows(foot, &skin, !mirrored);
    let lined = rows(foot, &lining, !mirrored);

    // the tongue: a flat cushion under the laces that stands up before the ankle
    let mid = |f: f32| { let (a, b) = (open(0, f), open(1, f)); [0.5 * (a[0] + b[0]) * k, (0.5 * (a[1] - b[1]) + 0.0022) * k, 0.5 * (a[2] + b[2]) * k] };
    // under long trousers it would push through the cloth
    let tall = if bow { 0.034 } else { 0.020 };
    let mut tongue = vec![];
    const LONGWAYS: usize = 46;
    const ACROSS: usize = 36;
    const STANDS: usize = 30;
    const WALL: usize = 3;
    for t in 0..=LONGWAYS {
        // the rows gather at the round end
        let y = (0.5 * PI * t.saturating_sub(STANDS) as f32 / (LONGWAYS - STANDS) as f32).sin();
        let (c, half) = if t <= STANDS {
            let x = t as f32 / STANDS as f32;
            (mid(1.0 - (1.0 - 0.475) * x), line(x, &[(0.0, 0.010), (0.17, 0.019), (0.64, 0.023), (1.0, 0.0255)]) * k)
        } else {
            let from = mid(0.475);
            // leans back with the leg
            let end = ((y - 0.45) / 0.55).max(0.0);
            ([from[0] - k * (0.013 * y + 0.004 * y * y), from[1], from[2] + k * tall * y], 0.0255 * k * (1.0 - end.powf(2.6)).max(0.0).powf(1.0 / 2.6))
        };
        let round = (1.0 - y.powi(6)).max(0.0).sqrt();
        let before = smooth(0.0, 0.5, y);
        // padded where it stands
        let fat = 0.0026 + 0.0012 * smooth(0.1, 0.5, y);
        tongue.push((0..ACROSS).map(|q| {
            let (sn, cs) = (TAU * q as f32 / ACROSS as f32).sin_cos();
            let w = cs.signum() * cs.abs().powf(0.75);
            // arched over the instep, and round the front of the leg
            let (arch, thick) = (0.0095 * w * w * k, fat * k * round * sn);
            [c[0] - before * (arch * 1.3 - thick), c[1] + half * w, c[2] + 0.0015 * k + (1.0 - before) * (thick - arch * 0.85)]
        }).collect::<Vec<V>>());
    }
    // where it stands, all of a row keeps off the leg together: it keeps its shape
    let mut ahead: Vec<f32> = tongue
        .iter()
        .enumerate()
        .map(|(t, row)| {
            let mut most = 0.0f32;
            for p in row.iter().filter(|p| t > STANDS && (p[1] - mid(0.475)[1]).abs() < 0.014 * k) {
                let mut x = *p;
                for _ in 0..4 {
                    let Some(h) = foot.skin.near(foot.to(x), 0.03) else { break };
                    x[0] += (0.0042 * k - h.d).max(0.0) / dot(h.n, foot.along).max(0.5);
                }
                most = most.max(x[0] - p[0]);
            }
            most
        })
        .collect();
    for _ in 0..6 {
        let old = ahead.clone();
        (1..old.len()).for_each(|t| ahead[t] = old[t].max(0.5 * (old[t - 1] + old[(t + 1).min(old.len() - 1)])));
    }
    tongue.iter_mut().zip(&ahead).for_each(|(row, d)| row.iter_mut().for_each(|p| p[0] += d));
    for (t, row) in tongue.iter_mut().enumerate().take(STANDS + 1) {
        let n = row.len();
        for (q, p) in row.iter_mut().enumerate() {
            let front = (TAU * q as f32 / n as f32).sin();
            let least = k * (0.0030 + 0.0020 * front * smooth(STANDS as f32, STANDS as f32 - 6.0, t as f32));
            if let Some(h) = foot.skin.near(foot.to(*p), 0.03).filter(|h| h.d < least) {
                let d = mul(h.n, least - h.d);
                *p = add(*p, [dot(d, foot.along), dot(d, foot.out), d[2]]);
            }
        }
    }
    for _ in 0..3 {
        let old = tongue.clone();
        for t in 1..tongue.len() - 1 {
            for q in 0..ACROSS {
                tongue[t][q] = mix(old[t][q], mul(add(old[t - 1][q], old[t + 1][q]), 0.5), 0.5);
            }
        }
    }
    // What a trouser leg lies on is a shoe without gaps: closed over the opening, the tongue as deep as the way to the leg. A hem
    // slips behind a thin tongue, and in front of it the cloth tears open.
    let block = {
        // from the top of the padded edge
        let mut shut = skin[..=UP + 3].to_vec();
        let last = &skin[UP + 3];
        for t in [0.5, 1.0] {
            shut.push((0..RING).map(|i| mix(last[i], mul(add(last[i], last[(RING - i) % RING]), 0.5), t)).collect());
        }
        let deep = |(t, row): (usize, &Vec<V>)| -> Vec<V> {
            let y = (0.5 * PI * t.saturating_sub(STANDS) as f32 / (LONGWAYS - STANDS) as f32).sin();
            let to = unit([smooth(0.0, 0.5, y), 0.0, 1.0 - smooth(0.0, 0.5, y)]);
            let back = |q: usize| {
                let side = if q < ACROSS * 3 / 4 { ACROSS / 2 } else { 0 };
                let far = (q.abs_diff(if side == 0 { ACROSS } else { side }) as f32 / WALL as f32).min(1.0);
                on(row[side], to, -0.03 * k * far)
            };
            (0..ACROSS).map(|q| if q <= ACROSS / 2 { row[q] } else { back(q) }).collect()
        };
        let stands = rows(foot, &tongue.iter().enumerate().map(deep).collect::<Vec<_>>(), !mirrored);
        let mut b = rows(foot, &shut, !mirrored);
        let n = b.v.len() as u32;
        let wall = |i: &usize| { let q = i / 2 % ACROSS; !(ACROSS / 2 + WALL..ACROSS - WALL).contains(&q) };
        b.f.extend(stands.f.iter().enumerate().filter(|(i, _)| wall(i)).map(|(_, t)| t.map(|i| i + n)));
        b.v.extend(stands.v);
        let flat = |t: &[u32; 3]| { let [a, b, c] = t.map(|i| b.v[i as usize]); len(cross(sub(b, a), sub(c, a))) < 1e-10 };
        let f = b.f.iter().filter(|t| !flat(t)).copied().collect();
        Mesh { v: b.v, f, ..Mesh::default() }
    };
    let tongue = rows(foot, &tongue, !mirrored);

    // laces
    let below = {
        let (mut v, mut f) = (upper.v.clone(), upper.f.clone());
        // only its upper side: a lace is never led under it
        f.extend(tongue.f.iter().enumerate().filter(|(i, _)| i / 2 % ACROSS < ACROSS / 2).map(|(_, t)| t.map(|i| i + v.len() as u32)));
        v.extend(&tongue.v);
        Surface::new(v, f, 0.008)
    };
    let ease = |p: V, least: f32| -> (V, V) {
        let w = foot.to(p);
        match below.near(w, 0.02) {
            Some(h) => {
                let n = [dot(h.n, foot.along), dot(h.n, foot.out), h.n[2]];
                (if h.d < least { on(p, n, least - h.d) } else { p }, n)
            }
            None => (p, [0.0, 0.0, 1.0]),
        }
    };
    const EYES: usize = 6;
    // as far apart as they are along the edge
    let at_eye = |e: usize| line(0.099 + (0.177 - 0.099) * e as f32 / (EYES - 1) as f32, &(0..=40).map(|i| 0.44 + 0.54 * i as f32 / 40.0).map(|f| (open(0, f)[0], f)).collect::<Vec<_>>());
    let hole = |side: usize, e: usize| -> V {
        let f = at_eye(e);
        let i = (f * HALF as f32).round() as usize;
        let i = if side == 0 { i } else { RING - i };
        let j = (0..=UP).rev().find(|j| arc[*j][i] > 0.0068 * k).unwrap_or(0);
        on(p[j][i], nrm(j, i), 0.0012 * k)
    };
    let mut lace = Mesh::default();
    let mut thread = |a: V, b: V, high: f32| {
        let n = 26;
        let mut q: Vec<V> = (0..=n).map(|i| mix(a, b, i as f32 / n as f32)).collect();
        for _ in 0..3 {
            for (i, x) in q.iter_mut().enumerate() {
                let t = i as f32 / n as f32;
                *x = ease(*x, k * (0.0004 + (0.0010 + high * (PI * t).sin()) * smooth(0.0, 0.10, t) * smooth(1.0, 0.90, t))).0;
            }
            let old = q.clone();
            (1..n).for_each(|i| q[i] = mix(old[i], mul(add(old[i - 1], old[i + 1]), 0.5), 0.6));
        }
        let up: Vec<V> = q.iter().map(|x| ease(*x, 0.0).1).collect();
        (q[0], q[n]) = (on(q[0], up[0], -0.0024 * k), on(q[n], up[n], -0.0024 * k));
        ribbon(&mut lace, foot, &q, &up, 0.0056 * k, 0.0016 * k);
    };
    thread(hole(0, EYES - 1), hole(1, EYES - 1), 0.0);
    for e in (0..EYES - 1).rev() {
        thread(hole(0, e + 1), hole(1, e), 0.0002);
        thread(hole(1, e + 1), hole(0, e), 0.0016);
    }
    // the bow: a knot, two loops that fall to the sides, two ends
    let knot = { let m = mul(add(hole(0, 0), hole(1, 0)), 0.5); let (q, n) = ease([m[0] - 0.002 * k, m[1], m[2] + 0.01 * k], 0.0); let h = below.near(foot.to(q), 0.03).map_or(0.0, |h| h.d); on(q, n, 0.0035 * k - h) };
    let mut fall = |list: &[V], wide: f32| {
        let mut q = through(&list.iter().map(|d| add(knot, mul(*d, k))).collect::<Vec<_>>(), 9);
        q.iter_mut().for_each(|x| *x = ease(*x, 0.0016 * k).0);
        let n = q.len();
        for _ in 0..3 {
            let old = q.clone();
            (1..n - 1).for_each(|i| q[i] = mix(old[i], mul(add(old[i - 1], old[i + 1]), 0.5), 0.5));
        }
        let up: Vec<V> = q.iter().map(|x| ease(*x, 0.0).1).collect();
        ribbon(&mut lace, foot, &q, &up, wide * k, 0.0018 * k);
    };
    for s in if bow { &[1.0f32, -1.0][..] } else { &[] } {
        let (s, t) = (*s, if *s > 0.0 { 1.0 } else { 0.92 });
        fall(&[[0.0, 0.0, 0.001], [0.004, 0.010 * s, 0.007], [0.010, 0.026 * s, 0.004 * t], [0.014, 0.039 * s, -0.008], [0.009, 0.045 * s * t, -0.019], [0.001, 0.038 * s, -0.014], [-0.002, 0.020 * s, 0.000], [0.0, 0.004 * s, 0.002]], 0.0058);
        fall(&[[0.0, 0.0, 0.0005], [0.010, 0.006 * s, 0.003], [0.023, 0.016 * s * t, -0.004], [0.036, 0.027 * s, -0.014], [0.046 * t, 0.037 * s, -0.026]], 0.0054);
    }
    fall(&[[-0.0035, -0.0040, 0.0012], [-0.002, 0.0, 0.0040], [0.003, 0.0035, 0.0036], [0.0055, 0.0045, 0.0006]], 0.0085);
    lace.n = normals(&lace.v, &lace.f);
    if !mirrored {
        turn_over(&mut lace);
    }

    // the sole: its wall from the top edge on the shoe down to the ground, then across
    let [outer, inner] = foot.outline((0.0045 + s.edge) * k, s.toe);
    let ring: Vec<V> = (0..RING).map(|i| { let p = if i <= HALF { outer[i] } else { inner[RING - i] }; [p[0], p[1], 0.0] }).collect();
    let l = LONG * k;
    let e = s.edge.min(0.004);
    let wall = [(-0.0070, -0.0010, 0.0), (-e * 0.5 - 0.0008, 0.0, 0.0), (-0.0004, -0.0006, 0.0), (0.0, -0.0020, 0.0), (0.0005, 0.0, 0.30), (0.0007, 0.0, 0.46), (0.0001, 0.0, 0.50), (0.0007, 0.0, 0.54), (0.0010, 0.0, 0.75), (0.0004, 0.0, 0.90), (-0.0010, 0.0, 0.975), (-0.0035, 0.0, 1.0), (-0.0080, 0.0, 1.0)];
    let mut sole: Vec<Vec<V>> = wall
        .iter()
        .map(|(d, z, t)| {
            (0..RING)
                .map(|i| {
                    let q = ring[i];
                    let f = around(i).0;
                    let high = s.wall * k * (1.0 + 0.55 * smooth(0.72, 0.95, f) + 0.25 * smooth(0.25, 0.0, f));
                    let low = k * (-s.sole + s.spring * smooth(0.70 * l, 1.08 * l, q[0]).powf(1.3) + 0.002 * smooth(0.06 * l, -0.03 * l, q[0]));
                    let z = high + z * k + (low - high - z * k) * t;
                    on([q[0], q[1], z], outward(&ring, i), d * k)
                })
                .collect()
        })
        .collect();
    // the ground side closes towards the middle line
    let last = sole[sole.len() - 1].clone();
    for t in [0.35f32, 0.7, 1.0] {
        sole.push((0..RING).map(|i| { let m = mul(add(last[i], last[(RING - i) % RING]), 0.5); mix(last[i], m, t) }).collect());
    }
    let sole = rows(foot, &sole, mirrored);

    let c = s.colours;
    let mut out = vec![
        Part { name: "Upper", mesh: upper, colour: colour.unwrap_or(c[0]), rough: s.rough, weave: s.weave },
        Part { name: "Lining", mesh: lined, colour: c[3], rough: 0.9, weave: "jersey" },
        Part { name: "Tongue", mesh: tongue, colour: colour.unwrap_or(c[0]), rough: s.rough + 0.05, weave: s.weave },
        Part { name: "Laces", mesh: lace, colour: c[2], rough: 0.85, weave: "twill" },
        Part { name: "Sole", mesh: sole, colour: c[1], rough: 0.55, weave: "rubber" },
    ];
    let mut block = block;
    for m in out.iter_mut().map(|p| &mut p.mesh).chain([&mut block]) {
        m.bind = m.v.iter().map(|v| { let t = smooth(0.60, 0.76, dot(sub(*v, foot.o), foot.along) / l); [(foot.joints[0], 1.0 - t), (foot.joints[1], t), (0, 0.0), (0, 0.0)] }).collect();
    }
    (out, block)
}

fn turn_over(g: &mut Mesh) {
    g.f.iter_mut().for_each(|t| t.swap(1, 2));
    g.n = normals(&g.v, &g.f);
}

impl Foot {
    /// Whether the shoe hides this place of the foot.
    pub fn hides(&self, s: &Shoe, p: V) -> bool {
        let q = sub(p, self.o);
        let (a, b, z) = (dot(q, self.along) / self.k, dot(q, self.out) / self.k, q[2] / self.k);
        if a > 0.10 || z < 0.035 {
            return z < 0.10 && (-0.02..0.32).contains(&a) && b.abs() < 0.09;
        }
        // under the edge of the collar
        let side = usize::from(b < 0.0);
        let edge = line(a, &OPEN[side][..8].iter().map(|p| (p[1], p[3])).collect::<Vec<_>>());
        (-0.02..0.32).contains(&a) && b.abs() < 0.09 && z < edge + s.collar - 0.014
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_opening_is_one_smooth_ring() {
        for side in 0..2 {
            for w in (0..200).map(|i| i as f32 / 200.0) {
                let (a, b) = (open(side, w), open(side, w + 0.005));
                assert!(len(sub(a, b)) < 0.0035, "a jump of {} at {w}", len(sub(a, b)));
            }
            assert!((open(side, 0.0)[1]).abs() < 1e-6 && (open(side, 1.0)[1]).abs() < 1e-6);
        }
    }

    /// Between the tongue and the leg there is a gap. What trousers lie on has none: a place in there is inside of it, or it pushes
    /// up or to the side.
    #[test]
    fn a_hem_cannot_slip_behind_the_tongue() {
        let Some((m, a, b)) = crate::person::someone("Karl", "body=man height=1.84") else { return };
        let s = a.shoes.expect("shoes").0;
        for side in ["left", "right"] {
            let foot = Foot::new(&m, &b.v0, &b.f, side);
            let (parts, block) = make(s, &foot, None, false);
            assert_eq!(block.bind.len(), block.v.len());
            let tongue = &parts.iter().find(|p| p.name == "Tongue").unwrap().mesh.v;
            let floor = Surface::new(block.v, block.f, 0.01);
            let top = tongue.iter().map(|v| v[2]).fold(0.0, f32::max);
            let stands = tongue.iter().filter(|v| v[2] > top - 0.016);
            for (v, deep) in stands.flat_map(|v| [(v, 0.004f32), (v, 0.010), (v, 0.016)]) {
                let h = floor.near(on(*v, foot.along, -deep), 0.05).expect("a way out");
                let back = -dot(h.n, foot.along);
                assert!(h.d < 0.001 || back < h.n[2].max(0.5), "{side}: {:.1} mm behind the tongue it goes {back:.2} back", deep * 1e3);
            }
        }
    }
}

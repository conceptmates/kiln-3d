//! A fern: fronds twice divided, every leaflet a small folded leaf of its own. No pictures.

use super::*;
use crate::build::B;

pub(crate) const S_FERN: &[Slot] = &[Slot::new("frond", [1.0, 1.0, 1.0], 0.55)
    .vcol()
    .dull(0.3)
    .thin(0.55)];

pub(crate) const P_FERN: &[ParamSpec] = &[
    len("h", 0.6, 0.05, 3.0, "height"),
    int("fronds", 9, 1, 40, "fronds"),
    num("wide", 1.0, 0.3, 2.0, "breadth of the fronds"),
    num("bend", 1.0, 0.0, 2.0, "how far they bow outwards"),
    num("autumn", 0.0, 0.0, 1.0, "part that is yellow or brown"),
    DETAIL,
    SEED,
];

const GREEN: P3 = [0.105, 0.190, 0.018];
const STEM: P3 = [0.16, 0.13, 0.045];
const SCALE: P3 = [0.12, 0.055, 0.022];
const DEAD: P3 = [0.20, 0.105, 0.030];

/// What happened to a side part of a frond.
#[derive(Clone, Copy, PartialEq)]
enum Hurt {
    Gone,
    Broken,
    Brown,
}

/// Straight lines between points `(x, y)`.
fn curve(x: f64, k: &[[f64; 2]]) -> f64 {
    let i = k.iter().position(|p| p[0] >= x).unwrap_or(k.len() - 1);
    if i == 0 {
        return k[0][1];
    }
    let (a, b) = (k[i - 1], k[i]);
    mix(a[1], b[1], ((x - a[0]) / (b[0] - a[0])).clamp(0.0, 1.0))
}

/// Where a frond runs: place, along, to the left, up.
struct Rib(Vec<[P3; 4]>);

impl Rib {
    fn at(&self, t: f64) -> [P3; 4] {
        let f = t.clamp(0.0, 1.0) * (self.0.len() - 1) as f64;
        let i = (f as usize).min(self.0.len() - 2);
        let k = f - i as f64;
        let mut o: [P3; 4] = std::array::from_fn(|j| mix3(self.0[i][j], self.0[i + 1][j], k));
        for v in &mut o[1..] {
            *v = unit(*v);
        }
        o
    }
}

/// `n` corners round `c`, for a stem.
fn ring(
    m: &mut Plant,
    c: P3,
    [x, y]: [P3; 2],
    r: f64,
    n: usize,
    give: f64,
    col: P3,
) -> Vec<Corner> {
    (0..n)
        .map(|j| {
            let a = TAU * j as f64 / n as f64;
            let p = add(c, add(mul(x, r * a.cos()), mul(y, r * a.sin())));
            (m.vert(p, give), [0.0; 2], col)
        })
        .collect()
}

fn skin(m: &mut Plant, rings: &[Vec<Corner>]) {
    for w in rings.windows(2) {
        let n = w[0].len();
        for j in 0..n {
            let k = (j + 1) % n;
            face(&mut m.m, &[w[0][j], w[0][k], w[1][k], w[1][j]], 0);
        }
    }
}

struct Frond {
    long: f64,
    az: f64,
    rise: f64,
    droop: f64,
    wide: f64,
    tone: P3,
}

impl Frond {
    fn rib(&self, seed: u64) -> Rib {
        const N: usize = 60;
        let away = [self.az.cos(), self.az.sin(), 0.0];
        let mut p = mul(away, self.long * 0.016);
        let mut o = vec![];
        for i in 0..=N {
            let s = i as f64 / N as f64;
            let up = self.rise - self.droop * s.powf(1.7);
            let h = self.az + 0.3 * noise([s * 3.0, 0.5, 0.5], seed);
            let d = [up.cos() * h.cos(), up.cos() * h.sin(), up.sin()];
            let side = unit(cross([0.0, 0.0, 1.0], d));
            let up = cross(d, side);
            let r = 0.6 * noise([s * 2.2, 3.5, 0.5], seed);
            let left = add(mul(side, r.cos()), mul(up, r.sin()));
            o.push([p, d, left, cross(d, left)]);
            p = add(p, mul(d, self.long / N as f64));
        }
        Rib(o)
    }

    fn put(&self, m: &mut Plant, seed: u64, i: usize, lod: usize) {
        let mut g = Rng::new(seed ^ 0xfe12 ^ ((i as u64) << 20));
        let rib = self.rib(seed ^ i as u64);
        m.on = Piece {
            pivot: rib.0[0][0],
            level: 1,
            phase: phase(seed, 1, i),
            limb: phase(seed, 1, i),
            ..Default::default()
        };
        // the stem, with brown scales at its foot
        let thick = |s: f64| {
            self.long
                * curve(
                    s,
                    &[[0.0, 0.0044], [0.1, 0.0034], [0.3, 0.0023], [1.0, 0.0004]],
                )
        };
        let green = mix3(mul(STEM, 0.6), self.tone, 0.5);
        let parts = [30, 6, 4][lod];
        let rings: Vec<_> = (0..=parts)
            .map(|k| {
                let s = k as f64 / parts as f64;
                let [p, _, x, y] = rib.at(s);
                let c = mix3(SCALE, green, (s / 0.3).min(1.0));
                ring(m, p, [x, y], thick(s), [7, 3, 3][lod], s * s, c)
            })
            .collect();
        skin(m, &rings);
        for _ in 0..[46, 0, 0][lod] {
            let q: [f64; 4] = std::array::from_fn(|_| g.u());
            let [p, d, x, y] = rib.at(0.17 * q[0].powf(1.4));
            let a = q[1] * TAU;
            let o = add(mul(x, a.cos()), mul(y, a.sin()));
            let b = mul(cross(d, o), self.long * 0.0012);
            let e = add(p, mul(o, self.long * 0.0036));
            let tip = add(
                e,
                mul(
                    add(mul(o, 0.7), mul(d, 0.8)),
                    self.long * mix(0.006, 0.014, q[2]),
                ),
            );
            let c = mul(SCALE, 0.8 + q[3]);
            let f = [sub(e, b), add(e, b), tip].map(|p| (m.vert(p, 0.0), [0.0; 2], c));
            face(&mut m.m, &f, 0);
        }
        let pairs = [31, 24, 11][lod];
        // no frond is whole: a few side parts are gone, broken off or brown, and some tips are dead
        let mut b = Rng::new(seed ^ 0xbad ^ ((i as u64) << 20));
        let hurt: [(f64, f64, Hurt); 4] = std::array::from_fn(|_| {
            let kind = [Hurt::Gone, Hurt::Broken, Hurt::Brown][(b.u() * 3.0) as usize % 3];
            (
                mix(0.1, 0.65, b.u()),
                if b.u() < 0.5 { -1.0 } else { 1.0 },
                kind,
            )
        });
        let dead = b.u() < 0.35;
        for k in 0..pairs {
            let t = k as f64 / (pairs - 1) as f64;
            let a = 0.20 + 0.795 * (1.0 - (1.0 - t).powf(1.18));
            let size = curve(
                a,
                &[
                    [0.20, 0.42],
                    [0.32, 0.72],
                    [0.55, 1.0],
                    [0.75, 0.80],
                    [0.9, 0.40],
                    [1.0, 0.05],
                ],
            );
            for side in [-1.0, 1.0] {
                let near =
                    |h: &&(f64, f64, Hurt)| h.1 == side && (h.0 - t).abs() < 0.5 / pairs as f64;
                let hit = hurt.iter().find(near).map(|h| h.2);
                let hit = if dead && a > 0.93 {
                    Some(Hurt::Brown)
                } else {
                    hit
                };
                if hit == Some(Hurt::Gone) {
                    continue;
                }
                m.on.level = 2;
                m.on.phase = phase(seed, 2, i * 1000 + 2 * k + usize::from(side > 0.0));
                self.pinna(m, &rib, [a, size, side], hit, &mut g, lod);
            }
        }
    }

    /// One side part with its leaflets: it turns towards the tip of the frond and hangs a little.
    fn pinna(
        &self,
        m: &mut Plant,
        rib: &Rib,
        [a, size, side]: [f64; 3],
        hit: Option<Hurt>,
        g: &mut Rng,
        lod: usize,
    ) {
        let q: [f64; 4] = std::array::from_fn(|_| g.u());
        let [mut p, d, x, n] = rib.at((a + 0.006 * side).min(1.0));
        let x = mul(x, side);
        m.on.pivot = p;
        let l = self.wide * size * (0.93 + 0.14 * q[0]);
        let count = [3.0 + 11.5 * size, 2.0 + 6.5 * size, 1.0][lod]
            .round()
            .max([3.0, 3.0, 1.0][lod]) as usize;
        let step = l / (count + 1) as f64;
        let tone = mul(self.tone, 0.86 + 0.28 * q[1]);
        let young = a * a * 0.5;
        let tone = [
            tone[0] * (1.0 + young),
            tone[1] * (1.0 + 0.55 * young),
            tone[2] * (1.0 + 0.3 * young),
        ];
        let tone = if hit == Some(Hurt::Brown) {
            mul(DEAD, 0.7 + 0.6 * q[1])
        } else {
            tone
        };
        let end = if hit == Some(Hurt::Broken) {
            count * 45 / 100
        } else {
            count
        };
        let roll = 0.6 * (q[2] - 0.5);
        let mut stem = vec![];
        for j in 0..=end {
            let u = j as f64 / (count + 1) as f64;
            let b = 0.20 + 0.55 * u.powf(1.5);
            let hang = (0.10 + 0.5 * u.powf(1.4)) * (0.3 + 1.7 * q[3].powf(1.5)) - 0.12;
            let along = add(
                mul(add(mul(x, b.cos()), mul(d, b.sin())), hang.cos()),
                mul(n, -hang.sin()),
            );
            let along = unit(along);
            let up = off(n, along);
            let across = cross(up, along);
            let (up, across) = (
                sub(mul(up, roll.cos()), mul(across, roll.sin())),
                add(mul(across, roll.cos()), mul(up, roll.sin())),
            );
            let give = (a * a + 0.12 * u).min(1.0);
            if j % (count / 4).max(1) == 0 && lod == 0 {
                let r = l * mix(0.0045, 0.0014, u);
                stem.push(ring(m, p, [across, up], r, 3, give, mix3(STEM, tone, 0.35)));
            }
            let len = 0.235
                * (l * self.wide).sqrt()
                * curve(
                    u,
                    &[
                        [0.0, 0.92],
                        [0.12, 1.0],
                        [0.5, 0.82],
                        [0.85, 0.40],
                        [1.0, 0.16],
                    ],
                );
            for z in [-1.0, 1.0] {
                let out = unit(add(mul(across, 0.95 * z), mul(along, 0.34)));
                let e = if z > 0.0 {
                    add(p, mul(along, 0.5 * step))
                } else {
                    p
                };
                let r: [f64; 3] = std::array::from_fn(|_| g.u());
                let len =
                    len * (0.92 + 0.16 * r[0]) * if hit == Some(Hurt::Brown) { 0.75 } else { 1.0 };
                let at = |out_: f64, along_: f64, up_: f64| {
                    add(
                        e,
                        add(
                            mul(out, out_ * len),
                            add(mul(along, along_), mul(up, up_ * len)),
                        ),
                    )
                };
                let light = 0.9 + 0.2 * r[1];
                let mut v = |p: P3, k: f64| (m.vert(p, give), [0.0; 2], mul(tone, k * light));
                if lod > 0 {
                    let w = [0.42, 0.42, 0.5][lod] * step;
                    let f = [
                        v(at(0.0, -w, 0.0), 0.88),
                        v(at(0.0, w, 0.0), 0.92),
                        v(at(1.0, 0.0, -0.12), 1.15),
                    ];
                    let f = if z > 0.0 { [f[1], f[0], f[2]] } else { f };
                    face(&mut m.m, &f, 0);
                    continue;
                }
                let w = (0.47 * step).min(0.30 * len);
                let foot = v(at(0.0, 0.0, 0.0), 0.72);
                let mid = v(at(0.55, 0.0, 0.02), 0.92);
                let tip = v(at(1.0, 0.0, -0.10 - 0.12 * r[2]), 1.18);
                let halves = [1.0, -1.0].map(|s| {
                    let a = v(at(0.22, w * s, -0.04), 1.05);
                    let b = v(at(0.74, 0.8 * w * s, -0.07), 1.12);
                    [[foot, a, mid], [a, b, mid], [b, tip, mid]]
                });
                for (h, s) in halves.iter().zip([1.0, -1.0]) {
                    for t in h {
                        let t = if s * z > 0.0 { [t[1], t[0], t[2]] } else { *t };
                        face(&mut m.m, &t, 0);
                    }
                }
            }
            p = add(p, mul(along, step));
        }
        skin(m, &stem);
    }
}

pub(crate) fn fern(p: &Params, b: &mut B) -> Result<(), String> {
    let (h, seed, lod) = (p.f("h"), p.i("seed") as u64, detail(p));
    let count = p.i("fronds") as usize;
    let mut m = Plant::default();
    let mut g = Rng::new(seed ^ 0xfe31);
    for i in 0..count {
        let q: [f64; 7] = std::array::from_fn(|_| g.u());
        // every third stands steeper, in the middle
        let inner = i % 3 == 1;
        let old = ss(0.0, 0.35, p.f("autumn") * 1.35 - q[5]);
        let green = mul(GREEN, 0.85 + 0.35 * q[4]);
        let dry = mix3([0.40, 0.29, 0.03], [0.20, 0.09, 0.025], q[6]);
        Frond {
            long: h * if inner { 1.10 } else { 1.30 } * (0.88 + 0.22 * q[0]),
            az: TAU * i as f64 / count as f64 + 0.5 * (q[1] - 0.5),
            rise: if inner { 1.43 } else { 1.24 },
            droop: p.f("bend") * (if inner { 0.84 } else { 1.26 } + 1.25 * q[2]),
            wide: h * p.f("wide") * 0.19 * (0.88 + 0.24 * q[3]),
            tone: mix3(green, dry, old),
        }
        .put(&mut m, seed, i, lod);
    }
    b.plant(m.m, m.sway);
    Ok(())
}

//! What a wood is made of near the ground: `trunk` (a bole with roots, bark as real shape, broken
//! branches), `litter` (fallen leaves or needles, twigs, crumbs) and `moss`. All from our own rules.
//!
//! Bark is a height over the skin of the trunk: plates between furrows, made by where a stretched
//! noise crosses zero. The foot spreads into lobes and roots run on from them into the ground.
//!
//! Base at the origin, Z up, metres. Colours are vertex colours.
use crate::bark::Kind;
use crate::build::B;
use crate::feather::{face, mix, mix3, ss, Corner, Rng, P3};
use crate::params::{choice, int, len, num, ParamSpec, Params};
use crate::plant::{
    add, any, cross, detail, dot, lobes, mul, noise, off, pictures, root, spread, sub, unit, Plant,
    DETAIL, SEED,
};
use crate::Slot;
use std::f64::consts::{PI, TAU};

pub(crate) const S_TRUNK: &[Slot] = &[
    // the colour is for a file on its own; in a scene the bark is a picture (see `bark`)
    Slot::new("bark", [0.49, 0.46, 0.38], 0.9).vcol().dull(0.2),
    Slot::new("wood", [1.0, 1.0, 1.0], 0.8).vcol().dull(0.4),
];
pub(crate) const S_LITTER: &[Slot] = &[
    Slot::new("leaf", [1.0, 1.0, 1.0], 0.75)
        .vcol()
        .dull(0.2)
        .thin(0.25),
    Slot::new("twig", [1.0, 1.0, 1.0], 0.9).vcol().dull(0.2),
];
pub(crate) const S_MOSS: &[Slot] = &[Slot::new("moss", [1.0, 1.0, 1.0], 0.9)
    .vcol()
    .dull(0.2)
    .thin(0.3)];

const KIND: ParamSpec = choice(
    "kind",
    "oak",
    &["oak", "birch", "fir"],
    "deep furrows, white with bars, or small plates",
);

pub(crate) const P_TRUNK: &[ParamSpec] = &[
    KIND,
    len("h", 6.0, 0.2, 60.0, "height"),
    len("r", 0.2, 0.01, 5.0, "radius at a tenth of the height"),
    num("taper", 0.35, 0.0, 0.95, "how much thinner the top is"),
    num("bend", 0.4, 0.0, 2.0, "how crooked"),
    num("flare", 1.0, 0.0, 2.0, "roots and spread foot; 0 = a log"),
    num("rough", 1.0, 0.0, 2.5, "depth of the bark"),
    int("stubs", 6, 0, 60, "broken branches"),
    num("moss", 0.3, 0.0, 1.0, "moss from the foot up"),
    DETAIL,
    SEED,
];
pub(crate) const P_LITTER: &[ParamSpec] = &[
    choice(
        "kind",
        "oak",
        &["oak", "birch", "fir"],
        "lobed leaves, small ovals, or needles",
    ),
    len("w", 0.5, 0.05, 4.0, "width of the patch"),
    int("leaves", 30, 0, 2000, "leaves (needles: ten for each)"),
    len(
        "size",
        0.11,
        0.005,
        0.6,
        "longest oak leaf; the others follow",
    ),
    int("twigs", 5, 0, 200, "twigs"),
    int("crumbs", 80, 0, 3000, "bits of old leaves and bark"),
    num(
        "autumn",
        0.35,
        0.0,
        1.0,
        "old and brown 0 to fresh and coloured 1",
    ),
    num("curl", 0.5, 0.0, 1.0, "flat and wet 0 to dry 1"),
    DETAIL,
    SEED,
];
pub(crate) const P_MOSS: &[ParamSpec] = &[
    len("w", 0.3, 0.02, 4.0, "width of the cushion"),
    len("h", 0.03, 0.002, 0.5, "how thick"),
    num("dry", 0.2, 0.0, 1.0, "green to yellow-brown"),
    len(
        "tips",
        0.0,
        0.0,
        0.05,
        "height of leafy shoots on it, for a look from very near (0.01); 0 = plain stems",
    ),
    DETAIL,
    SEED,
];

// The mean is that of fresh girgensohn's bogmoss, a moss of the forest floor (0.056 0.066 0.007 linear), and the light end
// that of the same moss after a week without water (0.112 0.120 0.039): fig. 4 of Salko and others 2023, Ecology and
// Evolution 13(6) e10197.
const MOSS: [P3; 2] = [[0.185, 0.205, 0.050], [0.340, 0.365, 0.145]];

/// The skin of a trunk, root or log.
struct Skin<'a> {
    bark: Kind,
    sides: usize,
    rough: f64,
    flare: f64,
    /// Direction, width and strength of each root's lobe.
    lobes: &'a [[f64; 3]],
    moss: f64,
    /// Relief is drawn into the shape, not only the colour.
    fine: bool,
    seed: u64,
    caps: [bool; 2],
}

impl Skin<'_> {
    /// Height 0 to 1 of the bark at `uv` of its picture, and what tints it at `q` round the trunk, `a` along it, radius `r`.
    fn bark(&self, q: f64, a: f64, r: f64, uv: [f64; 2]) -> (f64, P3) {
        // the picture's rows run down
        let h = self.bark.height(uv[0], -uv[1]);
        let tone = noise(
            [q.cos() * 1.4, q.sin() * 1.4, a / (r * 2.5).max(1e-6)],
            self.seed ^ 34,
        );
        let c = mul([1.0; 3], 0.955 + 0.045 * tone);
        if self.bark == Kind::Birch && self.flare > 0.0 {
            // white wood stands on a dark rough foot
            let foot = ss(7.0, 0.8, a / r.max(1e-6) + 2.2 * tone);
            return (h, mix3(c, [0.40, 0.37, 0.35], foot));
        }
        (h, c)
    }

    /// The colour that turns bark into `c` (sRGB).
    fn over(&self, c: P3) -> P3 {
        let m = self.bark.mean();
        [0, 1, 2].map(|k| {
            let l = f64::from(crate::build::srgb_to_linear(c[k] as f32));
            crate::bark::srgb((l / m[k]).min(1.0))
        })
    }

    /// Rings along `path` (place, radius, way from the ground).
    fn put(&self, m: &mut Plant, path: &[(P3, f64, f64)]) {
        let mut x = [1.0, 0.0, 0.0];
        let mut ring: Vec<Corner> = vec![];
        let n = path.len();
        let (round, per) = pictures(TAU * path[0].1);
        // the picture has slopes of its own, so the shape takes a part of the height
        let depth = 0.6 * self.bark.depth();
        for (i, (p, r, a)) in path.iter().enumerate() {
            let t = unit(sub(path[(i + 1).min(n - 1)].0, path[i.saturating_sub(1)].0));
            x = off(x, t);
            let y = cross(t, x);
            let mut now: Vec<Corner> = vec![];
            for j in 0..self.sides {
                let q = TAU * j as f64 / self.sides as f64;
                let uv = [round * j as f64 / self.sides as f64, *a * per];
                let (h, c) = self.bark(q, *a, *r, uv);
                let low = a.max(-0.1 * r) / r;
                let spread = spread(self.lobes, q, low);
                let round = 0.07 * noise([q.cos(), q.sin(), a / (r * 5.0)], self.seed ^ 41);
                // moss likes the foot, the shaded side and the furrows
                let d = add(mul(x, q.cos()), mul(y, q.sin()));
                let wet = 1.1 * (-low / 4.5).exp() + 0.30 * d[1] + 0.35 * d[2].max(0.0);
                let spot = 0.45 * noise([d[0] * 2.0, d[1] * 2.0, a / (r * 1.8)], self.seed ^ 42)
                    + 0.25 * noise([d[0] * 9.0, d[1] * 9.0, a / (r * 0.45)], self.seed ^ 43);
                let green = if self.moss > 0.0 {
                    ss(
                        0.45,
                        0.85,
                        self.moss * 1.2 * wet + spot * self.moss.sqrt() + 0.15 * (1.0 - h),
                    )
                } else {
                    0.0
                };
                let mut rr = r * (1.0 + round + self.flare * spread);
                if self.fine {
                    let h = mix(h, 0.85, 0.6 * green) + 0.25 * green;
                    rr += depth * (r / 0.2).powf(0.65) * self.rough * (h - 0.6);
                }
                let v = add(*p, mul(d, rr.max(r * 0.2)));
                let at = m.vert(v, 0.0);
                let tip = 0.5 + 0.5 * noise(mul(v, 160.0), self.seed ^ 44);
                let c = mix3(c, self.over(mix3(MOSS[0], MOSS[1], tip)), green);
                let k = 0.97 + 0.06 * noise(mul(v, 45.0), self.seed ^ 45);
                now.push((at, uv, c.map(|x| (x * k).clamp(0.0, 1.0))));
            }
            if i > 0 {
                stitch(m, &ring, &now, round, false, 0);
            }
            if (i == 0 && self.caps[0]) || (i + 1 == n && self.caps[1]) {
                self.cap(m, *p, &now, i == 0);
            }
            ring = now;
        }
    }

    /// Sawn end: rings of wood round the middle.
    fn cap(&self, m: &mut Plant, p: P3, rim: &[Corner], down: bool) {
        let at = |m: &Plant, i: usize| {
            let v = m.m.verts[i];
            [v.x, v.y, v.z]
        };
        let edge: Vec<P3> = rim.iter().map(|c| at(m, c.0)).collect();
        let rows = if self.fine { 9 } else { 2 };
        let mut last: Vec<Corner> = vec![];
        for k in 0..=rows {
            let t = 1.0 - k as f64 / (rows + 1) as f64;
            let year = if k == 0 {
                0.2
            } else {
                0.62 + 0.38 * (k % 2) as f64
            };
            let mut now = vec![];
            for (j, e) in edge.iter().enumerate() {
                let v = mix3(p, *e, t);
                let q = j as f64 / edge.len() as f64;
                let g = 0.85 + 0.3 * noise([q * 40.0, t * 14.0, 0.0], self.seed ^ 46);
                let c = mul([0.60, 0.47, 0.33], year * g);
                now.push((m.vert(v, 0.0), [q, t], c));
            }
            if k > 0 {
                stitch(m, &last, &now, 1.0, down, 1);
            }
            last = now;
        }
        let c = (m.vert(p, 0.0), [0.5, 0.0], [0.36, 0.26, 0.17]);
        for j in 0..last.len() {
            let (a, b) = (last[j], last[(j + 1) % last.len()]);
            face(&mut m.m, &if down { [b, a, c] } else { [a, b, c] }, 1);
        }
    }
}

/// Quads between two rings of the same number of points.
fn stitch(m: &mut Plant, a: &[Corner], b: &[Corner], round: f64, flip: bool, slot: u16) {
    for j in 0..a.len() {
        let k = (j + 1) % a.len();
        // the seam's far side ends the last picture
        let u = |mut c: Corner| {
            if k == 0 {
                c.1[0] = round;
            }
            c
        };
        let mut f = [a[j], u(a[k]), u(b[k]), b[j]];
        if flip {
            f.reverse();
        }
        face(&mut m.m, &f, slot);
    }
}

pub(crate) fn trunk(p: &Params, b: &mut B) -> Result<(), String> {
    let (h, r, seed, lod) = (p.f("h"), p.f("r"), p.i("seed") as u64, detail(p));
    let (flare, bend) = (p.f("flare"), p.f("bend"));
    let bark = Kind::of("trunk", p).unwrap_or(Kind::Oak);
    let mut g = Rng::new(seed ^ 0x7a11);
    let mut m = Plant::default();
    // the way up: a lean, then two slow swings, each its own way
    let ways: [[f64; 2]; 3] = std::array::from_fn(|_| [g.n(), g.n()]);
    let ph = [g.u() * TAU, g.u() * TAU];
    let at = |z: f64| -> P3 {
        let t = z.max(0.0) / h;
        let s = [
            t * 0.05,
            0.030 * ((t * 4.0 + ph[0]).sin() - ph[0].sin()),
            0.011 * ((t * 11.0 + ph[1]).sin() - ph[1].sin()),
        ];
        let k = |a: usize| (0..3).map(|i| ways[i][a] * s[i]).sum::<f64>() * h * bend * 1.6;
        [k(0), k(1), z]
    };
    let thick = |z: f64| {
        let t = (z / h).clamp(0.0, 1.0);
        r * (1.0 - p.f("taper") * (t - 0.1).max(-0.1))
            * (1.0 + 0.03 * noise([0.0, 0.0, z / (r * 7.0)], seed ^ 51))
    };
    // roots: as many lobes, each its own size, unevenly round
    let lobes = if flare > 0.0 { lobes(&mut g) } else { vec![] };
    let round = TAU * r;
    let (sides, step) = match lod {
        0 => (
            (round / 0.0095).clamp(24.0, 180.0) as usize,
            0.02 * (r / 0.2).sqrt(),
        ),
        1 => (
            (round / 0.045).clamp(10.0, 40.0) as usize,
            0.13 * (r / 0.2).sqrt(),
        ),
        _ => (8, 1.0 * (r / 0.2).sqrt()),
    };
    let skin = Skin {
        bark,
        sides,
        rough: p.f("rough"),
        flare,
        lobes: &lobes,
        moss: p.f("moss"),
        fine: lod == 0,
        seed,
        caps: [flare == 0.0, true],
    };
    let first = if flare > 0.0 { -0.35 * r } else { 0.0 };
    let rings = (((h - first) / step).ceil() as usize).clamp(3, 900);
    let path: Vec<_> = (0..=rings)
        .map(|i| {
            // closer at the foot, where the shape turns
            let t = i as f64 / rings as f64;
            let z = first + (h - first) * mix(t, t * t, if lod == 0 { 0.15 } else { 0.5 });
            (at(z), thick(z), z)
        })
        .collect();
    skin.put(&mut m, &path);
    let mut g = Rng::new(seed ^ 0x7007);
    for (i, l) in lobes.iter().enumerate() {
        let q: [f64; 4] = std::array::from_fn(|_| g.u());
        if lod == 2 {
            continue;
        }
        // a root goes on from its lobe, winds, and dives
        let n = if lod == 0 { 40 } else { 10 };
        let path = root(l, r, flare, [q[0], q[1], q[2]], n);
        Skin {
            sides: if lod == 0 { 28 } else { 8 },
            flare: 0.0,
            lobes: &[],
            seed: seed ^ (i as u64 + 1),
            caps: [false, false],
            ..skin
        }
        .put(&mut m, &path);
    }
    // what is left of the branches
    let mut g = Rng::new(seed ^ 0x57ab);
    for i in 0..p.i("stubs") as usize {
        let q: [f64; 8] = std::array::from_fn(|_| g.u());
        if lod == 2 {
            continue;
        }
        let z = h * mix(0.12, 0.97, (i as f64 + q[0]) / p.i("stubs") as f64);
        let a = i as f64 * 2.399_963 + q[1];
        let big = thick(z);
        // most are broken off short, some are long dead branches
        let long = q[2] > 0.62;
        let own = big
            * if long {
                mix(0.06, 0.11, q[3])
            } else {
                mix(0.10, 0.24, q[3])
            };
        let l = own
            * if long {
                mix(18.0, 42.0, q[4])
            } else {
                mix(2.0, 6.5, q[4])
            };
        let rise = mix(-0.15, 0.8, q[5]) * if bark == Kind::Fir { 0.3 } else { 1.0 };
        limb(
            &mut m,
            at(z),
            [a.cos(), a.sin(), rise],
            big * 0.75,
            l,
            own,
            long,
            &skin,
            seed ^ (i as u64 + 91),
        );
    }
    b.plant(m.m, m.sway);
    Ok(())
}

/// A broken branch from `o` along `d`: thick where it leaves (`inside` deep in the trunk), bent, torn at the end.
#[allow(clippy::too_many_arguments)]
fn limb(
    m: &mut Plant,
    o: P3,
    d: P3,
    inside: f64,
    l: f64,
    r: f64,
    long: bool,
    skin: &Skin,
    seed: u64,
) {
    let (round, per) = pictures(TAU * r);
    let mut g = Rng::new(seed);
    let n = if long { 14 } else { 7 };
    let sides = if skin.fine { 12 } else { 5 };
    let mut d = unit(d);
    let mut p = add(o, mul(d, inside));
    let step = (l + r * 1.5) / n as f64;
    let mut x = [0.0, 0.0, 1.0];
    let mut last: Vec<Corner> = vec![];
    let mut knee = vec![];
    for i in 0..=n {
        let t = i as f64 / n as f64;
        if i > 0 {
            p = add(p, mul(d, step));
            let k = if long { 0.30 } else { 0.10 };
            d = unit(add(d, add(mul(any(&mut g), k), [0.0, 0.0, 0.05])));
        }
        // a collar at the trunk, a slow taper, torn at the end
        let rr =
            r * (1.0 + 0.9 * (-t * l / r / 1.1).exp()) * mix(1.0, if long { 0.35 } else { 0.8 }, t);
        x = off(x, d);
        let y = cross(d, x);
        let mut now = vec![];
        for j in 0..sides {
            let q = TAU * j as f64 / sides as f64;
            let uv = [round * j as f64 / sides as f64, t * l * per];
            let (h, c) = skin.bark(q, t * l + 99.0, rr.max(0.012), uv);
            let e = add(mul(x, q.cos()), mul(y, q.sin()));
            let torn = if i == n { rr * 1.6 * g.u() } else { 0.0 };
            let v = add(p, add(mul(e, rr * (1.0 + 0.12 * (h - 0.6))), mul(d, torn)));
            now.push((m.vert(v, 0.0), uv, mul(c, 0.9)));
        }
        if i > 0 {
            stitch(m, &last, &now, round, false, 0);
        }
        if i == n {
            let c = (
                m.vert(sub(p, mul(d, rr * 0.4)), 0.0),
                [0.5, 0.0],
                [0.36, 0.26, 0.17],
            );
            for j in 0..sides {
                let pale = |mut c: Corner| {
                    c.2 = [0.55, 0.43, 0.30];
                    c
                };
                face(&mut m.m, &[pale(now[j]), pale(now[(j + 1) % sides]), c], 1);
            }
        }
        if long && i > 3 && g.u() < 0.3 {
            knee.push((
                p,
                unit(add(d, mul(any(&mut g), 1.1))),
                rr * 0.6,
                step * (n - i) as f64 * 0.6,
            ));
        }
        last = now;
    }
    if l > 0.25 && skin.fine {
        for (p, d, r, l) in knee {
            if l > r * 4.0 {
                twig(m, p, d, l, r, [0.70, 0.68, 0.66], 0, &mut g);
            }
        }
    }
}

/// A thin crooked stick, closed at both ends.
#[allow(clippy::too_many_arguments)]
fn twig(m: &mut Plant, o: P3, d: P3, l: f64, r: f64, c: P3, slot: u16, g: &mut Rng) {
    let (n, sides) = (6, 5);
    let (mut p, mut d, mut x) = (o, unit(d), [0.0, 0.0, 1.0]);
    let mut last: Vec<Corner> = vec![];
    for i in 0..=n {
        let t = i as f64 / n as f64;
        let rr = r * mix(1.0, 0.35, t) * if i == 0 || i == n { 0.5 } else { 1.0 };
        x = off(x, d);
        let y = cross(d, x);
        let k = 0.75 + 0.5 * g.u();
        let now: Vec<Corner> = (0..sides)
            .map(|j| {
                let q = TAU * j as f64 / sides as f64;
                let v = add(p, add(mul(x, q.cos() * rr), mul(y, q.sin() * rr)));
                (m.vert(v, 0.0), [j as f64 / sides as f64, t * l], mul(c, k))
            })
            .collect();
        if i > 0 {
            for j in 0..sides {
                let k = (j + 1) % sides;
                face(&mut m.m, &[last[j], last[k], now[k], now[j]], slot);
            }
        }
        p = add(p, mul(d, l / n as f64));
        let mut turn = mul(any(g), 0.32);
        turn[2] *= 0.4;
        d = unit(add(d, turn));
        last = now;
    }
}

/// One fallen leaf, lying with its lowest point at `z`: rolled along and across, its edge waving.
#[allow(clippy::too_many_arguments)]
fn fallen(
    m: &mut Plant,
    x: f64,
    y: f64,
    z: f64,
    l: f64,
    lobed: bool,
    curl: f64,
    c: P3,
    rows: usize,
    g: &mut Rng,
) {
    let q: [f64; 9] = std::array::from_fn(|_| g.u());
    let turn = q[0] * TAU;
    let lean = [q[1] * TAU, (0.08 + 0.55 * curl * q[2]).min(1.1)];
    let up = unit([lean[0].cos() * lean[1], lean[0].sin() * lean[1], 1.0]);
    let up = if q[3] < 0.35 { mul(up, -1.0) } else { up };
    let d = off([turn.cos(), turn.sin(), 0.0], up);
    let s = cross(up, d);
    let wide = l * if lobed {
        mix(0.24, 0.31, q[4])
    } else {
        mix(0.28, 0.36, q[4])
    };
    let along = curl * mix(-0.9, 1.6, q[5]);
    let across = curl * mix(0.2, 1.7, q[6]);
    let mut pts: Vec<(P3, [f64; 2], f64)> = vec![];
    for i in 0..=rows {
        let t = i as f64 / rows as f64;
        // the outline: widest past the middle; an oak's goes in and out
        let mut w = (PI * t.powf(0.85)).sin().max(0.0).powf(0.75);
        if lobed {
            w *= mix(0.72, 1.0, t) * (0.80 + 0.30 * (t * TAU * 3.6 - 0.6).cos());
        }
        for k in [-1.0, 0.0, 1.0] {
            let e = k * w * wide;
            let wave = if k == 0.0 {
                0.0
            } else {
                0.09 * l * curl * w.min(1.0) * (t * 17.0 + k * 2.0 + q[7] * 9.0).sin()
            };
            let high = across * e * e / wide.max(1e-9) + along * l * (t - 0.45).powi(2) + wave;
            pts.push((
                add(mul(d, (t - 0.5) * l), add(mul(s, e), mul(up, high))),
                [t, 0.5 + 0.5 * k],
                k,
            ));
        }
    }
    let low = pts.iter().map(|p| p.0[2]).fold(f64::MAX, f64::min);
    let v: Vec<Corner> = pts
        .iter()
        .map(|(p, uv, k)| {
            // paler along the rib, spots of rot
            let rot = noise(
                [p[0] * 90.0 + x * 37.0, p[1] * 90.0 + y * 37.0, q[8] * 50.0],
                5,
            );
            let c = mul(
                c,
                if *k == 0.0 { 1.15 } else { 0.95 } * (1.0 - 0.45 * ss(0.1, 0.6, rot)),
            );
            let p = add(*p, [x, y, z - low]);
            (m.vert(p, 0.0), *uv, c.map(|x| x.clamp(0.0, 1.0)))
        })
        .collect();
    for i in 0..rows {
        for k in 0..2 {
            let a = i * 3 + k;
            if i == 0 {
                face(&mut m.m, &[v[1], v[a + 3], v[a + 4]], 0);
            } else if i + 1 == rows {
                face(&mut m.m, &[v[a], v[rows * 3 + 1], v[a + 1]], 0);
            } else {
                face(&mut m.m, &[v[a], v[a + 3], v[a + 4], v[a + 1]], 0);
            }
        }
    }
    // the stalk
    if rows > 4 {
        let o = sub(add(pts[1].0, [x, y, z - low]), mul(d, l * 0.22));
        let o = [o[0], o[1], o[2].max(z)];
        let a = m.vert(o, 0.0);
        let e = m.vert(add(o, mul(s, l * 0.012)), 0.0);
        let k = mul(c, 0.6);
        // a corner of its own at the leaf: two surfaces that share only a point are not manifold
        let tip = m.vert(add(pts[1].0, [x, y, z - low]), 0.0);
        let stalk = [(a, v[1].1, k), (tip, v[1].1, v[1].2), (e, v[1].1, k)];
        face(&mut m.m, &stalk, 0);
    }
}

pub(crate) fn litter(p: &Params, b: &mut B) -> Result<(), String> {
    let (w, seed, lod) = (p.f("w"), p.i("seed") as u64, detail(p));
    let (autumn, curl, size) = (p.f("autumn"), p.f("curl"), p.f("size"));
    let kind = p.s("kind").to_string();
    let mut m = Plant::default();
    // thick in the middle, thin at the rim, and some blown past it: patches run into each other, and none has an outline
    let spot = |g: &mut Rng| {
        let (a, r) = (g.u() * TAU, g.u());
        let r = 0.5
            * w
            * if r < 0.82 {
                (r / 0.82).powf(0.62)
            } else {
                mix(0.9, 1.9, ((r - 0.82) / 0.18).powf(1.4))
            };
        [a.cos() * r, a.sin() * r, (1.0 - r / (0.5 * w)).max(0.0)]
    };
    let every = [1, 2, 6][lod];
    let grow = [1.0, 1.3, 2.2][lod];
    // fallen leaves as measured, darkest and lightest tenth of many (linear)
    let [dark, pale]: [P3; 2] = match kind.as_str() {
        "birch" => [[0.232, 0.122, 0.064], [0.381, 0.198, 0.084]],
        "fir" => [[0.316, 0.199, 0.129], [0.461, 0.271, 0.174]],
        _ => [[0.124, 0.073, 0.053], [0.309, 0.191, 0.102]],
    };
    let brown = |g: &mut Rng| {
        let q = [g.u(), g.u(), g.u()];
        // last year's have lost half of their light
        let old = mul(
            mix3(dark, pale, q[0]),
            if q[1] < 0.3 { mix(0.4, 0.8, q[2]) } else { 1.0 },
        );
        let fresh = if q[1] < 0.45 {
            mix3([0.40, 0.23, 0.030], [0.33, 0.12, 0.020], q[2])
        } else {
            mix3([0.33, 0.12, 0.020], [0.20, 0.045, 0.018], q[2])
        };
        let c = mix3(
            old,
            fresh,
            ss(0.45, 1.05, autumn * 1.3 - 0.45 + 0.6 * q[1]) * autumn.sqrt(),
        );
        c.map(crate::bark::srgb)
    };
    let mut g = Rng::new(seed ^ 0xc2b5);
    for i in 0..p.i("crumbs") as usize {
        let q: [f64; 4] = std::array::from_fn(|_| g.u());
        let o = spot(&mut g);
        let c = brown(&mut g);
        if !i.is_multiple_of(every) || lod == 2 {
            continue;
        }
        let r = size * mix(0.03, 0.12, q[0] * q[0]) * grow;
        let tip = unit([q[1] - 0.5, q[2] - 0.5, 1.4]);
        let x = off([1.0, q[3], 0.0], tip);
        let y = cross(tip, x);
        let v: Vec<Corner> = (0..4)
            .map(|j| {
                let a = TAU * (j as f64 + 0.7 * g.u()) / 4.0;
                let e = add(mul(x, a.cos() * r), mul(y, a.sin() * r * 0.7));
                let at = m.vert([o[0] + e[0], o[1] + e[1], 0.002 + r * 0.4 + e[2]], 0.0);
                (at, [0.5 + 0.5 * a.cos(), 0.5 + 0.5 * a.sin()], mul(c, 0.70))
            })
            .collect();
        face(&mut m.m, &v, 0);
    }
    let mut g = Rng::new(seed ^ 0x1eaf);
    let needles = kind == "fir";
    for i in 0..p.i("leaves") as usize * if needles { 10 } else { 1 } {
        let o = spot(&mut g);
        let q: [f64; 5] = std::array::from_fn(|_| g.u());
        let mut own = Rng::new(seed ^ (i as u64 + 7).wrapping_mul(0x9e37_79b9));
        let c = brown(&mut own);
        if !i.is_multiple_of(every) {
            continue;
        }
        if needles {
            let l = size * 0.18 * mix(0.6, 1.1, q[0]);
            let (a, half) = (q[1] * TAU, l * 0.05 * grow);
            let d = [a.cos() * l, a.sin() * l, 0.0];
            let s = [-a.sin() * half, a.cos() * half, 0.0];
            let z = [0.002 + 0.012 * q[2] * o[2], 0.002 + 0.012 * q[3] * o[2]];
            let at = [o[0], o[1], 0.0];
            let v = [
                add(sub(at, s), [0.0, 0.0, z[0]]),
                add(add(at, d), [0.0, 0.0, z[1]]),
                add(add(at, s), [0.0, 0.0, z[0] + half]),
            ];
            let c = mul(mix3(dark, pale, q[4]), mix(0.65, 1.1, q[2])).map(crate::bark::srgb);
            let v = v.map(|p| (m.vert(p, 0.0), [0.5, 0.5], c));
            face(&mut m.m, &v, 0);
            continue;
        }
        let lobed = kind == "oak";
        let l = size * grow * mix(0.36, 1.25, q[0]) * if lobed { 1.0 } else { 0.53 };
        // the later, the higher: they lie on each other
        let z = 0.002 + size * 0.19 * o[2] * (i as f64 / p.i("leaves").max(1) as f64);
        let rows = match (lod, lobed) {
            (0, true) => 12,
            (0, false) => 6,
            (1, _) => 4,
            _ => 2,
        };
        fallen(&mut m, o[0], o[1], z, l, lobed, curl, c, rows, &mut own);
    }
    let mut g = Rng::new(seed ^ 0x57e9);
    for i in 0..p.i("twigs") as usize {
        let o = spot(&mut g);
        let q: [f64; 5] = std::array::from_fn(|_| g.u());
        let mut own = Rng::new(seed ^ (i as u64 + 3).wrapping_mul(0x5851_f42d));
        if lod == 2 {
            continue;
        }
        let l = size * mix(0.8, 3.2, q[0] * q[0]);
        let r = (l * mix(0.010, 0.022, q[1])).max(size * 0.008);
        let a = q[2] * TAU;
        let d = [a.cos(), a.sin(), 0.10 * (q[3] - 0.3)];
        let at = [
            o[0] - d[0] * l * 0.5,
            o[1] - d[1] * l * 0.5,
            r + size * 0.09 * q[4],
        ];
        let c = mix3([0.24, 0.20, 0.17], [0.46, 0.42, 0.35], own.u());
        let first = m.m.verts.len();
        twig(&mut m, at, d, l, r, c, 1, &mut own);
        if l > size * 1.4 {
            let k = if own.u() < 0.5 { 0.7 } else { -0.7 };
            let side = [d[0] - d[1] * k, d[1] + d[0] * k, 0.12];
            twig(
                &mut m,
                add(at, mul(d, l * 0.4)),
                side,
                l * 0.4,
                r * 0.6,
                c,
                1,
                &mut own,
            );
        }
        // it rests on what it touches
        let v = &mut m.m.verts[first..];
        let low = v.iter().map(|p| p.z).fold(0.0, f64::min);
        v.iter_mut().for_each(|p| p.z -= low);
    }
    b.plant(m.m, m.sway);
    Ok(())
}

/// Upright leafy shoots all over a cushion: pointed leaves round a stem, folded along the rib, closing to a star on top.
fn shoots(
    m: &mut Plant,
    [w, h, tall, dry]: [f64; 4],
    s: u64,
    lod: usize,
    place: &dyn Fn(f64, f64) -> (P3, f64),
) {
    const DARK: P3 = [0.020, 0.026, 0.006];
    const GREEN: P3 = [0.060, 0.098, 0.010];
    const YOUNG: P3 = [0.235, 0.285, 0.022];
    let (every, leaves, big) = [(1, 13, 0.27), (3, 6, 0.45), (12, 3, 0.8)][lod];
    let step = 0.14 * tall;
    let count = (0.7 * (w / step).powi(2)).min(16_000.0) as usize;
    let mut g = Rng::new(s ^ 0x5007);
    for i in 0..count {
        let q: [f64; 6] = std::array::from_fn(|_| g.u());
        let lean = any(&mut g);
        if !i.is_multiple_of(every) {
            continue;
        }
        // evenly over the cushion, one after the other on a spiral
        let t = ((i as f64 + 0.5) / count as f64).sqrt();
        let (o, r) = place(i as f64 * 2.399_963 + 0.6 * q[0] * step / (t * w), t);
        let away = unit([o[0], o[1], 0.0]);
        let up = add(mul(away, 0.12 + 0.5 * t.powi(3)), [0.0, 0.0, 1.0]);
        let up = unit(add(up, mul(lean, 0.22)));
        let x = off([q[1] - 0.5, q[2] - 0.5, 0.1], up);
        let y = cross(up, x);
        let size = (0.5
            + 0.55 * noise(mul([o[0], o[1], 0.5 * r], 1.0 / tall), s ^ 4)
            + 0.6 * (q[3] - 0.5))
            .clamp(0.0, 1.0);
        let high = tall * mix(0.5, 1.0, size);
        let foot = sub(o, mul(up, 0.06 * h.min(tall)));
        let straw = ss(0.0, 0.1, dry * 1.1 - q[4]).max(if q[4] > 0.96 { 0.6 } else { 0.0 });
        for k in 0..leaves {
            let r: [f64; 3] = std::array::from_fn(|_| g.u());
            let t = k as f64 / (leaves - 1) as f64;
            let at = mix(0.35, 1.0, t.powf(0.85));
            let a = q[5] * TAU + k as f64 * 2.399_963 + 0.4 * (r[0] - 0.5);
            let side = add(mul(x, a.cos()), mul(y, a.sin()));
            // wide open below, nearly closed on top
            let open = 1.25 - 0.97 * t.powf(1.8) + 0.3 * (r[1] - 0.5);
            let d = add(mul(side, open.sin()), mul(up, open.cos()));
            let l = big
                * tall
                * (1.0 - 0.38 * (2.0 * t - 0.9).powi(2))
                * mix(0.8, 1.2, r[2])
                * mix(0.75, 1.25, size);
            let across = cross(d, side);
            let across = off(
                if dot(across, across) < 1e-9 {
                    y
                } else {
                    across
                },
                d,
            );
            let n = cross(across, d);
            let (across, n) = if dot(n, up) < 0.0 {
                (mul(across, -1.0), mul(n, -1.0))
            } else {
                (across, n)
            };
            let half = 0.16 * l;
            let base = add(foot, mul(up, high * at - 0.35 * l));
            let mid = add(base, add(mul(d, 0.42 * l), mul(n, 0.05 * l + 0.35 * half)));
            let tip = add(
                base,
                add(
                    mul(d, 0.97 * l),
                    sub(mul(side, 0.10 * l), mul(up, 0.06 * l)),
                ),
            );
            let v = [
                (base, -0.10),
                (sub(mid, mul(across, half)), 0.0),
                (tip, 0.12),
                (add(mid, mul(across, half)), 0.0),
            ]
            .map(|(p, more)| {
                let f = at + more - 0.10 * (1.0 - size);
                let c = mix3(
                    mix3(DARK, GREEN, (f / 0.55).clamp(0.0, 1.0)),
                    YOUNG,
                    ((f - 0.55) / 0.45).clamp(0.0, 1.0).powf(1.3),
                );
                let c = mul(mix3(c, [0.24, 0.17, 0.05], straw), mix(0.72, 1.28, q[0]));
                (m.vert(p, 0.0), [0.5, f.clamp(0.0, 1.0)], c)
            });
            face(&mut m.m, &[v[0], v[1], v[2]], 0);
            face(&mut m.m, &[v[0], v[2], v[3]], 0);
        }
    }
}

pub(crate) fn moss(p: &Params, b: &mut B) -> Result<(), String> {
    let (w, h, dry) = (p.f("w"), p.f("h"), p.f("dry"));
    let (seed, lod) = (p.i("seed") as u64, detail(p));
    let mut m = Plant::default();
    let s = seed ^ 0x3055;
    // a low cushion of several humps with an uneven rim
    let rim =
        |a: f64| 0.5 * w * (0.78 + 0.22 * noise([a.cos() * 1.6, a.sin() * 1.6, 0.0], s) * 1.6);
    let high = |a: f64, t: f64| {
        let r = rim(a) * t;
        let k = 9.0 / w;
        let hump = 0.75 + 0.45 * noise([a.cos() * r * k, a.sin() * r * k, 1.0], s ^ 1);
        h * (1.0 - t.powi(3)).max(0.0).sqrt() * hump
    };
    let point = |a: f64, t: f64| [a.cos() * rim(a) * t, a.sin() * rim(a) * t, high(a, t)];
    let hue = |p: P3, tip: f64, own: f64| {
        let k = 11.0 / w;
        let y = ss(-0.1, 0.6, noise(mul(p, k), s ^ 2) + dry * 1.4 - 0.55);
        let c = mix3(MOSS[0], MOSS[1], tip);
        mul(
            mix3(c, mul([0.42, 0.38, 0.20], 0.5 + 0.5 * tip), y * dry.sqrt()),
            0.75 + 0.5 * own,
        )
    };
    let (sides, rows) = [(36, 9), (18, 5), (9, 2)][lod];
    let mid = [0.0, 0.0, high(0.0, 0.0)];
    let core = (m.vert(mid, 0.0), [0.5, 0.5], hue(mid, 0.25, 0.5));
    let mut last: Vec<Corner> = vec![];
    for i in 1..=rows {
        let t = i as f64 / rows as f64;
        let now: Vec<Corner> = (0..sides)
            .map(|j| {
                let a = TAU * j as f64 / sides as f64;
                let mut p = point(a, t);
                if i == rows {
                    // the rim goes under, so no edge stands off uneven ground
                    p[2] = -0.35 * h;
                }
                let uv = [0.5 + 0.5 * t * a.cos(), 0.5 + 0.5 * t * a.sin()];
                (m.vert(p, 0.0), uv, hue(p, 0.25, 0.5))
            })
            .collect();
        for j in 0..sides {
            let k = (j + 1) % sides;
            if i == 1 {
                face(&mut m.m, &[core, now[j], now[k]], 0);
            } else {
                face(&mut m.m, &[last[j], now[j], now[k], last[k]], 0);
            }
        }
        last = now;
    }
    if p.f("tips") > 0.0 {
        let place = |a: f64, t: f64| (point(a, t), rim(a) * t);
        shoots(&mut m, [w, h, p.f("tips"), dry], s, lod, &place);
        b.plant(m.m, m.sway);
        return Ok(());
    }
    // stems: short, close, leaning every way
    let mut g = Rng::new(s ^ 0x5e);
    let l = (h * 0.42).min(0.02);
    let count = ((w / l).powi(2) * 9.0).min(14_000.0) as usize;
    let every = [1, 4, usize::MAX][lod];
    for i in 0..count {
        let q: [f64; 6] = std::array::from_fn(|_| g.u());
        let lean = any(&mut g);
        if every == usize::MAX || !i.is_multiple_of(every) {
            continue;
        }
        let (a, t) = (q[0] * TAU, q[1].sqrt() * 0.98);
        let o = point(a, t);
        let slope = [a.cos() * t * 1.1, a.sin() * t * 1.1, 1.0];
        let d = unit(add(unit(slope), mul(lean, 0.55)));
        let x = off([q[2] - 0.5, q[3] - 0.5, 0.1], d);
        let long = l * mix(0.6, 1.25, q[4]);
        let half = l * [0.085, 0.17, 0.2][lod];
        let foot = sub(o, mul(d, l * 0.15));
        let v = [
            (sub(foot, mul(x, half)), 0.1),
            (add(foot, mul(x, half)), 0.1),
            (add(foot, add(mul(d, long * 0.55), mul(x, half * 0.8))), 0.6),
            (add(foot, mul(d, long)), 1.0),
            (add(foot, sub(mul(d, long * 0.55), mul(x, half * 0.8))), 0.6),
        ];
        let v = v.map(|(p, tip)| {
            (
                m.vert(p, 0.0),
                [0.5, tip],
                hue(o, tip, q[5]).map(|x| x.min(1.0)),
            )
        });
        face(&mut m.m, &v, 0);
    }
    b.plant(m.m, m.sway);
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::make;

    fn kv(s: &str) -> Vec<(String, String)> {
        s.split_whitespace()
            .filter_map(|x| x.split_once('='))
            .map(|(a, b)| (a.into(), b.into()))
            .collect()
    }
    fn look(part: &str, s: &str) -> (usize, Vec<[f64; 3]>) {
        let m = make(part, &kv(s)).expect(s).mesh;
        assert!(
            m.faces.iter().all(|f| f.colors.len() == f.verts.len()
                && f.colors.iter().flatten().all(|x| (0.0..=1.0).contains(x))),
            "{part} {s}"
        );
        let v: Vec<_> = m.verts.iter().map(|v| [v.x, v.y, v.z]).collect();
        assert!(v.iter().flatten().all(|x| x.is_finite()), "{part} {s}");
        (m.faces.iter().map(|f| f.verts.len() - 2).sum(), v)
    }

    #[test]
    fn sizes_and_details() {
        for (part, s, budget) in [
            ("trunk", "kind=oak h=9", [200_000, 9_000, 400]),
            ("trunk", "kind=fir stubs=20", [200_000, 9_000, 400]),
            ("trunk", "kind=birch flare=0", [200_000, 9_000, 400]),
            ("litter", "kind=oak", [4_000, 1_200, 100]),
            ("litter", "kind=fir", [2_000, 1_200, 400]),
            ("moss", "", [45_000, 12_000, 60]),
        ] {
            let v = ["near", "mid", "far"].map(|d| look(part, &format!("{s} detail={d}")).0);
            eprintln!("{part} {s} {v:?}");
            assert!(
                v.iter().zip(budget).all(|(x, b)| *x > 10 && *x <= b),
                "{part} {s}: {v:?}"
            );
        }
    }

    #[test]
    fn trunk_spreads_at_the_foot_and_has_bark() {
        let ring = |s: &str, lo: f64, hi: f64| {
            let v = look("trunk", s).1;
            let v = v.into_iter().filter(|p| (lo..hi).contains(&p[2]));
            v.map(|p| p[0].hypot(p[1])).collect::<Vec<_>>()
        };
        let plain = "stubs=0 bend=0 moss=0 r=0.2 h=4";
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        let most = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
        let foot = ring(plain, 0.0, 0.05);
        let high = ring(plain, 1.0, 1.4);
        assert!(
            most(&foot) > 1.8 * mean(&high),
            "{} {}",
            most(&foot),
            mean(&high)
        );
        assert!((mean(&high) - 0.19).abs() < 0.02, "{}", mean(&high));
        // rough=0 is smooth, rough=1 has furrows about a centimetre deep
        let spread = |v: &[f64]| {
            let m = mean(v);
            (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
        };
        let smooth = spread(&ring(&format!("{plain} rough=0"), 1.0, 1.4));
        // what the furrows add to the taper and the bends; the picture on it has slopes too
        let furrows = (spread(&high).powi(2) - smooth.powi(2)).max(0.0).sqrt();
        assert!(furrows > 0.002, "{furrows}");
        // a log lies between its two ends and has no roots
        let log = look("trunk", "flare=0 stubs=0 h=2 r=0.15 bend=0").1;
        assert!(log
            .iter()
            .all(|p| (-1e-9..=2.0 + 1e-9).contains(&p[2]) && p[0].hypot(p[1]) < 0.2));
    }

    #[test]
    fn litter_lies_on_the_ground() {
        for s in ["kind=oak", "kind=birch curl=1", "kind=fir"] {
            let v = look("litter", s).1;
            let low = v.iter().map(|p| p[2]).fold(1.0, f64::min);
            let top = v.iter().map(|p| p[2]).fold(0.0, f64::max);
            assert!(low > -0.004 && top < 0.12, "{s}: {low} {top}");
        }
    }

    /// Mean colour of a slot, linear, by area.
    fn mean(part: &str, s: &str, slot: &str) -> [f64; 3] {
        let m = make(part, &kv(s)).expect(s);
        let slot = m.slots.iter().position(|x| *x == slot).expect("slot") as u16;
        let v = |i: usize| [m.mesh.verts[i].x, m.mesh.verts[i].y, m.mesh.verts[i].z];
        let (mut sum, mut all) = ([0.0; 3], 0.0);
        for f in m.mesh.faces.iter().filter(|f| f.mat_id == slot) {
            for i in 1..f.verts.len() - 1 {
                let [a, b, c] = [0, i, i + 1].map(|k| v(f.verts[k]));
                let n = crate::plant::cross(crate::plant::sub(b, a), crate::plant::sub(c, a));
                let area = crate::plant::dot(n, n).sqrt();
                all += area * 3.0;
                for k in [0, i, i + 1] {
                    for (s, c) in sum.iter_mut().zip(f.colors[k]) {
                        *s += area * f64::from(crate::build::srgb_to_linear(c));
                    }
                }
            }
        }
        sum.map(|x| x / all)
    }

    /// Trunks have the bark of the trees; moss and fallen leaves are as light as measured ones.
    #[test]
    fn the_forest_floor_has_measured_colours() {
        let near = |a: [f64; 3], b: [f64; 3], by: f64, what: &str| {
            eprintln!("{what} {a:.3?} want {b:?}");
            for (a, b) in a.iter().zip(b) {
                assert!(
                    (a / b - 1.0).abs() < by || (a - b).abs() < 0.006,
                    "{what}: {a}, not {b}"
                );
            }
        };
        for kind in ["oak", "fir"] {
            // what stands on the shape only tints the picture a little
            let s = format!("kind={kind} moss=0 detail=mid");
            near(mean("trunk", &s, "bark"), [0.89; 3], 0.08, &s);
        }
        near(mean("moss", "", "moss"), [0.056, 0.066, 0.007], 0.3, "moss");
        #[allow(clippy::approx_constant)] // colours
        for (kind, want) in [
            ("oak", [0.227, 0.135, 0.082]),
            ("birch", [0.318, 0.166, 0.073]),
            ("fir", [0.40, 0.24, 0.15]),
        ] {
            // three in ten are last year's, with less light left
            let s = format!("kind={kind} autumn=0 leaves=200 twigs=0 crumbs=0");
            near(mean("litter", &s, "leaf"), want.map(|x| x * 0.88), 0.15, &s);
        }
    }

    #[test]
    fn surfaces_are_manifold_at_every_detail() {
        for (part, s) in [
            ("trunk", "kind=oak"),
            ("trunk", "kind=birch flare=0"),
            ("trunk", "kind=fir stubs=20"),
            ("litter", "kind=oak"),
            ("litter", "kind=birch"),
            ("litter", "kind=fir"),
            ("moss", "seed=1"),
        ] {
            for d in ["near", "mid", "far"] {
                let m = make(part, &kv(&format!("{s} detail={d}"))).unwrap();
                let i = m.invariants();
                let bad = [
                    i.non_manifold_edges,
                    i.non_manifold_verts,
                    i.nan_verts,
                    i.degenerate_faces,
                ];
                assert_eq!(bad, [0; 4], "{part} {s} {d}: edges, points, nan, flat");
            }
        }
    }

    #[test]
    fn seeds_differ() {
        for part in ["trunk", "litter", "moss"] {
            let v = |s: u32| look(part, &format!("seed={s} detail=mid")).1;
            assert!(v(1) != v(2) && v(1) == v(1), "{part}");
        }
    }
}

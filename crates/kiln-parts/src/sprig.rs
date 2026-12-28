//! Leaves of trees and bushes, on twigs of real size.
//!
//! As shapes, four triangles each, a wood renders twice as fast as with cut-out cards: a ray that meets a hole in a card has to
//! go on, and there are many holes. Seen from closer than about 3 m such leaves look cut from paper, so `detail=near` has cards
//! with a drawn picture of the same twigs. Needles are too many for shapes: a spruce has cards at every detail.
use crate::bark::{srgb, Kind};
use crate::feather::{face, mix, mix3, ss, Corner, Rng, P3};
use crate::params::fnv1a_hex;
use crate::params::Params;
use crate::plant::{add, any, cross, mul, off, unit, Plant};
use crate::PartError;
use std::f64::consts::TAU;
use std::path::Path;

/// Different twigs of a kind.
const SORTS: usize = 4;
/// Texels across the picture, four twigs in it.
const SIZE: usize = 1024;
/// Mean of the leaves in the picture, linear; the colours on the card are that much lighter.
pub(crate) const LIGHT: f64 = 0.72;
/// Mean of how much light the picture lets through; the material gives that much more, so cards and shapes let through the same.
pub(crate) const THIN: f64 = 0.75;

/// How light the leaves of a step are against `mid`, linear. Twigs lie flat on a card and few big leaves shade each other less,
/// so with one colour the crowns differ by up to 12 %: fitted in pt until they agree where the steps change.
pub(crate) fn tone(kind: Kind, detail: usize) -> f64 {
    match (kind, detail) {
        (Kind::Oak, 0) => 0.893,
        (Kind::Birch, 0) => 1.032,
        (Kind::Oak, 2) => 0.955,
        (Kind::Birch, 2) => 0.938,
        _ => 1.0,
    }
}

/// A leaf on a twig: foot, way, upper side, length (metres), how light.
struct One {
    o: P3,
    d: P3,
    n: P3,
    l: f64,
    tone: f64,
}

/// A twig along +X, its leaves facing up. The wood is a few straight pieces: from, to, half width.
pub(crate) struct Sprig {
    leaves: Vec<One>,
    wood: Vec<(P3, P3, f64)>,
}

/// Metres of a leaf, its width against that, and metres of the square that a twig fits in.
fn size(kind: Kind) -> (f64, f64, f64) {
    match kind {
        Kind::Birch => (0.058, 0.74, 0.36),
        // a needle; half as wide again as a real one, or the picture made small would lose it
        Kind::Fir => (0.017, 0.15, 0.38),
        _ => (0.110, 0.56, 0.46),
    }
}

/// Half the width of a leaf at `t` from foot to tip, against its whole width.
fn edge(kind: Kind, t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if kind == Kind::Fir {
        return 0.5 * ((1.0 - t) * 6.0).min(1.0);
    }
    if kind == Kind::Birch {
        // wide near the foot, long tip, small teeth
        let teeth = 1.0 - 0.10 * (t * 17.0).fract();
        0.5 * (t.powf(0.42) * (1.0 - t).powf(0.95) / 0.469).min(1.0) * teeth
    } else {
        // widest beyond the middle, round lobes
        let lobe = 0.5 - 0.5 * (TAU * (t * 4.6 + 0.12)).cos();
        0.5 * (t.powf(0.85) * (1.0 - t).powf(0.42) / 0.493).min(1.0) * mix(1.0, 0.56, lobe.powi(2))
    }
}

/// How the blade stands off its plane at `t` along and `s` (-1 to 1) across, in leaf lengths: folded, bent down.
fn lift(kind: Kind, t: f64, s: f64) -> f64 {
    let fold = match kind {
        Kind::Birch => 0.10,
        Kind::Oak => 0.12,
        Kind::Fir => return 0.0,
    };
    fold * s.abs() - 0.16 * t * t
}

impl Sprig {
    pub(crate) fn new(kind: Kind, sort: usize) -> Sprig {
        let mut g = Rng::new(0x1eaf ^ ((sort as u64) << 8) ^ kind as u64);
        let (l, _, square) = size(kind);
        if kind == Kind::Fir {
            return Sprig::spruce(&mut g, l, square);
        }
        let birch = kind == Kind::Birch;
        let main = square - l * 1.15;
        let mut m = Sprig {
            leaves: vec![],
            wood: vec![],
        };
        // the twig and its side shoots: where they leave, which way, how long
        let mut shoots = vec![([0.0; 3], 0.0, main, 0.0022)];
        let sides = if birch { 4 } else { 3 };
        for i in 0..sides {
            let t = mix(0.12, 0.72, (i as f64 + 0.6 * g.u()) / sides as f64);
            let turn = (if i % 2 == 0 { 1.0 } else { -1.0 }) * mix(0.55, 0.95, g.u());
            let long = main * mix(0.62, 0.38, t) * mix(0.8, 1.1, g.u());
            shoots.push(([main * t, 0.0, 0.0], turn, long, 0.0014));
        }
        for (o, turn, long, r) in shoots {
            let way: P3 = [turn.cos(), turn.sin(), 0.0];
            m.wood.push((o, add(o, mul(way, long)), r));
            let n = if birch {
                (long / 0.026).round().max(4.0) as usize
            } else {
                (long / 0.034).round().max(4.0) as usize
            };
            for i in 0..=n {
                let t = (i as f64 + 0.5 * g.u()) / (n as f64 + 0.5);
                // oak leaves crowd at the end of a shoot
                let t = if birch {
                    mix(0.12, 1.0, t)
                } else {
                    mix(0.25, 1.0, t.powf(0.6))
                };
                let last = i == n;
                let side = if i % 2 == 0 { 1.0 } else { -1.0 };
                let open = if last {
                    0.25 * g.n()
                } else {
                    side * mix(0.6, 1.25, g.u())
                };
                let a = turn + open;
                let d = unit([a.cos(), a.sin(), 0.30 * g.n() - 0.08]);
                let stalk = l * if birch { 0.28 } else { 0.06 };
                let up = add([0.0, 0.0, 1.0], mul(any(&mut g), 0.42));
                m.leaves.push(One {
                    o: add(
                        add(o, mul(way, long * t)),
                        add(mul(d, stalk), [0.0, 0.0, 0.004 * g.n()]),
                    ),
                    d,
                    n: off(up, d),
                    l: l * mix(0.62, 1.05, g.u()),
                    tone: mix(0.80, 1.16, g.u()),
                });
            }
        }
        m
    }

    /// A flat spray of spruce: shoots to both sides, needles all round but below.
    fn spruce(g: &mut Rng, l: f64, square: f64) -> Sprig {
        let mut m = Sprig {
            leaves: vec![],
            wood: vec![],
        };
        let main = square * 0.93;
        let mut shoots = vec![([0.0; 3], 0.0, main)];
        for i in 0..15 {
            let t = mix(0.03, 0.88, (i as f64 + 0.5 * g.u()) / 15.0);
            let turn = (if i % 2 == 0 { 1.0 } else { -1.0 }) * mix(0.70, 0.98, g.u());
            let long = mix(0.19, 0.05, t) * mix(0.75, 1.1, g.u());
            shoots.push(([main * t, 0.0, 0.004 * g.n()], turn, long));
        }
        for (o, turn, long) in shoots {
            let way: P3 = [turn.cos(), turn.sin(), 0.0];
            let side: P3 = [-turn.sin(), turn.cos(), 0.0];
            m.wood.push((o, add(o, mul(way, long)), 0.0019));
            let n = (long / 0.0011) as usize;
            for i in 0..n {
                let t = (i as f64 + g.u()) / n as f64;
                let a = [-1.35, 1.35, -0.5, 0.5][i % 4] + 0.35 * g.n();
                let out = add(mul(side, a.sin()), [0.0, 0.0, a.cos()]);
                let d = unit(add(mul(way, mix(0.75, 1.5, t.powi(6))), out));
                m.leaves.push(One {
                    o: add(o, mul(way, long * t)),
                    d,
                    n: off(add([0.0, 0.0, 1.0], mul(any(g), 0.5)), d),
                    l: l * mix(0.75, 1.1, g.u()) * mix(1.0, 0.75, t),
                    // young ends are lighter
                    tone: mix(0.72, 1.12, g.u()) * mix(0.95, 1.14, t),
                });
            }
        }
        m
    }

    /// Leaves on it.
    pub(crate) fn count(&self) -> usize {
        self.leaves.len()
    }

    /// Square metres of leaf on it.
    pub(crate) fn area(&self, kind: Kind) -> f64 {
        let l: f64 = self.leaves.iter().map(|a| a.l * a.l).sum();
        l * size(kind).1 * 2.0 * half(kind)
    }
}

impl Sprig {
    /// Its leaves as shapes: four triangles each, two for `far`; one leaf stands for `few`, as big as they were together.
    pub(crate) fn put(
        &self,
        m: &mut Plant,
        kind: Kind,
        [o, d, n]: [P3; 3],
        k: f64,
        c: P3,
        (few, far): (usize, bool),
    ) {
        let s = cross(n, d);
        let turn = |v: P3| add(mul(d, v[0]), add(mul(s, v[1]), mul(n, v[2])));
        let (_, wide, square) = size(kind);
        let give = m.on().give[0];
        // each half from foot to tip, then widened until they cover what the leaf does
        let side: &[[f64; 2]] = match (far, kind) {
            (true, _) => &[[0.5, 0.5]],
            _ => &[[0.20, 0.47], [0.50, 0.40]],
        };
        // an oak leaf is known by its lobes: each a triangle on the midrib, not opposite each other
        let lobes = (!far && kind == Kind::Oak).then_some([
            &[[0.50, 0.42, 0.40], [1.0, 0.80, 0.50]],
            &[[0.40, 0.32, 0.36], [1.0, 0.70, 0.50]],
        ]);
        let has = if let Some(l) = &lobes {
            let one = |l: &[[f64; 3]]| {
                l.iter().fold((0.0, 0.0), |(from, a), q| (q[0], a + (q[0] - from) * q[2] / 2.0)).1
            };
            (one(l[0]) + one(l[1])) / 2.0
        } else {
            let (mut last, mut has) = ([0.0; 2], 0.0);
            for q in side.iter().chain(&[[1.0, 0.0]]) {
                has += (q[0] - last[0]) * (q[1] + last[1]) / 2.0;
                last = *q;
            }
            has
        };
        let fit = half(kind) / has;
        // light and dark leaves together are as light as the colour that was asked for; it is sRGB, light adds up in linear
        let own = || self.leaves.iter().step_by(few);
        let (light, all) = own().fold((0.0, 0.0), |(s, w), a| {
            (s + a.l * a.l * a.tone.powf(2.3), w + a.l * a.l)
        });
        let step = tone(kind, if far { 2 } else { 1 });
        let even = (light / all / step).powf(-1.0 / 2.3);
        // the few cover what all of them do; big leaves lie less on each other, so they need a little less, and the birch's
        // shapes a little more to cover what its cards do
        let less = match (far, kind) {
            (true, Kind::Oak) => 0.945,
            (true, _) => 0.96,
            (_, Kind::Birch) => 1.04,
            _ => 1.0,
        };
        let grown = (less * self.leaves.iter().map(|a| a.l * a.l).sum::<f64>() / all).sqrt();
        for a in own() {
            let (ld, ln) = (turn(a.d), turn(a.n));
            let ls = cross(ln, ld);
            let foot = add(o, mul(turn(a.o), k));
            let foot = add(foot, [0.0, 0.0, -0.14 * k * a.o[0] * a.o[0] / square]);
            let l = a.l * k * grown;
            let mut v = |t: f64, y: f64| -> Corner {
                let z = lift(kind, t, y * 2.0) * l;
                let p = add(mul(ld, t * l), add(mul(ls, y * fit * wide * l), mul(ln, z)));
                let v = if y == 0.0 {
                    0.5
                } else {
                    0.5 + 0.5 * y.signum()
                };
                (
                    m.vert(add(foot, p), give),
                    [t, v],
                    c.map(|q| (q * a.tone * even).clamp(0.0, 1.0)),
                )
            };
            let (b, e) = (v(0.0, 0.0), v(1.0, 0.0));
            if let Some(lobes) = &lobes {
                let mut all = vec![];
                for (w, half) in [1.0, -1.0].into_iter().zip(lobes) {
                    let mut from = b;
                    for q in *half {
                        let to = if q[0] == 1.0 { e } else { v(q[0], 0.0) };
                        let tip = v(q[1], q[2] * w);
                        let f = if w > 0.0 { [from, to, tip] } else { [tip, to, from] };
                        all.push(f);
                        from = to;
                    }
                }
                for f in all {
                    face(&mut m.m, &f, 0);
                }
                continue;
            }
            let halves = [1.0, -1.0].map(|w| {
                let mut f = vec![b, e];
                f.extend(side.iter().rev().map(|q| v(q[0], q[1] * w)));
                if w < 0.0 {
                    f.reverse();
                }
                f
            });
            for f in halves {
                face(&mut m.m, &f, 0);
            }
        }
    }
}

/// Half the width of a leaf on average, against its whole width.
fn half(kind: Kind) -> f64 {
    (0..200)
        .map(|i| edge(kind, (i as f64 + 0.5) / 200.0))
        .sum::<f64>()
        / 200.0
}

/// Metres across a leaf of a tree or bush, for the choice of its step. A spruce changes with its shoots, not its needles.
pub(crate) fn wide(part: &str, p: &Params) -> f64 {
    match Kind::of(part, p) {
        Some(Kind::Oak) => size(Kind::Oak).0 * size(Kind::Oak).1,
        _ => size(Kind::Birch).0 * size(Kind::Birch).1,
    }
}

/// Metres of the square on a card.
pub(crate) fn square(kind: Kind) -> f64 {
    size(kind).2
}

/// Square metres of leaf on a card, on average.
pub(crate) fn cover(kind: Kind) -> f64 {
    (0..SORTS)
        .map(|i| Sprig::new(kind, i).area(kind))
        .sum::<f64>()
        / SORTS as f64
}

/// The colour (sRGB) for a card so that its picture has `c` on average, but for the [`tone`] of the step.
pub(crate) fn tint(kind: Kind, c: P3) -> P3 {
    let k = tone(kind, 0) / LIGHT;
    c.map(|x| srgb((f64::from(crate::build::srgb_to_linear(x as f32)) * k).min(1.0)))
}

/// The kind of leaves in the picture on a plant part's cards; none when its leaves are shapes.
pub(crate) fn of(part: &str, p: &Params) -> Option<Kind> {
    let kind = match part {
        "tree" => Kind::of(part, p)?,
        // plain egg-shaped leaves
        "bush" => Kind::Birch,
        _ => return None,
    };
    (kind == Kind::Fir || crate::plant::detail(p) == 0).then_some(kind)
}

/// Name of the leaf material.
pub(crate) fn mat(kind: Kind) -> &'static str {
    match kind {
        Kind::Oak => "oak_leaf",
        Kind::Birch => "birch_leaf",
        Kind::Fir => "fir_needles",
    }
}

/// A card with twig `sort` from `o` along `d`, its upper side to `n`, `k` times as big; it hangs down towards its end.
pub(crate) struct Card {
    pub(crate) kind: Kind,
    pub(crate) sort: usize,
    pub(crate) k: f64,
    /// Parts along it.
    pub(crate) spans: usize,
    /// Folded up along the twig, for a look from near.
    pub(crate) fold: bool,
}

impl Card {
    pub(crate) fn put(&self, m: &mut Plant, [o, d, n]: [P3; 3], c: P3, give: [f64; 2]) {
        let s = cross(n, d);
        let w = square(self.kind) * self.k;
        let sort = self.sort % SORTS;
        let (cu, cv) = ((sort % 2) as f64 * 0.5, (sort / 2) as f64 * 0.5);
        let across: &[f64] = if self.fold {
            &[0.0, 0.5, 1.0]
        } else {
            &[0.0, 1.0]
        };
        let mut last: Option<Vec<Corner>> = None;
        for i in 0..=self.spans {
            let t = i as f64 / self.spans as f64;
            let p = add(
                add(o, mul(d, (t - 0.02) * w)),
                [0.0, 0.0, -0.14 * w * t * t],
            );
            let now: Vec<Corner> = across
                .iter()
                .map(|y| {
                    let up = if self.fold {
                        0.24 * w * ((y - 0.5).abs() - 0.2)
                    } else {
                        0.0
                    };
                    let p = add(p, add(mul(s, (y - 0.5) * w), mul(n, up)));
                    let id = m.vert(p, (give[0] + give[1] * w * t).min(1.0));
                    // the file's rows run down, a mesh's v runs up
                    (id, [cu + 0.5 * t, 1.0 - (cv + 0.5 * (1.0 - y))], c)
                })
                .collect();
            if let Some(a) = last {
                for (a, b) in a.windows(2).zip(now.windows(2)) {
                    face(&mut m.m, &[a[0], b[0], b[1], a[1]], 0);
                }
            }
            last = Some(now);
        }
    }
}

/// The picture of the four twigs: colour with their outline, and slopes with how much light goes through.
/// The leaves have no hue: what stands on the card gives it, so the same picture does for autumn.
pub(crate) fn pictures(kind: Kind) -> [Vec<u8>; 2] {
    const FINE: usize = 2;
    let n = SIZE / 2 * FINE;
    let (_, wide, square) = size(kind);
    let px = n as f64 / square;
    let mut out = [vec![0u8; SIZE * SIZE * 4], vec![0u8; SIZE * SIZE * 4]];
    let cells: Vec<Vec<[f32; 8]>> = std::thread::scope(|s| {
        let all: Vec<_> = (0..SORTS)
            .map(|sort| s.spawn(move || draw(kind, sort, n, px, wide)))
            .collect();
        all.into_iter()
            .map(|t| t.join().unwrap_or_default())
            .collect()
    });
    let (mut sum, mut count) = ([0.0; 3], 0.0);
    for t in cells.iter().flatten().filter(|t| t[7] == 1.0) {
        sum = [0, 1, 2].map(|k| sum[k] + f64::from(t[k]));
        count += 1.0;
    }
    let fit = [0, 1, 2].map(|k| LIGHT * count / f64::max(sum[k], 1e-9));
    let byte = |x: f64| (x * 255.0).round().clamp(0.0, 255.0) as u8;
    for (sort, cell) in cells.iter().enumerate() {
        for y in 0..n / FINE {
            for x in 0..n / FINE {
                let (mut c, mut slope, mut thin, mut a) = ([0.0; 3], [0.0; 3], 0.0, 0.0);
                for i in 0..FINE * FINE {
                    let t = &cell[(y * FINE + i / FINE) * n + x * FINE + i % FINE];
                    if t[7] > 0.0 {
                        a += 1.0;
                        thin += f64::from(t[6]);
                        c = [0, 1, 2].map(|k| c[k] + f64::from(t[k]));
                        slope = [0, 1, 2].map(|k| slope[k] + f64::from(t[3 + k]));
                    }
                }
                let at = ((sort / 2 * (SIZE / 2) + y) * SIZE + sort % 2 * (SIZE / 2) + x) * 4;
                // what is cut away has the mean colour, so that no dark rim comes in from it
                let c = if a > 0.0 {
                    [0, 1, 2].map(|k| c[k] / a * fit[k])
                } else {
                    [LIGHT; 3]
                };
                let slope = if a > 0.0 {
                    unit(slope)
                } else {
                    [0.0, 0.0, 1.0]
                };
                let thin = if a > 0.0 { thin / a } else { 1.0 };
                for k in 0..3 {
                    out[0][at + k] = byte(srgb(c[k]));
                    out[1][at + k] = byte(slope[k] * 0.5 + 0.5);
                }
                out[0][at + 3] = byte(a / (FINE * FINE) as f64);
                out[1][at + 3] = byte(thin);
            }
        }
    }
    out
}

/// One twig from above: colour, slope, how much light goes through, and 1 for leaf, 0.5 for wood, 0 for nothing.
fn draw(kind: Kind, sort: usize, n: usize, px: f64, wide: f64) -> Vec<[f32; 8]> {
    let twig = Sprig::new(kind, sort);
    let mut top = vec![-9.0f64; n * n];
    let mut out = vec![[0.0f32; 8]; n * n];
    let mut dot = |p: P3, t: [f64; 8]| {
        let (x, y) = (p[0] * px + 0.02 * n as f64, n as f64 * 0.5 - p[1] * px);
        if x < 0.0 || y < 0.0 || x as usize >= n || y as usize >= n {
            return;
        }
        let i = y as usize * n + x as usize;
        let under = top[i] > -8.0;
        if p[2] > top[i] {
            top[i] = p[2];
            out[i] = t.map(|x| x as f32);
        }
        if under {
            // light has to go through both
            out[i][6] = out[i][6].min(0.8);
        }
    };
    for (a, b, r) in &twig.wood {
        let d = [b[0] - a[0], b[1] - a[1], 0.0];
        let l = d[0].hypot(d[1]);
        let s = [-d[1] / l, d[0] / l, 0.0];
        let (along, across) = ((l * px * 1.5) as usize, 9);
        for i in 0..=along {
            let t = i as f64 / along as f64;
            for j in 0..=across {
                let y = j as f64 / across as f64 * 2.0 - 1.0;
                let w = r * mix(1.0, 0.5, t);
                let p = add(add(*a, mul(d, t)), add(mul(s, y * w), [0.0, 0.0, 0.001]));
                let k = add(mul(s, y * 0.8), [0.0, 0.0, 0.6]);
                dot(p, [0.40, 0.22, 0.30, k[0], k[1], k[2], 0.0, 0.5]);
            }
        }
    }
    for a in &twig.leaves {
        let s = cross(a.n, a.d);
        let (na, nb) = (
            (a.l * px * 1.6) as usize,
            ((a.l * wide * px * 1.6) as usize).max(3),
        );
        for i in 0..=na {
            let t = i as f64 / na as f64;
            let half = edge(kind, t) * wide * a.l;
            for j in 0..=nb {
                let y = j as f64 / nb as f64 * 2.0 - 1.0;
                let z = lift(kind, t, y * edge(kind, t) * 2.0) * a.l;
                let p = add(
                    a.o,
                    add(mul(a.d, t * a.l), add(mul(s, y * half), mul(a.n, z))),
                );
                // side veins leave the rib and run to the edge
                let needle = kind == Kind::Fir;
                let vein = (t * 8.0 - y.abs() * 1.1).fract();
                let near = 1.0 - ss(0.0, 0.16, (vein - 0.5).abs());
                let rib = 1.0 - ss(0.0, 0.07, y.abs() * edge(kind, t) * 2.0);
                let puff = (vein - 0.5) * (1.0 - near) * 0.5;
                let slope = if needle {
                    add(a.n, mul(s, 0.8 * y))
                } else {
                    let bend = (0.5 * rib - 0.24) * y.signum();
                    add(a.n, add(mul(s, bend), mul(a.d, 0.30 * t + puff)))
                };
                let c = mix3(
                    [0.70; 3],
                    [1.0; 3],
                    if needle { 0.0 } else { 0.55 * near.max(rib) },
                );
                let k = a.tone.powf(2.2) * mix(0.86, 1.08, y.abs()) * mix(0.9, 1.05, t);
                let c = mul(c, k);
                let slope = unit(slope);
                // picture axes: right, up, out
                dot(
                    p,
                    [
                        c[0],
                        c[1],
                        c[2],
                        slope[0],
                        slope[1],
                        slope[2],
                        if needle { 0.8 } else { 1.0 - 0.25 * rib },
                        1.0,
                    ],
                );
            }
        }
        if kind == Kind::Fir {
            continue;
        }
        // stalk
        let foot = add(a.o, mul(a.d, -a.l * 0.28));
        for i in 0..60 {
            let p = mix3(foot, a.o, i as f64 / 60.0);
            for j in -1..=1 {
                let p = add(p, mul(s, f64::from(j) / px));
                dot(p, [0.75, 0.70, 0.60, 0.0, 0.0, 1.0, 0.2, 0.5]);
            }
        }
    }
    // the shade of a leaf on what lies under it, or leaves on each other melt into one
    let near = (0.004 * px).max(1.0) as isize;
    let shade: Vec<f32> = (0..n * n)
        .map(|i| {
            if out[i][7] == 0.0 {
                return 1.0;
            }
            let (x, y) = ((i % n) as isize, (i / n) as isize);
            let mut over = 0.0;
            for (dx, dy) in [
                (1, 0),
                (-1, 0),
                (0, 1),
                (0, -1),
                (1, 1),
                (1, -1),
                (-1, 1),
                (-1, -1),
            ] {
                for far in [near, near * 2] {
                    let (u, v) = (x + dx * far, y + dy * far);
                    let on = (0..n as isize).contains(&u) && (0..n as isize).contains(&v);
                    if on && top[v as usize * n + u as usize] > top[i] + 0.0025 {
                        over += 1.0 / 16.0;
                    }
                }
            }
            1.0 - 0.75 * f32::min(over * 1.6, 1.0)
        })
        .collect();
    for (t, k) in out.iter_mut().zip(shade) {
        for c in &mut t[..3] {
            *c *= k;
        }
    }
    out
}

/// The pictures as png files.
pub(crate) fn files(kind: Kind) -> Result<[Vec<u8>; 2], PartError> {
    let [a, b] = pictures(kind);
    let png = |px: &[u8]| crate::bark::png(SIZE, png::ColorType::Rgba, px);
    Ok([png(&a)?, png(&b)?])
}

/// The files of the picture in the project, written when they are not there: colour and outline, slopes and thinness.
pub(crate) fn ensure(kind: Kind, project: &Path) -> Result<[String; 2], PartError> {
    let name = mat(kind);
    let base = format!(
        "{}/{name}-{}",
        crate::PARTS_DIR,
        fnv1a_hex(&format!("{} {name}", crate::GEN_VERSION))
    );
    let rel = [format!("{base}.png"), format!("{base}-n.png")];
    if !rel
        .iter()
        .all(|r| std::fs::metadata(project.join(r)).is_ok_and(|m| m.len() > 0))
    {
        for (r, px) in rel.iter().zip(files(kind)?) {
            crate::write_atomic(&project.join(r), &px)?;
        }
    }
    Ok(rel)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The picture has the leaves of the twigs it was made from: as light as said, as much of them as is counted.
    #[test]
    fn pictures_show_the_leaves_that_are_counted() {
        for kind in [Kind::Oak, Kind::Birch, Kind::Fir] {
            let [colour, slopes] = pictures(kind);
            let (mut sum, mut seen, mut thin) = ([0.0; 3], 0.0, 0.0);
            for (c, s) in colour
                .chunks(4)
                .zip(slopes.chunks(4))
                .filter(|(c, _)| c[3] > 127)
            {
                seen += 1.0;
                thin += f64::from(s[3]) / 255.0;
                sum = [0, 1, 2].map(|k| {
                    sum[k] + f64::from(crate::build::srgb_to_linear(f32::from(c[k]) / 255.0))
                });
            }
            let mean = sum.map(|x| x / seen);
            let part = seen / (SIZE * SIZE) as f64;
            let leaf = cover(kind) / square(kind).powi(2);
            eprintln!(
                "{kind:?} mean {mean:.3?} cover {part:.3} leaves {leaf:.3} thin {:.3}",
                thin / seen
            );
            assert!(
                mean.iter().all(|x| (x / LIGHT - 1.0).abs() < 0.08),
                "{kind:?} {mean:?}"
            );
            // some leaves lie over others
            assert!(
                (0.45..1.15).contains(&(part / leaf)),
                "{kind:?} {part} of {leaf}"
            );
            assert!((thin / seen / THIN - 1.0).abs() < 0.03, "{kind:?}");
        }
    }
}

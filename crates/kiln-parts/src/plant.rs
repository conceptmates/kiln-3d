//! Things to cover land with: `tree`, `bush`, `tuft` (grass) and `stone`, grown by our own rules.
//!
//! A tree is made of parts. Its crown is filled with points of light and the wood grows towards
//! them until each is reached, which gives limbs that share the room as real ones do. A branch is
//! as thick as all it carries asks for. Twigs with leaves of real size sit on the thin ends (see
//! `sprig`), crossed and bent down. A fir grows in whorls. The `detail` levels are the same tree with
//! thinner wood left out and, from far, fewer leaves that cover the same area.
//!
//! Base at the origin, Z up, metres. Colours are vertex colours.
use crate::bark::Kind;
use crate::build::{Sway, B};
use crate::feather::{face, mix, mix3, ss, Corner, Rng, P3};
use crate::open;
use crate::params::{choice, int, len, num, ParamSpec, Params};
use crate::sprig::{self, Card};
use crate::Slot;
use sculta_core::math::Vec3;
use sculta_core::mesh::PolyMesh;
use std::f64::consts::{PI, TAU};
use std::sync::LazyLock;

mod fern;
pub(crate) use fern::{fern, P_FERN, S_FERN};

pub(crate) const S_TREE: &[Slot] = &[
    Slot::new("leaf", [1.0, 1.0, 1.0], 0.68).vcol().thin(0.5),
    // the colour is for a file on its own; in a scene the bark is a picture (see `bark`)
    Slot::new("bark", [0.49, 0.46, 0.38], 0.9).vcol().dull(0.2),
];
pub(crate) const S_TUFT: &[Slot] = &[Slot::new("blade", [1.0, 1.0, 1.0], 0.6).vcol().thin(0.35)];
pub(crate) const S_STONE: &[Slot] = &[Slot::new("stone", [1.0, 1.0, 1.0], 0.88).vcol()];

pub(crate) const DETAIL: ParamSpec = choice(
    "detail",
    "near",
    &["near", "mid", "far"],
    "near: a leaf is over 22 pixels wide; mid: down to 2 pixels; far: less. auto (tree, bush) picks it for the whole shot from the camera path, or from seen=<metres>",
);
pub(crate) const SEED: ParamSpec = int("seed", 1, 0, 9999, "variant");
const LEAVES: ParamSpec = num("leaves", 1.0, 0.0, 1.5, "how leafy; 0 = bare wood");
const HUE: ParamSpec = num("autumn", 0.0, 0.0, 1.0, "green to yellow and red");

pub(crate) const P_TREE: &[ParamSpec] = &[
    choice(
        "kind",
        "oak",
        &["oak", "birch", "fir"],
        "wide crown, slim with hanging twigs, or a conifer",
    ),
    len("h", 8.0, 0.5, 80.0, "height"),
    num("wide", 1.0, 0.3, 2.0, "crown width, times the kind's own"),
    LEAVES,
    HUE,
    DETAIL,
    SEED,
];
pub(crate) const P_BUSH: &[ParamSpec] = &[
    len("h", 1.2, 0.1, 8.0, "height"),
    len("w", 1.6, 0.1, 12.0, "width"),
    LEAVES,
    HUE,
    DETAIL,
    SEED,
];
pub(crate) const P_TUFT: &[ParamSpec] = &[
    len("h", 0.3, 0.02, 4.0, "longest blade"),
    len("w", 0.12, 0.01, 4.0, "width of the foot"),
    int("blades", 40, 3, 600, "blades"),
    num("dry", 0.15, 0.0, 1.0, "part that is straw"),
    num("bend", 0.6, 0.0, 1.5, "how far they hang over"),
    DETAIL,
    SEED,
];
pub(crate) const P_STONE: &[ParamSpec] = &[
    len("size", 0.4, 0.01, 40.0, "longest side"),
    num("flat", 0.6, 0.15, 1.0, "height against length"),
    num("sharp", 0.5, 0.0, 1.0, "river-worn 0 to broken 1"),
    DETAIL,
    SEED,
];

pub(crate) fn add(a: P3, b: P3) -> P3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub(crate) fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn mul(a: P3, k: f64) -> P3 {
    a.map(|x| x * k)
}
pub(crate) fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn cross(a: P3, b: P3) -> P3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub(crate) fn unit(a: P3) -> P3 {
    let l = dot(a, a).sqrt();
    if l < 1e-12 {
        [0.0, 0.0, 1.0]
    } else {
        mul(a, 1.0 / l)
    }
}
/// `a` without its part along the unit vector `n`, unit again.
pub(crate) fn off(a: P3, n: P3) -> P3 {
    let v = sub(a, mul(n, dot(a, n)));
    if dot(v, v) < 1e-9 {
        let o = if n[2].abs() < 0.9 {
            [0.0, 0.0, 1.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        unit(cross(n, o))
    } else {
        unit(v)
    }
}
/// A random direction.
pub(crate) fn any(g: &mut Rng) -> P3 {
    let (z, a) = (g.u() * 2.0 - 1.0, g.u() * TAU);
    let r = (1.0 - z * z).max(0.0).sqrt();
    [r * a.cos(), r * a.sin(), z]
}

/// Smooth noise about -1 to 1 at `p` (value noise, one octave).
pub(crate) fn noise(p: P3, seed: u64) -> f64 {
    let f = p.map(f64::floor);
    let t = [0, 1, 2].map(|k| {
        let x = p[k] - f[k];
        x * x * (3.0 - 2.0 * x)
    });
    let at = |d: [i64; 3]| {
        let q = [0, 1, 2].map(|k| (f[k] as i64 + d[k]) as u64);
        let h = q[0]
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(q[1].wrapping_mul(0xc2b2_ae3d_27d4_eb4f))
            .wrapping_add(q[2].wrapping_mul(0x1656_67b1_9e37_79f9));
        Rng::new(h ^ seed).u() * 2.0 - 1.0
    };
    let x = |y, z| mix(at([0, y, z]), at([1, y, z]), t[0]);
    mix(
        mix(x(0, 0), x(1, 0), t[1]),
        mix(x(0, 1), x(1, 1), t[1]),
        t[2],
    )
}

pub(crate) fn detail(p: &Params) -> usize {
    match p.s("detail") {
        "near" => 0,
        "mid" => 1,
        _ => 2,
    }
}

/// A plant in the making: the mesh and how each vertex hangs on it.
#[derive(Default)]
pub(crate) struct Plant {
    pub(crate) m: PolyMesh,
    pub(crate) sway: Vec<Sway>,
    /// What the next vertices belong to.
    on: Piece,
    /// The faces of each twig or card of leaves, for [`Plant::shade`].
    crown: Vec<(std::ops::Range<usize>, open::Leaf)>,
}

/// One branch, twig, leaf or blade.
#[derive(Clone, Copy, Default)]
pub(crate) struct Piece {
    pivot: P3,
    level: u8,
    phase: f64,
    limb: f64,
    /// Way from the trunk where it is held, and per metre along it.
    pub(crate) give: [f64; 2],
}

impl Plant {
    /// Leaves the faces since `from` are; `at` is their middle.
    fn leafy(&mut self, from: usize, [at, up]: [P3; 2], area: f64, wide: f64) {
        self.crown
            .push((from..self.m.faces.len(), open::Leaf { at, up, area, wide }));
    }

    /// Writes on each leaf how much of the sky the others hide from it.
    fn shade(&mut self) {
        let (at, leaves): (Vec<_>, Vec<_>) = std::mem::take(&mut self.crown).into_iter().unzip();
        for (faces, sky) in at.into_iter().zip(open::sky(&leaves)) {
            let uvs = self.m.faces[faces].iter_mut().flat_map(|f| &mut f.uvs);
            uvs.for_each(|uv| uv[0] += open::mark(sky));
        }
    }

    pub(crate) fn on(&self) -> &Piece {
        &self.on
    }

    pub(crate) fn vert(&mut self, p: P3, give: f64) -> usize {
        self.m.verts.push(Vec3::new(p[0], p[1], p[2]));
        let byte = |x: f64| (x * 255.0).round() as u8;
        self.sway.push(Sway {
            pivot: self.on.pivot.map(|x| x as f32),
            level: self.on.level,
            phase: byte(self.on.phase),
            limb: byte(self.on.limb),
            give: byte(give),
        });
        self.m.verts.len() - 1
    }
}

/// A piece's own number, 0 to 1; the same at every detail.
fn phase(seed: u64, kind: u64, i: usize) -> f64 {
    Rng::new(seed ^ (kind << 56) ^ (i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)).u()
}

/// A point of a branch: place, radius, way from the trunk (1 = the farthest tip).
pub(crate) type Way = (P3, f64, f64);

/// Where a node of the wood belongs.
#[derive(Clone, Copy, Default)]
struct Kin {
    /// First node of its branch, and of the limb that carries it.
    branch: usize,
    limb: usize,
    level: u8,
    way: f64,
}

/// One node of the wood.
struct Node {
    p: P3,
    from: usize,
    r: f64,
    /// Thickest child, the one that goes on as the same branch.
    on: usize,
    tips: f64,
}
const NONE: usize = usize::MAX;

#[derive(Default)]
struct Wood {
    n: Vec<Node>,
}

impl Wood {
    fn push(&mut self, p: P3, from: usize) -> usize {
        self.n.push(Node {
            p,
            from,
            r: 0.0,
            on: NONE,
            tips: 0.0,
        });
        self.n.len() - 1
    }

    /// Space colonisation: every point of light pulls at its nearest node until reached.
    fn grow(&mut self, light: &[P3], step: f64, see: f64, g: &mut Rng, up: f64) {
        let mut near: Vec<(usize, f64)> = vec![(NONE, f64::MAX); light.len()];
        let (mut seen, mut dead) = (0, vec![false; light.len()]);
        for _ in 0..400 {
            for (l, (n, a)) in light.iter().zip(near.iter_mut().zip(&mut dead)) {
                if *a {
                    continue;
                }
                for (i, w) in self.n.iter().enumerate().skip(seen) {
                    let v = sub(*l, w.p);
                    let d = dot(v, v);
                    if d < n.1 {
                        *n = (i, d);
                    }
                }
                *a = n.1 < (step * 1.6).powi(2);
            }
            seen = self.n.len();
            let mut pull: Vec<(P3, u32)> = vec![([0.0; 3], 0); seen];
            for ((l, n), a) in light.iter().zip(&near).zip(&dead) {
                if !a && n.1 < see * see {
                    let p = &mut pull[n.0];
                    p.0 = add(p.0, unit(sub(*l, self.n[n.0].p)));
                    p.1 += 1;
                }
            }
            for (i, (v, c)) in pull.iter().enumerate() {
                if *c == 0 {
                    continue;
                }
                let w = &self.n[i];
                let before = if w.from == NONE {
                    [0.0, 0.0, 1.0]
                } else {
                    unit(sub(w.p, self.n[w.from].p))
                };
                let d = add(unit(*v), add(mul(before, 0.45), mul(any(g), 0.25)));
                let d = unit(add(d, [0.0, 0.0, up]));
                // two pulls that cancel out would grow the same twig for ever
                let p = add(w.p, mul(d, step));
                let twin = |n: &Node| {
                    let v = sub(n.p, p);
                    n.from == i && dot(v, v) < step * step * 0.09
                };
                if !self.n[i + 1..].iter().any(twin) {
                    self.push(p, i);
                }
            }
            if self.n.len() == seen || self.n.len() > 60_000 {
                break;
            }
        }
    }

    /// Thickness from what hangs on each node: `tip` at the ends, `foot` at the ground.
    fn thicken(&mut self, tip: f64, foot: f64) {
        for i in (0..self.n.len()).rev() {
            if self.n[i].tips == 0.0 {
                self.n[i].tips = 1.0;
            }
            let (t, f) = (self.n[i].tips, self.n[i].from);
            if f != NONE {
                self.n[f].tips += t;
                let on = self.n[f].on;
                if on == NONE || self.n[on].tips < t {
                    self.n[f].on = i;
                }
            }
        }
        let most = self.n.iter().map(|n| n.tips).fold(1.0, f64::max);
        let e = (foot / tip).ln() / most.ln().max(1e-6);
        for n in &mut self.n {
            n.r = tip * n.tips.powf(e);
        }
    }

    /// Rounder paths: each inner node moves towards the middle of its neighbours.
    fn soften(&mut self, times: usize) {
        for _ in 0..times {
            let old: Vec<P3> = self.n.iter().map(|n| n.p).collect();
            for i in 0..self.n.len() {
                let (f, o) = (self.n[i].from, self.n[i].on);
                if f != NONE && o != NONE {
                    self.n[i].p = mix3(old[i], mul(add(old[f], old[o]), 0.5), 0.6);
                }
            }
        }
    }

    /// What hangs on what. Several stems from the ground are limbs, a single one is the trunk.
    fn kin(&self) -> Vec<Kin> {
        let stems = self.n.iter().filter(|n| n.from == NONE).count();
        let mut o: Vec<Kin> = vec![];
        for (i, n) in self.n.iter().enumerate() {
            let own = |level| Kin {
                branch: i,
                limb: i,
                level,
                way: 0.0,
            };
            let mut k = if n.from == NONE {
                own((stems > 1) as u8)
            } else {
                let f = o[n.from];
                match f.level {
                    _ if self.n[n.from].on == i => f,
                    0 => own(1),
                    _ => Kin {
                        branch: i,
                        level: 2,
                        ..f
                    },
                }
            };
            if n.from != NONE && k.level > 0 {
                let v = sub(n.p, self.n[n.from].p);
                k.way = o[n.from].way + dot(v, v).sqrt();
            }
            o.push(k);
        }
        let far = o.iter().map(|k| k.way).fold(1e-9, f64::max);
        for k in &mut o {
            k.way /= far;
        }
        o
    }

    /// Branches as paths from foot to end, with the node each begins with; a side branch starts inside its parent.
    fn paths(&self, kin: &[Kin]) -> Vec<(usize, Vec<Way>)> {
        let mut o = vec![];
        for i in 0..self.n.len() {
            let f = self.n[i].from;
            if f != NONE && self.n[f].on == i {
                continue;
            }
            let mut v = vec![];
            if f != NONE {
                v.push((self.n[f].p, self.n[i].r, kin[f].way));
            }
            let mut k = i;
            while k != NONE {
                v.push((self.n[k].p, self.n[k].r, kin[k].way));
                k = self.n[k].on;
            }
            if v.len() > 1 {
                o.push((i, v));
            }
        }
        o
    }
}

/// Direction, width and strength of each root where it leaves the trunk: unevenly round, each its own size.
pub(crate) fn lobes(g: &mut Rng) -> Vec<[f64; 3]> {
    let count = 4 + (g.u() * 4.0) as usize;
    let turn = g.u() * TAU;
    (0..count)
        .map(|i| {
            let a = turn + TAU * (i as f64 + 0.7 * (g.u() - 0.5)) / count as f64;
            [a.rem_euclid(TAU), 0.24 + 0.16 * g.u(), 0.45 + 0.75 * g.u()]
        })
        .collect()
}

/// How much wider the trunk is at `q` round it, `low` radii above the ground.
pub(crate) fn spread(lobes: &[[f64; 3]], q: f64, low: f64) -> f64 {
    let lobe: f64 = lobes
        .iter()
        .map(|l| {
            let d = (q - l[0] + PI).rem_euclid(TAU) - PI;
            l[2] * (-(d / l[1]).powi(2)).exp()
        })
        .sum();
    0.20 * (-low / 1.6).exp() + 0.75 * lobe * (-low / 0.75).exp()
}

/// The root that goes on from a lobe of a trunk with radius `r`: it winds and dives. Place, radius, way from the middle.
pub(crate) fn root(l: &[f64; 3], r: f64, flare: f64, q: [f64; 3], n: usize) -> Vec<Way> {
    let long = r * flare * (2.2 + 3.2 * q[0]) * l[2].min(1.0);
    let w = [q[1] * TAU, 0.16 + 0.2 * q[2]];
    (0..=n)
        .map(|k| {
            let t = k as f64 / n as f64;
            let d = r * 0.55 + (long + r * 0.45) * t;
            let a = l[0] + w[1] * ((t * 5.0 + w[0]).sin() - w[0].sin()) * t.sqrt();
            let own = r * mix(0.30, 0.05, t.powf(0.8)) * l[2].clamp(0.6, 1.0) * flare.min(1.2);
            let z = r * 0.42 * flare * (-t * 4.5).exp() - own * mix(0.25, 1.1, t * t);
            ([a.cos() * d, a.sin() * d, z], own, d)
        })
        .collect()
}

/// Bark pictures round wood that is `round` metres round, and pictures a metre along it. Thick wood has whole ones, so
/// the picture closes; on thin wood it is not drawn smaller than a quarter of its size and has a seam.
pub(crate) fn pictures(round: f64) -> (f64, f64) {
    let least = crate::bark::METRES * 0.25;
    let n = if round < least {
        round / least
    } else {
        (round / crate::bark::METRES).round().max(1.0)
    };
    (n, n / round.max(1e-9))
}

/// Trunk that stands in the ground: its rings are closer where the roots leave it.
fn planted(path: &[Way], lod: usize) -> Vec<Way> {
    let r = path[0].1;
    let low: &[f64] = match lod {
        0 => &[-0.35, 0.0, 0.12, 0.28, 0.5, 0.8, 1.2, 1.7, 2.4],
        1 => &[-0.35, 0.0, 0.4, 1.0, 2.0],
        _ => &[-0.35],
    };
    let mut o = vec![];
    for k in low {
        let z = k * r;
        let i = path.iter().skip(1).position(|w| w.0[2] > z);
        let i = i.unwrap_or(path.len() - 2);
        let (a, b) = (path[i], path[i + 1]);
        let t = (z - a.0[2]) / (b.0[2] - a.0[2]).max(1e-9);
        o.push((mix3(a.0, b.0, t), mix(a.1, b.1, t.max(0.0)), 0.0));
    }
    let top = low[low.len() - 1].max(0.0) * r;
    o.extend(path.iter().skip(1).filter(|w| w.0[2] > top + 0.3 * r));
    o
}

/// Where a tube meets the ground.
#[derive(Clone, Copy)]
enum Foot<'a> {
    None,
    /// The lobes of its roots, and how far they spread.
    Lobes(&'a [[f64; 3]], f64),
    /// It is a root itself.
    Root,
}

/// A tube along `path`; the end closes in a point.
fn tube(m: &mut Plant, path: &[Way], sides: usize, bark: Kind, foot: Foot, seed: u64) {
    let mut x = [1.0, 0.0, 0.0];
    let mut ring: Vec<Corner> = vec![];
    let mut along = 0.0;
    let n = path.len();
    let thick = path[0].1;
    let (round, per) = pictures(TAU * thick);
    // the grain winds a little; on birch, whose marks lie across, more, so that no scar stands above its copy
    let twist = match bark {
        Kind::Oak => 0.05,
        Kind::Birch => 0.38,
        Kind::Fir => 0.21,
    };
    for (i, (p, r, give)) in path.iter().enumerate() {
        let a = path[i.saturating_sub(1)].0;
        let b = path[(i + 1).min(n - 1)].0;
        let t = unit(sub(b, a));
        x = off(x, t);
        let y = cross(t, x);
        if i > 0 {
            let v = sub(*p, path[i - 1].0);
            // finer higher up, where the same pictures go round less wood
            along += dot(v, v).sqrt() * per * (thick / r.max(1e-6)).clamp(1.0, 6.0).sqrt();
        }
        let end = i + 1 == n;
        let mut now = vec![];
        for j in 0..sides {
            let q = TAU * j as f64 / sides as f64;
            // roots spread at the foot, ridges run up thick wood
            let low = match foot {
                Foot::Lobes(l, flare) => flare * spread(l, q, p[2].max(-0.1 * r) / r.max(1e-6)),
                _ => 0.0,
            };
            let ridge = if sides >= 10 {
                let w = noise([q.cos() * 5.0, q.sin() * 5.0, along * 1.3], seed);
                0.07 * w * if bark == Kind::Birch { 0.4 } else { 1.0 }
            } else {
                0.0
            };
            let rr = if end { r * 0.3 } else { *r } * (1.0 + low + ridge);
            let v = add(*p, add(mul(x, q.cos() * rr), mul(y, q.sin() * rr)));
            let at = m.vert(v, *give);
            let s = noise([v[0] * 9.0, v[1] * 9.0, v[2] * 3.0], seed ^ 5);
            // the picture has the colours, this is what changes over the plant
            let k = 0.95 + 0.05 * s - 0.8 * ridge;
            // earth sticks to the foot, and to a root all along
            let up = match foot {
                Foot::None => 9.0,
                Foot::Lobes(..) => p[2] / thick,
                Foot::Root => 0.0,
            };
            let k = k * mix(0.62, 1.0, ss(-0.2, 1.4, up + 0.8 * s));
            let c = if bark == Kind::Birch {
                // white wood stands on a dark rough foot; young wood is brown
                let c = mix3([0.40, 0.37, 0.35], [1.0; 3], ss(0.6, 5.0, up + 2.6 * s));
                mix3([0.40, 0.34, 0.31], c, ss(0.010, 0.035, *r))
            } else {
                let young = mix(0.72, 1.0, ss(0.006, 0.05, *r));
                [young, young, young]
            };
            let u = round * j as f64 / sides as f64 + twist * along;
            now.push((at, [u, along], c.map(|x| (x * k).clamp(0.0, 1.0))));
        }
        if i > 0 {
            for j in 0..sides {
                let k = (j + 1) % sides;
                // the seam's far side ends the last picture
                let u = |mut c: Corner| {
                    if k == 0 {
                        c.1[0] += round;
                    }
                    c
                };
                face(&mut m.m, &[ring[j], u(ring[k]), u(now[k]), now[j]], 1);
            }
        }
        if end && sides > 2 {
            face(&mut m.m, &now, 1);
        }
        ring = now;
    }
}

/// The trunk with its foot: lobes, and roots that go on from them into the ground.
fn stand(m: &mut Plant, path: &[Way], sides: usize, bark: Kind, flare: f64, seed: u64, lod: usize) {
    let mut g = Rng::new(seed ^ 0xf007);
    let lobes = lobes(&mut g);
    tube(
        m,
        &planted(path, lod),
        sides,
        bark,
        Foot::Lobes(&lobes, flare),
        seed,
    );
    for (i, l) in lobes.iter().enumerate() {
        let q: [f64; 3] = std::array::from_fn(|_| g.u());
        if lod < 2 {
            // short and thick: it is under the earth half a metre from the trunk
            let r = path[0].1;
            let way = root(l, r, flare, [0.35 * q[0], q[1], q[2]], [14, 6][lod]);
            let way: Vec<Way> = way
                .iter()
                .enumerate()
                .map(|(k, (p, own, _))| {
                    let t = k as f64 / (way.len() - 1) as f64;
                    let o = [path[0].0[0], path[0].0[1], -0.45 * r * t * t];
                    (add(*p, o), own * mix(1.5, 1.2, t), 0.0)
                })
                .collect();
            let seed = seed ^ (i as u64 + 1);
            tube(m, &way, [12, 5][lod], bark, Foot::Root, seed);
        }
    }
}

/// Dead twigs low on the trunk, bare and crooked, each with a fork.
fn dead(m: &mut Plant, path: &[Way], h: f64, high: [f64; 2], bark: Kind, seed: u64, lod: usize) {
    if lod == 2 {
        return;
    }
    let mut g = Rng::new(seed ^ 0xdead);
    let count = 2 + (g.u() * 2.0) as usize;
    let turn = g.u() * TAU;
    for i in 0..count {
        let q: [f64; 4] = std::array::from_fn(|_| g.u());
        let z = h * mix(high[0], high[1], (i as f64 + q[0]) / count as f64);
        let k = path.iter().position(|w| w.0[2] > z).unwrap_or(1).max(1);
        let (a, b) = (path[k - 1], path[k]);
        let t = (z - a.0[2]) / (b.0[2] - a.0[2]).max(1e-9);
        let o = mix3(a.0, b.0, t);
        let a = turn + i as f64 * 2.399_963 + q[1];
        let l = (h * mix(0.045, 0.10, q[2])).min(1.3);
        let own = phase(seed, 4, i);
        m.on = Piece {
            pivot: o,
            level: 1,
            phase: own,
            limb: own,
            ..Default::default()
        };
        let r = l * 0.021;
        let mut way = |o: P3, d: P3, l: f64, r: f64, n: usize, from: f64| -> Vec<Way> {
            let (mut p, mut d) = (o, unit(d));
            let mut v = vec![];
            for i in 0..=n {
                let t = i as f64 / n as f64;
                v.push((p, r * mix(1.0, 0.35, t), from + 0.08 * t));
                d = unit(add(d, add(mul(any(&mut g), 0.33), [0.0, 0.0, -0.03])));
                p = add(p, mul(d, l / n as f64));
            }
            v
        };
        let main = way(
            o,
            [a.cos(), a.sin(), mix(-0.25, 0.35, q[3])],
            l + path[0].1,
            r,
            7,
            0.0,
        );
        let to = sub(main[5].0, main[4].0);
        let fork = add(unit(to), [-a.sin() * 0.8, a.cos() * 0.8, 0.25]);
        let fork = way(main[4].0, fork, l * 0.38, r * 0.6, 4, main[4].2);
        let sides = [5, 3][lod];
        tube(m, &main, sides, bark, Foot::None, seed);
        tube(m, &fork, [4, 3][lod], bark, Foot::None, seed);
    }
}

/// Every n-th node of thin wood, always both ends.
fn thin_out(path: &[Way], every: usize) -> Vec<Way> {
    let last = path.len() - 1;
    let keep = |i: &usize| *i == 0 || *i == last || i.is_multiple_of(every);
    (0..path.len()).filter(keep).map(|i| path[i]).collect()
}

/// A crown to fill and what grows in it.
struct Crown {
    size: f64,
    middle: P3,
    /// Half width, half height.
    half: [f64; 2],
    light: usize,
    up: f64,
    foot: f64,
    leaves: f64,
    /// Square metres of leaves (one side).
    area: f64,
    green: P3,
    hang: f64,
    autumn: f64,
    bark: Kind,
    leaf: Kind,
    /// Leaves against those of a grown plant.
    grown: f64,
    /// Heights of the dead twigs, in heights of the plant.
    dead: Option<[f64; 2]>,
}

impl Crown {
    fn points(&self, g: &mut Rng, seed: u64) -> Vec<P3> {
        let mut o = vec![];
        for _ in 0..self.light * 20 {
            if o.len() == self.light {
                break;
            }
            // more towards the outside, where the light is; flatter below
            let d = any(g);
            let r = g.u().powf(0.42);
            let low = if d[2] < 0.0 { 0.72 } else { 1.0 };
            let bump = 1.0 + 0.25 * noise(mul(d, 2.2), seed ^ 21);
            let q = [
                d[0] * r * self.half[0] * bump,
                d[1] * r * self.half[0] * bump,
                d[2] * r * self.half[1] * bump * low,
            ];
            let p = add(self.middle, q);
            // clumps with sky between them
            let k = 3.4 / self.half[0].max(self.half[1]);
            if noise(mul(p, k), seed ^ 3) > -0.28 && p[2] > 0.02 * self.size {
                o.push(p);
            }
        }
        o
    }

    fn build(&self, m: &mut Plant, wood: &mut Wood, seed: u64, lod: usize) {
        let mut g = Rng::new(seed ^ 0x7ee);
        let h = self.size;
        let light = self.points(&mut g, seed);
        wood.grow(&light, h / 46.0, h, &mut g, self.up);
        wood.thicken(h * 0.0008, h * self.foot);
        wood.soften(2);
        let kin = wood.kin();
        for (i, (node, path)) in wood.paths(&kin).iter().enumerate() {
            let k = kin[*node];
            m.on = Piece {
                pivot: path[0].0,
                level: k.level,
                phase: phase(seed, 1, k.branch),
                limb: phase(seed, 1, k.limb),
                ..Default::default()
            };
            let r = path[0].1 / h;
            let (sides, every) = match lod {
                0 if r > 0.010 => (16, 1),
                0 if r > 0.004 => (8, 1),
                0 if r > 0.0016 => (5, 2),
                0 => (3, 3),
                1 if r > 0.010 => (8, 2),
                1 if r > 0.004 => (5, 3),
                1 if r > 0.0016 => (3, 4),
                2 if r > 0.010 => (5, 4),
                2 if r > 0.004 => (3, 6),
                _ => continue,
            };
            let stands = r > 0.010 && path[0].0[2] < h * 0.01;
            let thin = thin_out(path, every);
            if stands {
                stand(m, &thin, [30, 12, 5][lod], self.bark, 1.25, seed, lod);
                if let Some(high) = self.dead {
                    dead(m, path, h, high, self.bark, seed, lod);
                }
            } else {
                tube(m, &thin, sides, self.bark, Foot::None, seed + i as u64);
            }
        }
        self.leaves(m, wood, &kin, seed, lod);
    }

    fn leaves(&self, m: &mut Plant, wood: &Wood, kin: &[Kin], seed: u64, lod: usize) {
        let h = self.size;
        let ends: Vec<usize> = (0..wood.n.len())
            .filter(|i| wood.n[*i].r < h * 0.0021 && wood.n[*i].from != NONE)
            .collect();
        // the same twigs at every detail
        let most = 16_000.0;
        // birch twigs hang from each other
        let strand = if self.hang > 0.5 { 2 } else { 1 };
        let own = self.grown;
        let need =
            self.leaves * self.area / ((2 * strand) as f64 * sprig::cover(self.leaf) * own * own);
        let own = own * (need / most).max(1.0).sqrt();
        let count = need.min(most) as usize;
        let twigs: Vec<_> = (0..4).map(|i| sprig::Sprig::new(self.leaf, i)).collect();
        if ends.is_empty() || count == 0 {
            return;
        }
        // a high tree would have millions: from there on one leaf stands for several
        let all: usize =
            twigs.iter().map(sprig::Sprig::count).sum::<usize>() / 4 * count * 2 * strand;
        let few = match lod {
            1 => (all * 4).div_ceil(1_000_000),
            _ => (all * 2).div_ceil(90_000).max(6),
        };
        let mut g = Rng::new(seed ^ 0x1eaf);
        for k in 0..count {
            // the same draws at every detail, so the levels share their leaves
            let q: [f64; 9] = std::array::from_fn(|_| g.u());
            let i = ends[(q[0] * ends.len() as f64) as usize % ends.len()];
            let (a, b) = (wood.n[wood.n[i].from].p, wood.n[i].p);
            let along = unit(sub(b, a));
            let turn = k as f64 * 2.399_963 + q[1];
            let x = off([0.3, 0.2, 1.0], along);
            let y = cross(along, x);
            let side = add(mul(x, turn.cos()), mul(y, turn.sin()));
            let v = sub(b, self.middle);
            let out = [
                v[0] / self.half[0],
                v[1] / self.half[0],
                v[2] / self.half[1],
            ];
            let depth = dot(out, out).sqrt().min(1.15);
            let out = unit(out);
            let jig = [q[2] - 0.5, q[3] - 0.5, q[4] - 0.5];
            let d = add(mul(along, 0.5), add(mul(side, 0.9), mul(out, 0.35)));
            let d = add(d, [0.0, 0.0, -self.hang]);
            let up = add(mul(out, 0.55), add(mul(jig, 1.3), [0.0, 0.0, 0.75]));
            let tone = noise(mul(b, 14.0 / h), seed ^ 77);
            let mut c = self.green;
            c = mix3(
                c,
                [c[0] * 1.9, c[1] * 1.45, c[2] * 0.8],
                0.5 * q[7] + 0.25 * tone,
            );
            if self.autumn > 0.0 {
                let a = ss(0.0, 0.5, self.autumn * 1.5 - 0.5 * q[8] + 0.25 * tone);
                let dry = mix3(
                    [0.42, 0.25, 0.025],
                    [0.33, 0.06, 0.015],
                    ss(0.4, 1.0, self.autumn * q[7] + 0.3 * tone),
                );
                c = mix3(c, dry, a);
            }
            let s = mix(0.80, 1.05, ss(0.3, 1.0, depth)) * (0.82 + 0.36 * q[8]);
            let k2 = own * mix(0.7, 1.45, q[7] * q[7]);
            let d = unit(d);
            let n = off(up, d);
            let held = mix3(a, b, q[5]);
            let o = sub(held, mul(d, 0.05 * k2));
            m.on = Piece {
                pivot: held,
                level: 3,
                phase: phase(seed, 3, k),
                limb: phase(seed, 1, kin[i].limb),
                give: [mix(kin[wood.n[i].from].way, kin[i].way, q[5]), 0.0],
            };
            let plain = mul(c, s);
            let c = sprig::tint(self.leaf, plain);
            let w = sprig::square(self.leaf) * k2;
            let (mut o, mut d, mut n) = (o, d, n);
            for i in 0..strand {
                // two cards that cross
                for (j, roll) in [(0, 0.0), (1, 1.22)] {
                    // no two leave the same way
                    let aside = if j == 1 { 0.5 * (q[6] - 0.5) } else { 0.0 };
                    let d = unit(add(d, mul(cross(n, d), aside)));
                    let n = off(n, d);
                    let n = add(mul(n, f64::cos(roll)), mul(cross(n, d), f64::sin(roll)));
                    let sort = k + j + i;
                    let (twig, from) = (&twigs[sort % 4], m.m.faces.len());
                    if lod > 0 {
                        twig.put(m, self.leaf, [o, d, n], k2, plain, (few, lod == 2));
                    } else {
                        Card {
                            kind: self.leaf,
                            sort,
                            k: k2,
                            spans: 3,
                            fold: true,
                        }
                        .put(m, [o, d, n], c, [m.on.give[0], 0.0]);
                    }
                    let area = twig.area(self.leaf) * k2 * k2;
                    m.leafy(from, [add(o, mul(d, 0.5 * w)), n], area, w);
                }
                o = add(o, add(mul(d, 0.88 * w), [0.0, 0.0, -0.12 * w]));
                d = unit(add(d, [0.0, 0.0, -1.1]));
                n = off(n, d);
            }
        }
    }
}

pub(crate) fn tree(p: &Params, b: &mut B) -> Result<(), String> {
    let (h, seed, lod) = (p.f("h"), p.i("seed") as u64, detail(p));
    let wide = p.f("wide");
    let mut m = Plant::default();
    if p.s("kind") == "fir" {
        fir(&mut m, h, wide, p.f("leaves"), p.f("autumn"), seed, lod);
        m.shade();
        b.plant(m.m, m.sway);
        return Ok(());
    }
    let birch = p.s("kind") == "birch";
    let grown = (h / 5.0).min(1.0).sqrt();
    let c = if birch {
        Crown {
            size: h,
            middle: [0.0, 0.0, h * 0.60],
            half: [h * 0.19 * wide, h * 0.39],
            light: 800,
            up: 0.25,
            foot: 0.014,
            leaves: p.f("leaves"),
            area: 1.56 * h * h,
            green: paint(BIRCH_LEAF, LEAF_TONE),
            hang: 0.9,
            autumn: p.f("autumn"),
            bark: Kind::Birch,
            leaf: Kind::Birch,
            grown,
            dead: Some([0.10, 0.30]),
        }
    } else {
        Crown {
            size: h,
            middle: [0.0, 0.0, h * 0.63],
            half: [h * 0.42 * wide, h * 0.35],
            light: 1100,
            up: 0.10,
            foot: 0.027,
            leaves: p.f("leaves"),
            area: 2.45 * h * h,
            green: paint(OAK_LEAF, LEAF_TONE),
            hang: 0.2,
            autumn: p.f("autumn"),
            bark: Kind::Oak,
            leaf: Kind::Oak,
            grown,
            dead: Some([0.14, 0.34]),
        }
    };
    // the bole, then a leader into the crown
    let mut g = Rng::new(seed ^ 0xb01e);
    let mut w = Wood::default();
    let top = if birch { 0.90 } else { 0.40 + 0.08 * g.u() };
    let lean = [0.05 * g.n(), 0.05 * g.n(), 1.0];
    let (mut at, mut last) = ([0.0; 3], NONE);
    let mut d = lean;
    while at[2] < h * top {
        last = w.push(at, last);
        d = unit(add(d, [0.10 * g.n(), 0.10 * g.n(), 0.12]));
        at = add(at, mul(d, h / 46.0));
    }
    c.build(&mut m, &mut w, seed, lod);
    m.shade();
    b.plant(m.m, m.sway);
    Ok(())
}

pub(crate) fn bush(p: &Params, b: &mut B) -> Result<(), String> {
    let (h, w, seed) = (p.f("h"), p.f("w"), p.i("seed") as u64);
    let size = h.max(w * 0.8) * 1.15;
    let mut m = Plant::default();
    let mut g = Rng::new(seed ^ 0xb5);
    let mut wood = Wood::default();
    let stems = 5 + (g.u() * 4.0) as usize;
    for i in 0..stems {
        let a = TAU * (i as f64 + 0.6 * g.u()) / stems as f64;
        let r = w * 0.05 * (0.4 + g.u());
        let foot = wood.push([a.cos() * r, a.sin() * r, 0.0], NONE);
        let tall = h * (0.12 + 0.10 * g.u());
        wood.push([a.cos() * r * 2.2, a.sin() * r * 2.2, tall], foot);
    }
    Crown {
        size,
        middle: [0.0, 0.0, h * 0.50],
        half: [w * 0.48, h * 0.52],
        light: 700,
        up: 0.12,
        foot: 0.009,
        leaves: p.f("leaves") * 0.6,
        area: 6.6 * size * size,
        green: paint(OAK_LEAF, LEAF_TONE),
        hang: 0.1,
        autumn: p.f("autumn"),
        bark: Kind::Oak,
        leaf: Kind::Birch,
        grown: 0.8 * (h / 1.2).min(1.0).sqrt(),
        dead: None,
    }
    .build(&mut m, &mut wood, seed, detail(p));
    m.shade();
    b.plant(m.m, m.sway);
    Ok(())
}

/// What a Norway spruce needle throws back and lets through together, without the gloss on it (linear). Read from
/// fig. 6 of Hovi, Mõttus and others 2020, Silva Fennica 54(2) 10270 (single sphere)
/// and taken to sRGB under D65: thrown back 0.091 0.117 0.051, of it 0.04 gloss; let through 0.020 0.033 0.001.
const NEEDLE: P3 = [0.071, 0.110, 0.012];
/// Light and dark twigs and needles, on average, as a factor of the light.
const NEEDLE_TONE: P3 = [0.775; 3];
/// The same for summer leaves of pedunculate oak, and of birches, from fig. 1c of Hovi, Raitio and Rautiainen 2017,
/// Silva Fennica 51(4) 7753: 0.124 0.175 0.044 and 0.176 0.251 0.064, of it 0.04 gloss.
const OAK_LEAF: P3 = [0.084, 0.135, 0.004];
const BIRCH_LEAF: P3 = [0.136, 0.211, 0.024];
/// Yellower and darker leaves, on average; found by the test below.
const LEAF_TONE: P3 = [1.57, 1.23, 0.87];

/// Linear to sRGB, lightened so that the mean over a plant is `c`.
fn paint(c: P3, tone: P3) -> P3 {
    [0, 1, 2].map(|k| 1.055 * (c[k] / tone[k]).max(0.0032).powf(1.0 / 2.4) - 0.055)
}

/// Whorls of limbs on a straight stem; flat sprays of twigs along each, needles along those.
fn fir(m: &mut Plant, h: f64, wide: f64, leaves: f64, autumn: f64, seed: u64, lod: usize) {
    let mut g = Rng::new(seed ^ 0xf1);
    let mut own = Rng::new(seed ^ 0xf1f1);
    // a trunk leans a little, bows, and has bends where a top once broke
    let [lean, bow, kink] = [0.030, 0.022, 0.005].map(|k| {
        let (a, r) = (TAU * own.u(), k * h * (0.5 + 0.5 * own.u()));
        [a.cos() * r, a.sin() * r]
    });
    let bends = 7.0 + 5.0 * own.u();
    let stem = |t: f64| {
        let w = [
            t * t,
            (t * PI).sin(),
            (t * bends).sin() * ss(0.0, 0.2, t) * (1.0 - t),
        ];
        let at = |i: usize| lean[i] * w[0] + bow[i] * w[1] + kink[i] * w[2];
        [at(0), at(1), t * h]
    };
    // the side with more light grows longer
    let sunny = TAU * own.u();
    let n = [40, 14, 6][lod];
    let path = |n: usize| -> Vec<Way> {
        (0..=n)
            .map(|i| i as f64 / n as f64)
            .map(|t| (stem(t), h * mix(0.0135, 0.0012, t.powf(0.8)), 0.0))
            .collect()
    };
    let trunk = phase(seed, 1, 0);
    m.on = Piece {
        phase: trunk,
        limb: trunk,
        ..Default::default()
    };
    stand(m, &path(n), [30, 12, 4][lod], Kind::Fir, 1.1, seed, lod);
    dead(m, &path(40), h, [0.03, 0.09], Kind::Fir, seed, lod);
    // the longest way there can be: a limb and the twig at its end
    let far = h * (0.217 * wide + 0.03);
    let mut limb_no = 0;
    let green = paint(NEEDLE, NEEDLE_TONE);
    let young = green.map(|x| x * 1.15);
    let [green, young] = [green, young].map(|c| mix3(c, [0.42, 0.25, 0.13], autumn));
    let (mut t, mut turn) = (0.07, 0.0);
    while t < 0.985 {
        let limbs = 5 + (g.u() * 3.0) as usize;
        turn += 0.7 + 0.5 * g.u();
        // good and bad years: whorls differ in length, in how they hang and in the way to the next
        let year: [f64; 3] = std::array::from_fn(|_| own.u());
        for i in 0..limbs {
            let q: [f64; 5] = std::array::from_fn(|_| g.u());
            let [bent, lost] = std::array::from_fn(|_| own.u());
            let a = turn + TAU * (i as f64 + 0.75 * (q[0] - 0.5)) / limbs as f64;
            let t = t + 0.016 * (q[1] - 0.5);
            // longest a little above the ground, a gap here and there
            let shape = (1.0 - t).powf(0.86) * mix(0.72, 1.0, ss(0.05, 0.22, t)) + 0.012;
            let grown = (0.66 + 0.52 * q[2])
                * mix(0.78, 1.22, year[0])
                * (1.0 + 0.13 * (a - sunny).cos())
                * if lost < 0.07 { 0.45 } else { 1.0 };
            let long = h * 0.235 * wide * shape * grown.min(1.12);
            let out = [a.cos(), a.sin(), 0.0];
            let across = [-a.sin(), a.cos(), 0.0];
            // low limbs hang and lift their tips, high ones reach up
            let free = ss(0.04, 0.25, t);
            let rise = mix(-0.42, 0.75, t.powf(1.3))
                + free * (0.40 * (year[1] - 0.5) + 0.26 * (q[3] - 0.5));
            let bent = 0.30 * (bent - 0.5);
            let at = |s: f64| {
                let z = long * (rise * s + 0.24 * s * s * s);
                let way = add(mul(out, long * s), mul(across, long * bent * s * s));
                add(stem(t), add(way, [0.0, 0.0, z]))
            };
            limb_no += 1;
            let own = phase(seed, 1, limb_no);
            m.on = Piece {
                pivot: at(0.0),
                level: 1,
                phase: own,
                limb: own,
                ..Default::default()
            };
            let r = h * 0.0030 * (long / (0.2 * h)).clamp(0.25, 1.2);
            let k = [5, 3, 2][lod];
            if lod < 2 || long > 0.1 * h {
                let limb: Vec<Way> = (0..=k)
                    .map(|j| j as f64 / k as f64)
                    .map(|s| (at(s), r * (1.0 - 0.85 * s), s * long / far))
                    .collect();
                tube(m, &limb, [5, 3, 3][lod], Kind::Fir, Foot::None, seed);
            }
            let gap = h * [0.0125, 0.0125, 0.034][lod];
            let twigs = ((long / gap) as usize).max(2);
            // draws of its own: a detail with fewer twigs goes on with the same tree
            let mut g = Rng::new(seed ^ (limb_no as u64) << 40);
            for j in 0..=twigs {
                let s = (j as f64 + 0.35) / (twigs as f64 + 0.35);
                let s = mix(0.12, 1.0, s.min(1.0));
                let [u, v, w, x] = std::array::from_fn(|_| g.u());
                if w > leaves {
                    continue;
                }
                let e = 0.02;
                let along = unit(sub(at((s + e).min(1.0)), at((s - e).min(1.0 - 2.0 * e))));
                let side = if j == twigs {
                    0.0
                } else if j % 2 == 0 {
                    1.0
                } else {
                    -1.0
                };
                let len = (long * (1.0 - s) * 0.6 + h * 0.027) * (0.8 + 0.4 * u);
                let dir = add(mul(along, 0.75), mul(across, side * (0.8 + 0.2 * v)));
                let dir = unit(add(dir, [0.0, 0.0, -0.12 - 0.2 * x]));
                let up = off([0.0, 0.0, 1.0], dir);
                let tone = mix(0.55, 1.15, s) * (0.75 + 0.5 * v);
                // young ends are lighter
                let c = mix3(green, young, 0.55 * ss(0.6, 1.0, s) * u);
                let twig = limb_no * 1000 + j;
                m.on = Piece {
                    pivot: at(s),
                    level: 2,
                    phase: phase(seed, 2, twig),
                    limb: own,
                    give: [s * long / far, 1.0 / far],
                };
                let mut g = Rng::new(seed ^ (twig as u64) << 20);
                spray(m, at(s), dir, up, len, h, lod, mul(c, tone), &mut g);
            }
        }
        t += mix(0.031, 0.017, t) * (0.85 + 0.3 * g.u()) * mix(0.62, 1.42, year[2]);
    }
}

/// One twig of a fir with its needles.
#[allow(clippy::too_many_arguments)]
fn spray(m: &mut Plant, o: P3, d: P3, up: P3, l: f64, h: f64, lod: usize, c: P3, g: &mut Rng) {
    // cards one after the other along the twig, crossed
    let kind = Kind::Fir;
    static NEEDLES: LazyLock<f64> = LazyLock::new(|| sprig::cover(Kind::Fir));
    let one = 0.93 * sprig::square(kind);
    let own = (h / 5.0).min(1.0).sqrt() * [1.0, 1.25, 2.6][lod];
    let n = (l / (one * own)).round().max(1.0);
    let step = l / n;
    let side = cross(up, d);
    let c = sprig::tint(kind, mul(c, [1.02, 1.04, 1.07][lod]));
    for i in 0..n as usize {
        let q: [f64; 3] = std::array::from_fn(|_| g.u());
        let o = add(o, mul(d, i as f64 * step));
        let rolls = [0.9 * (q[0] - 0.5), 1.25 + 0.4 * (q[1] - 0.5)];
        for (j, a) in rolls.into_iter().enumerate() {
            let n = add(mul(up, a.cos()), mul(side, a.sin()));
            let give = [m.on.give[0] + m.on.give[1] * i as f64 * step, m.on.give[1]];
            let (k, from) = (step / one * [1.0, 0.8][j], m.m.faces.len());
            Card {
                kind,
                sort: i + j + (q[2] * 4.0) as usize,
                k,
                spans: [2, 2, 1][lod],
                fold: false,
            }
            .put(m, [o, d, n], c, give);
            m.leafy(from, [add(o, mul(d, 0.5 * step)), n], *NEEDLES * k * k, step);
        }
    }
}

pub(crate) fn tuft(p: &Params, b: &mut B) -> Result<(), String> {
    let (h, w, lod) = (p.f("h"), p.f("w"), detail(p));
    let mut m = Plant::default();
    let seed = p.i("seed") as u64;
    let mut g = Rng::new(seed ^ 0x9a55);
    let every = [1, 3, 8][lod];
    let segs = [5, 3, 2][lod];
    for i in 0..p.i("blades") as usize {
        let q: [f64; 8] = std::array::from_fn(|_| g.u());
        if !i.is_multiple_of(every) {
            continue;
        }
        let a = q[0] * TAU;
        let r = 0.5 * w * q[1].sqrt();
        let foot = [a.cos() * r, a.sin() * r, 0.0];
        // leans away from the middle, with a will of its own
        let a = a + (q[2] - 0.5) * 2.6;
        let out = [a.cos(), a.sin(), 0.0];
        let face_to = a + (q[3] - 0.5) * 1.6;
        let across = [-face_to.sin(), face_to.cos(), 0.0];
        let l = h * mix(0.42, 1.0, q[4].powf(0.7));
        let bend = p.f("bend") * mix(0.35, 1.2, q[5]);
        let half = h * 0.0075 * (0.7 + 0.6 * q[6]) * [1.0, 1.8, 3.0][lod];
        let straw = q[7] < p.f("dry");
        let c = if straw {
            [0.36, 0.27, 0.12]
        } else {
            mix3([0.085, 0.190, 0.035], [0.17, 0.28, 0.06], q[6])
        };
        let own = phase(seed, 1, i);
        m.on = Piece {
            pivot: foot,
            level: 1,
            phase: own,
            limb: own,
            ..Default::default()
        };
        let mut last: Option<[Corner; 2]> = None;
        for j in 0..=segs {
            let t = j as f64 / segs as f64;
            let p = add(foot, mul(out, l * (0.08 * t + 0.55 * bend * t * t)));
            let p = add(p, [0.0, 0.0, l * (t - 0.34 * bend * t * t * t)]);
            let wide = half * (1.0 - t.powf(2.2)).max(0.0);
            let k = c.map(|x| (x * mix(0.35, 1.25, ss(0.0, 0.7, t))).clamp(0.0, 1.0));
            let mut v = |s: f64| -> Corner {
                let p = add(p, mul(across, s * wide));
                (m.vert(p, t), [0.5 + 0.5 * s, t], k)
            };
            if j == segs {
                let e = v(0.0);
                if let Some([a, b]) = last {
                    face(&mut m.m, &[a, b, e], 0);
                }
            } else {
                let e = [v(-1.0), v(1.0)];
                if let Some([a, b]) = last {
                    face(&mut m.m, &[a, b, e[1], e[0]], 0);
                }
                last = Some(e);
            }
        }
    }
    b.plant(m.m, m.sway);
    Ok(())
}

pub(crate) fn stone(p: &Params, b: &mut B) -> Result<(), String> {
    let (size, sharp, seed) = (p.f("size"), p.f("sharp"), p.i("seed") as u64);
    let mut g = Rng::new(seed ^ 0x570e);
    // broken off along flat faces, then worn
    let cuts: Vec<(P3, f64)> = (0..13)
        .map(|_| (any(&mut g), 0.42 + 0.46 * g.u()))
        .collect();
    let worn = mix(3.5, 34.0, sharp);
    let shape = |d: P3| {
        let s: f64 = cuts
            .iter()
            .map(|(n, k)| (dot(d, *n).max(0.0) / k).powf(worn))
            .sum();
        let r = (s + 1.0).powf(-1.0 / worn);
        let rough = 0.045 * noise(mul(d, 3.0), seed)
            + mix(0.006, 0.022, sharp) * noise(mul(d, 9.0), seed ^ 1)
            + mix(0.002, 0.010, sharp) * noise(mul(d, 24.0), seed ^ 2);
        mul(d, r * (1.0 + rough))
    };
    let (dirs, faces) = ball([4, 3, 1][detail(p)]);
    let slim = 0.68 + 0.22 * g.u();
    let mut at: Vec<P3> = dirs
        .iter()
        .map(|d| {
            let v = shape(*d);
            [v[0], v[1] * slim, v[2] * p.f("flat")]
        })
        .collect();
    let span = |k: usize| {
        let lo = at.iter().map(|v| v[k]).fold(f64::MAX, f64::min);
        (lo, at.iter().map(|v| v[k]).fold(f64::MIN, f64::max))
    };
    let ((x0, x1), (y0, y1), (z0, _)) = (span(0), span(1), span(2));
    let k = size / (x1 - x0).max(y1 - y0);
    let mid = [(x0 + x1) * 0.5, (y0 + y1) * 0.5, z0];
    for v in &mut at {
        *v = mul(sub(*v, mid), k);
    }
    let mut m = PolyMesh::new();
    let base = mix3([0.20, 0.19, 0.175], [0.30, 0.27, 0.23], g.u());
    let color = |d: P3| {
        let a = noise(mul(d, 4.0), seed ^ 11) + 0.6 * noise(mul(d, 13.0), seed ^ 12);
        let c = base.map(|x| x * (1.0 + 0.30 * a));
        // pale lichen on top
        let l = ss(0.35, 0.6, noise(mul(d, 7.0), seed ^ 13)) * ss(0.2, 0.7, d[2]);
        mix3(c, [0.40, 0.40, 0.30], 0.5 * l).map(|x| x.clamp(0.0, 1.0))
    };
    for v in &at {
        m.verts.push(Vec3::new(v[0], v[1], v[2]));
    }
    for f in faces {
        let n = cross(sub(at[f[1]], at[f[0]]), sub(at[f[2]], at[f[0]])).map(f64::abs);
        let (i, j) = if n[2] >= n[0] && n[2] >= n[1] {
            (0, 1)
        } else if n[0] >= n[1] {
            (1, 2)
        } else {
            (0, 2)
        };
        let c = f.map(|v| (v, [at[v][i] / size, at[v][j] / size], color(dirs[v])));
        face(&mut m, &c, 0);
    }
    b.sheet(m);
    Ok(())
}

/// A ball of triangles: an icosahedron with each face cut in four, `n` times.
fn ball(n: usize) -> (Vec<P3>, Vec<[usize; 3]>) {
    let mut v: Vec<P3> = vec![[0.0, 0.0, 1.0]];
    for (z, turn) in [(1.0, 0.0), (-1.0, 0.5)] {
        for i in 0..5 {
            let a = TAU * (i as f64 + turn) / 5.0;
            let s = 1.0 / 5f64.sqrt();
            v.push([2.0 * s * a.cos(), 2.0 * s * a.sin(), z * s]);
        }
    }
    v.push([0.0, 0.0, -1.0]);
    let mut f = vec![];
    for i in 0..5 {
        let j = (i + 1) % 5;
        f.push([0, 1 + i, 1 + j]);
        f.push([1 + i, 6 + i, 1 + j]);
        f.push([1 + j, 6 + i, 6 + j]);
        f.push([11, 6 + j, 6 + i]);
    }
    for _ in 0..n {
        let mut mids = std::collections::HashMap::new();
        let mut next = vec![];
        for [a, b, c] in f {
            let mut half = |a: usize, b: usize| {
                *mids.entry((a.min(b), a.max(b))).or_insert_with(|| {
                    v.push(unit(add(v[a], v[b])));
                    v.len() - 1
                })
            };
            let (p, q, r) = (half(a, b), half(b, c), half(c, a));
            next.extend([[a, p, r], [p, b, q], [r, q, c], [p, q, r]]);
        }
        f = next;
    }
    (v, f)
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
    /// Triangles, bounds, leaf area.
    fn look(part: &str, s: &str) -> (usize, [f64; 6], f64) {
        let m = make(part, &kv(s)).expect(s).mesh;
        let mut b = [1e9, 1e9, 1e9, -1e9, -1e9, -1e9];
        for v in &m.verts {
            for (k, x) in [v.x, v.y, v.z].into_iter().enumerate() {
                b[k] = f64::min(b[k], x);
                b[k + 3] = f64::max(b[k + 3], x);
            }
        }
        let mut area = 0.0;
        for f in m.faces.iter().filter(|f| f.mat_id == 0) {
            let p: Vec<_> = f.verts.iter().map(|v| m.verts[*v]).collect();
            for i in 1..p.len() - 1 {
                let (a, b) = (
                    super::sub([p[i].x, p[i].y, p[i].z], [p[0].x, p[0].y, p[0].z]),
                    super::sub(
                        [p[i + 1].x, p[i + 1].y, p[i + 1].z],
                        [p[0].x, p[0].y, p[0].z],
                    ),
                );
                let c = super::cross(a, b);
                area += super::dot(c, c).sqrt() / 2.0;
            }
        }
        let tris = m.faces.iter().map(|f| f.verts.len() - 2).sum();
        assert!(m.faces.iter().all(|f| f.colors.len() == f.verts.len()
            && f.uvs.len() == f.verts.len()
            && f.colors.iter().flatten().all(|x| (0.0..=1.0).contains(x))));
        (tris, b, area)
    }

    /// Triangles: `near` is cards; `mid` and `far` are leaves as shapes, more triangles and still faster to draw (docs/PARTS.md).
    #[test]
    fn details_are_one_plant() {
        for (part, s, budget) in [
            ("tree", "kind=oak h=13", [150_000, 1_050_000, 100_000]),
            ("tree", "kind=birch h=13", [150_000, 1_050_000, 100_000]),
            ("tree", "kind=oak h=40", [420_000, 1_050_000, 135_000]),
            ("tree", "kind=fir h=13", [150_000, 40_000, 12_000]),
            ("bush", "seed=2", [60_000, 400_000, 60_000]),
            ("tuft", "seed=2", [500, 100, 30]),
            ("stone", "seed=2", [5120, 1280, 80]),
        ] {
            let v = ["near", "mid", "far"].map(|d| look(part, &format!("{s} detail={d}")));
            eprintln!("{part} {s} {:?}", v.each_ref().map(|x| x.0));
            for (x, b) in v.iter().zip(budget) {
                assert!(x.0 <= b, "{part} {s}: {} triangles", x.0);
            }
            let tall = |x: &(usize, [f64; 6], f64)| x.1[5];
            assert!((tall(&v[0]) / tall(&v[2]) - 1.0).abs() < 0.12, "{part} {s}");
            if part == "bush" || part == "tree" {
                // of a card only what the picture shows is leaf
                let on = |d: &str| {
                    let def = crate::find(part).expect(part);
                    let p = crate::params::resolve(
                        def.name,
                        def.params,
                        &kv(&format!("{s} detail={d}")),
                    );
                    crate::sprig::of(part, &p.expect(s)).map_or(1.0, |k| {
                        crate::sprig::cover(k) / crate::sprig::square(k).powi(2)
                    })
                };
                let r =
                    [(1, "mid"), (2, "far")].map(|(i, d)| v[i].2 * on(d) / (v[0].2 * on("near")));
                eprintln!("  leaf area against near {r:.2?}");
                if s != "kind=fir h=13" {
                    assert!(
                        r.iter().all(|r| (0.7..1.35).contains(r)),
                        "{part} {s}: leaf area {r:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn wind_finds_what_hangs_on_what() {
        for (part, s, levels) in [
            ("tree", "kind=oak", [true, true, true, true]),
            ("tree", "kind=birch h=5", [true, true, true, true]),
            ("tree", "kind=fir", [true, true, true, false]),
            ("bush", "seed=3", [false, true, true, true]),
            ("tuft", "", [false, true, false, false]),
        ] {
            let v = ["near", "mid", "far"].map(|d| {
                let m = make(part, &kv(&format!("{s} detail={d}"))).expect(s);
                assert_eq!(m.sway.len(), m.mesh.verts.len(), "{part} {s}");
                m
            });
            let near = &v[0];
            let has: [bool; 4] =
                std::array::from_fn(|l| near.sway.iter().any(|x| x.level == l as u8));
            assert_eq!(has, levels, "{part} {s}");
            // nothing on the trunk gives, the farthest tip gives most
            assert!(near.sway.iter().all(|x| x.level > 0 || x.give == 0));
            let most = near.sway.iter().map(|x| x.give).max().unwrap_or(0);
            assert!(most > 215, "{part} {s}: {most}");
            // a twig with leaves sits at its pivot and moves as one with what holds it
            let mut leaf = std::collections::HashMap::new();
            for (p, x) in near.mesh.verts.iter().zip(&near.sway) {
                if x.level == 3 {
                    let q = x.pivot.map(f64::from);
                    let d = super::sub([p.x, p.y, p.z], q);
                    assert!(super::dot(d, d).sqrt() < 1.1, "{part} {s}: {d:?}");
                    let held = leaf.entry(x.pivot.map(f32::to_bits)).or_insert(*x);
                    assert_eq!(held, x, "{part} {s}");
                }
            }
            // a piece that is there at two details is the same piece
            let pieces = |m: &crate::Made| -> std::collections::HashSet<_> {
                let key =
                    |x: &crate::build::Sway| (x.pivot.map(f32::to_bits), x.level, x.phase, x.limb);
                m.sway.iter().map(key).collect()
            };
            let all = pieces(near);
            for (m, far) in v[1..].iter().zip([false, true]) {
                let mut own = pieces(m);
                if far && s == "kind=fir" {
                    // a far twig stands for several
                    own.retain(|p| p.1 < 2);
                    assert!(own.len() > 40);
                }
                let same = own.intersection(&all).count();
                assert_eq!(same, own.len(), "{part} {s}: {} of {}", same, own.len());
            }
            // numbers differ from limb to limb
            let limbs: std::collections::HashSet<u8> = near.sway.iter().map(|x| x.limb).collect();
            assert!(limbs.len() > 4, "{part} {s}: {}", limbs.len());
        }
        assert!(make("stone", &[]).expect("stone").sway.is_empty());
    }

    /// Needles and leaves are on average as light as measured ones, near and far.
    #[test]
    fn leaves_have_the_measured_colour() {
        for (part, kind, want) in [
            ("tree", "kind=fir", super::NEEDLE),
            ("tree", "kind=oak", super::OAK_LEAF),
            ("tree", "kind=birch", super::BIRCH_LEAF),
            ("bush", "seed=2", super::OAK_LEAF),
        ] {
            for detail in ["near", "mid", "far"] {
                let made = make(part, &kv(&format!("{kind} detail={detail}"))).expect(kind);
                let m = &made.mesh;
                let (mut sum, mut all) = ([0.0; 3], 0.0);
                for f in m.faces.iter().filter(|f| f.mat_id == 0) {
                    let at = |i: usize| m.verts[f.verts[i]];
                    let v = [0, 1, 2].map(|i| [at(i).x, at(i).y, at(i).z]);
                    let c = super::cross(super::sub(v[1], v[0]), super::sub(v[2], v[0]));
                    let area = super::dot(c, c).sqrt();
                    all += area * f.colors.len() as f64;
                    for c in &f.colors {
                        for i in 0..3 {
                            sum[i] += area * f64::from(crate::build::srgb_to_linear(c[i]));
                        }
                    }
                }
                // a card has the picture on it, a shape does not
                let card = crate::sprig::of(part, &made.params).is_some();
                let light = if card { crate::sprig::LIGHT } else { 1.0 };
                // and each step is as light as its crown needs
                let sort = match kind {
                    "kind=fir" => crate::bark::Kind::Fir,
                    "kind=oak" => crate::bark::Kind::Oak,
                    _ => crate::bark::Kind::Birch,
                };
                let light = light / crate::sprig::tone(sort, super::detail(&made.params));
                let mean = sum.map(|x| x / all * light);
                eprintln!("{part} {kind} {detail} {mean:.4?}");
                for (a, b) in mean.iter().zip(want) {
                    // a thousandth is nothing to see in the dark blue
                    let near = (a / b - 1.0).abs() < 0.12 || (a - b).abs() < 0.001;
                    assert!(near, "{part} {kind} {detail}: {mean:?}, not {want:?}");
                }
            }
        }
    }

    /// Thick wood has whole bark pictures round it, and the foot spreads into the ground.
    #[test]
    fn trunk_stands_on_roots_and_its_bark_closes() {
        for (kind, thick, d) in [
            ("oak", 0.027, "near"),
            ("birch", 0.014, "mid"),
            ("fir", 0.0135, "near"),
            ("oak", 0.027, "far"),
        ] {
            let m = make(
                "tree",
                &kv(&format!("kind={kind} h=12 leaves=0 detail={d}")),
            );
            let m = m.expect(kind).mesh;
            let foot = m.verts.iter().filter(|v| v.z < 0.02);
            let foot = foot.map(|v| v.x.hypot(v.y)).fold(0.0, f64::max);
            assert!(foot > 1.6 * thick * 12.0, "{kind} {d}: {foot}");
            assert!(m.verts.iter().any(|v| v.z < -0.02), "{kind} {d}");
            let id = m.faces[0].verts[0];
            let u = m.faces.iter().flat_map(|f| f.verts.iter().zip(&f.uvs));
            let u = u.filter(|(v, _)| **v == id).map(|(_, u)| f64::from(u[0]));
            let u = u.fold(0.0, f64::max);
            assert!(u >= 1.0 && u.fract() == 0.0, "{kind} {d}: {u}");
        }
    }

    #[test]
    fn as_big_as_asked() {
        for (kind, h) in [("oak", 8.0), ("birch", 12.0), ("fir", 20.0)] {
            let (_, b, _) = look("tree", &format!("kind={kind} h={h} detail=mid"));
            assert!((b[5] / h - 1.0).abs() < 0.12, "{kind}: {b:?}");
            assert!(b[2] > -0.02 * h, "{kind}: {b:?}");
        }
        let (_, b, _) = look("stone", "size=0.8 flat=0.5");
        assert!((b[3] - b[0]).max(b[4] - b[1]) - 0.8 < 1e-6 && b[2].abs() < 1e-9);
    }

    #[test]
    fn stone_is_closed() {
        let m = make("stone", &kv("sharp=1")).expect("stone").mesh;
        let mut e = std::collections::HashMap::new();
        for f in &m.faces {
            for i in 0..3 {
                *e.entry((f.verts[i], f.verts[(i + 1) % 3])).or_insert(0) += 1;
            }
        }
        assert!(e
            .iter()
            .all(|((a, b), n)| *n == 1 && e.contains_key(&(*b, *a))));
    }

    #[test]
    fn seeds_give_variants() {
        for part in ["tree", "bush", "tuft", "stone"] {
            let v = |s: u32| {
                make(part, &kv(&format!("seed={s} detail=far")))
                    .expect(part)
                    .glb()
                    .expect("glb")
            };
            assert!(v(1) != v(2) && v(2) != v(3) && v(1) == v(1), "{part}");
        }
    }
}

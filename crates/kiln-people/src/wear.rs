//! Clothes: cut by rule to a person's measures while the arms are still a little up, then hung on the body once, with
//! gravity, while the arms come down. What is left is a mesh with its folds.
use crate::geo::*;
use crate::model::Model;
use crate::person::Body;
use crate::rig::Bind;
use crate::zones::line;
use rayon::prelude::*;
use std::collections::HashMap;

/// How a piece is cut. Heights are those of the mean person (1.71 m), lengths in metres.
#[derive(Clone, Copy, Debug)]
pub struct Cut {
    pub name: &'static str,
    pub kind: Kind,
    /// Where it ends at the bottom.
    pub hem: f32,
    /// Where the sleeves end: 0 the shoulder, 1 the elbow, 2 the wrist.
    pub sleeve: f32,
    /// How far down the neck opening lies, from the root of the neck.
    pub neck: f32,
    /// How much wider than the person: around the trunk, and the sleeves as a share of the arm.
    pub ease: f32,
    pub loose: f32,
    /// The last of the sleeves, as a share of the arm there. Legs of trousers: how wide they are at the thigh (`loose`),
    /// the knee and the hem, all as shares of the thigh.
    pub cuff: f32,
    pub knee: f32,
    /// How hard it is to bend: 0 silk, 1 heavy denim.
    pub stiff: f32,
    /// How thick it is.
    pub thick: f32,
    /// The colour, how rough, how much it shines at the edge, and which weave.
    pub cloth: ([f32; 3], f32, f32, &'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Top,
    Trousers,
}

pub const CUTS: [Cut; 5] = [
    Cut { name: "tee", kind: Kind::Top, hem: 0.875, sleeve: 0.62, neck: 0.0, ease: 0.055, loose: 1.20, cuff: 1.24, knee: 0.0, stiff: 0.22, thick: 0.0012, cloth: ([0.60, 0.60, 0.59], 0.92, 0.12, "jersey") },
    Cut { name: "sweater", kind: Kind::Top, hem: 0.865, sleeve: 1.96, neck: -0.004, ease: 0.12, loose: 1.30, cuff: 1.12, knee: 0.0, stiff: 0.45, thick: 0.0028, cloth: ([0.21, 0.24, 0.30], 0.9, 0.5, "knit") },
    Cut { name: "jeans", kind: Kind::Trousers, hem: 0.055, sleeve: 0.0, neck: 0.0, ease: 0.02, loose: 1.11, cuff: 0.72, knee: 0.81, stiff: 0.85, thick: 0.0014, cloth: ([0.050, 0.085, 0.165], 0.85, 0.15, "denim") },
    Cut { name: "chinos", kind: Kind::Trousers, hem: 0.062, sleeve: 0.0, neck: 0.0, ease: 0.025, loose: 1.13, cuff: 0.67, knee: 0.80, stiff: 0.5, thick: 0.001, cloth: ([0.36, 0.27, 0.17], 0.8, 0.2, "twill") },
    Cut { name: "shorts", kind: Kind::Trousers, hem: 0.52, sleeve: 0.0, neck: 0.0, ease: 0.03, loose: 1.17, cuff: 1.13, knee: 1.13, stiff: 0.5, thick: 0.001, cloth: ([0.16, 0.18, 0.13], 0.85, 0.2, "twill") },
];

#[derive(Default)]
pub struct Mesh {
    pub v: Vec<V>,
    pub n: Vec<V>,
    /// Places in the weave, in units of 5 cm; a point at a seam comes twice.
    pub uv: Vec<[f32; 2]>,
    pub f: Vec<[u32; 3]>,
    /// The joints it goes with and how much of each.
    pub bind: Vec<[(u32, f32); 4]>,
    /// How much of the colour is left there, for cloth that wears; else empty.
    pub colour: Vec<V>,
}

/// What a piece lies on besides the body: the shoes under trousers, left and right, and which points of the body they hide.
#[derive(Default)]
pub struct Under {
    pub shoes: Option<[Surface; 2]>,
    pub hidden: Vec<bool>,
    /// The trousers under this piece as they hang, and the joints they go with.
    pub trousers: Option<(Surface, Vec<Bind>)>,
}

/// A finished piece.
#[derive(Default)]
pub struct Garment {
    pub cloth: Mesh,
    /// The ribbed bands: at the neck, and of a sweater at the hem and the wrists.
    pub band: Mesh,
    pub thread: Mesh,
    /// The points of the body that are hidden for sure.
    pub hidden: Vec<bool>,
    /// Those that would come through, and where they lie under it.
    pub pressed: Vec<(usize, V)>,
    /// Of a top: what it hides.
    trunk: Option<Trunk>,
    /// The one layer of cloth that all of it is made from, in larger triangles, to be simulated when the body moves. Its colour says
    /// what holds it, as [`holds`] has it: red goes with the skin, green rests on it, blue is more room in centimetres.
    pub sim: Mesh,
    /// The way from each point of that to where it lay before it hung.
    pub cut: Vec<V>,
}

/// The trunk of a top, for the trousers under it.
struct Trunk {
    on: Surface,
    /// How far above the hem its points are.
    high: Vec<f32>,
    held: Vec<[(u32, f32); 4]>,
    thick: f32,
}

/// How far down the arms are when a piece is cut, from half way up (0) to hanging (1): as a shirt that lies on a table.
const CUT_AT: f32 = 0.6;

/// A point of a piece of cloth before it is hung.
#[derive(Clone, Copy, Default)]
struct P {
    /// On this person as the piece is cut.
    a: V,
    n: V,
    /// On the mean person, in the model's own axes.
    m: V,
    /// How much of it is arm, and how far along it lies: 0 the shoulder, 1 the elbow, 2 the wrist.
    arm: f32,
    s: f32,
}

impl P {
    fn mix(&self, b: &P, t: f32) -> P {
        P { a: mix(self.a, b.a, t), n: unit(mix(self.n, b.n, t)), m: mix(self.m, b.m, t), arm: self.arm + (b.arm - self.arm) * t, s: self.s + (b.s - self.s) * t }
    }
}

fn own(p: V) -> V {
    [p[0], p[2], -p[1]]
}

/// What a point of the body is for a tailor. `v`: the body as the piece is cut.
fn measure(m: &Model, b: &Body, v: &[V]) -> Vec<P> {
    let n = normals(v, &b.f);
    let (mut arms, mut joints) = ([0u64; 2], [[[0.0f32; 3]; 3]; 2]);
    for (k, side) in ["left", "right"].iter().enumerate() {
        for (i, name) in m.names.iter().enumerate() {
            if name.starts_with(side) && (name.ends_with("_arm") || name.contains("elbow") || name.contains("hand")) {
                arms[k] |= 1 << i;
            }
        }
        joints[k] = ["arm", "elbow", "hand"].map(|j| m.joints[m.joint(&format!("{side}_{j}"))]);
    }
    (0..m.rest.len())
        .map(|i| {
            let p = m.rest[i];
            let k = usize::from(p[0] < 0.0);
            let arm = m.bind[i].iter().filter(|(j, _)| arms[k] >> j & 1 == 1).map(|b| b.1).sum();
            let [a, e, h] = joints[k];
            let along = |a: V, b: V| dot(sub(p, a), sub(b, a)) / dot(sub(b, a), sub(b, a));
            let s = along(a, e).min(1.0) + along(e, h).max(0.0);
            P { a: v[i], n: n[i], m: own(p), arm, s }
        })
        .collect()
}

/// What holds a point of the cloth: whether it goes with the skin like a waistband, whether it rests on the shoulders or the hips
/// and carries the rest, and how much more room it needs. Two coarse meshes on each other need some, and so does a shoe with its edges.
fn holds(kind: Kind, under: &Under, p: &P) -> (bool, bool, f32) {
    match kind {
        Kind::Top => (false, p.m[1] > 1.405 && p.arm < 0.6, if under.trousers.is_some() { 0.0022 * smooth(1.045, 1.015, p.m[1]) } else { 0.0 }),
        Kind::Trousers => (p.m[1] > 0.988, p.m[1] > 0.985, if under.shoes.is_some() { 0.0035 * smooth(0.19, 0.15, p.m[1]) } else { 0.0 }),
    }
}

/// How far inside the edges of the piece a point lies, in metres: neck, hem, sleeve.
fn inside(c: &Cut, p: &P) -> [f32; 3] {
    let [x, y, z] = p.m;
    match c.kind {
        Kind::Top => {
            // below a line round the root of the neck: by the angle from the front, 8 cm from the middle
            const NECK: [(f32, f32); 15] = [(0.0, 1.404), (10.0, 1.4045), (20.0, 1.4065), (30.0, 1.4105), (40.0, 1.4165), (50.0, 1.425), (60.0, 1.435), (70.0, 1.445), (80.0, 1.453), (90.0, 1.457), (100.0, 1.4575), (120.0, 1.451), (140.0, 1.442), (160.0, 1.436), (180.0, 1.434)];
            let round = x.abs().atan2(z + 0.005).to_degrees();
            let neck = line(round, &NECK) - c.neck * (1.0 - round / 360.0) - y;
            [neck, y - c.hem, if p.arm > 0.15 { (c.sleeve - p.s) * 0.27 } else { 1.0 }]
        }
        // the waist sits a little lower in front
        Kind::Trousers => [1.010 - 0.018 * smooth(0.0, 0.10, z) - y, y - c.hem, if x.abs() > 0.26 || p.arm > 0.2 { -1.0 } else { 1.0 }],
    }
}

/// Cuts a mesh along `d = 0` and keeps what is above. A corner close to the line moves onto it, so no slivers are left.
fn clip(p: &mut Vec<P>, f: Vec<[u32; 3]>, value: impl Fn(&P) -> f32) -> Vec<[u32; 3]> {
    let mut d: Vec<f32> = p.iter().map(&value).collect();
    let old = p.clone();
    let mut moved = vec![false; p.len()];
    for t in &f {
        for k in 0..3 {
            let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
            if (d[a] < 0.0) == (d[b] < 0.0) || moved[a] || moved[b] {
                continue;
            }
            let x = d[a] / (d[a] - d[b]);
            let q = if x < 0.25 { a } else if x > 0.75 { b } else { continue };
            p[q] = old[a].mix(&old[b], x);
            (d[q], moved[q]) = (0.0, true);
        }
    }
    let mut new: HashMap<(u32, u32), u32> = HashMap::new();
    let mut out = vec![];
    for t in f {
        let v = t.map(|i| d[i as usize]);
        if v.iter().all(|v| *v <= 0.0) {
            continue;
        }
        if v.iter().all(|v| *v >= 0.0) {
            out.push(t);
            continue;
        }
        let mut ring = vec![];
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let (da, db) = (v[k], v[(k + 1) % 3]);
            if da >= 0.0 {
                ring.push(a);
            }
            if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
                ring.push(*new.entry((a.min(b), a.max(b))).or_insert_with(|| {
                    let q = p[a as usize].mix(&p[b as usize], da / (da - db));
                    p.push(q);
                    p.len() as u32 - 1
                }));
            }
        }
        for k in 1..ring.len().saturating_sub(1) {
            out.push([ring[0], ring[k], ring[k + 1]]);
        }
    }
    out
}

/// Only the points that faces use.
fn tidy(p: &mut Vec<P>, f: &mut [[u32; 3]]) {
    let mut to = vec![u32::MAX; p.len()];
    let mut q = vec![];
    for i in f.iter_mut().flatten() {
        if to[*i as usize] == u32::MAX {
            to[*i as usize] = q.len() as u32;
            q.push(p[*i as usize]);
        }
        *i = to[*i as usize];
    }
    *p = q;
}

/// Every triangle in four.
fn finer(p: &mut Vec<P>, f: &[[u32; 3]]) -> Vec<[u32; 3]> {
    let mut new: HashMap<(u32, u32), u32> = HashMap::new();
    let mut mid = |a: u32, b: u32, p: &mut Vec<P>| {
        *new.entry((a.min(b), a.max(b))).or_insert_with(|| {
            let q = p[a as usize].mix(&p[b as usize], 0.5);
            p.push(q);
            p.len() as u32 - 1
        })
    };
    let mut out = Vec::with_capacity(f.len() * 4);
    for &[a, b, c] in f {
        let (x, y, z) = (mid(a, b, p), mid(b, c, p), mid(c, a, p));
        out.extend([[a, x, z], [x, b, y], [z, y, c], [x, y, z]]);
    }
    out
}

/// The edges of a mesh with the corners across from them; none across: the rim.
fn edges(f: &[[u32; 3]]) -> Vec<(u32, u32, [u32; 2])> {
    let mut e: Vec<(u32, u32, u32)> = f.iter().flat_map(|t| (0..3).map(|k| { let (a, b) = (t[k], t[(k + 1) % 3]); (a.min(b), a.max(b), t[(k + 2) % 3]) })).collect();
    e.sort_unstable();
    e.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).map(|c| (c[0].0, c[0].1, [c[0].2, c.get(1).map_or(u32::MAX, |c| c.2)])).collect()
}

/// Around the convex shape of points.
fn hull(p: &[[f32; 2]]) -> f32 {
    // widths over all directions: the mean width times pi
    const N: usize = 48;
    (0..N).map(|k| { let (s, c) = (std::f32::consts::PI * k as f32 / N as f32).sin_cos(); let (lo, hi) = p.iter().fold((f32::MAX, f32::MIN), |a, q| { let d = q[0] * c + q[1] * s; (a.0.min(d), a.1.max(d)) }); hi - lo }).sum::<f32>() * std::f32::consts::PI / N as f32
}

/// The girth and the middle of the points at each height, `None` where there are too few.
struct Rings {
    lo: f32,
    step: f32,
    at: Vec<Option<(f32, [f32; 2])>>,
}

impl Rings {
    fn new(p: impl Iterator<Item = V> + Clone) -> Rings {
        let step = 0.012;
        let (lo, hi) = p.clone().fold((f32::MAX, f32::MIN), |a, q| (a.0.min(q[2]), a.1.max(q[2])));
        let n = ((hi - lo) / step) as usize + 1;
        let mut list: Vec<Vec<[f32; 2]>> = vec![vec![]; n];
        for q in p {
            list[(((q[2] - lo) / step) as usize).min(n - 1)].push([q[0], q[1]]);
        }
        let at = list.iter().map(|l| (l.len() > 11).then(|| {
            let end = |k: usize| l.iter().fold((f32::MAX, f32::MIN), |a, q| (a.0.min(q[k]), a.1.max(q[k])));
            let (x, y) = (end(0), end(1));
            (hull(l), [(x.0 + x.1) * 0.5, (y.0 + y.1) * 0.5])
        })).collect();
        Rings { lo, step, at }
    }
    fn get(&self, z: f32) -> (f32, [f32; 2]) {
        let x = ((z - self.lo) / self.step - 0.5).clamp(0.0, self.at.len() as f32 - 1.0);
        let i = x as usize;
        let near = |i: usize| (0..self.at.len()).filter_map(|k| self.at[k].map(|a| (k.abs_diff(i), a))).min_by_key(|a| a.0).map_or((1.0, [0.0; 2]), |a| a.1);
        let (a, b, t) = (near(i), near((i + 1).min(self.at.len() - 1)), x - i as f32);
        (a.0 + (b.0 - a.0) * t, [a.1[0] + (b.1[0] - a.1[0]) * t, a.1[1] + (b.1[1] - a.1[1]) * t])
    }
}

/// The piece as it is sewn: how far apart its points are when nothing pulls.
/// `j`: the joints of the body as the piece is cut.
fn sew(c: &Cut, j: &[V], m: &Model, p: &[P], f: &[[u32; 3]]) -> Vec<V> {
    let joint = |n: &str| j[m.joint(n)];
    let mut q: Vec<V> = match c.kind {
        Kind::Top => {
            let rings = Rings::new(p.iter().filter(|p| p.arm < 0.3).map(|p| p.a));
            let pit = joint("left_arm")[2] - 0.085;
            let low = p.iter().fold(f32::MAX, |a, p| a.min(p.a[2]));
            // as wide as the widest place below the arms: it falls straight
            let wide = (0..40).map(|k| rings.get(low + (pit - low) * k as f32 / 39.0).0).fold(0.0, f32::max) + c.ease;
            let arms = ["left", "right"].map(|s| ["arm", "elbow", "hand"].map(|j| joint(&format!("{s}_{j}"))));
            p.iter()
                .map(|p| {
                    let (g, mid) = rings.get(p.a[2]);
                    let k = 1.035 + (wide / g - 1.035) * smooth(pit + 0.11, pit - 0.03, p.a[2]);
                    let trunk = [mid[0] + (p.a[0] - mid[0]) * k, mid[1] + (p.a[1] - mid[1]) * k, p.a[2]];
                    let [a, e, h] = arms[usize::from(p.m[0] < 0.0)];
                    let x = if p.s < 1.0 { on(a, sub(e, a), p.s) } else { on(e, sub(h, e), p.s - 1.0) };
                    let end = smooth(c.sleeve - 0.30, c.sleeve - 0.04, p.s);
                    let arm = on(x, sub(p.a, x), c.loose + (c.cuff - c.loose) * end);
                    mix(trunk, arm, smooth(0.0, 0.32, p.s) * smooth(0.2, 0.8, p.arm))
                })
                .collect()
        }
        Kind::Trousers => {
            let crotch = 0.80;
            let of = |s: f32| p.iter().filter(move |p| p.m[1] < crotch - 0.03 && p.m[0] * s > 0.0);
            let legs = [1.0f32, -1.0].map(|s| {
                let rings = Rings::new(of(s).map(|p| p.a));
                // where a height of the mean person lies on this one
                let high = |y: f32| { let (z, n) = of(s).filter(|p| (p.m[1] - y).abs() < 0.012).fold((0.0, 0.0f32), |a, p| (a.0 + p.a[2], a.1 + 1.0)); z / n.max(1.0) };
                let (up, low) = (high(0.72), high(c.hem + 0.012));
                let (thigh, from) = rings.get(up);
                (thigh, up, low, from, rings.get(low).1, rings)
            });
            let top = Rings::new(p.iter().filter(|p| p.m[1] > crotch).map(|p| p.a));
            p.iter()
                .map(|p| {
                    let (a, y) = (p.a, p.m[1]);
                    let (g, mid) = top.get(a[2]);
                    let k = 1.0 + c.ease / g * smooth(1.0, 0.93, y) + 0.012;
                    let hip = [mid[0] + (a[0] - mid[0]) * k, mid[1] + (a[1] - mid[1]) * k, a[2]];
                    let (thigh, up, low, from, to, rings) = &legs[usize::from(p.m[0] < 0.0)];
                    // higher up a ring is no longer whole
                    let (g, mid) = rings.get(a[2].min(up + 0.012));
                    // a leg of trousers is a straight pipe: it knows nothing of the calf but that it has to fit in
                    let round = (thigh * line(y, &[(c.hem, c.cuff), (c.hem.max(0.46) + 0.01, c.knee), (0.72, c.loose), (crotch, c.loose * 1.05)])).max(1.05 * g);
                    let t = ((up - a[2]) / (up - low)).clamp(0.0, 1.0);
                    let at = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t];
                    let straight = smooth(0.74, 0.58, y);
                    let at = [mid[0] + (at[0] - mid[0]) * straight, mid[1] + (at[1] - mid[1]) * straight];
                    let d = [a[0] - mid[0], a[1] - mid[1]];
                    let k = round / g + (round / std::f32::consts::TAU / d[0].hypot(d[1]).max(1e-4) - round / g) * straight;
                    let leg = [at[0] + d[0] * k, at[1] + d[1] * k, a[2]];
                    mix(hip, leg, smooth(crotch + 0.01, crotch - 0.10, y))
                })
                .collect()
        }
    };
    // no cloth is cut to every hollow of a body
    even_out(&mut q, f);
    q
}

/// Takes the small bumps out of places on a mesh; the rim stays.
fn even_out(q: &mut [V], f: &[[u32; 3]]) {
    let e = edges(f);
    let mut rim = vec![false; q.len()];
    e.iter().filter(|e| e.2[1] == u32::MAX).for_each(|e| (rim[e.0 as usize], rim[e.1 as usize]) = (true, true));
    for k in 0..24 {
        let mut sum = vec![([0.0f32; 3], 0.0f32); q.len()];
        for (a, b, _) in &e {
            let (a, b) = (*a as usize, *b as usize);
            sum[a] = (add(sum[a].0, q[b]), sum[a].1 + 1.0);
            sum[b] = (add(sum[b].0, q[a]), sum[b].1 + 1.0);
        }
        // there and back, so that it does not shrink
        let w = if k % 2 == 0 { 0.5 } else { -0.52 };
        for i in 0..q.len() {
            if !rim[i] {
                q[i] = mix(q[i], mul(sum[i].0, 1.0 / sum[i].1), w);
            }
        }
    }
}

/// The body on its way from where a piece is cut to standing at ease. In parts: a sleeve looks for its arm and not for
/// the trunk beside it, which has the arm against it and would push the sleeve right into the arm.
struct Moving<'a> {
    m: &'a Model,
    b: &'a Body,
    /// The trunk or the hips, the left limb, the right limb: points and faces.
    parts: [(Vec<u32>, Vec<[u32; 3]>); 3],
    /// The points where a part was cut off.
    ends: [Vec<bool>; 3],
    /// The points of an arm from the elbow on: the cloth of the trunk does not feel them. It would be pressed into a knot
    /// between them and the waist, which stays when the arm swings away.
    fore: [Vec<bool>; 3],
    /// How far each point of the trunk moves so that cloth spans over what is small.
    even: Vec<V>,
    under: &'a Under,
    kind: Kind,
}

const NONE: usize = usize::MAX;

/// Which parts of the body a point of the cloth stays out of, the one that matters more last.
fn off(kind: Kind, p: &P) -> [usize; 2] {
    let limb = if p.m[0] > 0.0 { 1 } else { 2 };
    match kind {
        Kind::Top if p.arm > 0.5 && p.s > 0.12 => [if p.s < 0.3 { 0 } else { NONE }, limb],
        Kind::Top => [limb, 0],
        Kind::Trousers if p.m[1] < 0.80 => [if p.m[1] > 0.75 { 0 } else { NONE }, limb],
        Kind::Trousers => [NONE, 0],
    }
}

/// All points and joints of the body so far on its way.
fn posed(m: &Model, b: &Body, t: f32) -> (Vec<V>, Vec<V>) {
    let (mut v, mut j) = (b.v0.clone(), b.j0.clone());
    let turns: Vec<_> = b.turns.iter().map(|x| (x.0, x.1, x.2 * t)).collect();
    m.pose(&mut v, &mut j, &turns);
    (v, j)
}

impl<'a> Moving<'a> {
    fn new(m: &'a Model, b: &'a Body, kind: Kind, all: &[P], under: &'a Under) -> Moving<'a> {
        let skin = m.bits(&["skin"]);
        let parts = [0, 1, 2].map(|k| {
            let is = |i: u32| {
                let p = &all[i as usize];
                let side = (p.m[0] > 0.0) == (k == 1);
                m.groups[i as usize] & skin != 0 && match kind {
                    Kind::Top if k == 0 => p.arm < 0.65 && (if under.trousers.is_some() { 0.972 } else { 0.72 }..1.50).contains(&p.m[1]),
                    Kind::Top => p.arm > 0.35 && p.s < 2.15 && side,
                    Kind::Trousers if k == 0 => p.arm < 0.5 && (0.74..1.12).contains(&p.m[1]),
                    Kind::Trousers => p.arm < 0.5 && p.m[1] < 0.83 && side,
                }
            };
            part(&b.f, b.v.len(), |t| t.iter().all(|i| is(*i)) && !t.iter().all(|i| kind == Kind::Trousers && k > 0 && under.shoes.is_some() && under.hidden[*i as usize]))
        });
        let ends = [0, 1, 2].map(|k: usize| {
            let mut e = vec![false; parts[k].0.len()];
            edges(&parts[k].1).iter().filter(|e| e.2[1] == u32::MAX).for_each(|x| (e[x.0 as usize], e[x.1 as usize]) = (true, true));
            e
        });
        let fore = [0, 1, 2].map(|k: usize| parts[k].0.iter().map(|i| kind == Kind::Top && k > 0 && all[*i as usize].s > 0.92).collect());
        let mut even = vec![[0.0; 3]; parts[0].0.len()];
        if kind == Kind::Top {
            let old: Vec<V> = parts[0].0.iter().map(|i| b.v0[*i as usize]).collect();
            let mut v = old.clone();
            let e = edges(&parts[0].1);
            for _ in 0..16 {
                let mut sum = vec![([0.0f32; 3], 0.0f32); v.len()];
                for (a, b, _) in &e {
                    let (a, b) = (*a as usize, *b as usize);
                    sum[a] = (add(sum[a].0, v[b]), sum[a].1 + 1.0);
                    sum[b] = (add(sum[b].0, v[a]), sum[b].1 + 1.0);
                }
                v.iter_mut().zip(sum).zip(&ends[0]).filter(|x| !x.1).for_each(|((v, s), _)| *v = mix(*v, mul(s.0, 1.0 / s.1.max(1.0)), 0.5));
            }
            // cloth spans over a hollow, but never under the skin
            let n = normals(&old, &parts[0].1);
            even.iter_mut().zip(v).zip(old).zip(n).for_each(|(((e, v), o), n)| *e = mul(n, dot(sub(v, o), n).max(0.0)));
        }
        Moving { m, b, parts, ends, fore, even, under, kind }
    }
    /// The nearest skin of part `k` for cloth that belongs to part `own`; none where that is only the edge at which the
    /// part was cut off.
    fn near(&self, s: &[Surface; 3], k: usize, own: usize, p: V) -> Option<Near> {
        let h = s.get(k)?.near(p, 0.04)?;
        let f = s[k].f[h.tri as usize];
        if own == 0 && f.iter().any(|i| self.fore[k].get(*i as usize).is_some_and(|e| *e)) {
            return None;
        }
        let end: f32 = (0..3).filter(|i| self.ends[k].get(f[*i] as usize).is_some_and(|e| *e)).map(|i| h.bary[i]).sum();
        (end < 0.99).then_some(h)
    }
    fn at(&self, t: f32) -> [Surface; 3] {
        let (v, _) = posed(self.m, self.b, t);
        [0, 1, 2].map(|k| {
            let mut p: Vec<V> = self.parts[k].0.iter().map(|i| v[*i as usize]).collect();
            let mut f = self.parts[k].1.clone();
            if k == 0 {
                p.iter_mut().zip(&self.even).for_each(|(p, e)| *p = add(*p, *e));
                if let Some((s, _)) = self.under.trousers.as_ref().filter(|_| self.kind == Kind::Top) {
                    let n = p.len() as u32;
                    p.extend(&s.v);
                    f.extend(s.f.iter().map(|t| t.map(|i| i + n)));
                }
            } else if let Some(s) = self.under.shoes.as_ref().filter(|_| self.kind == Kind::Trousers) {
                let n = p.len() as u32;
                p.extend(&s[k - 1].v);
                f.extend(s[k - 1].f.iter().map(|t| t.map(|i| i + n)));
            }
            Surface::new(p, f, 0.02)
        })
    }
}

/// Hangs the cloth on the body. `q`: as sewn, which is where it begins.
fn hang(c: &Cut, body: &Moving, p: &[P], q: &[V], f: &[[u32; 3]]) -> Vec<V> {
    // frames in which it only finds its place, in which the arms come down, and all
    const STILL: usize = 10;
    const LIFT: usize = 65;
    let frames = if c.kind == Kind::Top { 135 } else { 90 };
    const SUB: usize = 10;
    let dt = 1.0 / 60.0 / SUB as f32;
    let g = [0.0, 0.0, -5.0 * dt * dt];
    let hold: Vec<(bool, bool, f32)> = p.iter().map(|p| holds(c.kind, body.under, p)).collect();
    let gap: Vec<f32> = hold.iter().map(|h| 0.0022 + c.thick * 0.6 + h.2).collect();
    let e = edges(f);
    let pull: Vec<(u32, u32, f32)> = e.iter().map(|e| (e.0, e.1, len(sub(q[e.0 as usize], q[e.1 as usize])))).collect();
    // two triangles laid flat: how far apart are the corners across their edge
    let bend: Vec<(u32, u32, f32)> = e
        .iter()
        .filter(|e| e.2[1] != u32::MAX)
        .map(|&(a, b, [x, y])| {
            let [a, b, xx, yy] = [a, b, x, y].map(|i| q[i as usize]);
            let u = unit(sub(b, a));
            let flat = |p: V| { let d = sub(p, a); let s = dot(d, u); (s, len(on(d, u, -s))) };
            let ((s, h), (t, k)) = (flat(xx), flat(yy));
            (x, y, (s - t).hypot(h + k))
        })
        .collect();
    let soft = 4.0e-5 * (0.012f32).powf(c.stiff) / (dt * dt);
    // a hem is sewn double: it keeps its curve, a short one all round, a long one from hand to hand
    let mut hems: Vec<(u32, u32, f32)> = vec![];
    for l in loops(f, |_| true) {
        let long: f32 = (0..l.len()).map(|i| len(sub(q[l[i] as usize], q[l[(i + 1) % l.len()] as usize]))).sum();
        for off in [2, 3, 5, 8, 13].into_iter().filter(|o| *o * 3 < l.len() && (long < 0.6 || *o < 6)) {
            hems.extend((0..l.len()).map(|i| { let (a, b) = (l[i], l[(i + off) % l.len()]); (a, b, len(sub(q[a as usize], q[b as usize]))) }));
        }
    }
    // no point is farther from what carries it than the cloth is long
    let rope = ropes(&pull, &hold.iter().map(|h| h.1).collect::<Vec<_>>());
    let mut x = q.to_vec();
    let mut old = x.clone();
    let mut now = body.at(CUT_AT);
    let own: Vec<[usize; 2]> = p.iter().map(|p| off(c.kind, p)).collect();
    let pins: Vec<(usize, Near)> = (0..x.len()).filter(|i| hold[*i].0).filter_map(|i| Some((i, now[0].near(p[i].a, 0.03)?))).collect();
    let at = |s: &Surface, h: &Near| { let f = s.f[h.tri as usize]; (0..3).fold([0.0; 3], |a, k| on(a, s.v[f[k] as usize], h.bary[k])) };
    let turned = |s: &Surface, h: &Near| { let f = s.f[h.tri as usize]; unit((0..3).fold([0.0; 3], |a, k| on(a, s.n[f[k] as usize], h.bary[k]))) };
    for frame in 0..frames {
        let next = (c.kind == Kind::Top && (STILL..LIFT).contains(&frame)).then(|| body.at(CUT_AT + (1.0 - CUT_AT) * smooth(0.0, 1.0, (frame + 1 - STILL) as f32 / (LIFT - STILL) as f32)));
        // the nearest skin of each point, now and at the end of the frame
        let touch: Vec<[Option<[V; 4]>; 2]> = x
            .par_iter()
            .zip(&own)
            .map(|(x, own)| {
                own.map(|k| {
                    let h = body.near(&now, k, own[1], *x)?;
                    let to = &next.as_ref().unwrap_or(&now)[k];
                    Some([h.p, h.n, at(to, &h), turned(to, &h)])
                })
            })
            .collect();
        let damp = if frame < LIFT { 0.985 } else { 0.992 };
        for s in 0..SUB {
            let t = (s + 1) as f32 / SUB as f32;
            for (x, o) in x.iter_mut().zip(&mut old) {
                let v = if frame < STILL { [0.0; 3] } else { mul(sub(*x, *o), damp) };
                *o = *x;
                *x = add(add(*x, v), g);
            }
            for round in 0..2 {
                let one = |x: &mut [V], (a, b, l): &(u32, u32, f32)| {
                    let (a, b) = (*a as usize, *b as usize);
                    let d = sub(x[b], x[a]);
                    let n = len(d).max(1e-9);
                    // cloth gives way when pushed together: it folds
                    let k = 0.5 * (n - l) / n * if n < *l { 0.6 } else { 1.0 };
                    (x[a], x[b]) = (on(x[a], d, k), on(x[b], d, -k));
                };
                if round == 0 { pull.iter().for_each(|e| one(&mut x, e)) } else { pull.iter().rev().for_each(|e| one(&mut x, e)) }
            }
            for (a, b, l) in &bend {
                let (a, b) = (*a as usize, *b as usize);
                let d = sub(x[b], x[a]);
                let n = len(d).max(1e-9);
                let k = (n - l) / n / (2.0 + soft * 50.0 * l);
                (x[a], x[b]) = (on(x[a], d, k), on(x[b], d, -k));
            }
            for (a, b, l) in &hems {
                let (a, b) = (*a as usize, *b as usize);
                let d = sub(x[b], x[a]);
                let n = len(d).max(1e-9);
                let k = (n - l) / n * 0.12;
                (x[a], x[b]) = (on(x[a], d, k), on(x[b], d, -k));
            }
            for (i, (to, l)) in rope.iter().enumerate() {
                if *to as usize != i && *to != u32::MAX {
                    let d = sub(x[i], x[*to as usize]);
                    let n = len(d);
                    if n > l * 1.01 {
                        x[i] = on(x[i], d, -(n - l * 1.01) / n * 0.5);
                    }
                }
            }
            for (((x, o), h), gap) in x.iter_mut().zip(&mut old).zip(&touch).zip(&gap) {
                for [p0, n0, p1, n1] in h.iter().flatten() {
                    let (q, n) = (mix(*p0, *p1, t), unit(mix(*n0, *n1, t)));
                    let deep = gap - dot(sub(*x, q), n);
                    if deep <= 0.0 {
                        continue;
                    }
                    *x = on(*x, n, deep);
                    // pushed out, not thrown out
                    *o = on(*o, n, (deep - 2e-4).max(0.0));
                    // it sticks a little to what it lies on
                    let skin = mul(sub(*p1, *p0), 1.0 / SUB as f32);
                    let slide = across(sub(sub(*x, *o), skin), n);
                    let l = len(slide);
                    if l > 1e-9 {
                        *x = on(*x, slide, -(0.30 * deep / l).min(1.0));
                    }
                }
            }
            for (i, h) in &pins {
                let s = &next.as_ref().unwrap_or(&now)[0];
                x[*i] = mix(x[*i], on(mix(at(&now[0], h), at(s, h), t), turned(s, h), gap[*i]), 0.7);
            }
        }
        if let Some(n) = next {
            now = n;
        }
    }
    // the last zigzags of a coarse mesh go, the folds stay; and out of the body again
    let mut rim = vec![false; x.len()];
    e.iter().filter(|e| e.2[1] == u32::MAX).for_each(|e| (rim[e.0 as usize], rim[e.1 as usize]) = (true, true));
    for k in 0..8 {
        let mut sum = vec![([0.0f32; 3], 0.0f32); x.len()];
        for (a, b, across) in &e {
            let (a, b) = (*a as usize, *b as usize);
            let edge = across[1] == u32::MAX;
            for (i, j) in [(a, b), (b, a)] {
                if edge || !rim[i] {
                    sum[i] = (add(sum[i].0, x[j]), sum[i].1 + 1.0);
                }
            }
        }
        let w = if k % 2 == 0 { 0.5 } else { -0.52 };
        x.iter_mut().zip(sum).filter(|(_, s)| s.1 > 0.0).for_each(|(x, s)| *x = mix(*x, mul(s.0, 1.0 / s.1), w));
    }
    let out = |x: &mut [V]| {
        x.par_iter_mut().zip(&own).zip(&gap).for_each(|((x, own), gap)| {
            for k in own {
                if let Some(h) = body.near(&now, *k, own[1], *x).filter(|h| h.d < *gap) {
                    *x = on(h.p, h.n, *gap);
                }
            }
        });
    };
    out(&mut x);
    for round in 0..5 {
        if !iron(&mut x, &e, &pull, &rim) {
            break;
        }
        // in an armpit skin lies on skin: at last the cloth stays between the two as it is, what is under it is not drawn
        if round < 4 {
            out(&mut x);
        }
    }
    // what lies below does not show as teeth along a hem
    for k in 0..12 {
        let mut sum = vec![([0.0f32; 3], 0.0f32); x.len()];
        for (a, b, _) in e.iter().filter(|e| e.2[1] == u32::MAX) {
            let (a, b) = (*a as usize, *b as usize);
            sum[a] = (add(sum[a].0, x[b]), sum[a].1 + 1.0);
            sum[b] = (add(sum[b].0, x[a]), sum[b].1 + 1.0);
        }
        let w = if k % 2 == 0 { 0.5 } else { -0.52 };
        x.iter_mut().zip(sum).filter(|(_, s)| s.1 > 0.0).for_each(|(x, s)| *x = mix(*x, mul(s.0, 1.0 / s.1), w));
    }
    x
}

/// The edges along which cloth is folded over itself, or drawn out to a thread: caught in an armpit, or between arm and waist.
fn caught<'a>(x: &'a [V], e: &'a [(u32, u32, [u32; 2])], pull: &'a [(u32, u32, f32)]) -> impl Iterator<Item = [u32; 2]> + 'a {
    e.iter().zip(pull).filter_map(|(&(a, b, [c, d]), (_, _, l))| {
        let at = |i: u32| x[i as usize];
        let u = sub(at(b), at(a));
        let over = d != u32::MAX && dot(unit(cross(u, sub(at(c), at(a)))), unit(cross(sub(at(d), at(a)), u))) < 0.1;
        (over || len(u) > 1.6 * l).then_some([a, b])
    })
}

/// Lays such places out flat again, and says whether there were any.
fn iron(x: &mut [V], e: &[(u32, u32, [u32; 2])], pull: &[(u32, u32, f32)], rim: &[bool]) -> bool {
    // how many points farther the place reaches, fading out
    const FAR: u8 = 8;
    let mut left = vec![0u8; x.len()];
    caught(x, e, pull).flatten().for_each(|i| left[i as usize] = FAR);
    if left.iter().all(|l| *l == 0) {
        return false;
    }
    for _ in 0..FAR {
        let old = left.clone();
        for (a, b, _) in e {
            let (a, b) = (*a as usize, *b as usize);
            left[a] = left[a].max(old[b].saturating_sub(1));
            left[b] = left[b].max(old[a].saturating_sub(1));
        }
    }
    for _ in 0..90 {
        let mut sum = vec![([0.0f32; 3], 0.0f32); x.len()];
        for ((a, b, across), (_, _, l)) in e.iter().zip(pull) {
            let (a, b, k) = (*a as usize, *b as usize, 1.0 / l.max(1e-4));
            for (i, j) in [(a, b), (b, a)] {
                // the nearer they are sewn, the nearer they stay
                if left[i] > 0 && (across[1] == u32::MAX || !rim[i]) {
                    sum[i] = (on(sum[i].0, x[j], k), sum[i].1 + k);
                }
            }
        }
        for ((x, s), l) in x.iter_mut().zip(sum).zip(&left).filter(|((_, s), _)| s.1 > 0.0) {
            *x = mix(*x, mul(s.0, 1.0 / s.1), 0.8 * (f32::from(*l) / 4.0).min(1.0));
        }
    }
    true
}

/// For each point the nearest held one along the cloth and how far it is.
fn ropes(e: &[(u32, u32, f32)], held: &[bool]) -> Vec<(u32, f32)> {
    let mut by: Vec<Vec<(u32, f32)>> = vec![vec![]; held.len()];
    for (a, b, l) in e {
        by[*a as usize].push((*b, *l));
        by[*b as usize].push((*a, *l));
    }
    let mut out: Vec<(u32, f32)> = held.iter().enumerate().map(|(i, h)| if *h { (i as u32, 0.0) } else { (u32::MAX, f32::MAX) }).collect();
    let mut heap: std::collections::BinaryHeap<(std::cmp::Reverse<u32>, u32)> = held.iter().enumerate().filter(|h| *h.1).map(|(i, _)| (std::cmp::Reverse(0), i as u32)).collect();
    while let Some((d, i)) = heap.pop() {
        let (to, l) = out[i as usize];
        if (l * 1e6) as u32 != d.0 {
            continue;
        }
        for (j, s) in &by[i as usize] {
            if l + s < out[*j as usize].1 {
                out[*j as usize] = (to, l + s);
                heap.push((std::cmp::Reverse(((l + s) * 1e6) as u32), *j));
            }
        }
    }
    out
}

/// Rows of points along the rim that `take` picks, each row farther out: a band.
fn loops(f: &[[u32; 3]], take: impl Fn(u32) -> bool) -> Vec<Vec<u32>> {
    let mut next: HashMap<u32, u32> = HashMap::new();
    let mut seen: HashMap<(u32, u32), u32> = HashMap::new();
    f.iter().for_each(|t| (0..3).for_each(|k| *seen.entry((t[k], t[(k + 1) % 3])).or_default() += 1));
    for (a, b) in seen.keys() {
        if !seen.contains_key(&(*b, *a)) && take(*a) && take(*b) {
            next.insert(*a, *b);
        }
    }
    let mut out = vec![];
    while let Some(first) = next.keys().min().copied() {
        let mut l = vec![first];
        let mut at = first;
        while let Some(n) = next.remove(&at) {
            if n == first {
                break;
            }
            l.push(n);
            at = n;
        }
        out.push(l);
    }
    out
}

/// How much each joint moves each point: as it moves the skin under it, evened out, so that no two neighbours part.
/// The last hand above the hem of a top goes with what is a little lower: a thigh that comes up takes the hem along.
fn follow(body: &Moving, s: &[Surface; 3], c: &Cut, p: &[P], x: &[V], e: &[(u32, u32, [u32; 2])]) -> Vec<[(u32, f32); 4]> {
    let (n, kind) = (body.m.names.len(), c.kind);
    let mut w = vec![0.0f32; x.len() * n];
    w.par_chunks_mut(n).enumerate().for_each(|(i, w)| {
        let k = off(kind, &p[i])[1];
        let low = if kind == Kind::Top && k == 0 { 0.05 * smooth(0.10, 0.0, inside(c, &p[i])[1]) } else { 0.0 };
        let Some(h) = s[k].near([x[i][0], x[i][1], x[i][2] - low], 0.2) else {
            w[0] = 1.0;
            return;
        };
        for (c, b) in s[k].f[h.tri as usize].iter().zip(h.bary) {
            match body.parts[k].0.get(*c as usize) {
                Some(from) => body.m.bind[*from as usize].iter().for_each(|(j, v)| w[*j as usize] += v * b),
                None if k == 0 => body.under.trousers.iter().for_each(|(_, bind)| bind[*c as usize - body.parts[0].0.len()].iter().for_each(|(j, v)| w[*j as usize] += v * b)),
                // over a shoe it goes with the shin
                None => w[body.m.joint(["", "left_knee", "right_knee"][k])] += b,
            }
        }
        // nor does a leg of the trousers go with the foot
        if kind == Kind::Trousers {
            for side in ["left", "right"] {
                let [knee, foot, toe] = ["knee", "foot", "toe_base"].map(|j| body.m.joint(&format!("{side}_{j}")));
                w[knee] += w[foot] + w[toe];
                (w[foot], w[toe]) = (0.0, 0.0);
            }
        }
    });
    for _ in 0..10 {
        let old = w.clone();
        let mut all = vec![1.0f32; x.len()];
        for (a, b, _) in e {
            let (a, b) = (*a as usize, *b as usize);
            for (i, j) in [(a, b), (b, a)] {
                all[i] += 1.0;
                (0..n).for_each(|k| w[i * n + k] += old[j * n + k]);
            }
        }
        w.par_chunks_mut(n).zip(all).for_each(|(w, k)| w.iter_mut().for_each(|w| *w /= k));
    }
    w.par_chunks(n).map(most).collect()
}

/// The joints of a point that lies among others, each with its share.
fn among<'a>(from: impl Iterator<Item = (&'a [(u32, f32); 4], f32)>) -> [(u32, f32); 4] {
    let mut w: Vec<(u32, f32)> = vec![];
    for (held, k) in from {
        for (j, s) in held {
            match w.iter_mut().find(|w| w.0 == *j) {
                Some(w) => w.1 += s * k,
                None => w.push((*j, s * k)),
            }
        }
    }
    w.sort_by(|a, b| b.1.total_cmp(&a.1));
    w.resize(4, (0, 0.0));
    let all: f32 = w.iter().map(|w| w.1).sum();
    std::array::from_fn(|k| (w[k].0, w[k].1 / all.max(1e-9)))
}

/// The four largest of the shares of all joints.
pub(crate) fn most(w: &[f32]) -> [(u32, f32); 4] {
    let mut best = [(0u32, 0.0f32); 4];
    for (j, v) in w.iter().enumerate() {
        if *v > best[3].1 {
            best[3] = (j as u32, *v);
            best.sort_by(|a, b| b.1.total_cmp(&a.1));
        }
    }
    let all: f32 = best.iter().map(|b| b.1).sum();
    best.map(|b| (b.0, b.1 / all.max(1e-9)))
}

/// The cloth of one piece: its points and triangles, cut out along the edges of the piece. And those triangles as large as
/// they were cut, for the first of the points.
fn cut_out(m: &Model, b: &Body, c: &Cut, all: &[P]) -> (Vec<P>, Vec<[u32; 3]>, Vec<[u32; 3]>) {
    let skin = m.bits(&["skin"]);
    let mut p = all.to_vec();
    let near = |i: &u32| inside(c, &all[*i as usize]).iter().all(|d| *d > -0.05);
    let mut f: Vec<[u32; 3]> = b.f.iter().filter(|t| t.iter().all(|i| m.groups[*i as usize] & skin != 0) && t.iter().any(near)).copied().collect();
    for k in 0..3 {
        f = clip(&mut p, f, |p| inside(c, p)[k]);
    }
    tidy(&mut p, &mut f);
    let fine = finer(&mut p, &f);
    (p, fine, f)
}

/// Cuts, sews and hangs one piece of clothing.
pub fn make(m: &Model, b: &Body, c: &Cut, under: &Under) -> Garment {
    let (v, j) = posed(m, b, CUT_AT);
    let all = measure(m, b, &v);
    let hidden = all.iter().map(|p| { let d = inside(c, p); d[0] > 0.035 && d[1] > 0.05 && d[2] > 0.045 }).collect();
    let (p, mut f, rough) = cut_out(m, b, c, &all);
    let q = sew(c, &j, m, &p, &f);
    let body = Moving::new(m, b, c.kind, &all, under);
    let mut x = hang(c, &body, &p, &q, &f);
    let last = body.at(1.0);
    let held = follow(&body, &last, c, &p, &x, &edges(&f));
    x.iter_mut().for_each(|x| x[2] -= b.drop);
    let on = Surface::new(x.clone(), f.clone(), 0.02);
    let pressed = all
        .par_iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let k = smooth(0.0, 0.008, inside(c, p).into_iter().fold(f32::MAX, f32::min));
            let h = (k > 0.0).then(|| on.near(b.v[i], 0.03))??;
            let up = h.d + c.thick + 0.0007;
            // not the arm beside the trunk
            (up > 0.0 && dot(b.n[i], h.n) > 0.3).then(|| (i, self::on(b.v[i], h.n, -up * k)))
        })
        .collect();
    // four points in five are left out of what moves: the folds between them go along with the rest
    let n = rough.iter().flatten().max().map_or(0, |i| *i as usize + 1);
    let says = p[..n].iter().map(|p| { let (pin, rest, room) = holds(c.kind, under, p); [f32::from(pin), f32::from(rest), room * 100.0] }).collect();
    let sim = Mesh { v: x[..n].to_vec(), f: rough, bind: held[..n].to_vec(), colour: says, ..Mesh::default() };
    let cut = q[..n].iter().zip(&x).map(|(q, x)| sub([q[0], q[1], q[2] - b.drop], *x)).collect();
    // the weave: around the trunk, the arms or the legs, and down
    let mut uv = Vec::with_capacity(q.len());
    for (p, q) in p.iter().zip(&q) {
        const TURN: f32 = 0.16;
        let round = if c.kind == Kind::Top && p.arm > 0.5 && p.s > 0.12 {
            let k = usize::from(p.m[0] < 0.0);
            let [a, e] = ["arm", "elbow"].map(|n| j[m.joint(&format!("{}_{n}", ["left", "right"][k]))]);
            let u = unit(sub(e, a));
            let d = across(sub(*q, a), u);
            let up = unit(across([0.0, 0.0, 1.0], u));
            [dot(d, cross(u, up)).atan2(-dot(d, up)) * 0.055, dot(sub(*q, a), u)]
        } else if c.kind == Kind::Trousers && p.m[1] < 0.80 {
            [q[1].atan2(q[0] - 0.09 * p.m[0].signum()) * 0.09, q[2]]
        } else {
            [(q[0]).atan2(-q[1]) * TURN, q[2]]
        };
        uv.push(round.map(|v| v / 0.05));
    }
    let trunk = (c.kind == Kind::Top).then(|| Trunk {
        on: Surface::new(x.clone(), f.iter().filter(|t| t.iter().all(|i| off(c.kind, &p[*i as usize])[1] == 0)).copied().collect(), 0.02),
        high: p.iter().map(|p| inside(c, p)[1]).collect(),
        held: held.clone(),
        thick: c.thick,
    });
    let mut band = if c.kind == Kind::Top { band(&last[0], b.drop, &x, &f, &held, |i| inside(c, &p[i as usize])[0].abs() < 0.004) } else { Mesh::default() };
    let mut g = Mesh::default();
    // points at a seam twice: where a face would run back over the whole weave
    let wrap = if c.kind == Kind::Top { std::f32::consts::TAU * 0.16 / 0.05 } else { std::f32::consts::TAU * 0.09 / 0.05 };
    let n = normals(&x, &f);
    // what is sewn on runs as straight as the cloth was evened
    let mut places: Vec<V> = p.iter().map(|p| p.m).collect();
    even_out(&mut places, &f);
    if c.kind == Kind::Trousers {
        // the seam down a leg halves the pipe it was sewn as, wherever the leg in it is
        let side = side_of(m);
        let pipe = [1.0f32, -1.0].map(|s| Rings::new(p.iter().zip(&q).filter(|(p, _)| p.m[0] * s > 0.0 && p.m[1] < 0.80).map(|(_, q)| *q)));
        for (m, q) in places.iter_mut().zip(&q) {
            let w = smooth(0.79, 0.64, m[1]);
            if w > 0.0 {
                m[2] += w * (side(m[1]) + pipe[usize::from(m[0] < 0.0)].get(q[2]).1[1] - q[1] - m[2]);
            }
        }
    }
    let flat: Vec<P> = p.iter().zip(places).map(|(p, m)| P { m, ..*p }).collect();
    let colour = if c.fades() > 0.0 { worn(c, m, &flat, &x, &n, &f) } else { vec![] };
    let cloth = Hung { p: &flat, x: &x, n: &n, uv: &uv, held: &held, colour: &colour, f: &f, wrap };
    let (mut patches, mut thread) = (Mesh::default(), Mesh::default());
    for s in sewn(m, c) {
        let to = if s.rib { &mut band } else { &mut patches };
        to.join(cloth.patch(&s.edges, s.lift, s.lift));
        for (edge, at) in &s.lines {
            // a line of thread along one edge, no farther than the lines along the others
            let mut e: Vec<Edge> = vec![];
            for (i, f) in s.edges.iter().enumerate() {
                let f = f.clone();
                let least = if i == *edge { *at } else { at.min(0.003) };
                e.push(std::sync::Arc::new(move |p: &P| f(p) - least));
            }
            let f = s.edges[*edge].clone();
            let most = at + 0.0009;
            e.push(std::sync::Arc::new(move |p: &P| most - f(p)));
            thread.join(cloth.patch(&e, s.lift + 0.0003, 0.0004));
        }
    }
    let mut key: HashMap<(u32, i32), u32> = HashMap::new();
    let mut put = |g: &mut Mesh, i: u32, turn: i32| {
        *key.entry((i, turn)).or_insert_with(|| {
            let i = i as usize;
            g.v.push(x[i]);
            g.n.push(n[i]);
            g.uv.push([uv[i][0] + turn as f32 * wrap, uv[i][1]]);
            g.bind.push(held[i]);
            g.colour.extend(colour.get(i));
            g.v.len() as u32 - 1
        })
    };
    for t in &mut f {
        let u = t.map(|i| uv[i as usize][0]);
        let hi = u.iter().copied().fold(f32::MIN, f32::max);
        let t = std::array::from_fn(|k| put(&mut g, t[k], i32::from(hi - u[k] > wrap * 0.5)));
        g.f.push(t);
    }
    shell(&mut g, c.thick, 0.05);
    g.join(patches);
    Garment { cloth: g, band, thread, hidden, pressed, trunk, sim, cut }
}

type Edge = std::sync::Arc<dyn Fn(&P) -> f32 + Send + Sync>;

/// Trousers lose colour on the thighs and the knees, where one sits and on every fold, and keep it along the seams.
fn worn(c: &Cut, m: &Model, p: &[P], x: &[V], n: &[V], f: &[[u32; 3]]) -> Vec<V> {
    let side = side_of(m);
    // how sharply the cloth is bent outwards, in 1/m
    let e = edges(f);
    let mut sum = vec![(0.0f32, 0.0f32); x.len()];
    for (a, b, _) in &e {
        let (a, b) = (*a as usize, *b as usize);
        let d = sub(x[a], x[b]);
        let l = dot(d, d).max(1e-9);
        sum[a] = (sum[a].0 + 2.0 * dot(d, n[a]) / l, sum[a].1 + 1.0);
        sum[b] = (sum[b].0 - 2.0 * dot(d, n[b]) / l, sum[b].1 + 1.0);
    }
    let mut bent: Vec<f32> = sum.iter().map(|s| s.0 / s.1.max(1.0)).collect();
    for _ in 0..3 {
        let mut s = vec![(0.0f32, 0.0f32); x.len()];
        e.iter().for_each(|(a, b, _)| {
            let (a, b) = (*a as usize, *b as usize);
            s[a] = (s[a].0 + bent[b], s[a].1 + 1.0);
            s[b] = (s[b].0 + bent[a], s[b].1 + 1.0);
        });
        bent.iter_mut().zip(&s).for_each(|(v, s)| *v = 0.5 * (*v + s.0 / s.1.max(1.0)));
    }
    p.iter()
        .zip(bent)
        .map(|(p, bent)| {
            let [a, y, z] = [p.m[0].abs(), p.m[1], p.m[2]];
            let hill = |cx: f32, cy: f32, rx: f32, ry: f32| (-((a - cx) / rx).powi(2) - ((y - cy) / ry).powi(2)).exp();
            let to = z - side(y);
            let front = smooth(0.0, 0.05, to) * (0.62 * hill(0.10, 0.665, 0.052, 0.13) + 0.46 * hill(0.10, 0.485, 0.05, 0.06) + 0.22 * hill(0.10, 0.28, 0.05, 0.15));
            let back = smooth(0.0, 0.06, -to) * (0.46 * hill(0.085, 0.885, 0.06, 0.06) + 0.24 * hill(0.10, 0.62, 0.06, 0.15));
            let cloud = crate::noise::layers(p.m, 38.0, 17, 3);
            let seam = 1.0 - 0.55 * (-(to / 0.014).powi(2)).exp();
            let w = ((0.10 + front + back) * (1.0 + 0.45 * cloud) + 0.42 * smooth(8.0, 60.0, bent) - 0.20 * smooth(-8.0, -60.0, bent)) * seam;
            // the blue goes last
            let left = [0.36, 0.42, 0.53];
            let k = c.fades();
            std::array::from_fn(|i| 1.0 - k * (1.0 - left[i]) * (1.0 - w.clamp(0.0, 1.0)))
        })
        .collect()
}

/// Something sewn onto a piece: the cloth where all of `edges` are above 0, each the distance from one side of it.
struct Sewn {
    edges: Vec<Edge>,
    lift: f32,
    /// Lines of thread: along which edge and how far from it.
    lines: Vec<(usize, f32)>,
    /// Knitted as a band.
    rib: bool,
}

/// How far to the front the middle of the side of the leg and the hip lies at a height, on the mean person.
fn side_of(m: &Model) -> impl Fn(f32) -> f32 + Copy + Send + Sync + 'static {
    let [knee, foot] = ["knee", "foot"].map(|n| own(m.joints[m.joint(&format!("left_{n}"))]));
    move |y: f32| line(y, &[(0.0, foot[2] - 0.024), (0.14, foot[2] - 0.006), (knee[1], knee[2] - 0.010), (0.75, -0.012), (0.95, -0.010)])
}

/// Hems, seams and pockets, on the mean person.
fn sewn(m: &Model, c: &Cut) -> Vec<Sewn> {
    fn edge(f: impl Fn(&P) -> f32 + Send + Sync + 'static) -> Edge {
        std::sync::Arc::new(f)
    }
    let cut = *c;
    let hem = move |wide: f32| edge(move |p| wide - inside(&cut, p)[1]);
    if c.kind == Kind::Top {
        let cuff = move |wide: f32| edge(move |p| if p.arm > 0.5 { wide - inside(&cut, p)[2] } else { -1.0 });
        return if c.weave() == "knit" {
            [hem(0.062), cuff(0.062)].map(|e| Sewn { edges: vec![e], lift: 0.0008, lines: vec![], rib: true }).into()
        } else {
            [hem(0.022), cuff(0.020)].map(|e| Sewn { edges: vec![e], lift: 0.0007, lines: vec![(0, 0.0012), (0, 0.0062)], rib: false }).into()
        };
    }
    // the middle of the leg from the front
    let j = ["leg", "knee", "foot"].map(|n| own(m.joints[m.joint(&format!("left_{n}"))]));
    let middle = move |y: f32| line(y, &[(j[2][1], j[2][0]), (j[1][1], j[1][0]), (0.80, j[0][0]), (0.86, 0.0)]);
    let side = side_of(m);
    let waist = move |p: &P| inside(&cut, p)[0];
    // how far round the hip from its side, to the front
    let round = move |p: &P| (p.m[2] - side(p.m[1])).atan2(p.m[0].abs()) * 0.15;
    let mut out = vec![
        Sewn { edges: vec![edge(move |p| 0.038 - waist(p))], lift: 0.0012, lines: vec![(0, 0.0022), (0, 0.0335)], rib: false },
        Sewn { edges: vec![hem(0.022)], lift: 0.0008, lines: vec![(0, 0.0025)], rib: false },
        // the seam down the side
        Sewn { edges: vec![edge(move |p| 0.0055 - p.m[2] + side(p.m[1])), edge(move |p| 0.0055 + p.m[2] - side(p.m[1])), edge(move |p| p.m[0].abs() - middle(p.m[1])), edge(move |p| waist(p) - 0.038), edge(move |p| inside(&cut, p)[1] - 0.022)], lift: 0.0007, lines: vec![(0, 0.0018)], rib: false },
        // the fly
        Sewn { edges: vec![edge(|p| p.m[0] + 0.0015), edge(move |p| 0.036 - p.m[0] - 9.0 * (waist(p) - 0.125).max(0.0).powi(2)), edge(move |p| waist(p) - 0.038), edge(|p| p.m[2] - 0.02)], lift: 0.0009, lines: vec![(1, 0.0015), (1, 0.0065)], rib: false },
    ];
    // the front pockets: the hem of the opening, a curve from the band to the side
    let bow = move |p: &P| ((round(p) / 0.098).powi(2) + ((waist(p) - 0.038).max(0.0) / 0.078).powi(2)).sqrt() * 0.086 - 0.086;
    out.push(Sewn { edges: vec![edge(bow), edge(move |p| 0.013 - bow(p)), edge(move |p| round(p) - 0.0055), edge(move |p| waist(p) - 0.038)], lift: 0.0010, lines: vec![(0, 0.0022), (0, 0.0082)], rib: false });
    // the back pockets
    if c.weave() == "denim" || c.name == "shorts" {
        let u = |p: &P| p.m[0].abs() - 0.086;
        out.push(Sewn { edges: vec![edge(move |p| 0.068 - u(p) - 0.05 * (waist(p) - 0.09)), edge(move |p| 0.068 + u(p) - 0.05 * (waist(p) - 0.09)), edge(move |p| waist(p) - 0.090), edge(move |p| 0.232 - waist(p) - 0.32 * u(p)), edge(move |p| 0.232 - waist(p) + 0.32 * u(p)), edge(|p| -p.m[2] - 0.03)], lift: 0.0012, lines: vec![(0, 0.0022), (1, 0.0022), (2, 0.0110), (3, 0.0022), (4, 0.0022)], rib: false });
    }
    // loops for a belt: how far round from the side, to the front
    for at in [0.118, -0.045, -0.2356] {
        let by = move |p: &P| round(p) - at;
        out.push(Sewn { edges: vec![edge(move |p| 0.0058 - by(p)), edge(move |p| 0.0058 + by(p)), edge(move |p| 0.047 - waist(p)), edge(move |p| waist(p) - 0.0005)], lift: 0.0030, lines: vec![], rib: false });
    }
    out
}

/// A piece as it hangs, for all that is sewn onto it.
struct Hung<'a> {
    p: &'a [P],
    x: &'a [V],
    n: &'a [V],
    uv: &'a [[f32; 2]],
    held: &'a [[(u32, f32); 4]],
    colour: &'a [V],
    f: &'a [[u32; 3]],
    wrap: f32,
}

impl Hung<'_> {
    /// The cloth where all of `edges` are above 0, lifted off and `thick`.
    fn patch(&self, edges: &[Edge], lift: f32, thick: f32) -> Mesh {
        let value: Vec<Vec<f32>> = edges.iter().map(|e| self.p.par_iter().map(|p| e(p)).collect()).collect();
        let mut g = Mesh::default();
        for t in self.f {
            if value.iter().any(|v| t.iter().all(|i| v[*i as usize] <= 0.0)) {
                continue;
            }
            // cut in the triangle, by shares of its corners
            let mut ring = vec![[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            for v in &value {
                let d = |b: &V| (0..3).map(|k| b[k] * v[t[k] as usize]).sum::<f32>();
                let old = std::mem::take(&mut ring);
                for (i, a) in old.iter().enumerate() {
                    let b = &old[(i + 1) % old.len()];
                    let (da, db) = (d(a), d(b));
                    if da >= 0.0 {
                        ring.push(*a);
                    }
                    if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
                        ring.push(mix(*a, *b, da / (da - db)));
                    }
                }
                if ring.len() < 3 {
                    break;
                }
            }
            if ring.len() < 3 {
                continue;
            }
            let hi = t.iter().fold(f32::MIN, |a, i| a.max(self.uv[*i as usize][0]));
            let base = g.v.len() as u32;
            for b in &ring {
                let of = |v: &[V]| (0..3).fold([0.0; 3], |a, k| on(a, v[t[k] as usize], b[k]));
                let n = unit(of(self.n));
                g.v.push(on(of(self.x), n, lift));
                g.n.push(n);
                if !self.colour.is_empty() {
                    g.colour.push(of(self.colour));
                }
                g.uv.push(std::array::from_fn(|c| (0..3).map(|k| { let u = self.uv[t[k] as usize]; b[k] * (u[c] + if c == 0 && hi - u[0] > self.wrap * 0.5 { self.wrap } else { 0.0 }) }).sum()));
                g.bind.push(among((0..3).map(|k| (&self.held[t[k] as usize], b[k]))));
            }
            (1..ring.len() as u32 - 1).for_each(|k| g.f.push([base, base + k, base + k + 1]));
        }
        if !g.f.is_empty() {
            weld(&mut g);
            shell(&mut g, thick, 0.0);
        }
        g
    }
}

impl Mesh {
    fn join(&mut self, o: Mesh) {
        let n = self.v.len() as u32;
        self.v.extend(o.v);
        self.n.extend(o.n);
        self.uv.extend(o.uv);
        self.bind.extend(o.bind);
        self.colour.extend(o.colour);
        self.f.extend(o.f.iter().map(|t| t.map(|i| i + n)));
    }

    /// Without the faces all of whose points are in `out`, and without the points no other face has.
    fn less(&mut self, out: &[bool]) {
        self.f.retain(|t| !t.iter().all(|i| out[*i as usize]));
        let mut to = vec![u32::MAX; self.v.len()];
        self.f.iter().flatten().for_each(|i| to[*i as usize] = 0);
        to.iter_mut().filter(|t| **t == 0).zip(0..).for_each(|(t, n)| *t = n);
        fn keep<T: Copy>(v: &mut Vec<T>, to: &[u32]) {
            let mut k = to.iter();
            v.retain(|_| k.next().is_some_and(|t| *t != u32::MAX));
        }
        keep(&mut self.v, &to);
        keep(&mut self.n, &to);
        keep(&mut self.uv, &to);
        keep(&mut self.bind, &to);
        keep(&mut self.colour, &to);
        self.f.iter_mut().flatten().for_each(|i| *i = to[*i as usize]);
    }
}

impl Garment {
    /// What `over` hides of it lies well under it and goes with the same joints, so that it cannot come through in a stride.
    /// Six centimetres above the hem of `over` it ends: nobody sees it there.
    pub fn tuck(&mut self, over: &Garment) {
        let Some(t) = &over.trunk else { return };
        let gap = t.thick + 0.002;
        for g in [&mut self.cloth, &mut self.band, &mut self.thread] {
            let mut out = vec![false; g.v.len()];
            g.v.par_iter_mut().zip(&mut g.bind).zip(&mut out).for_each(|((p, bind), out)| {
                let Some(h) = t.on.near(*p, 0.08) else { return };
                let at = t.on.f[h.tri as usize];
                let high: f32 = at.iter().zip(h.bary).map(|(i, b)| t.high[*i as usize] * b).sum();
                let up = if high > 0.002 { high } else { p[2] - h.p[2] };
                *out = up > 0.06;
                // only what is close to it: the inside of a leg goes with that leg
                let k = smooth(-0.04, 0.0, up) * smooth(-0.045, -0.02, h.d);
                if k > 0.0 {
                    let to = among(at.iter().zip(h.bary).map(|(i, b)| (&t.held[*i as usize], b)));
                    *bind = among([(&*bind, 1.0 - k), (&to, k)].into_iter());
                }
                // what is sewn onto it stays above it
                *p = on(*p, h.n, -(gap * smooth(-2.5 * gap, 0.0, h.d) + 0.9 * h.d.max(0.0)) * smooth(-0.02, 0.003, up));
            });
            g.less(&out);
        }
    }
}

impl Cut {
    /// How much its colour goes where it is worn.
    pub fn fades(&self) -> f32 {
        match self.weave() {
            "denim" => 1.0,
            "twill" => 0.22,
            _ => 0.0,
        }
    }
    /// The colour of the cloth where it is worn the most, for one that looks like `c` from afar.
    pub fn bare(&self, c: V) -> V {
        let k = self.fades();
        std::array::from_fn(|i| c[i] * (1.0 + k * [1.05, 0.80, 0.55][i]))
    }
    fn weave(&self) -> &'static str {
        self.cloth.3
    }
    /// The words of the `cloth` line with which Kiln moves it as it was hung here ([`hang`]).
    pub fn moves(&self) -> String {
        let weight = match self.weave() {
            "denim" => 0.4,
            "knit" => 0.3,
            "twill" => 0.25,
            _ => 0.15,
        };
        format!("cotton density={weight} bend={:.1e} thickness={:.4}", 1.5e-6 * 100f32.powf(self.stiff), 0.00125 + 1.5 * self.thick)
    }
}

/// The ribbed band sewn to the neck: rows along the rim, each nearer to the neck, that stand up a little.
fn band(body: &Surface, drop: f32, x: &[V], f: &[[u32; 3]], held: &[[(u32, f32); 4]], rim: impl Fn(u32) -> bool) -> Mesh {
    const ROWS: [(f32, f32); 7] = [(-0.0035, 0.0009), (-0.0015, 0.0018), (0.003, 0.0024), (0.008, 0.0026), (0.013, 0.0025), (0.0165, 0.0020), (0.018, 0.0010)];
    let mut g = Mesh::default();
    let Some(l) = loops(f, rim).into_iter().max_by_key(|l| l.len()) else { return g };
    let n = l.len();
    let mut p: Vec<V> = l.iter().map(|i| x[*i as usize]).collect();
    for _ in 0..8 {
        let q = p.clone();
        (0..n).for_each(|i| p[i] = on(mul(q[i], 0.5), add(q[(i + n - 1) % n], q[(i + 1) % n]), 0.25));
    }
    let all = normals(x, f);
    let mut way = 0.0;
    for i in 0..=n {
        let k = i % n;
        let along = unit(sub(p[(k + 1) % n], p[(k + n - 1) % n]));
        let nrm = unit(across(all[l[k] as usize], along));
        // faces run round with the cloth on the left of its rim
        let out = cross(along, nrm);
        if i > 0 {
            way += len(sub(p[k], p[i - 1]));
        }
        for (h, lift) in ROWS {
            let mut q = on(on(p[k], out, h), nrm, lift);
            if let Some(s) = body.near([q[0], q[1], q[2] + drop], 0.03) {
                let least = 0.0012 + lift;
                if s.d < least {
                    q = on(q, s.n, least - s.d);
                }
            }
            g.v.push(q);
            g.uv.push([way / 0.05, h / 0.05]);
            g.bind.push(held[l[k] as usize]);
        }
    }
    let r = ROWS.len() as u32;
    for i in 0..n as u32 {
        for j in 0..r - 1 {
            let a = i * r + j;
            g.f.extend([[a, a + r, a + r + 1], [a, a + r + 1, a + 1]]);
        }
    }
    g.n = normals(&g.v, &g.f);
    let out: f32 = (0..n * ROWS.len()).map(|i| dot(g.n[i], all[l[i / ROWS.len()] as usize])).sum();
    if out < 0.0 {
        g.f.iter_mut().for_each(|t| t.swap(1, 2));
        g.n.iter_mut().for_each(|n| *n = mul(*n, -1.0));
    }
    // the first and the last column are the same place
    for j in 0..ROWS.len() {
        let (a, b) = (j, n * ROWS.len() + j);
        let m = unit(add(g.n[a], g.n[b]));
        (g.n[a], g.n[b]) = (m, m);
    }
    shell(&mut g, 0.0010, 0.05);
    g
}

/// Socks up to `high` on the mean person: they lie on the skin.
pub fn socks(m: &Model, b: &Body, high: f32) -> Mesh {
    let is = |i: u32, z: std::ops::Range<f32>| z.contains(&m.rest[i as usize][2]);
    let (from, f) = part(&b.f, b.v.len(), |t| t.iter().all(|i| is(*i, 0.0..high + 0.006)) && !t.iter().all(|i| is(*i, 0.0..0.028)));
    let mut v: Vec<V> = from.iter().map(|i| b.v[*i as usize]).collect();
    // the top edge is level
    let mut rim = vec![false; v.len()];
    edges(&f).iter().filter(|e| e.2[1] == u32::MAX).for_each(|e| (rim[e.0 as usize], rim[e.1 as usize]) = (true, true));
    let top: Vec<usize> = (0..v.len()).filter(|i| rim[*i] && is(from[*i], high - 0.05..1.0)).collect();
    for left in [true, false] {
        let mine = |i: &&usize| (v[**i][0] > 0.0) == left;
        let n = top.iter().filter(mine).count().max(1) as f32;
        let z = top.iter().filter(mine).map(|i| v[*i][2]).sum::<f32>() / n;
        let list: Vec<usize> = top.iter().filter(mine).copied().collect();
        list.into_iter().for_each(|i| v[i][2] = z);
    }
    let n = normals(&v, &f);
    v.iter_mut().zip(&n).for_each(|(v, n)| *v = on(*v, *n, 0.0014));
    // the ribs run round the middle of the leg, which moves with the height
    const BIN: f32 = 0.012;
    let mut middle = vec![[0.0f32; 3]; 2 * 64];
    let bin = |p: &V| (p[2] / BIN).max(0.0);
    v.iter().for_each(|p| { let m = &mut middle[(bin(p) as usize).min(63) * 2 + (p[0] > 0.0) as usize]; *m = add(*m, [p[0], p[1], 1.0]); });
    for _ in 0..4 {
        let old = middle.clone();
        (0..old.len()).for_each(|i| middle[i] = add(old[i], mul(add(old[i.max(2) - 2], old[(i + 2).min(old.len() - 1)]), 0.5)));
    }
    let uv = v
        .iter()
        .map(|p| {
            let at = (bin(p) - 0.5).clamp(0.0, 62.0);
            let of = |i: usize| { let m = middle[i.min(63) * 2 + (p[0] > 0.0) as usize]; mul(m, 1.0 / m[2].max(1e-6)) };
            let c = mix(of(at as usize), of(at as usize + 1), at.fract());
            [(p[1] - c[1]).atan2(p[0] - c[0]) * 0.8, p[2] / 0.05]
        })
        .collect();
    let mut g = Mesh { n: normals(&v, &f), bind: from.iter().map(|i| m.bind[*i as usize]).collect(), v, uv, f, colour: vec![] };
    shell(&mut g, 0.0012, 0.03);
    g
}

/// Points at one place in the cloth become one.
fn weld(g: &mut Mesh) {
    let mut seen: HashMap<[i32; 5], u32> = HashMap::new();
    let mut o = Mesh::default();
    let to: Vec<u32> = (0..g.v.len())
        .map(|i| {
            let ([x, y, z], [u, v]) = (g.v[i], g.uv[i]);
            let key = [x * 2e5, y * 2e5, z * 2e5, u * 1e3, v * 1e3].map(|v| v.round() as i32);
            *seen.entry(key).or_insert_with(|| {
                o.v.push(g.v[i]);
                o.n.push(g.n[i]);
                o.uv.push(g.uv[i]);
                o.bind.push(g.bind[i]);
                o.colour.extend(g.colour.get(i));
                o.v.len() as u32 - 1
            })
        })
        .collect();
    o.f = g.f.iter().map(|t| t.map(|i| to[i as usize])).filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]).collect();
    *g = o;
}

/// Gives the cloth an edge as thick as it is, and its other side as far from an edge as one can look in: `reach`.
fn shell(g: &mut Mesh, thick: f32, reach: f32) {
    let count = g.f.len();
    let at = |i: u32| g.v[i as usize].map(|v| (v * 1e5).round() as i32);
    let mut seen: HashMap<[[i32; 3]; 2], (u32, u32, u32)> = HashMap::new();
    for t in &g.f {
        for j in 0..3 {
            let (a, b) = (t[j], t[(j + 1) % 3]);
            let mut key = [at(a), at(b)];
            key.sort_unstable();
            seen.entry(key).or_insert((a, b, 0)).2 += 1;
        }
    }
    let mut rim: Vec<_> = seen.into_values().filter(|e| e.2 == 1).collect();
    rim.sort_unstable();
    // how far each point is from an edge, along the cloth
    let mut far = vec![f32::MAX; g.v.len()];
    rim.iter().for_each(|e| (far[e.0 as usize], far[e.1 as usize]) = (0.0, 0.0));
    for _ in 0..24 {
        for t in &g.f {
            for j in 0..3 {
                let (a, b) = (t[j] as usize, t[(j + 1) % 3] as usize);
                let l = len(sub(g.v[a], g.v[b]));
                far[a] = far[a].min(far[b] + l);
                far[b] = far[b].min(far[a] + l);
            }
        }
    }
    // the points of the other side
    let mut back = vec![u32::MAX; g.v.len()];
    let mut other = |g: &mut Mesh, i: u32| {
        let i = i as usize;
        if back[i] == u32::MAX {
            back[i] = g.v.len() as u32;
            g.v.push(on(g.v[i], g.n[i], -thick));
            g.n.push(mul(g.n[i], -1.0));
            g.uv.push(g.uv[i]);
            if let Some(b) = g.bind.get(i).copied() {
                g.bind.push(b);
            }
            if let Some(c) = g.colour.get(i).copied() {
                g.colour.push(c);
            }
        }
        back[i]
    };
    for (a, b, _) in rim {
        let (c, d) = (other(g, a), other(g, b));
        g.f.extend([[b, a, c], [b, c, d]]);
    }
    for j in 0..count {
        let t = g.f[j];
        if reach > 0.0 && t.iter().any(|i| far[*i as usize] < reach) {
            let [a, b, c] = t.map(|i| other(g, i));
            g.f.push([a, c, b]);
        }
    }
}

pub fn cut(name: &str) -> Option<&'static Cut> {
    CUTS.iter().find(|c| c.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The places of a piece where it is folded over itself or drawn out: where on the mean person.
    fn knots(m: &Model, b: &Body, c: &Cut, under: &Under) -> (usize, Vec<V>, Vec<V>) {
        let (v, j) = posed(m, b, CUT_AT);
        let all = measure(m, b, &v);
        let (p, f, _) = cut_out(m, b, c, &all);
        let q = sew(c, &j, m, &p, &f);
        let x = hang(c, &Moving::new(m, b, c.kind, &all, under), &p, &q, &f);
        let e = edges(&f);
        let long = |k: f32| e.iter().map(|e| (e.0, e.1, k * len(sub(q[e.0 as usize], q[e.1 as usize])))).collect::<Vec<_>>();
        let of = |k: f32| caught(&x, &e, &long(k)).map(|a| p[a[0] as usize].m).collect::<Vec<_>>();
        (e.len(), of(1e9), of(1.0))
    }

    /// The points of the trousers that stand out through the top in a stride, and by how much at most; and all that are under it.
    fn through(m: &Model, b: &Body, pants: &Garment, top: &Garment, swing: [f32; 2]) -> (usize, f32, usize) {
        let (_, j) = posed(m, b, 1.0);
        let legs = ["left", "right"].map(|s| (["leg", "knee", "foot", "toe_base"].map(|n| m.joint(&format!("{s}_{n}")) as u32), j[m.joint(&format!("{s}_leg"))]));
        let go = |p: V, held: &[(u32, f32); 4]| {
            held.iter().fold([0.0; 3], |a, (joint, w)| {
                let k = (0..2).find(|k| legs[*k].0.contains(joint));
                let to = k.map_or(p, |k| {
                    let hip = [legs[k].1[0], legs[k].1[1], legs[k].1[2] - b.drop];
                    add(hip, turn(sub(p, hip), [1.0, 0.0, 0.0], swing[k]))
                });
                on(a, to, *w)
            })
        };
        let t = top.trunk.as_ref().unwrap();
        let s = Surface::new(t.on.v.iter().zip(&t.held).map(|(p, h)| go(*p, h)).collect(), t.on.f.clone(), 0.02);
        let of = |g: &Mesh| {
            g.v.par_iter()
                .zip(&g.bind)
                .filter_map(|(p, h)| {
                    let n = s.near(go(*p, h), 0.03)?;
                    let high: f32 = s.f[n.tri as usize].iter().zip(n.bary).map(|(i, b)| t.high[*i as usize] * b).sum();
                    // where the hem curls, the cloth does not look away from the body: no inside there
                    (high > 0.004 && dot(n.n, unit([n.p[0], n.p[1], 0.0])) > 0.3).then_some(n.d)
                })
                .collect::<Vec<_>>()
        };
        let all: Vec<f32> = [&pants.cloth, &pants.band, &pants.thread].into_iter().flat_map(of).collect();
        (all.iter().filter(|d| **d > 0.0).count(), all.iter().copied().fold(-1.0, f32::max), all.len())
    }

    /// Trousers stay under a shirt when someone walks or runs.
    #[test]
    fn trousers_stay_under_a_top() {
        ["age=45 body=woman top=sweater pants=chinos shoes=shoes", "age=66 body=man top=tee pants=chinos", "age=31 body=woman top=tee pants=jeans", "age=30 body=man weight=105 height=1.75 top=sweater pants=jeans"].par_iter().for_each(|words| {
            let Some((m, a, b)) = crate::person::someone("Eva", words) else { return };
            let mut under = Under::default();
            let mut pants = make(&m, &b, a.pants.0, &under);
            let v = pants.cloth.v.iter().map(|v| [v[0], v[1], v[2] + b.drop]).collect();
            under.trousers = Some((Surface::new(v, pants.cloth.f.clone(), 0.02), pants.cloth.bind.clone()));
            let top = make(&m, &b, a.top.0, &under);
            pants.tuck(&top);
            for swing in [[0.0, 0.0], [32.0, -20.0], [-20.0, 32.0], [45.0, -25.0]] {
                let (out, most, all) = through(&m, &b, &pants, &top, swing);
                eprintln!("{words}, legs at {swing:?}: the nearest of {all} points under the top is {:.1} mm from it", -most * 1000.0);
                assert!(out == 0 && all > 500, "{words}: {out} of {all} points of the trousers come through at {swing:?}, by {:.1} mm", most * 1000.0);
            }
        });
    }

    /// No piece has a knot: cloth folded over itself where an arm came down on it (it was one edge in fifty).
    #[test]
    fn no_cloth_is_in_a_knot() {
        ["body=woman age=45 top=sweater pants=chinos shoes=shoes", "body=woman age=31 top=tee pants=jeans", "body=man age=38 top=sweater pants=jeans", "body=woman age=26 top=sweater pants=chinos", "body=man age=66 top=tee pants=chinos", "body=man age=30 weight=105 height=1.75 top=sweater pants=jeans"].par_iter().for_each(|words| {
            let name = [("45", "Eva"), ("31", "Mia"), ("38", "Ben"), ("26", "Ada"), ("66", "Karl"), ("30", "Max")].into_iter().find(|n| words.contains(&format!("age={}", n.0))).unwrap().1;
            let Some((m, a, b)) = crate::person::someone(name, words) else { return };
            let mut under = Under::default();
            let pants = make(&m, &b, a.pants.0, &under);
            let legs = knots(&m, &b, a.pants.0, &under);
            let v = pants.cloth.v.iter().map(|v| [v[0], v[1], v[2] + b.drop]).collect();
            under.trousers = Some((Surface::new(v, pants.cloth.f.clone(), 0.02), pants.cloth.bind.clone()));
            for (what, (all, over, both)) in [("pants", legs), ("top", knots(&m, &b, a.top.0, &under))] {
                let mut at: HashMap<[i32; 3], usize> = HashMap::new();
                both.iter().for_each(|p| *at.entry(p.map(|v| (v / 0.06).round() as i32)).or_default() += 1);
                let mut at: Vec<_> = at.into_iter().collect();
                at.sort_by_key(|a| std::cmp::Reverse(a.1));
                let more: String = at.iter().take(8).map(|(c, n)| format!(" {:?}: {n}", c.map(|c| (c as f32 * 6.0).round() as i32))).collect();
                eprintln!("{name} {what}: of {all} edges {} folded over, {} drawn out;{more}", over.len(), both.len() - over.len());
                assert!(both.len() * 500 < all, "{name} {what}: of {all} edges {} folded over, {} drawn out", over.len(), both.len() - over.len());
            }
        });
    }
}

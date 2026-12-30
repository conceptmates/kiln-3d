//! Hair, brows and lashes. A hairstyle is about a thousand curves grown by rule out of the scalp: they leave the skin, turn
//! the way the hair is combed, lie on head, neck and shoulders and hang where nothing holds them. Kiln's `strands` follow
//! them with a hundred thousand hairs.
use crate::geo::*;
use crate::glb::Piece;
use crate::making::Making;
use crate::model::Model;
use crate::noise::noise;
use crate::person::{flat, Ask, Body};
use crate::skin::Sheet;
use crate::zones;
use kiln_ir::strands::Guides;
use rayon::prelude::*;

/// How a hairstyle grows. Places are those of the mean person's head, lengths in metres.
#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub name: &'static str,
    /// Where the parting lies, to the person's left; none: the hair turns out of the crown.
    pub part: Option<f32>,
    /// Lengths on top, at the sides and at the back, and at the lower edge: before the ears and in the nape.
    pub long: [f32; 3],
    pub low: f32,
    /// Cut off so far below the chin.
    pub cut: f32,
    /// Hairs of the top end about so high over face and sides, one here, one there: that is what makes it a haircut and no
    /// cap. Places on the mean person; 0: they end where they end.
    pub rim: [f32; 2],
    /// How it is combed on top and at the sides: away from the parting or the crown, down, to the back.
    pub comb: [[f32; 3]; 2],
    /// Height over the skin it wins for each metre of its way.
    pub body: f32,
    /// How steeply it leaves the skin: 0 flat, 1 half way up.
    pub stand: f32,
    /// How much it keeps the way it has, 0..1.
    pub stiff: f32,
    /// Waves: how far to the side, and how long one is.
    pub wave: [f32; 2],
    /// How much neighbours differ in length and way, 0..1.
    pub messy: f32,
    pub count: u32,
    /// What the hairs do around the curves.
    pub more: &'static str,
}

pub const STYLES: [Style; 8] = [
    Style { name: "long", part: Some(0.012), long: [0.60; 3], low: 0.60, cut: 0.27, rim: [0.0; 2], comb: [[1.0, 0.25, 0.30], [0.1, 1.0, 0.16]], body: 0.085, stand: 0.9, stiff: 0.62, wave: [0.006, 0.115], messy: 0.0, count: 120_000, more: "segs=15 clump=0.35 clump_size=0.009 random=0.07 spread=0.012 frizz=0.006" },
    Style { name: "shoulder", part: Some(-0.022), long: [0.45; 3], low: 0.45, cut: 0.075, rim: [0.0; 2], comb: [[1.0, 0.25, 0.25], [0.1, 1.0, 0.10]], body: 0.10, stand: 1.0, stiff: 0.62, wave: [0.005, 0.10], messy: 0.0, count: 115_000, more: "segs=15 clump=0.35 clump_size=0.009 random=0.07 spread=0.015 frizz=0.007" },
    Style { name: "bob", part: Some(0.030), long: [0.35; 3], low: 0.35, cut: 0.004, rim: [0.0; 2], comb: [[1.0, 0.25, 0.20], [0.1, 1.0, 0.02]], body: 0.12, stand: 1.0, stiff: 0.6, wave: [0.0, 0.1], messy: 0.0, count: 110_000, more: "segs=15 clump=0.3 clump_size=0.007 random=0.05 spread=0.012 frizz=0.004" },
    Style { name: "pixie", part: Some(0.034), long: [0.082, 0.040, 0.030], low: 0.012, cut: 1.0, rim: [1.648, 1.612], comb: [[1.0, 0.1, -0.45], [0.2, 1.0, 0.05]], body: 0.15, stand: 1.1, stiff: 0.75, wave: [0.0, 0.1], messy: 0.24, count: 110_000, more: "segs=9 clump=0.62 clump_size=0.008 random=0.3 spread=0.05 frizz=0.015" },
    Style { name: "short", part: None, long: [0.034, 0.011, 0.010], low: 0.0035, cut: 1.0, rim: [0.0; 2], comb: [[0.30, 0.0, -0.30], [0.1, 1.0, 0.25]], body: 0.36, stand: 2.4, stiff: 0.88, wave: [0.0, 0.1], messy: 0.45, count: 115_000, more: "segs=7 clump=0.55 clump_size=0.006 random=0.35 spread=0.12 frizz=0.03" },
    Style { name: "side", part: Some(0.040), long: [0.070, 0.015, 0.012], low: 0.004, cut: 1.0, rim: [1.640, 1.640], comb: [[1.0, 0.0, 0.30], [0.1, 1.0, 0.35]], body: 0.24, stand: 1.7, stiff: 0.80, wave: [0.0, 0.1], messy: 0.14, count: 115_000, more: "segs=9 clump=0.6 clump_size=0.008 random=0.28 spread=0.045 frizz=0.012" },
    Style { name: "swept", part: None, long: [0.085, 0.017, 0.015], low: 0.004, cut: 1.0, rim: [0.0, 1.622], comb: [[0.06, 0.0, 1.0], [0.0, 0.45, 1.0]], body: 0.20, stand: 1.9, stiff: 0.80, wave: [0.0, 0.1], messy: 0.14, count: 115_000, more: "segs=11 clump=0.62 clump_size=0.009 random=0.25 spread=0.04 frizz=0.01" },
    Style { name: "buzz", part: None, long: [0.0065, 0.0045, 0.0040], low: 0.0018, cut: 1.0, rim: [0.0; 2], comb: [[0.4, 0.0, -0.8], [0.1, 1.0, 0.1]], body: 1.0, stand: 1.4, stiff: 0.9, wave: [0.0, 0.1], messy: 0.1, count: 120_000, more: "segs=3 clump=0 random=0.25 spread=0.18" },
];

/// Kiln's axes to the model's own (x to its left, y up, z to the front).
fn own(p: V) -> V {
    [p[0], p[2], -p[1]]
}
fn kiln(p: V) -> V {
    [p[0], -p[2], p[1]]
}

/// What long hair falls over.
pub struct Over {
    /// The points of the body, those under a top out on its cloth.
    pub v: Vec<V>,
    /// The top itself with all its folds.
    pub cloth: Option<Surface>,
}

/// The body hair lies on, with what is worn over it, and the mean person's place for each of its points.
struct Under<'a> {
    s: Surface,
    cloth: Option<&'a Surface>,
    mean: Vec<V>,
    /// Height of the chin of this person.
    chin: f32,
}

impl Under<'_> {
    fn new<'a>(m: &Model, b: &Body, over: &'a Over) -> Under<'a> {
        let (skin, inner) = (m.bits(&["skin"]), m.bits(&["mouth_sock", "eye_sockets"]));
        let on = |i: u32, g: u64| m.groups[i as usize] & g != 0;
        // no arms and nothing below the waist
        let (from, f) = part(&b.f, b.v.len(), |t| t.iter().all(|i| on(*i, skin) && m.rest[*i as usize][2] > 1.05 && m.rest[*i as usize][0].abs() < 0.32) && !t.iter().all(|i| on(*i, inner)));
        let at = |q: V| (0..m.rest.len()).filter(|i| on(*i as u32, skin)).min_by(|a, c| len(sub(own(m.rest[*a]), q)).total_cmp(&len(sub(own(m.rest[*c]), q)))).unwrap_or(0);
        let chin = b.v[at([0.0, 1.490, 0.130])][2];
        Under { s: Surface::new(from.iter().map(|i| over.v[*i as usize]).collect(), f, 0.012), cloth: over.cloth.as_ref(), mean: from.iter().map(|i| own(m.rest[*i as usize])).collect(), chin }
    }
    /// Out of the clothes. Beside their rim at the neck a point is not under them.
    fn out(&self, p: V) -> V {
        const OFF: f32 = 0.0015;
        let near = self.cloth.and_then(|c| c.near(p, 0.02)).filter(|h| h.d < OFF && dot(sub(p, h.p), h.n).abs() >= 0.8 * h.d.abs());
        near.map_or(p, |h| on(p, h.n, OFF - h.d))
    }
    fn place(&self, h: &Near) -> V {
        let f = self.s.f[h.tri as usize];
        (0..3).fold([0.0; 3], |a, k| on(a, self.mean[f[k] as usize], h.bary[k]))
    }
}

/// The parting there: from the forehead to the crown, where it runs out, as straight as a comb in a hand draws it.
fn parting(st: &Style, z: f32) -> f32 {
    st.part.map_or(0.0, |p| p * smooth(-0.075, 0.0, z) + 0.0016 * noise([0.0, 0.0, z], 38.0, 77))
}

/// The way the hair is combed at a place of the skin. `side`: which side of the parting the hair belongs to.
fn way(st: &Style, m: V, n: V, side: f32) -> V {
    const CROWN: f32 = -0.040;
    let top = smooth(0.45, 0.85, n[2]);
    let c: V = std::array::from_fn(|k| st.comb[1][k] + (st.comb[0][k] - st.comb[1][k]) * top);
    let out = unit([side * (side * (m[0] - parting(st, m[2]))).max(0.004), 0.0, if st.part.is_some() { (m[2] - CROWN).min(0.0) } else { m[2] - CROWN }]);
    let mut o = [out[0] * c[0], -c[1], out[2] * c[0] - c[2]];
    // hair stays out of the face
    let face = smooth(66.0, 44.0, zones::round(m)) * smooth(0.0, -0.012, m[1] - zones::hairline(m, false, 20.0)) * smooth(1.47, 1.50, m[1]);
    o[0] += 1.6 * side * face;
    o[2] -= 0.8 * face;
    unit(across(kiln(o), n))
}

/// Points on the scalp, nowhere nearer to each other than they must be. Along a parting they stand in pairs, one on each
/// side of it: the hairs between follow the nearest, so the line is as clean as the pairs are even.
fn roots(u: &Under, st: &Style, man: bool, age: f32, want: usize, seed: u32) -> Vec<Near> {
    let s = &u.s;
    let mut all = vec![];
    let mut sum = 0.0f64;
    for t in 0..s.f.len() {
        let f = s.f[t].map(|i| i as usize);
        if f.iter().all(|i| u.mean[*i][1] < 1.50) {
            continue;
        }
        let c = cross(sub(s.v[f[1]], s.v[f[0]]), sub(s.v[f[2]], s.v[f[0]]));
        sum += f64::from(len(c)) * 0.5;
        all.push((sum, t as u32));
    }
    let far = 0.72 * (0.062 / want as f32).sqrt();
    let mut grid: std::collections::HashMap<[i32; 3], Vec<V>> = Default::default();
    let cell = |p: V| p.map(|v| (v / far).floor() as i32);
    let mut out: Vec<Near> = vec![];
    let beside = |m: V| if st.part.is_some() && m[1] > 1.60 && m[2] > -0.075 { m[0] - parting(st, m[2]) } else { 1.0 };
    for k in 0..(want * 120) as u32 {
        let pairs = k < (want * 80) as u32;
        let x = f64::from(rnd(k, seed, 1)) * sum;
        let t = all[all.partition_point(|a| a.0 < x).min(all.len() - 1)].1;
        let (a, b) = (rnd(k, seed, 2).sqrt(), rnd(k, seed, 3));
        let bary = [1.0 - a, a * (1.0 - b), a * b];
        let f = s.f[t as usize].map(|i| i as usize);
        let of = |v: &[V]| (0..3).fold([0.0; 3], |q, k| on(q, v[f[k]], bary[k]));
        let h = Near { p: of(&s.v), n: unit(of(&s.n)), d: 0.0, tri: t, bary };
        let m = u.place(&h);
        // the ears are no scalp, whatever their height
        if zones::scalp(m, man, age, 0.0, seed) < 0.03 || m[0].abs() > 0.0815 {
            continue;
        }
        let d = beside(m);
        if pairs != (0.0020..0.0030).contains(&d) || !pairs && d.abs() < 0.0045 {
            continue;
        }
        let other = if pairs {
            let Some(o) = s.near(sub(h.p, [2.0 * d, 0.0, 0.0]), 0.02).filter(|o| (-0.0045..-0.0008).contains(&beside(u.place(o)))) else { continue };
            Some(o)
        } else {
            None
        };
        let c = cell(h.p);
        let near = if pairs { 0.0042 } else { far };
        let free = (0..27).all(|i| grid.get(&[c[0] + i % 3 - 1, c[1] + i / 3 % 3 - 1, c[2] + i / 9 - 1]).is_none_or(|l| l.iter().all(|q| len(sub(*q, h.p)) > near)));
        if free {
            grid.entry(c).or_default().push(h.p);
            out.push(h);
            if let Some(o) = other {
                out.push(o);
            }
        }
    }
    out
}

/// One curve from its root to its tip. `edge`: how high over the hairline it stands.
fn curve(u: &Under, st: &Style, r: &Near, edge: f32, k: u32, seed: u32) -> Vec<V> {
    const DOWN: V = [0.0, 0.0, -1.0];
    let m0 = u.place(r);
    let side = if m0[0] > parting(st, m0[2]) { 1.0 } else { -1.0 };
    // the sides grow into the top, and out of the lower edge
    let round = zones::round(m0);
    let top = smooth(1.628, 1.698, m0[1]);
    let side_ = mix([st.long[1]; 3], [st.long[2]; 3], smooth(100.0, 130.0, round))[0];
    let low = st.low + (side_ - st.low) * smooth(0.0, 0.050, edge).max(smooth(56.0, 44.0, round));
    // the small side of a parting is cut like the sides
    let small = if st.part.is_some_and(|p| p.abs() > 0.03) && st.long[0] < 0.2 && side * st.part.unwrap_or(0.0) > 0.0 { 0.30 } else { 1.0 };
    let mut l = low + (st.long[0] - low) * top * small;
    // the first hairs of the forehead are shorter
    l *= 0.62 + 0.38 * smooth(0.0, 0.012, edge);
    l *= 1.0 + 0.10 * (rnd(k, seed, 5) - 0.5) + 0.05 * noise(m0, 40.0, seed + 2) + 0.55 * st.messy * noise(m0, 75.0, seed + 4);
    let astray = st.messy * (55.0 * noise(m0, 60.0, seed + 14) + 24.0 * normal(k, seed, 15).clamp(-2.0, 2.0));
    let step = (l / 9.0).min(0.005);
    let cut = u.chin - st.cut + 0.012 * (rnd(k, seed, 6) - 0.5) + 0.010 * noise(m0, 25.0, seed + 3);
    let gain = st.body * (0.45 + 1.1 * rnd(k, seed, 7));
    let rim = mix([st.rim[0]; 3], [st.rim[1]; 3], smooth(36.0, 58.0, round))[0] + 0.030 * (rnd(k, seed, 9) - 0.40) + 0.012 * noise(m0, 60.0, seed + 6);
    // the first hairs over the forehead lie down at once, but for those combed back from it
    let stand = st.stand * (1.0 - 0.6 * smooth(0.022, 0.004, edge) * smooth(66.0, 50.0, round) * smooth(0.9, 0.5, st.comb[0][2]));
    let mut d = unit(on(turn(way(st, m0, r.n, side), r.n, astray), r.n, stand));
    let mut p = on(r.p, r.n, -0.0004);
    let mut q = vec![p];
    let mut s = 0.0;
    while s < l {
        let want = match u.s.near(p, 0.09) {
            Some(h) => {
                let m = u.place(&h);
                if st.rim[1] > 0.0 && s > 0.012 && m[1] < rim && m0[1] > rim {
                    break;
                }
                // it stands off the head, on the shoulders it lies
                let high = 0.0012 + gain * s.min(0.10 + 0.18 * smooth(1.44, 1.50, m[1]));
                let t = if m[1] > 1.49 { turn(way(st, m, h.n, side), h.n, astray) } else { across(on(DOWN, d, 0.45), h.n) };
                // far from the skin nothing holds the hair but its own weight
                let hold = smooth(0.055, 0.012, h.d - high) * if m[1] > 1.49 { 1.0 } else { 0.35 };
                let away = ((high - h.d) * 70.0).clamp(-0.55 * hold, 1.3);
                unit(on(mix(DOWN, t, hold), h.n, away))
            }
            None => DOWN,
        };
        // the longer, the more its weight wins over its stiffness
        d = unit(mix(want, d, st.stiff));
        p = on(p, d, step);
        if let Some(h) = u.s.near(p, 0.03) {
            let least = (0.0006 + 0.5 * gain * s).min(0.006);
            if h.d < least {
                p = on(p, h.n, least - h.d);
            }
        }
        s += step;
        q.push(p);
        if p[2] < cut {
            break;
        }
    }
    if st.wave[0] > 0.0 {
        waves(u, st, &mut q, m0, step, k, seed);
    }
    for _ in 0..2 {
        let old = q.clone();
        for i in 1..q.len() - 1 {
            q[i] = on(mul(old[i], 0.5), add(old[i - 1], old[i + 1]), 0.25);
        }
    }
    q
}

/// All guide curves of a style.
fn curves(u: &Under, st: &Style, roots: &[Near], man: bool, age: f32, seed: u32) -> Vec<Vec<V>> {
    let one = |(k, r): (usize, &Near)| {
        let m = u.place(r);
        curve(u, st, r, m[1] - zones::hairline(m, man, age), k as u32, seed)
    };
    let mut all: Vec<Vec<V>> = roots.par_iter().enumerate().map(one).collect();
    if st.long[0] > 0.2 {
        locks(u, st, roots, &mut all, seed);
        all.par_iter_mut().flatten().for_each(|p| *p = u.out(*p));
    }
    all
}

/// Below the chin long hair falls in locks: neighbours draw together. Hairs that lie evenly side by side look like a veil.
fn locks(u: &Under, st: &Style, roots: &[Near], curves: &mut [Vec<V>], seed: u32) {
    const APART: f32 = 0.026;
    const PULL: f32 = 0.72;
    let left = |r: &Near| {
        let m = u.place(r);
        m[0] > parting(st, m[2])
    };
    let sides: Vec<bool> = roots.iter().map(left).collect();
    let mut mids: Vec<usize> = vec![];
    for (i, r) in roots.iter().enumerate() {
        if mids.iter().all(|k| sides[*k] != sides[i] || len(sub(roots[*k].p, r.p)) > APART) {
            mids.push(i);
        }
    }
    let old = curves.to_vec();
    curves.par_iter_mut().enumerate().for_each(|(i, q)| {
        let far = |k: &usize| len(sub(roots[*k].p, roots[i].p)) * (1.0 + 0.4 * rnd(*k as u32, seed, 16));
        let Some(mid) = mids.iter().filter(|k| sides[**k] == sides[i]).min_by(|a, b| far(a).total_cmp(&far(b))).map(|k| &old[*k]) else { return };
        let to = |k: usize, p: V| len(sub(mid[k], p));
        let mut at = None;
        for p in q.iter_mut() {
            let w = PULL * smooth(u.chin + 0.01, u.chin - 0.13, p[2]);
            if w <= 0.0 {
                continue;
            }
            // the place of the lock's middle beside it, further down each time
            let mut k = at.unwrap_or_else(|| (0..mid.len()).min_by(|a, b| to(*a, *p).total_cmp(&to(*b, *p))).unwrap_or(0));
            while k + 1 < mid.len() && to(k + 1, *p) <= to(k, *p) {
                k += 1;
            }
            at = Some(k);
            *p = mix(*p, mid[k], w);
            if let Some(h) = u.s.near(*p, 0.02).filter(|h| h.d < 0.0015) {
                *p = on(*p, h.n, 0.0015 - h.d);
            }
        }
    });
}

/// Soft waves that neighbours share.
fn waves(u: &Under, st: &Style, q: &mut [V], m0: V, step: f32, k: u32, seed: u32) {
    let turn = 2.4 * noise(m0, 22.0, seed + 7) + 0.5 * (rnd(k, seed, 8) - 0.5);
    let old = q.to_vec();
    for i in 1..old.len() {
        let s = i as f32 * step;
        let d = unit(sub(old[(i + 1).min(old.len() - 1)], old[i - 1]));
        let out = u.s.near(old[i], 0.09).map_or([0.0, 1.0, 0.0], |h| h.n);
        let (a, b) = (unit(cross(d, out)), unit(across(out, d)));
        let ph = std::f32::consts::TAU * (s / st.wave[1] * (1.0 + 0.12 * noise(m0, 9.0, seed + 8)) + turn);
        let k = st.wave[0] * smooth(0.05, 0.22, s);
        q[i] = on(on(old[i], a, k * ph.sin()), b, 0.6 * k * ph.cos());
        if let Some(h) = u.s.near(q[i], 0.02) {
            if h.d < 0.0015 {
                q[i] = on(q[i], h.n, 0.0015 - h.d);
            }
        }
    }
}

/// The hairs of the brows: at the nose up, then along, the upper and the lower ones towards each other.
fn brows(u: &Under, man: bool, thick: f32, seed: u32) -> Guides {
    let mut g = Guides::default();
    let arch = crate::skin::arch(seed);
    let mut n = 0;
    for k in 0..60_000u32 {
        let t = (rnd(k, seed, 31) * u.s.f.len() as f32) as usize;
        let f = u.s.f[t.min(u.s.f.len() - 1)].map(|i| i as usize);
        if !(1.600..1.645).contains(&u.mean[f[0]][1]) || u.mean[f[0]][2] < 0.06 {
            continue;
        }
        let (a, c) = (rnd(k, seed, 32).sqrt(), rnd(k, seed, 33));
        let w = [1.0 - a, a * (1.0 - c), a * c];
        let of = |v: &[V]| (0..3).fold([0.0; 3], |q, k| on(q, v[f[k]], w[k]));
        let q = of(&u.mean);
        if zones::brow(q, man, thick * 1.15, arch, seed) < 0.15 {
            continue;
        }
        let (t, up, half) = zones::along_brow(q, man, arch);
        let half = half * thick;
        let mut deg = zones::line(t, &[(-0.08, 84.0), (0.08, 66.0), (0.22, 40.0), (0.5, 17.0), (0.7, 2.0), (0.85, -14.0), (1.05, -26.0)]);
        deg -= 26.0 * (up / half).clamp(-1.0, 1.0) * smooth(0.0, 0.25, t);
        deg += 9.0 * normal(k, seed, 34);
        let l = zones::line(t, &[(-0.08, 0.0055), (0.2, 0.0085), (0.55, 0.0090), (1.05, 0.0050)]) * (0.8 + 0.35 * rnd(k, seed, 35)) * if man { 1.12 } else { 0.95 };
        let (sn, cs) = deg.to_radians().sin_cos();
        let nrm = unit(of(&u.s.n));
        let d = unit(across(kiln([q[0].signum() * cs, sn, 0.0]), nrm));
        let p = on(of(&u.s.v), nrm, -0.0004);
        // lies down towards its tip, a little lower than it began
        let c: Vec<V> = (0..7).map(|i| { let x = i as f32 / 6.0; on(on(on(p, d, l * x), nrm, l * (0.42 * x - 0.30 * x * x)), [0.0, 0.0, -1.0], l * 0.10 * x * x) }).collect();
        g.push(&c);
        n += 1;
        if n >= 520 {
            break;
        }
    }
    g
}

/// The hairs of a beard, `long` metres at the chin: down the cheeks, out and down over the lip, forward under the chin.
fn beard(u: &Under, long: f32, seed: u32) -> Guides {
    let mut g = Guides::default();
    let want = if long > 0.004 { 1500 } else { 900 };
    let mut n = 0;
    for k in 0..150_000u32 {
        let t = (rnd(k, seed, 131) * u.s.f.len() as f32) as usize;
        let f = u.s.f[t.min(u.s.f.len() - 1)].map(|i| i as usize);
        if !(1.44..1.61).contains(&u.mean[f[0]][1]) || u.mean[f[0]][2] < -0.02 {
            continue;
        }
        let (a, c) = (rnd(k, seed, 132).sqrt(), rnd(k, seed, 133));
        let w = [1.0 - a, a * (1.0 - c), a * c];
        let of = |v: &[V]| (0..3).fold([0.0; 3], |q, k| on(q, v[f[k]], w[k]));
        let q = of(&u.mean);
        let thick = zones::beard(q, 0.0, seed);
        if thick < 0.08 {
            continue;
        }
        let [x, y] = zones::plane(q);
        let (s, x) = (x.signum(), x.abs());
        let lip = smooth(-57.0, -52.0, y) * smooth(38.0, 32.0, x);
        let chin = smooth(-58.0, -66.0, y) * smooth(40.0, 28.0, x);
        let deg = lip * zones::line(x, &[(0.0, 3.0), (4.0, 10.0), (12.0, 30.0), (20.0, 34.0), (30.0, 30.0), (38.0, 20.0)]) + chin * zones::line(x, &[(0.0, 0.0), (12.0, 8.0), (20.0, 16.0), (28.0, 22.0), (40.0, 14.0)]);
        let (sn, cs) = (deg + 11.0 * normal(k, seed, 134).clamp(-2.0, 2.0) + 14.0 * noise(q, 120.0, seed + 135)).to_radians().sin_cos();
        let way = [s * sn, -cs, 0.30 * chin - 0.22 * (1.0 - lip) * (1.0 - chin)];
        let nrm = unit(of(&u.s.n));
        let d = unit(across(kiln(way), nrm));
        // the lip is kept short, the cheeks shorter than the chin
        let l = long.min(0.0016) + (long - 0.0016).max(0.0) * (0.42 + 0.58 * chin - 0.12 * lip) * smooth(0.05, 0.6, thick);
        let l = l * (0.75 + 0.5 * rnd(k, seed, 136));
        let up = if long > 0.004 { 0.55 } else { 0.75 };
        let steps = if long > 0.004 { 8 } else { 2 };
        let mut p = on(of(&u.s.v), nrm, -0.0003);
        let mut c = vec![p];
        let mut d = unit(on(d, nrm, up));
        for _ in 0..steps {
            p = on(p, d, l / steps as f32);
            if let Some(h) = u.s.near(p, 0.03).filter(|h| h.d < 0.0008) {
                p = on(p, h.n, 0.0008 - h.d.max(-0.004));
            }
            c.push(p);
            d = unit(on(d, [0.0, 0.0, -1.0], 9.0 * l / steps as f32));
        }
        g.push(&c);
        n += 1;
        if n >= want {
            break;
        }
    }
    g
}

/// The lashes as fine tubes along the edge of the lids.
fn lashes(m: &Model, b: &Body, man: bool, seed: u32) -> Piece {
    let sock = m.bits(&["eye_sockets"]);
    let inside = |i: u32| m.groups[i as usize] & sock != 0;
    let mut edge: Vec<u32> = m.quads.iter().filter(|q| q.iter().any(|i| inside(*i)) && !q.iter().all(|i| inside(*i))).flatten().copied().filter(|i| !inside(*i)).collect();
    edge.sort_unstable();
    edge.dedup();
    let mut o = Piece::default();
    for (side, (c, _)) in [1.0f32, -1.0].iter().zip(b.eyes) {
        let mut e: Vec<V> = edge.iter().filter(|i| m.rest[**i as usize][0] * side > 0.0).map(|i| b.v[*i as usize]).collect();
        e.sort_by(|a, b| (a[0] * side).total_cmp(&(b[0] * side)));
        let (Some(first), Some(last)) = (e.first().copied(), e.last().copied()) else { continue };
        let mid = |x: f32| first[2] + (last[2] - first[2]) * ((x - first[0]) / (last[0] - first[0])).clamp(0.0, 1.0);
        for upper in [true, false] {
            let q: Vec<V> = e.iter().filter(|p| (p[2] > mid(p[0])) == upper).copied().collect();
            if q.len() < 4 {
                continue;
            }
            let n = if upper { 135 } else { 62 };
            for k in 0..n {
                let id = k * 4 + 2 * u32::from(*side > 0.0) + u32::from(upper);
                let r = |j: u32| rnd(id, seed, 50 + j);
                let g = |j: u32| normal(id, seed, 60 + j);
                // three or four lean together
                let knot = normal(k / 3 * 4 + id % 4, seed, 70) * 0.10;
                let from = if upper { 0.10 } else { 0.28 };
                let t = from + (0.985 - from) * (k as f32 + 0.8 * r(0)) / n as f32;
                let x = t * (q.len() - 1) as f32;
                let i = (x as usize).min(q.len() - 2);
                let root = mix(q[i], q[i + 1], x - i as f32);
                let out = unit(sub(root, c));
                let fan = (t - 0.42) * 0.95 * side;
                let d = unit([out[0] + fan + 0.05 * g(1) + knot, out[1] - 0.35 + 0.05 * g(2), out[2] + if upper { -0.12 } else { -0.35 } + 0.06 * g(3)]);
                let l = if upper { 0.0088 } else { 0.0050 } * (0.60 + 0.60 * (std::f32::consts::PI * (t * 0.9 + 0.1).min(1.0)).sin().max(0.0).powf(0.7)) * (0.72 + 0.34 * r(4)) * if man { 0.82 } else { 1.05 };
                let bend = if upper { 0.55 } else { -0.22 };
                let thick = if upper { 5.5e-5 } else { 3.8e-5 };
                tube(&mut o, root, d, bend, l, thick);
            }
        }
    }
    let on_head = (m.joint("head") as u32, 1.0);
    o.bind = vec![[on_head, (0, 0.0), (0, 0.0), (0, 0.0)]; o.v.len()];
    o
}

fn tube(o: &mut Piece, root: V, d: V, bend: f32, l: f32, r: f32) {
    const N: usize = 7;
    let a = unit(cross(d, [0.0, 0.0, 1.0]));
    let b = cross(d, a);
    let base = o.v.len() as u32;
    for k in 0..N {
        let t = k as f32 / (N - 1) as f32;
        let p = on(on(root, d, t * l), [0.0, 0.0, 1.0], l * bend * t * t);
        for q in 0..3 {
            let (s, c) = (q as f32 * std::f32::consts::TAU / 3.0).sin_cos();
            let n = on(mul(a, c), b, s);
            o.v.push(on(p, n, r * (1.0 - 0.92 * t)));
            o.n.push(n);
        }
    }
    for k in 0..N as u32 - 1 {
        for q in 0..3 {
            let (i, j) = (base + k * 3 + q, base + k * 3 + (q + 1) % 3);
            o.f.extend([[i, j, i + 3], [j, j + 3, i + 3]]);
        }
    }
}

/// A part of the skin a hair's breadth under it, for strands to grow from.
fn patch(m: &Model, b: &Body, has: impl Fn(V) -> bool) -> Piece {
    let skin = m.bits(&["skin"]);
    let bad = m.bits(&["mouth_sock", "eye_sockets", "ears"]);
    let p = flat(m, |q| q.iter().all(|i| m.groups[*i as usize] & skin != 0) && !q.iter().any(|i| m.groups[*i as usize] & bad != 0) && q.iter().any(|i| has(own(m.rest[*i as usize]))));
    let n: Vec<V> = p.from.iter().map(|i| b.n[*i as usize]).collect();
    let v = p.from.iter().zip(&n).map(|(i, n)| on(b.v[*i as usize], *n, -0.0004)).collect();
    Piece { v, n, uv: p.uv, f: p.f, bind: p.from.iter().map(|i| m.bind[*i as usize]).collect(), ..Piece::default() }
}

fn grey(size: usize, px: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, size as u32, size as u32);
    e.set_color(png::ColorType::Grayscale);
    e.set_depth(png::BitDepth::Eight);
    e.set_compression(png::Compression::Fast);
    e.write_header().and_then(|mut w| w.write_image_data(px)).map_err(|e| e.to_string())?;
    Ok(out)
}

/// The names of the haircuts.
pub fn names() -> impl Iterator<Item = &'static str> + Clone {
    STYLES.iter().map(|s| s.name).chain(["bald"])
}

/// How much hairs differ in light: grey hair is dark and white ones side by side.
fn vary(hair: V) -> f32 {
    let (least, most) = (hair[0].min(hair[1]).min(hair[2]), hair[0].max(hair[1]).max(hair[2]));
    0.22 + 0.5 * smooth(0.40, 0.08, (most - least) / most.max(1e-6)) * smooth(0.04, 0.10, most) * smooth(0.50, 0.28, most)
}

/// Hair, brows, beard and lashes of one person.
pub fn grow(m: &Model, b: &Body, over: &Over, ask: &Ask, mk: &mut Making) -> Result<(), String> {
    let (man, seed, age) = (ask.look.man, ask.look.seed, ask.look.age);
    let u = Under::new(m, b, over);
    let sheet = Sheet::new(m, ask.detail.size.min(2048));
    // fewer hairs from afar, each so much wider that they still hide the skin
    let (share, wide) = (ask.detail.hairs, ask.detail.hairs.powf(-0.7));
    let many = |n: f32| (n * share) as u32;
    let hair = ask.look.hair;
    mk.mat("%_Under", mul(hair, 0.6), 0.8, "");
    if ask.hair != "bald" {
        let st = STYLES.iter().find(|s| s.name == ask.hair).ok_or_else(|| format!("hair={}: one of {}", ask.hair, names().collect::<Vec<_>>().join(" ")))?;
        mk.object("Scalp", vec![(patch(m, b, |p| zones::scalp(p, man, age, 0.0, seed) > 0.0 || p[1] > 1.64 && p[2] < 0.06), "%_Under")]);
        let roots = roots(&u, st, man, age, if st.long[0] > 0.2 { 1300 } else { 2400 }, seed);
        let mut c = Guides::default();
        curves(&u, st, &roots, man, age, seed).iter().for_each(|q| c.push(q));
        let (guides, map) = (mk.save("_hair.hair", &kiln_io::hair::encode(&c))?, mk.save("_hair.png", &grey(sheet.size, &sheet.grey(m, |p, ear, _| zones::scalp(p, man, age, ear, seed)))?)?);
        mk.mat("%_Hair", hair, 0.32, "");
        mk.lines += &format!("strands %_Scalp count={} width={:.6} mat=%_Hair guides=\"{guides}\" map=\"{map}\" {} root=0.75 tip=1.1 vary={:.2}\n", many(st.count as f32), 0.000085 * wide, st.more, vary(hair));
    }
    let thick = 1.0 + 0.14 * normal(seed, 5, 90).clamp(-1.5, 1.5);
    let arch = crate::skin::arch(seed);
    mk.object("Brows", vec![(patch(m, b, |p| (1.603..1.642).contains(&p[1]) && p[2] > 0.065 && p[0].abs() < 0.064), "%_Under")]);
    let (guides, map) = (mk.save("_brow.hair", &kiln_io::hair::encode(&brows(&u, man, thick, seed)))?, mk.save("_brow.png", &grey(sheet.size, &sheet.grey(m, |p, _, _| zones::brow(p, man, thick, arch, seed)))?)?);
    // brows are darker and browner than the head's hair
    mk.mat("%_Brow", std::array::from_fn(|k| 0.55 * hair[k] + 0.30 * [0.045, 0.026, 0.017][k]), 0.4, "");
    mk.lines += &format!("strands %_Brows count={} width={:.6} mat=%_Brow guides=\"{guides}\" map=\"{map}\" segs=6 clump=0 random=0.35 spread=0.10 root=0.85 vary=0.2\n", many(if man { 24_000.0 } else { 20_000.0 }), 0.00008 * wide);
    // a beard, or what the razor left since yesterday
    let long = ask.look.beard.max(if man && ask.look.stubble > 0.15 { 0.0002 + 0.0012 * ask.look.stubble } else { 0.0 });
    if long > 0.0 {
        let p = patch(m, b, |p| zones::beard(p, 0.0, seed) > 0.0);
        let area: f32 = p.f.iter().map(|f| { let [a, b, c] = f.map(|i| p.v[i as usize]); 0.5 * len(cross(sub(b, a), sub(c, a))) }).sum();
        mk.object("Beard", vec![(p, "%_Under")]);
        let (guides, map) = (mk.save("_beard.hair", &kiln_io::hair::encode(&beard(&u, long, seed)))?, mk.save("_beard.png", &grey(sheet.size, &sheet.grey(m, |p, _, lip| zones::beard(p, lip, seed)))?)?);
        mk.mat("%_Beard", [hair[0], hair[1] * 0.96, hair[2] * 0.92], 0.38, "");
        let (thick, how) = if long > 0.004 { (1.3e6, "segs=8 clump=0.35 clump_size=0.004 random=0.35 spread=0.12 frizz=0.05 root=0.9 tip=0.35") } else { (0.85e6, "segs=2 clump=0 random=0.45 spread=0.30 root=1 tip=0.85") };
        mk.lines += &format!("strands %_Beard count={} width={:.6} mat=%_Beard guides=\"{guides}\" map=\"{map}\" {how} vary=0.25\n", many(area * thick), 0.0001 * wide);
    }
    mk.mat("person_lash", [0.012, 0.009, 0.008], 0.45, "");
    mk.object("Lashes", vec![(lashes(m, b, man, seed), "person_lash")]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hair leaves the skin within its first millimetres and stays outside.
    #[test]
    fn no_hair_goes_back_into_the_head() {
        let Some((m, a, b)) = crate::person::someone("Mia", "body=woman") else { return };
        let bare = Over { v: b.v.clone(), cloth: None };
        let u = Under::new(&m, &b, &bare);
        for st in &STYLES {
            let (mut n, mut under, mut deepest) = (0, 0, 0.0f32);
            for q in curves(&u, st, &roots(&u, st, false, a.look.age, 300, 7), false, a.look.age, 7) {
                let mut way = 0.0;
                for p in q.windows(2) {
                    way += len(sub(p[1], p[0]));
                    let Some(h) = u.s.near(p[1], 0.02).filter(|_| way > 0.003) else { continue };
                    n += 1;
                    under += i32::from(h.d < 0.0);
                    deepest = deepest.min(h.d);
                }
            }
            eprintln!("{}: {under} of {n} points near the skin lie under it, {:.2} mm deep", st.name, -1000.0 * deepest);
            assert!(n > 300 && under * 200 < n && deepest > -0.002, "{}: {under} of {n} points under the skin, {deepest} m deep", st.name);
        }
    }

    /// Long hair falls over a thick pullover, not into it.
    #[test]
    fn long_hair_lies_on_the_clothes() {
        let Some((m, a, b)) = crate::person::someone("Mia", "body=woman hair=long top=sweater") else { return };
        let over = crate::person::worn(&m, &b, &a);
        let cloth = over.cloth.as_ref().unwrap();
        let st = STYLES.iter().find(|s| s.name == "long").unwrap();
        let mut found = vec![];
        for o in [&over, &Over { v: b.v.clone(), cloth: None }] {
            let u = Under::new(&m, &b, o);
            let all = curves(&u, st, &roots(&u, st, false, a.look.age, 300, 7), false, a.look.age, 7);
            let near: Vec<f32> = all.iter().flatten().filter_map(|p| cloth.near(*p, 0.02).filter(|h| dot(sub(*p, h.p), h.n).abs() > 0.7 * h.d.abs())).map(|h| h.d).collect();
            let (n, under, deepest) = (near.len(), near.iter().filter(|d| **d < 0.0).count(), near.iter().fold(0.0f32, |a, d| a.min(*d)));
            eprintln!("{under} of {n} points near the cloth lie under it, {:.2} mm deep", -1000.0 * deepest);
            found.push((n, under, deepest));
        }
        let (n, under, deepest) = found[0];
        assert!(n > 300 && under * 100 < n && deepest > -0.002, "{under} of {n} points under the cloth, {deepest} m deep");
        assert!(found[1].1 * 5 > found[1].0, "without the clothes most of it must be under them, else this test sees nothing: {found:?}");
    }
}

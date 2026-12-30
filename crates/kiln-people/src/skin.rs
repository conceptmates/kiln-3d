//! The skin of a person as pictures, painted by rule: colour, roughness and fine relief. Blood and pigment take light away
//! by what they are; pores, moles, lines and lips lie where they lie on a person.
use crate::creases::Creases;
use crate::geo::{add, mix, mul, normal, normals, on, smooth, sub, unit, V};
use crate::hands::{Hands, Touch};
use crate::model::Model;
use crate::noise::{cells, layers};
use crate::tone::Tones;
use crate::zones::{self, Region, PARTS};
use rayon::prelude::*;

/// What a skin looks like.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// Share of pigment and of blood at the cheek ([`crate::tone::TONES`]).
    pub tone: [f32; 2],
    pub seed: u32,
    pub age: f32,
    pub man: bool,
    pub freckles: f32,
    /// Shaved hair of the beard under the skin, 0..1.
    pub stubble: f32,
    /// How long a beard is, in metres; 0: none.
    pub beard: f32,
    /// Colour of the hair as light: the skin between it is darker for it.
    pub hair: V,
    /// How much of the head has hair to hide, 0..1.
    pub hairy: f32,
    /// Lips: natural (0) to painted (1), and the colour.
    pub lipstick: f32,
    pub lips: V,
}

/// The pictures, `size` x `size`, first row on top.
pub struct Pictures {
    pub size: usize,
    pub colour: Vec<[u8; 3]>,
    pub rough: Vec<u8>,
    pub normal: Vec<[u8; 3]>,
}

/// Which face of the skin lies under each point of the picture, and where in it.
pub struct Sheet {
    pub size: usize,
    /// `u32::MAX`: none.
    tri: Vec<u32>,
    at: Vec<[f32; 2]>,
    f: Vec<[u32; 3]>,
    /// The mean person in the model's own axes.
    p: Vec<V>,
    n: Vec<V>,
    /// Metres along the picture's u and v at each face, and the turn from there to the picture.
    grid: Vec<[f32; 4]>,
}

/// So many times the blood of the cheek is in the lips.
const LIPS: f32 = 5.0;

const EAR: usize = 0;
const LIP: usize = 1;
const EYE: usize = 2;
const HAND: usize = 3;
const FEET: usize = 4;
const HEAD: usize = 5;
const IN: usize = 6;

impl Sheet {
    pub fn new(m: &Model, size: usize) -> Sheet {
        let own = |v: V| [v[0], v[2], -v[1]];
        let p: Vec<V> = m.rest.iter().map(|v| own(*v)).collect();
        let n: Vec<V> = normals(&m.rest, &m.tris()).iter().map(|v| own(*v)).collect();
        let skin = m.bits(&["skin"]);
        let mut s = Sheet { size, tri: vec![u32::MAX; size * size], at: vec![[0.0; 2]; size * size], f: vec![], p, n, grid: vec![] };
        for (q, t) in m.quads.iter().zip(m.uvs.as_chunks::<4>().0) {
            if q.iter().any(|i| m.groups[*i as usize] & skin == 0) {
                continue;
            }
            for k in [[0, 1, 2], [0, 2, 3]] {
                s.face(k.map(|k| q[k]), k.map(|k| t[k]));
            }
        }
        s
    }

    fn face(&mut self, f: [u32; 3], t: [[f32; 2]; 3]) {
        let size = self.size as f32;
        let (e, g) = ([t[1][0] - t[0][0], t[1][1] - t[0][1]], [t[2][0] - t[0][0], t[2][1] - t[0][1]]);
        let d = e[0] * g[1] - g[0] * e[1];
        if d.abs() < 1e-14 {
            return;
        }
        let id = self.f.len() as u32;
        self.f.push(f);
        // how the place on the person moves with u and v
        let (a, b) = (sub(self.p[f[1] as usize], self.p[f[0] as usize]), sub(self.p[f[2] as usize], self.p[f[0] as usize]));
        let du = mul(on(mul(a, g[1]), b, -e[1]), 1.0 / d);
        let dv = mul(on(mul(b, e[0]), a, -g[0]), 1.0 / d);
        self.grid.push([crate::geo::len(du) / size, crate::geo::len(dv) / size, 0.0, 0.0]);
        let end = |k: usize, h: fn(f32, f32) -> f32, s: f32| t.iter().fold(s, |x, c| h(x, c[k])) * size;
        let (x0, x1) = ((end(0, f32::min, 9.0) - 1.0).max(0.0) as usize, (end(0, f32::max, 0.0) + 2.0).min(size) as usize);
        let (y0, y1) = ((end(1, f32::min, 9.0) - 1.0).max(0.0) as usize, (end(1, f32::max, 0.0) + 2.0).min(size) as usize);
        for y in y0..y1 {
            for x in x0..x1 {
                let q = [(x as f32 + 0.5) / size - t[0][0], (y as f32 + 0.5) / size - t[0][1]];
                let (b1, b2) = ((q[0] * g[1] - g[0] * q[1]) / d, (e[0] * q[1] - q[0] * e[1]) / d);
                if b1 >= -1e-4 && b2 >= -1e-4 && b1 + b2 <= 1.0002 {
                    self.tri[y * self.size + x] = id;
                    self.at[y * self.size + x] = [b1, b2];
                }
            }
        }
    }

    fn blend(&self, i: usize, v: &[V]) -> V {
        let (f, [b, c]) = (self.f[self.tri[i] as usize], self.at[i]);
        on(on(mul(v[f[0] as usize], 1.0 - b - c), v[f[1] as usize], b), v[f[2] as usize], c)
    }

    /// Fills the points next to the painted ones, so no edge shows when the picture is made smaller.
    fn bleed<T: Copy + Send + Sync>(&self, v: &mut [T]) {
        let s = self.size;
        let mut has: Vec<bool> = self.tri.iter().map(|t| *t != u32::MAX).collect();
        for _ in 0..12 {
            let new: Vec<(usize, T)> = (0..s * s)
                .into_par_iter()
                .filter(|i| !has[*i])
                .filter_map(|i| {
                    let (x, y) = (i % s, i / s);
                    let by = [(x > 0).then(|| i - 1), (x + 1 < s).then(|| i + 1), (y > 0).then(|| i - s), (y + 1 < s).then(|| i + s)];
                    by.into_iter().flatten().find(|j| has[*j]).map(|j| (i, v[j]))
                })
                .collect();
            for (i, c) in new {
                v[i] = c;
                has[i] = true;
            }
        }
    }

    /// A grey picture of `f(place, ear, lip)`, 0..1.
    pub fn grey(&self, m: &Model, f: impl Fn(V, f32, f32) -> f32 + Sync) -> Vec<u8> {
        let share = self.shares(m);
        let mut out: Vec<u8> = (0..self.tri.len())
            .into_par_iter()
            .map(|i| if self.tri[i] == u32::MAX { 0 } else { let g = self.share(i, &share); (f(self.blend(i, &self.p), g[EAR], g[LIP]) * 255.0 + 0.5) as u8 })
            .collect();
        self.bleed(&mut out);
        out
    }

    fn shares(&self, m: &Model) -> Vec<[f32; 7]> {
        let b = [
            m.bits(&["ears"]),
            m.bits(&["upper_lip", "lower_lip"]),
            m.bits(&["left_orbital_region", "right_orbital_region"]),
            m.bits(&["left_hand", "right_hand"]),
            0,
            m.bits(&["head"]),
            m.bits(&["mouth_sock", "eye_sockets"]),
        ];
        m.groups.iter().zip(&self.p).map(|(g, p)| std::array::from_fn(|k| if k == FEET { smooth(0.11, 0.06, p[1]) } else { f32::from(g & b[k] != 0) })).collect()
    }
    fn share(&self, i: usize, s: &[[f32; 7]]) -> [f32; 7] {
        let (f, [b, c]) = (self.f[self.tri[i] as usize], self.at[i]);
        std::array::from_fn(|k| s[f[0] as usize][k] * (1.0 - b - c) + s[f[1] as usize][k] * b + s[f[2] as usize][k] * c)
    }

    pub fn paint(&self, m: &Model, l: &Look) -> Pictures {
        let share = self.shares(m);
        let regions: Vec<[f32; PARTS]> = self.p.par_iter().zip(&share).map(|(p, g)| zones::region(*p, g[HEAD], g[EAR], g[EYE], g[HAND]).list()).collect();
        let (tones, lines) = rayon::join(Tones::new, || Creases::new(l.age, l.man, l.seed));
        let one = One { l, tones, lines, hands: Hands::new(m), s: l.seed.wrapping_mul(101), dark: smooth(0.015, 0.16, l.tone[0]), calm: 1.0 - 0.38 * smooth(0.012, 0.003, l.tone[0]), old: ((l.age - 22.0) / 45.0).clamp(0.0, 1.4), arch: arch(l.seed), ruddy: 0.14 * normal(l.seed, 6, 90).clamp(-1.5, 1.5) };
        // per point: colour, roughness, height in metres
        let all: Vec<([f32; 3], f32, f32)> = (0..self.tri.len())
            .into_par_iter()
            .map(|i| {
                let t = self.tri[i];
                if t == u32::MAX {
                    return ([0.3, 0.2, 0.15], 0.5, 0.0);
                }
                let (f, [b, c]) = (self.f[t as usize].map(|i| i as usize), self.at[i]);
                let r = Region::of(std::array::from_fn(|k| regions[f[0]][k] * (1.0 - b - c) + regions[f[1]][k] * b + regions[f[2]][k] * c));
                let g = self.grid[t as usize];
                one.at(self.blend(i, &self.p), unit(self.blend(i, &self.n)), self.share(i, &share), r, g[0].max(g[1]))
            })
            .collect();
        let size = self.size;
        let mut colour: Vec<[u8; 3]> = all.par_iter().map(|a| a.0.map(byte)).collect();
        let mut rough: Vec<u8> = all.par_iter().map(|a| (a.1.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
        let mut normal: Vec<[u8; 3]> = (0..self.tri.len())
            .into_par_iter()
            .map(|i| {
                let t = self.tri[i];
                if t == u32::MAX {
                    return [128, 128, 255];
                }
                let h = |j: Option<usize>| j.filter(|j| self.tri[*j] != u32::MAX).map_or(all[i].2, |j| all[j].2);
                let (x, y) = (i % size, i / size);
                let g = self.grid[t as usize];
                let u = (h((x + 1 < size).then_some(i + 1)) - h((x > 0).then(|| i - 1))) / (2.0 * g[0].max(2e-5));
                let v = (h((y > 0).then(|| i - size)) - h((y + 1 < size).then_some(i + size))) / (2.0 * g[1].max(2e-5));
                unit([-u.clamp(-1.0, 1.0), -v.clamp(-1.0, 1.0), 1.0]).map(|v| ((v * 0.5 + 0.5) * 255.0 + 0.5) as u8)
            })
            .collect();
        self.bleed(&mut colour);
        self.bleed(&mut rough);
        self.bleed(&mut normal);
        Pictures { size, colour, rough, normal }
    }
}

fn byte(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    ((if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) * 255.0 + 0.5) as u8
}

fn ball(p: V, c: V, r: V) -> f32 {
    (-(0..3).map(|k| ((p[k] - c[k]) / r[k]).powi(2)).sum::<f32>()).exp()
}
fn both(p: V, c: V, r: V) -> f32 {
    ball(p, c, r) + ball(p, [-c[0], c[1], c[2]], r)
}

/// How high the brows of a person rise, -1..1.
pub fn arch(seed: u32) -> f32 {
    normal(seed, 4, 90).clamp(-1.0, 1.0)
}

/// What stays the same over one skin.
struct One<'a> {
    l: &'a Look,
    tones: Tones,
    lines: Creases,
    hands: Hands,
    s: u32,
    /// How dark the skin is, 0..1, and how old.
    dark: f32,
    old: f32,
    arch: f32,
    ruddy: f32,
    /// Hardly any pigment hides the blood of pale skin: the same share of it shows more, so there is less of it.
    calm: f32,
}

impl One<'_> {
    /// One place of the skin: colour as light, roughness, height in metres. `texel`: how large a point of the picture is.
    fn at(&self, p: V, n: V, g: [f32; 7], r: Region, texel: f32) -> (V, f32, f32) {
        let One { l, s, dark, old, .. } = *self;
        let head = g[HEAD];
        let face = head * smooth(0.055, 0.095, p[2]);
        // the red of the lips runs out before the corners of the mouth
        let lip = g[LIP] * (1.0 - g[IN]) * (0.30 + 0.70 * smooth(0.0245, 0.0175, p[0].abs()));
        let q = zones::plane(p);
        // how much of the finest things such a point can still show
        let fine = smooth(4.5e-4, 1.6e-4, texel);
        let n1 = layers(p, 55.0, s, 4);
        let n2 = layers(p, 240.0, s + 5, 4);
        let n3 = layers(p, 1500.0, s + 9, 2);
        let n4 = layers(p, 620.0, s + 12, 2);
        // Blood: by region, in clouds where a face reddens, and the net of fine veins on cheeks and nose.
        let mut blood = self.calm * r.blood * (1.0 + 0.25 * face) + self.ruddy * face + 0.12 * n1 + (0.16 + 0.14 * r.red.min(1.0)) * n2 + 0.16 * n3 + 0.27 * n4;
        blood += self.calm * 0.32 * r.red * smooth(-0.15, 0.60, layers(p, 85.0, s + 3, 3)) * (0.75 + 0.3 * old);
        blood += 0.20 * both(p, [0.10, 0.48, 0.05], [0.05, 0.05, 0.05]) + 0.25 * g[FEET];
        if r.red > 0.6 && fine > 0.0 {
            let c = cells(p, 340.0, s + 33);
            blood += 0.38 * fine * smooth(0.10, 0.0, c[1] - c[0]) * smooth(0.8, 1.2, r.red) * smooth(-0.1, 0.5, n1) * (0.15 + old);
        }
        // Pigment: soft clouds, freckles, moles, the spots of age.
        let mut mel = r.mel * (1.0 - 0.45 * dark) + 0.10 * n1 + 0.14 * layers(p, 120.0, s + 31, 4) + 0.08 * n3 + 0.18 * n4;
        let c = cells(p, 300.0, s + 40);
        let spot = smooth(0.16 + 0.22 * c[2], 0.02, c[0]) * f32::from(c[2] > 1.0 - 0.04 - 0.6 * l.freckles * r.freckle);
        mel += (0.30 + 1.25 * l.freckles) * spot * r.freckle * (1.0 - 0.7 * dark);
        let c = cells(p, 27.0, s + 60);
        let mole = smooth(0.040, 0.020, c[0]) * f32::from(c[2] > 0.94);
        let high = f32::from(c[2] > 0.97);
        mel += 1.9 * mole * (1.0 - 0.6 * dark);
        if old > 0.5 {
            let c = cells(p, 95.0, s + 65);
            mel += 0.55 * (old - 0.5) * smooth(0.36, 0.22, c[0] + 0.1 * n2) * f32::from(c[2] > 0.72) * (0.3 + r.freckle);
        }
        let palm = smooth(0.2, 0.7, g[HAND] * -n[1]) + smooth(0.3, 0.8, g[FEET] * -n[1]);
        mel -= 1.7 * dark * palm;
        let mut oxygen = r.oxygen;
        // Lips: thin skin over much blood. The upper one keeps more pigment.
        let edge = if l.man { smooth(0.32, 0.85, lip + 0.12 * n2) } else { smooth(0.15, 0.80, lip + 0.12 * n2) };
        if edge > 0.0 {
            let up = smooth(-57.0, -53.0, q[1]);
            blood += edge * (LIPS.ln() - blood + 0.18 * n2 + 0.14 * n4 + if l.man { -0.10 } else { 0.32 } - 0.28 * old.min(1.0));
            mel += edge * (0.05 - mel - dark * (0.75 - 0.6 * up) + 0.12 * n2);
            oxygen += edge * (0.68 - oxygen);
        }
        // the wet inside of lids and mouth
        let wet = smooth(0.2, 0.9, g[IN]);
        blood += wet * (3.9f32.ln() - blood);
        mel += wet * (-0.9 - mel);
        // Relief. What lies in a pore or a line is darker as well.
        let (mut h, mut hole) = (0.0f32, 0.0f32);
        if fine > 0.0 {
            let c = cells(p, 1050.0, s + 70);
            let (keep, own) = ((c[2] * 7.31).fract(), (c[2] * 13.7).fract());
            if keep * 78.0 < r.pores {
                // most are small, the few wide ones are what one sees from a metre away
                let wide = 0.5e-3 * r.wide * (0.6 + 1.5 * own * own);
                let k = (-(c[0] / 1050.0 / wide).powi(2)).exp() * fine;
                h -= 1e-6 * r.deep * (0.5 + 0.7 * own) * (0.55 + 0.35 * old.min(1.0)) * k * (1.0 - lip);
                hole += k * (0.45 + 0.55 * r.oil);
            }
            let f = 1000.0 / r.net;
            let c = cells(p, f, s + 80);
            h -= 1.25e-6 * r.groove * smooth(0.22, 0.0, c[1] - c[0]) * (0.7 + 0.5 * old) * fine * (1.0 - lip);
            // small swellings between them, that catch the light one by one
            h += 0.6e-6 * r.groove * smooth(0.6, 0.0, c[0]) * fine * (1.0 - lip);
        }
        // skin is never even: waves of 0.7, 1.6 and 4 mm, that break the shine; the thin skin around the eyes has less of them
        let thick = (0.35 + 0.65 * smooth(10.0, 60.0, r.deep)) * (1.0 - 0.6 * lip);
        h += thick * ((1.6e-5 + 0.8e-5 * old) * n3 + (5.5e-5 + 2.0e-5 * old) * n4 + (4.6e-5 + 4.4e-5 * old) * n2);
        let line = if face > 0.0 || p[1] < 1.50 && p[2] > -0.02 { self.lines.at(q) * smooth(0.12, 0.42, n[2]) * smooth(0.0, 0.03, p[2]) * smooth(1.385, 1.405, p[1]) * (1.0 - lip) } else { 0.0 };
        h += 1.15 * line;
        hole += (-line * 700.0).clamp(0.0, 0.5);
        mel += 0.5 * hole;
        blood += 0.35 * hole;
        // lines of the lips, of the knuckles and the back of the hand
        if lip > 0.0 {
            let c = cells([p[0], p[1] * 0.10, p[2] * 0.3], 800.0, s + 90);
            h -= (1.1e-4 + 0.5e-4 * old) * smooth(0.34, 0.0, c[1] - c[0]) * lip * (0.6 + 0.5 * n1);
        }
        if g[HAND] > 0.5 {
            let c = cells([p[0] * 0.35, p[1] * 0.35, p[2]], 700.0, s + 99);
            h -= 5e-5 * smooth(0.25, 0.0, c[1] - c[0]);
        }
        h += 2.5e-4 * mole * high;
        // no pigment in a nail, and blood close under it
        let hand = if g[HAND] > 0.5 { self.hands.at(p, n, s) } else { Touch::default() };
        blood += (0.28 + 0.06 * n2) * hand.joint;
        mel += (0.10 + 0.22 * dark) * hand.joint;
        mel += hand.nail * (-0.35 - 1.25 * dark - mel);
        blood += hand.nail * (0.62 + 0.10 * n2 - blood);
        oxygen += hand.nail * (0.74 - oxygen);
        h += hand.h - h * hand.nail;
        let mut c = self.tones.at(l.tone[0].ln() + mel, l.tone[1].ln() + blood, oxygen);
        // little light finds its way out of a pore
        c = mul(c, 1.0 - 0.26 * hole.min(1.0));
        c = mix(c, [0.76, 0.68, 0.57], (0.62 * hand.end).max(0.30 * hand.moon));
        if edge > 0.0 && l.lipstick > 0.0 {
            c = mix(c, mul(l.lips, 1.0 + 0.06 * n2), edge * l.lipstick * 0.92);
        }
        // Hair under the skin: shaved beards, brows and the head.
        let mut hair = 0.26 * zones::brow(p, l.man, 1.0, self.arch, l.seed);
        if l.man && l.stubble > 0.0 || l.beard > 0.0 {
            let beard = zones::beard(p, lip, l.seed);
            if beard > 0.0 {
                let c = cells(p, 950.0, s + 47);
                hair += beard * l.stubble.max(smooth(0.0, 0.006, l.beard)) * (0.30 + 0.08 * n1 + 0.40 * fine * smooth(0.32, 0.10, c[0]));
            }
        }
        hair += zones::scalp(p, l.man, l.age, g[EAR], l.seed) * head * l.hairy * 0.55;
        // pale hair hardly shows through the skin it grows in
        c = mix(c, add(mul(l.hair, 0.8), mul(c, 0.12)), hair.clamp(0.0, 0.9) * (0.25 + 0.75 * smooth(0.40, 0.08, l.hair[0])));
        // Shine: where the skin is oily, and in clouds of it. What the picture is too coarse to show as relief makes it dull.
        let mut rough = if l.man { 0.55 } else { 0.57 } - 0.15 * r.oil + 0.05 * n2 + 0.05 * n3 + 0.09 * n4 + 0.03 * n1 + 0.05 * old.min(1.0) + 0.12 * hole + 0.07 * (1.0 - fine);
        rough += (0.42 - 0.16 * l.lipstick + 0.05 * n2 - rough) * lip * 0.9;
        rough += (0.16 - rough) * smooth(0.3, 0.9, g[IN]);
        rough += (0.34 - rough) * hand.nail;
        (c, rough.clamp(0.12, 0.85), h)
    }
}

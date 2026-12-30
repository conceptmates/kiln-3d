//! A body with wanted measures: of all people the model knows, the most likely one with this height, this weight and
//! these girths. What is typical for women and men is taken from the means of ANSUR II (2012, 6,068 people) and of
//! Farkas' faces; the model itself knows no sex.
use crate::geo::*;
use crate::model::{Model, BODIES, BONES, FACES};
use rayon::prelude::*;

/// Places on the skin that stay the same places whatever the person: between two points each.
type Spots = Vec<(u32, u32, f32)>;

#[derive(Clone, Debug)]
enum Kind {
    /// A tape around the places, seen from above.
    Around,
    /// From the first place to the last, along one axis.
    Along(usize),
    /// How wide the places lie on this axis.
    Wide(usize),
    /// Litres in the skin.
    Volume,
}

struct Tape {
    name: &'static str,
    kind: Kind,
    at: Spots,
}

/// The tapes of a model, laid on its mean person.
pub struct Tapes {
    list: Vec<Tape>,
    skin: Vec<[u32; 3]>,
    /// What each says of the mean person.
    pub mean: Vec<f32>,
}

/// Kilograms a litre of a person weighs.
const DENSITY: f32 = 1.01;

/// Where a level plane at `z` cuts the skin that `keep` takes.
fn slice(m: &Model, tris: &[[u32; 3]], z: f32, keep: &dyn Fn(u32) -> bool) -> Spots {
    let mut out = vec![];
    for t in tris.iter().filter(|t| t.iter().all(|i| keep(*i))) {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let (p, q) = (m.rest[a as usize][2] - z, m.rest[b as usize][2] - z);
            if a < b && (p < 0.0) != (q < 0.0) {
                out.push((a, b, p / (p - q)));
            }
        }
    }
    out
}

/// Around the convex shape of points seen from above.
fn hull(mut p: Vec<[f32; 2]>) -> f32 {
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    let turn = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let half = |it: &mut dyn Iterator<Item = &[f32; 2]>| {
        let mut h: Vec<[f32; 2]> = vec![];
        for q in it {
            while h.len() > 1 && turn(h[h.len() - 2], h[h.len() - 1], *q) <= 0.0 {
                h.pop();
            }
            h.push(*q);
        }
        h.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum::<f32>()
    };
    half(&mut p.iter()) + half(&mut p.iter().rev())
}

impl Tapes {
    pub fn new(m: &Model) -> Tapes {
        let skin: Vec<[u32; 3]> = { let b = m.bits(&["skin"]); m.tris().into_iter().filter(|t| t.iter().all(|i| m.groups[*i as usize] & b != 0)).collect() };
        let arm: Vec<bool> = {
            let far: Vec<u32> = (0..m.names.len() as u32).filter(|j| ["_arm", "_elbow", "_hand"].iter().any(|p| m.names[*j as usize].contains(p))).collect();
            m.bind.iter().map(|b| b.iter().filter(|b| far.contains(&b.0)).map(|b| b.1).sum::<f32>() > 0.5).collect()
        };
        let trunk = |i: u32| !arm[i as usize];
        let ring = |z: f32| slice(m, &skin, z, &trunk);
        let around = |z: f32| hull(place(&m.rest, &ring(z)).iter().map(|p| [p[0], p[1]]).collect());
        let j = |n: &str| m.joints[m.joint(n)];
        // the waist is the narrowest between ribs and hips, the seat the widest below it
        let best = |a: f32, b: f32, s: f32| (0..=40).map(|i| a + (b - a) * i as f32 / 40.0).min_by(|p, q| (s * around(*p)).total_cmp(&(s * around(*q)))).unwrap_or(a);
        let (chest, hips) = (j("spine_3")[2], j("left_leg")[2]);
        let waist = best(hips + 0.10, chest - 0.02, 1.0);
        let seat = best(hips - 0.10, hips + 0.03, -1.0);
        let armpit = j("left_arm")[2] - 0.10;
        let left = |i: u32| m.rest[i as usize][0] > 0.0;
        // the face: points of the middle line and of the groups
        let eye = j("left_eye");
        let outer = m.bits(&["skin_exterior"]);
        let pick = |keep: &dyn Fn(V, u64) -> bool, best: &dyn Fn(V) -> f32| -> u32 {
            (0..m.rest.len()).filter(|i| m.groups[*i] & outer != 0 && keep(m.rest[*i], m.groups[*i])).max_by(|a, b| best(m.rest[*a]).total_cmp(&best(m.rest[*b]))).unwrap_or(0) as u32
        };
        let bits = |g: &str| m.bits(&[g]);
        let (nose, lips, ears) = (bits("nose_region"), m.bits(&["upper_lip", "lower_lip"]), bits("ears"));
        let mid = |p: V| p[0].abs() < 0.004;
        let front = |p: V| p[1] < 0.0;
        let nasion = pick(&|p, _| mid(p) && front(p) && (p[2] - eye[2] - 0.006).abs() < 0.014, &|p| p[1]);
        let brow = pick(&|p, _| mid(p) && front(p) && (p[2] - eye[2] - 0.034).abs() < 0.008, &|p| -p[1]);
        let mouth = { let v: Vec<f32> = (0..m.rest.len()).filter(|i| m.groups[*i] & lips != 0).map(|i| m.rest[i][2]).collect(); v.iter().sum::<f32>() / v.len() as f32 };
        let chin = pick(&|p, _| mid(p) && p[1] < eye[1] + 0.003 && (mouth - 0.075..mouth - 0.02).contains(&p[2]), &|p| -p[2]);
        let tip = pick(&|p, g| mid(p) && g & nose != 0, &|p| -p[1]);
        let sub_nose = pick(&|p, _| mid(p) && front(p) && p[2] < m.rest[tip as usize][2] - 0.004 && p[2] > mouth + 0.008, &|p| p[1]);
        let side = |g: u64, s: f32, lo: f32, hi: f32| pick(&|p, b| b & g != 0 && p[2] > lo && p[2] < hi, &|p| s * p[0]);
        let base = m.rest[sub_nose as usize][2];
        let face_at = |z: f32| slice(m, &skin, z, &|i| m.groups[i as usize] & ears == 0 && m.rest[i as usize][1] < eye[1] + 0.085);
        let one = |i: u32| (i, i, 0.0);
        let top = pick(&|p, _| p[1] > eye[1], &|p| p[2]);
        let soles = { let low = m.rest.iter().fold(f32::MAX, |a, p| a.min(p[2])); (0..m.rest.len() as u32).filter(|i| m.rest[*i as usize][2] < low + 0.002).map(one).collect::<Spots>() };
        let crotch = pick(&|p, _| p[0].abs() < 0.008 && p[2] > 0.55 && p[2] < hips + 0.02 && p[1].abs() < 0.05, &|p| -p[2]);
        let slit = pick(&|p, g| mid(p) && g & bits("upper_lip") != 0, &|p| -p[2] - 0.5 * p[1]);
        let lip = |s: f32| pick(&|p, g| mid(p) && g & lips != 0, &|p| s * p[2]);
        let t = |name, kind, at| Tape { name, kind, at };
        let list = vec![
            t("height", Kind::Along(2), vec![soles[0], one(top)]),
            t("weight", Kind::Volume, vec![]),
            t("chest", Kind::Around, ring(best(chest - 0.02, armpit, -1.0))),
            t("under", Kind::Around, ring(best(chest - 0.02, armpit, -1.0) - 0.075)),
            t("waist", Kind::Around, ring(waist)),
            t("hips", Kind::Around, ring(seat)),
            t("thigh", Kind::Around, slice(m, &skin, seat - 0.14, &|i| trunk(i) && left(i))),
            t("calf", Kind::Around, slice(m, &skin, j("left_knee")[2] - 0.12, &|i| trunk(i) && left(i))),
            t("neck", Kind::Around, ring(j("neck")[2] + 0.040)),
            t("shoulders", Kind::Wide(0), vec![]),
            t("legs", Kind::Along(2), vec![soles[0], one(crotch)]),
            t("head_wide", Kind::Wide(0), face_and_back(m, &skin, eye[2] + 0.055, ears)),
            t("head_long", Kind::Wide(1), face_and_back(m, &skin, eye[2] + 0.035, ears)),
            t("cheeks", Kind::Wide(0), face_at(eye[2] - 0.022)),
            t("jaw", Kind::Wide(0), face_at(mouth - 0.004)),
            t("chin", Kind::Wide(0), slice(m, &skin, mouth - 0.030, &|i| m.rest[i as usize][1] < eye[1] - 0.012)),
            t("face", Kind::Along(2), vec![one(chin), one(nasion)]),
            t("nose_long", Kind::Along(2), vec![one(sub_nose), one(nasion)]),
            t("nose_wide", Kind::Along(0), vec![one(side(nose, -1.0, base - 0.004, base + 0.016)), one(side(nose, 1.0, base - 0.004, base + 0.016))]),
            t("nose_out", Kind::Along(1), vec![one(tip), one(sub_nose)]),
            t("mouth", Kind::Along(0), vec![one(side(lips, -1.0, 0.0, 9.0)), one(side(lips, 1.0, 0.0, 9.0))]),
            t("lips", Kind::Along(2), vec![one(lip(-1.0)), one(lip(1.0))]),
            t("over_lip", Kind::Along(2), vec![one(lip(1.0)), one(sub_nose)]),
            t("under_lip", Kind::Along(2), vec![one(chin), one(slit)]),
            t("brow", Kind::Along(1), vec![one(brow), one(nasion)]),
        ];
        let mut s = Tapes { list, skin, mean: vec![] };
        s.mean = s.read(&m.rest, &m.joints, m);
        s
    }

    fn one(&self, t: &Tape, v: &[V], j: &[V], m: &Model) -> f32 {
        let p = place(v, &t.at);
        match t.kind {
            _ if t.name == "shoulders" => (j[m.joint("left_arm")][0] - j[m.joint("right_arm")][0]).abs(),
            Kind::Around => hull(p.iter().map(|p| [p[0], p[1]]).collect()),
            Kind::Along(a) => p[p.len() - 1][a] - p[0][a],
            Kind::Wide(a) => p.iter().map(|p| p[a]).fold(f32::MIN, f32::max) - p.iter().map(|p| p[a]).fold(f32::MAX, f32::min),
            Kind::Volume => self.skin.iter().map(|t| { let [a, b, c] = t.map(|i| v[i as usize]); f64::from(dot(a, cross(b, c))) }).sum::<f64>() as f32 / 6.0 * 1000.0 * DENSITY,
        }
    }
    pub fn read(&self, v: &[V], j: &[V], m: &Model) -> Vec<f32> {
        self.list.iter().map(|t| self.one(t, v, j, m)).collect()
    }
    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.list.iter().map(|t| t.name)
    }
}

fn face_and_back(m: &Model, skin: &[[u32; 3]], z: f32, ears: u64) -> Spots {
    slice(m, skin, z, &|i| m.groups[i as usize] & ears == 0)
}

fn place(v: &[V], at: &Spots) -> Vec<V> {
    at.iter().map(|(a, b, t)| mix(v[*a as usize], v[*b as usize], *t)).collect()
}

/// What is asked of a person; what is `None` follows from the rest.
#[derive(Clone, Debug, PartialEq)]
pub struct Wish {
    pub man: bool,
    pub height: f32,
    pub weight: f32,
    pub chest: Option<f32>,
    pub waist: Option<f32>,
    pub hips: Option<f32>,
    pub seed: u32,
    /// How much one person differs from the next, 0..1.5.
    pub own: f32,
}

/// Typical measures in metres for this height and weight, each with how exactly it is wanted (one part in so many).
fn typical(w: &Wish, tapes: &Tapes) -> Vec<(f32, f32)> {
    // men 1.756 m and 85.5 kg, women 1.629 m and 67.8 kg on average
    let (h0, m0) = if w.man { (1.756, 85.5) } else { (1.629, 67.8) };
    let (tall, thick) = (w.height / h0, (w.weight / w.height) / (m0 / h0));
    let pick = |m: f32, f: f32| if w.man { m } else { f };
    // half way between the means of women and men times this gives one of them
    let part = |ratio: f32| if w.man { 2.0 * ratio / (1.0 + ratio) } else { 2.0 / (1.0 + ratio) };
    // no one is typical in everything
    let own = |n: &str, i: usize| (differ(n) * w.own * normal(w.seed, i as u32, 79).clamp(-2.0, 2.0)).exp();
    tapes.list.iter().zip(&tapes.mean).enumerate().map(|(i, (t, mean))| {
        let girth = |g: f32, e: f32| g * tall * (thick / tall).max(0.3).powf(e);
        let (want, exact) = match t.name {
            "height" => (w.height, 1000.0),
            "weight" => (w.weight, 150.0),
            "chest" => (w.chest.unwrap_or(girth(pick(1.030, 0.945), 0.50)), if w.chest.is_some() { 200.0 } else { 60.0 }),
            "under" => (w.chest.map_or(1.0, |c| c / girth(pick(1.030, 0.945), 0.50)) * girth(pick(0.985, 0.805), 0.50), 60.0),
            "waist" => (w.waist.unwrap_or(girth(pick(0.900, 0.780), 0.75)), if w.waist.is_some() { 200.0 } else { 60.0 }),
            "hips" => (w.hips.unwrap_or(girth(pick(1.010, 1.021), 0.45)), if w.hips.is_some() { 200.0 } else { 60.0 }),
            "thigh" => (girth(pick(0.605, 0.610), 0.55), 25.0),
            "calf" => (girth(pick(0.393, 0.373), 0.35), 25.0),
            "neck" => (mean * pick(1.095, 0.91) * tall * (thick / tall).max(0.3).powf(0.35), 50.0),
            "shoulders" => (mean * part(1.14) * (0.6 + 0.4 * tall), 60.0),
            "legs" => (w.height * pick(0.4815, 0.4755), 60.0),
            // heads hardly grow with height
            "head_wide" => (mean * part(1.035) * tall.powf(0.2), 40.0),
            "head_long" => (mean * part(1.045) * tall.powf(0.2), 40.0),
            "cheeks" => (mean * 0.965 * part(1.055) * thick.powf(0.14), 40.0),
            "jaw" => (mean * 0.940 * part(1.115) * thick.powf(0.22), 40.0),
            "chin" => (mean * part(1.140), 25.0),
            "face" => (mean * part(1.119), 40.0),
            "nose_long" => (mean * part(1.083), 25.0),
            "nose_wide" => (mean * part(1.110), 20.0),
            "nose_out" => (mean * part(1.040), 12.0),
            "mouth" => (mean * part(1.080), 20.0),
            "lips" => (mean * part(0.880), 14.0),
            "over_lip" => (mean * part(1.150), 14.0),
            "under_lip" => (mean * part(1.150), 25.0),
            "brow" => (mean + if w.man { 0.0022 } else { -0.0018 }, 6.0),
            _ => (*mean, 1.0),
        };
        let asked = match t.name {
            "chest" => w.chest.is_some(),
            "waist" => w.waist.is_some(),
            "hips" => w.hips.is_some(),
            _ => false,
        };
        (if asked { want } else { want * own(t.name, i) }, exact)
    }).collect()
}

/// How much people of one height and weight differ in a measure: one standard deviation as a share of it (ANSUR II;
/// Farkas for the face).
fn differ(name: &str) -> f32 {
    match name {
        "chest" | "waist" | "hips" | "thigh" | "calf" => 0.022,
        "neck" | "shoulders" => 0.035,
        "legs" => 0.016,
        "head_wide" | "head_long" => 0.034,
        "cheeks" => 0.034,
        "jaw" => 0.050,
        "chin" | "under_lip" => 0.080,
        "face" => 0.045,
        "nose_long" => 0.062,
        "nose_wide" => 0.070,
        "nose_out" => 0.110,
        "mouth" => 0.060,
        "lips" => 0.160,
        "over_lip" => 0.110,
        "brow" => 0.350,
        _ => 0.0,
    }
}

/// The numbers of [`Model::shape`] for a wish.
pub fn person(m: &Model, tapes: &Tapes, w: &Wish) -> Vec<f32> {
    let n = m.shape.len();
    let k = BONES + BODIES + FACES;
    let own = |i: usize| normal(w.seed, i as u32, 77).clamp(-2.0, 2.0) * w.own * if i < BONES { 0.5 } else if i < BONES + BODIES { 0.55 } else { 0.72 };
    let start: Vec<f32> = (0..n).map(|i| if i < k { own(i) } else { 0.4 * own(i) }).collect();
    // plain numbers -> what the model takes: lengths of bones go together
    let real = |u: &[f32]| -> Vec<f32> {
        let mut z = u.to_vec();
        for (c, z) in z[..BONES].iter_mut().enumerate() {
            *z = (0..BONES).map(|r| u[r] * m.skel[r * BONES + c]).sum();
        }
        z
    };
    let want = typical(w, tapes);
    let mut u = start.clone();
    for _ in 0..6 {
        let (v, j) = m.figure(&real(&u));
        let now = tapes.read(&v, &j, m);
        // how each number moves each tape
        let step = 0.25f32;
        let rows: Vec<Vec<f32>> = (0..k)
            .into_par_iter()
            .map(|i| {
                let mut u2 = u.clone();
                u2[i] += step;
                let (v2, j2) = if i < BONES {
                    m.figure(&real(&u2))
                } else {
                    let (mut v2, mut j2) = (v.clone(), j.clone());
                    let w = &m.shape[i];
                    v2[w.from as usize..].iter_mut().zip(&w.v).for_each(|(p, d)| (0..3).for_each(|a| p[a] += f32::from(d[a]) * w.k * step));
                    j2.iter_mut().zip(&m.shape_joints[i * j.len()..]).for_each(|(j, d)| *j = on(*j, *d, step));
                    (v2, j2)
                };
                tapes.read(&v2, &j2, m).iter().zip(&now).map(|(a, b)| (a - b) / step).collect()
            })
            .collect();
        // the nearest to `start` with these measures: u = start + Jt (J Jt + E)^-1 (want - now + J (u - start))
        let t = want.len();
        let scale: Vec<f64> = want.iter().map(|w| f64::from(w.1 / w.0.abs().max(0.004))).collect();
        let mut a = vec![vec![0.0f64; t + 1]; t];
        for r in 0..t {
            for c in 0..t {
                a[r][c] = rows.iter().map(|x| f64::from(x[r]) * f64::from(x[c])).sum::<f64>() * scale[r] * scale[c] + if r == c { 1.0 } else { 0.0 };
            }
            let far: f64 = rows.iter().enumerate().map(|(i, x)| f64::from(x[r]) * f64::from(u[i] - start[i])).sum();
            a[r][t] = (f64::from(want[r].0 - now[r]) + far) * scale[r];
        }
        let x = solve(a);
        for (i, row) in rows.iter().enumerate() {
            u[i] = start[i] + (0..t).map(|r| f64::from(row[r]) * scale[r] * x[r]).sum::<f64>() as f32;
        }
        u.iter_mut().for_each(|v| *v = v.clamp(-4.5, 4.5));
    }
    real(&u)
}

/// Gauss with the largest first.
fn solve(mut a: Vec<Vec<f64>>) -> Vec<f64> {
    let n = a.len();
    for c in 0..n {
        let p = (c..n).max_by(|x, y| a[*x][c].abs().total_cmp(&a[*y][c].abs())).unwrap_or(c);
        a.swap(c, p);
        let d = a[c][c];
        if d.abs() < 1e-30 {
            continue;
        }
        for r in 0..n {
            if r != c {
                let f = a[r][c] / d;
                if f != 0.0 {
                    for k in c..=n {
                        a[r][k] -= f * a[c][k];
                    }
                }
            }
        }
    }
    (0..n).map(|i| if a[i][i].abs() < 1e-30 { 0.0 } else { a[i][n] / a[i][i] }).collect()
}

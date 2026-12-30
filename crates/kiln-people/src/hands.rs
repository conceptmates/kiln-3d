//! Hands: how they hang at rest, their nails, and the skin over the joints of the fingers.
use crate::geo::*;
use crate::model::Model;
use crate::noise::noise;
use std::f32::consts::TAU;

const FINGERS: [&str; 5] = ["thumb", "index", "middle", "ring", "pinky"];

/// Three axes of a hand of the mean person: over it from the index to the little finger, the way the fingers go, out of its palm.
fn axes(p: &impl Fn(&str, u32) -> V, s: f32) -> [V; 3] {
    let over = unit(sub(p("pinky", 1), p("index", 1)));
    let ahead = unit(sub(p("middle", 4), p("middle", 1)));
    [over, ahead, mul(unit(cross(over, ahead)), s)]
}

/// Turns the joints of a hand that does nothing: the fingers close, the little one most, and lie side by side; the thumb comes
/// to them. `side`: left or right.
pub fn at_ease(m: &Model, side: &str, t: &mut Vec<(usize, V, f32)>) {
    let j = |f: &str, i: u32| m.joint(&format!("{side}_hand_{f}_{i}"));
    let p = |f: &str, i: u32| m.joints[j(f, i)];
    let [_, ahead, palm] = axes(&p, if side == "left" { 1.0 } else { -1.0 });
    // from one direction to another
    let mut to = |joint: usize, a: V, b: V, deg: f32| {
        let n = cross(a, b);
        if len(n) > 1e-3 {
            t.push((joint, unit(n), deg));
        }
    };
    for (k, f) in FINGERS.iter().enumerate() {
        let k = k as f32;
        if *f == "thumb" {
            let along = unit(sub(p(f, 3), p(f, 1)));
            to(j(f, 1), along, palm, 9.0);
            [(1, 15.0), (2, 12.0), (3, 18.0)].iter().for_each(|(i, deg)| to(j(f, *i), along, ahead, *deg));
            continue;
        }
        let along = unit(sub(p(f, 4), p(f, 1)));
        let fan = unit(across(along, palm));
        to(j(f, 1), fan, ahead, 0.55 * dot(fan, ahead).clamp(-1.0, 1.0).acos().to_degrees());
        [(1, 15.0 + 4.5 * k), (2, 26.0 + 3.0 * k), (3, 13.0 + 2.0 * k)].iter().for_each(|(i, deg)| to(j(f, *i), along, palm, *deg));
    }
}

/// A finger of the mean person, in the model's own axes.
struct Finger {
    /// Its joints and its tip.
    at: [V; 4],
    /// The way each part goes.
    way: [V; 3],
    /// Out of its back, where the nail is.
    up: V,
    /// Half as wide as it is there.
    half: f32,
    thumb: bool,
    /// How much of the moon of the nail one sees.
    moon: f32,
}

/// What a hand adds to the skin at a place, each 0..1 but for the relief.
#[derive(Clone, Copy, Debug, Default)]
pub struct Touch {
    pub nail: f32,
    /// The pale moon at the root of a nail, and its free end.
    pub moon: f32,
    pub end: f32,
    /// The loose skin on the back of a joint.
    pub joint: f32,
    /// In metres.
    pub h: f32,
}

pub struct Hands([Vec<Finger>; 2]);

impl Hands {
    pub fn new(m: &Model) -> Hands {
        let own = |v: V| [v[0], v[2], -v[1]];
        let skin = m.bits(&["skin"]);
        Hands([("left", 1.0f32), ("right", -1.0)].map(|(side, s)| {
            let j = |f: &str, i: u32| m.joint(&format!("{side}_hand_{f}_{i}"));
            let p = |f: &str, i: u32| own(m.joints[j(f, i)]);
            let [over, _, palm] = axes(&p, s);
            FINGERS
                .iter()
                .enumerate()
                .map(|(k, f)| {
                    let mut at = [1, 2, 3, 4].map(|i| p(f, i));
                    let last = unit(sub(at[3], at[2]));
                    let ends = [j(f, 3) as u32, j(f, 4) as u32];
                    let tip: Vec<V> = (0..m.rest.len())
                        .filter(|i| m.groups[*i] & skin != 0 && m.bind[*i].iter().filter(|b| ends.contains(&b.0)).map(|b| b.1).sum::<f32>() > 0.5)
                        .map(|i| sub(own(m.rest[i]), at[2]))
                        .collect();
                    let reach = tip.iter().fold(0.01, |a, p| dot(*p, last).max(a));
                    // a thumb is turned towards the others
                    let out = if k == 0 { add(mul(palm, -0.75), mul(over, -0.66)) } else { mul(palm, -1.0) };
                    let up = unit(across(out, last));
                    let wide = cross(last, up);
                    let (lo, hi) = tip.iter().filter(|p| (reach - 0.013..reach - 0.005).contains(&dot(**p, last))).fold((0.0f32, 0.0f32), |a, p| (a.0.min(dot(*p, wide)), a.1.max(dot(*p, wide))));
                    at[3] = on(at[2], last, reach);
                    Finger { at, way: [unit(sub(at[1], at[0])), unit(sub(at[2], at[1])), last], up, half: (0.5 * (hi - lo)).clamp(0.004, 0.012), thumb: k == 0, moon: [1.0, 0.65, 0.5, 0.35, 0.1][k] }
                })
                .collect()
        }))
    }

    /// `n`: out of the skin at `p`.
    pub fn at(&self, p: V, n: V, seed: u32) -> Touch {
        let mut t = Touch::default();
        let far = |f: &Finger| (0..3).map(|k| { let (a, d) = (f.at[k], sub(f.at[k + 1], f.at[k])); len(sub(p, on(a, d, (dot(sub(p, a), d) / dot(d, d)).clamp(0.0, 1.0)))) }).fold(f32::MAX, f32::min);
        let Some((f, d)) = self.0[usize::from(p[0] < 0.0)].iter().map(|f| (f, far(f))).min_by(|a, b| a.1.total_cmp(&b.1)) else { return t };
        if d > 0.017 {
            return t;
        }
        // the nail: straight at the sides, round at the root and at its free end
        let q = sub(p, f.at[2]);
        let (u, reach) = (dot(q, f.way[2]), dot(sub(f.at[3], f.at[2]), f.way[2]));
        let half = 0.80 * f.half;
        let long = half * if f.thumb { 1.02 } else { 1.14 };
        let (a, b) = (dot(q, cross(f.way[2], f.up)) / half, (u - (reach - 0.0008 - long)) / long);
        let e = if b < 0.0 { 3.2f32 } else { 2.7 };
        let s = 1.0 - (a.abs().powf(e) + b.abs().powf(e)).powf(1.0 / e);
        let back = smooth(0.0, 0.3, dot(n, f.up));
        t.nail = smooth(-0.03, 0.05, s) * back;
        t.end = smooth(0.80, 0.88, b + 0.10 * a * a) * t.nail;
        t.moon = f.moon * smooth(0.10, -0.06, b + 0.97 - 0.48 * (1.0 - (a / 0.75).powi(2)).max(0.0)) * t.nail;
        // it lies in a fold of the skin
        let shut = 1.0 - smooth(0.55, 0.80, b);
        t.h += back * (shut * (1.0e-4 * (-((s + 0.14) / 0.10).powi(2)).exp() - 1.7e-4 * (-(s / 0.055).powi(2)).exp()) + 1.6e-4 * t.end);
        // the joints: loose skin in lines on the back, a crease inside
        for k in 0..3 {
            let (wide, deep) = match (f.thumb, k) {
                (true, 0) => continue,
                (true, 1) => (0.0075, 4.0e-5),
                (false, 0) => (0.0085, 3.0e-5),
                (_, 2) if !f.thumb => (0.0036, 0.8e-4),
                _ => (0.0056, 1.2e-4),
            };
            let way = unit(add(f.way[k], f.way[k.max(1) - 1]));
            let u = dot(sub(p, f.at[k]), way);
            let out = dot(n, unit(across(f.up, way)));
            let g = (-(u / wide).powi(2)).exp() * smooth(0.15, 0.65, out);
            t.joint = t.joint.max(g);
            let wave = 0.5 + 0.5 * (TAU * (u * 640.0 + 0.45 * noise(p, 230.0, seed + k as u32))).cos();
            t.h -= deep * g * wave.powi(3);
            // where the finger leaves the palm it folds farther out than its joint
            let u = if k == 0 { u - 0.021 } else { u };
            t.h -= 1.7e-4 * (-(u / 0.0007).powi(2)).exp() * smooth(0.0, 0.5, -out);
        }
        t.joint *= 1.0 - t.nail;
        t
    }
}

//! What the years do to the shape of a face: bags under the eyes, the fold beside the nose, jowls, hollow temples, a nose
//! and ears that grow, a neck that shows its cords. Laid down in millimetres on the flat face ([`crate::zones::plane`]).
use crate::geo::*;
use crate::model::Model;
use crate::zones::{line, plane};
use rayon::prelude::*;

/// How far the years have come: nothing at 18, 1 at 58, 1.6 at 75.
pub fn years(age: f32) -> f32 {
    line(age, &[(18.0, 0.0), (25.0, 0.08), (40.0, 0.40), (58.0, 1.0), (75.0, 1.6), (90.0, 2.0)])
}

/// A soft hill: 1 in its middle.
fn hill(q: [f32; 2], x: f32, y: f32, rx: f32, ry: f32) -> f32 {
    (-((q[0] - x) / rx).powi(2) - ((q[1] - y) / ry).powi(2)).exp()
}

/// How far from a line through points, and whether outside of it (to larger x).
fn beside(q: [f32; 2], p: &[[f32; 2]]) -> f32 {
    let mut best = (f32::MAX, 0.0);
    for s in p.windows(2) {
        let (d, e) = ([s[1][0] - s[0][0], s[1][1] - s[0][1]], [q[0] - s[0][0], q[1] - s[0][1]]);
        let t = ((d[0] * e[0] + d[1] * e[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0.0, 1.0);
        let r = [e[0] - d[0] * t, e[1] - d[1] * t];
        let l = r[0].hypot(r[1]);
        if l < best.0 {
            best = (l, l * r[0].signum());
        }
    }
    best.1
}

/// Moves the points of a head as old as `age`. `lean`: 0 for a full face, 1 for a thin one.
pub fn sag(m: &Model, v: &mut [V], age: f32, lean: f32) {
    let k = years(age);
    if k < 0.02 {
        return;
    }
    let own = |v: V| [v[0], v[2], -v[1]];
    let n = normals(&m.rest, &m.tris());
    let skin = m.bits(&["skin"]);
    let inner = m.bits(&["mouth_sock", "eye_sockets"]);
    let ears = m.bits(&["ears"]);
    // the middle of each ear, on the mean person and on this one
    let ear: [(V, V); 2] = [1.0f32, -1.0].map(|s| {
        let i: Vec<usize> = (0..m.rest.len()).filter(|i| m.groups[*i] & ears != 0 && m.rest[*i][0] * s > 0.0).collect();
        let mid = |v: &[V]| mul(i.iter().fold([0.0; 3], |a, i| add(a, v[*i])), 1.0 / i.len().max(1) as f32);
        (mid(&m.rest), mid(v))
    });
    v.par_iter_mut().enumerate().filter(|(i, _)| m.groups[*i] & skin != 0 && m.groups[*i] & inner == 0 && m.rest[*i][2] > 1.38).for_each(|(i, p)| {
        let c = own(m.rest[i]);
        let [x, y] = plane(c);
        let q = [x.abs(), y];
        let front = smooth(0.0, 0.05, c[2]);
        // out of the skin, and down, in millimetres
        let (mut out, mut down) = (0.0f32, 0.0f32);
        out += 1.25 * hill(q, 31.0, 5.0, 13.0, 4.6) - 0.95 * hill(q, 27.0, -4.0, 14.0, 3.4);
        let d = beside(q, &[[20.0, -21.0], [27.0, -33.0], [33.0, -45.0], [35.0, -57.0]]);
        let along = smooth(-62.0, -48.0, y) * smooth(-14.0, -24.0, y);
        out += along * (-0.8 * (-(d / 2.6).powi(2)).exp() + 1.5 * (-((d - 7.0) / 5.5).powi(2)).exp());
        out += 2.0 * hill(q, 46.0, -80.0, 12.0, 11.0) - 1.2 * hill(q, 29.0, -90.0, 6.0, 9.0);
        out -= 2.4 * lean * hill(q, 53.0, -34.0, 14.0, 15.0) + 2.2 * hill(q, 62.0, 52.0, 12.0, 16.0);
        down += 1.4 * hill(q, 46.0, -78.0, 14.0, 14.0) + 1.5 * hill(q, 0.0, -17.0, 12.0, 9.0) + 1.3 * hill(q, 42.0, 44.0, 17.0, 9.0) + 1.0 * hill(q, 40.0, 28.0, 13.0, 4.0);
        down += 1.8 * hill(q, 0.0, -112.0, 24.0, 10.0);
        // two cords down the front of the neck
        out += 1.5 * (-((q[0] - 11.5) / 3.6).powi(2)).exp() * smooth(-182.0, -165.0, y) * smooth(-112.0, -124.0, y);
        let k = k * front * 1e-3;
        *p = on(on(*p, n[i], out * k), [0.0, 0.0, -1.0], down * k);
    });
    // ears grow a fifth of a millimetre a year
    v.par_iter_mut().enumerate().filter(|(i, _)| m.groups[*i] & ears != 0).for_each(|(i, p)| {
        let (rest, now) = ear[usize::from(m.rest[i][0] < 0.0)];
        // from where the ear is joined to the head outwards
        let far = smooth(0.0, 0.012, (m.rest[i][0].abs() - rest[0].abs()) + 0.006);
        *p = on(*p, sub(*p, now), 0.055 * (years(age) - 0.1).max(0.0) * far);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_side_of_a_line() {
        let p = [[20.0, 0.0], [20.0, -30.0]];
        assert!((beside([25.0, -10.0], &p) - 5.0).abs() < 1e-4);
        assert!((beside([17.0, -10.0], &p) + 3.0).abs() < 1e-4);
        assert!(years(18.0) == 0.0 && (years(58.0) - 1.0).abs() < 1e-6);
    }
}

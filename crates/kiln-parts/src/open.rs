//! How much of the sky each leaf of a crown still sees.
//!
//! The fast renderer lights a leaf deep in a crown with the whole sky, because it does not look for what stands in the way
//! further off than a hand. Here the crown is a cloud of leaves on a grid; the light that gets through it to a leaf is worked
//! out once, when the tree is made, and stays with the leaf in the whole part of its U: pictures repeat, so they do not mind, and
//! kiln-render makes from it how much sky light the fast renderer gives the leaf. The path tracer finds the way itself.
use crate::feather::P3;
use crate::plant::{add, dot, mul, sub};

/// Cells along the longest side of the crown, unless a twig is bigger than such a cell.
const CELLS: f64 = 28.0;
/// How much a leaf's area counts. Fitted with [`GROUND`] so that oak, birch, a hedge and a bush with few leaves are as light in
/// fast as in pt; more than 1, because the fast kernel lets a quarter of the sky through whatever stands in the way.
const GONE: f64 = 1.6;

/// Steps of openness; the last one still sees an eighth of the sky.
const STEPS: f64 = 8.0;
/// Added to U with the step, so that it is no bark that goes round a trunk many times. kiln-render's `open` knows it, too.
const FROM: f64 = 64.0;

/// What is added to the U of a leaf that sees `sky` (0 to 1).
pub(crate) fn mark(sky: f64) -> f32 {
    match ((1.0 - sky) * STEPS).round().clamp(0.0, STEPS - 1.0) {
        n if n > 0.0 => (FROM + n) as f32,
        _ => 0.0,
    }
}

/// One leaf, or one card with leaves on it: middle, upper side, area of the leaves (square metres).
pub(crate) struct Leaf {
    pub(crate) at: P3,
    pub(crate) up: P3,
    pub(crate) area: f64,
    /// Metres across, for a card or a twig.
    pub(crate) wide: f64,
}

struct Grid {
    from: P3,
    cell: f64,
    n: [usize; 3],
    /// Share of light taken away for each metre.
    thick: Vec<f64>,
}

impl Grid {
    fn new(leaves: &[Leaf]) -> Grid {
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for l in leaves {
            for k in 0..3 {
                lo[k] = lo[k].min(l.at[k]);
                hi[k] = hi[k].max(l.at[k]);
            }
        }
        let wide = sub(hi, lo);
        let twig = leaves.iter().map(|l| l.wide).sum::<f64>() / leaves.len() as f64;
        let cell = (wide.iter().fold(0.0f64, |a, x| a.max(*x)) / CELLS)
            .max(twig)
            .max(1e-3);
        let n = wide.map(|w| (w / cell) as usize + 1);
        let mut g = Grid {
            from: lo,
            cell,
            n,
            thick: vec![0.0; n[0] * n[1] * n[2]],
        };
        for l in leaves {
            let i = g.index(l.at).expect("a leaf is in the crown");
            g.thick[i] += g.takes(l);
        }
        g
    }

    /// Leaves at any angle show half their area.
    fn takes(&self, l: &Leaf) -> f64 {
        0.5 * GONE * l.area / self.cell.powi(3)
    }

    fn index(&self, p: P3) -> Option<usize> {
        let q = sub(p, self.from).map(|x| (x / self.cell).floor());
        let inside = (0..3).all(|k| q[k] >= 0.0 && q[k] < self.n[k] as f64);
        inside.then(|| (q[2] as usize * self.n[1] + q[1] as usize) * self.n[0] + q[0] as usize)
    }

    /// Light that comes to a leaf from far away along `d`. The leaves of its own twig do not count: they are so near that the
    /// renderer finds them itself.
    fn through(&self, l: &Leaf, d: P3) -> f64 {
        let step = self.cell * 0.8;
        let (own, less) = (self.index(l.at), self.takes(l));
        let mut sum = 0.0;
        let mut p = add(l.at, mul(d, step * 0.5));
        let from = if d[2] < 0.0 { GROUND } else { 1.0 };
        while let Some(i) = self.index(p) {
            sum += (self.thick[i] - if own == Some(i) { less } else { 0.0 }).max(0.0) * step;
            if sum > 6.0 {
                break;
            }
            p = add(p, mul(d, step));
        }
        from * (-sum).exp()
    }
}

/// The ground a plant stands on gives back this part of what the sky gives.
const GROUND: f64 = 0.12;

/// Directions all round, evenly spread.
fn round(n: usize) -> impl Iterator<Item = P3> {
    (0..n).map(move |i| {
        let z = 1.0 - (2.0 * i as f64 + 1.0) / n as f64;
        let (r, a) = ((1.0 - z * z).sqrt(), i as f64 * 2.399_963);
        [r * a.cos(), r * a.sin(), z]
    })
}

/// 0 (none) to 1 (all of it) for each leaf. A leaf takes light on both sides.
pub(crate) fn sky(leaves: &[Leaf]) -> Vec<f64> {
    if leaves.is_empty() {
        return vec![];
    }
    let g = Grid::new(leaves);
    let rays: Vec<P3> = round(32).collect();
    leaves
        .iter()
        .map(|l| {
            let one = |d: &P3| {
                let w = dot(*d, l.up).abs();
                (w * g.through(l, *d), w)
            };
            let (s, w) = rays
                .iter()
                .map(one)
                .fold((0.0, 1e-9), |a, x| (a.0 + x.0, a.1 + x.1));
            s / w
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In a ball of leaves the middle is dark and the rim is light; a leaf alone has the sky above it and the ground below.
    #[test]
    fn deep_leaves_see_less_sky() {
        let mut leaves: Vec<Leaf> = vec![];
        for (i, d) in round(6000).enumerate() {
            let r = 3.0 * ((i * 7919 % 6000) as f64 / 6000.0).cbrt();
            leaves.push(Leaf {
                at: mul(d, r),
                up: [0.0, 0.0, 1.0],
                area: 0.02,
                wide: 0.2,
            });
        }
        let s = sky(&leaves);
        let mean = |lo: f64, hi: f64| {
            let r = |l: &Leaf| dot(l.at, l.at).sqrt();
            let v: Vec<f64> = leaves
                .iter()
                .zip(&s)
                .filter(|(l, _)| (lo..hi).contains(&r(l)))
                .map(|x| *x.1)
                .collect();
            v.iter().sum::<f64>() / v.len() as f64
        };
        let (deep, rim) = (mean(0.0, 1.0), mean(2.8, 3.1));
        assert!(
            deep < 0.5 * rim && (0.25..0.6).contains(&rim),
            "{deep} {rim}"
        );
        let one = sky(&[Leaf {
            at: [1.0; 3],
            up: [0.0, 1.0, 0.0],
            area: 0.01,
            wide: 0.3,
        }]);
        // a twig does not stand in its own light
        let full = sky(&[Leaf {
            at: [1.0; 3],
            up: [0.0, 1.0, 0.0],
            area: 0.3,
            wide: 0.3,
        }]);
        assert_eq!(one, full);
        assert!((one[0] - (1.0 + GROUND) / 2.0).abs() < 0.03, "{one:?}");
        assert!(sky(&[]).is_empty());
        assert_eq!([1.0, 0.96, 0.5, 0.0].map(mark), [0.0, 0.0, 68.0, 71.0]);
    }
}

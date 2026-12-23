//! Numbers on a box of cubic cells, and the pressure solver.
use rayon::prelude::*;

/// Values at `n[0] x n[1] x n[2]` places, x fastest.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub n: [usize; 3],
    pub v: Vec<f32>,
}

impl Field {
    pub fn new(n: [usize; 3]) -> Self {
        Field { n, v: vec![0.0; n[0] * n[1] * n[2]] }
    }

    pub fn at(&self, i: usize, j: usize, k: usize) -> f32 {
        self.v[(k * self.n[1] + j) * self.n[0] + i]
    }

    /// The first of the eight places around `p` (in places), the steps to the others and the weights.
    fn around(&self, p: [f32; 3]) -> (usize, [usize; 3], [f32; 3]) {
        let mut at = [0; 3];
        let mut w = [0.0; 3];
        for a in 0..3 {
            let x = p[a].clamp(0.0, (self.n[a] - 1) as f32);
            at[a] = (x as usize).min(self.n[a].saturating_sub(2));
            w[a] = x - at[a] as f32;
        }
        let row = self.n[0];
        let step = [(row > 1) as usize, if self.n[1] > 1 { row } else { 0 }, if self.n[2] > 1 { row * self.n[1] } else { 0 }];
        ((at[2] * self.n[1] + at[1]) * row + at[0], step, w)
    }

    /// The value between the places, held at the rim.
    ///
    /// ```
    /// let f = kiln_fluid::grid::Field { n: [2, 2, 1], v: vec![0.0, 1.0, 2.0, 3.0] };
    /// assert_eq!(f.sample([0.5, 0.5, 0.0]), 1.5);
    /// assert_eq!(f.sample([9.0, 0.0, 0.0]), 1.0);
    /// ```
    pub fn sample(&self, p: [f32; 3]) -> f32 {
        self.sample_range(p).0
    }

    /// [`Field::sample`] with the least and the largest of the eight values used.
    pub fn sample_range(&self, p: [f32; 3]) -> (f32, f32, f32) {
        let (o, s, w) = self.around(p);
        let (mut lo, mut hi, mut sum) = (f32::MAX, f32::MIN, 0.0);
        for c in 0..8usize {
            let mut i = o;
            let mut f = 1.0;
            for a in 0..3 {
                if c >> a & 1 == 1 {
                    i += s[a];
                    f *= w[a];
                } else {
                    f *= 1.0 - w[a];
                }
            }
            let v = self.v[i];
            lo = lo.min(v);
            hi = hi.max(v);
            sum += f * v;
        }
        (sum, lo, hi)
    }

    /// Every value anew: `f(place, old value)`, layers in parallel.
    pub fn each(&mut self, f: impl Fn([usize; 3], f32) -> f32 + Sync) {
        let [nx, ny, _] = self.n;
        self.v.par_chunks_mut(nx * ny).enumerate().for_each(|(k, layer)| {
            for (j, row) in layer.chunks_mut(nx).enumerate() {
                for (i, v) in row.iter_mut().enumerate() {
                    *v = f([i, j, k], *v);
                }
            }
        });
    }
}

/// Solves `sum over neighbours (p_nb - p) = rhs`. Outside the box p is 0 half a cell away (gas flows out and in),
/// except under a closed floor, which nothing passes.
///
/// Multigrid: a few sweeps on this grid take out the small errors, the large ones are solved on a grid of half the size.
pub struct Pressure {
    floor: bool,
    levels: Vec<Level>,
}

struct Level {
    p: Field,
    rhs: Field,
    res: Field,
}

impl Pressure {
    pub fn new(n: [usize; 3], floor: bool) -> Self {
        let mut levels = vec![];
        let mut n = n;
        loop {
            levels.push(Level { p: Field::new(n), rhs: Field::new(n), res: Field::new(n) });
            if n.iter().any(|x| x % 2 != 0 || *x < 4) {
                break;
            }
            n = n.map(|x| x / 2);
        }
        Pressure { floor, levels }
    }

    /// The pressure for `rhs`, starting from the last one. Returns it with what is left of the error (largest value).
    pub fn solve(&mut self, rhs: Field, cycles: usize) -> (&Field, f32) {
        self.levels[0].rhs = rhs;
        for _ in 0..cycles {
            cycle(&mut self.levels, self.floor);
        }
        let l = &mut self.levels[0];
        residual(l, self.floor);
        let left = l.res.v.par_iter().map(|v| v.abs()).reduce(|| 0.0, f32::max);
        (&self.levels[0].p, left)
    }
}

fn cycle(levels: &mut [Level], floor: bool) {
    let Some((l, rest)) = levels.split_first_mut() else { return };
    if rest.is_empty() {
        (0..24).for_each(|_| sweep(l, floor));
        return;
    }
    (0..2).for_each(|_| sweep(l, floor));
    residual(l, floor);
    let c = &mut rest[0];
    let res = &l.res;
    // the mean of eight cells; cells twice as wide have four times the right side
    c.rhs.each(|[i, j, k], _| {
        let mut s = 0.0;
        for q in 0..8 {
            s += res.at(2 * i + (q & 1), 2 * j + (q >> 1 & 1), 2 * k + (q >> 2));
        }
        s * 0.5
    });
    c.p.v.fill(0.0);
    cycle(rest, floor);
    let up = &rest[0].p;
    let n = l.p.n;
    l.p.each(|x, v| {
        // at an open side the correction falls to 0 half a cell outside: a cell there gets half of it
        let open = |a: usize| (x[a] == 0 && !(a == 2 && floor)) as i32 + (x[a] + 1 == n[a]) as i32;
        v + up.sample(x.map(|i| i as f32 * 0.5 - 0.25)) * 0.5f32.powi(open(0) + open(1) + open(2))
    });
    (0..2).for_each(|_| sweep(l, floor));
}

/// What a cell's neighbours outside the box add to its own weight: 2 for an open side, 0 for the closed floor (6
/// neighbours count 1 each inside).
#[derive(Clone, Copy)]
struct Rim {
    floor: bool,
    n: [usize; 3],
}

impl Rim {
    fn weight(&self, i: usize, j: usize, k: usize) -> f32 {
        let mut w = 6.0;
        for (x, n) in [(i, self.n[0]), (j, self.n[1]), (k, self.n[2])] {
            w += (x == 0) as u32 as f32 + (x + 1 == n) as u32 as f32;
        }
        if self.floor && k == 0 { w - 2.0 } else { w }
    }
}

/// One sweep of Gauss-Seidel: all even layers at once, then all odd ones; in a layer, one after the other.
fn sweep(l: &mut Level, floor: bool) {
    let n = l.p.n;
    let [nx, ny, nz] = n;
    let rim = Rim { floor, n };
    let rhs = &l.rhs.v;
    let empty = vec![0.0f32; nx * ny];
    for parity in 0..2 {
        let (mut mine, mut other): (Vec<(usize, &mut [f32])>, Vec<_>) = l.p.v.chunks_mut(nx * ny).enumerate().partition(|(k, _)| k % 2 == parity);
        let other: Vec<&[f32]> = other.iter_mut().map(|(_, s)| &**s).collect();
        let layer = |k: usize| -> &[f32] { if k % 2 != parity && k < nz { other[k / 2] } else { &empty } };
        mine.par_iter_mut().for_each(|(k, p)| {
            let k = *k;
            let (below, above) = (if k == 0 { &empty[..] } else { layer(k - 1) }, layer(k + 1));
            for red in 0..2 {
                for j in 0..ny {
                    let mut i = (j + red) % 2;
                    while i < nx {
                        let c = j * nx + i;
                        let mut s = below[c] + above[c];
                        if i > 0 {
                            s += p[c - 1];
                        }
                        if i + 1 < nx {
                            s += p[c + 1];
                        }
                        if j > 0 {
                            s += p[c - nx];
                        }
                        if j + 1 < ny {
                            s += p[c + nx];
                        }
                        p[c] = (s - rhs[k * nx * ny + c]) / rim.weight(i, j, k);
                        i += 2;
                    }
                }
            }
        });
    }
}

fn residual(l: &mut Level, floor: bool) {
    let (p, rhs) = (&l.p, &l.rhs);
    let n = p.n;
    let rim = Rim { floor, n };
    let (nx, nxy) = (n[0], n[0] * n[1]);
    l.res.each(|[i, j, k], _| {
        let c = k * nxy + j * nx + i;
        let mut s = 0.0;
        for (x, n, d) in [(i, n[0], 1), (j, n[1], nx), (k, n[2], nxy)] {
            if x > 0 {
                s += p.v[c - d];
            }
            if x + 1 < n {
                s += p.v[c + d];
            }
        }
        rhs.v[c] - (s - rim.weight(i, j, k) * p.v[c])
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pressure_solver_solves() {
        for floor in [true, false] {
            let n = [32, 32, 48];
            let mut rhs = Field::new(n);
            // a source beside a sink, off the middle
            rhs.each(|[i, j, k], _| {
                let ball = |c: [f32; 3]| {
                    let d = (i as f32 - c[0]).powi(2) + (j as f32 - c[1]).powi(2) + (k as f32 - c[2]).powi(2);
                    (d < 16.0) as u32 as f32
                };
                ball([10.0, 12.0, 3.0]) - 0.5 * ball([20.0, 18.0, 30.0])
            });
            let mut s = Pressure::new(n, floor);
            let first = s.solve(rhs.clone(), 1).1;
            let left = s.solve(rhs, 5).1;
            assert!(first < 0.5 && left < 2e-3, "floor {floor}: {first} then {left}");
        }
    }
}

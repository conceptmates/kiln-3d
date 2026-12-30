//! The mesh of the sea as one camera sees it: rings around the eye, close together near it and wide apart far away, to
//! the horizon. The grid lies on the flat sea; [`Sea`] then moves every point to where its water is. Waves that are too
//! small for the grid at a place are not lost: their slopes come out as roughness.

use crate::noise::{plane, step};
use crate::ocean::{Ocean, Tile, Wind};
use crate::wake::{Hull, Trail};
use crate::wave::{Bend, Breaker, Moving, Shape};
use rayon::prelude::*;

type V3 = [f32; 3];

/// Distance of the last ring, metres.
const FAR: f32 = 30_000.0;

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn unit(a: V3) -> V3 {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l > 1e-20 {
        a.map(|v| v / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// A camera, as far as the mesh cares.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
    pub pos: V3,
    pub fwd: V3,
    /// Half of the picture's widest angle (its diagonal), radians.
    pub half: f32,
}

/// Size of the mesh: `cols` around the eye, `rows` rings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
}

impl Grid {
    /// `detail` 1 = about 0.8 million points; the number grows with its square.
    pub fn new(detail: f32) -> Grid {
        let d = detail.clamp(0.1, 3.0);
        Grid {
            cols: (760.0 * d) as usize,
            rows: (1060.0 * d) as usize & !1,
        }
    }
    pub fn points(&self) -> usize {
        self.cols * self.rows
    }
    /// The triangles (numbers into [`Grid::triangles`]) that touch a point without water, in order.
    ///
    /// ```
    /// use kiln_water::sheet::{Grid, Point};
    /// let g = Grid { cols: 5, rows: 4 };
    /// let mut pts = vec![Point::default(); g.points()];
    /// assert!(g.holes(&pts).is_empty());
    /// pts[7].gone = true;
    /// let t = g.triangles();
    /// let want: Vec<u32> = (0..t.len() as u32).filter(|&k| t[k as usize].contains(&7)).collect();
    /// assert_eq!(g.holes(&pts), want);
    /// ```
    pub fn holes(&self, pts: &[Point]) -> Vec<u32> {
        let (c, n) = (self.cols, self.cols * (self.rows - 1));
        let gone = |k: usize| pts.get(k).is_some_and(|p| p.gone);
        (0..n)
            .into_par_iter()
            .with_min_len(1 << 15)
            .flat_map_iter(|q| {
                let (j, i) = (q / c, q % c);
                let k = (i + 1) % c;
                let (a, b, d, e) = (gone(q), gone(j * c + k), gone(q + c), gone((j + 1) * c + k));
                let t = 2 * q as u32;
                [(a || d || e, t), (a || e || b, t + 1)]
                    .into_iter()
                    .filter_map(|(x, t)| x.then_some(t))
            })
            .collect()
    }

    /// Triangles, counter-clockwise from above.
    ///
    /// ```
    /// let g = kiln_water::sheet::Grid { cols: 8, rows: 4 };
    /// assert_eq!(g.triangles().len(), 8 * 3 * 2);
    /// ```
    pub fn triangles(&self) -> Vec<[u32; 3]> {
        let c = self.cols as u32;
        (0..self.rows as u32 - 1)
            .flat_map(|j| {
                (0..c).flat_map(move |i| {
                    let k = (i + 1) % c;
                    let (a, b, d, e) = (j * c + i, j * c + k, (j + 1) * c + i, (j + 1) * c + k);
                    [[a, d, e], [a, e, b]]
                })
            })
            .collect()
    }
}

/// One point of the mesh.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub pos: V3,
    pub normal: V3,
    /// Slope variance of the waves the mesh cannot show here.
    pub rough: f32,
    /// Share of the surface under foam.
    pub foam: f32,
    /// No water here: a hole in the lip.
    pub gone: bool,
    /// Where the water lies on the flat sea.
    pub rest: [f32; 2],
    /// Metres of the sea this point stands for.
    pub foot: f32,
}

/// The sea with its big waves.
pub struct Sea {
    pub ocean: Ocean,
    pub(crate) shape: Shape,
    pub breakers: Vec<Breaker>,
    /// Height of the calm surface.
    pub level: f32,
    /// What goes through it and leaves a wake.
    pub hulls: Vec<Hull>,
}

/// The sea at one time.
pub struct Now<'a> {
    tiles: Vec<Tile>,
    pub(crate) waves: Vec<Moving<'a>>,
    pub(crate) level: f32,
    /// Slope variance of ripples shorter than the finest band.
    ripple: f32,
    trails: Vec<Trail>,
}

impl Sea {
    pub fn new(wind: Wind, breakers: Vec<Breaker>, level: f32) -> Sea {
        Sea {
            ocean: Ocean::new(wind),
            shape: Shape::new(),
            breakers,
            level,
            hulls: vec![],
        }
    }

    pub fn at(&self, t: f64) -> Now<'_> {
        let mut now = Now {
            tiles: self.ocean.at(t),
            waves: self
                .breakers
                .iter()
                .map(|b| b.moving(&self.shape, t))
                .collect(),
            level: self.level,
            // Cox and Munk 1954: slopes grow with the wind; about a twelfth of them is in ripples under 1.4 cm
            ripple: 0.08 * (0.003 + 0.005 * self.ocean.wind.speed),
            trails: vec![],
        };
        now.trails = self
            .hulls
            .iter()
            .filter_map(|h| Trail::new(h, &now, t))
            .collect();
        now
    }
}

impl Now<'_> {
    fn bend(&self, x: f32, y: f32) -> Bend {
        let mut all = Bend::default();
        for w in &self.waves {
            let b = w.bend(x, y);
            if b.body > all.body {
                (all.phase, all.u, all.pair, all.twin) = (b.phase, b.u, b.pair, b.twin);
            }
            all.ribs += b.ribs;
            all.gone |= b.gone;
            all.foam = all.foam.max(b.foam);
            all.body = all.body.max(b.body);
            all.off = std::array::from_fn(|i| all.off[i] + b.off[i]);
        }
        all
    }

    /// Where the waves put that water, no more.
    fn lift(&self, x: f32, y: f32) -> V3 {
        self.waves.iter().fold([0.0; 3], |all, w| {
            let off = w.lift(x, y).off;
            std::array::from_fn(|i| all[i] + off[i])
        })
    }

    /// Ripples at a place: displacement, and by `keep` of each band the hidden slopes and the stretch of the surface.
    fn ripples(&self, x: f32, y: f32, foot: f32, keep: [f32; 4]) -> ([f32; 3], f32, f32) {
        let (mut d, mut lost, mut j) = ([0.0f32; 3], self.ripple, [0.0f32; 3]);
        for (t, k) in self.tiles.iter().zip(keep) {
            let (s, l) = t.sample(x, y, foot);
            for c in 0..3 {
                d[c] += k * s[c];
                j[c] += k * s[5 + c];
            }
            lost += k * k * l;
        }
        (d, lost, (1.0 + j[0]) * (1.0 + j[1]) - j[2] * j[2])
    }

    /// The water that lies at `x, y` on the flat sea, averaged over `foot` metres. Its normal is left out.
    pub fn point(&self, x: f32, y: f32, foot: f32) -> Point {
        let b = self.bend(x, y);
        // the sea's long waves give way to the big one; ripples stay, and the wind roughens the steep water
        let keep = [
            1.0 - 0.9 * b.body,
            1.0 - 0.55 * b.body,
            1.0 - 0.05 * b.body,
            1.0 + 0.5 * b.body,
        ];
        let (d, lost, fold) = self.ripples(x, y, foot, keep);
        let mut pos = [x + b.off[0], y + b.off[1], self.level + b.off[2]];
        let mut out = [0.0, 0.0, 1.0];
        if b.off == [0.0; 3] {
            pos = [pos[0] + d[0], pos[1] + d[1], pos[2] + d[2]];
        } else {
            // the small waves ride on the bent surface: up is its normal
            let e = 0.08;
            let (bx, by) = (self.lift(x + e, y), self.lift(x, y + e));
            let tx = unit([e + bx[0] - b.off[0], bx[1] - b.off[1], bx[2] - b.off[2]]);
            let ty = unit([by[0] - b.off[0], e + by[1] - b.off[1], by[2] - b.off[2]]);
            let n = unit(cross(tx, ty));
            out = n;
            let mut up = d[2];
            if b.pair > 0.0 {
                // the two sides of the thin lip move as one
                let t = self.ripples(x + b.twin[0], y + b.twin[1], foot, keep).0;
                up = d[2] + b.pair * 0.5 * (-t[2] - d[2]);
            }
            let flat = 1.0 - b.pair;
            for c in 0..3 {
                pos[c] += flat * (tx[c] * d[0] + ty[c] * d[1]) + n[c] * (up + b.ribs);
            }
        }
        // small crests that break on the open sea
        let cap = step(0.30, -0.10, fold) * (1.0 - b.body);
        let foam = b
            .foam
            .max(cap * (0.6 + 0.4 * plane(x / 0.21, y / 0.21, 77)));
        let mut wake = 0.0f32;
        for t in &self.trails {
            let (f, h) = t.at(pos, [x, y]);
            wake = wake.max(f * (1.0 - b.pair));
            pos = std::array::from_fn(|c| pos[c] + (1.0 - b.pair) * h * out[c]);
        }
        Point {
            pos,
            normal: [0.0; 3],
            rough: lost,
            foam: step(0.10, 0.72, foam.max(wake)),
            gone: b.gone,
            rest: [x, y],
            foot,
        }
    }

    /// Where the water of `pts` (made at another time) is now.
    ///
    /// ```
    /// use kiln_water::sheet::{Eye, Grid, Sea};
    /// let sea = Sea::new(Default::default(), vec![], 0.0);
    /// let eye = Eye { pos: [0.0, 0.0, 3.0], fwd: [1.0, 0.0, 0.0], half: 0.6 };
    /// let pts = sea.at(0.0).mesh(Grid { cols: 20, rows: 20 }, eye);
    /// assert!(sea.at(0.0).places(&pts).iter().zip(&pts).all(|(p, q)| *p == q.pos));
    /// assert!(sea.at(0.1).places(&pts).iter().zip(&pts).any(|(p, q)| *p != q.pos));
    /// ```
    pub fn places(&self, pts: &[Point]) -> Vec<V3> {
        pts.par_iter()
            .with_min_len(4096)
            .map(|p| self.point(p.rest[0], p.rest[1], p.foot).pos)
            .collect()
    }

    /// The place on the flat sea whose water is nearest to `eye`.
    fn under(&self, eye: V3) -> [f32; 2] {
        let far = |x: f32, y: f32| {
            let b = self.lift(x, y);
            let d = sub([x + b[0], y + b[1], self.level + b[2]], eye);
            d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
        };
        let mut best = [eye[0], eye[1]];
        let mut least = far(best[0], best[1]);
        let (from, mut step) = (best, 0.25);
        for i in -80..=80 {
            for j in -80..=80 {
                let p = [from[0] + step * i as f32, from[1] + step * j as f32];
                let d = far(p[0], p[1]);
                if d < least {
                    (best, least) = (p, d);
                }
            }
        }
        for _ in 0..6 {
            step *= 0.5;
            let c = best;
            for (i, j) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                let p = [c[0] + step * i, c[1] + step * j];
                let d = far(p[0], p[1]);
                if d < least {
                    (best, least) = (p, d);
                }
            }
        }
        best
    }

    /// Every point of the mesh, ring by ring, as `eye` needs it.
    pub fn mesh(&self, grid: Grid, eye: Eye) -> Vec<Point> {
        let Grid { cols, rows } = grid;
        let c = self.under(eye.pos);
        let up = (eye.pos[2] - self.level).abs().max(0.5);
        let rings = rings(rows, 0.6 + 0.25 * up, (14.0 * up).max(70.0));
        let turns = turns(cols, eye);
        let dirs: Vec<[f32; 2]> = turns.iter().map(|a| [a.cos(), a.sin()]).collect();
        let mut pts: Vec<Point> = (0..rows * cols)
            .into_par_iter()
            .with_min_len(4096)
            .map(|k| {
                let (j, i) = (k / cols, k % cols);
                let r = rings[j];
                let dr = rings[(j + 1).min(rows - 1)] - rings[(j + 1).min(rows - 1) - 1];
                let next = if i + 1 < cols {
                    turns[i + 1]
                } else {
                    turns[0] + std::f32::consts::TAU
                };
                let da = r * (next - turns[i]);
                self.point(
                    c[0] + r * dirs[i][0],
                    c[1] + r * dirs[i][1],
                    dr.max(da.min(4.0 * dr)),
                )
            })
            .collect();
        let normals: Vec<V3> = (0..rows * cols)
            .into_par_iter()
            .with_min_len(4096)
            .map(|k| {
                let (j, i) = (k / cols, k % cols);
                let at = |j: usize, i: usize| pts[j * cols + i].pos;
                if j == 0 {
                    let ring = |i: usize| at(1, i);
                    return unit(cross(
                        sub(ring(cols / 3), ring(0)),
                        sub(ring(2 * cols / 3), ring(0)),
                    ));
                }
                let out = sub(at((j + 1).min(rows - 1), i), at(j - 1, i));
                let round = sub(at(j, (i + 1) % cols), at(j, (i + cols - 1) % cols));
                unit(cross(out, round))
            })
            .collect();
        for (p, n) in pts.iter_mut().zip(normals) {
            p.normal = n;
        }
        pts
    }
}

/// Radii of the rings: even up to `near` (the eye is farther away than that, so they may be wide), then in proportion to the distance up to `mid`, then ever wider, as the flat
/// sea is seen ever flatter.
fn rings(n: usize, near: f32, mid: f32) -> Vec<f32> {
    let mid = mid.max(near * 1.01);
    let wide = 8.0;
    let (a, b, c) = (0.5, (mid / near).ln(), 1.0 - 1.0 / wide);
    let total = a + b + c + (FAR / (wide * mid)).ln().max(0.0) / wide;
    (0..n)
        .map(|j| {
            let s = total * j as f32 / (n - 1) as f32;
            if s < a {
                near * s / a
            } else if s < a + b {
                near * (s - a).exp()
            } else if s < a + b + c {
                mid / (1.0 - (s - a - b))
            } else {
                wide * mid * (wide * (s - a - b - c)).exp()
            }
        })
        .collect()
}

/// Angles of the columns: most of them in the picture, a few for what only reflections and shadows see.
fn turns(n: usize, eye: Eye) -> Vec<f32> {
    let tau = std::f32::consts::TAU;
    let mid = eye.fwd[1].atan2(eye.fwd[0]);
    // looking down the picture spans more of the compass
    let flat = eye.fwd[0].hypot(eye.fwd[1]);
    let s = eye.half.sin() / flat.max(1e-3);
    let half = if s < 0.95 {
        (1.2 * s.asin() + 0.06).min(0.5 * tau)
    } else {
        0.5 * tau
    };
    if half > 0.45 * tau {
        return (0..n)
            .map(|i| mid + tau * (i as f32 / n as f32 - 0.5))
            .collect();
    }
    let rest = n / 8;
    let fine = n - rest;
    let fine_step = 2.0 * half / fine as f32;
    let gap = tau - 2.0 * half;
    // the others: closer together next to the picture
    let mut out: Vec<f32> = (0..fine)
        .map(|i| mid - half + i as f32 * fine_step)
        .collect();
    out.extend((0..rest).map(|i| {
        let x = i as f32 / rest as f32;
        let ease = x * x * (3.0 - 2.0 * x);
        mid + half + gap * (0.15 * x + 0.85 * ease)
    }));
    out
}

/// Height of waves as an agent would say it: trough to crest of the higher third.
///
/// ```
/// let h = kiln_water::sheet::wave_height(&Default::default());
/// assert!((1.0..3.0).contains(&h), "{h}");
/// ```
pub fn wave_height(w: &Wind) -> f32 {
    w.height()
}

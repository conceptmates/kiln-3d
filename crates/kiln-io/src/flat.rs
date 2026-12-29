//! What is far away as a few flat pictures of it, for a game file ([`crate::game`], the word `card`).
//!
//! A thing with corners gets a picture on each of its sides and on top, like a house or a table; a side whose upper part leans
//! or stands further back, like a roof or the back of a chair, in two pieces. Any other one gets two upright planes that
//! cross where it stands, like a tree, with a picture for each side, and one that lies when it is low and wide, like a fern.
//! All pictures of a file lie on one sheet: colour with holes, and normals, so that a lamp of the game lights the picture like
//! the thing.
use crate::bake::{dot, full, Eval, Face, Own, Pics, Seen, Sheet, Sizes, Texel, Want, Whose, Uv, V3};
use crate::game::{Mats, Part};
use crate::glb::Assets;
use crate::paint::{cover, weights, Img, GUTTER};
use kiln_ir::*;
use rayon::prelude::*;
use std::array::from_fn;
use std::collections::HashMap;

/// Texels along the longest side of a thing that is a box, and of any other one.
const WALL: f64 = 128.0;
const CROSS: f64 = 96.0;
/// Seen from above a thing with corners fills this share of its rectangle, and this share of its sides goes from wall to wall.
const FULL: f64 = 0.8;
const MEET: f64 = 0.6;
/// Any other thing gets a picture that lies, too, when it is wider than so many times its height.
const FLAT: f32 = 3.0;
/// Looks along each side of a texel, so that twigs thinner than one count for as much as they cover.
const FINE: usize = 4;
/// Places along the longest side at which the outline is looked at.
const ROUGH: f32 = 128.0;
/// So many things have their pictures in memory at once.
const ONCE: usize = 8;
/// Things with fewer triangles are light as they are.
pub(crate) const FEW: usize = 24;
const NONE: u32 = u32::MAX;

/// What is right, what is up and where one stands who looks at a thing.
type Frame = [V3; 3];

/// From +x, -x, +y, -y and from above.
const SIDES: [Frame; 5] = [
    [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
    [[0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]],
    [[-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]],
    [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]],
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
];
const TOP: usize = 4;

/// A thing with its finished materials.
pub(crate) struct Body<'a> {
    parts: &'a [Part],
    /// Every triangle with the number of its part.
    tris: Vec<(u32, [u32; 3])>,
    lo: V3,
    hi: V3,
    /// Contact shade is painted on its materials.
    shade: bool,
}

/// The nearest triangle at every place of a grid, and how near it is.
struct View {
    grid: [usize; 2],
    tri: Vec<u32>,
    z: Vec<f32>,
}

/// A piece of a picture: from which height on up to which, as shares, and how near its lower and its upper edge are.
#[derive(Clone, Copy, Debug)]
struct Piece {
    from: f32,
    to: f32,
    low: f32,
    high: f32,
}

/// The flat pictures of a thing.
pub(crate) struct Card {
    pub d: PrimData,
    /// Number in [`Mats::list`].
    pub mat: usize,
    /// Metres of the thing on a texel.
    pub texel: f64,
}

/// One picture: what is seen from a side.
struct Shot {
    side: usize,
    on: Vec<Piece>,
    size: [usize; 2],
    /// The normals are in the axes of the side, the fourth number of the colour is the share that is covered.
    px: Vec<Seen>,
}

/// All pictures of a thing, and what they share.
struct Drawn {
    shots: Vec<Shot>,
    long: f64,
    rough: f32,
    metal: f32,
    /// How much light goes through it, like through leaves.
    through: f32,
    unlit: bool,
}

/// A picture that stands upright.
fn whole(z: f32) -> Vec<Piece> {
    vec![Piece { from: 0.0, to: 1.0, low: z, high: z }]
}

/// Where a picture of a side stands: upright where most of it is, or its upper part in a piece of its own, where that is much closer.
fn pieces(v: &View, long: f32) -> Vec<Piece> {
    // rows from below: where the middle of each is, and how much there is of it
    let rows: Vec<(f32, f32)> = (v.z.chunks(v.grid[0]).rev().map(|r| {
        let mut z: Vec<f32> = r.iter().copied().filter(|z| *z > f32::MIN).collect();
        z.sort_by(f32::total_cmp);
        (z.get(z.len() / 2).copied().unwrap_or(0.0), z.len() as f32)
    }))
    .collect();
    let n = rows.len();
    let all: f32 = rows.iter().map(|r| r.1).sum();
    let upright = |r: &[(f32, f32)]| {
        let mut by = r.to_vec();
        by.sort_by(|a, b| a.0.total_cmp(&b.0));
        let half = by.iter().map(|r| r.1).sum::<f32>() * 0.5;
        let mut sum = 0.0;
        let z = by.iter().find(|r| { sum += r.1; sum >= half }).map_or(0.0, |r| r.0);
        (z, r.iter().map(|r| (r.0 - z).abs() * r.1).sum::<f32>())
    };
    // a line through the rows from `k` on: its ends, and how far off they are
    let line = |k: usize| {
        let r = || rows[k..].iter().enumerate().map(|(i, r)| (i as f32 + 0.5, r.0, r.1));
        let w = r().map(|r| r.2).sum::<f32>().max(1e-6);
        let (x, z) = r().fold((0.0, 0.0), |s, r| (s.0 + r.0 * r.2 / w, s.1 + r.1 * r.2 / w));
        let (up, of) = r().fold((0.0, 0.0), |s, r| (s.0 + (r.0 - x) * (r.1 - z) * r.2, s.1 + (r.0 - x).powi(2) * r.2));
        let by = if of > 0.0 { up / of } else { 0.0 };
        let at = |i: f32| z + (i - x) * by;
        (at(0.0), at((n - k) as f32), r().map(|r| (r.1 - at(r.0)).abs() * r.2).sum::<f32>())
    };
    let (z, off) = upright(&rows);
    let two = (4..n.saturating_sub(4)).map(|k| (k, upright(&rows[..k]), line(k))).min_by(|a, b| (a.1.1 + a.2.2).total_cmp(&(b.1.1 + b.2.2)));
    match two {
        Some((k, low, up)) if low.1 + up.2 < 0.5 * off && off > 0.01 * long * all => {
            let k = k as f32 / n as f32;
            // no slit where a roof begins at its wall
            let up = (if (up.0 - low.0).abs() < 0.05 * long { low.0 } else { up.0 }, up.1);
            vec![Piece { from: 0.0, to: k, low: low.0, high: low.0 }, Piece { from: k, to: 1.0, low: up.0, high: up.1 }]
        }
        _ => whole(z),
    }
}

/// Where light comes from: straight above, and round it at two heights.
fn sky() -> Vec<Frame> {
    let ring = |n: usize, up: f32| {
        (0..n).map(move |i| {
            let (s, c) = ((i as f32 + up) / n as f32 * std::f32::consts::TAU).sin_cos();
            let (z, w) = up.sin_cos();
            [[-s, c, 0.0], [-c * z, -s * z, w], [c * w, s * w, z]]
        })
    };
    ring(7, 0.35).chain(ring(5, 0.95)).chain([SIDES[TOP]]).collect()
}

/// Does the triangle face the one who looks? Its corners as they lie on the picture, v down.
fn front(u: &[Uv; 3]) -> bool {
    (u[1][0] - u[0][0]) * (u[2][1] - u[0][1]) < (u[2][0] - u[0][0]) * (u[1][1] - u[0][1])
}

impl<'a> Body<'a> {
    pub fn new(parts: &'a [Part], lo: [f64; 3], hi: [f64; 3], shade: bool) -> Body<'a> {
        let of = |(i, p): (usize, &'a Part)| p.d.indices.as_chunks::<3>().0.iter().map(move |t| (i as u32, *t));
        Body { parts, tris: parts.iter().enumerate().flat_map(of).collect(), lo: lo.map(|x| x as f32), hi: hi.map(|x| x as f32), shade }
    }

    /// Its size along one axis of a side, and where that begins.
    fn span(&self, a: V3) -> [f32; 2] {
        let half: f32 = (0..3).map(|k| a[k].abs() * (self.hi[k] - self.lo[k]) * 0.5).sum();
        [(2.0 * half).max(1e-6), dot(a, from_fn(|k| (self.lo[k] + self.hi[k]) * 0.5)) - half]
    }

    /// Texels of a side, `long` along the longest one of the thing.
    fn size(&self, side: &Frame, long: f64, least: usize) -> [usize; 2] {
        from_fn(|k| ((f64::from(self.span(side[k])[0]) / self.long() * long).round() as usize).max(least))
    }

    fn long(&self) -> f64 {
        (0..3).map(|k| f64::from(self.hi[k] - self.lo[k])).fold(1e-6, f64::max)
    }

    /// Where a triangle lies on a grid that a side is cut into, as shares of the longer side of the grid.
    fn on(&self, t: usize, side: &Frame, grid: [usize; 2]) -> [Uv; 3] {
        let (p, tri) = self.tris[t];
        let [w, h] = [0, 1].map(|k| self.span(side[k]));
        let by = 1.0 / grid[0].max(grid[1]) as f32;
        tri.map(|i| {
            let q = self.parts[p as usize].d.positions[i as usize];
            let (x, y) = ((dot(q, side[0]) - w[1]) / w[0], 1.0 - (dot(q, side[1]) - h[1]) / h[0]);
            [x * grid[0] as f32 * by, y * grid[1] as f32 * by]
        })
    }

    /// What is seen from a side; with `all` also what is only seen from behind.
    fn view(&self, side: &Frame, grid: [usize; 2], evals: &[&Eval], all: bool) -> View {
        let (long, [w, h]) = (grid[0].max(grid[1]), grid);
        let mut out = View { grid, tri: vec![NONE; w * h], z: vec![f32::MIN; w * h] };
        for (t, (part, tri)) in self.tris.iter().enumerate() {
            let (e, d) = (evals[*part as usize], &self.parts[*part as usize].d);
            let on = self.on(t, side, grid);
            if e.m.cull && !all && !front(&on) {
                continue;
            }
            let z = tri.map(|i| dot(d.positions[i as usize], side[2]));
            cover(&on, long, |x, y| {
                if x >= w || y >= h {
                    return;
                }
                let k = weights(&on, [x, y].map(|q| (q as f32 + 0.5) / long as f32));
                let (i, z) = (y * w + x, dot(z, k));
                if z > out.z[i] && e.there(d, tri, k) {
                    (out.z[i], out.tri[i]) = (z, t as u32);
                }
            });
        }
        out
    }

    /// Which pictures say what it looks like, and how many texels its longest side gets: the sides with the places of their pieces.
    fn plan(&self, evals: &[&Eval]) -> (f64, Vec<(usize, Vec<Piece>)>) {
        let views: Vec<View> = SIDES.par_iter().map(|side| self.view(side, self.size(side, f64::from(ROUGH), 16), evals, true)).collect();
        // each picture stands where most of its side is: walls meet at their corners, whatever a roof does
        let mut on: Vec<Vec<Piece>> = views.iter().map(|v| pieces(v, self.long() as f32)).collect();
        let at: Vec<f32> = on.iter().map(|p| p[0].low).collect();
        // how much of a side lies in rows that go from the wall on its left to the one on its right
        let meet = |s: usize, left: usize, right: usize| {
            let (v, [size, from]) = (&views[s], self.span(SIDES[s][0]));
            let w = v.grid[0];
            let x = |p: f32| (p - from) / size * w as f32;
            let (l, r) = (x(-at[left]) + 3.0, x(at[right]) - 3.0);
            let (mut on, mut all) = (0, 0);
            for row in v.tri.chunks(w) {
                let n = row.iter().filter(|t| **t != NONE).count();
                let ends = (row.iter().position(|t| *t != NONE), row.iter().rposition(|t| *t != NONE));
                all += n;
                on += if matches!(ends, (Some(a), Some(b)) if a as f32 <= l && b as f32 >= r) { n } else { 0 };
            }
            on as f64 / all.max(1) as f64
        };
        let above = &views[TOP].tri;
        let full = above.iter().filter(|t| **t != NONE).count() as f64 / above.len() as f64;
        if full >= FULL && meet(0, 3, 2).min(meet(3, 1, 0)) >= MEET {
            on[TOP] = whole(at[TOP]);
            // where two slopes meet in a ridge there is no more to see from above
            let ridge = |s: usize| {
                let [a, b] = [on[s].last(), on[s + 1].last()].map(|p| p.map_or(0.0, |p| p.high));
                on[s].len() + on[s + 1].len() == 4 && a + b < 0.1 * self.span(SIDES[s][2])[0]
            };
            if ridge(0) || ridge(2) {
                on.pop();
            }
            return (WALL, on.into_iter().enumerate().collect());
        }
        // the planes cross where it stands: there both of them show the trunk
        let foot = |k: usize| {
            let ([w, h], v) = (&views[k].grid, &views[k].tri);
            let low = (0..w * h).filter(|i| v[*i] != NONE && i / w >= h - h.div_ceil(10)).map(|i| i % w);
            let (sum, n) = low.fold((0, 0), |a, x| (a.0 + x, a.1 + 1));
            let [size, from] = self.span(SIDES[k][0]);
            from + size * if n > 0 { (sum as f32 / n as f32 + 0.5) / *w as f32 } else { 0.5 }
        };
        let (x, y) = (foot(3), foot(0));
        let mut out = vec![(0, x), (1, -x), (2, y), (3, -y)];
        let size: V3 = from_fn(|k| self.hi[k] - self.lo[k]);
        if size[0].max(size[1]) > FLAT * size[2] {
            // one that lies, at the uppermost of its widest places
            let wide = |z: usize| -> f32 {
                let one = |v: &View| {
                    let ([w, h], v) = (&v.grid, &v.tri);
                    let y = (h * z / 32).min(h - 1);
                    v[y * w..(y + 1) * w].iter().filter(|t| **t != NONE).count() as f32 / *w as f32
                };
                one(&views[0]) * size[1] + one(&views[3]) * size[0]
            };
            let most = (0..32).map(wide).fold(0.0, f32::max);
            let z = (0..32).find(|z| wide(*z) >= most * 0.95).unwrap_or(0);
            out.push((TOP, self.hi[2] - size[2] * z as f32 / 32.0));
        }
        (CROSS, out.into_iter().map(|(s, z)| (s, whole(z))).collect())
    }

    /// How much of the light from all over the sky reaches a place that looks this way; the rest its own leaves or eaves keep.
    fn open(&self, sky: &[(Frame, View)], p: V3, n: V3) -> f32 {
        let step = self.long() as f32 / ROUGH;
        let p: V3 = from_fn(|k| p[k] + n[k] * 1.5 * step);
        let (mut on, mut all) = (0.0, 0.0);
        for (f, v) in sky {
            let k = dot(n, f[2]);
            if k <= 0.0 {
                continue;
            }
            all += k;
            let [x, y] = [0, 1].map(|k| {
                let [size, from] = self.span(f[k]);
                (dot(p, f[k]) - from) / size
            });
            let [i, j] = [(x, 0), (1.0 - y, 1)].map(|(x, k)| (x * v.grid[k] as f32).floor());
            let inside = i >= 0.0 && j >= 0.0 && i < v.grid[0] as f32 && j < v.grid[1] as f32;
            if !inside || v.z[j as usize * v.grid[0] + i as usize] <= dot(p, f[2]) + 0.5 * step {
                on += k;
            }
        }
        if all > 0.0 { on / all } else { 1.0 }
    }

    /// What is seen from a side.
    fn shot(&self, side: &Frame, size: [usize; 2], evals: &[&Eval], own: &Own, sky: &[(Frame, View)], through: f32) -> Vec<Seen> {
        let grid = size.map(|x| x * FINE);
        let near = self.view(side, grid, evals, false).tri;
        let long = grid[0].max(grid[1]) as f32;
        let face = |t: u32| Face::new(&self.parts[self.tris[t as usize].0 as usize].d, self.tris[t as usize].1, own);
        let at = |i: usize, more: f32| {
            let on = self.on(near[i] as usize, side, grid);
            weights(&on, [((i % grid[0]) as f32 + 0.5 + more) / long, ((i / grid[0]) as f32 + 0.5) / long])
        };
        // how closely each material looks at its pictures here
        let mut of: Vec<Vec<usize>> = vec![vec![]; evals.len()];
        for (i, t) in near.iter().enumerate().filter(|x| *x.1 != NONE) {
            of[self.tris[*t as usize].0 as usize].push(i);
        }
        let sizes: Vec<Sizes> = evals.iter().zip(&of).map(|(e, of)| {
            let some: Vec<usize> = of.iter().step_by(of.len().div_ceil(48).max(1)).copied().collect();
            let faces: Vec<Face> = some.iter().map(|i| face(near[*i])).collect();
            e.sizes(&some.iter().zip(&faces).map(|(i, f)| [f.spot(at(*i, 0.0)), f.spot(at(*i, 1.0))]).collect::<Vec<_>>())
        })
        .collect();
        let look = |i: usize| -> Option<Seen> {
            let t = near[i];
            let part = self.tris.get(t as usize)?.0 as usize;
            let w = at(i, 0.0);
            let mut s = evals[part].at(&face(t).spot(w), &sizes[part]);
            // seen from behind it is lit from there, as in every engine
            let way = if front(&self.on(t as usize, side, grid)) { 1.0 } else { -1.0 };
            let painted = if self.shade { s.ao } else { 1.0 };
            s.ao = 1.0;
            if !evals[part].m.unlit {
                let (d, tri) = (&self.parts[part].d, self.tris[t as usize].1);
                let p = from_fn(|k| (0..3).map(|c| d.positions[tri[c] as usize][k] * w[c]).sum());
                let open = self.open(sky, p, s.n.map(|x| x * way));
                // what is in the way throws a quarter back, and a leaf lets half of what it passes on through
                let open = open + (1.0 - open) * (through * 0.5).max(0.25);
                s.base[..3].iter_mut().for_each(|c| *c *= open);
                // painted shade has that in it already: only what is darker still comes on top
                s.ao = (painted / open).min(1.0);
            }
            s.n = side.map(|a| dot(a, s.n) * way);
            s.n[2] = s.n[2].max(0.02);
            Some(s)
        };
        let texel = |k: usize| {
            let (x, y) = (k % size[0] * FINE, k / size[0] * FINE);
            let all: Vec<Seen> = (0..FINE * FINE).filter_map(|q| look((y + q / FINE) * grid[0] + x + q % FINE)).collect();
            let mut s = Seen::mean(&all);
            s.base[3] = all.len() as f32 / (FINE * FINE) as f32;
            s
        };
        (0..size[0] * size[1]).into_par_iter().map(texel).collect()
    }

    fn draw(&self, evals: &[&Eval], own: &Own, most: f64) -> Drawn {
        let (long, planes) = self.plan(evals);
        let long = long.min(most);
        let areas: Vec<f32> = self.parts.iter().map(|p| p.d.indices.as_chunks::<3>().0.iter().map(|t| crate::bake::area(&p.d, t)).sum()).collect();
        let through = evals.iter().zip(&areas).map(|(e, a)| e.m.translucency * a).sum::<f32>() / areas.iter().sum::<f32>().max(1e-12);
        let sky: Vec<(Frame, View)> = sky().into_par_iter().map(|f| (f, self.view(&f, self.size(&f, f64::from(ROUGH), 16), evals, true))).collect();
        let shots: Vec<Shot> = planes.into_par_iter().map(|(side, on)| {
            let size = self.size(&SIDES[side], long, 1);
            Shot { side, on, size, px: self.shot(&SIDES[side], size, evals, own, &sky, through) }
        })
        .collect();
        let all: f32 = shots.iter().flat_map(|s| &s.px).map(|s| s.base[3]).sum();
        let mean = |f: fn(&Seen) -> f32| shots.iter().flat_map(|s| &s.px).map(|s| f(s) * s.base[3]).sum::<f32>() / all.max(1e-6);
        Drawn { long, rough: mean(|s| s.rough), metal: mean(|s| s.metal), through, unlit: evals.iter().all(|e| e.m.unlit), shots }
    }
}

/// A picture with fewer texels: each is the mean of those under it, as much as they cover.
fn less(px: &[Seen], [w, h]: [usize; 2], to: [usize; 2]) -> Vec<Seen> {
    let under = |k: usize, of: usize, to: usize| {
        let (a, b) = ((k * of) as f32 / to as f32, ((k + 1) * of) as f32 / to as f32);
        (a as usize..(b.ceil() as usize).min(of)).map(move |x| (x, b.min(x as f32 + 1.0) - a.max(x as f32)))
    };
    let one = |i: usize| {
        let of: Vec<(&Seen, f32)> = under(i / to[0], h, to[1]).flat_map(|(y, a)| under(i % to[0], w, to[0]).map(move |(x, b)| (&px[y * w + x], a * b))).collect();
        let (all, on) = of.iter().fold((0.0, 0.0), |s, (p, k)| (s.0 + k, s.1 + k * p.base[3]));
        let mut s = Seen::blend(of.iter().map(|(p, k)| (*p, k * p.base[3] / f32::max(on, 1e-9))));
        s.base[3] = on / all;
        s
    };
    (0..to[0] * to[1]).into_par_iter().map(one).collect()
}

/// Rectangles in rows on a square, the highest first; `None`: they do not fit.
fn lay(sizes: &[[usize; 2]], n: usize) -> Option<Vec<[usize; 2]>> {
    let mut by: Vec<usize> = (0..sizes.len()).collect();
    by.sort_by_key(|i| std::cmp::Reverse(sizes[*i][1]));
    let mut out = vec![[0; 2]; sizes.len()];
    let (mut x, mut y, mut high) = (0, 0, 0);
    for i in by {
        let [w, h] = sizes[i];
        if x + w > n {
            (x, y, high) = (0, y + high, 0);
        }
        if w > n || y + h > n {
            return None;
        }
        out[i] = [x, y];
        (x, high) = (x + w, high.max(h));
    }
    Some(out)
}

/// The flat pictures of all these things, and how wide the sheet is they lie on. `None`: so many do not fit on one.
pub(crate) fn cards(bodies: &[Body], mats: &mut Mats, want: &Want, assets: &mut Assets) -> Result<Option<(Vec<Card>, usize)>, String> {
    if bodies.is_empty() {
        return Ok(None);
    }
    // no graph is left that asks where a thing stands
    let i = math::IDENTITY;
    let own = Own::new(&Whose { into: i, world: i, size: [1.0; 3], lo: [0.0; 3], hi: [1.0; 3], rnd: 0.0 });
    // thousands of things are drawn as small as they will be, more or less
    let most = 0.75 * want.tex as f64 / (bodies.len() as f64).sqrt();
    let mut drawn: Vec<Drawn> = vec![];
    for some in bodies.chunks(ONCE) {
        let (mut pics, mut evals) = (Pics::default(), HashMap::new());
        for m in some.iter().flat_map(|b| b.parts).map(|p| p.mat) {
            if let std::collections::hash_map::Entry::Vacant(e) = evals.entry(m) {
                e.insert(Eval::new(&mats.list[m], want, assets, &mut pics)?);
            }
        }
        let one = |b: &Body| b.draw(&b.parts.iter().map(|p| &evals[&p.mat]).collect::<Vec<_>>(), &own, most);
        drawn.extend(some.par_iter().map(one).collect::<Vec<_>>());
    }
    // the smallest sheet that takes them nearly as large as they are, or the widest one with as much as fits
    let gap = |k: f64| (GUTTER as f64 * k).ceil() as usize;
    let to = |s: &Shot, k: f64| s.size.map(|x| ((x as f64 * k).round() as usize).max(1));
    let mut n = want.tex.min(64);
    let (k, places) = loop {
        let least = if n < want.tex { 0.85 } else { 0.02 };
        let sizes = |k: f64| drawn.iter().flat_map(|d| &d.shots).map(|s| to(s, k).map(|x| x + 2 * gap(k))).collect::<Vec<_>>();
        let fits = std::iter::successors(Some(1.0), |k| Some(k * 0.98)).take_while(|k| *k >= least).find_map(|k| Some((k, lay(&sizes(k), n)?)));
        match fits {
            Some(f) => break f,
            None if n >= want.tex => return Ok(None),
            None => n = (n * 2).min(want.tex),
        }
    };
    let mut all: Vec<Seen> = vec![];
    let mut map = vec![NONE; n * n];
    let mut out: Vec<Card> = vec![];
    let mut places = places.into_iter();
    for (d, b) in drawn.iter_mut().zip(bodies) {
        let mut q = PrimData { mode: 4, ..Default::default() };
        for (s, at) in d.shots.iter_mut().zip(&mut places) {
            let ([w, h], gap) = (to(s, k), gap(k));
            let mut px = if [w, h] == s.size { std::mem::take(&mut s.px) } else { less(&s.px, s.size, [w, h]) };
            // where a game cuts at one half it shall leave as much as there was
            let part = px.iter().map(|p| f64::from(p.base[3])).sum::<f64>() / px.len() as f64;
            let mut a = Img { w, h, px: px.iter().map(|p| [0, 0, 0, (p.base[3] * 255.0).round() as u8]).collect() };
            full(&mut a, part, 0.5, false);
            px.iter_mut().zip(&a.px).for_each(|(p, a)| p.base[3] = f32::from(a[3]) / 255.0);
            // its edge goes on into the room round it
            for (y, x) in (0..h + 2 * gap).flat_map(|y| (0..w + 2 * gap).map(move |x| (y, x))) {
                let [i, j] = [(x, w), (y, h)].map(|(x, n)| x.saturating_sub(gap).min(n - 1));
                map[(at[1] + y) * n + at[0] + x] = (all.len() + j * w + i) as u32;
            }
            let ([wide, left], [high, low]) = (b.span(SIDES[s.side][0]), b.span(SIDES[s.side][1]));
            // on a piece that leans the normals lean back
            for p in &s.on {
                let (y, z) = ((p.to - p.from) * high, p.high - p.low);
                let l = y.hypot(z).max(1e-9);
                let rows = [p.to, p.from].map(|k| ((1.0 - k) * h as f32).round() as usize);
                for q in &mut px[rows[0] * w..rows[1] * w] {
                    let [a, b, c] = q.n;
                    q.n = [a, (b * y + c * z) / l, ((c * y - b * z) / l).max(0.02)];
                }
            }
            all.extend(px);
            let [r, u, f] = SIDES[s.side];
            for p in &s.on {
                let first = q.positions.len() as u32;
                let (y, z) = ((p.to - p.from) * high, p.high - p.low);
                let l = y.hypot(z).max(1e-9);
                for (x, up) in [(0, false), (1, false), (1, true), (0, true)] {
                    let (k, z1) = if up { (p.to, p.high) } else { (p.from, p.low) };
                    let (a, b) = (left + wide * x as f32, low + high * k);
                    q.positions.push(from_fn(|i| r[i] * a + u[i] * b + f[i] * z1));
                    q.normals.push(from_fn(|i| (f[i] * y - u[i] * z) / l));
                    q.uv0.push([(at[0] + gap + x * w) as f32 / n as f32, ((at[1] + gap) as f32 + (1.0 - k) * h as f32) / n as f32]);
                }
                q.indices.extend([0, 1, 2, 0, 2, 3].map(|i| i + first));
            }
        }
        out.push(Card { d: q, mat: 0, texel: b.long() / (d.long * k) });
    }
    let look = |x: usize, y: usize| all.get(map[y * n + x] as usize);
    // where no lamp shines nobody needs normals
    let unlit = drawn.iter().all(|d| d.unlit);
    let mut sheet = Sheet::draw(n, 2 * gap(k), |_, _| (), |x, y, _| {
        let mut s = *look(x, y).filter(|s| s.base[3] > 0.0)?;
        (s.rough, s.metal) = (1.0, 1.0);
        Some(Texel { n: if unlit { [0.0, 0.0, 1.0] } else { s.n }, s })
    });
    // colours go on into the holes, but holes they stay
    sheet.grow();
    let holes = all.iter().any(|s| s.base[3] < 1.0);
    for (i, k) in map.iter().enumerate() {
        sheet.base[i][3] = all.get(*k as usize).map_or(0, |s| (s.base[3] * 255.0).round() as u8);
        sheet.on[i] = *k != NONE;
    }
    let mut m = Material { cull: true, ..Material::new(Id(0), "flat") };
    sheet.dress(&mut m, "flat", want.web, assets)?;
    if holes {
        (m.alpha, m.cutoff) = (AlphaMode::Mask, 0.5);
    }
    // the same pictures for all, gloss and metal as one number for each thing
    let mut known: HashMap<([i32; 3], bool), usize> = HashMap::new();
    for (c, d) in out.iter_mut().zip(&drawn) {
        let of = [d.rough, d.metal, d.through].map(|x| (x * 20.0).round() as i32);
        c.mat = *known.entry((of, d.unlit)).or_insert_with(|| {
            let [rough, metal, translucency] = of.map(|x| x as f32 / 20.0);
            mats.list.push(Material { rough, metal, translucency, unlit: d.unlit, ..m.clone() });
            mats.sets.push(vec![0]);
            mats.list.len() - 1
        });
    }
    Ok(Some((out, n)))
}

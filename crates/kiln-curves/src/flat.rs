//! Outlines with holes: united, filled, and with depth.
use crate::shape::Shape;
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};
use i_triangle::float::triangulatable::Triangulatable;

pub type P2 = [f64; 2];
/// Rings: the first runs left round its inside, holes run right.
pub type Region = Vec<Vec<P2>>;

/// Area inside a ring; below 0 when it runs right round.
pub fn area(p: &[P2]) -> f64 {
    (0..p.len()).map(|i| (p[i], p[(i + 1) % p.len()])).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f64>() / 2.0
}

/// Rings that cross and overlap as clean regions.
pub fn clean(rings: &[Vec<P2>], even_odd: bool) -> Vec<Region> {
    let rings: Vec<Vec<P2>> = rings.iter().filter(|r| r.len() > 2).cloned().collect();
    if rings.is_empty() {
        return vec![];
    }
    rings.simplify_shape(if even_odd { FillRule::EvenOdd } else { FillRule::NonZero })
}

/// `a` where `b` does not cover it, and both together.
pub fn split(a: &[Region], b: &[Region]) -> (Vec<Region>, Vec<Region>) {
    if b.is_empty() {
        return (a.to_vec(), a.to_vec());
    }
    let (a, b) = (a.to_vec(), b.to_vec());
    (
        a.overlay(&b, OverlayRule::Difference, FillRule::NonZero),
        a.overlay(&b, OverlayRule::Union, FillRule::NonZero),
    )
}

/// Finds the point that was meant: the triangulator and the insets work on a grid.
struct Near<'a> {
    cells: std::collections::HashMap<[i64; 2], Vec<usize>>,
    pts: Vec<&'a P2>,
    cell: f64,
}

impl<'a> Near<'a> {
    fn new(rings: impl Iterator<Item = &'a Vec<P2>>) -> Near<'a> {
        let pts: Vec<&P2> = rings.flatten().collect();
        let far = pts.iter().flat_map(|p| p.iter()).fold(1e-9f64, |m, v| m.max(v.abs()));
        let mut n = Near { cells: Default::default(), pts, cell: far * 1e-6 };
        for (i, p) in n.pts.iter().enumerate() {
            n.cells.entry(p.map(|v| (v / n.cell).floor() as i64)).or_default().push(i);
        }
        n
    }

    fn find(&self, p: P2) -> Option<usize> {
        let c = p.map(|v| (v / self.cell).floor() as i64);
        let d = |i: usize| (self.pts[i][0] - p[0]).hypot(self.pts[i][1] - p[1]);
        (0..9)
            .filter_map(|k| self.cells.get(&[c[0] + k % 3 - 1, c[1] + k / 3 - 1]))
            .flatten()
            .copied()
            .filter(|i| d(*i) < self.cell)
            .min_by(|a, b| d(*a).total_cmp(&d(*b)))
    }
}

/// Triangles between rings (even-odd), left round: numbers of points counted through all rings, or a new point.
pub fn fill(rings: &[Vec<P2>]) -> Vec<[(Option<usize>, P2); 3]> {
    let near = Near::new(rings.iter());
    let mut out = vec![];
    for r in clean(rings, true) {
        let t = r.triangulate().to_triangulation::<u32>();
        let at: Vec<(Option<usize>, P2)> = t
            .points
            .iter()
            .map(|p| near.find(*p).map_or((None, *p), |i| (Some(i), *near.pts[i])))
            .collect();
        for t in t.indices.as_chunks::<3>().0 {
            let t = t.map(|i| at[i as usize]);
            let a = area(&t.map(|c| c.1));
            if a != 0.0 {
                out.push(if a > 0.0 { t } else { [t[0], t[2], t[1]] });
            }
        }
    }
    out
}

/// Triangles between rings (even-odd) that also have those of these points as corners that lie inside, none of them longer than need be:
/// all points, and three numbers each, left round.
///
/// ```
/// use kiln_curves::flat::{area, mesh};
/// let square = |a: f64, b: f64| vec![[a, a], [b, a], [b, b], [a, b]];
/// // a frame; the middle of its hole and a point beside it are left out
/// let (at, tri) = mesh(&[square(0.0, 9.0), square(3.0, 6.0)], &[[1.5, 1.5], [4.5, 4.5], [20.0, 4.0]]);
/// assert_eq!((at.contains(&[1.5, 1.5]), at.contains(&[4.5, 4.5]), at.len()), (true, false, 9));
/// let all: f64 = tri.iter().map(|t| area(&t.map(|i| at[i as usize]))).sum();
/// assert!((all - 72.0).abs() < 1e-6);
/// ```
pub fn mesh(rings: &[Vec<P2>], inner: &[P2]) -> (Vec<P2>, Vec<[u32; 3]>) {
    let r = clean(rings, true);
    if r.is_empty() {
        return Default::default();
    }
    // the triangulator knows no places outside the box of the rings
    let b = r.iter().flatten().flatten().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]);
    let inner: Vec<P2> = inner.iter().copied().filter(|p| (0..2).all(|k| p[k] > b[k] && p[k] < b[k + 2])).collect();
    let t = r.as_slice().triangulate_with_steiner_points(&inner).into_delaunay().to_triangulation::<u32>();
    let left = |c: &[u32; 3]| if area(&c.map(|i| t.points[i as usize])) < 0.0 { [c[0], c[2], c[1]] } else { *c };
    let all = t.indices.as_chunks::<3>().0.iter().map(left).collect();
    (t.points, all)
}

/// Triangles inside one ring that does not cross itself, as numbers of its points, in the ring's own direction.
pub fn fill_ring(o: &[P2]) -> Result<Vec<[usize; 3]>, String> {
    let n = o.len();
    let s = area(o).signum();
    if (0..n).all(|i| area(&[o[i], o[(i + 1) % n], o[(i + 2) % n]]) * s >= 0.0) && n < 4096 {
        // it may still wind round twice, a star does
        let turn: f64 = (0..n)
            .map(|i| (o[i], o[(i + 1) % n], o[(i + 2) % n]))
            .map(|(a, b, c)| ((b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])).atan2((b[0] - a[0]) * (c[0] - b[0]) + (b[1] - a[1]) * (c[1] - b[1])))
            .sum();
        if turn.abs() < 7.0 {
            let flat = |i: usize| {
                let (a, b, c) = (o[(i + n - 1) % n], o[i], o[(i + 1) % n]);
                let l = (b[0] - a[0]).hypot(b[1] - a[1]) * (c[0] - b[0]).hypot(c[1] - b[1]);
                area(&[a, b, c]).abs() <= l * 1e-7
            };
            let k: Vec<usize> = (0..n).filter(|i| !flat(*i)).collect();
            if k.len() > 2 {
                return Ok(refine(n, (1..k.len() - 1).map(|i| [k[0], k[i], k[i + 1]]).collect()));
            }
        }
    }
    let t: Result<Vec<_>, String> = fill(&[o.to_vec()])
        .iter()
        .map(|t| {
            let i = [t[0].0, t[1].0, t[2].0];
            match i {
                [Some(a), Some(b), Some(c)] => Ok(if s > 0.0 { [a, b, c] } else { [a, c, b] }),
                _ => Err("the outline crosses itself".to_string()),
            }
        })
        .collect();
    Ok(refine(n, t?))
}

/// Points in the middle of a straight side that no triangle uses: the triangle at that side is cut there, so that
/// what stands on the outline meets it point for point.
fn refine(n: usize, mut t: Vec<[usize; 3]>) -> Vec<[usize; 3]> {
    let mut used = vec![false; n];
    t.iter().flatten().for_each(|i| used[*i] = true);
    for a in (0..n).filter(|i| used[*i]) {
        let gap = (1..n).take_while(|k| !used[(a + k) % n]).count();
        let b = (a + gap + 1) % n;
        let at = |t: &[usize; 3]| (0..3).find(|i| t[*i] == a && t[(i + 1) % 3] == b).map(|i| t[(i + 2) % 3]);
        if let Some((i, c)) = (gap > 0).then(|| t.iter().enumerate().find_map(|(i, t)| Some((i, at(t)?)))).flatten() {
            t.swap_remove(i);
            t.extend((0..=gap).map(|k| [(a + k) % n, (a + k + 1) % n, c]));
        }
    }
    t
}

/// Steps of a rounded edge.
const STEPS: usize = 4;

/// A region that stands upright and looks to -y: its back at y = 0, its front at y = -depth.
pub fn raise(r: &Region, depth: f64, bevel: f64, m: &mut Shape) {
    let world = |p: P2, d: f64| [p[0], -d, p[1]];
    let uv = |p: P2| p.map(|v| v as f32);
    let mut face = |rings: &[Vec<P2>], d: &dyn Fn(Option<usize>) -> f64, back: bool| {
        for t in fill(rings) {
            let c = t.map(|(i, p)| (m.point(world(p, d(i))), uv(p)));
            m.tri.push(if back { [c[0], c[2], c[1]] } else { c });
        }
    };
    if depth <= 0.0 {
        return face(r, &|_| 0.0, false);
    }
    face(r, &|_| 0.0, true);
    let bevel = bevel.clamp(0.0, depth);
    let mut now: Vec<Vec<P2>> = r.clone();
    let mut at = depth - bevel;
    if bevel > 0.0 {
        for k in 1..=STEPS {
            let (s, c) = (k as f64 / STEPS as f64 * std::f64::consts::FRAC_PI_2).sin_cos();
            let style = OutlineStyle::new(-bevel * (1.0 - c)).line_join(LineJoin::Miter(0.3));
            let next: Vec<Vec<P2>> = r.outline(&style).into_iter().flatten().filter(|r| r.len() > 2).collect();
            let up = depth - bevel + bevel * s;
            // between the two outlines; where the next one is gone the top is flat
            let mut both = now.clone();
            let own: usize = now.iter().map(Vec::len).sum();
            both.extend(next.iter().cloned());
            face(&both, &|i| if i.is_some_and(|i| i >= own) { up } else { at }, false);
            (now, at) = (next, up);
        }
    }
    face(&now, &|_| at, false);
    if depth > bevel {
        for ring in r {
            let n = ring.len();
            let mut u = 0.0;
            let ids: Vec<[u32; 2]> = ring.iter().map(|p| [m.point(world(*p, 0.0)), m.point(world(*p, depth - bevel))]).collect();
            for i in 0..n {
                let j = (i + 1) % n;
                let l = (ring[i][0] - ring[j][0]).hypot(ring[i][1] - ring[j][1]);
                let (a, b, h) = (u as f32, (u + l) as f32, (depth - bevel) as f32);
                m.quad([(ids[i][0], [a, 0.0]), (ids[j][0], [b, 0.0]), (ids[j][1], [b, h]), (ids[i][1], [a, h])]);
                u += l;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::volume;

    fn solid(r: &[Region], depth: f64, bevel: f64) -> f64 {
        let mut m = Shape::default();
        r.iter().for_each(|r| raise(r, depth, bevel, &mut m));
        volume(&crate::Made { parts: vec![crate::Part { prim: m.prim(), color: None }], notes: vec![] })
    }

    fn square(x: f64, y: f64, s: f64) -> Vec<P2> {
        vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]]
    }

    #[test]
    fn holes_overlaps_and_bevels_stay_closed() {
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-3, "{a} instead of {b}");
        // a frame; the same ring twice over is one
        near(solid(&clean(&[square(0.0, 0.0, 3.0), square(1.0, 1.0, 1.0)], true), 2.0, 0.0), 16.0);
        near(solid(&clean(&[square(0.0, 0.0, 2.0), square(1.0, 0.0, 2.0)], false), 1.0, 0.0), 6.0);
        // the rounded edge takes a little off, all round and round the hole
        let v = solid(&clean(&[square(0.0, 0.0, 3.0), square(1.0, 1.0, 1.0)], true), 1.0, 0.1);
        assert!(v < 8.0 - 0.02 && v > 8.0 - 16.0 * 0.01, "{v}");
        // a bevel wider than the shape
        let v = solid(&clean(&[square(0.0, 0.0, 0.1)], false), 1.0, 0.2);
        assert!(v > 0.008 && v < 0.01, "{v}");
        let (rest, both) = split(&clean(&[square(0.0, 0.0, 2.0)], false), &clean(&[square(1.0, 1.0, 2.0)], false));
        near(solid(&rest, 1.0, 0.0), 3.0);
        near(solid(&both, 1.0, 0.0), 7.0);
    }
}

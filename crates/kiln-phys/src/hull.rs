//! Convex pieces that follow a shape, for the physics of games.
use crate::setup::{vec, V3};
use rapier3d_f64::parry::transformation::try_convex_hull;
use rapier3d_f64::parry::transformation::vhacd::{VHACDParameters, VHACD};

/// Corners and triangles of a convex piece.
pub type Piece = (Vec<[f64; 3]>, Vec<[u32; 3]>);

/// Most corners of a piece: what Unreal and PhysX take.
pub const CORNERS: usize = 32;

/// A shape as at most `most` convex pieces of at most [`CORNERS`] corners; as one, where one is nearly the same. None for
/// a flat shape.
///
/// ```
/// let at: Vec<[f64; 3]> = (0..8).map(|i| [i & 1, i >> 1 & 1, i >> 2].map(f64::from)).collect();
/// let q = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
/// let t: Vec<[u32; 3]> = q.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
/// let h = kiln_phys::hull::pieces(&at, &t, 16);
/// assert_eq!((h.len(), h[0].0.len()), (1, 8));
/// ```
pub fn pieces(points: &[[f64; 3]], tris: &[[u32; 3]], most: usize) -> Vec<Piece> {
    let p: Vec<V3> = points.iter().map(|p| vec(*p)).collect();
    let Some(one) = few(&p) else { return vec![] };
    let whole = volume(&one.0, &one.1);
    if most < 2 || volume(points, tris).abs() > 0.9 * whole {
        return vec![one];
    }
    let how = VHACDParameters { concavity: 0.02, max_convex_hulls: most as u32, ..Default::default() };
    let v = VHACD::decompose(&how, &p, tris, true);
    // crumbs hold nothing up
    let all = v.compute_exact_convex_hulls(&p, tris);
    let mut out: Vec<Piece> = all.iter().filter_map(|h| few(&h.0)).filter(|h| volume(&h.0, &h.1) > 1e-4 * whole).collect();
    out.sort_by(|a, b| volume(&b.0, &b.1).total_cmp(&volume(&a.0, &a.1)));
    out.truncate(most);
    if out.is_empty() { vec![one] } else { out }
}

fn volume(p: &[[f64; 3]], t: &[[u32; 3]]) -> f64 {
    let one = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| vec(p[i as usize]));
        a.dot(b.cross(c)) / 6.0
    };
    t.iter().map(one).sum()
}

/// The hull round some points, without the corners that matter least.
fn few(p: &[V3]) -> Option<Piece> {
    let (mut q, mut t) = try_convex_hull(p).ok()?;
    if q.len() > CORNERS {
        // the outermost corner in directions that lie evenly round the ball
        let turn = std::f64::consts::PI * (5.0f64.sqrt() - 1.0);
        let n = CORNERS as f64;
        let mut keep: Vec<usize> = (0..CORNERS)
            .filter_map(|i| {
                let z = 1.0 - (2.0 * i as f64 + 1.0) / n;
                let (s, c) = (turn * i as f64).sin_cos();
                let r = (1.0 - z * z).sqrt();
                let d = vec([r * c, r * s, z]);
                (0..q.len()).max_by(|a, b| q[*a].dot(d).total_cmp(&q[*b].dot(d)))
            })
            .collect();
        keep.sort_unstable();
        keep.dedup();
        let less: Vec<V3> = keep.iter().map(|i| q[*i]).collect();
        (q, t) = try_convex_hull(&less).ok()?;
    }
    let at: Vec<[f64; 3]> = q.iter().map(|v| [v.x, v.y, v.z]).collect();
    (volume(&at, &t) > 1e-12).then_some((at, t))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box as eight corners and twelve triangles, appended.
    fn put(at: &mut Vec<[f64; 3]>, t: &mut Vec<[u32; 3]>, lo: [f64; 3], hi: [f64; 3]) {
        let n = at.len() as u32;
        at.extend((0..8).map(|i| [0, 1, 2].map(|k| if i >> k & 1 == 0 { lo[k] } else { hi[k] })));
        let q = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        t.extend(q.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).map(|t| t.map(|i: u32| i + n)));
    }

    #[test]
    fn a_table_is_not_one_block() {
        let (mut at, mut t) = (vec![], vec![]);
        put(&mut at, &mut t, [-0.6, -0.4, 0.7], [0.6, 0.4, 0.74]);
        for (x, y) in [(-0.55, -0.35), (0.5, -0.35), (-0.55, 0.3), (0.5, 0.3)] {
            put(&mut at, &mut t, [x, y, 0.0], [x + 0.05, y + 0.05, 0.7]);
        }
        let h = pieces(&at, &t, 16);
        assert!((3..=16).contains(&h.len()), "{} pieces", h.len());
        assert!(h.iter().all(|h| h.0.len() <= CORNERS));
        // a cat walks under it
        let under = [0.0, 0.0, 0.35];
        let holds = |h: &Piece| {
            h.1.iter().all(|t| {
                let [a, b, c] = t.map(|i| vec(h.0[i as usize]));
                (b - a).cross(c - a).dot(vec(under) - a) <= 0.0
            })
        };
        assert!(!h.iter().any(holds));
    }
}

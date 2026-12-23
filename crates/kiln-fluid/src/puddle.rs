//! What a spill looks like at rest: drops that lie on a level surface are no balls but shallow puddles with a round edge.
//! A trick, not a simulation: each drop is a round hill on its floor, near ones run into one, and all are as wide as it takes
//! to hold what the drops stand for. The edge rises as the liquid does on that floor (contact angle), the middle is flat.

use crate::surface::{normals, Skin, INTO};
use crate::wall::{add, apply, cross, dot, inverse, scale, sub, unit, Pose, Touch, Wall, V3};

/// A drop that lies still: where, on which wall, that wall's normal and distance, and how far it has spread (0 to 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lying {
    pub pos: V3,
    pub wall: u32,
    pub normal: V3,
    pub off: f32,
    pub spread: f32,
}

/// Length at which weight and surface pull of a liquid are equal, m; water 2.7 mm, honey 2.2 mm. A large puddle is about this
/// high times the angle of its edge.
const PULLED: f32 = 0.0025;
/// The outline is where the hills of the drops add up to this.
const EDGE: f32 = 0.2;
/// Radius of the outline of a lone hill, and its slope there, for a hill of radius 1.
const LONE: (f32, f32) = (0.6443, 1.3224);
/// Steepest edge a puddle starts with, radians: about the ball it was.
const BALL: f32 = 1.4;
/// Nodes across the radius of a hill, and most nodes along a side.
const FINE: f32 = 9.0;
const MOST: f32 = 900.0;

/// Radius of a lone round puddle of volume `v` whose edge rises at `angle`: a part of a ball.
fn alone(v: f32, angle: f32) -> f32 {
    let (s, c) = angle.sin_cos();
    (v * 3.0 * s.powi(3) / (std::f32::consts::PI * (2.0 - 3.0 * c + c.powi(3)))).cbrt()
}

/// The puddles of drops of `gap`³ each. `angle` = how steeply the edge meets the floor, radians.
///
/// ```
/// use kiln_fluid::puddle::{puddles, Lying};
/// let at = |x| Lying { pos: [x, 0.0, 0.002], wall: 0, normal: [0.0, 0.0, 1.0], off: 0.002, spread: 1.0 };
/// let s = puddles(&[at(0.0), at(0.5)], 0.004, 0.8, &[], &[]);
/// let high = s.pos.iter().map(|p| p[2]).fold(0.0, f32::max);
/// assert!((s.volume() / 128e-9 - 1.0).abs() < 0.03 && high < 0.0025, "{} {high}", s.volume());
/// ```
pub fn puddles(all: &[Lying], gap: f32, angle: f32, walls: &[Wall], poses: &[Pose]) -> Skin {
    let mut out = Skin::default();
    let mut left: Vec<&Lying> = all.iter().collect();
    let reach = 1.8 * alone(gap.powi(3), angle) / LONE.0;
    let back: Vec<Pose> = poses.iter().map(inverse).collect();
    while let Some(first) = left.pop() {
        // all that run into each other on one floor
        let mut group = vec![first];
        let mut k = 0;
        while k < group.len() {
            let a = group[k];
            left.retain(|b| {
                let e = sub(b.pos, a.pos);
                // whoever they lie on: boards side by side are one floor
                let same = dot(a.normal, b.normal) > 0.99 && (dot(e, a.normal) - b.off + a.off).abs() < 0.3 * gap && dot(e, e) < reach * reach;
                if same {
                    group.push(b);
                }
                !same
            });
            k += 1;
        }
        one(&group, gap, angle, walls, poses, &back, &mut out);
    }
    out.normal = normals(&out);
    out
}

/// One puddle, added to `out`.
fn one(group: &[&Lying], gap: f32, angle: f32, walls: &[Wall], poses: &[Pose], back: &[Pose], out: &mut Skin) {
    let n = group.len() as f32;
    let up = unit(group.iter().fold([0.0; 3], |s, d| add(s, d.normal)));
    let side = unit(cross(up, if up[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
    let across = cross(up, side);
    let mid = scale(group.iter().fold([0.0; 3], |s, d| add(s, sub(d.pos, scale(d.normal, d.off)))), 1.0 / n);
    let spread = group.iter().map(|d| d.spread).sum::<f32>() / n;
    let angle = BALL.min(1.4) + (angle - BALL) * spread;
    let high = 2.0 * PULLED * (0.5 * angle).sin();
    let want = n * gap.powi(3);
    let flat: Vec<(f32, f32, f32)> = group.iter().map(|d| (dot(sub(d.pos, mid), side), dot(sub(d.pos, mid), across), 0.6 + 0.4 * d.spread)).collect();
    // drops that lie close together need more room than their hills one by one
    let wide = alone(gap.powi(3), angle) / LONE.0;
    let most = (1.4 + 0.2 * n.sqrt()).min(4.0);
    let room = most * wide;
    let span = |f: fn(&(f32, f32, f32)) -> f32| flat.iter().map(f).fold((f32::MAX, f32::MIN), |b, v| (b.0.min(v), b.1.max(v)));
    let (x, y) = (span(|p| p.0), span(|p| p.1));
    let cell = (wide / FINE).max((x.1 - x.0 + 2.0 * room) / MOST).max((y.1 - y.0 + 2.0 * room) / MOST);
    let (nx, ny) = (((x.1 - x.0 + 2.0 * room) / cell) as usize + 2, ((y.1 - y.0 + 2.0 * room) / cell) as usize + 2);
    let place = |i: usize, j: usize| (x.0 - room + i as f32 * cell, y.0 - room + j as f32 * cell);
    let world = |a: f32, b: f32, h: f32| add(mid, add(add(scale(side, a), scale(across, b)), scale(up, h - INTO)));
    // where there is floor and nothing stands on it
    let mut floor: Vec<u32> = group.iter().map(|d| d.wall).collect();
    floor.sort_unstable();
    floor.dedup();
    let probe = 0.35 * gap;
    let free = |a: f32, b: f32| {
        let p = world(a, b, probe + INTO);
        let mut on = walls.is_empty();
        for (k, w) in walls.iter().enumerate() {
            let mut t = Touch::default();
            w.touch(apply(&back[k], p), gap, &poses[k], k as u32, &mut t);
            // seen from its outer side: the foot of a glass is level too, but not from within
            let outer = |t: &(V3, f32, u32, bool)| t.3 || floor.binary_search(&t.2).is_ok();
            for t in t.planes() {
                if dot(t.0, up) > 0.97 && t.1 > probe - 0.2 * gap && outer(t) {
                    on |= t.1 < probe + 0.2 * gap; // what lies deeper, under a sheet of paper, does not matter
                } else if t.1 <= 0.5 * gap {
                    return false;
                }
            }
        }
        on
    };
    let mut open: Vec<Option<bool>> = vec![None; nx * ny];
    let mut hills = |wide: f32| -> Vec<f32> {
        let mut f = vec![0.0f32; nx * ny];
        for (a, b, share) in &flat {
            let r = wide * share;
            let to = |v: f32, lo: f32, n: usize| (((v - lo + room) / cell).max(0.0) as usize).min(n - 1);
            for j in to(b - r, y.0, ny)..=to(b + r, y.0, ny) {
                for i in to(a - r, x.0, nx)..=to(a + r, x.0, nx) {
                    let (px, py) = place(i, j);
                    let u = 1.0 - ((px - a).powi(2) + (py - b).powi(2)) / (r * r);
                    if u > 0.0 {
                        f[j * nx + i] += u * u * u;
                    }
                }
            }
        }
        for j in 0..ny {
            for i in 0..nx {
                let c = j * nx + i;
                let rim = i == 0 || j == 0 || i + 1 == nx || j + 1 == ny;
                if f[c] > 0.0 && (rim || !*open[c].get_or_insert_with(|| { let (a, b) = place(i, j); free(a, b) })) {
                    f[c] = 0.0;
                }
                f[c] -= EDGE;
            }
        }
        f
    };
    // the edge rises at `angle`, far inside it is flat
    let rise = |wide: f32| angle.tan() * wide / (LONE.1 * high);
    let holds = |f: &[f32], m: f32| f.iter().filter(|v| **v > 0.0).map(|v| high * (1.0 - (-m * v).exp())).sum::<f32>() * cell * cell;
    let (mut a, mut b) = (0.3 * wide, room);
    for _ in 0..9 {
        let r = 0.5 * (a + b);
        if holds(&hills(r), rise(r)) < want {
            a = r;
        } else {
            b = r;
        }
    }
    let r = 0.5 * (a + b);
    let f = hills(r);
    let have = holds(&f, rise(r));
    if have <= 0.0 {
        return;
    }
    // what is still missing goes into the height
    let fit = (want / have).clamp(0.5, 2.0);
    let tall = |v: f32| fit * high * (1.0 - (-rise(r) * v.max(0.0)).exp());
    // the outline cuts the squares of the grid; the same points a second time for the underside
    let mut node: Vec<u32> = vec![u32::MAX; nx * ny];
    let mut cut: Vec<[u32; 2]> = vec![[u32::MAX; 2]; nx * ny];
    let mut top: Vec<(f32, f32, f32)> = vec![];
    let mut faces: Vec<Vec<u32>> = vec![];
    for j in 0..ny - 1 {
        for i in 0..nx - 1 {
            let c = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
            let v = c.map(|(i, j)| f[j * nx + i]);
            if v.iter().all(|v| *v <= 0.0) {
                continue;
            }
            let mut face = vec![];
            for k in 0..4 {
                let (p, q) = (c[k], c[(k + 1) % 4]);
                let (vp, vq) = (v[k], v[(k + 1) % 4]);
                if vp > 0.0 {
                    let id = &mut node[p.1 * nx + p.0];
                    if *id == u32::MAX {
                        *id = top.len() as u32;
                        let (a, b) = place(p.0, p.1);
                        top.push((a, b, tall(vp)));
                    }
                    face.push(*id);
                }
                if (vp > 0.0) != (vq > 0.0) {
                    // an edge belongs to its lower left end
                    let (lo, along) = if p.1 == q.1 { ((p.0.min(q.0), p.1), 0) } else { ((p.0, p.1.min(q.1)), 1) };
                    let id = &mut cut[lo.1 * nx + lo.0][along];
                    if *id == u32::MAX {
                        *id = top.len() as u32;
                        let (s, t) = (place(p.0, p.1), place(q.0, q.1));
                        let u = vp / (vp - vq);
                        top.push((s.0 + (t.0 - s.0) * u, s.1 + (t.1 - s.1) * u, 0.0));
                    }
                    face.push(*id);
                }
            }
            faces.push(face);
        }
    }
    let (base, under) = (out.pos.len() as u32, top.len() as u32);
    out.pos.extend(top.iter().map(|p| world(p.0, p.1, p.2)));
    out.pos.extend(top.iter().map(|p| world(p.0, p.1, 0.0)));
    for f in &faces {
        // a fan of quads; the last may be a triangle
        let mut k = 1;
        while k + 1 < f.len() {
            let q = [f[0], f[k], f[k + 1], f[(k + 2).min(f.len() - 1)]].map(|v| base + v);
            out.quads.push(q);
            out.quads.push([q[3] + under, q[2] + under, q[1] + under, q[0] + under]);
            k += 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wall::{len, STILL};

    const UP: V3 = [0.0, 0.0, 1.0];

    /// Length of what is left of `v` along the floor `n`.
    fn aside(v: V3, n: V3) -> f32 {
        len(sub(v, scale(n, dot(v, n))))
    }

    fn at(x: f32, y: f32) -> Lying {
        Lying { pos: [x, y, 0.002], wall: 0, normal: UP, off: 0.002, spread: 1.0 }
    }

    /// The top of a table from -0.1 to 0.1.
    fn table() -> Wall {
        let c = |x: f32, y: f32| [0.1 * x, 0.1 * y, 0.0];
        Wall::new(vec![[c(-1.0, -1.0), c(1.0, -1.0), c(1.0, 1.0)], [c(-1.0, -1.0), c(1.0, 1.0), c(-1.0, 1.0)]], 0.01, ([-1.0; 3], [1.0; 3]))
    }

    #[test]
    fn one_drop_is_round_low_and_has_its_angle() {
        for angle in [0.5f32, 0.8, 1.1] {
            let s = puddles(&[at(0.0, 0.0)], 0.004, angle, &[table()], &[STILL]);
            assert!((s.volume() / 64e-9 - 1.0).abs() < 0.03, "{}", s.volume());
            let rim: Vec<f32> = s.pos[..s.pos.len() / 2].iter().filter(|p| p[2] < -0.9 * INTO).map(|p| aside(*p, UP)).collect();
            let (lo, hi) = rim.iter().fold((f32::MAX, 0.0f32), |b, v| (b.0.min(*v), b.1.max(*v)));
            assert!(rim.len() > 20 && hi - lo < 0.03 * hi, "from {lo} to {hi}");
            assert!((hi / alone(64e-9, angle) - 1.0).abs() < 0.12, "{hi} is not {}", alone(64e-9, angle));
            // the slope just inside the outline
            let near: Vec<V3> = s.pos[..s.pos.len() / 2].iter().filter(|p| (0.85..0.95).contains(&(aside(**p, UP) / hi))).copied().collect();
            let slope = near.iter().map(|p| (p[2] + INTO) / (hi - aside(*p, UP))).sum::<f32>() / near.len() as f32;
            assert!((slope.atan() - angle).abs() < 0.15, "{} is not {angle}", slope.atan());
        }
    }

    #[test]
    fn near_ones_run_into_one_and_far_ones_do_not() {
        // pieces that hang together
        let parts = |s: &Skin| {
            let mut of: Vec<usize> = (0..s.pos.len()).collect();
            for _ in 0..200 {
                s.quads.iter().for_each(|q| {
                    let m = q.iter().map(|i| of[*i as usize]).min().unwrap();
                    q.iter().for_each(|i| of[*i as usize] = m);
                });
            }
            of.sort();
            of.dedup();
            of.len() / 2 // top and underside
        };
        let (a, b) = (puddles(&[at(0.0, 0.0), at(0.006, 0.0)], 0.004, 0.8, &[], &[]), puddles(&[at(0.0, 0.0), at(0.03, 0.0)], 0.004, 0.8, &[], &[]));
        assert_eq!((parts(&a), parts(&b)), (1, 2));
        assert!((a.volume() / 128e-9 - 1.0).abs() < 0.03 && (b.volume() / 128e-9 - 1.0).abs() < 0.03);
        // many: flat in the middle and no higher than a puddle is
        let many: Vec<Lying> = (0..100).map(|k| at(0.004 * (k % 10) as f32, 0.004 * (k / 10) as f32)).collect();
        let s = puddles(&many, 0.004, 0.8, &[], &[]);
        let high = s.pos.iter().map(|p| p[2]).fold(0.0, f32::max);
        assert!((s.volume() / 6400e-9 - 1.0).abs() < 0.03 && high < 0.0023, "{} {high}", s.volume());
    }

    /// The outer sides of a box.
    fn block(lo: V3, hi: V3) -> Wall {
        Wall::new(crate::liquid::tests::block(lo, hi), 0.01, ([-1.0; 3], [1.0; 3]))
    }

    /// Paper on a table is a floor like any other, and so is the table next to it.
    #[test]
    fn a_puddle_on_a_thin_sheet_is_seen() {
        for thick in [0.0, 0.0002, 0.0005, 0.0009, 0.004] {
            let sheet = block([-0.05, -0.05, 0.0], [0.05, 0.05, thick]);
            let drops: Vec<Lying> = (0..6).map(|k| Lying { pos: [0.004 * k as f32, 0.0, thick + 0.002], wall: 1, ..at(0.0, 0.0) }).collect();
            let s = puddles(&drops, 0.004, 0.8, &[table(), sheet], &[STILL; 2]);
            assert!((s.volume() / 384e-9 - 1.0).abs() < 0.04, "{thick}: {}", s.volume());
        }
    }

    /// Boards side by side are one floor: a puddle at a seam is as round as on one board, whoever its drops lie on.
    #[test]
    fn a_seam_does_not_cut_a_puddle() {
        let two = [block([-0.1, -0.1, -0.02], [0.0, 0.1, 0.0]), block([0.0, -0.1, -0.02], [0.1, 0.1, 0.0])];
        for drops in [vec![at(-0.0005, 0.0)], vec![at(-0.002, 0.0), Lying { wall: 1, ..at(0.002, 0.0) }]] {
            let s = puddles(&drops, 0.004, 0.8, &two, &[STILL; 2]);
            let one = puddles(&drops.iter().map(|d| Lying { wall: 0, ..*d }).collect::<Vec<_>>(), 0.004, 0.8, &[table()], &[STILL]);
            let wide = |s: &Skin| s.pos.iter().fold((0.0f32, 0.0f32), |b, p| (b.0.min(p[0]), b.1.max(p[0])));
            let (a, b) = (wide(&s), wide(&one));
            assert!((a.0 - b.0).abs() < 3e-4 && (a.1 - b.1).abs() < 3e-4 && s.pos.len() < one.pos.len() * 11 / 10, "{a:?}, on one board {b:?}");
        }
    }

    /// Under a glass that stands on the table is no room for it, although the foot of the glass is level too.
    #[test]
    fn it_does_not_run_into_what_stands_there() {
        let s = puddles(&[at(0.0, 0.0)], 0.004, 0.8, &[table(), block([0.002, -0.03, 0.0], [0.06, 0.03, 0.05])], &[STILL; 2]);
        let far = s.pos.iter().map(|p| p[0]).fold(f32::MIN, f32::max);
        assert!(far < 0.0026 && s.volume() > 60e-9, "{far} {}", s.volume());
    }

    #[test]
    fn it_ends_where_the_table_does() {
        let s = puddles(&[at(0.099, 0.0)], 0.004, 0.8, &[table()], &[STILL]);
        let far = s.pos.iter().map(|p| p[0]).fold(0.0, f32::max);
        assert!(far < 0.1015 && far > 0.099 && (s.volume() / 64e-9 - 1.0).abs() < 0.05, "{far} {}", s.volume());
    }
}

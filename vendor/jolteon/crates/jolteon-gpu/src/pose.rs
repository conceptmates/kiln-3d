//! kiln patch k126: when a moving mesh is worth a new ray search tree.
//!
//! A mesh that deforms keeps the tree of the pose it was built in; every frame only its boxes are fitted again. Far from that
//! pose the boxes overlap: two feet that lie on each other in the rest pose share their boxes, and once they stand apart a ray
//! near one of them searches both and all between. The driver tells nothing about its tree, so a small one of our own stands in
//! for it: some vertices of the mesh, sorted into boxes in the pose of the last build. The pose is worked out for them on the
//! CPU, as `kernel_kiln_deform` does it for all.

use crate::upload::KilnDeformParams;

/// Vertices in the smallest boxes.
const LEAF: usize = 4;
/// A new tree is worth its time when the present one has this many times its boxes to visit.
const WORTH: f32 = 1.5;
/// Nor is it looked for while the tree is about as good as on the day it was built.
const AS_BUILT: f32 = 1.2;

type P = [f32; 3];

pub(crate) struct PoseTree {
    rest: Vec<P>,
    skin: Vec<([u32; 8], [f32; 8])>,
    /// Of each target, for each vertex.
    deltas: Vec<P>,
    joint_base: usize,
    weight_base: usize,
    order: Vec<u16>,
    cost: f32,
}

fn xyz(v: &[f32; 4]) -> P {
    [v[0], v[1], v[2]]
}

impl PoseTree {
    /// `None` for a mesh so small that its tree does not matter. The slices are those of `DeformInput`.
    pub fn new(p: &KilnDeformParams, rest: &[[f32; 4]], joints: &[[u32; 4]], weights: &[[f32; 4]], deltas: &[[f32; 4]]) -> Option<Self> {
        let [count, _, first, joint_base] = p.counts.map(|x| x as usize);
        let [targets, weight_base, delta_base, flags] = p.morph_flags.map(|x| x as usize);
        if count < 64 {
            return None;
        }
        let n = 1usize << (count / 16).clamp(64, 2048).ilog2(); // a power of two: halves of halves
        let at: Vec<usize> = (0..n).map(|i| i * count / n).collect();
        let skin = |v: &usize| {
            let r = (first + v) * 2;
            (std::array::from_fn(|k| joints[r + k / 4][k % 4]), std::array::from_fn(|k| weights[r + k / 4][k % 4]))
        };
        let rest: Vec<P> = at.iter().map(|v| xyz(&rest[(first + v) * 3])).collect();
        let order = sorted(&rest);
        Some(Self {
            skin: if flags & 1 != 0 { at.iter().map(skin).collect() } else { vec![] },
            deltas: (0..targets).flat_map(|t| at.iter().map(move |v| (delta_base + t * count + v) * 3)).map(|d| xyz(&deltas[d])).collect(),
            joint_base,
            weight_base,
            cost: cost(&order, &rest),
            order,
            rest,
        })
    }

    fn pose(&self, joints: &[[f32; 4]], morphs: &[f32]) -> Vec<P> {
        let mut p = self.rest.clone();
        for (d, w) in self.deltas.chunks_exact(p.len()).zip(morphs.get(self.weight_base..).unwrap_or(&[])) {
            if *w != 0.0 {
                p.iter_mut().zip(d).for_each(|(p, d)| (0..3).for_each(|a| p[a] += w * d[a]));
            }
        }
        for (p, (j, w)) in p.iter_mut().zip(&self.skin) {
            let from = [p[0], p[1], p[2], 1.0];
            *p = [0.0; 3];
            for (j, w) in j.iter().zip(w).filter(|x| *x.1 != 0.0) {
                if let Some(m) = joints.get((self.joint_base + *j as usize) * 3..).and_then(|m| m.get(..3)) {
                    (0..3).for_each(|a| p[a] += w * m[a].iter().zip(from).map(|(m, v)| m * v).sum::<f32>());
                }
            }
        }
        p
    }

    /// kiln patch k136: its tree is built in this pose.
    pub fn built(&mut self, joints: &[[f32; 4]], morphs: &[f32]) {
        let p = self.pose(joints, morphs);
        self.order = sorted(&p);
        self.cost = cost(&self.order, &p);
    }

    /// Whether the mesh should get a new tree in the pose it takes now; from then on that is the pose of its tree.
    pub fn wants_new(&mut self, joints: &[[f32; 4]], morphs: &[f32]) -> bool {
        let p = self.pose(joints, morphs);
        let now = cost(&self.order, &p);
        if now <= AS_BUILT * self.cost {
            return false;
        }
        let order = sorted(&p);
        let new = cost(&order, &p);
        let worth = now > WORTH * new;
        if worth {
            (self.order, self.cost) = (order, new);
        }
        worth
    }
}

fn grown((lo, hi): (P, P), p: &P) -> (P, P) {
    (std::array::from_fn(|a| lo[a].min(p[a])), std::array::from_fn(|a| hi[a].max(p[a])))
}

fn boxed<'a>(p: impl Iterator<Item = &'a P>) -> (P, P) {
    p.fold(([f32::MAX; 3], [f32::MIN; 3]), grown)
}

fn area((lo, hi): &(P, P)) -> f32 {
    let d: P = std::array::from_fn(|a| (hi[a] - lo[a]).max(0.0));
    d[0] * d[1] + d[1] * d[2] + d[2] * d[0]
}

/// The points in the order of a tree: halved again and again across the longest side.
fn sorted(p: &[P]) -> Vec<u16> {
    fn halve(at: &mut [u16], p: &[P]) {
        if at.len() <= LEAF {
            return;
        }
        let (lo, hi) = boxed(at.iter().map(|i| &p[*i as usize]));
        let a = (0..3).max_by(|a, b| (hi[*a] - lo[*a]).total_cmp(&(hi[*b] - lo[*b]))).unwrap_or(0);
        let half = at.len() / 2;
        at.select_nth_unstable_by(half, |i, j| p[*i as usize][a].total_cmp(&p[*j as usize][a]));
        let (l, r) = at.split_at_mut(half);
        halve(l, p);
        halve(r, p);
    }
    let mut at: Vec<u16> = (0..p.len() as u16).collect();
    halve(&mut at, p);
    at
}

/// How many boxes a ray through the mesh meets on average: the surface of all boxes over that of the outer one.
fn cost(order: &[u16], p: &[P]) -> f32 {
    let mut boxes: Vec<(P, P)> = order.chunks(LEAF).map(|c| boxed(c.iter().map(|i| &p[*i as usize]))).collect();
    let mut sum = 0.0;
    while boxes.len() > 1 {
        sum += boxes.iter().map(area).sum::<f32>();
        boxes = boxes.chunks(2).map(|c| c.iter().skip(1).fold(c[0], |b, x| grown(grown(b, &x.0), &x.1))).collect();
    }
    let outer = boxes.first().map_or(0.0, area);
    if outer > 0.0 && sum.is_finite() { sum / outer } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ball of `n` vertices at `c`.
    fn ball(n: usize, r: f32, c: P) -> Vec<P> {
        (0..n)
            .map(|i| {
                let z = 1.0 - 2.0 * (i as f32 + 0.5) / n as f32;
                let (s, a) = ((1.0 - z * z).sqrt(), i as f32 * 2.399_963);
                [c[0] + r * s * a.cos(), c[1] + r * s * a.sin(), c[2] + r * z]
            })
            .collect()
    }

    /// Parts in the rest pose, each with a bone of its own.
    fn tree(parts: &[Vec<P>]) -> PoseTree {
        let rest: Vec<[f32; 4]> = parts.iter().flatten().flat_map(|p| [[p[0], p[1], p[2], 1.0], [0.0; 4], [0.0; 4]]).collect();
        let bone = parts.iter().enumerate().flat_map(|(i, p)| vec![i as u32; p.len()]);
        let joints: Vec<[u32; 4]> = bone.flat_map(|b| [[b, 0, 0, 0], [0; 4]]).collect();
        let weights: Vec<[f32; 4]> = joints.chunks(2).flat_map(|_| [[1.0, 0.0, 0.0, 0.0], [0.0; 4]]).collect();
        let count = joints.len() as u32 / 2;
        let p = KilnDeformParams { counts: [count, 0, 0, 0], morph_flags: [0, 0, 0, 1], ..Default::default() };
        PoseTree::new(&p, &rest, &joints, &weights, &[]).unwrap()
    }

    /// Bones that turn about z by `turn` and go to `to`.
    fn bones(to: &[(f32, P)]) -> Vec<[f32; 4]> {
        to.iter().flat_map(|(t, p)| [[t.cos(), -t.sin(), 0.0, p[0]], [t.sin(), t.cos(), 0.0, p[1]], [0.0, 0.0, 1.0, p[2]]]).collect()
    }

    #[test]
    fn parts_that_lay_on_each_other_get_a_new_tree_when_apart() {
        let o = [0.0; 3];
        let mut t = tree(&[ball(4000, 1.0, o), ball(4000, 1.0, o)]);
        assert!(!t.wants_new(&bones(&[(0.0, o), (0.0, o)]), &[]), "as built");
        let apart = bones(&[(0.0, [-3.0, 0.0, 0.0]), (0.0, [3.0, 0.0, 0.0])]);
        assert!(t.wants_new(&apart, &[]), "apart");
        assert!(!t.wants_new(&apart, &[]), "once is enough");
        // small parts of a large body: two feet of 300 vertices each that rest inside of it
        let body = [ball(20000, 1.0, o), ball(300, 0.1, o), ball(300, 0.1, o)];
        let mut t = tree(&body);
        assert!(t.wants_new(&bones(&[(0.0, o), (0.0, [-0.3, 0.0, -1.8]), (0.0, [0.3, 0.0, -1.8])]), &[]), "feet");
    }

    #[test]
    fn a_body_that_only_moves_or_walks_keeps_its_tree() {
        let o = [0.0; 3];
        let body = [ball(20000, 1.0, o), ball(3000, 0.3, [-0.5, 0.0, -1.5]), ball(3000, 0.3, [0.5, 0.0, -1.5])];
        let mut t = tree(&body);
        for i in 0..60 {
            let a = i as f32 * 0.1;
            let (go, step) = ([i as f32, a.sin(), 0.0], 0.4 * (a * 3.0).sin());
            let pose = bones(&[(a, go), (a, [go[0], go[1] + step, go[2]]), (a, [go[0], go[1] - step, go[2]])]);
            assert!(!t.wants_new(&pose, &[]), "step {i}");
        }
        // all in one place: nothing to win, and nothing to divide by
        assert!(!t.wants_new(&[[0.0; 4]; 9], &[]));
    }

    #[test]
    fn follows_shape_keys_too() {
        let p = ball(4096, 1.0, [0.0; 3]);
        let rest: Vec<[f32; 4]> = p.iter().flat_map(|p| [[p[0], p[1], p[2], 1.0], [0.0; 4], [0.0; 4]]).collect();
        // every other vertex goes far away
        let deltas: Vec<[f32; 4]> = (0..4096).flat_map(|i| [[if i / 16 % 2 == 0 { 9.0 } else { 0.0 }, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4]]).collect();
        let k = KilnDeformParams { counts: [4096, 0, 0, 0], morph_flags: [1, 1, 0, 0], ..Default::default() };
        let mut t = PoseTree::new(&k, &rest, &[[0; 4]; 8192], &[[0.0; 4]; 8192], &deltas).unwrap();
        assert!(!t.wants_new(&[], &[1.0, 0.0]) && t.wants_new(&[], &[0.0, 1.0]));
        let small = KilnDeformParams { counts: [40, 0, 0, 0], ..Default::default() };
        assert!(PoseTree::new(&small, &rest, &[], &[], &[]).is_none());
    }
}

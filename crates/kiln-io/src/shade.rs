//! Contact shade for a game file (`bake=shade` of [`crate::game`]): where things touch, or a corner is deep, the light from
//! all around does not reach. How much of it does is worked out here with rays, on the processor, and stored in one picture
//! for all that stands still, on a layout where every place has texels of its own.
use crate::bake::round;
use crate::paint::{blend, byte, cover, linear, nearest, touch};
use kiln_geo::geom::{add, cross, dot, len, mul, norm, sub, V3};
use kiln_geo::{lod, uv};
use kiln_ir::math::{self, Mat4};
use kiln_ir::{MeshData, PrimData};
use rayon::prelude::*;
use std::array::from_fn;
use std::collections::HashMap;

type Uv = [f32; 2];
type M34 = [[f32; 4]; 3];

/// From how far away a thing takes light, metres, and texels on that way: 40 a metre. Soft shade shows no more.
const REACH: f64 = 1.5;
const FINE: f64 = 60.0;
/// Rays of one texel. Those of a square of `SIDE` by `SIDE` texels are one even set, so that their mean has no grain.
const RAYS: usize = 64;
const SIDE: usize = 4;
/// Long rays that say whether a place is inside something, and how many of them may see something else than the back of it.
const LOOKS: usize = 16;
const OTHER: usize = 2;
/// Texels between two pieces: each needs one of its own beside it, to look between two.
const FREE: usize = 3;
const NONE: u32 = u32::MAX;

fn m34(m: &Mat4) -> M34 {
    from_fn(|i| from_fn(|j| m[i][j] as f32))
}
fn turn(m: &M34, p: V3) -> V3 {
    from_fn(|i| dot([m[i][0], m[i][1], m[i][2]], p))
}
fn point(m: &M34, p: V3) -> V3 {
    let q = turn(m, p);
    from_fn(|i| q[i] + m[i][3])
}

// ---------------------------------------------------------------- rays

type Bounds = [V3; 2];

fn bounds(of: impl Iterator<Item = V3>) -> Bounds {
    of.fold([[f32::MAX; 3], [f32::MIN; 3]], |[lo, hi], p| [from_fn(|k| lo[k].min(p[k])), from_fn(|k| hi[k].max(p[k]))])
}

struct Node {
    lo: V3,
    hi: V3,
    /// The first of its two halves, or of its `n` items.
    a: u32,
    n: u32,
}

/// Boxes in ever smaller halves.
struct Tree {
    nodes: Vec<Node>,
    /// Numbers of the boxes in the order of the leaves.
    items: Vec<u32>,
}

impl Tree {
    fn new(boxes: &[Bounds]) -> Tree {
        let mut items: Vec<u32> = (0..boxes.len() as u32).collect();
        let node = || Node { lo: [0.0; 3], hi: [0.0; 3], a: 0, n: 0 };
        let mut nodes = vec![node()];
        let mut todo = vec![(0, 0, items.len())];
        while let Some((at, from, to)) = todo.pop() {
            let of = &mut items[from..to];
            let mid = |i: u32| add(boxes[i as usize][0], boxes[i as usize][1]);
            let [lo, hi] = bounds(of.iter().flat_map(|i| boxes[*i as usize]));
            if of.len() <= 4 {
                nodes[at] = Node { lo, hi, a: from as u32, n: of.len() as u32 };
                continue;
            }
            let [a, b] = bounds(of.iter().map(|i| mid(*i)));
            let k = (0..3).fold(0, |m, k| if b[k] - a[k] > b[m] - a[m] { k } else { m });
            let half = of.len() / 2;
            of.select_nth_unstable_by(half, |x, y| mid(*x)[k].total_cmp(&mid(*y)[k]));
            let next = nodes.len();
            nodes[at] = Node { lo, hi, a: next as u32, n: 0 };
            nodes.extend([node(), node()]);
            todo.extend([(next, from, from + half), (next + 1, from + half, to)]);
        }
        Tree { nodes, items }
    }

    /// Goes along a ray through all items before `far`, near ones first. `item` gets the place of one in `items` and how far the
    /// ray goes, and says how far it goes from then on.
    fn walk(&self, o: V3, d: V3, mut far: f32, mut item: impl FnMut(usize, f32) -> f32) {
        let by = d.map(|x| 1.0 / if x.abs() < 1e-20 { 1e-20 } else { x });
        let enter = |i: u32, far: f32| {
            let n = &self.nodes[i as usize];
            let (mut a, mut b) = (0.0f32, far);
            for k in 0..3 {
                let (x, y) = ((n.lo[k] - o[k]) * by[k], (n.hi[k] - o[k]) * by[k]);
                (a, b) = (a.max(x.min(y)), b.min(x.max(y)));
            }
            (a <= b).then_some(a)
        };
        // halves: no tree is deeper than its number of items has bits
        let mut wait = [(0u32, 0f32); 64];
        let mut n = usize::from(!self.items.is_empty() && enter(0, far).is_some());
        while n > 0 {
            n -= 1;
            let (i, from) = wait[n];
            if from > far {
                continue;
            }
            let x = &self.nodes[i as usize];
            if x.n > 0 {
                (x.a..x.a + x.n).for_each(|k| far = item(k as usize, far));
                continue;
            }
            let mut push = |i: u32, a: Option<f32>| {
                if let Some(a) = a {
                    wait[n] = (i, a);
                    n += 1;
                }
            };
            let (a, b) = (enter(x.a, far), enter(x.a + 1, far));
            if a.is_some_and(|a| b.is_some_and(|b| a < b)) {
                push(x.a + 1, b);
                push(x.a, a);
            } else {
                push(x.a, a);
                push(x.a + 1, b);
            }
        }
    }
}

/// Where a ray meets a triangle before `far`, and whether that is its back.
fn meets(t: &[V3; 3], o: V3, d: V3, far: f32) -> Option<(f32, bool)> {
    let (e, f) = (sub(t[1], t[0]), sub(t[2], t[0]));
    let p = cross(d, f);
    let det = dot(e, p);
    if det == 0.0 {
        return None;
    }
    let s = sub(o, t[0]);
    let q = cross(s, e);
    let (u, v, at) = (dot(s, p) / det, dot(d, q) / det, dot(f, q) / det);
    (u >= -1e-6 && v >= -1e-6 && u + v <= 1.000_002 && at > 0.0 && at < far).then_some((at, det < 0.0))
}

/// A thing that may throw shade.
pub(crate) struct Thing<'a> {
    /// Things with the same number have the same mesh.
    pub shape: usize,
    pub d: &'a MeshData,
    pub at: &'a Mat4,
    /// For every part of the mesh how much of it is there: 0 lets all light through, leaves on a cut out picture some of it.
    pub solid: Vec<f32>,
}

/// The triangles of a mesh in the order of the tree, each with its part.
struct Shape {
    tree: Tree,
    tris: Vec<([V3; 3], u32)>,
    /// It has an outside: at every edge two triangles meet.
    closed: bool,
}

fn closed(tris: &[([V3; 3], u32)]) -> bool {
    let mut edges: HashMap<[[u32; 3]; 2], i32> = HashMap::new();
    for (t, _) in tris {
        let t = t.map(|p| p.map(|x| (x + 0.0).to_bits()));
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *edges.entry([a.min(b), a.max(b)]).or_default() += if a < b { 1 } else { -1 };
        }
    }
    edges.values().all(|n| *n == 0)
}

struct Put {
    shape: usize,
    /// From the world into its own axes.
    back: M34,
    solid: Vec<f32>,
    /// Other things are in it, so its walls are those of a room.
    room: bool,
}

/// Everything that throws shade, in groups that know nothing of each other.
pub(crate) struct World {
    shapes: HashMap<usize, Shape>,
    things: Vec<Put>,
    groups: Vec<(Tree, Vec<u32>)>,
    reach: f32,
}

impl World {
    /// `groups` are the numbers of the things that stand together, `whole` is how large all of it is, metres.
    pub fn new(things: Vec<Thing>, groups: &[Vec<usize>], whole: f64) -> World {
        let mut first: HashMap<usize, &MeshData> = HashMap::new();
        things.iter().for_each(|t| _ = first.insert(t.shape, t.d));
        let shape = |(k, d): (usize, &MeshData)| {
            let all = d.prims.iter().enumerate().flat_map(|(i, p)| {
                p.indices.as_chunks::<3>().0.iter().map(move |t| (t.map(|v| p.positions[v as usize]), i as u32))
            });
            let all: Vec<([V3; 3], u32)> = all.collect();
            let tree = Tree::new(&all.iter().map(|t| bounds(t.0.into_iter())).collect::<Vec<_>>());
            (k, Shape { closed: closed(&all), tris: tree.items.iter().map(|i| all[*i as usize]).collect(), tree })
        };
        let shapes: HashMap<usize, Shape> = first.into_par_iter().map(shape).collect();
        let boxes: Vec<Bounds> = things.par_iter()
            .map(|t| {
                let m = m34(t.at);
                bounds(t.d.prims.iter().flat_map(|p| &p.positions).map(|p| point(&m, *p)))
            })
            .collect();
        let reach = REACH.min(whole / 2.0).max(1e-4) as f32;
        let holds = |a: &Bounds, b: &Bounds| (0..3).all(|k| a[0][k] < b[0][k] && b[1][k] < a[1][k]);
        let wide = |a: &Bounds| (0..3).all(|k| a[1][k] - a[0][k] > reach);
        let mut room = vec![false; things.len()];
        for of in groups {
            let on: Vec<usize> = of.par_iter().copied().filter(|a| wide(&boxes[*a]) && of.iter().any(|b| holds(&boxes[*a], &boxes[*b]))).collect();
            on.into_iter().for_each(|i| room[i] = true);
        }
        let groups = groups.par_iter()
            .map(|of| {
                let of: Vec<u32> = of.iter().filter(|i| things[**i].solid.iter().any(|s| *s > 0.0)).map(|i| *i as u32).collect();
                let tree = Tree::new(&of.iter().map(|i| boxes[*i as usize]).collect::<Vec<_>>());
                let of = tree.items.iter().map(|i| of[*i as usize]).collect();
                (tree, of)
            })
            .collect();
        let put = |(t, room): (Thing, bool)| Put {
            shape: t.shape,
            // what is flat like a disc has no way back, and next to nothing that throws shade
            back: math::mat4_affine_inverse(t.at).map_or([[0.0; 4]; 3], |m| m34(&m)),
            solid: t.solid,
            room,
        };
        World { shapes, things: things.into_iter().zip(room).map(put).collect(), groups, reach }
    }

    /// How far a ray of a group gets before `far`, and whether it sees the back of something solid there. `dice`, a number from 0
    /// to 1, decides on what is there only in part.
    fn hit(&self, group: usize, o: V3, d: V3, far: f32, dice: f32) -> Option<(f32, bool)> {
        let (tree, of) = &self.groups[group];
        let mut best = None;
        tree.walk(o, d, far, |i, mut far| {
            let t = &self.things[of[i] as usize];
            let (o, d) = (point(&t.back, o), turn(&t.back, d));
            let s = &self.shapes[&t.shape];
            s.tree.walk(o, d, far, |k, f| {
                let (tri, part) = &s.tris[k];
                let solid = t.solid.get(*part as usize).copied().unwrap_or(1.0);
                if let Some((at, back)) = meets(tri, o, d, f).filter(|_| solid >= 1.0 || (dice + k as f32 * 0.618_034).fract() < solid) {
                    best = Some((at, back && solid >= 1.0 && !t.room));
                    far = at;
                }
                far
            });
            far
        });
        best
    }

    /// Ray `k` of texel `x`, `y` round a normal, by the cosine.
    fn way(n: V3, [x, y]: [usize; 2], k: usize) -> V3 {
        const ALL: f32 = (RAYS * SIDE * SIDE) as f32;
        const ORDER: [usize; SIDE * SIDE] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
        let i = (k * SIDE * SIDE + ORDER[y % SIDE * SIDE + x % SIDE]) as f32;
        let (u, turn) = ((i + 0.5) / ALL, (i * 0.618_034).fract() * std::f32::consts::TAU);
        let (s, c) = turn.sin_cos();
        let a = norm(cross(if n[0].abs() < 0.7 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }, n));
        let b = cross(n, a);
        add(add(mul(a, u.sqrt() * c), mul(b, u.sqrt() * s)), mul(n, (1.0 - u).sqrt()))
    }

    /// The share of the light from all around that gets to a place, and whether the place is inside something.
    fn open(&self, group: usize, p: V3, n: V3, xy: [usize; 2]) -> (f32, bool) {
        let o = add(p, mul(n, self.near()));
        let ray = |k: usize| self.hit(group, o, World::way(n, xy, k), self.reach, World::dice(k, xy));
        let lost = (0..RAYS).filter_map(ray).map(|(t, _)| {
            let t = t / self.reach;
            (1.0 - t * t).powi(2)
        });
        (1.0 - lost.sum::<f32>() / RAYS as f32, self.inside(group, p, n, xy))
    }

    /// Has a thing an outside that one looks at? A room is seen from within.
    fn outside(&self, thing: usize) -> bool {
        let t = &self.things[thing];
        !t.room && self.shapes[&t.shape].closed
    }

    /// Is a place inside something? `n` is its normal.
    fn inside(&self, group: usize, p: V3, n: V3, xy: [usize; 2]) -> bool {
        let o = add(p, mul(n, self.near()));
        let back = |k: usize| self.hit(group, o, World::way(n, xy, k), f32::MAX, World::dice(k, xy)).is_some_and(|h| h.1);
        (0..LOOKS).filter(|k| !back(k * (RAYS / LOOKS))).nth(OTHER).is_none()
    }

    /// So far before a surface its rays begin: a millimetre, less in a scene that is tiny.
    pub fn near(&self) -> f32 {
        self.reach / REACH as f32 * 0.001
    }

    fn dice(k: usize, [x, y]: [usize; 2]) -> f32 {
        (k as f32 + 0.5) * 0.754_877_7 + (x * 7 + y * 13) as f32 * 0.569_840_3
    }
}

// ---------------------------------------------------------------- the layout

/// A part of a mesh that gets a place on the picture: its group, where it stands, and its triangles.
pub(crate) struct On<'a> {
    pub group: usize,
    pub at: Mat4,
    pub d: &'a PrimData,
    /// The thing each triangle belongs to, and the material of all of them.
    pub from: &'a [u32],
    pub mat: usize,
}

/// Where every triangle lies on the picture.
struct Layout {
    n: usize,
    dense: f64,
    uv: Vec<Vec<uv::Laid>>,
    /// The triangle on each texel, counted over all parts.
    map: Vec<u32>,
}

impl Layout {
    fn new(all: &[(Vec<[u32; 3]>, Vec<V3>)], dense: f64, tex: usize) -> Layout {
        let area = |(tris, at): &(Vec<[u32; 3]>, Vec<V3>)| {
            let one = |t: &[u32; 3]| {
                let t = t.map(|i| at[i as usize]);
                f64::from(len(cross(sub(t[1], t[0]), sub(t[2], t[0])))) * 0.5
            };
            tris.iter().map(one).sum::<f64>()
        };
        let need = (all.par_iter().map(area).sum::<f64>() / 0.65).sqrt() * dense;
        let n = round(need, tex);
        // a little denser than fits, so that it fills the square
        let start = (dense * n as f64 / need.max(1e-9) * 1.3).min(dense);
        let (uv, k) = uv::together(all, start as f32, FREE, n);
        let mut map = vec![NONE; n * n];
        fill(uv.iter().flatten().map(|u| &u.0), n, &mut map);
        Layout { n, dense: f64::from(k), uv, map }
    }
}

/// Gives every texel the number of the triangle under its middle, or else of one that touches it.
pub(crate) fn fill<'a>(uv: impl Iterator<Item = &'a [Uv; 3]> + Clone, n: usize, map: &mut [u32]) {
    for (i, u) in uv.clone().enumerate() {
        cover(u, n, |x, y| map[(y % n) * n + x % n] = i as u32);
    }
    for (i, u) in uv.enumerate() {
        touch(u, n, |x, y| {
            let t = &mut map[y * n + x];
            *t = if *t == NONE { i as u32 } else { *t };
        });
    }
}

/// The texels of a picture and the places in the world they lie on.
struct Places<'a> {
    on: &'a [On<'a>],
    /// Triangles and corners of every part in the world.
    all: Vec<(Vec<[u32; 3]>, Vec<V3>)>,
    /// The part of each triangle, and its number there.
    of: Vec<(u32, u32)>,
    lay: Layout,
}

impl<'a> Places<'a> {
    fn new(on: &'a [On<'a>], dense: f64, tex: usize) -> Places<'a> {
        let there = |o: &On| {
            let m = m34(&o.at);
            (o.d.indices.as_chunks::<3>().0.to_vec(), o.d.positions.iter().map(|p| point(&m, *p)).collect::<Vec<V3>>())
        };
        let all: Vec<_> = on.par_iter().map(there).collect();
        let lay = Layout::new(&all, dense, tex);
        let of = all.iter().enumerate().flat_map(|(i, a)| (0..a.0.len() as u32).map(move |t| (i as u32, t))).collect();
        Places { on, all, of, lay }
    }

    /// The part and the triangle on texel `i`.
    fn part(&self, i: usize) -> Option<(usize, usize)> {
        let (p, t) = *self.of.get(self.lay.map[i] as usize)?;
        Some((p as usize, t as usize))
    }

    fn pieces(&self) -> Vec<u32> {
        (0..self.lay.map.len()).into_par_iter().map(|i| self.part(i).map_or(NONE, |(p, t)| self.lay.uv[p][t].1)).collect()
    }

    /// How far a point of the picture is from a triangle, in texels.
    fn far(&self, (p, t): (usize, usize), at: [f32; 2]) -> f32 {
        let u = self.lay.uv[p][t].0.map(|u| u.map(|x| x * self.lay.n as f32));
        let w = nearest(&u, at);
        (0..2).map(|k| (u[0][k] * w[0] + u[1][k] * w[1] + u[2][k] * w[2] - at[k]).powi(2)).sum()
    }

    /// The place on a triangle under it, or the next one if it lies beside that, and where the triangle faces.
    fn place(&self, (p, t): (usize, usize), at: [f32; 2]) -> (V3, V3) {
        let (tris, points) = &self.all[p];
        let u = self.lay.uv[p][t].0.map(|u| u.map(|x| x * self.lay.n as f32));
        let mut w = nearest(&u, at);
        if w.iter().any(|w| *w <= 0.0) {
            // on the very edge a ray would run along the surface that meets it there, and miss it: a tenth of a texel inwards
            let far = [0, 1].map(|k| (u[0][k] + u[1][k] + u[2][k]) / 3.0 - (u[0][k] * w[0] + u[1][k] * w[1] + u[2][k] * w[2]));
            let s = (0.1 / far[0].hypot(far[1]).max(1e-9)).min(0.5);
            w = w.map(|w| w + (1.0 / 3.0 - w) * s);
        }
        (blend(&tris[t].map(|i| points[i as usize]), w), facing(&self.on[p], tris[t], points))
    }
}

/// What lies on the parts of a mesh and goes into its pictures.
#[derive(Clone, Copy)]
pub(crate) enum Under<'a> {
    Shade(&'a Shade),
    Light(&'a Light),
}

impl Under<'_> {
    pub fn uv(&self) -> &[Vec<uv::Laid>] {
        match self {
            Under::Shade(s) => &s.uv,
            Under::Light(l) => &l.uv,
        }
    }

    pub fn dense(&self) -> f64 {
        match self {
            Under::Shade(s) => s.dense,
            Under::Light(l) => l.dense,
        }
    }
}

/// The finished picture and the layout of the parts on it.
pub(crate) struct Shade {
    pub n: usize,
    /// Texels a metre.
    pub dense: f64,
    pub px: Vec<u8>,
    pub uv: Vec<Vec<uv::Laid>>,
    /// Texels on which a piece lies.
    on: Vec<bool>,
}

impl Shade {
    pub fn new(world: &World, on: &[On], tex: usize) -> Shade {
        let of = Places::new(on, FINE / f64::from(world.reach), tex);
        let n = of.lay.n;
        let look = |i: usize| -> (f32, bool) {
            let Some(t) = of.part(i) else { return (1.0, false) };
            let xy = [i % n, i / n];
            let (p, up) = of.place(t, xy.map(|x| x as f32 + 0.5));
            world.open(on[t.0].group, p, up, xy)
        };
        let (mut v, inside): (Vec<f32>, Vec<bool>) = (0..n * n).into_par_iter().with_min_len(256).map(look).unzip();
        let piece = of.pieces();
        // a piece that is nowhere free keeps what it has
        let pieces = piece.iter().filter(|p| **p != NONE).max().map_or(0, |p| *p as usize + 1);
        let mut free = vec![false; pieces];
        (0..n * n).filter(|i| piece[*i] != NONE && !inside[*i]).for_each(|i| free[piece[i] as usize] = true);
        let mut good: Vec<bool> = (0..n * n).map(|i| piece[i] != NONE && !(inside[i] && free[piece[i] as usize])).collect();
        v = soft(&v, &piece, &good, n);
        // what is inside something takes over from beside it
        spread(&mut v, &mut good, n, n, |a, b| piece[a] == piece[b]);
        let on = piece.iter().map(|p| *p != NONE).collect();
        let mut s = Shade { n, dense: of.lay.dense, px: v.into_iter().map(byte).collect(), uv: of.lay.uv, on };
        s.grow();
        s
    }

    /// What is on the pieces goes on a little over their edges, and the rest gets the mean.
    pub fn grow(&mut self) {
        let (sum, all) = self.px.iter().zip(&self.on).filter(|x| *x.1).fold((0, 0), |s, x| (s.0 + usize::from(*x.0), s.1 + 1));
        grow(&mut self.px, self.on.clone(), self.n, (sum / all.max(1)) as u8);
    }

    /// Between the four texels round a place.
    pub fn at(&self, uv: Uv) -> f32 {
        between(self.n, uv, |i| [f32::from(self.px[i]) / 255.0])[0]
    }
}

/// Between the four texels round a place.
fn between<const N: usize>(n: usize, uv: Uv, get: impl Fn(usize) -> [f32; N]) -> [f32; N] {
    let [x, y] = uv.map(|x| (x * n as f32 - 0.5).clamp(0.0, n as f32 - 1.0));
    let (i, j, s, t) = (x as usize, y as usize, x.fract(), y.fract());
    let four = [(0, 0, (1.0 - s) * (1.0 - t)), (1, 0, s * (1.0 - t)), (0, 1, (1.0 - s) * t), (1, 1, s * t)];
    let four = four.map(|(a, b, w)| (get((j + b).min(n - 1) * n + (i + a).min(n - 1)), w));
    from_fn(|k| four.iter().map(|(v, w)| v[k] * w).sum())
}

/// What is `on` goes on a little over its edges, and the rest gets `rest`.
fn grow<T: Copy>(px: &mut [T], mut on: Vec<bool>, n: usize, rest: T) {
    spread(px, &mut on, n, 8, |_, _| true);
    px.iter_mut().zip(on).filter(|x| !x.1).for_each(|x| *x.0 = rest);
}

// ---------------------------------------------------------------- the whole light

/// Rays that look straight at a surface, each from close before it: one for every corner of the texels of a picture `n` wide,
/// `n + 1` in a row, from its top left. A texel is seen by the rays between its four corners.
pub struct Beams {
    pub n: usize,
    /// Where it begins and where it goes; nowhere: nothing is seen there.
    pub rays: Vec<[V3; 2]>,
}

/// What came back along [`Beams`].
pub struct Seen {
    /// For every texel its colour, linear, and the variance that is left in its brightness.
    pub px: Vec<(V3, f32)>,
    /// How the scene shows a colour, through its exposure and its look: 0 to 1, as a picture stores it.
    pub show: Box<dyn Fn(V3) -> V3 + Send + Sync>,
}

/// The light on all that stands still, and the layout of the parts on it.
pub(crate) struct Light {
    pub n: usize,
    /// Texels a metre.
    pub dense: f64,
    px: Vec<V3>,
    pub uv: Vec<Vec<uv::Laid>>,
    show: Box<dyn Fn(V3) -> V3 + Send + Sync>,
}

/// The colour and the glow of a thing with a material, by the numbers of both, while the light on it is worked out.
pub(crate) type Matt = HashMap<(u32, usize), [V3; 2]>;

fn bright(c: V3) -> f32 {
    dot(c, [0.2126, 0.7152, 0.0722])
}

impl Light {
    /// `eye`: from where one looks at what has no outside.
    pub fn new(world: &World, on: &[On], eye: Option<V3>, matt: &Matt, tex: usize, look: impl FnOnce(&Beams) -> Result<Seen, String>) -> Result<Light, String> {
        let of = Places::new(on, FINE / f64::from(world.reach), tex);
        let n = of.lay.n;
        let piece = of.pieces();
        let place = |t: (usize, usize), at: [f32; 2]| {
            let (p, up) = of.place(t, at);
            let away = eye.is_some_and(|e| dot(sub(e, p), up) < 0.0) && !world.outside(on[t.0].from[t.1] as usize);
            (p, if away { mul(up, -1.0) } else { up })
        };
        let corner = |i: usize| -> Option<(u32, V3, V3)> {
            let (x, y) = (i % (n + 1), i / (n + 1));
            let round = [(x, y), (x.wrapping_sub(1), y), (x, y.wrapping_sub(1)), (x.wrapping_sub(1), y.wrapping_sub(1))];
            let round = round.into_iter().filter(|p| p.0 < n && p.1 < n).map(|p| p.1 * n + p.0).filter(|i| piece[*i] != NONE);
            let at = [x as f32, y as f32];
            // two pieces that touch have no corner in common: what lies between their places is neither
            let mut mine = NONE;
            let mut best: Option<((usize, usize), f32)> = None;
            for i in round {
                if mine != NONE && mine != piece[i] {
                    return None;
                }
                mine = piece[i];
                let Some(t) = of.part(i) else { continue };
                let far = of.far(t, at);
                if best.is_none_or(|b| far < b.1) {
                    best = Some((t, far));
                }
            }
            let (p, up) = place(best?.0, at);
            Some((mine, p, up))
        };
        let corners: Vec<Option<(u32, V3, V3)>> = (0..(n + 1) * (n + 1)).into_par_iter().map(corner).collect();
        // what looks from between two corners looks from the line between them: on a thin post that runs inside it, unless it begins higher
        let ray = |i: usize| -> [V3; 2] {
            let Some((mine, p, up)) = corners[i] else { return [[0.0; 3]; 2] };
            let (x, y) = (i % (n + 1), i / (n + 1));
            let round = (0..9).map(|k| (x + k % 3, y + k / 3)).filter(|q| (1..=n + 1).contains(&q.0) && (1..=n + 1).contains(&q.1));
            let on = round.filter_map(|(x, y)| corners[(y - 1) * (n + 1) + x - 1]).filter(|q| q.0 == mine);
            let low = on.map(|q| dot(sub(p, q.1), up)).fold(0.0, f32::max);
            [add(p, mul(up, world.near() + low * 0.5)), mul(up, -1.0)]
        };
        let beams = Beams { n, rays: (0..(n + 1) * (n + 1)).into_par_iter().map(ray).collect() };
        let seen = look(&beams)?;
        if seen.px.len() != n * n {
            return Err("the light does not fit its picture".into());
        }
        let lies: Vec<[V3; 2]> = (0..n * n).into_par_iter()
            .map(|i| of.part(i).map_or([[0.0; 3]; 2], |t| place(t, [i % n, i / n].map(|x| x as f32 + 0.5)).into()))
            .collect();
        let light = |i: usize| -> ((V3, f32), bool) {
            let Some(t) = of.part(i) else { return (([0.0; 3], 0.0), false) };
            let (x, y) = (i % n, i / n);
            let four = [0, 1, n + 1, n + 2].iter().all(|k| beams.rays[y * (n + 1) + x + k][1] != [0.0; 3]);
            let (c, var) = seen.px[i];
            let Some([base, glow]) = matt.get(&(on[t.0].from[t.1], on[t.0].mat)).filter(|_| four && c.iter().all(|v| v.is_finite())) else {
                return (([0.0; 3], 0.0), false);
            };
            let [p, up] = lies[i];
            let l = from_fn(|k| ((c[k] - glow[k]) / base[k]).max(0.0));
            ((l, var / bright(*base).powi(2)), !world.inside(on[t.0].group, p, up, [x, y]))
        };
        let (v, mut good): (Vec<(V3, f32)>, Vec<bool>) = (0..n * n).into_par_iter().with_min_len(256).map(light).unzip();
        let mut px = smooth(v, &piece, &good, &lies, n);
        meet(&mut px, &piece, &good, &lies, n, 1.0 / of.lay.dense as f32);
        spread(&mut px, &mut good, n, n, |a, b| piece[a] == piece[b]);
        // what is nowhere free is seen by nobody, or too small for a texel of its own
        let (sum, all) = px.iter().zip(&good).filter(|x| *x.1).fold(([0.0f64; 3], 0.0), |(s, n), x| (from_fn(|k| s[k] + f64::from(x.0[k])), n + 1.0));
        grow(&mut px, good, n, sum.map(|s| (s / f64::max(all, 1.0)) as f32));
        Ok(Light { n, dense: of.lay.dense, px, uv: of.lay.uv, show: seen.show })
    }

    /// What one sees at a place of a surface with this colour and glow, linear.
    pub fn on(&self, uv: Uv, base: V3, glow: V3) -> V3 {
        let l = between(self.n, uv, |i| self.px[i]);
        (self.show)(from_fn(|k| base[k] * l[k] + glow[k])).map(linear)
    }
}

/// Pieces that meet in the world have the same light there: half of what they differ by comes on top of each, less and less inwards.
fn meet(px: &mut [V3], piece: &[u32], good: &[bool], lies: &[[V3; 2]], n: usize, texel: f32) {
    const IN: usize = 6;
    let edge = |i: &usize| {
        let (x, y) = (i % n, i / n);
        good[*i] && (x == 0 || y == 0 || x + 1 == n || y + 1 == n || [i - 1, i + 1, i - n, i + n].iter().any(|j| piece[*j] != piece[*i]))
    };
    let edges: Vec<usize> = (0..n * n).filter(edge).collect();
    let wide = 1.5 * texel;
    let cell = |p: V3| p.map(|x| (x / wide).floor() as i32);
    let mut by: HashMap<[i32; 3], Vec<usize>> = HashMap::new();
    for i in &edges {
        by.entry(cell(lies[*i][0])).or_default().push(*i);
    }
    // where three pieces meet once is not enough
    for _ in 0..4 {
        let off = |i: &usize| -> Option<(usize, V3)> {
            let ([p, up], c) = (lies[*i], cell(lies[*i][0]));
            let (mut s, mut all) = ([0.0; 3], 0.0);
            for k in 0..27 {
                for j in by.get(&[c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1]).into_iter().flatten().filter(|j| piece[**j] != piece[*i]) {
                    let w = 1.0 - len(sub(lies[*j][0], p)) / wide;
                    if w > 0.0 && dot(lies[*j][1], up) > 0.8 {
                        (s, all) = (add(s, mul(px[*j], w)), all + w);
                    }
                }
            }
            (all > 0.0).then(|| (*i, mul(sub(mul(s, 1.0 / all), px[*i]), 0.5)))
        };
        let offs: HashMap<usize, V3> = edges.par_iter().filter_map(off).collect();
        // what each texel near such an edge gets: mostly from the nearest places on it
        let mut sums: HashMap<usize, (V3, f32, f32)> = HashMap::new();
        for (i, c) in edges.iter().filter_map(|i| Some((*i, *offs.get(i)?))) {
            let (x, y) = (i % n, i / n);
            for (a, b) in (y.saturating_sub(IN)..=(y + IN).min(n - 1)).flat_map(|b| (x.saturating_sub(IN)..=(x + IN).min(n - 1)).map(move |a| (a, b))) {
                let (j, far) = (b * n + a, (a.abs_diff(x) as f32).hypot(b.abs_diff(y) as f32));
                if good[j] && piece[j] == piece[i] && far <= IN as f32 {
                    let (s, w) = (sums.entry(j).or_insert(([0.0; 3], 0.0, f32::MAX)), 1.0 / (0.01 + far.powi(4)));
                    *s = (add(s.0, mul(c, w)), s.1 + w, s.2.min(far));
                }
            }
        }
        for (j, (s, w, far)) in sums {
            px[j] = add(px[j], mul(s, (1.0 - far / (IN + 1) as f32) / w)).map(|x| x.max(0.0));
        }
    }
}

/// Takes the noise out, on every piece by itself: texels that face the same way and differ by no more than a few times their noise are one.
fn smooth(v: Vec<(V3, f32)>, piece: &[u32], good: &[bool], lies: &[[V3; 2]], n: usize) -> Vec<V3> {
    const W: [f32; 3] = [0.375, 0.25, 0.0625];
    let round = |i: usize, r: i64, step: i64| {
        let (x, y) = ((i % n) as i64, (i / n) as i64);
        let all = (-r..=r).flat_map(move |b| (-r..=r).map(move |a| (a, b)));
        let all = all.map(move |(a, b)| (a, b, x + a * step, y + b * step)).filter(move |p| (0..n as i64).contains(&p.2) && (0..n as i64).contains(&p.3));
        all.map(move |(a, b, x, y)| (a, b, y as usize * n + x as usize)).filter(move |p| good[p.2] && piece[p.2] == piece[i])
    };
    // one path that finds the sun leaves a single bright texel: no brighter than the second brightest beside it
    let dim = |i: usize| {
        let (c, var) = v[i];
        let mut beside: Vec<f32> = round(i, 1, 1).filter(|p| p.2 != i).map(|p| bright(v[p.2].0)).collect();
        beside.sort_by(|a, b| b.total_cmp(a));
        let by = beside.get(1).filter(|m| good[i] && beside.len() > 4 && **m < bright(c)).map_or(1.0, |m| m / bright(c));
        (mul(c, by), var * by * by)
    };
    let mut v: Vec<(V3, f32)> = (0..n * n).into_par_iter().with_min_len(256).map(dim).collect();
    // the noise of a texel is known badly, that of nine well enough
    let noise: Vec<f32> = (0..n * n).into_par_iter()
        .map(|i| {
            let (s, k) = round(i, 1, 1).fold((0.0, 0.0), |s, p| (s.0 + v[p.2].1, s.1 + 1.0));
            if good[i] { s / k } else { 0.0 }
        })
        .collect();
    v.par_iter_mut().zip(noise).for_each(|(v, s)| v.1 = s);
    for step in [1, 2, 4, 8] {
        let one = |i: usize| {
            if !good[i] {
                return v[i];
            }
            let (c, var) = v[i];
            let (mut s, mut noise, mut all) = ([0.0; 3], 0.0, 0.0);
            for (a, b, j) in round(i, 2, step) {
                let off = bright(sub(v[j].0, c)).powi(2) / (16.0 * (var + v[j].1) + 1e-12);
                let same = dot(lies[i][1], lies[j][1]).max(0.0).powi(16);
                let w = W[a.unsigned_abs() as usize] * W[b.unsigned_abs() as usize] * (-off).exp() * same;
                (s, noise, all) = (add(s, mul(v[j].0, w)), noise + v[j].1 * w * w, all + w);
            }
            (mul(s, 1.0 / all), noise / (all * all))
        };
        v = (0..n * n).into_par_iter().with_min_len(256).map(one).collect();
    }
    v.into_iter().map(|v| v.0).collect()
}

/// Where a triangle faces in the world: to the side its normals are on.
fn facing(o: &On, c: [u32; 3], at: &[V3]) -> V3 {
    let flat = |p: [V3; 3]| cross(sub(p[1], p[0]), sub(p[2], p[0]));
    let up = c.iter().fold([0.0; 3], |s, i| add(s, o.d.normals[*i as usize]));
    let n = norm(flat(c.map(|i| at[i as usize])));
    let own = dot(flat(c.map(|i| o.d.positions[i as usize])), up) < 0.0;
    let m = m34(&o.at);
    let col = |k: usize| [m[0][k], m[1][k], m[2][k]];
    let mirrored = dot(cross(col(0), col(1)), col(2)) < 0.0;
    if own != mirrored { mul(n, -1.0) } else { n }
}

/// The mean over the texels round each one on the same piece, by turns so many as an even set of rays has.
fn soft(v: &[f32], piece: &[u32], good: &[bool], n: usize) -> Vec<f32> {
    const BY: [f32; SIDE + 1] = [0.5, 1.0, 1.0, 1.0, 0.5];
    let along = |v: &[(f32, f32)], step: usize| -> Vec<(f32, f32)> {
        let one = |i: usize| {
            if !good[i] {
                return (0.0, 0.0);
            }
            let line = |j: usize| if step == 1 { j / n == i / n } else { true };
            let round = (0..=SIDE).filter_map(|k| Some(((i + k * step).checked_sub(SIDE / 2 * step)?, BY[k])));
            let on = round.filter(|(j, _)| *j < n * n && line(*j) && good[*j] && piece[*j] == piece[i]);
            on.fold((0.0, 0.0), |s, (j, w)| (s.0 + v[j].0 * w, s.1 + v[j].1 * w))
        };
        (0..n * n).into_par_iter().map(one).collect()
    };
    let first: Vec<(f32, f32)> = v.iter().map(|v| (*v, 1.0)).collect();
    along(&along(&first, 1), n).iter().zip(v).map(|(s, v)| if s.1 > 0.0 { s.0 / s.1 } else { *v }).collect()
}

/// Texels that are good give what they have to those beside them that are not, `times` steps far.
fn spread<T: Copy>(v: &mut [T], good: &mut [bool], n: usize, times: usize, may: impl Fn(usize, usize) -> bool) {
    let beside = |i: usize| {
        let (x, y) = (i % n, i / n);
        [(x > 0).then(|| i - 1), (x + 1 < n).then(|| i + 1), (y > 0).then(|| i - n), (y + 1 < n).then(|| i + n)].into_iter().flatten()
    };
    let mut edge: Vec<usize> = (0..n * n).filter(|i| good[*i]).collect();
    for _ in 0..times {
        let mut next = vec![];
        for i in edge {
            for j in beside(i).filter(|j| may(i, *j)) {
                if !std::mem::replace(&mut good[j], true) {
                    v[j] = v[i];
                    next.push(j);
                }
            }
        }
        edge = next;
    }
}

/// Gives a part its places on the picture, as its first UVs if it has none: files must not begin with the second ones.
pub(crate) fn lay(d: &mut PrimData, uv: &[uv::Laid]) -> u32 {
    let mut had: HashMap<(u32, u32), u32> = HashMap::new();
    let (mut of, mut at) = (vec![], vec![]);
    let corners = d.indices.iter().zip(uv.iter().flat_map(|(u, p)| u.map(|u| (u, *p))));
    let indices = corners.map(|(i, (u, p))| {
        *had.entry((*i, p)).or_insert_with(|| {
            of.push(*i);
            at.push(u);
            of.len() as u32 - 1
        })
    });
    let indices = indices.collect();
    lod::pick(d, &of);
    d.indices = indices;
    if d.uv0.is_empty() {
        d.uv0 = at;
        return 0;
    }
    d.uv1 = at;
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tree finds what looking at every triangle finds.
    #[test]
    fn a_ray_finds_the_nearest() {
        let r = |k: usize| ((k as f32 * 0.754_877_7).fract() - 0.5) * 4.0;
        let tris: Vec<[V3; 3]> = (0..500).map(|i| {
            let p = [r(9 * i), r(9 * i + 101), r(9 * i + 202)];
            [p, add(p, [0.8, r(i) * 0.3, 0.0]), add(p, [0.0, 0.8, r(i + 7) * 0.3])]
        }).collect();
        let t = Tree::new(&tris.iter().map(|t| bounds(t.iter().copied())).collect::<Vec<_>>());
        let mut hits = 0;
        for k in 0..400 {
            let (o, d) = ([r(k), r(k + 31), r(k + 77)], norm([r(k + 5), r(k + 6), if k % 9 == 0 { 0.0 } else { r(k + 8) }]));
            let all = tris.iter().filter_map(|t| meets(t, o, d, 9.0)).map(|h| h.0).fold(9.0, f32::min);
            let mut best = 9.0;
            t.walk(o, d, 9.0, |i, far| {
                best = meets(&tris[t.items[i] as usize], o, d, far).map_or(far, |h| h.0);
                best
            });
            assert_eq!(best, all, "{k}");
            hits += usize::from(all < 9.0);
        }
        assert!(hits > 100, "{hits}");
    }
}

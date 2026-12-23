//! Real relief from the height picture of a material (`height_tex=`, `relief=`): the surface of an object is moved where
//! the camera is near enough to see it. The rest keeps the normal picture alone, and so does the shading here: the
//! mesh keeps the normals it had, the normal picture has all the slopes. Only what draws calls this, after
//! [`crate::lower()`].
use crate::displace::{Dice, Eye, Height, Point};
use crate::geom::{add, cross, dot, len, mul, sub, xform, M4, V3};
use crate::lower::{worlds, Source};
use kiln_ir::{Id, MeshData, MeshSrc, ObjKind, Object, Scene, TexSlot, TexXf};
use crate::quick::Map;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

/// The mark of a mesh that was moved here. Parts of it lie lower than the surface did: ground under it must not cover them.
pub const RAISED: &str = "kiln_raised";
/// Relief under so many pixels is not worth its triangles.
const SEEN: f32 = 3.0;
/// Most triangles all of it may add, and most objects that get it: the deepest in the picture first.
const MAX_TRIS: usize = 2_000_000;
const MAX_OBJECTS: usize = 64;
/// Most pieces of touching edges for one object.
const MAX_SEAM: usize = 400_000;
/// A result of more triangles is kept on the disk ([`Source::store`]).
const KEPT: usize = 50_000;
/// Above so many triangles the distance is measured to the corners alone.
const EXACT: usize = 20_000;

/// Loose ground lies higher at what stands in it or lies on it: metres at most, and how far out.
const HEAP: f32 = 0.04;
const HEAP_WIDE: f32 = 0.25;
/// So many copies of a mesh are strewn, not placed.
const STREWN: usize = 64;

/// What became of one object.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Raised {
    pub obj: String,
    /// Metres from the lowest to the highest place.
    pub deep: f32,
    /// The same in pixels, and the metres to the camera, at the nearest place it is seen from.
    pub px: f32,
    pub dist: f32,
    /// Triangles; 0 in a [`plan`].
    pub tris: usize,
    pub ms: f64,
    /// Why it stays flat.
    pub why: Option<&'static str>,
}

/// The height picture of one material slot, as the mesh sees it.
struct Pic {
    src: String,
    xf: Option<TexXf>,
    /// Metres from black to white.
    deep: f32,
    /// Its graph lays the picture out (`relief = ..`).
    graph: bool,
}

/// Where a surface ends or turns sharply, in the world.
#[derive(Default)]
struct Sharp {
    /// Each edge, and the piece it belongs to: what hangs together.
    edges: Vec<([V3; 2], usize)>,
    /// The boxes around the pieces.
    pieces: Vec<[V3; 2]>,
}

type Box3 = [V3; 2];

fn holds(b: &Box3, q: V3, slack: f32) -> bool {
    (0..3).all(|k| q[k] >= b[0][k] - slack && q[k] <= b[1][k] + slack)
}

fn around(b: Option<Box3>, q: V3) -> Box3 {
    let [lo, hi] = b.unwrap_or([q, q]);
    [[0, 1, 2].map(|k| lo[k].min(q[k])), [0, 1, 2].map(|k| hi[k].max(q[k]))]
}

impl Sharp {
    fn new(d: &MeshData, world: &M4) -> Sharp {
        let all: Vec<Vec<V3>> = d.prims.iter().map(|p| if p.mode == 4 { p.positions.iter().map(|q| xform(world, *q)).collect() } else { vec![] }).collect();
        let Some(size) = all.iter().flatten().fold(None, |b, q| Some(around(b, *q))) else { return Sharp::default() };
        let one = (f64::from(len(sub(size[1], size[0]))) * 1e-5).max(1e-9);
        let (mut ids, mut at) = (Map::default(), vec![]);
        // how many triangles an edge has, the way the first one looks, and whether it turns sharply there
        let mut edges: Map<[u32; 2], (u32, V3, bool)> = Map::default();
        for (p, all) in d.prims.iter().zip(&all) {
            let mut id = |q: &V3| {
                *ids.entry(q.map(|x| (f64::from(x) / one).round() as i64)).or_insert_with(|| {
                    at.push(*q);
                    at.len() as u32 - 1
                })
            };
            let v: Vec<u32> = all.iter().map(&mut id).collect();
            let n = v.len() as u32;
            let flat: Vec<u32> = if p.indices.is_empty() { (0..n).collect() } else { p.indices.clone() };
            for t in flat.as_chunks::<3>().0.iter().filter(|t| t.iter().all(|i| *i < n)) {
                let t = t.map(|i| v[i as usize]);
                let q = t.map(|i| at[i as usize]);
                let way = cross(sub(q[1], q[0]), sub(q[2], q[0]));
                let l = len(way);
                if l <= 0.0 {
                    continue;
                }
                let way = mul(way, 1.0 / l);
                for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    let e = edges.entry([a.min(b), a.max(b)]).or_insert((0, way, false));
                    e.0 += 1;
                    e.2 |= dot(e.1, way) < 0.5;
                }
            }
        }
        let mut root: Vec<u32> = (0..at.len() as u32).collect();
        let find = |root: &mut Vec<u32>, mut i: u32| {
            while root[i as usize] != i {
                root[i as usize] = root[root[i as usize] as usize];
                i = root[i as usize];
            }
            i
        };
        for [a, b] in edges.keys() {
            let (a, b) = (find(&mut root, *a), find(&mut root, *b));
            root[a as usize] = b;
        }
        let (mut nr, mut pieces) = (Map::default(), vec![]);
        for (i, q) in at.iter().enumerate() {
            let k = *nr.entry(find(&mut root, i as u32)).or_insert(pieces.len());
            match pieces.get_mut(k) {
                Some(b) => *b = around(Some(*b), *q),
                None => pieces.push([*q, *q]),
            }
        }
        let mut keys: Vec<[u32; 2]> = edges.iter().filter(|(_, e)| e.0 != 2 || e.2).map(|(k, _)| *k).collect();
        keys.sort_unstable();
        let edges = keys.into_iter().map(|e| (e.map(|i| at[i as usize]), nr[&find(&mut root, e[0])])).collect();
        Sharp { edges, pieces }
    }
}

/// The edges at which something touches a surface: its own where another thing is, those of others that stand on it. Relief
/// ends there. Most of it goes in, so two pieces of a wall would leave a gap between them, and a post would hang in the air.
struct Seams {
    wide: f32,
    edges: Vec<Box3>,
    /// How wide the thing with the edge is, metres.
    size: Vec<f32>,
    near: Map<[i32; 3], Vec<u32>>,
}

impl Seams {
    fn new(own: &Sharp, others: &[&Sharp], wide: f32, slack: f32) -> Seams {
        let mut o = Seams { wide, edges: vec![], size: vec![], near: Map::default() };
        let size = |b: &Box3| (b[1][0] - b[0][0]).max(b[1][1] - b[0][1]);
        // so many pieces are a hedge, not a wall
        if own.pieces.len() <= 256 {
            for (e, me) in &own.edges {
                let mates = own.pieces.iter().enumerate().filter(|(k, _)| k != me).map(|x| x.1);
                let all: Vec<Box3> = mates.chain(others.iter().flat_map(|s| &s.pieces)).copied().collect();
                o.put(*e, size(&own.pieces[*me]), &|q| all.iter().any(|b| holds(b, q, slack)));
            }
        }
        for s in others {
            for (e, k) in &s.edges {
                o.put(*e, size(&s.pieces[*k]), &|q| own.pieces.iter().any(|b| holds(b, q, slack)));
            }
        }
        o
    }

    /// Take the parts of an edge that `touch`.
    fn put(&mut self, [a, b]: Box3, size: f32, touch: &dyn Fn(V3) -> bool) {
        let n = (len(sub(b, a)) / self.wide).ceil().clamp(1.0, 1e5) as usize;
        if self.edges.len() + n > MAX_SEAM {
            return;
        }
        let mut last = None;
        for i in 0..=n {
            let q = add(a, mul(sub(b, a), i as f32 / n as f32));
            if !touch(q) {
                last = None;
                continue;
            }
            let from = last.replace(q).unwrap_or(q);
            let id = self.edges.len() as u32;
            self.edges.push([from, q]);
            self.size.push(size);
            let c = self.cell(q);
            for k in 0..27 {
                self.near.entry([c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1]).or_default().push(id);
            }
        }
    }

    fn cell(&self, p: V3) -> [i32; 3] {
        p.map(|x| (x / (2.0 * self.wide)).floor() as i32)
    }

    /// No edge is in reach at `p` nor `by` metres beside it.
    fn none(&self, p: V3, by: f32) -> bool {
        let c = self.cell(p);
        let same = [[by, 0.0], [-by, 0.0], [0.0, by], [0.0, -by]].iter().all(|b| self.cell([p[0] + b[0], p[1] + b[1], p[2]]) == c);
        same && !self.near.contains_key(&c)
    }

    /// Metres to the nearest such edge, if it is in reach, and the size of the thing there.
    fn gap(&self, p: V3) -> (f32, f32) {
        let far = |e: &u32| {
            let [a, b] = self.edges[*e as usize];
            let v = sub(b, a);
            let q = add(a, mul(v, (dot(sub(p, a), v) / dot(v, v).max(1e-20)).clamp(0.0, 1.0)));
            (len(sub(q, p)), self.size[*e as usize])
        };
        let all = self.near.get(&self.cell(p)).into_iter().flatten().map(far);
        all.fold((f32::MAX, 0.0), |a, b| if b.0 < a.0 { b } else { a })
    }

    /// 0 on such an edge, 1 from `wide` metres on.
    fn ease(&self, p: V3) -> f32 {
        let t = (self.gap(p).0 / self.wide).min(1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// How much higher loose ground lies here: earth at the foot of a wall, over the border of a path. Uneven, so the border
    /// is no line, and lower at small things. `most` metres.
    fn heap(&self, p: V3, most: f32) -> f32 {
        let (d, size) = self.gap(p);
        if d >= self.wide {
            return 0.0;
        }
        let n = |k: f32, z: f32| crate::more::perlin([p[0] * k, p[1] * k, z]);
        let wide = self.wide * (0.7 + 0.8 * n(2.3, 0.5)).clamp(0.25, 1.0);
        let t = (1.0 - d / wide).max(0.0);
        most * size.clamp(0.0, 1.0) * t * t * (3.0 - 2.0 * t) * (0.8 + 0.7 * n(3.1, 7.5) + 0.35 * n(11.0, 3.5)).clamp(0.0, 1.0)
    }
}

/// Lean the normals of level ground with its heaps: the normal picture does not know them.
/// `flat`: nothing is there, nor a centimetre beside it.
fn lean(d: &mut MeshData, world: &M4, high: &(dyn Fn(V3) -> f32 + Sync), flat: &(dyn Fn(V3) -> bool + Sync)) {
    let o = xform(world, [0.0; 3]);
    let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|a| sub(xform(world, a), o));
    for p in &mut d.prims {
        p.positions.par_iter().zip(&mut p.normals).with_min_len(1024).for_each(|(q, n)| {
            let q = xform(world, *q);
            if flat(q) {
                return;
            }
            let at = |x: f32, y: f32| high([q[0] + x, q[1] + y, q[2]]);
            let slope = [at(0.01, 0.0) - at(-0.01, 0.0), at(0.0, 0.01) - at(0.0, -0.01)].map(|h| h / 0.02);
            if slope != [0.0; 2] {
                let w = axes.map(|a| dot(a, [-slope[0], -slope[1], 1.0]));
                *n = mul(w, 1.0 / len(w).max(1e-20));
            }
        });
    }
}

/// What stands still and may touch one of the jobs, by the number of its object.
fn neighbours(s: &Scene, load: &mut dyn Source, all: &[Job], world: &Map<Id, M4>) -> HashMap<usize, Sharp> {
    let on: Vec<&Job> = all.iter().filter(|j| j.out.why.is_none()).collect();
    if on.is_empty() {
        return HashMap::new();
    }
    let boxes: Map<Id, Box3> = load.boxes(s).into_iter().collect();
    let mine: Vec<Box3> = on.iter().filter_map(|j| boxes.get(&s.objects[j.i].id).copied()).collect();
    // what moves, or hangs on something that does
    let moves: HashSet<Id> = load.moves(s);
    let on_what: Map<Id, Id> = if moves.is_empty() { Map::default() } else { s.objects.iter().filter_map(|o| Some((o.id, o.parent?))).collect() };
    let still = |o: &Object| std::iter::successors(Some(o.id), |id| on_what.get(id).copied()).take(64).all(|id| !moves.contains(&id));
    // grass and leaves on the ground are no walls
    let mut copies: Map<Id, usize> = Map::default();
    for o in &s.objects {
        if let ObjKind::Mesh(m) = &o.kind {
            *copies.entry(m.mesh).or_default() += 1;
        }
    }
    let meets = |a: &Box3, b: &Box3| (0..3).all(|k| a[0][k] <= b[1][k] + 0.01 && b[0][k] <= a[1][k] + 0.01);
    let mut some: Vec<(usize, Arc<MeshData>, M4)> = vec![];
    let mut read: Map<Id, Option<Arc<MeshData>>> = Map::default();
    for (i, x) in s.objects.iter().enumerate().filter(|(_, x)| x.visible) {
        let ObjKind::Mesh(mi) = &x.kind else { continue };
        let job = on.iter().find(|j| j.i == i);
        // a job always meets its own box
        if job.is_none() && copies[&mi.mesh] > STREWN || job.is_none() && !boxes.get(&x.id).is_some_and(|b| mine.iter().any(|m| meets(m, b))) || !still(x) {
            continue;
        }
        let data = match (job, s.mesh(mi.mesh)) {
            (Some(j), _) => Some(Arc::new(j.data.clone())),
            (None, Some(m)) => {
                let one = || match &m.src {
                    MeshSrc::Inline(d) => Some(Arc::new((**d).clone())),
                    _ => load.mesh(m).map(Arc::new),
                };
                read.entry(m.id).or_insert_with(one).clone()
            }
            _ => None,
        };
        let small = |d: &MeshData| d.prims.iter().map(|p| p.indices.len().max(p.positions.len())).sum::<usize>() < 3 * EXACT;
        let grows = |d: &MeshData| job.is_none() && d.prims.iter().any(|p| !p.sway.is_empty());
        let Some(d) = data.filter(|d| small(d) && !grows(d)) else { continue };
        some.push((i, d, world.get(&x.id).copied().unwrap_or(crate::geom::IDENT)));
        if some.len() >= 4096 {
            break;
        }
    }
    some.into_par_iter().map(|(i, d, w)| (i, Sharp::new(&d, &w))).collect()
}

struct Job {
    i: usize,
    data: MeshData,
    world: M4,
    pics: Vec<Option<Pic>>,
    eyes: Vec<Eye>,
    /// Level ground of a loose material: it heaps up at things.
    heaps: bool,
    out: Raised,
}

/// Which objects of the lowered scene `s` get real relief, and why the others do not. `own`: objects with a `disp=`.
pub fn plan(s: &Scene, load: &mut dyn Source, own: &dyn Fn(&Object) -> bool) -> Vec<Raised> {
    jobs(s, load, own).0.into_iter().map(|j| j.out).collect()
}

/// The jobs, the deepest first, and where every object is.
fn jobs(s: &Scene, load: &mut dyn Source, own: &dyn Fn(&Object) -> bool) -> (Vec<Job>, Map<Id, M4>) {
    let deep: Vec<Id> = s.materials.iter().filter(|m| m.relief > 0.0 && m.tex(TexSlot::Height).is_some()).map(|m| m.id).collect();
    let has = |m: &Id| deep.contains(m);
    if deep.is_empty() {
        return Default::default();
    }
    let world = worlds(s);
    let mut all = vec![];
    for (i, o) in s.objects.iter().enumerate().filter(|(_, o)| o.visible) {
        let ObjKind::Mesh(mi) = &o.kind else { continue };
        let mats = s.obj_mats(o);
        if !mats.iter().any(has) || own(o) {
            continue;
        }
        let mut j = Job {
            i,
            data: MeshData::default(),
            world: world.get(&o.id).copied().unwrap_or(crate::geom::IDENT),
            pics: vec![],
            eyes: vec![],
            heaps: false,
            out: Raised { obj: o.name.clone(), ..Default::default() },
        };
        j.out.why = if mi.skin.is_some() || !mi.morph.is_empty() {
            Some("it bends")
        } else {
            look(s, load, o, mi.mesh, &mats, &mut j).err()
        };
        all.push(j);
    }
    all.sort_by(|a, b| a.out.why.is_some().cmp(&b.out.why.is_some()).then(b.out.px.total_cmp(&a.out.px)));
    all.iter_mut().skip(MAX_OBJECTS).filter(|j| j.out.why.is_none()).for_each(|j| j.out.why = Some("64 others are deeper"));
    (all, world)
}

fn look(s: &Scene, load: &mut dyn Source, o: &Object, mesh: Id, mats: &[Id], j: &mut Job) -> Result<(), &'static str> {
    let m = s.mesh(mesh).ok_or("no mesh")?;
    j.data = match &m.src {
        MeshSrc::Inline(d) => (**d).clone(),
        _ => load.mesh(m).ok_or("no mesh")?,
    };
    let place = |p: &V3| xform(&j.world, *p);
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    let mut tris: Vec<[V3; 3]> = vec![];
    let (mut up, mut loose) = ([0.0f32; 2], true);
    for (k, p) in j.data.prims.iter().enumerate() {
        let m = mats.get(k).and_then(|m| s.material(*m));
        let t = m.filter(|_| p.mode == 4).and_then(|m| Some((m, m.tex(TexSlot::Height)?)));
        let Some((m, t)) = t.filter(|(m, t)| m.relief > 0.0 && t.uv == 0) else {
            j.pics.push(None);
            continue;
        };
        if p.uv0.len() != p.positions.len() {
            return Err("its mesh has no UVs");
        }
        let graph = m.graph.as_ref().is_some_and(|g| g.out("relief").is_some());
        if !graph && m.graph.as_ref().is_some_and(|g| g.out("normal").is_some()) {
            return Err("its graph sets the normal without a relief = ");
        }
        loose &= m.graph.as_ref().is_some_and(|g| g.src.contains("loose("));
        let at: Vec<V3> = p.positions.iter().map(place).collect();
        let (mut own, mut uv) = (0f64, 0f64);
        let n = at.len() as u32;
        let flat: Vec<u32> = if p.indices.is_empty() { (0..n).collect() } else { p.indices.clone() };
        for t in flat.as_chunks::<3>().0.iter().filter(|t| t.iter().all(|i| *i < n)) {
            let q = t.map(|i| at[i as usize]);
            let u = t.map(|i| p.uv0[i as usize]);
            let way = cross(sub(q[1], q[0]), sub(q[2], q[0]));
            own += f64::from(len(way));
            up = [up[0] + way[2], up[1] + len(way)];
            let (a, b) = ([u[1][0] - u[0][0], u[1][1] - u[0][1]], [u[2][0] - u[0][0], u[2][1] - u[0][1]]);
            uv += f64::from((a[0] * b[1] - a[1] * b[0]).abs());
            tris.push(q);
        }
        for q in &at {
            lo = [0, 1, 2].map(|k| lo[k].min(q[k]));
            hi = [0, 1, 2].map(|k| hi[k].max(q[k]));
        }
        let k = t.xf.map_or(1.0, |x| f64::from((x.scale[0] * x.scale[1]).abs()));
        // metres one picture covers here
        let wide = if uv * k > 1e-12 { (own / (uv * k)).sqrt() as f32 } else { 0.0 };
        let deep = wide * m.relief * m.normal_scale.max(0.0);
        j.out.deep = j.out.deep.max(deep);
        j.pics.push(Some(Pic { src: t.src.to_string(), xf: t.xf, deep, graph }));
    }
    let deep = j.out.deep;
    if deep <= 0.0 || tris.is_empty() {
        return Err("its picture has no size there");
    }
    j.heaps = loose && up[0] > 0.98 * up[1];
    let thin = [0, 1, 2].map(|k| hi[k] - lo[k]).into_iter().fold(f32::MAX, f32::min);
    if thin > 1e-4 && thin < 2.0 * deep {
        return Err("it is too thin");
    }
    j.eyes = load.eyes(s, o.id);
    if j.eyes.is_empty() {
        return Err("no camera");
    }
    let (c, r) = (mul(add(lo, hi), 0.5), len(sub(hi, lo)) * 0.5);
    let step = tris.len().div_ceil(EXACT);
    for e in j.eyes.iter().filter(|e| e.sees(c, r)) {
        let (dist, px) = if e.px < 0.0 {
            (len(sub(c, e.pos)), -e.px)
        } else {
            let near = |t: &[V3; 3]| if step == 1 { len(sub(closest(e.pos, t), e.pos)) } else { len(sub(t[0], e.pos)) };
            let d = tris.iter().step_by(step).map(near).fold(f32::MAX, f32::min).max(0.02);
            (d, e.px / d)
        };
        if deep * px > j.out.px {
            (j.out.px, j.out.dist) = (deep * px, dist);
        }
    }
    match j.out.px {
        p if p <= 0.0 => Err("the camera never looks there"),
        p if p < SEEN => Err("too far away or too shallow to see"),
        _ => Ok(()),
    }
}

/// Move the surfaces of `s` that [`plan`] picks. The height pictures leave the materials: nothing after this knows them.
pub fn raise(s: &mut Scene, load: &mut dyn Source, own: &dyn Fn(&Object) -> bool) -> Vec<Raised> {
    let (mut all, world) = jobs(s, load, own);
    let mut left = MAX_TRIS;
    let mut read: HashMap<String, Option<(Box<Height>, u64, f32)>> = HashMap::new();
    let sharp = neighbours(s, load, &all, &world);
    let store = load.store();
    for j in all.iter_mut().filter(|j| j.out.why.is_none()) {
        let t0 = Instant::now();
        for p in j.pics.iter().flatten() {
            read.entry(p.src.clone()).or_insert_with(|| {
                let (h, stamp) = load.height(s, &p.src).ok()?;
                let stay = stays(&h);
                Some((h, stamp, stay))
            });
        }
        if left < 20_000 || j.pics.iter().flatten().any(|p| read[&p.src].is_none()) {
            j.out.why = Some(if left < 20_000 { "enough triangles already" } else { "its height picture could not be read" });
            continue;
        }
        let laid = if j.pics.iter().flatten().any(|p| p.graph) {
            let Ok(h) = load.relief(s, s.objects[j.i].id, &j.data) else {
                j.out.why = Some("its graph could not be read");
                continue;
            };
            Some(h)
        } else {
            None
        };
        let mut others: Vec<(&usize, &Sharp)> = sharp.iter().filter(|x| *x.0 != j.i && sharp.contains_key(&j.i)).collect();
        others.sort_by_key(|x| x.0);
        let others: Vec<&Sharp> = others.into_iter().map(|x| x.1).collect();
        let none = Sharp::default();
        let mine = sharp.get(&j.i).unwrap_or(&none);
        let seams = Seams::new(mine, &others, j.out.deep * 0.5, j.out.deep * 0.25);
        let earth = j.heaps.then(|| Seams::new(mine, &others, HEAP_WIDE, j.out.deep * 0.25 + 0.03));
        let most = j.out.deep.min(HEAP);
        // measured on the ground: how deep the relief is at this place does not matter
        let level = j.data.prims.iter().flat_map(|p| p.positions.first()).map(|p| xform(&j.world, *p)[2]).next().unwrap_or(0.0);
        let high = |p: V3| earth.as_ref().map_or(0.0, |e| e.heap([p[0], p[1], level], most));
        let up = |p: &Point| {
            let Some(Some(pic)) = j.pics.get(p.slot) else { return 0.0 };
            let Some(Some((h, _, stay))) = read.get(&pic.src) else { return 0.0 };
            let tall = match &laid {
                Some((g, _)) if pic.graph => g(p),
                _ => h(&Point { uv: pic.xf.map_or(p.uv, |x| turned(&x, p.uv)), ..*p }),
            };
            let q = xform(&j.world, p.pos);
            (tall - stay) * pic.deep * seams.ease(q) + high(q)
        };
        let dice = Dice { px: 4.0, max: (left / 2).max(20_000), relief: Some(j.out.deep) };
        // the version of what is made here: another number whenever the same input gives another mesh
        let mut key = 0x7e11f0;
        let mut mix = |x: f32| crate::subsurf::bits(&mut key, u64::from(x.to_bits()));
        j.world.iter().flatten().for_each(|x| mix(*x));
        j.eyes.iter().for_each(|e| e.pos.into_iter().chain(e.look).chain([e.px, e.wide]).for_each(&mut mix));
        for p in &j.pics {
            let x = p.as_ref().and_then(|p| p.xf).unwrap_or(TexXf { offset: [0.0; 2], rotation: 0.0, scale: [1.0; 2] });
            [p.as_ref().map_or(0.0, |p| p.deep), x.offset[0], x.offset[1], x.rotation, x.scale[0], x.scale[1]].into_iter().for_each(&mut mix);
        }
        mix(left as f32);
        seams.edges.iter().chain(earth.iter().flat_map(|e| &e.edges)).flatten().flatten().for_each(|x| mix(*x));
        laid.iter().for_each(|l| crate::subsurf::bits(&mut key, l.1));
        j.pics.iter().flatten().for_each(|p| crate::subsurf::bits(&mut key, read[&p.src].as_ref().map_or(0, |r| r.1)));
        let key = crate::subsurf::hash(&j.data, key);
        let d = crate::subsurf::kept(key, || {
            if let Some(d) = store.as_ref().and_then(|p| crate::store::read(p, key)) {
                return (d, 0);
            }
            let mut d = crate::displace::mesh(&j.data, &j.world, &j.eyes, dice, &up);
            if earth.is_some() {
                let flat = |p: V3| earth.as_ref().is_none_or(|e| e.none([p[0], p[1], level], 0.01));
                lean(&mut d, &j.world, &high, &flat);
            }
            if let Some(p) = store.as_ref().filter(|_| d.prims.iter().map(|p| p.indices.len()).sum::<usize>() > 3 * KEPT) {
                crate::store::write(p, key, &d);
            }
            (d, 0)
        })
        .0;
        j.out.tris = d.prims.iter().map(|p| p.indices.len() / 3).sum();
        left = left.saturating_sub(j.out.tris);
        let ObjKind::Mesh(mi) = &s.objects[j.i].kind else { continue };
        let Some(mut m) = s.mesh(mi.mesh).cloned() else { continue };
        let flat = m.id.0;
        m.id = Id(s.next_id);
        s.next_id += 1;
        m.name = format!("{}.relief{}", m.name, m.id.0);
        m.src = MeshSrc::Inline(Box::new((*d).clone()));
        m.extras.insert(RAISED.into(), flat.into());
        if let ObjKind::Mesh(mi) = &mut s.objects[j.i].kind {
            mi.mesh = m.id;
        }
        s.meshes.push(m);
        j.out.ms = t0.elapsed().as_secs_f64() * 1000.0;
    }
    for m in &mut s.materials {
        m.tex.retain(|t| t.slot != TexSlot::Height);
        m.relief = kiln_ir::Material::new(Id(0), "").relief;
    }
    all.into_iter().map(|j| j.out).collect()
}

/// The grey of a height picture that stays where the surface was: a fifth of it is higher. So a label on a wall or a path on
/// a lawn stays in front, and what stands on the ground does not float.
fn stays(h: &Height) -> f32 {
    let at = |i: usize| Point { pos: [0.0; 3], normal: [0.0, 0.0, 1.0], uv: [(i % 64) as f32 / 64.0, (i / 64) as f32 / 64.0], slot: 0 };
    let mut g: Vec<f32> = (0..4096).map(|i| h(&at(i))).collect();
    g.sort_by(f32::total_cmp);
    g[4096 * 4 / 5]
}

/// A UV through a texture transform, as glTF has it (v from the top).
pub fn turned(x: &TexXf, uv: [f32; 2]) -> [f32; 2] {
    let (s, c) = x.rotation.sin_cos();
    let (a, b) = (uv[0] * x.scale[0], uv[1] * x.scale[1]);
    [a * c - b * s + x.offset[0], a * s + b * c + x.offset[1]]
}

/// The place of a triangle nearest to `p`.
fn closest(p: V3, [a, b, c]: &[V3; 3]) -> V3 {
    let (ab, ac) = (sub(*b, *a), sub(*c, *a));
    let n = cross(ab, ac);
    let edge = |a: V3, b: V3| {
        let e = sub(b, a);
        add(a, mul(e, (dot(sub(p, a), e) / dot(e, e).max(1e-20)).clamp(0.0, 1.0)))
    };
    let area = dot(n, n);
    if area > 1e-20 {
        let q = sub(p, mul(n, dot(sub(p, *a), n) / area));
        let inside = [(*a, *b), (*b, *c), (*c, *a)].iter().all(|(a, b)| dot(cross(sub(*b, *a), sub(q, *a)), n) >= 0.0);
        if inside {
            return q;
        }
    }
    let d = |q: &V3| dot(sub(*q, p), sub(*q, p));
    [edge(*a, *b), edge(*b, *c), edge(*c, *a)].into_iter().min_by(|a, b| d(a).total_cmp(&d(b))).unwrap_or(*a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_ir::PrimData;

    #[test]
    fn relief_ends_where_another_thing_touches() {
        let v = |x: f32, y: f32| [x, y, 0.0];
        let tile = |x: f32| PrimData { positions: vec![v(x, 0.0), v(x + 1.0, 0.0), v(x + 1.0, 1.0), v(x, 1.0)], indices: vec![0, 1, 2, 0, 2, 3], ..Default::default() };
        let of = |p: Vec<PrimData>| Sharp::new(&MeshData { prims: p }, &crate::geom::IDENT);
        // a tile of one metre, another beside it on the right
        let a = of(vec![tile(0.0)]);
        assert_eq!((a.edges.len(), a.pieces.len()), (4, 1), "the diagonal is no edge");
        let s = Seams::new(&a, &[&of(vec![tile(1.0)])], 0.02, 0.01);
        assert_eq!([v(1.0, 0.31), v(0.97, 0.31), v(0.0, 0.31), v(0.5, 0.5)].map(|p| s.ease(p)), [0.0, 1.0, 1.0, 1.0]);
        assert!((s.ease(v(0.99, 0.707)) - 0.5).abs() < 1e-3);
        // the end of something thin that stands on it, not over it
        let post = |z: f32| {
            let mut t = tile(0.0);
            t.positions.iter_mut().for_each(|p| *p = [0.4 + p[0] * 0.1, 0.5, z + p[1]]);
            of(vec![t])
        };
        let s = Seams::new(&a, &[&post(0.0)], 0.02, 0.01);
        assert_eq!([v(0.45, 0.5), v(0.45, 0.53), v(0.0, 0.31)].map(|p| s.ease(p)), [0.0, 1.0, 1.0]);
        // alone nothing ends
        for o in [vec![], vec![post(0.1)]] {
            let s = Seams::new(&a, &o.iter().collect::<Vec<_>>(), 0.02, 0.01);
            assert_eq!([v(1.0, 0.31), v(0.45, 0.5)].map(|p| s.ease(p)), [1.0, 1.0]);
        }
        // the same two tiles as one mesh
        let s = Seams::new(&of(vec![tile(0.0), tile(1.001)]), &[], 0.02, 0.01);
        assert_eq!([v(1.0, 0.31), v(1.001, 0.31), v(0.0, 0.31)].map(|p| s.ease(p)), [0.0, 0.0, 1.0]);
    }

    #[test]
    fn earth_lies_higher_at_what_stands_in_it() {
        let flat = |x: [f32; 2], y: [f32; 2], z: f32| {
            let positions = vec![[x[0], y[0], z], [x[1], y[0], z], [x[1], y[1], z], [x[0], y[1], z]];
            Sharp::new(&MeshData { prims: vec![PrimData { positions, indices: vec![0, 1, 2, 0, 2, 3], ..Default::default() }] }, &crate::geom::IDENT)
        };
        let ground = flat([-4.0, 4.0], [-4.0, 4.0], 0.0);
        // a path of a metre and a half, two centimetres up, and a small slab of 20 cm
        let s = Seams::new(&ground, &[&flat([0.0, 1.5], [-3.0, 3.0], 0.02), &flat([-2.0, -1.8], [0.0, 0.2], 0.0)], HEAP_WIDE, 0.045);
        let along = |x: f32| (0..500).map(|i| s.heap([x, -2.5 + i as f32 * 0.01, 0.0], 0.04)).collect::<Vec<_>>();
        let edge = along(0.0);
        let over = edge.iter().filter(|h| **h > 0.02).count();
        assert!((100..450).contains(&over), "over the border in places, not everywhere: {over} of 500");
        assert!(edge.iter().chain(&along(0.1)).all(|h| (0.0..=0.04).contains(h)));
        assert!(along(0.3).iter().chain(&along(-0.3)).all(|h| *h == 0.0), "no farther than a hand");
        let small = (0..20).map(|i| s.heap([-1.8, i as f32 * 0.01, 0.0], 0.04)).fold(0.0, f32::max);
        assert!(small < 0.0081, "less at a small thing: {small}");
    }

    #[test]
    fn nearest_place_of_a_triangle() {
        let t = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]];
        let near = |p: V3, q: V3| assert!(len(sub(closest(p, &t), q)) < 1e-5, "{p:?}: {:?}", closest(p, &t));
        near([0.5, 0.5, 3.0], [0.5, 0.5, 0.0]);
        near([-1.0, 1.0, 0.0], [0.0, 1.0, 0.0]);
        near([3.0, 3.0, 1.0], [1.0, 1.0, 0.0]);
        near([-1.0, -1.0, -1.0], [0.0, 0.0, 0.0]);
    }
}

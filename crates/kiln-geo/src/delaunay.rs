//! `delaunay` (Blender 5.4's Delaunay Triangulation): even triangles between points seen from above, along the edges, faces and
//! curves that are given. The triangulation is spade's.
use crate::geom::{join_attrs, Attrs, Col, Curves, Geometry, Mesh};
use spade::{ConstrainedDelaunayTriangulation as Cdt, HasPosition, Point2, Triangulation};
use std::collections::{HashMap, HashSet};

/// Which triangles stay.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Keep {
    /// All, out to the tightest outline around the points.
    Full,
    /// What edges close in.
    Inside,
    /// The same without the holes: every second ring.
    EvenOdd,
    /// The same, a hole is a ring that runs the other way round.
    NonZero,
}

/// Most points.
const MOST: usize = 2_000_000;

/// A corner: its number among the distinct points, or, where two edges cross, the edge and how far along it.
#[derive(Clone, Copy)]
struct Corner {
    at: Point2<f64>,
    new: Option<(usize, usize, f64)>,
}

impl HasPosition for Corner {
    type Scalar = f64;
    fn position(&self) -> Point2<f64> {
        self.at
    }
}

/// The mesh at z = 0, facing up, and for each of its points whether two edges cross there.
pub fn delaunay(g: &Geometry, keep: Keep) -> Result<(Mesh, Vec<bool>), String> {
    // all points in one row: of the mesh, the curves, the loose points
    let (mesh, curves, points) = (g.mesh.as_ref(), g.curves.as_ref(), g.points.as_ref());
    let mut src: Vec<[f32; 2]> = vec![];
    let mut attrs = Attrs::new();
    let (mut rings, mut lines): (Vec<Vec<usize>>, Vec<[usize; 2]>) = (vec![], vec![]);
    if let Some(m) = mesh {
        src.extend(m.pos.iter().map(|p| [p[0], p[1]]));
        attrs = m.attrs.clone();
        rings.extend((0..m.faces()).map(|f| m.face(f).iter().map(|v| *v as usize).collect()));
        lines.extend(m.edges.iter().map(|e| e.map(|v| v as usize)));
    }
    for c in curves.unwrap_or(&Curves::default()).curves.iter() {
        let from = src.len();
        src.extend(c.pts.iter().map(|p| [p[0], p[1]]));
        if c.cyclic && c.pts.len() > 2 {
            rings.push((from..src.len()).collect());
        } else {
            lines.extend((from + 1..src.len()).map(|k| [k - 1, k]));
        }
    }
    let had = mesh.map_or(0, |m| m.pos.len());
    join_attrs(&mut attrs, had, &Attrs::new(), src.len() - had);
    if let Some(p) = points {
        join_attrs(&mut attrs, src.len(), &p.attrs, p.pos.len());
        src.extend(p.pos.iter().map(|p| [p[0], p[1]]));
    }
    if src.len() > MOST {
        return Err(format!("delaunay takes up to {MOST} points, not {}", src.len()));
    }
    // points in one place are one
    let mut seen: HashMap<[u32; 2], usize> = HashMap::with_capacity(src.len());
    let (mut one, mut first) = (Vec::with_capacity(src.len()), vec![]);
    let mut corners = vec![];
    for (i, p) in src.iter().enumerate() {
        if !p.iter().all(|x| x.is_finite()) {
            return Err("a point is nowhere: its place is not a number".into());
        }
        // also -0 is 0, and so is what is too small for a square
        let p = p.map(|x| if x.abs() < 1e-30 { 0.0 } else { x });
        one.push(*seen.entry(p.map(f32::to_bits)).or_insert_with(|| {
            first.push(i);
            corners.push(Corner {
                at: Point2::new(f64::from(p[0]), f64::from(p[1])),
                new: None,
            });
            corners.len() - 1
        }));
    }
    let n = corners.len();
    let place: Vec<Point2<f64>> = corners.iter().map(|c| c.at).collect();
    let mut t = Cdt::<Corner>::bulk_load_cdt(corners, vec![]).map_err(|e| format!("{e}"))?;
    if t.num_vertices() != n {
        return Err("two points lie too close to each other: weld them first".into());
    }
    let ring = |r: &Vec<usize>| -> Vec<[usize; 2]> { (0..r.len()).map(|k| [r[k], r[(k + 1) % r.len()]]).collect() };
    let mut done = HashSet::new();
    for [a, b] in rings.iter().flat_map(ring).chain(lines) {
        let (a, b) = (one[a], one[b]);
        if a == b || !done.insert((a.min(b), a.max(b))) {
            continue;
        }
        let v = |i: usize| spade::handles::FixedVertexHandle::from_index(i);
        let (p, q) = (place[a], place[b]);
        let (dx, dy) = (q.x - p.x, q.y - p.y);
        t.add_constraint_and_split(v(a), v(b), |at| Corner {
            at,
            new: Some((a, b, (((at.x - p.x) * dx + (at.y - p.y) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0))),
        });
    }
    let kept = pick(&t, keep, &rings, &one, &place);
    // only points that are used, in their order
    let mut to = vec![u32::MAX; t.num_vertices()];
    kept.iter().flatten().for_each(|v| to[*v] = 0);
    let used: Vec<usize> = (0..to.len()).filter(|v| to[*v] == 0).collect();
    used.iter().enumerate().for_each(|(k, v)| to[*v] = k as u32);
    let data: Vec<Corner> = t.vertices().map(|v| *v.data()).collect();
    let mut m = Mesh {
        pos: used.iter().map(|v| [data[*v].at.x as f32, data[*v].at.y as f32, 0.0]).collect(),
        ..Default::default()
    };
    kept.iter().for_each(|f| m.push_face(&f.map(|v| to[v])));
    let (old, new): (Vec<usize>, Vec<usize>) = used.iter().partition(|v| data[**v].new.is_none());
    debug_assert!(old.iter().chain(&new).eq(&used));
    let ends = |end: fn((usize, usize, f64)) -> usize| -> Vec<usize> {
        new.iter().map(|v| first[end(data[*v].new.expect("it is new"))]).collect()
    };
    let share: Vec<f32> = new.iter().map(|v| data[*v].new.expect("it is new").2 as f32).collect();
    let old_at: Vec<usize> = old.iter().map(|v| first[*v]).collect();
    for (k, c) in &attrs {
        let mut o = c.gather(&old_at);
        o.extend(&mixed(&c.gather(&ends(|e| e.0)), &c.gather(&ends(|e| e.1)), &share));
        m.attrs.insert(k.clone(), o);
    }
    let crossing = used.iter().map(|v| data[*v].new.is_some()).collect();
    Ok((m, crossing))
}

/// Between two rows of values; whole numbers and switches take the nearer one.
fn mixed(a: &Col, b: &Col, t: &[f32]) -> Col {
    let near = |i: usize| t[i] < 0.5;
    let n = t.len();
    match (a, b) {
        (Col::F(a), Col::F(b)) => Col::F((0..n).map(|i| a[i] + (b[i] - a[i]) * t[i]).collect()),
        (Col::V(a), Col::V(b)) => Col::V((0..n).map(|i| [0, 1, 2].map(|k| a[i][k] + (b[i][k] - a[i][k]) * t[i])).collect()),
        (Col::I(a), Col::I(b)) => Col::I((0..n).map(|i| if near(i) { a[i] } else { b[i] }).collect()),
        (Col::B(a), Col::B(b)) => Col::B((0..n).map(|i| if near(i) { a[i] } else { b[i] }).collect()),
        _ => a.clone(),
    }
}

/// The triangles that stay, left round.
fn pick(t: &Cdt<Corner>, keep: Keep, rings: &[Vec<usize>], one: &[usize], place: &[Point2<f64>]) -> Vec<[usize; 3]> {
    let all: Vec<[usize; 3]> = t.inner_faces().map(|f| f.vertices().map(|v| v.index())).collect();
    if keep == Keep::Full {
        return all;
    }
    // areas: triangles joined over edges that nobody asked for. 0 is what lies outside
    let mut row = vec![usize::MAX; t.num_all_faces()];
    t.inner_faces().enumerate().for_each(|(i, f)| row[f.fix().index()] = i);
    let mut area = vec![usize::MAX; all.len()];
    let mut next: Vec<Vec<usize>> = vec![vec![]; all.len()];
    let mut outer = vec![];
    for e in t.undirected_edges() {
        if t.is_constraint_edge(e.fix()) {
            continue;
        }
        let e = e.as_directed();
        let side = [e.face(), e.rev().face()].map(|f| f.as_inner().map(|f| row[f.fix().index()]));
        match side {
            [Some(a), Some(b)] => {
                next[a].push(b);
                next[b].push(a);
            }
            [Some(a), None] | [None, Some(a)] => outer.push(a),
            _ => {}
        }
    }
    let mut walk = |from: Vec<usize>, k: usize, area: &mut Vec<usize>| {
        let mut todo = from;
        while let Some(i) = todo.pop() {
            if area[i] == usize::MAX {
                area[i] = k;
                todo.append(&mut next[i]);
            }
        }
    };
    walk(outer, 0, &mut area);
    let mut firsts = vec![];
    for i in 0..all.len() {
        if area[i] == usize::MAX {
            firsts.push(i);
            walk(vec![i], firsts.len(), &mut area);
        }
    }
    let mut stays = vec![true; firsts.len() + 1];
    stays[0] = false;
    // a line to the right from the middle of a triangle: what it meets on the way out
    let middle = |i: usize| {
        let p = all[i].map(|v| t.vertex(spade::handles::FixedVertexHandle::from_index(v)).position());
        [(p[0].x + p[1].x + p[2].x) / 3.0, (p[0].y + p[1].y + p[2].y) / 3.0]
    };
    let meets = |c: [f64; 2], a: Point2<f64>, b: Point2<f64>| {
        let up = (a.y > c[1]) != (b.y > c[1]);
        up && c[0] < (b.x - a.x) * (c[1] - a.y) / (b.y - a.y) + a.x
    };
    if keep == Keep::EvenOdd {
        // edges with the same area on both sides close nothing in
        let side = |f: spade::handles::FaceHandle<'_, spade::handles::PossiblyOuterTag, _, _, _, _>| {
            f.as_inner().map_or(0, |f| area[row[f.fix().index()]])
        };
        let walls: Vec<[Point2<f64>; 2]> = (t.undirected_edges())
            .filter(|e| t.is_constraint_edge(e.fix()) && side(e.as_directed().face()) != side(e.as_directed().rev().face()))
            .map(|e| e.vertices().map(|v| v.position()))
            .collect();
        for (k, i) in firsts.iter().enumerate() {
            let c = middle(*i);
            stays[k + 1] = walls.iter().filter(|[a, b]| meets(c, *a, *b)).count() % 2 == 1;
        }
    }
    if keep == Keep::NonZero {
        for (k, i) in firsts.iter().enumerate() {
            let c = middle(*i);
            let turns: i64 = (rings.iter())
                .flat_map(|r| (0..r.len()).map(|k| (place[one[r[k]]], place[one[r[(k + 1) % r.len()]]])))
                .filter(|(a, b)| meets(c, *a, *b))
                .map(|(a, b)| if b.y > a.y { 1 } else { -1 })
                .sum();
            stays[k + 1] = turns != 0;
        }
    }
    all.into_iter().enumerate().filter(|(i, _)| stays[area[*i]]).map(|x| x.1).collect()
}

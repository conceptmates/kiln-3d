//! Shapes that Sculta makes or lays on another one: `hull`, `gear`, `wrap`.
use super::*;
use sculta_core::deform::{map_surface, MapSurfaceParams, SurfaceMapMode};
use sculta_core::primitives as prim;
use std::collections::HashSet;

fn at(v: V3) -> Vec3 {
    Vec3::new(v[0], v[1], v[2])
}

/// The tightest skin without a dent around points.
pub(super) fn around(ps: &[V3]) -> R<PolyMesh> {
    let ps: Vec<Vec3> = ps.iter().map(|p| at(*p)).collect();
    sculta_core::ops::convex_hull_points(&ps, 1).map_err(|e| {
        (
            e.trim_start_matches("hull: ").to_string(),
            "at least 4 points that do not lie in one plane".into(),
        )
    })
}

/// A mesh out of nothing, flat and round parts told apart at `deg`, UVs in metres.
fn data(m: &PolyMesh, deg: f64) -> R<MeshData> {
    let mut b = Body {
        vs: m.verts.iter().map(|v| [v.x, v.y, v.z]).collect(),
        uv: true,
        mats: vec![None],
        ..Body::default()
    };
    for f in 0..m.faces.len() {
        for c in m.triangulate_face_corners(f) {
            let v = c.map(|k| m.faces[f].verts[k] as u32);
            let p = v.map(|x| b.vs[x as usize]);
            let n = unit(cross(sub(p[1], p[0]), sub(p[2], p[0])));
            let c = p.map(|p| Corner {
                uv: box_uv(p, n),
                ..Corner::default()
            });
            b.ts.push(Tri {
                v,
                c,
                slot: 0,
                poly: f as u32,
            });
        }
    }
    let all: Vec<u32> = (0..b.ts.len() as u32).collect();
    b.smooth(&all, deg);
    Ok(
        b.data(&trs_to_mat4([0.0; 3], [0.0, 0.0, 0.0, 1.0], [1.0; 3]))?
            .0,
    )
}

pub(crate) fn hull(ps: &[V3]) -> R<MeshData> {
    data(&around(ps)?, 30.0)
}

pub(crate) struct Gear {
    pub teeth: usize,
    /// To the middle of the teeth, where two gears touch.
    pub r: f64,
    pub h: f64,
    pub hole: f64,
    /// Degrees the teeth lean.
    pub helix: f64,
    /// Degrees of the cone of a bevel gear.
    pub cone: Option<f64>,
    /// Thickness of the ring of a gear with its teeth inside.
    pub ring: Option<f64>,
}

/// Lies on its side around z, its middle at 0, a tooth at +x.
pub(crate) fn gear(g: &Gear) -> R<MeshData> {
    let m = 2.0 * g.r / g.teeth.max(1) as f64;
    let made = if let Some(cone) = g.cone {
        let wide = g.h / cone.to_radians().cos().max(1e-6);
        let long = g.r / cone.to_radians().sin().max(1e-6);
        if !(0.1..=0.45).contains(&(wide / long)) {
            let k = long * cone.to_radians().cos();
            return no(
                format!(
                    "teeth of this cone are {:.4} to {:.4} m high, not {}",
                    0.1 * k,
                    0.45 * k,
                    g.h
                ),
                "another h=, r= or cone=",
            );
        }
        prim::make_bevel_gear(g.teeth, m, cone, wide, 20.0, g.hole, 1)
    } else if let Some(ring) = g.ring {
        prim::make_gear_internal(g.teeth, m, g.h, 20.0, ring, 1)
    } else {
        prim::make_gear_helical(g.teeth, m, g.h, 20.0, g.hole, g.helix, None, 1)
    };
    let made = made.map_err(|e| {
        let e = e.split_once(": ").map_or(e.as_str(), |x| x.1).to_string();
        (
            e,
            "gear(24, r=0.3, h=0.08, hole=0.05); r= is to the middle of the teeth".to_string(),
        )
    })?;
    data(&made, 30.0)
}

/// `a` laid on `onto`. Sculta says where each point goes; the pieces, UVs, colours and materials stay those of `a`.
pub(super) fn wrap(
    a: &Body,
    onto: &Body,
    by: f64,
    dir: Option<V3>,
    axis: Option<V3>,
    key: u64,
) -> R<Body> {
    let (lo, hi) = a.bounds();
    let mid = mul(add(lo, hi), 0.5);
    let (tl, th) = onto.bounds();
    let heart = mul(add(tl, th), 0.5);
    let mut step = len(sub(th, tl)) / 20.0;
    let mut p = MapSurfaceParams {
        offset: by,
        ..Default::default()
    };
    // the space Sculta works in: rows are its x, y, z for the target
    let mut rows: [V3; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let wide;
    if let Some(ax) = axis {
        let ax = unit(ax);
        let o = sub(mid, heart);
        let o = sub(o, mul(ax, dot(o, ax)));
        if len(o) < len(sub(th, tl)) * 1e-6 {
            return no(
                "it stands in the middle of the other shape: which side is not clear",
                "move it in front of the side it goes on",
            );
        }
        let o = unit(o);
        rows = [o, cross(ax, o), ax];
        p.mode = SurfaceMapMode::Wrap;
        let r = onto.vs.iter().map(|v| sub(*v, heart));
        let r = r
            .map(|v| len(sub(v, mul(ax, dot(v, ax)))))
            .fold(0.0, f64::max);
        step = step.min(r * std::f64::consts::PI / 16.0);
        let side = a.vs.iter().map(|v| dot(*v, rows[1]));
        let (l, h) = side.fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(x), h.max(x)));
        wide = (h - l) / (std::f64::consts::TAU * r);
        if wide > 1.0 {
            return no(
                format!("it is {:.2} times as wide as the way around", wide),
                "make it narrower, or leave around= out",
            );
        }
    } else {
        let d = match dir {
            Some(d) => d,
            None => {
                // out of the surface where the shape is nearest to it
                let t = Tree::new(onto);
                let (_, k, _) = t.near(mid, [0.0, 0.0, 1.0], 0.0).expect("a body has faces");
                let (q, n) = &t.tri[k as usize];
                let d = sub(mid, closest(mid, q));
                match dot(d, *n) {
                    _ if len(d) < 1e-9 => *n,
                    s => mul(d, s.signum()),
                }
            }
        };
        if len(d) < 1e-12 {
            return no(
                "dir= is 0 long",
                "dir=[0, -1, 0]: from the surface to where you look from",
            );
        }
        p.dir = at(unit(d));
    }
    let turned = |v: V3| rows.map(|r| dot(v, r));
    let mut goal = onto.poly(false);
    goal.verts
        .iter_mut()
        .for_each(|v| *v = at(turned([v.x, v.y, v.z])));
    let c = goal.aabb().center();
    // its lower side lies `by` off the surface and its upper side `thick` above that: the flat pieces may
    // leave the surface by a tenth of the smaller one, or it would sink in between its points
    let up = match axis {
        Some(_) => rows[0],
        None => [p.dir.x, p.dir.y, p.dir.z],
    };
    let side = a.vs.iter().map(|v| dot(*v, up));
    let (l, h) = side.fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(x), h.max(x)));
    let off = [by.abs(), (by + h - l).abs()].into_iter();
    let off = off.filter(|x| *x > 1e-9).fold(f64::MAX, f64::min) / 10.0;
    let mut b = a.clone();
    b.key = key;
    let bits = |p: V3, q: V3| [p, q].map(|v| v.map(f64::to_bits));
    let mut bent: HashSet<[[u64; 3]; 2]> = HashSet::new();
    let mut finer = 3;
    for _ in 0..8 {
        let cut = |p, q| len(sub(p, q)) > step || bent.contains(&bits(p, q));
        if !b.split(&cut, brush::MOST) {
            return no("too many triangles", "wrap it before adding fine detail");
        }
        let edge = |t: &Tri, k: usize| {
            let (p, q) = (t.v[k], t.v[(k + 1) % 3]);
            (p.min(q) as usize, p.max(q) as usize)
        };
        let es = b.ts.iter().flat_map(|t| [0, 1, 2].map(|k| edge(t, k)));
        let mut es: Vec<(usize, usize)> = es.collect();
        es.sort_unstable();
        es.dedup();
        // the middle of every edge goes along as a loose point: it tells where the surface is there
        let half = |v: &[V3], e: &(usize, usize)| mul(add(v[e.0], v[e.1]), 0.5);
        let mut m = PolyMesh::new();
        for v in
            b.vs.iter()
                .copied()
                .chain(es.iter().map(|e| half(&b.vs, e)))
        {
            let v = turned(v);
            m.add_vert(at(match axis {
                Some(_) => [v[1] - c.y, v[2] - c.z, v[0]],
                None => v,
            }));
        }
        for t in &b.ts {
            m.add_face(t.v.map(|v| v as usize).to_vec(), 1, None);
        }
        let r = map_surface(&m, &goal, &p, 1).map_err(|e| {
            (
                e.trim_start_matches("map_surface: ").to_string(),
                "wrap(Label, Vase): the shape, then what it goes on".to_string(),
            )
        })?;
        if r.verts.len() != b.vs.len() + es.len() {
            // Sculta wanted shorter pieces and made them itself
            step /= 2.0;
            continue;
        }
        let back = |q: &Vec3| add(add(mul(rows[0], q.x), mul(rows[1], q.y)), mul(rows[2], q.z));
        let mut vs: Vec<V3> = r.verts.iter().map(back).collect();
        let mids = vs.split_off(b.vs.len());
        let far = es
            .iter()
            .zip(&mids)
            .filter(|(e, m)| len(sub(**m, half(&vs, e))) > off);
        bent = far.map(|(e, _)| bits(b.vs[e.0], b.vs[e.1])).collect();
        if finer > 0 && !bent.is_empty() {
            finer -= 1;
            continue;
        }
        b.vs = vs;
        b.moved_normals(&vec![true; b.vs.len()], 40.0);
        return Ok(b);
    }
    no(
        "the surface bends too much for it",
        "a larger target, or a smaller shape",
    )
}
